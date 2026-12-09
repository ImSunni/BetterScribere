//! Carte graphique du PC et modèle d'IA adapté à sa mémoire vidéo.

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Gpu {
    pub name: String,
    pub vendor: &'static str, // nvidia, amd, intel, autre
    pub vram_gb: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ModelChoice {
    pub model: &'static str,
    pub label: &'static str,
    pub size_gb: f64,   // téléchargement
    pub min_vram_gb: f64,
}

/// Du plus grand au plus petit : le premier qui tient dans la mémoire vidéo est conseillé.
pub const MODELS: &[ModelChoice] = &[
    ModelChoice { model: "mistral-nemo:12b", label: "Mistral Nemo 12B : le meilleur en français", size_gb: 7.1, min_vram_gb: 10.0 },
    ModelChoice { model: "qwen3:8b", label: "Qwen3 8B : très bon, plus léger", size_gb: 5.2, min_vram_gb: 6.5 },
    ModelChoice { model: "qwen3:4b-instruct", label: "Qwen3 4B : correct, pour 4 à 6 Go", size_gb: 2.5, min_vram_gb: 4.0 },
    ModelChoice { model: "qwen3:1.7b", label: "Qwen3 1.7B : basique, pour petites cartes ou sans carte graphique", size_gb: 1.4, min_vram_gb: 0.0 },
];

pub fn recommend(gpu: Option<&Gpu>) -> &'static ModelChoice {
    let vram = gpu.map(|g| g.vram_gb).unwrap_or(0.0);
    MODELS.iter().find(|m| vram >= m.min_vram_gb).unwrap_or(&MODELS[MODELS.len() - 1])
}

/// La carte graphique avec le plus de mémoire vidéo dédiée (via DXGI, toutes marques).
#[cfg(windows)]
pub fn detect() -> Option<Gpu> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut best: Option<Gpu> = None;
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let len = desc.Description.iter().position(|c| *c == 0).unwrap_or(desc.Description.len());
            let gpu = Gpu {
                name: String::from_utf16_lossy(&desc.Description[..len]),
                vendor: match desc.VendorId {
                    0x10DE => "nvidia",
                    0x1002 => "amd",
                    0x8086 => "intel",
                    _ => "autre",
                },
                vram_gb: desc.DedicatedVideoMemory as f64 / 1_073_741_824.0,
            };
            if best.as_ref().map(|b| gpu.vram_gb > b.vram_gb).unwrap_or(true) {
                best = Some(gpu);
            }
        }
        best
    }
}

#[cfg(not(windows))]
pub fn detect() -> Option<Gpu> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu(vram: f64) -> Gpu {
        Gpu { name: "x".into(), vendor: "nvidia", vram_gb: vram }
    }

    #[test]
    fn modele_selon_la_memoire_video() {
        assert_eq!(recommend(Some(&gpu(11.6))).model, "mistral-nemo:12b"); // RTX 4070
        assert_eq!(recommend(Some(&gpu(8.0))).model, "qwen3:8b");
        assert_eq!(recommend(Some(&gpu(6.0))).model, "qwen3:4b-instruct");
        assert_eq!(recommend(Some(&gpu(2.0))).model, "qwen3:1.7b");
        assert_eq!(recommend(None).model, "qwen3:1.7b");
    }
}
