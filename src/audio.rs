//! Capture audio Windows : micro (« Moi ») et son du PC en loopback WASAPI
//! (« Interlocuteur »). Chaque flux est converti en PCM 16 bits mono à sa
//! fréquence native, amplifié si besoin, puis filtré par la porte de silence.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use std::sync::mpsc as std_mpsc;
use tokio::sync::mpsc;

use crate::dsp::{to_i16_bytes, to_mono, AutoGain, VoiceGate};

pub const MIC: &str = "Moi";
pub const LOOPBACK: &str = "Interlocuteur";

pub use crate::dsp::Chunk;

#[derive(Clone, Debug, serde::Serialize)]
pub struct DeviceLists {
    pub mics: Vec<String>,
    pub outputs: Vec<String>,
}

fn host() -> cpal::Host {
    cpal::default_host() // WASAPI sous Windows
}

pub fn list_devices() -> DeviceLists {
    let h = host();
    let names = |it: Result<_, _>| -> Vec<String> {
        let mut v: Vec<String> = match it {
            Ok(devs) => Iterator::map(devs, |d: cpal::Device| d.name().unwrap_or_default())
                .filter(|n: &String| !n.is_empty())
                .collect(),
            Err(_) => vec![],
        };
        v.dedup();
        v
    };
    DeviceLists { mics: names(h.input_devices()), outputs: names(h.output_devices()) }
}

fn find(devices: impl Iterator<Item = cpal::Device>, wanted: &str) -> Option<cpal::Device> {
    let w = wanted.to_lowercase();
    devices.into_iter().find(|d| d.name().map(|n| n.to_lowercase().contains(&w)).unwrap_or(false))
}

/// Description d'un flux ouvert, pour Deepgram.
#[derive(Clone, Debug)]
pub struct OpenedStream {
    pub speaker: &'static str,
    pub device: String,
    pub sample_rate: u32,
}

/// Traitement d'un flux : découpe en morceaux de chunk_ms, mono, gain, porte.
struct Processor {
    channels: usize,
    chunk_len: usize,
    buf: Vec<f32>,
    gain: Option<AutoGain>,
    gate: Option<VoiceGate>,
    tx: mpsc::Sender<Chunk>,
    stats: std::sync::Arc<std::sync::Mutex<(u64, u64)>>,
}

impl Processor {
    fn push(&mut self, data: &[f32]) {
        let mono = to_mono(data, self.channels);
        self.buf.extend_from_slice(&mono);
        while self.buf.len() >= self.chunk_len {
            let chunk: Vec<f32> = self.buf.drain(..self.chunk_len).collect();
            let ready = match &mut self.gate {
                Some(g) => {
                    let r = g.process(chunk);
                    if let Ok(mut s) = self.stats.lock() {
                        *s = (g.sent, g.total);
                    }
                    r
                }
                None => vec![chunk],
            };
            for mut c in ready {
                if let Some(g) = &mut self.gain {
                    g.process(&mut c);
                }
                // si le réseau prend du retard, on jette plutôt que d'accumuler
                let _ = self.tx.try_send(to_i16_bytes(&c));
            }
        }
    }
}

pub struct CaptureOptions {
    pub chunk_ms: u32,
    pub auto_gain: bool,
    pub voice_gate: bool,
    pub gate_min_rms: f32,
}

/// Les flux cpal ne se partagent pas entre threads : ils vivent dans un thread dédié,
/// arrêté en lâchant `stop`.
pub struct Capture {
    stop: Option<std_mpsc::Sender<()>>,
    pub stats: Vec<std::sync::Arc<std::sync::Mutex<(u64, u64)>>>,
}

impl Capture {
    pub fn saved_ratio(&self) -> Option<f64> {
        let (mut sent, mut total) = (0u64, 0u64);
        for s in &self.stats {
            if let Ok(v) = s.lock() {
                sent += v.0;
                total += v.1;
            }
        }
        (total > 0).then(|| 1.0 - sent as f64 / total as f64)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.take();
    }
}

fn build_stream(
    device: &cpal::Device,
    loopback: bool,
    opts: &CaptureOptions,
    tx: mpsc::Sender<Chunk>,
    stats: std::sync::Arc<std::sync::Mutex<(u64, u64)>>,
) -> anyhow::Result<(Stream, u32)> {
    // loopback WASAPI : on ouvre un flux d'entrée sur le périphérique de sortie
    let supported = if loopback { device.default_output_config()? } else { device.default_input_config()? };
    let format = supported.sample_format();
    let config: StreamConfig = supported.config();
    let rate = config.sample_rate.0;
    let mut p = Processor {
        channels: config.channels as usize,
        chunk_len: (rate * opts.chunk_ms / 1000).max(1) as usize,
        buf: vec![],
        gain: opts.auto_gain.then(AutoGain::new),
        gate: opts.voice_gate.then(|| VoiceGate::new(opts.chunk_ms, opts.gate_min_rms)),
        tx,
        stats,
    };
    let err = |e| log::error!("Flux audio : {e}");
    let stream = match format {
        SampleFormat::F32 => device.build_input_stream(&config, move |d: &[f32], _: &_| p.push(d), err, None)?,
        SampleFormat::I16 => device.build_input_stream(
            &config,
            move |d: &[i16], _: &_| {
                let f: Vec<f32> = d.iter().map(|s| *s as f32 / 32768.0).collect();
                p.push(&f)
            },
            err,
            None,
        )?,
        SampleFormat::I32 => device.build_input_stream(
            &config,
            move |d: &[i32], _: &_| {
                let f: Vec<f32> = d.iter().map(|s| *s as f32 / 2147483648.0).collect();
                p.push(&f)
            },
            err,
            None,
        )?,
        other => anyhow::bail!("format audio non géré : {other:?}"),
    };
    Ok((stream, rate))
}

/// Ouvre micro + loopback. Un périphérique choisi mais introuvable (débranché) est
/// remplacé par celui par défaut de Windows.
pub fn start_capture(
    mic_name: Option<String>,
    out_name: Option<String>,
    opts: CaptureOptions,
    mic_tx: mpsc::Sender<Chunk>,
    out_tx: mpsc::Sender<Chunk>,
) -> anyhow::Result<(Capture, Vec<OpenedStream>)> {
    let (ready_tx, ready_rx) = std_mpsc::channel::<anyhow::Result<Vec<OpenedStream>>>();
    let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
    let stats = vec![Default::default(), Default::default()];
    let thread_stats: Vec<std::sync::Arc<std::sync::Mutex<(u64, u64)>>> = stats.to_vec();
    std::thread::spawn(move || {
        let open = || -> anyhow::Result<(Vec<Stream>, Vec<OpenedStream>)> {
            let h = host();
            let mic = mic_name
                .as_deref()
                .and_then(|n| find(h.input_devices().ok()?, n))
                .or_else(|| h.default_input_device())
                .ok_or_else(|| anyhow::anyhow!("aucun micro trouvé"))?;
            let out = out_name
                .as_deref()
                .and_then(|n| find(h.output_devices().ok()?, n))
                .or_else(|| h.default_output_device())
                .ok_or_else(|| anyhow::anyhow!("aucune sortie audio trouvée"))?;
            let (s1, r1) = build_stream(&mic, false, &opts, mic_tx, thread_stats[0].clone())?;
            let (s2, r2) = build_stream(&out, true, &opts, out_tx, thread_stats[1].clone())?;
            s1.play()?;
            s2.play()?;
            let info = vec![
                OpenedStream { speaker: MIC, device: mic.name().unwrap_or_default(), sample_rate: r1 },
                OpenedStream { speaker: LOOPBACK, device: out.name().unwrap_or_default(), sample_rate: r2 },
            ];
            Ok((vec![s1, s2], info))
        };
        match open() {
            Ok((streams, info)) => {
                let _ = ready_tx.send(Ok(info));
                let _ = stop_rx.recv(); // attend la fin (Capture lâchée)
                drop(streams);
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
        }
    });
    let info = ready_rx.recv().map_err(|_| anyhow::anyhow!("thread audio arrêté"))??;
    Ok((Capture { stop: Some(stop_tx), stats }, info))
}

