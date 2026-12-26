//! Local controls for the system-installed Linux provider.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Unavailable,
    SetupRequired,
    ReadyToEnroll,
    Stopped,
    Starting,
    Running,
    Failed,
}

pub(crate) fn enrollment_available(api: &crate::net::Api) -> bool {
    #[cfg(all(feature = "provider", target_os = "linux"))]
    {
        use std::path::Path;
        if Path::new("/usr/bin/pkexec").is_file()
            && Path::new(crate::provider_setup::AGENT).is_file()
            && crate::provider_setup::site_origin().is_ok_and(|url| api.matches_origin(&url))
        {
            return true;
        }
    }
    let _ = api;
    false
}

pub(crate) async fn enroll(token: &str) -> anyhow::Result<bool> {
    #[cfg(all(feature = "provider", target_os = "linux"))]
    {
        use std::{process::Stdio, time::Duration};
        use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

        anyhow::ensure!(
            crate::provider_setup::valid_token(token),
            "invalid enrollment token"
        );
        let mut child = Command::new("/usr/bin/pkexec")
            .args([crate::provider_setup::AGENT, "setup-local"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut input = child.stdin.take().expect("piped stdin");
        input.write_all(token.as_bytes()).await?;
        drop(input);
        return Ok(timeout(Duration::from_secs(150), child.wait())
            .await??
            .success());
    }
    #[cfg(not(all(feature = "provider", target_os = "linux")))]
    {
        let _ = token;
        Ok(false)
    }
}

pub(crate) fn registration() -> Option<serde_json::Value> {
    #[cfg(all(feature = "provider", target_os = "linux"))]
    return crate::provider_setup::public_registration();
    #[cfg(not(all(feature = "provider", target_os = "linux")))]
    None
}

#[cfg(target_os = "linux")]
mod linux {
    use super::State;
    use std::{
        fs, io,
        os::unix::fs::{MetadataExt, PermissionsExt},
        path::Path,
        process::Stdio,
        time::Duration,
    };
    use tokio::{process::Command, time::timeout};

    const AGENT: &str = "compute-pool-agent.service";
    const HELPER: &str = "compute-pool-helper.service";
    const SETTINGS: &str = "/etc/compute-pool";

    fn root_managed(path: &Path, directory: bool) -> bool {
        fs::symlink_metadata(path).is_ok_and(|info| {
            info.uid() == 0
                && info.permissions().mode() & 0o022 == 0
                && if directory {
                    info.is_dir()
                } else {
                    info.is_file()
                }
        })
    }

    fn local_systemd() -> bool {
        // SAFETY: geteuid has no preconditions.
        (unsafe { libc::geteuid() != 0 })
            && Path::new("/run/systemd/system").is_dir()
            && Path::new("/usr/bin/systemctl").is_file()
    }

    fn systemctl() -> Command {
        let mut command = Command::new("/usr/bin/systemctl");
        command
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command
    }

    pub(super) async fn status() -> State {
        if !local_systemd() {
            return State::Unavailable;
        }
        let Ok(Ok(output)) = timeout(
            Duration::from_secs(3),
            systemctl()
                .args(["show", "--property=LoadState,ActiveState", AGENT, HELPER])
                .output(),
        )
        .await
        else {
            return State::Unavailable;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        // systemctl emits one block per unit. Both must be installed.
        if text
            .lines()
            .filter(|line| *line == "LoadState=loaded")
            .count()
            != 2
        {
            return State::Unavailable;
        }
        if !root_managed(Path::new(SETTINGS), true)
            || !["agent.env", "host.json", "policy.json"]
                .iter()
                .all(|name| root_managed(&Path::new(SETTINGS).join(name), false))
        {
            return State::SetupRequired;
        }
        service_state(&text)
    }

    fn service_state(text: &str) -> State {
        let mut states = text
            .lines()
            .filter_map(|line| line.strip_prefix("ActiveState="));
        match (states.next(), states.next()) {
            (Some("active"), Some("active")) => State::Running,
            (Some("failed"), _) | (_, Some("failed")) => State::Failed,
            (Some("activating" | "deactivating"), _) | (_, Some("activating" | "deactivating")) => {
                State::Starting
            }
            (Some(_), Some(_)) => State::Stopped,
            _ => State::Unavailable,
        }
    }

    pub(super) async fn start() -> io::Result<bool> {
        if !matches!(status().await, State::Stopped | State::Failed) {
            return Ok(false);
        }
        let mut command = if root_managed(&Path::new(SETTINGS).join("operator.env"), false) {
            let mut command = Command::new("/usr/bin/pkexec");
            command.args(["/usr/lib/corekarma/bin/compute-agent", "activate-local"]);
            command
        } else {
            let mut command = systemctl();
            command.args(["start", AGENT]);
            command
        };
        let exit = timeout(
            Duration::from_secs(150),
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status(),
        )
        .await??;
        Ok(exit.success())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn worker_requires_both_services_to_report_running() {
            let both = "LoadState=loaded\nActiveState=active\n\nLoadState=loaded\nActiveState=";
            for (label, expected) in [
                ("active", State::Running),
                ("inactive", State::Stopped),
                ("activating", State::Starting),
                ("failed", State::Failed),
            ] {
                assert_eq!(service_state(&format!("{both}{label}\n")), expected);
            }
            assert_eq!(service_state("ActiveState=active\n"), State::Unavailable);
        }
    }
}

pub(crate) async fn status() -> State {
    #[cfg(target_os = "linux")]
    return linux::status().await;
    #[cfg(not(target_os = "linux"))]
    State::Unavailable
}

pub(crate) async fn start() -> std::io::Result<bool> {
    #[cfg(target_os = "linux")]
    return linux::start().await;
    #[cfg(not(target_os = "linux"))]
    Ok(false)
}
