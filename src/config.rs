//! Réglages : la clé Deepgram et les options de l'appli, dans
//! %APPDATA%\BetterScribere\settings.json. Au premier lancement, on reprend
//! la clé et les réglages de l'ancienne version Python si on les trouve.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SOURCE_FILES: &str = "fichiers";
pub const SOURCE_AI: &str = "ia";
pub const SOURCE_BOTH: &str = "les_deux";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub deepgram_api_key: String,
    pub deepgram_model: String,
    pub language: String,
    pub keyterms: Vec<String>,
    pub detect_questions: bool,
    pub answer_my_questions: bool,
    pub suggest_answers: bool,
    pub answer_source: String,
    pub context_dirs: Vec<String>,
    pub mic_device: Option<String>,
    pub loopback_device: Option<String>,
    pub theme: String,
    pub ollama_model: String,
    /// true : modèle choisi selon la mémoire vidéo du PC
    pub ollama_model_auto: bool,
    pub ollama_host: String,
    pub ollama_num_ctx: u32,
    pub auto_gain: bool,
    pub voice_gate: bool,
    pub voice_gate_min_rms: f32,
    pub chunk_ms: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            deepgram_api_key: String::new(),
            deepgram_model: "nova-3".into(),
            language: "fr".into(),
            keyterms: vec![],
            detect_questions: true,
            answer_my_questions: true,
            suggest_answers: true,
            answer_source: SOURCE_BOTH.into(),
            context_dirs: vec![],
            mic_device: None,
            loopback_device: None,
            theme: "system".into(),
            ollama_model: "mistral-nemo:12b".into(),
            ollama_model_auto: true,
            ollama_host: "http://127.0.0.1:11434".into(),
            ollama_num_ctx: 4096,
            auto_gain: true,
            voice_gate: true,
            voice_gate_min_rms: 150.0,
            chunk_ms: 100,
        }
    }
}

pub fn app_dir() -> PathBuf {
    let dir = dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("BetterScribere");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn settings_path() -> PathBuf {
    app_dir().join("settings.json")
}

/// Dossier « contexte » par défaut, toujours lu en plus des dossiers choisis.
pub fn default_context_dir() -> PathBuf {
    let dir = app_dir().join("contexte");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

impl Settings {
    pub fn load() -> Self {
        let path = settings_path();
        let mut s = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Settings>(&t).ok())
            .unwrap_or_else(|| {
                let mut s = Settings::default();
                import_python_version(&mut s);
                s
            });
        s.normalize();
        if !path.exists() {
            let _ = s.save();
        }
        s
    }

    pub fn save(&self) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).unwrap_or_default();
        std::fs::write(settings_path(), text)
    }

    pub fn normalize(&mut self) {
        if ![SOURCE_FILES, SOURCE_AI, SOURCE_BOTH].contains(&self.answer_source.as_str()) {
            self.answer_source = SOURCE_BOTH.into();
        }
        if !["system", "dark", "light"].contains(&self.theme.as_str()) {
            self.theme = "system".into();
        }
        self.chunk_ms = self.chunk_ms.clamp(20, 500);
        if self.ollama_num_ctx < 1024 {
            self.ollama_num_ctx = 4096;
        }
    }

    pub fn context_folders(&self) -> Vec<PathBuf> {
        let mut v = vec![default_context_dir()];
        v.extend(self.context_dirs.iter().map(PathBuf::from));
        v
    }

    /// Taille maximale du contexte de fichiers, adaptée à la mémoire du modèle local.
    pub fn context_max_chars(&self) -> usize {
        (self.ollama_num_ctx.saturating_sub(1500) as usize) * 3
    }
}

/// Reprend la clé Deepgram (.env) et les réglages (settings.json) de la version Python,
/// cherchés dans les dossiers parents de l'exécutable et du dossier courant.
fn import_python_version(s: &mut Settings) {
    let mut roots: Vec<PathBuf> = vec![];
    if let Ok(exe) = std::env::current_exe() {
        roots.extend(exe.ancestors().skip(1).take(6).map(Path::to_path_buf));
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.extend(cwd.ancestors().take(4).map(Path::to_path_buf));
    }
    for root in roots {
        let env = root.join(".env");
        let Ok(text) = std::fs::read_to_string(&env) else { continue };
        if !root.join("app").join("main.py").exists() {
            continue;
        }
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim().trim_matches('"').to_string();
            match k.trim() {
                "DEEPGRAM_API_KEY" if !v.is_empty() => s.deepgram_api_key = v,
                "OLLAMA_MODEL" if !v.is_empty() => {
                    s.ollama_model = v;
                    s.ollama_model_auto = false; // choisi à la main dans la version Python
                }
                "DEEPGRAM_MODEL" if !v.is_empty() => s.deepgram_model = v,
                "KEYTERMS" if !v.is_empty() => {
                    s.keyterms = v.split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()
                }
                _ => {}
            }
        }
        if let Ok(t) = std::fs::read_to_string(root.join("settings.json")) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
                let b = |k: &str, d: bool| v.get(k).and_then(|x| x.as_bool()).unwrap_or(d);
                s.detect_questions = b("detect_questions", s.detect_questions);
                s.answer_my_questions = b("answer_my_questions", s.answer_my_questions);
                s.suggest_answers = b("suggest_answers", s.suggest_answers);
                if let Some(x) = v.get("answer_source").and_then(|x| x.as_str()) {
                    s.answer_source = x.into();
                }
                if let Some(x) = v.get("theme").and_then(|x| x.as_str()) {
                    s.theme = x.into();
                }
                if let Some(arr) = v.get("context_dirs").and_then(|x| x.as_array()) {
                    s.context_dirs = arr.iter().filter_map(|d| d.as_str().map(String::from)).collect();
                }
                s.mic_device = v.get("mic_device").and_then(|x| x.as_str()).map(String::from);
                s.loopback_device = v.get("loopback_device").and_then(|x| x.as_str()).map(String::from);
            }
        }
        log::info!("Réglages repris de la version Python : {}", root.display());
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valeurs_invalides_corrigees() {
        let mut s = Settings { answer_source: "x".into(), theme: "fluo".into(), chunk_ms: 1, ..Default::default() };
        s.normalize();
        assert_eq!((s.answer_source.as_str(), s.theme.as_str(), s.chunk_ms), (SOURCE_BOTH, "system", 20));
    }

    #[test]
    fn champs_manquants_prennent_la_valeur_par_defaut() {
        let s: Settings = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(s.theme, "dark");
        assert_eq!(s.ollama_model, "mistral-nemo:12b");
        assert!(s.voice_gate);
    }
}
