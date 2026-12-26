use crate::domain::{MAX_PROVIDER_GPUS, Resources};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PURPOSE: &str = "provider-capacity-v1";
pub const ENDPOINT: &str = "/v1/node/capacity";
pub const REJECTED_PURPOSE: &str = "supervisor-capacity-rejected-v1";

/// Candidate hardware only. Runtime qualification, exclusive access and
/// operator approval of the physical UUID remain separate requirements.
pub fn owner_gpu_capability(model: &str, vram_bytes: u64) -> Option<(i64, i64)> {
    owner_gpu_spec(model, vram_bytes).map(|(_, cc)| cc)
}

/// Nominal board size for retry matching, distinct from measured usable VRAM.
pub fn owner_gpu_spec(model: &str, vram_bytes: u64) -> Option<(u32, (i64, i64))> {
    use crate::gpu_tariff::NvidiaBoard;
    let ada = NvidiaBoard::Rtx4070Ti.spec();
    let blackwell = NvidiaBoard::Rtx5070Ti.spec();
    // Leave room for driver-reserved memory in the reported total.
    let (nominal_gib, minimum_gib, capability) = match model {
        "NVIDIA L4" => (24, 20, (8, 9)),
        name if name == ada.model => (ada.vram_gib, ada.vram_gib - 1, (8, 9)),
        name if name == blackwell.model => (blackwell.vram_gib, blackwell.vram_gib - 1, (12, 0)),
        _ => return None,
    };
    (vram_bytes >= u64::from(minimum_gib) << 30).then_some((nominal_gib, capability))
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Challenge {
    pub node: Uuid,
    pub nonce: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuKind {
    Whole,
    Partitioned,
    Virtual,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetectedGpu {
    pub uuid: String,
    pub model: String,
    pub vram_bytes: u64,
    pub kind: GpuKind,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub node: Uuid,
    pub nonce: Uuid,
    pub boot: Uuid,
    pub arch: String,
    pub host_fingerprint: String,
    pub offered: Resources,
    pub detected: Resources,
    pub selected_gpus: Vec<String>,
    pub detected_gpus: Vec<DetectedGpu>,
}

impl Report {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.boot.is_nil()
                && matches!(self.arch.as_str(), "aarch64" | "x86_64")
                && self.host_fingerprint.len() == 64
                && self
                    .host_fingerprint
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "unsupported capacity report"
        );
        ensure!(
            [&self.offered, &self.detected].into_iter().all(|limits| {
                limits.gpus == 0
                    && limits.cpu_millis <= 256_000
                    && limits.ram_mib <= 4_194_304
                    && limits.scratch_mib <= 4_194_304
            }),
            "unsupported CPU capacity limits"
        );
        let gpu_id = |id: &str| {
            id.strip_prefix("GPU-")
                .or_else(|| id.strip_prefix("MIG-"))
                .and_then(|id| {
                    Uuid::parse_str(id)
                        .ok()
                        .filter(|uuid| !uuid.is_nil() && uuid.to_string() == id)
                })
                .is_some()
        };
        ensure!(
            self.selected_gpus.len() <= usize::from(MAX_PROVIDER_GPUS)
                && self.detected_gpus.len() <= usize::from(MAX_PROVIDER_GPUS)
                && self.selected_gpus.iter().all(|id| gpu_id(id))
                && self.detected_gpus.iter().all(|device| {
                    gpu_id(&device.uuid)
                        && !device.model.is_empty()
                        && device.model.len() <= 128
                        && !device.model.chars().any(char::is_control)
                        && (1..=(1 << 40)).contains(&device.vram_bytes)
                }),
            "invalid GPU inventory"
        );
        let mut unique = std::collections::BTreeSet::new();
        ensure!(
            self.detected_gpus
                .iter()
                .all(|gpu| unique.insert(&gpu.uuid)),
            "duplicate GPU inventory"
        );
        unique.clear();
        ensure!(
            self.selected_gpus.iter().all(|id| unique.insert(id)),
            "duplicate GPU offer"
        );
        Ok(())
    }

    pub fn cpu_matches(&self) -> bool {
        self.offered.valid() && self.offered.fits(&self.detected)
    }

    pub fn whole_gpu(&self, uuid: &str, min_vram_bytes: u64) -> Option<&DetectedGpu> {
        if !uuid.starts_with("GPU-") || !self.selected_gpus.iter().any(|id| id == uuid) {
            return None;
        }
        self.detected_gpus.iter().find(|gpu| {
            gpu.uuid == uuid && gpu.kind == GpuKind::Whole && gpu.vram_bytes >= min_vram_bytes
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_gpu_candidates_require_exact_model_and_memory() {
        for (name, gib, capability) in [
            ("NVIDIA L4", 20, (8, 9)),
            ("NVIDIA GeForce RTX 4070 Ti", 11, (8, 9)),
            ("NVIDIA GeForce RTX 5070 Ti", 15, (12, 0)),
        ] {
            assert_eq!(owner_gpu_capability(name, gib << 30), Some(capability));
            assert_eq!(owner_gpu_capability(name, (gib << 30) - 1), None);
            assert_eq!(
                owner_gpu_capability(&format!("{name} Laptop"), 32 << 30),
                None
            );
        }
    }

    #[test]
    fn selected_device_must_be_whole_and_fit_vram() {
        let id = "GPU-75e54073-d8fa-4b2e-9242-b6b43a47e211".to_owned();
        let resources = Resources {
            cpu_millis: 500,
            ram_mib: 256,
            scratch_mib: 8,
            gpus: 0,
        };
        let gib = 1024 * 1024 * 1024;
        let mut report = Report {
            node: Uuid::new_v4(),
            nonce: Uuid::new_v4(),
            boot: Uuid::new_v4(),
            arch: "x86_64".into(),
            host_fingerprint: "a".repeat(64),
            offered: resources.clone(),
            detected: resources,
            selected_gpus: vec![id.clone()],
            detected_gpus: vec![DetectedGpu {
                uuid: id.clone(),
                model: "Synthetic device".into(),
                vram_bytes: 16 * gib,
                kind: GpuKind::Whole,
            }],
        };
        assert!(report.validate().is_ok());
        assert!(report.whole_gpu(&id, 24 * gib).is_none());
        assert!(report.whole_gpu(&id, 16 * gib).is_some());
        report.detected_gpus[0].kind = GpuKind::Partitioned;
        assert!(report.whole_gpu(&id, 1).is_none());
    }
}
