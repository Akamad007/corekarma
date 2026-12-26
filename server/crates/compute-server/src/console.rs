//! Same-origin console. Only routes using web_consumer accept the customer session in place of a bearer.
use crate::{
    App,
    api::{self, Expiry, R},
    consumer_tokens, db,
};
use anyhow::{Context, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use compute_protocol::clock::UtcInstant;
use compute_protocol::domain::{digest, hash_ok};
use rand::RngCore;
use serde_json::{Value, json};
use uuid::Uuid;

const COOKIE: &str = "__Host-pool-console";
const SESSION_VIEW: &str = "x-compute-session-view";
pub(super) type Session = (Uuid, String, UtcInstant);

#[derive(Debug)]
pub(super) struct SessionChanged;

impl std::fmt::Display for SessionChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("browser session changed")
    }
}

impl std::error::Error for SessionChanged {}

async fn shell() -> Html<&'static str> {
    Html(include_str!("console/index.html"))
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/", get(shell))
        .route("/admin", get(shell))
        .route("/admin/", get(shell))
        .route("/schedule-timing.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript")], include_str!("../../../vendor/compute-protocol/web/schedule-timing.js")) }))
    .route("/attempt-activity.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript")], include_str!("../../../vendor/compute-protocol/web/attempt-activity.js")) }))
    .route("/machine-directory.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript")], include_str!("../../../vendor/compute-protocol/web/machine-directory.js")) }))
    .route("/job-copy-history.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript")], include_str!("../../../vendor/compute-protocol/web/job-copy-history.js")) }))
        .route("/usage-history.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript")], include_str!("../../../vendor/compute-protocol/web/usage-history.js")) }))
      .route("/checkout-recovery.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript")], include_str!("../../../vendor/compute-protocol/web/checkout-recovery.js")) }))
    .route("/workspace.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript")], include_str!("console/workspace.js")) }))
        .route("/console/workspace", get(workspace_data))
        .route("/console/attempts/{id}", get(attempt_summary))
        .route("/console/attempts/{id}/transfers", get(attempt_transfers))
        .route("/console/schedule-preview", post(schedule_preview))
        .route("/console.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript")], include_str!("console/app.js")) }))
        .route("/server-signin.js", get(|| async { ([(header::CONTENT_TYPE, "application/javascript")], include_str!("console/generated/server-signin.js")) }))
        .route("/console.css", get(|| async { ([(header::CONTENT_TYPE, "text/css")], include_str!("console/app.css")) }))
        .route("/console/session", get(check_session).post(login))
        .route("/console/browser-sessions", get(crate::console_sessions::list))
        .route("/console/browser-sessions/{id}/revoke", post(crate::console_sessions::revoke))
        .route("/console/password-session", post(crate::console_password::login::<false>).layer(DefaultBodyLimit::max(8192)))
        .route("/console/admin/password-session", post(crate::console_password::login::<true>).layer(DefaultBodyLimit::max(8192)))
        .route("/console/invitation/accept", post(crate::console_password::accept_invitation).layer(DefaultBodyLimit::max(8192)))
        .route("/console/admin/invitations", get(crate::console_admin::invitations).post(crate::console_admin::invite).layer(DefaultBodyLimit::max(2048)))
        .route("/console/admin/invitations/{id}/revoke", post(crate::console_admin::revoke_invitation))
        .route("/console/admin/accounts/{account}/manage", post(crate::console_admin::manage_customer).layer(DefaultBodyLimit::max(4096)))
        .route("/console/admin/accounts/{account}/credit-grants", post(crate::console_admin::grant_credits).layer(DefaultBodyLimit::max(2048)))
        .route("/console/admin/database", get(crate::console_database::inventory))
        .route("/console/admin/database/{table}", get(crate::console_database::browse).post(crate::console_database::change).layer(DefaultBodyLimit::max(4096)))
        .route("/console/signup", post(crate::console_password::signup).layer(DefaultBodyLimit::max(8192)))
        .route("/console/settings", get(crate::console_password::settings))
        .route("/console/admin", get(crate::console_admin::records))
    .route("/console/admin/jobs/{job}/investigation", get(crate::console_admin::job_investigation))
        .route(
            "/console/admin/catalog",
            get(crate::console_catalog::list)
                .post(crate::console_catalog::publish)
                .layer(DefaultBodyLimit::max(crate::console_catalog::REVIEW_LIMIT)),
        )
        .route(
            "/console/admin/catalog/preview",
            post(crate::console_catalog::preview)
                .layer(DefaultBodyLimit::max(crate::console_catalog::REVIEW_LIMIT)),
        )
        .route(
            "/console/admin/catalog/{name}/{version}/revoke",
            post(crate::console_catalog::revoke),
        )
        .route(
            "/console/admin/accounts/{account}/activity",
            get(crate::console_admin::customer_activity),
        )
        .route(
            "/console/admin/accounts/{account}/access",
            post(crate::console_admin::account_access).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/console/admin/providers/{node}/approve-capacity",
            post(crate::console_admin::approve_capacity).layer(DefaultBodyLimit::max(1024)))
        .route("/console/admin/providers/{node}/revoke", post(crate::console_admin::revoke_provider))
        .route("/console/admin/accounts/{account}/provider-enrollment", post(crate::console_admin::provider_enrollment))
        .route("/console/capacity", get(crate::console_admin::capacity))
        .route("/console/client-token", post(client_token))
        .route("/console/client-tokens", get(client_tokens))
        .route("/console/client-tokens/{id}/revoke", post(revoke_client_token))
        .route("/console/logout", post(logout))
        .route("/console/overview", get(overview))
        .layer(axum::middleware::map_response(|mut r: Response| async move {
            let h = r.headers_mut();
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
            h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
                "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"));
            r
        }))
}

pub(super) fn browser_request(h: &HeaderMap, mutation: bool) -> anyhow::Result<()> {
    ensure!(
        api::single_header(h, "x-compute-console") == Some("1"),
        "console header required"
    );
    if mutation || h.contains_key(header::ORIGIN) {
        let host = api::single_header(h, "host").context("one host required")?;
        let origin = api::single_header(h, "origin").context("one origin required")?;
        ensure!(
            !host.is_empty()
                && !host
                    .bytes()
                    .any(|b| b.is_ascii_whitespace() || b",@/%?#\\".contains(&b)),
            "invalid host"
        );
        let expected = reqwest::Url::parse(&format!("https://{host}"))?;
        ensure!(
            expected.origin().ascii_serialization() == origin,
            "same-origin HTTPS required"
        );
    } else if h.contains_key(header::HOST) {
        ensure!(api::single_header(h, "host").is_some(), "one host required");
    }
    Ok(())
}

pub(super) fn cookie_digest(h: &HeaderMap) -> Option<String> {
    let mut matches = h
        .get_all(header::COOKIE)
        .iter()
        .map(|v| v.to_str().ok())
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .flat_map(|s| s.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .filter(|(k, _)| *k == COOKIE);
    let (_, secret) = matches.next()?;
    (matches.next().is_none() && hash_ok(secret)).then(|| digest(secret.as_bytes()))
}

fn cookie(value: &str, seconds: i64) -> String {
    format!("{COOKIE}={value}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={seconds}")
}

// A tab can compare this value without receiving the cookie or its stored digest.
fn session_view(key: &str) -> String {
    digest(format!("compute-pool/console-view/v1:{key}").as_bytes())
}

pub(super) fn session_key(h: &HeaderMap) -> R<Option<String>> {
    let key = cookie_digest(h);
    if let Some(key) = &key
        && h.contains_key(SESSION_VIEW)
        && api::single_header(h, SESSION_VIEW) != Some(session_view(key).as_str())
    {
        return Err(SessionChanged.into());
    }
    Ok(key)
}

// Call after session_key, which already rejects a mismatched or repeated view.
pub(super) fn require_session_view(h: &HeaderMap) -> R<()> {
    if !h.contains_key(SESSION_VIEW) {
        return Err(SessionChanged.into());
    }
    Ok(())
}

async fn check_session(State(a): State<App>, h: HeaderMap) -> R<StatusCode> {
    browser_request(&h, false)?;
    let Some(key) = session_key(&h)? else {
        return Ok(StatusCode::UNAUTHORIZED);
    };
    let mut tx = a.pg.begin().await?;
    let status = if active_session(&mut tx, &key).await?.is_some() {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::UNAUTHORIZED
    };
    tx.commit().await?;
    Ok(status)
}

async fn login(State(a): State<App>, h: HeaderMap) -> R<Response> {
    browser_request(&h, true)?;
    let credential = api::bearer(&h)?;
    let mut tx = a.pg.begin().await?;
    // Suspension and credential removal take the account lock first. Do not
    // hold the token lock while waiting for an administrator to release it.
    let Some(session) = sqlx::query_as::<_, Session>(
        "WITH owner AS MATERIALIZED (
             SELECT a.id,a.password_generation FROM accounts a JOIN tokens t ON t.account=a.id
             WHERE t.digest=$1 AND NOT a.disabled FOR SHARE OF a
         )
         SELECT a.id,t.scope,LEAST(t.expires,clock_timestamp()+interval '15 minutes')
         FROM owner a JOIN tokens t ON t.account=a.id
         WHERE t.digest=$1 AND t.scope IN ('consumer','audit') AND NOT t.consumed
           AND t.expires>clock_timestamp() AND (t.password_generation IS NULL OR t.password_generation=a.password_generation)
         FOR UPDATE OF t")
        .bind(&credential).fetch_optional(&mut *tx).await? else {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    };
    create_session(tx, &h, session, Some(&credential), false).await
}

pub(super) async fn create_session(
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    h: &HeaderMap,
    (account, scope, expiry): Session,
    credential: Option<&str>,
    admin_database: bool,
) -> R<Response> {
    let password_account = credential.is_none().then_some(account);
    sqlx::query("DELETE FROM console_sessions WHERE digest IN
            (SELECT digest FROM console_sessions WHERE expires<=clock_timestamp() ORDER BY expires LIMIT 64 FOR UPDATE SKIP LOCKED)")
        .execute(&mut *tx)
        .await?;
    if let Some(old) = cookie_digest(h) {
        sqlx::query("DELETE FROM console_sessions WHERE digest=$1 AND (credential=$2 OR password_account=$3)")
            .bind(old)
            .bind(credential)
            .bind(password_account)
            .execute(&mut *tx)
            .await?;
    }
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM console_sessions WHERE (credential=$1 OR password_account=$2) AND expires>clock_timestamp()",
    )
    .bind(credential)
    .bind(password_account)
    .fetch_one(&mut *tx)
    .await?;
    if active >= 8 {
        return Ok(StatusCode::TOO_MANY_REQUESTS.into_response());
    }
    let mut secret = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut secret);
    let secret = hex::encode(secret);
    sqlx::query("INSERT INTO console_sessions(digest,credential,expires,account,scope,password_account,admin_database) VALUES($1,$2,$3,$4,$5,$6,$7)")
        .bind(digest(secret.as_bytes()))
        .bind(credential)
        .bind(expiry)
        .bind(account)
        .bind(&scope)
        .bind(password_account)
        .bind(admin_database)
        .execute(&mut *tx)
        .await?;
    db::event(
        &mut tx,
        "console.login",
        account,
        json!({"scope":scope,"admin_database":admin_database}),
    )
    .await?;
    api::check_deadline(&mut tx, expiry, Expiry::Credential).await?;
    tx.commit().await?;
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, cookie(&secret, 900))],
    )
        .into_response())
}

async fn logout(State(a): State<App>, h: HeaderMap) -> R<Response> {
    browser_request(&h, true)?;
    if let Some(key) = session_key(&h)? {
        let mut tx = a.pg.begin().await?;
        let who: Option<Uuid> =
            sqlx::query_scalar("DELETE FROM console_sessions WHERE digest=$1 RETURNING account")
                .bind(key)
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(who) = who {
            db::event(&mut tx, "console.logout", who, json!({})).await?;
        }
        tx.commit().await?;
    }
    // The cookie is inert after revocation. Clearing it here could overwrite
    // a fresh sign-in if an earlier logout response arrives last.
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub(super) async fn active_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    key: &str,
) -> R<Option<Session>> {
    // Account first for both login methods, then re-read the credential and
    // session after any lock wait. A password session needs only two queries.
    let owner: Option<(Uuid, bool, i64)> = sqlx::query_as(
        "SELECT a.id,s.password_account IS NOT NULL,a.password_generation
         FROM accounts a JOIN console_sessions s ON s.account=a.id
         WHERE s.digest=$1 AND NOT a.disabled FOR SHARE OF a",
    )
    .bind(key)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((account, password, generation)) = owner else {
        return Ok(None);
    };
    if password {
        return Ok(sqlx::query_as(
            "SELECT p.account,p.scope,s.expires FROM console_sessions s JOIN console_passwords p ON s.password_account=p.account
             WHERE s.digest=$1 AND p.account=$2 AND s.scope=p.scope AND s.expires>clock_timestamp() FOR SHARE OF s,p",
        )
        .bind(key)
        .bind(account)
        .fetch_optional(&mut **tx)
        .await?);
    }
    Ok(sqlx::query_as(
        "SELECT t.account,t.scope,LEAST(t.expires,s.expires) FROM tokens t JOIN console_sessions s ON s.credential=t.digest
         WHERE s.digest=$1 AND s.scope=t.scope AND s.account=$2 AND t.account=$2 AND t.scope IN ('consumer','audit') AND NOT t.consumed
           AND s.expires>clock_timestamp() AND t.expires>clock_timestamp() AND (t.password_generation IS NULL OR t.password_generation=$3)
         FOR SHARE OF t,s",
    )
    .bind(key)
    .bind(account)
    .bind(generation)
    .fetch_optional(&mut **tx)
    .await?)
}

async fn workspace_data(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let (mut tx, account) = api::web_consumer(&a, &h, false).await?;
    let access = crate::account_capacity::pools(&mut tx.db, account).await?;
    let inputs: Value = sqlx::query_scalar(
        "SELECT COALESCE(jsonb_agg(to_jsonb(i) ORDER BY i.sha),'[]')
         FROM (SELECT sha,bytes FROM artifacts WHERE tenant=$1 AND peer IS NOT NULL
               AND recipient IS NOT NULL ORDER BY sha LIMIT 100) i",
    )
    .bind(account)
    .fetch_one(&mut *tx.db)
    .await?;
    tx.commit().await?;
    let pools: Vec<&str> = access.iter().map(|pool| pool.name.as_str()).collect();
    Ok(Json(
        json!({"pools":pools,"pool_access":access,"inputs":inputs}),
    ))
}

pub(crate) async fn attempt_summary(
    State(a): State<App>,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
) -> R<Json<Value>> {
    let (mut tx, account) = api::web_consumer(&a, &h, false).await?;
    let data: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'job',j.id,'attempt',a.id,'node',a.node,'state',a.state,
            'resources',a.manifest->'resources','input_sha256',a.manifest#>>'{shard,input_sha256}',
            'assigned_at',a.manifest->'issued','started_at',a.started_at,
            'result_available_at',a.result_available_at,'reconnect_until',a.recover_until,
            'lease_expires',a.expires,'pickup_until',a.result_until,
                 'cpu_us',a.receipt->'cpu_us','tariff',a.manifest->'quote',
                 'gpu_usage',a.receipt->'gpu',
                 'gpu_memory_failure',gpu_memory_failure_detail(a.id),
            'charge_base_units',h.charged::text,'settlement',h.state,
            'activity',compute_attempt_activity(a.id),
            'elapsed_seconds',CASE WHEN a.result_available_at IS NOT NULL AND a.started_at IS NOT NULL
                THEN extract(epoch FROM a.result_available_at-a.started_at) END
         )
         FROM attempts a JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job
         JOIN nodes n ON a.node=n.id LEFT JOIN holds h ON a.id=h.attempt
         WHERE a.id=$1 AND (j.tenant=$2 OR n.owner_id=$2)",
    )
    .bind(id)
    .bind(account)
    .fetch_one(&mut *tx.db)
    .await?;
    tx.commit().await?;
    Ok(Json(data))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AttemptTransferQuery {
    pub(crate) after: Option<Uuid>,
}

#[derive(serde::Serialize, sqlx::FromRow)]
struct BrowserTransfer {
    id: Uuid,
    kind: String,
    issued_at: UtcInstant,
    source_admitted_at: Option<UtcInstant>,
    source_reported_at: Option<UtcInstant>,
    receipt_at: Option<UtcInstant>,
    validation_rejected_at: Option<UtcInstant>,
    verified_output: bool,
    resume_offset_bytes: Option<i32>,
    segment_bytes: Option<i32>,
}

#[derive(serde::Serialize)]
pub(crate) struct AttemptTransferPage {
    version: u32,
    attempt: Uuid,
    transfers: Vec<BrowserTransfer>,
    next_after: Option<Uuid>,
}

pub(crate) async fn attempt_transfers(
    State(a): State<App>,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
    Query(page): Query<AttemptTransferQuery>,
) -> R<Json<AttemptTransferPage>> {
    const PAGE_SIZE: usize = 25;
    let (mut tx, account) = api::web_consumer(&a, &h, false).await?;
    let task: Uuid = sqlx::query_scalar(
        "SELECT t.id FROM attempts a JOIN tasks t ON t.id=a.task JOIN jobs j ON j.id=t.job
         JOIN nodes n ON n.id=a.node
         WHERE a.id=$1 AND (j.tenant=$2 OR n.owner_id=$2)
           AND ($3::uuid IS NULL OR EXISTS (
                SELECT 1 FROM transfer_grants g WHERE g.id=$3 AND g.attempt=a.id))",
    )
    .bind(id)
    .bind(account)
    .bind(page.after)
    .fetch_one(&mut *tx.db)
    .await?;
    // Select an allowlist of receipt metadata for the same-origin browser.
    // The bearer-authenticated evidence endpoint handles signed proof exports.
    let mut transfers: Vec<BrowserTransfer> = sqlx::query_as(
        "SELECT g.id,g.kind,g.issued_at,
            ad.observed_at AS source_admitted_at,s.observed_at AS source_reported_at,
            r.observed_at AS receipt_at,v.observed_at AS validation_rejected_at,
            COALESCE(t.accepted=g.attempt AND t.delivery_receipt->'permit'=g.permit,false) AS verified_output,
            (segment.body->>'offset')::integer AS resume_offset_bytes,
            (segment.body#>>'{permit,bytes}')::integer-(segment.body->>'offset')::integer AS segment_bytes
         FROM transfer_grants g JOIN tasks t ON t.id=$3
         LEFT JOIN transfer_grants cursor ON cursor.id=$2 AND cursor.attempt=$1
         LEFT JOIN transfer_admissions ad ON ad.transfer=g.id
         LEFT JOIN transfer_source_reports s ON s.transfer=g.id
         LEFT JOIN transfer_receipts r ON r.transfer=g.id
         LEFT JOIN validation_rejections v ON v.transfer=g.id
         LEFT JOIN LATERAL (
            SELECT (r.receiver_proof->>'payload')::jsonb AS body
            WHERE r.receiver_proof->>'purpose'='peer-result-segment-received-v1'
         ) segment ON true
         WHERE g.attempt=$1 AND ($2::uuid IS NULL OR (g.issued_at,g.id)>(cursor.issued_at,cursor.id))
         ORDER BY g.issued_at,g.id LIMIT $4",
    )
    .bind(id)
    .bind(page.after)
    .bind(task)
    .bind((PAGE_SIZE + 1) as i64)
    .fetch_all(&mut *tx.db)
    .await?;
    let next_after = (transfers.len() > PAGE_SIZE).then(|| transfers[PAGE_SIZE - 1].id);
    transfers.truncate(PAGE_SIZE);
    tx.commit().await?;
    Ok(Json(AttemptTransferPage {
        version: 1,
        attempt: id,
        transfers,
        next_after,
    }))
}

async fn schedule_preview(
    State(a): State<App>,
    h: HeaderMap,
    Json(timing): Json<compute_protocol::schedule::Timing>,
) -> R<Json<Vec<UtcInstant>>> {
    let (tx, _) = api::web_consumer(&a, &h, true).await?;
    let dates = compute_protocol::schedule::upcoming(&timing, UtcInstant::now(), 10)?;
    tx.commit().await?;
    Ok(Json(dates))
}

async fn overview(State(a): State<App>, h: HeaderMap) -> R<Response> {
    browser_request(&h, false)?;
    let Some(key) = session_key(&h)? else {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    };
    let mut tx = a.pg.begin().await?;
    let session = active_session(&mut tx, &key).await?;
    let Some((who, scope, expires)) = session else {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    };
    let audit = matches!(scope.as_str(), "audit" | "admin");
    let account_name: String = sqlx::query_scalar("SELECT name FROM accounts WHERE id=$1")
        .bind(who)
        .fetch_one(&mut *tx)
        .await?;
    if scope == "admin" {
        let admin_database: bool =
            sqlx::query_scalar("SELECT admin_database FROM console_sessions WHERE digest=$1")
                .bind(&key)
                .fetch_one(&mut *tx)
                .await?;
        let customers: Value = sqlx::query_scalar(
            "SELECT jsonb_build_object('total',count(*),
              'active',count(*) FILTER (WHERE NOT a.disabled),
              'suspended',count(*) FILTER (WHERE a.disabled))
             FROM accounts a LEFT JOIN console_passwords p ON p.account=a.id
             WHERE a.id<>$1 AND p.scope IS DISTINCT FROM 'admin'",
        )
        .bind(crate::billing::ISSUER)
        .fetch_one(&mut *tx)
        .await?;
        db::event(&mut tx, "console.audit_viewed", who, json!({})).await?;
        api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
        tx.commit().await?;
        return Ok(Json(json!({
            "account": who, "account_name": account_name, "scope": scope, "expires": expires,
            "session_view": session_view(&key),
            "customers": customers, "admin_database":admin_database
        }))
        .into_response());
    }
    let setup: Option<Value> = if scope == "consumer" {
        sqlx::query_scalar(
            "SELECT jsonb_build_object(
                'has_node',EXISTS(SELECT FROM nodes WHERE owner_id=$1 AND NOT revoked),
                'has_inputs',EXISTS(SELECT FROM artifacts WHERE tenant=$1 AND peer IS NOT NULL AND recipient IS NOT NULL),
                'has_peer',EXISTS(SELECT FROM artifacts WHERE tenant=$1 AND peer IS NOT NULL),
                'contribution_credits',$2::boolean,
                'registration_bonus_status',COALESCE(
                    (SELECT CASE WHEN node IS NULL THEN 'legacy_grant' ELSE 'awarded' END
                     FROM registration_credits WHERE account=$1),
                    CASE WHEN $2 THEN 'pending' ELSE 'disabled' END))",
        )
        .bind(who).bind(a.contribution_credits).fetch_optional(&mut *tx).await?
    } else {
        None
    };
    let can_issue_client_token =
        scope == "consumer" && password_session(&mut tx, &key, who).await?;
    let jobs: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id',id,'created',created,'template',definition->>'template','cancelled',cancelled)
         FROM jobs WHERE tenant=$1 OR $2 ORDER BY created DESC,id LIMIT 50")
        .bind(who).bind(audit).fetch_all(&mut *tx).await?;
    let nodes: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id',id,'label',label,'last_seen',last_seen,'revoked',revoked,'draining',draining)
         FROM nodes WHERE owner_id=$1 OR $2 ORDER BY last_seen DESC NULLS LAST,id LIMIT 50")
        .bind(who).bind(audit).fetch_all(&mut *tx).await?;
    let wallets: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('asset',asset,'balance',balance::text,'held',held::text)
         FROM wallets WHERE account=$1 ORDER BY asset",
    )
    .bind(who)
    .fetch_all(&mut *tx)
    .await?;
    if audit {
        db::event(&mut tx, "console.audit_viewed", who, json!({})).await?;
    }
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    let mut overview = json!({"account":who,"account_name":account_name,"scope":scope,"expires":expires,"session_view":session_view(&key),"jobs":jobs,"nodes":nodes,"wallets":wallets,"can_issue_client_token":can_issue_client_token});
    if let Some(Value::Object(fields)) = setup {
        overview.as_object_mut().unwrap().extend(fields);
    }
    Ok(Json(overview).into_response())
}

async fn password_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    digest: &str,
    who: Uuid,
) -> R<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM console_sessions WHERE digest=$1 AND password_account=$2)",
    )
    .bind(digest)
    .bind(who)
    .fetch_one(&mut **tx)
    .await?)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientTokenQuery {
    #[serde(default)]
    access: consumer_tokens::Access,
}

// Only password-authenticated customers can administer their account's
// clients. A stolen work token can create a session, but cannot manage peers.
async fn token_owner(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    h: &HeaderMap,
    require_view: bool,
) -> R<(Uuid, UtcInstant)> {
    let unauthorized = || api::Denial(StatusCode::UNAUTHORIZED, "customer sign-in required");
    let key = session_key(h)?.ok_or_else(unauthorized)?;
    if require_view {
        require_session_view(h)?;
    }
    let (who, scope, expires) = active_session(tx, &key).await?.ok_or_else(unauthorized)?;
    if scope != "consumer" || !password_session(tx, &key, who).await? {
        return Err(api::Denial(StatusCode::FORBIDDEN, "customer password required").into());
    }
    Ok((who, expires))
}

async fn client_tokens(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    browser_request(&h, false)?;
    let mut tx = a.pg.begin().await?;
    let (who, expires) = token_owner(&mut tx, &h, true).await?;
    let tokens: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id',id,'scope',scope,'issued_at',issued_at,'expires',expires,'source',source)
         FROM active_client_tokens WHERE account=$1 ORDER BY issued_at DESC NULLS LAST,id",
    )
    .bind(who)
    .fetch_all(&mut *tx)
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"limit":consumer_tokens::ACTIVE_LIMIT,"tokens":tokens}),
    ))
}

async fn revoke_client_token(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> R<StatusCode> {
    browser_request(&h, true)?;
    let mut tx = a.pg.begin().await?;
    let (who, expires) = token_owner(&mut tx, &h, true).await?;
    // Deletion also closes sessions authenticated by this exact token.
    // Replay, expiry and another account's ID are indistinguishable.
    let scope: Option<String> = sqlx::query_scalar(
        "DELETE FROM tokens WHERE account=$1 AND management_id=$2
         AND scope IN ('consumer','consumer_read') AND NOT consumed
         AND expires>statement_timestamp() RETURNING scope",
    )
    .bind(who)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(scope) = scope {
        db::event(
            &mut tx,
            "console.client_token_revoked",
            who,
            json!({"token_id":id,"scope":scope}),
        )
        .await?;
    }
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn client_token(
    State(a): State<App>,
    h: HeaderMap,
    Query(request): Query<ClientTokenQuery>,
) -> R<Response> {
    browser_request(&h, true)?;
    let mut tx = a.pg.begin().await?;
    let (who, expires) = token_owner(&mut tx, &h, false).await?;
    let token = consumer_tokens::issue(
        tx,
        who,
        consumer_tokens::Origin::PasswordSession { expires },
        request.access,
    )
    .await?;
    Ok(
        Json(json!({"id":token.id,"token":token.secret,"expires":token.expires,"scope":request.access.scope()}))
            .into_response(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use sqlx::Executor;

    fn browser() -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "pool.test:9443".parse().unwrap());
        h.insert(header::ORIGIN, "https://pool.test:9443".parse().unwrap());
        h.insert("x-compute-console", "1".parse().unwrap());
        h
    }

    #[test]
    fn browser_boundaries() {
        let mut h = browser();
        assert!(browser_request(&h, true).is_ok());
        for mutation in [true, false] {
            for name in ["host", "origin", "x-compute-console"] {
                for extra in [h[name].clone(), HeaderValue::from_static("other")] {
                    let mut duplicated = h.clone();
                    duplicated.append(name, extra);
                    assert!(browser_request(&duplicated, mutation).is_err());
                }
            }
        }
        let mut normalized = browser();
        normalized.insert(header::HOST, "POOL.test:443".parse().unwrap());
        normalized.insert(header::ORIGIN, "https://pool.test".parse().unwrap());
        assert!(browser_request(&normalized, true).is_ok());
        for bad in ["pool.test,other", "pool.test/path", "user@pool.test"] {
            normalized.insert(header::HOST, bad.parse().unwrap());
            assert!(browser_request(&normalized, true).is_err());
        }
        h.insert(header::ORIGIN, "https://other.test".parse().unwrap());
        assert!(browser_request(&h, true).is_err());
        h.remove("x-compute-console");
        assert!(browser_request(&h, false).is_err());
        let cookie = format!("{COOKIE}={}", "a".repeat(64));
        h.insert(header::COOKIE, cookie.parse().unwrap());
        assert!(cookie_digest(&h).is_some());
        h.append(header::COOKIE, cookie.parse().unwrap());
        assert!(cookie_digest(&h).is_none());
    }

    async fn signin(a: &App, token: &str) -> anyhow::Result<(StatusCode, HeaderMap)> {
        let mut h = browser();
        h.insert(header::AUTHORIZATION, format!("Bearer {token}").parse()?);
        let r = login(State(a.clone()), h.clone())
            .await
            .map_err(|_| anyhow::anyhow!("login error"))?;
        h.remove(header::AUTHORIZATION);
        if let Some(v) = r.headers().get(header::SET_COOKIE) {
            let cookie = v.to_str()?;
            for attr in ["; Secure", "; HttpOnly", "; SameSite=Strict", "; Path=/"] {
                assert!(cookie.contains(attr));
            }
            h.insert(header::COOKIE, cookie.split(';').next().unwrap().parse()?);
        }
        Ok((r.status(), h))
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL schemas in DATABASE_URL"]
    async fn containment_serializes_issuance_and_rolls_back_without_audit() -> R<()> {
        use crate::console_admin::{CustomerChange, manage_customer};
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let admin = Uuid::new_v4();
        let user = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'operator'),($2,'customer')")
            .bind(admin)
            .bind(user)
            .execute(&app.pg)
            .await?;
        sqlx::query(
            "INSERT INTO console_passwords(account,verifier,scope) VALUES($1,'unused','admin')",
        )
        .bind(admin)
        .execute(&app.pg)
        .await?;
        let mut h = browser();
        h.insert(
            header::COOKIE,
            format!("{COOKIE}={}", "a".repeat(64)).parse()?,
        );
        let key = cookie_digest(&h).unwrap();
        sqlx::query(
            "INSERT INTO console_sessions(digest,account,password_account,scope,expires)
                     VALUES($1,$2,$2,'admin',now()+interval '10 minutes')",
        )
        .bind(&key)
        .bind(admin)
        .execute(&app.pg)
        .await?;
        let contain = |headers| {
            manage_customer(
                State(app.clone()),
                headers,
                Path(user),
                Json(CustomerChange::ContainAccount),
            )
        };
        assert_eq!(
            contain(h.clone())
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::CONFLICT
        );
        h.insert(SESSION_VIEW, session_view(&key).parse()?);

        let secret = "b".repeat(64);
        sqlx::query("INSERT INTO tokens(digest,account,scope,expires)
                     SELECT digest,$1,scope,now()+interval '5 minutes' FROM
                     (VALUES ($2,'consumer'),('setup','enroll'),('retained','metrics')) t(digest,scope)")
            .bind(user).bind(digest(secret.as_bytes())).execute(&app.pg).await?;
        let (status, session) = signin(&app, &secret).await?;
        assert_eq!(status, StatusCode::NO_CONTENT);
        app.pg.execute("ALTER TABLE outbox ADD CONSTRAINT fail_audit CHECK(kind <> 'console.account_contained')").await?;
        assert!(contain(h.clone()).await.is_err());
        app.pg
            .execute("ALTER TABLE outbox DROP CONSTRAINT fail_audit")
            .await?;
        assert_eq!(
            check_session(State(app.clone()), session.clone()).await?,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tokens WHERE account=$1")
                .bind(user)
                .fetch_one(&app.pg)
                .await?,
            3
        );

        // A login must wait for suspension without holding either the token or session lock.
        let mut lock = app.pg.begin().await?;
        let pid: i32 =
            sqlx::query_scalar("SELECT pg_backend_pid() FROM accounts WHERE id=$1 FOR UPDATE")
                .bind(user)
                .fetch_one(&mut *lock)
                .await?;
        let login = tokio::spawn({
            let app = app.clone();
            let secret = secret.clone();
            async move { signin(&app, &secret).await }
        });
        crate::qualification::wait_for_lock(&app, pid).await?;
        sqlx::query("SELECT digest FROM tokens WHERE account=$1 FOR UPDATE NOWAIT")
            .bind(user)
            .fetch_all(&mut *lock)
            .await?;
        lock.commit().await?;
        assert_eq!(login.await??.0, StatusCode::NO_CONTENT);

        let mut issuance = app.pg.begin().await?;
        let pid: i32 =
            sqlx::query_scalar("SELECT pg_backend_pid() FROM accounts WHERE id=$1 FOR SHARE")
                .bind(user)
                .fetch_one(&mut *issuance)
                .await?;
        let pending = tokio::spawn(contain(h.clone()));
        crate::qualification::wait_for_lock(&app, pid).await?;
        let issued = consumer_tokens::issue(
            issuance,
            user,
            consumer_tokens::Origin::PasswordSession {
                expires: UtcInstant::now() + time::Duration::minutes(5),
            },
            consumer_tokens::Access::ReadOnly,
        )
        .await?;
        assert_eq!(pending.await??.0["updated"], true);
        assert!(
            sqlx::query_scalar::<_, bool>("SELECT disabled FROM accounts WHERE id=$1")
                .bind(user)
                .fetch_one(&app.pg)
                .await?
        );
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT scope FROM tokens WHERE account=$1")
                .bind(user)
                .fetch_all(&app.pg)
                .await?,
            ["metrics"]
        );
        assert_eq!(contain(h).await?.0["updated"], true);
        let audit: Vec<Value> = sqlx::query_scalar("SELECT data FROM outbox WHERE entity=$1 AND kind='console.account_contained' ORDER BY id")
            .bind(user).fetch_all(&app.pg).await?;
        assert_eq!(
            audit,
            [
                json!({"operator":admin,"was_disabled":false,"sessions_removed":2,"client_tokens_removed":2,"enrollment_codes_removed":1}),
                json!({"operator":admin,"was_disabled":true,"sessions_removed":0,"client_tokens_removed":0,"enrollment_codes_removed":0}),
            ]
        );
        sqlx::query("UPDATE accounts SET disabled=false WHERE id=$1")
            .bind(user)
            .execute(&app.pg)
            .await?;
        assert_eq!(
            check_session(State(app.clone()), session).await?,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(signin(&app, &secret).await?.0, StatusCode::UNAUTHORIZED);
        let mut auth = HeaderMap::new();
        auth.insert(
            header::AUTHORIZATION,
            format!("Bearer {}", issued.secret).parse()?,
        );
        assert!(api::consumer_read_tx(&app, &auth).await.is_err());
        app.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL schemas in DATABASE_URL"]
    async fn token_inventory_is_scoped_and_concurrent_revocation_frees_one_slot() -> R<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let who = Uuid::new_v4();
        let other = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'customer'),($2,'other')")
            .bind(who)
            .bind(other)
            .execute(&app.pg)
            .await?;
        sqlx::query(
            "INSERT INTO console_passwords(account,verifier,scope) VALUES($1,'unused','consumer')",
        )
        .bind(who)
        .execute(&app.pg)
        .await?;
        let mut h = browser();
        h.insert(
            header::COOKIE,
            format!("{COOKIE}={}", "a".repeat(64)).parse()?,
        );
        let key = cookie_digest(&h).unwrap();
        h.insert(SESSION_VIEW, session_view(&key).parse()?);
        sqlx::query(
            "INSERT INTO console_sessions(digest,account,password_account,scope,expires)
            VALUES($1,$2,$2,'consumer',now()+interval '10 minutes')",
        )
        .bind(&key)
        .bind(who)
        .execute(&app.pg)
        .await?;
        // None of these may appear in the list or be removed by this customer.
        for (account, scope, mins) in [
            (other, "consumer", 5),
            (who, "enroll", 5),
            (who, "consumer_read", -1),
        ] {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO tokens(digest,account,scope,expires)
                VALUES($1,$2,$3,now()+make_interval(mins=>$4)) RETURNING management_id",
            )
            .bind(digest(scope.as_bytes()))
            .bind(account)
            .bind(scope)
            .bind(mins)
            .fetch_one(&app.pg)
            .await?;
            revoke_client_token(State(app.clone()), h.clone(), Path(id)).await?;
        }
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tokens")
                .fetch_one(&app.pg)
                .await?,
            3
        );
        sqlx::query(
            "INSERT INTO tokens(digest,account,scope,expires,issued_at)
            SELECT lpad(i::text,64,'0'),$1,'consumer_read',now()+interval '1 hour',NULL
            FROM generate_series(1,8) i",
        )
        .bind(who)
        .execute(&app.pg)
        .await?;
        let Json(list) = client_tokens(State(app.clone()), h.clone()).await?;
        let rows = list["tokens"].as_array().unwrap();
        assert_eq!(rows.len(), 8);
        assert!(
            rows.iter()
                .all(|row| row["source"] == "operator" && row["issued_at"].is_null())
        );
        let issue = || {
            client_token(
                State(app.clone()),
                h.clone(),
                Query(ClientTokenQuery {
                    access: consumer_tokens::Access::ReadOnly,
                }),
            )
        };
        assert_eq!(
            issue().await.unwrap_err().into_response().status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        let id: Uuid = serde_json::from_value(rows[0]["id"].clone())?;
        let revoke = || revoke_client_token(State(app.clone()), h.clone(), Path(id));
        let (first, second) = tokio::try_join!(revoke(), revoke())?;
        assert_eq!(
            (first, second),
            (StatusCode::NO_CONTENT, StatusCode::NO_CONTENT)
        );
        let events: Vec<Value> = sqlx::query_scalar(
            "SELECT data FROM outbox WHERE kind='console.client_token_revoked' AND entity=$1",
        )
        .bind(who)
        .fetch_all(&app.pg)
        .await?;
        assert_eq!(events, vec![json!({"scope":"consumer_read","token_id":id})]);
        assert_eq!(issue().await?.status(), StatusCode::OK);
        assert_eq!(
            issue().await.unwrap_err().into_response().status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        app.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL schemas in DATABASE_URL"]
    async fn opposing_browser_signouts_commit_exactly_one_with_audit() -> R<()> {
        use crate::console_sessions::{list, revoke};
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let account = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'member')")
            .bind(account)
            .execute(&app.pg)
            .await?;
        sqlx::query(
            "INSERT INTO console_passwords(account,verifier,scope) VALUES($1,'unused','consumer')",
        )
        .bind(account)
        .execute(&app.pg)
        .await?;
        let mut sessions = Vec::new();
        for byte in ["a", "b"] {
            let mut h = browser();
            h.insert(
                header::COOKIE,
                format!("{COOKIE}={}", byte.repeat(64)).parse()?,
            );
            let key = cookie_digest(&h).unwrap();
            h.insert(SESSION_VIEW, session_view(&key).parse()?);
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO console_sessions(digest,account,password_account,scope,expires)
                 VALUES($1,$2,$2,'consumer',now()+interval '10 minutes') RETURNING management_id",
            )
            .bind(&key)
            .bind(account)
            .fetch_one(&app.pg)
            .await?;
            sessions.push((h, id));
        }
        let (left, lid) = sessions.pop().unwrap();
        let (right, rid) = sessions.pop().unwrap();
        let sign_out = |h, id| revoke(State(app.clone()), h, Path(id));
        app.pg.execute("ALTER TABLE outbox ADD CONSTRAINT fail_audit CHECK(kind <> 'console.browser_session_revoked')").await?;
        assert!(sign_out(left.clone(), rid).await.is_err());
        app.pg
            .execute("ALTER TABLE outbox DROP CONSTRAINT fail_audit")
            .await?;
        for (h, id) in [(&left, lid), (&right, rid)] {
            let Json(v) = list(State(app.clone()), h.clone()).await?;
            assert_eq!(v["sessions"].as_array().unwrap().len(), 2);
            assert_eq!(v["sessions"][0]["id"], json!(id));
            assert_eq!(v["sessions"][0]["current"], true);
            assert!(!v.to_string().contains(&cookie_digest(h).unwrap()));
        }
        let (a, b) = tokio::join!(sign_out(left.clone(), rid), sign_out(right.clone(), lid));
        let (survivor, removed, denied) = match (a, b) {
            (Ok(StatusCode::NO_CONTENT), Err(error)) => (left, rid, error),
            (Err(error), Ok(StatusCode::NO_CONTENT)) => (right, lid, error),
            state => panic!("expected one committed sign-out, got {state:?}"),
        };
        assert_eq!(denied.into_response().status(), StatusCode::UNAUTHORIZED);
        assert_eq!(sign_out(survivor, removed).await?, StatusCode::NO_CONTENT);
        let events: Vec<Value> = sqlx::query_scalar(
            "SELECT data FROM outbox WHERE kind='console.browser_session_revoked' AND entity=$1",
        )
        .bind(account)
        .fetch_all(&app.pg)
        .await?;
        assert_eq!(
            events,
            [json!({"session_id":removed,"scope":"consumer","method":"password"})]
        );
        app.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL schemas in DATABASE_URL"]
    async fn console_sessions_enforce_live_scope_and_revocation() -> anyhow::Result<()> {
        let (primary, schema, a, _) = crate::qualification::test_database().await?;
        let user = Uuid::new_v4();
        let other = Uuid::new_v4();
        let user_node = Uuid::new_v4();
        let other_node = Uuid::new_v4();
        for (account, node) in [(user, user_node), (other, other_node)] {
            sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2)")
                .bind(account)
                .bind(account.to_string())
                .execute(&a.pg)
                .await?;
            sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint) VALUES($1,$2,$3)")
                .bind(node)
                .bind(account)
                .bind(node.to_string())
                .execute(&a.pg)
                .await?;
        }
        let consumer = "1".repeat(64);
        let auditor = "2".repeat(64);
        let enroll = "3".repeat(64);
        for (token, scope) in [
            (&consumer, "consumer"),
            (&auditor, "audit"),
            (&enroll, "enroll"),
        ] {
            sqlx::query(
                "INSERT INTO tokens VALUES($1,$2,$3,clock_timestamp()+interval '5 minutes',false)",
            )
            .bind(digest(token.as_bytes()))
            .bind(user)
            .bind(scope)
            .execute(&a.pg)
            .await?;
        }
        assert_eq!(signin(&a, &enroll).await?.0, StatusCode::UNAUTHORIZED);
        let (status, h) = signin(&a, &consumer).await?;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, admin) = signin(&a, &auditor).await?;
        for (headers, expected) in [(&h, 1), (&admin, 2)] {
            let r = overview(State(a.clone()), headers.clone())
                .await
                .map_err(|_| anyhow::anyhow!("overview error"))?;
            assert_eq!(r.status(), StatusCode::OK);
            let v: Value = serde_json::from_slice(&to_bytes(r.into_body(), 65536).await?)?;
            assert_eq!(
                v["session_view"],
                session_view(&cookie_digest(headers).unwrap())
            );
            assert_eq!(v["nodes"].as_array().unwrap().len(), expected);
            if expected == 1 {
                assert_eq!(v["nodes"][0]["id"], json!(user_node));
            }
        }

        let other_consumer = "4".repeat(64);
        sqlx::query("INSERT INTO tokens VALUES($1,$2,'consumer',clock_timestamp()+interval '5 minutes',false)")
            .bind(digest(other_consumer.as_bytes()))
            .bind(other)
            .execute(&a.pg)
            .await?;
        let (_, mut replacement) = signin(&a, &other_consumer).await?;
        replacement.insert("sec-fetch-site", "same-origin".parse()?);
        let replacement_key = cookie_digest(&replacement).unwrap();
        let own_view = session_view(&replacement_key);
        replacement.insert(
            SESSION_VIEW,
            session_view(&cookie_digest(&h).unwrap()).parse()?,
        );
        let state = State(a.clone());
        for denied in [
            overview(state.clone(), replacement.clone())
                .await
                .unwrap_err()
                .into_response(),
            check_session(state.clone(), replacement.clone())
                .await
                .unwrap_err()
                .into_response(),
            api::web_consumer(&a, &replacement, true)
                .await
                .err()
                .unwrap()
                .into_response(),
            logout(state.clone(), replacement.clone())
                .await
                .unwrap_err()
                .into_response(),
        ] {
            assert_eq!(denied.status(), StatusCode::CONFLICT);
            assert!(!denied.headers().contains_key(header::SET_COOKIE));
            let body: Value = serde_json::from_slice(&to_bytes(denied.into_body(), 4096).await?)?;
            assert_eq!(body["code"], "console_session_changed");
        }
        let mut admin_tx = a.pg.begin().await?;
        assert_eq!(
            crate::console_admin::admin_session(&mut admin_tx, &replacement, true)
                .await
                .unwrap_err()
                .into_response()
                .status(),
            StatusCode::CONFLICT
        );
        admin_tx.rollback().await?;
        replacement.insert(SESSION_VIEW, own_view.parse()?);
        assert_eq!(
            check_session(state, replacement.clone())
                .await
                .map_err(|_| anyhow::anyhow!("replacement session check failed"))?,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            api::web_consumer(&a, &replacement, true)
                .await
                .map_err(|_| anyhow::anyhow!("replacement session was denied"))?
                .1,
            other
        );

        let check = |headers: HeaderMap| overview(State(a.clone()), headers);
        sqlx::query("UPDATE accounts SET disabled=true WHERE id=$1")
            .bind(user)
            .execute(&a.pg)
            .await?;
        assert_eq!(
            check(h.clone())
                .await
                .map_err(|_| anyhow::anyhow!("session check failed"))?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        sqlx::query("UPDATE accounts SET disabled=false WHERE id=$1")
            .bind(user)
            .execute(&a.pg)
            .await?;
        assert_eq!(
            check(h.clone())
                .await
                .map_err(|_| anyhow::anyhow!("session check failed"))?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let (_, h) = signin(&a, &consumer).await?;
        let (_, admin) = signin(&a, &auditor).await?;
        sqlx::query("UPDATE tokens SET consumed=true WHERE digest=$1")
            .bind(digest(auditor.as_bytes()))
            .execute(&a.pg)
            .await?;
        assert_eq!(
            check(admin)
                .await
                .map_err(|_| anyhow::anyhow!("session check failed"))?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let r = logout(State(a.clone()), h.clone())
            .await
            .map_err(|_| anyhow::anyhow!("logout failed"))?;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert!(!r.headers().contains_key(header::SET_COOKIE));
        assert_eq!(
            check(h)
                .await
                .map_err(|_| anyhow::anyhow!("session check failed"))?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let (_, another) = signin(&a, &consumer).await?;
        sqlx::query("UPDATE console_sessions SET expires=clock_timestamp() WHERE digest=$1")
            .bind(cookie_digest(&another).unwrap())
            .execute(&a.pg)
            .await?;
        assert_eq!(
            check(another)
                .await
                .map_err(|_| anyhow::anyhow!("session check failed"))?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        a.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }
}
