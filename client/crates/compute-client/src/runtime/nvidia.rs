//! Native GPU extension for owner work and opt-in verified vector results.
//! No general device, runtime, environment or mount options cross the wire.
use super::{
    CPU_RUNTIME, Capacity, Config, Docker, Host, Manifest, Policy, RuntimeIssue, trusted,
    verify_binary,
};
use crate::gpu;
use anyhow::{Context, Result, ensure};
use bollard::models::{DeviceRequest, SystemInfo};
use compute_protocol::domain::{Kind, Quote, digest};
use compute_protocol::gpu_memory::{DEFAULT_VRAM_REQUIREMENT_MIB, start_vram_mib};
use compute_protocol::wire::{GPU_MAX_SECONDS, GPU_PROFILE, gpu_uuid};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const NAME: &str = "compute-pool-nvidia";
const ARGS: [&str; 3] = ["--platform=systrap", "--network=none", "--nvproxy"];
const CDI_DIR: &str = "/etc/compute-pool/cdi";
const EVIDENCE: &str = "/etc/compute-pool/nvidia-qualification";

fn evidence_path(uuid: &str) -> Result<PathBuf> {
    ensure!(gpu_uuid(uuid), "invalid qualification UUID");
    Ok(Path::new(EVIDENCE).join(format!("{uuid}.json")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Qualification {
    profile: String,
    runtime: String,
    engine: String,
    boot: String,
    uuid: String,
    driver: String,
    cdi_sha256: String,
    #[serde(default)]
    shared: bool,
    images: BTreeMap<String, String>,
}

pub(super) struct Device {
    qualification_sha256: String,
    uuid: String,
    driver: String,
    shared: bool,
    minimum_free_mib: u32,
}

impl Device {
    pub(super) fn configure(&self, cfg: &mut Config<String>) -> Result<()> {
        ensure!(gpu_uuid(&self.uuid), "invalid GPU device");
        let host = cfg.host_config.as_mut().context("missing sandbox")?;
        host.runtime = Some(NAME.into());
        host.device_requests = Some(vec![DeviceRequest {
            driver: Some("cdi".into()),
            device_ids: Some(vec![format!("nvidia.com/gpu={}", self.uuid)]),
            ..Default::default()
        }]);
        cfg.env
            .get_or_insert_default()
            .push(format!("POOL_GPU_UUID={}", self.uuid));
        Ok(())
    }

    pub(super) fn reserve(&self) -> Result<gpu::Reservation> {
        let guard = gpu::Reservation::acquire(
            &self.uuid,
            &self.driver,
            self.shared,
            self.minimum_free_mib,
        )?;
        // Requalification takes the same UUID lock. Never launch on a
        // previously read approval that was withdrawn while we waited.
        verify_binary(&evidence_path(&self.uuid)?, &self.qualification_sha256)?;
        Ok(guard)
    }
}

pub(super) fn selected(p: &Policy) -> bool {
    p.profiles.contains(GPU_PROFILE) && p.limits.gpus > 0 && !p.gpu_uuids.is_empty()
}

fn check_engine(info: &SystemInfo, cfg: &serde_json::Value) -> Result<()> {
    let runtime = info
        .runtimes
        .as_ref()
        .and_then(|r| r.get(NAME))
        .context("NVIDIA runtime unavailable")?;
    ensure!(
        runtime.path.as_deref() == Some(CPU_RUNTIME)
            && runtime
                .runtime_args
                .as_deref()
                .is_some_and(|args| args == ARGS)
            && cfg["runtimes"][NAME]["path"] == CPU_RUNTIME
            && cfg["runtimes"][NAME]["runtimeArgs"] == serde_json::json!(ARGS)
            && info
                .cdi_spec_dirs
                .as_deref()
                .is_some_and(|dirs| dirs == [CDI_DIR])
            && cfg["cdi-spec-dirs"] == serde_json::json!([CDI_DIR]),
        "NVIDIA runtime configuration drift"
    );
    Ok(())
}

async fn qualified_engine(engine: &Docker, p: &Policy) -> Result<SystemInfo> {
    ensure!(
        selected(p)
            && cfg!(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_env = "gnu"
            )),
        "native NVIDIA profile required"
    );
    let info = engine.info().await?;
    let daemon = Path::new("/etc/docker/daemon.json");
    trusted(daemon)?;
    check_engine(&info, &crate::net::load(daemon)?)?;
    Ok(info)
}

fn qualification(
    host: &Host,
    info: &SystemInfo,
    p: &Policy,
    uuid: &str,
) -> Result<(Qualification, String)> {
    ensure!(p.gpu_uuids.contains(uuid), "GPU not selected");
    let path = evidence_path(uuid)?;
    trusted(&path)?;
    let bytes = crate::net::bounded_file(&path)?;
    let q: Qualification = serde_json::from_slice(&bytes)?;
    ensure!(
        q.profile == GPU_PROFILE
            && q.runtime == host.runtime_sha256
            && Some(q.engine.as_str()) == info.server_version.as_deref()
            && q.boot == fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim()
            && q.uuid == uuid
            && !q.images.is_empty(),
        "GPU qualification missing or stale"
    );
    let dir = Path::new(CDI_DIR);
    trusted(dir)?;
    ensure!(fs::read_dir(dir)?.count() == 1, "unexpected CDI inventory");
    verify_binary(&dir.join("nvidia.yaml"), &q.cdi_sha256)?;
    Ok((q, digest(&bytes)))
}

// The poll has one workload list. Only offer cards that cover every
// selected GPU template. A separate exact digest check runs at launch.
fn covers_jobs(templates: &BTreeSet<String>, images: &BTreeSet<String>, q: &Qualification) -> bool {
    let mut selected = false;
    for kind in [Kind::VectorAdd, Kind::Embeddings] {
        if templates
            .iter()
            .any(|t| t.split_once('/').is_some_and(|(id, _)| id == kind.id()))
        {
            if !q
                .images
                .get(kind.id())
                .is_some_and(|image| images.contains(image))
            {
                return false;
            }
            selected = true;
        }
    }
    selected
}

fn idle_devices(
    candidates: Vec<Qualification>,
    ready: impl Fn(&str, bool) -> Result<(String, u32)>,
) -> BTreeMap<String, u32> {
    candidates
        .into_iter()
        .filter_map(|q| {
            let (driver, free_mib) = ready(&q.uuid, q.shared).ok()?;
            (driver == q.driver).then_some((q.uuid, free_mib))
        })
        .collect()
}

pub(super) async fn advertise(
    host: &Host,
    engine: &Docker,
    p: &Policy,
    capacity: &mut Capacity,
) -> Result<()> {
    let info = qualified_engine(engine, p)
        .await
        .context(RuntimeIssue::Qualification)?;
    let candidates = p
        .gpu_uuids
        .iter()
        .filter_map(|uuid| {
            let (q, _) = qualification(host, &info, p, uuid).ok()?;
            covers_jobs(&p.templates, &p.images, &q).then_some(q)
        })
        .collect();
    let idle = tokio::task::spawn_blocking(move || idle_devices(candidates, gpu::ready)).await?;
    if idle.is_empty() {
        ensure!(
            p.profiles.contains("runsc-cpu-v1"),
            "no eligible NVIDIA device"
        );
        return Ok(());
    }
    capacity.limits.gpus = p.limits.gpus.min(u8::try_from(idle.len())?);
    capacity.gpu_uuids = idle.keys().cloned().collect();
    capacity.gpu_free_mib = idle;
    capacity.profiles.push(GPU_PROFILE.into());
    Ok(())
}

// The same UUID, driver, image and sandbox checks apply to both funding modes.
// Only vector results can be replayed exactly by the recipient. Device-wide
// utilization never authorizes paid execution.
fn allows_tariff(p: &Policy, tenant: Uuid, kind: Kind, quote: &Quote) -> bool {
    quote.valid(true)
        && quote.gpu_board.is_none()
        && quote.gpu_overflow.is_none()
        && p.assets.contains(&quote.asset)
        && if tenant == p.owner {
            quote.asset == "owner"
        } else {
            kind == Kind::VectorAdd
                && quote.is_gpu_result()
                && p.accepts_result_gpu()
                && p.organizations.contains(&tenant)
        }
}

pub(super) async fn assignment(
    host: &Host,
    engine: &Docker,
    p: &Policy,
    m: &Manifest,
    input: &[u8],
) -> Result<Device> {
    ensure!(
        allows_tariff(p, m.tenant, m.template.kind, &m.quote)
            && m.isolation == GPU_PROFILE
            && m.resources.gpus == 1
            && m.timeout_s <= GPU_MAX_SECONDS
            && input.len() <= 32768,
        "unsupported GPU assignment"
    );
    let [uuid] = m.gpu_uuids.as_slice() else {
        anyhow::bail!("exactly one physical GPU required")
    };
    let info = qualified_engine(engine, p).await?;
    let (q, qualification_sha256) = qualification(host, &info, p, uuid)?;
    ensure!(
        q.images.get(m.template.kind.id()) == Some(&m.template.image),
        "GPU device or workload differs from local qualification"
    );
    Ok(Device {
        qualification_sha256,
        uuid: q.uuid,
        driver: q.driver,
        shared: q.shared,
        minimum_free_mib: start_vram_mib(m.gpu_vram_mib.unwrap_or(DEFAULT_VRAM_REQUIREMENT_MIB)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::models::HostConfig;
    use serde_json::json;

    #[test]
    fn credit_gpu_requires_local_opt_in_and_a_replayable_result() -> Result<()> {
        let owner = Uuid::new_v4();
        let customer = Uuid::new_v4();
        let mut policy: Policy = serde_json::from_value(json!({
            "revision":1,"owner":owner,"organizations":[owner,customer],
            "pools":["private"],"templates":["vector-add/1","embeddings/1"],
            "images":[],"profiles":[GPU_PROFILE],"gpu_uuids":[],
            "limits":{"cpu_millis":1000,"ram_mib":4096,"scratch_mib":256,"gpus":1},
            "concurrency":1,"max_seconds":90,"timezone":"UTC","windows":[],
            "finish_before_close":false,"assets":["owner","contribution"],
            "min_cpu_rate":0,"min_gpu_rate":0,"paused":false
        }))?;
        let mut quote: Quote = serde_json::from_value(json!({
            "asset":"contribution","meter":"gpu-result-v1",
            "cpu_rate":0,"gpu_rate":0,"budget":1_000_000
        }))?;
        let kind = Kind::VectorAdd;
        assert!(!allows_tariff(&policy, customer, kind, &quote));
        policy.paid_gpu_results = true;
        assert!(allows_tariff(&policy, customer, kind, &quote));
        assert!(!allows_tariff(&policy, owner, kind, &quote));
        assert!(!allows_tariff(&policy, Uuid::new_v4(), kind, &quote));
        assert!(!allows_tariff(&policy, customer, Kind::Embeddings, &quote));
        policy.min_gpu_rate = 1;
        assert!(!allows_tariff(&policy, customer, kind, &quote));
        policy.min_gpu_rate = 0;
        quote.gpu_rate = 1;
        assert!(!allows_tariff(&policy, customer, kind, &quote));
        quote.meter = "cpu+gpu-active-v1".into();
        assert!(!allows_tariff(&policy, customer, kind, &quote));
        quote.asset = "owner".into();
        quote.gpu_rate = 0;
        quote.budget = 0;
        assert!(allows_tariff(&policy, owner, kind, &quote));
        assert!(!allows_tariff(&policy, customer, kind, &quote));
        Ok(())
    }

    #[test]
    fn per_device_evidence_and_busy_state_are_independent() -> Result<()> {
        let first = "GPU-00000000-0000-4000-8000-000000000001";
        let second = "GPU-00000000-0000-4000-8000-000000000002";
        assert_ne!(evidence_path(first)?, evidence_path(second)?);
        assert!(evidence_path("GPU-../other").is_err());
        let card = |id: &str| Qualification {
            profile: GPU_PROFILE.into(),
            runtime: "runtime".into(),
            engine: "engine".into(),
            boot: "boot".into(),
            uuid: id.into(),
            driver: "driver".into(),
            cdi_sha256: "cdi".into(),
            shared: id == second,
            images: BTreeMap::from([("vector-add".into(), "approved".into())]),
        };
        let both = || vec![card(first), card(second)];
        assert_eq!(
            idle_devices(both(), |_, _| Ok(("driver".into(), 12 * 1024))),
            BTreeMap::from([(first.into(), 12 * 1024), (second.into(), 12 * 1024)])
        );
        let available = idle_devices(both(), |id, shared| {
            assert_eq!(shared, id == second);
            ensure!(id != first, "reserved");
            Ok(("driver".into(), 8 * 1024))
        });
        assert_eq!(available, BTreeMap::from([(second.into(), 8 * 1024)]));
        assert!(idle_devices(both(), |_, _| Ok(("different".into(), 0))).is_empty());
        let mut templates = BTreeSet::from(["vector-add/1".into()]);
        let images = BTreeSet::from(["approved".into()]);
        assert!(covers_jobs(&templates, &images, &card(first)));
        assert!(!covers_jobs(&templates, &BTreeSet::new(), &card(first)));
        templates.insert("embeddings/1".into());
        assert!(!covers_jobs(&templates, &images, &card(first)));
        Ok(())
    }

    #[test]
    fn rejects_weaker_runtime_and_unreviewed_cdi_paths() -> Result<()> {
        let runtime = json!({"path":CPU_RUNTIME,"runtimeArgs":ARGS});
        let cfg = json!({"runtimes":{(NAME):runtime},"cdi-spec-dirs":[CDI_DIR]});
        let mut info = json!({"Runtimes":{(NAME):runtime},"CDISpecDirs":[CDI_DIR]});
        let valid = serde_json::from_value(info.clone())?;
        check_engine(&valid, &cfg)?;
        let mut drift = info.clone();
        drift["CDISpecDirs"] = json!([CDI_DIR, "/var/run/cdi"]);
        assert!(check_engine(&serde_json::from_value(drift)?, &cfg).is_err());
        let mut altered = cfg.clone();
        altered["cdi-spec-dirs"] = json!([CDI_DIR, "/var/run/cdi"]);
        assert!(check_engine(&valid, &altered).is_err());
        for flags in [
            json!(["--nvproxy"]),
            json!([
                "--platform=systrap",
                "--network=none",
                "--nvproxy",
                "--nvproxy-allow-unsupported-driver"
            ]),
        ] {
            info["Runtimes"][NAME]["runtimeArgs"] = flags;
            assert!(check_engine(&serde_json::from_value(info.clone())?, &cfg).is_err());
        }
        Ok(())
    }

    #[test]
    fn sends_only_one_cdi_uuid_without_host_devices_or_mounts() -> Result<()> {
        let mut cfg = Config {
            host_config: Some(HostConfig::default()),
            ..Default::default()
        };
        let mut device = Device {
            qualification_sha256: String::new(),
            uuid: "all".into(),
            driver: "test".into(),
            shared: false,
            minimum_free_mib: 0,
        };
        assert!(device.configure(&mut cfg).is_err());
        device.uuid = "GPU-75e54073-d8fa-4b2e-9242-b6b43a47e211".into();
        device.configure(&mut cfg)?;
        let hc = cfg.host_config.unwrap();
        assert_eq!(hc.runtime.as_deref(), Some(NAME));
        assert!(hc.devices.is_none() && hc.mounts.is_none() && hc.binds.is_none());
        let requests = hc.device_requests.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].driver.as_deref(), Some("cdi"));
        assert_eq!(
            requests[0].device_ids,
            Some(vec![format!("nvidia.com/gpu={}", device.uuid)])
        );
        Ok(())
    }
}
