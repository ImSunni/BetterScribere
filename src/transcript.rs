//! Assemble les événements de transcription en tours de parole.

use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Turn {
    pub speaker: String,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct TranscriptEvent {
    pub speaker: String,
    pub text: String,
    pub is_final: bool,
    pub end_of_turn: bool,
}

#[derive(Default)]
pub struct TranscriptBuffer {
    pub turns: Vec<Turn>,
    pending: BTreeMap<String, String>,
    interim: BTreeMap<String, String>,
}

impl TranscriptBuffer {
    /// Intègre un événement ; renvoie le tour terminé s'il y en a un.
    pub fn apply(&mut self, ev: &TranscriptEvent) -> Option<Turn> {
        let s = ev.speaker.clone();
        if !ev.text.is_empty() {
            if ev.is_final {
                let p = self.pending.entry(s.clone()).or_default();
                *p = format!("{p} {}", ev.text).trim().to_string();
                self.interim.insert(s.clone(), String::new());
            } else {
                self.interim.insert(s.clone(), ev.text.clone());
            }
        }
        if ev.end_of_turn {
            let text = self.pending.remove(&s).unwrap_or_default().trim().to_string();
            self.interim.remove(&s);
            if !text.is_empty() {
                let turn = Turn { speaker: s, text };
                self.turns.push(turn.clone());
                if self.turns.len() > 500 {
                    self.turns.drain(..100);
                }
                return Some(turn);
            }
        }
        None
    }

    /// Tours en cours (définitif + provisoire), pour l'affichage.
    pub fn live(&self) -> Vec<Turn> {
        let mut speakers: Vec<&String> = self.pending.keys().chain(self.interim.keys()).collect();
        speakers.sort();
        speakers.dedup();
        speakers
            .into_iter()
            .filter_map(|s| {
                let text = format!(
                    "{} {}",
                    self.pending.get(s).map(String::as_str).unwrap_or(""),
                    self.interim.get(s).map(String::as_str).unwrap_or("")
                )
                .trim()
                .to_string();
                (!text.is_empty()).then(|| Turn { speaker: s.clone(), text })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(text: &str, is_final: bool, end: bool) -> TranscriptEvent {
        TranscriptEvent { speaker: "Moi".into(), text: text.into(), is_final, end_of_turn: end }
    }

    #[test]
    fn assemble_un_tour() {
        let mut b = TranscriptBuffer::default();
        assert!(b.apply(&ev("bonjour", false, false)).is_none());
        assert_eq!(b.live()[0].text, "bonjour");
        b.apply(&ev("bonjour à tous", true, false));
        let t = b.apply(&ev("comment ça va ?", true, true)).unwrap();
        assert_eq!(t.text, "bonjour à tous comment ça va ?");
        assert!(b.live().is_empty());
    }
}
