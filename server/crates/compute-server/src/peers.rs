//! Coordinator input staging, peer result rendezvous and delivery receipts.
use crate::{
    App,
    api::{Peer, R, ensure_api, node, scoped_identity},
    db,
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::HeaderMap,
    routing::{get, post},
};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{Envelope, sign, verify, verifying},
    domain::{MAX_BLOB, Manifest, digest, hash_ok},
    peer::*,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;
use time::Duration;
use uuid::Uuid;
pub fn routes() -> Router<App> {
    Router::new()
        .route("/v1/me", get(me))
        .route("/v1/inputs", get(list_inputs).post(register))
        .route("/v1/inputs/upload", post(upload_input))
        .route("/v1/consumer/peer", post(consumer_address))
        .route("/v1/node/peer", post(advertise))
        .route("/v1/node/{id}/input-ticket", get(input))
        .route("/v1/node/{id}/input-grant", get(coordinator_input_grant))
        .route(
            "/v1/node/{id}/input-data/{transfer}",
            get(coordinator_input_data),
        )
        .route("/v1/results/{sha}/ticket", post(result))
        .route("/v1/node/results/rendezvous", get(result_rendezvous))
        .route(
            "/v1/node/results/retention",
            post(result_retention_batch).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/v1/node/results/{sha}/retention", get(result_retention))
        .route("/v1/results/rejection", post(rejection))
        .route("/v1/results/ack", post(ack))
        .route("/v1/node/transfer-source", post(node_source))
        .route("/v1/consumer/transfer-source", post(consumer_source))
        .route("/v1/results/transfer", post(result_transfer))
        .route("/v1/attempts/{id}/evidence", get(evidence))
        .route("/v1/attempts/{id}/dispatch", get(result_dispatch))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputPage {
    after: Option<String>,
}

#[derive(Serialize, sqlx::FromRow)]
struct RegisteredInput {
    sha256: String,
    bytes: i32,
}

async fn list_inputs(
    State(a): State<App>,
    h: HeaderMap,
    Query(page): Query<InputPage>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = crate::api::consumer_read_tx(&a, &h).await?;
    ensure_api(
        page.after.as_deref().is_none_or(hash_ok),
        "invalid input cursor",
    )?;
    const PAGE_SIZE: i64 = 25;
    let mut inputs: Vec<RegisteredInput> = sqlx::query_as(
        "SELECT sha AS sha256,bytes FROM artifacts
         WHERE tenant=$1 AND sha>$2 AND peer IS NOT NULL AND recipient IS NOT NULL
           AND (input_data IS NOT NULL OR $4)
         ORDER BY sha LIMIT $3",
    )
    .bind(tenant)
    .bind(page.after.as_deref().unwrap_or_default())
    .bind(PAGE_SIZE + 1)
    .bind(cfg!(test))
    .fetch_all(&mut *tx.db)
    .await?;
    let next_after = if inputs.len() > PAGE_SIZE as usize {
        inputs.pop();
        inputs.last().map(|input| input.sha256.clone())
    } else {
        None
    };
    tx.commit().await?;
    Ok(Json(json!({"inputs": inputs, "next_after": next_after})))
}

pub(crate) async fn result_dispatch(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> R<Json<Envelope>> {
    let (mut tx, tenant) = crate::api::user_tx(&a, &h, "consumer").await?;
    let proof: Value = sqlx::query_scalar("SELECT e.evidence->'authorization' FROM attempt_evidence e JOIN attempts a ON a.id=e.attempt JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job WHERE e.attempt=$1 AND e.kind='dispatch' AND j.tenant=$2")
        .bind(id).bind(tenant).fetch_one(&mut *tx.db).await?;
    tx.commit().await?;
    Ok(Json(serde_json::from_value(proof)?))
}
async fn me(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let (tenant, scope, _) =
        scoped_identity(&a.pg, &h, crate::consumer_tokens::READ_SCOPES).await?;
    Ok(Json(json!({
        "tenant": tenant,
        "scope": scope,
        "dispatch_public": hex::encode(a.signer.verifying_key().to_bytes()),
        "result_segment_evidence": true,
        "result_direct_rendezvous": true,
    })))
}

pub(crate) async fn register(
    State(a): State<App>,
    h: HeaderMap,
    Json(i): Json<InputRecord>,
) -> R<Json<Value>> {
    ensure_api(cfg!(test), "upgrade client to coordinator input staging")?;
    register_input(&a, &h, i, None).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputIdentity {
    peer: String,
    recipient: String,
}

async fn upload_input(
    State(a): State<App>,
    h: HeaderMap,
    Query(identity): Query<InputIdentity>,
    input: Bytes,
) -> R<Json<Value>> {
    ensure_api(input.len() <= MAX_BLOB, "invalid input size")?;
    let record = InputRecord {
        sha256: digest(&input),
        bytes: input.len() as u32,
        peer: Address {
            id: identity.peer,
            direct: vec![],
        },
        recipient: identity.recipient,
    };
    register_input(&a, &h, record, Some(&input)).await
}

async fn register_input(
    a: &App,
    h: &HeaderMap,
    i: InputRecord,
    input: Option<&[u8]>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = crate::api::user_tx(a, h, "consumer").await?;
    i.peer.validate()?;
    ensure_api(
        hash_ok(&i.sha256)
            && i.bytes as usize <= MAX_BLOB
            && compute_protocol::domain::result_recipient_ok(&i.recipient),
        "invalid artifact metadata",
    )?;
    if input.is_some() {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 20261220))")
            .bind(tenant.to_string())
            .execute(&mut *tx.db)
            .await?;
        let within_limit: bool = sqlx::query_scalar(
            "SELECT COALESCE(sum(bytes),0) + $3 <= 268435456
             FROM artifacts WHERE tenant=$1 AND input_data IS NOT NULL AND sha<>$2",
        )
        .bind(tenant)
        .bind(&i.sha256)
        .bind(i.bytes as i32)
        .fetch_one(&mut *tx.db)
        .await?;
        ensure_api(within_limit, "account input storage limit reached")?;
    }
    let previous: Option<Option<String>> =
        sqlx::query_scalar("SELECT recipient FROM artifacts WHERE tenant=$1 AND sha=$2 FOR UPDATE")
            .bind(tenant)
            .bind(&i.sha256)
            .fetch_optional(&mut *tx.db)
            .await?;
    let repair = previous.is_some_and(|key| {
        key.is_none_or(|old| !compute_protocol::domain::result_recipient_ok(&old))
    });
    let n = sqlx::query(
        "INSERT INTO artifacts(tenant,sha,bytes,peer,recipient,input_data) VALUES($1,$2,$3,$4,$5,$7)
         ON CONFLICT(tenant,sha) DO UPDATE SET peer=excluded.peer,recipient=excluded.recipient,
           input_data=COALESCE(artifacts.input_data,excluded.input_data)
         WHERE artifacts.bytes=excluded.bytes AND (artifacts.recipient=excluded.recipient OR $6)
           AND artifacts.peer->>'id'=excluded.peer->>'id'",
    ).bind(tenant).bind(&i.sha256).bind(i.bytes as i32).bind(serde_json::to_value(i.peer)?)
        .bind(i.recipient).bind(repair).bind(input).execute(&mut *tx.db).await?;
    ensure_api(
        n.rows_affected() == 1,
        "input already bound to another peer or recipient",
    )?;
    if repair {
        crate::db::event(
            &mut tx.db,
            "artifact.recipient_repaired",
            tenant,
            json!({"input":i.sha256}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Json(
        json!({"sha256":i.sha256,"bytes":i.bytes,"storage":if input.is_some() {"coordinator"} else {"consumer"}}),
    ))
}
async fn advertise(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Json(addr): Json<Address>,
) -> R<Json<Value>> {
    let access = node(&a, p).await?;
    let n = access.id;
    addr.validate()?;
    let mut tx = a.pg.begin().await?;
    let changed = sqlx::query(
        "UPDATE nodes SET peer=$1,last_seen=now() WHERE id=$2 AND (peer IS NULL OR peer->>'id'=$3)",
    )
    .bind(serde_json::to_value(&addr)?)
    .bind(n)
    .bind(&addr.id)
    .execute(&mut *tx)
    .await?;
    ensure_api(changed.rows_affected() == 1, "node peer key changed")?;
    access.commit(tx).await?;
    Ok(Json(json!({"registered":true})))
}
struct Artifact {
    kind: Content,
    sha256: String,
    bytes: u32,
    result_request_sha: Option<String>,
}
async fn ticket(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    a: &App,
    peer: Address,
    receiver: String,
    m: &Manifest,
    artifact: Artifact,
    deadline: UtcInstant,
) -> R<(Ticket, Permit)> {
    peer.validate()?;
    let Artifact {
        kind: content,
        sha256,
        bytes,
        result_request_sha,
    } = artifact;
    ensure_api(
        hash_ok(&receiver) && hash_ok(&sha256),
        "invalid transfer metadata",
    )?;
    ensure_api(
        deadline > UtcInstant::now(),
        "transfer authorization expired",
    )?;
    let p = Permit {
        transfer: Uuid::new_v4(),
        result_recipient: m.result_recipient.clone(),
        source: peer.id.clone(),
        receiver,
        tenant: m.tenant,
        attempt: m.attempt,
        fence: m.fence,
        content,
        sha256,
        bytes,
        expires: deadline.min(UtcInstant::now() + Duration::seconds(60)),
    };
    let permit = sign(&a.signer, "peer-read", &p)?;
    let kind = match content {
        Content::Input => "input",
        Content::EncryptedResult => "encrypted_result",
    };
    sqlx::query("INSERT INTO transfer_grants(id,attempt,kind,permit,result_request_sha) VALUES($1,$2,$3,$4,$5)")
        .bind(p.transfer)
        .bind(m.attempt)
        .bind(kind)
        .bind(serde_json::to_value(&permit)?)
        .bind(result_request_sha)
        .execute(&mut **tx)
        .await?;
    Ok((Ticket { peer, permit }, p))
}
pub(crate) async fn input(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Path(id): Path<Uuid>,
) -> R<Json<Ticket>> {
    ensure_api(cfg!(test), "upgrade provider to coordinator input staging")?;
    let access = node(&a, p).await?;
    let n = access.id;
    let mut tx = a.pg.begin().await?;
    let m = db::lock_authorized_attempt(&a, &mut tx, n, id).await?;
    let r=sqlx::query("SELECT a.peer,a.bytes,n.peer->>'id' AS receiver,LEAST(x.recover_until,x.expires) AS deadline FROM artifacts a,nodes n,attempts x WHERE a.tenant=$1 AND a.sha=$2 AND n.id=$3 AND x.id=$4 AND x.state='leased' AND x.recover_until>clock_timestamp() FOR SHARE OF a").bind(m.tenant).bind(&m.shard.input_sha256).bind(n).bind(id).fetch_one(&mut *tx).await?;
    let (grant, permit) = ticket(
        &mut tx,
        &a,
        serde_json::from_value(r.get("peer"))?,
        r.try_get("receiver")?,
        &m,
        Artifact {
            kind: Content::Input,
            sha256: m.shard.input_sha256.clone(),
            bytes: r.get::<i32, _>("bytes") as u32,
            result_request_sha: None,
        },
        m.launch_by.min(r.get("deadline")),
    )
    .await?;
    access.commit_before(tx, permit.expires).await?;
    tracing::info!(attempt=%permit.attempt,transfer=%permit.transfer,kind="input","peer ticket issued");
    Ok(Json(grant))
}

async fn coordinator_input_grant(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Path(id): Path<Uuid>,
) -> R<Json<SourceReport>> {
    let access = node(&a, p).await?;
    let manifest = db::authorized_attempt(&a, &access, id, false).await?;
    let mut tx = a.pg.begin().await?;
    let row = sqlx::query(
        "SELECT i.bytes,n.peer->>'id' AS receiver,LEAST(x.recover_until,x.expires) AS deadline
         FROM artifacts i JOIN nodes n ON n.id=$3 JOIN attempts x ON x.id=$4 AND x.node=n.id
         WHERE i.tenant=$1 AND i.sha=$2 AND i.input_data IS NOT NULL
           AND x.state='leased' AND x.recover_until>clock_timestamp() FOR SHARE OF i,x",
    )
    .bind(manifest.tenant)
    .bind(&manifest.shard.input_sha256)
    .bind(access.id)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let (grant, permit) = ticket(
        &mut tx,
        &a,
        Address {
            id: hex::encode(a.signer.verifying_key().to_bytes()),
            direct: vec![],
        },
        row.try_get("receiver")?,
        &manifest,
        Artifact {
            kind: Content::Input,
            sha256: manifest.shard.input_sha256.clone(),
            bytes: row.get::<i32, _>("bytes") as u32,
            result_request_sha: None,
        },
        manifest.launch_by.min(row.get("deadline")),
    )
    .await?;
    let source = sign(&a.signer, "peer-served", &permit)?;
    access.commit_before(tx, permit.expires).await?;
    Ok(Json(SourceReport {
        permit: grant.permit,
        source,
    }))
}

async fn coordinator_input_data(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Path((attempt, transfer)): Path<(Uuid, Uuid)>,
) -> R<Bytes> {
    let access = node(&a, p).await?;
    let manifest = db::authorized_attempt(&a, &access, attempt, false).await?;
    let mut tx = a.pg.begin().await?;
    let row = sqlx::query(
        "SELECT g.permit,i.input_data,n.peer->>'id' AS receiver
         FROM transfer_grants g JOIN attempts x ON x.id=g.attempt JOIN nodes n ON n.id=x.node
         JOIN artifacts i ON i.tenant=$4 AND i.sha=$5
         WHERE g.id=$1 AND x.id=$2 AND x.node=$3 AND g.kind='input'
           AND i.input_data IS NOT NULL AND x.state='leased' AND x.recover_until>clock_timestamp()
         FOR SHARE OF g,i,x",
    )
    .bind(transfer)
    .bind(attempt)
    .bind(access.id)
    .bind(manifest.tenant)
    .bind(&manifest.shard.input_sha256)
    .fetch_one(&mut *tx)
    .await?;
    let signed: Envelope = serde_json::from_value(row.get("permit"))?;
    let permit: Permit = verify(&a.signer.verifying_key(), "peer-read", &signed)?;
    let source = hex::encode(a.signer.verifying_key().to_bytes());
    let receiver: String = row.try_get("receiver")?;
    let data: Vec<u8> = row.try_get("input_data")?;
    permit.authorize(&source, &receiver, UtcInstant::now())?;
    ensure_api(
        permit.attempt == attempt
            && permit.transfer == transfer
            && permit.fence == manifest.fence
            && permit.tenant == manifest.tenant
            && permit.content == Content::Input
            && permit.sha256 == manifest.shard.input_sha256
            && permit.result_recipient == manifest.result_recipient
            && data.len() == permit.bytes as usize
            && digest(&data) == permit.sha256,
        "coordinator input mismatch",
    )?;
    let witness = sign(&a.signer, "peer-served", &permit)?;
    sqlx::query(
        "INSERT INTO transfer_source_reports(transfer,proof) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(transfer)
    .bind(serde_json::to_value(witness)?)
    .execute(&mut *tx)
    .await?;
    access.commit_before(tx, permit.expires).await?;
    Ok(Bytes::from(data))
}
pub(crate) async fn result(
    State(a): State<App>,
    h: HeaderMap,
    Path(sha): Path<String>,
    Json(req): Json<ResultRequest>,
) -> R<Json<Delivery>> {
    let (mut tx, tenant) = crate::api::user_tx(&a, &h, "consumer").await?;
    ensure_api(hash_ok(&sha), "invalid digest")?;
    let r = sqlx::query(
        "SELECT a.manifest,a.receipt,a.result_until,n.id AS source_node,n.peer,input.peer->>'id' AS recipient_peer
         FROM tasks t JOIN attempts a ON t.id=a.task AND t.fence=a.fence
         JOIN jobs j ON j.id=t.job JOIN nodes n ON n.id=a.node
         JOIN artifacts input ON input.tenant=j.tenant AND input.sha=a.manifest->'shard'->>'input_sha256'
         WHERE j.tenant=$1 AND t.output_sha=$2 AND ($3::uuid IS NULL OR a.id=$3)
           AND t.state IN ('awaiting_delivery','accepted') AND a.result_until>clock_timestamp()
           AND NOT n.revoked AND n.peer IS NOT NULL AND (NOT j.cancelled OR t.accepted=a.id)
         LIMIT 2 FOR NO KEY UPDATE OF a FOR SHARE OF t,j,n,input",
    )
    .bind(tenant)
    .bind(&sha)
    .bind(req.attempt)
    .fetch_all(&mut *tx.db)
    .await?;
    ensure_api(r.len() == 1, "result missing or ambiguous")?;
    let r = &r[0];
    let owner = verifying(&r.try_get::<String, _>("recipient_peer")?)?;
    let read: ResultRead = verify(&owner, "result-read", &req.authorization)?;
    let now = UtcInstant::now();
    ensure_api(
        read.attempt == req.attempt
            && read.tenant == tenant
            && read.result_sha256 == sha
            && read.expires > now
            && read.expires <= now + Duration::seconds(65),
        "invalid result request",
    )?;
    let receiver = Address {
        id: read.receiver.clone(),
        direct: read.direct,
    };
    receiver.validate()?;
    ensure_api(
        receiver.direct.len() <= 4
            && receiver
                .direct
                .iter()
                .all(|address| match address.ip().to_canonical() {
                    std::net::IpAddr::V4(ip) => ip.is_private(),
                    std::net::IpAddr::V6(ip) => {
                        ip.is_unique_local() && ip.segments()[..2] != [0xfd00, 0x0ec2]
                    }
                }),
        "result rendezvous addresses must be private LAN addresses",
    )?;
    let m: Manifest = serde_json::from_value(r.get("manifest"))?;
    let peer: Address = serde_json::from_value(r.get("peer"))?;
    let request_sha = digest(req.authorization.payload.as_bytes());
    // The attempt lock serializes ticket creation for the same signed request.
    let existing: Option<(Uuid, Value)> =
        sqlx::query_as("SELECT attempt,permit FROM transfer_grants WHERE result_request_sha=$1")
            .bind(&request_sha)
            .fetch_optional(&mut *tx.db)
            .await?;
    let replayed = existing.is_some();
    let (grant, permit) = if let Some((issued_for, stored)) = existing {
        ensure_api(
            issued_for == m.attempt,
            "result request was used for another attempt",
        )?;
        peer.validate()?;
        let signed: Envelope = serde_json::from_value(stored)?;
        let permit: Permit = verify(&a.signer.verifying_key(), "peer-read", &signed)?;
        ensure_api(permit.source == peer.id, "result source changed")?;
        ensure_api(
            permit.expires <= r.get::<UtcInstant, _>("result_until"),
            "result ticket exceeds current pickup window",
        )?;
        (
            Ticket {
                peer,
                permit: signed,
            },
            permit,
        )
    } else {
        let f: compute_protocol::wire::Finish = serde_json::from_value(r.get("receipt"))?;
        let retention: UtcInstant = sqlx::query_scalar(
            "UPDATE attempts SET result_until=LEAST(LEAST(result_available_at,result_storage_started_at)+interval '72 hours',
               GREATEST(result_until,clock_timestamp()+interval '24 hours'))
             WHERE id=$1 AND result_available_at IS NOT NULL
               AND result_until>clock_timestamp() RETURNING result_until",
        )
        .bind(m.attempt)
        .fetch_one(&mut *tx.db)
        .await?;
        ticket(
            &mut tx.db,
            &a,
            peer,
            read.receiver,
            &m,
            Artifact {
                kind: Content::EncryptedResult,
                sha256: sha,
                bytes: f.output_bytes,
                result_request_sha: Some(request_sha),
            },
            read.expires.min(retention),
        )
        .await?
    };
    if !replayed && !receiver.direct.is_empty() {
        let invitation = sign(
            &a.signer,
            "result-rendezvous",
            &ResultRendezvous {
                receiver,
                permit: grant.permit.clone(),
            },
        )?;
        sqlx::query(
            "INSERT INTO result_rendezvous(transfer,node,expires,invitation) VALUES($1,$2,$3,$4)",
        )
        .bind(permit.transfer)
        .bind(r.get::<Uuid, _>("source_node"))
        .bind(permit.expires)
        .bind(serde_json::to_value(invitation)?)
        .execute(&mut *tx.db)
        .await?;
    }
    crate::api::check_deadline(&mut tx.db, permit.expires, crate::api::Expiry::Work).await?;
    tx.commit().await?;
    tracing::info!(attempt=%permit.attempt,transfer=%permit.transfer,kind="encrypted_result",replayed,"peer ticket authorized");
    Ok(Json(Delivery {
        ticket: grant,
        template: m.template.kind.id().into(),
        parameters: m.shard.parameters,
        input_sha256: m.shard.input_sha256,
        job: m.job,
        task: m.task,
    }))
}
pub(crate) async fn result_rendezvous(
    State(a): State<App>,
    Extension(peer): Extension<Peer>,
) -> R<Json<Vec<Envelope>>> {
    let access = node(&a, peer).await?;
    let mut tx = a.pg.begin().await?;
    let pending: Vec<sqlx::types::Json<Envelope>> = sqlx::query_scalar(
        "SELECT r.invitation FROM result_rendezvous r
         JOIN transfer_grants g ON g.id=r.transfer
         JOIN attempts a ON a.id=g.attempt AND a.node=r.node
         JOIN tasks t ON t.id=a.task AND t.fence=a.fence
         JOIN jobs j ON j.id=t.job
         JOIN accounts customer ON customer.id=j.tenant
         WHERE r.node=$1 AND r.expires>statement_timestamp()
           AND NOT customer.disabled AND a.result_until>statement_timestamp()
           AND (NOT j.cancelled OR t.accepted=a.id)
           AND t.state IN ('awaiting_delivery','accepted')
           AND NOT EXISTS (SELECT 1 FROM transfer_source_reports s WHERE s.transfer=r.transfer)
         ORDER BY r.expires DESC,r.transfer LIMIT 16",
    )
    .bind(access.id)
    .fetch_all(&mut *tx)
    .await?;
    access.commit(tx).await?;
    Ok(Json(pending.into_iter().map(|row| row.0).collect()))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RetentionQuery {
    tenant: Uuid,
}

async fn result_retention(
    State(a): State<App>,
    Extension(peer): Extension<Peer>,
    Path(sha): Path<String>,
    Query(query): Query<RetentionQuery>,
) -> R<Json<Value>> {
    let cleared = removable_results(
        &a,
        peer,
        vec![ResultRetentionKey {
            tenant: query.tenant,
            sha256: sha,
        }],
    )
    .await?;
    Ok(Json(json!({"removable": !cleared.is_empty()})))
}

async fn result_retention_batch(
    State(a): State<App>,
    Extension(peer): Extension<Peer>,
    Json(keys): Json<Vec<ResultRetentionKey>>,
) -> R<Json<Vec<ResultRetentionKey>>> {
    Ok(Json(removable_results(&a, peer, keys).await?))
}

async fn removable_results(
    app: &App,
    peer: Peer,
    keys: Vec<ResultRetentionKey>,
) -> R<Vec<ResultRetentionKey>> {
    ensure_api(
        (1..=RESULT_RETENTION_BATCH).contains(&keys.len())
            && keys.iter().all(|key| hash_ok(&key.sha256)),
        "invalid result retention request",
    )?;
    let access = node(app, peer).await?;
    let mut tx = app.pg.begin().await?;
    access.check(&mut tx).await?;
    // Check all copies under this provider and tenant before allowing removal.
    let (tenants, digests): (Vec<_>, Vec<_>) =
        keys.into_iter().map(|key| (key.tenant, key.sha256)).unzip();
    let removable: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT DISTINCT target.tenant,target.sha FROM unnest($2::uuid[],$3::text[]) AS target(tenant,sha)
         WHERE (
           SELECT COALESCE(bool_and(result_until<=clock_timestamp()),false)
           FROM (
             SELECT attempts.result_until FROM attempts
             JOIN tasks ON tasks.id=attempts.task JOIN jobs ON jobs.id=tasks.job
             WHERE attempts.node=$1 AND attempts.result_until IS NOT NULL
               AND attempts.receipt->>'output_sha256'=target.sha AND jobs.tenant=target.tenant
             FOR SHARE OF attempts
           ) AS matching
         )",
    )
    .bind(access.id)
    .bind(tenants)
    .bind(digests)
    .fetch_all(&mut *tx)
    .await?;
    access.commit(tx).await?;
    Ok(removable
        .into_iter()
        .map(|(tenant, sha256)| ResultRetentionKey { tenant, sha256 })
        .collect())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ack {
    pub(crate) permit: Envelope,
    pub(crate) receipt: Envelope,
    pub(crate) validation: Envelope,
}
pub(crate) async fn ack(
    State(a): State<App>,
    h: HeaderMap,
    Json(data): Json<Ack>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = crate::api::user_tx(&a, &h, "consumer").await?;
    let p: Permit = verify(&a.signer.verifying_key(), "peer-read", &data.permit)?;
    ensure_api(
        p.tenant == tenant && p.content == Content::EncryptedResult,
        "receipt scope",
    )?;
    p.verify_receipt(&data.receipt)?;
    let r=sqlx::query("SELECT t.id,t.state,t.accepted,a.manifest,a.receipt,a.execution_proof,a.result_until,(SELECT input.peer->>'id' FROM artifacts input WHERE input.tenant=j.tenant AND input.sha=a.manifest->'shard'->>'input_sha256') AS recipient_peer FROM tasks t JOIN attempts a ON t.id=a.task JOIN jobs j ON j.id=t.job WHERE a.id=$1 AND a.fence=t.fence AND t.fence=$2 AND t.output_sha=$3 AND j.tenant=$4 AND (NOT j.cancelled OR t.accepted=a.id) AND (a.result_until>clock_timestamp() OR t.accepted=a.id) FOR UPDATE OF t,a,j").bind(p.attempt).bind(p.fence).bind(&p.sha256).bind(tenant).fetch_one(&mut *tx.db).await?;
    let observed_at: UtcInstant = sqlx::query_scalar("SELECT r.observed_at FROM transfer_receipts r JOIN transfer_grants g ON g.id=r.transfer WHERE g.id=$1 AND g.attempt=$2 AND g.kind='encrypted_result' AND g.permit=$3 AND r.receiver_proof=$4 AND NOT EXISTS(SELECT FROM validation_rejections v WHERE v.transfer=g.id)")
        .bind(p.transfer).bind(p.attempt).bind(serde_json::to_value(&data.permit)?).bind(serde_json::to_value(&data.receipt)?).fetch_one(&mut *tx.db).await?;
    // The grant covers the transfer. Local verification can finish later.
    p.authorize(&p.source, &p.receiver, observed_at)?;
    let owner = verifying(&r.try_get::<String, _>("recipient_peer")?)?;
    let validated: Permit = verify(&owner, "validated-result", &data.validation)?;
    ensure_api(
        serde_jcs::to_vec(&validated)? == serde_jcs::to_vec(&p)?,
        "validation scope mismatch",
    )?;
    if r.get::<Option<Uuid>, _>("accepted") == Some(p.attempt) {
        tx.commit().await?;
        tracing::debug!(attempt = %p.attempt, transfer = %p.transfer, "result.receipt_replayed");
        return Ok(Json(json!({"accepted":true})));
    }
    ensure_api(
        r.get::<String, _>("state") == "awaiting_delivery",
        "stale delivery",
    )?;
    ensure_api(
        r.get::<Option<Value>, _>("execution_proof").is_some(),
        "supervisor evidence required",
    )?;
    db::record_evidence(
        &mut tx.db,
        p.attempt,
        "validation",
        serde_json::to_value(&data.validation)?,
    )
    .await?;
    sqlx::query("UPDATE tasks SET accepted=$1,state='accepted',delivery_receipt=$2 WHERE id=$3")
        .bind(p.attempt)
        .bind(json!({"receipt":data.receipt,"validation":data.validation,"permit":data.permit}))
        .bind(r.get::<Uuid, _>("id"))
        .execute(&mut *tx.db)
        .await?;
    // The first SELECT can wait behind another holder of the task/job lock.
    // Acceptance and its charge must still be authorized after that wait.
    let accepted = sqlx::query("UPDATE attempts SET state='accepted' WHERE id=$1 AND state='awaiting_delivery' AND result_until>clock_timestamp()")
        .bind(p.attempt)
        .execute(&mut *tx.db)
        .await?;
    ensure_api(accepted.rows_affected() == 1, "delivery deadline elapsed")?;
    let manifest = serde_json::from_value(r.get("manifest"))?;
    let amount = crate::billing::settle(
        &mut tx.db,
        &manifest,
        &serde_json::from_value(r.get("receipt"))?,
        &a.signer,
    )
    .await?;
    db::event(
        &mut tx.db,
        "result.received",
        p.attempt,
        json!({"consumer":tenant,"charge":amount}),
    )
    .await?;
    let delivery_live: bool = sqlx::query_scalar("SELECT $1::timestamptz > clock_timestamp()")
        .bind(r.get::<UtcInstant, _>("result_until"))
        .fetch_one(&mut *tx.db)
        .await?;
    ensure_api(delivery_live, "delivery deadline elapsed")?;
    tx.commit().await?;
    tracing::info!(job = %manifest.job, task = %manifest.task, attempt = %p.attempt, transfer = %p.transfer, "result.received");
    Ok(Json(json!({"accepted":true})))
}

async fn consumer_address(
    State(a): State<App>,
    h: HeaderMap,
    Json(envelope): Json<Envelope>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = crate::api::user_tx(&a, &h, "consumer").await?;
    let candidate: Presence = serde_json::from_str(&envelope.payload)?;
    let signed: Presence = verify(
        &verifying(&candidate.address.id)?,
        "consumer-presence",
        &envelope,
    )?;
    let age = UtcInstant::now() - signed.at;
    ensure_api(
        signed.tenant == tenant && age >= Duration::seconds(-2) && age <= Duration::seconds(30),
        "invalid peer check-in",
    )?;
    let addr = signed.address;
    addr.validate()?;
    let current = serde_json::to_value(&addr)?;
    // Only register liveness for a peer already associated with an immutable input.
    let fresh=sqlx::query("INSERT INTO consumer_peer_health SELECT $1,$2,$3 WHERE EXISTS (SELECT FROM artifacts WHERE tenant=$1 AND peer->>'id'=$2) ON CONFLICT(tenant,peer) DO UPDATE SET last_seen=excluded.last_seen WHERE consumer_peer_health.last_seen<excluded.last_seen").bind(tenant).bind(&addr.id).bind(signed.at).execute(&mut *tx.db).await?;
    if fresh.rows_affected() == 1 {
        sqlx::query("UPDATE artifacts SET peer=$1 WHERE tenant=$2 AND peer->>'id'=$3 AND peer IS DISTINCT FROM $1").bind(current).bind(tenant).bind(addr.id).execute(&mut *tx.db).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"registered":true})))
}

pub(crate) struct ObservedTransfer {
    pub(crate) permit: Permit,
    first: bool,
    observed_at: UtcInstant,
}

impl ObservedTransfer {
    // Called after the authenticated write commits. A late first observation
    // remains available for audit, even though it cannot authorize work.
    pub(crate) fn timely(self) -> R<Permit> {
        let p = self.permit;
        let authorization = p.authorize(&p.source, &p.receiver, self.observed_at);
        if self.first {
            tracing::info!(attempt = %p.attempt, transfer = %p.transfer, timely = authorization.is_ok(), "peer.receipts_recorded");
        } else {
            tracing::debug!(attempt = %p.attempt, transfer = %p.transfer, "peer.receipts_replayed");
        }
        authorization?;
        Ok(p)
    }
}

pub(crate) async fn store_transfer(
    tx: &mut sqlx::PgConnection,
    a: &App,
    proof: &TransferProof,
    kind: Content,
    tenant: Uuid,
    attempt: Option<Uuid>,
) -> R<ObservedTransfer> {
    let p = proof.verify(&a.signer.verifying_key())?;
    ensure_api(
        p.content == kind && tenant == p.tenant && attempt.is_none_or(|id| id == p.attempt),
        "transfer scope mismatch",
    )?;
    let grant: Option<Value> = sqlx::query_scalar(
        "SELECT permit FROM transfer_grants WHERE id=$1 AND attempt=$2 FOR NO KEY UPDATE",
    )
    .bind(p.transfer)
    .bind(p.attempt)
    .fetch_optional(&mut *tx)
    .await?;
    ensure_api(
        grant == Some(serde_json::to_value(&proof.permit)?),
        "unknown grant",
    )?;
    let source = serde_json::to_value(&proof.source)?;
    let receiver = serde_json::to_value(&proof.receipt)?;
    let reported: Option<Value> =
        sqlx::query_scalar("SELECT proof FROM transfer_source_reports WHERE transfer=$1")
            .bind(p.transfer)
            .fetch_optional(&mut *tx)
            .await?;
    ensure_api(
        reported.as_ref().is_none_or(|v| v == &source),
        "conflicting source evidence",
    )?;
    let inserted = sqlx::query("INSERT INTO transfer_receipts(transfer,source_proof,receiver_proof) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
        .bind(p.transfer).bind(&source).bind(&receiver).execute(&mut *tx).await?;
    let observed_at = sqlx::query_scalar("SELECT observed_at FROM transfer_receipts WHERE transfer=$1 AND source_proof=$2 AND receiver_proof=$3")
        .bind(p.transfer).bind(source).bind(receiver).fetch_one(&mut *tx).await?;
    Ok(ObservedTransfer {
        permit: p,
        first: inserted.rows_affected() == 1,
        observed_at,
    })
}

pub(crate) async fn result_transfer(
    State(a): State<App>,
    h: HeaderMap,
    Json(proof): Json<TransferProof>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = crate::api::user_tx(&a, &h, "consumer").await?;
    let observation = store_transfer(
        &mut tx.db,
        &a,
        &proof,
        Content::EncryptedResult,
        tenant,
        None,
    )
    .await?;
    tx.commit().await?;
    let p = observation.timely()?;
    Ok(Json(json!({"recorded":p.transfer})))
}

// Per-attempt trace with keyset pagination for repeated artifact downloads.
#[derive(serde::Deserialize)]
pub(crate) struct Page {
    pub(crate) after: Option<Uuid>,
}
pub(crate) async fn evidence(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    axum::extract::Query(page): axum::extract::Query<Page>,
) -> R<Json<Value>> {
    let mut tx = a.pg.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    let (who, scope, expires) =
        crate::api::scoped_identity(&mut *tx, &h, &["consumer", "consumer_read", "audit"]).await?;
    let operator = scope == "audit";
    let summary: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'attempt',a.id,'task',t.id,'job',j.id,'node',n.id,'provider_account',n.owner_id,
            'execution_public',n.execution_key,'provider_last_seen',n.last_seen,
            'provider_revoked',n.revoked,'provider_draining',n.draining,
            'provider_grace_seconds',a.manifest->'recovery_s',
            'consumer_peer_last_seen',(SELECT c.last_seen FROM consumer_peer_health c
                JOIN artifacts i ON i.tenant=c.tenant AND i.peer->>'id'=c.peer
                WHERE i.tenant=j.tenant AND i.sha=a.manifest->'shard'->>'input_sha256'),
            'coordinator_time',clock_timestamp(),'lease_expires',a.expires,
            'reconnect_deadline',a.recover_until,'delivery_deadline',a.result_until,
            'provider_storage_started_at',a.result_storage_started_at,
            'assigned_at',a.manifest->'issued','result_available_at',a.result_available_at,
            'activity',compute_attempt_activity(a.id),
            'resources',a.manifest->'resources','cpu_usage_us',a.receipt->'cpu_us',
               'gpu_usage',a.receipt->'gpu',
                 'gpu_memory_failure',gpu_memory_failure_detail(a.id),
            'tariff',a.manifest->'quote','fence',a.fence,'started',a.started_at,
            'status',a.state,'hold',h.state,'charge',h.charged,'charge_base_units',h.charged::text,
            'asset',h.asset)
         FROM attempts a JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job
         JOIN nodes n ON n.id=a.node LEFT JOIN holds h ON h.attempt=a.id
         WHERE a.id=$1 AND ($3::bool OR j.tenant=$2 OR n.owner_id=$2)
           AND ($4::uuid IS NULL OR EXISTS (
                SELECT 1 FROM transfer_grants g WHERE g.id=$4 AND g.attempt=a.id))",
    )
    .bind(id)
    .bind(who)
    .bind(operator)
    .bind(page.after)
    .fetch_one(&mut *tx)
    .await?;
    let events: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('sequence',id,'at',created,'kind',kind,'details',data)
         FROM outbox WHERE entity=$1 ORDER BY id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let records: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(e) FROM attempt_evidence e WHERE attempt=$1 ORDER BY recorded_at",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let transfers: Vec<Value> = sqlx::query_scalar(
        "SELECT (to_jsonb(g) - 'result_request_sha') || jsonb_build_object(
            'confirmation',to_jsonb(r),'source_admission',to_jsonb(ad),
            'source_report',to_jsonb(s),'validation_failure',to_jsonb(v))
         FROM transfer_grants g LEFT JOIN transfer_grants cursor ON cursor.id=$2 AND cursor.attempt=$1
         LEFT JOIN transfer_admissions ad ON ad.transfer=g.id
         LEFT JOIN validation_rejections v ON v.transfer=g.id
         LEFT JOIN transfer_source_reports s ON s.transfer=g.id
         LEFT JOIN transfer_receipts r ON r.transfer=g.id
         WHERE g.attempt=$1 AND ($2::uuid IS NULL OR (g.issued_at,g.id)>(cursor.issued_at,cursor.id))
         ORDER BY g.issued_at,g.id LIMIT 101",
    )
    .bind(id)
    .bind(page.after)
    .fetch_all(&mut *tx)
    .await?;
    // Include the winning transfer on every page so a verifier can check it
    // even when pagination starts after its UUID.
    let accepted_delivery: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('permit',g.permit,'source',r.source_proof,'receipt',r.receiver_proof,'observed_at',r.observed_at)
         FROM tasks t JOIN transfer_grants g ON t.accepted=g.attempt AND g.permit=t.delivery_receipt->'permit'
         JOIN transfer_receipts r ON r.transfer=g.id WHERE t.accepted=$1",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let next = if transfers.len() > 100 {
        Some(transfers[99]["id"].clone())
    } else {
        None
    };
    if operator {
        db::event(&mut tx, "trace.viewed", who, json!({"attempt":id})).await?;
    }
    crate::api::check_deadline(&mut tx, expires, crate::api::Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"summary":summary,"events":events,"evidence":records,"accepted_delivery":accepted_delivery,"transfers":transfers.iter().take(100).collect::<Vec<_>>(),"next_after":next}),
    ))
}

pub(crate) async fn node_source(
    State(a): State<App>,
    Extension(peer): Extension<Peer>,
    Json(report): Json<SourceReport>,
) -> R<Json<SourceReportAck>> {
    let access = node(&a, peer).await?;
    let mut tx = a.pg.begin().await?;
    let result = store_source(&mut tx, &a, &report, None, Some(access.id)).await?;
    access.commit(tx).await?;
    Ok(result)
}
pub(crate) async fn consumer_source(
    State(a): State<App>,
    h: HeaderMap,
    Json(report): Json<SourceReport>,
) -> R<Json<SourceReportAck>> {
    let (mut tx, who) = crate::api::user_tx(&a, &h, "consumer").await?;
    let result = store_source(&mut tx.db, &a, &report, Some(who), None).await?;
    tx.commit().await?;
    Ok(result)
}
async fn store_source(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    a: &App,
    report: &SourceReport,
    tenant: Option<Uuid>,
    node: Option<Uuid>,
) -> R<Json<SourceReportAck>> {
    let p: Permit = verify(&a.signer.verifying_key(), "peer-read", &report.permit)?;
    let purpose = report.source.purpose.as_str();
    let admission = purpose == "peer-admitted";
    let table = if admission {
        let signed: Permit = verify(&verifying(&p.source)?, purpose, &report.source)?;
        ensure_api(p == signed, "source signature mismatch")?;
        "transfer_admissions"
    } else {
        p.verify_source(&report.source)?;
        "transfer_source_reports"
    };
    let stored: Option<Uuid> = sqlx::query_scalar(
        "SELECT g.id FROM transfer_grants g JOIN attempts a ON a.id=g.attempt
         JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job
         WHERE g.id=$1 AND g.permit=$2
           AND ((g.kind='input' AND j.tenant=$3) OR (g.kind='encrypted_result' AND a.node=$4))
         FOR NO KEY UPDATE OF g",
    )
    .bind(p.transfer)
    .bind(serde_json::to_value(&report.permit)?)
    .bind(tenant)
    .bind(node)
    .fetch_optional(&mut **tx)
    .await?;
    ensure_api(stored.is_some(), "source report scope mismatch")?;
    let proof = serde_json::to_value(&report.source)?;
    if !admission {
        let paired: Option<Value> =
            sqlx::query_scalar("SELECT source_proof FROM transfer_receipts WHERE transfer=$1")
                .bind(p.transfer)
                .fetch_optional(&mut **tx)
                .await?;
        ensure_api(
            paired.as_ref().is_none_or(|v| v == &proof),
            "conflicting source evidence",
        )?;
    }
    // Both table names above are constants.
    let inserted = sqlx::query(&format!(
        "INSERT INTO {table}(transfer,proof) VALUES($1,$2) ON CONFLICT DO NOTHING"
    ))
    .bind(p.transfer)
    .bind(&proof)
    .execute(&mut **tx)
    .await?;
    if inserted.rows_affected() == 0 {
        let matches: bool = sqlx::query_scalar(&format!(
            "SELECT EXISTS(SELECT FROM {table} WHERE transfer=$1 AND proof=$2)"
        ))
        .bind(p.transfer)
        .bind(&proof)
        .fetch_one(&mut **tx)
        .await?;
        ensure_api(matches, "stored source report differs")?;
    }
    Ok(Json(SourceReportAck {
        recorded: p.transfer,
        purpose: purpose.into(),
        signature: report.source.signature.clone(),
    }))
}

pub(crate) async fn rejection(
    State(a): State<App>,
    h: HeaderMap,
    Json(proof): Json<Envelope>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = crate::api::user_tx(&a, &h, "consumer").await?;
    let candidate: Rejection = serde_json::from_str(&proof.payload)?;
    let key:String=sqlx::query_scalar("SELECT i.peer->>'id' FROM transfer_grants g JOIN transfer_receipts r ON r.transfer=g.id JOIN attempts a ON a.id=g.attempt JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job JOIN artifacts i ON i.tenant=j.tenant AND i.sha=a.manifest->'shard'->>'input_sha256' WHERE g.kind='encrypted_result' AND g.id=$1 AND a.id=$2 AND j.tenant=$3 AND t.accepted IS NULL AND t.fence=a.fence FOR UPDATE OF t,a").bind(candidate.transfer).bind(candidate.attempt).bind(tenant).fetch_one(&mut *tx.db).await?;
    let rejected: Rejection = verify(&verifying(&key)?, "validation-rejected", &proof)?;
    let proof = serde_json::to_value(&proof)?;
    let inserted = sqlx::query(
        "INSERT INTO validation_rejections(transfer,proof) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(rejected.transfer)
    .bind(&proof)
    .execute(&mut *tx.db)
    .await?;
    if inserted.rows_affected() == 0 {
        let matches: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM validation_rejections WHERE transfer=$1 AND proof=$2)",
        )
        .bind(rejected.transfer)
        .bind(proof)
        .fetch_one(&mut *tx.db)
        .await?;
        ensure_api(matches, "stored validation rejection differs")?;
    }
    tx.commit().await?;
    Ok(Json(json!({"recorded":rejected.transfer})))
}

#[cfg(test)]
mod retention_tests {
    use super::*;
    use sqlx::Executor;

    #[tokio::test]
    #[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
    async fn batch_retention_checks_every_copy_in_the_exact_provider_and_tenant_scope()
    -> anyhow::Result<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let [
            provider,
            other_provider,
            tenant,
            other_tenant,
            job,
            occurrence,
            task,
        ] = std::array::from_fn(|_| Uuid::new_v4());
        let closed = digest(b"closed");
        let open = digest(b"open");
        sqlx::raw_sql(&format!(
            "INSERT INTO accounts(id,name) VALUES ('{tenant}','result-owner'),('{other_tenant}','other-tenant');
             INSERT INTO nodes(id,owner_id,fingerprint) VALUES
                ('{provider}','{tenant}','retention-worker'),
                ('{other_provider}','{other_tenant}','other-worker');
             INSERT INTO occurrences(id,scheduled_for,revision,status) VALUES ('{occurrence}',now(),1,'eligible');
             INSERT INTO jobs(id,tenant,occurrence,definition,deadline)
                VALUES ('{job}','{tenant}','{occurrence}','{{}}',now());
             INSERT INTO tasks(id,job,shard) VALUES ('{task}','{job}',0);
             INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until,receipt,result_until)
             SELECT gen_random_uuid(),worker,'{task}',fence,'{{}}','accepted',now(),now(),
                    jsonb_build_object('output_sha256',sha),now()+age
             FROM (VALUES ('{provider}'::uuid,1,'{closed}',interval '-1 hour'),
                          ('{provider}'::uuid,2,'{open}',interval '-1 hour'),
                          ('{provider}'::uuid,3,'{open}',interval '1 hour'),
                          ('{other_provider}'::uuid,4,'{closed}',interval '1 hour')
             ) AS copies(worker,fence,sha,age);"
        ))
        .execute(&app.pg)
        .await?;

        let key = |tenant, sha256| ResultRetentionKey { tenant, sha256 };
        let allowed = key(tenant, closed.clone());
        let keys = vec![
            allowed.clone(),
            key(other_tenant, closed.clone()),
            key(tenant, open.clone()),
            key(tenant, digest(b"unknown result")),
            allowed.clone(),
        ];
        let provider_peer = || Peer::fixture("retention-worker".into());
        let Json(result) = result_retention_batch(
            State(app.clone()),
            Extension(provider_peer()),
            Json(keys.clone()),
        )
        .await
        .expect("provider can check its cache");
        assert_eq!(result, std::slice::from_ref(&allowed));
        assert!(
            removable_results(&app, Peer::fixture("other-worker".into()), keys)
                .await
                .expect("other worker can check its cache")
                .is_empty()
        );
        let Json(legacy) = result_retention(
            State(app.clone()),
            Extension(provider_peer()),
            Path(closed),
            Query(RetentionQuery { tenant }),
        )
        .await
        .expect("legacy worker can check its cache");
        assert_eq!(legacy, json!({"removable": true}));
        assert!(
            removable_results(
                &app,
                provider_peer(),
                vec![allowed; RESULT_RETENTION_BATCH + 1]
            )
            .await
            .is_err()
        );

        app.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }
}
