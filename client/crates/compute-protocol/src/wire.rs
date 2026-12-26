use crate::{
    crypto::Envelope,
    domain::{Manifest, Policy, Resources},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enroll {
    pub csr: String,
    pub version: u16,
}
#[derive(Serialize, Deserialize)]
pub struct Identity {
    pub node: Uuid,
    pub certificate: String,
    pub dispatch_public: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capacity {
    pub arch: String,
    pub limits: Resources,
    pub gpu_uuids: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub gpu_free_mib: std::collections::BTreeMap<String, u32>,
    pub profiles: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    pub protocol: u16,
    pub policy: Policy,
    pub capacity: Capacity,
}

/// Optional description of a closed admission gate, carried in the poll query
/// so the strict poll body also works with older coordinators.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AdmissionBlock {
    LowDisk,
    LocalPause,
    LocalRecovery,
    LocalStop,
    RuntimeUnavailable,
    WorkerLimit,
}

impl AdmissionBlock {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LowDisk => "low_disk",
            Self::LocalPause => "local_pause",
            Self::LocalRecovery => "local_recovery",
            Self::LocalStop => "local_stop",
            Self::RuntimeUnavailable => "runtime_unavailable",
            Self::WorkerLimit => "worker_limit",
        }
    }
}
pub const ADMISSION_CLOSED_ENDPOINT: &str = "/v1/node/admission-closed";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdmissionClosed {
    pub protocol: u16,
    pub block: AdmissionBlock,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dispatch {
    pub manifest: Envelope,
    pub review: Envelope,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    pub attempt: Uuid,
    pub fence: i64,
    pub cpu_us: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuReading>,
    pub boot_id: Uuid,
    pub cgroup: String,
    pub output_sha256: String,
    pub output_bytes: u32,
}

pub const GPU_PROFILE: &str = "runsc-nvidia-v1";
pub const GPU_MAX_SECONDS: u32 = 180;

pub fn gpu_uuid(id: &str) -> bool {
    id.strip_prefix("GPU-")
        .is_some_and(|s| Uuid::parse_str(s).is_ok_and(|u| !u.is_nil() && u.to_string() == s))
}

/// Contiguous monotonic intervals from started_ms. Missing NVML samples
/// occupy their full interval but contribute neither coverage nor activity.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuInterval {
    pub us: i64,
    pub pct: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuReading {
    pub uuid: String,
    pub started_ms: i64,
    pub allocated_us: i64,
    pub covered_us: i64,
    pub active_pct_us: i64,
    pub intervals: Vec<GpuInterval>,
}

impl GpuReading {
    fn validate_samples(&self, timeout_s: u32) -> anyhow::Result<()> {
        anyhow::ensure!(
            (1..=GPU_MAX_SECONDS).contains(&timeout_s)
                && (1..=240).contains(&self.intervals.len())
                && (1..=i64::from(timeout_s) * 1_000_000).contains(&self.allocated_us),
            "GPU measurement outside execution budget"
        );
        let mut usage = crate::usage::GpuUsage::default();
        for sample in &self.intervals {
            anyhow::ensure!(
                sample.pct.is_none() || sample.us <= 2_000_000,
                "GPU telemetry gap counted as activity"
            );
            usage.add(sample.us, sample.pct)?;
        }
        anyhow::ensure!(
            self.allocated_us == usage.allocated_us
                && self.covered_us == usage.covered_us
                && i128::from(self.active_pct_us) == usage.active_pct_us,
            "GPU totals disagree with signed intervals"
        );
        Ok(())
    }
}

impl Finish {
    /// A CPU receipt must never stand in for a GPU receipt, or vice versa.
    pub fn validate_gpu(&self, m: &Manifest) -> anyhow::Result<()> {
        if !m.template.kind.gpu() {
            anyhow::ensure!(
                self.gpu.is_none() && m.resources.gpus == 0 && m.gpu_uuids.is_empty(),
                "GPU data on CPU job"
            );
            return Ok(());
        }
        let g = self
            .gpu
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing GPU reading"))?;
        g.validate_samples(m.timeout_s)?;
        anyhow::ensure!(
            m.isolation == GPU_PROFILE
                && m.resources.gpus == 1
                && (m.quote.asset == "owner" || m.result_tariff())
                && m.quote.valid(true)
                && m.quote.gpu_board.is_none()
                && self.cpu_us >= 0
                && gpu_uuid(&g.uuid)
                && m.gpu_uuids.as_slice() == std::slice::from_ref(&g.uuid)
                && g.started_ms >= m.issued.timestamp_millis()
                && g.started_ms
                    .checked_add(g.allocated_us / 1000)
                    .is_some_and(|end| end <= m.expires.timestamp_millis()),
            "GPU receipt outside dispatch scope"
        );
        Ok(())
    }
}

#[cfg(test)]
mod gpu_tests {
    use super::*;

    #[test]
    fn replay_gpu_coverage_without_filling_gaps() {
        let mut r = GpuReading {
            uuid: "GPU-75e54073-d8fa-4b2e-9242-b6b43a47e211".into(),
            started_ms: 1,
            allocated_us: 5_000_000,
            covered_us: 2_000_000,
            active_pct_us: 53_000_000,
            intervals: vec![
                GpuInterval {
                    us: 1_000_000,
                    pct: Some(53),
                },
                GpuInterval {
                    us: 3_000_000,
                    pct: None,
                },
                GpuInterval {
                    us: 1_000_000,
                    pct: Some(0),
                },
            ],
        };
        assert!(gpu_uuid(&r.uuid));
        assert!(!gpu_uuid("GPU-all"));
        assert!(!gpu_uuid("GPU-00000000-0000-0000-0000-000000000000"));
        r.validate_samples(5).unwrap();
        assert!(r.validate_samples(4).is_err());
        r.intervals[1].pct = Some(0);
        r.covered_us = r.allocated_us;
        assert!(r.validate_samples(5).is_err());
        r.intervals[1].pct = None;
        assert!(r.validate_samples(5).is_err());
        r.covered_us = 2_000_000;
        r.active_pct_us += 1;
        assert!(r.validate_samples(5).is_err());
    }
}

/// Optional authenticated worker metadata, carried separately from the execution proof.
pub const RESULT_STORED_AT_HEADER: &str = "x-compute-result-stored-at-ms";
pub const RESULT_LOSS_PURPOSE: &str = "supervisor-result-lost-v1";
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionRecord {
    pub manifest_sha256: String,
    pub finish: Finish,
}

/// Signed by the coordinator after validating the accepted CPU receipt and its hold.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CpuSettlement {
    pub manifest_sha256: String,
    pub provider: Uuid,
    pub cpu_us: i64,
    pub carry_in: i64,
    pub carry_out: i64,
    pub charge: i64,
}

#[derive(Serialize, Deserialize)]
pub struct Launch {
    pub manifest: Manifest,
    pub input_sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Renewal {
    pub node: Uuid,
    pub attempt: Uuid,
    pub fence: i64,
    pub until: crate::clock::UtcInstant,
}

/// Cancellation uses a distinct signed purpose from a launch. A stopped
/// receipt identifies the exact immutable dispatch reconciled by the supervisor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminationRecord {
    pub node: Uuid,
    pub attempt: Uuid,
    pub fence: i64,
    pub manifest_sha256: String,
}
impl TerminationRecord {
    pub fn for_manifest(m: &Manifest) -> anyhow::Result<Self> {
        Ok(Self {
            node: m.node,
            attempt: m.attempt,
            fence: m.fence,
            manifest_sha256: crate::domain::digest(&serde_jcs::to_vec(m)?),
        })
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeLease {
    pub attempt: Uuid,
    pub state: String,
    pub stop: Option<crate::crypto::Envelope>,
}
