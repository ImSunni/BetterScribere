//! IA locale : trouve ou télécharge Ollama (version portable officielle), le démarre
//! en arrière-plan sans fenêtre, télécharge le modèle, et l'arrête à la fermeture.

use futures_util::StreamExt;
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const ZIP_URL: &str = "https://github.com/ollama/ollama/releases/latest/download/ollama-windows-amd64.zip";
/// Module complémentaire pour les cartes AMD, décompressé dans le même dossier.
pub const ROCM_ZIP_URL: &str = "https://github.com/ollama/ollama/releases/latest/download/ollama-windows-amd64-rocm.zip";

pub fn is_portable(exe: &std::path::Path) -> bool {
    exe.starts_with(portable_dir())
}

pub fn has_rocm() -> bool {
    portable_dir().join(".rocm-installe").exists()
}

pub fn portable_dir() -> PathBuf {
    crate::config::app_dir().join("ollama")
}

pub fn find_exe() -> Option<PathBuf> {
    let mut c = vec![portable_dir().join("ollama.exe")];
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        c.push(PathBuf::from(local).join("Programs").join("Ollama").join("ollama.exe"));
    }
    if let Ok(path) = std::env::var("PATH") {
        c.extend(std::env::split_paths(&path).map(|p| p.join("ollama.exe")));
    }
    c.into_iter().find(|p| p.exists())
}

pub async fn is_running(host: &str) -> bool {
    let c = reqwest::Client::builder().timeout(Duration::from_millis(1500)).build().unwrap();
    c.get(format!("{host}/api/version")).send().await.map(|r| r.status().is_success()).unwrap_or(false)
}

pub async fn has_model(host: &str, model: &str) -> Option<bool> {
    let v: Value = reqwest::get(format!("{host}/api/tags")).await.ok()?.json().await.ok()?;
    let names: Vec<&str> = v.get("models")?.as_array()?.iter().filter_map(|m| m.get("name")?.as_str()).collect();
    Some(names.iter().any(|n| *n == model || *n == format!("{model}:latest")))
}

#[derive(Default)]
pub struct OllamaRuntime {
    child: Option<Child>,
}

impl OllamaRuntime {
    /// Lance « ollama serve » si besoin. Erreur lisible si Ollama est absent.
    pub async fn ensure(&mut self, host: &str) -> anyhow::Result<()> {
        if is_running(host).await {
            return Ok(());
        }
        let exe = find_exe().ok_or_else(|| anyhow::anyhow!("Ollama n'est pas installé"))?;
        let mut cmd = Command::new(&exe);
        cmd.arg("serve").stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(h) = host.strip_prefix("http://") {
            cmd.env("OLLAMA_HOST", h);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        log::info!("Démarrage d'Ollama : {}", exe.display());
        self.child = Some(cmd.spawn()?);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !is_running(host).await {
            if Instant::now() > deadline {
                anyhow::bail!("Ollama n'a pas pu démarrer");
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for OllamaRuntime {
    fn drop(&mut self) {
        self.stop();
    }
}

fn size(n: f64) -> String {
    if n >= 1e9 { format!("{:.1} Go", n / 1e9) } else { format!("{:.0} Mo", n / 1e6) }
}

/// Télécharge et décompresse Ollama portable dans le dossier de l'appli.
pub async fn download_ollama(progress: impl Fn(String, Option<f64>)) -> anyhow::Result<PathBuf> {
    download_zip(ZIP_URL, "Ollama", &progress).await?;
    let exe = portable_dir().join("ollama.exe");
    anyhow::ensure!(exe.exists(), "ollama.exe introuvable dans l'archive");
    Ok(exe)
}

/// Ajoute la prise en charge des cartes AMD à Ollama portable.
pub async fn download_rocm(progress: impl Fn(String, Option<f64>)) -> anyhow::Result<()> {
    download_zip(ROCM_ZIP_URL, "module AMD", &progress).await?;
    std::fs::write(portable_dir().join(".rocm-installe"), "")?;
    Ok(())
}

async fn download_zip(url: &str, what: &str, progress: &impl Fn(String, Option<f64>)) -> anyhow::Result<()> {
    let dest = portable_dir();
    std::fs::create_dir_all(&dest)?;
    let part = dest.join("telechargement.zip.part");
    let resp = reqwest::get(url).await?.error_for_status()?;
    let total = resp.content_length().unwrap_or(0) as f64;
    let mut file = tokio::fs::File::create(&part).await?;
    let mut done = 0f64;
    let mut stream = resp.bytes_stream();
    use tokio::io::AsyncWriteExt;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        file.write_all(&chunk).await?;
        done += chunk.len() as f64;
        let txt = if total > 0.0 { format!("Téléchargement : {what}, {} / {}", size(done), size(total)) } else { format!("Téléchargement : {what}, {}", size(done)) };
        progress(txt, (total > 0.0).then(|| done / total));
    }
    file.flush().await?;
    drop(file);
    progress(format!("Décompression : {what}…"), None);
    let part2 = part.clone();
    let dest2 = dest.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        zip::ZipArchive::new(std::fs::File::open(&part2)?)?.extract(&dest2)?;
        Ok(())
    })
    .await??;
    let _ = std::fs::remove_file(&part);
    Ok(())
}

/// Demande à Ollama de télécharger le modèle, en suivant la progression.
pub async fn pull_model(host: &str, model: &str, progress: impl Fn(String, Option<f64>)) -> anyhow::Result<()> {
    let resp = reqwest::Client::new()
        .post(format!("{host}/api/pull"))
        .json(&serde_json::json!({"model": model, "stream": true}))
        .send()
        .await?;
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while let Some(part) = stream.next().await {
        buf.extend_from_slice(&part?);
        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let Ok(msg) = serde_json::from_slice::<Value>(&line) else { continue };
            if let Some(e) = msg.get("error").and_then(|e| e.as_str()) {
                anyhow::bail!("Téléchargement du modèle : {e}");
            }
            let total = msg.get("total").and_then(|v| v.as_f64());
            let done = msg.get("completed").and_then(|v| v.as_f64());
            match (total, done) {
                (Some(t), Some(d)) if t > 0.0 => progress(format!("Téléchargement du modèle {model} : {} / {}", size(d), size(t)), Some(d / t)),
                _ if msg.get("status").and_then(|s| s.as_str()) == Some("success") => {
                    progress(format!("Modèle {model} prêt"), Some(1.0));
                    return Ok(());
                }
                _ => progress(format!("Modèle {model} : {}", msg.get("status").and_then(|s| s.as_str()).unwrap_or("…")), None),
            }
        }
    }
    Ok(())
}
