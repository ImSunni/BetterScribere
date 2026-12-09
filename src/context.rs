//! Contexte optionnel des réponses : documents, notes et code des dossiers choisis.

use std::io::Read;
use std::path::{Path, PathBuf};

const DOCS: &[&str] = &["txt", "md", "pdf", "docx"];
const CODE: &[&str] = &[
    "py", "ipynb", "json", "csv", "yaml", "yml", "toml", "js", "ts", "java", "c", "h", "cpp", "hpp", "cs", "go", "rs",
    "sql", "html", "css", "tex", "dot", "gml", "graphml",
];
const SKIP_DIRS: &[&str] = &[".git", ".venv", "venv", "env", "__pycache__", "node_modules", ".idea", ".vscode",
    ".ipynb_checkpoints", "build", "dist", "target"];
pub const MAX_FILE_CHARS: usize = 8000;

#[derive(Clone, Default, Debug)]
pub struct ContextBundle {
    pub text: String,
    pub files: Vec<String>,
    pub truncated: bool,
}

impl ContextBundle {
    pub fn summary(&self) -> String {
        if self.files.is_empty() {
            return "contexte : aucun document (connaissances générales)".into();
        }
        let s = format!("contexte : {} fichier(s)", self.files.len());
        if self.truncated { s + " (tronqué, trop long)" } else { s }
    }
}

fn read_notebook(text: &str) -> String {
    let Ok(nb) = serde_json::from_str::<serde_json::Value>(text) else { return String::new() };
    let mut cells = vec![];
    for cell in nb.get("cells").and_then(|c| c.as_array()).into_iter().flatten() {
        let src: String = match cell.get("source") {
            Some(serde_json::Value::Array(a)) => a.iter().filter_map(|l| l.as_str()).collect(),
            Some(serde_json::Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        if !src.trim().is_empty() {
            let kind = cell.get("cell_type").and_then(|k| k.as_str()).unwrap_or("code");
            cells.push(format!("# [{kind}]\n{src}"));
        }
    }
    cells.join("\n\n")
}

/// Texte d'un .docx : paragraphes de word/document.xml.
fn read_docx(path: &Path) -> anyhow::Result<String> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    let mut xml = String::new();
    zip.by_name("word/document.xml")?.read_to_string(&mut xml)?;
    let mut out = String::new();
    for para in xml.split("</w:p>") {
        let mut line = String::new();
        let mut rest = para;
        while let Some(start) = rest.find("<w:t") {
            rest = &rest[start..];
            let Some(gt) = rest.find('>') else { break };
            let after = &rest[gt + 1..];
            let Some(end) = after.find("</w:t>") else { break };
            if !rest[..gt].ends_with('/') {
                line.push_str(&after[..end]);
            }
            rest = &after[end..];
        }
        if !line.is_empty() {
            out.push_str(&line.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'"));
            out.push('\n');
        }
    }
    Ok(out)
}

fn read_file(path: &Path) -> anyhow::Result<String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    Ok(match ext.as_str() {
        "pdf" => pdf_extract::extract_text(path)?,
        "docx" => read_docx(path)?,
        "ipynb" => read_notebook(&String::from_utf8_lossy(&std::fs::read(path)?)),
        _ => String::from_utf8_lossy(&std::fs::read(path)?).into_owned(),
    })
}

fn supported(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    (DOCS.contains(&ext.as_str()) || CODE.contains(&ext.as_str())) && !name.starts_with("~$")
}

pub fn load(folders: &[PathBuf], max_chars: usize) -> ContextBundle {
    let mut bundle = ContextBundle::default();
    let mut parts = vec![];
    for folder in folders {
        if !folder.is_dir() {
            continue;
        }
        let label = folder.file_name().and_then(|n| n.to_str()).unwrap_or("dossier").to_string();
        let mut files: Vec<PathBuf> = walkdir::WalkDir::new(folder)
            .into_iter()
            .filter_entry(|e| {
                let n = e.file_name().to_str().unwrap_or("");
                e.depth() == 0 || !(e.file_type().is_dir() && (SKIP_DIRS.contains(&n) || n.starts_with('.')))
            })
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file() && supported(e.path()))
            .map(|e| e.into_path())
            .collect();
        files.sort();
        for path in files {
            let text = match read_file(&path) {
                Ok(t) => t.trim().to_string(),
                Err(e) => {
                    log::warn!("Lecture impossible de {} : {e}", path.display());
                    continue;
                }
            };
            if text.is_empty() {
                continue;
            }
            let mut text: String = text;
            if text.chars().count() > MAX_FILE_CHARS {
                text = text.chars().take(MAX_FILE_CHARS).collect::<String>() + "\n… (fichier tronqué)";
                bundle.truncated = true;
            }
            let rel = path.strip_prefix(folder).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let name = format!("{label}/{rel}");
            parts.push(format!("<fichier nom=\"{name}\">\n{text}\n</fichier>"));
            bundle.files.push(name);
        }
    }
    let full = parts.join("\n\n");
    if full.chars().count() > max_chars {
        bundle.text = full.chars().take(max_chars).collect();
        bundle.truncated = true;
    } else {
        bundle.text = full;
    }
    bundle
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit_code_et_notebook_sans_les_dossiers_ignores() {
        let dir = std::env::temp_dir().join(format!("bs-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("graphes/.venv")).unwrap();
        std::fs::create_dir_all(dir.join("graphes/src")).unwrap();
        std::fs::write(dir.join("graphes/src/bfs.py"), "def bfs(g, s):\n    pass").unwrap();
        std::fs::write(dir.join("graphes/.venv/lib.py"), "ignoré").unwrap();
        std::fs::write(dir.join("graphes/tp.ipynb"), r#"{"cells":[{"cell_type":"code","source":["import networkx as nx"],"outputs":[{"text":"SORTIE"}]}]}"#).unwrap();
        std::fs::write(dir.join("graphes/image.png"), "x").unwrap();
        let b = load(&[dir.join("graphes")], 100_000);
        assert_eq!(b.files, vec!["graphes/src/bfs.py", "graphes/tp.ipynb"]);
        assert!(b.text.contains("def bfs") && b.text.contains("networkx") && !b.text.contains("SORTIE"));
        let short = load(&[dir.join("graphes")], 20);
        assert!(short.truncated && short.text.chars().count() == 20);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
