use crate::{
    App,
    api::{self, Denial, NodeAccess, Peer, R},
};
use axum::{Extension, Json, extract::State, http::StatusCode};
use compute_protocol::{
    capacity::{Challenge, PURPOSE, Report},
    crypto::{Envelope, verify, verifying},
    domain::{Manifest, Policy, PolicyEvaluator, Resources},
    wire::Capacity,
};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

pub(crate) async fn challenge(
    State(app): State<App>,
    Extension(peer): Extension<Peer>,
) -> R<Json<Challenge>> {
    let access = api::node(&app, peer).await?;
    let mut tx = app.pg.begin().await?;
    sqlx::query("SELECT id FROM nodes WHERE id=$1 AND NOT revoked FOR UPDATE")
        .bind(access.id)
        .fetch_one(&mut *tx)
        .await?;
    let nonce = Uuid::new_v4();
    let nonce = sqlx::query_scalar(
        "INSERT INTO node_capacity_challenges(node,nonce,expires)
         VALUES($1,$2,clock_timestamp()+interval '2 minutes')
         ON CONFLICT(node) DO UPDATE SET
           nonce=CASE WHEN node_capacity_challenges.expires>clock_timestamp()
                      THEN node_capacity_challenges.nonce ELSE excluded.nonce END,
           expires=CASE WHEN node_capacity_challenges.expires>clock_timestamp()
                        THEN node_capacity_challenges.expires ELSE excluded.expires END
         RETURNING nonce",
    )
    .bind(access.id)
    .bind(nonce)
    .fetch_one(&mut *tx)
    .await?;
    access.commit(tx).await?;
    Ok(Json(Challenge {
        node: access.id,
        nonce,
    }))
}

pub(crate) async fn submit(
    State(app): State<App>,
    Extension(peer): Extension<Peer>,
    Json(signed): Json<Envelope>,
) -> R<Json<Value>> {
    let access = api::node(&app, peer).await?;
    let mut tx = app.pg.begin().await?;
    let report = save(&mut tx, &access, &signed).await?;
    access.commit(tx).await?;
    Ok(Json(
        json!({"report_id": report.nonce, "cpu_matches":report.cpu_matches()}),
    ))
}

async fn save(db: &mut PgConnection, access: &NodeAccess, signed: &Envelope) -> R<Report> {
    let public: Option<String> = sqlx::query_scalar(
        "SELECT execution_key FROM nodes WHERE id=$1 AND NOT revoked FOR UPDATE",
    )
    .bind(access.id)
    .fetch_one(&mut *db)
    .await?;
    let public = public.ok_or(Denial(
        StatusCode::FORBIDDEN,
        "Supervisor identity required",
    ))?;
    let report: Report = verify(&verifying(&public)?, PURPOSE, signed)
        .map_err(|_| Denial(StatusCode::BAD_REQUEST, "Invalid capacity report signature"))?;
    report
        .validate()
        .map_err(|_| Denial(StatusCode::BAD_REQUEST, "Invalid capacity report"))?;
    if report.node != access.id {
        return Err(Denial(
            StatusCode::FORBIDDEN,
            "Capacity report belongs to another machine",
        )
        .into());
    }
    let consumed = sqlx::query(
        "DELETE FROM node_capacity_challenges WHERE node=$1 AND nonce=$2 AND expires>clock_timestamp()")
        .bind(report.node).bind(report.nonce).execute(&mut *db).await?;
    if consumed.rows_affected() != 1 {
        return Err(Denial(
            StatusCode::CONFLICT,
            "Capacity challenge expired or already used",
        )
        .into());
    }
    sqlx::query(
        "INSERT INTO node_capacity_reports(node,report_id,evidence,signed_envelope,cpu_matches) VALUES($1,$2,$3,$4,$5)
         ON CONFLICT(node) DO UPDATE SET report_id=excluded.report_id,
             evidence=excluded.evidence,signed_envelope=excluded.signed_envelope,cpu_matches=excluded.cpu_matches,reported_at=excluded.reported_at")
        .bind(report.node).bind(report.nonce).bind(sqlx::types::Json(&report))
        .bind(sqlx::types::Json(signed))
        .bind(report.cpu_matches())
        .execute(&mut *db).await?;
    sqlx::query("UPDATE nodes SET last_seen=clock_timestamp() WHERE id=$1")
        .bind(report.node)
        .execute(&mut *db)
        .await?;
    Ok(report)
}

pub(crate) async fn approve(
    db: &mut PgConnection,
    node: Uuid,
    expected_report: Uuid,
    operator: Uuid,
) -> R<Report> {
    sqlx::query("SELECT id FROM nodes WHERE id=$1 AND NOT revoked FOR UPDATE")
        .bind(node)
        .fetch_one(&mut *db)
        .await?;
    // Read the report in a new statement after acquiring the same lock used by submit.
    let report: Option<sqlx::types::Json<Report>> = sqlx::query_scalar(
        "SELECT evidence FROM node_capacity_reports WHERE node=$1 AND report_id=$2
           AND reported_at>clock_timestamp()-interval '15 minutes'",
    )
    .bind(node)
    .bind(expected_report)
    .fetch_optional(&mut *db)
    .await?;
    let report = report
        .ok_or(Denial(
            StatusCode::CONFLICT,
            "Refresh the machine record and review the latest report",
        ))?
        .0;
    if !report.cpu_matches() {
        return Err(Denial(
            StatusCode::CONFLICT,
            "Offered CPU, RAM or disk exceeds detected capacity",
        )
        .into());
    }
    let previous_host: Option<String> =
        sqlx::query_scalar("SELECT host_fingerprint FROM node_capacity_approvals WHERE node=$1")
            .bind(node)
            .fetch_optional(&mut *db)
            .await?;
    if previous_host.is_some_and(|host| host != report.host_fingerprint) {
        return Err(Denial(
            StatusCode::CONFLICT,
            "Machine identity changed. Re-enroll the machine after reviewing the change",
        )
        .into());
    }
    // Never release a UUID for registration elsewhere before the previous
    // supervisor confirms that the device is free.
    if !crate::db::node_reserved(db, node).await?.4.is_empty() {
        return Err(Denial(
            StatusCode::CONFLICT,
            "Wait for the GPU attempt to stop before changing machine approval",
        )
        .into());
    }
    // Free a previously approved identity only after revocation and reconciliation.
    sqlx::query(
        "DELETE FROM node_capacity_approvals a USING nodes n
         WHERE a.node=n.id AND n.revoked AND n.id<>$1 AND a.host_fingerprint=$2
         AND NOT EXISTS (SELECT 1 FROM attempts t WHERE t.node=n.id
             AND t.state IN ('leased','started','cancel_requested','termination_unconfirmed'))",
    )
    .bind(node)
    .bind(&report.host_fingerprint)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "INSERT INTO node_capacity_approvals(node,host_fingerprint,arch,limits,approved_by)
         VALUES($1,$2,$3,$4,$5) ON CONFLICT(node) DO UPDATE SET
         host_fingerprint=excluded.host_fingerprint,arch=excluded.arch,limits=excluded.limits,
         approved_by=excluded.approved_by,approved_at=clock_timestamp()",
    )
    .bind(node)
    .bind(&report.host_fingerprint)
    .bind(&report.arch)
    .bind(sqlx::types::Json(&report.offered))
    .bind(operator)
    .execute(&mut *db)
    .await
    .map_err(approval_error)?;
    sqlx::query("DELETE FROM node_capacity_gpus WHERE node=$1")
        .bind(node)
        .execute(&mut *db)
        .await?;
    // Missing devices and partitions remain visible in the report. CPU can be approved
    // independently. The server also requires an explicit operator allowlist.
    for gpu in report
        .selected_gpus
        .iter()
        .filter_map(|uuid| report.whole_gpu(uuid, 1))
    {
        sqlx::query(
            "INSERT INTO node_capacity_gpus(uuid,node,model,vram_bytes) VALUES($1,$2,$3,$4)",
        )
        .bind(&gpu.uuid)
        .bind(node)
        .bind(&gpu.model)
        .bind(gpu.vram_bytes as i64)
        .execute(&mut *db)
        .await
        .map_err(approval_error)?;
    }
    Ok(report)
}

fn approval_error(error: sqlx::Error) -> api::Error {
    if error
        .as_database_error()
        .is_some_and(|db| db.is_unique_violation())
    {
        Denial(
            StatusCode::CONFLICT,
            "This host or GPU is already approved under another machine identity",
        )
        .into()
    } else {
        error.into()
    }
}

pub(crate) async fn effective(
    db: &mut PgConnection,
    node: Uuid,
    capacity: &Capacity,
) -> anyhow::Result<Option<Resources>> {
    let row = sqlx::query(
        "SELECT r.evidence, a.limits, a.arch, a.host_fingerprint
         FROM node_capacity_reports r JOIN node_capacity_approvals a USING(node)
         WHERE r.node=$1 AND r.reported_at>clock_timestamp()-interval '15 minutes'",
    )
    .bind(node)
    .fetch_optional(&mut *db)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let report = row.try_get::<sqlx::types::Json<Report>, _>("evidence")?.0;
    let approved = row.try_get::<sqlx::types::Json<Resources>, _>("limits")?.0;
    // Signed CPU limits always use gpus=0. GPU identity and capacity live
    // separately in selected_gpus, detected_gpus and node_capacity_gpus.
    let mut host_limits = capacity.limits.clone();
    host_limits.gpus = 0;
    if capacity.arch != report.arch
        || report.arch != row.try_get::<String, _>("arch")?
        || report.host_fingerprint != row.try_get::<String, _>("host_fingerprint")?
        || !report.cpu_matches()
        || !report.offered.fits(&approved)
        || !host_limits.fits(&report.offered)
    {
        return Ok(None);
    }
    if capacity.limits.gpus != 0 {
        let approved: Vec<(String, String, i64)> =
            sqlx::query_as("SELECT uuid,model,vram_bytes FROM node_capacity_gpus WHERE node=$1")
                .bind(node)
                .fetch_all(db)
                .await?;
        if capacity.gpu_uuids.is_empty()
            || !capacity.gpu_uuids.iter().all(|id| {
                report.whole_gpu(id, 1).is_some_and(|device| {
                    compute_protocol::capacity::owner_gpu_capability(
                        &device.model,
                        device.vram_bytes,
                    )
                    .is_some()
                        && approved.iter().any(|(uuid, model, bytes)| {
                            uuid == id
                                && model == &device.model
                                && *bytes == device.vram_bytes as i64
                        })
                })
            })
        {
            return Ok(None);
        }
    }
    Ok(Some(capacity.limits.clone()))
}

pub(crate) async fn check_start(
    db: &mut PgConnection,
    app: &crate::App,
    manifest: &Manifest,
) -> anyhow::Result<()> {
    let node = manifest.node;
    let row = sqlx::query("SELECT owner_id,inventory,reported_policy FROM nodes WHERE id=$1")
        .bind(node)
        .fetch_one(&mut *db)
        .await?;
    let owner = row.try_get::<Uuid, _>("owner_id")?;
    let mut capacity = row
        .try_get::<sqlx::types::Json<Capacity>, _>("inventory")?
        .0;
    anyhow::ensure!(
        crate::dispatch_profiles::node_funding_available(
            app,
            &manifest.quote.asset,
            manifest.tenant == owner,
        ),
        "Dispatch funding is unavailable for this machine"
    );
    // Pool withdrawal cancels the leased attempt using the same attempt row
    // lock held by the caller. Avoid reversing that lock order here.
    let (_, cpu, ram, scratch, reserved) = crate::db::node_reserved(db, node).await?;
    if manifest.resources.gpus != 0 {
        // A busy card can disappear from the latest idle set while its lease
        // is being staged. Recheck this exact reservation against the current
        // policy, signed hardware report and approval, never a substitute GPU.
        let policy = row
            .try_get::<sqlx::types::Json<Policy>, _>("reported_policy")?
            .0;
        policy.evaluate(manifest, compute_protocol::clock::UtcInstant::now())?;
        anyhow::ensure!(
            crate::dispatch_profiles::permits_manifest(app, manifest)
                && (!manifest.quote.is_gpu_result() || policy.accepts_result_gpu())
                && policy.owner == owner
                && reserved.len() <= usize::from(policy.limits.gpus)
                && reserved
                    .iter()
                    .filter(|id| manifest.gpu_uuids.contains(id))
                    .count()
                    == 1,
            "Assigned GPU is no longer authorized or exclusively reserved"
        );
        capacity.gpu_uuids.clone_from(&manifest.gpu_uuids);
        capacity.limits.gpus = manifest.resources.gpus;
    }
    let effective = effective(db, node, &capacity).await?;
    anyhow::ensure!(
        effective.is_some_and(|limits| {
            manifest.resources.fits(&limits)
                && cpu <= i64::from(limits.cpu_millis)
                && ram <= i64::from(limits.ram_mib)
                && scratch <= i64::from(limits.scratch_mib)
        }),
        "Machine capacity is awaiting approval, stale, or no longer fits its reservations"
    );
    Ok(())
}
