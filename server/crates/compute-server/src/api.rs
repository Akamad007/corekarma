use crate::{App, db, pki};

use anyhow::Context;
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, patch, post, put},
};
use compute_protocol::{
    clock::UtcInstant,
    cpu::CpuBandwidth,
    crypto::{Envelope, verify},
    domain::*,
    schedule::{
        LocalStart, ScheduleOptions, ScheduleSearch, ScheduleStatus, ScheduleTimeCursor, Timing,
        UpcomingSchedule, UpcomingSchedulePage, UpcomingSchedulesQuery, upcoming,
    },
    usage::{USAGE_CSV_CONTENT_TYPE, UsageSearch},
    wire::*,
};

use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug)]
pub(crate) struct Error(anyhow::Error);
impl<E: Into<anyhow::Error>> From<E> for Error {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let id = crate::observability::request_id();
        let (status, code, reason) = if let Some(e) = self.0.downcast_ref::<Denial>() {
            (e.0, "authorization_or_validation_denied", e.1)
        } else if let Some(denial) = self.0.downcast_ref::<db::SubmissionDenial>() {
            tracing::debug!(reason=?denial, "submission admission refused");
            let code = match denial {
                db::SubmissionDenial::CreditRequired => "credit_required",
                db::SubmissionDenial::DispatchProfileUnavailable => "dispatch_profile_unavailable",
                _ => "admission_denied",
            };
            return (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error":denial.to_string(),"code":code,"request_id":id})),
            )
                .into_response();
        } else if self.0.is::<crate::console::SessionChanged>() {
            (
                StatusCode::CONFLICT,
                "console_session_changed",
                "This tab's sign-in session changed",
            )
        } else if let Some(conflict) = self.0.downcast_ref::<SubmissionIdConflict>() {
            (StatusCode::CONFLICT, conflict.code(), conflict.reason())
        } else if self.0.is::<SubmissionRecoveryConflict>() {
            (
                StatusCode::CONFLICT,
                "submission_recovery_conflict",
                "The pool could not match this request to its saved submission. Check the saved request before continuing.",
            )
        } else if let Some(conflict) = self.0.downcast_ref::<ScheduleConflict>() {
            (StatusCode::CONFLICT, conflict.code(), conflict.reason())
        } else if let Some(e) = self.0.downcast_ref::<sqlx::Error>() {
            match e {
                sqlx::Error::RowNotFound => (
                    StatusCode::NOT_FOUND,
                    "resource_unavailable",
                    "resource unavailable",
                ),
                sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_) => (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "database_unavailable",
                    "coordinator database unavailable",
                ),
                sqlx::Error::Database(db)
                    if db
                        .code()
                        .is_some_and(|s| matches!(s.as_ref(), "40P01" | "40001")) =>
                {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        "transaction_retry",
                        "retry the same request",
                    )
                }
                sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => (
                    StatusCode::CONFLICT,
                    "record_conflict",
                    "record conflicts with existing state",
                ),
                _ => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "database_error",
                    "coordinator database error",
                ),
            }
        } else {
            (
                StatusCode::BAD_REQUEST,
                "request_rejected",
                "request rejected",
            )
        };
        tracing::debug!(code, "request rejected");
        (
            status,
            Json(json!({"error":reason,"code":code,"request_id":id})),
        )
            .into_response()
    }
}
#[derive(Debug)]
pub(crate) struct Denial(pub(crate) StatusCode, pub(crate) &'static str);
impl std::fmt::Display for Denial {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.1)
    }
}
impl std::error::Error for Denial {}
pub(crate) type R<T> = Result<T, Error>;
#[derive(Clone)]
pub(crate) struct Peer(Option<Certificate>);

#[derive(Clone)]
struct Certificate {
    fingerprint: String,
    expires: UtcInstant,
    provider_id: Option<Uuid>,
}

impl Certificate {
    fn check_expiry(&self) -> Result<(), Denial> {
        if self.expires <= UtcInstant::now() {
            return Err(Denial(StatusCode::FORBIDDEN, "node certificate expired"));
        }
        Ok(())
    }
}

impl Peer {
    /// rustls authenticates the chain during the handshake. Preserve the same
    /// leaf's expiry so a request cannot outlive it on a persistent connection.
    pub(crate) fn from_tls(leaf: Option<&[u8]>) -> anyhow::Result<Self> {
        let Some(der) = leaf else {
            return Ok(Self(None));
        };
        let (remaining, cert) = x509_parser::parse_x509_certificate(der)
            .map_err(|_| anyhow::anyhow!("invalid peer certificate"))?;
        anyhow::ensure!(remaining.is_empty(), "trailing certificate bytes");
        let expires = UtcInstant::from_timestamp(cert.validity().not_after.timestamp(), 0)
            .ok_or_else(|| anyhow::anyhow!("invalid certificate expiry"))?;
        // Pool-issued node leaves carry the stable UUID as their sole common name.
        let mut names = cert.subject().iter_common_name();
        let provider_id = match (names.next(), names.next()) {
            (Some(name), None) => name.as_str().ok().and_then(|s| Uuid::parse_str(s).ok()),
            _ => None,
        };
        Ok(Self(Some(Certificate {
            fingerprint: digest(der),
            expires,
            provider_id,
        })))
    }

    pub(crate) fn fingerprint(&self) -> Option<&String> {
        self.0.as_ref().map(|cert| &cert.fingerprint)
    }

    pub(crate) fn provider_id(&self) -> Option<Uuid> {
        self.0.as_ref().and_then(|cert| cert.provider_id)
    }

    #[cfg(test)]
    pub(crate) fn fixture(fingerprint: String) -> Self {
        Self(Some(Certificate {
            fingerprint,
            expires: UtcInstant::now() + time::Duration::hours(1),
            provider_id: None,
        }))
    }

    fn certificate(self) -> anyhow::Result<Certificate> {
        self.0
            .ok_or_else(|| Denial(StatusCode::UNAUTHORIZED, "node certificate required").into())
    }
}

pub(crate) struct NodeAccess {
    pub(crate) id: Uuid,
    cert: Certificate,
    shutdown_only: bool,
}

impl NodeAccess {
    // Check under node and owner locks, after all potentially blocking writes.
    // A second statement gets a fresh snapshot if rotation held the node lock.
    pub(crate) async fn check(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    ) -> anyhow::Result<()> {
        let enabled = sqlx::query_scalar::<_,bool>(
            "SELECT NOT n.revoked AND (NOT a.disabled OR $2) FROM nodes n JOIN accounts a ON a.id=n.owner_id WHERE n.id=$1 FOR SHARE OF n,a"
        ).bind(self.id).bind(self.shutdown_only).fetch_one(&mut **tx).await?;
        let live = sqlx::query_scalar::<_,bool>(
            "SELECT $3 > clock_timestamp() AND (n.fingerprint=$2 OR EXISTS(SELECT FROM node_previous_certs p WHERE p.node=n.id AND p.fingerprint=$2 AND p.expires>clock_timestamp())) FROM nodes n WHERE n.id=$1"
        ).bind(self.id).bind(&self.cert.fingerprint).bind(self.cert.expires).fetch_one(&mut **tx).await?;
        if !enabled || !live {
            return Err(Denial(StatusCode::FORBIDDEN, "node credential unavailable").into());
        }
        Ok(())
    }

    pub(crate) async fn commit_before(
        &self,
        mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
        deadline: UtcInstant,
    ) -> anyhow::Result<()> {
        self.check(&mut tx).await?;
        check_deadline(&mut tx, deadline, Expiry::Work).await?;
        tx.commit().await?;
        Ok(())
    }
    pub(crate) async fn commit(
        &self,
        mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    ) -> anyhow::Result<()> {
        self.check(&mut tx).await?;
        tx.commit().await?;
        Ok(())
    }
}
pub(crate) fn single_header<'a>(h: &'a HeaderMap, name: &'static str) -> Option<&'a str> {
    let mut values = h.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

pub(crate) fn bearer(h: &HeaderMap) -> R<String> {
    let s = single_header(h, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| hash_ok(v))
        .ok_or(Denial(StatusCode::UNAUTHORIZED, "credential required"))?;
    Ok(digest(s.as_bytes()))
}
pub(crate) struct UserTx {
    pub(crate) db: sqlx::Transaction<'static, sqlx::Postgres>,
    expires: UtcInstant,
    pub(crate) can_manage: bool,
}

impl UserTx {
    // The initial lookup holds the token and account rows through commit.
    // Time can still advance while the request waits on another resource.
    pub(crate) async fn commit(mut self) -> anyhow::Result<()> {
        check_deadline(&mut self.db, self.expires, Expiry::Credential).await?;
        self.db.commit().await?;
        Ok(())
    }
}

pub(crate) enum Expiry {
    Work,
    Credential,
    Schedule,
}

pub(crate) async fn check_deadline(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    expires: UtcInstant,
    expiry: Expiry,
) -> anyhow::Result<()> {
    let live = sqlx::query_scalar::<_, bool>("SELECT $1>clock_timestamp()")
        .bind(expires)
        .fetch_one(&mut **tx)
        .await?;
    if !live {
        return Err(match expiry {
            Expiry::Work => Denial(StatusCode::CONFLICT, "work authorization expired"),
            Expiry::Credential => Denial(StatusCode::FORBIDDEN, "credential expired"),
            Expiry::Schedule => return Err(ScheduleConflict::Deadline.into()),
        }
        .into());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) async fn user(app: &App, h: &HeaderMap, scope: &str) -> R<Uuid> {
    Ok(scoped_user(&app.pg, h, scope).await?.0)
}

pub(crate) async fn user_tx(app: &App, h: &HeaderMap, scope: &str) -> R<(UserTx, Uuid)> {
    let mut db = app.pg.begin().await?;
    let (account, expires) = scoped_user(&mut *db, h, scope).await?;
    Ok((
        UserTx {
            db,
            expires,
            can_manage: scope == "consumer",
        },
        account,
    ))
}

pub(crate) async fn consumer_read_tx(app: &App, h: &HeaderMap) -> R<(UserTx, Uuid)> {
    let mut db = app.pg.begin().await?;
    let (account, scope, expires) =
        scoped_identity(&mut *db, h, crate::consumer_tokens::READ_SCOPES).await?;
    Ok((
        UserTx {
            db,
            expires,
            can_manage: scope == "consumer",
        },
        account,
    ))
}

// Only explicitly selected consumer handlers accept the console cookie.
pub(crate) async fn web_consumer(app: &App, h: &HeaderMap, mutation: bool) -> R<(UserTx, Uuid)> {
    web_consumer_access(app, h, mutation, mutation).await
}

async fn web_consumer_access(
    app: &App,
    h: &HeaderMap,
    require_origin: bool,
    require_write: bool,
) -> R<(UserTx, Uuid)> {
    if h.contains_key(axum::http::header::AUTHORIZATION) {
        return if require_write {
            user_tx(app, h, "consumer").await
        } else {
            consumer_read_tx(app, h).await
        };
    }
    if single_header(h, "sec-fetch-site") != Some("same-origin")
        || crate::console::browser_request(h, require_origin).is_err()
    {
        return Err(Denial(StatusCode::UNAUTHORIZED, "consumer credential required").into());
    }
    let key = crate::console::session_key(h)?.ok_or(Denial(
        StatusCode::UNAUTHORIZED,
        "consumer credential required",
    ))?;
    let mut db = app.pg.begin().await?;
    let (account, scope, expires) = crate::console::active_session(&mut db, &key)
        .await?
        .ok_or(Denial(StatusCode::UNAUTHORIZED, "consumer session expired"))?;
    if scope != "consumer" {
        return Err(Denial(StatusCode::FORBIDDEN, "consumer scope required").into());
    }
    Ok((
        UserTx {
            db,
            expires,
            can_manage: true,
        },
        account,
    ))
}

async fn scoped_user<'e>(
    db: impl sqlx::PgExecutor<'e>,
    h: &HeaderMap,
    scope: &str,
) -> R<(Uuid, UtcInstant)> {
    let (account, _, expires) = scoped_identity(db, h, &[scope]).await?;
    Ok((account, expires))
}

pub(crate) async fn scoped_identity<'e>(
    db: impl sqlx::PgExecutor<'e>,
    h: &HeaderMap,
    scopes: &[&str],
) -> R<(Uuid, String, UtcInstant)> {
    Ok(sqlx::query_as(
        "WITH owner AS MATERIALIZED (
             SELECT a.id,a.password_generation FROM accounts a JOIN tokens t ON t.account=a.id
             WHERE t.digest=$1 AND NOT a.disabled FOR SHARE OF a
         ), principal AS MATERIALIZED (
             SELECT a.id,t.scope,t.expires FROM owner a JOIN tokens t ON t.account=a.id
             WHERE t.digest=$1 AND t.scope=ANY($2) AND NOT t.consumed
               AND (t.password_generation IS NULL OR t.password_generation=a.password_generation)
             FOR SHARE OF t
         ) SELECT id,scope,expires FROM principal WHERE expires>clock_timestamp()",
    )
    .bind(bearer(h)?)
    .bind(scopes)
    .fetch_optional(db)
    .await?
    .ok_or(Denial(StatusCode::FORBIDDEN, "credential denied"))?)
}

pub(crate) async fn node(app: &App, peer: Peer) -> R<NodeAccess> {
    authenticated_node(&app.pg, peer, false).await
}

// Disabled owners can retrieve signed stop orders and confirm termination.
pub(crate) async fn authenticated_node(
    pg: &sqlx::PgPool,
    peer: Peer,
    shutdown_only: bool,
) -> R<NodeAccess> {
    let cert = peer.certificate()?;
    // Resolve the two indexed fingerprints before looking up node or account state.
    let id = sqlx::query_scalar(
        "SELECT n.id FROM (
           SELECT id FROM nodes WHERE fingerprint=$1
           UNION
           SELECT node FROM node_previous_certs WHERE fingerprint=$1 AND expires>clock_timestamp()
         ) credential JOIN nodes n USING(id) JOIN accounts a ON a.id=n.owner_id
         WHERE NOT n.revoked AND (NOT a.disabled OR $2) AND $3>clock_timestamp()",
    )
    .bind(&cert.fingerprint)
    .bind(shutdown_only)
    .bind(cert.expires)
    .fetch_optional(pg)
    .await?
    .ok_or(Denial(StatusCode::FORBIDDEN, "node credential unavailable"))?;
    Ok(NodeAccess {
        id,
        cert,
        shutdown_only,
    })
}
pub(crate) const NODE_LEASES: &str = "/v1/node/leases";
pub(crate) const NODE_HEARTBEAT: &str = "/v1/node/{id}/heartbeat";
pub(crate) const NODE_TERMINATED: &str = "/v1/node/{id}/terminated";
// A valid decoded CSR is under 8 KiB. Allow room for JSON escaping and framing.
const NODE_CREDENTIAL_BODY_LIMIT: usize = 64 * 1024;

pub fn routes(a: App) -> Router {
    Router::new()
        .merge(crate::console::routes())
        .merge(crate::batches::routes())
        .route("/ready", get(ready))
        .route("/metrics", get(crate::observability::metrics))
        .route("/v1/catalog", get(catalog).post(publish))
        .route("/v1/catalog/{name}/{version}/revoke", post(revoke))
        .route(
            "/v1/enroll",
            post(enroll).layer(DefaultBodyLimit::max(NODE_CREDENTIAL_BODY_LIMIT)),
        )
        .route("/v1/oidc/exchange", post(crate::oidc::exchange))
        .route(
            "/v1/node/rotate",
            post(rotate).layer(DefaultBodyLimit::max(NODE_CREDENTIAL_BODY_LIMIT)),
        )
        .merge(crate::peers::routes())
        .merge(crate::payments::routes())
        .route("/v1/jobs", post(submit_request).get(jobs))
        .route("/console/submission-recovery", get(web_submission_recovery))
        .route(
            "/console/submission-recovery/{id}/acknowledge",
            post(acknowledge_web_submission),
        )
        .route("/v1/submissions/{id}", get(submission_status))
        .route("/v1/submissions/{id}/withdraw", post(withdraw_submission))
        .route("/v1/jobs/history", get(job_history))
        .route("/v1/jobs/overview", get(job_overview))
        .route(
            "/v1/jobs/progress",
            post(job_progress).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/v1/quote", post(quote))
        .route("/v1/balances", get(balances))
        .route("/v1/capacity", get(account_capacity))
        .route("/v1/machines", get(crate::machines::list))
        .route(
            "/v1/machines/{id}/label",
            put(crate::machines::rename).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/v1/dispatch-profiles", get(dispatch_profiles))
        .route("/v1/pools", get(account_pools))
        .route("/v1/pools/fit", post(batch_pool_fit))
        .route("/v1/usage", get(usage))
        .route("/v1/usage/search", get(search_usage))
        .route("/v1/usage/export", get(export_usage))
        .route("/v1/jobs/{id}", get(status))
        .route(
            "/v1/jobs/{id}/label",
            put(rename_job).layer(DefaultBodyLimit::max(2048)),
        )
        .route("/v1/jobs/{id}/copy-quote", post(copy_quote))
        .route("/v1/jobs/{id}/copy", post(copy_job))
        .route("/v1/jobs/{id}/cancel", post(cancel))
        .route("/v1/schedules", get(schedules).post(schedule_request))
        .route("/v1/schedules/search", get(search_schedules))
        .route("/v1/schedules/upcoming", get(upcoming_schedules))
        .route(
            "/v1/schedules/resolve-time",
            post(resolve_schedule_time).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/v1/schedules/{id}/pause", post(pause))
        .route("/v1/schedules/{id}", get(history).put(edit_schedule))
        .route("/v1/schedules/{id}/definition", get(schedule_definition))
        .route(
            "/v1/schedules/{id}/timing",
            patch(edit_schedule_timing).layer(DefaultBodyLimit::max(2048)),
        )
        .route(
            "/v1/schedules/{id}/occurrences/{occurrence}",
            get(occurrence),
        )
        .route("/v1/schedules/{id}/resume", post(resume_schedule))
        .route(
            "/v1/node/poll",
            post(poll).layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            ADMISSION_CLOSED_ENDPOINT,
            post(admission_closed).layer(DefaultBodyLimit::max(256)),
        )
        .route(
            "/v1/node/capacity/challenge",
            post(crate::provider_capacity::challenge),
        )
        .route(
            compute_protocol::capacity::ENDPOINT,
            post(crate::provider_capacity::submit).layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(NODE_LEASES, get(leases))
        .route(NODE_HEARTBEAT, post(heartbeat))
        .route("/v1/node/{id}/start", post(start))
        .route("/v1/node/finish", post(finish))
        .route(NODE_TERMINATED, post(terminated))
        .route(
            "/v1/node/{id}/gpu-memory-failure",
            post(crate::gpu_memory::report).layer(DefaultBodyLimit::max(8192)),
        )
        .layer(DefaultBodyLimit::max(MAX_BLOB))
        .with_state(a)
}
async fn ready(State(a): State<App>) -> R<&'static str> {
    if !a.scheduler.ready() {
        return Err(Denial(StatusCode::SERVICE_UNAVAILABLE, "scheduler not ready").into());
    }
    if !matches!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            crate::readiness::require_writer(&a.pg)
        )
        .await,
        Ok(Ok(()))
    ) {
        return Err(Denial(StatusCode::SERVICE_UNAVAILABLE, "database not ready").into());
    }
    Ok("ready")
}
pub(crate) async fn enroll(
    State(a): State<App>,
    h: HeaderMap,
    Json(req): Json<Enroll>,
) -> R<Json<Identity>> {
    ensure_api(
        req.version == compute_protocol::PROTOCOL && req.csr.len() < 8192,
        "unsupported enrollment",
    )?;
    let token = bearer(&h)?;
    let mut tx = a.pg.begin().await?;
    let owner: Uuid = sqlx::query_scalar(
        "SELECT a.id FROM accounts a JOIN tokens t ON t.account=a.id WHERE t.digest=$1 AND t.scope='enroll' AND NOT a.disabled AND t.expires>clock_timestamp() FOR SHARE OF a",
    ).bind(&token).fetch_optional(&mut *tx).await?.ok_or(Denial(StatusCode::FORBIDDEN, "enrollment unavailable"))?;
    let request_sha256 = digest(req.csr.as_bytes());
    let expires: Option<UtcInstant> = sqlx::query_scalar("UPDATE tokens SET consumed=true WHERE digest=$1 AND account=$2 AND scope='enroll' AND NOT consumed AND expires>clock_timestamp() RETURNING expires")
        .bind(&token).bind(owner).fetch_optional(&mut *tx).await?;
    let Some(expires) = expires else {
        // A concurrent request may have committed while the UPDATE waited for its row lock.
        let (node, certificate, dispatch_public, expires) =
            sqlx::query_as::<_, (Uuid, String, String, UtcInstant)>(
                "SELECT n.id,r.certificate,r.dispatch_public,t.expires
                 FROM enrollment_receipts r
                 JOIN tokens t ON t.digest=r.token_digest
                 JOIN nodes n ON n.id=r.node_id
                 WHERE t.digest=$1 AND t.account=$2 AND t.scope='enroll'
                   AND t.consumed AND t.expires>clock_timestamp()
                   AND r.request_sha256=$3 AND n.owner_id=$2 AND NOT n.revoked
                   AND n.fingerprint=r.certificate_fingerprint
                 FOR SHARE OF t,n",
            )
            .bind(&token)
            .bind(owner)
            .bind(&request_sha256)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Denial(StatusCode::FORBIDDEN, "enrollment unavailable"))?;
        check_deadline(&mut tx, expires, Expiry::Credential).await?;
        tx.commit().await?;
        return Ok(Json(Identity {
            node,
            certificate,
            dispatch_public,
        }));
    };
    let id = Uuid::new_v4();
    let (certificate, fingerprint) = pki::issue(&a.dir, &req.csr, id)?;
    let dispatch_public = hex::encode(a.signer.verifying_key().to_bytes());
    sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint) VALUES($1,$2,$3)")
        .bind(id)
        .bind(owner)
        .bind(&fingerprint)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO enrollment_receipts
         (token_digest,request_sha256,node_id,certificate_fingerprint,certificate,dispatch_public)
         VALUES($1,$2,$3,$4,$5,$6)",
    )
    .bind(&token)
    .bind(&request_sha256)
    .bind(id)
    .bind(&fingerprint)
    .bind(&certificate)
    .bind(&dispatch_public)
    .execute(&mut *tx)
    .await?;
    db::event(&mut tx, "node.enrolled", id, json!({"owner":owner})).await?;
    check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(Identity {
        node: id,
        certificate,
        dispatch_public,
    }))
}
pub(crate) fn ensure_api(test: bool, msg: &'static str) -> R<()> {
    if test {
        Ok(())
    } else {
        Err(Denial(StatusCode::UNPROCESSABLE_ENTITY, msg).into())
    }
}
async fn catalog(State(a): State<App>, h: HeaderMap) -> R<Json<Vec<Value>>> {
    let (mut tx, _) = web_consumer(&a, &h, false).await?;
    let rows =
        sqlx::query_scalar("SELECT review FROM catalog WHERE NOT revoked ORDER BY name,version")
            .fetch_all(&mut *tx.db)
            .await?;
    tx.commit().await?;
    Ok(Json(rows))
}
async fn publish(State(a): State<App>, h: HeaderMap, Json(e): Json<Envelope>) -> R<Json<Value>> {
    let (mut tx, who) = user_tx(&a, &h, "catalog").await?;
    crate::catalog::publish(&a, &mut tx.db, who, e).await?;
    tx.commit().await?;
    Ok(Json(json!({"published":true})))
}
async fn revoke(
    State(a): State<App>,
    h: HeaderMap,
    Path((name, version)): Path<(String, i32)>,
) -> R<Json<Value>> {
    let (mut tx, who) = user_tx(&a, &h, "catalog").await?;
    let changed = crate::catalog::revoke(&mut tx.db, who, &name, version).await?;
    tx.commit().await?;
    Ok(Json(json!({"count":changed})))
}
fn request_id(h: &HeaderMap) -> R<Uuid> {
    single_header(h, "idempotency-key")
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| {
            Denial(
                StatusCode::BAD_REQUEST,
                "a UUID Idempotency-Key is required",
            )
            .into()
        })
}
pub(crate) const WITHDRAWN_SUBMISSION: &str = "withdrawn-v1";

fn submission_receipt(saved: Option<Value>) -> Value {
    match saved {
        Some(response) if response["withdrawn"] == true => json!({"state":"withdrawn"}),
        Some(response) if response["rejected"].is_string() => {
            match serde_json::from_value::<db::SubmissionDenial>(response["rejected"].clone()) {
                Ok(denial) => rejected_receipt(denial),
                Err(_) => json!({"state":"unconfirmed"}),
            }
        }
        Some(response) => {
            json!({"state":"accepted","job":response["job"],"schedule":response["schedule"]})
        }
        None => json!({"state":"unconfirmed"}),
    }
}

fn rejected_receipt(denial: db::SubmissionDenial) -> Value {
    json!({"state":"rejected","reason":denial,"message":denial.to_string()})
}

fn submission_response(response: Value, phase: SubmissionPhase) -> R<Json<Value>> {
    if let Some(rejected) = response.get("rejected") {
        let decision: db::SubmissionDenial = serde_json::from_value(rejected.clone())?;
        if phase == SubmissionPhase::Ordinary {
            return Err(decision.into());
        }
        return Ok(Json(rejected_receipt(decision)));
    }
    Ok(Json(response))
}

async fn saved_submission(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> R<Option<(String, Value)>> {
    Ok(sqlx::query_as(
        "SELECT request_hash,response FROM submissions WHERE tenant=$1 AND request_id=$2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?)
}

async fn submission_status(
    State(a): State<App>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    let receipt = submission_receipt(
        saved_submission(&mut tx.db, tenant, request)
            .await?
            .map(|(_, body)| body),
    );
    tx.commit().await?;
    Ok(Json(receipt))
}

async fn withdraw_submission(
    State(a): State<App>,
    h: HeaderMap,
    Path(request): Path<Uuid>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, true).await?;
    // Use the same tenant lock as admission before checking or creating this request ID.
    // Whichever transaction wins determines whether this request can ever create work.
    db::admission_limits(&mut tx.db, tenant).await?;
    let response =
        if let Some((_, response)) = saved_submission(&mut tx.db, tenant, request).await? {
            response
        } else {
            let response = json!({"withdrawn":true});
            record_submission(&mut tx.db, tenant, request, WITHDRAWN_SUBMISSION, &response).await?;
            db::event(
                &mut tx.db,
                "submission.withdrawn",
                request,
                json!({"actor":tenant}),
            )
            .await?;
            response
        };
    tx.commit().await?;
    Ok(Json(submission_receipt(Some(response))))
}

async fn submission_replay(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
    hash: &str,
) -> R<Option<Value>> {
    db::admission_limits(tx, tenant).await?;
    if let Some((old, response)) = saved_submission(tx, tenant, id).await? {
        if old == WITHDRAWN_SUBMISSION {
            return Err(SubmissionIdConflict::Withdrawn.into());
        }
        if old != hash {
            return Err(SubmissionIdConflict::DifferentContent.into());
        }
        return Ok(Some(response));
    }
    Ok(None)
}
#[derive(Debug)]
enum SubmissionIdConflict {
    DifferentContent,
    Withdrawn,
}

impl SubmissionIdConflict {
    fn code(&self) -> &'static str {
        match self {
            Self::DifferentContent => "submission_id_conflict",
            Self::Withdrawn => "submission_id_withdrawn",
        }
    }

    fn reason(&self) -> &'static str {
        match self {
            Self::DifferentContent => "This request ID was already used for different content",
            Self::Withdrawn => "This submission was withdrawn",
        }
    }
}

impl std::fmt::Display for SubmissionIdConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for SubmissionIdConflict {}

#[derive(Debug)]
struct SubmissionRecoveryConflict;

impl std::fmt::Display for SubmissionRecoveryConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("web submission does not match the saved request")
    }
}

impl std::error::Error for SubmissionRecoveryConflict {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubmissionPhase {
    Ordinary,
    Prepare,
    Commit,
    Tracked,
}

impl SubmissionPhase {
    fn from_headers(h: &HeaderMap) -> R<Self> {
        const HEADER: &str = "x-pool-submission-recovery";
        match single_header(h, HEADER) {
            None if !h.contains_key(HEADER) => Ok(Self::Ordinary),
            Some("prepare") => Ok(Self::Prepare),
            Some("commit") => Ok(Self::Commit),
            Some("tracked") => Ok(Self::Tracked),
            _ => Err(Denial(StatusCode::BAD_REQUEST, "invalid submission recovery phase").into()),
        }
    }
}

async fn saved_web_submission(
    db: &mut sqlx::PgConnection,
    tenant: Uuid,
) -> R<Option<(Uuid, String)>> {
    Ok(sqlx::query_as(
        "SELECT request_id,request_hash FROM web_submission_recovery WHERE tenant=$1",
    )
    .bind(tenant)
    .fetch_optional(db)
    .await?)
}

/// The admission lock serializes preparation, withdrawal, admission and acknowledgment.
/// A commit may create work only after a separate preparation committed.
async fn admit_submission(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    key: Uuid,
    hash: &str,
    phase: SubmissionPhase,
) -> R<Option<Value>> {
    if phase != SubmissionPhase::Ordinary && key.is_nil() {
        return Err(Denial(StatusCode::BAD_REQUEST, "request reference required").into());
    }
    let replay = submission_replay(tx, tenant, key, hash).await?;
    if matches!(phase, SubmissionPhase::Ordinary | SubmissionPhase::Tracked) || replay.is_some() {
        return Ok(replay);
    }

    match saved_web_submission(tx, tenant).await? {
        Some((id, stored)) if id == key && stored == hash => {}
        None if phase == SubmissionPhase::Prepare => {
            sqlx::query(
                "INSERT INTO web_submission_recovery(tenant,request_id,request_hash) VALUES($1,$2,$3)",
            )
            .bind(tenant)
            .bind(key)
            .bind(hash)
            .execute(&mut **tx)
            .await?;
        }
        _ => return Err(SubmissionRecoveryConflict.into()),
    }
    Ok((phase == SubmissionPhase::Prepare).then(|| json!({"prepared":true})))
}

async fn web_submission_recovery(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    let pending = saved_web_submission(&mut tx.db, tenant)
        .await?
        .map(|(id, _)| id);
    tx.commit().await?;
    Ok(Json(json!({"request_id":pending})))
}

async fn acknowledge_web_submission(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, true).await?;
    db::admission_limits(&mut tx.db, tenant).await?;
    if saved_web_submission(&mut tx.db, tenant)
        .await?
        .is_some_and(|(key, _)| key == id)
    {
        if saved_submission(&mut tx.db, tenant, id).await?.is_none() {
            return Err(Denial(
                StatusCode::CONFLICT,
                "The pool has not confirmed this request yet",
            )
            .into());
        }
        sqlx::query("DELETE FROM web_submission_recovery WHERE tenant=$1 AND request_id=$2")
            .bind(tenant)
            .bind(id)
            .execute(&mut *tx.db)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"acknowledged":true})))
}

async fn record_submission(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    id: Uuid,
    hash: &str,
    response: &Value,
) -> R<()> {
    sqlx::query("INSERT INTO submissions VALUES($1,$2,$3,$4)")
        .bind(tenant)
        .bind(id)
        .bind(hash)
        .bind(response)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
async fn execute_submission(
    mut tx: UserTx,
    tenant: Uuid,
    key: Uuid,
    hash: &str,
    phase: SubmissionPhase,
    create: impl for<'work> AsyncFnOnce(&'work mut sqlx::Transaction<'_, sqlx::Postgres>) -> R<Value>,
) -> R<Json<Value>> {
    // Preserve the account lock while rolling back any writes from failed admission.
    let mut work = sqlx::Acquire::begin(&mut tx.db).await?;
    let response = match create(&mut work).await {
        Ok(response) => {
            work.commit().await?;
            response
        }
        Err(error) => {
            let Some(denial) = error.0.downcast_ref::<db::SubmissionDenial>().copied() else {
                return Err(error);
            };
            if phase == SubmissionPhase::Ordinary {
                return Err(error);
            }
            work.rollback().await?;
            db::event(
                &mut tx.db,
                "submission.rejected",
                key,
                json!({"actor":tenant,"reason":denial}),
            )
            .await?;
            json!({"rejected":denial})
        }
    };
    record_submission(&mut tx.db, tenant, key, hash, &response).await?;
    tx.commit().await?;
    // Restrict log fields to coordinator-generated identifiers. Replays bypass creation.
    let id = |field: &str| {
        response[field]
            .as_str()
            .and_then(|v| v.parse::<Uuid>().ok())
    };
    if let Some(job) = id("job") {
        tracing::info!(%job, "job.created");
    } else if let Some(schedule) = id("schedule") {
        tracing::info!(%schedule, "schedule.created");
    } else if response.get("rejected").is_some() {
        tracing::info!("submission.rejected");
    }
    submission_response(response, phase)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedSubmission<T> {
    definition: T,
    label: String,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum SubmissionRequest<T> {
    Named(NamedSubmission<T>),
    Original(T),
}

impl<T> SubmissionRequest<T> {
    fn into_parts(self) -> R<(T, Option<String>)> {
        match self {
            Self::Original(definition) => Ok((definition, None)),
            Self::Named(NamedSubmission { definition, label }) => {
                ensure_api(
                    !label.chars().any(char::is_control)
                        && crate::batches::valid_label(label.trim()),
                    "Enter a job name of 1 to 64 characters without line breaks",
                )?;
                Ok((definition, Some(label.trim().to_owned())))
            }
        }
    }
}

fn submission_hash(
    kind: &str,
    definition: &impl serde::Serialize,
    label: Option<&str>,
) -> R<String> {
    let canonical = match label {
        Some(label) => serde_jcs::to_vec(&(kind, definition, label))?,
        None => serde_jcs::to_vec(&(kind, definition))?,
    };
    Ok(digest(&canonical))
}

#[cfg(test)]
pub(crate) async fn submit(
    state: State<App>,
    h: HeaderMap,
    Json(definition): Json<JobDef>,
) -> R<Json<Value>> {
    submit_request(state, h, Json(SubmissionRequest::Original(definition))).await
}

async fn submit_request(
    State(a): State<App>,
    h: HeaderMap,
    Json(request): Json<SubmissionRequest<JobDef>>,
) -> R<Json<Value>> {
    let (tx, tenant) = web_consumer(&a, &h, true).await?;
    let (definition, label) = request.into_parts()?;
    submit_job(
        &a,
        tx,
        tenant,
        request_id(&h)?,
        &definition,
        label.as_deref(),
        SubmissionPhase::from_headers(&h)?,
    )
    .await
}

async fn submit_job(
    app: &App,
    mut tx: UserTx,
    tenant: Uuid,
    key: Uuid,
    definition: &JobDef,
    label: Option<&str>,
    phase: SubmissionPhase,
) -> R<Json<Value>> {
    let hash = submission_hash("job", definition, label)?;
    if let Some(reply) = admit_submission(&mut tx.db, tenant, key, &hash, phase).await? {
        tx.commit().await?;
        return submission_response(reply, phase);
    }
    execute_submission(tx, tenant, key, &hash, phase, async |work| {
        let job = create_job(app, work, tenant, definition, label).await?;
        Ok(json!({"job":job}))
    })
    .await
}

async fn create_job(
    app: &App,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    definition: &JobDef,
    label: Option<&str>,
) -> R<Uuid> {
    db::approved(tx, app, tenant, definition).await?;
    db::require_dispatch(app, definition)?;
    db::inputs(tx, tenant, definition).await?;
    let id = db::materialize(
        tx,
        tenant,
        definition,
        None,
        UtcInstant::now(),
        1,
        "eligible",
    )
    .await?
    .ok_or_else(|| anyhow::anyhow!("immediate job was not created"))?;
    if let Some(label) = label {
        sqlx::query("UPDATE jobs SET label=$2 WHERE id=$1")
            .bind(id)
            .bind(label)
            .execute(&mut **tx)
            .await?;
    }
    Ok(id)
}

use compute_protocol::schedule::ScheduleDefinition as ScheduleRequest;

async fn future_schedule_preview(
    db: &mut sqlx::PgConnection,
    timing: &mut Timing,
    count: usize,
) -> R<(Vec<UtcInstant>, UtcInstant)> {
    if let Timing::Once { at } = timing {
        // PostgreSQL timestamps have microsecond resolution.
        *at = at.truncate_to_micros();
    }
    let now = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(db)
        .await?;
    let preview =
        upcoming(timing, now, count).map_err(|_| db::SubmissionDenial::ScheduleTimeUnavailable)?;
    let first = *preview
        .first()
        .ok_or(db::SubmissionDenial::ScheduleTimeUnavailable)?;
    Ok((preview, first))
}

#[cfg(test)]
pub(crate) async fn schedule(
    state: State<App>,
    h: HeaderMap,
    Json(definition): Json<ScheduleRequest>,
) -> R<Json<Value>> {
    schedule_request(state, h, Json(SubmissionRequest::Original(definition))).await
}

async fn schedule_request(
    State(a): State<App>,
    h: HeaderMap,
    Json(request): Json<SubmissionRequest<ScheduleRequest>>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, true).await?;
    let key = request_id(&h)?;
    let (mut s, label) = request.into_parts()?;
    let hash = submission_hash("schedule", &s, label.as_deref())?;
    let phase = SubmissionPhase::from_headers(&h)?;
    if let Some(reply) = admit_submission(&mut tx.db, tenant, key, &hash, phase).await? {
        tx.commit().await?;
        return submission_response(reply, phase);
    }
    execute_submission(tx, tenant, key, &hash, phase, async |work| {
        create_schedule(&a, work, tenant, &mut s, label.as_deref()).await
    })
    .await
}

async fn create_schedule(
    app: &App,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    tenant: Uuid,
    s: &mut ScheduleRequest,
    label: Option<&str>,
) -> R<Value> {
    use db::SubmissionDenial;
    s.options
        .validate()
        .map_err(|_| SubmissionDenial::InvalidScheduleOptions)?;
    if matches!(s.timing, Timing::Immediate) {
        return Err(SubmissionDenial::FutureTimingRequired.into());
    }
    let (_, limit) = db::admission_limits(tx, tenant).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM schedules WHERE tenant=$1")
        .bind(tenant)
        .fetch_one(&mut **tx)
        .await?;
    if count >= i64::from(limit) {
        return Err(SubmissionDenial::ScheduleLimit.into());
    }
    db::approved(tx, app, tenant, &s.job).await?;
    db::require_dispatch(app, &s.job)?;
    db::inputs(tx, tenant, &s.job).await?;
    let (preview, first) = future_schedule_preview(tx, &mut s.timing, 10).await?;
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO schedules(id,tenant,definition,timing,next_at,options,label) VALUES($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(id)
    .bind(tenant)
    .bind(serde_json::to_value(&s.job)?)
    .bind(serde_json::to_value(&s.timing)?)
    .bind(first)
    .bind(serde_json::to_value(&s.options)?)
    .bind(label)
    .execute(&mut **tx)
    .await?;
    db::event(tx, "schedule.created", id, json!({"next":first})).await?;
    check_deadline(tx, first, Expiry::Schedule).await?;
    Ok(json!({"schedule":id,"next":preview}))
}
pub(crate) async fn pause(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(guard): Query<ScheduleControlRevision>,
) -> R<Json<Value>> {
    change_schedule_state(&a, &h, id, true, guard).await
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AfterCursor {
    pub(crate) after: Option<Uuid>,
}

async fn resolve_schedule_time(
    State(a): State<App>,
    h: HeaderMap,
    Json(start): Json<LocalStart>,
) -> R<Json<Vec<String>>> {
    let (tx, _) = web_consumer(&a, &h, true).await?;
    let choices = start.candidates().map_err(|_| {
        Denial(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Choose a valid date, time and named time zone.",
        )
    })?;
    tx.commit().await?;
    Ok(Json(choices))
}

const SCHEDULES_PAGE_SIZE: usize = 100;

pub(crate) async fn schedules(
    State(a): State<App>,
    h: HeaderMap,
    Query(page): Query<AfterCursor>,
) -> R<Json<Vec<Value>>> {
    let query = ScheduleSearch {
        after: page.after,
        ..Default::default()
    };
    let rows = schedule_rows(&a, &h, query, SCHEDULES_PAGE_SIZE).await?;
    Ok(Json(rows.into_iter().map(|(_, row)| row).collect()))
}

#[derive(serde::Serialize)]
pub(crate) struct ScheduleSearchPage {
    schedules: Vec<Value>,
    next_after: Option<Uuid>,
}

pub(crate) async fn search_schedules(
    State(a): State<App>,
    h: HeaderMap,
    Query(query): Query<ScheduleSearch>,
) -> R<Json<ScheduleSearchPage>> {
    let mut rows = schedule_rows(&a, &h, query, SCHEDULES_PAGE_SIZE + 1).await?;
    let next_after = if rows.len() > SCHEDULES_PAGE_SIZE {
        rows.pop();
        rows.last().map(|(id, _)| *id)
    } else {
        None
    };
    Ok(Json(ScheduleSearchPage {
        schedules: rows.into_iter().map(|(_, row)| row).collect(),
        next_after,
    }))
}

fn schedule_search_text(q: Option<&str>) -> R<Option<&str>> {
    let search = q.map(str::trim).filter(|q| !q.is_empty());
    if search.is_some_and(|q| q.chars().count() > 128 || q.chars().any(char::is_control)) {
        return Err(Denial(
            StatusCode::BAD_REQUEST,
            "Enter up to 128 characters of search text",
        )
        .into());
    }
    Ok(search)
}

const SCHEDULE_SEARCH_MATCH: &str = "strpos(id::text, needle)>0
    OR strpos(lower(label), needle)>0
    OR strpos(lower(definition->>'template'), needle)>0
    OR strpos(CASE definition->>'template'
        WHEN 'line-stats' THEN 'text statistics'
        WHEN 'wav-flac' THEN 'wav to flac conversion'
        WHEN 'vector-add' THEN 'gpu vector addition'
        WHEN 'embeddings' THEN 'gpu text embeddings'
    END, needle)>0";

async fn schedule_rows(
    a: &App,
    h: &HeaderMap,
    query: ScheduleSearch,
    limit: usize,
) -> R<Vec<(Uuid, Value)>> {
    let (mut tx, tenant) = web_consumer(a, h, false).await?;
    let search = schedule_search_text(query.q.as_deref())?;
    if let Some(cursor) = query.after {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM schedules WHERE id=$1 AND tenant=$2")
            .bind(cursor)
            .bind(tenant)
            .fetch_one(&mut *tx.db)
            .await?;
    }
    let statement = format!(
        "SELECT id,jsonb_build_object('id',id,'label',label,'template',definition->>'template',
             'kind',timing->>'kind','timezone',timing->>'timezone',
             'next_at',next_at,'paused',paused,'revision',revision)
         FROM schedules CROSS JOIN (SELECT lower($3::text) AS needle) search
         WHERE tenant=$1 AND ($2::uuid IS NULL OR id>$2)
           AND (needle IS NULL OR {SCHEDULE_SEARCH_MATCH})
           AND CASE $4::text
             WHEN 'scheduled' THEN NOT paused AND next_at IS NOT NULL
             WHEN 'paused' THEN paused
             WHEN 'finished' THEN NOT paused AND next_at IS NULL
             ELSE TRUE
           END
         ORDER BY id LIMIT $5",
    );
    let rows = sqlx::query_as(&statement)
        .bind(tenant)
        .bind(query.after)
        .bind(search)
        .bind(query.status.map(ScheduleStatus::as_str))
        .bind(limit as i64)
        .fetch_all(&mut *tx.db)
        .await?;
    tx.commit().await?;
    Ok(rows)
}

pub(crate) async fn upcoming_schedules(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<UpcomingSchedulesQuery>,
) -> R<Json<UpcomingSchedulePage>> {
    let (mut tx, tenant) = web_consumer(&app, &headers, false).await?;
    let search = schedule_search_text(query.q.as_deref())?;
    let limit = usize::from(query.limit.unwrap_or(25));
    if !(1..=25).contains(&limit) {
        return Err(Denial(
            StatusCode::BAD_REQUEST,
            "Request 1 to 25 upcoming schedules",
        )
        .into());
    }
    match (query.after_time, query.after_id) {
        (Some(_), Some(id)) => {
            // Use the original time at the cursor even if the schedule has been edited.
            sqlx::query_scalar::<_, Uuid>("SELECT id FROM schedules WHERE id=$1 AND tenant=$2")
                .bind(id)
                .bind(tenant)
                .fetch_one(&mut *tx.db)
                .await?;
        }
        (None, None) => {}
        _ => {
            return Err(Denial(
                StatusCode::BAD_REQUEST,
                "Supply both parts of the schedule cursor",
            )
            .into());
        }
    }
    let statement = format!(
        "WITH matching AS NOT MATERIALIZED (
           SELECT id,label,definition->>'template' AS template,timing->>'kind' AS kind,
                  timing->>'timezone' AS timezone,next_at
           FROM schedules CROSS JOIN (SELECT lower($2::text) AS needle) search
           WHERE tenant=$1 AND NOT paused AND next_at IS NOT NULL
             AND (needle IS NULL OR {SCHEDULE_SEARCH_MATCH})
         ), upcoming AS (
           SELECT * FROM matching WHERE next_at>statement_timestamp()
             AND ($3::timestamptz IS NULL OR (next_at,id)>($3,$4::uuid))
           ORDER BY next_at,id LIMIT $5
         )
         SELECT ARRAY(SELECT to_jsonb(upcoming) FROM upcoming ORDER BY next_at,id),
                (SELECT count(*) FROM matching WHERE next_at<=statement_timestamp()),
                statement_timestamp()",
    );
    let (rows, due_count, checked_at): (Vec<sqlx::types::Json<UpcomingSchedule>>, i64, UtcInstant) =
        sqlx::query_as(&statement)
            .bind(tenant)
            .bind(search)
            .bind(query.after_time)
            .bind(query.after_id)
            .bind((limit + 1) as i64)
            .fetch_one(&mut *tx.db)
            .await?;
    let next_after = (rows.len() > limit).then(|| {
        let row = &rows[limit - 1].0;
        ScheduleTimeCursor {
            time: row.next_at,
            id: row.id,
        }
    });
    tx.commit().await?;
    Ok(Json(UpcomingSchedulePage {
        schedules: rows.into_iter().take(limit).map(|row| row.0).collect(),
        next_after,
        due_count,
        checked_at,
    }))
}

pub(crate) async fn schedule_definition(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    let row = sqlx::query_scalar(
        "SELECT jsonb_build_object('id',id,'label',label,'job',definition,'timing',timing,'options',options,
          'budget_base_units',definition#>>'{quote,budget}',
             'revision',revision,'control_revision',control_revision::text,'paused',paused,'next_at',next_at)
         FROM schedules WHERE id=$1 AND tenant=$2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx.db)
    .await?;
    tx.commit().await?;
    Ok(Json(row))
}

pub(crate) async fn history(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(page): Query<AfterCursor>,
) -> R<Json<Vec<Value>>> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    let before: Option<UtcInstant> =
        if let Some(cursor) = page.after {
            Some(sqlx::query_scalar(
            "SELECT o.scheduled_for FROM occurrences o JOIN schedules s ON s.id=o.schedule_id
             WHERE s.id=$1 AND s.tenant=$2 AND o.id=$3",
        )
        .bind(id)
        .bind(tenant)
        .bind(cursor)
        .fetch_one(&mut *tx.db)
        .await?)
        } else {
            None
        };
    // Project only small fields. Converting the occurrence row to JSON would
    // load a full job definition for every result, even for skipped runs.
    let rows = sqlx::query_scalar(
        "SELECT jsonb_build_object(
             'id',o.id,'schedule_id',o.schedule_id,'scheduled_for',o.scheduled_for,
           'revision',o.revision,'status',o.status,'job',j.id,'timing_snapshot',o.timing_snapshot,
           'utc_offset_seconds',o.utc_offset_seconds
         )
         FROM occurrences o JOIN schedules s ON s.id=o.schedule_id
         LEFT JOIN jobs j ON j.occurrence=o.id AND j.tenant=s.tenant
         WHERE s.id=$1 AND s.tenant=$2
           AND o.scheduled_for<COALESCE($3,'infinity'::timestamptz)
         ORDER BY o.scheduled_for DESC LIMIT 100",
    )
    .bind(id)
    .bind(tenant)
    .bind(before)
    .fetch_all(&mut *tx.db)
    .await?;
    tx.commit().await?;
    Ok(Json(rows))
}

pub(crate) async fn occurrence(
    State(a): State<App>,
    h: HeaderMap,
    Path((id, occurrence)): Path<(Uuid, Uuid)>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    let row = sqlx::query_scalar(
        "SELECT to_jsonb(o) || jsonb_build_object('job',j.id)
         FROM occurrences o JOIN schedules s ON s.id=o.schedule_id
         LEFT JOIN jobs j ON j.occurrence=o.id AND j.tenant=s.tenant
         WHERE s.id=$1 AND s.tenant=$2 AND o.id=$3",
    )
    .bind(id)
    .bind(tenant)
    .bind(occurrence)
    .fetch_one(&mut *tx.db)
    .await?;
    tx.commit().await?;
    Ok(Json(row))
}
async fn owned_job(tx: &mut UserTx, tenant: Uuid, id: Uuid) -> R<JobDef> {
    let definition: sqlx::types::Json<JobDef> =
        sqlx::query_scalar("SELECT definition FROM jobs WHERE id=$1 AND tenant=$2")
            .bind(id)
            .bind(tenant)
            .fetch_optional(&mut *tx.db)
            .await?
            .ok_or(Denial(StatusCode::NOT_FOUND, "job unavailable"))?;
    check_deadline(&mut tx.db, tx.expires, Expiry::Credential).await?;
    Ok(definition.0)
}

async fn copy_definition(
    tx: &mut UserTx,
    tenant: Uuid,
    id: Uuid,
    options: JobCopyOptions,
) -> R<(JobDef, Option<Vec<i32>>)> {
    let mut definition = owned_job(tx, tenant, id).await?;
    if options.selection == JobCopySelection::All {
        return Ok((definition, None));
    }
    let (closed, missed): (bool, Vec<i32>) = sqlx::query_as(
        "SELECT
            NOT j.cancelled
            AND NOT EXISTS (
                SELECT 1 FROM tasks t WHERE t.job=j.id
                AND t.state NOT IN ('accepted','expired','failed','completed_uncollected','cancelled','terminated')
            )
            AND NOT EXISTS (
                SELECT 1 FROM tasks t JOIN attempts a ON a.task=t.id
                WHERE t.job=j.id AND a.state IN ('leased','started','cancel_requested','termination_unconfirmed')
            ),
            ARRAY(SELECT t.shard FROM tasks t WHERE t.job=j.id
                AND t.state IN ('expired','failed','completed_uncollected') ORDER BY t.shard)
         FROM jobs j WHERE j.id=$1 AND j.tenant=$2",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx.db)
    .await?;
    if !closed {
        return Err(Denial(
            StatusCode::CONFLICT,
            "This action needs a finished, uncancelled job with no outstanding stop confirmations.",
        )
        .into());
    }
    if missed.is_empty() {
        return Err(Denial(
            StatusCode::CONFLICT,
            "No failed or missed tasks to run again.",
        )
        .into());
    }
    let selected = missed
        .iter()
        .map(|&index| {
            usize::try_from(index)
                .ok()
                .and_then(|index| definition.tasks.get(index).cloned())
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| anyhow::anyhow!("task index outside original job definition"))?;
    definition.concurrency = definition.concurrency.min(selected.len().try_into()?);
    definition.tasks = selected;
    Ok((definition, Some(missed)))
}

pub(crate) async fn copy_job(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(options): Query<JobCopyOptions>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&app, &headers, true).await?;
    let key = match request_id(&headers) {
        Ok(key) => key,
        Err(error) => {
            owned_job(&mut tx, tenant, id).await?;
            return Err(error);
        }
    };
    let phase = SubmissionPhase::Ordinary;
    let hash = submission_hash("job-copy", &(id, options.selection), None)?;
    if let Some(reply) = admit_submission(&mut tx.db, tenant, key, &hash, phase).await? {
        tx.commit().await?;
        return submission_response(reply, phase);
    }
    let (definition, source_shards) = copy_definition(&mut tx, tenant, id, options).await?;
    execute_submission(tx, tenant, key, &hash, phase, async |work| {
        let job = create_job(&app, work, tenant, &definition, None).await?;
        sqlx::query("INSERT INTO job_copy_sources(job,source_job,source_shards) VALUES($1,$2,$3)")
            .bind(job)
            .bind(id)
            .bind(source_shards)
            .execute(&mut **work)
            .await?;
        Ok(json!({"job":job,"source_job":id,"selection":options.selection}))
    })
    .await
}

pub(crate) async fn copy_quote(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(options): Query<JobCopyOptions>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer_access(&app, &headers, true, false).await?;
    let (definition, source_shards) = copy_definition(&mut tx, tenant, id, options).await?;
    let source_tasks_preview: Vec<i32> = source_shards
        .iter()
        .flatten()
        .take(12)
        .map(|index| index + 1)
        .collect();
    let (maximum, wallet, _) = price(&app, &mut tx, tenant, &definition).await?;
    check_deadline(&mut tx.db, tx.expires, Expiry::Credential).await?;
    tx.commit().await?;
    let quote = &definition.quote;
    let funding = quote_funding(&app, quote, maximum.total, wallet.as_ref());
    Ok(Json(json!({
        "template":definition.template,"template_version":definition.template_version,
        "pool":definition.pool,"tasks":definition.tasks.len(),"concurrency":definition.concurrency,
        "selection":options.selection,"source_tasks_preview":source_tasks_preview,
        "tariff":definition.quote,
        "minimum_job_base_units": if quote.uses_credit_floor() { "1000000" } else { "0" },
        "maximum_per_run_base_units":definition.run_maximum()?.to_string(),
        "retry_board_pricing":quote.gpu_overflow.as_ref().map(|terms| terms.retry_board_pricing()),
        "resources":definition.resources,"isolation":definition.isolation,
        "timeout_s":definition.timeout_s,"retries":definition.retries,
        "asset":quote.asset,"meter":quote.meter,
        "budget":quote.budget.to_string(),"maximum_per_attempt":maximum.total.to_string(),
        "dispatch_profile_qualified":crate::dispatch_profiles::qualified(&app, &definition),
        "available_wallet_base_units":funding.available.map(|amount| amount.to_string()),
        "spending_allowances":funding.allowances,
        "funding_blockers":funding.blockers,
        "affordable_first_attempt":funding.blockers.is_empty()
    })))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct JobLabel {
    label: Value,
}

async fn rename_job(
    State(app): State<App>,
    headers: HeaderMap,
    Path(job): Path<Uuid>,
    Json(body): Json<JobLabel>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&app, &headers, true).await?;
    let label = match &body.label {
        Value::Null => None,
        Value::String(label) if crate::batches::valid_label(label) => Some(label.as_str()),
        _ => return Err(Denial(
            StatusCode::UNPROCESSABLE_ENTITY,
            "use a job name of 1 to 64 characters without control characters, or null to reset it",
        )
        .into()),
    };
    let previous: Option<String> =
        sqlx::query_scalar("SELECT label FROM jobs WHERE id=$1 AND tenant=$2 FOR UPDATE")
            .bind(job)
            .bind(tenant)
            .fetch_optional(&mut *tx.db)
            .await?
            .ok_or(Denial(StatusCode::NOT_FOUND, "job not found"))?;
    if previous.as_deref() != label {
        sqlx::query("UPDATE jobs SET label=$3 WHERE id=$1 AND tenant=$2")
            .bind(job)
            .bind(tenant)
            .bind(label)
            .execute(&mut *tx.db)
            .await?;
        db::event(
            &mut tx.db,
            "job.name_updated",
            job,
            json!({"actor":tenant,"custom_name":label.is_some()}),
        )
        .await?;
    }
    let name: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object('label',label,'custom_label',custom_label)
         FROM consumer_job_names WHERE job=$1 AND tenant=$2",
    )
    .bind(job)
    .bind(tenant)
    .fetch_one(&mut *tx.db)
    .await?;
    tx.commit().await?;
    Ok(Json(name))
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JobTasksQuery {
    pub(crate) after: Option<Uuid>,
    pub(crate) task_number: Option<i32>,
    #[serde(default)]
    pub(crate) ready_only: bool,
    #[serde(default)]
    pub(crate) needs_attention: bool,
}

pub(crate) async fn status(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(page): Query<JobTasksQuery>,
) -> R<Json<Value>> {
    const PAGE_SIZE: usize = 100;
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    ensure_api(
        !(page.ready_only && page.needs_attention),
        "choose one task filter",
    )?;
    let shard = if let Some(number) = page.task_number {
        ensure_api(
            (1..=10_000).contains(&number)
                && page.after.is_none()
                && !page.ready_only
                && !page.needs_attention,
            "use a task number from 1 to 10000 without other task filters or a cursor",
        )?;
        Some(number - 1)
    } else {
        None
    };
    let (mut detail, mut rows): (Value, Vec<Value>) =
        sqlx::query_as(include_str!("job_status.sql"))
            .bind(id)
            .bind(tenant)
            .bind(page.after)
            .bind((PAGE_SIZE + 1) as i64)
            .bind(page.ready_only)
            .bind(page.needs_attention)
            .bind(shard)
            .bind(tx.can_manage)
            .fetch_one(&mut *tx.db)
            .await?;
    if detail["task_states"]["queued"].as_u64().unwrap_or(0) > 0
        && detail["cancelled"].as_bool() == Some(false)
        && detail["definition"]["quote"]["asset"].as_str() == Some("owner")
        && let Some(pool) = detail["definition"]["pool"].as_str()
        && let Some(observed_at) =
            crate::account_capacity::owned_runtime_outage(&mut tx.db, tenant, pool).await?
    {
        detail["queue_capacity"] = json!({
            "status":"owned_runtime_unavailable",
            "observed_at":observed_at,
        });
    }
    let next_after = if rows.len() > PAGE_SIZE {
        rows.truncate(PAGE_SIZE);
        rows.last().map(|row| row["task"].clone())
    } else {
        None
    };
    tx.commit().await?;
    Ok(Json(
        json!({"job":id,"detail":detail,"tasks":rows,"next_after":next_after}),
    ))
}
pub(crate) async fn cancel(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, true).await?;
    let already_requested: bool =
        sqlx::query_scalar("SELECT cancelled FROM jobs WHERE id=$1 AND tenant=$2 FOR UPDATE")
            .bind(id)
            .bind(tenant)
            .fetch_one(&mut *tx.db)
            .await?;
    if already_requested {
        tx.commit().await?;
        return Ok(Json(
            json!({"cancel_requested":true,"outcome":"already_requested"}),
        ));
    }
    // Hold at least one eligible task through commit. A concurrent deadline reaper may close it.
    let eligible: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tasks WHERE job=$1 AND state IN ('queued','leased','awaiting_delivery')
         ORDER BY shard LIMIT 1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx.db)
    .await?;
    if eligible.is_none() {
        tx.commit().await?;
        return Ok(Json(
            json!({"cancel_requested":false,"outcome":"nothing_to_cancel"}),
        ));
    }
    sqlx::query("UPDATE jobs SET cancelled=true WHERE id=$1 AND tenant=$2")
        .bind(id)
        .bind(tenant)
        .execute(&mut *tx.db)
        .await?;
    sqlx::query("UPDATE tasks SET state='cancelled' WHERE job=$1 AND state='queued'")
        .bind(id)
        .execute(&mut *tx.db)
        .await?;
    sqlx::query("UPDATE attempts SET state='cancel_requested' WHERE task IN(SELECT id FROM tasks WHERE job=$1) AND state IN ('leased','started')").bind(id).execute(&mut *tx.db).await?;
    sqlx::query("UPDATE attempts a SET state='terminated' FROM tasks t WHERE t.job=$1 AND a.task=t.id AND a.fence=t.fence AND a.state='awaiting_delivery' AND t.accepted IS NULL").bind(id).execute(&mut *tx.db).await?;
    sqlx::query("UPDATE tasks SET state='cancelled',output_sha=NULL,fence=fence+1 WHERE job=$1 AND state='awaiting_delivery' AND accepted IS NULL").bind(id).execute(&mut *tx.db).await?;
    db::event(&mut tx.db, "job.cancel_requested", id, json!({})).await?;
    tx.commit().await?;
    tracing::info!(job = %id, "job.cancel_requested");
    Ok(Json(json!({"cancel_requested":true,"outcome":"requested"})))
}
#[derive(serde::Deserialize)]
struct PollQuery {
    admission_block: Option<AdmissionBlock>,
}

async fn poll(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Query(query): Query<PollQuery>,
    Json(req): Json<Poll>,
) -> R<Json<Option<Dispatch>>> {
    let id = node(&a, p).await?;
    ensure_api(
        query.admission_block.is_none() || req.policy.paused,
        "admission block requires a paused report",
    )?;
    Ok(Json(db::claim(&a, &id, req, query.admission_block).await?))
}

async fn admission_closed(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Json(report): Json<AdmissionClosed>,
) -> R<Json<Value>> {
    let access = node(&a, p).await?;
    ensure_api(
        report.protocol == compute_protocol::PROTOCOL,
        "protocol unsupported",
    )?;
    if !db::close_admission(&a, &access, report.block).await? {
        return Err(Denial(StatusCode::CONFLICT, "machine status changed, retry").into());
    }
    Ok(Json(json!({"recorded":true})))
}

pub(crate) async fn start(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Path(id): Path<Uuid>,
    Json(proof): Json<compute_protocol::peer::TransferProof>,
) -> R<Json<Value>> {
    let n = node(&a, p).await?;
    let m = db::authorized_attempt(&a, &n, id, false).await?;
    let mut tx = a.pg.begin().await?;
    let observation = crate::peers::store_transfer(
        &mut tx,
        &a,
        &proof,
        compute_protocol::peer::Content::Input,
        m.tenant,
        Some(id),
    )
    .await?;
    let transfer = &observation.permit;
    ensure_api(
        transfer.fence == m.fence
            && transfer.sha256 == m.shard.input_sha256
            && transfer.result_recipient == m.result_recipient,
        "input evidence mismatch",
    )?;
    if !cfg!(test) {
        let uploaded: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM transfer_source_reports WHERE transfer=$1 AND proof=$2)",
        )
        .bind(transfer.transfer)
        .bind(serde_json::to_value(&proof.source)?)
        .fetch_one(&mut *tx)
        .await?;
        ensure_api(
            transfer.source == hex::encode(a.signer.verifying_key().to_bytes()) && uploaded,
            "input must be delivered by the coordinator",
        )?;
    }
    n.commit(tx).await?;
    observation.timely()?;
    let m = db::authorized_attempt(&a, &n, id, true).await?;
    let hash = digest(&serde_jcs::to_vec(&m)?);
    Ok(Json(serde_json::to_value(compute_protocol::crypto::sign(
        &a.signer,
        "start",
        &(m.attempt, m.fence, hash),
    )?)?))
}
fn result_storage_time(headers: &HeaderMap, observed: UtcInstant) -> R<Option<UtcInstant>> {
    let values = headers.get_all(compute_protocol::wire::RESULT_STORED_AT_HEADER);
    let mut values = values.iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    ensure_api(values.next().is_none(), "duplicate result storage time")?;
    let value = value.to_str().context("invalid result storage time")?;
    let millis: i64 = value.parse().context("invalid result storage time")?;
    ensure_api(
        millis >= 0 && millis.to_string() == value,
        "invalid result storage time",
    )?;
    let time = UtcInstant::from_timestamp_millis(millis)
        .context("invalid result storage time")?
        .min(observed);
    Ok(Some(time))
}

pub(crate) async fn finish(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    headers: HeaderMap,
    Json(proof): Json<Envelope>,
) -> R<Json<Value>> {
    let access = node(&a, p).await?;
    let node = access.id;
    let mut tx = a.pg.begin().await?;
    // Match suspension's owner-before-attempt lock order. Commit rechecks expiry.
    access.check(&mut tx).await?;
    let public: String = sqlx::query_scalar("SELECT execution_key FROM nodes WHERE id=$1 AND NOT revoked AND execution_key IS NOT NULL FOR SHARE")
        .bind(node).fetch_one(&mut *tx).await?;
    let lost = proof.purpose == RESULT_LOSS_PURPOSE;
    let purpose = if lost {
        RESULT_LOSS_PURPOSE
    } else {
        "supervisor-execution-v1"
    };
    let record: ExecutionRecord = verify(
        &compute_protocol::crypto::verifying(&public)?,
        purpose,
        &proof,
    )?;
    let f = record.finish;
    let r=sqlx::query("SELECT a.*, clock_timestamp() AS observed_at, t.accepted,t.fence AS current_fence,j.cancelled FROM attempts a JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job WHERE a.id=$1 AND a.node=$2 FOR UPDATE OF a,t,j").bind(f.attempt).bind(node).fetch_one(&mut *tx).await?;
    let m: Manifest = serde_json::from_value(r.get("manifest"))?;
    ensure_api(
        m.node == node
            && m.attempt == f.attempt
            && m.fence == f.fence
            && record.manifest_sha256 == digest(&serde_jcs::to_vec(&m)?),
        "execution proof scope mismatch",
    )?;
    let state: &str = r.try_get("state")?;
    if r.get::<i64, _>("current_fence") != f.fence
        || matches!(
            state,
            "terminated" | "termination_unconfirmed" | "recovering" | "cancel_requested"
        )
    {
        // The authenticated, fenced provider can discard its journal without
        // replacing the winner or leaving the old host occupied forever.
        access.check(&mut tx).await?;
        tracing::debug!(attempt = %m.attempt, fence = m.fence, "result.fenced");
        return Ok(Json(
            json!({"available":false,"accepted":false,"fenced":true}),
        ));
    }
    ensure_api(f.validate_gpu(&m).is_ok(), "invalid GPU receipt")?;
    if let Some(gpu) = &f.gpu {
        // The signed manifest bounds the entire measurement. Also compare the
        // supervisor clock with the server's actual launch and receipt times.
        const SKEW_MS: i64 = 2_000;
        let launch: UtcInstant = r.try_get("started_at")?;
        let received: UtcInstant = r.get("observed_at");
        ensure_api(
            gpu.started_ms >= launch.timestamp_millis() - SKEW_MS
                && gpu.started_ms + gpu.allocated_us / 1000
                    <= received.timestamp_millis() + SKEW_MS
                && elapsed_microseconds(received - launch).is_some_and(|us| us >= gpu.allocated_us),
            "GPU timing outside attempt",
        )?;
    }
    let stored: Option<Value> = r.get("receipt");
    let value = serde_json::to_value(&f)?;
    if lost {
        ensure_api(
            stored.as_ref().is_none_or(|receipt| *receipt == value)
                && hash_ok(&f.output_sha256)
                && f.output_bytes > 0
                && f.output_bytes <= m.max_output_bytes
                && f.cpu_us >= 0
                && f.cgroup == workload_name(m.node, m.attempt),
            "invalid result loss proof",
        )?;
        let change = close_lost_result(&mut tx, &m, state, &proof).await?;
        access.commit(tx).await?;
        if let Some(next) = change {
            crate::observability::attempt("result.lost", &m, next);
        }
        return Ok(Json(
            json!({"available":false,"accepted":state == "accepted"}),
        ));
    }
    let observed: UtcInstant = r.get("observed_at");
    if let Some(previous) = stored {
        ensure_api(
            previous == value
                && r.get::<i64, _>("current_fence") == f.fence
                && matches!(
                    state,
                    "awaiting_delivery" | "accepted" | "completed_uncollected"
                ),
            "completion conflicts with accepted receipt",
        )?;
        access.check(&mut tx).await?;
        if state != "completed_uncollected"
            && let Some(stored_at) = result_storage_time(&headers, observed)?
        {
            // Recovery can discover an older copy. Reporting it can only shorten pickup.
            sqlx::query(
                "UPDATE attempts SET result_storage_started_at=$2,
                    result_until=LEAST(result_until,$2::timestamptz+interval '72 hours')
                 WHERE id=$1 AND result_until IS NOT NULL
                   AND (result_storage_started_at IS NULL OR $2<result_storage_started_at)",
            )
            .bind(f.attempt)
            .bind(stored_at)
            .execute(&mut *tx)
            .await?;
        }
        let available = state != "completed_uncollected"
            && sqlx::query_scalar::<_, bool>(
                "SELECT COALESCE(result_until>clock_timestamp(),false) FROM attempts WHERE id=$1",
            )
            .bind(f.attempt)
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(Json(
            json!({"available":available,"accepted":state == "accepted"}),
        ));
    }
    let started: UtcInstant = r.try_get("started_at")?;
    let deadline = r
        .get::<UtcInstant, _>("expires")
        .min(r.get("recover_until"));
    ensure_api(
        !r.get::<bool, _>("cancelled")
            && state == "started"
            && deadline > UtcInstant::now()
            && r.get::<i64, _>("current_fence") == f.fence
            && hash_ok(&f.output_sha256)
            && f.cpu_us >= 0
            && usage_plausible(
                f.cpu_us,
                m.resources.cpu_millis,
                m.timeout_s,
                observed - started,
            )
            && f.cgroup == workload_name(m.node, m.attempt),
        "stale or invalid receipt",
    )?;
    ensure_api(
        f.output_bytes > 0 && f.output_bytes <= m.max_output_bytes,
        "output length mismatch",
    )?;
    let stored_at = result_storage_time(&headers, observed)?;
    let available = sqlx::query_scalar::<_, bool>(
        "WITH observed AS MATERIALIZED (SELECT clock_timestamp() AS now),
         pickup AS (SELECT now,LEAST(now+interval '24 hours',$4::timestamptz+interval '72 hours') AS until FROM observed)
         UPDATE attempts SET state=CASE WHEN pickup.until>pickup.now THEN 'awaiting_delivery' ELSE 'completed_uncollected' END,
             receipt=$1,execution_proof=$3,result_storage_started_at=$4,
             result_available_at=CASE WHEN pickup.until>pickup.now THEN pickup.now END,result_until=pickup.until
         FROM pickup WHERE id=$2 AND state='started' AND LEAST(expires,recover_until)>pickup.now
         RETURNING attempts.state='awaiting_delivery'",
    )
    .bind(&value)
    .bind(f.attempt)
    .bind(serde_json::to_value(&proof)?)
    .bind(stored_at)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Denial(StatusCode::UNPROCESSABLE_ENTITY, "lease expired during validation"))?;
    let state = if available {
        "awaiting_delivery"
    } else {
        "completed_uncollected"
    };
    sqlx::query("UPDATE tasks SET state=$3,output_sha=$1 WHERE id=$2")
        .bind(f.output_sha256)
        .bind(m.task)
        .bind(state)
        .execute(&mut *tx)
        .await?;
    db::record_evidence(
        &mut tx,
        f.attempt,
        "execution",
        serde_json::to_value(proof)?,
    )
    .await?;
    if available {
        db::event(&mut tx, "result.available", f.attempt, value).await?;
    } else {
        db::event(
            &mut tx,
            "result.pickup_expired",
            f.attempt,
            json!({"task":m.task}),
        )
        .await?;
    }
    access.commit_before(tx, deadline).await?;
    crate::observability::attempt("attempt.finished", &m, state);
    Ok(Json(json!({"available":available,"accepted":false})))
}

async fn close_lost_result(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    m: &Manifest,
    state: &str,
    proof: &Envelope,
) -> R<Option<&'static str>> {
    if state == "completed_uncollected" {
        return Ok(None);
    }
    if state == "accepted" {
        let closed = sqlx::query(
            "UPDATE attempts SET result_until=clock_timestamp() WHERE id=$1 AND result_until>clock_timestamp()",
        )
        .bind(m.attempt)
        .execute(&mut **tx)
        .await?;
        if closed.rows_affected() != 0 {
            db::event(
                tx,
                "result.copy_lost",
                m.attempt,
                json!({"task":m.task,"proof":proof}),
            )
            .await?;
        }
        return Ok((closed.rows_affected() != 0).then_some("accepted_copy_lost"));
    }

    ensure_api(
        matches!(state, "started" | "awaiting_delivery"),
        "attempt has no result to lose",
    )?;
    let closed = sqlx::query(
        "UPDATE attempts SET state='terminated',
             result_until=CASE WHEN result_until IS NOT NULL THEN LEAST(result_until,clock_timestamp()) END
         WHERE id=$1 AND (state='started' OR (state='awaiting_delivery' AND result_until>clock_timestamp()))",
    )
    .bind(m.attempt)
    .execute(&mut **tx)
    .await?;
    if closed.rows_affected() == 0 {
        // The pickup window already closed. The normal reaper records expiry.
        return Ok(None);
    }
    // Apply the same relocation allowance as disconnected execution.
    let next: String = sqlx::query_scalar(
        "UPDATE tasks t SET fence=t.fence+1, avoid_node=$3, relocations=t.relocations+1, output_sha=NULL,
              retry_until=clock_timestamp()+make_interval(secs=>(j.definition->>'max_start_delay_s')::int),
              state=CASE WHEN j.cancelled THEN 'cancelled'
                         WHEN t.relocations < 1+(j.definition->>'retries')::int THEN 'queued'
                         ELSE 'failed' END
         FROM jobs j WHERE j.id=t.job AND t.id=$1 AND t.fence=$2
           AND t.state IN ('leased','awaiting_delivery') AND t.accepted IS NULL RETURNING t.state",
    )
    .bind(m.task)
    .bind(m.fence)
    .bind(m.node)
    .fetch_one(&mut **tx)
    .await?;
    db::event(
        tx,
        "result.lost",
        m.attempt,
        json!({"task":m.task,"next":next,"proof":proof}),
    )
    .await?;
    Ok(Some(match next.as_str() {
        "queued" => "queued",
        "cancelled" => "cancelled",
        "failed" => "failed",
        _ => "unknown",
    }))
}
pub(crate) fn elapsed_microseconds(elapsed: time::Duration) -> Option<i64> {
    if elapsed.is_negative() {
        return None;
    }
    elapsed.whole_microseconds().try_into().ok()
}

// Linux CFS can grant a full period at either edge of a sampled interval.
fn usage_plausible(
    cpu_us: i64,
    quota_millis: u32,
    timeout_s: u32,
    elapsed: time::Duration,
) -> bool {
    let Some(us) = elapsed_microseconds(elapsed) else {
        return false;
    };
    let wall_us = us.min(i64::from(timeout_s) * 1_000_000);
    CpuBandwidth::plausible(cpu_us, quota_millis, wall_us)
}

pub(crate) async fn terminated(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Path(id): Path<Uuid>,
    Json(proof): Json<Envelope>,
) -> R<Json<Value>> {
    let access = authenticated_node(&a.pg, p, true).await?;
    let node = access.id;
    let mut tx = a.pg.begin().await?;
    // Match suspension's owner-before-attempt lock order. Commit rechecks expiry.
    access.check(&mut tx).await?;
    let row=sqlx::query("SELECT a.state,a.task,a.fence,a.manifest,j.cancelled,n.execution_key FROM attempts a JOIN nodes n ON n.id=a.node JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job WHERE a.id=$1 AND a.node=$2 AND NOT n.revoked AND n.execution_key IS NOT NULL FOR UPDATE OF a,t,j FOR SHARE OF n").bind(id).bind(node).fetch_one(&mut *tx).await?;
    let mut transition = None;
    {
        let key = compute_protocol::crypto::verifying(&row.try_get::<String, _>("execution_key")?)?;
        let capacity_rejected = proof.purpose == compute_protocol::capacity::REJECTED_PURPOSE;
        let vram_deferred = proof.purpose == compute_protocol::gpu_memory::DEFERRED_PURPOSE;
        let purpose = match proof.purpose.as_str() {
            compute_protocol::capacity::REJECTED_PURPOSE
            | compute_protocol::gpu_memory::DEFERRED_PURPOSE => proof.purpose.as_str(),
            _ => "supervisor-terminated-v1",
        };
        let record: TerminationRecord = verify(&key, purpose, &proof)?;
        let manifest: Manifest = serde_json::from_value(row.get("manifest"))?;
        ensure_api(
            record == TerminationRecord::for_manifest(&manifest)?
                && record.node == node
                && record.attempt == id,
            "termination scope mismatch",
        )?;
        ensure_api(
            !vram_deferred || (manifest.resources.gpus == 1 && manifest.gpu_uuids.len() == 1),
            "GPU deferral scope mismatch",
        )?;
        let previous: String = row.get("state");
        let cancelled: bool = row.get("cancelled");
        if matches!(
            previous.as_str(),
            "leased" | "started" | "cancel_requested" | "termination_unconfirmed"
        ) {
            let next = if previous == "termination_unconfirmed" || cancelled || vram_deferred {
                "terminated"
            } else {
                "recovering"
            };
            // Only a verified stop lets the reaper retry ahead of the reconnect deadline.
            sqlx::query(
                "UPDATE attempts SET state=$2,
                 recover_until=CASE WHEN $2='recovering' THEN LEAST(recover_until,clock_timestamp())
                                    ELSE recover_until END
                 WHERE id=$1",
            )
            .bind(id)
            .bind(next)
            .execute(&mut *tx)
            .await?;
            if cancelled {
                sqlx::query("UPDATE tasks SET state='cancelled' WHERE id=$1 AND fence=$2 AND accepted IS NULL").bind(row.get::<Uuid,_>("task")).bind(row.get::<i64,_>("fence")).execute(&mut *tx).await?;
            } else if vram_deferred {
                let queued = sqlx::query(
                    "UPDATE tasks SET state='queued', fence=fence+1, avoid_node=NULL
                     WHERE id=$1 AND fence=$2 AND state='leased' AND accepted IS NULL",
                )
                .bind(manifest.task)
                .bind(manifest.fence)
                .execute(&mut *tx)
                .await?;
                if queued.rows_affected() != 0 {
                    sqlx::query(
                        "UPDATE jobs SET pending_reason=$2, pending_reason_code='gpu_vram_unavailable',
                         pending_reason_since=clock_timestamp(), pending_reason_detail=NULL,
                         pending_funding=NULL WHERE id=$1",
                    )
                    .bind(manifest.job)
                    .bind("Waiting for a GPU with enough free VRAM.")
                    .execute(&mut *tx)
                    .await?;
                }
            }
            if capacity_rejected && !cancelled {
                sqlx::query("UPDATE jobs SET pending_reason=$2,pending_reason_code='provider_capacity_rejected',
                    pending_reason_since=clock_timestamp() WHERE id=$1")
                    .bind(manifest.job)
                    .bind("The assigned machine could no longer fit this job. The pool can retry within the job’s original limits.")
                    .execute(&mut *tx).await?;
            }
            db::record_evidence(&mut tx, id, "termination", serde_json::to_value(&proof)?).await?;
            db::event(
                &mut tx,
                "attempt.termination_confirmed",
                id,
                json!({"next":next,"capacity_rejected":capacity_rejected,"vram_deferred":vram_deferred}),
            )
            .await?;
            let event = if vram_deferred {
                "attempt.gpu_vram_deferred"
            } else if capacity_rejected {
                "attempt.capacity_rejected"
            } else {
                "attempt.termination_confirmed"
            };
            transition = Some((manifest, next, event));
        }
    }
    access.commit(tx).await?;
    if let Some((manifest, next, event)) = transition {
        crate::observability::attempt(event, &manifest, next);
    }
    Ok(Json(json!({"acknowledged":true})))
}

pub(crate) async fn leases(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
) -> R<Json<Vec<NodeLease>>> {
    let access = authenticated_node(&a.pg, p, true).await?;
    let n = access.id;
    let mut tx = a.pg.begin().await?;
    access.check(&mut tx).await?;
    let rows = sqlx::query("SELECT a.id,a.state,a.manifest FROM attempts a JOIN nodes n ON n.id=a.node JOIN accounts u ON u.id=n.owner_id WHERE a.node=$1 AND NOT n.revoked AND (NOT u.disabled OR a.state IN ('cancel_requested','termination_unconfirmed')) AND a.state IN ('leased','started','termination_unconfirmed','cancel_requested') ORDER BY a.expires,a.id LIMIT $2").bind(n).bind(i64::from(MAX_PROVIDER_WORKERS)).fetch_all(&mut *tx).await?;
    let mut leases = Vec::new();
    for row in rows {
        let state: String = row.get("state");
        let stop = if matches!(
            state.as_str(),
            "termination_unconfirmed" | "cancel_requested"
        ) {
            let manifest: Manifest = serde_json::from_value(row.get("manifest"))?;
            Some(compute_protocol::crypto::sign(
                &a.signer,
                "stop-attempt-v1",
                &manifest,
            )?)
        } else {
            None
        };
        leases.push(NodeLease {
            attempt: row.get("id"),
            state,
            stop,
        });
    }
    access.commit(tx).await?;
    Ok(Json(leases))
}
pub(crate) async fn heartbeat(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Path(id): Path<Uuid>,
) -> R<Json<Envelope>> {
    let access = node(&a, p).await?;
    let n = access.id;
    let mut tx = a.pg.begin().await?;
    // A drain permits an existing running job to finish. Account suspension,
    // node or catalog revocation, expiry and a changed fence forbid renewal.
    let (current, previous_deadline) = db::lock_execution(Some(&a), &mut tx, n, id, true)
        .await
        .map_err(|_| Denial(StatusCode::CONFLICT, "attempt unavailable"))?;
    let r=sqlx::query("UPDATE attempts SET recover_until=LEAST(expires,clock_timestamp()+make_interval(secs=>(manifest->>'recovery_s')::double precision)) WHERE id=$1 AND fence=$2 AND state='started' AND LEAST(recover_until,expires)>clock_timestamp() RETURNING fence,recover_until")
        .bind(id).bind(current.fence).fetch_optional(&mut *tx).await?.ok_or(Denial(StatusCode::CONFLICT,"attempt expired"))?;
    // An extension must commit while the previous lease can still be renewed.
    access.commit_before(tx, previous_deadline).await?;
    tracing::debug!(attempt = %id, node = %n, fence = current.fence, "lease.renewed");
    Ok(Json(compute_protocol::crypto::sign(
        &a.signer,
        "lease",
        &Renewal {
            node: n,
            attempt: id,
            fence: r.get("fence"),
            until: r.get("recover_until"),
        },
    )?))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct JobProgress {
    jobs: Vec<Uuid>,
}

async fn job_progress(
    State(a): State<App>,
    h: HeaderMap,
    Json(selection): Json<JobProgress>,
) -> R<Json<Vec<Value>>> {
    let (mut tx, tenant) = web_consumer_access(&a, &h, true, false).await?;
    if !(1..=200).contains(&selection.jobs.len()) {
        return Err(Denial(StatusCode::BAD_REQUEST, "Select 1 to 200 jobs").into());
    }
    let rows = sqlx::query_scalar(include_str!("job_progress.sql"))
        .bind(tenant)
        .bind(&selection.jobs)
        .fetch_all(&mut *tx.db)
        .await?;
    tx.commit().await?;
    Ok(Json(rows))
}

const JOBS_PAGE_SIZE: i64 = 100;

pub(crate) async fn job_overview(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    // PostgreSQL can spend longer compiling the overview than reading the shortlisted jobs.
    sqlx::query("SET LOCAL jit = off")
        .execute(&mut *tx.db)
        .await?;
    let report = sqlx::query_scalar(include_str!("job_overview.sql"))
        .bind(tenant)
        .fetch_one(&mut *tx.db)
        .await?;
    tx.commit().await?;
    Ok(Json(report))
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JobHistoryQuery {
    after: Option<Uuid>,
    q: Option<String>,
    status: Option<JobHistoryStatus>,
    #[serde(default)]
    sort: JobHistorySort,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum JobHistoryStatus {
    Active,
    Attention,
    Running,
    Queued,
    Pickup,
    Ready,
    Verified,
    StopUnconfirmed,
    Cancelled,
    Scheduled,
    Immediate,
}

impl JobHistoryStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Attention => "attention",
            Self::Running => "running",
            Self::Queued => "queued",
            Self::Pickup => "pickup",
            Self::Ready => "ready",
            Self::Verified => "verified",
            Self::StopUnconfirmed => "stop_unconfirmed",
            Self::Cancelled => "cancelled",
            Self::Scheduled => "scheduled",
            Self::Immediate => "immediate",
        }
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum JobHistorySort {
    #[default]
    Desc,
    Asc,
}

#[derive(serde::Serialize)]
pub(crate) struct JobHistoryPage {
    jobs: Vec<Value>,
    next_after: Option<Uuid>,
}

pub(crate) async fn jobs(
    State(a): State<App>,
    h: HeaderMap,
    Query(page): Query<AfterCursor>,
) -> R<Json<Vec<Value>>> {
    let page = load_job_history(
        &a,
        &h,
        JobHistoryQuery {
            after: page.after,
            ..Default::default()
        },
        false,
    )
    .await?;
    Ok(Json(page.jobs))
}

pub(crate) async fn job_history(
    State(a): State<App>,
    h: HeaderMap,
    Query(query): Query<JobHistoryQuery>,
) -> R<Json<JobHistoryPage>> {
    Ok(Json(load_job_history(&a, &h, query, true).await?))
}

async fn load_job_history(
    a: &App,
    h: &HeaderMap,
    query: JobHistoryQuery,
    look_ahead: bool,
) -> R<JobHistoryPage> {
    let (mut tx, tenant) = web_consumer(a, h, false).await?;
    let search = query.q.as_deref().map(str::trim).filter(|q| !q.is_empty());
    if search.is_some_and(|q| q.chars().count() > 128 || q.chars().any(char::is_control)) {
        return Err(Denial(
            StatusCode::BAD_REQUEST,
            "Enter up to 128 characters of search text",
        )
        .into());
    }
    let before: Option<UtcInstant> = if let Some(cursor) = query.after {
        Some(
            sqlx::query_scalar("SELECT created FROM jobs WHERE id=$1 AND tenant=$2")
                .bind(cursor)
                .bind(tenant)
                .fetch_optional(&mut *tx.db)
                .await?
                .ok_or(Denial(
                    StatusCode::NOT_FOUND,
                    "This job page is unavailable. Return to the first page.",
                ))?,
        )
    } else {
        None
    };
    let mut rows: Vec<(Uuid, Value)> = sqlx::query_as(include_str!("job_history.sql"))
        .bind(tenant)
        .bind(before)
        .bind(query.after.unwrap_or_default())
        .bind(search)
        .bind(query.status.as_ref().map(JobHistoryStatus::as_str))
        .bind(matches!(query.sort, JobHistorySort::Asc))
        .bind(JOBS_PAGE_SIZE + i64::from(look_ahead))
        .bind(look_ahead)
        .fetch_all(&mut *tx.db)
        .await?;
    tx.commit().await?;
    let next_after = if rows.len() > JOBS_PAGE_SIZE as usize {
        rows.pop();
        rows.last().map(|(id, _)| *id)
    } else {
        None
    };
    Ok(JobHistoryPage {
        jobs: rows.into_iter().map(|(_, job)| job).collect(),
        next_after,
    })
}

async fn balances(State(a): State<App>, h: HeaderMap) -> R<Json<Vec<Value>>> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    let rows = account_balances(&mut tx.db, tenant, None).await?;
    tx.commit().await?;
    Ok(Json(rows))
}

// Only the full statement needs lifetime activity. A single-asset quote skips
// the ledger scan. The wallet and its breakdown share one PostgreSQL snapshot.
pub(crate) async fn account_balances(
    db: &mut sqlx::PgConnection,
    tenant: Uuid,
    asset: Option<&str>,
) -> Result<Vec<Value>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT jsonb_build_object('asset',w.asset,'balance',w.balance,'reserved',w.held,
            'available',w.balance-w.held,'daily_cap',w.daily_cap,'monthly_cap',w.monthly_cap,
            'balance_base_units',w.balance::text,'reserved_base_units',w.held::text,
            'available_base_units',(w.balance-w.held)::text,
        'credit_activity',CASE WHEN $2::text IS NULL AND w.asset='contribution' THEN (
          SELECT jsonb_build_object(
            'registration_bonus_base_units',COALESCE(sum(t.amount) FILTER (WHERE t.debit=$3 AND j.business_key='registration/' || w.account::text),0)::text,
            'granted_base_units',COALESCE(sum(t.amount) FILTER (WHERE t.debit=$3),0)::text,
            'earned_base_units',COALESCE(sum(t.amount) FILTER (WHERE t.credit=w.account AND t.debit<>$3),0)::text,
            'spent_base_units',COALESCE(sum(t.amount) FILTER (WHERE t.debit=w.account),0)::text)
          FROM transfers t JOIN journals j ON j.id=t.journal
          WHERE (t.credit=w.account OR t.debit=w.account) AND j.asset=w.asset
        ) END,
            'spending_allowances',CASE WHEN period.daily_reset IS NOT NULL THEN jsonb_build_object(
                'observed_at',statement_timestamp(),
                'daily',jsonb_build_object('cap_base_units',w.daily_cap::text,
                    'remaining_base_units',GREATEST(w.daily_cap-period.daily_spend,0)::text,
                    'over_limit',period.daily_spend>w.daily_cap,
                    'resets_at',period.daily_reset),
                'monthly',jsonb_build_object('cap_base_units',w.monthly_cap::text,
                    'remaining_base_units',GREATEST(w.monthly_cap-period.monthly_spend,0)::text,
                    'over_limit',period.monthly_spend>w.monthly_cap,
                    'resets_at',period.monthly_reset)
            ) END)
         FROM wallets w
         LEFT JOIN LATERAL (
             SELECT * FROM compute_spending_periods(w.account,w.asset,statement_timestamp())
             WHERE w.asset IN ('contribution','purchased-usd')
         ) period ON true
         WHERE w.account=$1 AND ($2::text IS NULL OR w.asset=$2) ORDER BY w.asset",
    )
    .bind(tenant)
    .bind(asset)
    .bind(crate::billing::ISSUER)
    .fetch_all(db)
    .await
}
pub(crate) async fn usage(
    State(a): State<App>,
    h: HeaderMap,
    Query(page): Query<AfterCursor>,
) -> R<Json<Vec<Value>>> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    let rows = account_usage(&mut tx.db, tenant, page.after, AccountUsageScope::Measured).await?;
    tx.commit().await?;
    Ok(Json(rows))
}

pub(crate) async fn search_usage(
    State(a): State<App>,
    h: HeaderMap,
    Query(search): Query<UsageSearch>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    validate_usage_filters(&search)?;
    let UsageRows {
        mut rows,
        machine,
        totals,
    } = account_usage_rows(
        &mut tx.db,
        tenant,
        AccountUsageScope::Measured,
        search,
        USAGE_PAGE_SIZE + 1,
        true,
    )
    .await?;
    tx.commit().await?;
    let next_after = if rows.len() > USAGE_PAGE_SIZE {
        rows.truncate(USAGE_PAGE_SIZE);
        rows.last().map(|row| &row["attempt"])
    } else {
        None
    };
    Ok(Json(json!({
        "usage": rows, "next_after": next_after, "machine": machine, "totals": totals
    })))
}

pub(crate) async fn export_usage(
    State(a): State<App>,
    h: HeaderMap,
    Query(search): Query<UsageSearch>,
) -> R<Response> {
    let (mut tx, tenant) = web_consumer(&a, &h, false).await?;
    validate_usage_filters(&search)?;
    ensure_api(
        search.after.is_none(),
        "Usage exports do not take a page cursor.",
    )?;
    let UsageRows { rows, .. } = account_usage_rows(
        &mut tx.db,
        tenant,
        AccountUsageScope::Measured,
        search,
        USAGE_EXPORT_LIMIT + 1,
        false,
    )
    .await?;
    ensure_api(
        rows.len() <= USAGE_EXPORT_LIMIT,
        "More than 10,000 usage entries match. Narrow the filters and try again.",
    )?;
    let csv = crate::usage_statement::csv(&rows);
    ensure_api(
        csv.len() <= MAX_BLOB,
        "This statement is too large. Narrow the filters and try again.",
    )?;
    tx.commit().await?;
    Ok((
        [
            (header::CONTENT_TYPE, USAGE_CSV_CONTENT_TYPE),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=compute-pool-usage.csv",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        csv,
    )
        .into_response())
}

fn validate_usage_filters(search: &UsageSearch) -> R<()> {
    ensure_api(
        !search
            .q
            .as_deref()
            .is_some_and(|q| q.chars().count() > 128 || q.chars().any(char::is_control)),
        "Job search must be at most 128 characters and contain no control characters.",
    )?;
    ensure_api(
        !matches!((search.from, search.through), (Some(start), Some(end)) if start > end),
        "The through date must be on or after the from date.",
    )
}

async fn account_capacity(
    State(a): State<App>,
    h: HeaderMap,
    Query(page): Query<AfterCursor>,
) -> R<Json<Value>> {
    let (mut tx, account) = web_consumer(&a, &h, false).await?;
    let capacity = crate::account_capacity::page(&mut tx.db, &a, account, page.after, true).await?;
    tx.commit().await?;
    Ok(Json(capacity))
}

async fn account_pools(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let (mut tx, account) = web_consumer(&a, &h, false).await?;
    let pools = crate::account_capacity::pools(&mut tx.db, account).await?;
    tx.commit().await?;
    Ok(Json(json!({"pools":pools})))
}

pub(crate) async fn dispatch_profiles(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let (tx, _) = web_consumer(&a, &h, false).await?;
    tx.commit().await?;
    Ok(Json(crate::dispatch_profiles::report(&a)))
}

const USAGE_PAGE_SIZE: usize = 100;
const USAGE_EXPORT_LIMIT: usize = 10_000;

pub(crate) enum AccountUsageScope {
    Measured,
    MeasuredOrReserved,
}

pub(crate) async fn account_usage(
    db: &mut sqlx::PgConnection,
    tenant: Uuid,
    after: Option<Uuid>,
    scope: AccountUsageScope,
) -> sqlx::Result<Vec<Value>> {
    Ok(account_usage_rows(
        db,
        tenant,
        scope,
        UsageSearch {
            after,
            ..UsageSearch::default()
        },
        USAGE_PAGE_SIZE,
        false,
    )
    .await?
    .rows)
}

struct UsageRows {
    rows: Vec<Value>,
    machine: Option<Value>,
    totals: Option<Value>,
}

async fn account_usage_rows(
    db: &mut sqlx::PgConnection,
    tenant: Uuid,
    scope: AccountUsageScope,
    search: UsageSearch,
    limit: usize,
    summarize_machine: bool,
) -> sqlx::Result<UsageRows> {
    let include_holds = matches!(scope, AccountUsageScope::MeasuredOrReserved);
    // Self-owned jobs only appear in the consumer branch. The anchor and
    // the page use the same filters and PostgreSQL statement snapshot.
    // Lease expiry is immutable and supplies a stable cursor for legacy callers.
    let (valid_anchor, sqlx::types::Json(rows), machine, totals) =
        sqlx::query_as::<
            _,
            (
                bool,
                sqlx::types::Json<Vec<Value>>,
                Option<Value>,
                Option<Value>,
            ),
        >(include_str!("usage_history.sql"))
        .bind(tenant)
        .bind(search.after)
        .bind(include_holds)
        .bind(search.job)
        .bind(search.role.map(|value| value.as_str()))
        .bind(search.asset.map(|value| value.as_str()))
        .bind(search.from)
        .bind(search.through)
        .bind(limit as i64)
        .bind(search.q.as_deref().map(str::trim).filter(|q| !q.is_empty()))
        .bind(search.machine)
        .bind(summarize_machine)
        .fetch_one(db)
        .await?;
    if !valid_anchor || (search.machine.is_some() && machine.is_none()) {
        return Err(sqlx::Error::RowNotFound);
    }
    Ok(UsageRows {
        rows,
        machine,
        totals,
    })
}

pub(crate) async fn rotate(
    State(a): State<App>,
    Extension(p): Extension<Peer>,
    Json(req): Json<Enroll>,
) -> R<Json<Identity>> {
    ensure_api(
        req.version == compute_protocol::PROTOCOL && req.csr.len() < 8192,
        "invalid CSR",
    )?;
    let cert = p.certificate()?;
    cert.check_expiry()?;
    let presented = &cert.fingerprint;
    let hash = digest(req.csr.as_bytes());
    let mut tx = a.pg.begin().await?;
    let id: Uuid = sqlx::query_scalar(
        "SELECT id FROM nodes WHERE fingerprint=$1
         UNION SELECT node FROM node_rotation WHERE old_fingerprint=$1",
    )
    .bind(presented)
    .fetch_one(&mut *tx)
    .await?;
    // Lock by stable identity so a concurrent rotation cannot invalidate the lock predicate.
    let old: String = sqlx::query_scalar(
        "SELECT n.fingerprint FROM nodes n JOIN accounts u ON n.owner_id=u.id
         WHERE n.id=$1 AND NOT n.revoked AND NOT u.disabled FOR UPDATE OF n FOR SHARE OF u",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    check_deadline(&mut tx, cert.expires, Expiry::Credential).await?;
    if let Some(issued) = sqlx::query_scalar::<_, String>(
        "SELECT certificate FROM node_rotation WHERE node=$1 AND csr_digest=$2
         AND new_fingerprint=$3 AND (old_fingerprint=$4 OR new_fingerprint=$4)",
    )
    .bind(id)
    .bind(&hash)
    .bind(&old)
    .bind(presented)
    .fetch_optional(&mut *tx)
    .await?
    {
        check_deadline(&mut tx, cert.expires, Expiry::Credential).await?;
        return Ok(Json(Identity {
            node: id,
            certificate: issued,
            dispatch_public: hex::encode(a.signer.verifying_key().to_bytes()),
        }));
    }
    ensure_api(&old == presented, "only current key can start rotation")?;
    let (new_cert, fp) = pki::issue(&a.dir, &req.csr, id)?;
    sqlx::query("INSERT INTO node_rotation VALUES($1,$2,$3,$4,$5) ON CONFLICT(node) DO UPDATE SET old_fingerprint=excluded.old_fingerprint,new_fingerprint=excluded.new_fingerprint,csr_digest=excluded.csr_digest,certificate=excluded.certificate")
        .bind(id).bind(&old).bind(&fp).bind(hash).bind(&new_cert).execute(&mut *tx).await?;
    sqlx::query(
        "INSERT INTO node_previous_certs VALUES($1,$2,clock_timestamp()+interval '15 minutes')",
    )
    .bind(old)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE nodes SET fingerprint=$1 WHERE id=$2")
        .bind(fp)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    db::event(&mut tx, "node.rotated", id, json!({})).await?;
    check_deadline(&mut tx, cert.expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(Identity {
        node: id,
        certificate: new_cert,
        dispatch_public: hex::encode(a.signer.verifying_key().to_bytes()),
    }))
}

pub(crate) async fn quote(
    State(a): State<App>,
    h: HeaderMap,
    Json(d): Json<JobDef>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer_access(&a, &h, true, false).await?;
    let (maximum, wallet, template) = price(&a, &mut tx, tenant, &d).await?;
    let pool_fit =
        crate::account_capacity::pool_fit(&mut tx.db, tenant, &d, template, maximum.total, &a)
            .await?;
    tx.commit().await?;
    let gpu = d.resources.gpus > 0;
    let funding = quote_funding(&a, &d.quote, maximum.total, wallet.as_ref());
    let rounding = if d.quote.is_gpu_result() {
        "fixed-per-verified-result"
    } else if (d.quote.meter == "cpu-v2" || d.quote.is_cpu_minimum()) && d.quote.asset != "owner" {
        "carry-by-consumer-provider-asset"
    } else if gpu && crate::dispatch_profiles::qualified(&a, &d) {
        "owner-no-charge"
    } else if gpu {
        "unqualified"
    } else {
        "per-attempt"
    };
    Ok(Json(json!({
        "tariff": d.quote,
        "retry_board_pricing":d.quote.gpu_overflow.as_ref().map(|terms| terms.retry_board_pricing()),
        "hardware_class": d.quote.class(gpu),
        "cpu": {
            "rounding": rounding,
            "basis": "aggregate-cgroup-cpu-seconds",
            "rate": d.quote.cpu_rate,
            "maximum": maximum.cpu,
        },
        "gpu": {
            "basis": if d.quote.is_gpu_result() {"verified-result-share"} else {"estimated-exclusive-compute-active-seconds"},
            "rate": d.quote.gpu_rate,
            "maximum": maximum.gpu,
            "board_pricing": d.quote.gpu_board.map(|board| board.breakdown()),
            "allocated_seconds_billed": false,
        },
        "dispatch_profile_qualified": crate::dispatch_profiles::qualified(&a, &d),
        "pool_fit": pool_fit,
        "maximum_per_attempt": maximum.total,
        "available_wallet": funding.available,
        "maximum_per_attempt_base_units": maximum.total.to_string(),
        "minimum_job_base_units": if d.quote.uses_credit_floor() { "1000000" } else { "0" },
        "maximum_per_run_base_units": d.run_maximum()?.to_string(),
        "available_wallet_base_units": funding.available.map(|amount| amount.to_string()),
        "budget_base_units": d.quote.budget.to_string(),
        "spending_allowances": funding.allowances,
        "funding_blockers": funding.blockers,
        "affordable_first_attempt": funding.blockers.is_empty(),
        "tasks": d.tasks.len(),
        "capacity_reserved": false,
        "cpu_charged_separately": !d.quote.is_gpu_result(),
        "ram_and_scratch_included": true,
        "transfer_fee": 0,
    })))
}

async fn batch_pool_fit(
    State(app): State<App>,
    headers: HeaderMap,
    Json(jobs): Json<Vec<JobDef>>,
) -> R<Json<Value>> {
    use crate::account_capacity::{FitStatus, PoolFitSample};
    ensure_api(
        (1..=200).contains(&jobs.len()),
        "review 1 to 200 jobs at a time",
    )?;
    let review = async {
        let (mut tx, tenant) = web_consumer_access(&app, &headers, true, false).await?;
        let mut sample = PoolFitSample::new(tenant);
        let mut statuses = vec![FitStatus::DefinitionUnavailable; jobs.len()];
        let mut ordered = jobs.iter().enumerate().collect::<Vec<_>>();
        ordered.sort_unstable_by(|(_, left), (_, right)| {
            (&left.pool, &left.quote.asset).cmp(&(&right.pool, &right.quote.asset))
        });
        for (index, job) in ordered {
            let (maximum, template) = match validated_quote(&app, &mut tx, tenant, job).await {
                Ok(result) => result,
                Err(error)
                    if matches!(
                        error.downcast_ref::<sqlx::Error>(),
                        None | Some(sqlx::Error::RowNotFound)
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            statuses[index] = sample
                .check(&mut tx.db, job, template, maximum.total, &app)
                .await?;
        }
        tx.commit().await?;
        Ok(Json(
            json!({"sampled_at": sample.sampled_at, "statuses": statuses}),
        ))
    };
    tokio::time::timeout(std::time::Duration::from_millis(2500), review)
        .await
        .map_err(|_| Denial(StatusCode::SERVICE_UNAVAILABLE, "pool fit review timed out"))?
}

async fn validated_quote(
    app: &App,
    tx: &mut UserTx,
    tenant: Uuid,
    definition: &JobDef,
) -> anyhow::Result<(AttemptMaximum, Template)> {
    db::require_credit(app, &definition.quote.asset)?;
    let (_, template) = db::approved(&mut tx.db, app, tenant, definition).await?;
    db::inputs(&mut tx.db, tenant, definition).await?;
    let maximum = definition.first_maximum()?;
    Ok((maximum, template))
}

async fn price(
    app: &App,
    tx: &mut UserTx,
    tenant: Uuid,
    definition: &JobDef,
) -> R<(AttemptMaximum, Option<Value>, Template)> {
    let (maximum, template) = validated_quote(app, tx, tenant, definition).await?;
    let wallet = if definition.quote.asset == "owner" {
        None
    } else {
        account_balances(&mut tx.db, tenant, Some(&definition.quote.asset))
            .await?
            .pop()
    };
    Ok((maximum, wallet, template))
}

struct QuoteFunding<'a> {
    available: Option<i64>,
    allowances: Option<&'a Value>,
    blockers: Vec<&'static str>,
}

fn quote_funding<'a>(
    app: &App,
    quote: &Quote,
    required: i64,
    wallet: Option<&'a Value>,
) -> QuoteFunding<'a> {
    let available = wallet.and_then(|row| row["available"].as_i64());
    let allowances = wallet
        .and_then(|row| row.get("spending_allowances"))
        .filter(|value| !value.is_null());
    let mut blockers = Vec::new();
    if !crate::dispatch_profiles::funding_available(app, &quote.asset) {
        blockers.push("dispatch_funding_unavailable");
    }
    if quote.asset != "owner" {
        if required > quote.budget {
            blockers.push("job_spending_cap");
        }
        if required > available.unwrap_or(0) {
            blockers.push("insufficient_available_funds");
        }
        if let Some(periods) = allowances {
            for (period, code) in [
                ("daily", "daily_spending_cap"),
                ("monthly", "monthly_spending_cap"),
            ] {
                let remaining = periods[period]["remaining_base_units"]
                    .as_str()
                    .and_then(|amount| amount.parse::<i64>().ok());
                if periods[period]["over_limit"].as_bool() == Some(true)
                    || remaining.is_some_and(|remaining| required > remaining)
                {
                    blockers.push(code);
                }
            }
        }
    }
    QuoteFunding {
        available,
        allowances,
        blockers,
    }
}

#[derive(Debug)]
enum ScheduleConflict {
    Revision,
    ControlRevision,
    Deadline,
}

impl ScheduleConflict {
    fn code(&self) -> &'static str {
        match self {
            Self::Revision => "schedule_revision_conflict",
            Self::ControlRevision => "schedule_control_conflict",
            Self::Deadline => "schedule_deadline_elapsed",
        }
    }

    fn reason(&self) -> &'static str {
        match self {
            Self::Revision => "schedule has changed; reopen it before editing",
            Self::ControlRevision => {
                "Schedule changed since it was checked. Review its current status before trying again."
            }
            Self::Deadline => "first occurrence elapsed while saving schedule",
        }
    }
}

impl std::fmt::Display for ScheduleConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for ScheduleConflict {}

#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScheduleRevision {
    pub(crate) revision: Option<i64>,
}

pub(crate) async fn edit_schedule(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(expected): Query<ScheduleRevision>,
    Json(s): Json<ScheduleRequest>,
) -> R<Json<Value>> {
    revise_schedule(
        &a,
        &h,
        id,
        expected.revision,
        s.timing,
        Some((s.job, s.options)),
    )
    .await
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScheduleTimingEdit {
    pub(crate) revision: i64,
    pub(crate) timing: Timing,
}

pub(crate) async fn edit_schedule_timing(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Json(change): Json<ScheduleTimingEdit>,
) -> R<Json<Value>> {
    revise_schedule(&a, &h, id, Some(change.revision), change.timing, None).await
}

async fn revise_schedule(
    a: &App,
    h: &HeaderMap,
    id: Uuid,
    expected: Option<i64>,
    mut timing: Timing,
    replacement: Option<(JobDef, ScheduleOptions)>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(a, h, true).await?;
    let (current, saved_job): (i64, Value) = sqlx::query_as(
        "SELECT revision,definition FROM schedules WHERE id=$1 AND tenant=$2 FOR UPDATE",
    )
    .bind(id)
    .bind(tenant)
    .fetch_one(&mut *tx.db)
    .await?;
    if expected.is_some_and(|expected| expected != current) {
        return Err(ScheduleConflict::Revision.into());
    }
    let (job, options) = match replacement {
        Some((job, options)) => {
            options.validate()?;
            (job, Some(options))
        }
        None => (serde_json::from_value(saved_job)?, None),
    };
    ensure_api(
        !matches!(timing, Timing::Immediate),
        "future schedule required",
    )?;
    db::approved(&mut tx.db, a, tenant, &job).await?;
    db::require_dispatch(a, &job)?;
    db::inputs(&mut tx.db, tenant, &job).await?;
    let (preview, first) = future_schedule_preview(&mut tx.db, &mut timing, 10).await?;
    let definition = if options.is_some() {
        Some(serde_json::to_value(job)?)
    } else {
        None
    };
    let options = options.map(serde_json::to_value).transpose()?;
    let revision: i64 = sqlx::query_scalar(
        "UPDATE schedules SET definition=COALESCE($3,definition),timing=$4,next_at=$5,         options=COALESCE($6,options),revision=revision+1,control_revision=control_revision+1
         WHERE id=$1 AND tenant=$2 RETURNING revision",
    )
    .bind(id)
    .bind(tenant)
    .bind(definition)
    .bind(serde_json::to_value(timing)?)
    .bind(first)
    .bind(options)
    .fetch_one(&mut *tx.db)
    .await?;
    db::event(
        &mut tx.db,
        "schedule.edited",
        id,
        json!({"revision":revision,"next":first}),
    )
    .await?;
    check_deadline(&mut tx.db, first, Expiry::Schedule).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"schedule":id,"revision":revision,"next":preview}),
    ))
}

pub(crate) async fn resume_schedule(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
    Query(guard): Query<ScheduleControlRevision>,
) -> R<Json<Value>> {
    change_schedule_state(&a, &h, id, false, guard).await
}

#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScheduleControlRevision {
    pub(crate) if_control_revision: Option<i64>,
}

async fn change_schedule_state(
    a: &App,
    h: &HeaderMap,
    id: Uuid,
    pause: bool,
    guard: ScheduleControlRevision,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(a, h, true).await?;
    let expected = guard.if_control_revision;
    ensure_api(
        expected.is_none_or(|version| version > 0),
        "invalid schedule control revision",
    )?;
    type SavedScheduleControl = (bool, i64, Value, Option<UtcInstant>, Value);
    let current: Option<SavedScheduleControl> = sqlx::query_as(
        "SELECT paused,control_revision,timing,next_at,definition
         FROM schedules WHERE tenant=$1 AND id=$2 FOR UPDATE",
    )
    .bind(tenant)
    .bind(id)
    .fetch_optional(&mut *tx.db)
    .await?;
    let Some((paused, version, raw, mut next_at, definition)) = current else {
        if pause && expected.is_none() {
            tx.commit().await?;
            return Ok(Json(json!({"paused":0})));
        }
        return Err(sqlx::Error::RowNotFound.into());
    };
    if expected.is_some_and(|expected| expected != version) {
        return Err(ScheduleConflict::ControlRevision.into());
    }
    let mut updated_timing = None;
    let mut resumed_at = None;
    if paused && !pause {
        db::require_dispatch(a, &serde_json::from_value(definition)?)?;
        let mut timing: Timing = serde_json::from_value(raw)?;
        ensure_api(
            !matches!(timing, Timing::Immediate),
            "future timing required",
        )?;
        let (_, when) = future_schedule_preview(&mut tx.db, &mut timing, 1).await?;
        updated_timing = Some(serde_json::to_value(timing)?);
        resumed_at = Some(when);
        next_at = Some(when);
    }
    if pause != paused || expected.is_some() {
        let revision: i64 = sqlx::query_scalar(
            "UPDATE schedules SET paused=$3,next_at=$4,timing=COALESCE($5,timing),
             control_revision=control_revision+1 WHERE id=$1 AND tenant=$2 RETURNING control_revision",
        )
        .bind(id)
        .bind(tenant)
        .bind(pause)
        .bind(next_at)
        .bind(updated_timing)
        .fetch_one(&mut *tx.db)
        .await?;
        if pause && !paused {
            db::event(
                &mut tx.db,
                "schedule.paused",
                id,
                json!({"account":tenant,"control_revision":revision}),
            )
            .await?;
        } else if let Some(when) = resumed_at {
            db::event(
                &mut tx.db,
                "schedule.resumed",
                id,
                json!({"next":when,"control_revision":revision}),
            )
            .await?;
            check_deadline(&mut tx.db, when, Expiry::Schedule).await?;
        }
    }
    tx.commit().await?;
    Ok(Json(if pause {
        json!({"paused":1})
    } else {
        json!({"next":next_at})
    }))
}

#[cfg(test)]
mod receipt_tests {
    use super::*;

    #[test]
    fn schedule_control_query_accepts_one_exact_revision() {
        let uri: axum::http::Uri = "/?if_control_revision=9223372036854775806".parse().unwrap();
        let Query(guard) = Query::<ScheduleControlRevision>::try_from_uri(&uri).unwrap();
        assert_eq!(guard.if_control_revision, Some(i64::MAX - 1));
        for uri in [
            "/?if_control_revision=1&if_control_revision=2",
            "/?revision=1",
            "/?if_control_revision=9223372036854775808",
        ] {
            let uri = uri.parse().unwrap();
            assert!(Query::<ScheduleControlRevision>::try_from_uri(&uri).is_err());
        }
    }
    #[test]
    fn submissions_require_one_identity_and_one_request_id() {
        let mut headers = HeaderMap::new();
        let credential = "a".repeat(64);
        let key = Uuid::new_v4();
        headers.insert(
            "authorization",
            format!("Bearer {credential}").parse().unwrap(),
        );
        headers.insert("idempotency-key", key.to_string().parse().unwrap());
        assert_eq!(bearer(&headers).ok(), Some(digest(credential.as_bytes())));
        assert_eq!(request_id(&headers).ok(), Some(key));

        headers.append(
            "authorization",
            format!("Bearer {}", "b".repeat(64)).parse().unwrap(),
        );
        headers.append(
            "idempotency-key",
            Uuid::new_v4().to_string().parse().unwrap(),
        );
        assert!(bearer(&headers).is_err());
        assert!(request_id(&headers).is_err());
    }

    #[test]
    fn measured_usage_fits_elapsed_and_quota() {
        let elapsed = time::Duration::seconds(10);
        assert!(usage_plausible(40_000_000, 4000, 60, elapsed));
        assert!(usage_plausible(3000, 1, 1, elapsed));
        assert!(!usage_plausible(3001, 1, 1, elapsed));
        assert!(!usage_plausible(42_000_000, 4000, 60, elapsed));
        assert!(!usage_plausible(20_000_000, 1000, 10, elapsed * 3));
        assert!(!usage_plausible(0, 1000, 60, -elapsed));
        assert!(!usage_plausible(
            0,
            1000,
            60,
            time::Duration::nanoseconds(-1)
        ));
        assert!(!usage_plausible(0, 1000, 60, time::Duration::MAX));
        assert!(!usage_plausible(-1, 1000, 60, elapsed));
    }
}
