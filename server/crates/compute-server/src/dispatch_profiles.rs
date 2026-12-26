use crate::App;
use anyhow::{Result, ensure};
use compute_protocol::{
    domain::{Confidentiality, ExecutionAssurance, JobDef, Kind, Manifest, PaidCpuMeter, Quote},
    wire::{Capacity, GPU_MAX_SECONDS, GPU_PROFILE, Poll, gpu_uuid},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, str::FromStr, sync::Arc};
use uuid::Uuid;

pub(crate) const CPU_PROFILE: &str = "runsc-cpu-v1";

/// Operator configuration is independent of the provider's signed inventory.
#[derive(Clone, Debug)]
pub(crate) struct OwnerGpu {
    node: Uuid,
    gpu: String,
}

impl FromStr for OwnerGpu {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        const INVALID: &str = "expected a canonical node UUID followed by =GPU-UUID";
        let (id, gpu) = value.split_once('=').ok_or(INVALID)?;
        let node = Uuid::parse_str(id).map_err(|_| INVALID)?;
        if node.is_nil() || node.to_string() != id || !gpu_uuid(gpu) {
            return Err(INVALID);
        }
        Ok(Self {
            node,
            gpu: gpu.into(),
        })
    }
}

#[derive(Clone, Default)]
pub(crate) struct OwnerGpus(Arc<BTreeMap<String, Uuid>>);

impl OwnerGpus {
    pub(crate) fn new(entries: Vec<OwnerGpu>) -> Result<Self> {
        let mut pairs = BTreeMap::new();
        for entry in entries {
            ensure!(
                pairs.insert(entry.gpu, entry.node).is_none(),
                "duplicate owner GPU"
            );
        }
        Ok(Self(Arc::new(pairs)))
    }

    fn permits(&self, node: Uuid, id: &str) -> bool {
        self.0.get(id) == Some(&node)
    }
}

pub(crate) fn gpu_results_enabled(app: &App) -> bool {
    app.contribution_credits && app.gpu_results && !app.owner_gpus.0.is_empty()
}

// Legacy synthetic fixtures still exercise unrelated owner-job code paths.
// Production never enables them, including in private pools.
pub(crate) fn legacy_fixture(_app: &App) -> bool {
    #[cfg(test)]
    {
        _app.exchange_fixture
    }
    #[cfg(not(test))]
    {
        false
    }
}

// The fixed result tariff does not authorize selling GPU utilization.
fn gpu_terms(
    app: &App,
    profile: &str,
    count: u8,
    seconds: u32,
    quote: &Quote,
    template: (&str, u32),
) -> bool {
    profile == GPU_PROFILE
        && count == 1
        && (1..=GPU_MAX_SECONDS).contains(&seconds)
        && quote.gpu_board.is_none()
        && quote.valid(true)
        && (quote.asset == "owner"
            || (gpu_results_enabled(app)
                && quote.is_gpu_result()
                && template == (Kind::VectorAdd.id(), 1)))
}

pub(crate) fn qualified(app: &App, job: &JobDef) -> bool {
    (job.isolation == CPU_PROFILE && job.resources.gpus == 0)
        || (!app.owner_gpus.0.is_empty()
            && job.retries <= 2
            && (!job.quote.is_gpu_result()
                || (job.retries == 0
                    && job.confidentiality == Confidentiality::RecipientEncrypted
                    && job.execution_assurance == ExecutionAssurance::VerifiedResult))
            && gpu_terms(
                app,
                &job.isolation,
                job.resources.gpus,
                job.timeout_s,
                &job.quote,
                (&job.template, job.template_version),
            ))
}

pub(crate) fn permits_manifest(app: &App, m: &Manifest) -> bool {
    gpu_terms(
        app,
        &m.isolation,
        m.resources.gpus,
        m.timeout_s,
        &m.quote,
        (m.template.kind.id(), m.template.version),
    ) && m.template.kind.gpu()
        && (!m.quote.is_gpu_result() || m.result_tariff())
        && matches!(m.gpu_uuids.as_slice(), [id] if app.owner_gpus.permits(m.node, id))
}

pub(crate) fn valid_inventory(app: &App, node: Uuid, capacity: &Capacity) -> bool {
    if capacity.limits.gpus == 0 {
        return capacity.profiles == [CPU_PROFILE]
            && capacity.gpu_uuids.is_empty()
            && capacity.gpu_free_mib.is_empty();
    }
    capacity.arch == "x86_64"
        && usize::from(capacity.limits.gpus) <= capacity.gpu_uuids.len()
        && (capacity.profiles == [CPU_PROFILE, GPU_PROFILE] || capacity.profiles == [GPU_PROFILE])
        && (1..=32).contains(&capacity.gpu_uuids.len())
        && capacity.gpu_free_mib.iter().all(|(id, mib)| {
            capacity.gpu_uuids.contains(id)
                && *mib <= compute_protocol::gpu_memory::MAX_VRAM_REQUIREMENT_MIB
        })
        && capacity.gpu_uuids.iter().enumerate().all(|(i, id)| {
            app.owner_gpus.permits(node, id) && !capacity.gpu_uuids[..i].contains(id)
        })
}

pub(crate) fn funding_available(app: &crate::App, asset: &str) -> bool {
    if legacy_fixture(app) {
        return matches!(asset, "owner" | "contribution" | "purchased-usd");
    }
    live_cpu_assets(app).contains(&asset)
}

pub(crate) fn live_cpu_assets(app: &crate::App) -> &'static [&'static str] {
    if app.contribution_credits {
        &["contribution"]
    } else {
        &[]
    }
}

pub(crate) fn offers_credit_cpu(poll: &Poll) -> bool {
    poll.policy.paid_cpu_meter == PaidCpuMeter::JobMinimum
        && poll.policy.accepts_contribution_cpu()
        && poll.policy.profiles.contains(CPU_PROFILE)
        && poll
            .capacity
            .profiles
            .iter()
            .any(|profile| profile == CPU_PROFILE)
}

pub(crate) fn offers_credit_work(app: &App, poll: &Poll) -> bool {
    offers_credit_cpu(poll)
        || (gpu_results_enabled(app)
            && poll.policy.accepts_result_gpu()
            && poll.policy.profiles.contains(GPU_PROFILE)
            && poll
                .capacity
                .profiles
                .iter()
                .any(|profile| profile == GPU_PROFILE)
            && poll.capacity.limits.gpus > 0)
}

pub(crate) fn node_funding_available(app: &crate::App, asset: &str, same_owner: bool) -> bool {
    if legacy_fixture(app) && asset == "owner" {
        return same_owner;
    }
    live_cpu_assets(app).contains(&asset) && !same_owner
}

pub(crate) fn report(app: &crate::App) -> Value {
    let gpu_results = gpu_results_enabled(app);
    let mut gpu_assets = Vec::new();
    if gpu_results {
        gpu_assets.push("contribution");
    }
    json!({
        (CPU_PROFILE): {
            "qualified": true,
            "funding_assets": live_cpu_assets(app),
        },
        (GPU_PROFILE): {
            "qualified": gpu_results,
            "funding_assets": gpu_assets,
            "gpu_results": gpu_results,
            "max_seconds": GPU_MAX_SECONDS,
            "max_retries": 2,
            "reason": if gpu_results {
                "Credits require an opted-in provider and a verified vector-add/1 result. GPU activity billing is unavailable."
            } else {
                "Owner jobs require a qualified NVIDIA sandbox, an approved GPU identity and usage meter."
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_gpu_config_pins_a_physical_uuid_to_one_node() {
        let node = Uuid::new_v4();
        let other = Uuid::new_v4();
        let uuid = format!("GPU-{}", Uuid::new_v4());
        let pair: OwnerGpu = format!("{node}={uuid}").parse().unwrap();
        let second: OwnerGpu = format!("{other}={uuid}").parse().unwrap();
        assert!(OwnerGpus::new(vec![pair.clone(), second]).is_err());
        assert!(!OwnerGpus::default().permits(node, &uuid));
        let enabled = OwnerGpus::new(vec![pair]).unwrap();
        assert!(enabled.permits(node, &uuid));
        assert!(!enabled.permits(other, &uuid));
        for invalid in ["all", "*", "0", "GPU-0", "MIG-1", "GPU-"] {
            assert!(format!("{node}={invalid}").parse::<OwnerGpu>().is_err());
        }
        assert!(
            format!("{}={uuid}", Uuid::nil())
                .parse::<OwnerGpu>()
                .is_err()
        );
    }
}
