//! Native Linux GPU execution. A host-wide UUID lock serializes local
//! supervisors. Exclusive qualification checks NVML process ownership.
//! Shared qualification admits work by free memory and reports allocation only.
use crate::{local_journal, runtime};
use anyhow::{Context, Result, ensure};
use compute_protocol::{
    capacity::GpuKind,
    clock::UtcInstant,
    usage::GpuUsage,
    wire::{GpuInterval, GpuReading, gpu_uuid},
};
use nvml_wrapper::{
    Device, Nvml,
    enum_wrappers::device::{ComputeMode, TemperatureSensor},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const LOCK_ROOT: &str = "/run/compute-pool-gpu";
const CGROUP_ROOT: &str = "/sys/fs/cgroup";
const RECORD_LIMIT: usize = 512;
// /proc/uptime rounds down to centiseconds. Add one tick to the minimum.
const COOLDOWN_MS: u64 = 5_000 + 10;
const SAMPLE_PERIOD: Duration = Duration::from_secs(1);
const MAX_INTERVAL_US: i64 = 2_000_000;
const MAX_INTERVALS: usize = 240;

fn hardware<'a>(nvml: &'a Nvml, uuid: &str) -> Result<Device<'a>> {
    let device = nvml.device_by_uuid(uuid)?;
    let capability = device.cuda_compute_capability()?;
    ensure!(
        device.uuid()? == uuid
            && super::device_kind(&device, uuid) == GpuKind::Whole
            && compute_protocol::capacity::owner_gpu_capability(
                &device.name()?,
                device.memory_info()?.total
            ) == Some((i64::from(capability.major), i64::from(capability.minor))),
        "selected NVIDIA GPU model, memory or CUDA capability is incompatible"
    );
    Ok(device)
}

fn belongs_to_attempt(cgroups: &str, group: &str) -> bool {
    let parent = Path::new("/").join(group);
    cgroups.lines().any(|line| {
        line.strip_prefix("0::").is_some_and(|path| {
            Path::new(path).starts_with(&parent)
                && !path.split('/').any(|part| matches!(part, "." | ".."))
        })
    })
}

fn check_access(device: &Device<'_>, group: Option<&str>) -> Result<bool> {
    ensure!(
        !device.is_display_active()?
            && !device.is_display_connected()?
            && device.running_graphics_processes()?.is_empty(),
        "GPU is reserved for graphics or display"
    );
    ensure!(
        device.temperature(TemperatureSensor::Gpu)? < 78,
        "GPU exceeds thermal limit"
    );
    let processes = device.running_compute_processes()?;
    for process in &processes {
        let group = group.context("GPU already in use")?;
        let membership = fs::read_to_string(format!("/proc/{}/cgroup", process.pid))
            .context("cannot verify GPU process ownership")?;
        ensure!(
            belongs_to_attempt(&membership, group),
            "unrelated GPU process"
        );
    }
    Ok(!processes.is_empty())
}

fn allows_compute(mode: &ComputeMode) -> bool {
    matches!(mode, ComputeMode::Default | ComputeMode::ExclusiveProcess)
}

// Device-wide utilization can outlive a CUDA context. Without a matching
// process a non-zero observation cannot be attributed to this attempt.
fn attributable(
    mode: &ComputeMode,
    has_process: bool,
    read_utilization: impl FnOnce() -> Option<u32>,
) -> Option<u32> {
    // A foreign context can start between process checks in Default mode.
    if matches!(mode, ComputeMode::ExclusiveProcess) {
        read_utilization().filter(|p| *p == 0 || has_process)
    } else {
        None
    }
}

fn memory_ready(free_mib: u32, minimum_free_mib: u32) -> Result<()> {
    ensure!(free_mib >= minimum_free_mib, runtime::WaitingForVram);
    Ok(())
}

fn ready_to_start(
    nvml: &Nvml,
    uuid: &str,
    shared: bool,
    minimum_free_mib: u32,
) -> Result<(ComputeMode, u32)> {
    let device = hardware(nvml, uuid)?;
    let mode = device.compute_mode()?;
    ensure!(allows_compute(&mode), "GPU compute mode is unavailable");
    ensure!(
        !shared || mode == ComputeMode::Default,
        "shared GPU requires NVIDIA Default mode"
    );
    if shared {
        ensure!(
            device.temperature(TemperatureSensor::Gpu)? < 78,
            "GPU exceeds thermal limit"
        );
    } else {
        check_access(&device, None)?;
        ensure!(device.utilization_rates()?.gpu == 0, "GPU is active");
    }
    let free_mib = u32::try_from(device.memory_info()?.free >> 20)?;
    memory_ready(free_mib, minimum_free_mib)?;
    Ok((mode, free_mib))
}

#[derive(Deserialize, Serialize)]
enum DeviceState {
    Running(String),
    Finished(u64),
}

struct HostLock {
    _guard: local_journal::OperationLock,
    state: PathBuf,
}

impl HostLock {
    fn acquire(uuid: &str) -> Result<Self> {
        ensure!(gpu_uuid(uuid), "canonical GPU UUID required");
        let root = Path::new(LOCK_ROOT);
        match fs::DirBuilder::new().mode(0o700).create(root) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        runtime::trusted(root)?;
        ensure!(
            root.metadata()?.mode() & 0o077 == 0,
            "GPU guard directory must be private"
        );
        Self::lock(root, uuid)
    }

    fn lock(root: &Path, uuid: &str) -> Result<Self> {
        let guard = local_journal::try_lock(&root.join(format!("{uuid}.lock")))?
            .context("GPU reserved by another attempt")?;
        Ok(Self {
            _guard: guard,
            state: root.join(format!("{uuid}.json")),
        })
    }

    fn write(&self, state: DeviceState) -> Result<()> {
        local_journal::write_atomic(
            &self.state,
            &serde_json::to_vec(&state)?,
            RECORD_LIMIT,
            ".gpu-state",
        )
    }

    // Call after verifying idle. If the prior supervisor died, require the
    // original cgroup to be removed by reconciliation, then start a fresh gap.
    fn check(&self, now_ms: u64, cgroups: &Path) -> Result<()> {
        let Some(bytes) = local_journal::read_optional(&self.state, RECORD_LIMIT)? else {
            return Ok(());
        };
        let previous = match serde_json::from_slice(&bytes)? {
            DeviceState::Finished(ms) => ms,
            DeviceState::Running(group) => {
                ensure!(
                    valid_group(&group) && !cgroups.join(group).try_exists()?,
                    "previous GPU attempt needs reconciliation"
                );
                self.write(DeviceState::Finished(now_ms))?;
                now_ms
            }
        };
        ensure!(
            now_ms
                .checked_sub(previous)
                .is_some_and(|ms| ms >= COOLDOWN_MS),
            "GPU cooldown in progress"
        );
        Ok(())
    }
}

fn valid_group(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Rechecked under an uninterrupted lock at launch. The returned version
/// must also match the configured runsc driver's allowlist.
pub(crate) fn ready(uuid: &str, shared: bool) -> Result<(String, u32)> {
    let lock = HostLock::acquire(uuid)?;
    let nvml = Nvml::init()?;
    let (_, free_mib) = ready_to_start(&nvml, uuid, shared, 0)?;
    lock.check(runtime::uptime_ms()?, Path::new(CGROUP_ROOT))?;
    Ok((nvml.sys_driver_version()?, free_mib))
}

pub(crate) struct Reservation {
    lock: HostLock,
    nvml: Nvml,
    uuid: String,
    shared: bool,
    minimum_free_mib: u32,
    running_group: Option<PathBuf>,
}

impl Reservation {
    pub(crate) fn acquire(
        uuid: &str,
        driver: &str,
        shared: bool,
        minimum_free_mib: u32,
    ) -> Result<Self> {
        let lock = HostLock::acquire(uuid)?;
        let nvml = Nvml::init()?;
        ensure!(nvml.sys_driver_version()? == driver, "GPU driver changed");
        ready_to_start(&nvml, uuid, shared, minimum_free_mib)?;
        lock.check(runtime::uptime_ms()?, Path::new(CGROUP_ROOT))?;
        Ok(Self {
            lock,
            nvml,
            uuid: uuid.to_owned(),
            shared,
            minimum_free_mib,
            running_group: None,
        })
    }

    pub(crate) fn usable_mib(&self) -> Result<u32> {
        let bytes = hardware(&self.nvml, &self.uuid)?.memory_info()?.total;
        Ok(u32::try_from(bytes >> 20)?)
    }

    pub(crate) async fn monitor<T>(
        &mut self,
        dir: &Path,
        capture: impl Future<Output = Result<T>>,
    ) -> Result<(T, GpuReading)> {
        let group = dir
            .file_name()
            .and_then(|s| s.to_str())
            .context("missing GPU cgroup")?;
        ensure!(
            self.running_group.is_none()
                && dir.parent() == Some(Path::new(CGROUP_ROOT))
                && valid_group(group),
            "invalid GPU attempt cgroup"
        );
        let (mode, _) = ready_to_start(&self.nvml, &self.uuid, self.shared, self.minimum_free_mib)?;
        self.lock.write(DeviceState::Running(group.to_owned()))?;
        self.running_group = Some(dir.to_owned());
        let device = hardware(&self.nvml, &self.uuid)?;
        measure(&self.uuid, capture, || {
            ensure!(device.uuid()? == self.uuid, "GPU identity changed");
            ensure!(device.compute_mode()? == mode, "GPU compute mode changed");
            if self.shared {
                ensure!(
                    device.temperature(TemperatureSensor::Gpu)? < 78,
                    "GPU exceeds thermal limit"
                );
                return Ok(None);
            }
            let has_process = check_access(&device, Some(group))?;
            Ok(attributable(&mode, has_process, || {
                device.utilization_rates().ok().map(|rates| rates.gpu)
            }))
        })
        .await
    }

    /// Only after Docker expiry. A cancelled monitor leaves Running in place
    /// if cleanup fails, even when dropping the guard releases the flock.
    pub(crate) fn finish(&mut self) -> Result<()> {
        if let Some(group) = &self.running_group {
            if self.shared {
                let events = fs::read_to_string(group.join("cgroup.events"))?;
                ensure!(
                    events.lines().any(|line| line == "populated 0"),
                    "GPU attempt cgroup still populated"
                );
            } else {
                let device = hardware(&self.nvml, &self.uuid)?;
                check_access(&device, None)?;
            }
            self.lock
                .write(DeviceState::Finished(runtime::uptime_ms()?))?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Series {
    usage: GpuUsage,
    intervals: Vec<GpuInterval>,
}

impl Series {
    fn record(&mut self, elapsed_us: i64, pct: Option<u32>) -> Result<()> {
        let us = elapsed_us
            .checked_sub(self.usage.allocated_us)
            .context("invalid GPU timer")?;
        ensure!(
            self.intervals.len() < MAX_INTERVALS,
            "GPU sample bound reached"
        );
        let pct = pct.filter(|_| us <= MAX_INTERVAL_US);
        self.usage.add(us, pct)?;
        self.intervals.push(GpuInterval { us, pct });
        Ok(())
    }

    fn reading(self, uuid: &str, started_ms: i64) -> Result<GpuReading> {
        Ok(GpuReading {
            uuid: uuid.to_owned(),
            started_ms,
            allocated_us: self.usage.allocated_us,
            covered_us: self.usage.covered_us,
            active_pct_us: self.usage.active_pct_us.try_into()?,
            intervals: self.intervals,
        })
    }
}

async fn measure<T>(
    uuid: &str,
    capture: impl Future<Output = Result<T>>,
    mut sample: impl FnMut() -> Result<Option<u32>>,
) -> Result<(T, GpuReading)> {
    let mut series = Series::default();
    let started_ms = UtcInstant::now().timestamp_millis();
    let start = Instant::now();
    tokio::pin!(capture);
    loop {
        // Keep polling the same future. A failed ownership check cancels only
        // this capture, with its enclosing supervisor responsible for expiry.
        let result = tokio::select! {
            output = &mut capture => Some(output?),
            _ = tokio::time::sleep(SAMPLE_PERIOD) => None,
        };
        let pct = sample()?;
        let elapsed = i64::try_from(start.elapsed().as_micros())?;
        if elapsed != series.usage.allocated_us {
            series.record(elapsed, pct)?;
        }
        if let Some(output) = result {
            ensure!(elapsed > 0, "empty GPU interval");
            return Ok((output, series.reading(uuid, started_ms)?));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "GPU-75e54073-d8fa-4b2e-9242-b6b43a47e211";

    #[test]
    fn rejects_partial_or_nonphysical_device_ids_before_locking() {
        for id in [
            "GPU-all",
            "GPU-75e54073",
            "GPU-../../device",
            "0",
            "MIG-123",
        ] {
            assert!(HostLock::acquire(id).is_err());
        }
    }

    #[test]
    fn only_the_dedicated_unified_cgroup_and_its_children_count() {
        let group = "cp-abc-123";
        assert!(belongs_to_attempt("0::/cp-abc-123\n", group));
        assert!(belongs_to_attempt("0::/cp-abc-123/docker/sub", group));
        for other in [
            "0::/cp-abc-123-other",
            "0::/cp-abc-123/../cp-other",
            "0::/foreign/cp-abc-123",
            "1:cpu:/cp-abc-123",
            "0::/",
        ] {
            assert!(!belongs_to_attempt(other, group));
        }
    }

    #[test]
    fn independent_locks_and_persistent_completion_gap() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let first = HostLock::lock(dir, UUID)?;
        first.check(100, dir)?;
        assert!(HostLock::lock(dir, UUID).is_err());
        let _other = HostLock::lock(dir, "GPU-75e54073-d8fa-4b2e-9242-b6b43a47e212")?;
        first.write(DeviceState::Finished(100))?;
        drop(first);
        let second = HostLock::lock(dir, UUID)?;
        assert!(second.check(50, dir).is_err());
        assert!(second.check(5_100, dir).is_err());
        second.check(5_110, dir)?;
        Ok(())
    }

    #[test]
    fn abandoned_gpu_requires_reconciliation_then_a_fresh_cooldown() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let previous = HostLock::lock(dir, UUID)?;
        let group = "cp-attempt-nonce";
        fs::create_dir(dir.join(group))?;
        previous.write(DeviceState::Running(group.into()))?;
        drop(previous);
        let recovered = HostLock::lock(dir, UUID)?;
        assert!(recovered.check(20_000, dir).is_err());
        fs::remove_dir(dir.join(group))?;
        assert!(recovered.check(40_000, dir).is_err());
        assert!(recovered.check(45_000, dir).is_err());
        recovered.check(45_010, dir)?;
        fs::write(&recovered.state, b"corrupt")?;
        assert!(recovered.check(80_000, dir).is_err());
        Ok(())
    }

    #[test]
    fn default_and_exclusive_process_modes_allow_owner_execution() {
        assert!(allows_compute(&ComputeMode::Default));
        assert!(allows_compute(&ComputeMode::ExclusiveProcess));
        assert!(!allows_compute(&ComputeMode::Prohibited));
    }

    #[test]
    fn unattributed_activity_is_unknown_and_idle_is_measured() {
        let mode = ComputeMode::ExclusiveProcess;
        assert_eq!(attributable(&mode, false, || Some(90)), None);
        assert_eq!(attributable(&mode, true, || Some(90)), Some(90));
        assert_eq!(attributable(&mode, false, || Some(0)), Some(0));
        assert_eq!(attributable(&mode, true, || None), None);
    }

    #[tokio::test]
    async fn default_mode_reports_allocation_with_no_attributed_activity() -> Result<()> {
        let (_, reading) = measure(
            UUID,
            async {
                tokio::time::sleep(Duration::from_millis(1)).await;
                Ok(())
            },
            || {
                Ok(attributable(&ComputeMode::Default, true, || {
                    panic!("Default mode cannot sample device-wide utilization for a job")
                }))
            },
        )
        .await?;
        assert!(reading.allocated_us > 0);
        assert_eq!(reading.covered_us, 0);
        assert_eq!(reading.active_pct_us, 0);
        assert!(
            reading
                .intervals
                .iter()
                .all(|interval| interval.pct.is_none())
        );
        Ok(())
    }

    #[test]
    fn gpu_waits_until_job_memory_threshold_is_met() {
        let minimum = compute_protocol::gpu_memory::start_vram_mib(10 * 1024);
        assert_eq!(minimum, 9 * 1024);
        assert!(memory_ready(12 * 1024, minimum).is_ok());
        assert!(memory_ready(9 * 1024, minimum).is_ok());
        assert!(
            memory_ready(8 * 1024, minimum)
                .unwrap_err()
                .is::<runtime::WaitingForVram>()
        );
    }

    #[test]
    fn interval_math_preserves_idle_unknown_and_stale_measurements() -> Result<()> {
        let mut series = Series::default();
        series.record(1_000_000, Some(77))?;
        series.record(1_500_000, Some(0))?;
        series.record(2_000_000, None)?;
        series.record(4_000_001, Some(99))?;
        assert!(series.record(4_000_001, Some(99)).is_err());
        assert!(series.record(4_000_000, Some(12)).is_err());
        assert!(series.record(4_000_100, Some(101)).is_err());
        let reading = series.reading(UUID, 123)?;
        assert_eq!(reading.started_ms, 123);
        assert_eq!(reading.allocated_us, 4_000_001);
        assert_eq!(reading.covered_us, 1_500_000);
        assert_eq!(reading.active_pct_us, 77_000_000);
        assert_eq!(reading.intervals.len(), 4);
        assert_eq!(reading.intervals[1].pct, Some(0));
        assert_eq!(reading.intervals[2].pct, None);
        assert_eq!(reading.intervals[3].pct, None);
        Ok(())
    }

    #[tokio::test]
    async fn capture_errors_and_failed_ownership_checks_discard_output() {
        let failed = async { Err::<(), _>(anyhow::anyhow!("capture failed")) };
        assert!(measure(UUID, failed, || Ok(Some(0))).await.is_err());
        let completed = async { Ok(42) };
        let uncertain = measure(UUID, completed, || anyhow::bail!("unknown PID")).await;
        assert!(uncertain.is_err());
    }
}
