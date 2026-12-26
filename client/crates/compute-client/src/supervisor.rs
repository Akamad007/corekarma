use crate::{
    net,
    runtime::{self, Executor, Host, Inventory},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{Envelope, generate_signing_key, sign, verify, verifying},
    domain::*,
    wire::*,
};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};
use uuid::Uuid;
const FRAME: usize = MAX_BLOB * 2;
const OPERATOR_REQUEST_LIMIT: usize = 256 * 1024;
const OPERATOR_CONNECTIONS: usize = 8;
const MANIFEST_LIMIT: usize = 16 * 1024;
const RUNTIME_INSPECTION_LIMIT: Duration = Duration::from_secs(3);
const GPU_VRAM_DEFERRED: &str = "gpu-vram-deferred";
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    Health,
    Inventory,
    AdmissionSnapshot,
    CapacityEvidence {
        challenge: compute_protocol::capacity::Challenge,
    },
    CoordinatorContact,
    Run {
        dispatch: Box<Dispatch>,
        grant: Envelope,
        transfer: Box<compute_protocol::peer::TransferProof>,
        input: String,
    },
    Recover,
    RecoveryPending,
    RecoverAttempt {
        attempt: Uuid,
    },
    Known {
        attempt: Uuid,
    },
    Renew {
        grant: Envelope,
    },
    Abort {
        grant: Envelope,
    },
    Ack {
        attempt: Uuid,
    },
}

#[derive(Serialize, Deserialize)]
pub enum AdmissionSnapshot {
    Report {
        poll: Box<Poll>,
        block: Option<AdmissionBlock>,
    },
    Closed(AdmissionClosed),
}

impl AdmissionSnapshot {
    async fn read(host: &Host, admissions: &Admissions) -> Result<Self> {
        let (mut policy, shared, minimum) = host.effective_sharing()?;
        let block = if net::stop_marker(&host.state.join("STOP")) {
            Some(AdmissionBlock::LocalStop)
        } else if policy.paused || net::stop_marker(&host.state.join("PAUSE")) {
            Some(AdmissionBlock::LocalPause)
        } else if !disk_admits(&host.state, minimum)? {
            Some(AdmissionBlock::LowDisk)
        } else {
            match admission_records(host, admissions) {
                Ok(records) if records.len() >= usize::from(policy.concurrency) => {
                    Some(AdmissionBlock::WorkerLimit)
                }
                Ok(_) => None,
                Err(_) => Some(AdmissionBlock::LocalRecovery),
            }
        };
        policy.paused = block.is_some();
        Ok(
            match inspect_runtime(host.inspect_offer(&policy, shared)).await {
                Ok(capacity) => Self::Report {
                    poll: Box::new(Poll {
                        protocol: compute_protocol::PROTOCOL,
                        capacity,
                        policy,
                    }),
                    block,
                },
                Err(problem) => {
                    tracing::debug!(%problem, "local runtime cannot accept work");
                    Self::Closed(AdmissionClosed {
                        protocol: compute_protocol::PROTOCOL,
                        block: block.unwrap_or(AdmissionBlock::RuntimeUnavailable),
                    })
                }
            },
        )
    }
}

fn disk_admits(state: &Path, minimum: u32) -> Result<bool> {
    match net::disk_headroom_with_floor(state, 0, minimum) {
        Ok(()) => Ok(true),
        Err(error) if net::disk_capacity_exhausted(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    pub id: Uuid,
    pub tenant: Uuid,
    pub finish: Option<Finish>,
    pub proof: Option<Envelope>,
    pub output: Option<String>,
    pub output_stored_at: Option<SystemTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loss_proof: Option<Envelope>,
}
#[derive(Serialize, Deserialize)]
enum Reply {
    Ok(serde_json::Value),
    Denied(String),
    SharingDenied(SharingEditError),
    AdmissionChanged,
}

#[derive(Debug)]
pub(crate) struct AdmissionChanged;

impl std::fmt::Display for AdmissionChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Machine admission changed. Refresh its status and review before resuming.")
    }
}

impl std::error::Error for AdmissionChanged {}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(crate) enum SharingEditError {
    Changed,
    Invalid,
}

impl SharingEditError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Changed => "sharing_changed",
            Self::Invalid => "sharing_invalid",
        }
    }
}

impl std::fmt::Display for SharingEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Changed => "Sharing settings or administrator limits changed. Refresh and review the current choices before saving.",
            Self::Invalid => "These choices exceed the administrator policy. Check allowed resources, worker totals, pools, and sharing hours.",
        })
    }
}

impl std::error::Error for SharingEditError {}
#[derive(Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum OperatorOp {
    Status,
    Hardware,
    Pause,
    Drain,
    Resume { admission_revision: String },
    Stop,
    SaveSharing { update: Box<runtime::SharingUpdate> },
}

pub async fn operator_request(socket: &Path, op: OperatorOp) -> Result<serde_json::Value> {
    let mut stream = UnixStream::connect(socket).await?;
    ensure!(
        stream.peer_cred()?.uid() == 0,
        "operator socket must be owned by the root supervisor"
    );
    write_limited(&mut stream, &op, OPERATOR_REQUEST_LIMIT).await?;
    match read(&mut stream).await? {
        Reply::Ok(value) => Ok(value),
        Reply::Denied(reason) => anyhow::bail!(reason),
        Reply::SharingDenied(error) => Err(error.into()),
        Reply::AdmissionChanged => Err(AdmissionChanged.into()),
    }
}

/// Serialize marker changes made by the operator socket and local root commands.
pub struct LocalAdmission<'a> {
    state: &'a Path,
    _lock: fs::File,
}

impl<'a> LocalAdmission<'a> {
    fn lock_file(state: &Path) -> Result<fs::File> {
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(state.join("admission.lock"))?;
        ensure!(lock.metadata()?.is_file(), "invalid admission lock");
        Ok(lock)
    }

    pub fn lock(state: &'a Path) -> Result<Self> {
        let lock = Self::lock_file(state)?;
        lock.lock()?;
        Ok(Self { state, _lock: lock })
    }

    fn marker(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let path = self.state.join(name);
        if !net::stop_marker(&path) {
            return Ok(None);
        }
        Ok(Some(net::bounded_file(&path)?))
    }

    fn snapshot(&self, node: Uuid) -> Result<(&'static str, Option<String>)> {
        let stop = self.marker("STOP")?;
        let pause = self.marker("PAUSE")?;
        let mode = if stop.is_some() {
            "stopped"
        } else if let Some(marker) = pause.as_deref() {
            if marker.split(|byte| *byte == b'\n').next() == Some(b"drain") {
                "draining"
            } else {
                "paused"
            }
        } else {
            return Ok(("enabled", None));
        };
        Ok((
            mode,
            Some(digest(&serde_jcs::to_vec(&(node, stop, pause))?)),
        ))
    }

    fn replace(&self, name: &str, mode: &str) -> Result<()> {
        let revision = Uuid::new_v4();
        let temporary = self.state.join(format!("admission-{revision}.tmp"));
        let result = net::private(&temporary, format!("{mode}\n{revision}"))
            .and_then(|()| fs::rename(&temporary, self.state.join(name)).map_err(Into::into));
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result?;
        sync_parent(self.state)
    }

    pub fn stop(&self) -> Result<()> {
        self.replace("STOP", "stop")
    }

    fn close(&self, mode: &str) -> Result<()> {
        if !net::stop_marker(&self.state.join("STOP")) {
            self.replace("PAUSE", mode)?;
            tracing::info!(mode, "local admission closed");
        }
        Ok(())
    }

    pub fn pause_new(&self) -> Result<()> {
        self.close("pause")
    }

    pub fn drain(&self) -> Result<()> {
        self.close("drain")
    }

    pub fn resume(&self) -> Result<()> {
        self.resume_checked(None)
    }

    fn resume_checked(&self, node: Option<Uuid>) -> Result<()> {
        // A STOP must remain visible to independent guards until every attempt
        // has a durable termination record, even during a coordinator outage.
        if self.marker("STOP")?.is_some() {
            for id in pending_records(self.state)? {
                read_manifest(self.state, id, node)?;
                ensure!(
                    journal_marker(&journal_path(self.state, id).join("terminated"))?,
                    "termination not confirmed for attempt {id}"
                );
            }
        }
        for name in ["PAUSE", "STOP"] {
            match fs::remove_file(self.state.join(name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        sync_parent(self.state)
    }
}

async fn inspect_runtime(
    inspection: impl Future<Output = Result<Capacity>>,
) -> Result<Capacity, runtime::RuntimeIssue> {
    use runtime::RuntimeIssue;
    match tokio::time::timeout(RUNTIME_INSPECTION_LIMIT, inspection).await {
        Ok(Ok(capacity)) => Ok(capacity),
        Ok(Err(error)) => Err(error
            .downcast_ref::<RuntimeIssue>()
            .copied()
            .unwrap_or(RuntimeIssue::Unknown)),
        Err(_) => Err(RuntimeIssue::TimedOut),
    }
}

async fn operator_status(
    h: &Host,
    admissions: &Admissions,
    contact: i64,
    probe_runtime: bool,
) -> Result<serde_json::Value> {
    let ceiling: Policy = net::load(&h.policy)?;
    let policy_sha256 = digest(&serde_jcs::to_vec(&ceiling)?);
    let sharing = h.sharing_state();
    let selection_revision = sharing.as_ref().ok().map(|state| state.revision.clone());
    let stored = sharing.and_then(|state| state.selection);
    let selection = stored.as_ref().ok().cloned().flatten();
    let effective = stored.and_then(|selection| {
        h.disk_minimum(selection.as_ref())?;
        Host::constrain_sharing(ceiling.clone(), selection)
    });
    let invalid_selection = effective.is_err();
    let mut policy = effective
        .map(|(policy, _)| policy)
        .unwrap_or_else(|_| ceiling.clone());
    if invalid_selection {
        policy.paused = true;
    }
    let now = UtcInstant::now();
    let availability = policy.availability(now)?;
    let (mode, admission_revision) = LocalAdmission::lock(&h.state)?.snapshot(h.node)?;
    let capacity_check = h
        .effective_sharing()
        .and_then(|(_, mut offered, _)| {
            offered.gpus = 0;
            let reading = crate::capacity::read(&h.state)?;
            Ok(serde_json::json!({
                "matches_offer": offered.fits(&reading.detected),
                "offered": offered, "detected": reading.detected, "usable": reading.usable
            }))
        })
        .ok();
    let disk = h
        .disk_minimum(selection.as_ref())
        .and_then(|minimum| {
            let (_, available) = net::disk_space(&h.state)?;
            Ok(serde_json::json!({
                "minimum_free_gib":minimum,
                "available_mib":available / (1024 * 1024),
                "ready":available >= net::required_free_disk(0,minimum)
            }))
        })
        .ok();
    let inventory = journal_inventory(&h.state)?;
    let mut unreadable = inventory.unreadable;
    let mut unreconciled = 0;
    let mut tasks = Vec::new();
    for id in inventory.pending {
        match operator_attempt(h, id, mode, admissions.is_running(id)) {
            Ok((task, needs_cleanup)) => {
                tasks.push(task);
                unreconciled += usize::from(needs_cleanup);
            }
            Err(_) if matches!(journal(h, id).try_exists(), Ok(false)) => (),
            Err(_) => unreadable += 1,
        }
    }
    // Stop confirmation comes from the journals. Keep it available even if
    // Docker or runtime verification is slow or unavailable.
    use runtime::RuntimeIssue;
    let (runtime, runtime_issue) = if mode == "stopped" {
        (None, Some(RuntimeIssue::SkippedStopped))
    } else if probe_runtime {
        match inspect_runtime(h.inspect()).await {
            Ok(capacity) => (Some(capacity), None),
            Err(issue) => (None, Some(issue)),
        }
    } else {
        (None, None)
    };
    Ok(serde_json::json!({
        "capacity_check":capacity_check,"disk":disk,"disk_minimum_floor_gib":h.minimum_free_disk_gib,
        "node":h.node,"sampled_at":now,"local_mode":mode,"admission_revision":admission_revision,"policy":policy,
        "inside_hours":availability.inside_hours,
        "availability_date":availability.local_date,
        "date_exception_active":availability.date_exception_active,
        "date_exception_limit":MAX_PROVIDER_DATE_EXCEPTIONS,
        "next_change":availability.next_change.map(|time| time.to_utc()),
        "next_change_local":availability.next_change,
        "finish_by_local":availability.finish_by,
        "runtime":runtime,"runtime_issue":runtime_issue,"tasks":tasks,
        "attempt_journals":{"acknowledged":inventory.acknowledged.len(),"unreadable":unreadable,"unreconciled":unreconciled},
        "ceiling":ceiling,"policy_sha256":policy_sha256,"selection":selection,"invalid_selection":invalid_selection,
        "selection_revision":selection_revision,
        "last_coordinator_contact":UtcInstant::from_timestamp(contact, 0).filter(|_| contact != 0),
    }))
}

fn operator_attempt(
    h: &Host,
    id: Uuid,
    mode: &str,
    running: bool,
) -> Result<(serde_json::Value, bool)> {
    let manifest = journal_manifest(h, id)?;
    let path = journal(h, id);
    let terminated = journal_marker(&path.join("terminated"))?;
    let state = if !terminated {
        if mode == "stopped" {
            "termination_unconfirmed"
        } else if !running {
            "reconciliation_pending"
        } else {
            "in_progress"
        }
    } else if journal_marker(&path.join("execution-proof"))?
        || journal_marker(&path.join("finish"))?
    {
        "report_pending"
    } else {
        "stopped"
    };
    Ok((
        serde_json::json!({
            "job":manifest.job, "attempt":id, "template":manifest.template.kind,
            "resources":manifest.resources, "gpu_uuids":manifest.gpu_uuids, "state":state,
        }),
        !terminated && !running,
    ))
}

async fn operator_control(h: &Host, op: OperatorOp) -> Result<()> {
    let admission = LocalAdmission::lock(&h.state)?;
    match op {
        OperatorOp::Status | OperatorOp::Hardware => return Ok(()),
        OperatorOp::Pause => admission.pause_new()?,
        OperatorOp::Drain => admission.drain()?,
        OperatorOp::Stop => {
            admission.stop()?;
            tracing::info!(node = %h.node, "local stop requested");
            // Running attempts already have independent guards that observe STOP.
        }
        OperatorOp::SaveSharing { update } => {
            let update = *update;
            // The admission lock covers the revision check and atomic rename.
            let current = h.sharing_state()?;
            let mut baseline: Policy = net::load(&h.policy)?;
            ensure!(
                update.expected_revision == current.revision
                    && update.selection.policy_sha256 == digest(&serde_jcs::to_vec(&baseline)?),
                SharingEditError::Changed
            );
            h.disk_minimum(Some(&update.selection))
                .context(SharingEditError::Invalid)?;
            update
                .selection
                .clone()
                .apply(&mut baseline)
                .context(SharingEditError::Invalid)?;
            let saved = runtime::SavedSharing {
                version: Uuid::new_v4(),
                selection: update.selection,
            };
            let path = h
                .state
                .join(format!("operator-policy-{}.tmp", Uuid::new_v4()));
            net::private(&path, serde_json::to_vec(&saved)?)?;
            fs::rename(path, h.selection_path())?;
            sync_parent(&h.state)?;
            tracing::info!(node = %h.node, "local sharing selection saved");
        }
        OperatorOp::Resume { admission_revision } => {
            let (_, current_revision) = admission.snapshot(h.node)?;
            ensure!(
                current_revision.as_deref() == Some(admission_revision.as_str()),
                AdmissionChanged
            );
            let policy = h.effective_policy()?;
            ensure!(!policy.paused, "the administrator policy is paused");
            admission.resume_checked(Some(h.node))?;
            tracing::info!(node = %h.node, "local pause and stop cleared");
        }
    }
    Ok(())
}

/// Recover stopping attempts without a live supervisor request, including after
/// a supervisor restart. Live Run requests own their journals and reconcile
/// after their independent guard observes STOP.
async fn reconcile_stopped_attempts(h: &Host, admissions: &Admissions) -> Result<()> {
    for id in journal_inventory(&h.state)?.pending {
        if let Err(error) = reconcile_idle_attempt(h, admissions, id, true).await {
            tracing::warn!(attempt=%id, reason = crate::diagnostics::failure(&error), "local stop awaiting confirmed cleanup");
        }
    }
    Ok(())
}

async fn watch_operator_stop(h: &Host, admissions: &Admissions, wake: &tokio::sync::Notify) {
    loop {
        if !net::stop_marker(&h.state.join("STOP")) {
            wake.notified().await;
            continue;
        }
        if let Err(error) = reconcile_stopped_attempts(h, admissions).await {
            tracing::warn!(
                reason = crate::diagnostics::failure(&error),
                "could not reconcile stopped attempts"
            );
        }
        tokio::select! {
            () = wake.notified() => (),
            () = tokio::time::sleep(Duration::from_secs(5)) => (),
        }
    }
}

async fn reply_to_operator(mut stream: UnixStream, outcome: Result<serde_json::Value>) {
    let reply = match outcome {
        Ok(data) => Reply::Ok(data),
        Err(error) if error.is::<AdmissionChanged>() => Reply::AdmissionChanged,
        Err(error) => match error.downcast_ref::<SharingEditError>() {
            Some(error) => Reply::SharingDenied(*error),
            None => {
                tracing::warn!(
                    reason = crate::diagnostics::failure(&error),
                    "local operator action could not be confirmed"
                );
                Reply::Denied("Local action could not be confirmed".into())
            }
        },
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), write(&mut stream, &reply)).await;
}

async fn operator_loop(
    listener: UnixListener,
    owner: u32,
    host: std::sync::Arc<Host>,
    admissions: std::sync::Arc<Admissions>,
    contact: std::sync::Arc<std::sync::atomic::AtomicI64>,
    stop_wake: std::sync::Arc<tokio::sync::Notify>,
) -> Result<()> {
    use std::sync::{Arc, atomic::Ordering};
    use tokio::sync::Semaphore;

    let connections = Arc::new(Semaphore::new(OPERATOR_CONNECTIONS));
    let status_slot = Arc::new(Semaphore::new(1));
    let hardware_slot = Arc::new(Semaphore::new(1));
    loop {
        let (mut stream, _) = listener.accept().await?;
        if !stream.peer_cred().is_ok_and(|cred| cred.uid() == owner) {
            continue;
        }
        let Ok(connection) = connections.clone().try_acquire_owned() else {
            continue;
        };
        let host = host.clone();
        let admissions = admissions.clone();
        let contact = contact.clone();
        let stop_wake = stop_wake.clone();
        let status_slot = status_slot.clone();
        let hardware_slot = hardware_slot.clone();
        tokio::spawn(async move {
            // One interrupted request or unread reply must not hold the listener.
            let _connection = connection;
            let Ok(Ok(op)) = tokio::time::timeout(
                Duration::from_secs(3),
                read_limited(&mut stream, OPERATOR_REQUEST_LIMIT),
            )
            .await
            else {
                return;
            };
            let outcome = match op {
                OperatorOp::Status => match status_slot.try_acquire_owned() {
                    Ok(_inspection) => {
                        operator_status(&host, &admissions, contact.load(Ordering::Relaxed), true)
                            .await
                    }
                    Err(_) => Err(anyhow::anyhow!("inspection already running")),
                },
                OperatorOp::Hardware => match hardware_slot.try_acquire_owned() {
                    Ok(inspection) => {
                        // Keep the slot if the caller times out while NVML is still blocked.
                        match tokio::task::spawn_blocking(move || {
                            let _inspection = inspection;
                            crate::gpu::inspect()
                        })
                        .await
                        {
                            Ok(outcome) => outcome,
                            Err(error) => Err(error.into()),
                        }
                    }
                    Err(_) => Err(anyhow::anyhow!("inspection already running")),
                },
                OperatorOp::Stop => operator_control(&host, OperatorOp::Stop).await.map(|()| {
                    stop_wake.notify_one();
                    serde_json::json!({"local_mode":"stopped","admission_closed":true})
                }),
                op => match operator_control(&host, op).await {
                    Ok(()) => {
                        operator_status(&host, &admissions, contact.load(Ordering::Relaxed), false)
                            .await
                    }
                    Err(error) => Err(error),
                },
            };
            reply_to_operator(stream, outcome).await;
        });
    }
}

async fn read<T: DeserializeOwned>(s: &mut UnixStream) -> Result<T> {
    read_limited(s, FRAME).await
}

async fn read_limited<T: DeserializeOwned>(s: &mut UnixStream, limit: usize) -> Result<T> {
    let n = s.read_u32().await? as usize;
    ensure!(n <= limit, "IPC frame too large");
    let mut data = vec![0; n];
    s.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}
async fn write(s: &mut UnixStream, t: &impl Serialize) -> Result<()> {
    write_limited(s, t, FRAME).await
}

async fn write_limited(s: &mut UnixStream, t: &impl Serialize, limit: usize) -> Result<()> {
    let b = serde_json::to_vec(t)?;
    ensure!(b.len() <= limit, "IPC frame too large");
    s.write_u32(b.len() as u32).await?;
    s.write_all(&b).await?;
    Ok(())
}
pub async fn request<T: DeserializeOwned>(socket: &Path, op: Op) -> Result<T> {
    let mut s = UnixStream::connect(socket).await?;
    ensure!(s.peer_cred()?.uid() == 0, "untrusted local helper");
    write(&mut s, &op).await?;
    match read(&mut s).await? {
        Reply::Ok(v) => Ok(serde_json::from_value(v)?),
        Reply::Denied(reason) => anyhow::bail!("{reason}"),
        Reply::SharingDenied(error) => Err(error.into()),
        Reply::AdmissionChanged => Err(AdmissionChanged.into()),
    }
}
fn journal(h: &Host, id: Uuid) -> PathBuf {
    journal_path(&h.state, id)
}

fn journal_path(state: &Path, id: Uuid) -> PathBuf {
    state.join("attempts").join(id.to_string())
}

#[derive(Default)]
struct JournalInventory {
    pending: Vec<Uuid>,
    acknowledged: Vec<Uuid>,
    unreadable: usize,
}

fn journal_marker(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(metadata.is_file(), "unexpected attempt journal marker");
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn journal_inventory(state: &Path) -> Result<JournalInventory> {
    let mut inventory = JournalInventory::default();
    for entry in fs::read_dir(state.join("attempts"))? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|name| name.parse::<Uuid>().ok())
            .filter(|id| name == id.to_string().as_str())
        else {
            inventory.unreadable += 1;
            continue;
        };
        if !entry.file_type()?.is_dir() {
            inventory.unreadable += 1;
            continue;
        }
        let path = entry.path();
        match journal_marker(&path.join("ack")) {
            Ok(true) if matches!(journal_marker(&path.join("terminated")), Ok(true)) => {
                inventory.acknowledged.push(id);
            }
            Ok(false) => inventory.pending.push(id),
            _ => inventory.unreadable += 1,
        }
    }
    inventory.pending.sort_unstable();
    Ok(inventory)
}

fn records(h: &Host) -> Result<Vec<Uuid>> {
    pending_records(&h.state)
}

pub(crate) fn pending_records(state: &Path) -> Result<Vec<Uuid>> {
    let inventory = journal_inventory(state)?;
    ensure!(inventory.unreadable == 0, "attempt journal needs review");
    Ok(inventory.pending)
}

/// Root-only fallback when the operator socket is unavailable. Persist STOP
/// first. One damaged journal must not skip cleanup of other valid attempts.
pub async fn stop_local(state: &Path) -> Result<()> {
    runtime::trusted(state)?;
    LocalAdmission::lock(state)?.stop()?;
    tracing::info!("local stop requested");
    let inventory = journal_inventory(state)?;
    let mut unresolved = inventory.unreadable;
    for id in inventory.pending {
        if let Err(error) = expire_unfinished(state, id).await {
            unresolved += 1;
            tracing::warn!(attempt=%id, reason=crate::diagnostics::failure(&error), "local stop needs review");
        }
    }
    ensure!(
        unresolved == 0,
        "stop remains active. Check the supervisor for {unresolved} unresolved journal entries"
    );
    Ok(())
}

async fn expire_unfinished(state: &Path, id: Uuid) -> Result<()> {
    if !journal_marker(&journal_path(state, id).join("terminated"))? {
        let manifest = read_manifest(state, id, None)?;
        runtime::expire(state, manifest.node, id).await?;
    }
    Ok(())
}

fn ready_to_recover(h: &Host, admissions: &Admissions, id: Uuid) -> Result<bool> {
    let path = journal(h, id);
    if admissions.contains(id) {
        return Ok(false);
    }
    match fs::symlink_metadata(&path) {
        Ok(metadata) => ensure!(metadata.is_dir(), "unexpected attempt journal type"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    }
    Ok(!journal_marker(&path.join("ack"))? && journal_marker(&path.join("terminated"))?)
}

fn recover_confirmed(h: &Host, admissions: &Admissions, id: Uuid) -> Result<Option<Saved>> {
    ready_to_recover(h, admissions, id)?
        .then(|| saved(h, id, &execution_key(&h.state)?))
        .transpose()
}
fn sync_parent(p: &Path) -> Result<()> {
    fs::File::open(p)?.sync_all()?;
    Ok(())
}
fn output_time(dir: &Path) -> Result<Option<SystemTime>> {
    if let Some(time) = net::load_optional(&dir.join("output-expired-at"))? {
        return Ok(Some(time));
    }
    match fs::symlink_metadata(dir.join("output")) {
        Ok(meta) if meta.is_file() => Ok(Some(meta.modified()?)),
        Ok(_) => anyhow::bail!("unexpected journal output file type"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn expire_output(dir: &Path, stored_at: SystemTime) -> Result<bool> {
    if stored_at.elapsed()? < crate::peer::MAX_RESULT_RETENTION {
        return Ok(false);
    }
    // Record expiry before deleting the bytes so recovery can distinguish it from loss.
    let expired = dir.join("output-expired-at");
    if !expired.try_exists()? {
        let staging = dir.join(format!("output-expired-{}.tmp", Uuid::new_v4()));
        net::private(&staging, serde_json::to_vec(&stored_at)?)?;
        fs::rename(staging, &expired)?;
        sync_parent(dir)?;
    }
    clear_output(dir)?;
    Ok(true)
}

fn saved(h: &Host, id: Uuid, key: &SigningKey) -> Result<Saved> {
    let p = journal(h, id);
    let manifest = journal_manifest(h, id)?;
    let tenant = manifest.tenant;
    let proof: Option<Envelope> = match net::load_optional(&p.join("execution-proof")) {
        // Older helpers wrote the proof in place before creating the finish file.
        Err(error) if error.is::<serde_json::Error>() && !p.join("finish").try_exists()? => None,
        other => other?,
    };
    if let Some(proof) = proof {
        let record: ExecutionRecord =
            verify(&key.verifying_key(), "supervisor-execution-v1", &proof)?;
        ensure!(
            record.manifest_sha256 == digest(&serde_jcs::to_vec(&manifest)?)
                && record.finish.attempt == id
                && record.finish.fence == manifest.fence,
            "journal completion scope mismatch"
        );
        let output = p.join("output");
        let stored_at = output_time(&p)?;
        let (output, loss_proof) = if let Some(stored_at) = stored_at
            && expire_output(&p, stored_at)?
        {
            (None, None)
        } else {
            let bytes = match stored_at {
                Some(_) => net::matching_file(
                    &output,
                    record.finish.output_bytes,
                    &record.finish.output_sha256,
                )?,
                None => None,
            };
            match bytes {
                Some(bytes) => (Some(STANDARD.encode(bytes)), None),
                None => (None, Some(sign(key, RESULT_LOSS_PURPOSE, &record)?)),
            }
        };
        Ok(Saved {
            id,
            tenant,
            finish: Some(record.finish),
            proof: Some(proof),
            output,
            output_stored_at: stored_at,
            loss_proof,
        })
    } else {
        clear_output(&p)?;
        Ok(Saved {
            id,
            tenant,
            finish: None,
            proof: Some(
                if let Some(failure) = net::load_optional::<
                    compute_protocol::gpu_memory::GpuMemoryFailure,
                >(&p.join("gpu-memory"))?
                {
                    ensure!(
                        journal_marker(&p.join("terminated"))?
                            && failure.termination == TerminationRecord::for_manifest(&manifest)?
                            && manifest.gpu_uuids.as_slice() == [failure.gpu_uuid.as_str()],
                        "GPU failure journal not confirmed or outside scope"
                    );
                    sign(key, compute_protocol::gpu_memory::PROOF_PURPOSE, &failure)?
                } else if journal_marker(&p.join(GPU_VRAM_DEFERRED))? {
                    ensure!(
                        journal_marker(&p.join("terminated"))?
                            && manifest.resources.gpus == 1
                            && manifest.gpu_uuids.len() == 1,
                        "GPU deferral journal not confirmed or outside scope"
                    );
                    sign(
                        key,
                        compute_protocol::gpu_memory::DEFERRED_PURPOSE,
                        &TerminationRecord::for_manifest(&manifest)?,
                    )?
                } else if fs::read(p.join("terminated"))? == b"capacity rejected" {
                    sign(
                        key,
                        compute_protocol::capacity::REJECTED_PURPOSE,
                        &TerminationRecord::for_manifest(&manifest)?,
                    )?
                } else {
                    stopped_receipt(key, &manifest)?
                },
            ),
            output: None,
            output_stored_at: None,
            loss_proof: None,
        })
    }
}
fn save_completion(
    h: &Host,
    m: &Manifest,
    key: &SigningKey,
    receipt: Finish,
    output: &[u8],
) -> Result<()> {
    let dir = journal(h, m.attempt);
    let record = ExecutionRecord {
        manifest_sha256: digest(&serde_jcs::to_vec(m)?),
        finish: receipt,
    };
    let proof = sign(key, "supervisor-execution-v1", &record)?;
    net::private(&dir.join("output"), output)?;
    // Preserve the marker expected by older helpers.
    net::private(&dir.join("finish"), serde_json::to_vec(&record.finish)?)?;
    sync_parent(&dir)?;
    net::publish_result(&dir.join("execution-proof"), &serde_json::to_vec(&proof)?)
}

fn compact(h: &Host, id: Uuid) -> Result<()> {
    let dir = journal(h, id);
    if !(journal_marker(&dir.join("ack"))? && journal_marker(&dir.join("terminated"))?) {
        return Ok(());
    }
    let m = journal_manifest(h, id)?;
    clear_output(&dir)?;
    clear_abort(h, id)?;
    // Never advance the floor through a still-open launch window.
    if UtcInstant::now() < m.launch_by {
        return Ok(());
    }
    let floor = h.state.join("closed-launch-ms");
    let old = closed_launch_floor(h)?;
    if m.launch_by.timestamp_millis() > old {
        let temp = h.state.join(format!("cutoff-{}.tmp", Uuid::new_v4()));
        net::private(&temp, m.launch_by.timestamp_millis().to_string())?;
        fs::rename(temp, &floor)?;
        sync_parent(&h.state)?;
    }
    let retired = h.state.join(format!("retired-{id}"));
    fs::rename(dir, &retired)?;
    sync_parent(&h.state.join("attempts"))?;
    sync_parent(&h.state)?;
    fs::remove_dir_all(retired)?;
    Ok(())
}

fn clear_abort(h: &Host, id: Uuid) -> Result<()> {
    remove_journal_file(&h.state, &h.state.join(format!("abort-{id}")))
}

fn canonical_uuid(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|id| id.to_string() == value)
}

fn uuid_temp(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|id| id.strip_suffix(".tmp"))
        .is_some_and(canonical_uuid)
}

fn clear_interrupted_cleanup(h: &Host) -> Result<()> {
    for entry in fs::read_dir(&h.state)? {
        let entry = entry?;
        let filename = entry.file_name();
        let Some(name) = filename.to_str() else {
            continue;
        };
        let kind = entry.file_type()?;
        let owned_dir = ["retired-", "journal-staging-"]
            .into_iter()
            .any(|prefix| name.strip_prefix(prefix).is_some_and(canonical_uuid));
        if kind.is_dir() && owned_dir {
            fs::remove_dir_all(entry.path())?;
            sync_parent(&h.state)?;
        } else if kind.is_file() && uuid_temp(name, "cutoff-") {
            remove_journal_file(&h.state, &entry.path())?;
        } else if kind.is_file()
            && (uuid_temp(name, "admission-") || uuid_temp(name, "operator-policy-"))
        {
            // A local command can still be about to commit this file.
            // Let it finish and retry on the next housekeeping tick.
            let lock = LocalAdmission::lock_file(&h.state)?;
            match lock.try_lock() {
                Ok(()) => remove_journal_file(&h.state, &entry.path())?,
                Err(fs::TryLockError::WouldBlock) => (),
                Err(fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
    }
    Ok(())
}

fn clear_attempt_staging(dir: &Path) -> Result<()> {
    let _lease_writer = runtime::lease_journal_lock()?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let proof_stage = name
            .strip_prefix(net::RESULT_STAGING_PREFIX)
            .is_some_and(|suffix| {
                suffix.len() == net::RESULT_STAGING_SUFFIX_LEN
                    && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
            });
        // Renewals write a UUID-named file before renaming it to lease.json.
        if (canonical_uuid(name) || uuid_temp(name, "output-expired-") || proof_stage)
            && entry.file_type()?.is_file()
        {
            remove_journal_file(dir, &entry.path())?;
        }
    }
    Ok(())
}

async fn cleanup_attempt_residue(h: &Host, admissions: &Admissions) -> Result<()> {
    {
        let _journal = admissions.journal.lock().await;
        if let Err(error) = clear_interrupted_cleanup(h) {
            tracing::warn!(
                reason = crate::diagnostics::failure(&error),
                "staging cleanup will retry"
            );
        }
    }
    for entry in fs::read_dir(h.state.join("attempts"))? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| Uuid::parse_str(name).ok()) else {
            continue;
        };
        if name != id.to_string().as_str() || !entry.file_type()?.is_dir() {
            continue;
        }
        let outcome = async {
            reconcile_idle_attempt(h, admissions, id, false).await?;
            let _journal = admissions.journal.lock().await;
            if admissions.contains(id) || !journal_marker(&path.join("terminated"))? {
                return Ok(());
            }
            clear_abort(h, id)?;
            if matches!(journal_marker(&path.join("ack")), Ok(true)) {
                compact(h, id)?;
                if !path.try_exists()? {
                    return Ok(());
                }
            }
            clear_attempt_staging(&path)?;
            if !path.join("execution-proof").try_exists()? {
                // A crash before proof publication cannot produce an accepted
                // result. Keep the termination journal for coordinator recovery.
                clear_output(&path)?;
                remove_journal_file(&path, &path.join("finish"))?;
            } else if let Some(stored_at) = output_time(&path)? {
                expire_output(&path, stored_at)?;
            }
            anyhow::Ok(())
        }
        .await;
        if let Err(error) = outcome {
            tracing::warn!(attempt=%id,reason = crate::diagnostics::failure(&error),"local attempt cleanup will retry");
        }
    }
    Ok(())
}

async fn reconcile_idle_attempt(
    h: &Host,
    admissions: &Admissions,
    id: Uuid,
    stopping: bool,
) -> Result<()> {
    let _attempt = {
        let _journal = admissions.journal.lock().await;
        if (stopping && !net::stop_marker(&h.state.join("STOP"))) || admissions.contains(id) {
            return Ok(());
        }
        let path = journal(h, id);
        if !path.try_exists()? || journal_marker(&path.join("terminated"))? {
            return Ok(());
        }
        admissions.track(id, Work::Cleanup)
    };
    // Docker and cgroup reconciliation can wait for seconds. Keep exclusive
    // ownership of this attempt without holding the shared journal lock.
    confirm_termination(h, id).await
}

async fn watch_residue(h: &Host, admissions: &Admissions) {
    let mut interval = tokio::time::interval(Duration::from_secs(15));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        if let Err(error) = cleanup_attempt_residue(h, admissions).await {
            tracing::warn!(
                reason = crate::diagnostics::failure(&error),
                "local job cleanup will retry"
            );
        }
    }
}

fn closed_launch_floor(h: &Host) -> Result<i64> {
    match fs::read_to_string(h.state.join("closed-launch-ms")) {
        Ok(v) => Ok(v.parse()?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(i64::MIN),
        Err(e) => Err(e.into()),
    }
}

fn journal_manifest(h: &Host, id: Uuid) -> Result<Manifest> {
    read_manifest(&h.state, id, Some(h.node))
}

fn read_manifest(state: &Path, id: Uuid, node: Option<Uuid>) -> Result<Manifest> {
    let m: Manifest = net::load(&journal_path(state, id).join("manifest"))?;
    ensure!(
        node.is_none_or(|expected| m.node == expected) && m.attempt == id,
        "journal ownership mismatch"
    );
    Ok(m)
}

fn write_journal(h: &Host, m: &Manifest, stopped: bool) -> Result<()> {
    let dir = journal(h, m.attempt);
    ensure!(!dir.exists(), "attempt already journaled");
    let manifest = serde_json::to_vec(m)?;
    ensure!(
        manifest.len() <= MANIFEST_LIMIT,
        "manifest exceeds local journal limit"
    );
    net::disk_headroom(&h.state, (MANIFEST_LIMIT + 8192) as u64)?;
    let stage = h.state.join(format!("journal-staging-{}", Uuid::new_v4()));
    fs::create_dir(&stage)?;
    net::private(&stage.join("manifest"), manifest)?;
    if stopped {
        net::private(&stage.join("terminated"), b"never launched")?;
    } else {
        net::private(&stage.join("container-owner"), Uuid::new_v4().to_string())?;
    }
    sync_parent(&stage)?;
    fs::rename(stage, &dir)?;
    sync_parent(dir.parent().context("journal parent")?)
}

async fn confirm_termination(h: &Host, id: Uuid) -> Result<()> {
    journal_manifest(h, id)?;
    let dir = journal(h, id);
    if !journal_marker(&dir.join("terminated"))? {
        runtime::reconciled(&h.state, h.node, id).await?;
        net::private(&dir.join("terminated"), b"confirmed")?;
        sync_parent(&dir)?;
        tracing::info!(attempt = %id, "local termination confirmed");
        // The timer may already have fired. Its original deadline remains a
        // safe fallback if systemd cannot retire it during cleanup.
        if dir.join("lease.json").is_file() && !runtime::retire_expiry_timer(h.node, id).await {
            tracing::debug!(attempt = %id, "expiry timer retirement unconfirmed");
        }
    }
    Ok(())
}

fn stop_order(h: &Host, grant: &Envelope) -> Result<Manifest> {
    ensure!(
        grant.payload.len() <= MANIFEST_LIMIT,
        "stop order exceeds local limit"
    );
    let key = verifying(&fs::read_to_string(&h.dispatch_public)?)?;
    let m: Manifest = verify(&key, "stop-attempt-v1", grant)?;
    ensure!(
        m.node == h.node
            && m.fence > 0
            && m.launch_by <= UtcInstant::now() + time::Duration::seconds(30),
        "stop scope mismatch"
    );
    Ok(m)
}

fn stopped_receipt(key: &SigningKey, m: &Manifest) -> Result<Envelope> {
    sign(
        key,
        "supervisor-terminated-v1",
        &TerminationRecord::for_manifest(m)?,
    )
}

async fn stop(h: &Host, admissions: &Admissions, grant: &Envelope) -> Result<Envelope> {
    let m = stop_order(h, grant)?;
    let journal_guard = admissions.journal.lock().await;
    let dir = journal(h, m.attempt);
    if admissions.contains(m.attempt) {
        ensure!(
            journal_manifest(h, m.attempt)? == m,
            "stop order differs from local attempt"
        );
        let marker = h.state.join(format!("abort-{}", m.attempt));
        if !marker.exists() {
            net::private(&marker, b"cancel")?;
            tracing::info!(attempt = %m.attempt, "signed stop requested");
        }
        anyhow::bail!("awaiting confirmed termination");
    }
    if dir.exists() {
        ensure!(
            m == journal_manifest(h, m.attempt)?,
            "stop manifest mismatch"
        );
        let _attempt = admissions.track(m.attempt, Work::Cleanup);
        drop(journal_guard);
        confirm_termination(h, m.attempt).await?;
    } else if m.launch_by.timestamp_millis() > closed_launch_floor(h)? {
        // No container was launched under this supervisor. The journal prevents
        // a delayed Run for this same signed attempt after confirming the stop.
        ensure!(
            fs::read_dir(h.state.join("attempts"))?
                .take(usize::from(MAX_PROVIDER_WORKERS) * 2)
                .count()
                < usize::from(MAX_PROVIDER_WORKERS) * 2,
            "stop journal full"
        );
        write_journal(h, &m, true)?;
    }
    stopped_receipt(&execution_key(&h.state)?, &m)
}
fn clear_output(dir: &Path) -> Result<()> {
    remove_journal_file(dir, &dir.join("output"))
}

fn remove_journal_file(dir: &Path, path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => sync_parent(dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}
#[derive(Default)]
struct Admissions {
    journal: tokio::sync::Mutex<()>,
    active: std::sync::Mutex<std::collections::BTreeMap<Uuid, Work>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Execution,
    Cleanup,
}

impl Admissions {
    fn contains(&self, attempt: Uuid) -> bool {
        self.active
            .lock()
            .expect("active attempts lock")
            .contains_key(&attempt)
    }

    fn is_running(&self, attempt: Uuid) -> bool {
        self.active
            .lock()
            .expect("active attempts lock")
            .get(&attempt)
            == Some(&Work::Execution)
    }

    fn track(&self, attempt: Uuid, work: Work) -> AttemptOperation<'_> {
        let claimed = self
            .active
            .lock()
            .expect("active attempts lock")
            .insert(attempt, work);
        assert!(claimed.is_none(), "attempt already has an active operation");
        AttemptOperation {
            admissions: self,
            attempt,
        }
    }
}

struct AttemptOperation<'a> {
    admissions: &'a Admissions,
    attempt: Uuid,
}

impl Drop for AttemptOperation<'_> {
    fn drop(&mut self) {
        self.admissions
            .active
            .lock()
            .expect("active attempts lock")
            .remove(&self.attempt);
    }
}

fn admission_records(h: &Host, admissions: &Admissions) -> Result<Vec<Manifest>> {
    records(h)?
        .into_iter()
        .map(|id| {
            ensure!(
                admissions.is_running(id) || journal_marker(&journal(h, id).join("terminated"))?,
                "previous attempt is awaiting resource reconciliation"
            );
            journal_manifest(h, id)
        })
        .collect()
}

fn check_reservation(
    reserved: &[Manifest],
    manifest: &Manifest,
    count_limit: u16,
    limits: Resources,
) -> Result<()> {
    ensure!(
        reserved.len() < usize::from(count_limit),
        "no free worker slot"
    );
    let request = &manifest.resources;
    ensure!(
        manifest.gpu_uuids.len() == usize::from(request.gpus),
        "missing GPU assignment"
    );
    let mut cpu = u64::from(request.cpu_millis);
    let mut ram = u64::from(request.ram_mib);
    let mut scratch = u64::from(request.scratch_mib);
    let mut gpus = u64::from(request.gpus);
    for attempt in reserved {
        ensure!(
            !attempt
                .gpu_uuids
                .iter()
                .any(|id| manifest.gpu_uuids.contains(id)),
            "GPU already assigned on this host"
        );
        cpu += u64::from(attempt.resources.cpu_millis);
        ram += u64::from(attempt.resources.ram_mib);
        scratch += u64::from(attempt.resources.scratch_mib);
        gpus += u64::from(attempt.resources.gpus);
    }
    ensure!(
        cpu <= u64::from(limits.cpu_millis)
            && ram <= u64::from(limits.ram_mib)
            && scratch <= u64::from(limits.scratch_mib)
            && gpus <= u64::from(limits.gpus),
        "shared host capacity exhausted"
    );
    Ok(())
}

async fn handle(h: &Host, admissions: &Admissions, op: Op) -> Result<serde_json::Value> {
    match op {
        Op::Health => Ok(serde_json::Value::Bool(true)),
        Op::Known { attempt } => Ok(serde_json::json!(
            journal(h, attempt).join("lease.json").is_file()
                && !journal(h, attempt).join("ack").exists()
        )),
        Op::Renew { grant } => {
            let r: Renewal = verify(
                &verifying(&fs::read_to_string(&h.dispatch_public)?)?,
                "lease",
                &grant,
            )?;
            let m: Manifest = net::load(&journal(h, r.attempt).join("manifest"))?;
            ensure!(
                r.node == h.node && r.fence == m.fence && r.until <= m.expires,
                "renewal mismatch"
            );
            runtime::local_lease(&h.state, r.attempt, r.until, None, m.recovery_s)?;
            Ok(serde_json::json!(true))
        }
        Op::Abort { grant } => Ok(serde_json::to_value(stop(h, admissions, &grant).await?)?),
        Op::CoordinatorContact => Ok(serde_json::Value::Null),
        Op::CapacityEvidence { challenge } => {
            use compute_protocol::capacity::{PURPOSE, Report};
            ensure!(
                challenge.node == h.node,
                "capacity challenge for another node"
            );
            let (policy, mut offered, _) = h.effective_sharing()?;
            offered.gpus = 0;
            let reading = crate::capacity::read(&h.state)?;
            let selected_gpus = policy.gpu_uuids.iter().cloned().collect();
            let detected_gpus = if policy.gpu_uuids.is_empty() {
                Vec::new()
            } else {
                let selected = policy.gpu_uuids;
                // CPU admission can be reviewed independently of unavailable GPUs.
                tokio::task::spawn_blocking(move || crate::gpu::selected_inventory(&selected))
                    .await?
                    .unwrap_or_default()
            };
            let report = Report {
                node: h.node,
                nonce: challenge.nonce,
                boot: fs::read_to_string("/proc/sys/kernel/random/boot_id")?
                    .trim()
                    .parse()?,
                arch: std::env::consts::ARCH.into(),
                host_fingerprint: crate::capacity::host_fingerprint(&h.dispatch_public)?,
                offered,
                detected: reading.detected,
                selected_gpus,
                detected_gpus,
            };
            report.validate()?;
            Ok(serde_json::to_value(sign(
                &execution_key(&h.state)?,
                PURPOSE,
                &report,
            )?)?)
        }
        Op::Inventory => match AdmissionSnapshot::read(h, admissions).await? {
            AdmissionSnapshot::Report { poll, .. } => Ok(serde_json::to_value(poll)?),
            AdmissionSnapshot::Closed(closed) => {
                anyhow::bail!("runtime inventory unavailable ({})", closed.block.as_str())
            }
        },
        Op::AdmissionSnapshot => Ok(serde_json::to_value(
            AdmissionSnapshot::read(h, admissions).await?,
        )?),
        Op::Recover => {
            let _journal = admissions.journal.lock().await;
            let inventory = journal_inventory(&h.state)?;
            for id in inventory.acknowledged {
                if !admissions.contains(id)
                    && let Err(error) = compact(h, id)
                {
                    tracing::warn!(attempt=%id, reason = crate::diagnostics::failure(&error), "acknowledged journal cleanup will retry");
                }
            }
            for id in inventory.pending {
                match recover_confirmed(h, admissions, id) {
                    Ok(Some(record)) => return Ok(serde_json::to_value(record)?),
                    Ok(None) => {}
                    Err(error) => {
                        tracing::warn!(attempt=%id, reason = crate::diagnostics::failure(&error), "attempt journal could not be recovered")
                    }
                }
            }
            Ok(serde_json::Value::Null)
        }
        Op::RecoveryPending => {
            let _journal = admissions.journal.lock().await;
            let mut ready = Vec::new();
            for id in journal_inventory(&h.state)?.pending {
                match ready_to_recover(h, admissions, id) {
                    Ok(true) => ready.push(id),
                    Ok(false) => {}
                    Err(error) => {
                        tracing::warn!(attempt=%id, reason = crate::diagnostics::failure(&error), "could not inspect attempt journal")
                    }
                }
            }
            Ok(serde_json::to_value(ready)?)
        }
        Op::RecoverAttempt { attempt } => {
            let _journal = admissions.journal.lock().await;
            let record = recover_confirmed(h, admissions, attempt)?;
            Ok(serde_json::to_value(record)?)
        }
        Op::Ack { attempt } => {
            let _journal = admissions.journal.lock().await;
            ensure!(!admissions.contains(attempt), "attempt is still executing");
            let d = journal(h, attempt);
            ensure!(
                journal_marker(&d.join("terminated"))?,
                "termination is unconfirmed"
            );
            if !journal_marker(&d.join("ack"))? {
                net::private(&d.join("ack"), b"ack")?;
                sync_parent(&d)?;
            }
            compact(h, attempt)?;
            Ok(serde_json::json!(true))
        }
        Op::Run {
            dispatch,
            grant,
            transfer,
            input,
        } => {
            let key = verifying(&fs::read_to_string(&h.dispatch_public)?)?;
            let m: Manifest = verify(&key, "dispatch", &dispatch.manifest)?;
            let received = transfer.verify(&key)?;
            received.authorize(&received.source, &received.receiver, UtcInstant::now())?;
            ensure!(
                received.attempt == m.attempt
                    && received.fence == m.fence
                    && received.tenant == m.tenant
                    && (received.source == hex::encode(key.to_bytes()) || cfg!(test))
                    && received.content == compute_protocol::peer::Content::Input
                    && received.sha256 == m.shard.input_sha256
                    && received.result_recipient == m.result_recipient,
                "input source did not authorize this dispatch"
            );
            let permit: (Uuid, i64, String) = verify(&key, "start", &grant)?;
            ensure!(
                permit
                    == (
                        m.attempt,
                        m.fence,
                        digest(dispatch.manifest.payload.as_bytes())
                    ),
                "invalid launch grant"
            );
            let publisher = verifying(&fs::read_to_string(&h.publisher_public)?)?;
            let approved: Template = verify(&publisher, "catalog", &dispatch.review)?;
            ensure!(
                m.node == h.node && approved == m.template,
                "identity or catalog mismatch"
            );
            let bytes = STANDARD.decode(input)?;
            ensure!(
                bytes.len() == received.bytes as usize
                    && bytes.len() <= MAX_BLOB
                    && digest(&bytes) == m.shard.input_sha256,
                "input integrity"
            );
            // Docker and runtime-file inspection may wait. A signed stop can
            // record its fence during that wait, before this attempt is journaled.
            let runtime_ready =
                tokio::time::timeout(RUNTIME_INSPECTION_LIMIT, h.check_cpu_runtime())
                    .await
                    .context(runtime::RuntimeIssue::TimedOut)
                    .and_then(|result| result);
            let journal_guard = admissions.journal.lock().await;
            // Serialize the final policy check and journal commit with local
            // controls. Never hold the file lock across an await or execution.
            let admission = LocalAdmission::lock(&h.state)?;
            let (policy, shared, minimum_disk) = h.effective_sharing()?;
            policy.evaluate(&m, UtcInstant::now())?;
            ensure!(
                !net::stop_marker(&h.state.join("STOP"))
                    && !net::stop_marker(&h.state.join("PAUSE")),
                "provider paused"
            );
            let d = journal(h, m.attempt);
            ensure!(
                !d.exists() && m.launch_by.timestamp_millis() > closed_launch_floor(h)?,
                "attempt already recorded or retired"
            );
            let key = execution_key(&h.state)?;
            let fits = (|| {
                runtime_ready?;
                h.check_start_disk(minimum_disk, m.max_output_bytes)?;
                let reserved = admission_records(h, admissions)?;
                let reading = crate::capacity::read(&h.state)?;
                let mut limits = reading.cpu_limits(shared.clone(), policy.concurrency);
                // Hardware readiness and the exclusive UUID lock are rechecked
                // at launch. This journal reserves the policy ceiling first.
                limits.gpus = shared.gpus;
                check_reservation(&reserved, &m, policy.concurrency, limits)?;
                anyhow::ensure!(
                    m.resources.ram_mib <= reading.usable.ram_mib,
                    "host memory headroom exhausted"
                );
                Ok::<_, anyhow::Error>(())
            })();
            write_journal(h, &m, false)?;
            drop(admission);
            // This attempt consumed its grant. Journal a confirmed pre-launch rejection
            // before returning so the coordinator can release the reservation and retry.
            if let Err(reason) = fits {
                tracing::warn!(attempt=%m.attempt, reason = crate::diagnostics::failure(&reason), "local capacity rejected launch");
                net::private(&d.join("terminated"), b"capacity rejected")?;
                sync_parent(&d)?;
                return Ok(serde_json::to_value(saved(h, m.attempt, &key)?)?);
            }

            let _running = admissions.track(m.attempt, Work::Execution);
            drop(journal_guard);
            tracing::debug!(
                node = %m.node, job = %m.job, task = %m.task, attempt = %m.attempt,
                cpu_millis = m.resources.cpu_millis, ram_mib = m.resources.ram_mib,
                scratch_mib = m.resources.scratch_mib, timeout_s = m.timeout_s,
                "supervisor admitted attempt"
            );
            match h.execute(&m, bytes).await {
                Ok((receipt, out)) => {
                    let cpu_us = receipt.cpu_us;
                    save_completion(h, &m, &key, receipt, &out)?;
                    tracing::info!(attempt = %m.attempt, cpu_us, "execution proof saved");
                }
                Err(e) => {
                    if let Some(failure) = e.downcast_ref::<runtime::CudaAllocationFailure>() {
                        net::publish_result(
                            &d.join("gpu-memory"),
                            &serde_json::to_vec(&failure.0)?,
                        )?;
                    } else if e.is::<runtime::WaitingForVram>() {
                        // The NVIDIA reservation check runs before the container can start.
                        net::publish_result(&d.join(GPU_VRAM_DEFERRED), b"waiting")?;
                    }
                    tracing::warn!(attempt=%m.attempt,reason = crate::diagnostics::failure(&e),"execution failed")
                }
            }
            confirm_termination(h, m.attempt).await?;
            Ok(serde_json::to_value(saved(h, m.attempt, &key)?)?)
        }
    }
}
fn execution_key(state: &Path) -> Result<ed25519_dalek::SigningKey> {
    let path = state.join("execution.key");
    runtime::trusted(&path)?;
    ensure!(
        fs::metadata(&path)?.permissions().mode() & 0o077 == 0,
        "execution key must be private"
    );
    compute_protocol::crypto::signing(&fs::read_to_string(path)?)
}

pub fn initialize_execution_key(state: &Path) -> Result<String> {
    runtime::trusted(state)?;
    let path = state.join("execution.key");
    if !path.exists() {
        let key = generate_signing_key()?;
        net::private(&path, hex::encode(key.to_bytes()))?;
        sync_parent(state)?;
    }
    Ok(hex::encode(
        execution_key(state)?.verifying_key().to_bytes(),
    ))
}

pub fn load_host(config: &Path) -> Result<Host> {
    runtime::trusted(config)?;
    let h: Host = net::load(config)?;
    for p in [&h.state, &h.policy, &h.publisher_public, &h.dispatch_public] {
        runtime::trusted(p)?
    }
    Ok(h)
}

pub async fn serve(config: &Path, socket: &Path, operator_uid: Option<u32>) -> Result<()> {
    let h = load_host(config)?;
    runtime::trusted(socket.parent().context("socket parent")?)?;
    execution_key(&h.state)?;
    let attempts = h.state.join("attempts");
    fs::create_dir_all(&attempts)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open("/run/compute-pool-physical-host.lock")?;
    lock.try_lock()
        .context("another supervisor owns this physical host")?;
    if socket.exists() {
        fs::remove_file(socket)?
    }
    let l = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o660))?;
    // Recovery sockets stay available while the background sweep reconciles
    // leftovers. Both polling and signed launches check the journal first.
    let contact = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0));
    let operator = if let Some(owner) = operator_uid {
        ensure!(
            owner != 0 && owner != h.network_uid,
            "operator UID must be separate from the root and network agent"
        );
        let path = socket.with_file_name("operator.sock");
        ensure!(
            path != socket,
            "operator and network sockets must use distinct paths"
        );
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        std::os::unix::fs::chown(path, Some(owner), None)?;
        Some((listener, owner))
    } else {
        None
    };
    let h = std::sync::Arc::new(h);
    tracing::info!(node = %h.node, operator_enabled = operator.is_some(), "supervisor sockets ready");
    let admissions = std::sync::Arc::new(Admissions::default());
    let stop_wake = std::sync::Arc::new(tokio::sync::Notify::new());
    {
        let host = h.clone();
        let active = admissions.clone();
        let wake = stop_wake.clone();
        tokio::spawn(async move { watch_operator_stop(&host, &active, &wake).await });
    }
    {
        let host = h.clone();
        let active = admissions.clone();
        tokio::spawn(async move { watch_residue(&host, &active).await });
    }
    if let Some((listener, owner)) = operator {
        let host = h.clone();
        let active = admissions.clone();
        let contact = contact.clone();
        tokio::spawn(async move {
            if let Err(error) =
                operator_loop(listener, owner, host, active, contact, stop_wake).await
            {
                tracing::error!(
                    reason = crate::diagnostics::failure(&error),
                    "local operator socket stopped"
                );
            }
        });
    }
    let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(
        usize::from(MAX_PROVIDER_WORKERS) + 8,
    ));
    loop {
        let permit = permits.clone().acquire_owned().await?;
        let (mut s, _) = l.accept().await?;
        if s.peer_cred()?.uid() != h.network_uid {
            continue;
        }
        let h = h.clone();
        let admissions = admissions.clone();
        let contact = contact.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let op = match tokio::time::timeout(Duration::from_secs(10), read(&mut s)).await {
                Ok(Ok(x)) => x,
                _ => return,
            };
            if matches!(&op, Op::CoordinatorContact) {
                contact.store(
                    UtcInstant::now().timestamp(),
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
            let reply = match handle(&h, &admissions, op).await {
                Ok(v) => Reply::Ok(v),
                Err(e) => {
                    tracing::warn!(
                        reason = crate::diagnostics::failure(&e),
                        "local request denied"
                    );
                    Reply::Denied("local policy or runtime rejected request".into())
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(15), write(&mut s, &reply)).await;
        });
    }
}

#[cfg(test)]
mod journal_tests {
    use super::*;
    use time::Duration;

    #[test]
    fn host_gpu_count_does_not_expand_legacy_or_task_limits() -> Result<()> {
        let mut policy: Policy =
            serde_json::from_str(include_str!("../../../examples/overnight-provider.json"))?;
        policy.gpu_uuids = (0..2).map(|_| format!("GPU-{}", Uuid::new_v4())).collect();
        policy.concurrency = 4;
        policy.limits.gpus = 1;
        assert_eq!(
            Host::constrain_sharing(policy.clone(), None)?.0.concurrency,
            1
        );
        policy.limits.gpus = 2;
        assert!(policy.limits.valid_host());
        assert!(!policy.limits.valid());
        assert_eq!(
            Host::constrain_sharing(policy.clone(), None)?.0.concurrency,
            2
        );
        policy.limits.gpus = 3;
        assert!(Host::constrain_sharing(policy, None).is_err());
        Ok(())
    }

    #[test]
    fn slots_share_one_host_resource_budget() -> Result<()> {
        let (_root, host, manifest, _) = fixture()?;
        let per = &manifest.resources;
        let mut totals = Resources {
            cpu_millis: per.cpu_millis * 2,
            ram_mib: per.ram_mib * 2,
            scratch_mib: per.scratch_mib * 2,
            gpus: 0,
        };
        let reserved = admission_records(&host, &Admissions::default())?;
        check_reservation(&reserved, &manifest, 2, totals.clone())?;
        assert!(check_reservation(&reserved, &manifest, 1, totals.clone()).is_err());
        let mut gpu = manifest.clone();
        gpu.resources.gpus = 1;
        gpu.gpu_uuids = vec![format!("GPU-{}", Uuid::new_v4())];
        assert!(check_reservation(&reserved, &gpu, 2, totals.clone()).is_err());
        totals.gpus = 1;
        check_reservation(&reserved, &gpu, 2, totals.clone())?;
        let mut busy = reserved.clone();
        busy[0].resources.gpus = 1;
        busy[0].gpu_uuids = vec![format!("GPU-{}", Uuid::new_v4())];
        assert!(check_reservation(&busy, &gpu, 2, totals.clone()).is_err());
        totals.gpus = 2;
        check_reservation(&busy, &gpu, 2, totals.clone())?;
        busy[0].gpu_uuids = gpu.gpu_uuids.clone();
        assert!(check_reservation(&busy, &gpu, 2, totals.clone()).is_err());
        totals.ram_mib -= 1;
        assert!(check_reservation(&reserved, &gpu, 2, totals.clone()).is_err());
        assert!(check_reservation(&reserved, &manifest, 2, totals).is_err());
        Ok(())
    }

    #[test]
    fn unresolved_previous_attempt_blocks_admission_even_while_cleanup_owns_it() -> Result<()> {
        let (_root, host, manifest, _) = fixture()?;
        let terminated = journal(&host, manifest.attempt).join("terminated");
        fs::remove_file(&terminated)?;
        let admissions = Admissions::default();
        assert!(admission_records(&host, &admissions).is_err());
        let cleanup = admissions.track(manifest.attempt, Work::Cleanup);
        assert!(admission_records(&host, &admissions).is_err());
        net::private(&terminated, b"terminated")?;
        assert_eq!(
            admission_records(&host, &admissions)?,
            vec![manifest.clone()]
        );
        drop(cleanup);
        fs::remove_file(terminated)?;
        let _execution = admissions.track(manifest.attempt, Work::Execution);
        assert_eq!(admission_records(&host, &admissions)?, vec![manifest]);
        Ok(())
    }

    #[tokio::test]
    async fn operator_status_reports_bounded_runtime_failure_without_local_details() -> Result<()> {
        let (_tmp, host, _, _) = fixture()?;
        let policy: Policy =
            serde_json::from_str(include_str!("../../../examples/overnight-provider.json"))?;
        net::private(&host.policy, serde_json::to_vec(&policy)?)?;
        net::private(
            &host.selection_path(),
            br#"{"private-invalid-field":"synthetic-sensitive-data"}"#,
        )?;

        let host = std::sync::Arc::new(host);
        let socket = host.state.join("operator.sock");
        let listener = UnixListener::bind(&socket)?;
        // SAFETY: geteuid has no preconditions.
        let owner = unsafe { libc::geteuid() };
        let server = tokio::spawn(operator_loop(
            listener,
            owner,
            host.clone(),
            std::sync::Arc::new(Admissions::default()),
            std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0)),
            std::sync::Arc::new(tokio::sync::Notify::new()),
        ));
        let request = |op| {
            let socket = &socket;
            async move {
                let mut stream = UnixStream::connect(socket).await?;
                write(&mut stream, &op).await?;
                match tokio::time::timeout(std::time::Duration::from_secs(4), read(&mut stream))
                    .await??
                {
                    Reply::Ok(data) => Ok(data),
                    _ => anyhow::bail!("fixture operator status unavailable"),
                }
            }
        };
        let result = async {
            let paused = request(OperatorOp::Pause).await?;
            assert_eq!(paused["local_mode"], "paused");
            assert!(paused["runtime"].is_null());
            assert!(paused["runtime_issue"].is_null());

            let failed = request(OperatorOp::Status).await?;
            assert!(failed["runtime"].is_null());
            let issue = if cfg!(target_os = "linux") {
                "sharing_policy"
            } else {
                "unsupported_host"
            };
            assert_eq!(failed["runtime_issue"], issue);
            assert!(failed["invalid_selection"].as_bool().unwrap());
            assert!(!failed.to_string().contains("synthetic-sensitive-data"));

            net::private(&host.state.join("STOP"), b"stop")?;
            let stopped = request(OperatorOp::Status).await?;
            assert!(stopped["runtime"].is_null());
            assert_eq!(stopped["runtime_issue"], "skipped_stopped");
            Ok(())
        }
        .await;
        server.abort();
        result
    }

    #[tokio::test]
    async fn stop_acknowledges_admission_before_a_running_attempt_confirms_exit() -> Result<()> {
        let (_root, host, manifest, _) = fixture()?;
        let baseline: Policy =
            serde_json::from_str(include_str!("../../../examples/overnight-provider.json"))?;
        net::private(&host.policy, serde_json::to_vec(&baseline)?)?;
        let host = std::sync::Arc::new(host);
        let dir = journal(&host, manifest.attempt);
        // Model the interval after the result was saved and before cleanup was confirmed.
        fs::remove_file(dir.join("terminated"))?;
        net::private(&dir.join("finish"), b"legacy completion marker")?;
        let socket = host.state.join("operator.sock");
        let listener = UnixListener::bind(&socket)?;
        // SAFETY: geteuid reads this process's identity and takes no pointer arguments.
        let owner = unsafe { libc::geteuid() };
        let server = tokio::spawn(operator_loop(
            listener,
            owner,
            host.clone(),
            std::sync::Arc::new(Admissions::default()),
            std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0)),
            std::sync::Arc::new(tokio::sync::Notify::new()),
        ));
        let request = |op| {
            let socket = socket.clone();
            async move {
                let mut stream = UnixStream::connect(socket).await?;
                write(&mut stream, &op).await?;
                anyhow::Ok(
                    tokio::time::timeout(
                        std::time::Duration::from_secs(4),
                        read::<Reply>(&mut stream),
                    )
                    .await??,
                )
            }
        };
        let limit = std::time::Duration::from_secs(2);
        let mut oversized = UnixStream::connect(&socket).await?;
        oversized
            .write_u32((OPERATOR_REQUEST_LIMIT + 1) as u32)
            .await?;
        let closed = tokio::time::timeout(limit, oversized.read_u8()).await?;
        assert_eq!(
            closed.unwrap_err().kind(),
            std::io::ErrorKind::UnexpectedEof
        );

        operator_control(&host, OperatorOp::Pause).await?;
        let (_, review) = LocalAdmission::lock(&host.state)?.snapshot(host.node)?;
        let old_resume = serde_json::to_vec(&OperatorOp::Resume {
            admission_revision: review.context("initial admission revision")?,
        })?;
        let mut interrupted = UnixStream::connect(&socket).await?;
        interrupted.write_u32(old_resume.len() as u32).await?;

        let stop = tokio::time::timeout(limit, request(OperatorOp::Stop)).await??;
        let Reply::Ok(ack) = stop else {
            anyhow::bail!("stop marker not acknowledged");
        };
        assert_eq!(ack["admission_closed"], true);
        assert!(net::stop_marker(&host.state.join("STOP")));
        assert!(!dir.join("terminated").exists());
        interrupted.write_all(&old_resume).await?;
        let resumed = tokio::time::timeout(limit, read::<Reply>(&mut interrupted)).await??;
        assert!(matches!(resumed, Reply::AdmissionChanged));
        assert!(net::stop_marker(&host.state.join("STOP")));
        let Reply::Ok(status) = request(OperatorOp::Status).await? else {
            anyhow::bail!("pending stop could not be inspected");
        };
        assert_eq!(status["tasks"][0]["state"], "termination_unconfirmed");
        assert!(matches!(
            request(OperatorOp::Resume {
                admission_revision: serde_json::from_value(status["admission_revision"].clone())?,
            })
            .await?,
            Reply::Denied(_)
        ));
        // Supply the fixture's termination observation. The IPC check does not run a sandbox.
        net::private(&dir.join("terminated"), b"terminated")?;
        let Reply::Ok(status) = request(OperatorOp::Status).await? else {
            anyhow::bail!("completed stop could not be inspected");
        };
        assert_eq!(status["tasks"][0]["state"], "report_pending");
        assert!(matches!(
            request(OperatorOp::Resume {
                admission_revision: serde_json::from_value(status["admission_revision"].clone())?,
            })
            .await?,
            Reply::Ok(_)
        ));
        assert!(!net::stop_marker(&host.state.join("STOP")));
        server.abort();
        Ok(())
    }

    fn fixture() -> Result<(tempfile::TempDir, Host, Manifest, SigningKey)> {
        fixture_in(&std::env::temp_dir())
    }

    pub(super) fn fixture_in(
        parent: &Path,
    ) -> Result<(tempfile::TempDir, Host, Manifest, SigningKey)> {
        let tmp = tempfile::tempdir_in(parent)?;
        let state = tmp.path().to_path_buf();
        fs::create_dir(state.join("attempts"))?;
        let key = generate_signing_key()?;
        let host = Host {
            node: Uuid::new_v4(),
            network_uid: 1000,
            runtime_sha256: String::new(),
            sidecar_hashes: Default::default(),
            policy: state.join("policy"),
            dispatch_public: state.join("dispatch.pub"),
            publisher_public: state.join("publisher.pub"),
            state,
            minimum_free_disk_gib: 0,
        };
        let now = UtcInstant::now();
        let input_sha256 = digest(b"test input");
        let resources = Resources {
            cpu_millis: 1000,
            ram_mib: 256,
            scratch_mib: 8,
            gpus: 0,
        };
        let m = Manifest {
            credit_share: None,
            protocol: compute_protocol::PROTOCOL,
            node: host.node,
            tenant: Uuid::new_v4(),
            job: Uuid::new_v4(),
            occurrence: Uuid::new_v4(),
            task: Uuid::new_v4(),
            attempt: Uuid::new_v4(),
            fence: 1,
            template: Template {
                kind: Kind::LineStats,
                version: 1,
                image: format!("pool/stats@sha256:{input_sha256}"),
                publisher: "test".into(),
                sbom_sha256: input_sha256.clone(),
                provenance_sha256: input_sha256.clone(),
                license: "Apache-2.0".into(),
                max: resources.clone(),
                timeout_s: 120,
                output_bytes: 1024,
            },
            shard: Shard {
                input_sha256,
                parameters: Parameters::LineStats {},
            },
            pool: "private".into(),
            isolation: "runsc-cpu-v1".into(),
            resources,
            gpu_vram_mib: None,
            gpu_uuids: vec![],
            quote: Quote {
                hardware_class: None,
                gpu_board: None,
                gpu_overflow: None,
                asset: "owner".into(),
                meter: "cpu-v1".into(),
                cpu_rate: 0,
                gpu_rate: 0,
                budget: 0,
            },
            max_output_bytes: 1024,
            output: "result".into(),
            timeout_s: 120,
            recovery_s: 120,
            result_recipient: "age137accmw8f6r4u2zll68n83g94gvs9zq577dpfd4shh976n0r43usyufz29"
                .into(),
            issued: now,
            launch_by: now + Duration::seconds(60),
            expires: now + Duration::seconds(120),
        };
        write_journal(&host, &m, true)?;
        Ok((tmp, host, m, key))
    }

    #[test]
    fn memory_failure_recovery_requires_confirmed_cleanup_and_the_same_gpu() -> Result<()> {
        use compute_protocol::gpu_memory::{DEFERRED_PURPOSE, GpuMemoryFailure, PROOF_PURPOSE};
        let (_tmp, host, mut m, key) = fixture()?;
        m.attempt = Uuid::new_v4();
        m.resources.gpus = 1;
        m.gpu_uuids = vec![format!("GPU-{}", Uuid::new_v4())];
        m.template.kind = Kind::VectorAdd;
        m.template.max = m.resources.clone();
        m.shard.parameters = Parameters::VectorAdd {
            elements: 8,
            seed: 1,
        };
        m.isolation = GPU_PROFILE.into();
        m.quote.meter = "cpu+gpu-active-v1".into();
        write_journal(&host, &m, false)?;
        let dir = journal(&host, m.attempt);
        let deferred = dir.join(GPU_VRAM_DEFERRED);
        net::publish_result(&deferred, b"waiting")?;
        assert!(saved(&host, m.attempt, &key).is_err());
        net::private(&dir.join("terminated"), b"confirmed")?;
        let proof = saved(&host, m.attempt, &key)?.proof.unwrap();
        let record: TerminationRecord = verify(&key.verifying_key(), DEFERRED_PURPOSE, &proof)?;
        assert_eq!(record, TerminationRecord::for_manifest(&m)?);
        fs::remove_file(deferred)?;
        fs::remove_file(dir.join("terminated"))?;

        let mut failure = GpuMemoryFailure {
            termination: TerminationRecord::for_manifest(&m)?,
            gpu_uuid: m.gpu_uuids[0].clone(),
            usable_vram_mib: 11900,
            cpu_us: Some(10),
            gpu_coverage_us: 0,
            gpu_active_pct_us: 0,
        };
        let store = |record: &GpuMemoryFailure| {
            net::publish_result(&dir.join("gpu-memory"), &serde_json::to_vec(record)?)
        };
        store(&failure)?;
        assert!(saved(&host, m.attempt, &key).is_err());
        net::private(&dir.join("terminated"), b"confirmed")?;
        let first = saved(&host, m.attempt, &key)?;
        assert!(first.output.is_none() && first.finish.is_none());
        let proof = first.proof.unwrap();
        let recovered: GpuMemoryFailure = verify(&key.verifying_key(), PROOF_PURPOSE, &proof)?;
        assert_eq!(recovered, failure);
        let replay = saved(&host, m.attempt, &key)?.proof.unwrap();
        assert_eq!(serde_json::to_value(proof)?, serde_json::to_value(replay)?);
        failure.gpu_uuid = format!("GPU-{}", Uuid::new_v4());
        fs::remove_file(dir.join("gpu-memory"))?;
        store(&failure)?;
        assert!(saved(&host, m.attempt, &key).is_err());
        Ok(())
    }

    #[test]
    fn native_controls_keep_stop_until_termination_is_confirmed() -> Result<()> {
        let (_tmp, host, manifest, _) = fixture()?;
        let dir = journal(&host, manifest.attempt);
        let terminated = dir.join("terminated");
        fs::remove_file(&terminated)?;
        let admission = LocalAdmission::lock(&host.state)?;
        admission.pause_new()?;
        assert_eq!(admission.snapshot(host.node)?.0, "paused");
        assert!(!net::stop_marker(&host.state.join("STOP")));
        admission.drain()?;
        assert_eq!(admission.snapshot(host.node)?.0, "draining");
        admission.resume()?;
        assert_eq!(admission.snapshot(host.node)?, ("enabled", None));

        admission.stop()?;
        let stop = admission.snapshot(host.node)?;
        assert_eq!(stop.0, "stopped");
        admission.pause_new()?;
        admission.drain()?;
        assert_eq!(admission.snapshot(host.node)?, stop);
        assert!(admission.resume().is_err());
        std::os::unix::fs::symlink("manifest", &terminated)?;
        assert!(admission.resume().is_err());
        fs::remove_file(&terminated)?;
        net::private(&terminated, b"terminated")?;
        // A damaged second journal must also keep STOP in force.
        let invalid = host.state.join("attempts/unknown");
        fs::create_dir(&invalid)?;
        assert!(admission.resume().is_err());
        fs::remove_dir(invalid)?;
        assert!(admission.resume_checked(Some(Uuid::new_v4())).is_err());
        assert_eq!(admission.snapshot(host.node)?, stop);
        admission.resume()?;
        assert_eq!(admission.snapshot(host.node)?, ("enabled", None));
        Ok(())
    }

    #[tokio::test]
    async fn signed_stop_for_owned_attempt_defers_until_termination_is_confirmed() -> Result<()> {
        let (_tmp, h, mut manifest, key) = fixture()?;
        manifest.launch_by = manifest.issued + Duration::seconds(25);
        net::private(
            &h.dispatch_public,
            hex::encode(key.verifying_key().to_bytes()),
        )?;
        let path = journal(&h, manifest.attempt);
        fs::write(path.join("manifest"), serde_json::to_vec(&manifest)?)?;
        fs::remove_file(path.join("terminated"))?;
        let admissions = Admissions::default();
        let _operation = admissions.track(manifest.attempt, Work::Execution);
        let marker = h.state.join(format!("abort-{}", manifest.attempt));
        let mut different = manifest.clone();
        different.task = Uuid::new_v4();
        let grant = sign(&key, "stop-attempt-v1", &different)?;
        assert_eq!(
            stop(&h, &admissions, &grant).await.unwrap_err().to_string(),
            "stop order differs from local attempt"
        );
        assert!(!marker.exists());
        let grant = sign(&key, "stop-attempt-v1", &manifest)?;
        for _ in 0..2 {
            assert_eq!(
                stop(&h, &admissions, &grant).await.unwrap_err().to_string(),
                "awaiting confirmed termination"
            );
        }
        assert!(net::stop_marker(&marker));
        assert!(!path.join("terminated").exists());
        Ok(())
    }

    #[test]
    fn recovery_uses_the_signed_completion_despite_a_torn_legacy_marker() -> Result<()> {
        let (_tmp, h, m, key) = fixture()?;
        let dir = journal(&h, m.attempt);
        let output = b"opaque encrypted result fixture";
        let receipt = Finish {
            gpu: None,
            attempt: m.attempt,
            fence: m.fence,
            cpu_us: 1_000_000,
            boot_id: Uuid::new_v4(),
            cgroup: workload_name(m.node, m.attempt),
            output_sha256: digest(output),
            output_bytes: output.len() as u32,
        };
        save_completion(&h, &m, &key, receipt, output)?;
        fs::write(dir.join("finish"), b"{")?;
        let recovered = saved(&h, m.attempt, &key)?;
        let finish = recovered.finish.context("missing receipt")?;
        assert_eq!(finish.output_sha256, digest(output));
        assert_eq!(
            recovered.output.as_deref(),
            Some(STANDARD.encode(output).as_str())
        );
        let proof = recovered.proof.context("missing proof")?;

        fs::File::open(dir.join("output"))?.set_times(fs::FileTimes::new().set_modified(
            SystemTime::now()
                - crate::peer::MAX_RESULT_RETENTION
                - std::time::Duration::from_secs(1),
        ))?;
        for _ in 0..2 {
            let expired = saved(&h, m.attempt, &key)?;
            assert_eq!(
                expired.proof.context("missing proof")?.signature,
                proof.signature
            );
            assert!(expired.output.is_none());
            assert!(!dir.join("output").exists());
        }
        Ok(())
    }

    #[test]
    fn a_missing_or_damaged_ciphertext_gets_distinct_signed_loss_evidence() -> Result<()> {
        let (_tmp, h, m, key) = fixture()?;
        let output = b"age-encryption.org/v1\nopaque fixture";
        let finish = Finish {
            gpu: None,
            attempt: m.attempt,
            fence: m.fence,
            cpu_us: 1_000_000,
            boot_id: Uuid::new_v4(),
            cgroup: workload_name(m.node, m.attempt),
            output_sha256: digest(output),
            output_bytes: output.len() as u32,
        };
        save_completion(&h, &m, &key, finish.clone(), output)?;
        let parent = h.state.join("peer");
        crate::peer::init(&parent)?;
        let stored_at = crate::peer::save_result(&parent, m.tenant, output, SystemTime::now())?;
        let output_file = journal(&h, m.attempt).join("output");
        let mut damaged = output.to_vec();
        damaged[output.len() - 1] ^= 1;
        fs::write(&output_file, damaged)?;
        let cached = || {
            crate::peer::existing_result_time(
                &parent,
                m.tenant,
                &finish.output_sha256,
                finish.output_bytes,
            )
        };
        let mut signatures = Vec::new();
        for _ in 0..2 {
            let recovered = saved(&h, m.attempt, &key)?;
            assert!(recovered.output.is_none());
            let proof = recovered.loss_proof.context("missing result loss proof")?;
            let record: ExecutionRecord =
                verify(&key.verifying_key(), RESULT_LOSS_PURPOSE, &proof)?;
            assert_eq!(record.finish.output_sha256, finish.output_sha256);
            assert_eq!(record.manifest_sha256, digest(&serde_jcs::to_vec(&m)?));
            signatures.push(proof.signature);
            if output_file.exists() {
                assert_eq!(cached()?, Some(stored_at));
                fs::remove_file(&output_file)?;
                fs::remove_file(
                    parent
                        .join("blobs")
                        .join(format!("result-{}-{}", m.tenant, finish.output_sha256)),
                )?;
            } else {
                assert!(cached()?.is_none());
            }
        }
        assert_eq!(signatures[0], signatures[1]);
        Ok(())
    }

    #[test]
    fn interrupted_completion_is_recovered_as_confirmed_termination() -> Result<()> {
        let (_tmp, h, m, key) = fixture()?;
        let dir = journal(&h, m.attempt);
        net::private(&dir.join("output"), b"uncommitted encrypted data")?;
        net::private(&dir.join("execution-proof"), b"{")?;
        let recovered = saved(&h, m.attempt, &key)?;
        assert!(recovered.finish.is_none());
        assert!(recovered.output.is_none());
        let record: TerminationRecord = verify(
            &key.verifying_key(),
            "supervisor-terminated-v1",
            &recovered.proof.context("missing termination proof")?,
        )?;
        assert_eq!(record, TerminationRecord::for_manifest(&m)?);
        assert!(!dir.join("output").exists());
        Ok(())
    }

    #[tokio::test]
    async fn recovery_clears_acknowledged_output_before_the_replay_window_closes() -> Result<()> {
        let (_tmp, h, m, _key) = fixture()?;
        let dir = journal(&h, m.attempt);
        net::private(
            &dir.join("output"),
            b"previously acknowledged encrypted data",
        )?;
        net::private(&dir.join("ack"), b"ack")?;
        assert!(
            handle(&h, &Admissions::default(), Op::Recover)
                .await?
                .is_null()
        );
        assert!(!dir.join("output").exists());
        assert!(dir.join("ack").is_file());
        assert_eq!(closed_launch_floor(&h)?, i64::MIN);
        Ok(())
    }

    #[tokio::test]
    async fn recovery_lists_each_confirmed_journal_independently() -> Result<()> {
        let (_tmp, h, mut manifest, key) = fixture()?;
        let acknowledged = journal(&h, manifest.attempt);
        net::private(&acknowledged.join("ack"), b"ack")?;

        manifest.attempt = Uuid::from_u128(1);
        write_journal(&h, &manifest, true)?;
        let damaged = manifest.attempt;
        fs::write(journal(&h, damaged).join("manifest"), b"{")?;
        let unrecognized = h.state.join("attempts").join("foreign-file");
        net::private(&unrecognized, b"preserve this entry")?;
        let alias = Uuid::new_v4();
        std::os::unix::fs::symlink(&acknowledged, journal(&h, alias))?;

        manifest.attempt = Uuid::from_u128(2);
        write_journal(&h, &manifest, true)?;
        let pending = manifest.attempt;
        let expected = TerminationRecord::for_manifest(&manifest)?;

        manifest.attempt = Uuid::new_v4();
        write_journal(&h, &manifest, true)?;
        let admissions = Admissions::default();
        let _active = admissions.track(manifest.attempt, Work::Execution);
        manifest.attempt = Uuid::new_v4();
        write_journal(&h, &manifest, false)?;

        let listing = handle(&h, &admissions, Op::RecoveryPending).await?;
        assert_eq!(listing, serde_json::json!([damaged, pending]));
        assert!(
            handle(&h, &admissions, Op::RecoverAttempt { attempt: alias })
                .await
                .is_err()
        );
        assert!(records(&h).is_err());
        assert!(saved(&h, damaged, &key).is_err());
        let receipt = saved(&h, pending, &key)?.proof.context("missing receipt")?;
        let record: TerminationRecord =
            verify(&key.verifying_key(), "supervisor-terminated-v1", &receipt)?;
        assert_eq!(record, expected);
        assert_eq!(fs::read(journal(&h, damaged).join("manifest"))?, b"{");
        let policy: Policy =
            serde_json::from_str(include_str!("../../../examples/overnight-provider.json"))?;
        net::private(&h.policy, serde_json::to_vec(&policy)?)?;
        net::private(&h.state.join("STOP"), b"stop")?;
        let status = operator_status(&h, &admissions, 0, true).await?;
        assert_eq!(
            status["attempt_journals"],
            serde_json::json!({"acknowledged":1,"unreadable":3,"unreconciled":1})
        );
        assert_eq!(status["tasks"].as_array().unwrap().len(), 3);
        assert!(!status.to_string().contains("foreign-file"));
        assert!(
            operator_control(
                &h,
                OperatorOp::Resume {
                    admission_revision: serde_json::from_value(
                        status["admission_revision"].clone()
                    )?,
                },
            )
            .await
            .is_err()
        );
        assert_eq!(fs::read(unrecognized)?, b"preserve this entry");
        Ok(())
    }

    #[test]
    fn control_staging_cleanup_waits_for_writers_and_preserves_committed_policy() -> Result<()> {
        let (_tmp, h, _, _) = fixture()?;
        let stage = |prefix| h.state.join(format!("{prefix}-{}.tmp", Uuid::new_v4()));
        let admission = stage("admission");
        let selection = stage("operator-policy");
        let completed = stage("operator-policy");
        let unrelated = h.state.join("operator-policy-settings.tmp");
        let directory = stage("admission");
        let link = stage("operator-policy");
        let writer = LocalAdmission::lock(&h.state)?;
        net::private(&admission, b"interrupted pause")?;
        net::private(&selection, b"interrupted edit")?;
        net::private(&completed, b"policy to commit")?;
        net::private(&unrelated, b"keep")?;
        writer.stop()?;
        let stop = fs::read(h.state.join("STOP"))?;
        fs::create_dir(&directory)?;
        std::os::unix::fs::symlink(&unrelated, &link)?;

        clear_interrupted_cleanup(&h)?;
        assert!(admission.is_file() && selection.is_file());
        fs::rename(completed, h.selection_path())?;
        drop(writer);
        clear_interrupted_cleanup(&h)?;
        assert!(!admission.try_exists()? && !selection.try_exists()?);
        assert_eq!(fs::read(h.selection_path())?, b"policy to commit");
        assert_eq!(fs::read(h.state.join("STOP"))?, stop);
        assert_eq!(fs::read(&unrelated)?, b"keep");
        assert!(directory.is_dir() && link.is_symlink());
        Ok(())
    }

    #[tokio::test]
    async fn local_cleanup_reclaims_retired_work_without_a_coordinator() -> Result<()> {
        let (_tmp, h, mut m, key) = fixture()?;
        let first = m.attempt;
        let old = journal(&h, first);
        m.launch_by = UtcInstant::now() - Duration::seconds(1);
        fs::write(old.join("manifest"), serde_json::to_vec(&m)?)?;
        net::private(&old.join("ack"), b"ack")?;
        net::private(&old.join("output"), b"already published")?;
        m.attempt = Uuid::new_v4();
        write_journal(&h, &m, true)?;
        let pending = journal(&h, m.attempt);
        let output = b"awaiting pickup or reconciliation";
        save_completion(
            &h,
            &m,
            &key,
            Finish {
                gpu: None,
                attempt: m.attempt,
                fence: m.fence,
                cpu_us: 10,
                boot_id: Uuid::new_v4(),
                cgroup: workload_name(m.node, m.attempt),
                output_sha256: digest(output),
                output_bytes: output.len() as u32,
            },
            output,
        )?;
        let proof_stage = pending.join(format!("{}vE72dX", net::RESULT_STAGING_PREFIX));
        let expiry_stage = pending.join(format!("output-expired-{}.tmp", Uuid::new_v4()));
        let lease_stage = pending.join(Uuid::new_v4().to_string());
        let cutoff_stage = h.state.join(format!("cutoff-{}.tmp", Uuid::new_v4()));
        let unrelated_file = pending.join(format!("{}customer-note", net::RESULT_STAGING_PREFIX));
        for file in [
            &proof_stage,
            &expiry_stage,
            &lease_stage,
            &cutoff_stage,
            &unrelated_file,
        ] {
            net::private(file, b"local data")?;
        }
        let active = Uuid::new_v4();
        let partial_dir = {
            m.attempt = active;
            write_journal(&h, &m, true)?;
            journal(&h, active)
        };
        let partial = partial_dir.join("output");
        net::private(&partial, b"torn ciphertext")?;
        net::private(&partial_dir.join("finish"), b"torn receipt")?;
        m.attempt = Uuid::new_v4();
        write_journal(&h, &m, true)?;
        let aged = journal(&h, m.attempt);
        let output = b"expired encrypted result";
        save_completion(
            &h,
            &m,
            &key,
            Finish {
                gpu: None,
                attempt: m.attempt,
                fence: m.fence,
                cpu_us: 10,
                boot_id: Uuid::new_v4(),
                cgroup: workload_name(m.node, m.attempt),
                output_sha256: digest(output),
                output_bytes: output.len() as u32,
            },
            output,
        )?;
        fs::File::open(aged.join("output"))?.set_times(fs::FileTimes::new().set_modified(
            SystemTime::now()
                - crate::peer::MAX_RESULT_RETENTION
                - std::time::Duration::from_secs(1),
        ))?;
        let broken_proof = aged.join("execution-proof");
        fs::write(&broken_proof, b"{")?;
        assert!(saved(&h, m.attempt, &key).is_err());
        let cancel_marker = h.state.join(format!("abort-{active}"));
        net::private(&cancel_marker, b"cancel")?;
        let unrelated_marker = h.state.join(format!("abort-{}", Uuid::new_v4()));
        net::private(&unrelated_marker, b"unrelated")?;
        let staged = h.state.join(format!("journal-staging-{}", Uuid::new_v4()));
        let retired = h.state.join(format!("retired-{}", Uuid::new_v4()));
        let unrelated = h.state.join("retired-my-local-files");
        for dir in [&staged, &retired, &unrelated] {
            fs::create_dir(dir)?;
        }
        let admissions = Admissions::default();
        let in_progress = admissions.track(active, Work::Execution);
        cleanup_attempt_residue(&h, &admissions).await?;
        assert!(partial.is_file());
        assert!(cancel_marker.is_file());
        drop(in_progress);
        cleanup_attempt_residue(&h, &admissions).await?;
        assert!(!cancel_marker.exists());
        assert!(unrelated_marker.is_file());
        assert!(!old.exists());
        assert!(!staged.exists());
        assert!(!retired.exists());
        assert!(unrelated.is_dir());
        assert!(pending.join("output").is_file());
        assert!(pending.join("execution-proof").is_file());
        assert!(unrelated_file.is_file());
        for discarded in [
            &partial,
            &partial_dir.join("finish"),
            &proof_stage,
            &expiry_stage,
            &lease_stage,
            &cutoff_stage,
        ] {
            assert!(!discarded.exists(), "leftover {discarded:?}");
        }
        assert!(partial_dir.join("terminated").is_file());
        assert!(!aged.join("output").exists());
        assert_eq!(fs::read(broken_proof)?, b"{");
        assert!(aged.join("output-expired-at").is_file());
        assert!(closed_launch_floor(&h)? >= m.launch_by.timestamp_millis());
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod docker_cleanup_tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use std::process::{Command, Output};

    const IMAGE: &str =
        "postgres@sha256:f2f98726820d0342055351c6e9d36e705f5bfffb3dd53ff556325114b08afb6d";

    fn docker(args: &[&str]) -> Result<Output> {
        Ok(Command::new("docker")
            .env_remove("DOCKER_CONTEXT")
            .env("DOCKER_HOST", "unix:///var/run/docker.sock")
            .args(args)
            .output()?)
    }

    struct Container(String);
    impl Drop for Container {
        fn drop(&mut self) {
            let _ = docker(&["rm", "-fv", &self.0]);
        }
    }

    impl Container {
        fn stopped(node: Uuid, attempt: Uuid, owner: Uuid) -> Result<Self> {
            let name = workload_name(node, attempt);
            let output = docker(&[
                "create",
                "--pull",
                "never",
                "--name",
                &name,
                "--label",
                &format!("org.compute-pool.node={node}"),
                "--label",
                &format!("org.compute-pool.attempt={attempt}"),
                "--label",
                &format!("org.compute-pool.owner={owner}"),
                "--network",
                "none",
                "--read-only",
                "--cap-drop",
                "ALL",
                "--security-opt",
                "no-new-privileges:true",
                "--user",
                "65532:65532",
                "--cpus",
                "0.25",
                "--memory",
                "32m",
                "--pids-limit",
                "16",
                "--entrypoint",
                "/bin/true",
                IMAGE,
            ])?;
            ensure!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let container = Self(String::from_utf8(output.stdout)?.trim().to_owned());
            let run = docker(&["start", "--attach", &container.0])?;
            ensure!(
                run.status.success(),
                "{}",
                String::from_utf8_lossy(&run.stderr)
            );
            Ok(container)
        }
    }

    struct EmptyGroup(PathBuf);
    impl Drop for EmptyGroup {
        fn drop(&mut self) {
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[tokio::test]
    #[ignore = "requires root and the pinned fixture image in a disposable Linux Docker VM"]
    async fn offline_cleanup_reclaims_owned_docker_container() -> Result<()> {
        ensure!(std::env::var("COMPUTE_POOL_DISPOSABLE").as_deref() == Ok("yes"));
        let (_root, h, mut m, _) = journal_tests::fixture_in(Path::new("/var/lib"))?;
        runtime::trusted(&h.state)?;
        m.attempt = Uuid::new_v4();
        write_journal(&h, &m, false)?;
        let attempt = journal(&h, m.attempt);
        let owner = fs::read_to_string(attempt.join("container-owner"))?.parse()?;
        let owned = Container::stopped(m.node, m.attempt, owner)?;
        let cgroup = Path::new("/sys/fs/cgroup").join(workload_name(m.node, m.attempt));
        fs::create_dir(&cgroup)?;
        let group = EmptyGroup(cgroup);
        let metadata = fs::metadata(&group.0)?;
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        net::private(
            &attempt.join("cgroup-identity.json"),
            serde_json::to_vec(&serde_json::json!({
                "boot":boot.trim(), "device":metadata.dev(), "inode":metadata.ino(),
            }))?,
        )?;
        net::private(&attempt.join("output"), b"unfinished local write")?;

        m.attempt = Uuid::new_v4();
        write_journal(&h, &m, false)?;
        let unrelated = Container::stopped(m.node, m.attempt, Uuid::new_v4())?;
        let admissions = Admissions::default();
        cleanup_attempt_residue(&h, &admissions).await?;
        assert_eq!(fs::read(attempt.join("terminated"))?, b"confirmed");
        assert!(!group.0.exists());
        assert!(!attempt.join("output").exists());
        assert!(!docker(&["inspect", &owned.0])?.status.success());
        assert!(docker(&["inspect", &unrelated.0])?.status.success());
        assert!(!journal(&h, m.attempt).join("terminated").exists());
        Ok(())
    }
}

#[cfg(test)]
mod operator_tests {
    use super::*;

    #[tokio::test]
    async fn operator_changes_local_admission_and_cannot_expand_the_policy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let policy_path = dir.path().join("policy.json");
        let mut baseline: Policy =
            serde_json::from_str(include_str!("../../../examples/overnight-provider.json"))?;
        let administrator_dates = DateException {
            from: "2027-01-01".parse()?,
            through: "2027-01-02".parse()?,
        };
        baseline.date_exceptions = vec![administrator_dates.clone()];
        net::private(&policy_path, serde_json::to_vec(&baseline)?)?;
        fs::create_dir(dir.path().join("attempts"))?;
        let host = Host {
            node: Uuid::new_v4(),
            network_uid: 1234,
            runtime_sha256: String::new(),
            sidecar_hashes: Default::default(),
            policy: policy_path,
            dispatch_public: dir.path().join("dispatch"),
            publisher_public: dir.path().join("publisher"),
            state: dir.path().to_path_buf(),
            minimum_free_disk_gib: 30,
        };
        let snapshot = || LocalAdmission::lock(&host.state)?.snapshot(host.node);
        operator_control(&host, OperatorOp::Pause).await?;
        let (mode, pause_revision) = snapshot()?;
        assert_eq!(mode, "paused");
        operator_control(&host, OperatorOp::Drain).await?;
        let (mode, drain_revision) = snapshot()?;
        assert_eq!(mode, "draining");
        assert_ne!(pause_revision, drain_revision);

        operator_control(&host, OperatorOp::Stop).await?;
        let (_, first_stop) = snapshot()?;
        LocalAdmission::lock(&host.state)?.stop()?;
        let (mode, second_stop) = snapshot()?;
        assert_eq!(mode, "stopped");
        assert_ne!(first_stop, second_stop);
        let stale = OperatorOp::Resume {
            admission_revision: first_stop.context("missing old stop revision")?,
        };
        let error = operator_control(&host, stale).await.unwrap_err();
        assert!(error.is::<AdmissionChanged>());
        assert!(net::stop_marker(&dir.path().join("STOP")));

        let reviewed = OperatorOp::Resume {
            admission_revision: second_stop.context("missing new stop revision")?,
        };
        operator_control(&host, reviewed).await?;
        assert_eq!(snapshot()?, ("enabled", None));
        assert!(!net::stop_marker(&dir.path().join("STOP")));
        assert!(!net::stop_marker(&dir.path().join("PAUSE")));
        let mut selection = runtime::SharingSelection {
            policy_sha256: digest(&serde_jcs::to_vec(&baseline)?),
            limits: baseline.limits.clone(),
            pools: baseline.pools.clone(),
            templates: baseline.templates.clone(),
            gpu_uuids: baseline.gpu_uuids.clone(),
            windows: [0].into_iter().collect(),
            window_overrides: Default::default(),
            date_exceptions: Default::default(),
            cpu_workers: None,
            minimum_free_disk_gib: None,
        };
        assert_eq!(host.disk_minimum(Some(&selection))?, 30);
        assert!(
            host.disk_minimum(Some(&runtime::SharingSelection {
                minimum_free_disk_gib: Some(29),
                ..selection.clone()
            }))
            .is_err()
        );
        assert_eq!(net::required_free_disk(1024, 30), (30_u128 << 30) + 1024);
        let low = host.check_start_disk(u32::MAX, 1024).unwrap_err();
        assert!(net::disk_capacity_exhausted(&low));
        assert!(!disk_admits(&host.state, u32::MAX)?);
        #[cfg(target_os = "linux")]
        {
            // Doctor must apply a stricter saved selection before probing Docker.
            let restricted = runtime::SharingSelection {
                minimum_free_disk_gib: Some(u32::MAX),
                ..selection.clone()
            };
            net::private(&host.selection_path(), serde_json::to_vec(&restricted)?)?;
            let Err(error) = host.doctor().await else {
                panic!("doctor accepted an impossible disk reserve");
            };
            let message = error.to_string();
            assert!(message.starts_with("low_disk: "));
            assert!(message.contains(&format!("{} MiB required", u64::from(u32::MAX) * 1024)));
            assert!(!message.contains(host.state.to_str().unwrap()));
            fs::remove_file(host.selection_path())?;
        }
        // Read an existing unversioned selection during an upgrade.
        net::private(&host.selection_path(), serde_json::to_vec(&selection)?)?;
        assert_eq!(
            host.effective_policy()?.limits.cpu_millis,
            baseline.limits.cpu_millis
        );
        let original_revision = host.sharing_state()?.revision;
        let save = |expected_revision, selection| OperatorOp::SaveSharing {
            update: Box::new(runtime::SharingUpdate {
                expected_revision,
                selection,
            }),
        };
        let stale_selection = selection.clone();
        selection.limits.cpu_millis /= 2;
        operator_control(&host, save(original_revision.clone(), selection.clone())).await?;
        assert_eq!(
            host.effective_policy()?.limits.cpu_millis,
            selection.limits.cpu_millis
        );
        let revision = host.sharing_state()?.revision;
        assert_ne!(revision, original_revision);
        let stale = operator_control(&host, save(original_revision, stale_selection))
            .await
            .unwrap_err();
        assert!(matches!(
            stale.downcast_ref(),
            Some(SharingEditError::Changed)
        ));
        assert_eq!(
            host.effective_policy()?.limits.cpu_millis,
            selection.limits.cpu_millis
        );
        assert_eq!(host.sharing_state()?.revision, revision);

        operator_control(&host, save(revision.clone(), selection.clone())).await?;
        let latest_revision = host.sharing_state()?.revision;
        assert_ne!(latest_revision, revision);
        let mut expanded = selection.clone();
        expanded.pools.insert("unauthorized".into());
        let invalid = operator_control(&host, save(latest_revision.clone(), expanded))
            .await
            .unwrap_err();
        assert!(matches!(
            invalid.downcast_ref(),
            Some(SharingEditError::Invalid)
        ));
        assert_eq!(host.sharing_state()?.revision, latest_revision);
        assert_eq!(host.effective_policy()?.pools, baseline.pools);
        let mut narrowed = selection.clone();
        narrowed.window_overrides.push(runtime::WindowOverride {
            index: 0,
            weekdays: [1, 3].into_iter().collect(),
            clip: WindowClip {
                opens_after_seconds: 3600,
                closes_before_seconds: 1800,
            },
        });
        operator_control(&host, save(latest_revision.clone(), narrowed.clone())).await?;
        let revision_after_narrowing = host.sharing_state()?.revision;
        let window = host.effective_policy()?.windows.remove(0);
        assert_eq!(window.weekdays, [1, 3]);
        assert_eq!(window.clip.unwrap().opens_after_seconds, 3600);
        let mut duplicate = narrowed.clone();
        duplicate
            .window_overrides
            .push(duplicate.window_overrides[0].clone());
        let invalid = operator_control(&host, save(revision_after_narrowing.clone(), duplicate))
            .await
            .unwrap_err();
        assert!(matches!(
            invalid.downcast_ref(),
            Some(SharingEditError::Invalid)
        ));
        let rule = &mut narrowed.window_overrides[0];
        rule.weekdays.insert(7);
        let invalid = operator_control(
            &host,
            save(revision_after_narrowing.clone(), narrowed.clone()),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            invalid.downcast_ref(),
            Some(SharingEditError::Invalid)
        ));
        narrowed.window_overrides[0].weekdays.remove(&7);
        narrowed.window_overrides[0].clip.opens_after_seconds = 10 * 3600;
        let invalid = operator_control(&host, save(revision_after_narrowing.clone(), narrowed))
            .await
            .unwrap_err();
        assert!(matches!(
            invalid.downcast_ref(),
            Some(SharingEditError::Invalid)
        ));
        assert_eq!(host.sharing_state()?.revision, revision_after_narrowing);
        let owner_dates = DateException {
            from: "2027-01-05".parse()?,
            through: "2027-01-07".parse()?,
        };
        let mut dates = selection.clone();
        dates.date_exceptions.push(owner_dates.clone());
        operator_control(&host, save(revision_after_narrowing.clone(), dates.clone())).await?;
        assert_eq!(
            host.effective_policy()?.date_exceptions,
            [administrator_dates.clone(), owner_dates.clone()]
        );
        let revision_after_dates = host.sharing_state()?.revision;
        dates.date_exceptions = vec![owner_dates; MAX_PROVIDER_DATE_EXCEPTIONS + 1];
        let invalid = operator_control(&host, save(revision_after_dates.clone(), dates.clone()))
            .await
            .unwrap_err();
        assert!(matches!(
            invalid.downcast_ref(),
            Some(SharingEditError::Invalid)
        ));
        assert_eq!(host.sharing_state()?.revision, revision_after_dates);
        dates.date_exceptions.clear();
        operator_control(&host, save(revision_after_dates, dates)).await?;
        assert_eq!(
            host.effective_policy()?.date_exceptions,
            [administrator_dates]
        );
        let latest_revision = host.sharing_state()?.revision;

        let mut new_baseline = baseline;
        new_baseline.limits.cpu_millis = selection.limits.cpu_millis;
        fs::write(&host.policy, serde_json::to_vec(&new_baseline)?)?;
        let stale_policy = operator_control(&host, save(latest_revision.clone(), selection))
            .await
            .unwrap_err();
        assert!(matches!(
            stale_policy.downcast_ref(),
            Some(SharingEditError::Changed)
        ));
        assert_eq!(host.sharing_state()?.revision, latest_revision);
        Ok(())
    }
}
