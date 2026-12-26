use crate::{
    App,
    api::{Peer, R, authenticated_node, ensure_api},
    billing, db, dispatch_profiles,
};
use anyhow::ensure;
use axum::{
    Extension, Json,
    extract::{Path, State},
};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{Envelope, verify, verifying},
    domain::{JobDef, Manifest},
    gpu_memory::{
        DEFERRED_PURPOSE, GpuMemoryFailure, MAX_ATTEMPTS, PROOF_PURPOSE, RetryClass, retry_class,
    },
};
use serde_json::{Value, json};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

async fn attempt_counts(
    tx: &mut Transaction<'_, Postgres>,
    task: Uuid,
) -> anyhow::Result<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT count(*) FILTER (WHERE e.attempt IS NULL), count(f.attempt)
         FROM attempts a LEFT JOIN gpu_memory_failures f ON f.attempt=a.id
         LEFT JOIN attempt_evidence e ON e.attempt=a.id AND e.kind='termination'
           AND e.evidence->>'purpose'=$2 WHERE a.task=$1",
    )
    .bind(task)
    .bind(DEFERRED_PURPOSE)
    .fetch_one(&mut **tx)
    .await?)
}

/// Derive memory classes from the same approved inventory used for dispatch.
/// Preserve poll order, including when only a subset of the cards is idle.
pub(crate) async fn approved_sizes(
    tx: &mut Transaction<'_, Postgres>,
    node: Uuid,
    ids: &[String],
) -> anyhow::Result<Vec<i32>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let cards: Vec<(String, i64)> = sqlx::query_as(
        "SELECT g.model,g.vram_bytes FROM unnest($2::text[]) WITH ORDINALITY u(uuid,pos)
         JOIN node_capacity_gpus g ON g.uuid=u.uuid AND g.node=$1 ORDER BY u.pos FOR SHARE OF g",
    )
    .bind(node)
    .bind(ids)
    .fetch_all(&mut **tx)
    .await?;
    ensure!(cards.len() == ids.len(), "GPU approval changed");
    cards
        .into_iter()
        .map(|(model, bytes)| {
            let (size, _) =
                compute_protocol::capacity::owner_gpu_spec(&model, u64::try_from(bytes)?)
                    .ok_or_else(|| anyhow::anyhow!("unknown owner GPU"))?;
            Ok(i32::try_from(size)?)
        })
        .collect()
}

/// Independently check the retry against the approved card before launch.
pub(crate) async fn check_retry_launch(
    tx: &mut Transaction<'_, Postgres>,
    m: &Manifest,
) -> anyhow::Result<()> {
    let row = sqlx::query(
        "SELECT t.gpu_retry,j.definition,f.gpu_uuid,f.vram_gib,a.manifest AS failed_manifest
         FROM tasks t JOIN jobs j ON j.id=t.job
         LEFT JOIN gpu_memory_failures f ON f.attempt=(t.gpu_retry->>'attempt')::uuid
         LEFT JOIN attempts a ON a.id=f.attempt WHERE t.id=$1",
    )
    .bind(m.task)
    .fetch_one(&mut **tx)
    .await?;
    let definition: JobDef = serde_json::from_value(row.get("definition"))?;
    let (attempts, _) = attempt_counts(tx, m.task).await?;
    ensure!(
        attempts <= i64::from(1 + definition.retries.min(2)),
        "GPU task attempt limit exceeded",
    );
    if let Some(retry) = row.get::<Option<Value>, _>("gpu_retry") {
        let class: RetryClass = serde_json::from_value(retry["class"].clone())?;
        let failed: Manifest = serde_json::from_value(row.get("failed_manifest"))?;
        if failed.quote.asset == "owner" && failed.quote.gpu_board.is_none() {
            let sizes = approved_sizes(tx, m.node, &m.gpu_uuids).await?;
            let prior = row.get::<i32, _>("vram_gib");
            ensure!(
                m.quote == definition.quote
                    && sizes.len() == 1
                    && m.gpu_uuids[0] != row.get::<String, _>("gpu_uuid")
                    && match class {
                        RetryClass::SameVram => sizes[0] == prior,
                        RetryClass::LargerVram => sizes[0] > prior,
                    },
                "owner GPU retry does not match required memory class"
            );
            return Ok(());
        }
        let offer = failed
            .quote
            .gpu_board
            .ok_or_else(|| anyhow::anyhow!("prior GPU board missing"))?;
        ensure!(
            class
                .quotes(&definition.quote, offer.board)
                .contains(&m.quote)
                && m.gpu_uuids.len() == 1
                && m.gpu_uuids[0] != row.get::<String, _>("gpu_uuid"),
            "GPU retry did not use an approved device and tariff",
        );
    }
    Ok(())
}

pub(crate) async fn report(
    State(app): State<App>,
    Extension(peer): Extension<Peer>,
    Path(attempt): Path<Uuid>,
    Json(proof): Json<Envelope>,
) -> R<Json<Value>> {
    let access = authenticated_node(&app.pg, peer, false).await?;
    let mut tx = app.pg.begin().await?;
    let accounts: Vec<bool> = sqlx::query_scalar(
        "SELECT u.disabled FROM accounts u JOIN (
           SELECT n.owner_id,j.tenant FROM attempts a JOIN nodes n ON n.id=a.node
           JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job
           WHERE a.id=$1 AND a.node=$2
         ) parties ON u.id IN (parties.owner_id,parties.tenant) ORDER BY u.id FOR SHARE OF u",
    )
    .bind(attempt)
    .bind(access.id)
    .fetch_all(&mut *tx)
    .await?;
    ensure_api(
        !accounts.is_empty() && accounts.iter().all(|disabled| !disabled),
        "GPU attempt unavailable",
    )?;
    let row = sqlx::query(
        "SELECT a.manifest,a.state,a.started_at,LEAST(a.expires,a.recover_until) AS live_until,
                n.execution_key,t.fence,t.accepted,t.state AS task_state,j.cancelled,j.definition
         FROM attempts a JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job
         JOIN nodes n ON n.id=a.node WHERE a.id=$1 AND a.node=$2 AND NOT n.revoked AND n.execution_key IS NOT NULL
         FOR UPDATE OF a,t,j FOR SHARE OF n",
    )
    .bind(attempt)
    .bind(access.id)
    .fetch_one(&mut *tx)
    .await?;
    let manifest: Manifest = serde_json::from_value(row.get("manifest"))?;
    ensure_api(
        manifest.attempt == attempt
            && manifest.node == access.id
            && manifest.resources.gpus == 1
            && dispatch_profiles::permits_manifest(&app, &manifest),
        "NVIDIA execution profile is not qualified",
    )?;
    let key = verifying(&row.get::<String, _>("execution_key"))?;
    let failure: GpuMemoryFailure = verify(&key, PROOF_PURPOSE, &proof)?;
    let evidence = serde_json::to_value(proof)?;
    let previous: Option<Value> =
        sqlx::query_scalar("SELECT proof FROM gpu_memory_failures WHERE attempt=$1")
            .bind(attempt)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(previous) = previous {
        ensure_api(previous == evidence, "conflicting GPU memory failure proof")?;
        access.commit(tx).await?;
        return Ok(Json(json!({"acknowledged":true})));
    }

    let now: UtcInstant = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut *tx)
        .await?;
    let started = row.get::<Option<UtcInstant>, _>("started_at");
    ensure_api(
        !row.get::<bool, _>("cancelled")
            && row.get::<String, _>("state") == "started"
            && row.get::<String, _>("task_state") == "leased"
            && row.get::<i64, _>("fence") == manifest.fence
            && row.get::<Option<Uuid>, _>("accepted").is_none()
            && now < row.get::<UtcInstant, _>("live_until")
            && started.is_some(),
        "GPU memory failure arrived outside an active dispatch",
    )?;
    let elapsed_us = started
        .and_then(|start| crate::api::elapsed_microseconds(now - start))
        .unwrap_or(-1);
    let charge = if manifest.quote.gpu_board.is_none() {
        let size = approved_sizes(&mut tx, manifest.node, &manifest.gpu_uuids).await?;
        ensure_api(size.len() == 1, "expected one approved GPU")?;
        failure.verify_owner_usage(&manifest, elapsed_us, size[0] as u32)?
    } else {
        failure.verify_usage(&manifest, elapsed_us)?
    };
    let definition: JobDef = serde_json::from_value(row.get("definition"))?;
    let outcome = persist_failure(
        &mut tx,
        &manifest,
        &definition,
        &failure,
        evidence,
        charge,
        now,
    )
    .await?;
    access.commit(tx).await?;
    crate::observability::attempt("attempt.gpu_memory_exhausted", &manifest, outcome);
    Ok(Json(json!({"acknowledged":true})))
}

// Only the authenticated report handler calls this in production, after fencing,
// verifying the supervisor's evidence, and checking the qualification gate.
async fn persist_failure(
    tx: &mut Transaction<'_, Postgres>,
    manifest: &Manifest,
    definition: &JobDef,
    failure: &GpuMemoryFailure,
    evidence: Value,
    charge: i64,
    now: UtcInstant,
) -> anyhow::Result<&'static str> {
    let attempt = manifest.attempt;
    let vram = match manifest.quote.gpu_board {
        Some(offer) => i32::try_from(offer.board.spec().vram_gib)?,
        None => {
            ensure!(
                charge == 0 && (manifest.quote.asset == "owner" || manifest.quote.is_gpu_result()),
                "unpriced GPU charge"
            );
            let sizes = approved_sizes(tx, manifest.node, &manifest.gpu_uuids).await?;
            ensure!(sizes.len() == 1, "approved GPU missing");
            sizes[0]
        }
    };
    sqlx::query(
        "INSERT INTO gpu_memory_failures
         (attempt,gpu_uuid,vram_gib,usable_vram_mib,cpu_us,gpu_coverage_us,gpu_active_pct_us,proof)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
    )
    .bind(attempt)
    .bind(&failure.gpu_uuid)
    .bind(vram)
    .bind(i32::try_from(failure.usable_vram_mib).map_err(anyhow::Error::from)?)
    .bind(failure.cpu_us)
    .bind(failure.gpu_coverage_us)
    .bind(failure.gpu_active_pct_us)
    .bind(evidence)
    .execute(&mut **tx)
    .await?;
    billing::settle_gpu_overflow(tx, manifest, charge).await?;
    sqlx::query("UPDATE attempts SET state='terminated' WHERE id=$1")
        .bind(attempt)
        .execute(&mut **tx)
        .await?;

    let (attempts, overflows) = attempt_counts(tx, manifest.task).await?;
    let retry = retry_class(attempts, overflows, definition.retries);
    let remaining: i64 = sqlx::query_scalar(
        "SELECT $2::bigint-COALESCE(sum(CASE state WHEN 'held' THEN maximum WHEN 'settled' THEN charged ELSE 0 END),0)::bigint
         FROM holds WHERE job=$1",
    ).bind(manifest.job).bind(definition.quote.budget).fetch_one(&mut **tx).await?;
    let (outcome, queued) = if let Some(class) = retry {
        let quotes = match manifest.quote.gpu_board {
            Some(offer) => class.quotes(&definition.quote, offer.board),
            None => vec![definition.quote.clone()],
        };
        let can_afford = quotes.iter().any(|quote| {
            quote
                .attempt_maximum(&definition.resources, definition.timeout_s)
                .is_ok_and(|maximum| maximum.total <= remaining)
        });
        if quotes.is_empty() {
            ("no_approved_retry_board", false)
        } else if !can_afford {
            ("spending_cap", false)
        } else {
            (
                match class {
                    RetryClass::SameVram => "waiting_same_vram",
                    RetryClass::LargerVram => "waiting_larger_vram",
                },
                true,
            )
        }
    } else {
        ("retries_exhausted", false)
    };
    let deadline =
        queued.then(|| now + time::Duration::seconds(i64::from(definition.max_start_delay_s)));
    let retry_detail = json!({"outcome":outcome,"class":retry,"deadline":deadline,
        "attempts_used":attempts,"attempt_limit":(1+definition.retries.min(2)).min(MAX_ATTEMPTS),
        "attempt":attempt});
    sqlx::query(
        "UPDATE tasks SET state=$2,fence=fence+1,avoid_node=NULL,relocations=relocations+1,
                 retry_until=$3, output_sha=NULL,gpu_retry=$4 WHERE id=$1",
    )
    .bind(manifest.task)
    .bind(if queued { "queued" } else { "failed" })
    .bind(deadline)
    .bind(&retry_detail)
    .execute(&mut **tx)
    .await?;
    db::event(tx, "attempt.gpu_memory_exhausted", attempt, retry_detail).await?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use compute_protocol::{gpu_tariff::NvidiaBoard::*, wire::TerminationRecord};
    use sqlx::Executor;

    #[tokio::test]
    #[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
    async fn synthetic_overflow_retries_and_capture_are_atomic() -> anyhow::Result<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let [tenant, provider, node, occurrence, job, task] =
            std::array::from_fn(|_| Uuid::new_v4());
        let now = UtcInstant::now();
        let input = "a".repeat(64);
        let definition: JobDef = serde_json::from_value(json!({
            "version":1,"template":"embeddings","template_version":1,
            "tasks":[{"input_sha256":input,"parameters":{"kind":"embeddings","max_tokens":64}}],
            "concurrency":1,"retries":2,"timeout_s":30,"max_start_delay_s":120,
            "resources":{"cpu_millis":1000,"ram_mib":1024,"scratch_mib":64,"gpus":1},
            "pool":"demo","isolation":"runsc-nvidia-v1","max_output_bytes":1024,
            "quote":{"asset":"contribution","meter":"cpu+gpu-active-v2","cpu_rate":20,"gpu_rate":104,
                "budget":20000,"gpu_board":{"board":Rtx4070Ti,"compute_unit_rate":2,"vram_gib_rate":2},
                "gpu_overflow":{"charge_verified_usage":true,"retry_boards":[
                    {"board":Rtx5070Ti,"compute_unit_rate":2,"vram_gib_rate":2}]}}
        }))?;
        definition.validate()?;
        sqlx::raw_sql(&format!(
            "INSERT INTO accounts(id,name) VALUES ('{tenant}','gpu-test-customer'),('{provider}','gpu-test-worker');
             INSERT INTO nodes(id,owner_id,fingerprint) VALUES ('{node}','{provider}','gpu-test-worker');
             INSERT INTO occurrences(id,scheduled_for,revision,status) VALUES ('{occurrence}',now(),1,'eligible');
             INSERT INTO wallets(account,asset,balance) VALUES ('{tenant}','contribution',20000);"
        )).execute(&app.pg).await?;
        sqlx::query(
            "INSERT INTO jobs(id,tenant,occurrence,definition,deadline) VALUES($1,$2,$3,$4,$5)",
        )
        .bind(job)
        .bind(tenant)
        .bind(occurrence)
        .bind(serde_json::to_value(&definition)?)
        .bind(now)
        .execute(&app.pg)
        .await?;
        sqlx::query("INSERT INTO tasks(id,job,shard) VALUES($1,$2,0)")
            .bind(task)
            .bind(job)
            .execute(&app.pg)
            .await?;

        let mut quote = definition.quote.clone();
        for (index, expected) in [
            "waiting_same_vram",
            "waiting_larger_vram",
            "retries_exhausted",
        ]
        .into_iter()
        .enumerate()
        {
            let attempt = Uuid::new_v4();
            let fence = (index as i64) * 2 + 1;
            let gpu_uuid = format!("GPU-synthetic-{index}");
            if index == 2 {
                quote = RetryClass::LargerVram
                    .quotes(&definition.quote, Rtx4070Ti)
                    .remove(0);
            }
            let manifest: Manifest = serde_json::from_value(json!({
                "protocol":compute_protocol::PROTOCOL,"node":node,"tenant":tenant,"job":job,
                "occurrence":occurrence,"task":task,"attempt":attempt,"fence":fence,
                "template":{"kind":"embeddings","version":1,"image":format!("fixture/embeddings@sha256:{input}"),
                    "publisher":"fixture","sbom_sha256":input,"provenance_sha256":input,
                    "license":"Apache-2.0","max":definition.resources,"timeout_s":30,"output_bytes":1024},
                "shard":definition.tasks[0],"pool":"demo","isolation":definition.isolation,
                "resources":definition.resources,"gpu_uuids":[gpu_uuid],"quote":quote,"max_output_bytes":1024,
                "output":"synthetic-output","timeout_s":30,"recovery_s":180,"result_recipient":"fixture",
                "issued":now,"launch_by":now,"expires":now+time::Duration::seconds(30)
            }))?;
            let maximum = quote
                .attempt_maximum(&manifest.resources, manifest.timeout_s)?
                .total;
            let failure = GpuMemoryFailure {
                termination: TerminationRecord::for_manifest(&manifest)?,
                gpu_uuid,
                usable_vram_mib: quote.gpu_board.unwrap().board.spec().vram_gib * 1024 - 81,
                cpu_us: Some(1_000_000),
                gpu_coverage_us: 2_000_000,
                gpu_active_pct_us: 100_000_000,
            };
            let charge = failure.verify_usage(&manifest, 4_000_000)?;
            let mut tx = app.pg.begin().await?;
            sqlx::query("UPDATE tasks SET state='leased',fence=$2 WHERE id=$1")
                .bind(task)
                .bind(fence)
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,started_at)
                VALUES($1,$2,$3,$4,$5,'started',$6,$6,$7)")
                .bind(attempt).bind(node).bind(task).bind(fence).bind(serde_json::to_value(&manifest)?)
                .bind(manifest.expires).bind(now).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO holds(attempt,job,consumer,provider,asset,maximum) VALUES($1,$2,$3,$4,'contribution',$5)")
                .bind(attempt).bind(job).bind(tenant).bind(provider).bind(maximum).execute(&mut *tx).await?;
            sqlx::query(
                "UPDATE wallets SET held=held+$2 WHERE account=$1 AND asset='contribution'",
            )
            .bind(tenant)
            .bind(maximum)
            .execute(&mut *tx)
            .await?;
            check_retry_launch(&mut tx, &manifest).await?;
            if index == 1 {
                let mut wrong = manifest.clone();
                wrong.gpu_uuids[0] = "GPU-synthetic-0".into();
                assert!(check_retry_launch(&mut tx, &wrong).await.is_err());
                wrong.gpu_uuids.clone_from(&manifest.gpu_uuids);
                wrong.quote = RetryClass::LargerVram
                    .quotes(&definition.quote, Rtx4070Ti)
                    .remove(0);
                assert!(check_retry_launch(&mut tx, &wrong).await.is_err());
            }
            persist_failure(
                &mut tx,
                &manifest,
                &definition,
                &failure,
                json!({"fixture":true}),
                charge,
                now,
            )
            .await?;
            tx.commit().await?;

            let found: Value = sqlx::query_scalar("SELECT gpu_memory_failure_detail($1)")
                .bind(attempt)
                .fetch_one(&app.pg)
                .await?;
            assert_eq!(found["outcome"], expected);
            assert_eq!(found["charge_base_units"], charge.to_string());
            let mut duplicate = app.pg.begin().await?;
            assert!(
                persist_failure(
                    &mut duplicate,
                    &manifest,
                    &definition,
                    &failure,
                    json!({"fixture":true}),
                    charge,
                    now
                )
                .await
                .is_err()
            );
            duplicate.rollback().await?;
        }
        let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task)
            .fetch_one(&app.pg)
            .await?;
        assert_eq!(state, "failed");
        let (balance, held): (i64, i64) = sqlx::query_as(
            "SELECT balance,held FROM wallets WHERE account=$1 AND asset='contribution'",
        )
        .bind(tenant)
        .fetch_one(&app.pg)
        .await?;
        assert_eq!((balance, held), (20000 - 124 - 124 - 140, 0));
        sqlx::query(
            "UPDATE tasks SET state='queued',retry_until=clock_timestamp()-interval '1 second',
                    gpu_retry=jsonb_set(gpu_retry,'{outcome}','\"waiting_same_vram\"') WHERE id=$1",
        )
        .bind(task)
        .execute(&app.pg)
        .await?;
        db::tick(&app).await?;
        let (state, outcome): (String, String) =
            sqlx::query_as("SELECT state,gpu_retry->>'outcome' FROM tasks WHERE id=$1")
                .bind(task)
                .fetch_one(&app.pg)
                .await?;
        assert_eq!(
            (state.as_str(), outcome.as_str()),
            ("failed", "retry_deadline")
        );
        app.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }
}
