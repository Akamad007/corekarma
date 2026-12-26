use crate::App;
use anyhow::{Result, ensure};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{Envelope, sign, verify},
    domain::*,
    schedule::{Timing, upcoming},
    wire::*,
};
use serde_json::{Value, json};
use sqlx::{Acquire, PgPool, Postgres, Row, Transaction};
use time::Duration;
use uuid::Uuid;

pub(crate) const LAUNCH_GRACE_SECONDS: i64 = 20;

/// Even the shortest admitted job reserves one second plus the launch allowance.
pub(super) fn offer_open(policy: &Policy, now: UtcInstant) -> bool {
    let earliest_finish = now + Duration::seconds(LAUNCH_GRACE_SECONDS + 1);
    policy.can_offer_at(now, earliest_finish).unwrap_or(false)
}

/// Both callers hold the account row FOR UPDATE through token issuance.
/// Consumed or expired enrollment codes never count as registered machines.
pub(crate) async fn check_enrollment_quota(
    tx: &mut Transaction<'_, Postgres>,
    account: Uuid,
) -> Result<i64> {
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT 1 FROM tokens
          WHERE account=$1 AND scope='enroll' AND NOT consumed
          AND expires>statement_timestamp() LIMIT 5) AS pending",
    )
    .bind(account)
    .fetch_one(&mut **tx)
    .await?;
    if pending >= 5 {
        return Err(crate::api::Denial(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "five enrollment tokens already pending",
        )
        .into());
    }
    Ok(pending)
}

pub async fn record_evidence(
    tx: &mut Transaction<'_, Postgres>,
    attempt: Uuid,
    kind: &str,
    evidence: Value,
) -> Result<()> {
    sqlx::query("INSERT INTO attempt_evidence(attempt,kind,evidence) VALUES($1,$2,$3)")
        .bind(attempt)
        .bind(kind)
        .bind(evidence)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
/// Serialize all account creation, invitation and rename paths for one login.
pub(crate) async fn login_name_lock(tx: &mut sqlx::PgConnection, username: &str) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,79552207))")
        .bind(username)
        .execute(tx)
        .await?;
    Ok(())
}

/// Call after login_name_lock so a concurrent invitation cannot claim the name.
pub(crate) async fn name_reserved(tx: &mut sqlx::PgConnection, username: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM console_invitations WHERE username=$1
         AND NOT revoked AND accepted_by IS NULL AND expires>clock_timestamp())",
    )
    .bind(username)
    .fetch_one(tx)
    .await?)
}

pub(crate) async fn set_pool_member(
    tx: &mut sqlx::PgConnection,
    account: Uuid,
    pool: &str,
    grant: bool,
) -> Result<bool> {
    let statement = if grant {
        "INSERT INTO pool_members(account,pool) VALUES($1,$2) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM pool_members WHERE account=$1 AND pool=$2"
    };
    Ok(sqlx::query(statement)
        .bind(account)
        .bind(pool)
        .execute(tx)
        .await?
        .rows_affected()
        == 1)
}

/// Distinguish an unknown node from a retry. Concurrent revocations serialize here.
pub(crate) async fn revoke_node(tx: &mut sqlx::PgConnection, node: Uuid) -> Result<bool> {
    let revoked: bool = sqlx::query_scalar("SELECT revoked FROM nodes WHERE id=$1 FOR UPDATE")
        .bind(node)
        .fetch_one(&mut *tx)
        .await?;
    if !revoked {
        sqlx::query("UPDATE nodes SET revoked=true WHERE id=$1")
            .bind(node)
            .execute(tx)
            .await?;
    }
    Ok(!revoked)
}

pub async fn event(
    tx: &mut Transaction<'_, Postgres>,
    kind: &str,
    id: Uuid,
    data: Value,
) -> Result<()> {
    sqlx::query("INSERT INTO outbox(kind,entity,data) VALUES($1,$2,$3)")
        .bind(kind)
        .bind(id)
        .bind(data)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
/// Expected admission refusals that can safely become a terminal submission receipt.
#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SubmissionDenial {
    InvalidJob,
    CreditRequired,
    LegacyCreditTariff,
    PoolAccessRequired,
    WorkloadUnavailable,
    CatalogLimits,
    PaymentAssetUnavailable,
    DispatchProfileUnavailable,
    FundingDispatchUnavailable,
    MissingInputs,
    TaskLimit,
    InvalidScheduleOptions,
    FutureTimingRequired,
    ScheduleLimit,
    ScheduleTimeUnavailable,
}

impl std::fmt::Display for SubmissionDenial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::LegacyCreditTariff => "Choose cpu-v3 and authorize at least one credit for the job.",
            Self::CreditRequired => "Every job requires contribution credits and an eligible provider account.",
            Self::InvalidJob => "Review the job settings and fix any invalid values.",
            Self::PoolAccessRequired => "You no longer have access to this pool. Choose another pool.",
            Self::WorkloadUnavailable => "This workload version is unavailable. Choose a current version.",
            Self::CatalogLimits => "The job exceeds the workload’s resource, time, or output limits.",
            Self::PaymentAssetUnavailable => "This payment option is unavailable. Choose another option.",
            Self::DispatchProfileUnavailable => "This coordinator cannot dispatch the required runtime profile. Choose a workload with a qualified runtime or contact the operator.",
            Self::FundingDispatchUnavailable => "This payment method is disabled for dispatch. Choose an enabled payment method or contact the pool operator.",
            Self::MissingInputs => "An input is unavailable. Select or register the input again.",
            Self::TaskLimit => "Your account has reached its outstanding task limit. Wait for work to finish or submit fewer tasks.",
            Self::InvalidScheduleOptions => "Review the schedule limits and fix any invalid values.",
            Self::FutureTimingRequired => "Choose a future start or a recurring schedule.",
            Self::ScheduleLimit => "Your account has reached its schedule limit. Remove a schedule before trying again.",
            Self::ScheduleTimeUnavailable => "The schedule no longer has an eligible future time. Choose a new start.",
        })
    }
}

impl std::error::Error for SubmissionDenial {}

pub(crate) fn require_dispatch(
    app: &App,
    def: &JobDef,
) -> std::result::Result<(), SubmissionDenial> {
    require_credit(app, &def.quote.asset)?;
    if !crate::dispatch_profiles::qualified(app, def) {
        return Err(SubmissionDenial::DispatchProfileUnavailable);
    }
    if def.quote.asset == "contribution" && !def.quote.uses_credit_floor() {
        return Err(SubmissionDenial::LegacyCreditTariff);
    }
    crate::dispatch_profiles::funding_available(app, &def.quote.asset)
        .then_some(())
        .ok_or(SubmissionDenial::FundingDispatchUnavailable)
}

pub(crate) fn require_credit(app: &App, asset: &str) -> std::result::Result<(), SubmissionDenial> {
    if asset == "contribution" || crate::dispatch_profiles::legacy_fixture(app) {
        Ok(())
    } else {
        Err(SubmissionDenial::CreditRequired)
    }
}

pub async fn approved(
    tx: &mut Transaction<'_, Postgres>,
    app: &App,
    tenant: Uuid,
    def: &JobDef,
) -> Result<(Envelope, Template)> {
    def.validate().map_err(|_| SubmissionDenial::InvalidJob)?;
    ensure!(
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM accounts WHERE id=$1 AND NOT disabled FOR SHARE"
        )
        .bind(tenant)
        .fetch_optional(&mut **tx)
        .await?
        .is_some(),
        "account disabled"
    );
    ensure!(
        consumer_pool_access(tx, tenant, def).await?,
        SubmissionDenial::PoolAccessRequired
    );
    approved_template(tx, app, def).await
}

async fn approved_template(
    tx: &mut Transaction<'_, Postgres>,
    app: &App,
    def: &JobDef,
) -> Result<(Envelope, Template)> {
    let raw: Value = sqlx::query_scalar(
        "SELECT review FROM catalog WHERE name=$1 AND version=$2 AND NOT revoked FOR SHARE",
    )
    .bind(&def.template)
    .bind(i32::try_from(def.template_version).map_err(|_| SubmissionDenial::WorkloadUnavailable)?)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(SubmissionDenial::WorkloadUnavailable)?;
    let review: Envelope = serde_json::from_value(raw)?;
    let template: Template = verify(&app.publisher, "catalog", &review)?;
    template.validate()?;
    ensure!(
        template.kind.id() == def.template
            && template.version == def.template_version
            && def.resources.fits(&template.max)
            && def.timeout_s <= template.timeout_s
            && def.max_output_bytes <= template.output_bytes,
        SubmissionDenial::CatalogLimits
    );
    ensure!(
        matches!(def.quote.asset.as_str(), "owner" | "contribution")
            || (def.quote.asset == "purchased-usd" && app.payment.is_some()),
        SubmissionDenial::PaymentAssetUnavailable
    );
    Ok((review, template))
}
async fn consumer_pool_access(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    def: &JobDef,
) -> Result<bool> {
    if def.quote.asset == "owner" {
        return Ok(true);
    }
    Ok(
        sqlx::query("SELECT account FROM pool_members WHERE account=$1 AND pool=$2 FOR KEY SHARE")
            .bind(tenant)
            .bind(&def.pool)
            .fetch_optional(&mut **tx)
            .await?
            .is_some(),
    )
}
pub async fn inputs(tx: &mut Transaction<'_, Postgres>, tenant: Uuid, def: &JobDef) -> Result<()> {
    let hashes: Vec<&str> = def.tasks.iter().map(|t| t.input_sha256.as_str()).collect();
    let missing: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM unnest($2::text[]) AS h WHERE NOT EXISTS(
           SELECT 1 FROM artifacts a WHERE a.tenant=$1 AND a.sha=h
             AND peer IS NOT NULL AND recipient IS NOT NULL AND (input_data IS NOT NULL OR $3)))",
    )
    .bind(tenant)
    .bind(hashes)
    .bind(cfg!(test))
    .fetch_one(&mut **tx)
    .await?;
    ensure!(!missing, SubmissionDenial::MissingInputs);
    Ok(())
}
pub async fn admission_limits(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
) -> Result<(i32, i32)> {
    sqlx::query("INSERT INTO admission_limits(tenant) VALUES($1) ON CONFLICT DO NOTHING")
        .bind(tenant)
        .execute(&mut **tx)
        .await?;
    Ok(sqlx::query_as(
        "SELECT outstanding_tasks,schedules FROM admission_limits WHERE tenant=$1 FOR UPDATE",
    )
    .bind(tenant)
    .fetch_one(&mut **tx)
    .await?)
}

pub async fn materialize(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    def: &JobDef,
    schedule: Option<(Uuid, &Timing)>,
    time: UtcInstant,
    rev: i64,
    status: &str,
) -> Result<Option<Uuid>> {
    let mut status = status;
    if status == "eligible" {
        let (limit, _) = admission_limits(tx, tenant).await?;
        let active: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks t JOIN jobs j ON j.id=t.job WHERE j.tenant=$1 AND t.state IN ('queued','leased','awaiting_delivery','termination_unconfirmed')")
            .bind(tenant).fetch_one(&mut **tx).await?;
        if active + i64::try_from(def.tasks.len())? > i64::from(limit) {
            ensure!(schedule.is_some(), SubmissionDenial::TaskLimit);
            status = "account_backlog_limit";
        }
    }
    let occ = Uuid::new_v4();
    let job = Uuid::new_v4();
    let (schedule_id, timing) = schedule.unzip();
    let offset = timing
        .map(|rule| rule.utc_offset_seconds_at(time))
        .transpose()?
        .flatten();
    let n = sqlx::query(
        "INSERT INTO occurrences(id,schedule_id,scheduled_for,revision,status,snapshot,timing_snapshot,utc_offset_seconds)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8)
         ON CONFLICT(schedule_id,scheduled_for) DO NOTHING",
    )
    .bind(occ)
    .bind(schedule_id)
    .bind(time)
    .bind(rev)
    .bind(status)
    .bind(serde_json::to_value(def)?)
    .bind(timing.map(serde_json::to_value).transpose()?)
    .bind(offset)
    .execute(&mut **tx)
    .await?;
    if n.rows_affected() == 0 || status != "eligible" {
        return Ok(None);
    }
    sqlx::query(
        "INSERT INTO jobs(id,tenant,occurrence,definition,deadline) VALUES($1,$2,$3,$4,$5)",
    )
    .bind(job)
    .bind(tenant)
    .bind(occ)
    .bind(serde_json::to_value(def)?)
    .bind(time + Duration::seconds(def.max_start_delay_s.into()))
    .execute(&mut **tx)
    .await?;
    sqlx::query("INSERT INTO tasks(id,job,shard) SELECT gen_random_uuid(),$1,shard FROM generate_series(0,$2) AS shard").bind(job).bind(def.tasks.len() as i32-1).execute(&mut **tx).await?;
    event(tx, "job.created", job, json!({"occurrence":occ})).await?;
    Ok(Some(job))
}
pub(crate) async fn prune_expired_node_certificates(pg: &sqlx::PgPool) -> Result<u64> {
    let deleted = sqlx::query(
        "WITH expired AS (
           SELECT fingerprint FROM node_previous_certs WHERE expires<=statement_timestamp()
           ORDER BY expires,fingerprint LIMIT 256 FOR UPDATE SKIP LOCKED
         ) DELETE FROM node_previous_certs p USING expired e WHERE p.fingerprint=e.fingerprint",
    )
    .execute(pg)
    .await?;
    Ok(deleted.rows_affected())
}

#[cfg(test)]
pub async fn tick(app: &App) -> Result<()> {
    expire_work(app).await?;
    let batch = Box::pin(crate::scheduler::Sweep::default().page(app)).await?;
    ensure!(batch.failures == 0, "schedule failed during test tick");
    Ok(())
}

pub(super) async fn expire_work(app: &App) -> Result<()> {
    let mut tx = app.pg.begin().await?;
    sqlx::query(
        "WITH expired AS (SELECT transfer FROM result_rendezvous
           WHERE expires<=statement_timestamp() ORDER BY expires,transfer LIMIT 256
           FOR UPDATE SKIP LOCKED)
         DELETE FROM result_rendezvous r USING expired e WHERE r.transfer=e.transfer",
    )
    .execute(&mut *tx)
    .await?;
    // An unclaimed result is finished execution. Close the delivery window once,
    // without retrying the workload or settling a result the consumer never verified.
    let pickups = sqlx::query(
        "WITH due AS (
        SELECT a.id,a.task,a.fence FROM attempts a JOIN tasks t ON t.id=a.task
        WHERE a.state='awaiting_delivery' AND a.result_until<=statement_timestamp()
        AND t.state='awaiting_delivery' AND t.fence=a.fence AND t.accepted IS NULL
        ORDER BY a.result_until,a.id LIMIT 128 FOR UPDATE OF a,t SKIP LOCKED
      ), finished AS (
        UPDATE attempts a SET state='completed_uncollected' FROM due d WHERE a.id=d.id
        RETURNING a.id,a.task,a.fence
      ), tasks_finished AS (
        UPDATE tasks t SET state='completed_uncollected' FROM finished f
        WHERE t.id=f.task AND t.fence=f.fence RETURNING f.id,t.id AS task
      ) INSERT INTO outbox(kind,entity,data)
        SELECT 'result.pickup_expired',id,jsonb_build_object('task',task) FROM tasks_finished",
    )
    .execute(&mut *tx)
    .await?;
    let fenced: i32 = sqlx::query_scalar("SELECT expire_disconnected()")
        .fetch_one(&mut *tx)
        .await?;
    // Give initial deadlines and retries separate budgets so neither can hold up the other.
    let queue = sqlx::query(include_str!("queued_expiry.sql"))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let pickup_expired = pickups.rows_affected();
    let queue_expired = queue.rows_affected();
    if fenced > 0 || pickup_expired > 0 || queue_expired > 0 {
        tracing::info!(fenced, pickup_expired, queue_expired, "work.expired");
    }
    Ok(())
}

/// The caller holds this one schedule row through occurrence creation and advancement.
/// Any error rolls back this schedule alone, including its admission counters.
pub(super) async fn materialize_schedule(
    app: &App,
    mut tx: Transaction<'_, Postgres>,
    r: sqlx::postgres::PgRow,
) -> Result<()> {
    let timing: Timing = serde_json::from_value(r.get("timing"))?;
    let def: JobDef = serde_json::from_value(r.get("definition"))?;
    let tenant = r.get("tenant");
    let id = r.get("id");
    let due: UtcInstant = r.get("next_at");
    let options: compute_protocol::schedule::ScheduleOptions =
        serde_json::from_value(r.get("options"))?;
    options.validate()?;
    let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT FROM catalog c,accounts a WHERE a.id=$1 AND NOT a.disabled AND c.name=$2 AND c.version=$3 AND NOT c.revoked FOR SHARE OF a,c)").bind(tenant).bind(&def.template).bind(def.template_version as i32).fetch_one(&mut *tx).await?;
    let pool_allowed = consumer_pool_access(&mut tx, tenant, &def).await?;
    let mut active:i64=sqlx::query_scalar("SELECT count(DISTINCT j.id) FROM occurrences o JOIN jobs j ON j.occurrence=o.id JOIN tasks t ON t.job=j.id WHERE o.schedule_id=$1 AND t.state IN ('leased','queued','termination_unconfirmed','awaiting_delivery')").bind(id).fetch_one(&mut *tx).await?;
    let now: UtcInstant = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *tx)
        .await?;
    let start_delay = Duration::seconds(i64::from(def.max_start_delay_s));
    let eligibility_window = if options.catch_up_count > 0 {
        start_delay.min(Duration::seconds(i64::from(options.catch_up_age_s)))
    } else {
        start_delay
    };
    let mut due_times = vec![due];
    let cutoff = now - eligibility_window;
    if options.catch_up_count > 0 && matches!(&timing, Timing::Cron { .. }) {
        let after = due.max(cutoff);
        let remaining =
            usize::from(options.catch_up_count).saturating_sub(usize::from(due > cutoff));
        due_times.extend(
            upcoming(&timing, after, remaining)?
                .into_iter()
                .take_while(|t| *t <= now),
        );
    }
    let dispatch = require_dispatch(app, &def);
    let mut created = Vec::new();
    let due_count = due_times.len();
    for scheduled in due_times {
        let deadline = scheduled + eligibility_window;
        let status = if !valid || !pool_allowed {
            "authorization_denied"
        } else if let Err(denial) = dispatch {
            match denial {
                SubmissionDenial::DispatchProfileUnavailable => "profile_unavailable",
                _ => "authorization_denied",
            }
        } else if deadline <= now {
            "expired"
        } else if active >= i64::from(options.max_active_runs) {
            "overlap"
        } else {
            "eligible"
        };
        // Admission may wait on the account or on a write. Keep the
        // occurrence, job, tasks and audit event together in a savepoint.
        let mut write = tx.begin().await?;
        let job = materialize(
            &mut write,
            tenant,
            &def,
            Some((id, &timing)),
            scheduled,
            r.get("revision"),
            status,
        )
        .await?;
        let elapsed = status == "eligible"
            && sqlx::query_scalar::<_, bool>("SELECT $1 <= clock_timestamp()")
                .bind(deadline)
                .fetch_one(&mut *write)
                .await?;
        if elapsed {
            write.rollback().await?;
            materialize(
                &mut tx,
                tenant,
                &def,
                Some((id, &timing)),
                scheduled,
                r.get("revision"),
                "expired",
            )
            .await?;
        } else {
            write.commit().await?;
            active += i64::from(job.is_some());
            if let Some(job) = job {
                created.push(job);
            }
        }
    }
    // Leave instants crossed while writing the batch for the next tick.
    let next = upcoming(&timing, now.max(due), 1)?.first().copied();
    sqlx::query("UPDATE schedules SET next_at=$1 WHERE id=$2")
        .bind(next)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    for job in &created {
        tracing::info!(schedule = %id, %job, "job.created");
    }
    if created.len() != due_count {
        tracing::info!(schedule = %id, due_count, created = created.len(), "schedule.skipped");
    }
    Ok(())
}

async fn record_dispatch_finding(
    tx: &mut Transaction<'_, Postgres>,
    job: Uuid,
    node: Uuid,
    revision: u64,
    (code, reason): (&str, &str),
    detail: Option<&str>,
    funding: Option<&Value>,
) -> Result<()> {
    let changed = sqlx::query(
        "UPDATE jobs SET pending_reason=$2,pending_reason_code=$3,pending_reason_detail=$4,pending_funding=$5,
         pending_reason_since=CASE WHEN (pending_reason,pending_reason_code,pending_funding) IS DISTINCT FROM ($2,$3,$5)
             THEN clock_timestamp() ELSE pending_reason_since END
         WHERE id=$1 AND (pending_reason,pending_reason_code,pending_reason_detail,pending_funding)
             IS DISTINCT FROM ($2,$3,$4,$5)",
    )
    .bind(job)
    .bind(reason)
    .bind(code)
    .bind(detail)
    .bind(funding)
    .execute(&mut **tx)
    .await?;
    if changed.rows_affected() > 0 {
        event(
            tx,
            "policy.denied",
            job,
            json!({"node":node,"code":code,"reason":detail.unwrap_or(reason),"revision":revision,"funding":funding}),
        )
        .await?;
    }
    Ok(())
}

pub async fn claim(
    app: &App,
    access: &crate::api::NodeAccess,
    poll: Poll,
    admission_block: Option<AdmissionBlock>,
) -> Result<Option<Dispatch>> {
    claim_impl(app, access, poll, admission_block, true).await
}

pub(crate) async fn close_admission(
    app: &App,
    access: &crate::api::NodeAccess,
    block: AdmissionBlock,
) -> Result<bool> {
    let mut tx = app.pg.begin().await?;
    // A closed gate can only withdraw an offer. Keep the previous inventory,
    // policy and measurement time for diagnostics and capacity review.
    let owner: Uuid = sqlx::query_scalar(
        "UPDATE nodes SET last_seen=now(), offer_accounts='{}', offer_pools='{}',
           offer_assets='{}', admission_block=$2, admission_block_at=now()
         WHERE id=$1 AND NOT revoked AND execution_key IS NOT NULL RETURNING owner_id",
    )
    .bind(access.id)
    .bind(block.as_str())
    .fetch_one(&mut *tx)
    .await?;
    commit_idle_poll(tx, access, owner).await
}

#[cfg(test)]
pub(crate) async fn legacy_fixture_claim(
    app: &crate::App,
    access: &crate::api::NodeAccess,
    poll: Poll,
) -> Result<Option<Dispatch>> {
    claim_impl(app, access, poll, None, false).await
}

async fn claim_impl(
    app: &crate::App,
    access: &crate::api::NodeAccess,
    poll: Poll,
    admission_block: Option<AdmissionBlock>,
    enforce_capacity: bool,
) -> Result<Option<Dispatch>> {
    let node = access.id;
    ensure!(
        poll.protocol == compute_protocol::PROTOCOL,
        "protocol unsupported"
    );
    ensure!(
        matches!(poll.capacity.arch.as_str(), "x86_64" | "aarch64")
            && crate::dispatch_profiles::valid_inventory(app, node, &poll.capacity)
            && (poll.capacity.limits.gpus == 0
                || (enforce_capacity
                    && (poll.policy.assets.contains("owner")
                        || (crate::dispatch_profiles::gpu_results_enabled(app)
                            && poll.policy.accepts_result_gpu()))
                    && (1..=32).contains(&poll.policy.limits.gpus)
                    && usize::from(poll.capacity.limits.gpus)
                        == usize::from(poll.policy.limits.gpus)
                            .min(poll.capacity.gpu_uuids.len())
                    && poll
                        .capacity
                        .gpu_uuids
                        .iter()
                        .all(|id| poll.policy.gpu_uuids.contains(id))))
            && poll.capacity.limits.cpu_millis <= 256_000
            && poll.capacity.limits.ram_mib <= 4_194_304
            && poll.capacity.limits.scratch_mib <= 4_194_304,
        "unsupported provider inventory"
    );
    // Closed providers still report health and inventory. Withdraw their shared
    // offers without locking jobs or changing another provider's queue order.
    let accepting = admission_block.is_none() && offer_open(&poll.policy, UtcInstant::now());
    let assets: &[&str] = if enforce_capacity && crate::dispatch_profiles::legacy_fixture(app) {
        if app.contribution_credits {
            &["owner", "contribution"]
        } else {
            &["owner"]
        }
    } else if !enforce_capacity {
        &["contribution", "purchased-usd"]
    } else if crate::dispatch_profiles::offers_credit_work(app, &poll) {
        crate::dispatch_profiles::live_cpu_assets(app)
    } else {
        &[]
    };
    let offer_assets: Vec<&str> = assets
        .iter()
        .copied()
        .filter(|asset| accepting && poll.policy.assets.contains(*asset))
        .collect();
    let mut offer_accounts: Vec<Uuid> = Vec::new();
    let mut offer_pools: Vec<&str> = Vec::new();
    if !offer_assets.is_empty() {
        offer_accounts.extend(poll.policy.organizations.iter().copied());
        offer_pools.extend(poll.policy.pools.iter().map(String::as_str));
    }
    let mut tx = app.pg.begin().await?;
    let owner: Uuid = sqlx::query_scalar(
        "UPDATE nodes SET last_seen=now(),inventory=$1,capacity_reported_at=now(),
         offer_accounts=$3,offer_pools=$4,offer_assets=$5,reported_policy=$6,admission_block=$7,
         admission_block_at=CASE WHEN $7 IS NOT NULL THEN now() END
         WHERE id=$2 AND NOT revoked AND NOT draining AND execution_key IS NOT NULL RETURNING owner_id",
    )
    .bind(serde_json::to_value(&poll.capacity)?)
    .bind(node)
    .bind(offer_accounts)
    .bind(offer_pools)
    .bind(offer_assets)
    .bind(sqlx::types::Json(&poll.policy))
    .bind(admission_block.map(AdmissionBlock::as_str))
    .fetch_one(&mut *tx)
    .await?;
    ensure!(owner == poll.policy.owner, "owner mismatch");
    if !accepting {
        commit_idle_poll(tx, access, owner).await?;
        return Ok(None);
    }
    let limits = if enforce_capacity {
        let Some(limits) =
            crate::provider_capacity::effective(&mut tx, node, &poll.capacity).await?
        else {
            sqlx::query("UPDATE nodes SET offer_accounts='{}', offer_pools='{}', offer_assets='{}' WHERE id=$1")
                .bind(node).execute(&mut *tx).await?;
            access.commit(tx).await?;
            return Ok(None);
        };
        limits
    } else {
        poll.capacity.limits.clone()
    };
    // The node row update above serializes claims against this reservation.
    let (in_flight, cpu, ram, scratch, reserved_gpus) = node_reserved(&mut tx, node).await?;
    if in_flight >= i64::from(poll.policy.concurrency.min(MAX_PROVIDER_WORKERS)) {
        commit_idle_poll(tx, access, owner).await?;
        return Ok(None);
    }
    // Commit a first award without holding the issuance wallet through a job scan.
    // The next poll can claim work. Certificate expiry still rolls back the award.
    if enforce_capacity && crate::registration::award(&mut tx, app, node, &poll).await? {
        commit_idle_poll(tx, access, owner).await?;
        return Ok(None);
    }
    // A fresh poll may omit devices already running jobs. Check the host
    // ceiling against all live reservations, then exclude reserved UUIDs
    // from the idle subset even when a concurrent poll is stale.
    let free_gpus: Vec<_> = poll
        .capacity
        .gpu_uuids
        .iter()
        .filter(|id| {
            reserved_gpus.len() < usize::from(poll.policy.limits.gpus)
                && !reserved_gpus.contains(*id)
        })
        .cloned()
        .collect();
    let sizes = crate::gpu_memory::approved_sizes(&mut tx, node, &free_gpus).await?;
    let remaining = Resources {
        cpu_millis: limits
            .cpu_millis
            .saturating_sub(u32::try_from(cpu).unwrap_or(u32::MAX)),
        ram_mib: limits
            .ram_mib
            .saturating_sub(u32::try_from(ram).unwrap_or(u32::MAX)),
        scratch_mib: limits
            .scratch_mib
            .saturating_sub(u32::try_from(scratch).unwrap_or(u32::MAX)),
        gpus: u8::from(!free_gpus.is_empty()),
    };
    let allowed_tenants: Vec<_> = poll.policy.organizations.iter().copied().collect();
    let mut considered: Vec<Uuid> = Vec::new();
    while considered.len() < 64 {
        // Lock one job at a time, skipping any owned by concurrent claims before
        // counting a candidate against the per-poll scan limit.
        let Some(r) = sqlx::query(
            "WITH candidate AS (
                SELECT j.id FROM jobs j JOIN accounts a ON a.id=j.tenant
                LEFT JOIN dispatch_fairness f ON f.tenant=j.tenant
                WHERE j.tenant=ANY($1) AND NOT a.disabled AND NOT j.cancelled
                AND NOT (j.id=ANY($3))
                AND EXISTS(SELECT FROM tasks t WHERE t.job=j.id AND t.state='queued'
                    AND COALESCE(t.retry_until,j.deadline)>now() AND t.avoid_node IS DISTINCT FROM $2)
                ORDER BY j.last_considered NULLS FIRST,f.last_dispatch NULLS FIRST,j.created,j.id
                LIMIT 1 FOR UPDATE OF j SKIP LOCKED
             )
             UPDATE jobs j SET last_considered=clock_timestamp() FROM candidate c WHERE j.id=c.id
              RETURNING j.id,j.tenant,j.occurrence,j.deadline, j.definition->>'gpu_vram_mib' AS gpu_vram_mib",
        )
        .bind(&allowed_tenants)
        .bind(node)
        .bind(&considered)
        .fetch_optional(&mut *tx)
        .await?
        else {
            break;
        };
        let job: Uuid = r.get("id");
        considered.push(job);
        // Each job is admitted as a whole. Lock and load only the shard this poll
        // can sign, then revalidate it alongside the shared job constraints.
        let requirement = r
            .get::<Option<String>, _>("gpu_vram_mib")
            .map(|value| value.parse::<u32>())
            .transpose()?
            .unwrap_or(compute_protocol::gpu_memory::DEFAULT_VRAM_REQUIREMENT_MIB);
        let minimum = compute_protocol::gpu_memory::start_vram_mib(requirement);
        let (eligible_gpus, eligible_sizes): (Vec<_>, Vec<_>) = free_gpus
            .iter()
            .zip(&sizes)
            .filter(|(device, _)| {
                poll.capacity
                    .gpu_free_mib
                    .get(*device)
                    .is_some_and(|mib| *mib >= minimum)
            })
            .map(|(device, size)| (device.clone(), *size))
            .unzip();
        let Some(t) = sqlx::query(include_str!("claim_task.sql"))
            .bind(job)
            .bind(node)
            .bind(&eligible_gpus)
            .bind(&eligible_sizes)
            .fetch_optional(&mut *tx)
            .await?
        else {
            continue;
        };
        let task_count: i32 = t.get("task_count");
        let Ok(shard_index) = usize::try_from(t.get::<i32, _>("shard")) else {
            continue;
        };
        let Ok(mut def) = serde_json::from_value::<JobDef>(t.get("definition")) else {
            continue;
        };
        if def
            .validate_for_dispatch(task_count as usize, shard_index)
            .is_err()
        {
            continue;
        }
        let Some(shard) = def.tasks.pop() else {
            continue;
        };
        let gpu = def.resources.gpus == 1;
        if !crate::dispatch_profiles::legacy_fixture(app) && require_dispatch(app, &def).is_err() {
            continue;
        }
        if (gpu && (!enforce_capacity || !crate::dispatch_profiles::qualified(app, &def)))
            || (!gpu && !def.quote.class(false).allows_cpu(&poll.capacity.arch))
            || !poll.capacity.profiles.contains(&def.isolation)
            || !def.resources.fits(&remaining)
        {
            continue;
        }
        let tenant: Uuid = r.get("tenant");
        if def.quote.is_gpu_result() && !poll.policy.accepts_result_gpu() {
            continue;
        }
        if enforce_capacity
            && !crate::dispatch_profiles::node_funding_available(
                app,
                &def.quote.asset,
                tenant == owner,
            )
        {
            continue;
        }

        if gpu && t.get::<Option<String>, _>("device").is_none() {
            if tenant == owner && eligible_gpus.is_empty() {
                record_dispatch_finding(
                    &mut tx,
                    job,
                    node,
                    poll.policy.revision,
                    (
                        "gpu_vram_unavailable",
                        "Waiting for a GPU with enough free VRAM.",
                    ),
                    None,
                    None,
                )
                .await?;
            }
            continue;
        }
        // Both parties must remain enabled through commit. Health checks take
        // compatible shared locks. Wallet and job rows serialize reservations.
        let participants = [tenant, owner];
        let enabled: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM accounts WHERE id=ANY($1) AND NOT disabled ORDER BY id FOR SHARE SKIP LOCKED",
        ).bind(&participants[..]).fetch_all(&mut *tx).await?;
        if enabled.len() != if tenant == owner { 1 } else { 2 } {
            continue;
        }
        if !consumer_pool_access(&mut tx, tenant, &def).await? {
            record_dispatch_finding(
                &mut tx,
                job,
                node,
                poll.policy.revision,
                crate::billing::ReservationDenial::PoolAccessRequired.finding(),
                None,
                None,
            )
            .await?;
            continue;
        }
        let (review, template) = match approved_template(&mut tx, app, &def).await {
            Ok(x) => x,
            Err(error) => {
                let finding = match error.downcast_ref::<sqlx::Error>() {
                    Some(sqlx::Error::RowNotFound) => (
                        "workload_unavailable",
                        "This workload version is no longer available for dispatch. Choose an approved version for a new job.",
                    ),
                    Some(_) => return Err(error),
                    None => (
                        "dispatch_admission_denied",
                        "This job could not be authorized under the current workload or payment requirements.",
                    ),
                };
                record_dispatch_finding(
                    &mut tx,
                    job,
                    node,
                    poll.policy.revision,
                    finding,
                    Some(&error.to_string()),
                    None,
                )
                .await?;
                continue;
            }
        };
        let active:i64=sqlx::query_scalar("SELECT count(*) FROM tasks WHERE job=$1 AND state IN ('leased','termination_unconfirmed')").bind(job).fetch_one(&mut *tx).await?;
        if active >= i64::from(def.concurrency) {
            continue;
        }
        let id = Uuid::new_v4();
        let now = UtcInstant::now();
        let task = t.get("id");
        let fence = t.get::<i64, _>("fence") + 1;
        let recipient: Option<String> =
            sqlx::query_scalar("SELECT recipient FROM artifacts WHERE tenant=$1 AND sha=$2 AND (input_data IS NOT NULL OR $3)")
                .bind(tenant)
                .bind(&shard.input_sha256)
                .bind(cfg!(test))
                .fetch_optional(&mut *tx)
                .await?
                .flatten();
        let Some(result_recipient) = recipient else {
            continue;
        };
        let retry_until = t.get::<Option<UtcInstant>, _>("retry_until");
        let m = Manifest {
            credit_share: def.quote.credit_share(shard_index, task_count as usize),
            result_recipient,
            protocol: compute_protocol::PROTOCOL,
            tenant,
            node,
            job,
            occurrence: r.get("occurrence"),
            task,
            attempt: id,
            fence,
            template,
            shard,
            pool: def.pool,
            isolation: def.isolation,
            resources: def.resources,
            gpu_vram_mib: gpu.then_some(requirement),
            quote: def.quote,
            timeout_s: def.timeout_s,
            max_output_bytes: def.max_output_bytes,
            output: format!("attempts/{tenant}/{id}/result"),
            gpu_uuids: t
                .get::<Option<String>, _>("device")
                .filter(|_| gpu)
                .into_iter()
                .collect(),
            recovery_s: app.recovery_s,
            issued: now,
            launch_by: (now + Duration::seconds(LAUNCH_GRACE_SECONDS))
                .min(retry_until.unwrap_or_else(|| r.get("deadline"))),
            expires: now + Duration::seconds(i64::from(def.timeout_s) + LAUNCH_GRACE_SECONDS),
        };
        let reservation = match poll.policy.evaluate(&m, now) {
            Err(reason) => Err((
                (
                    "provider_policy_denied",
                    "The provider offer checked did not allow this job under its local settings.",
                ),
                Some(reason.to_string()),
                None,
            )),
            Ok(()) => crate::billing::authorize_reservation(&mut tx, &m, owner)
                .await?
                .map_err(|denial| {
                    (
                        denial.finding(),
                        None,
                        denial.funding_snapshot(&m.quote.asset),
                    )
                }),
        };
        let reservation = match reservation {
            Ok(approved) => approved,
            Err((finding, detail, funding)) => {
                record_dispatch_finding(
                    &mut tx,
                    job,
                    node,
                    poll.policy.revision,
                    finding,
                    detail.as_deref(),
                    funding.as_ref(),
                )
                .await?;
                continue;
            }
        };
        sqlx::query("UPDATE jobs SET pending_reason=NULL,pending_reason_code=NULL,pending_reason_since=NULL,pending_reason_detail=NULL,pending_funding=NULL WHERE id=$1")
            .bind(job)
            .execute(&mut *tx)
            .await?;
        let manifest = sign(&app.signer, "dispatch", &m)?;
        sqlx::query("INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until) VALUES($1,$2,$3,$4,$5,'leased',$6,LEAST($6,clock_timestamp()+make_interval(secs=>$7)))").bind(id).bind(node).bind(task).bind(fence).bind(serde_json::to_value(&m)?).bind(m.expires).bind(f64::from(app.recovery_s)).execute(&mut *tx).await?;
        sqlx::query("UPDATE tasks SET state='leased',fence=$1 WHERE id=$2")
            .bind(fence)
            .bind(task)
            .execute(&mut *tx)
            .await?;
        record_evidence(
            &mut tx,
            id,
            "dispatch",
            serde_json::json!({"authorization":manifest,"publisher_review":review}),
        )
        .await?;
        reservation.persist(&mut tx).await?;
        sqlx::query(
            "INSERT INTO dispatch_fairness(tenant,last_dispatch) VALUES($1,clock_timestamp())
             ON CONFLICT(tenant) DO UPDATE SET last_dispatch=clock_timestamp()",
        )
        .bind(m.tenant)
        .execute(&mut *tx)
        .await?;
        event(
            &mut tx,
            "attempt.leased",
            id,
            json!({"policy_revision":poll.policy.revision}),
        )
        .await?;
        access.commit_before(tx, m.launch_by).await?;
        let outcome = if retry_until.is_some() {
            "retry"
        } else {
            "initial"
        };
        crate::observability::attempt("attempt.leased", &m, outcome);
        return Ok(Some(Dispatch { manifest, review }));
    }
    commit_idle_poll(tx, access, owner).await?;
    Ok(None)
}
// Empty polls can update inventory. Skip that write if account suspension or a
// competing claim holds the owner lock. Neither needs to wait for an idle poll.
async fn commit_idle_poll(
    mut tx: Transaction<'_, Postgres>,
    access: &crate::api::NodeAccess,
    owner: Uuid,
) -> Result<bool> {
    let enabled = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM accounts WHERE id=$1 AND NOT disabled FOR SHARE SKIP LOCKED",
    )
    .bind(owner)
    .fetch_optional(&mut *tx)
    .await?;
    if enabled.is_some() {
        access.commit(tx).await?;
    } else {
        tx.rollback().await?;
    }
    Ok(enabled.is_some())
}

pub(crate) async fn node_reserved(
    db: &mut sqlx::PgConnection,
    node: Uuid,
) -> sqlx::Result<(i64, i64, i64, i64, Vec<String>)> {
    sqlx::query_as(
        "SELECT count(*),
            COALESCE(sum((manifest#>>'{resources,cpu_millis}')::bigint), 0)::bigint,
            COALESCE(sum((manifest#>>'{resources,ram_mib}')::bigint), 0)::bigint,
            COALESCE(sum((manifest#>>'{resources,scratch_mib}')::bigint), 0)::bigint,
            COALESCE(array_agg(manifest#>>'{gpu_uuids,0}')
                FILTER (WHERE (manifest#>>'{resources,gpus}')::int > 0), '{}'::text[])
         FROM attempts WHERE node=$1 AND state IN
            ('leased','started','cancel_requested','termination_unconfirmed')",
    )
    .bind(node)
    .fetch_one(db)
    .await
}

pub(crate) async fn lock_authorized_attempt(
    app: &App,
    tx: &mut Transaction<'_, Postgres>,
    node: Uuid,
    id: Uuid,
) -> Result<Manifest> {
    Ok(lock_execution(Some(app), tx, node, id, false).await?.0)
}

// Account suspension locks its account before marking attempts. Use the same
// order for staging, launch and renewal, including when both roles are one user.
pub(crate) async fn lock_execution(
    app: Option<&App>,
    tx: &mut Transaction<'_, Postgres>,
    node: Uuid,
    id: Uuid,
    renewal: bool,
) -> Result<(Manifest, UtcInstant)> {
    let disabled: Vec<bool> = sqlx::query_scalar(
        "SELECT u.disabled FROM accounts u JOIN (
             SELECT n.owner_id,j.tenant FROM attempts a JOIN nodes n ON n.id=a.node
             JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job
             WHERE a.id=$1 AND a.node=$2
         ) parties ON u.id IN (parties.owner_id,parties.tenant)
         ORDER BY u.id FOR SHARE OF u",
    )
    .bind(id)
    .bind(node)
    .fetch_all(&mut **tx)
    .await?;
    ensure!(
        !disabled.is_empty() && disabled.iter().all(|flag| !flag),
        "attempt unavailable"
    );
    let (raw, live_until, leased, owner): (Value, UtcInstant, bool, Uuid) = sqlx::query_as(
        "SELECT a.manifest, LEAST(a.expires,a.recover_until), a.state='leased', n.owner_id FROM attempts a JOIN nodes n ON n.id=a.node JOIN tasks t ON t.id=a.task
         JOIN jobs j ON t.job=j.id JOIN catalog c ON c.name=j.definition->>'template'
         AND c.version=(j.definition->>'template_version')::int
         WHERE a.id=$1 AND n.id=$2 AND NOT n.revoked AND ($3 OR NOT n.draining)
         AND NOT c.revoked AND NOT j.cancelled AND a.state IN ('leased','started')
         AND (NOT $3 OR a.state='started') AND LEAST(a.expires,a.recover_until)>clock_timestamp()
         AND t.fence=a.fence FOR UPDATE OF a FOR SHARE OF n,c,j,t",
    )
    .bind(id)
    .bind(node)
    .bind(renewal)
    .fetch_one(&mut **tx)
    .await?;
    let manifest: Manifest = serde_json::from_value(raw)?;
    let credit_required = app.is_some_and(|app| !crate::dispatch_profiles::legacy_fixture(app));
    if credit_required {
        ensure!(
            manifest.quote.uses_credit_floor()
                && app.is_some_and(|app| crate::dispatch_profiles::node_funding_available(
                    app,
                    &manifest.quote.asset,
                    manifest.tenant == owner,
                )),
            "execution requires a qualified contribution-credit tariff"
        );
    }
    if manifest.resources.gpus > 0 {
        ensure!(
            app.is_some_and(|app| {
                crate::dispatch_profiles::permits_manifest(app, &manifest)
                    && crate::dispatch_profiles::node_funding_available(
                        app,
                        &manifest.quote.asset,
                        manifest.tenant == owner,
                    )
            }),
            "NVIDIA execution profile is not qualified"
        );
        if leased {
            crate::gpu_memory::check_retry_launch(tx, &manifest).await?;
        }
    }
    if credit_required || manifest.quote.is_gpu_result() {
        // The locked attempt must still have its exact, positive credit hold.
        let funded: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM holds WHERE attempt=$1 AND job=$2
             AND consumer=$3 AND provider=$4 AND asset='contribution'
             AND state='held' AND maximum=$5 AND maximum>0 AND maximum<=$6)",
        )
        .bind(id)
        .bind(manifest.job)
        .bind(manifest.tenant)
        .bind(owner)
        .bind(crate::billing::upper_bound(&manifest)?)
        .bind(manifest.quote.budget)
        .fetch_one(&mut **tx)
        .await?;
        ensure!(funded, "contribution credit reservation unavailable");
    }
    if leased && manifest.quote.asset == "purchased-usd" {
        ensure!(
            crate::billing::cash_eligible(tx, owner).await?,
            "cash authorization unavailable"
        );
    }
    Ok((manifest, live_until))
}

pub async fn authorized_attempt(
    app: &crate::App,
    access: &crate::api::NodeAccess,
    id: Uuid,
    start: bool,
) -> Result<Manifest> {
    authorized_attempt_impl(&app.pg, access, id, start, Some(app)).await
}

#[cfg(test)]
pub(crate) async fn legacy_fixture_authorized_attempt(
    pg: &PgPool,
    access: &crate::api::NodeAccess,
    id: Uuid,
    start: bool,
) -> Result<Manifest> {
    authorized_attempt_impl(pg, access, id, start, None).await
}

async fn authorized_attempt_impl(
    pg: &PgPool,
    access: &crate::api::NodeAccess,
    id: Uuid,
    start: bool,
    app: Option<&crate::App>,
) -> Result<Manifest> {
    let node = access.id;
    let mut tx = pg.begin().await?;
    let (m, live_until) = lock_execution(app, &mut tx, node, id, false).await?;
    let deadline = if start {
        live_until.min(m.launch_by)
    } else {
        live_until
    };
    if start {
        if let Some(app) = app {
            crate::provider_capacity::check_start(&mut tx, app, &m).await?;
        }

        ensure!(UtcInstant::now() < m.launch_by, "launch expired");
        let n = sqlx::query("UPDATE attempts SET state='started',started_at=clock_timestamp() WHERE id=$1 AND state='leased'")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        ensure!(n.rows_affected() == 1, "launch already consumed");
        event(
            &mut tx,
            "attempt.started",
            id,
            json!({"node":node,"fence":m.fence}),
        )
        .await?;
    }
    access.commit_before(tx, deadline).await?;
    if start {
        crate::observability::attempt("attempt.started", &m, "authorized");
    }
    Ok(m)
}
