use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use bollard::{
    Docker,
    container::{
        AttachContainerOptions, Config, CreateContainerOptions, LogOutput, RemoveContainerOptions,
        StartContainerOptions, WaitContainerOptions,
    },
    models::{
        HealthConfig, HostConfig, HostConfigLogConfig as LogConfig, ResourcesUlimits as Ulimit,
    },
};
use compute_protocol::{
    clock::UtcInstant,
    cpu::CpuBandwidth,
    domain::*,
    wire::{Capacity, Finish},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, process::Command};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    pub node: Uuid,
    pub network_uid: u32,
    pub runtime_sha256: String,
    pub sidecar_hashes: std::collections::BTreeMap<String, String>,
    pub policy: PathBuf,
    pub dispatch_public: PathBuf,
    pub publisher_public: PathBuf,
    pub state: PathBuf,
    #[serde(default)]
    pub minimum_free_disk_gib: u32,
}
/// An operator may narrow these dimensions of the root-owned sharing policy.
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SharingSelection {
    pub policy_sha256: String,
    pub limits: Resources,
    pub pools: std::collections::BTreeSet<String>,
    pub templates: std::collections::BTreeSet<String>,
    pub gpu_uuids: std::collections::BTreeSet<String>,
    pub windows: std::collections::BTreeSet<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub window_overrides: Vec<WindowOverride>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub date_exceptions: Vec<DateException>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_workers: Option<CpuWorkers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_free_disk_gib: Option<u32>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SharingUpdate {
    pub expected_revision: String,
    pub selection: SharingSelection,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WindowOverride {
    pub index: usize,
    pub weekdays: BTreeSet<u32>,
    pub clip: WindowClip,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedSharing {
    pub version: Uuid,
    pub selection: SharingSelection,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SharingDocument {
    Saved(SavedSharing),
    Legacy(SharingSelection),
}

pub(crate) struct SharingState {
    pub revision: String,
    pub selection: Result<Option<SharingSelection>>,
}

#[derive(Clone, Copy, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CpuWorkers {
    #[schemars(range(min = 1, max = "MAX_PROVIDER_WORKERS"))]
    pub count: u16,
    pub cpu_millis: u32,
    pub ram_mib: u32,
    pub scratch_mib: u32,
}

impl CpuWorkers {
    fn per_worker(self) -> Resources {
        Resources {
            cpu_millis: self.cpu_millis,
            ram_mib: self.ram_mib,
            scratch_mib: self.scratch_mib,
            gpus: 0,
        }
    }

    fn reserve(self, ceiling: &Resources, concurrency: u16) -> Result<Resources> {
        let per = self.per_worker();
        ensure!(
            (1..=concurrency.min(MAX_PROVIDER_WORKERS)).contains(&self.count) && per.valid(),
            "worker count or per-worker limits exceed local administrator policy"
        );
        let n = u32::from(self.count);
        let totals = Resources {
            cpu_millis: per
                .cpu_millis
                .checked_mul(n)
                .context("CPU worker totals overflow")?,
            ram_mib: per
                .ram_mib
                .checked_mul(n)
                .context("memory worker totals overflow")?,
            scratch_mib: per
                .scratch_mib
                .checked_mul(n)
                .context("scratch worker totals overflow")?,
            gpus: 0,
        };
        ensure!(
            totals.fits(ceiling),
            "workers exceed shared CPU, RAM or scratch limits"
        );
        Ok(totals)
    }
}

impl SharingSelection {
    pub fn apply(self, policy: &mut Policy) -> Result<()> {
        ensure!(
            self.policy_sha256 == digest(&serde_jcs::to_vec(policy)?)
                && self.limits.valid_host()
                && usize::from(self.limits.gpus) <= self.gpu_uuids.len()
                && u16::from(self.limits.gpus) <= policy.concurrency
                && self.limits.fits(&policy.limits)
                && self.pools.is_subset(&policy.pools)
                && self.templates.is_subset(&policy.templates)
                && self.gpu_uuids.is_subset(&policy.gpu_uuids)
                && (self.limits.gpus != 0) != self.gpu_uuids.is_empty()
                && self
                    .windows
                    .iter()
                    .all(|index| *index < policy.windows.len()),
            "sharing selection exceeds the local administrator policy"
        );
        let mut narrowed = BTreeSet::new();
        for restriction in self.window_overrides {
            ensure!(
                self.windows.contains(&restriction.index) && narrowed.insert(restriction.index),
                "each sharing window override needs a unique selected window"
            );
            let window = &mut policy.windows[restriction.index];
            ensure!(
                !restriction.weekdays.is_empty()
                    && restriction
                        .weekdays
                        .iter()
                        .all(|day| window.weekdays.contains(day))
                    && window.allows_clip(&restriction.clip),
                "sharing hours exceed local administrator policy"
            );
            window
                .weekdays
                .retain(|day| restriction.weekdays.contains(day));
            window.clip = Some(restriction.clip);
        }
        ensure!(
            self.date_exceptions.len() <= MAX_PROVIDER_DATE_EXCEPTIONS
                && self.date_exceptions.iter().all(DateException::valid),
            "invalid sharing date exceptions"
        );
        policy.date_exceptions.extend(self.date_exceptions);
        if let Some(workers) = self.cpu_workers {
            ensure!(
                self.gpu_uuids.is_empty(),
                "CPU workers require a CPU-only selection"
            );
            workers.reserve(&self.limits, policy.concurrency)?;
            policy.limits = workers.per_worker();
            policy.concurrency = workers.count;
        } else {
            policy.limits = self.limits;
        }
        policy.pools = self.pools;
        policy.templates = self.templates;
        policy.gpu_uuids = self.gpu_uuids;
        policy.windows = policy
            .windows
            .iter()
            .enumerate()
            .filter(|(index, _)| self.windows.contains(index))
            .map(|(_, window)| window.clone())
            .collect();
        Ok(())
    }
}

impl Host {
    pub fn selection_path(&self) -> PathBuf {
        self.state.join("operator-policy.json")
    }

    pub fn effective_policy(&self) -> Result<Policy> {
        self.effective_sharing().map(|(policy, _, _)| policy)
    }

    pub(crate) fn sharing_state(&self) -> Result<SharingState> {
        let bytes = match crate::net::bounded_file(&self.selection_path()) {
            Ok(bytes) => bytes,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(SharingState {
                    revision: "initial".into(),
                    selection: Ok(None),
                });
            }
            Err(error) => return Err(error),
        };
        let selection = serde_json::from_slice::<SharingDocument>(&bytes)
            .map(|document| {
                Some(match document {
                    SharingDocument::Saved(saved) => saved.selection,
                    SharingDocument::Legacy(selection) => selection,
                })
            })
            .map_err(Into::into);
        Ok(SharingState {
            revision: digest(&bytes),
            selection,
        })
    }

    pub(crate) fn effective_sharing(&self) -> Result<(Policy, Resources, u32)> {
        let policy: Policy = crate::net::load(&self.policy)?;
        let selection = self.sharing_state()?.selection?;
        let minimum = self.disk_minimum(selection.as_ref())?;
        let (policy, shared) = Self::constrain_sharing(policy, selection)?;
        Ok((policy, shared, minimum))
    }

    pub(crate) fn disk_minimum(&self, selection: Option<&SharingSelection>) -> Result<u32> {
        let minimum = selection
            .and_then(|selection| selection.minimum_free_disk_gib)
            .unwrap_or(self.minimum_free_disk_gib);
        ensure!(
            minimum >= self.minimum_free_disk_gib,
            "disk minimum is below host policy"
        );
        Ok(minimum)
    }

    pub(crate) fn check_start_disk(&self, minimum_gib: u32, max_output_bytes: u32) -> Result<()> {
        crate::net::disk_headroom_with_floor(
            &self.state,
            u64::from(max_output_bytes) + 65536,
            minimum_gib,
        )
    }

    pub(crate) fn constrain_sharing(
        mut policy: Policy,
        selection: Option<SharingSelection>,
    ) -> Result<(Policy, Resources)> {
        let mut shared = policy.limits.clone();
        let mut slots_enabled = false;
        if let Some(selection) = selection {
            if let Some(workers) = selection.cpu_workers {
                shared = workers.reserve(&selection.limits, policy.concurrency)?;
                slots_enabled = true;
            } else {
                shared = selection.limits.clone();
            }
            selection.apply(&mut policy)?;
        }
        if !slots_enabled {
            // A legacy list of candidate UUIDs with a limit of one remains
            // single-slot. Only an explicit host limit opens parallel slots.
            ensure!(
                shared.gpus <= MAX_PROVIDER_GPUS
                    && usize::from(shared.gpus) <= policy.gpu_uuids.len()
                    && policy.gpu_uuids.len() <= usize::from(MAX_PROVIDER_GPUS),
                "invalid GPU sharing limits"
            );
            policy.concurrency = policy.concurrency.min(u16::from(shared.gpus.max(1)));
        }
        Ok((policy, shared))
    }
}

pub fn trusted(p: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    ensure!(p.is_absolute(), "absolute administrator path required");
    for part in p.ancestors() {
        let m = fs::symlink_metadata(part)?;
        ensure!(
            !m.is_symlink() && m.uid() == 0 && m.mode() & 0o022 == 0,
            "unsafe ownership or mode on {}",
            part.display()
        );
    }
    Ok(())
}
#[async_trait]
pub trait Inventory {
    async fn inspect(&self) -> Result<Capacity>;
}
#[async_trait]
pub trait Executor {
    async fn execute(&self, m: &Manifest, input: Vec<u8>) -> Result<(Finish, Vec<u8>)>;
}
pub trait UsageMeter {
    fn sample(&self) -> Result<i64>;
}
struct Cpu(PathBuf);
impl UsageMeter for Cpu {
    fn sample(&self) -> Result<i64> {
        let s = fs::read_to_string(self.0.join("cpu.stat"))?;
        let v = s
            .lines()
            .find_map(|l| l.strip_prefix("usage_usec "))
            .context("missing aggregate usage_usec")?
            .parse()?;
        ensure!(v >= 0, "counter reset");
        Ok(v)
    }
}
fn verify_binary(path: &Path, expected: &str) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    use std::sync::{LazyLock, Mutex};
    type Stamp = (u64, u64, u64, i64, i64, String);
    static CACHE: LazyLock<Mutex<HashMap<PathBuf, Stamp>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    trusted(path)?;
    let m = fs::metadata(path)?;
    let stamp = (
        m.dev(),
        m.ino(),
        m.len(),
        m.ctime(),
        m.ctime_nsec(),
        expected.to_owned(),
    );
    let mut cache = CACHE
        .lock()
        .map_err(|_| anyhow::anyhow!("runtime verification cache unavailable"))?;
    if cache.get(path) == Some(&stamp) {
        return Ok(());
    }
    let mut file = fs::File::open(path)?;
    let mut hash = <sha2::Sha256 as sha2::Digest>::new();
    std::io::copy(&mut file, &mut hash)?;
    ensure!(
        hex::encode(sha2::Digest::finalize(hash)) == expected,
        "runtime executable digest mismatch"
    );
    cache.insert(path.to_owned(), stamp);
    Ok(())
}
pub(crate) fn docker() -> Result<Docker> {
    Ok(Docker::connect_with_unix(
        "/var/run/docker.sock",
        10,
        bollard::API_DEFAULT_VERSION,
    )?)
}
fn cg(node: Uuid, id: Uuid, setup: Option<&CgroupSetup>) -> PathBuf {
    let mut name = workload_name(node, id);
    if let Some(setup) = setup {
        name.push('-');
        name.push_str(&setup.nonce.to_string());
    }
    Path::new("/sys/fs/cgroup").join(name)
}
fn control(dir: &Path, file: &str, value: &str) -> Result<()> {
    fs::write(dir.join(file), value)?;
    Ok(())
}
mod nvidia;
mod preflight;
pub use preflight::preflight;

const CPU_SIDECARS: &str = "/usr/local/bin/gvisor-bin";
const CPU_RUNTIME: &str = "/usr/local/bin/compute-pool-runsc";
const CPU_RUNTIME_ARGS: [&str; 2] = ["--platform=systrap", "--network=none"];
static RUNTIME_FILE_CHECK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

fn check_engine_profile(info: &bollard::models::SystemInfo) -> Result<()> {
    check_security(info)?;
    check_active_runtime(info)
}

fn check_security(info: &bollard::models::SystemInfo) -> Result<()> {
    let opts = info.security_options.as_deref().unwrap_or_default();
    ensure!(
        opts.iter().any(|option| option == "name=apparmor")
            && opts
                .iter()
                .map(String::as_str)
                .filter(|option| option.split(',').next() == Some("name=seccomp"))
                .eq(std::iter::once("name=seccomp,profile=builtin")),
        "Docker builtin seccomp and AppArmor required"
    );
    Ok(())
}

fn check_active_runtime(info: &bollard::models::SystemInfo) -> Result<()> {
    let runtime = info
        .runtimes
        .as_ref()
        .and_then(|r| r.get("compute-pool-cpu"))
        .context("CPU runtime missing from running Docker engine")?;
    ensure!(
        runtime.path.as_deref() == Some(CPU_RUNTIME)
            && runtime
                .runtime_args
                .as_deref()
                .is_some_and(|args| args == CPU_RUNTIME_ARGS),
        "running Docker engine CPU runtime differs from qualified profile"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RuntimeIssue {
    UnsupportedHost,
    SharingPolicy,
    EngineUnavailable,
    IsolationProfile,
    RuntimeFiles,
    WorkloadImage,
    Qualification,
    CgroupControllers,
    ResourceInventory,
    TimedOut,
    SkippedStopped,
    Unknown,
}

impl std::fmt::Display for RuntimeIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnsupportedHost => "Linux cgroup v2 host required",
            Self::SharingPolicy => "local sharing configuration could not be verified",
            Self::EngineUnavailable => "local Docker Engine could not be reached",
            Self::IsolationProfile => {
                "CPU sandbox configuration did not match the qualified profile"
            }
            Self::RuntimeFiles => "trusted gVisor runtime files could not be verified",
            Self::WorkloadImage => "approved workload images could not be verified",
            Self::Qualification => "current CPU qualification could not be verified",
            Self::CgroupControllers => "required cgroup controllers could not be verified",
            Self::ResourceInventory => "host resource inventory could not be read",
            Self::TimedOut => "runtime inspection timed out",
            Self::SkippedStopped => "runtime inspection skipped while admission is stopped",
            Self::Unknown => "runtime inspection did not confirm readiness",
        })
    }
}

fn check_docker_isolation(info: &bollard::models::SystemInfo) -> Result<()> {
    check_engine_profile(info)?;
    check_cgroup_driver(info)?;
    check_runtime_config()
}

fn check_cgroup_driver(info: &bollard::models::SystemInfo) -> Result<()> {
    ensure!(
        info.cgroup_version.map(|v| v.to_string()).as_deref() == Some("2")
            && info.cgroup_driver.map(|v| v.to_string()).as_deref() == Some("cgroupfs"),
        "requires Docker cgroupfs v2"
    );
    Ok(())
}

fn check_runtime_config() -> Result<()> {
    let cfg: serde_json::Value = serde_json::from_slice(&fs::read("/etc/docker/daemon.json")?)?;
    let runtime = &cfg["runtimes"]["compute-pool-cpu"];
    ensure!(
        runtime["path"] == CPU_RUNTIME
            && runtime["runtimeArgs"] == serde_json::json!(CPU_RUNTIME_ARGS),
        "runtime profile drift"
    );
    Ok(())
}

impl Host {
    fn check_runtime_files(&self) -> Result<()> {
        let binary = Path::new(CPU_RUNTIME);
        trusted(binary)?;
        verify_binary(binary, &self.runtime_sha256)?;
        let sidecars = Path::new(CPU_SIDECARS);
        trusted(sidecars)?;
        let actual = fs::read_dir(sidecars)?
            .map(|e| e.map(|f| f.file_name().to_string_lossy().into_owned()))
            .collect::<std::io::Result<std::collections::BTreeSet<_>>>()?;
        ensure!(
            actual.contains("gvisor_sentry")
                && actual == self.sidecar_hashes.keys().cloned().collect(),
            "runtime sidecar inventory drift"
        );
        for (name, expected) in &self.sidecar_hashes {
            verify_binary(&sidecars.join(name), expected)?;
        }
        Ok(())
    }

    fn check_cpu_qualification(&self, engine: Option<&str>) -> Result<()> {
        let evidence = Path::new("/etc/compute-pool/cpu-qualification.json");
        trusted(evidence)?;
        let q: serde_json::Value = crate::net::load(evidence)?;
        ensure!(
            q["profile"] == "runsc-cpu-v1"
                && q["runtime"] == self.runtime_sha256
                && q["sidecars"] == serde_json::to_value(&self.sidecar_hashes)?
                && q["boot"] == fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim()
                && q["engine"].as_str() == engine,
            "CPU qualification missing or stale"
        );
        Ok(())
    }
}

fn check_controllers() -> Result<()> {
    let controllers = fs::read_to_string("/sys/fs/cgroup/cgroup.subtree_control")?;
    ensure!(
        ["cpu", "memory", "pids"]
            .iter()
            .all(|req| controllers.split_whitespace().any(|s| s == *req)),
        "required controllers unavailable"
    );
    Ok(())
}

impl Host {
    pub(crate) async fn check_cpu_runtime(&self) -> Result<Docker> {
        ensure!(cfg!(target_os = "linux"), RuntimeIssue::UnsupportedHost);
        let engine = docker().context(RuntimeIssue::EngineUnavailable)?;
        let info = engine
            .info()
            .await
            .context(RuntimeIssue::EngineUnavailable)?;
        check_docker_isolation(&info).context(RuntimeIssue::IsolationProfile)?;
        // Hashing cold runtime files can take longer than a readiness request.
        // Keep the permit in the blocking task so client timeouts cannot pile up checks.
        let permit = RUNTIME_FILE_CHECK.acquire().await?;
        let host = self.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            host.check_runtime_files()
        })
        .await
        .context(RuntimeIssue::RuntimeFiles)?
        .context(RuntimeIssue::RuntimeFiles)?;
        self.check_cpu_qualification(info.server_version.as_deref())
            .context(RuntimeIssue::Qualification)?;
        check_controllers().context(RuntimeIssue::CgroupControllers)?;
        Ok(engine)
    }

    fn inventory_policy(&self) -> Result<(Policy, Resources, u32)> {
        ensure!(cfg!(target_os = "linux"), RuntimeIssue::UnsupportedHost);
        self.effective_sharing()
            .context(RuntimeIssue::SharingPolicy)
    }

    /// Local preflight. Admission and launch repeat the check because free space can change.
    pub async fn doctor(&self) -> Result<Capacity> {
        let (policy, shared, minimum) = self.inventory_policy()?;
        let (_, available) = crate::net::disk_space(&self.state)
            .context("cannot read free space on the supervisor state filesystem")?;
        let required = crate::net::required_free_disk(0, minimum);
        const MIB: u128 = 1 << 20;
        ensure!(
            available >= required,
            "low_disk: {} MiB available, {} MiB required. Free space on the supervisor state filesystem and retry.",
            available / MIB,
            required / MIB
        );
        self.inspect_offer(&policy, shared).await
    }

    /// The coordinator receives one offer for the entire policy. Check that
    /// exact snapshot, including every image it can advertise.
    pub(crate) async fn inspect_offer(
        &self,
        policy: &Policy,
        shared: Resources,
    ) -> Result<Capacity> {
        let (mut capacity, engine) = self.inspect_limits(shared, policy.concurrency).await?;
        if nvidia::selected(policy) {
            nvidia::advertise(self, &engine, policy, &mut capacity).await?;
        }
        check_offer_images(&engine, policy)
            .await
            .context(RuntimeIssue::WorkloadImage)?;
        Ok(capacity)
    }

    async fn inspect_limits(
        &self,
        shared: Resources,
        concurrency: u16,
    ) -> Result<(Capacity, Docker)> {
        let engine = self.check_cpu_runtime().await?;
        let reading =
            crate::capacity::read(&self.state).context(RuntimeIssue::ResourceInventory)?;
        let capacity = Capacity {
            arch: std::env::consts::ARCH.into(),
            limits: reading.cpu_limits(shared, concurrency),
            gpu_uuids: vec![],
            gpu_free_mib: Default::default(),
            profiles: vec!["runsc-cpu-v1".into()],
        };
        Ok((capacity, engine))
    }
}

async fn check_offer_images(engine: &Docker, policy: &Policy) -> Result<()> {
    ensure!(
        !policy.images.is_empty(),
        "Configure at least one approved workload image"
    );
    for (index, reference) in policy.images.iter().enumerate() {
        check_workload_image(engine, reference).await.map_err(|_| anyhow::anyhow!(
                "Workload image {} in sorted policy order is missing or incompatible. Stage the reviewed digest on the supervisor engine and retry doctor.", index + 1
            ))?;
    }
    Ok(())
}

#[async_trait]
impl Inventory for Host {
    async fn inspect(&self) -> Result<Capacity> {
        let (policy, shared, _) = self.inventory_policy()?;
        self.inspect_offer(&policy, shared).await
    }
}

fn owner_id(journal: &Path) -> Result<Uuid> {
    Ok(fs::read_to_string(journal.join("container-owner"))?
        .trim()
        .parse()?)
}

const CGROUP_SETUP: &str = "cgroup-setup.json";
const CGROUP_IDENTITY: &str = "cgroup-identity.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CgroupSetup {
    boot: Uuid,
    nonce: Uuid,
}

impl CgroupSetup {
    fn record(journal: &Path) -> Result<Self> {
        let setup = Self {
            boot: boot_id()?,
            nonce: Uuid::new_v4(),
        };
        // Make the private path recoverable before making the kernel object.
        crate::net::publish_result(&journal.join(CGROUP_SETUP), &serde_json::to_vec(&setup)?)?;
        Ok(setup)
    }
}

fn create_group(journal: &Path, node: Uuid, id: Uuid) -> Result<PathBuf> {
    let setup = CgroupSetup::record(journal)?;
    let dir = cg(node, id, Some(&setup));
    fs::create_dir(&dir)?;
    let group = fs::File::open(&dir)?;
    let identity = CgroupIdentity::read(&group)?;
    crate::net::publish_result(
        &journal.join(CGROUP_IDENTITY),
        &serde_json::to_vec(&identity)?,
    )?;
    drop(kill_control(&group)?);
    Ok(dir)
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct CgroupIdentity {
    boot: Uuid,
    device: u64,
    inode: u64,
}
impl CgroupIdentity {
    fn read(dir: &fs::File) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let meta = dir.metadata()?;
        ensure!(meta.is_dir(), "workload cgroup missing");
        Ok(Self {
            boot: boot_id()?,
            device: meta.dev(),
            inode: meta.ino(),
        })
    }
}

fn owned_group(journal: &Path, path: &Path) -> Result<Option<fs::File>> {
    let Some(expected): Option<CgroupIdentity> =
        crate::net::load_optional(&journal.join(CGROUP_IDENTITY))?
    else {
        return Ok(None);
    };
    if expected.boot != boot_id()? {
        return Ok(None);
    }
    let dir = match fs::File::open(path) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        CgroupIdentity::read(&dir)? == expected,
        "refusing unrelated cgroup"
    );
    Ok(Some(dir))
}

fn kill_control(dir: &fs::File) -> Result<fs::File> {
    use std::os::fd::AsRawFd;
    // Resolve the control relative to the verified open directory, even if its
    // original pathname changes before the kernel processes the write.
    Ok(fs::OpenOptions::new()
        .write(true)
        .open(format!("/proc/self/fd/{}/cgroup.kill", dir.as_raw_fd()))?)
}
pub async fn expire(state: &Path, node: Uuid, id: Uuid) -> Result<()> {
    trusted(state)?;
    let journal = state.join("attempts").join(id.to_string());
    if !journal.try_exists()? || journal.join("terminated").try_exists()? {
        return Ok(());
    }
    let owner = owner_id(&journal)?;
    let setup = crate::net::load_optional(&journal.join(CGROUP_SETUP))?;
    if let Some(dir) = owned_group(&journal, &cg(node, id, setup.as_ref()))? {
        std::io::Write::write_all(&mut kill_control(&dir)?, b"1")?;
    }
    let d = docker()?;
    let n = workload_name(node, id);
    let c = match d.inspect_container(&n, None).await {
        Ok(v) => v,
        Err(bollard::errors::Error::DockerResponseServerError {
            status_code: 404, ..
        }) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let labels = c
        .config
        .and_then(|cfg| cfg.labels)
        .context("container ownership missing")?;
    ensure!(
        labels.get("org.compute-pool.attempt") == Some(&id.to_string())
            && labels.get("org.compute-pool.node") == Some(&node.to_string())
            && labels.get("org.compute-pool.owner") == Some(&owner.to_string()),
        "refusing unrelated container"
    );
    d.remove_container(
        &c.id.context("container id")?,
        Some(RemoveContainerOptions {
            force: true,
            v: true,
            ..Default::default()
        }),
    )
    .await?;
    Ok(())
}
pub(crate) fn uptime_ms() -> Result<u64> {
    let v = fs::read_to_string("/proc/uptime")?;
    let s = v.split_whitespace().next().context("missing uptime")?;
    let (sec, centis) = s.split_once('.').context("invalid uptime")?;
    ensure!(centis.len() == 2, "invalid uptime precision");
    Ok(sec.parse::<u64>()? * 1000 + centis.parse::<u64>()? * 10)
}
#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
struct LocalLease {
    boot: Uuid,
    until_ms: i64,
    uptime_deadline_ms: u64,
    // Older journals predate the independent provider runtime cutoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runtime_deadline_ms: Option<u64>,
}

impl LocalLease {
    fn remaining_ms(&self, boot: Uuid, uptime: u64) -> Result<u64> {
        ensure!(self.boot == boot, "lease belongs to an earlier boot");
        let limit = self
            .uptime_deadline_ms
            .min(self.runtime_deadline_ms.unwrap_or(u64::MAX));
        ensure!(limit > uptime, "local execution deadline elapsed");
        Ok(limit - uptime)
    }
    fn advance(
        previous: Option<&Self>,
        boot: Uuid,
        uptime: u64,
        wall_ms: i64,
        until_ms: i64,
        recovery_s: u16,
    ) -> Result<Option<Self>> {
        ensure!((120..=300).contains(&recovery_s), "invalid recovery window");
        let horizon_ms = i64::from(recovery_s) * 1_000;
        let delta = until_ms
            .checked_sub(wall_ms)
            .context("invalid renewal time")?;
        // Accept small clock differences while keeping the local deadline within
        // the signed recovery window. Store the unmodified signed timestamp for
        // replay detection and bounding extensions independently of wall time.
        ensure!(
            (1..=horizon_ms + 1_000).contains(&delta),
            "invalid renewal horizon"
        );
        let mut deadline = uptime
            .checked_add(delta.min(horizon_ms) as u64)
            .context("invalid local deadline")?;
        if let Some(old) = previous {
            old.remaining_ms(boot, uptime)?;
            if until_ms <= old.until_ms {
                return Ok(None);
            }
            // A wall-clock adjustment cannot grant more additional uptime
            // than the signed extension. Old deliveries cannot shorten a lease.
            let extension = u64::try_from(
                until_ms
                    .checked_sub(old.until_ms)
                    .context("invalid lease extension")?,
            )?;
            deadline = deadline.min(
                old.uptime_deadline_ms
                    .checked_add(extension)
                    .context("invalid lease extension")?,
            );
            if deadline <= old.uptime_deadline_ms {
                return Ok(None);
            }
        }
        Ok(Some(Self {
            boot,
            until_ms,
            uptime_deadline_ms: deadline,
            runtime_deadline_ms: previous.and_then(|old| old.runtime_deadline_ms),
        }))
    }
}

fn boot_id() -> Result<Uuid> {
    Ok(fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .parse()?)
}

// The external guard only reads. Serialize supervisor lease writers and
// cleanup of their abandoned temporary files.
pub(crate) fn lease_journal_lock() -> Result<std::sync::MutexGuard<'static, ()>> {
    static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    WRITER
        .lock()
        .map_err(|_| anyhow::anyhow!("lease journal unavailable"))
}

pub fn local_lease(
    state: &Path,
    id: Uuid,
    until: UtcInstant,
    runtime_limit_s: Option<u32>,
    recovery_s: u16,
) -> Result<()> {
    let _writer = lease_journal_lock()?;
    let dir = state.join("attempts").join(id.to_string());
    ensure!(
        !dir.join("terminated").try_exists()?,
        "attempt already terminated"
    );
    let path = dir.join("lease.json");
    let previous = if runtime_limit_s.is_none() {
        Some(crate::net::load::<LocalLease>(&path)?)
    } else {
        ensure!(!path.try_exists()?, "local lease already initialized");
        None
    };
    let uptime = uptime_ms()?;
    let next = LocalLease::advance(
        previous.as_ref(),
        boot_id()?,
        uptime,
        UtcInstant::now().timestamp_millis(),
        until.timestamp_millis(),
        recovery_s,
    )?;
    if let Some(mut lease) = next {
        if let Some(seconds) = runtime_limit_s {
            ensure!(seconds > 0, "empty runtime limit");
            lease.runtime_deadline_ms = Some(
                uptime
                    .checked_add(u64::from(seconds) * 1000)
                    .context("runtime limit overflow")?,
            );
        }
        let temp = dir.join(Uuid::new_v4().to_string());
        crate::net::private(&temp, serde_json::to_vec(&lease)?)?;
        fs::rename(temp, path)?;
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}
fn live_lease(state: &Path, dir: &Path, id: Uuid, boot: Uuid) -> Result<u64> {
    let lease: LocalLease = crate::net::load(&dir.join("lease.json"))?;
    let remaining = lease.remaining_ms(boot, uptime_ms()?)?;
    ensure!(
        !crate::net::stop_marker(&state.join("STOP"))
            && !crate::net::stop_marker(&state.join(format!("abort-{id}"))),
        "emergency stop"
    );
    Ok(remaining)
}

pub async fn guard(state: &Path, node: Uuid, id: Uuid) -> Result<()> {
    trusted(state)?;
    let dir = state.join("attempts").join(id.to_string());
    let boot = boot_id()?;
    loop {
        if dir.join("terminated").is_file() {
            return Ok(());
        }
        if live_lease(state, &dir, id, boot).is_err() {
            match expire(state, node, id).await {
                Ok(()) => return Ok(()),
                Err(error) => {
                    tracing::warn!(attempt=%id, reason = crate::diagnostics::failure(&error), "watchdog awaiting confirmed cleanup");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    continue;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}
async fn start_guard(state: &Path, node: Uuid, id: Uuid) -> Result<()> {
    let exe = std::env::current_exe()?;
    trusted(&exe)?;
    let ok = Command::new("/usr/bin/systemd-run")
        .args([
            "--quiet",
            "--collect",
            "--property=Restart=on-failure",
            &format!("--unit=compute-pool-guard-{node}-{id}"),
        ])
        .arg(exe)
        .arg("guard")
        .arg(state)
        .arg(node.to_string())
        .arg(id.to_string())
        .status()
        .await?;
    ensure!(ok.success(), "recovery watchdog unavailable");
    Ok(())
}
fn expiry_unit(node: Uuid, id: Uuid) -> String {
    format!("compute-pool-expire-{node}-{id}")
}

/// Only retire the redundant timer after durable termination. Never stop the
/// guard service, an active expiry process, or a timer for a different attempt.
pub(super) async fn retire_expiry_timer(node: Uuid, id: Uuid) -> bool {
    let mut command = Command::new("/usr/bin/systemctl");
    command
        .args(["--quiet", "--no-block", "stop"])
        .arg(format!("{}.timer", expiry_unit(node, id)))
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    matches!(
        tokio::time::timeout(Duration::from_secs(2), command.status()).await,
        Ok(Ok(status)) if status.success()
    )
}

async fn watchdog(state: &Path, node: Uuid, id: Uuid, milliseconds: u64) -> Result<()> {
    let exe = std::env::current_exe()?;
    trusted(&exe)?;
    let status = Command::new("/usr/bin/systemd-run")
        .args([
            "--quiet",
            "--collect",
            "--timer-property=AccuracySec=50ms",
            &format!("--unit={}", expiry_unit(node, id)),
            &format!("--on-active={milliseconds}ms"),
        ])
        .arg(exe)
        .arg("expire")
        .arg(state)
        .arg(node.to_string())
        .arg(id.to_string())
        .status()
        .await?;
    ensure!(status.success(), "independent expiry timer unavailable");
    Ok(())
}
#[derive(Debug)]
pub(crate) struct WaitingForVram;

impl std::fmt::Display for WaitingForVram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GPU waiting for free VRAM")
    }
}

impl std::error::Error for WaitingForVram {}

#[derive(Debug)]
pub(crate) struct CudaAllocationFailure(pub compute_protocol::gpu_memory::GpuMemoryFailure);

impl std::fmt::Display for CudaAllocationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GPU memory exhausted")
    }
}
impl std::error::Error for CudaAllocationFailure {}

#[test]
fn only_reserved_clean_gpu_exit_is_cuda_oom() {
    let mut state = bollard::models::ContainerState {
        running: Some(false),
        oom_killed: Some(false),
        exit_code: Some(86),
        ..Default::default()
    };
    assert!(confirmed_cuda_oom(true, b"", &state));
    assert!(!confirmed_cuda_oom(false, b"", &state));
    assert!(!confirmed_cuda_oom(true, b"partial", &state));
    state.oom_killed = Some(true);
    assert!(!confirmed_cuda_oom(true, b"", &state));
    state.oom_killed = Some(false);
    state.exit_code = Some(137);
    assert!(!confirmed_cuda_oom(true, b"", &state));
}

fn confirmed_cuda_oom(gpu: bool, output: &[u8], state: &bollard::models::ContainerState) -> bool {
    gpu && output.is_empty()
        && state.running == Some(false)
        && state.oom_killed == Some(false)
        && state.exit_code == Some(i64::from(compute_workloads::gpu::CUDA_OOM_EXIT))
}

async fn capture(
    host: &Host,
    d: &Docker,
    n: &str,
    m: &Manifest,
    input: Vec<u8>,
) -> Result<Option<Vec<u8>>> {
    let attach = d
        .attach_container(
            n,
            Some(AttachContainerOptions::<String> {
                stdin: Some(true),
                stdout: Some(true),
                stderr: Some(true),
                stream: Some(true),
                ..Default::default()
            }),
        )
        .await?;
    let (p, _, minimum_disk) = host.effective_sharing()?;
    p.evaluate(m, UtcInstant::now())?;
    let dir = host.state.join("attempts").join(m.attempt.to_string());
    let boot = boot_id()?;
    let remaining = live_lease(&host.state, &dir, m.attempt, boot)?;
    ensure!(
        !crate::net::stop_marker(&host.state.join("PAUSE")),
        "admission paused"
    );
    host.check_start_disk(minimum_disk, m.max_output_bytes)?;
    // Starting gVisor itself consumes the signed CPU quota. Only the start
    // request may wait longer. Both independent stops are already armed.
    let start = d.clone().with_timeout(Duration::from_secs(120));
    tokio::time::timeout(
        Duration::from_millis(remaining),
        start.start_container(n, None::<StartContainerOptions<String>>),
    )
    .await
    .context("local lease elapsed while starting container")??;
    // A stop or expiry during startup must withhold the customer input.
    live_lease(&host.state, &dir, m.attempt, boot)?;
    tracing::info!(attempt = %m.attempt, job = %m.job, task = %m.task, "workload started");
    let mut writer = attach.input;
    let mut stream = attach.output;
    let write = async move {
        writer.write_all(&input).await?;
        writer.shutdown().await?;
        anyhow::Ok(())
    };
    let read = async {
        let mut out = Vec::new();
        let mut logs = 0usize;
        while let Some(frame) = stream.next().await {
            match frame? {
                LogOutput::StdOut { message } => {
                    ensure!(
                        out.len() + message.len() <= m.max_output_bytes as usize,
                        "output limit"
                    );
                    out.extend_from_slice(&message)
                }
                LogOutput::StdErr { message } => {
                    logs += message.len();
                    ensure!(logs <= 65536, "log limit")
                }
                _ => bail!("unexpected output stream"),
            }
        }
        anyhow::Ok(out)
    };
    let (_, out) = tokio::try_join!(write, read)?;
    let exit = d
        .wait_container(n, None::<WaitContainerOptions<String>>)
        .next()
        .await
        .context("missing exit status")?;
    // Bollard can turn a nonzero status into DockerContainerWaitError. Inspect
    // the exact container, never classify a failure from text or SIGKILL.
    if !matches!(exit, Ok(ref status) if status.status_code == 0) {
        let state = d
            .inspect_container(n, None)
            .await?
            .state
            .context("missing workload state")?;
        ensure!(
            confirmed_cuda_oom(m.template.kind.gpu(), &out, &state),
            "workload failed"
        );
        return Ok(None);
    }
    Ok(Some(out))
}
pub(crate) async fn check_workload_image(d: &Docker, reference: &str) -> Result<()> {
    let image = d.inspect_image(reference).await?;
    ensure!(
        image
            .repo_digests
            .unwrap_or_default()
            .iter()
            .any(|digest| digest == reference),
        "platform image unavailable or digest mismatch"
    );
    let expected_architecture = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => anyhow::bail!("unsupported provider architecture"),
    };
    ensure!(
        image.os.as_deref() == Some("linux")
            && image.architecture.as_deref() == Some(expected_architecture),
        "approved image has no compatible Linux platform for this provider"
    );
    let cfg = image.config.context("image configuration missing")?;
    ensure!(
        cfg.cmd.is_none_or(|v| v.is_empty())
            && cfg.volumes.is_none_or(|v| v.is_empty())
            && cfg
                .env
                .is_none_or(|v| v.iter().all(|x| x.starts_with("PATH=")))
            && cfg.on_build.is_none_or(|v| v.is_empty()),
        "image configuration not admitted"
    );
    Ok(())
}

#[async_trait]
impl Executor for Host {
    async fn execute(&self, m: &Manifest, input: Vec<u8>) -> Result<(Finish, Vec<u8>)> {
        // Recheck the assigned image at launch. Removing an unrelated image
        // closes new offers but must not interrupt an authorized attempt.
        let (policy, shared, _) = self.inventory_policy()?;
        ensure!(
            policy.images.contains(&m.template.image),
            "image no longer permitted"
        );
        policy.evaluate(m, UtcInstant::now())?;
        let (mut capacity, d) = self.inspect_limits(shared, policy.concurrency).await?;
        let gpu = if m.template.kind.gpu() {
            let device = nvidia::assignment(self, &d, &policy, m, &input).await?;
            capacity.limits.gpus = 1;
            Some(device)
        } else {
            ensure!(
                m.quote.class(false).allows_cpu(&capacity.arch)
                    && m.isolation == "runsc-cpu-v1"
                    && m.resources.gpus == 0,
                "unsupported execution profile"
            );
            None
        };
        ensure!(
            m.resources.ram_mib <= crate::capacity::read(&self.state)?.usable.ram_mib,
            "host memory headroom exhausted"
        );
        ensure!(
            m.resources.fits(&capacity.limits),
            "unsupported execution profile"
        );
        ensure!(
            digest(&input) == m.shard.input_sha256 && input.len() <= MAX_BLOB,
            "input integrity"
        );
        let args: Vec<String> = match m.shard.parameters {
            Parameters::LineStats {} => vec![],
            Parameters::WavFlac { compression } => vec![compression.to_string()],
            Parameters::VectorAdd { elements, seed } => {
                vec![elements.to_string(), seed.to_string()]
            }
            Parameters::Embeddings { max_tokens } => vec![max_tokens.to_string()],
        };
        check_workload_image(&d, &m.template.image).await?;
        let journal = self.state.join("attempts").join(m.attempt.to_string());
        let owner = owner_id(&journal)?;
        let n = workload_name(m.node, m.attempt);
        let dir = create_group(&journal, m.node, m.attempt)?;
        let memory = i64::from(m.resources.ram_mib) * 1048576;
        let CpuBandwidth {
            quota_us,
            period_us,
        } = CpuBandwidth::for_millicores(m.resources.cpu_millis)
            .context("CPU allocation must be positive")?;
        control(&dir, "cpu.max", &format!("{quota_us} {period_us}"))?;
        // Yield CPU priority to ordinary host cgroups during contention.
        control(&dir, "cpu.weight", "10")?;
        control(&dir, "memory.max", &memory.to_string())?;
        control(&dir, "memory.swap.max", "0")?;
        control(&dir, "pids.max", "128")?;
        control(&dir, "cgroup.subtree_control", "+memory +pids +cpu")?;
        let baseline = Cpu(dir.clone()).sample()?;
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?
            .trim()
            .parse()?;
        let cname = n.clone();
        let label = m.attempt.to_string();
        let mut config = Config::<String> {
            image: Some(m.template.image.clone()),
            env: Some(vec![format!(
                "POOL_RESULT_RECIPIENT={}",
                m.result_recipient
            )]),
            entrypoint: Some(vec![format!("/work/{}", m.template.kind.id())]),
            cmd: Some(args),
            user: Some("65532:65532".into()),
            working_dir: Some("/tmp".into()),
            attach_stdin: Some(true),
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            open_stdin: Some(true),
            stdin_once: Some(true),
            network_disabled: Some(true),
            healthcheck: Some(HealthConfig {
                test: Some(vec!["NONE".into()]),
                ..Default::default()
            }),
            labels: Some(HashMap::from([
                ("org.compute-pool.attempt".into(), label),
                ("org.compute-pool.node".into(), m.node.to_string()),
                ("org.compute-pool.owner".into(), owner.to_string()),
            ])),
            host_config: Some(HostConfig {
                runtime: Some("compute-pool-cpu".into()),
                network_mode: Some("none".into()),
                ipc_mode: Some("none".into()),
                cgroup_parent: Some(format!(
                    "/{}",
                    dir.file_name()
                        .and_then(|name| name.to_str())
                        .context("cgroup name")?,
                )),
                readonly_rootfs: Some(true),
                cap_drop: Some(vec!["ALL".into()]),
                security_opt: Some(vec![
                    "no-new-privileges:true".into(),
                    "apparmor=docker-default".into(),
                ]),
                memory: Some(memory),
                memory_swap: Some(memory),
                pids_limit: Some(128),
                cpu_period: Some(period_us),
                cpu_quota: Some(quota_us),
                tmpfs: Some(HashMap::from([(
                    "/tmp".into(),
                    format!(
                        "rw,noexec,nosuid,nodev,size={}m,nr_inodes=256",
                        m.resources.scratch_mib
                    ),
                )])),
                ulimits: Some(vec![
                    Ulimit {
                        name: Some("nofile".into()),
                        soft: Some(64),
                        hard: Some(64),
                    },
                    Ulimit {
                        name: Some("fsize".into()),
                        soft: Some(memory),
                        hard: Some(memory),
                    },
                ]),
                log_config: Some(LogConfig {
                    typ: Some("none".into()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        if let Some(device) = &gpu {
            device.configure(&mut config)?;
        }
        local_lease(
            &self.state,
            m.attempt,
            m.expires
                .min(m.issued + time::Duration::seconds(m.recovery_s.into())),
            Some(m.timeout_s),
            m.recovery_s,
        )?;
        let mut reservation = gpu.as_ref().map(nvidia::Device::reserve).transpose()?;
        let result = async {
            // Create leaves the workload stopped. Both independent stops need
            // an existing target before this helper can request start.
            let container = d
                .create_container(
                    Some(CreateContainerOptions {
                        name: cname,
                        platform: None,
                    }),
                    config,
                )
                .await?;
            ensure!(
                !container.id.is_empty(),
                "missing Docker container identity"
            );
            let lease: LocalLease = crate::net::load(&journal.join("lease.json"))?;
            let uptime = uptime_ms()?;
            lease.remaining_ms(boot_id()?, uptime)?;
            let limit = lease.runtime_deadline_ms.context("missing runtime limit")?;
            watchdog(&self.state, m.node, m.attempt, limit - uptime).await?;
            start_guard(&self.state, m.node, m.attempt).await?;
            let run = capture(self, &d, &container.id, m, input);
            match &mut reservation {
                Some(guard) => {
                    let (out, reading) = guard.monitor(&dir, run).await?;
                    anyhow::Ok((out, Some(reading)))
                }
                None => Ok((run.await?, None)),
            }
        }
        .await;
        expire(&self.state, m.node, m.attempt).await?;
        if let Some(guard) = &mut reservation {
            guard.finish()?;
        }
        let total = Cpu(dir.clone()).sample()?;
        ensure!(total >= baseline, "CPU counter reset");
        fs::remove_dir(&dir)?;
        let (out, gpu) = result?;
        let Some(out) = out else {
            let reading = gpu.context("missing GPU measurement")?;
            let failure = compute_protocol::gpu_memory::GpuMemoryFailure {
                termination: compute_protocol::wire::TerminationRecord::for_manifest(m)?,
                gpu_uuid: reading.uuid,
                usable_vram_mib: reservation
                    .as_ref()
                    .context("missing reservation")?
                    .usable_mib()?,
                cpu_us: Some(total - baseline),
                gpu_coverage_us: reading.covered_us,
                gpu_active_pct_us: reading.active_pct_us,
            };
            return Err(CudaAllocationFailure(failure).into());
        };
        ensure!(
            out.starts_with(b"age-encryption.org/v1\n"),
            "result must be encrypted by the workload"
        );
        let receipt = Finish {
            gpu,
            attempt: m.attempt,
            fence: m.fence,
            cpu_us: total - baseline,
            boot_id: boot,
            cgroup: n,
            output_bytes: out.len() as u32,
            output_sha256: digest(&out),
        };
        receipt.validate_gpu(m)?;
        Ok((receipt, out))
    }
}
pub async fn reconciled(state: &Path, node: Uuid, id: Uuid) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(15), async {
        expire(state, node, id).await?;
        let journal = state.join("attempts").join(id.to_string());
        let setup: Option<CgroupSetup> = crate::net::load_optional(&journal.join(CGROUP_SETUP))?;
        let dir = cg(node, id, setup.as_ref());
        let Some(_owned) = owned_group(&journal, &dir)? else {
            if let Some(setup) = setup
                && setup.boot == boot_id()?
                && !crate::net::stop_marker(&journal.join(CGROUP_IDENTITY))
            {
                // Without an identity we can only remove the empty, private
                // group recorded before setup. The kernel refuses populated
                // groups and groups with children. Never kill here.
                match fs::remove_dir(&dir) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(error).context("unfinished cgroup setup still present");
                    }
                }
            }
            return Ok(());
        };
        loop {
            let events = match fs::read_to_string(dir.join("cgroup.events")) {
                Ok(events) => events,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !dir.exists() => {
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            };
            if events.lines().any(|line| line == "populated 0") {
                match fs::remove_dir(&dir) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => (),
                    Err(e) => return Err(e.into()),
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?
}

#[cfg(all(test, target_os = "linux"))]
mod cgroup_recovery_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires root and systemd in a disposable Linux VM"]
    async fn retirement_only_stops_the_completed_attempt_timer() -> Result<()> {
        ensure!(std::env::var("COMPUTE_POOL_DISPOSABLE").as_deref() == Ok("yes"));
        let node = Uuid::new_v4();
        let completed = Uuid::new_v4();
        let other = Uuid::new_v4();
        let active = |id| -> Result<bool> {
            Ok(std::process::Command::new("/usr/bin/systemctl")
                .args(["is-active", "--quiet"])
                .arg(format!("{}.timer", expiry_unit(node, id)))
                .status()?
                .success())
        };
        for id in [completed, other] {
            // If the test exits early, each disposable timer runs true once.
            let status = Command::new("/usr/bin/systemd-run")
                .args(["--quiet", "--collect", "--on-active=30s"])
                .arg(format!("--unit={}", expiry_unit(node, id)))
                .arg("/usr/bin/true")
                .status()
                .await?;
            ensure!(status.success() && active(id)?);
        }
        ensure!(retire_expiry_timer(node, completed).await);
        for _ in 0..40 {
            if !active(completed)? {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        ensure!(!active(completed)? && active(other)?);
        ensure!(retire_expiry_timer(node, other).await);
        Ok(())
    }

    struct TestGroup(PathBuf);
    impl Drop for TestGroup {
        fn drop(&mut self) {
            let _ = fs::remove_dir(&self.0);
        }
    }

    struct TestProcess(std::process::Child);
    impl Drop for TestProcess {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[tokio::test]
    #[ignore = "requires root, Docker and cgroup v2 in a disposable Linux VM"]
    async fn abandoned_cgroup_setup_reclaims_only_an_empty_private_group() -> Result<()> {
        ensure!(std::env::var("COMPUTE_POOL_DISPOSABLE").as_deref() == Ok("yes"));
        let state = tempfile::tempdir_in("/var/lib")?;
        trusted(state.path())?;
        let node = Uuid::new_v4();
        let attempt = Uuid::new_v4();
        let journal = state.path().join("attempts").join(attempt.to_string());
        fs::create_dir_all(&journal)?;
        crate::net::private(&journal.join("container-owner"), Uuid::new_v4().to_string())?;

        // Stop between mkdir and publishing the cgroup identity, as if the
        // supervisor exited during setup.
        let setup = CgroupSetup::record(&journal)?;
        let private = cg(node, attempt, Some(&setup));
        fs::create_dir(&private)?;
        let private = TestGroup(private);
        let canonical = cg(node, attempt, None);
        fs::create_dir(&canonical)?;
        let canonical = TestGroup(canonical);
        assert!(!journal.join(CGROUP_IDENTITY).exists());

        let mut sentinel = TestProcess(std::process::Command::new("/bin/sleep").arg("15").spawn()?);
        fs::write(private.0.join("cgroup.procs"), sentinel.0.id().to_string())?;
        let error = reconciled(state.path(), node, attempt).await.unwrap_err();
        assert!(error.to_string().contains("unfinished cgroup setup"));
        assert!(sentinel.0.try_wait()?.is_none());
        assert!(private.0.is_dir());
        drop(sentinel);

        reconciled(state.path(), node, attempt).await?;
        assert!(!private.0.exists());
        assert!(canonical.0.is_dir());

        let next = Uuid::new_v4();
        let next_journal = state.path().join("attempts").join(next.to_string());
        fs::create_dir(&next_journal)?;
        crate::net::private(
            &next_journal.join("container-owner"),
            Uuid::new_v4().to_string(),
        )?;
        let group = TestGroup(create_group(&next_journal, node, next)?);
        assert!(owned_group(&next_journal, &group.0)?.is_some());
        reconciled(state.path(), node, next).await?;
        assert!(!group.0.exists());
        Ok(())
    }
}

#[cfg(test)]
mod engine_tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn offer_requires_every_image_and_redacts_engine_errors() -> Result<()> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let dir = tempfile::tempdir()?;
        let socket = dir.path().join("engine.sock");
        let listener = tokio::net::UnixListener::bind(&socket)?;
        let engine =
            Docker::connect_with_unix(socket.to_str().unwrap(), 2, bollard::API_DEFAULT_VERSION)?;
        let mut policy: Policy =
            serde_json::from_str(include_str!("../../../examples/overnight-provider.json"))?;
        policy.images.clear();
        assert!(check_offer_images(&engine, &policy).await.is_err());
        let first = format!("private.test/a@sha256:{}", "a".repeat(64));
        policy.images.insert(first.clone());
        let second = format!("private.test/b@sha256:{}", "b".repeat(64));
        policy.images.insert(second.clone());
        let wrong_platform = second.clone();
        let (native, foreign) = if cfg!(target_arch = "aarch64") {
            ("arm64", "amd64")
        } else {
            ("amd64", "arm64")
        };
        let fixture = tokio::spawn(async move {
            for (status, body) in [
                (
                    "200 OK",
                    json!({"RepoDigests":[first], "Config":{}, "Os":"linux", "Architecture":native}),
                ),
                ("404 Not Found", json!({"message":"private engine error"})),
                (
                    "200 OK",
                    json!({"RepoDigests":[wrong_platform], "Config":{}, "Os":"linux", "Architecture":foreign}),
                ),
            ] {
                let (stream, _) = listener.accept().await?;
                let mut reader = BufReader::new(stream);
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") {
                    ensure!(reader.read_line(&mut request).await? > 0);
                }
                ensure!(request.starts_with("GET ") && request.contains("/images/"));
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.to_string().len()
                );
                reader.get_mut().write_all(reply.as_bytes()).await?;
            }
            Ok::<_, anyhow::Error>(())
        });
        let error = check_offer_images(&engine, &policy).await.unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("Workload image 2"));
        assert!(!message.contains("private"));
        let error = check_workload_image(&engine, &second).await.unwrap_err();
        assert!(error.to_string().contains("no compatible Linux platform"));
        fixture.await??;
        Ok(())
    }

    #[test]
    fn active_engine_configuration_must_match_the_qualified_profile() -> Result<()> {
        // These fields are the running Engine /info response. The on-disk
        // daemon configuration may have been edited since the last restart.
        let valid = json!({
            "SecurityOptions":["name=apparmor","name=seccomp,profile=builtin","name=cgroupns"],
            "Runtimes":{"compute-pool-cpu":{"path":CPU_RUNTIME,"runtimeArgs":CPU_RUNTIME_ARGS}}
        });
        check_engine_profile(&serde_json::from_value(valid.clone())?)?;
        for (pointer, replacement) in [
            ("/Runtimes", json!({})),
            ("/Runtimes/compute-pool-cpu/path", json!("/usr/bin/runc")),
            (
                "/Runtimes/compute-pool-cpu/runtimeArgs",
                json!(["--platform=systrap"]),
            ),
            (
                "/SecurityOptions",
                json!(["name=apparmor", "name=seccomp,profile=unconfined"]),
            ),
            (
                "/SecurityOptions",
                json!([
                    "name=apparmor",
                    "name=seccomp,profile=builtin",
                    "name=seccomp"
                ]),
            ),
            (
                "/SecurityOptions",
                json!(["name=apparmor-disabled", "name=seccomp,profile=builtin"]),
            ),
        ] {
            let mut changed = valid.clone();
            *changed.pointer_mut(pointer).unwrap() = replacement;
            assert!(
                check_engine_profile(&serde_json::from_value(changed)?).is_err(),
                "{pointer}"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;

    #[test]
    fn slow_start_observes_stop_expiry_and_attempt_scope() -> Result<()> {
        let state = tempfile::tempdir()?;
        let state = state.path();
        let id = Uuid::new_v4();
        let boot = Uuid::new_v4();
        let dir = state.join("attempts").join(id.to_string());
        fs::create_dir_all(&dir)?;
        let check = || live_lease(state, &dir, id, boot);
        assert!(check().is_err());

        let mut lease = LocalLease {
            boot,
            until_ms: 0,
            uptime_deadline_ms: uptime_ms()? + 60_000,
            runtime_deadline_ms: None,
        };
        let path = dir.join("lease.json");
        fs::write(&path, serde_json::to_vec(&lease)?)?;
        fs::write(state.join(format!("abort-{}", Uuid::new_v4())), b"")?;
        // Pausing new jobs leaves an already started attempt alone.
        fs::write(state.join("PAUSE"), b"")?;
        assert!(check()? > 0);
        for marker in [state.join(format!("abort-{id}")), state.join("STOP")] {
            fs::write(&marker, b"")?;
            assert!(check().is_err());
            fs::remove_file(marker)?;
            assert!(check()? > 0);
        }
        lease.runtime_deadline_ms = Some(uptime_ms()?);
        fs::write(path, serde_json::to_vec(&lease)?)?;
        assert!(check().is_err());
        Ok(())
    }

    #[test]
    fn small_clock_skew_cannot_extend_the_local_recovery_window() -> Result<()> {
        let boot = Uuid::new_v4();
        let first = LocalLease::advance(None, boot, 1_000, 5_000, 125_700, 120)?.unwrap();
        assert_eq!(first.uptime_deadline_ms, 121_000);
        assert_eq!(first.until_ms, 125_700);
        let renewed =
            LocalLease::advance(Some(&first), boot, 11_000, 15_000, 135_700, 120)?.unwrap();
        assert_eq!(renewed.uptime_deadline_ms, 131_000);
        assert!(LocalLease::advance(Some(&renewed), boot, 11_500, 15_500, 135_700, 120)?.is_none());
        assert!(LocalLease::advance(Some(&renewed), boot, 12_000, 16_000, 137_001, 120).is_err());
        Ok(())
    }

    #[test]
    fn reordered_renewals_clock_changes_and_reboots() -> Result<()> {
        let boot = Uuid::new_v4();
        let first = LocalLease::advance(None, boot, 1000, 5000, 125000, 300)?.unwrap();
        let next = LocalLease::advance(Some(&first), boot, 11000, 15000, 135000, 300)?.unwrap();
        assert_eq!(next.uptime_deadline_ms, 131000);
        assert!(LocalLease::advance(Some(&next), boot, 12000, 16000, 125000, 300)?.is_none());
        assert!(LocalLease::advance(Some(&next), boot, 12000, 16000, 135000, 300)?.is_none());
        let back = LocalLease::advance(Some(&next), boot, 12000, 1000, 136000, 300)?.unwrap();
        assert_eq!(back.uptime_deadline_ms, 132000);
        assert!(LocalLease::advance(Some(&back), boot, 132000, 137000, 250000, 300).is_err());
        assert!(LocalLease::advance(Some(&next), Uuid::new_v4(), 500, 5000, 140000, 300).is_err());
        Ok(())
    }

    #[test]
    fn recovery_renewals_cannot_extend_the_private_runtime_limit() -> Result<()> {
        let boot = Uuid::new_v4();
        let mut lease = LocalLease::advance(None, boot, 1000, 5000, 125000, 300)?.unwrap();
        lease.runtime_deadline_ms = Some(165000);
        assert_eq!(lease.remaining_ms(boot, 1000)?, 120000);
        let renewed =
            LocalLease::advance(Some(&lease), boot, 100000, 104000, 224000, 300)?.unwrap();
        assert_eq!(renewed.remaining_ms(boot, 100000)?, 65000);
        assert_eq!(renewed.remaining_ms(boot, 164999)?, 1);
        assert!(renewed.remaining_ms(boot, 165000).is_err());
        assert!(LocalLease::advance(Some(&renewed), boot, 165000, 150000, 250000, 300).is_err());
        // A supervisor can still reconcile a journal created before the upgrade.
        let old: LocalLease = serde_json::from_value(serde_json::json!({
            "boot":boot, "until_ms":125000, "uptime_deadline_ms":121000
        }))?;
        assert_eq!(old.remaining_ms(boot, 120999)?, 1);
        assert!(old.remaining_ms(Uuid::new_v4(), 1000).is_err());
        Ok(())
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn concurrent_renewals_keep_the_latest_grant() -> Result<()> {
        let root = tempfile::tempdir()?;
        let id = Uuid::new_v4();
        let dir = root.path().join("attempts").join(id.to_string());
        fs::create_dir_all(&dir)?;
        let start = UtcInstant::now();
        local_lease(
            root.path(),
            id,
            start + time::Duration::seconds(120),
            Some(300),
            300,
        )?;
        std::thread::scope(|scope| -> Result<()> {
            let mut threads = Vec::new();
            for seconds in [150, 180, 160, 140, 170, 180] {
                let state = root.path();
                threads.push(scope.spawn(move || {
                    local_lease(
                        state,
                        id,
                        start + time::Duration::seconds(seconds),
                        None,
                        300,
                    )
                }));
            }
            for thread in threads {
                thread.join().expect("renewal thread")?;
            }
            Ok(())
        })?;
        let lease: LocalLease = crate::net::load(&dir.join("lease.json"))?;
        assert_eq!(
            lease.until_ms,
            (start + time::Duration::seconds(180)).timestamp_millis()
        );
        Ok(())
    }
}

#[cfg(test)]
mod worker_layout_tests {
    use super::*;

    #[test]
    fn sixty_half_core_workers_fit_a_thirty_core_host_with_96_gib() -> Result<()> {
        let layout = CpuWorkers {
            count: 60,
            cpu_millis: 500,
            ram_mib: 1024,
            scratch_mib: 8,
        };
        let mut ceiling = Resources {
            cpu_millis: 30000,
            ram_mib: 98304,
            scratch_mib: 1024,
            gpus: 0,
        };
        let total = layout.reserve(&ceiling, MAX_PROVIDER_WORKERS)?;
        assert_eq!(
            (total.cpu_millis, total.ram_mib, total.scratch_mib),
            (30000, 61440, 480)
        );
        assert!(layout.reserve(&ceiling, 59).is_err());
        ceiling.cpu_millis = 29999;
        assert!(layout.reserve(&ceiling, MAX_PROVIDER_WORKERS).is_err());
        ceiling.cpu_millis = 30000;
        ceiling.ram_mib = 61439;
        assert!(layout.reserve(&ceiling, MAX_PROVIDER_WORKERS).is_err());
        ceiling.ram_mib = 98304;
        ceiling.scratch_mib = 479;
        assert!(layout.reserve(&ceiling, MAX_PROVIDER_WORKERS).is_err());
        Ok(())
    }
}
