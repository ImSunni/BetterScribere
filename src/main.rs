// Pas de console noire derrière la fenêtre en version finale
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod answers;
mod audio;
mod config;
mod context;
mod deepgram;
mod dsp;
mod engine;
mod gpu;
mod llm;
mod ollama_runtime;
mod questions;
mod transcript;

use config::Settings;
use engine::{status, Engine};
use serde::Serialize;
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

type Eng<'a> = State<'a, Arc<Engine>>;

#[derive(Serialize)]
struct AppState {
    settings: Settings,
    has_key: bool,
    listening: bool,
    context: String,
    status: Option<engine::Status>,
}

#[tauri::command]
async fn get_state(engine: Eng<'_>) -> Result<AppState, String> {
    let mut settings = engine.snapshot();
    let has_key = !settings.deepgram_api_key.is_empty();
    settings.deepgram_api_key.clear(); // la clé ne part jamais vers l'interface
    let context = engine.context.lock().unwrap().summary();
    Ok(AppState { settings, has_key, listening: engine.is_listening().await, context, status: engine::last_status() })
}

#[tauri::command]
fn list_devices() -> audio::DeviceLists {
    audio::list_devices()
}

#[tauri::command]
async fn set_listening(engine: Eng<'_>, on: bool) -> Result<String, String> {
    if on {
        engine.start_listening().await.map_err(|e| format!("Erreur audio : {e}"))?;
        Ok("ok".into())
    } else {
        let saved = engine.stop_listening().await;
        let extra = saved.map(|r| format!(" · {:.0} % de silence non envoyé", r * 100.0)).unwrap_or_default();
        let msg = format!("En pause : rien n'est envoyé à Deepgram{extra}");
        status(&engine.app, &msg, "pause");
        Ok(msg)
    }
}

#[tauri::command]
async fn save_settings(engine: Eng<'_>, new: Settings) -> Result<String, String> {
    let old = engine.snapshot();
    let mut new = new;
    new.deepgram_api_key = old.deepgram_api_key.clone(); // la clé se change par l'assistant
    new.normalize();
    let audio_changed = (&new.mic_device, &new.loopback_device) != (&old.mic_device, &old.loopback_device);
    let dirs_changed = new.context_dirs != old.context_dirs;
    if new.ollama_model_auto {
        let g = engine.gpu.lock().unwrap().clone();
        new.ollama_model = gpu::recommend(g.as_ref()).model.to_string();
    }
    let model_changed = new.ollama_model != old.ollama_model;
    new.save().map_err(|e| e.to_string())?;
    *engine.settings.lock().unwrap() = new;
    let mut msg = "Paramètres enregistrés".to_string();
    if audio_changed && engine.is_listening().await {
        engine.stop_listening().await;
        engine.start_listening().await.map_err(|e| format!("Erreur audio : {e}"))?;
    }
    if dirs_changed {
        msg += &format!(" · {}", engine.reload_context().await);
    }
    if model_changed {
        // le nouveau modèle sert dès la prochaine question ; s'il manque, l'interface propose de le télécharger
        if let Err(e) = engine.start_ai().await {
            msg += &format!(" · IA locale : {e}");
        }
    }
    Ok(msg)
}

/// Vérifie la clé auprès de Deepgram puis l'enregistre.
#[tauri::command]
async fn set_deepgram_key(engine: Eng<'_>, key: String) -> Result<(), String> {
    let key = key.trim().to_string();
    let ok_format = key.len() >= 20 && key.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c));
    if !ok_format {
        return Err("Cette clé n'a pas le bon format. Copiez-la en entier depuis la console Deepgram.".into());
    }
    let resp = reqwest::Client::new()
        .get("https://api.deepgram.com/v1/projects")
        .header("Authorization", format!("Token {key}"))
        .send()
        .await
        .map_err(|_| "Impossible de joindre Deepgram. Vérifiez votre connexion Internet.".to_string())?;
    match resp.status().as_u16() {
        200..=299 | 403 => {}
        401 => return Err("Deepgram refuse cette clé. Vérifiez qu'elle est copiée en entier et non expirée.".into()),
        c => return Err(format!("Deepgram a répondu une erreur {c}. Réessayez dans un instant.")),
    }
    let mut s = engine.snapshot();
    s.deepgram_api_key = key;
    s.save().map_err(|e| e.to_string())?;
    *engine.settings.lock().unwrap() = s;
    Ok(())
}

#[derive(Serialize)]
struct AiStatus {
    installed: bool,
    running: bool,
    has_model: Option<bool>,
    model: String,
    needs_amd: bool,
}

#[tauri::command]
async fn ai_status(engine: Eng<'_>) -> Result<AiStatus, String> {
    let s = engine.snapshot();
    let running = ollama_runtime::is_running(&s.ollama_host).await;
    let has_model = if running { ollama_runtime::has_model(&s.ollama_host, &s.ollama_model).await } else { None };
    let exe = ollama_runtime::find_exe();
    let amd = engine.gpu.lock().unwrap().as_ref().map(|g| g.vendor == "amd").unwrap_or(false);
    let needs_amd = amd && exe.as_deref().map(ollama_runtime::is_portable).unwrap_or(false) && !ollama_runtime::has_rocm();
    Ok(AiStatus { installed: exe.is_some(), running, has_model, model: s.ollama_model, needs_amd })
}

#[derive(Serialize)]
struct GpuInfo {
    gpu: Option<gpu::Gpu>,
    recommended: &'static str,
    models: &'static [gpu::ModelChoice],
}

#[tauri::command]
fn gpu_info(engine: Eng<'_>) -> GpuInfo {
    let g = engine.gpu.lock().unwrap().clone();
    let recommended = gpu::recommend(g.as_ref()).model;
    GpuInfo { gpu: g, recommended, models: gpu::MODELS }
}

#[derive(Clone, Serialize)]
struct Progress {
    text: String,
    frac: Option<f64>,
}

/// Télécharge Ollama portable et/ou le modèle, avec la progression en événements.
#[tauri::command]
async fn ai_install(engine: Eng<'_>) -> Result<(), String> {
    let app = engine.app.clone();
    let progress = move |text: String, frac: Option<f64>| {
        let _ = app.emit("ai_progress", Progress { text, frac });
    };
    let s = engine.snapshot();
    let exe = match ollama_runtime::find_exe() {
        Some(exe) => exe,
        None => ollama_runtime::download_ollama(&progress).await.map_err(|e| e.to_string())?,
    };
    let amd = engine.gpu.lock().unwrap().as_ref().map(|g| g.vendor == "amd").unwrap_or(false);
    if amd && ollama_runtime::is_portable(&exe) && !ollama_runtime::has_rocm() {
        engine.runtime.lock().await.stop(); // fichiers en cours d'utilisation sinon
        ollama_runtime::download_rocm(&progress).await.map_err(|e| e.to_string())?;
    }
    progress("Démarrage d'Ollama…".into(), None);
    engine.runtime.lock().await.ensure(&s.ollama_host).await.map_err(|e| e.to_string())?;
    if ollama_runtime::has_model(&s.ollama_host, &s.ollama_model).await != Some(true) {
        ollama_runtime::pull_model(&s.ollama_host, &s.ollama_model, &progress).await.map_err(|e| e.to_string())?;
    }
    engine.start_ai().await.map_err(|e| e.to_string())?;
    status(&engine.app, "Prêt · cliquez sur Commencer pour lancer la transcription", "wait");
    Ok(())
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let engine = Engine::new(app.handle().clone(), Settings::load());
            app.manage(engine.clone());
            tauri::async_runtime::spawn(async move { engine.init().await });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                // arrête l'écoute et Ollama (s'il a été lancé par l'appli)
                let engine = window.state::<Arc<Engine>>().inner().clone();
                tauri::async_runtime::block_on(async move {
                    engine.stop_listening().await;
                    engine.runtime.lock().await.stop();
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_state, list_devices, set_listening, save_settings, set_deepgram_key, ai_status, ai_install, gpu_info
        ])
        .run(tauri::generate_context!())
        .expect("erreur au lancement de BetterScribere");
}
