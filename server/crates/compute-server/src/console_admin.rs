use crate::{
    App, account_capacity,
    api::{self, Denial, Expiry, R},
    billing, console, db,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use compute_protocol::clock::UtcInstant;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) async fn admin_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    headers: &HeaderMap,
    mutation: bool,
) -> R<(Uuid, UtcInstant)> {
    console::browser_request(headers, mutation)?;
    let unauthorized = || Denial(StatusCode::UNAUTHORIZED, "admin sign-in required");
    let key = console::session_key(headers)?.ok_or_else(unauthorized)?;
    let (account, scope, expires) = console::active_session(tx, &key)
        .await?
        .ok_or_else(unauthorized)?;
    if scope != "admin" {
        return Err(Denial(StatusCode::FORBIDDEN, "administrator scope required").into());
    }
    Ok((account, expires))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AccountAccess {
    disabled: bool,
}

pub(super) async fn require_regular_account(db: &mut sqlx::PgConnection, account: Uuid) -> R<()> {
    let admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM console_passwords WHERE account=$1 AND scope='admin')",
    )
    .bind(account)
    .fetch_one(db)
    .await?;
    if admin {
        return Err(Denial(
            StatusCode::FORBIDDEN,
            "administrator access is managed on the server",
        )
        .into());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreditGrant {
    operation: Uuid,
    credits: i64,
    reason: String,
}

pub(super) async fn grant_credits(
    State(app): State<App>,
    headers: HeaderMap,
    Path(account): Path<Uuid>,
    Json(grant): Json<CreditGrant>,
) -> R<Json<Value>> {
    use compute_protocol::domain::CREDIT;

    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    let reason = grant.reason.trim();
    let amount = grant
        .credits
        .checked_mul(CREDIT)
        .filter(|amount| (CREDIT..=billing::MAX_CREDIT_GRANT).contains(amount));
    let Some(amount) = amount.filter(|_| {
        !grant.operation.is_nil()
            && (1..=200).contains(&reason.chars().count())
            && !reason.chars().any(char::is_control)
    }) else {
        return Err(Denial(
            StatusCode::UNPROCESSABLE_ENTITY,
            "enter 1 to 1000 whole credits and a reason of up to 200 characters",
        )
        .into());
    };
    if account == billing::ISSUER || account == operator {
        return Err(Denial(StatusCode::FORBIDDEN, "a regular customer is required").into());
    }
    let enabled =
        sqlx::query_scalar::<_, bool>("SELECT NOT disabled FROM accounts WHERE id=$1 FOR UPDATE")
            .bind(account)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Denial(StatusCode::NOT_FOUND, "customer not found"))?;
    require_regular_account(&mut tx, account).await?;
    let inserted = if enabled {
        sqlx::query(
            "INSERT INTO admin_credit_grants(id,account,operator,amount,reason)
             VALUES($1,$2,$3,$4,$5) ON CONFLICT(id) DO NOTHING",
        )
        .bind(grant.operation)
        .bind(account)
        .bind(operator)
        .bind(amount)
        .bind(reason)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1
    } else {
        false
    };
    if inserted {
        if !billing::transfer(
            &mut tx,
            &format!("admin-credit/{}", grant.operation),
            "contribution",
            billing::ISSUER,
            account,
            amount,
        )
        .await?
        {
            return Err(anyhow::anyhow!("credit grant journal already exists").into());
        }
        db::event(
            &mut tx,
            "console.credits_granted",
            account,
            json!({"operator":operator,"grant":grant.operation,"microcredits":amount,"reason":reason}),
        )
        .await?;
    } else {
        let existing: Option<(Uuid, Uuid, i64, String)> = sqlx::query_as(
            "SELECT account,operator,amount,reason FROM admin_credit_grants WHERE id=$1",
        )
        .bind(grant.operation)
        .fetch_optional(&mut *tx)
        .await?;
        match existing {
            Some((target, actor, saved, note))
                if (target, actor, saved, note.as_str()) == (account, operator, amount, reason) => {
            }
            Some(_) => {
                return Err(Denial(StatusCode::CONFLICT, "grant reference already used").into());
            }
            None => {
                return Err(Denial(
                    StatusCode::CONFLICT,
                    "reactivate the customer before granting credits",
                )
                .into());
            }
        }
    }
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"grant":grant.operation,"credits":grant.credits,"replayed":!inserted}),
    ))
}

pub(super) async fn provider_enrollment(
    State(app): State<App>,
    headers: HeaderMap,
    Path(account): Path<Uuid>,
) -> R<Json<Value>> {
    use rand::RngCore;

    let mut tx = app.pg.begin().await?;
    let (operator, session_expires) = admin_session(&mut tx, &headers, true).await?;
    if account == billing::ISSUER || account == operator {
        return Err(Denial(StatusCode::FORBIDDEN, "customer account required").into());
    }
    let active: bool =
        sqlx::query_scalar("SELECT NOT disabled FROM accounts WHERE id=$1 FOR UPDATE")
            .bind(account)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Denial(
                StatusCode::NOT_FOUND,
                "customer account unavailable",
            ))?;
    require_regular_account(&mut tx, account).await?;
    api::ensure_api(
        active,
        "reactivate the customer before issuing enrollment access",
    )?;
    let pending = db::check_enrollment_quota(&mut tx, account).await?;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let secret = hex::encode(bytes);
    let expires: UtcInstant = sqlx::query_scalar(
        "INSERT INTO tokens(digest,account,scope,expires)
         VALUES($1,$2,'enroll',clock_timestamp()+interval '10 minutes') RETURNING expires",
    )
    .bind(compute_protocol::domain::digest(secret.as_bytes()))
    .bind(account)
    .fetch_one(&mut *tx)
    .await?;
    db::event(
        &mut tx,
        "console.provider_enrollment_issued",
        account,
        json!({"operator":operator,"expires":expires}),
    )
    .await?;
    api::check_deadline(&mut tx, session_expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"token":secret,"expires":expires,"pending":pending + 1}),
    ))
}

pub(super) async fn account_access(
    State(app): State<App>,
    headers: HeaderMap,
    Path(target): Path<Uuid>,
    Json(access): Json<AccountAccess>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    if target == billing::ISSUER {
        return Err(Denial(
            StatusCode::FORBIDDEN,
            "system account is managed on the server",
        )
        .into());
    }
    // Browser operators manage regular accounts. The host operator controls
    // administrator access, including recovery of the last administrator.
    if operator == target {
        return Err(Denial(
            StatusCode::FORBIDDEN,
            "administrator access is managed on the server",
        )
        .into());
    }
    require_regular_account(&mut tx, target).await?;
    let previous: bool = sqlx::query_scalar("SELECT disabled FROM accounts WHERE id=$1 FOR UPDATE")
        .bind(target)
        .fetch_one(&mut *tx)
        .await?;
    // Role changes lock the account. Recheck after acquiring that lock.
    require_regular_account(&mut tx, target).await?;
    if previous != access.disabled {
        sqlx::query("UPDATE accounts SET disabled=$2 WHERE id=$1")
            .bind(target)
            .bind(access.disabled)
            .execute(&mut *tx)
            .await?;
        // The console_account_disabled trigger also closes sessions for CLI suspensions.
        db::event(
            &mut tx,
            "console.account_access_changed",
            target,
            json!({"operator":operator,"disabled":access.disabled}),
        )
        .await?;
    }
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({"account":target,"disabled":access.disabled})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CapacityPage {
    after: Option<Uuid>,
    id: Option<Uuid>,
    account: Option<Uuid>,
    state: Option<FleetStateFilter>,
    q: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FleetStateFilter {
    Offering,
    Offline,
    Restricted,
    Reserved,
    Revoked,
}

impl FleetStateFilter {
    fn as_str(self) -> &'static str {
        match self {
            Self::Offering => "offering",
            Self::Offline => "offline",
            Self::Restricted => "restricted",
            Self::Reserved => "reserved",
            Self::Revoked => "revoked",
        }
    }
}

#[derive(Serialize)]
struct FleetSnapshot {
    summary: Value,
    records: Vec<Value>,
    next: Option<Value>,
    sampled_at: UtcInstant,
    online_window_seconds: i32,
}

use account_capacity::ONLINE_WINDOW_SECONDS;

pub(super) async fn customer_activity(
    State(app): State<App>,
    headers: HeaderMap,
    Path(subject): Path<Uuid>,
    Query(page): Query<api::AfterCursor>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, false).await?;
    if subject == billing::ISSUER {
        return Err(Denial(StatusCode::NOT_FOUND, "customer account unavailable").into());
    }
    let username: String = sqlx::query_scalar("SELECT name FROM accounts WHERE id=$1")
        .bind(subject)
        .fetch_one(&mut *tx)
        .await?;
    let capacity = account_capacity::page(&mut tx, &app, subject, None, false).await?;
    let fleet = fleet_snapshot(
        &mut tx,
        &CapacityPage {
            after: None,
            id: None,
            account: Some(subject),
            state: None,
            q: None,
        },
        false,
        None,
    )
    .await?;
    let usage = api::account_usage(
        &mut tx,
        subject,
        page.after,
        api::AccountUsageScope::MeasuredOrReserved,
    )
    .await?;
    let attention: Vec<Value> = sqlx::query_scalar(include_str!("console_customer_attention.sql"))
        .bind(subject)
        .fetch_all(&mut *tx)
        .await?;
    let access: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object(
          'disabled',a.disabled,
          'pools',(SELECT COALESCE(jsonb_agg(pool ORDER BY pool),'[]') FROM pool_members WHERE account=a.id),
          'sessions',(SELECT count(*) FROM console_sessions WHERE account=a.id AND expires>clock_timestamp()),
          'consumer_tokens',(SELECT count(*) FROM tokens WHERE account=a.id AND scope IN ('consumer','consumer_read') AND NOT consumed AND expires>clock_timestamp()),
            'pending_enrollments',(SELECT count(*) FROM tokens WHERE account=a.id AND scope='enroll' AND NOT consumed AND expires>statement_timestamp()),
          'spend_limits',(SELECT COALESCE(jsonb_agg(jsonb_build_object('asset',asset,'daily',daily_cap::text,'monthly',monthly_cap::text) ORDER BY asset),'[]')
            FROM wallets WHERE account=a.id AND asset IN ('contribution','purchased-usd')),
          'admission_limits',COALESCE((SELECT jsonb_build_object('outstanding_tasks',outstanding_tasks,'schedules',schedules)
            FROM admission_limits WHERE tenant=a.id),jsonb_build_object('outstanding_tasks',10000,'schedules',128)),
          'identity_managed',(SELECT EXISTS(SELECT 1 FROM oidc_identities WHERE account=a.id)),
          'administrator',(SELECT EXISTS(SELECT 1 FROM console_passwords WHERE account=a.id AND scope='admin')))
          FROM accounts a WHERE a.id=$1",
    )
    .bind(subject)
    .fetch_one(&mut *tx)
    .await?;
    db::event(
        &mut tx,
        "console.account_activity_viewed",
        subject,
        json!({"operator":operator}),
    )
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({
        "account":subject,"username":username,"capacity":capacity,"fleet":fleet,"usage":usage,"access":access,
        "jobs_needing_attention":attention,
    })))
}

pub(super) async fn job_investigation(
    State(app): State<App>,
    headers: HeaderMap,
    Path(job): Path<Uuid>,
    Query(page): Query<api::AfterCursor>,
) -> R<Json<Value>> {
    const PAGE_SIZE: usize = 25;
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, false).await?;
    let metadata: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object('job',j.id,'customer',a.name,'template',j.definition->>'template',
         'created',j.created,'pending_reason',j.pending_reason,
         'pending_reason_code',j.pending_reason_code,'pending_reason_since',j.pending_reason_since)
         FROM jobs j JOIN accounts a ON a.id=j.tenant WHERE j.id=$1
           AND ($2::uuid IS NULL OR EXISTS (
               SELECT 1 FROM tasks t JOIN attempts attempt ON attempt.task=t.id
               WHERE t.job=j.id AND attempt.id=$2
           ))",
    )
    .bind(job)
    .bind(page.after)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Denial(StatusCode::NOT_FOUND, "job or attempt page unavailable"))?;
    let mut attempts: Vec<Value> =
        sqlx::query_scalar(include_str!("console_job_investigation.sql"))
            .bind(job)
            .bind(page.after)
            .bind((PAGE_SIZE + 1) as i64)
            .fetch_all(&mut *tx)
            .await?;
    let next = (attempts.len() > PAGE_SIZE).then(|| attempts[PAGE_SIZE - 1]["attempt"].clone());
    attempts.truncate(PAGE_SIZE);
    db::event(
        &mut tx,
        "console.job_investigation_viewed",
        job,
        json!({"operator":operator}),
    )
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"job":metadata,"attempts":attempts,"next":next}),
    ))
}

pub(super) async fn capacity(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<CapacityPage>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (account, expires) = admin_session(&mut tx, &headers, false).await?;
    let search = crate::machines::search_query(page.q.as_deref())?;
    let snapshot = fleet_snapshot(&mut tx, &page, true, search).await?;
    db::event(
        &mut tx,
        "console.admin_viewed",
        account,
        json!({"kind":"capacity","account_filter":page.account,"provider_filter":page.id,
               "state_filter":page.state.map(FleetStateFilter::as_str),"searched":search.is_some()}),
    )
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(serde_json::to_value(snapshot)?))
}

async fn fleet_snapshot(
    db: &mut sqlx::PgConnection,
    page: &CapacityPage,
    include_records: bool,
    search: Option<&str>,
) -> sqlx::Result<FleetSnapshot> {
    let (summary, mut records, sampled_at): (Value, Vec<Value>, UtcInstant) = sqlx::query_as(
        "WITH inventory AS (
            SELECT n.id AS provider,n.owner_id AS owner_account,a.name AS owner,n.label,n.last_seen,n.revoked,n.draining,
                a.disabled AS suspended,n.inventory IS NOT NULL AS advertised,
                n.inventory->>'arch' AS arch,
                   n.reported_policy->'paused' = 'true'::jsonb AS paused,
                NOT n.revoked AND COALESCE(n.last_seen>statement_timestamp()-make_interval(secs=>$2),false) AS online,
                COALESCE((n.inventory#>>'{limits,cpu_millis}')::bigint,0) AS cpu_millis,
                COALESCE((n.inventory#>>'{limits,ram_mib}')::bigint,0) AS ram_mib,
                COALESCE((n.inventory#>>'{limits,scratch_mib}')::bigint,0) AS scratch_mib,
                COALESCE(jsonb_array_length(n.inventory->'gpu_uuids'),0) AS gpus,
             n.capacity_reported_at AS offer_seen_at,n.offer_pools,n.admission_block,n.admission_block_at,
            to_jsonb(review)-'node' AS capacity_review,

             reservation.provider IS NOT NULL AS reserved,
                   COALESCE(reservation.attempts,0) AS reserved_attempts,
             COALESCE(reservation.cpu_millis,0) AS allocated_cpu_millis,
             COALESCE(reservation.ram_mib,0) AS allocated_ram_mib,
             COALESCE(reservation.scratch_mib,0) AS allocated_scratch_mib,
             COALESCE(reservation.gpus,0) AS allocated_gpus
           FROM nodes n JOIN accounts a ON a.id=n.owner_id
           LEFT JOIN node_capacity_review review ON review.node=n.id
          LEFT JOIN LATERAL (
                SELECT attempts.node AS provider,count(*) AS attempts,
               sum((manifest#>>'{resources,cpu_millis}')::bigint)::bigint AS cpu_millis,
               sum((manifest#>>'{resources,ram_mib}')::bigint)::bigint AS ram_mib,
               sum((manifest#>>'{resources,scratch_mib}')::bigint)::bigint AS scratch_mib,
               sum((manifest#>>'{resources,gpus}')::bigint)::bigint AS gpus
             FROM attempts WHERE node=n.id
               AND state IN ('leased','started','cancel_requested','termination_unconfirmed')
             GROUP BY attempts.node
           ) reservation ON true
           WHERE ($3::uuid IS NULL OR n.id=$3)
             AND ($4::uuid IS NULL OR n.owner_id=$4)
         ), hardware AS (
            SELECT inventory.*,
                   CASE
                     WHEN revoked THEN 'revoked'
                     WHEN suspended THEN 'suspended'
                     WHEN draining THEN 'draining'
                     WHEN last_seen IS NULL THEN 'never_seen'
                     WHEN NOT online THEN 'offline'
                     WHEN admission_block IS NOT NULL
                       AND admission_block_at > statement_timestamp()-make_interval(secs=>$2)
                        THEN CASE WHEN admission_block='local_pause' THEN 'paused' ELSE admission_block END
                     WHEN capacity_review->>'review_state' IN ('needs_review','duplicate_host','mismatch','identity_changed')
                 OR (advertised AND capacity_review->>'review_state'='pending_report')
                    THEN 'capacity_review'
               WHEN capacity_review->>'review_state'='stale' THEN 'stale_offer'
               WHEN NOT advertised THEN 'no_inventory'
                     WHEN offer_seen_at <= statement_timestamp()-make_interval(secs=>$2) THEN 'stale_offer'
                     WHEN paused THEN 'paused'
                     WHEN offer_seen_at IS NULL OR cardinality(offer_pools)=0 THEN 'no_shared_offer'
                     ELSE 'offering'
                   END AS fleet_state
            FROM inventory
         ), totals AS (
           SELECT kind, count(h.provider) AS providers,
             COALESCE(sum(h.cpu_millis),0) AS cpu_millis, COALESCE(sum(h.gpus),0) AS gpus,
             COALESCE(sum(h.ram_mib),0) AS ram_mib, COALESCE(sum(h.scratch_mib),0) AS scratch_mib
           FROM (VALUES ('registered'),('online'),('unreserved')) AS category(kind)
           LEFT JOIN hardware h ON NOT h.revoked AND (
             kind='registered' OR (h.online AND kind='online')
              OR (kind='unreserved' AND h.fleet_state='offering' AND NOT h.reserved)
           )
           GROUP BY kind
         )
         SELECT (SELECT jsonb_object_agg(kind,to_jsonb(totals)-'kind') FROM totals)
           || (SELECT jsonb_build_object('allocated',jsonb_build_object(
             'providers',count(*) FILTER(WHERE reserved),
             'cpu_millis',COALESCE(sum(allocated_cpu_millis),0),
             'ram_mib',COALESCE(sum(allocated_ram_mib),0),
             'scratch_mib',COALESCE(sum(allocated_scratch_mib),0),
             'gpus',COALESCE(sum(allocated_gpus),0))) FROM hardware),
           ARRAY(SELECT to_jsonb(h) FROM hardware h WHERE ($1::uuid IS NULL OR h.provider>$1)
                 AND ($7::text IS NULL OR strpos(lower(COALESCE(h.label,'')),lower($7))>0
                      OR strpos(h.provider::text,lower($7))>0 OR strpos(lower(h.owner),lower($7))>0)
                 AND ($6::text IS NULL
                      OR ($6='offering' AND h.fleet_state='offering')
                      OR ($6='offline' AND NOT h.revoked AND NOT h.online)
                      OR ($6='restricted' AND h.fleet_state IN
                          ('suspended','draining','no_inventory','stale_offer','capacity_review','paused','no_shared_offer',
                     'low_disk','local_stop','worker_limit','local_recovery','runtime_unavailable'))
                      OR ($6='reserved' AND h.reserved)
                      OR ($6='revoked' AND h.revoked))
                       ORDER BY h.provider LIMIT CASE WHEN $5 THEN 51 ELSE 0 END), statement_timestamp()",
    )
    .bind(page.after)
    .bind(f64::from(ONLINE_WINDOW_SECONDS))
    .bind(page.id)
    .bind(page.account)
    .bind(include_records)
    .bind(page.state.map(FleetStateFilter::as_str))
    .bind(search)
    .fetch_one(db)
    .await?;
    let next = (records.len() > 50).then(|| records[49]["provider"].clone());
    records.truncate(50);
    Ok(FleetSnapshot {
        summary,
        records,
        next,
        sampled_at,
        online_window_seconds: ONLINE_WINDOW_SECONDS,
    })
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Records {
    Accounts,
    Jobs,
    Providers,
    Schedules,
    Occurrences,
    Tasks,
    Attempts,
    Transfers,
    Holds,
    Ledger,
    Audit,
    Purchases,
    PaymentOperations,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    kind: Records,
    after: Option<String>,
    id: Option<Uuid>,
    related: Option<Uuid>,
    reservation_provider: Option<Uuid>,
    sequence: Option<i64>,
    database_table: Option<String>,
    name: Option<String>,
    role: Option<AccountRole>,
    disabled: Option<bool>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AccountRole {
    Account,
    Consumer,
    Admin,
}

impl AccountRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Consumer => "consumer",
            Self::Admin => "admin",
        }
    }
}

impl Records {
    fn query(self) -> &'static str {
        match self {
            Self::Accounts => "SELECT a.id::text,jsonb_build_object('account',a.id,'username',a.name,'disabled',a.disabled,
              'role',COALESCE(p.scope,'account'),
                'last_console_sign_in',(SELECT max(o.created) FROM outbox o WHERE o.kind='console.login' AND o.entity=a.id))
                FROM accounts a LEFT JOIN console_passwords p ON p.account=a.id
                WHERE a.id<>$2 AND ($1::uuid IS NULL OR a.id>$1)
                  AND ($3::uuid IS NULL OR a.id=$3)
                  AND ($4::text IS NULL OR strpos(lower(a.name),lower($4))>0)
                  AND ($5::text IS NULL OR COALESCE(p.scope,'account')=$5)
                  AND ($6::boolean IS NULL OR a.disabled=$6)
                ORDER BY a.id LIMIT 51",
            Self::Jobs => "SELECT id::text,jsonb_build_object('job',id,'account',tenant,
                   'template',definition->>'template','version',definition->'template_version','created',created,
                   'cancelled',cancelled,'occurrence',occurrence,'start_deadline',deadline,'pending_reason',pending_reason,
                   'task_count',jsonb_array_length(definition->'tasks'),'resources',definition->'resources','quote',definition->'quote')
                FROM jobs WHERE ($1::uuid IS NULL OR id>$1)
                  AND ($2::uuid IS NULL OR tenant=$2) AND ($3::uuid IS NULL OR id=$3) ORDER BY id LIMIT 51",
            Self::Providers => "SELECT id::text,jsonb_build_object('provider',id,'account',owner_id,'last_seen',last_seen,
                   'revoked',revoked,'draining',draining,'last_offer',capacity_reported_at,'pools',offer_pools,'assets',offer_assets)
                FROM nodes WHERE ($1::uuid IS NULL OR id>$1)
                  AND ($2::uuid IS NULL OR owner_id=$2) AND ($3::uuid IS NULL OR id=$3) ORDER BY id LIMIT 51",
            Self::Schedules => "SELECT id::text,jsonb_build_object('schedule',id,'account',tenant,'timing',timing,
                   'workload',definition->>'template','next_at',next_at,'paused',paused,'revision',revision)
                FROM schedules WHERE ($1::uuid IS NULL OR id>$1)
                  AND ($2::uuid IS NULL OR tenant=$2) AND ($3::uuid IS NULL OR id=$3) ORDER BY id LIMIT 51",
            Self::Occurrences => "SELECT o.id::text,jsonb_build_object('occurrence',o.id,'schedule',o.schedule_id,
                   'scheduled_for',o.scheduled_for,'status',o.status,'revision',o.revision,'job',j.id)
                FROM occurrences o LEFT JOIN jobs j ON j.occurrence=o.id
                WHERE ($1::uuid IS NULL OR o.id>$1)
                  AND ($2::uuid IS NULL OR o.schedule_id=$2) AND ($3::uuid IS NULL OR o.id=$3) ORDER BY o.id LIMIT 51",
            Self::Tasks => "SELECT id::text,jsonb_build_object('task',id,'job',job,'shard',shard,'state',state,'accepted_attempt',accepted)
                FROM tasks WHERE ($1::uuid IS NULL OR id>$1)
                  AND ($2::uuid IS NULL OR job=$2) AND ($3::uuid IS NULL OR id=$3) ORDER BY id LIMIT 51",
            Self::Attempts => "SELECT a.id::text,jsonb_build_object('attempt',a.id,'task',a.task,'provider',a.node,'state',a.state,
                   'cpu_us',a.receipt->>'cpu_us','pickup_until',a.result_until,'job',t.job,'fence',a.fence,'started',a.started_at,
                   'lease_expires',a.expires,'reconnect_until',a.recover_until,
                   'evidence',ARRAY(SELECT e.kind FROM attempt_evidence e WHERE e.attempt=a.id ORDER BY e.kind))
                FROM attempts a JOIN tasks t ON t.id=a.task WHERE ($1::uuid IS NULL OR a.id>$1)
              AND ($2::uuid IS NULL OR a.task=$2) AND ($3::uuid IS NULL OR a.id=$3)
              AND ($4::uuid IS NULL OR (a.node=$4
                AND a.state IN ('leased','started','cancel_requested','termination_unconfirmed')))
              ORDER BY a.id LIMIT 51",
            Self::Transfers => "SELECT g.id::text,jsonb_build_object('transfer',g.id,'attempt',g.attempt,'kind',g.kind,
                   'issued',g.issued_at,'received',r.observed_at,'source_reported',s.observed_at,'validation_rejected',v.observed_at,
                   'resumed_bytes',x.segment->'offset',
                   'transferred_bytes',(x.segment#>>'{permit,bytes}')::integer-(x.segment->>'offset')::integer)
                FROM transfer_grants g LEFT JOIN transfer_receipts r ON r.transfer=g.id
                 LEFT JOIN transfer_source_reports s ON s.transfer=g.id
                 LEFT JOIN validation_rejections v ON v.transfer=g.id
                 LEFT JOIN LATERAL (
                    SELECT (r.receiver_proof->>'payload')::jsonb AS segment
                    WHERE r.receiver_proof->>'purpose'='peer-result-segment-received-v1'
                 ) x ON true WHERE ($1::uuid IS NULL OR g.id>$1)
                  AND ($2::uuid IS NULL OR g.attempt=$2) AND ($3::uuid IS NULL OR g.id=$3) ORDER BY g.id LIMIT 51",
            Self::Holds => "SELECT attempt::text,jsonb_build_object('attempt',attempt,'consumer',consumer,'provider',provider,
                   'asset',asset,'maximum',maximum::text,'charged',charged::text,'state',state)
                FROM holds WHERE ($1::uuid IS NULL OR attempt>$1)
                  AND ($2::uuid IS NULL OR consumer=$2 OR provider=$2) AND ($3::uuid IS NULL OR attempt=$3)
                ORDER BY attempt LIMIT 51",
            Self::Ledger => "SELECT j.id::text,jsonb_build_object('journal',j.id,'asset',j.asset,'debit',t.debit,
                   'credit',t.credit,'amount',t.amount::text,'created',j.created)
                FROM journals j JOIN transfers t ON t.journal=j.id WHERE ($1::uuid IS NULL OR j.id>$1)
                  AND ($2::uuid IS NULL OR t.debit=$2 OR t.credit=$2) AND ($3::uuid IS NULL OR j.id=$3) ORDER BY j.id LIMIT 51",
            Self::Audit => "SELECT id::text,jsonb_build_object('sequence',id::text,'event',kind,'entity',entity,'created',created,
                'details',CASE
                  WHEN data->>'source'='operator_cli' THEN
                    jsonb_strip_nulls(jsonb_build_object(
                      'source',data->'source','database_login',data->'database_login','table',data->'table',
                      'scope',data->'scope','previous_scope',data->'previous_scope','token_id',data->'token_id',
                      'lifetime_minutes',data->'lifetime_minutes','pool',data->'pool','granted',data->'granted',
                      'disabled',data->'disabled','before',data->'before','after',data->'after','changed',data->'changed'))
                  WHEN kind='catalog.published' THEN jsonb_build_object('workload',data->>'kind','version',data->'version')
                  WHEN kind IN ('catalog.review_verified','catalog.revoked') THEN jsonb_build_object('workload',data->>'template','version',data->'version')
                WHEN kind IN ('console.client_token_revoked','console.client_token_issued','token.issued','oidc.exchanged')
                    THEN jsonb_build_object('token_id',data->'token_id','scope',data->'scope')
                 WHEN kind='console.browser_session_revoked' THEN jsonb_build_object('session_id',data->'session_id','scope',data->'scope','method',data->'method')
                  WHEN kind='console.admin_viewed' THEN jsonb_build_object('kind',data->'kind','database_table',data->'database_table')
                  WHEN kind='console.login' THEN jsonb_build_object('scope',data->'scope','admin_database',data->'admin_database')
              WHEN kind IN ('console.database_opened','console.database_table_viewed','console.database_change_rejected',
                            'console.database_row_added','console.database_row_deleted','console.database_row_revoked') THEN data
              WHEN kind='console.credentials_configured' THEN jsonb_build_object('previous_scope',data->'previous_scope','scope',data->'scope','source',data->'source')
              WHEN kind='console.last_admin_suspended' THEN jsonb_build_object('source',data->'source')
              WHEN kind='console.account_access_changed' THEN jsonb_build_object('operator',data->'operator','disabled',data->'disabled')
        WHEN kind='console.credits_granted' THEN jsonb_build_object('operator',data->'operator','grant',data->'grant','microcredits',data->'microcredits','reason',data->'reason')
                WHEN kind='console.job_investigation_viewed' THEN jsonb_build_object('operator',data->'operator')
                  WHEN kind IN ('console.account_contained','console.membership_changed','console.sessions_revoked','console.consumer_tokens_revoked',
                            'console.spend_limits_changed','console.admission_limits_changed','console.customer_renamed','node.revoked','node.capacity_approved','node.name_updated','console.invitation_issued','console.invitation_revoked','console.invitation_accepted','console.provider_enrollment_issued','console.provider_enrollment_revoked') THEN data
                END)
                FROM outbox WHERE ($1::bigint IS NULL OR id<$1)
               AND ($2::uuid IS NULL OR entity=$2) AND ($3::bigint IS NULL OR id=$3)
               AND ($4::text IS NULL OR ((data->>'source'='operator_cli' OR kind IN ('console.database_row_added','console.database_row_deleted','console.database_row_revoked','console.database_change_rejected','console.database_table_viewed')) AND data->>'table'=$4))
               ORDER BY outbox.id DESC LIMIT 51",
            Self::Purchases => "SELECT id::text,jsonb_build_object('order',id,'account',customer,'cents',cents,
                   'state',state,'started',checkout_started)
                FROM purchases WHERE ($1::uuid IS NULL OR id>$1)
                  AND ($2::uuid IS NULL OR customer=$2) AND ($3::uuid IS NULL OR id=$3) ORDER BY id LIMIT 51",
            Self::PaymentOperations => "SELECT id::text,jsonb_build_object('operation',id,'account',account,'kind',kind,'cents',cents,
                   'state',state,'created',created,'order',order_id,'review_reason',review_reason,'retries',tries)
                FROM payment_operations WHERE ($1::uuid IS NULL OR id>$1)
                  AND ($2::uuid IS NULL OR account=$2) AND ($3::uuid IS NULL OR id=$3) ORDER BY id LIMIT 51",
        }
    }
}

pub(super) async fn records(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> R<Response> {
    let mut tx = app.pg.begin().await?;
    let (account, expires) = admin_session(&mut tx, &headers, false).await?;
    if let Some(name) = &page.database_table
        && (!matches!(page.kind, Records::Audit) || !crate::database_tables::known(name))
    {
        return Err(Denial(StatusCode::BAD_REQUEST, "invalid table history filter").into());
    }
    if page.reservation_provider.is_some() && !matches!(page.kind, Records::Attempts) {
        return Err(Denial(StatusCode::BAD_REQUEST, "invalid reservation filter").into());
    }
    // Ledger pages range from the whole journal to a single account. Plan each
    // request with its bound filters so selective lookups can use the indexes.
    let query = sqlx::query_as::<_, (String, Value)>(page.kind.query())
        .persistent(!matches!(page.kind, Records::Ledger | Records::Audit));
    let mut rows = if matches!(page.kind, Records::Audit) {
        let after = page
            .after
            .as_deref()
            .map(str::parse::<i64>)
            .transpose()
            .map_err(|_| anyhow::anyhow!("invalid audit cursor"))?;
        query
            .bind(after)
            .bind(page.related)
            .bind(page.sequence)
            .bind(&page.database_table)
            .fetch_all(&mut *tx)
            .await?
    } else {
        let after = page
            .after
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| anyhow::anyhow!("invalid record cursor"))?;
        let query = query.bind(after);
        let query = if matches!(page.kind, Records::Accounts) {
            api::ensure_api(
                page.name.as_ref().is_none_or(|name| name.len() <= 128),
                "customer filter too long",
            )?;
            query
                .bind(billing::ISSUER)
                .bind(page.id)
                .bind(page.name.as_deref())
                .bind(page.role.map(AccountRole::as_str))
                .bind(page.disabled)
        } else if matches!(page.kind, Records::Attempts) {
            query
                .bind(page.related)
                .bind(page.id)
                .bind(page.reservation_provider)
        } else {
            query.bind(page.related).bind(page.id)
        };
        query.fetch_all(&mut *tx).await?
    };
    let next = (rows.len() > 50).then(|| rows[49].0.clone());
    rows.truncate(50);
    db::event(
        &mut tx,
        "console.admin_viewed",
        account,
        json!({"kind":page.kind,"reservation_provider":page.reservation_provider,"database_table":page.database_table}),
    )
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(
        Json(
            json!({"next":next,"records":rows.into_iter().map(|(_,row)| row).collect::<Vec<_>>()}),
        )
        .into_response(),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Invite {
    username: String,
}

pub(super) async fn invitations(State(app): State<App>, headers: HeaderMap) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, false).await?;
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id',id,'username',username,'expires',expires,
          'state',CASE WHEN accepted_by IS NOT NULL THEN 'accepted' WHEN revoked THEN 'revoked'
            WHEN expires<=clock_timestamp() THEN 'expired' ELSE 'pending' END)
         FROM console_invitations ORDER BY expires DESC LIMIT 100",
    )
    .fetch_all(&mut *tx)
    .await?;
    db::event(
        &mut tx,
        "console.admin_viewed",
        operator,
        json!({"kind":"invitations"}),
    )
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!(rows)))
}

pub(super) async fn invite(
    State(app): State<App>,
    headers: HeaderMap,
    Json(req): Json<Invite>,
) -> R<Json<Value>> {
    use rand::RngCore;
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    let username = req.username.trim().to_ascii_lowercase();
    api::ensure_api(
        username.len() >= 3 && compute_protocol::domain::name_ok(&username),
        "invalid customer username",
    )?;
    db::login_name_lock(&mut tx, &username).await?;
    let taken: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM accounts WHERE name=$1)")
        .bind(&username)
        .fetch_one(&mut *tx)
        .await?;
    api::ensure_api(!taken, "username already has an account")?;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let secret = hex::encode(bytes);
    let (id, valid_until): (Uuid, UtcInstant) = sqlx::query_as(
        "INSERT INTO console_invitations(id,username,digest,created_by,expires)
         VALUES($1,$2,$3,$4,clock_timestamp()+interval '24 hours')
         ON CONFLICT(username) DO UPDATE SET digest=EXCLUDED.digest, created_by=EXCLUDED.created_by,
           expires=EXCLUDED.expires,revoked=false WHERE console_invitations.accepted_by IS NULL
         RETURNING id,expires",
    )
    .bind(Uuid::new_v4())
    .bind(&username)
    .bind(compute_protocol::domain::digest(secret.as_bytes()))
    .bind(operator)
    .fetch_one(&mut *tx)
    .await?;
    db::event(
        &mut tx,
        "console.invitation_issued",
        id,
        json!({"operator":operator,"username":username}),
    )
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"id":id,"username":username,"code":secret,"expires":valid_until}),
    ))
}

pub(super) async fn revoke_invitation(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    let updated = sqlx::query("UPDATE console_invitations SET revoked=true WHERE id=$1 AND accepted_by IS NULL AND NOT revoked")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if updated.rows_affected() != 0 {
        db::event(
            &mut tx,
            "console.invitation_revoked",
            id,
            json!({"operator":operator}),
        )
        .await?;
    }
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({"changed":updated.rows_affected()!=0})))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum CustomerChange {
    AdmissionLimits {
        outstanding_tasks: i32,
        schedules: i32,
    },
    Rename {
        username: String,
    },
    Pool {
        pool: String,
        grant: bool,
    },
    ContainAccount,
    RevokeSessions,
    RevokeConsumerTokens,
    RevokeEnrollTokens,
    SpendLimits {
        asset: String,
        daily: i64,
        monthly: i64,
    },
}

// Hold the customer account lock throughout. The same predicates apply to
// individual revocations and incident response, including already suspended users.
async fn revoke_sessions(db: &mut sqlx::PgConnection, subject: Uuid) -> R<u64> {
    Ok(sqlx::query("DELETE FROM console_sessions WHERE account=$1")
        .bind(subject)
        .execute(db)
        .await?
        .rows_affected())
}

async fn revoke_client_tokens(db: &mut sqlx::PgConnection, subject: Uuid) -> R<u64> {
    Ok(
        sqlx::query(
            "DELETE FROM tokens WHERE account=$1 AND scope IN ('consumer','consumer_read')",
        )
        .bind(subject)
        .execute(db)
        .await?
        .rows_affected(),
    )
}

async fn revoke_enrollment_codes(db: &mut sqlx::PgConnection, subject: Uuid) -> R<u64> {
    Ok(sqlx::query("DELETE FROM tokens WHERE account=$1 AND scope='enroll' AND NOT consumed AND expires>clock_timestamp()")
        .bind(subject).execute(db).await?.rows_affected())
}

pub(super) fn valid_limits(outstanding_tasks: i32, schedules: i32) -> bool {
    (1..=1_000_000).contains(&outstanding_tasks) && (1..=10_000).contains(&schedules)
}

pub(super) async fn manage_customer(
    State(app): State<App>,
    headers: HeaderMap,
    Path(subject): Path<Uuid>,
    Json(change): Json<CustomerChange>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    api::ensure_api(
        subject != billing::ISSUER && subject != operator,
        "account cannot be managed here",
    )?;
    if matches!(change, CustomerChange::ContainAccount) {
        console::require_session_view(&headers)?;
    }
    let was_disabled: bool =
        sqlx::query_scalar("SELECT disabled FROM accounts WHERE id=$1 FOR UPDATE")
            .bind(subject)
            .fetch_one(&mut *tx)
            .await?;
    require_regular_account(&mut tx, subject).await?;
    let (kind, details) = match change {
        CustomerChange::AdmissionLimits {
            outstanding_tasks,
            schedules,
        } => {
            api::ensure_api(
                valid_limits(outstanding_tasks, schedules),
                "invalid admission limits",
            )?;
            let (old_tasks, old_schedules) = db::admission_limits(&mut tx, subject).await?;
            sqlx::query(
                "UPDATE admission_limits SET outstanding_tasks=$2,schedules=$3 WHERE tenant=$1",
            )
            .bind(subject)
            .bind(outstanding_tasks)
            .bind(schedules)
            .execute(&mut *tx)
            .await?;
            (
                "console.admission_limits_changed",
                json!({"operator":operator,
                "before":{"outstanding_tasks":old_tasks,"schedules":old_schedules},
                "after":{"outstanding_tasks":outstanding_tasks,"schedules":schedules}}),
            )
        }
        CustomerChange::Rename { username } => {
            let username = username.trim().to_ascii_lowercase();
            api::ensure_api(
                username.len() >= 3 && compute_protocol::domain::name_ok(&username),
                "invalid customer username",
            )?;
            db::login_name_lock(&mut tx, &username).await?;
            let reserved = db::name_reserved(&mut tx, &username).await?;
            api::ensure_api(!reserved, "username reserved by an active invitation")?;
            let prior: String = sqlx::query_scalar("SELECT name FROM accounts WHERE id=$1")
                .bind(subject)
                .fetch_one(&mut *tx)
                .await?;
            sqlx::query("UPDATE accounts SET name=$2 WHERE id=$1")
                .bind(subject)
                .bind(&username)
                .execute(&mut *tx)
                .await?;
            (
                "console.customer_renamed",
                json!({"operator":operator,"before":prior,"after":username}),
            )
        }
        CustomerChange::Pool { pool, grant } => {
            api::ensure_api(
                compute_protocol::domain::name_ok(&pool),
                "invalid pool name",
            )?;
            let changed = db::set_pool_member(&mut tx, subject, &pool, grant).await?;
            (
                "console.membership_changed",
                json!({"operator":operator,"pool":pool,"granted":grant,"changed":changed}),
            )
        }
        CustomerChange::ContainAccount => {
            // Count sessions before FK cascades and the disable trigger remove them.
            // The suspension trigger also fences attempts in both account roles.
            let sessions = revoke_sessions(&mut tx, subject).await?;
            let clients = revoke_client_tokens(&mut tx, subject).await?;
            let codes = revoke_enrollment_codes(&mut tx, subject).await?;
            if !was_disabled {
                sqlx::query("UPDATE accounts SET disabled=true WHERE id=$1")
                    .bind(subject)
                    .execute(&mut *tx)
                    .await?;
            }
            (
                "console.account_contained",
                json!({
                    "operator":operator, "was_disabled":was_disabled, "sessions_removed":sessions,
                    "client_tokens_removed":clients, "enrollment_codes_removed":codes
                }),
            )
        }
        CustomerChange::RevokeSessions => (
            "console.sessions_revoked",
            json!({"operator":operator,"count":revoke_sessions(&mut tx, subject).await?}),
        ),
        CustomerChange::RevokeConsumerTokens => (
            "console.consumer_tokens_revoked",
            json!({"operator":operator,"count":revoke_client_tokens(&mut tx, subject).await?}),
        ),
        CustomerChange::RevokeEnrollTokens => (
            "console.provider_enrollment_revoked",
            json!({"operator":operator,"count":revoke_enrollment_codes(&mut tx, subject).await?}),
        ),
        CustomerChange::SpendLimits {
            asset,
            daily,
            monthly,
        } => {
            api::ensure_api(
                matches!(asset.as_str(), "contribution" | "purchased-usd")
                    && daily >= 0
                    && monthly >= daily,
                "invalid asset or spending limits",
            )?;
            let (old_daily, old_monthly): (i64, i64) = sqlx::query_as(
                "SELECT daily_cap,monthly_cap FROM wallets WHERE account=$1 AND asset=$2 FOR UPDATE",
            )
            .bind(subject).bind(&asset).fetch_one(&mut *tx).await?;
            sqlx::query(
                "UPDATE wallets SET daily_cap=$3, monthly_cap=$4 WHERE account=$1 AND asset=$2",
            )
            .bind(subject)
            .bind(&asset)
            .bind(daily)
            .bind(monthly)
            .execute(&mut *tx)
            .await?;
            (
                "console.spend_limits_changed",
                json!({"operator":operator,"asset":asset,
                "before":{"daily":old_daily.to_string(),"monthly":old_monthly.to_string()},
                "after":{"daily":daily.to_string(),"monthly":monthly.to_string()}}),
            )
        }
    };
    db::event(&mut tx, kind, subject, details).await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({"updated":true})))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApproveCapacity {
    report_id: Uuid,
}

pub(super) async fn approve_capacity(
    State(app): State<App>,
    headers: HeaderMap,
    Path(node): Path<Uuid>,
    Json(request): Json<ApproveCapacity>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    let report =
        crate::provider_capacity::approve(&mut tx, node, request.report_id, operator).await?;
    db::event(
        &mut tx,
        "node.capacity_approved",
        node,
        json!({"operator":operator,"report_id":report.nonce,"limits":report.offered,
            "detected":report.detected,"detected_gpus":report.detected_gpus,
            "selected_gpus":report.selected_gpus}),
    )
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({"approved":true})))
}

pub(super) async fn revoke_provider(
    State(app): State<App>,
    headers: HeaderMap,
    Path(node): Path<Uuid>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    if db::revoke_node(&mut tx, node).await? {
        db::event(
            &mut tx,
            "node.revoked",
            node,
            json!({"operator":operator,"before":false,"after":true}),
        )
        .await?;
    }
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({"revoked":true})))
}
