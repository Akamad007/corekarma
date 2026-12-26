use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use clap::{Parser, Subcommand};
use compute_client::peer::{self, Peer};
use compute_client::{
    diagnostics::{RetryLog, failure},
    net::{self, Api, Connection, rotation::NodeSession},
    runtime,
    supervisor::{self, AdmissionSnapshot, Op, Saved, request},
};
use compute_protocol::peer::{Permit, SourceReport};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{Envelope, verify, verifying},
    domain::{Manifest, PolicyEvaluator, digest},
    wire::*,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{task::JoinSet, time::Instant};
use uuid::Uuid;

const MAX_DISPATCH_CLOCK_WAIT: Duration = Duration::from_millis(250);

#[derive(Parser)]
struct Opt {
    #[command(flatten)]
    connection: Connection,
    #[command(subcommand)]
    cmd: Cmd,
}
#[derive(Subcommand)]
enum Cmd {
    GpuInventory,
    /// Inspect CPU provider prerequisites on this Linux host before enrollment.
    Preflight {
        /// Existing root-owned supervisor state directory.
        #[arg(long, default_value = "/var/lib/compute-pool")]
        state: PathBuf,
        /// Proposed free space floor, in GiB, subject to the built-in minimum.
        #[arg(long, default_value_t = 0)]
        minimum_free_disk_gib: u32,
    },
    SupervisorKey {
        state: PathBuf,
    },
    Rotate {
        dir: PathBuf,
    },
    Enroll {
        dir: PathBuf,
    },
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    SetupLocal,
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    ActivateLocal,
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    ApplyOwnerGpu,
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    ApplyCreditOptIn,
    /// Check the effective disk reserve, CPU sandbox and shared capacity before startup.
    Doctor {
        config: PathBuf,
    },
    Supervisor {
        config: PathBuf,
        socket: PathBuf,
        #[arg(long, env = "POOL_OPERATOR_UID")]
        operator_uid: Option<u32>,
    },
    /// Expose local machine controls over MCP stdio as the configured operator.
    Mcp {
        /// Root-owned operator.sock created by the supervisor.
        socket: PathBuf,
        /// Inspect hardware and status without changing sharing.
        #[arg(long)]
        read_only: bool,
        /// Optional new identity destination fixed by the local operator.
        #[arg(long, conflicts_with = "read_only")]
        enroll_dir: Option<PathBuf>,
    },
    #[cfg(target_os = "linux")]
    MachineDashboard {
        socket: PathBuf,
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    Run {
        dir: PathBuf,
        socket: PathBuf,
        #[arg(long)]
        once: bool,
    },
    /// Check the authenticated local supervisor without probing the runtime or coordinator.
    WorkerHealth {
        socket: PathBuf,
    },
    Status {
        socket: PathBuf,
    },
    /// Pause new jobs and allow admitted work to continue.
    PauseNew {
        state: PathBuf,
    },
    /// Close admission for maintenance. Wait for running work and reports separately.
    Drain {
        state: PathBuf,
    },
    /// Request emergency termination of unfinished platform work and close admission.
    Stop {
        state: PathBuf,
    },
    /// Deprecated emergency stop. Use pause-new to let current work finish.
    Pause {
        state: PathBuf,
    },
    /// Clear local controls after any emergency termination has been confirmed.
    Resume {
        state: PathBuf,
    },
    Guard {
        state: PathBuf,
        node: Uuid,
        attempt: Uuid,
    },
    Expire {
        state: PathBuf,
        node: Uuid,
        attempt: Uuid,
    },
}

#[test]
fn parse_local_controls() -> Result<()> {
    let parse = |name| Opt::try_parse_from(["compute-agent", name, "/var/lib/compute-pool"]);
    assert!(matches!(parse("pause-new")?.cmd, Cmd::PauseNew { .. }));
    assert!(matches!(parse("drain")?.cmd, Cmd::Drain { .. }));
    assert!(matches!(parse("stop")?.cmd, Cmd::Stop { .. }));
    assert!(matches!(parse("pause")?.cmd, Cmd::Pause { .. }));
    assert!(matches!(parse("resume")?.cmd, Cmd::Resume { .. }));
    Ok(())
}

async fn report(api: &Api, socket: &Path, dir: &Path, r: Saved) -> Result<()> {
    tracing::debug!(attempt = %r.id, has_finish = r.finish.is_some(), "reporting saved attempt");
    if let Some(f) = r.finish {
        let cache = dir.join("peer");
        let proof = r
            .proof
            .ok_or_else(|| anyhow::anyhow!("missing supervisor execution evidence"))?;
        if let Some(loss) = r.loss_proof {
            let cached =
                peer::existing_result_time(&cache, r.tenant, &f.output_sha256, f.output_bytes)?;
            if let Some(stored_at) = cached {
                api.finish(&proof, stored_at).await?;
            } else {
                api.post::<Value>("/v1/node/finish", &loss).await?;
            }
        } else {
            let mut stored_at = r.output_stored_at.context("missing output storage time")?;
            if let Some(out) = r.output {
                let bytes = STANDARD.decode(out)?;
                ensure!(digest(&bytes) == f.output_sha256, "journal integrity");
                stored_at = peer::save_result(&cache, r.tenant, &bytes, stored_at)?;
            }
            api.finish(&proof, stored_at).await?;
        }
    } else {
        let proof = r.proof.context("missing supervisor termination evidence")?;
        let action = if proof.purpose == compute_protocol::gpu_memory::PROOF_PURPOSE {
            "gpu-memory-failure"
        } else {
            "terminated"
        };
        api.post::<Value>(&format!("/v1/node/{}/{action}", r.id), &proof)
            .await?;
    }
    request::<bool>(socket, Op::Ack { attempt: r.id }).await?;
    tracing::info!(attempt = %r.id, "attempt report acknowledged");
    Ok(())
}

const RESULT_REPORT_CONCURRENCY: usize = 4;

struct RecoveryRetry {
    failures: u8,
    due: Instant,
}

#[derive(Default)]
struct RecoveryQueue {
    uploads: JoinSet<Result<()>>,
    active: HashMap<tokio::task::Id, Uuid>,
    retries: BTreeMap<Uuid, RecoveryRetry>,
}

impl RecoveryQueue {
    fn reap_finished(&mut self, now: Instant) {
        while let Some(joined) = self.uploads.try_join_next_with_id() {
            let (task, outcome) = match joined {
                Ok(result) => result,
                Err(error) => (error.id(), Err(error.into())),
            };
            let attempt = self.active.remove(&task).expect("tracked recovery task");
            match outcome {
                Ok(()) => {
                    self.retries.remove(&attempt);
                }
                Err(error) => {
                    let retry = self.retries.entry(attempt).or_insert(RecoveryRetry {
                        failures: 0,
                        due: now,
                    });
                    let delay = Duration::from_secs((2 << retry.failures.min(5)).min(60));
                    retry.failures = retry.failures.saturating_add(1);
                    retry.due = now + delay;
                    tracing::debug!(%attempt, reason = failure(&error), retry_in_s=delay.as_secs(), "saved attempt report deferred");
                }
            }
        }
    }

    fn schedule<Fut>(
        &mut self,
        mut pending: Vec<Uuid>,
        now: Instant,
        mut recover: impl FnMut(Uuid) -> Fut,
    ) where
        Fut: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        pending.sort_unstable();
        pending.dedup();
        self.retries
            .retain(|attempt, _| pending.binary_search(attempt).is_ok());
        pending.retain(|attempt| {
            !self.active.values().any(|active| active == attempt)
                && self
                    .retries
                    .get(attempt)
                    .is_none_or(|retry| retry.due <= now)
        });
        // Once a retry is due, it gets a turn even while new reports arrive.
        pending.sort_unstable_by_key(|attempt| {
            (
                self.retries.get(attempt).map_or(now, |retry| retry.due),
                *attempt,
            )
        });
        for attempt in pending
            .into_iter()
            .take(RESULT_REPORT_CONCURRENCY - self.active.len())
        {
            let task = self.uploads.spawn(recover(attempt));
            self.active.insert(task.id(), attempt);
        }
    }
}

async fn recover_report(api: &Api, socket: &Path, dir: &Path, attempt: Uuid) -> Result<()> {
    if let Some(record) = request::<Option<Saved>>(socket, Op::RecoverAttempt { attempt }).await? {
        ensure!(record.id == attempt, "recovery journal ID mismatch");
        report(api, socket, dir, record).await?;
    }
    Ok(())
}

async fn recover_reports(
    api: Api,
    socket: PathBuf,
    dir: PathBuf,
    ready: tokio::sync::oneshot::Sender<()>,
) {
    use tokio::time::{MissedTickBehavior, interval, timeout};
    let mut tick = interval(Duration::from_secs(2));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut queue = RecoveryQueue::default();
    let mut ready = Some(ready);
    let mut retry_log = RetryLog::default();
    loop {
        tick.tick().await;
        queue.reap_finished(Instant::now());
        if queue.active.len() == RESULT_REPORT_CONCURRENCY {
            continue;
        }
        let pending = timeout(
            Duration::from_secs(5),
            request::<Vec<Uuid>>(&socket, Op::RecoveryPending),
        )
        .await
        .context("could not list saved attempts in time")
        .and_then(|result| result);
        retry_log.observe("list_saved_attempts", &pending);
        if let Ok(attempts) = pending {
            if let Some(signal) = ready.take() {
                tracing::info!(
                    pending = attempts.len(),
                    "supervisor recovery inventory available"
                );
                let _ = signal.send(());
            }
            let now = Instant::now();
            queue.reap_finished(now);
            queue.schedule(attempts, now, |attempt| {
                let (api, socket, dir) = (api.clone(), socket.clone(), dir.clone());
                async move {
                    timeout(
                        Duration::from_secs(15),
                        recover_report(&api, &socket, &dir, attempt),
                    )
                    .await
                    .context("attempt recovery timed out")?
                }
            });
        }
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use tokio::{sync::oneshot, time::timeout};

    #[tokio::test]
    async fn new_report_can_start_while_an_earlier_upload_is_still_running() -> Result<()> {
        let (blocked, new) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut queue = RecoveryQueue::default();
        let now = Instant::now();
        let (started, running) = oneshot::channel();
        let mut started = Some(started);
        queue.schedule(vec![blocked, blocked], now, |_| {
            let started = started.take().expect("duplicate report scheduled");
            async move {
                let _ = started.send(());
                std::future::pending().await
            }
        });
        timeout(Duration::from_secs(1), running).await??;
        let (reported, delivered) = oneshot::channel();
        let mut reported = Some(reported);
        queue.schedule(vec![blocked, new], now + Duration::from_secs(2), |id| {
            assert_eq!(id, new);
            let reported = reported.take().unwrap();
            async move {
                let _ = reported.send(());
                Ok(())
            }
        });
        timeout(Duration::from_secs(1), delivered).await??;
        assert!(queue.active.values().any(|&id| id == blocked));
        Ok(())
    }

    #[tokio::test]
    async fn failing_attempt_retries_back_off_and_are_forgotten_after_ack() -> Result<()> {
        let (damaged, healthy) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut queue = RecoveryQueue::default();
        let mut now = Instant::now();
        let mut seen = Vec::new();
        for delay in [2, 4, 8, 16, 32, 60, 60] {
            queue.schedule(vec![damaged], now, |attempt| {
                seen.push(attempt);
                async { anyhow::bail!("damaged example journal") }
            });
            timeout(Duration::from_secs(1), async {
                while !queue.active.is_empty() {
                    queue.reap_finished(now);
                    tokio::task::yield_now().await;
                }
            })
            .await?;
            assert_eq!(seen.pop(), Some(damaged));
            assert_eq!(
                queue.retries[&damaged].due,
                now + Duration::from_secs(delay)
            );
            queue.schedule(vec![damaged], now, |_| async {
                panic!("retry scheduled before its deadline")
            });
            assert!(queue.active.is_empty());
            now += Duration::from_secs(delay);
        }
        queue.schedule(vec![healthy], now, |attempt| {
            assert_eq!(attempt, healthy);
            async { Ok(()) }
        });
        assert!(!queue.retries.contains_key(&damaged));
        Ok(())
    }
}

async fn renew_attempt(api: &Api, socket: &Path, id: Uuid) -> Result<()> {
    if request::<bool>(socket, Op::Known { attempt: id }).await? {
        let grant: Envelope = api.post(&format!("/v1/node/{id}/heartbeat"), &()).await?;
        request::<bool>(socket, Op::Renew { grant }).await?;
    }
    Ok(())
}

async fn reconcile_stop(api: &Api, socket: &Path, lease: NodeLease) -> Result<()> {
    let id = lease.attempt;
    let proof: Envelope = request(
        socket,
        Op::Abort {
            grant: lease.stop.context("missing signed cancellation")?,
        },
    )
    .await?;
    api.post::<Value>(&format!("/v1/node/{id}/terminated"), &proof)
        .await?;
    tracing::info!(attempt = %id, "coordinator acknowledged termination");
    if request::<bool>(socket, Op::Known { attempt: id }).await? {
        request::<bool>(socket, Op::Ack { attempt: id }).await?;
    }
    Ok(())
}

async fn process_lease_snapshot<R, S>(
    leases: Vec<NodeLease>,
    stop_batch: &mut tokio::task::JoinSet<()>,
    renew: impl FnOnce(Vec<Uuid>) -> R,
    stop: impl FnOnce(Vec<NodeLease>) -> S,
) where
    R: std::future::Future<Output = ()>,
    S: std::future::Future<Output = ()> + Send + 'static,
{
    if let Some(Err(error)) = stop_batch.try_join_next() {
        tracing::warn!(
            cancelled = error.is_cancelled(),
            "stop reconciliation task ended"
        );
    }
    let mut renewals = Vec::new();
    let mut stops = Vec::new();
    for lease in leases {
        match lease.state.as_str() {
            "started" => renewals.push(lease.attempt),
            "cancel_requested" | "termination_unconfirmed" => stops.push(lease),
            _ => {}
        }
    }
    // The coordinator keeps advertising each stop until it records the signed
    // confirmation. Leave pending work in PostgreSQL rather than queueing snapshots.
    if stop_batch.is_empty() && !stops.is_empty() {
        stop_batch.spawn(stop(stops));
    }
    renew(renewals).await;
}

async fn maintain_leases(api: Api, socket: PathBuf) {
    use futures_util::{StreamExt, stream};
    use tokio::time::{MissedTickBehavior, interval, timeout};

    let mut stop_batch = tokio::task::JoinSet::new();
    let mut tick = interval(Duration::from_secs(10));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let leases = match api.get::<Vec<NodeLease>>("/v1/node/leases").await {
            Ok(leases) => leases,
            Err(error) => {
                tracing::debug!(reason = failure(&error), "lease snapshot deferred");
                continue;
            }
        };
        process_lease_snapshot(
            leases,
            &mut stop_batch,
            |attempts| {
                stream::iter(attempts).for_each_concurrent(8, |id| {
                    let api = &api;
                    let socket = &socket;
                    async move {
                        // Eight waves at the 64-worker limit must fit within the
                        // minimum 120-second reconnect window alongside discovery.
                        if let Err(error) = timeout(Duration::from_secs(8), renew_attempt(api, socket, id))
                            .await
                            .context("renewal timed out")
                            .and_then(|result| result)
                        {
                            tracing::debug!(attempt=%id, reason = failure(&error), "attempt heartbeat deferred");
                        }
                    }
                })
            },
            |stops| {
                let api = api.clone();
                let socket = socket.clone();
                async move {
                    // Local stop cleanup is serialized by the supervisor journal.
                    stream::iter(stops).for_each_concurrent(2, |lease| {
                        let id = lease.attempt;
                        let api = &api;
                        let socket = &socket;
                        async move {
                            if let Err(error) = timeout(Duration::from_secs(40), reconcile_stop(api, socket, lease))
                                .await
                                .context("stop reconciliation timed out")
                                .and_then(|result| result)
                            {
                                tracing::debug!(attempt=%id, reason = failure(&error), "stop confirmation deferred");
                            }
                        }
                    }).await;
                }
            },
        )
        .await;
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;
    use tokio::{sync::oneshot, task::JoinSet, time::timeout};

    #[tokio::test]
    async fn a_blocked_stop_batch_cannot_delay_later_renewals() -> Result<()> {
        let stopped = Uuid::new_v4();
        let started = Uuid::new_v4();
        let staged = Uuid::new_v4();
        let snapshot = || {
            [
                (stopped, "termination_unconfirmed"),
                (started, "started"),
                (staged, "leased"),
            ]
            .into_iter()
            .map(|(attempt, state)| NodeLease {
                attempt,
                state: state.into(),
                stop: None,
            })
            .collect()
        };
        let (stopping, stop_started) = oneshot::channel();
        let (release_stop, blocked) = oneshot::channel::<()>();
        let mut batch = JoinSet::new();
        let renew = |attempts: Vec<Uuid>| async move {
            assert_eq!(attempts, [started]);
        };

        timeout(
            Duration::from_secs(2),
            process_lease_snapshot(snapshot(), &mut batch, renew, |stops| async move {
                assert_eq!(stops.len(), 1);
                assert_eq!(stops[0].attempt, stopped);
                stopping.send(()).unwrap();
                blocked.await.unwrap();
            }),
        )
        .await?;
        timeout(Duration::from_secs(2), stop_started).await??;

        timeout(
            Duration::from_secs(2),
            process_lease_snapshot(snapshot(), &mut batch, renew, |_| async {
                panic!("another stop batch started while the earlier one was blocked");
            }),
        )
        .await?;
        assert_eq!(batch.len(), 1);
        release_stop.send(()).unwrap();
        timeout(Duration::from_secs(2), batch.join_next())
            .await?
            .context("missing stop batch")??;
        Ok(())
    }
}
struct PollTiming {
    blocked_report: Option<(AdmissionBlock, tokio::time::Instant)>,
    reported_once: bool,
}

impl PollTiming {
    fn should_report(&self, block: AdmissionBlock) -> bool {
        self.blocked_report
            .is_none_or(|(last, when)| last != block || when.elapsed() >= Duration::from_secs(10))
    }

    fn reported(&mut self, block: Option<AdmissionBlock>) {
        if !self.reported_once || self.blocked_report.map(|(last, _)| last) != block {
            tracing::info!(
                admission = block.map_or("open", AdmissionBlock::as_str),
                "reported worker admission"
            );
        }
        self.reported_once = true;
        self.blocked_report = block.map(|reason| (reason, Instant::now()));
    }
}

async fn report_capacity(api: &Api, socket: &Path) -> Result<()> {
    use compute_protocol::capacity::{Challenge, ENDPOINT};
    let challenge: Challenge = api.post("/v1/node/capacity/challenge", &()).await?;
    let proof: Envelope = request(socket, Op::CapacityEvidence { challenge }).await?;
    api.post::<Value>(ENDPOINT, &proof).await?;
    Ok(())
}

async fn maintain_capacity(api: Api, socket: PathBuf) {
    let mut retry_log = RetryLog::default();
    loop {
        let report = tokio::time::timeout(Duration::from_secs(60), report_capacity(&api, &socket))
            .await
            .context("capacity report timed out")
            .and_then(|result| result);
        retry_log.observe("signed_capacity_report", &report);
        let delay = Duration::from_secs(if report.is_ok() { 120 } else { 30 });
        tokio::time::sleep(delay).await;
    }
}

async fn prepare(
    api: &Api,
    dir: &Path,
    socket: &Path,
    peer: &Peer,
    timing: &mut PollTiming,
    agent_at_worker_limit: bool,
    once: bool,
) -> Result<Option<Op>> {
    api.post::<Value>("/v1/node/peer", &peer.address()).await?;
    let _ = request::<Value>(socket, Op::CoordinatorContact).await;
    let snapshot = request(socket, Op::AdmissionSnapshot).await?;
    let (mut poll, mut block) = match snapshot {
        AdmissionSnapshot::Closed(report) => {
            if timing.should_report(report.block) {
                api.post::<Value>(ADMISSION_CLOSED_ENDPOINT, &report)
                    .await?;
                timing.reported(Some(report.block));
            }
            return Ok(None);
        }
        AdmissionSnapshot::Report { poll, block } => (poll, block),
    };
    if once {
        report_capacity(api, socket).await?;
    }
    if agent_at_worker_limit && block.is_none() {
        poll.policy.paused = true;
        block = Some(AdmissionBlock::WorkerLimit);
    }
    // Report changes immediately and keep a sustained block fresh without
    // repeating the same coordinator write on every idle agent cycle.
    if block.is_some_and(|reason| !timing.should_report(reason)) {
        return Ok(None);
    }
    let dispatch = api.poll(&poll, block).await?;
    timing.reported(block);
    let Some(d) = dispatch else {
        return Ok(None);
    };
    ensure!(
        !poll.policy.paused,
        "dispatch received while admission was closed"
    );
    let id: Identity = net::load(&dir.join("identity.json"))?;
    let m: Manifest = verify(&verifying(&id.dispatch_public)?, "dispatch", &d.manifest)?;
    ensure!(m.node == id.node, "node mismatch");
    // Allow a small clock offset without evaluating policy before the signed issue time.
    if let Ok(wait) = Duration::try_from(m.issued - UtcInstant::now())
        && wait <= MAX_DISPATCH_CLOCK_WAIT
    {
        tokio::time::sleep(wait).await;
    }
    poll.policy.evaluate(&m, UtcInstant::now())?;
    tracing::info!(
        node = %m.node, job = %m.job, task = %m.task, attempt = %m.attempt,
        fence = m.fence, "dispatch passed worker policy"
    );
    let report: SourceReport = api
        .get(&format!("/v1/node/{}/input-grant", m.attempt))
        .await?;
    let server = verifying(&id.dispatch_public)?;
    let permit: Permit = verify(&server, "peer-read", &report.permit)?;
    ensure!(
        permit.attempt == m.attempt && permit.fence == m.fence && permit.tenant == m.tenant,
        "coordinator input attempt mismatch"
    );
    let input = api.coordinator_input(m.attempt, permit.transfer).await?;
    let transfer = peer.acknowledge_coordinator_input(report, &server, &input)?;
    ensure!(digest(&input) == m.shard.input_sha256, "input integrity");
    let grant: Envelope = api
        .post(&format!("/v1/node/{}/start", m.attempt), &transfer)
        .await?;
    tracing::debug!(attempt = %m.attempt, "start grant received for supervisor review");
    Ok(Some(Op::Run {
        dispatch: Box::new(d),
        grant,
        transfer: Box::new(transfer),
        input: STANDARD.encode(input),
    }))
}

#[tokio::main]
async fn main() -> Result<()> {
    compute_client::diagnostics::run(execute).await
}

async fn execute(o: Opt) -> Result<()> {
    match o.cmd {
        Cmd::Rotate { dir } => {
            let mut session = NodeSession::open(&o.connection, &dir)?;
            let expiry = session.rotate().await?;
            println!(
                "Node certificate installed. Expires at {expiry}. Running agents with automatic renewal reload it within a minute."
            );
        }
        Cmd::SupervisorKey { state } => {
            println!("{}", supervisor::initialize_execution_key(&state)?)
        }
        Cmd::GpuInventory => println!(
            "{}",
            serde_json::to_string_pretty(&compute_client::gpu::inspect()?)?
        ),
        Cmd::Enroll { dir } => {
            println!(
                "{}",
                compute_client::enrollment::enroll(&o.connection, &dir).await?
            );
        }
        #[cfg(target_os = "linux")]
        Cmd::SetupLocal => compute_client::provider_setup::enroll().await?,
        #[cfg(target_os = "linux")]
        Cmd::ActivateLocal => compute_client::provider_setup::activate().await?,
        #[cfg(target_os = "linux")]
        Cmd::ApplyOwnerGpu => compute_client::provider_setup::gpu_upgrade::apply().await?,
        #[cfg(target_os = "linux")]
        Cmd::ApplyCreditOptIn => compute_client::provider_setup::credit_upgrade::apply()?,
        Cmd::Mcp {
            socket,
            enroll_dir,
            read_only,
        } => {
            compute_client::mcp::serve_machine(
                &socket,
                enroll_dir.as_deref().map(|dir| (&o.connection, dir)),
                read_only,
            )
            .await?;
        }
        Cmd::Preflight {
            state,
            minimum_free_disk_gib,
        } => {
            let report = runtime::preflight(&state, minimum_free_disk_gib).await;
            println!("{}", serde_json::to_string_pretty(&report)?);
            ensure!(
                report.passed(),
                "Resolve the failed provider prerequisites and retry preflight"
            );
        }
        Cmd::Doctor { config } => {
            let h = supervisor::load_host(&config)?;
            println!("{}", serde_json::to_string_pretty(&h.doctor().await?)?)
        }
        Cmd::Supervisor {
            config,
            socket,
            operator_uid,
        } => supervisor::serve(&config, &socket, operator_uid).await?,
        #[cfg(target_os = "linux")]
        Cmd::MachineDashboard { socket, port } => {
            compute_client::machine::serve(socket, port).await?
        }
        Cmd::Run { dir, socket, once } => {
            ensure!(
                o.connection.token.is_none(),
                "remove enrollment token before polling"
            );
            let poller_lock = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(dir.join("poller.lock"))?;
            poller_lock
                .try_lock()
                .context("another provider agent is using this identity")?;
            let peer_dir = dir.join("peer");
            Peer::run_service(&peer_dir, async move |peer| {
            let mut background = tokio::task::JoinSet::new();
            let serving = peer.clone();
            let spool = dir.join("peer");
            let public = verifying(&fs::read_to_string(dir.join("dispatch.pub"))?)?;
            let peer_service = serving.serve(spool, public);
            tokio::pin!(peer_service);
            let session = NodeSession::open(&o.connection, &dir)?;
                let api = session.api();
                if !once {
                    #[cfg(target_os = "linux")]
                if std::env::var("POOL_SHARED_PICKUP").as_deref() == Ok("1") {
                    let uid = std::env::var_os("POOL_OPERATOR_UID").context("missing operator UID")?;
                    let uid = uid.to_str().context("invalid operator UID")?.parse()?;
                    let listener = peer.clone();
                    let storage = dir.join("peer");
                    background.spawn(async move {
                        if let Err(error) = listener.serve_local_pickup(storage, public, uid).await {
                            tracing::warn!(reason = failure(&error), "local result listener stopped");
                        }
                    });
                }
                background.spawn(session.maintain());
            let result_peer = peer.clone();
            let result_api = api.clone();
            let result_spool = dir.join("peer");
            background.spawn(async move {
                if let Err(error) = result_peer
                    .serve_rendezvous(result_api, result_spool, public)
                    .await
                {
                    tracing::warn!(reason = failure(&error), "result rendezvous stopped");
                }
            });
                }
            background.spawn(maintain_leases(api.clone(), socket.clone()));
            let address = peer.clone();
            let advertise = api.clone();
            background.spawn(async move {
                loop {
                    if let Err(e) = advertise
                        .post::<Value>("/v1/node/peer", &address.address())
                        .await
                    {
                        tracing::debug!(reason = failure(&e),"peer advertisement deferred");
                    }
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            });
            let reporter = api.clone();
            let journal = dir.join("peer");
            background.spawn(peer::report_loop(
                reporter,
                journal,
                "/v1/node/transfer-source",
            ));
                    let retention_api = api.clone();
                    let results = dir.join("peer");
                    background.spawn(async move {
                        let mut after = None;
                        loop {
                            if let Err(error) = peer::prune_provider_results(&retention_api, &results, &mut after).await {
                                tracing::debug!(reason = failure(&error), "provider result cleanup deferred");
                            }
                            tokio::time::sleep(Duration::from_secs(60)).await;
                        }
                    });
            let api = api.clone();
            if once {
                let replay = async {
                    let Some(record) = request::<Option<Saved>>(&socket, Op::Recover).await? else {
                        return Ok(false);
                    };
                    report(&api, &socket, &dir, record).await?;
                    Ok::<_, anyhow::Error>(true)
                };
                let recovered = tokio::select! {
                    result = &mut peer_service => { result?; anyhow::bail!("peer service closed"); }
                    result = replay => result?,
                };
                if recovered {
                    return Ok(());
                }
            } else {
                // Signed hardware evidence is independent of live sandbox readiness and job admission.
                background.spawn(maintain_capacity(api.clone(), socket.clone()));
                let (ready, recovery_available) = tokio::sync::oneshot::channel();
                background.spawn(recover_reports(api.clone(), socket.clone(), dir.clone(), ready));
                tokio::select! {
                    result = &mut peer_service => { result?; anyhow::bail!("peer service closed"); }
                    result = recovery_available => result.context("result recovery task stopped")?,
                }
            }
                let mut timing = PollTiming {
                    blocked_report: None,
                reported_once: false,
                };
            let mut retry_log = RetryLog::default();
            let mut active = tokio::task::JoinSet::new();
                loop {
                    while let Some(result) = active.try_join_next() {
                        match result {
                            Ok(Ok(())) => {}
                            Ok(Err(error)) => tracing::warn!(reason = failure(&error), "worker execution deferred"),
                            Err(error) => tracing::warn!(cancelled = error.is_cancelled(), "worker execution task ended"),
                        }
                    }
                    let mut delay = Duration::from_secs(2);
                    let agent_at_worker_limit =
                        active.len() >= usize::from(compute_protocol::domain::MAX_PROVIDER_WORKERS);
                    let work = tokio::select! {
                        biased;
                        result = &mut peer_service => { result?; anyhow::bail!("peer service closed"); }
                        result = prepare(&api, &dir, &socket, &peer, &mut timing, agent_at_worker_limit, once) => result,
                    };
                    retry_log.observe("prepare_work", &work);
                    match work {
                        Ok(Some(op)) if once => {
                            return tokio::select! {
                                result = &mut peer_service => {
                                    result?;
                                    anyhow::bail!("peer service closed");
                                }
                                result = async {
                                    let saved = request(&socket, op).await?;
                                    report(&api, &socket, &dir, saved).await
                                } => result,
                            };
                        }
                        Ok(Some(op)) => {
                            let sock = socket.clone();
                            active.spawn(async move {
                                request::<Saved>(&sock, op).await.map(|_| ())
                            });
                            delay = Duration::from_millis(250);
                        }
                        Ok(None) if once => return Ok(()),
                        Ok(None) => {}
                        Err(error) if once => return Err(error),
                        Err(_) => {}
                    }
                    tokio::select! {
                        result = &mut peer_service => { result?; anyhow::bail!("peer service closed"); }
                        _ = tokio::time::sleep(delay) => {}
                    }
                }
            })
            .await?;
        }
        Cmd::WorkerHealth { socket } => {
            let healthy =
                tokio::time::timeout(Duration::from_secs(2), request::<bool>(&socket, Op::Health))
                    .await
                    .context("local supervisor health check timed out")??;
            ensure!(healthy, "local supervisor did not confirm health");
        }
        Cmd::Status { socket } => {
            let p: Poll = request(&socket, Op::Inventory).await?;
            println!("{}", serde_json::to_string_pretty(&p)?)
        }
        Cmd::PauseNew { state } => {
            runtime::trusted(&state)?;
            supervisor::LocalAdmission::lock(&state)?.pause_new()?;
        }
        Cmd::Drain { state } => {
            runtime::trusted(&state)?;
            supervisor::LocalAdmission::lock(&state)?.drain()?;
        }
        Cmd::Stop { state } => supervisor::stop_local(&state).await?,
        Cmd::Pause { state } => {
            eprintln!(
                "Warning: pause is a deprecated emergency stop. Use pause-new to keep current work running."
            );
            supervisor::stop_local(&state).await?;
        }
        Cmd::Resume { state } => {
            runtime::trusted(&state)?;
            supervisor::LocalAdmission::lock(&state)?.resume()?;
        }
        Cmd::Guard {
            state,
            node,
            attempt,
        } => runtime::guard(&state, node, attempt).await?,
        Cmd::Expire {
            state,
            node,
            attempt,
        } => runtime::expire(&state, node, attempt).await?,
    }
    Ok(())
}
