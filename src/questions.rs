//! Repérer les questions posées pendant l'appel : filtre local instantané, puis
//! confirmation et reformulation par l'IA locale.

use crate::llm::Ollama;
use crate::transcript::Turn;
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

const CONTEXT_TURNS: usize = 12;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn interrogative() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)\b(",
            r"est-ce qu(e|')|qu'est-ce|comment|pourquoi|combien|quel|quelle|quels|quelles|lequel|laquelle",
            r"|où|quand|qui|quoi",
            r"|pouvez-vous|pourriez-vous|pourrais-tu|peux-tu|tu peux|vous pouvez|vous pourriez",
            r"|savez-vous|sais-tu|avez-vous|as-tu|êtes-vous|es-tu|connaissez-vous",
            r"|dites-moi|dis-moi|expliquez|explique|précisez|rappelez-moi",
            r"|j'aimerais savoir|je voudrais savoir|je me demandais|une question",
            r"|c'est possible|est-il possible|y a-t-il|il y a moyen",
            r")\b"
        ))
        .unwrap()
    })
}

/// Filtre large : mieux vaut un faux positif (l'IA tranchera) qu'une question ratée.
pub fn looks_like_question(text: &str) -> bool {
    text.contains('?') || interrogative().is_match(text)
}

pub const SYSTEM_PROMPT: &str = "Tu assistes en direct une personne pendant un appel Microsoft Teams en français.
Tu reçois la transcription automatique des dernières répliques, puis la nouvelle réplique à analyser.
La transcription peut contenir des erreurs de reconnaissance vocale.

Ta tâche : dire si la nouvelle réplique contient une ou plusieurs vraies questions ou demandes
auxquelles la personne assistée pourrait devoir répondre.

- Compte comme question : une interrogation directe, une demande d'information ou d'explication,
  une demande formulée à l'affirmative (« j'aimerais savoir… », « dites-moi… »).
- Ignore : les questions rhétoriques, les formules de politesse (« ça va ? », « vous m'entendez ? »),
  les questions déjà listées comme détectées, et les simples acquiescements.
- Reformule chaque question pour qu'elle se comprenne seule, sans le reste de l'appel : remplace
  les pronoms par ce qu'ils désignent et corrige les erreurs de transcription évidentes.
- S'il n'y a aucune question, renvoie une liste vide.";

pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {"questions": {"type": "array", "items": {
            "type": "object",
            "properties": {"question": {"type": "string"}, "original": {"type": "string"}},
            "required": ["question", "original"], "additionalProperties": false}}},
        "required": ["questions"], "additionalProperties": false
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct DetectedQuestion {
    pub id: u64,
    pub question: String,
    pub original: String,
    pub speaker: String,
    pub at: u64, // secondes depuis 1970
    pub source: String,
}

pub fn build_user_message(turn: &Turn, history: &[Turn], already: &[String]) -> String {
    let start = history.len().saturating_sub(CONTEXT_TURNS);
    let lines: Vec<String> = history[start..].iter().map(|t| format!("{} : {}", t.speaker, t.text)).collect();
    let context = if lines.is_empty() { "(début de l'appel)".to_string() } else { lines.join("\n") };
    let s = already.len().saturating_sub(10);
    let done = if already.is_empty() { "(aucune)".to_string() } else { already[s..].iter().map(|q| format!("- {q}")).collect::<Vec<_>>().join("\n") };
    format!(
        "<contexte>\n{context}\n</contexte>\n\n<questions_deja_detectees>\n{done}\n</questions_deja_detectees>\n\n<nouvelle_replique locuteur=\"{}\">\n{}\n</nouvelle_replique>",
        turn.speaker, turn.text
    )
}

/// Extrait les nouvelles questions de la réponse JSON de l'IA.
pub fn parse_questions(result: &Value, turn: &Turn, already: &mut Vec<String>, source: &str) -> Vec<DetectedQuestion> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut out = vec![];
    for q in result.get("questions").and_then(|q| q.as_array()).into_iter().flatten() {
        let question = q.get("question").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if question.is_empty() || already.contains(&question) {
            continue;
        }
        already.push(question.clone());
        out.push(DetectedQuestion {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            question,
            original: q.get("original").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
            speaker: turn.speaker.clone(),
            at: now,
            source: source.to_string(),
        });
    }
    out
}

pub async fn detect(llm: &Ollama, turn: &Turn, history: &[Turn], already: &mut Vec<String>, source: &str) -> anyhow::Result<Vec<DetectedQuestion>> {
    if !looks_like_question(&turn.text) {
        return Ok(vec![]);
    }
    let result = llm.complete_json(SYSTEM_PROMPT, &build_user_message(turn, history, already), &schema()).await?;
    Ok(parse_questions(&result, turn, already, source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtre_local() {
        assert!(looks_like_question("Est-ce qu'on peut décaler la réunion"));
        assert!(looks_like_question("ok ?"));
        assert!(looks_like_question("dites-moi le délai"));
        assert!(!looks_like_question("Merci, à demain."));
        assert!(!looks_like_question("Le quelconque problème")); // « quel » dans un mot
    }

    #[test]
    fn nouvelles_questions_sans_doublon() {
        let turn = Turn { speaker: "Interlocuteur".into(), text: "c'est quoi le délai ?".into() };
        let mut already = vec!["Quel est le délai de livraison ?".to_string()];
        let v = json!({"questions": [
            {"question": "Quel est le délai de livraison ?", "original": "x"},
            {"question": "Quel est le prix ?", "original": "c'est quoi le prix"}]});
        let out = parse_questions(&v, &turn, &mut already, "ia");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].question, "Quel est le prix ?");
        assert_eq!(already.len(), 2);
    }
}
