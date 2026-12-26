//! Transaction-level qualification. Authenticated network/runtime coverage lives
//! in the separate Linux demonstration.
use crate::{App, billing, db};
use anyhow::{Context, Result};
use compute_protocol::{
    clock::{CalendarDate, UtcInstant},
    crypto::{generate_signing_key, sign, verify},
    domain::*,
    wire::*,
};
use serde_json::json;
use sqlx::{Executor, Row, postgres::PgPoolOptions};
use std::{collections::BTreeSet, sync::Arc};
use time::Duration;
use uuid::Uuid;
#[tokio::test]
#[ignore = "uses disposable PostgreSQL database in DATABASE_URL"]
async fn timestamp_cursors_round_trip_through_postgres() -> Result<()> {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&std::env::var("DATABASE_URL")?)
        .await?;
    let day: CalendarDate = "2028-02-29".parse()?;
    for raw in [
        "1969-12-31T23:59:59.999999Z",
        "2000-01-01T00:00:00Z",
        "2026-11-01T01:30:00.001-07:00",
        "2026-11-01T01:30:00.1234-08:00",
        "2026-11-01T01:30:00.12345-08:00",
        "2026-11-01T01:30:00.123456-08:00",
    ] {
        let instant: UtcInstant = raw.parse()?;
        let (stored, date, postgres_json): (UtcInstant, CalendarDate, serde_json::Value) =
            sqlx::query_as("SELECT $1::timestamptz, $2::date, to_jsonb($1::timestamptz)")
                .bind(instant)
                .bind(day)
                .fetch_one(&pool)
                .await?;
        assert_eq!(instant, stored);
        assert_eq!(day, date);
        assert_eq!(
            instant,
            serde_json::from_value::<UtcInstant>(postgres_json)?
        );
    }
    Ok(())
}

async fn claim_for_node(app: &App, node: Uuid, poll: Poll) -> Result<Option<Dispatch>> {
    let access = crate::api::node(app, crate::api::Peer::fixture(node.to_string()))
        .await
        .map_err(|_| anyhow::anyhow!("node authentication failed"))?;
    db::legacy_fixture_claim(app, &access, poll).await
}

async fn authorized_attempt(
    pg: &sqlx::PgPool,
    node: Uuid,
    id: Uuid,
    start: bool,
) -> Result<Manifest> {
    let access =
        crate::api::authenticated_node(pg, crate::api::Peer::fixture(node.to_string()), false)
            .await
            .map_err(|_| anyhow::anyhow!("node authentication failed"))?;
    db::legacy_fixture_authorized_attempt(pg, &access, id, start).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn approved_capacity_caps_owner_claims() -> Result<()> {
    run_exchange(Scenario::ApprovedCapacity).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn blocked_claim_leaves_other_jobs_available_to_another_worker() -> Result<()> {
    run_exchange(Scenario::IndependentClaims).await
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn large_array_claims_bind_only_the_selected_shards() -> Result<()> {
    run_exchange(Scenario::LargeArrayClaims).await
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn confirmed_stop_requeues_without_waiting_for_reconnect_deadline() -> Result<()> {
    run_exchange(Scenario::ConfirmedRecovery).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn concurrent_credit_claims_relocation_and_settlement() -> Result<()> {
    run_exchange(Scenario::Credits).await
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schemas in DATABASE_URL"]
async fn unqualified_gpu_inventory_cannot_claim_even_a_cpu_job() -> Result<()> {
    run_exchange(Scenario::UnqualifiedGpuInventory).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn visible_capacity_keeps_account_totals_when_provider_rows_are_paginated() -> Result<()> {
    let (primary, schema, mut app, _) = test_database().await?;
    app.contribution_credits = true;
    let viewer = Uuid::new_v4();
    let hidden = Uuid::new_v4();
    let mut conn = app.pg.acquire().await?;
    sqlx::query("INSERT INTO accounts VALUES($1,'viewer',false),($2,'hidden',false)")
        .bind(viewer)
        .bind(hidden)
        .execute(&mut *conn)
        .await?;
    sqlx::query("INSERT INTO pool_members VALUES($1,'capacity-test'),($2,'capacity-test')")
        .bind(viewer)
        .bind(hidden)
        .execute(&mut *conn)
        .await?;
    let accounts: Vec<Uuid> = (0..52).map(|_| Uuid::new_v4()).collect();
    sqlx::query(
        "INSERT INTO accounts(id,name,disabled)
         SELECT id,id::text,false FROM unnest($1::uuid[]) id",
    )
    .bind(&accounts)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO pool_members(account,pool)
         SELECT id,'capacity-test' FROM unnest($1::uuid[]) id",
    )
    .bind(&accounts)
    .execute(&mut *conn)
    .await?;
    let mut nodes = accounts;
    nodes.push(hidden);
    sqlx::query(
        "INSERT INTO nodes(id,owner_id,fingerprint,inventory,capacity_reported_at,offer_pools,offer_assets,offer_accounts)
         SELECT gen_random_uuid(),id,encode(uuid_send(id),'hex'),$4::jsonb,
           now(),ARRAY['capacity-test'],ARRAY['contribution'],
           CASE WHEN id=$2 THEN ARRAY[$2]::uuid[] ELSE ARRAY[$3]::uuid[] END
         FROM unnest($1::uuid[]) id",
    )
    .bind(&nodes)
    .bind(hidden)
    .bind(viewer)
    .bind(json!({"limits":{"cpu_millis":500,"ram_mib":512,"scratch_mib":8},"gpu_uuids":[]}))
    .execute(&mut *conn)
    .await?;
    let first = crate::account_capacity::page(&mut conn, &app, viewer, None, true).await?;
    let cursor = serde_json::from_value(first["next"].clone())?;
    let second = crate::account_capacity::page(&mut conn, &app, viewer, Some(cursor), true).await?;
    assert_eq!(first["providers"].as_array().unwrap().len(), 50);
    assert_eq!(second["providers"].as_array().unwrap().len(), 2);
    assert_eq!(first["totals"], second["totals"]);
    assert_eq!(first["totals"]["online_cpu_millis"], 26_000);
    assert_eq!(first["totals"]["providers"], 52);
    assert_eq!(
        first["dispatch_profiles"]["runsc-cpu-v1"]["qualified"],
        true
    );
    assert_eq!(
        first["dispatch_profiles"]["runsc-nvidia-v1"]["qualified"],
        false
    );
    app.contribution_credits = false;
    let disabled = crate::account_capacity::page(&mut conn, &app, viewer, None, true).await?;
    assert_eq!(disabled["totals"]["providers"], 0);
    assert_eq!(
        disabled["dispatch_profiles"]["runsc-cpu-v1"]["funding_assets"],
        json!([])
    );
    drop(conn);
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn fractional_cpu_jobs_share_only_committed_earnings() -> Result<()> {
    run_exchange(Scenario::FractionalCredits).await
}

#[derive(Clone, Copy, PartialEq)]
enum Suspended {
    Provider,
    Consumer,
    Owner,
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schemas in DATABASE_URL"]
async fn account_suspension_fences_claim_renewal_and_reenable() -> Result<()> {
    for role in [Suspended::Provider, Suspended::Consumer, Suspended::Owner] {
        run_exchange(Scenario::Suspend(role)).await?;
    }
    Ok(())
}

pub(crate) async fn test_database() -> Result<(sqlx::PgPool, String, App, ed25519_dalek::SigningKey)>
{
    let url = std::env::var("DATABASE_URL")?;
    let primary = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await?;
    let schema = format!("exchange_{}", Uuid::new_v4().simple());
    primary
        .execute(format!("CREATE SCHEMA {schema}").as_str())
        .await?;
    let search = schema.clone();
    let pg = PgPoolOptions::new()
        .max_connections(8)
        .after_connect(move |conn, _| {
            let sql = format!("SET search_path TO {search}");
            Box::pin(async move {
                conn.execute(sql.as_str()).await?;
                Ok(())
            })
        })
        .connect(&url)
        .await?;
    sqlx::migrate!().run(&pg).await?;
    let publisher = generate_signing_key()?;
    let app = App {
        scheduler: Default::default(),
        oidc: None,
        payment: None,
        exchange_fixture: true,
        contribution_credits: false,
        gpu_results: false,
        owner_gpus: Default::default(),
        recovery_s: 180,
        pg: pg.clone(),
        signer: Arc::new(generate_signing_key()?),
        publisher: publisher.verifying_key(),
        dir: std::env::temp_dir(),
    };
    Ok((primary, schema, app, publisher))
}

#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    Credits,
    FractionalCredits,
    CashRisk,
    RejectedResult,
    ResultLoss(LossStage),
    ExpiredResultReport,
    ResultStorageReplay,
    ResultTicketScope,
    RetiredInputPeer,
    ScheduleAdmission,
    ScheduleBurst,
    Registration,
    ScheduleSubmission,
    ScheduleHistory,
    ScheduleControl,
    JobStatus,
    JobOverview,
    QueueExpiry,
    StatementHistory,
    MissedTaskCopy,
    UnqualifiedGpuInventory,
    ApprovedCapacity,
    IndependentClaims,
    LargeArrayClaims,
    ConfirmedRecovery,
    Suspend(Suspended),
}

#[derive(Clone, Copy, PartialEq)]
enum LossStage {
    Started,
    AwaitingDelivery,
    Accepted,
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn expired_result_reports_and_replays_never_reopen_pickup() -> Result<()> {
    run_exchange(Scenario::ExpiredResultReport).await?;
    run_exchange(Scenario::ResultStorageReplay).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn result_tickets_respect_shortened_retention_and_source_revocation() -> Result<()> {
    run_exchange(Scenario::ResultTicketScope).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn result_loss_releases_only_unaccepted_attempts_and_is_idempotent() -> Result<()> {
    for stage in [
        LossStage::Started,
        LossStage::AwaitingDelivery,
        LossStage::Accepted,
    ] {
        run_exchange(Scenario::ResultLoss(stage)).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn rejection_retries_acknowledge_only_the_stored_proof() -> Result<()> {
    run_exchange(Scenario::RejectedResult).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn node_retired_during_input_receipt_cannot_record_or_start() -> Result<()> {
    run_exchange(Scenario::RetiredInputPeer).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn schedule_writes_respect_live_deadlines_and_actual_overlap() -> Result<()> {
    run_exchange(Scenario::ScheduleAdmission).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn schedule_save_rolls_back_when_the_first_occurrence_elapses() -> Result<()> {
    run_exchange(Scenario::ScheduleSubmission).await
}

#[test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
fn schedule_history_bounds_responses_and_paginates_within_the_tenant() -> Result<()> {
    // This debug fixture calls Axum handlers directly while holding the
    // exchange state. Cron edits also parse a bundled timezone on this thread.
    std::thread::Builder::new()
        .stack_size(4 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(run_exchange(Scenario::ScheduleHistory))
        })?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn schedule_controls_reject_concurrent_and_delayed_changes() -> Result<()> {
    run_exchange(Scenario::ScheduleControl).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn job_status_pages_a_full_array_and_rejects_foreign_cursors() -> Result<()> {
    run_exchange(Scenario::JobStatus).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn job_overview_counts_the_account_and_matches_the_history_filters() -> Result<()> {
    run_exchange(Scenario::JobOverview).await
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn queue_expiry_skips_busy_tasks_without_blocking_schedules() -> Result<()> {
    run_exchange(Scenario::QueueExpiry).await
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn lease_expiry_orders_effective_deadlines_and_respects_renewals() -> Result<()> {
    let (primary, schema, app, _) = test_database().await?;
    let tenant = Uuid::new_v4();
    let node = Uuid::new_v4();
    let occurrence = Uuid::new_v4();
    let job = Uuid::new_v4();
    let pg = &app.pg;
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2)")
        .bind(tenant)
        .bind(tenant.to_string())
        .execute(pg)
        .await?;
    sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint) VALUES($1,$2,$3)")
        .bind(node)
        .bind(tenant)
        .bind(node.to_string())
        .execute(pg)
        .await?;
    sqlx::query(
        "INSERT INTO occurrences(id,scheduled_for,revision,status) VALUES($1,now(),1,'eligible')",
    )
    .bind(occurrence)
    .execute(pg)
    .await?;
    sqlx::query(
        "INSERT INTO jobs(id,tenant,occurrence,definition,deadline)
         VALUES($1,$2,$3,'{\"max_start_delay_s\":120,\"retries\":1}',now()+interval '1 hour')",
    )
    .bind(job)
    .bind(tenant)
    .bind(occurrence)
    .execute(pg)
    .await?;
    sqlx::query(
        "INSERT INTO tasks(id,job,shard,state,fence)
         SELECT gen_random_uuid(),$1,shard,'leased',1 FROM generate_series(0,132) AS shard",
    )
    .bind(job)
    .execute(pg)
    .await?;
    sqlx::query(
        "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until)
         SELECT gen_random_uuid(),$1,id,CASE WHEN shard=5 THEN 0 ELSE 1 END,'{}',
             CASE shard WHEN 2 THEN 'recovering' WHEN 3 THEN 'cancel_requested' ELSE 'started' END,
             now()+CASE WHEN shard=1 THEN interval '-1 hour' ELSE interval '1 hour' END,
             now()+CASE WHEN shard IN (1,6) THEN interval '1 hour'
                        ELSE (shard-300)*interval '1 second' END
         FROM tasks WHERE job=$2",
    )
    .bind(node)
    .bind(job)
    .execute(pg)
    .await?;

    let previous_deadline: UtcInstant = sqlx::query_scalar(
        "UPDATE attempts a SET recover_until=clock_timestamp()+interval '2 seconds'
         FROM tasks t WHERE t.job=$1 AND t.shard=4 AND t.id=a.task
         RETURNING a.recover_until",
    )
    .bind(job)
    .fetch_one(pg)
    .await?;
    let mut busy = pg.begin().await?;
    sqlx::query(
        "SELECT a.id FROM attempts a JOIN tasks t ON t.id=a.task
         WHERE t.job=$1 AND t.shard IN (0,4) FOR UPDATE OF a",
    )
    .bind(job)
    .execute(&mut *busy)
    .await?;
    let heartbeat = sqlx::query(
        "UPDATE attempts a SET recover_until=expires
         FROM tasks t WHERE t.job=$1 AND t.shard=4 AND t.id=a.task
           AND LEAST(a.expires,a.recover_until)>clock_timestamp()",
    )
    .bind(job)
    .execute(&mut *busy)
    .await?;
    assert_eq!(heartbeat.rows_affected(), 1);
    wait_past(&mut busy, previous_deadline).await?;
    let pending = || {
        sqlx::query_scalar::<_, i32>(
            "SELECT shard FROM tasks WHERE job=$1 AND state='leased' ORDER BY shard",
        )
        .bind(job)
        .fetch_all(pg)
    };
    let expire = || sqlx::query_scalar::<_, i32>("SELECT expire_disconnected()").fetch_one(pg);
    let limit = std::time::Duration::from_secs(5);
    assert_eq!(tokio::time::timeout(limit, expire()).await??, 128);
    assert_eq!(pending().await?, [0, 4, 5, 6, 132]);
    let confirmed: String = sqlx::query_scalar(
        "SELECT a.state FROM attempts a JOIN tasks t ON t.id=a.task WHERE t.job=$1 AND t.shard=2",
    )
    .bind(job)
    .fetch_one(pg)
    .await?;
    assert_eq!(confirmed, "terminated");
    busy.commit().await?;
    assert_eq!(expire().await?, 2);
    assert_eq!(pending().await?, [4, 5, 6]);
    assert_eq!(expire().await?, 0);
    let (events, unique): (i64, i64) = sqlx::query_as(
        "SELECT count(*),count(DISTINCT entity) FROM outbox WHERE kind='attempt.fenced'",
    )
    .fetch_one(pg)
    .await?;
    assert_eq!((events, unique), (130, 130));
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn statement_history_preserves_order_and_account_visibility() -> Result<()> {
    run_exchange(Scenario::StatementHistory).await
}

#[tokio::test]
#[ignore = "requires PostgreSQL DATABASE_URL"]
async fn missed_task_copy_is_scoped_stable_and_excludes_verified_work() -> Result<()> {
    run_exchange(Scenario::MissedTaskCopy).await
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn pending_cash_risk_fences_reservation_and_launch() -> Result<()> {
    run_exchange(Scenario::CashRisk).await
}

async fn check_capacity_gate(
    app: &App,
    owner: Uuid,
    a: Uuid,
    b: Uuid,
    keys: &std::collections::HashMap<Uuid, ed25519_dalek::SigningKey>,
    mut poll: Poll,
) -> Result<()> {
    use axum::{Extension, Json, extract::State};
    use compute_protocol::capacity::{DetectedGpu, GpuKind, PURPOSE, Report};
    let peer = |node: Uuid| crate::api::Peer::fixture(node.to_string());
    let access = crate::api::node(app, peer(a))
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    poll.policy.concurrency = 2;
    let clone_poll =
        || -> Result<Poll> { Ok(serde_json::from_value(serde_json::to_value(&poll)?)?) };
    assert!(
        db::claim(app, &access, clone_poll()?, None)
            .await?
            .is_none()
    );
    let gpu = "GPU-75e54073-d8fa-4b2e-9242-b6b43a47e211".to_owned();
    let mut report = Report {
        node: a,
        nonce: Uuid::nil(),
        boot: Uuid::new_v4(),
        arch: poll.capacity.arch.clone(),
        host_fingerprint: "a".repeat(64),
        offered: poll.capacity.limits.clone(),
        detected: poll.capacity.limits.clone(),
        selected_gpus: vec![gpu.clone()],
        detected_gpus: vec![DetectedGpu {
            uuid: gpu,
            model: "Synthetic GPU".into(),
            vram_bytes: 16 * 1024 * 1024 * 1024,
            kind: GpuKind::Whole,
        }],
    };
    for (node, mismatch, different_host) in [
        (a, true, false),
        (a, false, false),
        (b, false, false),
        (b, false, true),
    ] {
        report.host_fingerprint = if different_host { "b" } else { "a" }.repeat(64);
        report.node = node;
        report.offered.cpu_millis = if mismatch {
            32_000
        } else {
            poll.capacity.limits.cpu_millis
        };
        let Json(challenge) =
            crate::provider_capacity::challenge(State(app.clone()), Extension(peer(node)))
                .await
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        report.nonce = challenge.nonce;
        let proof = sign(&keys[&node], PURPOSE, &report)?;
        let authenticated = || Extension(peer(node));
        let invalid = sign(&keys[&if node == a { b } else { a }], PURPOSE, &report)?;
        assert!(
            crate::provider_capacity::submit(State(app.clone()), authenticated(), Json(invalid))
                .await
                .is_err()
        );
        let _ = crate::provider_capacity::submit(
            State(app.clone()),
            authenticated(),
            Json(proof.clone()),
        )
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        assert!(
            crate::provider_capacity::submit(State(app.clone()), authenticated(), Json(proof))
                .await
                .is_err()
        );
        let mut approve = app.pg.begin().await?;
        let result =
            crate::provider_capacity::approve(&mut approve, node, report.nonce, owner).await;
        if mismatch || node == b {
            assert!(result.is_err());
            approve.rollback().await?;
        } else {
            result.map_err(|e| anyhow::anyhow!("{e:?}"))?;
            approve.commit().await?;
        }
    }
    let state: String =
        sqlx::query_scalar("SELECT gpu_review_state FROM node_capacity_review WHERE node=$1")
            .bind(b)
            .fetch_one(&app.pg)
            .await?;
    assert_eq!(state, "duplicate_device");
    let mut idle = clone_poll()?;
    idle.policy.organizations.clear();
    assert!(db::claim(app, &access, idle, None).await?.is_none());
    let offered: bool = sqlx::query_scalar(
        "SELECT cardinality(offer_pools)>0 AND offer_assets=ARRAY['owner'] FROM nodes WHERE id=$1",
    )
    .bind(a)
    .fetch_one(&app.pg)
    .await?;
    assert!(offered);

    let qualified_offer: (serde_json::Value, serde_json::Value, UtcInstant) = sqlx::query_as(
        "SELECT inventory, reported_policy, capacity_reported_at FROM nodes WHERE id=$1",
    )
    .bind(a)
    .fetch_one(&app.pg)
    .await?;
    assert!(db::close_admission(app, &access, AdmissionBlock::RuntimeUnavailable).await?);
    let inventory_preserved: bool = sqlx::query_scalar(
        "SELECT inventory=$2 AND reported_policy=$3 AND capacity_reported_at=$4 FROM nodes WHERE id=$1
         AND cardinality(offer_accounts)=0 AND cardinality(offer_assets)=0 AND cardinality(offer_pools)=0
         AND admission_block='runtime_unavailable' AND admission_block_at>=capacity_reported_at",
    )
    .bind(a)
    .bind(qualified_offer.0)
    .bind(qualified_offer.1)
    .bind(qualified_offer.2)
    .fetch_one(&app.pg)
    .await?;
    assert!(inventory_preserved);
    // The idle fixture above excluded all job owners. Restore the prior owner
    // scope without refreshing the capacity or admission timestamps.
    sqlx::query("UPDATE nodes SET reported_policy=$2 WHERE id=$1")
        .bind(a)
        .bind(sqlx::types::Json(&poll.policy))
        .execute(&app.pg)
        .await?;
    let mut connection = app.pg.acquire().await?;
    for (account, pool, expected) in [
        (owner, "private", true),
        (owner, "another-pool", false),
        (Uuid::new_v4(), "private", false),
    ] {
        assert_eq!(
            crate::account_capacity::owned_runtime_outage(&mut connection, account, pool)
                .await?
                .is_some(),
            expected,
        );
    }
    let (job_id, definition): (Uuid, sqlx::types::Json<JobDef>) = sqlx::query_as(
        "SELECT id,definition FROM jobs WHERE tenant=$1 ORDER BY created,id LIMIT 1",
    )
    .bind(owner)
    .fetch_one(&mut *connection)
    .await?;
    let headers = consumer_headers(app, owner).await?;
    let quote = crate::api::quote(State(app.clone()), headers.clone(), Json(definition.0))
        .await
        .map_err(|error| anyhow::anyhow!("owner quote failed: {error:?}"))?;
    assert_eq!(quote.0["pool_fit"]["status"], "owned_runtime_unavailable");
    let read_job = || async {
        crate::api::status(
            State(app.clone()),
            headers.clone(),
            axum::extract::Path(job_id),
            axum::extract::Query(crate::api::JobTasksQuery::default()),
        )
        .await
        .map(|response| response.0)
        .map_err(|error| anyhow::anyhow!("owner job status failed: {error:?}"))
    };
    let job = read_job().await?;
    assert_eq!(
        job["detail"]["queue_capacity"]["status"],
        "owned_runtime_unavailable"
    );
    assert_eq!(job["tasks"][0]["state"], "queued");
    sqlx::query("UPDATE nodes SET admission_block_at=now()-interval '31 seconds' WHERE id=$1")
        .bind(a)
        .execute(&mut *connection)
        .await?;
    assert!(
        crate::account_capacity::owned_runtime_outage(&mut connection, owner, "private")
            .await?
            .is_none()
    );
    assert!(read_job().await?["detail"].get("queue_capacity").is_none());
    drop(connection);
    let mut blocked = clone_poll()?;
    blocked.policy.paused = true;
    assert!(
        db::claim(app, &access, blocked, Some(AdmissionBlock::LowDisk))
            .await?
            .is_none()
    );
    let withdrawn: bool = sqlx::query_scalar(
        "SELECT cardinality(offer_accounts)=0 AND cardinality(offer_pools)=0
            AND cardinality(offer_assets)=0 FROM nodes WHERE id=$1",
    )
    .bind(a)
    .fetch_one(&app.pg)
    .await?;
    assert!(withdrawn);
    check_low_disk_fleet(app, owner, a).await?;

    let (one, two) = tokio::try_join!(
        db::claim(app, &access, clone_poll()?, None),
        db::claim(app, &access, clone_poll()?, None)
    )?;
    let dispatch = match (one, two) {
        (Some(dispatch), None) | (None, Some(dispatch)) => dispatch,
        _ => anyhow::bail!("exactly one transaction may reserve the host’s CPU capacity"),
    };
    let manifest: Manifest = verify(&app.signer.verifying_key(), "dispatch", &dispatch.manifest)?;
    assert_eq!(manifest.tenant, owner);
    let restored: bool = sqlx::query_scalar(
        "SELECT admission_block IS NULL AND offer_assets=ARRAY['owner']
            AND reported_policy->'paused'='false'::jsonb FROM nodes WHERE id=$1",
    )
    .bind(a)
    .fetch_one(&app.pg)
    .await?;
    assert!(restored);
    sqlx::query(
        "UPDATE node_capacity_reports SET reported_at=now()-interval '16 minutes' WHERE node=$1",
    )
    .bind(a)
    .execute(&app.pg)
    .await?;
    assert!(
        db::authorized_attempt(app, &access, manifest.attempt, true)
            .await
            .is_err()
    );
    sqlx::query("UPDATE node_capacity_reports SET reported_at=now() WHERE node=$1")
        .bind(a)
        .execute(&app.pg)
        .await?;
    assert_eq!(
        db::authorized_attempt(app, &access, manifest.attempt, true)
            .await?
            .attempt,
        manifest.attempt
    );
    Ok(())
}

async fn check_low_disk_fleet(app: &App, admin: Uuid, node: Uuid) -> Result<()> {
    use axum::{
        Json,
        extract::{Query, State},
        http::{HeaderMap, StatusCode, header::COOKIE},
        response::IntoResponse,
    };
    use serde_json::Value;
    let read = |headers| async move {
        let page = serde_json::from_value(json!({"id":node, "state":"restricted"}))?;
        crate::console_admin::capacity(State(app.clone()), headers, Query(page))
            .await
            .map_err(|err| {
                anyhow::anyhow!("fleet snapshot failed: {:?}", err.into_response().status())
            })
    };
    let denied = crate::console_admin::capacity(
        State(app.clone()),
        HeaderMap::from_iter([("x-compute-console".parse()?, "1".parse()?)]),
        Query(serde_json::from_value(json!({"id":node}))?),
    )
    .await;
    assert_eq!(
        denied
            .err()
            .context("anonymous fleet unexpectedly allowed")?
            .into_response()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let cookie = digest(Uuid::new_v4().as_bytes());
    sqlx::query(
        "INSERT INTO console_passwords(account,verifier,scope) VALUES($1,'fixture-only','admin')",
    )
    .bind(admin)
    .execute(&app.pg)
    .await?;
    sqlx::query(
        "INSERT INTO console_sessions(digest,password_account,account,scope,expires)
         VALUES($1,$2,$2,'admin',now()+interval '5 minutes')",
    )
    .bind(digest(cookie.as_bytes()))
    .bind(admin)
    .execute(&app.pg)
    .await?;
    let browser = HeaderMap::from_iter([
        (COOKIE, format!("__Host-pool-console={cookie}").parse()?),
        ("sec-fetch-site".parse()?, "same-origin".parse()?),
        ("x-compute-console".parse()?, "1".parse()?),
    ]);
    let Json(snapshot): Json<Value> = read(browser.clone()).await?;
    assert_eq!(snapshot["records"][0]["fleet_state"], "low_disk");
    assert_eq!(snapshot["records"][0]["online"], true);
    assert_eq!(snapshot["summary"]["unreserved"]["providers"], 0);

    // A fresh admission update can outlive the last capacity measurement.
    sqlx::query(
        "UPDATE nodes SET capacity_reported_at=now()-interval '31 seconds', last_seen=now()
         WHERE id=$1",
    )
    .bind(node)
    .execute(&app.pg)
    .await?;
    let Json(snapshot) = read(browser.clone()).await?;
    assert_eq!(snapshot["records"][0]["fleet_state"], "low_disk");
    // Recent peer contact alone must not keep an old disk diagnosis current.
    sqlx::query("UPDATE nodes SET admission_block_at=now()-interval '31 seconds' WHERE id=$1")
        .bind(node)
        .execute(&app.pg)
        .await?;
    let Json(snapshot) = read(browser).await?;
    assert_eq!(snapshot["records"][0]["fleet_state"], "stale_offer");
    assert_eq!(snapshot["records"][0]["online"], true);
    Ok(())
}

// Keep the large shared fixture off the test thread stack in debug builds.
fn run_exchange(scenario: Scenario) -> std::pin::Pin<Box<impl Future<Output = Result<()>>>> {
    Box::pin(exchange_scenario(scenario))
}

async fn exchange_scenario(scenario: Scenario) -> Result<()> {
    let suspension = match scenario {
        Scenario::Suspend(role) => Some(role),
        _ => None,
    };
    let accumulated = scenario == Scenario::FractionalCredits;
    let (primary, schema, mut app, publisher) = test_database().await?;
    if scenario == Scenario::CashRisk {
        app.payment = Some(Arc::new(crate::payments::TestPaymentProvider::default()));
    }
    let pg = app.pg.clone();
    let customer = Uuid::new_v4();
    let owner_job = suspension == Some(Suspended::Owner)
        || matches!(
            scenario,
            Scenario::ApprovedCapacity | Scenario::IndependentClaims | Scenario::LargeArrayClaims
        );
    let provider = if owner_job { customer } else { Uuid::new_v4() };
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    for id in BTreeSet::from([customer, provider]) {
        sqlx::query("INSERT INTO accounts VALUES($1,$2,false)")
            .bind(id)
            .bind(id.to_string())
            .execute(&pg)
            .await?;
        sqlx::query("INSERT INTO pool_members VALUES($1,'private')")
            .bind(id)
            .execute(&pg)
            .await?;
    }
    let keys = [a, b]
        .map(|id| (id, generate_signing_key().expect("test signing key")))
        .into_iter()
        .collect::<std::collections::HashMap<_, _>>();
    for id in [a, b] {
        sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint,execution_key) VALUES($1,$2,$3,$4)")
            .bind(id)
            .bind(provider)
            .bind(id.to_string())
            .bind(hex::encode(keys[&id].verifying_key().to_bytes()))
            .execute(&pg)
            .await?;
    }
    let mut tx = pg.begin().await?;
    let op = Uuid::new_v4();
    billing::fund(&mut tx, customer, 122, op).await?;
    billing::fund(&mut tx, customer, 122, op).await?;
    tx.commit().await?;
    let consumer_key = generate_signing_key()?;
    let consumer_public = hex::encode(consumer_key.verifying_key().to_bytes());
    let sha = digest(b"x");
    let recipient = "age137accmw8f6r4u2zll68n83g94gvs9zq577dpfd4shh976n0r43usyufz29".to_owned();
    sqlx::query("INSERT INTO artifacts(tenant,sha,bytes,peer,recipient) VALUES($1,$2,1,$3,$4)")
        .bind(customer)
        .bind(&sha)
        .bind(json!({"id":consumer_public,"direct":[]}))
        .bind(&recipient)
        .execute(&pg)
        .await?;
    let r = Resources {
        cpu_millis: 1000,
        ram_mib: 256,
        scratch_mib: 8,
        gpus: 0,
    };
    let img = format!("pool/stats@sha256:{}", "b".repeat(64));
    let template = Template {
        kind: Kind::LineStats,
        version: 1,
        image: img.clone(),
        publisher: "qualify".into(),
        sbom_sha256: sha.clone(),
        provenance_sha256: sha.clone(),
        license: "Apache-2.0".into(),
        max: r.clone(),
        timeout_s: 120,
        output_bytes: 1024,
    };
    let review = sign(&publisher, "catalog", &template)?;
    sqlx::query("INSERT INTO catalog VALUES('line-stats',1,$1,false)")
        .bind(serde_json::to_value(review)?)
        .execute(&pg)
        .await?;
    let asset = if owner_job {
        "owner"
    } else if scenario == Scenario::CashRisk {
        "purchased-usd"
    } else {
        "contribution"
    };
    let rate = i64::from(!owner_job);
    let quote = Quote {
        hardware_class: None,
        gpu_board: None,
        gpu_overflow: None,
        asset: asset.into(),
        meter: if accumulated { "cpu-v2" } else { "cpu-v1" }.into(),
        cpu_rate: rate,
        gpu_rate: 0,
        budget: 122,
    };
    let shard = Shard {
        input_sha256: sha.clone(),
        parameters: Parameters::LineStats {},
    };
    let mut job = JobDef {
        version: 1,
        confidentiality: Confidentiality::RecipientEncrypted,
        execution_assurance: ExecutionAssurance::VerifiedResult,
        template: "line-stats".into(),
        template_version: 1,
        tasks: vec![shard.clone(), shard],
        concurrency: 2,
        retries: u8::from(matches!(scenario, Scenario::ResultLoss(_))),
        timeout_s: 120,
        max_start_delay_s: 120,
        resources: r.clone(),
        gpu_vram_mib: None,
        pool: "private".into(),
        isolation: "runsc-cpu-v1".into(),
        quote,
        max_output_bytes: 1024,
    };
    let mut tx = pg.begin().await?;
    if matches!(
        scenario,
        Scenario::ScheduleAdmission
            | Scenario::ScheduleBurst
            | Scenario::ScheduleSubmission
            | Scenario::ScheduleHistory
            | Scenario::ScheduleControl
            | Scenario::QueueExpiry
            | Scenario::MissedTaskCopy
    ) {
        job.quote.meter = "cpu-v3".into();
        job.quote.budget = CREDIT;
    }
    if scenario == Scenario::LargeArrayClaims {
        job.tasks.resize(10_000, job.tasks[0].clone());
        job.tasks[9_999].input_sha256 = digest(b"last shard");
        sqlx::query(
            "INSERT INTO artifacts(tenant,sha,bytes,peer,recipient)
             SELECT tenant,$3,$4,peer,recipient FROM artifacts WHERE tenant=$1 AND sha=$2",
        )
        .bind(customer)
        .bind(&sha)
        .bind(&job.tasks[9_999].input_sha256)
        .bind(b"last shard".len() as i64)
        .execute(&mut *tx)
        .await?;
        db::approved(&mut tx, &app, customer, &job).await?;
        db::inputs(&mut tx, customer, &job).await?;
    }
    let first_job = db::materialize(
        &mut tx,
        customer,
        &job,
        None,
        UtcInstant::now(),
        1,
        "eligible",
    )
    .await?
    .context("expected immediate job")?;
    tx.commit().await?;
    if matches!(
        scenario,
        Scenario::ScheduleAdmission
            | Scenario::ScheduleBurst
            | Scenario::ScheduleSubmission
            | Scenario::ScheduleHistory
            | Scenario::ScheduleControl
            | Scenario::JobStatus
            | Scenario::JobOverview
            | Scenario::QueueExpiry
            | Scenario::StatementHistory
            | Scenario::MissedTaskCopy
    ) {
        match scenario {
            Scenario::ScheduleBurst => check_burst(&app, customer, job).await?,
            Scenario::ScheduleAdmission => check_schedule_admission(&app, customer, job).await?,
            Scenario::ScheduleSubmission => check_schedule_submission(&app, customer, job).await?,
            Scenario::ScheduleControl => {
                check_schedule_control(&app, customer, provider, job).await?
            }
            Scenario::JobStatus => {
                check_job_status(&app, customer, provider, first_job, a, job).await?
            }
            Scenario::JobOverview => {
                check_job_overview(&app, customer, provider, first_job, a, job).await?
            }
            Scenario::QueueExpiry => check_queue_expiry(&app, customer, first_job, job).await?,
            Scenario::StatementHistory => {
                check_statement_history(&app, customer, provider, first_job, a, job).await?
            }
            Scenario::MissedTaskCopy => {
                check_missed_task_copy(&app, customer, provider, a, job).await?
            }
            _ => Box::pin(check_schedule_history(&app, customer, provider, job)).await?,
        }
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    let policy = Policy {
        revision: 1,
        owner: provider,
        organizations: BTreeSet::from([customer]),
        pools: BTreeSet::from(["private".into()]),
        templates: BTreeSet::from(["line-stats/1".into()]),
        images: BTreeSet::from([img]),
        profiles: BTreeSet::from(["runsc-cpu-v1".into()]),
        gpu_uuids: BTreeSet::new(),
        limits: r.clone(),
        concurrency: 1,
        max_seconds: 120,
        timezone: "UTC".into(),
        windows: vec![Window {
            weekdays: (1..=7).collect(),
            start: "00:00:00".parse()?,
            end: "00:00:00".parse()?,
            clip: None,
        }],
        date_exceptions: Vec::new(),
        finish_before_close: false,
        assets: BTreeSet::from([asset.into()]),
        paid_gpu_results: false,
        paid_cpu_meter: if scenario == Scenario::Registration {
            PaidCpuMeter::JobMinimum
        } else if accumulated {
            PaidCpuMeter::Accumulated
        } else {
            PaidCpuMeter::PerAttempt
        },
        min_cpu_rate: rate,
        min_gpu_rate: 0,
        asset_rate_floors: None,
        paused: false,
    };
    let poll = || Poll {
        protocol: compute_protocol::PROTOCOL,
        policy: policy.clone(),
        capacity: Capacity {
            arch: "aarch64".into(),
            limits: r.clone(),
            gpu_uuids: vec![],
            gpu_free_mib: Default::default(),
            profiles: vec!["runsc-cpu-v1".into()],
        },
    };
    if scenario == Scenario::Registration {
        Box::pin(check_registration(
            &app,
            provider,
            customer,
            [a, b],
            &keys,
            poll,
        ))
        .await?;
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    if scenario == Scenario::ConfirmedRecovery {
        let claim = claim_for_node(&app, a, poll())
            .await?
            .context("missing claim")?;
        let manifest: Manifest = verify(&app.signer.verifying_key(), "dispatch", &claim.manifest)?;
        authorized_attempt(&pg, a, manifest.attempt, true).await?;
        let lease = || {
            sqlx::query_as::<_, (String, UtcInstant)>(
                "SELECT state,recover_until FROM attempts WHERE id=$1",
            )
            .bind(manifest.attempt)
            .fetch_one(&pg)
        };
        let (phase, deadline) = lease().await?;
        assert_eq!(phase, "started");
        let stop = |key: &ed25519_dalek::SigningKey| {
            sign(
                key,
                "supervisor-terminated-v1",
                &TerminationRecord::for_manifest(&manifest)?,
            )
        };
        let report = |proof| {
            api::terminated(
                State(app.clone()),
                Extension(api::Peer::fixture(a.to_string())),
                axum::extract::Path(manifest.attempt),
                axum::Json(proof),
            )
        };
        assert!(report(stop(&keys[&b])?).await.is_err());
        db::tick(&app).await?;
        assert_eq!(lease().await?, ("started".into(), deadline));

        let proof = stop(&keys[&a])?;
        assert!(report(proof.clone()).await.is_ok());
        let (phase, closed_at) = lease().await?;
        assert_eq!(phase, "recovering");
        assert!(closed_at < deadline);
        assert!(report(proof).await.is_ok());
        assert_eq!(lease().await?, ("recovering".into(), closed_at));

        tokio::try_join!(db::tick(&app), db::tick(&app))?;
        assert_eq!(lease().await?, ("terminated".into(), closed_at));
        let (state, fence, relocations, avoid_node): (String, i64, i32, Uuid) =
            sqlx::query_as("SELECT state,fence,relocations,avoid_node FROM tasks WHERE id=$1")
                .bind(manifest.task)
                .fetch_one(&pg)
                .await?;
        assert_eq!(
            (state.as_str(), fence, relocations, avoid_node),
            ("queued", manifest.fence + 1, 1, a)
        );
        let released: (String, i64) =
            sqlx::query_as("SELECT state,charged FROM holds WHERE attempt=$1")
                .bind(manifest.attempt)
                .fetch_one(&pg)
                .await?;
        assert_eq!(released, ("released".into(), 0));
        let events: Vec<String> = sqlx::query_scalar(
            "SELECT kind FROM outbox WHERE entity=$1
             AND kind IN ('attempt.termination_confirmed','attempt.fenced') ORDER BY kind",
        )
        .bind(manifest.attempt)
        .fetch_all(&pg)
        .await?;
        assert_eq!(events, ["attempt.fenced", "attempt.termination_confirmed"]);
        assert!(
            authorized_attempt(&pg, a, manifest.attempt, true)
                .await
                .is_err()
        );
        let retry = claim_for_node(&app, b, poll())
            .await?
            .context("missing relocated claim")?;
        let retry: Manifest = verify(&app.signer.verifying_key(), "dispatch", &retry.manifest)?;
        assert_eq!(
            (retry.node, retry.task, retry.job),
            (b, manifest.task, first_job)
        );
        assert!(retry.fence > fence);
        assert!(UtcInstant::now() < deadline);

        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    if scenario == Scenario::LargeArrayClaims {
        sqlx::query("UPDATE tasks SET state='accepted' WHERE job=$1 AND shard<9998")
            .bind(first_job)
            .execute(&pg)
            .await?;
        sqlx::query(
            "UPDATE jobs SET definition=jsonb_set(definition,'{tasks,9998,input_sha256}',to_jsonb('invalid'::text))
             WHERE id=$1",
        )
        .bind(first_job)
        .execute(&pg)
        .await?;
        assert!(claim_for_node(&app, a, poll()).await?.is_none());
        sqlx::query("UPDATE jobs SET definition=jsonb_set(definition,'{tasks}','{}') WHERE id=$1")
            .bind(first_job)
            .execute(&pg)
            .await?;
        assert!(claim_for_node(&app, a, poll()).await?.is_none());
        sqlx::query("UPDATE jobs SET definition=$2 WHERE id=$1")
            .bind(first_job)
            .bind(sqlx::types::Json(&job))
            .execute(&pg)
            .await?;
        // A busy shard must not block the entire array or expose its input to
        // a different task. After releasing the lock it must still be claimable.
        let mut busy = pg.begin().await?;
        sqlx::query("SELECT id FROM tasks WHERE job=$1 AND shard=9998 FOR UPDATE")
            .bind(first_job)
            .fetch_one(&mut *busy)
            .await?;
        let first = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            claim_for_node(&app, a, poll()),
        )
        .await??;
        busy.rollback().await?;
        let second = claim_for_node(&app, b, poll()).await?;
        let key = app.signer.verifying_key();
        let mut dispatched = Vec::new();
        for (claim, node) in [(first, a), (second, b)] {
            let claim = claim.context("missing late-array claim")?;
            let manifest: Manifest = verify(&key, "dispatch", &claim.manifest)?;
            assert_eq!((manifest.job, manifest.node), (first_job, node));
            let index: i32 = sqlx::query_scalar("SELECT shard FROM tasks WHERE id=$1")
                .bind(manifest.task)
                .fetch_one(&pg)
                .await?;
            assert_eq!(manifest.shard, job.tasks[index as usize]);
            dispatched.push(index);
        }
        assert_eq!(dispatched, [9_999, 9_998]);
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    if scenario == Scenario::IndependentClaims {
        let next_template = Template {
            version: 2,
            ..template
        };
        let review = sign(&publisher, "catalog", &next_template)?;
        sqlx::query("INSERT INTO catalog VALUES('line-stats',2,$1,false)")
            .bind(serde_json::to_value(review)?)
            .execute(&pg)
            .await?;
        let mut second = job.clone();
        second.template_version = 2;
        let mut tx = pg.begin().await?;
        let mut locked_jobs = Vec::new();
        for _ in 0..64 {
            let id = db::materialize(
                &mut tx,
                customer,
                &job,
                None,
                UtcInstant::now(),
                1,
                "eligible",
            )
            .await?
            .context("expected older queued job")?;
            locked_jobs.push(id);
        }
        sqlx::query("UPDATE jobs SET created=now()-interval '1 minute' WHERE id=ANY($1)")
            .bind(&locked_jobs)
            .execute(&mut *tx)
            .await?;
        let second_job = db::materialize(
            &mut tx,
            customer,
            &second,
            None,
            UtcInstant::now(),
            1,
            "eligible",
        )
        .await?
        .context("expected second immediate job")?;
        tx.commit().await?;

        // The first claim already owns the first job row when it waits on the
        // catalog. The second worker must still be able to dispatch version 2.
        let mut gate = pg.begin().await?;
        let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *gate)
            .await?;
        sqlx::query("SELECT name FROM catalog WHERE name='line-stats' AND version=1 FOR UPDATE")
            .execute(&mut *gate)
            .await?;
        // Locked rows also must not use up the per-poll scan limit.
        sqlx::query("SELECT id FROM jobs WHERE id=ANY($1) FOR UPDATE")
            .bind(&locked_jobs)
            .fetch_all(&mut *gate)
            .await?;
        let app_for_first = app.clone();
        let first_poll = poll();
        let first =
            tokio::spawn(async move { claim_for_node(&app_for_first, a, first_poll).await });
        let limit = std::time::Duration::from_secs(5);
        let other = async {
            loop {
                let blocked: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT FROM pg_stat_activity
                     WHERE datname=current_database() AND $1=ANY(pg_blocking_pids(pid)))",
                )
                .bind(blocker)
                .fetch_one(&pg)
                .await?;
                if blocked {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let mut second_poll = poll();
            second_poll.policy.templates.insert("line-stats/2".into());
            claim_for_node(&app, b, second_poll).await
        };
        let other = tokio::time::timeout(limit, other).await;
        gate.rollback().await?;
        let original = tokio::time::timeout(limit, first).await???;
        let original = original.context("first worker did not dispatch")?;
        let independent = other??.context("first worker blocked the second job")?;
        let key = app.signer.verifying_key();
        let original: Manifest = verify(&key, "dispatch", &original.manifest)?;
        let independent: Manifest = verify(&key, "dispatch", &independent.manifest)?;
        assert_eq!((original.job, original.node), (first_job, a));
        assert_eq!((independent.job, independent.node), (second_job, b));
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    if scenario == Scenario::ApprovedCapacity {
        check_capacity_gate(&app, customer, a, b, &keys, poll()).await?;
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    if scenario == Scenario::UnqualifiedGpuInventory {
        let mut unsupported = poll();
        unsupported.capacity.profiles.push("runsc-nvidia-v1".into());
        unsupported.capacity.limits.gpus = 1;
        unsupported.capacity.gpu_uuids = vec!["GPU-00000000-0000-0000-0000-000000000001".into()];
        let error = claim_for_node(&app, a, unsupported)
            .await
            .err()
            .context("unqualified GPU provider claim was accepted")?;
        assert_eq!(error.to_string(), "unsupported provider inventory");
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM attempts")
                .fetch_one(&pg)
                .await?,
            0
        );
        assert!(claim_for_node(&app, a, poll()).await?.is_some());
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    if scenario == Scenario::CashRisk {
        check_cash_gates(&app, customer, provider, a, poll).await?;
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    if let Some(role) = suspension {
        let subject = if role == Suspended::Provider {
            provider
        } else {
            customer
        };
        let mut gate = pg.begin().await?;
        sqlx::query("UPDATE accounts SET disabled=true WHERE id=$1")
            .bind(subject)
            .execute(&mut *gate)
            .await?;
        // The independent coordinator still sees the old account snapshot.
        // A contended authorization must not create a grant, hold or evidence.
        let skipped = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            claim_for_node(&app, a, poll()),
        )
        .await??;
        assert!(skipped.is_none());
        for table in ["holds", "attempts", "attempt_evidence"] {
            assert_eq!(
                sqlx::query_scalar::<_, i64>(&format!("SELECT count(*) FROM {table}"))
                    .fetch_one(&pg)
                    .await?,
                0
            );
        }
        gate.rollback().await?;
        let grant = claim_before_suspension(&app, subject, a, poll()).await?;
        check_consumed_token(&app, customer, job.clone()).await?;
        let active: Manifest = verify(&app.signer.verifying_key(), "dispatch", &grant.manifest)?;
        authorized_attempt(&pg, a, active.attempt, true).await?;
        check_account_shutdown(&app, subject, &active, &keys[&a]).await?;
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    check_cancel_token_expiry(&app, customer).await?;
    // Historical metadata written before recipient validation.
    sqlx::query("UPDATE artifacts SET recipient=$1 WHERE tenant=$2 AND sha=$3")
        .bind(format!("age1{}", "a".repeat(58)))
        .bind(customer)
        .bind(&sha)
        .execute(&pg)
        .await?;
    assert!(claim_for_node(&app, a, poll()).await?.is_none());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM holds")
            .fetch_one(&pg)
            .await?,
        0
    );
    check_recipient_registration(&app, customer, &sha, &consumer_public, &recipient).await?;
    // Hold the exact account locks an idle check or authenticated read can
    // own while two agents race. Neither read should suppress dispatch.
    let mut readers = pg.begin().await?;
    sqlx::query("SELECT id FROM accounts WHERE id=ANY($1) ORDER BY id FOR SHARE")
        .bind(&[customer, provider][..])
        .fetch_all(&mut *readers)
        .await?;
    let (x, y) = tokio::try_join!(
        claim_for_node(&app, a, poll()),
        claim_for_node(&app, b, poll())
    )?;
    readers.commit().await?;
    assert_eq!(usize::from(x.is_some()) + usize::from(y.is_some()), 1);
    let first: Manifest = verify(
        &app.signer.verifying_key(),
        "dispatch",
        &x.or(y).unwrap().manifest,
    )?;
    let spare = if first.node == a { b } else { a };
    if scenario == Scenario::RetiredInputPeer {
        check_retired_input_receipt(&app, &first, &consumer_key, &keys[&first.node]).await?;
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    assert!(claim_for_node(&app, spare, poll()).await?.is_none());
    assert!(
        authorized_attempt(&pg, first.node, first.attempt, true)
            .await
            .is_ok()
    );
    if scenario == Scenario::Credits {
        check_provider_reconnect_status(&app, &first).await?;
    }
    // The membership rows used for a reservation stay locked through commit.
    // An independent connection attempting removal must wait for that claim.
    let mut claim = pg.begin().await?;
    assert!(
        billing::authorize_reservation(&mut claim, &first, provider)
            .await?
            .is_err()
    );
    let mut withdrawal = pg.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='150ms'")
        .execute(&mut *withdrawal)
        .await?;
    let blocked = sqlx::query("DELETE FROM pool_members WHERE account=$1 AND pool='private'")
        .bind(provider)
        .execute(&mut *withdrawal)
        .await
        .unwrap_err();
    assert_eq!(
        blocked.as_database_error().unwrap().code().as_deref(),
        Some("55P03")
    );
    withdrawal.rollback().await?;
    claim.rollback().await?;

    sqlx::query("DELETE FROM pool_members WHERE account=$1 AND pool='private'")
        .bind(provider)
        .execute(&pg)
        .await?;
    sqlx::query("INSERT INTO pool_members VALUES($1,'private')")
        .bind(provider)
        .execute(&pg)
        .await?;
    let stopped: (String, String, i64) = sqlx::query_as(
        "SELECT a.state,h.state,h.charged FROM attempts a JOIN holds h ON h.attempt=a.id WHERE a.id=$1")
        .bind(first.attempt).fetch_one(&pg).await?;
    assert_eq!(stopped, ("cancel_requested".into(), "held".into(), 0));
    assert!(
        api::heartbeat(
            State(app.clone()),
            Extension(api::Peer::fixture(first.node.to_string())),
            axum::extract::Path(first.attempt)
        )
        .await
        .is_err()
    );
    assert!(
        authorized_attempt(&pg, first.node, first.attempt, false)
            .await
            .is_err()
    );
    sqlx::query("UPDATE attempts SET recover_until=$2 WHERE id=$1")
        .bind(first.attempt)
        .bind(UtcInstant::now() - Duration::seconds(1))
        .execute(&pg)
        .await?;
    db::tick(&app).await?;
    assert!(
        authorized_attempt(&pg, first.node, first.attempt, false)
            .await
            .is_err()
    );
    let second = claim_for_node(&app, spare, poll()).await?.unwrap();
    let m: Manifest = verify(&app.signer.verifying_key(), "dispatch", &second.manifest)?;
    assert_eq!(m.task, first.task);
    assert_ne!(m.attempt, first.attempt);
    assert!(m.fence > first.fence);
    if scenario == Scenario::Credits {
        check_fenced_output_replay(&app, &first, &m, &keys[&first.node]).await?;
    }
    let axum::Json(status) = api::status(
        axum::extract::State(app.clone()),
        consumer_headers(&app, customer).await?,
        axum::extract::Path(m.job),
        axum::extract::Query(api::JobTasksQuery::default()),
    )
    .await
    .map_err(|_| anyhow::anyhow!("job status rejected"))?;
    let task = &status["tasks"][0];
    assert_eq!(task["relocations"], 1);
    assert_eq!(task["previous_attempt_state"], "termination_unconfirmed");
    assert!(task["reconnect_until"].is_string());
    assert_eq!(task["started_at"], serde_json::Value::Null);
    let f = Finish {
        gpu: None,
        attempt: m.attempt,
        fence: m.fence,
        cpu_us: 5_500_000,
        boot_id: Uuid::new_v4(),
        cgroup: workload_name(m.node, m.attempt),
        output_sha256: sha.clone(),
        output_bytes: 400,
    };
    use crate::{api, peers};
    use axum::{Extension, Json, extract::State, http::HeaderMap};
    use compute_protocol::peer::Permit;
    let state = || State(app.clone());
    let peer = || Extension(api::Peer::fixture(m.node.to_string()));
    let stopped = TerminationRecord::for_manifest(&first)?;
    let terminate = |proof| {
        api::terminated(
            state(),
            Extension(api::Peer::fixture(first.node.to_string())),
            axum::extract::Path(first.attempt),
            Json(proof),
        )
    };
    assert!(
        terminate(sign(&app.signer, "supervisor-terminated-v1", &stopped)?)
            .await
            .is_err()
    );
    let mut wrong = stopped.clone();
    wrong.fence += 1;
    assert!(
        terminate(sign(
            &keys[&first.node],
            "supervisor-terminated-v1",
            &wrong
        )?)
        .await
        .is_err()
    );
    let receipt = sign(&keys[&first.node], "supervisor-terminated-v1", &stopped)?;
    for _ in 0..2 {
        let _ = terminate(receipt.clone())
            .await
            .map_err(|_| anyhow::anyhow!("fenced termination receipt rejected"))?;
    }
    let retained: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM attempt_evidence WHERE attempt=$1 AND kind='termination'",
    )
    .bind(first.attempt)
    .fetch_one(&pg)
    .await?;
    assert_eq!(retained, 1);

    let record = ExecutionRecord {
        manifest_sha256: digest(&serde_jcs::to_vec(&m)?),
        finish: f.clone(),
    };
    let purpose = "supervisor-execution-v1";
    if accumulated {
        check_lease_during_outbox_wait(
            &app,
            &m,
            "leased",
            authorized_attempt(&pg, m.node, m.attempt, true),
        )
        .await?;
    }
    authorized_attempt(&pg, m.node, m.attempt, true).await?;
    if accumulated {
        // Inject contention after PostgreSQL has evaluated the renewal UPDATE.
        // The fixture takes a lock only. It emits no synthetic audit event.
        sqlx::query(
            "CREATE FUNCTION wait_on_test_outbox() RETURNS trigger LANGUAGE plpgsql AS
            $$ BEGIN LOCK TABLE outbox IN ROW EXCLUSIVE MODE; RETURN NULL; END $$",
        )
        .execute(&pg)
        .await?;
        sqlx::query(
            "CREATE TRIGGER renewal_test_barrier AFTER UPDATE OF recover_until ON attempts
            FOR EACH ROW WHEN (NEW.recover_until > OLD.recover_until)
            EXECUTE FUNCTION wait_on_test_outbox()",
        )
        .execute(&pg)
        .await?;
        check_lease_during_outbox_wait(
            &app,
            &m,
            "started",
            api::heartbeat(state(), peer(), axum::extract::Path(m.attempt)),
        )
        .await?;
        sqlx::query("DROP TRIGGER renewal_test_barrier ON attempts")
            .execute(&pg)
            .await?;
        sqlx::query("DROP FUNCTION wait_on_test_outbox()")
            .execute(&pg)
            .await?;
    }
    // Use a synthetic elapsed interval for a deterministic billing-boundary test.
    let proof = sign(&keys[&m.node], purpose, &record)?;
    assert!(
        api::finish(
            state(),
            peer(),
            axum::http::HeaderMap::new(),
            Json(proof.clone())
        )
        .await
        .is_err()
    );
    sqlx::query(
        "UPDATE attempts SET started_at=clock_timestamp()-interval '6 seconds' WHERE id=$1",
    )
    .bind(m.attempt)
    .execute(&pg)
    .await?;
    if scenario == Scenario::ResultLoss(LossStage::Started) {
        check_result_loss(&app, &m, &record, &keys[&m.node], LossStage::Started).await?;
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    assert!(
        api::finish(
            state(),
            peer(),
            axum::http::HeaderMap::new(),
            Json(sign(&keys[&first.node], purpose, &record)?)
        )
        .await
        .is_err()
    );
    if accumulated {
        check_lease_during_outbox_wait(
            &app,
            &m,
            "started",
            api::finish(
                state(),
                peer(),
                axum::http::HeaderMap::new(),
                Json(proof.clone()),
            ),
        )
        .await?;
    }
    if matches!(
        scenario,
        Scenario::ExpiredResultReport | Scenario::ResultStorageReplay
    ) {
        check_result_storage_replay(&app, &m, &proof, scenario == Scenario::ExpiredResultReport)
            .await?;
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    let mut metadata = axum::http::HeaderMap::new();
    metadata.insert(RESULT_STORED_AT_HEADER, "00042".parse()?);
    assert!(
        api::finish(state(), peer(), metadata.clone(), Json(proof.clone()))
            .await
            .is_err()
    );

    let saved_ms = (UtcInstant::now() - Duration::seconds(2)).timestamp_millis();
    metadata.insert(RESULT_STORED_AT_HEADER, saved_ms.to_string().parse()?);
    let response = api::finish(state(), peer(), metadata, Json(proof.clone()))
        .await
        .map_err(|_| anyhow::anyhow!("valid proof rejected"))?;
    assert_eq!(response.0, json!({"available":true,"accepted":false}));
    assert_eq!(
        response.0,
        api::finish(
            state(),
            peer(),
            axum::http::HeaderMap::new(),
            Json(proof.clone())
        )
        .await
        .map_err(|_| anyhow::anyhow!("proof replay rejected"))?
        .0
    );
    let token = "e".repeat(64);
    sqlx::query("INSERT INTO tokens VALUES($1,$2,'consumer',now()+interval '1 hour',false)")
        .bind(digest(token.as_bytes()))
        .bind(customer)
        .execute(&pg)
        .await?;
    let transport = generate_signing_key()?;
    let mut headers = HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    let contract = peers::result_dispatch(state(), headers.clone(), axum::extract::Path(m.attempt))
        .await
        .map_err(|_| anyhow::anyhow!("signed result contract unavailable"))?
        .0;
    assert_eq!(
        verify::<Manifest>(&app.signer.verifying_key(), "dispatch", &contract)?,
        m
    );
    let other_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    sqlx::query("INSERT INTO tokens VALUES($1,$2,'consumer',now()+interval '1 hour',false)")
        .bind(digest(other_token.as_bytes()))
        .bind(provider)
        .execute(&pg)
        .await?;
    let mut foreign = HeaderMap::new();
    foreign.insert("authorization", format!("Bearer {other_token}").parse()?);
    assert!(
        peers::result_dispatch(state(), foreign, axum::extract::Path(m.attempt))
            .await
            .is_err()
    );
    let read = compute_protocol::peer::ResultRead {
        attempt: Some(m.attempt),
        tenant: customer,
        result_sha256: sha.clone(),
        receiver: hex::encode(transport.verifying_key().to_bytes()),
        expires: UtcInstant::now() + Duration::seconds(45),
        direct: if scenario == Scenario::ResultTicketScope {
            vec!["192.168.74.4:40044".parse()?]
        } else {
            Vec::new()
        },
    };
    let request = |k| -> Result<_> {
        Ok(Json(compute_protocol::peer::ResultRequest {
            attempt: Some(m.attempt),
            authorization: sign(k, "result-read", &read)?,
        }))
    };
    let digest_path = || axum::extract::Path(sha.clone());
    let pickup_visible = || async {
        let status = api::status(
            state(),
            headers.clone(),
            axum::extract::Path(m.job),
            axum::extract::Query(api::JobTasksQuery::default()),
        )
        .await
        .map_err(|_| anyhow::anyhow!("job status unavailable"))?;
        status.0["tasks"][0]["can_download"]
            .as_bool()
            .context("missing pickup eligibility")
    };
    let issue = |req| peers::result(state(), headers.clone(), digest_path(), req);
    if scenario == Scenario::ResultTicketScope {
        assert!(!pickup_visible().await?);
        assert!(issue(request(&consumer_key)?).await.is_err());
    }
    sqlx::query("UPDATE nodes SET peer=$1 WHERE id=$2")
        .bind(json!({"id":hex::encode(keys[&m.node].verifying_key().to_bytes()),"direct":[]}))
        .bind(m.node)
        .execute(&pg)
        .await?;
    if scenario == Scenario::ResultTicketScope {
        assert!(pickup_visible().await?);
        let mut public = read.clone();
        public.direct = vec!["192.0.2.4:40044".parse()?];
        let unauthorized = Json(compute_protocol::peer::ResultRequest {
            attempt: public.attempt,
            authorization: sign(&consumer_key, "result-read", &public)?,
        });
        assert!(issue(unauthorized).await.is_err());
        let old = issue(request(&consumer_key)?)
            .await
            .map_err(|_| anyhow::anyhow!("initial ticket rejected"))?;
        let replay = issue(request(&consumer_key)?)
            .await
            .map_err(|_| anyhow::anyhow!("result ticket replay rejected early"))?;
        assert_eq!(replay.0.ticket.permit.payload, old.0.ticket.permit.payload);
        let invitations = peers::result_rendezvous(state(), peer())
            .await
            .map_err(|_| anyhow::anyhow!("own result rendezvous unavailable"))?
            .0;
        assert_eq!(invitations.len(), 1);
        let invitation: compute_protocol::peer::ResultRendezvous = verify(
            &app.signer.verifying_key(),
            "result-rendezvous",
            &invitations[0],
        )?;
        assert_eq!(invitation.receiver.id, read.receiver);
        assert_eq!(invitation.receiver.direct, read.direct);
        assert_eq!(invitation.permit.payload, old.0.ticket.permit.payload);
        let foreign = Extension(api::Peer::fixture(
            if m.node == a { b } else { a }.to_string(),
        ));
        assert!(
            peers::result_rendezvous(state(), foreign)
                .await
                .map_err(|_| anyhow::anyhow!("other node could not check its own rendezvous"))?
                .0
                .is_empty()
        );
        let old: Permit = verify(
            &app.signer.verifying_key(),
            "peer-read",
            &old.0.ticket.permit,
        )?;
        let stored_at = old.expires - Duration::hours(72) - Duration::seconds(2);
        let mut metadata = HeaderMap::new();
        metadata.insert(
            RESULT_STORED_AT_HEADER,
            stored_at.timestamp_millis().to_string().parse()?,
        );
        let finish = api::finish(state(), peer(), metadata, Json(proof))
            .await
            .map_err(|_| anyhow::anyhow!("older storage report rejected"))?;
        assert_eq!(finish.0, json!({"available":true,"accepted":false}));
        assert!(issue(request(&consumer_key)?).await.is_err());

        let mut fresh = read.clone();
        fresh.expires -= Duration::seconds(1);
        let new_request = || -> Result<_> {
            Ok(Json(compute_protocol::peer::ResultRequest {
                attempt: fresh.attempt,
                authorization: sign(&consumer_key, "result-read", &fresh)?,
            }))
        };
        let new = issue(new_request()?)
            .await
            .map_err(|_| anyhow::anyhow!("fresh bounded ticket rejected"))?;
        let new: Permit = verify(
            &app.signer.verifying_key(),
            "peer-read",
            &new.0.ticket.permit,
        )?;
        assert_ne!(new.transfer, old.transfer);
        assert_eq!(
            new.expires.timestamp_millis(),
            stored_at.timestamp_millis() + 72 * 3_600_000
        );
        sqlx::query("UPDATE nodes SET revoked=true WHERE id=$1")
            .bind(m.node)
            .execute(&pg)
            .await?;
        assert!(!pickup_visible().await?);
        assert!(issue(new_request()?).await.is_err());
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    let (original_available, original_window, original_storage): (UtcInstant, UtcInstant, UtcInstant) =
        sqlx::query_as("SELECT result_available_at,result_until,result_storage_started_at FROM attempts WHERE id=$1")
            .bind(m.attempt)
            .fetch_one(&pg)
            .await?;
    assert_eq!(original_storage.timestamp_millis(), saved_ms);
    assert!(original_available > original_storage);
    assert_eq!(original_window, original_available + Duration::hours(24));
    // A finished attempt keeps its output and reservation when its provider misses heartbeats.
    sqlx::query(
        "UPDATE nodes SET last_seen=statement_timestamp()-interval '10 minutes' WHERE id=$1",
    )
    .bind(m.node)
    .execute(&pg)
    .await?;
    tokio::try_join!(db::tick(&app), db::tick(&app))?;
    let pickup: (String, String, String, i64, String) = sqlx::query_as(
        "SELECT a.state,t.state,h.state,t.fence,t.output_sha FROM attempts a
         JOIN tasks t ON t.id=a.task JOIN holds h ON h.attempt=a.id WHERE a.id=$1",
    )
    .bind(m.attempt)
    .fetch_one(&pg)
    .await?;
    assert_eq!(
        pickup,
        (
            "awaiting_delivery".into(),
            "awaiting_delivery".into(),
            "held".into(),
            m.fence,
            sha.clone(),
        )
    );
    let (aged_window, hard_limit): (UtcInstant, UtcInstant) = sqlx::query_as(
        "UPDATE attempts SET result_storage_started_at=statement_timestamp()-interval '60 hours',
         result_available_at=statement_timestamp()-interval '59 hours',
         result_until=statement_timestamp()+interval '2 hours' WHERE id=$1
         RETURNING result_until,result_storage_started_at+interval '72 hours'",
    )
    .bind(m.attempt)
    .fetch_one(&pg)
    .await?;
    assert!(
        peers::result(
            state(),
            headers.clone(),
            digest_path(),
            request(&transport)?
        )
        .await
        .is_err()
    );
    let pickup_deadline = || {
        sqlx::query_scalar::<_, UtcInstant>("SELECT result_until FROM attempts WHERE id=$1")
            .bind(m.attempt)
            .fetch_one(&pg)
    };
    assert_eq!(pickup_deadline().await?, aged_window);
    let (delivery, duplicate) = tokio::try_join!(
        issue(request(&consumer_key)?),
        issue(request(&consumer_key)?)
    )
    .map_err(|_| anyhow::anyhow!("ticket rejected"))?;
    let signed_permit = delivery.0.ticket.permit;
    assert_eq!(signed_permit.signature, duplicate.0.ticket.permit.signature);
    assert_eq!(pickup_deadline().await?, hard_limit);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM transfer_grants WHERE attempt=$1 AND kind='encrypted_result'"
        )
        .bind(m.attempt)
        .fetch_one(&pg)
        .await?,
        1
    );
    let shorter_window = hard_limit - Duration::hours(1);
    sqlx::query("UPDATE attempts SET result_until=$1 WHERE id=$2")
        .bind(shorter_window)
        .bind(m.attempt)
        .execute(&pg)
        .await?;
    let replayed = issue(request(&consumer_key)?)
        .await
        .map_err(|_| anyhow::anyhow!("ticket retry rejected"))?;
    assert_eq!(signed_permit.signature, replayed.0.ticket.permit.signature);
    assert_eq!(pickup_deadline().await?, shorter_window);
    sqlx::query("UPDATE attempts SET result_available_at=$1,result_until=$2,result_storage_started_at=$4 WHERE id=$3")
        .bind(original_available)
        .bind(original_window)
        .bind(m.attempt)
        .bind(original_storage)
        .execute(&pg)
        .await?;
    let permit: Permit = verify(&app.signer.verifying_key(), "peer-read", &signed_permit)?;
    assert!(permit.expires <= read.expires);
    use compute_protocol::peer::{RESULT_SEGMENT_RECEIVED, RESULT_SEGMENT_SENT, ResultSegment};
    let segment = ResultSegment {
        permit: permit.clone(),
        offset: 0,
        prefix_sha256: digest(b""),
        suffix_sha256: permit.sha256.clone(),
    };
    let transfer = compute_protocol::peer::TransferProof {
        permit: signed_permit,
        source: sign(&keys[&m.node], RESULT_SEGMENT_SENT, &segment)?,
        receipt: sign(&transport, RESULT_SEGMENT_RECEIVED, &segment)?,
    };
    let alternate_segment = ResultSegment {
        permit: permit.clone(),
        offset: permit.bytes,
        prefix_sha256: permit.sha256.clone(),
        suffix_sha256: digest(b""),
    };
    // Source admissions can arrive before any byte or after expiry on retry.
    let source_admission = |key| -> Result<compute_protocol::peer::SourceReport> {
        Ok(compute_protocol::peer::SourceReport {
            permit: transfer.permit.clone(),
            source: sign(key, "peer-admitted", &permit)?,
        })
    };
    let worker_identity = || Extension(crate::api::Peer::fixture(m.node.to_string()));
    assert!(
        peers::node_source(
            state(),
            worker_identity(),
            Json(source_admission(&transport)?)
        )
        .await
        .is_err()
    );
    assert!(
        peers::consumer_source(
            state(),
            headers.clone(),
            Json(source_admission(&keys[&m.node])?)
        )
        .await
        .is_err()
    );
    let admission_report = source_admission(&keys[&m.node])?;
    let submit_admission =
        || peers::node_source(state(), worker_identity(), Json(admission_report.clone()));
    let (Json(admission_ack), Json(duplicate_ack)) =
        tokio::try_join!(submit_admission(), submit_admission())
            .map_err(|_| anyhow::anyhow!("concurrent source admission rejected"))?;
    assert_eq!(admission_ack, duplicate_ack);
    assert_eq!(admission_ack.recorded, permit.transfer);
    assert_eq!(admission_ack.purpose, "peer-admitted");
    assert_eq!(
        admission_ack.signature,
        source_admission(&keys[&m.node])?.source.signature
    );
    let only_admission: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM transfer_admissions WHERE transfer=$1)
         AND NOT EXISTS(SELECT FROM transfer_receipts WHERE transfer=$1)
         AND NOT EXISTS(SELECT FROM transfer_source_reports WHERE transfer=$1)
         AND NOT EXISTS(SELECT FROM holds WHERE attempt=$2 AND state='settled')",
    )
    .bind(permit.transfer)
    .bind(m.attempt)
    .fetch_one(&pg)
    .await?;
    assert!(only_admission);
    let mut mixed = transfer.clone();
    mixed.receipt = sign(&transport, "received", &permit)?;
    assert!(
        peers::result_transfer(state(), headers.clone(), Json(mixed))
            .await
            .is_err()
    );
    let mut disagrees = transfer.clone();
    disagrees.receipt = sign(&transport, RESULT_SEGMENT_RECEIVED, &alternate_segment)?;
    assert!(
        peers::result_transfer(state(), headers.clone(), Json(disagrees))
            .await
            .is_err()
    );
    let only_source = compute_protocol::peer::SourceReport {
        permit: transfer.permit.clone(),
        source: transfer.source.clone(),
    };
    let (Json(source_ack), Json(paired_ack)) = tokio::try_join!(
        peers::node_source(state(), worker_identity(), Json(only_source)),
        peers::result_transfer(state(), headers.clone(), Json(transfer.clone())),
    )
    .map_err(|_| anyhow::anyhow!("matching concurrent transfer reports rejected"))?;
    assert_eq!(source_ack.recorded, permit.transfer);
    assert_eq!(paired_ack, json!({"recorded": permit.transfer}));
    let mut alternate = transfer.clone();
    alternate.source = sign(&keys[&m.node], RESULT_SEGMENT_SENT, &alternate_segment)?;
    alternate.receipt = sign(&transport, RESULT_SEGMENT_RECEIVED, &alternate_segment)?;
    assert!(
        peers::result_transfer(state(), headers.clone(), Json(alternate.clone()))
            .await
            .is_err()
    );
    let alternate_report = compute_protocol::peer::SourceReport {
        permit: alternate.permit,
        source: alternate.source,
    };
    assert!(
        peers::node_source(state(), worker_identity(), Json(alternate_report))
            .await
            .is_err()
    );
    let ack = |key| -> Result<peers::Ack> {
        Ok(peers::Ack {
            permit: transfer.permit.clone(),
            receipt: transfer.receipt.clone(),
            validation: sign(key, "validated-result", &permit)?,
        })
    };
    if let Scenario::ResultLoss(stage) = scenario {
        if stage == LossStage::Accepted {
            let accepted = peers::ack(state(), headers.clone(), Json(ack(&consumer_key)?))
                .await
                .map_err(|_| anyhow::anyhow!("initial settlement rejected"))?;
            assert_eq!(accepted.0, json!({"accepted":true}));
        }
        check_result_loss(&app, &m, &record, &keys[&m.node], stage).await?;
        let retry = peers::ack(state(), headers.clone(), Json(ack(&consumer_key)?)).await;
        if stage == LossStage::Accepted {
            assert_eq!(
                retry
                    .map_err(|_| anyhow::anyhow!("accepted receipt replay rejected"))?
                    .0,
                json!({"accepted":true})
            );
            assert!(issue(request(&consumer_key)?).await.is_err());
        } else {
            assert!(retry.is_err());
        }
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    if scenario == Scenario::RejectedResult {
        use compute_protocol::peer::{Rejection, ValidationFailure};
        let report = |failure| {
            sign(
                &consumer_key,
                "validation-rejected",
                &Rejection {
                    attempt: m.attempt,
                    transfer: permit.transfer,
                    failure,
                },
            )
        };
        let first = report(ValidationFailure::OriginalUnavailable)?;
        let submit = |proof| peers::rejection(state(), headers.clone(), Json(proof));
        for _ in 0..2 {
            let reply = submit(first.clone())
                .await
                .map_err(|_| anyhow::anyhow!("rejection refused"))?;
            assert_eq!(reply.0, json!({"recorded":permit.transfer}));
        }
        let error = submit(report(ValidationFailure::OutputMismatch)?)
            .await
            .unwrap_err();
        assert_eq!(
            axum::response::IntoResponse::into_response(error).status(),
            axum::http::StatusCode::UNPROCESSABLE_ENTITY
        );
        let stored: serde_json::Value =
            sqlx::query_scalar("SELECT proof FROM validation_rejections WHERE transfer=$1")
                .bind(permit.transfer)
                .fetch_one(&pg)
                .await?;
        assert_eq!(stored, serde_json::to_value(first)?);
        assert!(
            peers::ack(state(), headers.clone(), Json(ack(&consumer_key)?))
                .await
                .is_err()
        );
        let charged: i64 = sqlx::query_scalar("SELECT charged FROM holds WHERE attempt=$1")
            .bind(m.attempt)
            .fetch_one(&pg)
            .await?;
        assert_eq!(charged, 0);
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    assert!(
        peers::ack(state(), headers.clone(), Json(ack(&transport)?))
            .await
            .is_err()
    );
    // A slow verifier may finish after the download permit expires.
    if let Ok(wait) = std::time::Duration::try_from(permit.expires - UtcInstant::now()) {
        tokio::time::sleep(wait + std::time::Duration::from_millis(2)).await;
    }
    // Retrying an already observed peer receipt after grant expiry is harmless.
    let _ = peers::result_transfer(state(), headers.clone(), Json(transfer.clone()))
        .await
        .map_err(|_| anyhow::anyhow!("timely receipt replay refused"))?;
    check_delivery_deadline(&app, headers.clone(), &m, ack(&consumer_key)?).await?;
    check_tariff_binding(&app, &m, &f).await?;
    let accepted = peers::ack(state(), headers.clone(), Json(ack(&consumer_key)?))
        .await
        .map_err(|_| anyhow::anyhow!("valid acceptance rejected"))?;
    assert_eq!(accepted.0, json!({"accepted":true}));
    assert_eq!(
        accepted.0,
        peers::ack(state(), headers.clone(), Json(ack(&consumer_key)?))
            .await
            .map_err(|_| anyhow::anyhow!("ack replay rejected"))?
            .0
    );
    let mut tx = pg.begin().await?;
    assert!(billing::settle(&mut tx, &m, &f, &app.signer).await.is_err());
    tx.rollback().await?;
    let trace = peers::evidence(
        state(),
        headers.clone(),
        axum::extract::Path(m.attempt),
        axum::extract::Query(peers::Page { after: None }),
    )
    .await
    .map_err(|_| anyhow::anyhow!("trace unavailable"))?
    .0;
    // Optional public-only fixture for testing the independently built client verifier.
    if let Some(dir) = std::env::var_os(if accumulated {
        "COMPUTE_POOL_TEST_CARRY_TRACE_DIR"
    } else {
        "COMPUTE_POOL_TEST_TRACE_DIR"
    }) {
        let path = std::path::Path::new(&dir);
        std::fs::create_dir(path)?;
        std::fs::write(path.join("trace.json"), serde_json::to_vec_pretty(&trace)?)?;
        let stopped_trace = peers::evidence(
            state(),
            headers.clone(),
            axum::extract::Path(first.attempt),
            axum::extract::Query(peers::Page { after: None }),
        )
        .await
        .map_err(|_| anyhow::anyhow!("termination trace unavailable"))?
        .0;
        std::fs::write(
            path.join("terminated-trace.json"),
            serde_json::to_vec_pretty(&stopped_trace)?,
        )?;
        std::fs::write(
            path.join("terminated-supervisor.pub"),
            hex::encode(keys[&first.node].verifying_key().to_bytes()),
        )?;
        for (name, key) in [
            ("server", app.signer.verifying_key()),
            ("publisher", publisher.verifying_key()),
            ("supervisor", keys[&m.node].verifying_key()),
            ("consumer", consumer_key.verifying_key()),
        ] {
            std::fs::write(
                path.join(format!("{name}.pub")),
                hex::encode(key.to_bytes()),
            )?;
        }
    }
    let node_source = crate::api::Peer::fixture(m.node.to_string());
    let source_report = compute_protocol::peer::SourceReport {
        permit: transfer.permit.clone(),
        source: transfer.source.clone(),
    };
    assert!(
        peers::consumer_source(state(), headers.clone(), Json(source_report.clone()))
            .await
            .is_err()
    );
    let Json(served_ack) = peers::node_source(state(), Extension(node_source), Json(source_report))
        .await
        .map_err(|_| anyhow::anyhow!("source confirmation rejected"))?;
    assert_eq!(served_ack.recorded, permit.transfer);
    assert_eq!(served_ack.purpose, RESULT_SEGMENT_SENT);
    assert_eq!(served_ack.signature, transfer.source.signature);
    let Json(replay_ack) = peers::node_source(
        state(),
        worker_identity(),
        Json(source_admission(&keys[&m.node])?),
    )
    .await
    .map_err(|_| anyhow::anyhow!("late admission replay rejected"))?;
    assert_eq!(replay_ack, admission_ack);
    let delivered = trace["transfers"]
        .as_array()
        .context("missing transfer evidence")?
        .iter()
        .find(|row| row["id"] == json!(permit.transfer))
        .context("missing delivered transfer")?;
    assert_eq!(
        delivered["source_admission"]["proof"]["purpose"],
        "peer-admitted"
    );
    let rejected = sign(
        &consumer_key,
        "validation-rejected",
        &compute_protocol::peer::Rejection {
            attempt: m.attempt,
            transfer: permit.transfer,
            failure: compute_protocol::peer::ValidationFailure::OutputMismatch,
        },
    )?;
    assert!(
        peers::rejection(state(), headers.clone(), Json(rejected))
            .await
            .is_err(),
        "accepted transfer cannot be retroactively rejected"
    );
    assert_eq!(trace["summary"]["charge"], 5);
    assert_eq!(trace["summary"]["charge_base_units"], "5");
    assert_eq!(trace["summary"]["cpu_usage_us"], 5_500_000);
    assert_eq!(trace["summary"]["assigned_at"], json!(m.issued));
    assert!(trace["summary"]["result_available_at"].is_string());
    let activity = &trace["summary"]["activity"];
    assert_eq!(activity["assigned"], trace["summary"]["assigned_at"]);
    assert_eq!(activity["started"], trace["summary"]["started"]);
    assert_eq!(
        activity["output_available"],
        trace["summary"]["result_available_at"]
    );
    assert_eq!(
        activity["transfer_observed"],
        trace["accepted_delivery"]["observed_at"]
    );
    let verified: UtcInstant = sqlx::query_scalar(
        "SELECT recorded_at FROM attempt_evidence WHERE attempt=$1 AND kind='validation'",
    )
    .bind(m.attempt)
    .fetch_one(&pg)
    .await?;
    let projected = activity["result.received"]
        .as_str()
        .context("verification milestone absent")?
        .parse::<UtcInstant>()?;
    assert_eq!(projected, verified);
    assert!(
        projected
            >= activity["transfer_observed"]
                .as_str()
                .context("transfer milestone absent")?
                .parse::<UtcInstant>()?
    );
    assert!(activity.get("trace.viewed").is_none());
    let transfers = trace["transfers"].as_array().context("missing transfers")?;
    assert!(
        transfers
            .iter()
            .any(|row| row["confirmation"]["transfer"] == json!(permit.transfer))
    );
    assert!(transfers.windows(2).all(|pair| {
        let key = |i: usize| (pair[i]["issued_at"].as_str(), pair[i]["id"].as_str());
        key(0) < key(1)
    }));
    let cursor = serde_json::from_value(transfers.first().context("no transfers")?["id"].clone())?;
    let next = peers::evidence(
        state(),
        headers.clone(),
        axum::extract::Path(m.attempt),
        axum::extract::Query(peers::Page {
            after: Some(cursor),
        }),
    )
    .await
    .map_err(|_| anyhow::anyhow!("own evidence cursor denied"))?
    .0;
    assert_eq!(next["transfers"], json!(transfers[1..]));
    assert_eq!(next["accepted_delivery"], trace["accepted_delivery"]);
    for (attempt, invalid_cursor) in [(first.attempt, cursor), (m.attempt, Uuid::new_v4())] {
        use axum::response::IntoResponse;
        let Err(err) = peers::evidence(
            state(),
            headers.clone(),
            axum::extract::Path(attempt),
            axum::extract::Query(peers::Page {
                after: Some(invalid_cursor),
            }),
        )
        .await
        else {
            anyhow::bail!("invalid transfer cursor accepted")
        };
        assert_eq!(
            err.into_response().status(),
            axum::http::StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        trace["evidence"].as_array().unwrap().len(),
        if accumulated { 4 } else { 3 }
    );
    if scenario == Scenario::Credits {
        check_browser_transfer_history(&app, customer, provider, first.attempt, &permit).await?;
    }
    let late_read = compute_protocol::peer::ResultRead {
        expires: UtcInstant::now() + Duration::seconds(1),
        ..read.clone()
    };
    let late = peers::result(
        state(),
        headers.clone(),
        digest_path(),
        Json(compute_protocol::peer::ResultRequest {
            attempt: Some(m.attempt),
            authorization: sign(&consumer_key, "result-read", &late_read)?,
        }),
    )
    .await
    .map_err(|_| anyhow::anyhow!("second read ticket refused"))?
    .0
    .ticket
    .permit;
    let lp: Permit = verify(&app.signer.verifying_key(), "peer-read", &late)?;
    let evidence = compute_protocol::peer::TransferProof {
        source: sign(&keys[&m.node], "peer-served", &lp)?,
        receipt: sign(&transport, "received", &lp)?,
        permit: late,
    };
    if let Ok(wait) = std::time::Duration::try_from(lp.expires - UtcInstant::now()) {
        tokio::time::sleep(wait + std::time::Duration::from_millis(10)).await;
    }
    check_transfer_token_expiry(&app, customer, lp.transfer, evidence.clone()).await?;
    for _ in 0..2 {
        assert!(
            peers::result_transfer(state(), headers.clone(), Json(evidence.clone()))
                .await
                .is_err()
        );
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM transfer_receipts WHERE transfer=$1 AND observed_at >= $2"
        )
        .bind(lp.transfer)
        .bind(lp.expires)
        .fetch_one(&pg)
        .await?,
        1
    );
    assert!(
        peers::evidence(
            state(),
            HeaderMap::new(),
            axum::extract::Path(m.attempt),
            axum::extract::Query(peers::Page { after: None })
        )
        .await
        .is_err()
    );
    // Model an inconsistent historical row in this disposable schema. The
    // authenticated retry must neither receive an ACK nor overwrite that row.
    let older_proof = serde_json::to_value(&admission_report.source)?;
    sqlx::query("INSERT INTO transfer_admissions(transfer, proof) VALUES($1,$2)")
        .bind(lp.transfer)
        .bind(&older_proof)
        .execute(&pg)
        .await?;
    let late_report = compute_protocol::peer::SourceReport {
        permit: evidence.permit.clone(),
        source: sign(&keys[&m.node], "peer-admitted", &lp)?,
    };
    assert!(
        peers::node_source(state(), worker_identity(), Json(late_report))
            .await
            .is_err()
    );
    let preserved: serde_json::Value =
        sqlx::query_scalar("SELECT proof FROM transfer_admissions WHERE transfer=$1")
            .bind(lp.transfer)
            .fetch_one(&pg)
            .await?;
    assert_eq!(preserved, older_proof);
    let balances =
        sqlx::query("SELECT balance,held FROM wallets WHERE account=$1 AND asset='contribution'")
            .bind(customer)
            .fetch_one(&pg)
            .await?;
    assert_eq!(balances.get::<i64, _>("balance"), 117);
    assert_eq!(balances.get::<i64, _>("held"), 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT balance FROM wallets WHERE account=$1 AND asset='contribution'"
        )
        .bind(provider)
        .fetch_one(&pg)
        .await?,
        5
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT sum(balance)::bigint FROM wallets")
            .fetch_one(&pg)
            .await?,
        0
    );
    if scenario == Scenario::Credits {
        assert!(Box::pin(billing::reconcile_credits(&pg)).await?.is_empty());
        check_fenced_output_replay(&app, &first, &m, &keys[&first.node]).await?;
    }
    if accumulated {
        Box::pin(check_fractional_settlement(&app, &job, &m, &f, provider)).await?;
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        return Ok(());
    }
    // The older job can settle as signed. New requests need explicit floor consent.
    assert!(matches!(
        db::require_dispatch(&app, &job),
        Err(db::SubmissionDenial::LegacyCreditTariff)
    ));
    let historic_job = job.clone();
    job.quote.meter = "cpu-v3".into();
    job.quote.budget = CREDIT;
    let schedule = Uuid::new_v4();
    let due = UtcInstant::now() - Duration::seconds(1);
    sqlx::query(
        "INSERT INTO schedules(id,tenant,definition,timing,next_at) VALUES($1,$2,$3,$4,$5)",
    )
    .bind(schedule)
    .bind(customer)
    .bind(serde_json::to_value(&job)?)
    .bind(json!({"kind":"cron","expression":"* * * * *","timezone":"America/Vancouver"}))
    .bind(due)
    .execute(&pg)
    .await?;
    tokio::try_join!(db::tick(&app), db::tick(&app))?;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM occurrences WHERE schedule_id=$1 AND scheduled_for=$2",
    )
    .bind(schedule)
    .bind(due)
    .fetch_one(&pg)
    .await?;
    assert_eq!(count, 1);
    let schedule2 = Uuid::new_v4();
    let stale = UtcInstant::now() - Duration::minutes(20);
    let mut catch_job = job.clone();
    catch_job.max_start_delay_s = 600;
    sqlx::query("INSERT INTO schedules(id,tenant,definition,timing,next_at,options) VALUES($1,$2,$3,$4,$5,$6)").bind(schedule2).bind(customer).bind(serde_json::to_value(&catch_job)?).bind(json!({"kind":"cron","expression":"* * * * *","timezone":"America/Vancouver"})).bind(stale).bind(json!({"max_active_runs":1,"catch_up_count":2,"catch_up_age_s":400})).execute(&pg).await?;
    db::tick(&app).await?;
    let statuses: Vec<String> = sqlx::query_scalar(
        "SELECT status FROM occurrences WHERE schedule_id=$1 ORDER BY scheduled_for",
    )
    .bind(schedule2)
    .fetch_all(&pg)
    .await?;
    assert_eq!(statuses, ["expired", "eligible", "overlap"]);
    // Isolate queue headroom for a concurrent pair and a lost-response retry.
    sqlx::query("UPDATE tasks SET state='expired' WHERE state='queued'")
        .execute(&pg)
        .await?;
    sqlx::query("UPDATE admission_limits SET outstanding_tasks=2 WHERE tenant=$1")
        .bind(customer)
        .execute(&pg)
        .await?;
    let mut h = headers.clone();
    h.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    let retry = || api::submit(state(), h.clone(), Json(job.clone()));
    let (one, two) = tokio::join!(retry(), retry());
    let one = one.map_err(|_| anyhow::anyhow!("queued job rejected"))?.0;
    assert_eq!(
        one,
        two.map_err(|_| anyhow::anyhow!("matched retry rejected"))?
            .0
    );
    let mut other = job.clone();
    other.timeout_s -= 1;
    assert!(api::submit(state(), h.clone(), Json(other)).await.is_err());
    // Jobs and schedules share the tenant's request-ID namespace. A repeated
    // schedule save must also return the original preview and emit one creation event.
    let recurring = compute_protocol::schedule::ScheduleDefinition {
        job: job.clone(),
        timing: compute_protocol::schedule::Timing::Cron {
            expression: "0 12 * * *".into(),
            timezone: "America/Vancouver".into(),
        },
        options: Default::default(),
    };
    assert!(
        api::schedule(state(), h.clone(), Json(recurring.clone()))
            .await
            .is_err()
    );
    h.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    let schedule_count = || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM schedules WHERE tenant=$1")
            .bind(customer)
            .fetch_one(&pg)
    };
    let before = schedule_count().await?;
    let save = || api::schedule(state(), h.clone(), Json(recurring.clone()));
    let (first, second) = tokio::join!(save(), save());
    let saved = first
        .map_err(|_| anyhow::anyhow!("first schedule save rejected"))?
        .0;
    assert_eq!(
        saved,
        second
            .map_err(|_| anyhow::anyhow!("duplicate schedule save rejected"))?
            .0
    );
    assert_eq!(schedule_count().await?, before + 1);
    let schedule_id: Uuid = serde_json::from_value(saved["schedule"].clone())?;
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE kind='schedule.created' AND entity=$1",
    )
    .bind(schedule_id)
    .fetch_one(&pg)
    .await?;
    assert_eq!(events, 1);
    h.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    assert!(api::submit(state(), h, Json(job.clone())).await.is_err());
    // Cancel after a successful finish but before delivery. The same transaction must release the hold.
    sqlx::query("UPDATE tasks SET state='expired' WHERE state='queued'")
        .execute(&pg)
        .await?;
    let job = historic_job;
    let mut short = job.clone();
    short.timeout_s = 5;
    short.tasks.truncate(1);
    short.concurrency = 1;
    let mut tx = pg.begin().await?;
    let cancelled_job = db::materialize(
        &mut tx,
        customer,
        &short,
        None,
        UtcInstant::now(),
        1,
        "eligible",
    )
    .await?
    .context("expected immediate job")?;
    tx.commit().await?;
    let dispatch = claim_for_node(&app, m.node, poll())
        .await?
        .expect("funded short job");
    let pending: Manifest = verify(&app.signer.verifying_key(), "dispatch", &dispatch.manifest)?;
    assert_eq!(pending.job, cancelled_job);
    authorized_attempt(&pg, pending.node, pending.attempt, true).await?;
    let receipt = Finish {
        gpu: None,
        attempt: pending.attempt,
        fence: pending.fence,
        cpu_us: 20_000,
        boot_id: Uuid::new_v4(),
        cgroup: workload_name(pending.node, pending.attempt),
        output_sha256: sha.clone(),
        output_bytes: 400,
    };
    let proof = sign(
        &keys[&pending.node],
        "supervisor-execution-v1",
        &ExecutionRecord {
            manifest_sha256: digest(&serde_jcs::to_vec(&pending)?),
            finish: receipt,
        },
    )?;
    let _ = api::finish(state(), peer(), axum::http::HeaderMap::new(), Json(proof))
        .await
        .map_err(|_| anyhow::anyhow!("short finish rejected"))?;
    let _ = api::cancel(state(), headers.clone(), axum::extract::Path(cancelled_job))
        .await
        .map_err(|_| anyhow::anyhow!("cancel rejected"))?;
    let (hold, charge): (String, i64) =
        sqlx::query_as("SELECT state,charged FROM holds WHERE attempt=$1")
            .bind(pending.attempt)
            .fetch_one(&pg)
            .await?;
    assert_eq!((hold.as_str(), charge), ("released", 0));
    let observer = Uuid::new_v4();
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2)")
        .bind(observer)
        .bind(observer.to_string())
        .execute(&pg)
        .await?;
    for (scope, can_read) in [("consumer", false), ("metrics", false), ("audit", true)] {
        let secret = digest(Uuid::new_v4().as_bytes());
        sqlx::query("INSERT INTO tokens VALUES($1,$2,$3,now()+interval '1 hour',false)")
            .bind(digest(secret.as_bytes()))
            .bind(observer)
            .bind(scope)
            .execute(&pg)
            .await?;
        let mut scoped = HeaderMap::new();
        scoped.insert("authorization", format!("Bearer {secret}").parse()?);
        let observed = peers::evidence(
            state(),
            scoped.clone(),
            axum::extract::Path(m.attempt),
            axum::extract::Query(peers::Page { after: None }),
        )
        .await;
        assert_eq!(observed.is_ok(), can_read);
        if can_read {
            assert!(
                api::cancel(state(), scoped, axum::extract::Path(m.job))
                    .await
                    .is_err()
            );
        }
    }
    let accesses:i64=sqlx::query_scalar("SELECT count(*) FROM outbox WHERE kind='trace.viewed' AND entity=$1 AND data->>'attempt'=$2").bind(observer).bind(m.attempt.to_string()).fetch_one(&pg).await?;
    assert_eq!(accesses, 1);
    check_rotation_recovery(&app, m.node).await?;
    check_connected_certificate_expiry(&app, provider).await?;
    check_payment_retry_fairness(&app, customer).await?;
    // Withdraw the consumer while the provider is staging, before launch.
    let mut tx = pg.begin().await?;
    let prelaunch = db::materialize(
        &mut tx,
        customer,
        &short,
        None,
        UtcInstant::now(),
        1,
        "eligible",
    )
    .await?
    .context("expected immediate job")?;
    tx.commit().await?;
    let grant = claim_for_node(&app, m.node, poll())
        .await?
        .expect("prelaunch dispatch");
    let staged: Manifest = verify(&app.signer.verifying_key(), "dispatch", &grant.manifest)?;
    assert_eq!(staged.job, prelaunch);
    sqlx::query("INSERT INTO pool_members VALUES($1,'unrelated')")
        .bind(customer)
        .execute(&pg)
        .await?;
    sqlx::query("DELETE FROM pool_members WHERE account=$1 AND pool='unrelated'")
        .bind(customer)
        .execute(&pg)
        .await?;
    authorized_attempt(&pg, staged.node, staged.attempt, false).await?;
    check_retired_ticket_expiry(&app, &staged).await?;
    check_ticket_withdrawal_order(&app, &staged, customer).await?;
    sqlx::query("UPDATE pool_members SET pool='replacement' WHERE account=$1 AND pool='private'")
        .bind(customer)
        .execute(&pg)
        .await?;
    assert!(
        authorized_attempt(&pg, staged.node, staged.attempt, true)
            .await
            .is_err()
    );
    let credential = sqlx::query_scalar("SELECT fingerprint FROM nodes WHERE id=$1")
        .bind(staged.node)
        .fetch_one(&pg)
        .await?;
    assert!(
        peers::input(
            state(),
            Extension(api::Peer::fixture(credential)),
            axum::extract::Path(staged.attempt)
        )
        .await
        .is_err()
    );
    let evidence: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE entity=$1 AND kind='attempt.pool_withdrawn'",
    )
    .bind(staged.attempt)
    .fetch_one(&pg)
    .await?;
    assert_eq!(evidence, 1);
    let mut tx = pg.begin().await?;
    assert!(db::approved(&mut tx, &app, customer, &short).await.is_err());
    tx.rollback().await?;
    sqlx::query("UPDATE schedules SET paused=true")
        .execute(&pg)
        .await?;
    let once = Uuid::new_v4();
    let now = UtcInstant::now();
    sqlx::query(
        "INSERT INTO schedules(id,tenant,definition,timing,next_at) VALUES($1,$2,$3,$4,$5)",
    )
    .bind(once)
    .bind(customer)
    .bind(serde_json::to_value(&short)?)
    .bind(json!({"kind":"once","at":now}))
    .bind(now)
    .execute(&pg)
    .await?;
    db::tick(&app).await?;
    let denied: String = sqlx::query_scalar("SELECT status FROM occurrences WHERE schedule_id=$1")
        .bind(once)
        .fetch_one(&pg)
        .await?;
    assert_eq!(denied, "authorization_denied");
    pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

async fn check_fenced_output_replay(
    app: &App,
    old: &Manifest,
    replacement: &Manifest,
    provider_key: &ed25519_dalek::SigningKey,
) -> Result<()> {
    use axum::{Extension, Json, extract::State, http::HeaderMap};

    let output = ExecutionRecord {
        manifest_sha256: digest(&serde_jcs::to_vec(old)?),
        finish: Finish {
            gpu: None,
            attempt: old.attempt,
            fence: old.fence,
            cpu_us: 123_000,
            boot_id: Uuid::new_v4(),
            cgroup: workload_name(old.node, old.attempt),
            output_sha256: digest(b"previous provider's result"),
            output_bytes: 160,
        },
    };
    let proof = sign(provider_key, "supervisor-execution-v1", &output)?;
    let snapshot = || async {
        sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT jsonb_build_object(
                'old_attempt',to_jsonb(o),'replacement',to_jsonb(r),'task',to_jsonb(t),
                'holds',(SELECT jsonb_agg(to_jsonb(h) ORDER BY h.attempt) FROM holds h WHERE h.attempt IN (o.id,r.id)),
                'journals',(SELECT count(*) FROM journals),
                'events',(SELECT count(*) FROM outbox WHERE entity IN (o.id,r.id)),
                'evidence',(SELECT count(*) FROM attempt_evidence WHERE attempt IN (o.id,r.id))
             ) FROM attempts o JOIN tasks t ON t.id=o.task
               JOIN attempts r ON r.task=t.id
               WHERE o.id=$1 AND r.id=$2",
        )
        .bind(old.attempt)
        .bind(replacement.attempt)
        .fetch_one(&app.pg)
        .await
    };
    let before = snapshot().await?;
    for _ in 0..2 {
        let Json(reply) = crate::api::finish(
            State(app.clone()),
            Extension(crate::api::Peer::fixture(old.node.to_string())),
            HeaderMap::new(),
            Json(proof.clone()),
        )
        .await
        .map_err(|_| anyhow::anyhow!("late completion was not acknowledged as fenced"))?;
        assert_eq!(
            reply,
            json!({"available":false,"accepted":false,"fenced":true})
        );
    }
    assert_eq!(snapshot().await?, before);
    Ok(())
}

async fn check_result_storage_replay(
    app: &App,
    m: &Manifest,
    proof: &compute_protocol::crypto::Envelope,
    expired_first: bool,
) -> Result<()> {
    use axum::{Extension, Json, extract::State, http::HeaderMap};

    let report = |stored_at: Option<UtcInstant>| async move {
        let mut headers = HeaderMap::new();
        if let Some(time) = stored_at {
            headers.insert(
                RESULT_STORED_AT_HEADER,
                time.timestamp_millis().to_string().parse()?,
            );
        }
        Ok::<_, anyhow::Error>(
            crate::api::finish(
                State(app.clone()),
                Extension(crate::api::Peer::fixture(m.node.to_string())),
                headers,
                Json(proof.clone()),
            )
            .await
            .map_err(|_| anyhow::anyhow!("completion report rejected"))?
            .0,
        )
    };
    let times = || {
        sqlx::query_as::<_, (Option<UtcInstant>, UtcInstant)>(
            "SELECT result_storage_started_at,result_until FROM attempts WHERE id=$1",
        )
        .bind(m.attempt)
        .fetch_one(&app.pg)
    };
    let now = UtcInstant::now();
    let hour = |age| {
        UtcInstant::from_timestamp_millis((now - Duration::hours(age)).timestamp_millis()).unwrap()
    };
    let expired = hour(73);
    if !expired_first {
        // Legacy completion without a storage timestamp, followed by upgraded provider recovery.
        assert_eq!(
            report(None).await?,
            json!({"available":true,"accepted":false})
        );
        assert!(times().await?.0.is_none());

        let older = hour(60);
        let newer = hour(1);
        let (first, duplicate) = tokio::try_join!(report(Some(older)), report(Some(newer)))?;
        for result in [first, duplicate] {
            assert_eq!(result, json!({"available":true,"accepted":false}));
        }
        assert_eq!(times().await?, (Some(older), older + Duration::hours(72)));

        // A replay cannot reopen pickup even before the next uncollected-result sweep.
        assert_eq!(
            report(Some(expired)).await?,
            json!({"available":false,"accepted":false})
        );
        assert_eq!(
            report(Some(newer)).await?,
            json!({"available":false,"accepted":false})
        );
    } else {
        // The lease is still valid, but retention had already closed at first report.
        assert_eq!(
            report(Some(expired)).await?,
            json!({"available":false,"accepted":false})
        );
    }
    assert_eq!(
        times().await?,
        (Some(expired), expired + Duration::hours(72))
    );
    assert_eq!(
        report(None).await?,
        json!({"available":false,"accepted":false})
    );
    tokio::try_join!(db::tick(app), db::tick(app))?;
    let terminal: (String, String, String, i64, bool, bool) = sqlx::query_as(
        "SELECT a.state,t.state,h.state,h.charged,a.result_available_at IS NULL,t.accepted IS NULL
         FROM attempts a JOIN tasks t ON t.id=a.task JOIN holds h ON h.attempt=a.id WHERE a.id=$1",
    )
    .bind(m.attempt)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(
        terminal,
        (
            "completed_uncollected".into(),
            "completed_uncollected".into(),
            "released".into(),
            0,
            expired_first,
            true
        )
    );
    let evidence: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT evidence FROM attempt_evidence WHERE attempt=$1 AND kind='execution'",
    )
    .bind(m.attempt)
    .fetch_all(&app.pg)
    .await?;
    assert_eq!(evidence, vec![serde_json::to_value(proof)?]);
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM outbox WHERE entity=$1 AND kind IN ('result.available','result.pickup_expired') ORDER BY id",
    ).bind(m.attempt).fetch_all(&app.pg).await?;
    assert_eq!(
        events,
        if expired_first {
            vec!["result.pickup_expired"]
        } else {
            vec!["result.available", "result.pickup_expired"]
        }
    );
    Ok(())
}

async fn check_result_loss(
    app: &App,
    manifest: &Manifest,
    record: &ExecutionRecord,
    supervisor: &ed25519_dalek::SigningKey,
    stage: LossStage,
) -> Result<()> {
    let attempt = manifest.attempt;
    let accepted = stage == LossStage::Accepted;
    let report = |proof| {
        crate::api::finish(
            axum::extract::State(app.clone()),
            axum::extract::Extension(crate::api::Peer::fixture(manifest.node.to_string())),
            axum::http::HeaderMap::new(),
            axum::Json(proof),
        )
    };
    let funds = || {
        sqlx::query_as::<_, (i64, i64, String, i64, i64)>(
            "SELECT w.balance,w.held,h.state,h.maximum,h.charged FROM holds h
             JOIN wallets w ON w.account=h.consumer AND w.asset=h.asset WHERE h.attempt=$1",
        )
        .bind(attempt)
        .fetch_one(&app.pg)
    };
    let before = funds().await?;
    assert!(
        report(sign(&app.signer, RESULT_LOSS_PURPOSE, record)?)
            .await
            .is_err()
    );
    let mut wrong = record.clone();
    wrong.finish.fence += 1;
    assert!(
        report(sign(supervisor, RESULT_LOSS_PURPOSE, &wrong)?)
            .await
            .is_err()
    );
    if stage != LossStage::Started {
        wrong.finish.fence = record.finish.fence;
        wrong.finish.output_sha256 = digest(b"different output");
        assert!(
            report(sign(supervisor, RESULT_LOSS_PURPOSE, &wrong)?)
                .await
                .is_err()
        );
    }
    assert_eq!(funds().await?, before);

    let proof = sign(supervisor, RESULT_LOSS_PURPOSE, record)?;
    let (first, second) = tokio::join!(report(proof.clone()), report(proof.clone()));
    let mut acks = vec![];
    for response in [first, second] {
        acks.push(
            response
                .map_err(|_| anyhow::anyhow!("result loss acknowledgement rejected"))?
                .0,
        );
    }
    assert!(
        acks.iter()
            .any(|ack| ack == &json!({"available":false,"accepted":accepted}))
    );
    if accepted {
        assert!(acks.iter().all(|ack| ack["accepted"] == true));
        assert_eq!(funds().await?, before);
    } else {
        assert_eq!(before.2, "held");
        assert_eq!(
            funds().await?,
            (
                before.0,
                before.1 - before.3,
                "released".into(),
                before.3,
                0
            )
        );
    }
    let row = sqlx::query(
        "SELECT a.state AS attempt_state,t.state AS task_state,t.fence,t.avoid_node,
                t.accepted,t.output_sha,t.retry_until>clock_timestamp() AS retry_open
         FROM attempts a JOIN tasks t ON t.id=a.task WHERE a.id=$1",
    )
    .bind(attempt)
    .fetch_one(&app.pg)
    .await?;
    if accepted {
        assert_eq!(row.get::<&str, _>("attempt_state"), "accepted");
        assert_eq!(row.get::<&str, _>("task_state"), "accepted");
        assert_eq!(row.get::<i64, _>("fence"), manifest.fence);
        assert_eq!(row.get::<Uuid, _>("accepted"), attempt);
        assert_eq!(
            row.get::<&str, _>("output_sha"),
            record.finish.output_sha256
        );
    } else {
        assert_eq!(row.get::<&str, _>("attempt_state"), "terminated");
        assert_eq!(row.get::<&str, _>("task_state"), "queued");
        assert_eq!(row.get::<i64, _>("fence"), manifest.fence + 1);
        assert_eq!(row.get::<Uuid, _>("avoid_node"), manifest.node);
        assert!(row.get::<Option<String>, _>("output_sha").is_none());
        assert!(row.get::<bool, _>("retry_open"));
    }
    let events: Vec<serde_json::Value> =
        sqlx::query_scalar("SELECT data->'proof' FROM outbox WHERE entity=$1 AND kind=$2")
            .bind(attempt)
            .bind(if accepted {
                "result.copy_lost"
            } else {
                "result.lost"
            })
            .fetch_all(&app.pg)
            .await?;
    assert_eq!(events, vec![serde_json::to_value(proof)?]);
    let activity: serde_json::Value = sqlx::query_scalar("SELECT compute_attempt_activity($1)")
        .bind(attempt)
        .fetch_one(&app.pg)
        .await?;
    if accepted {
        assert!(activity["result.received"].is_string());
        assert!(activity["result.copy_lost"].is_string());
        assert!(activity.get("result.lost").is_none());
    } else {
        assert!(activity["result.lost"].is_string());
        assert!(activity["result.received"].is_null());
    }
    Ok(())
}

async fn check_cash_gates(
    app: &App,
    customer: Uuid,
    provider: Uuid,
    node: Uuid,
    poll: impl Fn() -> Poll,
) -> Result<()> {
    let pg = &app.pg;
    sqlx::query("INSERT INTO connected_accounts(owner_id,stripe_id,transfers_enabled) VALUES($1,'acct_test_cash_gate',true)")
        .bind(provider).execute(pg).await?;
    let mut wallet = pg.begin().await?;
    billing::transfer(
        &mut wallet,
        "test-purchase",
        "purchased-usd",
        billing::ISSUER,
        customer,
        1000,
    )
    .await?;
    wallet.commit().await?;
    let mut wallet = pg.begin().await?;
    sqlx::query(
        "SELECT balance FROM wallets WHERE account=$1 AND asset='purchased-usd' FOR UPDATE",
    )
    .bind(customer)
    .execute(&mut *wallet)
    .await?;
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *wallet)
        .await?;
    let issuing = app.clone();
    let first = poll();
    let claim = tokio::spawn(async move { claim_for_node(&issuing, node, first).await });
    wait_for_lock(app, blocker).await?;
    let new_dispute = "INSERT INTO payment_events(id,kind,object_id,digest) VALUES($1,'charge.dispute.created','dp_fixture','digest')";
    sqlx::query(new_dispute)
        .bind("evt_before_reserve")
        .execute(pg)
        .await?;
    wallet.commit().await?;
    assert!(claim.await??.is_none());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM holds")
            .fetch_one(pg)
            .await?,
        0
    );
    sqlx::query("UPDATE payment_events SET state='reconciled' WHERE id='evt_before_reserve'")
        .execute(pg)
        .await?;

    let dispatch = claim_for_node(app, node, poll())
        .await?
        .context("qualified paid claim refused")?;
    let m: Manifest = verify(&app.signer.verifying_key(), "dispatch", &dispatch.manifest)?;
    let mut risk = pg.begin().await?;
    sqlx::query(new_dispute)
        .bind("evt_before_start")
        .execute(&mut *risk)
        .await?;
    // A risk writer already holds the gate. The signed attempt cannot start.
    assert!(authorized_attempt(pg, node, m.attempt, true).await.is_err());
    risk.commit().await?;
    assert!(
        authorized_attempt(pg, node, m.attempt, false)
            .await
            .is_err()
    );
    sqlx::query("UPDATE payment_events SET state='reconciled' WHERE id='evt_before_start'")
        .execute(pg)
        .await?;
    sqlx::query("UPDATE connected_accounts SET transfers_enabled=false WHERE owner_id=$1")
        .bind(provider)
        .execute(pg)
        .await?;
    assert!(authorized_attempt(pg, node, m.attempt, true).await.is_err());
    let (state, held): (String, i64) = sqlx::query_as(
        "SELECT a.state,w.held FROM attempts a, wallets w WHERE a.id=$1 AND w.account=$2 AND w.asset='purchased-usd'")
        .bind(m.attempt).bind(customer).fetch_one(pg).await?;
    assert_eq!(state, "leased");
    assert_eq!(held, 122);
    sqlx::query("UPDATE connected_accounts SET transfers_enabled=true WHERE owner_id=$1")
        .bind(provider)
        .execute(pg)
        .await?;

    // An authorization holding the gate orders a later risk insertion after itself.
    let mut authorization = pg.begin().await?;
    assert!(billing::cash_eligible(&mut authorization, provider).await?);
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *authorization)
        .await?;
    let another = pg.clone();
    let write = tokio::spawn(async move {
        sqlx::query(new_dispute)
            .bind("evt_after_start")
            .execute(&another)
            .await
    });
    wait_for_lock(app, blocker).await?;
    authorization.commit().await?;
    write.await??;
    assert!(authorized_attempt(pg, node, m.attempt, true).await.is_err());
    sqlx::query("UPDATE payment_events SET state='reconciled' WHERE id='evt_after_start'")
        .execute(pg)
        .await?;
    authorized_attempt(pg, node, m.attempt, true).await?;
    sqlx::query(new_dispute)
        .bind("evt_after_authorized_start")
        .execute(pg)
        .await?;
    let mut renewal = pg.begin().await?;
    db::lock_execution(None, &mut renewal, node, m.attempt, true).await?;
    renewal.rollback().await?;
    Ok(())
}

// Hold ticket persistence on a separate connection, then observe a real waiter.
// The regular signed acceptance route has already settled 5.5 CPU-seconds
// and replayed the same acknowledgement. Exercise the wallet under contention
// with two new jobs and a rolled-back settlement using the same database.
async fn check_fractional_settlement(
    app: &App,
    job: &JobDef,
    first: &Manifest,
    finish: &Finish,
    provider: Uuid,
) -> Result<()> {
    let mut def = job.clone();
    def.tasks.truncate(1);
    def.concurrency = 1;
    def.timeout_s = 2;
    let remainder = || {
        sqlx::query_scalar::<_,i64>("SELECT remainder FROM cpu_tariff_carry WHERE consumer=$1 AND provider=$2 AND asset='contribution'")
        .bind(first.tenant).bind(provider).fetch_one(&app.pg)
    };
    assert_eq!(remainder().await?, 500_000);
    // Distinct directed relationships and assets must retain their own balances.
    let other = Uuid::new_v4();
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'unrelated-provider')")
        .bind(other)
        .execute(&app.pg)
        .await?;
    sqlx::query("INSERT INTO cpu_tariff_carry VALUES($1,$3,'contribution',111),($3,$2,'contribution',222),($1,$2,'purchased-usd',333)")
        .bind(first.tenant).bind(provider).bind(other).execute(&app.pg).await?;
    let mut attempts = Vec::new();
    for rate in [1, 2] {
        def.quote.cpu_rate = rate;
        let mut tx = app.pg.begin().await?;
        let mut m = first.clone();
        m.quote = def.quote.clone();
        m.timeout_s = def.timeout_s;
        m.job = db::materialize(
            &mut tx,
            m.tenant,
            &def,
            None,
            UtcInstant::now(),
            1,
            "eligible",
        )
        .await?
        .context("expected immediate job")?;
        (m.occurrence, m.task) = sqlx::query_as(
            "SELECT j.occurrence,t.id FROM jobs j JOIN tasks t ON t.job=j.id WHERE j.id=$1",
        )
        .bind(m.job)
        .fetch_one(&mut *tx)
        .await?;
        m.attempt = Uuid::new_v4();
        m.output = format!("attempts/{}/{}/result", m.tenant, m.attempt);
        let f = Finish {
            attempt: m.attempt,
            cpu_us: 600_000,
            ..finish.clone()
        };
        sqlx::query("INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,receipt) VALUES($1,$2,$3,$4,$5,'accepted',$6,$6,$7)")
            .bind(m.attempt).bind(m.node).bind(m.task).bind(m.fence).bind(serde_json::to_value(&m)?).bind(m.expires).bind(serde_json::to_value(&f)?).execute(&mut *tx).await?;
        let mut holder = app.pg.begin().await?;
        sqlx::query("SELECT account FROM wallets WHERE account=$1 AND asset=$2 FOR UPDATE")
            .bind(m.tenant)
            .bind(&m.quote.asset)
            .execute(&mut *holder)
            .await?;
        let holder_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *holder)
            .await?;
        let release = async {
            wait_for_lock(app, holder_pid).await?;
            let before_release: UtcInstant = sqlx::query_scalar("SELECT clock_timestamp()")
                .fetch_one(&mut *holder)
                .await?;
            holder.commit().await?;
            anyhow::Ok(before_release)
        };
        let (reservation, released_after) = tokio::try_join!(
            billing::authorize_reservation(&mut tx, &m, provider),
            release
        )?;
        let reservation = reservation.map_err(|denial| anyhow::anyhow!(denial.finding().1))?;
        let checked_before: UtcInstant = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *tx)
            .await?;
        reservation.persist(&mut tx).await?;
        let (created, began): (UtcInstant, UtcInstant) =
            sqlx::query_as("SELECT created,transaction_timestamp() FROM holds WHERE attempt=$1")
                .bind(m.attempt)
                .fetch_one(&mut *tx)
                .await?;
        assert!(created >= released_after && created <= checked_before && created > began);
        tx.commit().await?;
        attempts.push((m, f));
    }
    check_spend_periods(app, &attempts[0].0, provider).await?;
    let settle = |i: usize, commit: bool| {
        let (m, f) = &attempts[i];
        async move {
            let mut tx = app.pg.begin().await?;
            let charge = billing::settle(&mut tx, m, f, &app.signer).await?;
            if commit {
                tx.commit().await?;
            } else {
                tx.rollback().await?;
            }
            Ok::<_, anyhow::Error>(charge)
        }
    };
    assert_eq!(settle(0, false).await?, 1);
    assert_eq!(remainder().await?, 500_000);
    let (a, b) = tokio::try_join!(settle(0, true), settle(1, true))?;
    assert_eq!(a + b, 2);
    assert_eq!(remainder().await?, 300_000);
    assert!(settle(0, true).await.is_err());
    assert_eq!(remainder().await?, 300_000);
    for (m, f) in &attempts {
        let value: serde_json::Value = sqlx::query_scalar(
            "SELECT evidence FROM attempt_evidence WHERE attempt=$1 AND kind='cpu-settlement'",
        )
        .bind(m.attempt)
        .fetch_one(&app.pg)
        .await?;
        let proof: CpuSettlement = verify(
            &app.signer.verifying_key(),
            "cpu-settlement-v2",
            &serde_json::from_value(value)?,
        )?;
        assert_eq!(proof.manifest_sha256, digest(&serde_jcs::to_vec(m)?));
        assert_eq!(proof.provider, provider);
        assert_eq!(proof.cpu_us, f.cpu_us);
        assert_eq!(
            compute_protocol::usage::cpu_settlement(
                &m.resources,
                &m.quote,
                f.cpu_us,
                proof.carry_in
            )?,
            (proof.charge, proof.carry_out)
        );
    }
    let credits: (i64, i64) = sqlx::query_as(
        "SELECT balance,held FROM wallets WHERE account=$1 AND asset='contribution'",
    )
    .bind(first.tenant)
    .fetch_one(&app.pg)
    .await?;
    let unrelated: Vec<i64> = sqlx::query_scalar("SELECT remainder FROM cpu_tariff_carry WHERE (consumer,provider,asset) <> ($1,$2,'contribution') ORDER BY remainder")
        .bind(first.tenant).bind(provider).fetch_all(&app.pg).await?;
    assert_eq!(unrelated, [111, 222, 333]);
    assert_eq!(credits, (115, 0));
    // The two artificial credit fractions above have no matching settlements.
    // The third is a different asset and must stay outside the credit audit.
    let mut orphaned = vec![
        ("cpu_carry".to_owned(), first.tenant, 2),
        ("cpu_carry".to_owned(), other, 2),
    ];
    orphaned.sort();
    assert_eq!(billing::reconcile_credits(&app.pg).await?, orphaned);
    sqlx::query("DELETE FROM cpu_tariff_carry WHERE consumer=$1 OR provider=$1")
        .bind(other)
        .execute(&app.pg)
        .await?;
    assert!(billing::reconcile_credits(&app.pg).await?.is_empty());

    // A one-millionth-of-a-microcredit error leaves every wallet balanced.
    let mut drift = app.pg.begin().await?;
    sqlx::query("UPDATE cpu_tariff_carry SET remainder=remainder+1 WHERE asset='contribution'")
        .execute(&mut *drift)
        .await?;
    assert_eq!(
        billing::reconcile_credits(&mut *drift).await?,
        vec![("cpu_carry".into(), first.tenant, 1)]
    );
    drift.rollback().await?;

    // Change the recorded CPU time while leaving the proof and postings intact.
    let mut drift = app.pg.begin().await?;
    sqlx::query("UPDATE attempts SET receipt=jsonb_set(receipt,'{cpu_us}','5500001') WHERE id=$1")
        .bind(first.attempt)
        .execute(&mut *drift)
        .await?;
    assert_eq!(
        billing::reconcile_credits(&mut *drift).await?,
        vec![
            ("cpu_carry".into(), first.tenant, 2),
            ("cpu_charge".into(), first.attempt, 2),
        ]
    );
    drift.rollback().await?;
    assert!(billing::reconcile_credits(&app.pg).await?.is_empty());
    let mut connection = app.pg.acquire().await?;
    for account in [first.tenant, provider] {
        let wallets = crate::api::account_balances(&mut connection, account, None).await?;
        let credits = wallets
            .iter()
            .find(|row| row["asset"] == "contribution")
            .context("missing contribution wallet")?;
        let (granted, earned, spent, available) = if account == first.tenant {
            ("122", "0", "7", "115")
        } else {
            ("0", "7", "0", "7")
        };
        assert_eq!(
            credits["credit_activity"],
            json!({
                "granted_base_units": granted,
                "registration_bonus_base_units": "0",
                "earned_base_units": earned,
                "spent_base_units": spent
            })
        );
        assert_eq!(credits["available_base_units"], available);
        let usage = crate::api::account_usage(
            &mut connection,
            account,
            None,
            crate::api::AccountUsageScope::Measured,
        )
        .await?;
        let settled = usage
            .iter()
            .find(|row| row["attempt"] == json!(first.attempt))
            .context("missing accepted CPU credit statement")?;
        assert_eq!(settled["cpu_carry_in"], "0");
        assert_eq!(settled["cpu_carry_out"], "500000");
        assert_eq!(settled["charge_base_units"], "5");
    }
    Ok(())
}

async fn check_spend_periods(app: &App, existing: &Manifest, provider: Uuid) -> Result<()> {
    let mut tx = app.pg.begin().await?;
    sqlx::query("SET LOCAL TIME ZONE 'America/Vancouver'")
        .execute(&mut *tx)
        .await?;
    // Even on the first day of a UTC month both boundaries are unambiguous.
    let (day, month): (UtcInstant, UtcInstant) = sqlx::query_as(
        "SELECT date_trunc('day',clock_timestamp(),'UTC'), date_trunc('month',clock_timestamp(),'UTC')"
    ).fetch_one(&mut *tx).await?;
    let before_month = month - Duration::microseconds(1);
    sqlx::query("UPDATE holds SET created=$2 WHERE consumer=$1")
        .bind(existing.tenant)
        .bind(before_month)
        .execute(&mut *tx)
        .await?;
    let mut candidate = existing.clone();
    candidate.job = Uuid::new_v4();
    candidate.attempt = Uuid::new_v4();
    let price = billing::upper_bound(existing)?;
    candidate.quote.budget = price;
    for (created, daily, monthly, allowed) in [
        (before_month, price, price, true),
        (day, price, price * 2, false),
        (month, price * 2, price, false),
        (day, price * 2, price * 2, true),
    ] {
        sqlx::query("UPDATE holds SET created=$2 WHERE attempt=$1")
            .bind(existing.attempt)
            .bind(created)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE wallets SET daily_cap=$3,monthly_cap=$4 WHERE account=$1 AND asset=$2")
            .bind(existing.tenant)
            .bind(&existing.quote.asset)
            .bind(daily)
            .bind(monthly)
            .execute(&mut *tx)
            .await?;
        assert_eq!(
            billing::authorize_reservation(&mut tx, &candidate, provider)
                .await?
                .is_ok(),
            allowed
        );
    }
    // The same job's spending ceiling survives a change of period.
    sqlx::query("UPDATE holds SET created=$2 WHERE attempt=$1")
        .bind(existing.attempt)
        .bind(before_month)
        .execute(&mut *tx)
        .await?;
    candidate.job = existing.job;
    assert!(
        billing::authorize_reservation(&mut tx, &candidate, provider)
            .await?
            .is_err()
    );
    tx.rollback().await?;
    Ok(())
}

async fn check_tariff_binding(app: &App, manifest: &Manifest, receipt: &Finish) -> Result<()> {
    let mut tx = app.pg.begin().await?;
    let mut gpu = manifest.clone();
    gpu.resources.gpus = 1;
    gpu.quote.hardware_class = Some(HardwareClass::NvidiaExclusiveCompute);
    gpu.quote.gpu_rate = 400;
    gpu.quote.meter = "cpu+gpu-active-v1".into();
    assert!(gpu.quote.valid(true));
    assert!(
        billing::settle(&mut tx, &gpu, receipt, &app.signer)
            .await
            .is_err()
    );
    let mut cash = manifest.clone();
    cash.quote.asset = "purchased-usd".into();
    assert!(
        billing::settle(&mut tx, &cash, receipt, &app.signer)
            .await
            .is_err()
    );
    let mut owner = manifest.clone();
    owner.quote.asset = "owner".into();
    owner.quote.cpu_rate = 0;
    assert!(
        billing::settle(&mut tx, &owner, receipt, &app.signer)
            .await
            .is_err()
    );
    let mut wrong_job = manifest.clone();
    wrong_job.job = Uuid::new_v4();
    assert!(
        billing::settle(&mut tx, &wrong_job, receipt, &app.signer)
            .await
            .is_err()
    );
    let mut previous = receipt.clone();
    previous.fence -= 1;
    assert!(
        billing::settle(&mut tx, manifest, &previous, &app.signer)
            .await
            .is_err()
    );
    let reservation: (String, i64) =
        sqlx::query_as("SELECT state,charged FROM holds WHERE attempt=$1")
            .bind(manifest.attempt)
            .fetch_one(&mut *tx)
            .await?;
    assert_eq!(reservation, ("held".into(), 0));
    tx.commit().await?;
    Ok(())
}

// Give the attempt a short recovery window and block just the final audit
// insert. Both the state transition and its other writes must roll back.
async fn check_lease_during_outbox_wait<T, E>(
    app: &App,
    m: &Manifest,
    initial: &str,
    operation: impl std::future::Future<Output = std::result::Result<T, E>>,
) -> Result<()> {
    let original: UtcInstant = sqlx::query_scalar("SELECT recover_until FROM attempts WHERE id=$1")
        .bind(m.attempt)
        .fetch_one(&app.pg)
        .await?;
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE outbox IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let short = sqlx::query_scalar("UPDATE attempts SET recover_until=clock_timestamp()+interval '1 second' WHERE id=$1 RETURNING recover_until")
        .bind(m.attempt).fetch_one(&app.pg).await?;
    let snapshot = || {
        sqlx::query_as::<_,(String,Option<UtcInstant>,bool,i64,i64)>(
        "SELECT state,started_at,receipt IS NULL,(SELECT count(*) FROM outbox WHERE entity=a.id),
            (SELECT count(*) FROM attempt_evidence WHERE attempt=a.id) FROM attempts a WHERE id=$1"
    ).bind(m.attempt).fetch_one(&app.pg)
    };
    let before = snapshot().await?;
    assert_eq!(before.0, initial);
    let release = async {
        wait_for_lock(app, pid).await?;
        wait_past(&mut gate, short).await?;
        gate.commit().await?;
        anyhow::Ok(())
    };
    let (result, released) = tokio::join!(operation, release);
    released?;
    assert!(result.is_err());
    assert_eq!(snapshot().await?, before);
    let after: UtcInstant = sqlx::query_scalar("SELECT recover_until FROM attempts WHERE id=$1")
        .bind(m.attempt)
        .fetch_one(&app.pg)
        .await?;
    assert_eq!(after, short);
    sqlx::query("UPDATE attempts SET recover_until=$1 WHERE id=$2")
        .bind(original)
        .bind(m.attempt)
        .execute(&app.pg)
        .await?;
    Ok(())
}

async fn consumer_headers(app: &App, account: Uuid) -> Result<axum::http::HeaderMap> {
    let token = digest(Uuid::new_v4().as_bytes());
    sqlx::query("INSERT INTO tokens VALUES($1,$2,'consumer',now()+interval '1 hour',false)")
        .bind(digest(token.as_bytes()))
        .bind(account)
        .execute(&app.pg)
        .await?;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    Ok(headers)
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn consumer_identity_reports_authenticated_scope() -> Result<()> {
    use reqwest::StatusCode;
    use serde_json::Value;

    let (primary, schema, app, _) = test_database().await?;
    let tenant = Uuid::new_v4();
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'identity-owner')")
        .bind(tenant)
        .execute(&app.pg)
        .await?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/v1/me", listener.local_addr()?);
    let router = crate::peers::routes().with_state(app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    let client = reqwest::Client::builder().no_proxy().build()?;
    assert_eq!(
        client.get(&url).send().await?.status(),
        StatusCode::UNAUTHORIZED
    );
    let key = hex::encode(app.signer.verifying_key().to_bytes());
    for scope in [
        "consumer",
        "consumer_read",
        "enroll",
        "audit",
        "catalog",
        "metrics",
    ] {
        let token = digest(Uuid::new_v4().as_bytes());
        let token_digest = digest(token.as_bytes());
        sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,$3,now()+interval '1 hour')")
            .bind(&token_digest).bind(tenant).bind(scope).execute(&app.pg).await?;
        let get = || client.get(&url).bearer_auth(&token).send();
        let response = get().await?;
        if matches!(scope, "consumer" | "consumer_read") {
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.json::<Value>().await?,
                json!({
                    "tenant": tenant,
                    "scope": scope,
                    "dispatch_public": key,
                    "result_segment_evidence": true,
                    "result_direct_rendezvous": true
                })
            );
            sqlx::query("UPDATE accounts SET disabled=true WHERE id=$1")
                .bind(tenant)
                .execute(&app.pg)
                .await?;
            assert_eq!(get().await?.status(), StatusCode::FORBIDDEN);
            sqlx::query("UPDATE accounts SET disabled=false WHERE id=$1")
                .bind(tenant)
                .execute(&app.pg)
                .await?;
            sqlx::query("UPDATE tokens SET consumed=true WHERE digest=$1")
                .bind(&token_digest)
                .execute(&app.pg)
                .await?;
            assert_eq!(get().await?.status(), StatusCode::FORBIDDEN);
        } else {
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{scope}");
        }
    }
    server.abort();
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn machine_connection_lookup_is_exact_account_scoped_and_current() -> Result<()> {
    use axum::{
        Json,
        extract::{Query, State},
        http::StatusCode,
        response::IntoResponse,
    };
    use compute_protocol::machines::MachineSearch;

    let (primary, schema, app, _) = test_database().await?;
    let owner = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let target = Uuid::new_v4();
    let decoy = Uuid::new_v4();
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'machine-owner'),($2,'other-owner')")
        .bind(owner)
        .bind(foreign)
        .execute(&app.pg)
        .await?;
    sqlx::query(
        "INSERT INTO nodes(id,owner_id,fingerprint,label)
         VALUES($1,$3,$1::uuid::text,NULL),($2,$3,$2::uuid::text,$1::uuid::text)",
    )
    .bind(target)
    .bind(decoy)
    .bind(owner)
    .execute(&app.pg)
    .await?;
    let token = digest(Uuid::new_v4().as_bytes());
    sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,'consumer_read',now()+interval '1 hour')")
        .bind(digest(token.as_bytes()))
        .bind(owner)
        .execute(&app.pg)
        .await?;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    let foreign_headers = consumer_headers(&app, foreign).await?;
    let exact = |headers| async {
        crate::machines::list(
            State(app.clone()),
            headers,
            Query(MachineSearch {
                q: None,
                after: None,
                id: Some(target),
            }),
        )
        .await
        .map_err(|error| error.into_response().status())
    };
    let Json(first) = exact(headers.clone()).await.expect("owned machine");
    assert_eq!(first.machines.len(), 1);
    assert_eq!(first.machines[0].id, target);
    assert!(first.machines[0].last_seen.is_none());
    assert!(!first.machines[0].online);
    assert!(first.next_after.is_none());
    assert!(!first.can_rename);

    let Json(other) = exact(foreign_headers).await.expect("foreign lookup");
    assert!(other.machines.is_empty());
    let mixed = crate::machines::list(
        State(app.clone()),
        headers.clone(),
        Query(MachineSearch {
            q: Some(target.to_string()),
            after: None,
            id: Some(target),
        }),
    )
    .await;
    assert_eq!(
        mixed.err().unwrap().into_response().status(),
        StatusCode::BAD_REQUEST
    );

    sqlx::query("UPDATE nodes SET last_seen=clock_timestamp() WHERE id=$1")
        .bind(target)
        .execute(&app.pg)
        .await?;
    let Json(connected) = exact(headers.clone()).await.expect("connected machine");
    assert!(connected.machines[0].online);
    assert!(connected.machines[0].last_seen.is_some());

    sqlx::query("UPDATE nodes SET last_seen=clock_timestamp()-interval '1 hour' WHERE id=$1")
        .bind(target)
        .execute(&app.pg)
        .await?;
    let Json(stale) = exact(headers.clone()).await.expect("stale machine");
    assert!(!stale.machines[0].online);
    assert!(stale.machines[0].last_seen.is_some());

    sqlx::query("UPDATE nodes SET revoked=true,last_seen=clock_timestamp() WHERE id=$1")
        .bind(target)
        .execute(&app.pg)
        .await?;
    let Json(revoked) = exact(headers).await.expect("revoked machine");
    assert!(revoked.machines[0].revoked);
    assert!(!revoked.machines[0].online);
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

async fn check_browser_transfer_history(
    app: &App,
    customer: Uuid,
    provider: Uuid,
    earlier_attempt: Uuid,
    permit: &compute_protocol::peer::Permit,
) -> Result<()> {
    use crate::console::{AttemptTransferQuery, attempt_transfers};
    use axum::{
        extract::{Path, Query, State},
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
    };
    let read = |headers, attempt, after| {
        attempt_transfers(
            State(app.clone()),
            headers,
            Path(attempt),
            Query(AttemptTransferQuery { after }),
        )
    };
    let consumer = consumer_headers(app, customer).await?;
    let bearer = consumer["authorization"]
        .to_str()?
        .strip_prefix("Bearer ")
        .context("expected bearer")?;
    let cookie = Uuid::new_v4().simple().to_string().repeat(2);
    sqlx::query(
        "INSERT INTO console_sessions(digest,credential,account,scope,expires)
         VALUES($1,$2,$3,'consumer',now()+interval '10 minutes')",
    )
    .bind(digest(cookie.as_bytes()))
    .bind(digest(bearer.as_bytes()))
    .bind(customer)
    .execute(&app.pg)
    .await?;
    let browser = HeaderMap::from_iter([
        (
            axum::http::header::COOKIE,
            format!("__Host-pool-console={cookie}").parse()?,
        ),
        ("sec-fetch-site".parse()?, "same-origin".parse()?),
        ("x-compute-console".parse()?, "1".parse()?),
    ]);
    let received = read(browser.clone(), permit.attempt, None)
        .await
        .map_err(|_| anyhow::anyhow!("consumer browser transfer history denied"))?;
    let report = serde_json::to_value(received.0)?;
    let winner = report["transfers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(permit.transfer))
        .context("missing verified receipt")?;
    assert_eq!(winner["verified_output"], true);
    assert_eq!(winner["resume_offset_bytes"], 0);
    assert_eq!(winner["segment_bytes"], permit.bytes);
    assert!(winner["receipt_at"].is_string());
    assert_eq!(winner.as_object().unwrap().len(), 10);
    assert!(!report.to_string().contains(&permit.result_recipient));
    let provider_view = read(consumer_headers(app, provider).await?, permit.attempt, None)
        .await
        .map_err(|_| anyhow::anyhow!("provider transfer history denied"))?;
    assert_eq!(serde_json::to_value(provider_view.0)?, report);

    sqlx::query(
        "INSERT INTO transfer_grants(id,attempt,issued_at,kind,permit)
         SELECT gen_random_uuid(),$1,'2000-01-01T00:00:00Z','input','{\"private_test\":true}'
         FROM generate_series(1,26)",
    )
    .bind(earlier_attempt)
    .execute(&app.pg)
    .await?;
    let first = read(browser.clone(), earlier_attempt, None)
        .await
        .map_err(|_| anyhow::anyhow!("transfer first page denied"))?;
    let first = serde_json::to_value(first.0)?;
    let rows = first["transfers"].as_array().unwrap();
    assert_eq!(rows.len(), 25);
    assert!(
        rows.windows(2)
            .all(|pair| pair[0]["id"].as_str() < pair[1]["id"].as_str())
    );
    assert_eq!(first["next_after"], rows[24]["id"]);
    assert!(!first.to_string().contains("private_test"));
    let cursor: Uuid = serde_json::from_value(first["next_after"].clone())?;
    let next = read(browser.clone(), earlier_attempt, Some(cursor))
        .await
        .map_err(|_| anyhow::anyhow!("transfer next page denied"))?;
    let next = serde_json::to_value(next.0)?;
    assert!(next["next_after"].is_null());
    assert!(
        next["transfers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| !rows.contains(row))
    );
    assert!(!next["transfers"].as_array().unwrap().is_empty());

    let stranger = Uuid::new_v4();
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2)")
        .bind(stranger)
        .bind(stranger.to_string())
        .execute(&app.pg)
        .await?;
    let operator_secret = Uuid::new_v4().simple().to_string().repeat(2);
    sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,'audit',now()+interval '10 minutes')")
        .bind(digest(operator_secret.as_bytes())).bind(stranger).execute(&app.pg).await?;
    let mut operator = HeaderMap::new();
    operator.insert(
        "authorization",
        format!("Bearer {operator_secret}").parse()?,
    );
    let mut cross_site = browser.clone();
    cross_site.insert("sec-fetch-site", "cross-site".parse()?);
    for (credentials, after, expected) in [
        (browser, Some(cursor), StatusCode::NOT_FOUND),
        (
            consumer_headers(app, stranger).await?,
            None,
            StatusCode::NOT_FOUND,
        ),
        (cross_site, None, StatusCode::UNAUTHORIZED),
        (operator, None, StatusCode::FORBIDDEN),
    ] {
        let error = read(credentials, permit.attempt, after)
            .await
            .err()
            .context("unavailable transfer history was disclosed")?;
        assert_eq!(error.into_response().status(), expected);
    }
    Ok(())
}

async fn check_queue_expiry(app: &App, tenant: Uuid, retry_job: Uuid, def: JobDef) -> Result<()> {
    let now = UtcInstant::now();
    let mut large = def.clone();
    large.tasks.resize(515, large.tasks[0].clone());
    let mut setup = app.pg.begin().await?;
    let initial_job = db::materialize(
        &mut setup,
        tenant,
        &large,
        None,
        now - Duration::hours(1),
        1,
        "eligible",
    )
    .await?
    .context("missing queued fixture job")?;
    sqlx::query("UPDATE tasks SET retry_until=now()+interval '1 hour' WHERE job=$1 AND shard=514")
        .bind(initial_job)
        .execute(&mut *setup)
        .await?;
    sqlx::query(
        "UPDATE tasks SET retry_until=now()-interval '1 minute',
         gpu_retry=CASE WHEN shard=0 THEN '{\"outcome\":\"retry_queued\"}'::jsonb END
         WHERE job=$1",
    )
    .bind(retry_job)
    .execute(&mut *setup)
    .await?;
    let schedule = Uuid::new_v4();
    let due = now - Duration::seconds(1);
    sqlx::query(
        "INSERT INTO schedules(id,tenant,definition,timing,next_at) VALUES($1,$2,$3,$4,$5)",
    )
    .bind(schedule)
    .bind(tenant)
    .bind(serde_json::to_value(def)?)
    .bind(json!({"kind":"once","at":due}))
    .bind(due)
    .execute(&mut *setup)
    .await?;
    setup.commit().await?;

    let mut busy = app.pg.begin().await?;
    sqlx::query("SELECT id FROM tasks WHERE job=$1 AND shard=0 FOR UPDATE")
        .bind(initial_job)
        .execute(&mut *busy)
        .await?;
    let queued = || {
        sqlx::query_scalar::<_, i32>(
            "SELECT shard FROM tasks WHERE job=$1 AND state='queued' ORDER BY shard",
        )
        .bind(initial_job)
        .fetch_all(&app.pg)
    };
    let timeout = std::time::Duration::from_secs(5);
    tokio::time::timeout(timeout, db::tick(app)).await??;
    assert_eq!(queued().await?, [0, 513, 514]);
    let retries: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT state,gpu_retry->>'outcome' FROM tasks WHERE job=$1 ORDER BY shard")
            .bind(retry_job)
            .fetch_all(&app.pg)
            .await?;
    assert_eq!(
        retries,
        [
            ("failed".into(), Some("retry_deadline".into())),
            ("expired".into(), None)
        ]
    );
    let scheduled_jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM jobs j JOIN occurrences o ON o.id=j.occurrence WHERE o.schedule_id=$1",
    )
    .bind(schedule)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(scheduled_jobs, 1);

    tokio::time::timeout(timeout, async {
        tokio::try_join!(db::tick(app), db::tick(app))
    })
    .await??;
    assert_eq!(queued().await?, [0, 514]);
    busy.commit().await?;
    db::tick(app).await?;
    assert_eq!(queued().await?, [514]);
    Ok(())
}

async fn check_job_overview(
    app: &App,
    tenant: Uuid,
    other: Uuid,
    old_job: Uuid,
    node: Uuid,
    mut definition: JobDef,
) -> Result<()> {
    use axum::{
        extract::{Query, State},
        response::IntoResponse,
    };
    definition.tasks.truncate(1);
    definition.concurrency = 1;
    let mut tx = app.pg.begin().await?;
    let mut pickup_jobs = vec![old_job];
    for index in 0..103 {
        let queued = db::materialize(
            &mut tx,
            tenant,
            &definition,
            None,
            UtcInstant::now(),
            1,
            "eligible",
        )
        .await?
        .context("missing queued job")?;
        if index < 6 {
            pickup_jobs.push(queued);
        }
    }
    let foreign = db::materialize(
        &mut tx,
        other,
        &definition,
        None,
        UtcInstant::now(),
        1,
        "eligible",
    )
    .await?
    .context("missing foreign job")?;
    sqlx::query("UPDATE jobs SET created=now()-interval '30 days' WHERE id=$1")
        .bind(old_job)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE tasks SET state='failed' WHERE job IN ($1,$2)")
        .bind(old_job)
        .bind(foreign)
        .execute(&mut *tx)
        .await?;
    let urgent = pickup_jobs[1];
    let retry_deadline: UtcInstant = sqlx::query_scalar(
        "UPDATE tasks SET retry_until=now()+interval '20 seconds' WHERE job=$1 RETURNING retry_until",
    )
    .bind(urgent)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let headers = consumer_headers(app, tenant).await?;
    let foreign_headers = consumer_headers(app, other).await?;
    let summary = |h| crate::api::job_overview(State(app.clone()), h);
    let unauthenticated = summary(axum::http::HeaderMap::new()).await.unwrap_err();
    assert_eq!(
        unauthenticated.into_response().status(),
        axum::http::StatusCode::UNAUTHORIZED,
    );
    let report = summary(headers.clone())
        .await
        .map_err(|_| anyhow::anyhow!("overview denied"))?
        .0;
    let sections = &report["sections"];
    assert_eq!(sections["recent"]["count"], 104);
    assert_eq!(sections["recent"]["jobs"].as_array().unwrap().len(), 6);
    assert_eq!(sections["active"]["count"], 103);
    assert_eq!(sections["attention"]["count"], 1);
    assert_eq!(sections["attention"]["jobs"][0]["job"], json!(old_job));
    assert_eq!(sections["ready"], json!({"count":0,"jobs":[]}));
    assert_eq!(sections["queued"]["jobs"][0]["job"], json!(urgent));
    let deadline_value = |row: &serde_json::Value| {
        serde_json::from_value::<UtcInstant>(row["first_start_deadline"].clone())
    };
    assert_eq!(
        deadline_value(&sections["queued"]["jobs"][0])?,
        retry_deadline
    );
    assert!(deadline_value(&sections["queued"]["jobs"][1])? > retry_deadline);
    let urgent_status = crate::api::status(
        State(app.clone()),
        headers.clone(),
        axum::extract::Path(urgent),
        Query(crate::api::JobTasksQuery {
            ..Default::default()
        }),
    )
    .await
    .map_err(|_| anyhow::anyhow!("queued job status denied"))?
    .0;
    assert_eq!(deadline_value(&urgent_status["detail"])?, retry_deadline);
    assert_eq!(
        serde_json::from_value::<UtcInstant>(urgent_status["tasks"][0]["start_deadline"].clone())?,
        retry_deadline,
    );
    assert_ne!(
        urgent_status["detail"]["deadline"],
        urgent_status["tasks"][0]["start_deadline"]
    );
    let first_page = crate::api::jobs(
        State(app.clone()),
        headers.clone(),
        Query(crate::api::AfterCursor { after: None }),
    )
    .await
    .map_err(|_| anyhow::anyhow!("first page denied"))?
    .0;
    assert_eq!(first_page.len(), 100);
    assert!(first_page.iter().all(|job| job["job"] != json!(old_job)));
    let history = crate::api::job_history(
        State(app.clone()),
        headers.clone(),
        Query(serde_json::from_value(json!({"q":urgent.to_string()}))?),
    )
    .await
    .map_err(|_| anyhow::anyhow!("queued job history denied"))?
    .0;
    assert_eq!(
        deadline_value(&serde_json::to_value(history)?["jobs"][0])?,
        retry_deadline,
    );
    for filter in ["attention", "ready", "running", "active"] {
        let page = crate::api::job_history(
            State(app.clone()),
            headers.clone(),
            Query(serde_json::from_value(json!({"status":filter}))?),
        )
        .await
        .map_err(|_| anyhow::anyhow!("history filter denied"))?
        .0;
        let page = serde_json::to_value(page)?;
        let rows = page["jobs"].as_array().unwrap();
        let expected = sections[filter]["count"].as_u64().unwrap().min(100);
        assert_eq!(rows.len() as u64, expected);
        if filter == "attention" {
            assert_eq!(rows[0]["job"], json!(old_job));
        }
    }
    let other_report = summary(foreign_headers)
        .await
        .map_err(|_| anyhow::anyhow!("other overview denied"))?
        .0;
    assert_eq!(other_report["sections"]["recent"]["count"], 1);
    assert_eq!(
        other_report["sections"]["attention"]["jobs"][0]["job"],
        json!(foreign)
    );

    let mut tx = app.pg.begin().await?;
    sqlx::query("UPDATE nodes SET peer=$2 WHERE id=$1")
        .bind(node)
        .bind(json!({"id":"ab".repeat(32),"direct":[]}))
        .execute(&mut *tx)
        .await?;
    for (index, job) in pickup_jobs.iter().enumerate() {
        let task: Uuid = sqlx::query_scalar(
            "UPDATE tasks SET fence=1,state='awaiting_delivery',output_sha=$2
             WHERE job=$1 AND shard=0 RETURNING id",
        )
        .bind(job)
        .bind("a".repeat(64))
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,result_until)
             VALUES($1,$2,$3,1,'{}','awaiting_delivery',now(),now(),now()+$4*interval '1 hour')",
        )
        .bind(Uuid::new_v4())
        .bind(node)
        .bind(task)
        .bind((index + 1) as f64)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let report = summary(headers.clone())
        .await
        .map_err(|_| anyhow::anyhow!("pickup overview denied"))?
        .0;
    let ready = &report["sections"]["ready"];
    assert_eq!(ready["count"], 7);
    assert_eq!(
        ready["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["job"].clone())
            .collect::<Vec<_>>(),
        pickup_jobs[..6]
            .iter()
            .map(|job| json!(job))
            .collect::<Vec<_>>()
    );

    // A pickup window can expire between refreshes before a cleanup worker changes the state.
    sqlx::query(
        "UPDATE attempts a SET result_until=now()-interval '1 minute'
         FROM tasks t WHERE a.task=t.id AND a.fence=t.fence AND t.job=$1",
    )
    .bind(old_job)
    .execute(&app.pg)
    .await?;
    let report = summary(headers)
        .await
        .map_err(|_| anyhow::anyhow!("expired pickup overview denied"))?
        .0;
    let sections = &report["sections"];
    assert_eq!(sections["ready"]["count"], 6);
    assert_eq!(sections["ready"]["jobs"][0]["job"], json!(pickup_jobs[1]));
    assert_eq!(sections["ready"]["jobs"][5]["job"], json!(pickup_jobs[6]));
    assert_eq!(sections["attention"]["count"], 1);
    assert_eq!(sections["attention"]["jobs"][0]["job"], json!(old_job));
    Ok(())
}

async fn check_provider_reconnect_status(app: &App, manifest: &Manifest) -> Result<()> {
    use axum::extract::{Path, Query, State};

    let headers = consumer_headers(app, manifest.tenant).await?;
    let status = async |needs_attention| {
        crate::api::status(
            State(app.clone()),
            headers.clone(),
            Path(manifest.job),
            Query(crate::api::JobTasksQuery {
                needs_attention,
                ..Default::default()
            }),
        )
        .await
        .map(|response| response.0)
        .map_err(|_| anyhow::anyhow!("job status rejected during provider recovery"))
    };
    sqlx::query("UPDATE nodes SET last_seen=clock_timestamp() WHERE id=$1")
        .bind(manifest.node)
        .execute(&app.pg)
        .await?;
    let running = status(false).await?;
    assert_eq!(running["tasks"][0]["stage"], "started");
    assert_eq!(running["detail"]["recovering_tasks"], 0);

    let seen: UtcInstant = sqlx::query_scalar(
        "UPDATE nodes SET last_seen=clock_timestamp()-interval '31 seconds' WHERE id=$1 RETURNING last_seen",
    )
    .bind(manifest.node)
    .fetch_one(&app.pg)
    .await?;
    db::tick(app).await?;
    let waiting = status(false).await?;
    let task = &waiting["tasks"][0];
    assert_eq!(task["attempt"], json!(manifest.attempt));
    assert_eq!(task["attempt_state"], "started");
    assert_eq!(task["stage"], "recovering");
    assert_eq!(
        serde_json::from_value::<UtcInstant>(task["provider_last_seen"].clone())?,
        seen
    );
    assert_eq!(
        task["reconnect_until"],
        running["tasks"][0]["reconnect_until"]
    );
    assert_eq!(
        waiting["detail"]["task_states"],
        running["detail"]["task_states"]
    );
    assert_eq!(waiting["detail"]["recovering_tasks"], 1);
    assert_eq!(status(true).await?["tasks"], json!([task]));
    let report = crate::api::job_overview(State(app.clone()), headers.clone())
        .await
        .map_err(|_| anyhow::anyhow!("recovery overview denied"))?
        .0;
    let attention = report["sections"]["attention"]["jobs"]
        .as_array()
        .context("missing attention jobs")?;
    let job = attention
        .iter()
        .find(|job| job["job"] == json!(manifest.job))
        .context("recovering job missing from attention")?;
    assert_eq!(job["task_states"]["recovering"], 1);

    sqlx::query("UPDATE nodes SET last_seen=clock_timestamp() WHERE id=$1")
        .bind(manifest.node)
        .execute(&app.pg)
        .await?;
    let reconnected = status(false).await?;
    assert_eq!(reconnected["tasks"][0]["stage"], "started");
    assert_eq!(reconnected["tasks"][0]["attempt"], json!(manifest.attempt));
    assert_eq!(reconnected["detail"]["recovering_tasks"], 0);
    assert_eq!(status(true).await?["tasks"], json!([]));
    Ok(())
}

async fn check_job_status(
    app: &App,
    tenant: Uuid,
    other: Uuid,
    first_job: Uuid,
    node: Uuid,
    mut job: JobDef,
) -> Result<()> {
    use crate::api::{JobTasksQuery, status};
    use axum::{
        extract::{Path, Query, State},
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
    };

    let mut tx = app.pg.begin().await?;
    let foreign = db::materialize(&mut tx, other, &job, None, UtcInstant::now(), 1, "eligible")
        .await?
        .context("missing foreign job")?;
    sqlx::query("UPDATE admission_limits SET outstanding_tasks=10002 WHERE tenant=$1")
        .bind(tenant)
        .execute(&mut *tx)
        .await?;
    job.tasks.resize(10_000, job.tasks[0].clone());
    for (shard, task) in job.tasks.iter_mut().enumerate() {
        task.input_sha256 = digest(&shard.to_le_bytes());
    }
    job.validate()?;
    let large = db::materialize(
        &mut tx,
        tenant,
        &job,
        None,
        UtcInstant::now(),
        1,
        "eligible",
    )
    .await?
    .context("missing array job")?;
    let task_of = |id, shard| {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM tasks WHERE job=$1 AND shard=$2")
            .bind(id)
            .bind(shard)
    };
    let last = task_of(large, 9_999).fetch_one(&mut *tx).await?;
    let pickup_task = task_of(large, 9_997).fetch_one(&mut *tx).await?;
    let foreign_cursor = task_of(foreign, 0).fetch_one(&mut *tx).await?;
    let other_job_cursor = task_of(first_job, 0).fetch_one(&mut *tx).await?;
    let previous = Uuid::new_v4();
    let attempt = Uuid::new_v4();
    let sha = digest(b"output");
    let receipt = serde_json::to_value(Finish {
        gpu: None,
        attempt,
        fence: 2,
        cpu_us: 81,
        boot_id: Uuid::new_v4(),
        cgroup: workload_name(node, attempt),
        output_sha256: sha.clone(),
        output_bytes: 48,
    })?;
    sqlx::query(
        "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,receipt)
                 VALUES($1,$2,$3,1,'{}','terminated',now(),now(),NULL),
                       ($4,$2,$3,2,'{}','accepted',now(),now(),$5)",
    )
    .bind(previous)
    .bind(node)
    .bind(last)
    .bind(attempt)
    .bind(&receipt)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE tasks SET fence=2,accepted=$2,state='accepted',output_sha=$3 WHERE id=$1")
        .bind(last)
        .bind(attempt)
        .bind(&sha)
        .execute(&mut *tx)
        .await?;
    let pickup_deadline = sqlx::query_scalar::<_, UtcInstant>(
        "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,result_until)
         VALUES($1,$2,$3,1,'{}','awaiting_delivery',now(),now(),now()+interval '1 hour')
         RETURNING result_until",
    )
    .bind(Uuid::new_v4())
    .bind(node)
    .bind(pickup_task)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE tasks SET fence=1,state='awaiting_delivery',output_sha=$2 WHERE id=$1")
        .bind(pickup_task)
        .bind(&sha)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE nodes SET peer=$2 WHERE id=$1")
        .bind(node)
        .bind(json!({"id":"ab".repeat(32),"direct":[]}))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let headers = consumer_headers(app, tenant).await?;
    let foreign_headers = consumer_headers(app, other).await?;
    let task_page = |h: HeaderMap, id, after, ready_only| {
        status(
            State(app.clone()),
            h,
            Path(id),
            Query(JobTasksQuery {
                after,
                ready_only,
                ..Default::default()
            }),
        )
    };
    let page = |h, id, after| task_page(h, id, after, false);
    let pickup = task_page(headers.clone(), large, None, true)
        .await
        .map_err(|_| anyhow::anyhow!("pickup filter denied"))?
        .0;
    assert_eq!(pickup["detail"]["task_count"], 10_000);
    assert_eq!(pickup["detail"]["ready_to_collect"], 1);
    let ready = pickup["tasks"].as_array().context("missing ready tasks")?;
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0]["task"], json!(pickup_task));
    assert_eq!(ready[0]["shard"], 9_997);
    assert_eq!(ready[0]["can_download"], true);
    assert!(pickup["next_after"].is_null());
    let overview = crate::api::job_overview(State(app.clone()), headers.clone())
        .await
        .map_err(|_| anyhow::anyhow!("pickup overview denied"))?
        .0;
    assert_eq!(overview["sections"]["ready"]["count"], 1);
    assert_eq!(
        overview["sections"]["ready"]["jobs"][0]["job"],
        json!(large)
    );
    let after_pickup = task_page(headers.clone(), large, Some(pickup_task), true)
        .await
        .map_err(|_| anyhow::anyhow!("pickup cursor denied"))?
        .0;
    assert_eq!(after_pickup["tasks"], json!([]));
    let mut after = None;
    for index in 0..100 {
        let response = page(headers.clone(), large, after)
            .await
            .map_err(|_| anyhow::anyhow!("array status denied"))?
            .0;
        assert_eq!(response["job"], json!(large));
        assert_eq!(response["detail"]["ready_to_collect"], 1);
        assert!(response["detail"]["definition"].get("tasks").is_none());
        assert_eq!(
            serde_json::from_value::<UtcInstant>(
                response["detail"]["first_pickup_deadline"].clone()
            )?,
            pickup_deadline
        );
        assert!(serde_json::to_vec(&response)?.len() < 64 * 1024);
        let tasks = response["tasks"].as_array().context("missing tasks")?;
        assert_eq!(tasks.len(), 100);
        for (i, task) in tasks.iter().enumerate() {
            let shard = index * 100 + i;
            assert_eq!(task["shard"], json!(shard));
            assert_eq!(task["input"]["input_sha256"], job.tasks[shard].input_sha256);
        }
        after = serde_json::from_value(response["next_after"].clone())?;
        if index == 99 {
            assert_eq!(after, None);
            assert_eq!(tasks[99]["task"], json!(last));
            assert_eq!(tasks[99]["attempt_history"], json!([previous, attempt]));
            assert_eq!(tasks[99]["receipt"], receipt);
            assert_eq!(tasks[99]["output_sha256"], json!(sha));
        } else {
            assert_eq!(json!(after), tasks[99]["task"]);
        }
    }
    let tail = page(headers.clone(), large, Some(last))
        .await
        .map_err(|_| anyhow::anyhow!("array tail denied"))?
        .0;
    assert_eq!(tail["job"], json!(large));
    assert_eq!(tail["tasks"], json!([]));
    assert!(tail["next_after"].is_null());
    assert_eq!(tail["detail"]["task_count"], 10_000);
    let exact = |h, id, number| {
        status(
            State(app.clone()),
            h,
            Path(id),
            Query(JobTasksQuery {
                task_number: Some(number),
                ..Default::default()
            }),
        )
    };
    let found = exact(headers.clone(), large, 10_000)
        .await
        .map_err(|_| anyhow::anyhow!("exact task lookup denied"))?
        .0;
    assert_eq!(found["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(found["tasks"][0]["task"], json!(last));
    assert_eq!(found["tasks"][0]["shard"], 9999);
    assert_eq!(found["detail"]["task_count"], 10_000);
    assert!(found["next_after"].is_null());
    let missing = exact(headers.clone(), first_job, 10_000)
        .await
        .map_err(|_| anyhow::anyhow!("lookup of a missing task denied"))?
        .0;
    assert_eq!(missing["tasks"], json!([]));
    assert!(missing["next_after"].is_null());
    assert_eq!(
        exact(foreign_headers.clone(), large, 10_000)
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::NOT_FOUND
    );
    for query in [
        JobTasksQuery {
            task_number: Some(0),
            ..Default::default()
        },
        JobTasksQuery {
            task_number: Some(10_001),
            ..Default::default()
        },
        JobTasksQuery {
            task_number: Some(1),
            after: Some(last),
            ..Default::default()
        },
        JobTasksQuery {
            task_number: Some(1),
            needs_attention: true,
            ..Default::default()
        },
    ] {
        let rejected = status(
            State(app.clone()),
            headers.clone(),
            Path(large),
            Query(query),
        )
        .await;
        assert_eq!(
            rejected.unwrap_err().into_response().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    for result in [
        page(headers.clone(), large, Some(foreign_cursor)).await,
        page(headers.clone(), large, Some(other_job_cursor)).await,
        page(headers.clone(), Uuid::new_v4(), None).await,
        page(foreign_headers.clone(), large, None).await,
        task_page(headers.clone(), large, Some(foreign_cursor), true).await,
        task_page(foreign_headers.clone(), large, None, true).await,
    ] {
        assert_eq!(
            result.unwrap_err().into_response().status(),
            StatusCode::NOT_FOUND
        );
    }
    sqlx::query("UPDATE attempts SET result_until=now()-interval '1 second' WHERE task=$1")
        .bind(pickup_task)
        .execute(&app.pg)
        .await?;
    let expired_pickup = task_page(headers.clone(), large, None, true)
        .await
        .map_err(|_| anyhow::anyhow!("expired pickup filter denied"))?
        .0;
    assert_eq!(expired_pickup["detail"]["ready_to_collect"], 0);
    assert!(expired_pickup["detail"]["first_pickup_deadline"].is_null());
    assert_eq!(expired_pickup["tasks"], json!([]));
    let overview = crate::api::job_overview(State(app.clone()), headers.clone())
        .await
        .map_err(|_| anyhow::anyhow!("expired pickup overview denied"))?
        .0;
    assert_eq!(overview["sections"]["ready"]["count"], 0);
    assert_eq!(
        overview["sections"]["attention"]["jobs"][0]["job"],
        json!(large)
    );
    sqlx::query(
        "UPDATE tasks SET state=CASE shard % 3 WHEN 0 THEN 'failed' WHEN 1 THEN 'expired'
                  ELSE 'completed_uncollected' END
         WHERE job=$1 AND shard BETWEEN 9200 AND 9302",
    )
    .bind(large)
    .execute(&app.pg)
    .await?;
    let attention = |h, after| {
        crate::api::status(
            State(app.clone()),
            h,
            Path(large),
            Query(JobTasksQuery {
                after,
                needs_attention: true,
                ..Default::default()
            }),
        )
    };
    let flagged = attention(headers.clone(), None)
        .await
        .map_err(|err| {
            anyhow::anyhow!(
                "attention filter denied with {}",
                err.into_response().status()
            )
        })?
        .0;
    let next = serde_json::from_value(flagged["next_after"].clone())?;
    let remaining = attention(headers.clone(), Some(next))
        .await
        .map_err(|err| {
            anyhow::anyhow!(
                "attention continuation denied with {}",
                err.into_response().status()
            )
        })?
        .0;
    let results = flagged["tasks"]
        .as_array()
        .context("missing filtered tasks")?
        .iter()
        .chain(
            remaining["tasks"]
                .as_array()
                .context("missing filtered tail")?,
        );
    assert_eq!(
        results
            .clone()
            .map(|row| row["shard"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        (9200..9303).collect::<Vec<_>>()
    );
    assert!(results.clone().all(|row| matches!(
        row["state"].as_str(),
        Some("failed" | "expired" | "completed_uncollected")
    )));
    assert!(
        results
            .filter(|row| row["state"] == "expired")
            .all(|row| row["start_deadline"].is_string())
    );
    assert!(remaining["next_after"].is_null());
    assert_eq!(flagged["detail"]["task_count"], 10_000);
    assert_eq!(
        attention(foreign_headers.clone(), Some(next))
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        attention(headers.clone(), Some(foreign_cursor))
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::NOT_FOUND
    );
    let conflict = crate::api::status(
        State(app.clone()),
        headers.clone(),
        Path(large),
        Query(JobTasksQuery {
            ready_only: true,
            needs_attention: true,
            ..Default::default()
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(
        conflict.into_response().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let private_payload = json!({"private_diagnostic":"must not appear in task status"});
    let mut tx = app.pg.begin().await?;
    db::event(
        &mut tx,
        "result.copy_lost",
        previous,
        private_payload.clone(),
    )
    .await?;
    tx.commit().await?;
    let accepted = exact(headers.clone(), large, 10_000)
        .await
        .map_err(|_| anyhow::anyhow!("lookup of verified result denied"))?
        .0;
    assert!(
        accepted["tasks"][0]["issue"].is_null(),
        "ignore events from earlier attempts"
    );

    for (shard, fence, attempt_state, code) in [
        (9201, 2_i64, "terminated", "result.lost"),
        (9204, 2, "terminated", "attempt.fenced"),
        (9200, 1, "completed_uncollected", "result.pickup_expired"),
        (9999, 2, "accepted", "result.copy_lost"),
    ] {
        let mut tx = app.pg.begin().await?;
        let issue_attempt = if shard == 9999 {
            attempt
        } else {
            let task = task_of(large, shard).fetch_one(&mut *tx).await?;
            sqlx::query("UPDATE tasks SET fence=$2 WHERE id=$1")
                .bind(task)
                .bind(fence)
                .execute(&mut *tx)
                .await?;
            sqlx::query_scalar(
                "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until)
                 VALUES(gen_random_uuid(),$1,$2,1,'{}',$3,now(),now()) RETURNING id",
            )
            .bind(node)
            .bind(task)
            .bind(attempt_state)
            .fetch_one(&mut *tx)
            .await?
        };
        db::event(&mut tx, code, issue_attempt, private_payload.clone()).await?;
        tx.commit().await?;
        let response = exact(headers.clone(), large, shard + 1)
            .await
            .map_err(|_| anyhow::anyhow!("lookup of audit outcome denied"))?
            .0;
        let issue = &response["tasks"][0]["issue"];
        assert_eq!(issue["code"], code);
        assert_eq!(issue["attempt"], json!(issue_attempt));
        assert!(issue["recorded_at"].is_string());
        assert_eq!(issue.as_object().unwrap().len(), 3);
        assert!(!response.to_string().contains("private_diagnostic"));
    }
    let cancel = |h: HeaderMap, id| crate::api::cancel(State(app.clone()), h, Path(id));
    assert_eq!(
        cancel(foreign_headers, large)
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::NOT_FOUND,
    );
    let executing_task = task_of(large, 9998).fetch_one(&app.pg).await?;
    let executing_attempt = Uuid::new_v4();
    let mut tx = app.pg.begin().await?;
    sqlx::query("UPDATE tasks SET state='expired' WHERE job=$1 AND state='queued'")
        .bind(large)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE tasks SET state='leased',fence=1 WHERE id=$1")
        .bind(executing_task)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until)
         VALUES($1,$2,$3,1,'{}','started',now(),now())",
    )
    .bind(executing_attempt)
    .bind(node)
    .bind(executing_task)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE attempts SET state='termination_unconfirmed' WHERE id=$1")
        .bind(previous)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE tasks SET state='expired' WHERE job=$1 AND state='queued'")
        .bind(first_job)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let get_head = || async {
        Ok::<serde_json::Value, anyhow::Error>(
            page(headers.clone(), large, None)
                .await
                .map_err(|_| anyhow::anyhow!("job status denied"))?
                .0,
        )
    };
    let head = get_head().await?;
    assert!(
        head["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|task| task["state"] == "expired")
    );
    assert_eq!(
        head["detail"]["cancellation"],
        json!({"can_request":true,"awaiting_provider":0,"unconfirmed":1}),
    );
    let token = digest(Uuid::new_v4().as_bytes());
    sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,'consumer_read',now()+interval '1 hour')")
        .bind(digest(token.as_bytes()))
        .bind(tenant)
        .execute(&app.pg)
        .await?;
    let mut read_only = HeaderMap::new();
    read_only.insert("authorization", format!("Bearer {token}").parse()?);
    let view = page(read_only.clone(), large, None).await.unwrap().0;
    assert_eq!(view["detail"]["cancelled"], false);
    assert_eq!(
        view["detail"]["cancellation"],
        json!({"can_request":false,"awaiting_provider":0,"unconfirmed":1}),
    );
    assert_eq!(
        cancel(read_only, large)
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::FORBIDDEN,
    );
    let (one, two) = tokio::join!(
        cancel(headers.clone(), large),
        cancel(headers.clone(), large)
    );
    let one = one.map_err(|_| anyhow::anyhow!("cancellation denied"))?.0;
    let two = two
        .map_err(|_| anyhow::anyhow!("cancellation replay denied"))?
        .0;
    assert_eq!(one["cancel_requested"], true);
    assert_eq!(two["cancel_requested"], true);
    let mut outcomes = [
        one["outcome"].as_str().unwrap(),
        two["outcome"].as_str().unwrap(),
    ];
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["already_requested", "requested"]);
    let head = get_head().await?;
    assert_eq!(head["detail"]["cancelled"], true);
    assert_eq!(
        head["detail"]["cancellation"],
        json!({"can_request":false,"awaiting_provider":1,"unconfirmed":1}),
    );
    assert_eq!(
        cancel(headers.clone(), first_job)
            .await
            .map_err(|_| anyhow::anyhow!("terminal job denied"))?
            .0,
        json!({"cancel_requested":false,"outcome":"nothing_to_cancel"}),
    );
    assert!(
        !sqlx::query_scalar::<_, bool>("SELECT cancelled FROM jobs WHERE id=$1")
            .bind(first_job)
            .fetch_one(&app.pg)
            .await?
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM outbox WHERE entity=$1 AND kind='job.cancel_requested'",
        )
        .bind(large)
        .fetch_one(&app.pg)
        .await?,
        1,
    );
    assert_eq!(
        sqlx::query_scalar::<_, Option<String>>("SELECT output_sha FROM tasks WHERE id=$1")
            .bind(last)
            .fetch_one(&app.pg)
            .await?,
        Some(sha),
    );
    Ok(())
}

async fn check_missed_task_copy(
    app: &App,
    tenant: Uuid,
    other: Uuid,
    node: Uuid,
    mut definition: JobDef,
) -> Result<()> {
    use crate::api::{JobTasksQuery, copy_job, copy_quote, status};
    use axum::{
        extract::{Path, Query, State},
        http::StatusCode,
        response::IntoResponse,
    };
    use compute_protocol::domain::{JobCopyOptions, JobCopySelection};

    let mut tx = app.pg.begin().await?;
    let input = definition.tasks[0].clone();
    definition.tasks = vec![input.clone(); 4];
    for (task, letter) in definition.tasks[1..].iter_mut().zip(['b', 'c', 'd']) {
        task.input_sha256 = letter.to_string().repeat(64);
        sqlx::query(
            "INSERT INTO artifacts(tenant,sha,bytes,peer,recipient)
             SELECT tenant,$3,bytes,peer,recipient FROM artifacts WHERE tenant=$1 AND sha=$2",
        )
        .bind(tenant)
        .bind(&input.input_sha256)
        .bind(&task.input_sha256)
        .execute(&mut *tx)
        .await?;
    }
    definition.concurrency = 4;
    let source = db::materialize(
        &mut tx,
        tenant,
        &definition,
        None,
        UtcInstant::now(),
        1,
        "eligible",
    )
    .await?
    .context("missing source job")?;
    tx.commit().await?;
    let mut headers = consumer_headers(app, tenant).await?;
    headers.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    let options = JobCopyOptions {
        selection: JobCopySelection::Missed,
    };
    let quote = || {
        copy_quote(
            State(app.clone()),
            headers.clone(),
            Path(source),
            Query(options),
        )
    };
    assert_eq!(
        quote().await.unwrap_err().into_response().status(),
        StatusCode::CONFLICT
    );
    sqlx::query(
        "UPDATE tasks SET state=CASE shard WHEN 0 THEN 'accepted' WHEN 1 THEN 'expired'
         WHEN 2 THEN 'failed' ELSE 'completed_uncollected' END WHERE job=$1",
    )
    .bind(source)
    .execute(&app.pg)
    .await?;
    let eligibility = || {
        status(
            State(app.clone()),
            headers.clone(),
            Path(source),
            Query(JobTasksQuery {
                ..Default::default()
            }),
        )
    };
    let unclear_stop: Uuid = sqlx::query_scalar(
        "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until)
         SELECT gen_random_uuid(),$1,id,1,'{}','termination_unconfirmed',now(),now()
         FROM tasks WHERE job=$2 AND shard=2 RETURNING id",
    )
    .bind(node)
    .bind(source)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(
        quote().await.unwrap_err().into_response().status(),
        StatusCode::CONFLICT
    );
    let blocked = eligibility()
        .await
        .map_err(|error| anyhow::anyhow!("job status returned {}", error.into_response().status()))?
        .0;
    assert_eq!(blocked["detail"]["can_run_missed"], false);
    sqlx::query("UPDATE attempts SET state='terminated' WHERE id=$1")
        .bind(unclear_stop)
        .execute(&app.pg)
        .await?;
    assert_eq!(
        copy_quote(
            State(app.clone()),
            consumer_headers(app, other).await?,
            Path(source),
            Query(options)
        )
        .await
        .unwrap_err()
        .into_response()
        .status(),
        StatusCode::NOT_FOUND
    );
    let ready = eligibility()
        .await
        .map_err(|error| anyhow::anyhow!("job status returned {}", error.into_response().status()))?
        .0;
    assert_eq!(ready["detail"]["can_run_missed"], true);
    assert_eq!(ready["detail"]["recent_copies"], json!([]));
    assert_eq!(ready["detail"]["more_copies"], false);
    let quote = quote()
        .await
        .map_err(|error| {
            anyhow::anyhow!("copy request returned {}", error.into_response().status())
        })?
        .0;
    assert_eq!(quote["tasks"], 3);
    assert_eq!(quote["concurrency"], 3);
    assert_eq!(quote["selection"], "missed");
    assert_eq!(quote["source_tasks_preview"], json!([2, 3, 4]));
    assert_eq!(quote["budget"], definition.quote.budget.to_string());
    let submit = || {
        copy_job(
            State(app.clone()),
            headers.clone(),
            Path(source),
            Query(options),
        )
    };
    let first = submit()
        .await
        .map_err(|error| {
            anyhow::anyhow!("copy request returned {}", error.into_response().status())
        })?
        .0;
    assert_eq!(
        first,
        submit()
            .await
            .map_err(|error| anyhow::anyhow!(
                "copy request returned {}",
                error.into_response().status()
            ))?
            .0
    );
    let result: Uuid = serde_json::from_value(first["job"].clone())?;
    assert_eq!(first["source_job"], json!(source));
    assert_eq!(first["selection"], "missed");
    let show = |job, auth| {
        status(
            State(app.clone()),
            auth,
            Path(job),
            Query(JobTasksQuery::default()),
        )
    };
    let copied = show(result, headers.clone())
        .await
        .map_err(|error| anyhow::anyhow!("job status returned {}", error.into_response().status()))?
        .0;
    assert_eq!(copied["detail"]["copy_source"]["job"], json!(source));
    assert_eq!(copied["detail"]["copy_source"]["selection"], "missed");
    let restored_shards: Vec<_> = copied["tasks"]
        .as_array()
        .context("missing copied tasks")?
        .iter()
        .map(|task| task["source_shard"].as_i64())
        .collect();
    assert_eq!(restored_shards, [Some(1), Some(2), Some(3)]);
    assert_eq!(
        show(result, consumer_headers(app, other).await?)
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        copy_job(
            State(app.clone()),
            headers.clone(),
            Path(source),
            Query(JobCopyOptions::default())
        )
        .await
        .unwrap_err()
        .into_response()
        .status(),
        StatusCode::CONFLICT
    );
    let mut new_headers = headers.clone();
    new_headers.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    let full = copy_job(
        State(app.clone()),
        new_headers,
        Path(source),
        Query(JobCopyOptions::default()),
    )
    .await
    .map_err(|error| anyhow::anyhow!("copy request returned {}", error.into_response().status()))?
    .0;
    let full_id = serde_json::from_value(full["job"].clone())?;
    let full = show(full_id, headers.clone())
        .await
        .map_err(|error| anyhow::anyhow!("job status returned {}", error.into_response().status()))?
        .0;
    assert_eq!(full["detail"]["copy_source"]["selection"], "all");
    assert_eq!(full["tasks"][0]["source_shard"], 0);
    assert_eq!(full["tasks"][3]["source_shard"], 3);
    sqlx::query("UPDATE jobs SET label='Full copy for comparison' WHERE id=$1")
        .bind(full_id)
        .execute(&app.pg)
        .await?;
    sqlx::query("UPDATE tasks SET state='failed' WHERE job=$1")
        .bind(result)
        .execute(&app.pg)
        .await?;
    let mut tx = app.pg.begin().await?;
    for (owner, age) in [
        (tenant, 4),
        (tenant, 3),
        (tenant, 2),
        (tenant, 1),
        (other, -1),
    ] {
        let child = db::materialize(
            &mut tx,
            owner,
            &definition,
            None,
            UtcInstant::now(),
            1,
            "eligible",
        )
        .await?
        .context("missing history fixture job")?;
        sqlx::query("UPDATE jobs SET created=now()-make_interval(days=>$2) WHERE id=$1")
            .bind(child)
            .bind(age)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO job_copy_sources(job,source_job) VALUES($1,$2)")
            .bind(child)
            .bind(source)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let refreshed = eligibility()
        .await
        .map_err(|error| anyhow::anyhow!("job status returned {}", error.into_response().status()))?
        .0;
    let latest = refreshed["detail"]["recent_copies"]
        .as_array()
        .context("missing recent job copies")?;
    assert_eq!(latest.len(), 5);
    assert_eq!(refreshed["detail"]["more_copies"], true);
    assert_eq!(latest[0]["job"], json!(full_id));
    assert_eq!(latest[0]["selection"], "all");
    assert_eq!(latest[0]["task_count"], 4);
    assert_eq!(latest[0]["state"], "queued");
    assert_eq!(latest[1]["job"], json!(result));
    assert_eq!(latest[1]["selection"], "missed");
    assert_eq!(latest[1]["task_count"], 3);
    assert_eq!(latest[1]["state"], "needs_attention");
    assert_eq!(latest[0]["label"], "Full copy for comparison");
    assert!(latest[0]["created"].is_string());
    assert!(latest[1]["label"].is_null());
    assert_ne!(source, result);
    let saved: sqlx::types::Json<JobDef> =
        sqlx::query_scalar("SELECT definition FROM jobs WHERE id=$1")
            .bind(result)
            .fetch_one(&app.pg)
            .await?;
    assert_eq!(saved.0.tasks, definition.tasks[1..]);
    assert_eq!(saved.0.quote, definition.quote);
    let original: Vec<String> =
        sqlx::query_scalar("SELECT state FROM tasks WHERE job=$1 ORDER BY shard")
            .bind(source)
            .fetch_all(&app.pg)
            .await?;
    assert_eq!(
        original,
        ["accepted", "expired", "failed", "completed_uncollected"]
    );
    Ok(())
}

async fn check_statement_history(
    app: &App,
    tenant: Uuid,
    provider: Uuid,
    first_job: Uuid,
    node: Uuid,
    job: JobDef,
) -> Result<()> {
    use crate::api::{
        AccountUsageScope, AfterCursor, account_usage, export_usage, jobs, search_usage, usage,
    };
    use axum::{
        body::to_bytes,
        extract::{Query, State},
        http::{HeaderMap, StatusCode, header},
        response::IntoResponse,
    };
    use compute_protocol::usage::{UsageRole, UsageSearch};

    let mut tx = app.pg.begin().await?;
    sqlx::query("UPDATE jobs SET created=now() WHERE id=$1")
        .bind(first_job)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "WITH occurrences AS (
             INSERT INTO occurrences(id,scheduled_for,revision,status)
             SELECT gen_random_uuid(),now(),1,'eligible' FROM generate_series(1,104) RETURNING id
         ), jobs AS (
             INSERT INTO jobs(id,tenant,occurrence,definition,deadline)
             SELECT gen_random_uuid(),$1,id,$2,now() FROM occurrences RETURNING id
         )
         INSERT INTO tasks(id,job,shard) SELECT gen_random_uuid(),id,0 FROM jobs",
    )
    .bind(tenant)
    .bind(serde_json::to_value(&job)?)
    .execute(&mut *tx)
    .await?;
    let own = db::materialize(
        &mut tx,
        provider,
        &job,
        None,
        UtcInstant::now(),
        1,
        "eligible",
    )
    .await?
    .context("missing provider-owned job")?;
    let job_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM jobs WHERE tenant=$1 ORDER BY id DESC")
            .bind(tenant)
            .fetch_all(&mut *tx)
            .await?;
    let attempts: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,receipt)
         SELECT gen_random_uuid(),$1,t.id,1,$3,'accepted',now(),now(),'{\"cpu_us\":42}'
         FROM tasks t JOIN jobs j ON j.id=t.job WHERE t.shard=0 AND (j.tenant=$2 OR j.id=$4)
         RETURNING id",
    )
    .bind(node)
    .bind(tenant)
    .bind(json!({"quote":job.quote,"issued":"2026-11-01T00:00:00Z"}))
    .bind(own)
    .fetch_all(&mut *tx)
    .await?;
    let provider_only: Uuid = sqlx::query_scalar(
        "SELECT a.id FROM attempts a JOIN tasks t ON t.id=a.task WHERE t.job=$1",
    )
    .bind(own)
    .fetch_one(&mut *tx)
    .await?;
    let pending: Uuid = sqlx::query_scalar(
        "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until)
         SELECT gen_random_uuid(),$1,id,1,$3,'leased',now(),now() FROM tasks WHERE job=$2 AND shard=1
         RETURNING id",
    )
    .bind(node)
    .bind(first_job)
    .bind(json!({"quote":job.quote,"issued":UtcInstant::now(),"template":{"kind":"line-stats"}}))
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO holds(attempt,job,consumer,provider,asset,maximum,state)
         VALUES($1,$2,$3,$4,'contribution',10,'held')",
    )
    .bind(pending)
    .bind(first_job)
    .bind(tenant)
    .bind(provider)
    .execute(&mut *tx)
    .await?;
    let mut consumer_attempts: Vec<_> = attempts
        .into_iter()
        .filter(|id| *id != provider_only)
        .collect();
    consumer_attempts.sort_unstable_by(|left, right| right.cmp(left));
    assert_eq!(consumer_attempts.len(), 105);
    let billed = consumer_attempts[104];
    sqlx::query(
        "INSERT INTO holds(attempt,job,consumer,provider,asset,maximum,charged,state)
         SELECT a.id,t.job,$2,$3,'contribution',10,7,'settled'
         FROM attempts a JOIN tasks t ON t.id=a.task WHERE a.id=$1",
    )
    .bind(billed)
    .bind(tenant)
    .bind(provider)
    .execute(&mut *tx)
    .await?;
    let held = consumer_attempts[102];
    let released = consumer_attempts[103];
    sqlx::query(
        "INSERT INTO holds(attempt,job,consumer,provider,asset,maximum,charged,state)
         SELECT a.id,t.job,$3,$4,'contribution',10,0,
                CASE WHEN a.id=$1 THEN 'held' ELSE 'released' END
         FROM attempts a JOIN tasks t ON t.id=a.task WHERE a.id IN ($1,$2)",
    )
    .bind(held)
    .bind(released)
    .bind(tenant)
    .bind(provider)
    .execute(&mut *tx)
    .await?;
    let private_name = "Review Run 47 %_ Tuesday";
    let billed_job: Uuid = sqlx::query_scalar(
        "UPDATE jobs j SET label=$2 FROM tasks t JOIN attempts a ON a.task=t.id
         WHERE a.id=$1 AND j.id=t.job RETURNING j.id",
    )
    .bind(billed)
    .bind(private_name)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let customer_h = consumer_headers(app, tenant).await?;
    let provider_h = consumer_headers(app, provider).await?;
    let job_page = |h: HeaderMap, after| jobs(State(app.clone()), h, Query(AfterCursor { after }));
    let usage_page =
        |h: HeaderMap, after| usage(State(app.clone()), h, Query(AfterCursor { after }));
    let search_page = |h: HeaderMap, filter| search_usage(State(app.clone()), h, Query(filter));
    let ids = |rows: Vec<serde_json::Value>, field: &str| -> Result<Vec<Uuid>> {
        rows.into_iter()
            .map(|row| Ok(serde_json::from_value(row[field].clone())?))
            .collect()
    };
    let assert_status =
        |err: crate::api::Error| assert_eq!(err.into_response().status(), StatusCode::NOT_FOUND);
    let latest_jobs = job_page(customer_h.clone(), None)
        .await
        .map_err(|_| anyhow::anyhow!("job page denied"))?
        .0;
    assert_eq!(ids(latest_jobs, "job")?, job_ids[..100]);
    let tail_jobs = job_page(customer_h.clone(), Some(job_ids[99]))
        .await
        .map_err(|_| anyhow::anyhow!("job tail denied"))?
        .0;
    assert_eq!(ids(tail_jobs, "job")?, job_ids[100..]);
    assert_status(job_page(customer_h.clone(), Some(own)).await.unwrap_err());
    assert_status(
        job_page(provider_h.clone(), Some(job_ids[99]))
            .await
            .unwrap_err(),
    );

    let latest_usage = usage_page(customer_h.clone(), None)
        .await
        .map_err(|_| anyhow::anyhow!("usage page denied"))?
        .0;
    assert!(latest_usage.iter().all(|r| r["role"] == "consumer"));
    assert_eq!(ids(latest_usage, "attempt")?, consumer_attempts[..100]);
    let tail = usage_page(customer_h.clone(), Some(consumer_attempts[99]))
        .await
        .map_err(|_| anyhow::anyhow!("usage tail denied"))?
        .0;
    assert_eq!(tail[4]["cpu_us"], 42);
    assert_eq!(tail[4]["charge"], 7);
    assert_eq!(tail[4]["charge_base_units"], "7");
    assert_eq!(tail[4]["hold_state"], "settled");
    assert_eq!(tail[4]["reserved_base_units"], "10");
    assert_eq!(tail[4]["released_base_units"], "3");
    assert_eq!(tail[2]["hold_state"], "held");
    assert_eq!(tail[2]["reserved_base_units"], "10");
    assert!(tail[2]["released_base_units"].is_null());
    assert_eq!(tail[3]["hold_state"], "released");
    assert_eq!(tail[3]["released_base_units"], "10");
    assert!(tail[0]["hold_state"].is_null());
    assert!(tail[0]["reserved_base_units"].is_null());
    assert_eq!(tail[4]["tariff"], json!(job.quote));
    assert_eq!(ids(tail, "attempt")?, consumer_attempts[100..]);

    let date: CalendarDate = "2026-11-01".parse()?;
    let filter = UsageSearch {
        role: Some(UsageRole::Consumer),
        asset: Some(serde_json::from_value(json!(job.quote.asset))?),
        from: Some(date),
        through: Some(date),
        ..UsageSearch::default()
    };
    let search_first = search_page(customer_h.clone(), filter.clone())
        .await
        .map_err(|_| anyhow::anyhow!("filtered usage denied"))?
        .0;
    assert_eq!(search_first["next_after"], json!(consumer_attempts[99]));
    assert_eq!(
        ids(
            serde_json::from_value(search_first["usage"].clone())?,
            "attempt"
        )?,
        consumer_attempts[..100]
    );
    let search_tail = search_page(
        customer_h.clone(),
        UsageSearch {
            after: Some(consumer_attempts[99]),
            ..filter.clone()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("filtered usage tail denied"))?
    .0;
    assert_eq!(
        ids(
            serde_json::from_value(search_tail["usage"].clone())?,
            "attempt"
        )?,
        consumer_attempts[100..]
    );
    assert!(search_tail["next_after"].is_null());
    let job_match = search_page(
        provider_h.clone(),
        UsageSearch {
            job: Some(first_job),
            role: Some(UsageRole::Provider),
            ..filter.clone()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("provider job usage denied"))?
    .0;
    let matching = job_match["usage"]
        .as_array()
        .context("missing usage page")?;
    assert_eq!(matching.len(), 1);
    assert_eq!(matching[0]["job"], json!(first_job));
    assert_eq!(matching[0]["role"], "provider");
    let export = |headers, criteria| export_usage(State(app.clone()), headers, Query(criteria));
    let named = UsageSearch {
        q: Some("  rUn 47 %_  ".into()),
        ..filter.clone()
    };
    let owner_match = search_page(customer_h.clone(), named.clone())
        .await
        .map_err(|_| anyhow::anyhow!("job-name search denied"))?
        .0;
    assert_eq!(
        owner_match["usage"].as_array().context("usage list")?.len(),
        1
    );
    assert_eq!(owner_match["usage"][0]["attempt"], json!(billed));
    assert_eq!(owner_match["usage"][0]["job_label"], private_name);
    let other_cursor = search_page(
        customer_h.clone(),
        UsageSearch {
            after: Some(consumer_attempts[99]),
            ..named.clone()
        },
    )
    .await
    .unwrap_err();
    assert_status(other_cursor);
    let literal_wildcard = search_page(
        customer_h.clone(),
        UsageSearch {
            q: Some("Review Run %".into()),
            ..filter.clone()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("literal name search denied"))?
    .0;
    assert_eq!(literal_wildcard["usage"], json!([]));
    let provider_by_name = search_page(
        provider_h.clone(),
        UsageSearch {
            q: named.q.clone(),
            role: Some(UsageRole::Provider),
            ..filter.clone()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("provider name search denied"))?
    .0;
    assert_eq!(provider_by_name["usage"], json!([]));
    let job_id = billed_job.to_string();
    let provider_by_id = UsageSearch {
        q: Some(job_id[..12].to_uppercase()),
        role: Some(UsageRole::Provider),
        ..filter.clone()
    };
    let provider_usage = search_page(provider_h.clone(), provider_by_id.clone())
        .await
        .map_err(|_| anyhow::anyhow!("provider ID search denied"))?
        .0;
    assert_eq!(provider_usage["usage"][0]["attempt"], json!(billed));
    assert!(provider_usage["usage"][0]["job_label"].is_null());
    let filtered_csv = export(customer_h.clone(), named)
        .await
        .map_err(|_| anyhow::anyhow!("name-filtered export denied"))?;
    let body = to_bytes(filtered_csv.into_body(), MAX_BLOB).await?;
    let statement = std::str::from_utf8(&body)?;
    assert_eq!(statement.lines().count(), 2);
    assert!(statement.contains(private_name));
    let filtered_csv = export(provider_h.clone(), provider_by_id)
        .await
        .map_err(|_| anyhow::anyhow!("provider ID export denied"))?;
    let body = to_bytes(filtered_csv.into_body(), MAX_BLOB).await?;
    let statement = std::str::from_utf8(&body)?;
    assert!(statement.contains(&billed.to_string()));
    assert!(!statement.contains(private_name));
    let oversized_name = UsageSearch {
        q: Some("x".repeat(129)),
        ..UsageSearch::default()
    };
    assert_eq!(
        search_page(customer_h.clone(), oversized_name.clone())
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        export(customer_h.clone(), oversized_name)
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let csv = export(customer_h.clone(), filter.clone())
        .await
        .map_err(|_| anyhow::anyhow!("usage export denied"))?;
    assert_eq!(
        csv.headers()[header::CONTENT_TYPE],
        "text/csv; charset=utf-8"
    );
    assert_eq!(csv.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        csv.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=compute-pool-usage.csv"
    );
    let body = to_bytes(csv.into_body(), MAX_BLOB).await?;
    let csv = std::str::from_utf8(&body)?;
    assert_eq!(csv.lines().count(), consumer_attempts.len() + 1);
    assert!(csv.contains("\"0.000042\""));
    assert!(
        csv.lines()
            .nth(101)
            .unwrap()
            .contains(&consumer_attempts[100].to_string())
    );
    assert!(!csv.contains(&pending.to_string()));
    assert!(!csv.contains(&provider_only.to_string()));
    let billed_line = csv
        .lines()
        .find(|row| row.contains(&billed.to_string()))
        .context("missing billed attempt in statement")?;
    assert!(billed_line.ends_with(&format!(
        ",\"settled\",\"10\",\"3\",\"{}\",\"7\",\"\",\"\"",
        job.quote.asset
    )));
    let hold_line = csv
        .lines()
        .find(|row| row.contains(&held.to_string()))
        .context("missing held attempt in statement")?;
    assert!(hold_line.ends_with(",\"held\",\"10\",\"\",\"\",\"\",\"\",\"\""));
    let foreign = export(
        customer_h.clone(),
        UsageSearch {
            job: Some(own),
            ..filter.clone()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("empty export denied"))?;
    assert_eq!(
        std::str::from_utf8(&to_bytes(foreign.into_body(), MAX_BLOB).await?)?
            .lines()
            .count(),
        1
    );
    assert_eq!(
        export(HeaderMap::new(), filter.clone())
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        export(
            customer_h.clone(),
            UsageSearch {
                after: Some(consumer_attempts[99]),
                ..filter.clone()
            }
        )
        .await
        .unwrap_err()
        .into_response()
        .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let before = search_page(
        customer_h.clone(),
        UsageSearch {
            through: Some(date.previous_day().context("previous date")?),
            ..UsageSearch::default()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("earlier usage denied"))?
    .0;
    assert_eq!(before["usage"], json!([]));
    let unowned = search_page(
        customer_h.clone(),
        UsageSearch {
            job: Some(own),
            ..filter.clone()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("empty usage search denied"))?
    .0;
    assert_eq!(unowned["usage"], json!([]));
    assert_status(
        search_page(
            customer_h.clone(),
            UsageSearch {
                after: Some(provider_only),
                ..filter.clone()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_status(
        search_page(
            customer_h.clone(),
            UsageSearch {
                after: Some(consumer_attempts[99]),
                through: Some(date.previous_day().context("previous date")?),
                ..UsageSearch::default()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_eq!(
        search_page(
            customer_h.clone(),
            UsageSearch {
                from: Some(date.next_day().context("following date")?),
                ..filter.clone()
            }
        )
        .await
        .unwrap_err()
        .into_response()
        .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let latest = usage_page(provider_h.clone(), None)
        .await
        .map_err(|_| anyhow::anyhow!("provider usage denied"))?
        .0;
    let cursor = serde_json::from_value(latest[99]["attempt"].clone())?;
    let older = usage_page(provider_h.clone(), Some(cursor))
        .await
        .map_err(|_| anyhow::anyhow!("provider usage tail denied"))?
        .0;
    let all = [latest, older].concat();
    assert_eq!(all.len(), 106);
    assert_eq!(
        all.iter()
            .find(|row| row["attempt"] == json!(billed))
            .context("provider statement is missing the settled attempt")?["charge_base_units"],
        "7"
    );
    assert!(
        all.iter()
            .filter(|r| r["attempt"] != json!(provider_only))
            .all(|r| r["role"] == "provider")
    );
    assert_eq!(
        all.iter()
            .filter(|r| r["attempt"] == json!(provider_only))
            .map(|r| r["role"].as_str())
            .collect::<Vec<_>>(),
        [Some("consumer")]
    );
    let mut provider_attempts = consumer_attempts;
    provider_attempts.push(provider_only);
    provider_attempts.sort_unstable_by(|left, right| right.cmp(left));
    assert_eq!(ids(all, "attempt")?, provider_attempts);
    assert_status(
        usage_page(customer_h.clone(), Some(provider_only))
            .await
            .unwrap_err(),
    );
    assert_status(
        usage_page(customer_h.clone(), Some(pending))
            .await
            .unwrap_err(),
    );
    let mut db = app.pg.acquire().await?;
    for (account, role) in [(tenant, "consumer"), (provider, "provider")] {
        let first = account_usage(
            &mut db,
            account,
            None,
            AccountUsageScope::MeasuredOrReserved,
        )
        .await?;
        assert_eq!(first.len(), 100);
        let next = serde_json::from_value(first[99]["attempt"].clone())?;
        let older = account_usage(
            &mut db,
            account,
            Some(next),
            AccountUsageScope::MeasuredOrReserved,
        )
        .await?;
        let pending_row = first
            .iter()
            .chain(&older)
            .find(|row| row["attempt"] == json!(pending))
            .context("admin usage omitted unmeasured hold")?;
        assert_eq!(pending_row["role"], role);
        assert_eq!(pending_row["hold_state"], "held");
        assert_eq!(pending_row["reserved_base_units"], "10");
        assert!(pending_row["cpu_us"].is_null());
        let after_pending = account_usage(
            &mut db,
            account,
            Some(pending),
            AccountUsageScope::MeasuredOrReserved,
        )
        .await?;
        assert!(
            after_pending
                .iter()
                .all(|row| row["attempt"] != json!(pending))
        );
    }
    assert!(matches!(
        account_usage(
            &mut db,
            Uuid::new_v4(),
            Some(pending),
            AccountUsageScope::MeasuredOrReserved
        )
        .await,
        Err(sqlx::Error::RowNotFound)
    ));
    let other_machine = Uuid::new_v4();
    sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint,label) VALUES($1,$2,$3,'Spare host')")
        .bind(other_machine)
        .bind(provider)
        .bind(other_machine.to_string())
        .execute(&mut *db)
        .await?;
    sqlx::query("UPDATE nodes SET label='Studio CPU',revoked=true WHERE id=$1")
        .bind(node)
        .execute(&mut *db)
        .await?;
    sqlx::query("UPDATE attempts SET node=$1 WHERE id IN ($2,$3)")
        .bind(other_machine)
        .bind(held)
        .bind(provider_only)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "UPDATE holds SET asset='purchased-usd',state='settled',charged=6 WHERE attempt=$1",
    )
    .bind(released)
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE attempts SET manifest=jsonb_set(manifest,'{quote,asset}','\"purchased-usd\"') WHERE id=$1")
        .bind(released)
        .execute(&mut *db).await?;
    drop(db);

    let machine_filter = UsageSearch {
        machine: Some(node),
        ..UsageSearch::default()
    };
    let machine_page = search_page(provider_h.clone(), machine_filter.clone())
        .await
        .map_err(|_| anyhow::anyhow!("owned machine statement denied"))?
        .0;
    assert_eq!(
        machine_page["machine"],
        json!({"id":node,"label":"Studio CPU"})
    );
    assert_eq!(
        machine_page["usage"]
            .as_array()
            .context("machine usage page")?
            .len(),
        100
    );
    assert_eq!(
        machine_page["totals"],
        json!({
            "entries":104,"cpu_reported":104,"cpu_us":"4368",
            "settled_earnings":[{"asset":"contribution","base_units":"7"},
                                {"asset":"provider-payable-usd","base_units":"6"}],
        })
    );
    let next: Uuid = serde_json::from_value(machine_page["next_after"].clone())?;
    let remainder = search_page(
        provider_h.clone(),
        UsageSearch {
            after: Some(next),
            ..machine_filter.clone()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("owned machine statement tail denied"))?
    .0;
    assert_eq!(
        remainder["usage"]
            .as_array()
            .context("machine usage tail")?
            .len(),
        4
    );
    assert_eq!(remainder["totals"], machine_page["totals"]);
    assert!(
        remainder["usage"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["machine_id"] == json!(node))
    );
    let other_page = search_page(
        provider_h.clone(),
        UsageSearch {
            machine: Some(other_machine),
            ..UsageSearch::default()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("second machine statement denied"))?
    .0;
    assert_eq!(
        other_page["totals"],
        json!({
            "entries":2,"cpu_reported":2,"cpu_us":"84","settled_earnings":[],
        })
    );
    assert!(
        other_page["usage"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["role"] == "consumer")
    );
    let empty = search_page(
        provider_h.clone(),
        UsageSearch {
            machine: Some(node),
            from: Some(date.next_day().context("future date")?),
            ..UsageSearch::default()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("empty machine statement denied"))?
    .0;
    assert_eq!(empty["machine"]["label"], "Studio CPU");
    assert_eq!(
        empty["totals"],
        json!({
            "entries":0,"cpu_reported":0,"cpu_us":null,"settled_earnings":[],
        })
    );
    assert_status(
        search_page(
            provider_h.clone(),
            UsageSearch {
                after: Some(held),
                ..machine_filter.clone()
            },
        )
        .await
        .unwrap_err(),
    );
    assert_status(
        search_page(customer_h.clone(), machine_filter.clone())
            .await
            .unwrap_err(),
    );
    assert_status(
        export(customer_h.clone(), machine_filter.clone())
            .await
            .unwrap_err(),
    );
    let guest_scope = search_page(
        customer_h.clone(),
        UsageSearch {
            job: Some(billed_job),
            ..UsageSearch::default()
        },
    )
    .await
    .map_err(|_| anyhow::anyhow!("job owner statement denied"))?
    .0;
    assert_eq!(guest_scope["usage"][0]["attempt"], json!(billed));
    assert!(guest_scope["usage"][0]["machine_id"].is_null());
    assert!(guest_scope["usage"][0]["machine_label"].is_null());
    let machine_csv = export(provider_h, machine_filter)
        .await
        .map_err(|_| anyhow::anyhow!("machine export denied"))?;
    let body = to_bytes(machine_csv.into_body(), MAX_BLOB).await?;
    let machine_csv = std::str::from_utf8(&body)?;
    assert_eq!(machine_csv.lines().count(), 105);
    assert!(machine_csv.contains("Studio CPU"));
    assert!(!machine_csv.contains(&held.to_string()));

    let mut db = app.pg.acquire().await?;
    sqlx::query(
        "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,receipt)
         SELECT gen_random_uuid(),$1,t.id,g.fence,$3,'accepted',now(),now(),'{\"cpu_us\":42}'
         FROM tasks t CROSS JOIN generate_series(2,10001) AS g(fence)
         WHERE t.job=$2 AND t.shard=0",
    )
    .bind(node)
    .bind(first_job)
    .bind(json!({"quote":job.quote,"issued":"2026-11-01T00:00:00Z"}))
    .execute(&mut *db)
    .await?;
    drop(db);
    assert_eq!(
        export(customer_h, filter)
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    Ok(())
}

async fn check_schedule_history(app: &App, tenant: Uuid, other: Uuid, job: JobDef) -> Result<()> {
    use crate::api::{
        AfterCursor, JobTasksQuery, ScheduleRevision, history, occurrence, schedule_definition,
        schedules, search_schedules, status, upcoming_schedules,
    };
    use axum::Json;
    use axum::extract::{Path, Query, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use compute_protocol::schedule::Timing;

    let h = consumer_headers(app, tenant).await?;
    let foreign_h = consumer_headers(app, other).await?;
    let schedule = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let base = UtcInstant::now().truncate_to_micros();
    for (id, owner) in [(schedule, tenant), (foreign, other)] {
        sqlx::query("INSERT INTO schedules(id,tenant,definition,timing) VALUES($1,$2,$3,$4)")
            .bind(id)
            .bind(owner)
            .bind(serde_json::to_value(&job)?)
            .bind(json!({"kind":"once","at":base}))
            .execute(&app.pg)
            .await?;
    }
    let rows = schedules(
        State(app.clone()),
        h.clone(),
        Query(AfterCursor { after: None }),
    )
    .await
    .map_err(|_| anyhow::anyhow!("schedule list denied"))?
    .0;
    assert!(rows.iter().any(|row| row["id"] == json!(schedule)));
    assert!(
        rows.iter()
            .all(|row| row["id"] != json!(foreign) && row.get("job").is_none())
    );
    assert_eq!(
        schedules(
            State(app.clone()),
            h.clone(),
            Query(AfterCursor {
                after: Some(foreign)
            })
        )
        .await
        .unwrap_err()
        .into_response()
        .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        schedule_definition(State(app.clone()), h.clone(), Path(foreign))
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::NOT_FOUND
    );
    let definition = schedule_definition(State(app.clone()), h.clone(), Path(schedule))
        .await
        .map_err(|_| anyhow::anyhow!("schedule definition denied"))?
        .0;
    assert_eq!(definition["job"], serde_json::to_value(&job)?);
    assert_eq!(definition["revision"], 1);
    assert_eq!(
        crate::api::edit_schedule(
            State(app.clone()),
            h.clone(),
            Path(schedule),
            Query(ScheduleRevision { revision: Some(2) }),
            Json(compute_protocol::schedule::ScheduleDefinition {
                job: job.clone(),
                timing: Timing::Once {
                    at: base + Duration::hours(1)
                },
                options: Default::default(),
            })
        )
        .await
        .unwrap_err()
        .into_response()
        .status(),
        StatusCode::CONFLICT
    );
    let original_rule =
        json!({"kind":"cron","expression":"0 9 * * *","timezone":"America/Vancouver"});
    sqlx::query("UPDATE schedules SET timing=$2,next_at=$3,revision=2,label='Daily quality check' WHERE id=$1")
        .bind(schedule)
        .bind(&original_rule)
        .bind(base)
        .execute(&app.pg)
        .await?;
    // Poll each sweep in its own task, as the coordinator does, to keep the
    // sweep's stack use separate from this debug-build fixture.
    let start_sweep = || {
        let app = app.clone();
        tokio::spawn(async move { db::tick(&app).await })
    };
    let (first_sweep, second_sweep) = tokio::try_join!(start_sweep(), start_sweep())?;
    first_sweep?;
    second_sweep?;
    let queued: Uuid = sqlx::query_scalar(
        "SELECT j.id FROM jobs j JOIN occurrences o ON o.id=j.occurrence
         WHERE o.schedule_id=$1 AND o.scheduled_for=$2",
    )
    .bind(schedule)
    .bind(base)
    .fetch_one(&app.pg)
    .await?;
    let edited = crate::api::edit_schedule(
        State(app.clone()),
        h.clone(),
        Path(schedule),
        Query(ScheduleRevision { revision: Some(2) }),
        Json(compute_protocol::schedule::ScheduleDefinition {
            job: job.clone(),
            timing: Timing::Cron {
                expression: "0 11 * * *".into(),
                timezone: "America/Toronto".into(),
            },
            options: Default::default(),
        }),
    )
    .await
    .map_err(|error| anyhow::anyhow!("schedule edit returned {}", error.into_response().status()))?
    .0;
    assert_eq!(edited["revision"], 3);
    let job_detail = status(
        State(app.clone()),
        h.clone(),
        Path(queued),
        Query(JobTasksQuery::default()),
    )
    .await
    .map_err(|error| anyhow::anyhow!("job status returned {}", error.into_response().status()))?
    .0;
    let run_origin = &job_detail["detail"]["scheduled_run"];
    assert_eq!(run_origin["schedule_id"], json!(schedule));
    assert_eq!(run_origin["label"], "Daily quality check");
    assert_eq!(run_origin["revision"], 2);
    assert_eq!(run_origin["timing_snapshot"], original_rule);
    let original_offset =
        serde_json::from_value::<Timing>(original_rule.clone())?.utc_offset_seconds_at(base)?;
    assert_eq!(run_origin["utc_offset_seconds"], json!(original_offset));
    assert_eq!(
        serde_json::from_value::<UtcInstant>(run_origin["scheduled_for"].clone())?,
        base
    );
    assert_eq!(
        status(
            State(app.clone()),
            foreign_h.clone(),
            Path(queued),
            Query(JobTasksQuery::default())
        )
        .await
        .unwrap_err()
        .into_response()
        .status(),
        StatusCode::NOT_FOUND
    );
    let mut array = job;
    array.tasks.resize(10_000, array.tasks[0].clone());
    array.validate()?;
    let snapshot = serde_json::to_value(&array)?;
    assert!(serde_json::to_vec(&snapshot)?.len() * 10 > MAX_BLOB);
    sqlx::query(
        "INSERT INTO occurrences(id,schedule_id,scheduled_for,revision,status,snapshot)
         SELECT gen_random_uuid(),$1,$2::timestamptz-n*interval '1 minute',1,'expired',
                CASE WHEN n<=10 THEN $3 ELSE NULL END
         FROM generate_series(1,103) AS n",
    )
    .bind(schedule)
    .bind(base)
    .bind(&snapshot)
    .execute(&app.pg)
    .await?;
    let foreign_occ: Uuid = sqlx::query_scalar(
        "INSERT INTO occurrences(id,schedule_id,scheduled_for,revision,status)
         VALUES(gen_random_uuid(),$1,$2,1,'expired') RETURNING id",
    )
    .bind(foreign)
    .bind(base)
    .fetch_one(&app.pg)
    .await?;

    let page = |headers: HeaderMap, id, after| {
        history(
            State(app.clone()),
            headers,
            Path(id),
            Query(AfterCursor { after }),
        )
    };
    let details =
        |headers: HeaderMap, id, item| occurrence(State(app.clone()), headers, Path((id, item)));
    let first = page(h.clone(), schedule, None)
        .await
        .map_err(|_| anyhow::anyhow!("history denied"))?
        .0;
    assert_eq!(first.len(), 100);
    assert!(serde_json::to_vec(&first)?.len() < 64 * 1024);
    assert!(first.iter().all(|row| row.get("snapshot").is_none()));
    assert_eq!(first[0]["job"], json!(queued));
    assert_eq!(first[0]["revision"], 2);
    assert_eq!(first[0]["timing_snapshot"], original_rule);
    assert_eq!(first[0]["utc_offset_seconds"], json!(original_offset));
    let large: Uuid = serde_json::from_value(first[1]["id"].clone())?;
    let cursor: Uuid = serde_json::from_value(first[99]["id"].clone())?;
    let detail = details(h.clone(), schedule, large)
        .await
        .map_err(|_| anyhow::anyhow!("snapshot denied"))?
        .0;
    assert_eq!(detail["snapshot"], snapshot);
    assert!(detail["job"].is_null());
    let second = page(h.clone(), schedule, Some(cursor))
        .await
        .map_err(|_| anyhow::anyhow!("next page denied"))?
        .0;
    assert_eq!(second.len(), 4);
    let instants: Vec<UtcInstant> = first
        .iter()
        .chain(&second)
        .map(|row| serde_json::from_value(row["scheduled_for"].clone()))
        .collect::<Result<_, _>>()?;
    assert!(instants.windows(2).all(|pair| pair[0] > pair[1]));
    assert_eq!(instants[103], base - Duration::minutes(103));
    let last: Uuid = serde_json::from_value(second[3]["id"].clone())?;
    assert!(
        page(h.clone(), schedule, Some(last))
            .await
            .map_err(|_| anyhow::anyhow!("end of history denied"))?
            .0
            .is_empty()
    );
    let legacy = details(h.clone(), schedule, last)
        .await
        .map_err(|_| anyhow::anyhow!("legacy occurrence denied"))?
        .0;
    assert_eq!(legacy.get("snapshot"), Some(&serde_json::Value::Null));
    assert!(legacy["timing_snapshot"].is_null());
    assert!(legacy["utc_offset_seconds"].is_null());
    assert_eq!(
        page(h.clone(), schedule, Some(foreign_occ))
            .await
            .unwrap_err()
            .into_response()
            .status(),
        StatusCode::NOT_FOUND
    );
    for result in [
        details(h.clone(), schedule, foreign_occ).await,
        details(foreign_h, schedule, large).await,
    ] {
        assert_eq!(
            result.unwrap_err().into_response().status(),
            StatusCode::NOT_FOUND
        );
    }
    let schedule_search = |filters| search_schedules(State(app.clone()), h.clone(), Query(filters));
    use compute_protocol::schedule::{ScheduleSearch, ScheduleStatus};
    sqlx::query(
        "INSERT INTO schedules(id,tenant,definition,timing,paused,next_at,label)
         SELECT gen_random_uuid(),$1,definition,timing,true,next_at,'Audit 100% / '||number
         FROM schedules CROSS JOIN generate_series(1,103) AS number WHERE id=$2",
    )
    .bind(tenant)
    .bind(schedule)
    .execute(&app.pg)
    .await?;
    sqlx::query("UPDATE schedules SET label='Audit 100% / private',paused=true WHERE id=$1")
        .bind(foreign)
        .execute(&app.pg)
        .await?;
    let matching = |after| ScheduleSearch {
        q: Some("  AUDIT 100%  ".into()),
        status: Some(ScheduleStatus::Paused),
        after,
    };
    let first_search = serde_json::to_value(
        schedule_search(matching(None))
            .await
            .map_err(|error| {
                anyhow::anyhow!(
                    "schedule search returned {}",
                    error.into_response().status()
                )
            })?
            .0,
    )?;
    let after: Uuid = serde_json::from_value(first_search["next_after"].clone())?;
    let rest_search = serde_json::to_value(
        schedule_search(matching(Some(after)))
            .await
            .map_err(|error| {
                anyhow::anyhow!(
                    "schedule search returned {}",
                    error.into_response().status()
                )
            })?
            .0,
    )?;
    let first_rows = first_search["schedules"]
        .as_array()
        .context("missing first schedule page")?;
    let rest_rows = rest_search["schedules"]
        .as_array()
        .context("missing last schedule page")?;
    assert_eq!(first_rows.len(), 100);
    assert_eq!(rest_rows.len(), 3);
    assert!(rest_search["next_after"].is_null());
    let ids: BTreeSet<_> = first_rows
        .iter()
        .chain(rest_rows)
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 103);
    assert!(!ids.contains(foreign.to_string().as_str()));
    assert!(
        first_rows
            .iter()
            .chain(rest_rows)
            .all(|row| row["paused"] == true && row["next_at"].is_string())
    );
    let exact = serde_json::to_value(
        schedule_search(ScheduleSearch {
            q: Some(schedule.to_string()),
            status: Some(ScheduleStatus::Scheduled),
            after: None,
        })
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "schedule search returned {}",
                error.into_response().status()
            )
        })?
        .0,
    )?;
    assert_eq!(exact["schedules"][0]["id"], json!(schedule));
    let workload = serde_json::to_value(
        schedule_search(ScheduleSearch {
            q: Some("TEXT STATISTICS".into()),
            ..Default::default()
        })
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "schedule search returned {}",
                error.into_response().status()
            )
        })?
        .0,
    )?;
    assert_eq!(workload["schedules"].as_array().unwrap().len(), 100);
    assert_eq!(
        schedule_search(matching(Some(foreign)))
            .await
            .err()
            .context("foreign cursor accepted")?
            .into_response()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        schedule_search(ScheduleSearch {
            q: Some("x".repeat(129)),
            ..Default::default()
        })
        .await
        .err()
        .context("oversized schedule search accepted")?
        .into_response()
        .status(),
        StatusCode::BAD_REQUEST
    );

    use compute_protocol::schedule::UpcomingSchedulesQuery;
    let later_id = Uuid::from_u128(u128::MAX);
    let first_id = Uuid::from_u128(u128::MAX - 1);
    let future = UtcInstant::now().truncate_to_micros() + Duration::minutes(5);
    let past = future - Duration::minutes(10);
    for (id, owner, next, paused) in [
        (first_id, tenant, future, false),
        (later_id, tenant, future, false),
        (Uuid::new_v4(), tenant, past, false),
        (Uuid::new_v4(), tenant, past, true),
        (Uuid::new_v4(), other, past, false),
        (Uuid::new_v4(), other, future - Duration::minutes(1), false),
    ] {
        sqlx::query(
            "INSERT INTO schedules(id,tenant,definition,timing,paused,next_at,label)
             SELECT $1,$2,definition,timing,$3,$4,'Upcoming 100% coverage'
             FROM schedules WHERE id=$5",
        )
        .bind(id)
        .bind(owner)
        .bind(paused)
        .bind(next)
        .bind(schedule)
        .execute(&app.pg)
        .await?;
    }
    let legacy = schedules(
        State(app.clone()),
        h.clone(),
        Query(AfterCursor { after: None }),
    )
    .await
    .map_err(|error| {
        anyhow::anyhow!(
            "legacy schedule list returned {}",
            error.into_response().status()
        )
    })?
    .0;
    assert!(!legacy.iter().any(|row| row["id"] == json!(first_id)));
    let page = |filters| upcoming_schedules(State(app.clone()), h.clone(), Query(filters));
    let checked = |after_time, after_id| UpcomingSchedulesQuery {
        q: Some("upcoming 100%".into()),
        limit: Some(1),
        after_time,
        after_id,
    };
    let first = page(checked(None, None))
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "upcoming schedule list returned {}",
                error.into_response().status()
            )
        })?
        .0;
    assert_eq!(first.due_count, 1);
    assert!(first.checked_at < future);
    assert_eq!(first.schedules.len(), 1);
    assert_eq!(first.schedules[0].id, first_id);
    assert_eq!(first.schedules[0].next_at, future);
    let cursor = first.next_after.context("missing time cursor")?;
    assert_eq!(cursor.id, first_id);
    assert_eq!(cursor.time, future);
    // A subsequent timing edit must not move the cursor past the other match.
    sqlx::query("UPDATE schedules SET next_at=$2 WHERE id=$1")
        .bind(first_id)
        .bind(past)
        .execute(&app.pg)
        .await?;
    let second = page(checked(Some(cursor.time), Some(cursor.id)))
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "next upcoming page returned {}",
                error.into_response().status()
            )
        })?
        .0;
    assert_eq!(second.due_count, 2);
    assert_eq!(second.schedules.len(), 1);
    assert_eq!(second.schedules[0].id, later_id);
    assert!(second.next_after.is_none());
    for (invalid, expected) in [
        (checked(Some(future), Some(foreign)), StatusCode::NOT_FOUND),
        (checked(Some(future), None), StatusCode::BAD_REQUEST),
        (
            UpcomingSchedulesQuery {
                limit: Some(26),
                ..Default::default()
            },
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(
            page(invalid).await.unwrap_err().into_response().status(),
            expected
        );
    }
    Ok(())
}

async fn check_schedule_control(app: &App, tenant: Uuid, other: Uuid, job: JobDef) -> Result<()> {
    use crate::api::{ScheduleControlRevision, ScheduleRevision};
    use axum::{
        Json,
        body::to_bytes,
        extract::{Path, Query, State},
        http::StatusCode,
        response::IntoResponse,
    };
    use compute_protocol::schedule::{ScheduleDefinition, Timing};

    let mut headers = consumer_headers(app, tenant).await?;
    headers.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    let definition = |offset| ScheduleDefinition {
        job: job.clone(),
        timing: Timing::Once {
            at: UtcInstant::now() + Duration::hours(offset),
        },
        options: Default::default(),
    };
    let Json(created) =
        crate::api::schedule(State(app.clone()), headers.clone(), Json(definition(1)))
            .await
            .map_err(|_| anyhow::anyhow!("control test schedule creation denied"))?;
    let id: Uuid = serde_json::from_value(created["schedule"].clone())?;
    let snapshot =
        || crate::api::schedule_definition(State(app.clone()), headers.clone(), Path(id));
    let change = |pause, revision| {
        let state = State(app.clone());
        let headers = headers.clone();
        let guard = Query(ScheduleControlRevision {
            if_control_revision: Some(revision),
        });
        async move {
            if pause {
                crate::api::pause(state, headers, Path(id), guard).await
            } else {
                crate::api::resume_schedule(state, headers, Path(id), guard).await
            }
        }
    };
    let state = || {
        sqlx::query_as::<_, (bool, i64, i64)>(
            "SELECT paused,control_revision,revision FROM schedules WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&app.pg)
    };

    assert_eq!(snapshot().await.unwrap().0["control_revision"], "1");
    let (a, b) = tokio::join!(change(true, 1), change(true, 1));
    let conflict = match (a, b) {
        (Ok(_), Err(conflict)) | (Err(conflict), Ok(_)) => conflict.into_response(),
        _ => anyhow::bail!("concurrent controls did not admit exactly one decision"),
    };
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    let conflict: serde_json::Value =
        serde_json::from_slice(&to_bytes(conflict.into_body(), 1024).await?)?;
    assert_eq!(conflict["code"], "schedule_control_conflict");
    assert_eq!(state().await?, (true, 2, 1));

    let next = change(false, 2).await.unwrap().0["next"].clone();
    assert!(next.is_string());
    assert_eq!(
        change(true, 1).await.unwrap_err().into_response().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(state().await?, (false, 3, 1));
    assert_eq!(
        change(true, 0).await.unwrap_err().into_response().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // A guarded request that keeps the current state still consumes the version.
    assert_eq!(change(false, 3).await.unwrap().0["next"], next);
    assert_eq!(
        change(true, 3).await.unwrap_err().into_response().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(state().await?, (false, 4, 1));
    let Json(edited) = crate::api::edit_schedule(
        State(app.clone()),
        headers.clone(),
        Path(id),
        Query(ScheduleRevision { revision: Some(1) }),
        Json(definition(2)),
    )
    .await
    .unwrap();
    assert_eq!(edited["revision"], 2);
    assert_eq!(
        change(true, 4).await.unwrap_err().into_response().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(state().await?, (false, 5, 2));

    let foreign = crate::api::pause(
        State(app.clone()),
        consumer_headers(app, other).await?,
        Path(id),
        Query(ScheduleControlRevision {
            if_control_revision: Some(5),
        }),
    )
    .await
    .unwrap_err()
    .into_response();
    assert_eq!(foreign.status(), StatusCode::NOT_FOUND);
    assert_eq!(snapshot().await.unwrap().0["control_revision"], "5");
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM outbox WHERE entity=$1 AND kind IN ('schedule.paused','schedule.resumed') ORDER BY id",
    )
    .bind(id)
    .fetch_all(&app.pg)
    .await?;
    assert_eq!(events, ["schedule.paused", "schedule.resumed"]);
    Ok(())
}

async fn check_schedule_submission(app: &App, tenant: Uuid, mut job: JobDef) -> Result<()> {
    use axum::{
        Json,
        extract::{Path, Query, State},
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
    };
    use compute_protocol::schedule::{ScheduleDefinition, Timing};

    let request_id = Uuid::new_v4();
    let token = digest(Uuid::new_v4().as_bytes());
    sqlx::query(
        "INSERT INTO tokens VALUES($1,$2,'consumer',clock_timestamp()+interval '1 hour',false)",
    )
    .bind(digest(token.as_bytes()))
    .bind(tenant)
    .execute(&app.pg)
    .await?;
    let mut headers = HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    headers.insert("idempotency-key", request_id.to_string().parse()?);
    job.quote.budget = i64::MAX - 2;
    let mut paid = job.clone();
    paid.quote.asset = "contribution".into();
    paid.quote.cpu_rate = 30;
    sqlx::query(
        "INSERT INTO wallets (account,asset,balance,held) VALUES ($1,'contribution',$2,17)
         ON CONFLICT (account,asset) DO UPDATE SET balance=EXCLUDED.balance,held=EXCLUDED.held",
    )
    .bind(tenant)
    .bind(i64::MAX)
    .execute(&app.pg)
    .await?;
    let quoted = crate::api::quote(State(app.clone()), headers.clone(), Json(paid.clone()))
        .await
        .map_err(|_| anyhow::anyhow!("paid quote denied"))?
        .0;
    let maximum = paid.first_maximum()?;
    assert_eq!(
        quoted["maximum_per_attempt_base_units"],
        maximum.total.to_string()
    );
    assert_eq!(
        quoted["available_wallet_base_units"],
        (i64::MAX - 17).to_string()
    );
    assert_eq!(quoted["budget_base_units"], paid.quote.budget.to_string());
    assert_eq!(quoted["affordable_first_attempt"], true);
    let mut live = app.clone();
    live.exchange_fixture = false;
    let live_quote = crate::api::quote(State(live.clone()), headers.clone(), Json(paid.clone()))
        .await
        .map_err(|_| anyhow::anyhow!("live funding quote was unavailable"))?
        .0;
    assert_eq!(live_quote["affordable_first_attempt"], false);
    assert_eq!(live_quote["pool_fit"]["status"], "funding_unavailable");
    assert_eq!(
        live_quote["funding_blockers"],
        json!(["dispatch_funding_unavailable"])
    );
    let mut live_headers = headers.clone();
    live_headers.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    let paid_schedule = ScheduleDefinition {
        job: paid,
        timing: Timing::Once {
            at: UtcInstant::now() + Duration::minutes(2),
        },
        options: Default::default(),
    };
    let refusal = crate::api::schedule(
        State(live.clone()),
        live_headers,
        Json(paid_schedule.clone()),
    )
    .await
    .err()
    .context("live coordinator accepted paid schedule")?;
    assert_eq!(
        refusal.into_response().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    live.contribution_credits = true;
    assert!(db::require_dispatch(&live, &paid_schedule.job).is_ok());
    let quote = crate::api::quote(
        State(live.clone()),
        headers.clone(),
        Json(paid_schedule.job),
    )
    .await
    .map_err(|_| anyhow::anyhow!("opt-in credit quote denied"))?
    .0;
    assert_eq!(quote["funding_blockers"], json!([]));
    assert_eq!(quote["affordable_first_attempt"], true);
    assert!(crate::dispatch_profiles::node_funding_available(
        &live,
        "contribution",
        false
    ));
    assert!(!crate::dispatch_profiles::node_funding_available(
        &live,
        "contribution",
        true
    ));
    assert!(!crate::dispatch_profiles::funding_available(
        &live,
        "purchased-usd"
    ));
    let request = |at| ScheduleDefinition {
        job: job.clone(),
        timing: Timing::Once { at },
        options: Default::default(),
    };

    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE outbox IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let near = || {
        sqlx::query_scalar::<_, UtcInstant>("SELECT clock_timestamp()+interval '3 seconds'")
            .fetch_one(&app.pg)
    };
    let at = near().await?;
    let pending = request(at);
    let state = State(app.clone());
    let h = headers.clone();
    let saving = tokio::spawn(async move {
        crate::api::schedule(state, h, Json(pending))
            .await
            .map(|_| StatusCode::OK)
            .unwrap_or_else(|e| e.into_response().status())
    });
    wait_for_lock(app, blocker).await?;
    wait_past(&mut gate, at).await?;
    gate.commit().await?;
    assert_eq!(saving.await?, StatusCode::CONFLICT);
    let persisted: (bool, bool, bool) = sqlx::query_as(
        "SELECT EXISTS(SELECT FROM schedules WHERE tenant=$1),
                EXISTS(SELECT FROM submissions WHERE tenant=$1 AND request_id=$2),
                EXISTS(SELECT FROM outbox WHERE kind='schedule.created')",
    )
    .bind(tenant)
    .bind(request_id)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(persisted, (false, false, false));

    let at = near().await? + Duration::nanoseconds(321);
    let save = || crate::api::schedule(State(app.clone()), headers.clone(), Json(request(at)));
    let saved = save()
        .await
        .map_err(|_| anyhow::anyhow!("future schedule rejected"))?
        .0;
    let id: Uuid = serde_json::from_value(saved["schedule"].clone())?;
    let (pending, timing, event_next): (UtcInstant, Timing, UtcInstant) = {
        let (pending, timing, event_next) = sqlx::query_as(
            "SELECT s.next_at,s.timing,(o.data->>'next')::timestamptz
             FROM schedules s JOIN outbox o ON o.entity=s.id AND o.kind='schedule.created'
             WHERE s.id=$1",
        )
        .bind(id)
        .fetch_one(&app.pg)
        .await?;
        (pending, serde_json::from_value(timing)?, event_next)
    };
    assert_eq!(pending, at.truncate_to_micros());
    assert_eq!(event_next, pending);
    assert_eq!(saved["next"], json!([pending]));
    assert!(matches!(timing, Timing::Once { at } if at == pending));

    let mut clock = app.pg.begin().await?;
    wait_past(&mut clock, at).await?;
    clock.commit().await?;
    let replay = save()
        .await
        .map_err(|_| anyhow::anyhow!("schedule replay rejected"))?
        .0;
    assert_eq!(replay, saved);
    let resume = || {
        crate::api::resume_schedule(
            State(app.clone()),
            headers.clone(),
            Path(id),
            Query(crate::api::ScheduleControlRevision::default()),
        )
    };
    let active = resume()
        .await
        .map_err(|_| anyhow::anyhow!("active resume rejected"))?
        .0;
    assert_eq!(active, json!({"next":pending}));
    let state = || {
        sqlx::query_as::<_, (bool, i64, UtcInstant)>(
            "SELECT paused,revision,next_at FROM schedules WHERE id=$1",
        )
        .bind(id)
        .fetch_one(&app.pg)
    };
    assert_eq!(state().await?, (false, 1, pending));

    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE outbox IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let at = near().await?;
    let edit = crate::api::edit_schedule(
        State(app.clone()),
        headers.clone(),
        Path(id),
        Query(crate::api::ScheduleRevision::default()),
        Json(request(at)),
    );
    let unblocking = async {
        wait_for_lock(app, blocker).await?;
        wait_past(&mut gate, at).await?;
        gate.commit().await?;
        Ok::<_, anyhow::Error>(())
    };
    let (edited, released) = tokio::join!(edit, unblocking);
    released?;
    assert_eq!(
        edited.unwrap_err().into_response().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(state().await?, (false, 1, pending));

    sqlx::query("UPDATE schedules SET paused=true WHERE id=$1")
        .bind(id)
        .execute(&app.pg)
        .await?;
    let at = near().await?;
    let edited = crate::api::edit_schedule(
        State(app.clone()),
        headers.clone(),
        Path(id),
        Query(crate::api::ScheduleRevision::default()),
        Json(request(at)),
    )
    .await
    .map_err(|_| anyhow::anyhow!("future edit rejected"))?
    .0;
    assert_eq!(edited, json!({"schedule":id,"revision":2,"next":[at]}));
    assert_eq!(state().await?, (true, 2, at));
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE outbox IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let unblocking = async {
        wait_for_lock(app, blocker).await?;
        wait_past(&mut gate, at).await?;
        gate.commit().await?;
        Ok::<_, anyhow::Error>(())
    };
    let (resumed, released) = tokio::join!(resume(), unblocking);
    released?;
    assert_eq!(
        resumed.unwrap_err().into_response().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(state().await?, (true, 2, at));
    let events: Vec<String> =
        sqlx::query_scalar("SELECT kind FROM outbox WHERE entity=$1 ORDER BY id")
            .bind(id)
            .fetch_all(&app.pg)
            .await?;
    assert_eq!(events, ["schedule.created", "schedule.edited"]);
    let definition = crate::api::schedule_definition(State(app.clone()), headers.clone(), Path(id))
        .await
        .map_err(|_| anyhow::anyhow!("schedule definition denied"))?
        .0;
    assert_eq!(
        definition["budget_base_units"],
        job.quote.budget.to_string()
    );
    assert_eq!(
        definition["job"]["quote"]["budget"].as_i64(),
        Some(job.quote.budget)
    );
    let draft = |hour, zone| {
        crate::api::edit_schedule_timing(
            State(app.clone()),
            headers.clone(),
            Path(id),
            Json(crate::api::ScheduleTimingEdit {
                revision: 2,
                timing: Timing::Cron {
                    expression: format!("35 {hour} * * THU"),
                    timezone: zone,
                },
            }),
        )
    };
    let (left, right) = tokio::join!(
        draft(16, "America/Vancouver".into()),
        draft(9, "America/Toronto".into())
    );
    let mut saved = [left, right]
        .map(|outcome| outcome.map_or_else(|err| err.into_response().status(), |_| StatusCode::OK));
    saved.sort();
    assert_eq!(saved, [StatusCode::OK, StatusCode::CONFLICT]);
    let after = crate::api::schedule_definition(State(app.clone()), headers, Path(id))
        .await
        .map_err(|_| anyhow::anyhow!("edited schedule definition denied"))?
        .0;
    for field in ["job", "options", "budget_base_units", "paused", "label"] {
        assert_eq!(
            definition[field], after[field],
            "timing edit changed {field}"
        );
    }
    assert_eq!(after["revision"], 3);
    assert_eq!(after["timing"]["kind"], "cron");
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn unqualified_dispatch_profile_denies_work_but_preserves_quotes() -> Result<()> {
    use axum::{
        Json,
        body::to_bytes,
        extract::State,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
    };
    use compute_protocol::schedule::Timing;

    let (primary, schema, app, publisher) = test_database().await?;
    let tenant = Uuid::new_v4();
    let sha = digest(b"inert admission fixture");
    let resources = Resources {
        cpu_millis: 1000,
        ram_mib: 256,
        scratch_mib: 8,
        gpus: 1,
    };
    let review = sign(
        &publisher,
        "catalog",
        &Template {
            kind: Kind::VectorAdd,
            version: 1,
            image: format!("pool/fixture-vector-add@sha256:{sha}"),
            publisher: "disposable-fixture".into(),
            sbom_sha256: sha.clone(),
            provenance_sha256: sha.clone(),
            license: "Apache-2.0".into(),
            max: resources.clone(),
            timeout_s: 30,
            output_bytes: 1024,
        },
    )?;
    let token = digest(Uuid::new_v4().as_bytes());
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'runtime-admission')")
        .bind(tenant)
        .execute(&app.pg)
        .await?;
    sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,'consumer',now()+interval '30 minutes')")
        .bind(digest(token.as_bytes())).bind(tenant).execute(&app.pg).await?;
    sqlx::query("INSERT INTO catalog(name,version,review) VALUES('vector-add',1,$1)")
        .bind(serde_json::to_value(review)?)
        .execute(&app.pg)
        .await?;
    sqlx::query(
        "INSERT INTO artifacts(tenant,sha,bytes,peer,recipient) VALUES($1,$2,1,'{}','fixture')",
    )
    .bind(tenant)
    .bind(&sha)
    .execute(&app.pg)
    .await?;
    let mut headers = HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    headers.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    let definition: JobDef = serde_json::from_value(json!({
        "version":1,"template":"vector-add","template_version":1,
        "tasks":[{"input_sha256":sha,"parameters":{"kind":"vector-add","elements":4,"seed":1}}],
        "concurrency":1,"retries":0,"timeout_s":10,"max_start_delay_s":90,
        "resources":resources,"pool":"private","isolation":"runsc-nvidia-v1","max_output_bytes":1024,
        "quote":{"asset":"owner","meter":"cpu+gpu-active-v1","cpu_rate":0,"gpu_rate":0,"budget":0}
    }))?;
    let quote = crate::api::quote(
        State(app.clone()),
        headers.clone(),
        Json(definition.clone()),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(quote["dispatch_profile_qualified"], false);
    assert_eq!(quote["pool_fit"]["status"], "profile_unavailable");
    let denied = crate::api::submit(
        State(app.clone()),
        headers.clone(),
        Json(definition.clone()),
    )
    .await
    .unwrap_err()
    .into_response();
    assert_eq!(denied.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(denied.into_body(), 1024).await?)?;
    assert_eq!(body["code"], "dispatch_profile_unavailable");
    assert_eq!(
        body["error"],
        db::SubmissionDenial::DispatchProfileUnavailable.to_string()
    );

    let schedule = Uuid::new_v4();
    let due = UtcInstant::now() - Duration::seconds(2);
    sqlx::query(
        "INSERT INTO schedules(id,tenant,definition,timing,next_at) VALUES($1,$2,$3,$4,$5)",
    )
    .bind(schedule)
    .bind(tenant)
    .bind(serde_json::to_value(&definition)?)
    .bind(serde_json::to_value(Timing::Once { at: due })?)
    .bind(due)
    .execute(&app.pg)
    .await?;
    db::tick(&app).await?;
    let (status, jobs, attempts): (String, i64, i64) = sqlx::query_as(
        "SELECT status,(SELECT count(*) FROM jobs),(SELECT count(*) FROM attempts) FROM occurrences WHERE schedule_id=$1",
    ).bind(schedule).fetch_one(&app.pg).await?;
    assert_eq!(
        (status.as_str(), jobs, attempts),
        ("profile_unavailable", 0, 0)
    );

    headers.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    Box::pin(check_owner_gpu(&app, tenant, headers, definition)).await?;
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

// PostgreSQL fixture only. The signed telemetry here is synthetic and
// exercises dispatch fencing and accounting, never hardware qualification.
// An affordable quote and an approved owner GPU must never enable paid GPU dispatch.
async fn check_gpu_credit_denial(
    app: &App,
    tenant: Uuid,
    headers: &axum::http::HeaderMap,
    mut job: JobDef,
) -> Result<()> {
    use axum::{Json, body::to_bytes, extract::State, http::StatusCode, response::IntoResponse};
    use compute_protocol::gpu_tariff::{GpuBoardTariff, NvidiaBoard};

    let mut app = app.clone();
    app.contribution_credits = true;
    app.exchange_fixture = false;
    sqlx::query("INSERT INTO pool_members(account,pool) VALUES($1,$2)")
        .bind(tenant)
        .bind(&job.pool)
        .execute(&app.pg)
        .await?;
    sqlx::query("INSERT INTO wallets(account,asset,balance) VALUES($1,'contribution',1000000)")
        .bind(tenant)
        .execute(&app.pg)
        .await?;
    job.quote.asset = "contribution".into();
    job.quote.meter = "cpu+gpu-active-v2".into();
    job.quote.cpu_rate = 30;
    job.quote.budget = 1_000_000;
    for (board, rate) in [(NvidiaBoard::Rtx4070Ti, 104), (NvidiaBoard::Rtx5070Ti, 120)] {
        job.quote.gpu_board = Some(GpuBoardTariff {
            board,
            compute_unit_rate: 2,
            vram_gib_rate: 2,
        });
        job.quote.gpu_rate = rate;
        let mut headers = headers.clone();
        headers.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
        let quote = crate::api::quote(State(app.clone()), headers.clone(), Json(job.clone()))
            .await
            .unwrap()
            .0;
        assert_eq!(quote["affordable_first_attempt"], true);
        assert_eq!(quote["dispatch_profile_qualified"], false);
        assert_eq!(quote["cpu"]["maximum"], 360);
        assert_eq!(quote["gpu"]["maximum"], 12 * rate);
        assert_eq!(quote["gpu"]["allocated_seconds_billed"], false);
        assert_eq!(quote["maximum_per_attempt"], 360 + 12 * rate);
        let denied = crate::api::submit(State(app.clone()), headers, Json(job.clone()))
            .await
            .unwrap_err()
            .into_response();
        assert_eq!(denied.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(denied.into_body(), 1024).await?)?;
        assert_eq!(body["code"], "dispatch_profile_unavailable");
    }
    let state: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT balance,held,(SELECT count(*) FROM jobs),(SELECT count(*) FROM holds),
         (SELECT count(*) FROM transfers) FROM wallets WHERE account=$1 AND asset='contribution'",
    )
    .bind(tenant)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(state, (1_000_000, 0, 0, 0, 0));
    Ok(())
}

async fn check_result_claim(
    original: &App,
    access: &crate::api::NodeAccess,
    mut poll: Poll,
    mut job: JobDef,
) -> Result<()> {
    use axum::{Json, extract::State};
    let mut app = original.clone();
    app.contribution_credits = true;
    app.exchange_fixture = false;
    let tenant = Uuid::new_v4();
    let owner = poll.policy.owner;
    let mut tx = app.pg.begin().await?;
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'result-customer')")
        .bind(tenant)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO pool_members(account,pool) VALUES($1,'private')")
        .bind(tenant)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO artifacts(tenant,sha,bytes,peer,recipient)
        SELECT $1,sha,bytes,peer,recipient FROM artifacts WHERE tenant=$2",
    )
    .bind(tenant)
    .bind(owner)
    .execute(&mut *tx)
    .await?;
    billing::fund(&mut tx, tenant, CREDIT, Uuid::new_v4()).await?;
    tx.commit().await?;
    job.quote.asset = "contribution".into();
    job.quote.meter = "gpu-result-v1".into();
    job.quote.budget = CREDIT;
    job.validate()?;
    assert!(db::require_dispatch(&app, &job).is_err());
    app.gpu_results = true;
    db::require_dispatch(&app, &job)?;
    let mut h = consumer_headers(&app, tenant).await?;
    h.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    let quote = crate::api::quote(State(app.clone()), h.clone(), Json(job.clone()))
        .await
        .unwrap()
        .0;
    assert_eq!(quote["gpu"]["basis"], "verified-result-share");
    assert_eq!(quote["maximum_per_attempt"], CREDIT);
    assert_eq!(quote["dispatch_profile_qualified"], true);
    let _ = crate::api::submit(State(app.clone()), h, Json(job))
        .await
        .unwrap();
    poll.policy.assets.insert("contribution".into());
    poll.policy.organizations = BTreeSet::from([tenant]);
    assert!(
        db::claim(
            &app,
            access,
            Poll {
                protocol: poll.protocol,
                policy: poll.policy.clone(),
                capacity: poll.capacity.clone()
            },
            None
        )
        .await?
        .is_none()
    );
    poll.policy.paid_gpu_results = true;
    let dispatch = db::claim(&app, access, poll, None)
        .await?
        .context("funded GPU claim missing")?;
    let m: Manifest = verify(&app.signer.verifying_key(), "dispatch", &dispatch.manifest)?;
    assert!(m.result_tariff());
    assert_eq!(m.maximum()?, CREDIT);
    let (held, advertised): (i64, bool) = sqlx::query_as(
        "SELECT w.held,'contribution'=ANY(n.offer_assets)
         FROM wallets w JOIN nodes n ON n.id=$2
         WHERE w.account=$1 AND w.asset='contribution'",
    )
    .bind(tenant)
    .bind(m.node)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!((held, advertised), (CREDIT, true));
    db::authorized_attempt(&app, access, m.attempt, true).await?;
    assert!(
        db::authorized_attempt(original, access, m.attempt, true)
            .await
            .is_err()
    );
    sqlx::query("UPDATE attempts SET state='terminated' WHERE id=$1")
        .bind(m.attempt)
        .execute(&app.pg)
        .await?;
    sqlx::query("UPDATE tasks SET state='failed' WHERE id=$1")
        .bind(m.task)
        .execute(&app.pg)
        .await?;
    let balance: (i64, i64) = sqlx::query_as(
        "SELECT balance,held FROM wallets WHERE account=$1 AND asset='contribution'",
    )
    .bind(tenant)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(balance, (CREDIT, 0));
    let released: (String, i64) =
        sqlx::query_as("SELECT state,charged FROM holds WHERE attempt=$1")
            .bind(m.attempt)
            .fetch_one(&app.pg)
            .await?;
    assert_eq!(released, ("released".into(), 0));
    Ok(())
}

async fn check_owner_gpu(
    disabled: &App,
    tenant: Uuid,
    headers: axum::http::HeaderMap,
    mut job: JobDef,
) -> Result<()> {
    use crate::{api, dispatch_profiles::OwnerGpus, provider_capacity};
    use axum::{Extension, Json, extract::State};
    use compute_protocol::capacity::{DetectedGpu, GpuKind, PURPOSE, Report};
    let node = Uuid::new_v4();
    let gpu = format!("GPU-{}", Uuid::new_v4());
    let other_gpu = format!("GPU-{}", Uuid::new_v4());
    let spare = format!("GPU-{}", Uuid::new_v4());
    let larger = format!("GPU-{}", Uuid::new_v4());
    let supervisor = generate_signing_key()?;
    let mut app = disabled.clone();
    app.exchange_fixture = true;
    app.owner_gpus = OwnerGpus::new(vec![
        format!("{node}={gpu}").parse().unwrap(),
        format!("{node}={other_gpu}").parse().unwrap(),
        format!("{node}={spare}").parse().unwrap(),
        format!("{node}={larger}").parse().unwrap(),
    ])?;
    sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint,execution_key) VALUES($1,$2,$3,$4)")
        .bind(node)
        .bind(tenant)
        .bind(node.to_string())
        .bind(hex::encode(supervisor.verifying_key().to_bytes()))
        .execute(&app.pg)
        .await?;
    let peer = || Extension(api::Peer::fixture(node.to_string()));
    let access = api::node(&app, peer().0).await.unwrap();
    let input = &job.tasks[0].input_sha256;
    let recipient = "age137accmw8f6r4u2zll68n83g94gvs9zq577dpfd4shh976n0r43usyufz29";
    sqlx::query("UPDATE artifacts SET recipient=$3 WHERE tenant=$1 AND sha=$2")
        .bind(tenant)
        .bind(input)
        .bind(recipient)
        .execute(&app.pg)
        .await?;
    Box::pin(check_gpu_credit_denial(&app, tenant, &headers, job.clone())).await?;
    let result_job = job.clone();
    let image = format!("pool/fixture-vector-add@sha256:{input}");
    for seed in 2..=4 {
        let mut shard = job.tasks[0].clone();
        shard.parameters = Parameters::VectorAdd { elements: 8, seed };
        job.tasks.push(shard);
    }
    job.concurrency = 3;
    job.retries = 2;
    job.gpu_vram_mib = Some(10 * 1024);
    let mut live = app.clone();
    live.exchange_fixture = false;
    live.contribution_credits = true;
    assert!(matches!(
        db::require_dispatch(&live, &job),
        Err(db::SubmissionDenial::CreditRequired)
    ));
    assert!(
        api::quote(State(live.clone()), headers.clone(), Json(job.clone()))
            .await
            .is_err()
    );
    let mut refusal_headers = headers.clone();
    refusal_headers.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    assert!(
        api::submit(State(live.clone()), refusal_headers, Json(job.clone()))
            .await
            .is_err()
    );
    let mut refused = job.clone();
    refused.quote.asset = "contribution".into();
    assert!(db::require_dispatch(&app, &refused).is_err());
    refused = job.clone();
    refused.timeout_s = GPU_MAX_SECONDS + 1;
    assert!(db::require_dispatch(&app, &refused).is_err());
    let _ = api::submit(State(app.clone()), headers.clone(), Json(job.clone()))
        .await
        .unwrap();

    // Keep three host slots available so the device reservation is the
    // only constraint preventing a third simultaneous lease.
    let limits = Resources {
        cpu_millis: 3000,
        ram_mib: 768,
        scratch_mib: 24,
        gpus: 1,
    };
    let policy: Policy = serde_json::from_value(json!({
        "revision":1,"owner":tenant,"organizations":[tenant],"pools":["private"],
        "templates":["vector-add/1"],"images":[image],"profiles":[GPU_PROFILE],
        "gpu_uuids":[gpu,other_gpu,spare,larger],"limits":limits,"concurrency":3,"max_seconds":180,
        "timezone":"UTC","windows":[{"weekdays":[1,2,3,4,5,6,7],"start":"00:00:00","end":"00:00:00"}],
        "finish_before_close":false,"assets":["owner"],"min_cpu_rate":0,"min_gpu_rate":0,"paused":false
    }))?;
    let poll = || Poll {
        protocol: compute_protocol::PROTOCOL,
        policy: policy.clone(),
        capacity: Capacity {
            limits: limits.clone(),
            arch: "x86_64".into(),
            profiles: vec![GPU_PROFILE.into()],
            gpu_uuids: vec![gpu.clone(), other_gpu.clone()],
            gpu_free_mib: std::collections::BTreeMap::from([
                (gpu.clone(), 12 * 1024),
                (other_gpu.clone(), 16 * 1024),
            ]),
        },
    };
    let claim = || db::claim(&app, &access, poll(), None);
    assert!(db::claim(disabled, &access, poll(), None).await.is_err());
    assert!(claim().await?.is_none());
    let Json(challenge) = provider_capacity::challenge(State(app.clone()), peer())
        .await
        .unwrap();
    let host = Resources {
        gpus: 0,
        ..limits.clone()
    };
    let report = Report {
        node,
        nonce: challenge.nonce,
        boot: Uuid::new_v4(),
        arch: "x86_64".into(),
        host_fingerprint: digest(node.as_bytes()),
        offered: host.clone(),
        detected: host,
        selected_gpus: vec![
            gpu.clone(),
            other_gpu.clone(),
            spare.clone(),
            larger.clone(),
        ],
        detected_gpus: vec![
            DetectedGpu {
                uuid: spare.clone(),
                model: "NVIDIA GeForce RTX 4070 Ti".into(),
                vram_bytes: 12 << 30,
                kind: GpuKind::Whole,
            },
            DetectedGpu {
                uuid: larger.clone(),
                model: "NVIDIA L4".into(),
                vram_bytes: 22 << 30,
                kind: GpuKind::Whole,
            },
            DetectedGpu {
                uuid: gpu.clone(),
                model: "NVIDIA L4".into(),
                vram_bytes: 22 << 30,
                kind: GpuKind::Whole,
            },
            DetectedGpu {
                uuid: other_gpu.clone(),
                model: "NVIDIA GeForce RTX 4070 Ti".into(),
                vram_bytes: 12 << 30,
                kind: GpuKind::Whole,
            },
        ],
    };
    let _ = provider_capacity::submit(
        State(app.clone()),
        peer(),
        Json(sign(&supervisor, PURPOSE, &report)?),
    )
    .await
    .unwrap();
    assert!(claim().await?.is_none());
    let mut tx = app.pg.begin().await?;
    provider_capacity::approve(&mut tx, node, report.nonce, tenant)
        .await
        .unwrap();
    tx.commit().await?;
    let mut wrong = poll();
    wrong.capacity.gpu_uuids[0] = format!("GPU-{}", Uuid::new_v4());
    assert!(db::claim(&app, &access, wrong, None).await.is_err());
    let mut wrong = poll();
    wrong.capacity.gpu_uuids[1] = gpu.clone();
    assert!(db::claim(&app, &access, wrong, None).await.is_err());
    let mut wrong = poll();
    wrong.capacity.limits.gpus = 2;
    assert!(db::claim(&app, &access, wrong, None).await.is_err());
    Box::pin(check_result_claim(&app, &access, poll(), result_job)).await?;
    assert!(db::claim(&live, &access, poll(), None).await?.is_none());
    let mut low_vram = poll();
    low_vram
        .capacity
        .gpu_free_mib
        .values_mut()
        .for_each(|mib| *mib = 8 * 1024);
    assert!(db::claim(&app, &access, low_vram, None).await?.is_none());
    let (a, b) = tokio::try_join!(claim(), claim())?;
    assert_ne!(a.is_some(), b.is_some(), "only one GPU lease may be live");
    let dispatch = a.or(b).unwrap();
    let m: Manifest = verify(&app.signer.verifying_key(), "dispatch", &dispatch.manifest)?;
    assert_eq!(m.gpu_uuids, vec![gpu.clone()]);
    assert_eq!(m.gpu_vram_mib, Some(10 * 1024));
    assert_eq!(m.tenant, tenant);
    assert!(
        db::authorized_attempt(&live, &access, m.attempt, true)
            .await
            .is_err()
    );
    assert!(
        db::authorized_attempt(disabled, &access, m.attempt, true)
            .await
            .is_err()
    );
    db::authorized_attempt(&app, &access, m.attempt, true).await?;
    let started = UtcInstant::now().timestamp_millis();
    assert!(claim().await?.is_none());
    let Json(quote) = api::quote(State(app.clone()), headers.clone(), Json(job))
        .await
        .unwrap();
    assert_eq!(quote["dispatch_profile_qualified"], true);
    let f = Finish {
        attempt: m.attempt,
        fence: m.fence,
        gpu: Some(GpuReading {
            uuid: gpu.clone(),
            started_ms: started,
            allocated_us: 100,
            covered_us: 60,
            active_pct_us: 3000,
            intervals: vec![
                GpuInterval {
                    us: 60,
                    pct: Some(50),
                },
                GpuInterval { us: 40, pct: None },
            ],
        }),
        cpu_us: 0,
        boot_id: report.boot,
        cgroup: workload_name(node, m.attempt),
        output_sha256: digest(b"fixture ciphertext"),
        output_bytes: 400,
    };
    let hash = digest(&serde_jcs::to_vec(&m)?);
    let finish = |finish| {
        let proof = sign(
            &supervisor,
            "supervisor-execution-v1",
            &ExecutionRecord {
                manifest_sha256: hash.clone(),
                finish,
            },
        )
        .unwrap();
        api::finish(
            State(app.clone()),
            peer(),
            axum::http::HeaderMap::new(),
            Json(proof),
        )
    };
    let mut altered = f.clone();
    altered.gpu = None;
    assert!(finish(altered).await.is_err());
    let mut altered = f.clone();
    altered.gpu.as_mut().unwrap().uuid = format!("GPU-{}", Uuid::new_v4());
    assert!(finish(altered).await.is_err());
    for _ in 0..2 {
        let Json(reply) = finish(f.clone()).await.unwrap();
        assert_eq!(reply["available"], true);
    }
    let Json(summary) = crate::console::attempt_summary(
        State(app.clone()),
        headers.clone(),
        axum::extract::Path(m.attempt),
    )
    .await
    .unwrap();
    assert_eq!(summary["gpu_usage"], serde_json::to_value(&f.gpu)?);
    let mut tx = app.pg.begin().await?;
    assert_eq!(billing::settle(&mut tx, &m, &f, &app.signer).await?, 0);
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM holds WHERE job=$1), (SELECT count(*) FROM outbox WHERE kind='result.available')"
    ).bind(m.job).fetch_one(&mut *tx).await?;
    assert_eq!(counts, (0, 1));
    tx.commit().await?;

    let dual = || {
        let mut both = poll();
        both.policy.limits.gpus = 2;
        both.capacity.limits.gpus = 2;
        both
    };
    let concurrent = || db::claim(&app, &access, dual(), None);
    let (first, second) = tokio::try_join!(concurrent(), concurrent())?;
    let decode = |dispatch: Dispatch| -> Result<Manifest> {
        verify(&app.signer.verifying_key(), "dispatch", &dispatch.manifest)
    };
    let first = decode(first.expect("first physical device"))?;
    let second = decode(second.expect("other physical device"))?;
    let (first, second) = if first.gpu_uuids[0] == gpu {
        (first, second)
    } else {
        (second, first)
    };
    assert_ne!(first.task, second.task);
    assert_ne!(first.gpu_uuids, second.gpu_uuids);
    assert!(concurrent().await?.is_none(), "both UUIDs are leased");

    // Idle inventory can shrink while inputs are staged. A provider must
    // still be able to start the reserved task unless permission changed.
    let partial = || {
        let mut offered = dual();
        offered.capacity.gpu_uuids.clone_from(&second.gpu_uuids);
        offered
            .capacity
            .gpu_free_mib
            .retain(|id, _| second.gpu_uuids.contains(id));
        offered.capacity.limits.gpus = 1;
        offered
    };
    let mut withdrawn = partial();
    withdrawn.policy.gpu_uuids.remove(&first.gpu_uuids[0]);
    assert!(db::claim(&app, &access, withdrawn, None).await?.is_none());
    assert!(
        db::authorized_attempt(&app, &access, first.attempt, true)
            .await
            .is_err()
    );
    assert!(db::claim(&app, &access, partial(), None).await?.is_none());
    db::authorized_attempt(&app, &access, first.attempt, true).await?;
    db::authorized_attempt(&app, &access, second.attempt, true).await?;
    for state in ["cancel_requested", "termination_unconfirmed"] {
        sqlx::query("UPDATE attempts SET state=$1 WHERE id=$2")
            .bind(state)
            .bind(first.attempt)
            .execute(&app.pg)
            .await?;
        assert!(
            concurrent().await?.is_none(),
            "{state} still reserves its UUID"
        );
    }
    // Owner-only CUDA failure reports must survive replay and avoid failed
    // devices even when they appear first in a fresh inventory.
    use compute_protocol::gpu_memory::{DEFERRED_PURPOSE, GpuMemoryFailure, PROOF_PURPOSE};
    sqlx::query("UPDATE tasks SET state='cancelled' WHERE job=$1 AND state='queued'")
        .bind(second.job)
        .execute(&app.pg)
        .await?;
    let before: (i32, Option<UtcInstant>) =
        sqlx::query_as("SELECT relocations,retry_until FROM tasks WHERE id=$1")
            .bind(second.task)
            .fetch_one(&app.pg)
            .await?;
    let report_deferral = |proof| {
        api::terminated(
            State(app.clone()),
            peer(),
            axum::extract::Path(second.attempt),
            Json(proof),
        )
    };
    let termination = TerminationRecord::for_manifest(&second)?;
    assert!(
        report_deferral(sign(&app.signer, DEFERRED_PURPOSE, &termination)?)
            .await
            .is_err()
    );
    let deferral = sign(&supervisor, DEFERRED_PURPOSE, &termination)?;
    for _ in 0..2 {
        let Json(receipt) = report_deferral(deferral.clone()).await.unwrap();
        assert_eq!(receipt["acknowledged"], true);
    }
    let requeued: (String, i64, i32, Option<UtcInstant>, String, String) = sqlx::query_as(
        "SELECT t.state,t.fence,t.relocations,t.retry_until,j.pending_reason_code,a.state
         FROM tasks t JOIN jobs j ON j.id=t.job JOIN attempts a ON a.task=t.id
         WHERE a.id=$1",
    )
    .bind(second.attempt)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(
        requeued,
        (
            "queued".into(),
            second.fence + 1,
            before.0,
            before.1,
            "gpu_vram_unavailable".into(),
            "terminated".into(),
        )
    );
    let mut current = decode(concurrent().await?.expect("GPU capacity has returned"))?;
    assert_eq!(current.task, second.task);
    assert_eq!(current.gpu_uuids, second.gpu_uuids);
    db::authorized_attempt(&app, &access, current.attempt, true).await?;

    // Prelaunch deferral must leave all three actual CUDA attempts available.
    for (index, expected) in [
        "waiting_same_vram",
        "waiting_larger_vram",
        "retries_exhausted",
    ]
    .into_iter()
    .enumerate()
    {
        let mut failure = GpuMemoryFailure {
            termination: TerminationRecord::for_manifest(&current)?,
            gpu_uuid: current.gpu_uuids[0].clone(),
            usable_vram_mib: 11_900,
            cpu_us: Some(0),
            gpu_coverage_us: 0,
            gpu_active_pct_us: 0,
        };
        let send = |proof| {
            crate::gpu_memory::report(
                State(app.clone()),
                peer(),
                axum::extract::Path(current.attempt),
                Json(proof),
            )
        };
        assert!(
            send(sign(&app.signer, PROOF_PURPOSE, &failure)?)
                .await
                .is_err()
        );
        let proof = sign(&supervisor, PROOF_PURPOSE, &failure)?;
        for _ in 0..2 {
            let Json(reply) = send(proof.clone()).await.unwrap();
            assert_eq!(reply["acknowledged"], true);
        }
        failure.usable_vram_mib += 1;
        assert!(
            send(sign(&supervisor, PROOF_PURPOSE, &failure)?)
                .await
                .is_err()
        );
        let detail: serde_json::Value = sqlx::query_scalar("SELECT gpu_memory_failure_detail($1)")
            .bind(current.attempt)
            .fetch_one(&app.pg)
            .await?;
        assert_eq!(detail["outcome"], expected);
        assert_eq!(detail["charge_base_units"], "0");
        let mut cards = dual();
        cards.capacity.gpu_uuids = vec![other_gpu.clone(), larger.clone(), spare.clone()];
        cards.capacity.gpu_free_mib = std::collections::BTreeMap::from([
            (other_gpu.clone(), 12 * 1024),
            (larger.clone(), 22 * 1024),
            (spare.clone(), 12 * 1024),
        ]);
        let next = db::claim(&app, &access, cards, None).await?;
        if index == 2 {
            assert!(next.is_none(), "an exhausted shard cannot run again");
            break;
        }
        let next = decode(next.expect("eligible retry card"))?;
        assert_eq!(next.task, current.task);
        assert_eq!(
            next.gpu_uuids[0],
            if index == 0 { &spare } else { &larger }.as_str()
        );
        db::authorized_attempt(&app, &access, next.attempt, true).await?;
        current = next;
    }
    Ok(())
}

async fn check_schedule_admission(app: &App, tenant: Uuid, mut def: JobDef) -> Result<()> {
    let insert = |at, timing, options, def: &JobDef| {
        let id = Uuid::new_v4();
        let definition = serde_json::to_value(def);
        async move {
            sqlx::query("INSERT INTO schedules(id,tenant,definition,timing,next_at,options) VALUES($1,$2,$3,$4,$5,$6)")
                .bind(id).bind(tenant).bind(definition?).bind(timing).bind(at).bind(options)
                .execute(&app.pg).await?;
            Ok::<_, anyhow::Error>(id)
        }
    };
    let states = |id| {
        sqlx::query_as::<_, (String, bool)>("SELECT o.status,EXISTS(SELECT FROM jobs j WHERE j.occurrence=o.id) FROM occurrences o WHERE o.schedule_id=$1 ORDER BY o.scheduled_for")
            .bind(id).fetch_all(&app.pg)
    };

    def.max_start_delay_s = 3;
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE outbox IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let due: UtcInstant = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&app.pg)
        .await?;
    let once = insert(due, json!({"kind":"once","at":due}), json!({}), &def).await?;
    let a = app.clone();
    let ticking = tokio::spawn(async move { db::tick(&a).await });
    wait_for_lock(app, blocker).await?;
    wait_past(&mut gate, due + Duration::seconds(3)).await?;
    gate.commit().await?;
    ticking.await??;
    assert_eq!(states(once).await?, [("expired".into(), false)]);
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox WHERE kind='job.created'")
        .fetch_one(&app.pg)
        .await?;
    assert_eq!(jobs, 1, "only the original fixture job emitted an event");

    sqlx::query("UPDATE admission_limits SET outstanding_tasks=2 WHERE tenant=$1")
        .bind(tenant)
        .execute(&app.pg)
        .await?;
    let due: UtcInstant =
        sqlx::query_scalar("SELECT date_trunc('minute',clock_timestamp())-interval '2 minutes'")
            .fetch_one(&app.pg)
            .await?;
    def.max_start_delay_s = 600;
    let recurring = insert(
        due,
        json!({"kind":"cron","expression":"* * * * *","timezone":"America/Vancouver"}),
        json!({"max_active_runs":1,"catch_up_count":2,"catch_up_age_s":400}),
        &def,
    )
    .await?;
    db::tick(app).await?;
    assert_eq!(
        states(recurring).await?,
        [
            ("account_backlog_limit".into(), false),
            ("account_backlog_limit".into(), false),
        ]
    );
    Ok(())
}

async fn check_retired_input_receipt(
    app: &App,
    manifest: &Manifest,
    source: &ed25519_dalek::SigningKey,
    receiver: &ed25519_dalek::SigningKey,
) -> Result<()> {
    use axum::extract::{Path, State};
    use axum::{Extension, Json};
    use compute_protocol::peer::{Permit, TransferProof};
    let id = manifest.attempt;
    let node = manifest.node;
    let peer = || Extension(crate::api::Peer::fixture(node.to_string()));
    sqlx::query("UPDATE nodes SET peer=$1 WHERE id=$2")
        .bind(json!({"id":hex::encode(receiver.verifying_key().to_bytes()),"direct":[]}))
        .bind(node)
        .execute(&app.pg)
        .await?;
    let ticket = crate::peers::input(State(app.clone()), peer(), Path(id))
        .await
        .map_err(|_| anyhow::anyhow!("input ticket denied"))?
        .0;
    let permit: Permit = verify(&app.signer.verifying_key(), "peer-read", &ticket.permit)?;
    let proof = TransferProof {
        source: sign(source, "peer-served", &permit)?,
        receipt: sign(receiver, "received", &permit)?,
        permit: ticket.permit,
    };
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE transfer_receipts IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let state = State(app.clone());
    let old = peer();
    let waiting = tokio::spawn(async move {
        crate::api::start(state, old, Path(id), Json(proof))
            .await
            .map(|_| axum::http::StatusCode::OK)
            .unwrap_or_else(|e| axum::response::IntoResponse::into_response(e).status())
    });
    wait_for_lock(app, blocker).await?;
    // The uploader passed the initial mTLS identity check before retirement.
    sqlx::query("UPDATE nodes SET revoked=true WHERE id=$1")
        .bind(node)
        .execute(&mut *gate)
        .await?;
    gate.commit().await?;
    assert_eq!(waiting.await?, axum::http::StatusCode::FORBIDDEN);
    let state: (bool, bool) = sqlx::query_as("SELECT EXISTS(SELECT FROM transfer_receipts WHERE transfer=$1), EXISTS(SELECT FROM attempts WHERE id=$2 AND started_at IS NOT NULL)")
        .bind(permit.transfer).bind(id).fetch_one(&app.pg).await?;
    assert_eq!(state, (false, false));
    Ok(())
}

async fn check_transfer_token_expiry(
    app: &App,
    tenant: Uuid,
    transfer: Uuid,
    proof: compute_protocol::peer::TransferProof,
) -> Result<()> {
    let token = digest(Uuid::new_v4().as_bytes());
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE transfer_receipts IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let expires = sqlx::query_scalar("INSERT INTO tokens VALUES($1,$2,'consumer',clock_timestamp()+interval '3 seconds',false) RETURNING expires")
        .bind(digest(token.as_bytes())).bind(tenant).fetch_one(&app.pg).await?;
    let state = axum::extract::State(app.clone());
    let waiting = tokio::spawn(async move {
        crate::peers::result_transfer(state, headers, axum::Json(proof))
            .await
            .map(|_| axum::http::StatusCode::OK)
            .unwrap_or_else(|e| axum::response::IntoResponse::into_response(e).status())
    });
    wait_for_lock(app, blocker).await?;
    wait_past(&mut gate, expires).await?;
    gate.commit().await?;
    assert_eq!(waiting.await?, axum::http::StatusCode::FORBIDDEN);
    let recorded: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT FROM transfer_receipts WHERE transfer=$1)")
            .bind(transfer)
            .fetch_one(&app.pg)
            .await?;
    assert!(!recorded);
    Ok(())
}

async fn check_delivery_deadline(
    app: &App,
    headers: axum::http::HeaderMap,
    manifest: &Manifest,
    ack: crate::peers::Ack,
) -> Result<()> {
    let deadline: UtcInstant = sqlx::query_scalar("SELECT result_until FROM attempts WHERE id=$1")
        .bind(manifest.attempt)
        .fetch_one(&app.pg)
        .await?;
    let short: UtcInstant = sqlx::query_scalar("UPDATE attempts SET result_until=clock_timestamp()+interval '1 second' WHERE id=$1 RETURNING result_until")
        .bind(manifest.attempt).fetch_one(&app.pg).await?;
    let mut gate = app.pg.begin().await?;
    let blocker: i32 = if manifest.quote.meter == "cpu-v2" {
        // Block after acceptance has written both validation and carry, but
        // before the debit. Every write must roll back if the deadline elapses.
        sqlx::query_scalar(
            "SELECT pg_backend_pid() FROM wallets WHERE account=$1 AND asset=$2 FOR UPDATE",
        )
        .bind(manifest.tenant)
        .bind(&manifest.quote.asset)
        .fetch_one(&mut *gate)
        .await?
    } else {
        sqlx::query_scalar("SELECT pg_backend_pid() FROM jobs WHERE id=$1 FOR UPDATE")
            .bind(manifest.job)
            .fetch_one(&mut *gate)
            .await?
    };
    let a = app.clone();
    let waiting = tokio::spawn(async move {
        crate::peers::ack(axum::extract::State(a), headers, axum::Json(ack))
            .await
            .is_err()
    });
    wait_for_lock(app, blocker).await?;
    sqlx::query("SELECT pg_sleep(GREATEST(0::double precision,extract(epoch from ($1::timestamptz-clock_timestamp()))::double precision)+0.02)")
        .bind(short).execute(&mut *gate).await?;
    gate.commit().await?;
    assert!(waiting.await?);
    let state: (String,String,i64,bool) = sqlx::query_as("SELECT a.state,h.state,h.charged,EXISTS(SELECT FROM attempt_evidence WHERE attempt=a.id AND kind='validation') FROM attempts a JOIN holds h ON h.attempt=a.id WHERE a.id=$1")
        .bind(manifest.attempt).fetch_one(&app.pg).await?;
    assert_eq!(state, ("awaiting_delivery".into(), "held".into(), 0, false));
    if manifest.quote.meter == "cpu-v2" {
        assert!(!sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT FROM cpu_tariff_carry) OR EXISTS(SELECT FROM attempt_evidence WHERE kind='cpu-settlement')")
            .fetch_one(&app.pg).await?);
    }
    sqlx::query("UPDATE attempts SET result_until=$1 WHERE id=$2")
        .bind(deadline)
        .bind(manifest.attempt)
        .execute(&app.pg)
        .await?;
    Ok(())
}

async fn check_recipient_registration(
    app: &App,
    customer: Uuid,
    sha: &str,
    peer: &str,
    recipient: &str,
) -> Result<()> {
    use axum::{Json, extract::State, http::HeaderMap};
    use compute_protocol::peer::{Address, InputRecord};
    let token = digest(Uuid::new_v4().as_bytes());
    sqlx::query("INSERT INTO tokens VALUES($1,$2,'consumer',now()+interval '2 minutes',false)")
        .bind(digest(token.as_bytes()))
        .bind(customer)
        .execute(&app.pg)
        .await?;
    let mut headers = HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    let register = |peer_id: &str, key: &str| {
        crate::peers::register(
            State(app.clone()),
            headers.clone(),
            Json(InputRecord {
                peer: Address {
                    id: peer_id.into(),
                    direct: vec![],
                },
                bytes: 1,
                sha256: sha.into(),
                recipient: key.into(),
            }),
        )
    };
    let invalid = format!("age1{}", "a".repeat(58));
    assert!(register(peer, &invalid).await.is_err());
    assert!(
        register(
            &hex::encode(app.signer.verifying_key().to_bytes()),
            recipient
        )
        .await
        .is_err()
    );
    assert!(register(peer, recipient).await.is_ok());
    assert!(register(peer, recipient).await.is_ok());
    let other = "age1t7rxyev2z3rw82stdlrrepyc39nvn86l5078zqkf5uasdy86jp6svpy7pa";
    assert!(result_recipient_ok(other));
    assert!(register(peer, other).await.is_err());
    let repaired: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE entity=$1 AND kind='artifact.recipient_repaired'",
    )
    .bind(customer)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(repaired, 1);
    Ok(())
}
async fn claim_before_suspension(
    app: &App,
    subject: Uuid,
    node: Uuid,
    poll: Poll,
) -> Result<Dispatch> {
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE attempt_evidence IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let issuing = app.clone();
    let grant = tokio::spawn(async move { claim_for_node(&issuing, node, poll).await });
    wait_for_lock(app, blocker).await?;
    let mut operator = app.pg.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='150ms'")
        .execute(&mut *operator)
        .await?;
    let pending = sqlx::query("UPDATE accounts SET disabled=true WHERE id=$1")
        .bind(subject)
        .execute(&mut *operator)
        .await
        .unwrap_err();
    assert_eq!(
        pending.as_database_error().unwrap().code().as_deref(),
        Some("55P03")
    );
    operator.rollback().await?;
    gate.commit().await?;
    Ok(grant
        .await??
        .expect("claim commits before the operator can suspend"))
}

async fn check_consumed_token(app: &App, customer: Uuid, job: JobDef) -> Result<()> {
    use axum::{Json, extract::State, http::HeaderMap};
    let token = digest(Uuid::new_v4().as_bytes());
    let key = digest(token.as_bytes());
    sqlx::query("INSERT INTO tokens VALUES($1,$2,'consumer',now()+interval '2 minutes',false)")
        .bind(&key)
        .bind(customer)
        .execute(&app.pg)
        .await?;
    let mut headers = HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    headers.insert("idempotency-key", Uuid::new_v4().to_string().parse()?);
    let mut gate = app.pg.begin().await?;
    sqlx::query("UPDATE tokens SET consumed=true WHERE digest=$1")
        .bind(key)
        .execute(&mut *gate)
        .await?;
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let submitting = app.clone();
    let request = tokio::spawn(async move {
        crate::api::submit(State(submitting), headers, Json(job))
            .await
            .is_ok()
    });
    wait_for_lock(app, blocker).await?;
    gate.commit().await?;
    assert!(!request.await?);
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs WHERE tenant=$1")
        .bind(customer)
        .fetch_one(&app.pg)
        .await?;
    assert_eq!(jobs, 1);
    Ok(())
}

async fn check_account_shutdown(
    app: &App,
    subject: Uuid,
    m: &Manifest,
    supervisor: &ed25519_dalek::SigningKey,
) -> Result<()> {
    use crate::api;
    use axum::{
        Extension, Json,
        extract::{Path, State},
    };
    let state = || State(app.clone());
    let peer = || Extension(api::Peer::fixture(m.node.to_string()));
    let path = || Path(m.attempt);
    sqlx::query("UPDATE nodes SET draining=true WHERE id=$1")
        .bind(m.node)
        .execute(&app.pg)
        .await?;
    let lease = api::heartbeat(state(), peer(), path())
        .await
        .expect("running attempt may finish during drain");
    let renewal: Renewal = verify(&app.signer.verifying_key(), "lease", &lease.0)?;
    assert_eq!(
        (renewal.node, renewal.attempt, renewal.fence),
        (m.node, m.attempt, m.fence)
    );
    assert!(renewal.until <= m.expires && renewal.until > UtcInstant::now());
    assert!(
        authorized_attempt(&app.pg, m.node, m.attempt, false)
            .await
            .is_err()
    );
    sqlx::query("UPDATE nodes SET draining=false WHERE id=$1")
        .bind(m.node)
        .execute(&app.pg)
        .await?;
    let mut gate = app.pg.begin().await?;
    sqlx::query("UPDATE accounts SET disabled=true WHERE id=$1")
        .bind(subject)
        .execute(&mut *gate)
        .await?;
    let deadline: UtcInstant = sqlx::query_scalar("SELECT recover_until FROM attempts WHERE id=$1")
        .bind(m.attempt)
        .fetch_one(&mut *gate)
        .await?;
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let renewing = app.clone();
    let node = m.node;
    let attempt = m.attempt;
    let renewal = tokio::spawn(async move {
        api::heartbeat(
            State(renewing),
            Extension(api::Peer::fixture(node.to_string())),
            Path(attempt),
        )
        .await
        .is_ok()
    });
    wait_for_lock(app, blocker).await?;
    gate.commit().await?;
    assert!(!renewal.await?);
    assert!(api::heartbeat(state(), peer(), path()).await.is_err());
    assert!(
        authorized_attempt(&app.pg, m.node, m.attempt, true)
            .await
            .is_err()
    );
    let (_, stop) = api::leases(state(), peer())
        .await
        .expect("read node stop orders")
        .0
        .into_iter()
        .find_map(|lease| {
            (lease.attempt == m.attempt && lease.state == "cancel_requested")
                .then_some((lease.attempt, lease.stop?))
        })
        .expect("disabled account can retrieve its signed stop");
    let stopped: Manifest = verify(&app.signer.verifying_key(), "stop-attempt-v1", &stop)?;
    assert_eq!(stopped.attempt, m.attempt);
    let before: Option<(String, i64)> =
        sqlx::query_as("SELECT state,charged FROM holds WHERE attempt=$1")
            .bind(m.attempt)
            .fetch_optional(&app.pg)
            .await?;
    if m.quote.asset == "owner" {
        assert!(before.is_none());
    } else {
        assert_eq!(before, Some(("held".into(), 0)));
    }
    // Re-enable one customer before the stop receipt arrives. The old attempt
    // must still require termination; permissions cannot resurrect its fence.
    if subject == m.tenant && m.quote.asset != "owner" {
        sqlx::query("UPDATE accounts SET disabled=false WHERE id=$1")
            .bind(subject)
            .execute(&app.pg)
            .await?;
        assert!(api::heartbeat(state(), peer(), path()).await.is_err());
        assert!(
            authorized_attempt(&app.pg, m.node, m.attempt, true)
                .await
                .is_err()
        );
    }
    let receipt = sign(
        supervisor,
        "supervisor-terminated-v1",
        &TerminationRecord::for_manifest(m)?,
    )?;
    let _ = api::terminated(state(), peer(), path(), Json(receipt.clone()))
        .await
        .expect("suspended node termination");
    sqlx::query("UPDATE accounts SET disabled=false WHERE id=$1")
        .bind(subject)
        .execute(&app.pg)
        .await?;
    let _ = api::terminated(state(), peer(), path(), Json(receipt))
        .await
        .expect("idempotent termination");
    assert!(api::heartbeat(state(), peer(), path()).await.is_err());
    assert!(
        authorized_attempt(&app.pg, m.node, m.attempt, true)
            .await
            .is_err()
    );
    let (phase, expiry): (String, UtcInstant) =
        sqlx::query_as("SELECT state,recover_until FROM attempts WHERE id=$1")
            .bind(m.attempt)
            .fetch_one(&app.pg)
            .await?;
    assert_eq!(phase, "recovering");
    assert!(expiry < deadline);
    for (event, id) in [
        ("account.disabled", subject),
        ("account.enabled", subject),
        ("attempt.account_disabled", m.attempt),
        ("attempt.termination_confirmed", m.attempt),
    ] {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM outbox WHERE kind=$1 AND entity=$2")
                .bind(event)
                .bind(id)
                .fetch_one(&app.pg)
                .await?;
        assert_eq!(count, 1);
    }
    let holds: Vec<(String, i64)> =
        sqlx::query_as("SELECT state,charged FROM holds WHERE attempt=$1")
            .bind(m.attempt)
            .fetch_all(&app.pg)
            .await?;
    if m.quote.asset == "owner" {
        assert!(holds.is_empty());
    } else {
        assert_eq!(holds, vec![("released".into(), 0)]);
    }
    Ok(())
}

// Hold the grant insert until the presenting certificate has left its overlap.
// The attempt and its current certificate remain authorized throughout.
async fn check_retired_ticket_expiry(app: &App, m: &Manifest) -> Result<()> {
    let fp = digest(Uuid::new_v4().as_bytes());
    sqlx::query(
        "INSERT INTO node_previous_certs VALUES($1,$2,clock_timestamp()+interval '1 hour')",
    )
    .bind(&fp)
    .bind(m.node)
    .execute(&app.pg)
    .await?;
    let count = || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM transfer_grants WHERE attempt=$1")
            .bind(m.attempt)
            .fetch_one(&app.pg)
    };
    let before = count().await?;
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE transfer_grants IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let issuing = app.clone();
    let attempt = m.attempt;
    let peer = crate::api::Peer::fixture(fp.clone());
    let request = tokio::spawn(async move {
        crate::peers::input(
            axum::extract::State(issuing),
            axum::Extension(peer),
            axum::extract::Path(attempt),
        )
        .await
        .map(|_| axum::http::StatusCode::OK)
        .unwrap_or_else(|error| axum::response::IntoResponse::into_response(error).status())
    });
    wait_for_lock(app, blocker).await?;
    sqlx::query("UPDATE node_previous_certs SET expires=clock_timestamp() WHERE fingerprint=$1")
        .bind(fp)
        .execute(&mut *gate)
        .await?;
    gate.commit().await?;
    assert_eq!(request.await?, axum::http::StatusCode::FORBIDDEN);
    assert_eq!(before, count().await?);
    Ok(())
}

async fn check_cancel_token_expiry(app: &App, customer: Uuid) -> Result<()> {
    let job: Uuid = sqlx::query_scalar("SELECT id FROM jobs WHERE tenant=$1")
        .bind(customer)
        .fetch_one(&app.pg)
        .await?;
    let token = digest(Uuid::new_v4().as_bytes());
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    let expiry = sqlx::query_scalar("INSERT INTO tokens VALUES($1,$2,'consumer',clock_timestamp()+interval '3 seconds',false) RETURNING expires")
        .bind(digest(token.as_bytes())).bind(customer).fetch_one(&app.pg).await?;
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE outbox IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let a = app.clone();
    let request = tokio::spawn(async move {
        crate::api::cancel(axum::extract::State(a), headers, axum::extract::Path(job))
            .await
            .map(|_| axum::http::StatusCode::OK)
            .unwrap_or_else(|error| axum::response::IntoResponse::into_response(error).status())
    });
    wait_for_lock(app, blocker).await?;
    wait_past(&mut gate, expiry).await?;
    gate.commit().await?;
    assert_eq!(request.await?, axum::http::StatusCode::FORBIDDEN);
    assert!(
        !sqlx::query_scalar::<_, bool>("SELECT cancelled FROM jobs WHERE id=$1")
            .bind(job)
            .fetch_one(&app.pg)
            .await?
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tasks WHERE job=$1 AND state='queued'")
            .bind(job)
            .fetch_one(&app.pg)
            .await?,
        2
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM outbox WHERE entity=$1 AND kind='job.cancel_requested'"
        )
        .bind(job)
        .fetch_one(&app.pg)
        .await?,
        0
    );
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn provider_enrollment_recovers_only_the_original_live_identity() -> Result<()> {
    use axum::{Json, extract::State, http::StatusCode, response::IntoResponse};

    let (primary, schema, mut app, _) = test_database().await?;
    let temp = tempfile::tempdir()?;
    app.dir = temp.path().join("pki");
    crate::pki::init(&app.dir, "localhost")?;
    let owner = Uuid::new_v4();
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'enrollment-retry')")
        .bind(owner)
        .execute(&app.pg)
        .await?;
    let token = digest(Uuid::new_v4().as_bytes());
    let token_hash = digest(token.as_bytes());
    sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,'enroll',clock_timestamp()+interval '5 minutes')")
        .bind(&token_hash)
        .bind(owner)
        .execute(&app.pg)
        .await?;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    let new_csr = || -> Result<String> {
        Ok(rcgen::CertificateParams::default()
            .serialize_request(&rcgen::KeyPair::generate()?)?
            .pem()?)
    };
    let csr = new_csr()?;
    let enroll = |csr: String| async {
        crate::api::enroll(
            State(app.clone()),
            headers.clone(),
            Json(Enroll {
                version: compute_protocol::PROTOCOL,
                csr,
            }),
        )
        .await
        .map(|Json(identity)| identity)
        .map_err(|error| error.into_response().status())
    };
    let (initial, retry) = tokio::join!(enroll(csr.clone()), enroll(csr.clone()));
    let initial = initial.expect("initial enrollment");
    let retry = retry.expect("retry of the same enrollment");
    assert_eq!(initial.node, retry.node);
    assert_eq!(initial.certificate, retry.certificate);
    assert_eq!(initial.dispatch_public, retry.dispatch_public);
    assert_eq!(enroll(new_csr()?).await.err(), Some(StatusCode::FORBIDDEN));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM nodes WHERE owner_id=$1")
            .bind(owner)
            .fetch_one(&app.pg)
            .await?,
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM outbox WHERE entity=$1 AND kind='node.enrolled'"
        )
        .bind(initial.node)
        .fetch_one(&app.pg)
        .await?,
        1
    );

    sqlx::query("UPDATE accounts SET disabled=true WHERE id=$1")
        .bind(owner)
        .execute(&app.pg)
        .await?;
    assert_eq!(enroll(csr.clone()).await.err(), Some(StatusCode::FORBIDDEN));
    sqlx::query("UPDATE accounts SET disabled=false WHERE id=$1")
        .bind(owner)
        .execute(&app.pg)
        .await?;

    let fingerprint: String = sqlx::query_scalar("SELECT fingerprint FROM nodes WHERE id=$1")
        .bind(initial.node)
        .fetch_one(&app.pg)
        .await?;
    sqlx::query("UPDATE nodes SET fingerprint=$1 WHERE id=$2")
        .bind(digest(b"replacement"))
        .bind(initial.node)
        .execute(&app.pg)
        .await?;
    assert_eq!(enroll(csr.clone()).await.err(), Some(StatusCode::FORBIDDEN));
    sqlx::query("UPDATE nodes SET fingerprint=$1,revoked=true WHERE id=$2")
        .bind(fingerprint)
        .bind(initial.node)
        .execute(&app.pg)
        .await?;
    assert_eq!(enroll(csr.clone()).await.err(), Some(StatusCode::FORBIDDEN));
    sqlx::query("UPDATE nodes SET revoked=false WHERE id=$1")
        .bind(initial.node)
        .execute(&app.pg)
        .await?;
    assert_eq!(
        enroll(csr.clone()).await.expect("live receipt").node,
        initial.node
    );

    sqlx::query("UPDATE tokens SET expires=clock_timestamp() WHERE digest=$1")
        .bind(token_hash)
        .execute(&app.pg)
        .await?;
    assert_eq!(enroll(csr).await.err(), Some(StatusCode::FORBIDDEN));
    check_enrollment_expiry(&app, owner).await?;
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

async fn check_enrollment_expiry(app: &App, owner: Uuid) -> Result<()> {
    let token = digest(Uuid::new_v4().as_bytes());
    let token_hash = digest(token.as_bytes());
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse()?);
    let csr = rcgen::CertificateParams::default()
        .serialize_request(&rcgen::KeyPair::generate()?)?
        .pem()?;
    let expiry: UtcInstant = sqlx::query_scalar("INSERT INTO tokens VALUES($1,$2,'enroll',clock_timestamp()+interval '3 seconds',false) RETURNING expires")
        .bind(&token_hash).bind(owner).fetch_one(&app.pg).await?;
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE nodes IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM nodes")
        .fetch_one(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let enrolling = app.clone();
    let request = tokio::spawn(async move {
        crate::api::enroll(
            axum::extract::State(enrolling),
            headers,
            axum::Json(Enroll {
                version: compute_protocol::PROTOCOL,
                csr,
            }),
        )
        .await
        .map(|_| axum::http::StatusCode::OK)
        .unwrap_or_else(|error| axum::response::IntoResponse::into_response(error).status())
    });
    wait_for_lock(app, blocker).await?;
    wait_past(&mut gate, expiry).await?;
    gate.commit().await?;
    assert_eq!(request.await?, axum::http::StatusCode::FORBIDDEN);
    assert_eq!(
        before,
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM nodes")
            .fetch_one(&app.pg)
            .await?
    );
    assert!(
        !sqlx::query_scalar::<_, bool>("SELECT consumed FROM tokens WHERE digest=$1")
            .bind(token_hash)
            .fetch_one(&app.pg)
            .await?
    );
    Ok(())
}

async fn wait_past(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    expiry: UtcInstant,
) -> Result<()> {
    sqlx::query("SELECT pg_sleep(GREATEST(0,EXTRACT(EPOCH FROM ($1::timestamptz-clock_timestamp())))::double precision+0.02)")
        .bind(expiry).execute(&mut **tx).await?;
    Ok(())
}

// Serve one accepted TCP socket only. A successful warm request establishes mTLS,
// then the next request on that same connection waits in PostgreSQL past notAfter.
async fn check_connected_certificate_expiry(app: &App, provider: Uuid) -> Result<()> {
    use rcgen::{CertificateParams, ExtendedKeyUsagePurpose, KeyPair};
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir()?;
    let pki = dir.path().join("identity");
    crate::pki::init(&pki, "127.0.0.1")?;
    let mut enrollment = app.clone();
    enrollment.dir = pki.clone();
    check_enrollment_expiry(&enrollment, provider).await?;
    let ca_pem = std::fs::read(pki.join("ca.pem"))?;
    let ca_key = KeyPair::from_pem(&std::fs::read_to_string(pki.join("ca.key"))?)?;
    let ca =
        CertificateParams::from_ca_cert_pem(std::str::from_utf8(&ca_pem)?)?.self_signed(&ca_key)?;
    let mut cert = CertificateParams::default();
    cert.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    cert.not_after = time::OffsetDateTime::now_utc() + time::Duration::seconds(6);
    let expiry = UtcInstant::from_timestamp(cert.not_after.unix_timestamp(), 0).unwrap();
    let key = KeyPair::generate()?;
    let leaf = cert.signed_by(&key, &ca, &ca_key)?;
    let node = Uuid::new_v4();
    sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint) VALUES($1,$2,$3)")
        .bind(node)
        .bind(provider)
        .bind(digest(leaf.der()))
        .execute(&app.pg)
        .await?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .http1_only()
        .timeout(std::time::Duration::from_secs(12))
        .add_root_certificate(reqwest::Certificate::from_pem(&ca_pem)?)
        .identity(reqwest::Identity::from_pem(
            format!("{}{}", leaf.pem(), key.serialize_pem()).as_bytes(),
        )?)
        .build()?;
    let router = crate::api::routes(app.clone());
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(crate::pki::tls(&pki)?));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("https://{}", listener.local_addr()?);
    let serving = tokio::spawn(crate::transport::serve(listener, tls, router));
    let warm = client.get(format!("{base}/v1/node/leases")).send().await?;
    assert_eq!(warm.status(), reqwest::StatusCode::OK);
    assert_eq!(warm.json::<serde_json::Value>().await?, json!([]));
    let mut gate = app.pg.begin().await?;
    sqlx::query("SELECT id FROM nodes WHERE id=$1 FOR UPDATE")
        .bind(node)
        .fetch_one(&mut *gate)
        .await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let request = tokio::spawn(async move {
        client
            .post(format!("{base}/v1/node/peer"))
            .json(&json!({"id":"ab".repeat(32),"direct":[]}))
            .send()
            .await
    });
    wait_for_lock(app, blocker).await?;
    wait_past(&mut gate, expiry).await?;
    gate.commit().await?;
    let response = request.await??;
    assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
    let body: serde_json::Value = response.json().await?;
    assert_eq!(body["error"], "node credential unavailable");
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT last_seen IS NULL AND peer IS NULL FROM nodes WHERE id=$1"
        )
        .bind(node)
        .fetch_one(&app.pg)
        .await?
    );
    serving.abort();
    assert!(serving.await.unwrap_err().is_cancelled());
    Ok(())
}

async fn check_ticket_withdrawal_order(app: &App, m: &Manifest, customer: Uuid) -> Result<()> {
    use axum::{
        Extension,
        extract::{Path, State},
    };
    let mut gate = app.pg.begin().await?;
    sqlx::query("LOCK TABLE transfer_grants IN SHARE MODE")
        .execute(&mut *gate)
        .await?;
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let fingerprint = sqlx::query_scalar("SELECT fingerprint FROM nodes WHERE id=$1")
        .bind(m.node)
        .fetch_one(&app.pg)
        .await?;
    let issuing = app.clone();
    let attempt = m.attempt;
    let request = tokio::spawn(async move {
        crate::peers::input(
            State(issuing),
            Extension(crate::api::Peer::fixture(fingerprint)),
            Path(attempt),
        )
        .await
        .map(|ticket| ticket.0)
        .map_err(|_| anyhow::anyhow!("input ticket rejected"))
    });
    wait_for_lock(app, blocker).await?;
    let mut revoke = app.pg.begin().await?;
    sqlx::query("SET LOCAL lock_timeout='150ms'")
        .execute(&mut *revoke)
        .await?;
    let blocked = sqlx::query("DELETE FROM pool_members WHERE account=$1 AND pool='private'")
        .bind(customer)
        .execute(&mut *revoke)
        .await
        .unwrap_err();
    assert_eq!(
        blocked.as_database_error().unwrap().code().as_deref(),
        Some("55P03")
    );
    revoke.rollback().await?;
    gate.commit().await?;
    let ticket = request.await??;
    let permit: compute_protocol::peer::Permit =
        verify(&app.signer.verifying_key(), "peer-read", &ticket.permit)?;
    assert!(permit.expires <= m.launch_by);
    Ok(())
}

async fn check_rotation_recovery(app: &App, node: Uuid) -> Result<()> {
    use axum::{Extension, Json, extract::State};
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let temp = tempfile::tempdir()?;
    let mut a = app.clone();
    a.dir = temp.path().join("pki");
    crate::pki::init(&a.dir, "localhost")?;
    let csr = || -> Result<String> {
        Ok(rcgen::CertificateParams::default()
            .serialize_request(&rcgen::KeyPair::generate()?)?
            .pem()?)
    };
    let pending = csr()?;
    let rotate = |csr| {
        crate::api::rotate(
            State(a.clone()),
            Extension(crate::api::Peer::fixture(node.to_string())),
            Json(Enroll {
                csr,
                version: compute_protocol::PROTOCOL,
            }),
        )
    };
    // Queue both rotations behind a real row lock before allowing either to run.
    let mut gate = app.pg.begin().await?;
    sqlx::query("SELECT id FROM nodes WHERE id=$1 FOR UPDATE")
        .bind(node)
        .fetch_one(&mut *gate)
        .await?;
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *gate)
        .await?;
    let first = tokio::spawn(rotate(pending.clone()));
    let second = tokio::spawn(rotate(pending));
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let both_waiting: bool = sqlx::query_scalar(
                "WITH RECURSIVE waiters(pid) AS (
                   SELECT $1::int
                   UNION
                   SELECT a.pid FROM pg_stat_activity a JOIN waiters w
                   ON w.pid=ANY(pg_blocking_pids(a.pid)) WHERE a.datname=current_database()
                 ) SELECT count(*)=3 FROM waiters",
            )
            .bind(blocker)
            .fetch_one(&app.pg)
            .await?;
            if both_waiting {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .context("both rotation requests must wait for the node lock")??;
    gate.commit().await?;
    let one = first
        .await?
        .map_err(|_| anyhow::anyhow!("initial rotation failed"))?
        .0;
    let two = second
        .await?
        .map_err(|_| anyhow::anyhow!("rotation retry failed"))?
        .0;
    assert_eq!(one.certificate, two.certificate);
    assert_eq!(one.node, two.node);
    assert!(rotate(csr()?).await.is_err());
    let rotations: i64 =
        sqlx::query_scalar("SELECT count(*) FROM outbox WHERE kind='node.rotated' AND entity=$1")
            .bind(node)
            .fetch_one(&app.pg)
            .await?;
    assert_eq!(rotations, 1);
    let leaf = CertificateDer::from_pem_slice(one.certificate.as_bytes())?;
    for peer in [
        crate::api::Peer::fixture(node.to_string()),
        crate::api::Peer::from_tls(Some(leaf.as_ref()))?,
    ] {
        let access = crate::api::node(app, peer)
            .await
            .map_err(|_| anyhow::anyhow!("rotation interrupted node authentication"))?;
        assert_eq!(access.id, node);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn uncollected_results_finish_once_and_release_unsettled_funds() -> Result<()> {
    let (primary, schema, app, _) = test_database().await?;
    let customer = Uuid::new_v4();
    let provider = Uuid::new_v4();
    let node = Uuid::new_v4();
    let occurrence = Uuid::new_v4();
    let job = Uuid::new_v4();
    let task = Uuid::new_v4();
    let attempt = Uuid::new_v4();
    let sha = digest(b"retained encrypted output identity");
    // All interpolated values are generated UUIDs or an internally computed hex digest.
    let fixture = format!(
        "INSERT INTO accounts(id,name) VALUES ('{customer}','pickup-customer'),('{provider}','pickup-provider');
        INSERT INTO nodes(id,owner_id,fingerprint,last_seen)
            VALUES ('{node}','{provider}','pickup-provider',statement_timestamp()-interval '25 hours');
         INSERT INTO occurrences(id,scheduled_for,revision,status) VALUES ('{occurrence}',statement_timestamp(),1,'eligible');
         INSERT INTO jobs(id,tenant,occurrence,definition,deadline) VALUES ('{job}','{customer}','{occurrence}','{{}}',statement_timestamp());
         INSERT INTO tasks(id,job,shard,state,fence,output_sha) VALUES ('{task}','{job}',0,'awaiting_delivery',1,'{sha}');
         INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,receipt,result_until,result_available_at)
          VALUES ('{attempt}','{node}','{task}',1,'{{}}','awaiting_delivery',statement_timestamp(),statement_timestamp(),
           jsonb_build_object('output_sha256','{sha}'),statement_timestamp()-interval '1 hour',statement_timestamp()-interval '25 hours');
         INSERT INTO wallets(account,asset,balance,held) VALUES ('{customer}','contribution',100,50);
         INSERT INTO holds(attempt,job,consumer,provider,asset,maximum) VALUES ('{attempt}','{job}','{customer}','{provider}','contribution',50);"
    );
    sqlx::raw_sql(&fixture).execute(&app.pg).await?;
    let resources = Resources {
        cpu_millis: 1000,
        ram_mib: 256,
        scratch_mib: 8,
        gpus: 0,
    };
    let closed_at = UtcInstant::now() - Duration::hours(25);
    let manifest = Manifest {
        credit_share: None,
        protocol: compute_protocol::PROTOCOL,
        node,
        tenant: customer,
        job,
        occurrence,
        task,
        attempt,
        fence: 1,
        template: Template {
            kind: Kind::LineStats,
            version: 1,
            image: format!("pool/stats@sha256:{sha}"),
            publisher: "qualify".into(),
            sbom_sha256: sha.clone(),
            provenance_sha256: sha.clone(),
            license: "Apache-2.0".into(),
            max: resources.clone(),
            timeout_s: 120,
            output_bytes: 1024,
        },
        shard: Shard {
            input_sha256: sha.clone(),
            parameters: Parameters::LineStats {},
        },
        pool: "private".into(),
        isolation: "runsc-cpu-v1".into(),
        resources,
        gpu_vram_mib: None,
        gpu_uuids: Vec::new(),
        quote: Quote {
            hardware_class: None,
            gpu_board: None,
            gpu_overflow: None,
            asset: "contribution".into(),
            meter: "cpu-v1".into(),
            cpu_rate: 1,
            gpu_rate: 0,
            budget: 50,
        },
        max_output_bytes: 1024,
        output: format!("{attempt}/result"),
        timeout_s: 120,
        recovery_s: 120,
        result_recipient: "age137accmw8f6r4u2zll68n83g94gvs9zq577dpfd4shh976n0r43usyufz29".into(),
        issued: closed_at - Duration::minutes(2),
        launch_by: closed_at - Duration::minutes(1),
        expires: closed_at,
    };
    let receipt = Finish {
        gpu: None,
        attempt,
        fence: 1,
        cpu_us: 2_000_000,
        boot_id: Uuid::new_v4(),
        cgroup: workload_name(node, attempt),
        output_sha256: sha.clone(),
        output_bytes: 48,
    };
    let supervisor = generate_signing_key()?;
    let manifest_sha256 = digest(&serde_jcs::to_vec(&manifest)?);
    let proof = |finish| {
        sign(
            &supervisor,
            "supervisor-execution-v1",
            &ExecutionRecord {
                manifest_sha256: manifest_sha256.clone(),
                finish,
            },
        )
    };
    sqlx::query("UPDATE nodes SET execution_key=$2 WHERE id=$1")
        .bind(node)
        .bind(hex::encode(supervisor.verifying_key().to_bytes()))
        .execute(&app.pg)
        .await?;
    sqlx::query("UPDATE attempts SET manifest=$2,receipt=$3,execution_proof=$4 WHERE id=$1")
        .bind(attempt)
        .bind(serde_json::to_value(&manifest)?)
        .bind(serde_json::to_value(&receipt)?)
        .bind(serde_json::to_value(proof(receipt.clone())?)?)
        .execute(&app.pg)
        .await?;
    tokio::try_join!(db::tick(&app), db::tick(&app))?;
    let finish = |proof| {
        crate::api::finish(
            axum::extract::State(app.clone()),
            axum::extract::Extension(crate::api::Peer::fixture("pickup-provider".into())),
            axum::http::HeaderMap::new(),
            axum::Json(proof),
        )
    };
    let (first, duplicate) = tokio::join!(
        finish(proof(receipt.clone())?),
        finish(proof(receipt.clone())?)
    );
    for replay in [first, duplicate] {
        assert_eq!(
            replay
                .map_err(|_| anyhow::anyhow!("closed delivery replay rejected"))?
                .0,
            json!({"available":false,"accepted":false})
        );
    }
    let changed = Finish {
        output_sha256: digest(b"different encrypted result"),
        ..receipt
    };
    assert!(finish(proof(changed)?).await.is_err());
    let result: (String, String, String, i64, i64, i64, Option<Uuid>, String) = sqlx::query_as(
        "SELECT a.state,t.state,h.state,h.charged,w.held,w.balance,t.accepted,t.output_sha
         FROM attempts a JOIN tasks t ON t.id=a.task JOIN holds h ON h.attempt=a.id
         JOIN wallets w ON w.account=h.consumer AND w.asset=h.asset WHERE a.id=$1",
    )
    .bind(attempt)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(
        result,
        (
            "completed_uncollected".into(),
            "completed_uncollected".into(),
            "released".into(),
            0,
            0,
            100,
            None,
            sha
        )
    );
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE kind='result.pickup_expired' AND entity=$1",
    )
    .bind(attempt)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(events, 1);
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn provider_credential_routes_bound_fixed_and_streaming_bodies() -> Result<()> {
    use axum::http::StatusCode;

    let (primary, schema, mut app, _) = test_database().await?;
    let dir = tempfile::tempdir()?;
    app.dir = dir.path().join("identity");
    crate::pki::init(&app.dir, "127.0.0.1")?;
    let ca = std::fs::read(app.dir.join("ca.pem"))?;
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(crate::pki::tls(&app.dir)?));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("https://{}", listener.local_addr()?);
    let serving = tokio::spawn(crate::transport::serve(
        listener,
        tls,
        crate::api::routes(app.clone()),
    ));
    let client = reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .http1_only()
        .timeout(std::time::Duration::from_secs(5))
        .add_root_certificate(reqwest::Certificate::from_pem(&ca)?)
        .build()?;
    let csr = rcgen::CertificateParams::default()
        .serialize_request(&rcgen::KeyPair::generate()?)?
        .pem()?;
    let request = Enroll {
        csr,
        version: compute_protocol::PROTOCOL,
    };
    let encoded = serde_json::to_vec(&request)?;
    let mut at_limit = encoded;
    at_limit.resize(64 * 1024, b' ');
    let mut above_limit = at_limit.clone();
    above_limit.push(b' ');

    for path in ["/v1/enroll", "/v1/node/rotate"] {
        let url = format!("{base}{path}");
        let send = |body: reqwest::Body| {
            client
                .post(&url)
                .header("content-type", "application/json")
                .body(body)
                .send()
        };
        assert_eq!(
            send(at_limit.clone().into()).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            send(above_limit.clone().into()).await?.status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        let chunks = above_limit
            .chunks(16 * 1024)
            .map(|part| Ok::<_, std::io::Error>(bytes::Bytes::copy_from_slice(part)))
            .collect::<Vec<_>>();
        let stream = reqwest::Body::wrap_stream(futures_util::stream::iter(chunks));
        assert_eq!(send(stream).await?.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    serving.abort();
    assert!(serving.await.unwrap_err().is_cancelled());
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn retired_certificate_cleanup_preserves_rotation_recovery() -> Result<()> {
    use axum::{Extension, Json, extract::State};

    let (primary, schema, mut app, _) = test_database().await?;
    let owner = Uuid::new_v4();
    let node = Uuid::new_v4();
    let previous = node.to_string();
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'certificate-cleanup')")
        .bind(owner)
        .execute(&app.pg)
        .await?;
    sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint) VALUES($1,$2,$3)")
        .bind(node)
        .bind(owner)
        .bind(&previous)
        .execute(&app.pg)
        .await?;

    let temp = tempfile::tempdir()?;
    app.dir = temp.path().join("pki");
    crate::pki::init(&app.dir, "localhost")?;
    let csr = rcgen::CertificateParams::default()
        .serialize_request(&rcgen::KeyPair::generate()?)?
        .pem()?;
    let rotate = || {
        crate::api::rotate(
            State(app.clone()),
            Extension(crate::api::Peer::fixture(previous.clone())),
            Json(Enroll {
                csr: csr.clone(),
                version: compute_protocol::PROTOCOL,
            }),
        )
    };
    let issued = rotate().await.ok().context("initial rotation failed")?.0;
    sqlx::query(
        "UPDATE node_previous_certs SET expires=statement_timestamp()-interval '2 hours'
         WHERE fingerprint=$1",
    )
    .bind(&previous)
    .execute(&app.pg)
    .await?;
    sqlx::query(
        "INSERT INTO node_previous_certs(fingerprint,node,expires)
         SELECT 'expired-'||i,$1,statement_timestamp()-interval '1 hour' FROM generate_series(1,300) i
         UNION ALL SELECT 'locked',$1,statement_timestamp()-interval '3 hours'
         UNION ALL SELECT 'active',$1,statement_timestamp()+interval '1 hour'",
    )
    .bind(node)
    .execute(&app.pg)
    .await?;

    let mut gate = app.pg.begin().await?;
    sqlx::query(
        "SELECT fingerprint FROM node_previous_certs WHERE fingerprint='locked' FOR UPDATE",
    )
    .fetch_one(&mut *gate)
    .await?;
    let affected = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        db::prune_expired_node_certificates(&app.pg),
    )
    .await??;
    assert_eq!(affected, 256);
    let locked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM node_previous_certs WHERE fingerprint='locked')",
    )
    .fetch_one(&app.pg)
    .await?;
    assert!(locked);
    gate.commit().await?;
    assert_eq!(db::prune_expired_node_certificates(&app.pg).await?, 46);
    assert_eq!(db::prune_expired_node_certificates(&app.pg).await?, 0);

    let remaining: Vec<String> = sqlx::query_scalar("SELECT fingerprint FROM node_previous_certs")
        .fetch_all(&app.pg)
        .await?;
    assert_eq!(remaining, ["active"]);
    assert!(
        crate::api::node(&app, crate::api::Peer::fixture(previous.clone()))
            .await
            .is_err()
    );
    let active = crate::api::node(&app, crate::api::Peer::fixture("active".into()))
        .await
        .ok()
        .context("valid grace credential was rejected")?;
    assert_eq!(active.id, node);
    let repeated = rotate().await.ok().context("rotation recovery failed")?.0;
    assert_eq!(issued.certificate, repeated.certificate);
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM outbox WHERE kind='node.rotated' AND entity=$1")
            .bind(node)
            .fetch_one(&app.pg)
            .await?;
    assert_eq!(events, 1);
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

struct UnavailablePayments;
#[async_trait::async_trait]
impl crate::payments::PaymentProvider for UnavailablePayments {
    async fn checkout(&self, _: Uuid, _: i64) -> Result<serde_json::Value> {
        anyhow::bail!("test provider offline")
    }
    async fn checkout_status(&self, _: &str) -> Result<serde_json::Value> {
        anyhow::bail!("test provider offline")
    }
    async fn connect_account(&self, _: Uuid) -> Result<serde_json::Value> {
        anyhow::bail!("test provider offline")
    }
    async fn onboarding_link(&self, _: &str) -> Result<serde_json::Value> {
        anyhow::bail!("test provider offline")
    }
    async fn account_status(&self, _: &str) -> Result<serde_json::Value> {
        anyhow::bail!("test provider offline")
    }
    async fn operation_status(&self, _: &str, _: &str) -> Result<serde_json::Value> {
        anyhow::bail!("test provider offline")
    }
    async fn refund(&self, _: Uuid, _: &str, _: i64) -> Result<serde_json::Value> {
        anyhow::bail!("test provider offline")
    }
    async fn transfer(&self, _: Uuid, _: &str, _: i64) -> Result<serde_json::Value> {
        anyhow::bail!("test provider offline")
    }
    fn verify_webhook(&self, _: &str, _: &[u8]) -> Result<()> {
        anyhow::bail!("test provider offline")
    }
}
async fn check_payment_retry_fairness(app: &App, customer: Uuid) -> Result<()> {
    let mut a = app.clone();
    a.payment = Some(Arc::new(UnavailablePayments));
    sqlx::query("INSERT INTO payment_events(id,kind,object_id,digest,next_check) VALUES('evt_1','checkout.session.completed','cs_offline','d',now()-interval '2 seconds'),('evt_2','unrelated.event','test','d',now()-interval '1 second')").execute(&a.pg).await?;
    assert!(crate::payments::reconcile(&a).await.is_err());
    crate::payments::reconcile(&a).await?;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT state FROM payment_events WHERE id='evt_2'")
            .fetch_one(&a.pg)
            .await?,
        "observed"
    );
    let order = Uuid::new_v4();
    sqlx::query("INSERT INTO purchases(id,customer,cents,state,payment_intent) VALUES($1,$2,200,'credited','pi_test')")
        .bind(order).bind(customer).execute(&a.pg).await?;
    let ids = [Uuid::new_v4(), Uuid::new_v4()];
    for (i, id) in ids.iter().enumerate() {
        sqlx::query("INSERT INTO payment_operations(id,kind,account,cents,related_id,next_check,order_id) VALUES($1,'refund',$2,100,'pi_test',now()+make_interval(secs=>$3),$4)").bind(id).bind(customer).bind(-2.0+i as f64).bind(order).execute(&a.pg).await?;
    }
    assert!(crate::payment_operations::reconcile(&a).await.is_err());
    assert!(crate::payment_operations::reconcile(&a).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM payment_operations WHERE tries=1 AND next_check>now()"
        )
        .fetch_one(&a.pg)
        .await?,
        2
    );
    Ok(())
}

pub(crate) async fn wait_for_lock(app: &App, blocker: i32) -> Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM pg_stat_activity WHERE datname=current_database() AND $1=ANY(pg_blocking_pids(pid)))")
                .bind(blocker).fetch_one(&app.pg).await?;
            if waiting { return Ok::<_,sqlx::Error>(()); }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await??;
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn registration_awards_only_once_across_real_approved_polls() -> Result<()> {
    run_exchange(Scenario::Registration).await
}

async fn check_registration(
    app: &App,
    owner: Uuid,
    customer: Uuid,
    nodes: [Uuid; 2],
    keys: &std::collections::HashMap<Uuid, ed25519_dalek::SigningKey>,
    poll: impl Fn() -> Poll,
) -> Result<()> {
    use axum::{Extension, Json, extract::State};
    use compute_protocol::capacity::{PURPOSE, Report};
    let mut enabled = app.clone();
    enabled.contribution_credits = true;
    enabled.exchange_fixture = false;
    let peer = |node: Uuid| crate::api::Peer::fixture(node.to_string());
    let count = || {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM registration_credits WHERE account=$1")
            .bind(owner)
            .fetch_one(&app.pg)
    };
    let [a, b] = nodes;
    let access = crate::api::node(app, peer(a)).await.unwrap();
    let other = crate::api::node(app, peer(b)).await.unwrap();
    db::claim(&enabled, &access, poll(), None).await?;
    assert_eq!(count().await?, 0, "unapproved capacity");
    for node in nodes {
        let authenticated = || Extension(peer(node));
        let Json(challenge) =
            crate::provider_capacity::challenge(State(enabled.clone()), authenticated())
                .await
                .unwrap();
        let report = Report {
            node,
            nonce: challenge.nonce,
            boot: Uuid::new_v4(),
            arch: poll().capacity.arch,
            host_fingerprint: digest(node.as_bytes()),
            offered: poll().capacity.limits,
            detected: poll().capacity.limits,
            selected_gpus: vec![],
            detected_gpus: vec![],
        };
        let proof = sign(&keys[&node], PURPOSE, &report)?;
        let _ =
            crate::provider_capacity::submit(State(enabled.clone()), authenticated(), Json(proof))
                .await
                .unwrap();
        let mut tx = app.pg.begin().await?;
        crate::provider_capacity::approve(&mut tx, node, report.nonce, customer)
            .await
            .unwrap();
        tx.commit().await?;
    }
    let mut closed = poll();
    closed.policy.windows.clear();
    assert!(db::claim(&enabled, &access, closed, None).await?.is_none());
    let withdrawn: bool = sqlx::query_scalar(
        "SELECT cardinality(offer_accounts)=0 AND cardinality(offer_pools)=0
            AND cardinality(offer_assets)=0 AND reported_policy->'windows'='[]'::jsonb
            AND inventory IS NOT NULL AND capacity_reported_at IS NOT NULL
         FROM nodes WHERE id=$1",
    )
    .bind(a)
    .fetch_one(&app.pg)
    .await?;
    assert!(
        withdrawn,
        "closed hours retain health but withdraw shared capacity"
    );
    let untouched: bool = sqlx::query_scalar(
        "SELECT last_considered IS NULL FROM jobs WHERE tenant=$1 AND NOT cancelled",
    )
    .bind(customer)
    .fetch_one(&app.pg)
    .await?;
    assert!(untouched, "closed hours must not rotate the work queue");
    assert_eq!(count().await?, 0, "outside sharing hours");
    sqlx::query("UPDATE jobs SET cancelled=true WHERE tenant=$1")
        .bind(customer)
        .execute(&app.pg)
        .await?;
    db::claim(app, &access, poll(), None).await?;
    assert_eq!(count().await?, 0, "owner-only pool");
    for meter in [PaidCpuMeter::PerAttempt, PaidCpuMeter::Accumulated] {
        let mut legacy = poll();
        legacy.policy.paid_cpu_meter = meter;
        db::claim(&enabled, &access, legacy, None).await?;
        let advertised: bool =
            sqlx::query_scalar("SELECT 'contribution'=ANY(offer_assets) FROM nodes WHERE id=$1")
                .bind(a)
                .fetch_one(&app.pg)
                .await?;
        assert!(
            !advertised,
            "legacy CPU meter cannot advertise a credit offer"
        );
        assert_eq!(count().await?, 0, "legacy CPU meter cannot earn the award");
    }
    let mut paused = poll();
    paused.policy.paused = true;
    db::claim(&enabled, &access, paused, Some(AdmissionBlock::LocalPause)).await?;
    let mut personal = poll();
    personal.policy.organizations = BTreeSet::from([owner]);
    db::claim(&enabled, &access, personal, None).await?;
    let mut unrelated = poll();
    unrelated.policy.pools = BTreeSet::from(["different".into()]);
    db::claim(&enabled, &access, unrelated, None).await?;
    let mut impossible = poll();
    impossible.policy.min_cpu_rate = Quote::MAX_RATE + 1;
    db::claim(&enabled, &access, impossible, None).await?;
    let mut excluded = poll();
    excluded.policy.asset_rate_floors = Some(AssetRateFloors {
        contribution: None,
        purchased_usd: None,
    });
    db::claim(&enabled, &access, excluded, None).await?;
    let mut unknown = poll();
    unknown.policy.images.clear();
    db::claim(&enabled, &access, unknown, None).await?;
    assert_eq!(count().await?, 0, "offer not usable by other members");

    // Migration 67 must also fence an old operator binary.
    let mut manual = app.pg.begin().await?;
    assert!(
        billing::transfer(
            &mut manual,
            &format!("private-grant/{}", Uuid::new_v4()),
            "contribution",
            billing::ISSUER,
            owner,
            10_000_000
        )
        .await
        .is_err()
    );
    manual.rollback().await?;
    let mut attempt = app.pg.begin().await?;
    assert!(crate::registration::award(&mut attempt, &enabled, a, &poll()).await?);
    attempt.rollback().await?;
    assert_eq!(count().await?, 0, "rollback restores eligibility");

    tokio::try_join!(
        db::claim(&enabled, &access, poll(), None),
        db::claim(&enabled, &other, poll(), None)
    )?;
    db::claim(&enabled, &access, poll(), None).await?;
    assert_eq!(count().await?, 1);
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT 'contribution'=ANY(offer_assets) FROM nodes WHERE id=$1"
        )
        .bind(a)
        .fetch_one(&app.pg)
        .await?
    );
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE entity=$1 AND kind='credits.registration_awarded'",
    )
    .bind(owner)
    .fetch_one(&app.pg)
    .await?;
    assert_eq!(events, 1);
    let mut connection = app.pg.acquire().await?;
    let wallets = crate::api::account_balances(&mut connection, owner, None).await?;
    let credits = wallets
        .iter()
        .find(|w| w["asset"] == "contribution")
        .unwrap();
    assert_eq!(credits["available_base_units"], "10000000");
    assert_eq!(
        credits["credit_activity"],
        json!({
            "registration_bonus_base_units":"10000000","granted_base_units":"10000000",
            "earned_base_units":"0","spent_base_units":"0"
        })
    );
    // A new account and node cannot claim again with the original host.
    let mut duplicate = app.pg.begin().await?;
    let second = Uuid::new_v4();
    let node = Uuid::new_v4();
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$1::uuid::text)")
        .bind(second)
        .execute(&mut *duplicate)
        .await?;
    sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint) VALUES($1,$2,$1::uuid::text)")
        .bind(node)
        .bind(second)
        .execute(&mut *duplicate)
        .await?;
    let repeated = sqlx::query(
        "INSERT INTO registration_credits(account,node,host_fingerprint,report_id,approved_by)
         SELECT $1,$2,host_fingerprint,report_id,approved_by FROM registration_credits
         WHERE account=$3 ON CONFLICT DO NOTHING",
    )
    .bind(second)
    .bind(node)
    .bind(owner)
    .execute(&mut *duplicate)
    .await?;
    assert_eq!(repeated.rows_affected(), 0);
    duplicate.rollback().await?;
    assert!(billing::reconcile_credits(&app.pg).await?.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn due_schedule_burst_skips_locks_and_isolates_bad_definitions() -> Result<()> {
    run_exchange(Scenario::ScheduleBurst).await
}

async fn check_burst(app: &App, owner: Uuid, mut def: JobDef) -> Result<()> {
    use crate::scheduler::Sweep;
    def.max_start_delay_s = 600;
    let now: UtcInstant = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&app.pg)
        .await?;
    let ids: Vec<_> = (0..102).map(|_| Uuid::new_v4()).collect();
    sqlx::query(
        "INSERT INTO schedules(id,tenant,definition,timing,next_at,options)
         SELECT id,$1,$2,$3,$4,$5 FROM unnest($6::uuid[]) AS id",
    )
    .bind(owner)
    .bind(serde_json::to_value(def)?)
    .bind(json!({"kind":"once","at":now}))
    .bind(now)
    .bind(json!({}))
    .bind(&ids)
    .execute(&app.pg)
    .await?;
    sqlx::query("UPDATE schedules SET timing='{}',next_at=next_at-interval '1 second' WHERE id=$1")
        .bind(ids[0])
        .execute(&app.pg)
        .await?;
    let mut locked = app.pg.begin().await?;
    sqlx::query("SELECT id FROM schedules WHERE id=$1 FOR UPDATE")
        .bind(ids[1])
        .execute(&mut *locked)
        .await?;
    let start = std::time::Instant::now();
    let worker = || async {
        let mut sweep = Sweep::default();
        let mut total = 0;
        for _ in 0..6 {
            let batch = sweep.page(app).await?;
            assert!(batch.processed <= crate::scheduler::PAGE);
            total += batch.processed - batch.failures;
        }
        Ok::<_, anyhow::Error>(total)
    };
    let (left, right) = tokio::try_join!(worker(), worker())?;
    eprintln!(
        "100 schedules, two coordinators, {:?} including failed retries",
        start.elapsed()
    );
    assert_eq!(left + right, 100);
    let count = || {
        sqlx::query_as::<_,(i64,i64)>("SELECT count(*),count(DISTINCT schedule_id) FROM occurrences WHERE schedule_id IS NOT NULL").fetch_one(&app.pg)
    };
    assert_eq!(count().await?, (100, 100));
    locked.commit().await?;
    sqlx::query("UPDATE schedules SET timing=$1 WHERE id=$2")
        .bind(json!({"kind":"once","at":now}))
        .bind(ids[0])
        .execute(&app.pg)
        .await?;
    db::tick(app).await?;
    assert_eq!(count().await?, (102, 102));
    Ok(())
}
