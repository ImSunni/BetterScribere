//! Traitement du son, sans dépendance au matériel : mono, gain automatique,
//! porte de silence (économie de crédits Deepgram).

use std::collections::VecDeque;

/// Morceau audio prêt à envoyer : PCM i16 little-endian mono.
pub type Chunk = Vec<u8>;

/// Moyenne des canaux actifs (en 7.1, souvent 2 seulement portent du son).
pub fn to_mono(frames: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return frames.to_vec();
    }
    let n = frames.len() / channels;
    let mut active = vec![false; channels];
    for f in frames.chunks_exact(channels) {
        for (c, s) in f.iter().enumerate() {
            if *s != 0.0 {
                active[c] = true;
            }
        }
    }
    let count = active.iter().filter(|a| **a).count();
    if count == 0 {
        return vec![0.0; n];
    }
    frames
        .chunks_exact(channels)
        .map(|f| f.iter().zip(&active).filter(|(_, a)| **a).map(|(s, _)| *s).sum::<f32>() / count as f32)
        .collect()
}

pub fn to_i16_bytes(samples: &[f32]) -> Chunk {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

pub fn rms_i16(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|s| (s * 32767.0).powi(2)).sum();
    (sum / samples.len() as f32).sqrt()
}

/// Gain automatique : remonte une voix trop faible vers un niveau constant.
pub struct AutoGain {
    gain: f32,
}

impl AutoGain {
    const TARGET_RMS: f32 = 3000.0;
    const NOISE_FLOOR: f32 = 150.0;
    const MAX_GAIN: f32 = 8.0;
    const SMOOTHING: f32 = 0.1;

    pub fn new() -> Self {
        Self { gain: 1.0 }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        let rms = rms_i16(samples);
        if rms > Self::NOISE_FLOOR {
            let wanted = (Self::TARGET_RMS / rms).clamp(1.0, Self::MAX_GAIN);
            self.gain += (wanted - self.gain) * Self::SMOOTHING;
        }
        if self.gain > 1.01 {
            for s in samples.iter_mut() {
                *s = (*s * self.gain).clamp(-1.0, 1.0);
            }
        }
    }
}

/// Porte de silence : n'envoie à Deepgram (facturé à la durée d'audio) que les moments
/// où quelqu'un parle, avec un peu d'audio avant et après chaque prise de parole.
pub struct VoiceGate {
    min_rms: f32,
    ratio: f32,
    noise: f32,
    preroll: VecDeque<Vec<f32>>,
    preroll_max: usize,
    hangover: usize,
    remaining: usize,
    pub sent: u64,
    pub total: u64,
}

impl VoiceGate {
    pub fn new(chunk_ms: u32, min_rms: f32) -> Self {
        Self::with(chunk_ms, min_rms, 400, 1500)
    }

    pub fn with(chunk_ms: u32, min_rms: f32, preroll_ms: u32, hangover_ms: u32) -> Self {
        let ratio = 3.0;
        Self {
            min_rms,
            ratio,
            noise: min_rms / ratio,
            preroll: VecDeque::new(),
            preroll_max: (preroll_ms / chunk_ms).max(1) as usize,
            hangover: (hangover_ms / chunk_ms).max(1) as usize,
            remaining: 0,
            sent: 0,
            total: 0,
        }
    }

    fn threshold(&self) -> f32 {
        self.min_rms.max(self.noise * self.ratio)
    }

    /// Renvoie les morceaux à envoyer maintenant (vide : on garde pour nous).
    pub fn process(&mut self, chunk: Vec<f32>) -> Vec<Vec<f32>> {
        self.total += 1;
        let level = rms_i16(&chunk);
        let voice = level >= self.threshold();
        // bruit de fond suivi par son minimum : descend vite, monte très lentement
        if level < self.noise {
            self.noise += (level - self.noise) * 0.2;
        } else {
            self.noise = level.min(self.noise * 1.003);
        }
        let out = if voice {
            let mut out: Vec<Vec<f32>> = if self.remaining == 0 { self.preroll.drain(..).collect() } else { vec![] };
            self.preroll.clear();
            out.push(chunk);
            self.remaining = self.hangover;
            out
        } else if self.remaining > 0 {
            self.remaining -= 1;
            vec![chunk]
        } else {
            self.preroll.push_back(chunk);
            while self.preroll.len() > self.preroll_max {
                self.preroll.pop_front();
            }
            vec![]
        };
        self.sent += out.len() as u64;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(level: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| (i as f32 / 5.0).sin() * level / 32767.0).collect()
    }

    #[test]
    fn mono_ignore_les_canaux_muets() {
        // 4 canaux, seuls les 2 premiers portent du son
        let frames = [0.5, 0.3, 0.0, 0.0, 0.1, 0.1, 0.0, 0.0];
        assert_eq!(to_mono(&frames, 4), vec![0.4, 0.1]);
    }

    #[test]
    fn porte_n_envoie_que_la_parole() {
        let mut g = VoiceGate::with(100, 150.0, 300, 500);
        for _ in 0..50 {
            assert!(g.process(vec![0.0; 4800]).is_empty());
        }
        let out = g.process(tone(5000.0, 4800));
        assert_eq!(out.len(), 4); // 300 ms d'avant + la voix
        let tail: Vec<usize> = (0..8).map(|_| g.process(vec![0.0; 4800]).len()).collect();
        assert_eq!(tail, vec![1, 1, 1, 1, 1, 0, 0, 0]);
    }

    #[test]
    fn porte_apprend_le_bruit_de_fond() {
        let mut g = VoiceGate::new(100, 150.0);
        let noise = tone(600.0, 4800);
        for _ in 0..900 {
            g.process(noise.clone());
        }
        assert!(g.process(noise.clone()).is_empty());
        assert!(!g.process(tone(8000.0, 4800)).is_empty());
    }

    #[test]
    fn gain_remonte_une_voix_faible() {
        let mut g = AutoGain::new();
        let mut last = 0.0;
        for _ in 0..60 {
            let mut s = tone(500.0, 4800);
            g.process(&mut s);
            last = rms_i16(&s);
        }
        assert!(last > 1500.0);
    }
}
