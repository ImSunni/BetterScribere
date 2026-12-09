//! Chef d'orchestre : écoute, transcription, détection des questions, réponses,
//! et envoi des événements à l'interface.

use crate::audio::{self, Capture, CaptureOptions};
use crate::config::Settings;
use crate::context::{self, ContextBundle};
use crate::deepgram::{self, DeepgramOptions};
use crate::llm::Ollama;
use crate::ollama_runtime::{self, OllamaRuntime};
use crate::questions;
use crate::transcript::{TranscriptBuffer, TranscriptEvent, Turn};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tokio::task::JoinHandle;

#[derive(Clone, Serialize)]
pub struct Status {
    pub text: String,
    pub state: &'static str, // ok, wait, pause, error
}

#[derive(Clone, Serialize)]
struct TranscriptView {
    turns: Vec<Turn>,
    live: Vec<Turn>,
}

#[derive(Clone, Serialize)]
struct AnswerChunk {
    id: u64,
    text: String,
}

#[derive(Clone, Serialize)]
struct AnswerDone {
    id: u64,
    error: Option<String>,
}

static LAST_STATUS: Mutex<Option<Status>> = Mutex::new(None);

/// Envoie l'état à l'interface, et le garde pour une interface qui se charge après coup.
pub fn status(app: &AppHandle, text: impl Into<String>, state: &'static str) {
    let s = Status { text: text.into(), state };
    *LAST_STATUS.lock().unwrap() = Some(s.clone());
    let _ = app.emit("status", s);
}

pub fn last_status() -> Option<Status> {
    LAST_STATUS.lock().unwrap().clone()
}

pub struct Listening {
    capture: Capture,
    tasks: Vec<JoinHandle<()>>,
}

pub struct Engine {
    pub app: AppHandle,
    pub settings: Arc<Mutex<Settings>>,
    pub listening: AsyncMutex<Option<Listening>>,
    pub runtime: AsyncMutex<OllamaRuntime>,
    pub llm: Mutex<Option<Ollama>>,
    pub context: Arc<Mutex<ContextBundle>>,
    pub gpu: Mutex<Option<crate::gpu::Gpu>>,
    buffer: Arc<Mutex<TranscriptBuffer>>,
    detected: Arc<AsyncMutex<Vec<String>>>,
    answer_lock: Arc<AsyncMutex<()>>,
    events_tx: mpsc::UnboundedSender<TranscriptEvent>,
}

impl Engine {
    pub fn new(app: AppHandle, settings: Settings) -> Arc<Self> {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let engine = Arc::new(Self {
            app,
            settings: Arc::new(Mutex::new(settings)),
            listening: AsyncMutex::new(None),
            runtime: AsyncMutex::new(OllamaRuntime::default()),
            llm: Mutex::new(None),
            context: Arc::new(Mutex::new(ContextBundle::default())),
            gpu: Mutex::new(None),
            buffer: Arc::new(Mutex::new(TranscriptBuffer::default())),
            detected: Arc::new(AsyncMutex::new(vec![])),
            answer_lock: Arc::new(AsyncMutex::new(())),
            events_tx,
        });
        let e = engine.clone();
        tauri::async_runtime::spawn(async move { e.transcript_loop(events_rx).await });
        engine
    }

    pub fn snapshot(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    /// Au lancement : contexte de fichiers et IA locale (démarrée en arrière-plan).
    pub async fn init(self: &Arc<Self>) {
        // modèle adapté à la carte graphique de ce PC
        let gpu = tokio::task::spawn_blocking(crate::gpu::detect).await.ok().flatten();
        if let Some(g) = &gpu {
            log::info!("Carte graphique : {} ({:.1} Go, {})", g.name, g.vram_gb, g.vendor);
        }
        {
            let mut s = self.settings.lock().unwrap();
            if s.ollama_model_auto {
                let m = crate::gpu::recommend(gpu.as_ref()).model;
                if s.ollama_model != m {
                    s.ollama_model = m.to_string();
                    let _ = s.save();
                }
            }
        }
        *self.gpu.lock().unwrap() = gpu;
        self.reload_context().await;
        let msg = self.start_ai().await;
        match msg {
            Ok(()) => status(&self.app, "Prêt · cliquez sur Commencer pour lancer la transcription", "wait"),
            Err(e) => status(&self.app, format!("IA locale indisponible : {e}"), "error"),
        }
    }

    pub async fn start_ai(&self) -> anyhow::Result<()> {
        let s = self.snapshot();
        status(&self.app, "Démarrage de l'IA locale…", "wait");
        self.runtime.lock().await.ensure(&s.ollama_host).await?;
        *self.llm.lock().unwrap() = Some(Ollama::new(&s.ollama_host, &s.ollama_model, s.ollama_num_ctx));
        if ollama_runtime::has_model(&s.ollama_host, &s.ollama_model).await == Some(false) {
            anyhow::bail!("modèle {} absent", s.ollama_model);
        }
        Ok(())
    }

    pub async fn reload_context(&self) -> String {
        let s = self.snapshot();
        let folders = s.context_folders();
        let max = s.context_max_chars();
        let bundle = tokio::task::spawn_blocking(move || context::load(&folders, max)).await.unwrap_or_default();
        let summary = bundle.summary();
        *self.context.lock().unwrap() = bundle;
        summary
    }

    pub async fn start_listening(self: &Arc<Self>) -> anyhow::Result<()> {
        let mut guard = self.listening.lock().await;
        if guard.is_some() {
            return Ok(());
        }
        let s = self.snapshot();
        anyhow::ensure!(!s.deepgram_api_key.is_empty(), "clé Deepgram manquante");
        let (mic_tx, mic_rx) = mpsc::channel(200);
        let (out_tx, out_rx) = mpsc::channel(200);
        let opts = CaptureOptions { chunk_ms: s.chunk_ms, auto_gain: s.auto_gain, voice_gate: s.voice_gate, gate_min_rms: s.voice_gate_min_rms };
        let (mic, out) = (s.mic_device.clone(), s.loopback_device.clone());
        let (capture, opened) =
            tokio::task::spawn_blocking(move || audio::start_capture(mic, out, opts, mic_tx, out_tx)).await??;
        let dg = DeepgramOptions { api_key: s.deepgram_api_key.clone(), model: s.deepgram_model.clone(), language: s.language.clone(), keyterms: s.keyterms.clone() };
        let mut tasks = vec![];
        for (info, rx) in opened.iter().zip([mic_rx, out_rx]) {
            let app = self.app.clone();
            let on_status = move |t: String, st: &'static str| status(&app, t, st);
            tasks.push(tokio::spawn(deepgram::run(info.speaker, info.sample_rate, dg.clone(), rx, self.events_tx.clone(), on_status)));
        }
        let short = |n: &str| n.chars().take(28).collect::<String>();
        status(&self.app, format!("À l'écoute · micro : {} · son PC : {}", short(&opened[0].device), short(&opened[1].device)), "ok");
        *guard = Some(Listening { capture, tasks });
        Ok(())
    }

    pub async fn stop_listening(&self) -> Option<f64> {
        let l = self.listening.lock().await.take()?;
        let saved = l.capture.saved_ratio();
        drop(l.capture); // ferme les flux, donc les canaux audio : Deepgram ferme proprement
        for t in l.tasks {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), t).await;
        }
        saved
    }

    pub async fn is_listening(&self) -> bool {
        self.listening.lock().await.is_some()
    }

    async fn transcript_loop(self: Arc<Self>, mut rx: mpsc::UnboundedReceiver<TranscriptEvent>) {
        while let Some(ev) = rx.recv().await {
            let (finished, history, view) = {
                let mut b = self.buffer.lock().unwrap();
                let history = b.turns.clone();
                let finished = b.apply(&ev);
                let start = b.turns.len().saturating_sub(200);
                (finished, history, TranscriptView { turns: b.turns[start..].to_vec(), live: b.live() })
            };
            let _ = self.app.emit("transcript", view);
            if let Some(turn) = finished {
                let s = self.snapshot();
                let wanted = if turn.speaker == audio::MIC { s.answer_my_questions } else { s.detect_questions };
                if wanted {
                    let e = self.clone();
                    tokio::spawn(async move { e.handle_turn(turn, history).await });
                }
            }
        }
    }

    async fn handle_turn(self: Arc<Self>, turn: Turn, history: Vec<Turn>) {
        let Some(llm) = self.llm.lock().unwrap().clone() else { return };
        let s = self.snapshot();
        let found = {
            let mut already = self.detected.lock().await;
            match questions::detect(&llm, &turn, &history, &mut already, &s.answer_source).await {
                Ok(q) => q,
                Err(e) => {
                    status(&self.app, format!("Détection des questions en erreur : {e}"), "error");
                    return;
                }
            }
        };
        for q in &found {
            let _ = self.app.emit("question", q);
        }
        if !s.suggest_answers {
            for q in &found {
                let _ = self.app.emit("answer_done", AnswerDone { id: q.id, error: None });
            }
            return;
        }
        for q in found {
            let _lock = self.answer_lock.lock().await; // une réponse à la fois : la carte graphique est partagée
            let ctx = self.context.lock().unwrap().text.clone();
            let history = self.buffer.lock().unwrap().turns.clone();
            let prompt = crate::answers::build_prompt(&q, &history, &ctx, &s.answer_source);
            let app = self.app.clone();
            let id = q.id;
            let res = llm
                .stream_text(crate::answers::SYSTEM_PROMPT, &prompt, |t| {
                    let _ = app.emit("answer_chunk", AnswerChunk { id, text: t.to_string() });
                })
                .await;
            let _ = self.app.emit("answer_done", AnswerDone { id, error: res.err().map(|e| e.to_string()) });
        }
    }
}
