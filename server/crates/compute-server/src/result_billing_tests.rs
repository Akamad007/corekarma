//! Synthetic accepted receipts exercise real PostgreSQL holds and transfers.
//! These tests do not qualify a device or measure GPU utilization.
use crate::{billing, db, qualification::test_database};
use anyhow::Result;
use compute_protocol::{
    clock::UtcInstant,
    domain::{CREDIT, JobDef, Manifest, digest, workload_name},
    wire::{Finish, GpuInterval, GpuReading},
};
use serde_json::{Value, json};
use sqlx::Executor;
use time::Duration;
use uuid::Uuid;

#[tokio::test]
#[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
async fn cpu_floor_and_gpu_result_split_one_credit_per_array() -> Result<()> {
    let (primary, schema, app, _) = test_database().await?;
    let mut live = app.clone();
    live.exchange_fixture = false;
    live.contribution_credits = true;
    let [tenant, provider, node] = std::array::from_fn(|_| Uuid::new_v4());
    let mut setup = app.pg.begin().await?;
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'buyer'),($2,'provider')")
        .bind(tenant)
        .bind(provider)
        .execute(&mut *setup)
        .await?;
    sqlx::query("INSERT INTO pool_members(account,pool) VALUES($1,'test'),($2,'test')")
        .bind(tenant)
        .bind(provider)
        .execute(&mut *setup)
        .await?;
    sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint) VALUES($1,$2,'test-node')")
        .bind(node)
        .bind(provider)
        .execute(&mut *setup)
        .await?;
    billing::fund(&mut setup, tenant, 2 * CREDIT, Uuid::new_v4()).await?;
    setup.commit().await?;

    for gpu in [false, true] {
        let definition = array(gpu)?;
        definition.validate()?;
        assert_eq!(definition.run_maximum()?, CREDIT);
        let mut tx = app.pg.begin().await?;
        let job = db::materialize(
            &mut tx,
            tenant,
            &definition,
            None,
            UtcInstant::now(),
            1,
            "eligible",
        )
        .await?
        .unwrap();
        let tasks: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT t.id,j.occurrence FROM tasks t JOIN jobs j ON t.job=j.id
             WHERE j.id=$1 ORDER BY t.shard",
        )
        .bind(job)
        .fetch_all(&mut *tx)
        .await?;
        assert_eq!(tasks.len(), 3);
        let mut records = Vec::new();
        for (index, (task, occurrence)) in tasks.into_iter().enumerate() {
            let (m, f) = record(&definition, [node, tenant, job, occurrence, task], index)?;
            let share = [333_334, 333_333, 333_333][index];
            assert_eq!(m.maximum()?, share);
            let reservation = billing::authorize_reservation(&mut tx, &m, provider)
                .await?
                .map_err(|e| anyhow::anyhow!(e.finding().1))?;
            sqlx::query(
                "INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,receipt)
                 VALUES($1,$2,$3,1,$4,'awaiting_delivery',$5,$5,$6)",
            )
            .bind(m.attempt)
            .bind(node)
            .bind(task)
            .bind(serde_json::to_value(&m)?)
            .bind(m.expires)
            .bind(serde_json::to_value(&f)?)
            .execute(&mut *tx)
            .await?;
            if !gpu && index == 0 {
                let review = compute_protocol::crypto::sign(&app.signer, "catalog", &m.template)?;
                sqlx::query(
                    "INSERT INTO catalog(name,version,review,revoked) VALUES($1,1,$2,false)",
                )
                .bind(&definition.template)
                .bind(serde_json::to_value(review)?)
                .execute(&mut *tx)
                .await?;
                sqlx::query("UPDATE tasks SET fence=1 WHERE id=$1")
                    .bind(task)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("UPDATE attempts SET state='leased' WHERE id=$1")
                    .bind(m.attempt)
                    .execute(&mut *tx)
                    .await?;
                let denied = db::lock_execution(Some(&live), &mut tx, node, m.attempt, false)
                    .await
                    .expect_err("unreserved CPU attempt was authorized");
                assert_eq!(
                    denied.to_string(),
                    "contribution credit reservation unavailable"
                );
            }
            reservation.persist(&mut tx).await?;
            if !gpu && index == 0 {
                db::lock_execution(Some(&live), &mut tx, node, m.attempt, false).await?;
                sqlx::query("UPDATE attempts SET state='awaiting_delivery' WHERE id=$1")
                    .bind(m.attempt)
                    .execute(&mut *tx)
                    .await?;
            }
            records.push((m, f, share));
        }
        tx.commit().await?;
        assert_eq!(wallet(&app.pg, tenant).await?.1, CREDIT);

        // Deliver in reverse order. The extra microcredit belongs to shard
        // zero even when another task is the first to settle.
        for (m, f, share) in records.into_iter().rev() {
            let mut tx = app.pg.begin().await?;
            let mut altered = f.clone();
            altered.cpu_us += 1;
            assert!(
                billing::settle(&mut tx, &m, &altered, &app.signer)
                    .await
                    .is_err()
            );
            assert!(billing::settle(&mut tx, &m, &f, &app.signer).await.is_err());
            sqlx::query("UPDATE attempts SET state='accepted' WHERE id=$1")
                .bind(m.attempt)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE tasks SET state='accepted',accepted=$1,fence=1 WHERE id=$2")
                .bind(m.attempt)
                .bind(m.task)
                .execute(&mut *tx)
                .await?;
            assert_eq!(billing::settle(&mut tx, &m, &f, &app.signer).await?, share);
            tx.commit().await?;
            let mut replay = app.pg.begin().await?;
            assert!(
                billing::settle(&mut replay, &m, &f, &app.signer)
                    .await
                    .is_err()
            );
            replay.rollback().await?;
        }
        let paid = if gpu { 2 * CREDIT } else { CREDIT };
        assert_eq!(wallet(&app.pg, tenant).await?, (2 * CREDIT - paid, 0));
        assert_eq!(wallet(&app.pg, provider).await?, (paid, 0));
        assert_eq!(billing::reconcile_credits(&app.pg).await?, vec![]);
    }
    app.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

async fn wallet(pg: &sqlx::PgPool, account: Uuid) -> Result<(i64, i64)> {
    Ok(
        sqlx::query_as(
            "SELECT balance,held FROM wallets WHERE account=$1 AND asset='contribution'",
        )
        .bind(account)
        .fetch_one(pg)
        .await?,
    )
}

fn array(gpu: bool) -> Result<JobDef> {
    let (kind, profile, meter, rate) = if gpu {
        ("vector-add", "runsc-nvidia-v1", "gpu-result-v1", 0)
    } else {
        ("line-stats", "runsc-cpu-v1", "cpu-v3", 30)
    };
    let tasks: Vec<Value> = (0..3)
        .map(|i| {
            let parameters = if gpu {
                json!({"kind":kind,"elements":8,"seed":i})
            } else {
                json!({"kind":kind})
            };
            json!({"input_sha256":digest(&[i]),"parameters":parameters})
        })
        .collect();
    Ok(serde_json::from_value(json!({
        "version":1,"template":kind,"template_version":1,"tasks":tasks,
        "concurrency":3,"retries":0,"timeout_s":30,"max_start_delay_s":120,
        "resources":{"cpu_millis":1000,"ram_mib":512,"scratch_mib":32,"gpus":u8::from(gpu)},
        "pool":"test","isolation":profile,"max_output_bytes":1024,
        "quote":{"asset":"contribution","meter":meter,"cpu_rate":rate,"gpu_rate":0,"budget":CREDIT}
    }))?)
}

fn record(
    d: &JobDef,
    [node, tenant, job, occurrence, task]: [Uuid; 5],
    index: usize,
) -> Result<(Manifest, Finish)> {
    let now = UtcInstant::now();
    let hash = &d.tasks[index].input_sha256;
    let attempt = Uuid::new_v4();
    let gpu = (d.resources.gpus == 1).then(|| GpuReading {
        uuid: format!("GPU-{}", Uuid::new_v4()),
        started_ms: now.timestamp_millis(),
        allocated_us: 500_000,
        covered_us: 0,
        active_pct_us: 0,
        intervals: vec![GpuInterval {
            us: 500_000,
            pct: None,
        }],
    });
    let ids: Vec<_> = gpu.iter().map(|g| &g.uuid).collect();
    let manifest = serde_json::from_value(json!({
        "protocol":compute_protocol::PROTOCOL,"node":node,"tenant":tenant,"job":job,
        "occurrence":occurrence,"task":task,"attempt":attempt,"fence":1,
        "template":{"kind":d.template,"version":1,"image":format!("fixture/{}@sha256:{hash}",d.template),
            "publisher":"fixture","sbom_sha256":hash,"provenance_sha256":hash,
            "license":"Apache-2.0","max":d.resources,"timeout_s":d.timeout_s,"output_bytes":1024},
        "shard":d.tasks[index],"pool":d.pool,"isolation":d.isolation,"resources":d.resources,
        "gpu_uuids":ids,"quote":d.quote,"credit_share":d.quote.credit_share(index,d.tasks.len()),
        "max_output_bytes":1024,"output":format!("attempts/{tenant}/{attempt}/result"),
        "timeout_s":d.timeout_s,"recovery_s":180,
        "result_recipient":"age137accmw8f6r4u2zll68n83g94gvs9zq577dpfd4shh976n0r43usyufz29",
        "issued":now,"launch_by":now+Duration::seconds(5),"expires":now+Duration::seconds(35)
    }))?;
    let receipt = Finish {
        attempt,
        fence: 1,
        cpu_us: 123_456,
        gpu,
        boot_id: Uuid::new_v4(),
        cgroup: workload_name(node, attempt),
        output_sha256: digest(attempt.as_bytes()),
        output_bytes: 256,
    };
    Ok((manifest, receipt))
}
