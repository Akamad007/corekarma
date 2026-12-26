//! Enrollment for a reviewed, site-configured Ubuntu package.
use crate::{local_journal, net, private_lan, runtime, supervisor};
use anyhow::{Context, Result, ensure};
use compute_protocol::{
    crypto,
    domain::{Policy, digest},
    wire::Identity,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    net::IpAddr,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};
use uuid::Uuid;

mod bundled_cpu;
pub mod credit_upgrade;
pub mod gpu_upgrade;

pub(crate) const PROFILE: &str = "/usr/share/corekarma/provider.json";
const CONFIG: &str = "/etc/compute-pool";
const STATE: &str = "/var/lib/compute-pool";
const IDENTITY: &str = "/var/lib/compute-pool-agent/identity";
const WORKER_UNIT: &str = "compute-pool-agent.service";
pub(crate) const AGENT: &str = "/usr/lib/corekarma/bin/compute-agent";
const LIMIT: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    coordinator: String,
    ca_pem: String,
    dispatch_public: String,
    publisher_public: String,
    runtime_sha256: String,
    sidecar_hashes: BTreeMap<String, String>,
    minimum_free_disk_gib: u32,
    private_peers: Vec<IpAddr>,
    provider_bind: Option<std::net::SocketAddr>,
    bundled_cpu: Option<crypto::Envelope>,
    policy: Policy,
}

#[derive(Serialize, Deserialize)]
struct Registration {
    node: Uuid,
    supervisor_public: String,
}

impl Profile {
    fn validate(&self) -> Result<reqwest::Url> {
        let url = reqwest::Url::parse(&self.coordinator)?;
        private_lan::check_origin(&url)?;
        ensure!(
            url.scheme() == "https"
                && url.host().is_some()
                && url.path() == "/"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "expected one HTTPS coordinator origin"
        );
        private_lan::check_origin(&url)?;
        ensure!(
            self.private_peers.len() <= 64
                && self
                    .private_peers
                    .iter()
                    .copied()
                    .all(private_lan::destination),
            "expected at most 64 private peer addresses"
        );
        reqwest::Certificate::from_pem(self.ca_pem.as_bytes())?;
        crypto::verifying(self.dispatch_public.trim())?;
        crypto::verifying(self.publisher_public.trim())?;
        if let Some(bind) = self.provider_bind {
            ensure!(
                bind.port() >= 1024 && self.private_peers.contains(&bind.ip()),
                "expected an approved private provider address and nonprivileged UDP port"
            );
        }
        Ok(url)
    }
}

pub(crate) fn valid_token(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn clean_command(path: &str) -> Command {
    let mut command = Command::new(path);
    command
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

fn as_worker() -> Command {
    let mut command = clean_command("/usr/sbin/runuser");
    command.args(["-u", "compute-pool", "--"]);
    command
}

async fn success_output(command: &mut Command) -> Result<Vec<u8>> {
    let output = timeout(Duration::from_secs(35), command.output()).await??;
    ensure!(
        output.status.success(),
        "machine enrollment operation failed"
    );
    Ok(output.stdout)
}

fn read_bounded(path: &Path) -> Result<Vec<u8>> {
    runtime::trusted(path)?;
    let file = net::open_leaf(path)?;
    let mut bytes = Vec::new();
    file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= LIMIT, "provider configuration is too large");
    Ok(bytes)
}

pub(crate) fn site_origin() -> Result<reqwest::Url> {
    serde_json::from_slice::<Profile>(&read_bounded(Path::new(PROFILE))?)?.validate()
}

pub(crate) fn public_registration() -> Option<serde_json::Value> {
    let bytes = read_bounded(&Path::new(CONFIG).join("registration.json")).ok()?;
    let registration: Registration = serde_json::from_slice(&bytes).ok()?;
    serde_json::to_value(registration).ok()
}

fn install_once(path: &Path, bytes: &[u8]) -> Result<()> {
    if path.symlink_metadata().is_ok() {
        ensure!(
            read_bounded(path)? == bytes,
            "existing provider configuration differs"
        );
        return Ok(());
    }
    let parent = path
        .parent()
        .context("configuration directory is missing")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(path)?;
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

async fn enrolled_identity(
    url: &reqwest::Url,
    ca: &Path,
    uid: u32,
    token: &str,
) -> Result<Identity> {
    if Path::new(IDENTITY).symlink_metadata().is_err() {
        // The token is available only to root and the dedicated worker account.
        // It never enters process arguments, the environment, or the provider's persistent state.
        let staging = tempfile::tempdir_in("/run")?;
        let secret = staging.path().join("token");
        net::private(&secret, token)?;
        fs::set_permissions(staging.path(), fs::Permissions::from_mode(0o711))?;
        std::os::unix::fs::chown(&secret, Some(uid), None)?;
        success_output(
            as_worker()
                .arg(AGENT)
                .args(["--url", url.as_str(), "--ca"])
                .arg(ca)
                .arg("--token")
                .arg(&secret)
                .args(["enroll", IDENTITY]),
        )
        .await?;
    }
    // Avoid opening worker-owned paths as root, including after an interrupted setup.
    let bytes = success_output(as_worker().args([
        "/usr/bin/head",
        "-c",
        "65537",
        "/var/lib/compute-pool-agent/identity/identity.json",
    ]))
    .await?;
    ensure!(bytes.len() <= LIMIT, "enrolled identity is too large");
    Ok(serde_json::from_slice(&bytes)?)
}

/// Fixed package entry point invoked after the OS authenticates a local administrator.
pub async fn enroll() -> Result<()> {
    // SAFETY: geteuid has no preconditions.
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "Ubuntu administrator approval is required"
    );
    let mut token = String::new();
    timeout(
        Duration::from_secs(5),
        tokio::io::stdin().take(65).read_to_string(&mut token),
    )
    .await??;
    ensure!(valid_token(&token), "invalid enrollment token");
    let profile_bytes = read_bounded(Path::new(PROFILE))?;
    let profile: Profile = serde_json::from_slice(&profile_bytes)?;
    let url = profile.validate()?;
    let config = Path::new(CONFIG);
    let state = Path::new(STATE);
    runtime::trusted(config)?;
    runtime::trusted(state)?;
    let _lock = local_journal::try_lock(&config.join(".setup.lock"))?
        .context("another administrator is enrolling this machine")?;
    ensure!(
        config.join("agent.env").symlink_metadata().is_err(),
        "this machine is already configured"
    );
    let binding = config.join(".site-profile");
    if binding.symlink_metadata().is_err() {
        ensure!(
            Path::new(IDENTITY).symlink_metadata().is_err(),
            "an older machine identity already exists"
        );
    }
    install_once(&binding, digest(&profile_bytes).as_bytes())?;
    let ca = config.join("ca.pem");
    let dispatch = config.join("dispatch.pub");
    let publisher = config.join("publisher.pub");
    let policy = config.join("policy.json");
    install_once(&ca, profile.ca_pem.as_bytes())?;
    install_once(&dispatch, profile.dispatch_public.trim().as_bytes())?;
    install_once(&publisher, profile.publisher_public.trim().as_bytes())?;
    install_once(&policy, &serde_json::to_vec(&profile.policy)?)?;
    let uid_bytes =
        success_output(clean_command("/usr/bin/id").args(["-u", "compute-pool"])).await?;
    let network_uid: u32 = std::str::from_utf8(&uid_bytes)?.trim().parse()?;
    ensure!(network_uid != 0, "expected a dedicated worker account");
    let managed = std::env::var_os("POOL_INSTALL_OWNER_UID").is_some();
    let operator_uid = if managed {
        use std::os::fd::AsFd;
        let uid: u32 = std::env::var("POOL_INSTALL_OWNER_UID")?.parse()?;
        let socket =
            std::os::unix::net::UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
        socket.set_nonblocking(true)?;
        let sender = tokio::net::UnixStream::from_std(socket)?.peer_cred()?.uid();
        ensure!(
            uid == sender && (1000..65534).contains(&uid),
            "wrong local owner"
        );
        uid
    } else {
        local_administrator()?
    };
    ensure!(
        operator_uid != network_uid,
        "the worker cannot act as its owner"
    );
    install_once(
        &config.join("operator.env"),
        format!("POOL_OPERATOR_UID={operator_uid}\n").as_bytes(),
    )?;
    if let Some(review) = &profile.bundled_cpu {
        bundled_cpu::install(&profile, review).await?;
    }
    let mut host = runtime::Host {
        node: Uuid::nil(),
        network_uid,
        runtime_sha256: profile.runtime_sha256,
        sidecar_hashes: profile.sidecar_hashes,
        policy,
        dispatch_public: dispatch,
        publisher_public: publisher,
        state: state.into(),
        minimum_free_disk_gib: profile.minimum_free_disk_gib,
    };
    host.doctor().await?;
    let identity = enrolled_identity(&url, &ca, network_uid, &token).await?;
    ensure!(
        identity.dispatch_public.trim() == profile.dispatch_public.trim(),
        "coordinator dispatch key differs from the installation profile"
    );
    host.node = identity.node;
    let registration = Registration {
        node: host.node,
        supervisor_public: supervisor::initialize_execution_key(state)?,
    };
    // Let the owner open the resource editor before the first offer goes live.
    supervisor::LocalAdmission::lock(state)?.pause_new()?;
    install_once(&config.join("host.json"), &serde_json::to_vec(&host)?)?;
    install_once(
        &config.join("registration.json"),
        &serde_json::to_vec(&registration)?,
    )?;
    let peers = profile
        .private_peers
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // Last file is the systemd readiness gate. The helper never starts either unit.
    let mut environment = format!(
        "POOL_URL={url}\nPOOL_CA=/etc/compute-pool/ca.pem\nPOOL_NETWORK_SCOPE=private-lan\nPOOL_PUBLIC_PEERS=deny\nPOOL_ALLOWED_PRIVATE_PEERS={peers}\n",
    );
    if let Some(bind) = profile.provider_bind {
        environment.push_str(&format!("POOL_PEER_BIND={bind}\n"));
    }
    install_once(&config.join("agent.env"), environment.as_bytes())?;
    if managed {
        drop(_lock);
        activate_for(operator_uid).await?;
    }
    Ok(())
}

fn local_administrator() -> Result<u32> {
    let uid: u32 = std::env::var("PKEXEC_UID")
        .context("open CoreKarma as the local machine owner")?
        .parse()?;
    ensure!(
        uid > 0 && uid != u32::MAX,
        "a local machine owner is required"
    );
    Ok(uid)
}

/// Start the packaged worker and remember the owner's explicit opt-in.
pub async fn activate() -> Result<()> {
    // SAFETY: geteuid has no preconditions.
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "Ubuntu administrator approval is required"
    );
    activate_for(local_administrator()?).await
}

async fn activate_for(owner: u32) -> Result<()> {
    let config = Path::new(CONFIG);
    let recorded = format!("POOL_OPERATOR_UID={owner}\n");
    ensure!(
        read_bounded(&config.join("operator.env"))? == recorded.as_bytes(),
        "only the authorized local owner can activate sharing"
    );
    let _lock = local_journal::try_lock(&config.join(".setup.lock"))?
        .context("another owner operation is in progress")?;
    let host = supervisor::load_host(&config.join("host.json"))?;
    host.doctor().await?;
    success_output(clean_command("/usr/bin/systemctl").args(["enable", WORKER_UNIT])).await?;
    if let Err(error) =
        success_output(clean_command("/usr/bin/systemctl").args(["start", WORKER_UNIT])).await
    {
        success_output(clean_command("/usr/bin/systemctl").args(["disable", WORKER_UNIT]))
            .await
            .context("failed to undo automatic startup after worker start failed")?;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_exactly_the_coordinator_enrollment_format() {
        let valid = "0123456789abcdef".repeat(4);
        assert!(valid_token(&valid));
        assert!(!valid_token(&format!("{valid}\n")));
        assert!(!valid_token(&valid[..63]));
        assert!(!valid_token(&"A".repeat(64)));
    }
}
