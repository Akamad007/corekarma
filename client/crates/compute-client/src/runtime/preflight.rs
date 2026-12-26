//! Local-only setup diagnostics. Never enroll, pull images or start a container.
use super::*;
use bollard::models::SystemInfo;
use std::os::unix::fs::PermissionsExt;

#[derive(Serialize)]
pub struct Preflight {
    architecture: &'static str,
    usable_now: Option<Resources>,
    available_disk_mib: Option<u128>,
    required_disk_mib: u128,
    checks: Vec<Check>,
    next_step: &'static str,
}

#[derive(Serialize)]
struct Check {
    name: &'static str,
    // None means a prerequisite failed, so this check could not run.
    passed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remedy: Option<&'static str>,
}

impl Preflight {
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|c| c.passed == Some(true))
    }
}

fn check(name: &'static str, passed: impl Into<Option<bool>>, remedy: &'static str) -> Check {
    let passed = passed.into();
    Check {
        name,
        passed,
        remedy: (passed == Some(false)).then_some(remedy),
    }
}

fn engine_checks(engine: Option<&SystemInfo>) -> [Check; 4] {
    [
        check(
            "docker",
            engine.is_some(),
            "Start the local Docker Engine on /var/run/docker.sock and run preflight as the host administrator.",
        ),
        check(
            "docker_cgroups",
            engine.map(|i| check_cgroup_driver(i).is_ok()),
            "Use the cgroupfs driver with cgroup v2 on a dedicated Linux host.",
        ),
        check(
            "docker_security",
            engine.map(|i| check_security(i).is_ok()),
            "Enable AppArmor and the built-in Docker seccomp profile.",
        ),
        check(
            "active_cpu_runtime",
            engine.map(|i| check_active_runtime(i).is_ok()),
            "Load the reviewed compute-pool-cpu runtime on this engine. Drain active work before restarting Docker.",
        ),
    ]
}

fn trusted_executable(path: &Path) -> bool {
    trusted(path).is_ok()
        && fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o100 != 0)
}

/// Inspect a proposed state directory and disk floor before generating keys.
/// These checks do not establish boot qualification or authorize admission.
pub async fn preflight(state: &Path, minimum_free_disk_gib: u32) -> Preflight {
    const MIB: u128 = 1 << 20;
    let state_ok = trusted(state).is_ok() && state.is_dir();
    let required = crate::net::required_free_disk(0, minimum_free_disk_gib);
    let (usable_now, available) = if state_ok {
        (
            crate::capacity::read(state).ok().map(|r| r.usable),
            crate::net::disk_space(state).ok().map(|(_, free)| free),
        )
    } else {
        (None, None)
    };
    let engine = match docker() {
        Ok(d) => d.info().await.ok(),
        Err(_) => None,
    };
    let mut checks = vec![
        check(
            "linux_systemd",
            cfg!(target_os = "linux")
                && fs::read_to_string("/proc/1/comm").is_ok_and(|init| init.trim() == "systemd"),
            "Run the provider on a dedicated Linux system with systemd as PID 1.",
        ),
        check(
            "controllers",
            check_controllers().is_ok(),
            "Enable cpu, memory and pids in the root cgroup v2 subtree.",
        ),
        check(
            "state_directory",
            state_ok,
            "Create the absolute supervisor state directory as root. Remove symlinks and group or other write access from its path.",
        ),
        check(
            "inventory",
            state_ok.then_some(usable_now.is_some()),
            "Check access to procfs, cgroup v2 and the state filesystem.",
        ),
        check(
            "disk_reserve",
            state_ok.then_some(available.is_some_and(|free| free >= required)),
            "Check the state filesystem and free space for the selected reserve plus workload outputs.",
        ),
        check(
            "runtime_config",
            check_runtime_config().is_ok(),
            "Check compute-pool-cpu in /etc/docker/daemon.json against the reviewed path and runtime arguments.",
        ),
        check(
            "runtime_files",
            trusted_executable(Path::new(CPU_RUNTIME))
                && trusted_executable(&Path::new(CPU_SIDECARS).join("gvisor_sentry")),
            "Install the reviewed root-owned runsc executable and gvisor_sentry with safe permissions.",
        ),
    ];
    checks.extend(engine_checks(engine.as_ref()));
    let mut report = Preflight {
        architecture: std::env::consts::ARCH,
        usable_now,
        available_disk_mib: available.map(|bytes| bytes / MIB),
        required_disk_mib: required.div_ceil(MIB),
        checks,
        next_step: "Resolve failed checks and repeat preflight. Null checks were skipped.",
    };
    if report.passed() {
        report.next_step = "Prerequisites passed. Complete enrollment, verify workload images and qualify this boot. Run doctor before sharing.";
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_engine_skips_dependent_checks() {
        let [docker, groups, security, runtime] = engine_checks(None);
        assert_eq!(docker.passed, Some(false));
        assert!(docker.remedy.is_some());
        for skipped in [groups, security, runtime] {
            assert!(skipped.passed.is_none() && skipped.remedy.is_none());
        }
    }

    #[test]
    fn engine_diagnostics_identify_drift_without_exposing_raw_values() -> Result<()> {
        let valid = json!({
            "SecurityOptions":["name=apparmor","name=seccomp,profile=builtin"],
            "Runtimes":{"compute-pool-cpu":{"path":CPU_RUNTIME,"runtimeArgs":CPU_RUNTIME_ARGS}},
            "CgroupVersion":"2", "CgroupDriver":"cgroupfs"
        });
        let info: SystemInfo = serde_json::from_value(valid.clone())?;
        assert!(
            engine_checks(Some(&info))
                .iter()
                .all(|c| c.passed == Some(true) && c.remedy.is_none())
        );
        for (pointer, value, failed) in [
            ("/CgroupDriver", json!("systemd"), "docker_cgroups"),
            ("/CgroupVersion", json!("1"), "docker_cgroups"),
            ("/SecurityOptions", json!(["secret"]), "docker_security"),
            (
                "/Runtimes/compute-pool-cpu/path",
                json!("secret"),
                "active_cpu_runtime",
            ),
        ] {
            let mut changed = valid.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            let checks = engine_checks(Some(&serde_json::from_value(changed)?));
            assert!(!serde_json::to_string(&checks)?.contains("secret"));
            for c in checks {
                assert_eq!(c.passed, Some(c.name != failed));
                assert_eq!(c.remedy.is_some(), c.name == failed);
            }
        }
        Ok(())
    }
}
