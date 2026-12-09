//! Réponse suggérée pour chaque question détectée.

use crate::questions::DetectedQuestion;
use crate::transcript::Turn;

const HISTORY_TURNS: usize = 16;

pub const SYSTEM_PROMPT: &str = "Tu assistes en direct une personne qui est en appel Microsoft Teams (« Moi » dans la transcription).
Une question vient d'être posée. Réponds en français, selon qui l'a posée :
- posée par l'interlocuteur : rédige ce que la personne assistée pourrait lui répondre ;
- posée par la personne assistée elle-même (« Moi ») : donne-lui directement la réponse à sa question,
  comme une antisèche, pour qu'elle ait l'information sous les yeux.

Format :
- 2 ou 3 puces courtes (une ligne chacune), à lire d'un coup d'œil pendant l'appel.
- Commence directement par la première puce, sans introduction ni conclusion.
- Pour une question de l'interlocuteur, écris du point de vue de la personne assistée (« nous », « je »), prêt à être dit.
- Si la question porte sur du code, tu peux ajouter un extrait très court (5 lignes maximum)
  et citer le fichier ou la fonction concernés.

Sources : suis la consigne donnée dans <consigne_sources>.
- N'invente jamais un chiffre, un prix, une date ou un engagement propre à l'entreprise :
  si l'information manque, propose une formulation prudente (« je vérifie et je reviens vers vous »).";

pub fn source_rule(source: &str) -> &'static str {
    match source {
        "fichiers" => "Réponds uniquement à partir des documents fournis. Si la réponse n'y figure pas, écris seulement : « Pas trouvé dans vos fichiers. »",
        "ia" => "Réponds avec tes connaissances générales (aucun document n'est fourni).",
        _ => "Si les documents fournis couvrent la question, appuie-toi d'abord sur eux. Sinon, utilise tes connaissances générales.",
    }
}

pub fn build_prompt(q: &DetectedQuestion, history: &[Turn], context: &str, source: &str) -> String {
    let start = history.len().saturating_sub(HISTORY_TURNS);
    let lines: Vec<String> = history[start..].iter().map(|t| format!("{} : {}", t.speaker, t.text)).collect();
    let lines = if lines.is_empty() { "(début de l'appel)".to_string() } else { lines.join("\n") };
    let docs = if source == "ia" { "(non utilisés)" } else if context.is_empty() { "(aucun document)" } else { context };
    format!(
        "<consigne_sources>\n{}\n</consigne_sources>\n\n<documents>\n{docs}\n</documents>\n\n<transcription_recente>\n{lines}\n</transcription_recente>\n\n<question posee_par=\"{}\">\n{}\n</question>",
        source_rule(source), q.speaker, q.question
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q() -> DetectedQuestion {
        DetectedQuestion { id: 1, question: "Q ?".into(), original: "q".into(), speaker: "Interlocuteur".into(), at: 0, source: "ia".into() }
    }

    #[test]
    fn source_des_reponses() {
        let ctx = "def bfs(): ...";
        let files = build_prompt(&q(), &[], ctx, "fichiers");
        assert!(files.contains("def bfs") && files.contains("Pas trouvé dans vos fichiers"));
        let ai = build_prompt(&q(), &[], ctx, "ia");
        assert!(!ai.contains("def bfs") && ai.contains("connaissances générales"));
        assert!(build_prompt(&q(), &[], ctx, "les_deux").contains("def bfs"));
    }
}
