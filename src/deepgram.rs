//! Transcription en streaming avec Deepgram (WebSocket), avec reconnexion
//! automatique et KeepAlive pendant les silences (gratuits, sans audio).

use crate::transcript::TranscriptEvent;
use futures_util::{SinkExt, StreamExt};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

pub const URL: &str = "wss://api.deepgram.com/v1/listen";
const KEEPALIVE: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub struct DeepgramOptions {
    pub api_key: String,
    pub model: String,
    pub language: String,
    pub keyterms: Vec<String>,
}

pub fn build_url(o: &DeepgramOptions, sample_rate: u32) -> String {
    let mut url = url::Url::parse(URL).expect("URL Deepgram");
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("model", &o.model)
            .append_pair("language", &o.language)
            .append_pair("encoding", "linear16")
            .append_pair("sample_rate", &sample_rate.to_string())
            .append_pair("channels", "1")
            .append_pair("interim_results", "true")
            .append_pair("smart_format", "true")
            .append_pair("punctuate", "true")
            .append_pair("endpointing", "300")
            .append_pair("utterance_end_ms", "1000");
        for t in &o.keyterms {
            q.append_pair("keyterm", t);
        }
    }
    url.to_string()
}

/// Message Deepgram → événement de transcription (None si rien d'utile).
pub fn parse_message(speaker: &str, raw: &str) -> Option<TranscriptEvent> {
    let msg: serde_json::Value = serde_json::from_str(raw).ok()?;
    match msg.get("type").and_then(|t| t.as_str()) {
        Some("Results") => {
            let text = msg
                .pointer("/channel/alternatives/0/transcript")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let is_final = msg.get("is_final").and_then(|v| v.as_bool()).unwrap_or(false);
            let speech_final = msg.get("speech_final").and_then(|v| v.as_bool()).unwrap_or(false);
            (!text.is_empty() || speech_final).then(|| TranscriptEvent {
                speaker: speaker.into(),
                text,
                is_final,
                end_of_turn: speech_final,
            })
        }
        Some("UtteranceEnd") => Some(TranscriptEvent {
            speaker: speaker.into(),
            text: String::new(),
            is_final: true,
            end_of_turn: true,
        }),
        _ => {
            if msg.get("err_code").is_some() || msg.get("type").and_then(|t| t.as_str()) == Some("Error") {
                log::error!("Deepgram : {raw}");
            }
            None
        }
    }
}

/// Une connexion. Ok(true) : fin demandée (canal audio fermé) ; Ok(false) : coupée par Deepgram.
async fn run_once(
    speaker: &str,
    url: &str,
    key: &str,
    audio: &mut mpsc::Receiver<Vec<u8>>,
    events: &mpsc::UnboundedSender<TranscriptEvent>,
) -> anyhow::Result<bool> {
    let mut req = url.into_client_request()?;
    req.headers_mut().insert("Authorization", HeaderValue::from_str(&format!("Token {key}"))?);
    let (ws, _) = tokio_tungstenite::connect_async(req).await?;
    let (mut tx, mut rx) = ws.split();
    let mut last_send = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    // audio en retard accumulé pendant la (re)connexion : on repart du direct
    while audio.try_recv().is_ok() {}
    loop {
        tokio::select! {
            chunk = audio.recv() => match chunk {
                Some(c) => { tx.send(Message::Binary(c)).await?; last_send = Instant::now(); }
                None => {
                    let _ = tx.send(Message::Text(r#"{"type":"CloseStream"}"#.into())).await;
                    // laisse arriver les derniers résultats
                    let _ = tokio::time::timeout(Duration::from_secs(2), async {
                        while let Some(Ok(m)) = rx.next().await {
                            if let Message::Text(t) = m { if let Some(e) = parse_message(speaker, &t) { let _ = events.send(e); } }
                        }
                    }).await;
                    return Ok(true);
                }
            },
            msg = rx.next() => match msg {
                Some(Ok(Message::Text(t))) => { if let Some(e) = parse_message(speaker, &t) { let _ = events.send(e); } }
                Some(Ok(Message::Close(f))) => anyhow::bail!("connexion fermée par Deepgram {}", f.map(|f| f.reason.to_string()).unwrap_or_default()),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e.into()),
                None => return Ok(false),
            },
            _ = tick.tick() => {
                if last_send.elapsed() >= KEEPALIVE {
                    tx.send(Message::Text(r#"{"type":"KeepAlive"}"#.into())).await?;
                    last_send = Instant::now();
                }
            }
        }
    }
}

/// Transcrit une voix jusqu'à la fermeture du canal audio, en se reconnectant seule.
pub async fn run(
    speaker: &'static str,
    sample_rate: u32,
    opts: DeepgramOptions,
    mut audio: mpsc::Receiver<Vec<u8>>,
    events: mpsc::UnboundedSender<TranscriptEvent>,
    status: impl Fn(String, &'static str) + Send + 'static,
) {
    let url = build_url(&opts, sample_rate);
    let mut delay = Duration::from_secs(1);
    loop {
        let started = Instant::now();
        let reason = match run_once(speaker, &url, &opts.api_key, &mut audio, &events).await {
            Ok(true) => return,
            Ok(false) => "connexion fermée".to_string(),
            Err(e) => e.to_string().chars().take(140).collect(),
        };
        if audio.is_closed() {
            return;
        }
        if started.elapsed() > Duration::from_secs(60) {
            delay = Duration::from_secs(1);
        }
        log::warn!("Transcription {speaker} coupée ({reason}), reconnexion dans {delay:?}");
        status(format!("Transcription coupée, reconnexion automatique… ({reason})"), "error");
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(30));
        status("À l'écoute (reconnecté)".into(), "ok");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_avec_mots_cles() {
        let o = DeepgramOptions { api_key: "k".into(), model: "nova-3".into(), language: "fr".into(), keyterms: vec!["Dijkstra".into(), "graphe orienté".into()] };
        let u = build_url(&o, 48000);
        assert!(u.contains("sample_rate=48000") && u.contains("keyterm=Dijkstra") && u.contains("keyterm=graphe+orient%C3%A9"));
    }

    #[test]
    fn lecture_des_messages() {
        let r = r#"{"type":"Results","is_final":true,"speech_final":true,"channel":{"alternatives":[{"transcript":"Bonjour ?"}]}}"#;
        let e = parse_message("Moi", r).unwrap();
        assert!(e.is_final && e.end_of_turn && e.text == "Bonjour ?");
        assert!(parse_message("Moi", r#"{"type":"Metadata"}"#).is_none());
        assert!(parse_message("Moi", r#"{"type":"UtteranceEnd"}"#).unwrap().end_of_turn);
    }
}
