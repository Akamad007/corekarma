use anyhow::{Context, Result, ensure};
use compute_protocol::domain::Resources;
use std::{fs, path::Path};

pub(crate) struct Reading {
    pub detected: Resources,
    pub usable: Resources,
}

impl Reading {
    pub(crate) fn cpu_limits(&self, mut shared: Resources, concurrency: u16) -> Resources {
        // Reserved workers are counted separately. Avoid deducting their current
        // RAM usage twice when checking the host-wide reservation budget.
        let memory = if concurrency > 1 {
            self.detected.ram_mib
        } else {
            self.usable.ram_mib
        };
        shared.cpu_millis = shared.cpu_millis.min(self.detected.cpu_millis);
        shared.ram_mib = shared.ram_mib.min(memory);
        shared.scratch_mib = shared.scratch_mib.min(self.usable.scratch_mib);
        shared.gpus = 0;
        shared
    }
}

pub(crate) fn read(state: &Path) -> Result<Reading> {
    ensure!(
        cfg!(target_os = "linux"),
        "Linux capacity probes unavailable"
    );
    let status = fs::read_to_string("/proc/thread-self/status")?;
    let cpu = affinity(&status)?.saturating_mul(1000);
    let membership = fs::read_to_string("/proc/self/cgroup")?;
    let group = membership
        .lines()
        .find_map(|line| line.strip_prefix("0::/"))
        .context("cgroup v2 membership unavailable")?;
    let mem = fs::read_to_string("/proc/meminfo")?;
    let root = Path::new("/sys/fs/cgroup");
    let (cpu, ram_limit, ram_headroom) = cgroup_limits(root, Path::new(group), cpu)?;
    let (disk, free_disk) = crate::net::disk_space(state)?;
    let ram_mib = memory(&mem, "MemTotal:")?
        .min(ram_limit)
        .saturating_sub(128)
        .min(4_194_304) as u32;
    let detected = Resources {
        cpu_millis: cpu.min(256_000) as u32,
        ram_mib,
        scratch_mib: (disk.saturating_sub(crate::net::DISK_RESERVE_BYTES) / (1024 * 1024))
            .min(u128::from(ram_mib)) as u32,
        gpus: 0,
    };
    let mut usable = detected.clone();
    usable.ram_mib = u64::from(detected.ram_mib).min(
        memory(&mem, "MemAvailable:")?
            .min(ram_headroom)
            .saturating_sub(128),
    ) as u32;
    usable.scratch_mib = u128::from(detected.scratch_mib)
        .min(free_disk.saturating_sub(crate::net::DISK_RESERVE_BYTES) / (1024 * 1024))
        as u32;
    Ok(Reading { detected, usable })
}

pub(crate) fn host_fingerprint(dispatch_public: &Path) -> Result<String> {
    let pool = fs::read_to_string(dispatch_public)?;
    let machine_id = fs::read_to_string("/etc/machine-id")?;
    let machine_id = machine_id.trim();
    ensure!(
        machine_id.len() == 32
            && machine_id.bytes().all(|b| b.is_ascii_hexdigit())
            && !machine_id.bytes().all(|b| b == b'0'),
        "machine id unavailable"
    );
    Ok(compute_protocol::domain::digest(
        format!("compute-pool-host-v1:{}:{machine_id}", pool.trim()).as_bytes(),
    ))
}

fn affinity(status: &str) -> Result<usize> {
    let range_list = status
        .lines()
        .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
        .context("effective CPU affinity unavailable")?;
    range_list
        .trim()
        .split(',')
        .try_fold(0_usize, |count, range| {
            let size = if let Some((start, end)) = range.split_once('-') {
                let (start, end) = (start.parse::<usize>()?, end.parse::<usize>()?);
                end.checked_sub(start)
                    .and_then(|value| value.checked_add(1))
                    .context("invalid CPU range")?
            } else {
                range.parse::<usize>()?;
                1
            };
            count.checked_add(size).context("invalid CPU count")
        })
}

fn memory(mem: &str, key: &str) -> Result<u64> {
    let value = mem
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .and_then(|value| value.split_whitespace().next())
        .context("memory counter unavailable")?;
    Ok(value.parse::<u64>()? / 1024)
}

fn cgroup_limits(root: &Path, relative: &Path, mut cpu: usize) -> Result<(usize, u64, u64)> {
    ensure!(
        relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_))),
        "invalid cgroup membership"
    );
    let child = root.join(relative);
    ensure!(child.is_dir(), "cgroup membership unavailable");
    let mut memory = u64::MAX;
    let mut free = u64::MAX;
    for group in child.ancestors().take_while(|path| path.starts_with(root)) {
        if let Some(raw) = optional(&group.join("cpu.max"))? {
            let mut fields = raw.split_whitespace();
            let quota = fields.next().context("invalid CPU quota")?;
            let period: usize = fields.next().context("invalid CPU period")?.parse()?;
            ensure!(period > 0 && fields.next().is_none(), "invalid CPU period");
            if quota != "max" {
                let millis = quota.parse::<usize>()?.saturating_mul(1000) / period;
                cpu = cpu.min(millis);
            }
        }
        if let Some(raw) = optional(&group.join("memory.max"))? {
            let limit = raw.trim();
            if limit != "max" {
                let bytes = limit.parse::<u64>()?;
                let used = fs::read_to_string(group.join("memory.current"))?
                    .trim()
                    .parse::<u64>()?;
                memory = memory.min(bytes / 1_048_576);
                free = free.min(bytes.saturating_sub(used) / 1_048_576);
            }
        }
    }
    Ok((cpu, memory, free))
}

fn optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tighter_ancestor_limits_win() -> Result<()> {
        assert_eq!(affinity("Cpus_allowed_list:\t0-2,4,7-9")?, 7);
        assert!(affinity("Cpus_allowed_list:\t10-2").is_err());
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::create_dir_all(root.join("system/worker"))?;
        fs::write(root.join("system/cpu.max"), "150000 100000")?;
        fs::write(root.join("system/worker/cpu.max"), "200000 100000")?;
        fs::write(root.join("system/memory.max"), "1073741824")?;
        fs::write(root.join("system/memory.current"), "536870912")?;
        assert_eq!(
            cgroup_limits(root, Path::new("system/worker"), 8_000)?,
            (1500, 1024, 512)
        );
        assert!(cgroup_limits(root, Path::new("../invalid"), 8000).is_err());
        Ok(())
    }
}
