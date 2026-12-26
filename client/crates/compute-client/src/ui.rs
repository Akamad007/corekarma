use crate::{
    batch_journal::{
        BatchConflict, BatchJournal, HistoryPage, HistoryQuery, ReceiptRevision, SavedReceipt,
        valid_batch_name,
    },
    consumer::{self, CollectionFailure, require_output_account},
    local_journal,
    net::{Api, InputCursor, RegisteredInputPage, ScheduleControl},
    pickup,
    submission::{Batch, MAX_BATCH_JOBS, Submission},
    submission_recovery::{Receipt, SubmissionRecovery},
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, FromRequestParts, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use compute_protocol::{
    clock::UtcInstant,
    domain::{JobCopyOptions, JobDef, MAX_BLOB, hash_ok},
    schedule::{LocalStart, ScheduleDefinition, Timing, upcoming},
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

#[derive(Clone)]
struct Ui {
    api: Arc<Api>,
    dir: PathBuf,
    auth: LocalSession,
    host: String,
    expires: tokio::time::Instant,
    closed: tokio::sync::watch::Sender<bool>,
    artifact_transfers: Arc<Semaphore>,
    native_provider: Option<Arc<Semaphore>>,
}

async fn provider_status(State(s): State<Ui>) -> Json<crate::native_provider::State> {
    use crate::native_provider::State as Worker;
    let state = if s.native_provider.is_some() {
        crate::native_provider::status().await
    } else {
        Worker::Unavailable
    };
    if state == Worker::SetupRequired && crate::native_provider::enrollment_available(&s.api) {
        return Json(Worker::ReadyToEnroll);
    }
    Json(state)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderEnrollment {
    token: String,
}

async fn enroll_provider(
    State(s): State<Ui>,
    Json(request): Json<ProviderEnrollment>,
) -> Reply<Value> {
    use crate::native_provider::{self, State as Worker};
    let unavailable = || {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "This installation is missing a trusted setup profile for the connected pool."
            })),
        )
    };
    let guard = s.native_provider.as_ref().ok_or_else(unavailable)?;
    let _enrolling = guard.try_acquire().map_err(|_| {
        (
            StatusCode::LOCKED,
            Json(json!({
                "error": "A worker operation is already in progress."
            })),
        )
    })?;
    if native_provider::status().await != Worker::SetupRequired
        || !native_provider::enrollment_available(&s.api)
    {
        return Err(unavailable());
    }
    if request.token.len() != 64
        || !request
            .token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "Enter the pool administrator’s 64-character enrollment code."
            })),
        ));
    }
    if native_provider::enroll(&request.token)
        .await
        .unwrap_or(false)
        && native_provider::status().await == Worker::Stopped
    {
        return Ok(Json(json!({"state": Worker::Stopped})));
    }
    Err((
        StatusCode::CONFLICT,
        Json(json!({
            "error": "Ubuntu did not confirm enrollment. Approve the administrator prompt and check that your enrollment code and installed runtime qualification are current."
        })),
    ))
}

async fn provider_registration(State(s): State<Ui>) -> Json<Option<Value>> {
    Json(if s.native_provider.is_some() {
        crate::native_provider::registration()
    } else {
        None
    })
}

async fn start_provider(State(s): State<Ui>) -> Reply<crate::native_provider::State> {
    let unavailable = || {
        (
            StatusCode::CONFLICT,
            Json(
                json!({"error":"This worker cannot be started from the app in its current state."}),
            ),
        )
    };
    let guard = s.native_provider.as_ref().ok_or_else(unavailable)?;
    let _starting = guard.try_acquire().map_err(|_| {
        (
            StatusCode::LOCKED,
            Json(json!({"error":"A worker start is already in progress."})),
        )
    })?;
    match crate::native_provider::start().await {
        Ok(true) => Ok(Json(crate::native_provider::status().await)),
        Ok(false) => Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"Ubuntu did not confirm worker startup. Check the current state and approve the system prompt if shown."}),
            ),
        )),
        Err(error) => {
            tracing::warn!(
                reason = crate::diagnostics::failure(&error.into()),
                "local worker start did not complete"
            );
            Err((
                StatusCode::BAD_GATEWAY,
                Json(
                    json!({"error":"The system did not confirm worker startup. Refresh the worker status before retrying."}),
                ),
            ))
        }
    }
}
type Reply<T = Value> = std::result::Result<Json<T>, (StatusCode, Json<Value>)>;
fn err(e: anyhow::Error) -> (StatusCode, Json<Value>) {
    if let Some(failure) = e.downcast_ref::<consumer::InputFailure>() {
        let status = match failure {
            consumer::InputFailure::CoordinatorUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INSUFFICIENT_STORAGE,
        };
        return (
            status,
            Json(json!({"code":failure.code(), "error":failure.to_string()})),
        );
    }
    tracing::warn!(
        reason = crate::diagnostics::failure(&e),
        "dashboard action rejected"
    );
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":e.to_string().chars().take(240).collect::<String>()})),
    )
}
fn job_data_error(error: anyhow::Error) -> (StatusCode, Json<Value>) {
    let status = crate::net::http_status(&error);
    let (fallback, body) = err(error);
    (status.unwrap_or(fallback), body)
}

async fn authorized(State(s): State<Ui>, req: Request, next: Next) -> Response {
    if *s.closed.borrow() || tokio::time::Instant::now() >= s.expires {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mutation = req.method() != axum::http::Method::GET;
    if let Err(status) = s.auth.check(req.headers(), &s.host, mutation) {
        return status.into_response();
    }
    let mut closed = s.closed.subscribe();
    tokio::select! {
        biased;
        _ = closed.wait_for(|v| *v) => StatusCode::UNAUTHORIZED.into_response(),
        _ = tokio::time::sleep_until(s.expires) => StatusCode::UNAUTHORIZED.into_response(),
        response = next.run(req) => response,
    }
}
/// One loopback browser session, shared across Docker setup and the workspace.
#[derive(Clone)]
pub struct LocalSession(Arc<SessionSecrets>);

struct SessionSecrets {
    expires: tokio::time::Instant,
    code: String,
    cookie_name: String,
    cookie_value: String,
    failed_unlocks: AtomicUsize,
}

impl LocalSession {
    pub(crate) fn new() -> Self {
        Self::until(tokio::time::Instant::now() + std::time::Duration::from_secs(3600))
    }

    pub(crate) fn expires(&self) -> tokio::time::Instant {
        self.0.expires
    }

    fn until(expires: tokio::time::Instant) -> Self {
        let random = |length| {
            let mut bytes = vec![0u8; length];
            rand::rngs::OsRng.fill_bytes(&mut bytes);
            hex::encode(bytes)
        };
        Self(Arc::new(SessionSecrets {
            expires,
            code: random(32),
            cookie_name: format!("pool-client-{}", random(8)),
            cookie_value: random(32),
            failed_unlocks: AtomicUsize::new(0),
        }))
    }

    pub(crate) fn code(&self) -> &str {
        &self.0.code
    }

    pub(crate) fn check(
        &self,
        headers: &HeaderMap,
        host: &str,
        mutation: bool,
    ) -> Result<(), StatusCode> {
        browser_request(headers, host, mutation)?;
        if tokio::time::Instant::now() >= self.expires() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let mut cookies = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(';'))
            .filter_map(|part| part.trim().split_once('='))
            .filter(|(name, _)| *name == self.0.cookie_name);
        if cookies
            .next()
            .is_none_or(|(_, value)| value != self.0.cookie_value)
            || cookies.next().is_some()
        {
            return Err(StatusCode::UNAUTHORIZED);
        }

        Ok(())
    }

    pub(crate) fn unlock(
        &self,
        headers: &HeaderMap,
        host: &str,
        request: LocalUnlock,
    ) -> Result<Response, StatusCode> {
        browser_request(headers, host, true)?;
        if tokio::time::Instant::now() >= self.expires() {
            return Err(StatusCode::UNAUTHORIZED);
        }
        if self.0.failed_unlocks.load(Ordering::Relaxed) >= 8 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        if request.code != self.0.code {
            self.0.failed_unlocks.fetch_add(1, Ordering::Relaxed);
            return Err(StatusCode::UNAUTHORIZED);
        }
        let cookie = HeaderValue::from_str(&format!(
            "{}={}; HttpOnly; SameSite=Strict; Path=/",
            self.0.cookie_name, self.0.cookie_value
        ))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok(([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response())
    }
}

fn browser_request(h: &HeaderMap, host: &str, mutation: bool) -> Result<(), StatusCode> {
    let single = |name: &'static str| {
        let mut values = h.get_all(name).iter();
        let value = values.next()?.to_str().ok()?;
        values.next().is_none().then_some(value)
    };
    if single("host") != Some(host)
        || single("sec-fetch-site") != Some("same-origin")
        || (mutation || h.contains_key(header::ORIGIN))
            && single("origin") != Some(format!("http://{host}").as_str())
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if single("x-pool-session") != Some("1") {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(())
}

pub(crate) async fn client_bundle() -> impl axum::response::IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/javascript")],
        include_str!("ui/generated/client-unlock.js"),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LocalUnlock {
    code: String,
}

async fn unlock_workspace(
    State(s): State<Ui>,
    headers: HeaderMap,
    Json(req): Json<LocalUnlock>,
) -> Result<Response, StatusCode> {
    if *s.closed.borrow() || tokio::time::Instant::now() >= s.expires {
        return Err(StatusCode::UNAUTHORIZED);
    }
    s.auth.unlock(&headers, &s.host, req)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TestPurchase {
    id: Uuid,
    cents: u32,
}

async fn payment_settings(State(s): State<Ui>) -> Reply {
    let mut config: Value = s
        .api
        .get("/v1/payments/settings")
        .await
        .map_err(job_data_error)?;
    let account = serde_json::from_value(config["account"].clone())
        .context("payment account unavailable")
        .map_err(job_data_error)?;
    config["checkout_scope"] = json!(s.api.account_namespace(account));
    Ok(Json(config))
}

async fn payment_orders(State(s): State<Ui>) -> Reply {
    Ok(Json(
        s.api
            .get("/v1/payments/orders")
            .await
            .map_err(job_data_error)?,
    ))
}

async fn payment_checkout(State(s): State<Ui>, Json(purchase): Json<TestPurchase>) -> Reply {
    Ok(Json(
        s.api
            .post("/v1/payments/checkout", &purchase)
            .await
            .map_err(job_data_error)?,
    ))
}

async fn payment_onboard(State(s): State<Ui>) -> Reply {
    Ok(Json(
        s.api.post("/v1/payments/onboard", &()).await.map_err(err)?,
    ))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TestPaymentOperation {
    operation: Uuid,
    cents: u32,
    order: Option<Uuid>,
}

async fn payment_operation(
    State(s): State<Ui>,
    Json(operation): Json<TestPaymentOperation>,
) -> Reply {
    let path = if operation.order.is_some() {
        "/v1/payments/refund"
    } else {
        "/v1/payments/withdraw"
    };
    Ok(Json(s.api.post(path, &operation).await.map_err(err)?))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum PaymentRecord {
    Orders,
    Operations,
}

async fn payment_record(
    State(s): State<Ui>,
    Path((kind, id)): Path<(PaymentRecord, Uuid)>,
) -> Reply {
    let collection = match kind {
        PaymentRecord::Orders => "orders",
        PaymentRecord::Operations => "operations",
    };
    Ok(Json(
        s.api
            .get(&format!("/v1/payments/{collection}/{id}"))
            .await
            .map_err(job_data_error)?,
    ))
}

async fn overview(State(s): State<Ui>) -> Reply {
    let jobs_with_overview = async {
        let job_overview = s.api.job_overview().await.ok();
        let jobs = match job_overview.as_ref().and_then(|report| {
            report
                .pointer("/sections/recent/jobs")
                .filter(|rows| rows.is_array())
        }) {
            Some(rows) => rows.clone(),
            None => s.api.get::<Value>("/v1/jobs").await?,
        };
        Ok::<_, anyhow::Error>((jobs, job_overview))
    };
    let profiles =
        async { Ok::<_, anyhow::Error>(s.api.get::<Value>("/v1/dispatch-profiles").await.ok()) };
    let (catalog, (jobs, job_overview), balances, dispatch_profiles) = tokio::try_join!(
        s.api.get::<Value>("/v1/catalog"),
        jobs_with_overview,
        s.api.get::<Value>("/v1/balances"),
        profiles,
    )
    .map_err(err)?;
    Ok(Json(
        json!({"catalog":catalog,"jobs":jobs,"job_overview":job_overview,"balances":balances,
            "dispatch_profiles":dispatch_profiles}),
    ))
}
async fn balances(State(s): State<Ui>) -> Reply {
    Ok(Json(s.api.get("/v1/balances").await.map_err(err)?))
}

async fn job_overview(State(s): State<Ui>) -> Reply {
    Ok(Json(s.api.job_overview().await.map_err(job_data_error)?))
}

// Extract the slot before Axum buffers the upload body or opens a peer endpoint.
struct TransferSlot(OwnedSemaphorePermit);

impl FromRequestParts<Ui> for TransferSlot {
    type Rejection = (StatusCode, Json<Value>);

    async fn from_request_parts(_: &mut Parts, state: &Ui) -> Result<Self, Self::Rejection> {
        Self::acquire(&state.artifact_transfers)
    }
}

impl TransferSlot {
    fn acquire(slots: &Arc<Semaphore>) -> Result<Self, (StatusCode, Json<Value>)> {
        slots.clone().try_acquire_owned().map(Self).map_err(|_| (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error":"Another file transfer is in progress. Retry when it finishes."})),
        ))
    }
}

struct DownloadBuffer {
    bytes: Vec<u8>,
    _slot: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for DownloadBuffer {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

const RESULT_CHUNK_BYTES: usize = 256 * 1024;

struct ResultStream {
    remaining: Bytes,
    api: Arc<Api>,
    account: String,
    closed: tokio::sync::watch::Receiver<bool>,
    expires: tokio::time::Instant,
}

impl ResultStream {
    async fn next_chunk(mut self) -> Result<Option<(Bytes, Self)>> {
        if self.remaining.is_empty() {
            return Ok(None);
        }
        tokio::select! {
            biased;
            _ = self.closed.wait_for(|closed| *closed) => {
                anyhow::bail!("The dashboard session closed during the download");
            }
            _ = tokio::time::sleep_until(self.expires) => {
                anyhow::bail!("The dashboard session expired during the download");
            }
            authorized = require_output_account(&self.api, &self.account) => authorized?,
        }
        let chunk = self
            .remaining
            .split_to(self.remaining.len().min(RESULT_CHUNK_BYTES));
        Ok(Some((chunk, self)))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputOptions {
    #[serde(default)]
    wav_pcm: bool,
}

async fn import(
    State(s): State<Ui>,
    Query(options): Query<InputOptions>,
    _slot: TransferSlot,
    b: Bytes,
) -> Reply {
    Ok(Json(
        consumer::put(&s.api, &s.dir, &b, options.wav_pcm)
            .await
            .map_err(err)?,
    ))
}
async fn list_inputs(
    State(s): State<Ui>,
    Query(page): Query<InputCursor>,
) -> Reply<RegisteredInputPage> {
    Ok(Json(s.api.list_inputs(page).await.map_err(err)?))
}

fn recovery_unavailable(error: anyhow::Error) -> (StatusCode, Json<Value>) {
    tracing::warn!(
        reason = crate::diagnostics::failure(&error),
        "could not access local submission recovery"
    );
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(
            json!({"code":"submission_storage_unavailable","error":"The client could not check its saved request. Check the pool connection and local storage, then try again."}),
        ),
    )
}

async fn submission_recovery(State(s): State<Ui>) -> Reply {
    let journal = SubmissionRecovery::connect(&s.dir, &s.api)
        .await
        .map_err(recovery_unavailable)?;
    Ok(Json(
        json!({"request_id":journal.pending().map_err(recovery_unavailable)?}),
    ))
}

async fn submit(State(s): State<Ui>, Json(req): Json<Submission>) -> Reply {
    req.validate_standalone().map_err(|error| {
        let (code, mut body) = err(error);
        body.0["code"] = json!("submission_invalid");
        (code, body)
    })?;
    let journal = SubmissionRecovery::connect(&s.dir, &s.api)
        .await
        .map_err(recovery_unavailable)?;
    if let Some(pending) = journal.checkpoint(&req).map_err(recovery_unavailable)? {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"Resolve the saved request before starting another.", "code":"submission_pending", "request_id":pending}),
            ),
        ));
    }
    Ok(Json(
        req.send_recoverably(&s.api).await.map_err(job_data_error)?,
    ))
}

async fn submission_status(State(s): State<Ui>, Path(id): Path<Uuid>) -> Reply<Receipt> {
    Ok(Json(
        Receipt::check(&s.api, id).await.map_err(job_data_error)?,
    ))
}

async fn acknowledge_submission(State(s): State<Ui>, Path(id): Path<Uuid>) -> Reply {
    let journal = SubmissionRecovery::connect(&s.dir, &s.api)
        .await
        .map_err(recovery_unavailable)?;
    if !journal
        .acknowledge(&s.api, id)
        .await
        .map_err(recovery_unavailable)?
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"The pool has not confirmed this request yet."})),
        ));
    }
    Ok(Json(json!({"acknowledged":true})))
}

async fn withdraw_submission(State(s): State<Ui>, Path(id): Path<Uuid>) -> Reply {
    Ok(Json(
        s.api
            .post(&format!("/v1/submissions/{id}/withdraw"), &())
            .await
            .map_err(job_data_error)?,
    ))
}

fn batch_body(headers: &HeaderMap, bytes: &[u8]) -> Result<Batch, (StatusCode, Json<Value>)> {
    let mut content_types = headers.get_all(header::CONTENT_TYPE).iter();
    let json = content_types
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"));
    if !json || content_types.next().is_some() {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({"error":"Use application/json for a batch file."})),
        ));
    }
    Batch::parse(bytes).map_err(err)
}

async fn review_batch(State(s): State<Ui>, headers: HeaderMap, bytes: Bytes) -> Reply {
    Ok(Json(
        batch_body(&headers, &bytes)?
            .review(&s.api)
            .await
            .map_err(err)?,
    ))
}

fn batch_journal_error(error: anyhow::Error) -> (StatusCode, Json<Value>) {
    if error.is::<BatchConflict>() {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error":error.to_string()})),
        );
    }
    tracing::warn!(
        reason = crate::diagnostics::failure(&error),
        "dashboard batch journal unavailable"
    );
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(
            json!({"error":"The client could not read or save batch recovery data. Check the pool connection and local client storage, then refresh the receipt."}),
        ),
    )
}

fn batch_name(headers: &HeaderMap) -> Result<Option<String>> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut names = headers.get_all("x-batch-name").iter();
    let Some(name) = names.next() else {
        return Ok(None);
    };
    ensure!(
        name.as_bytes().len() <= 432 && names.next().is_none(),
        "invalid batch name"
    );
    let decoded = String::from_utf8(STANDARD.decode(name.as_bytes())?)?;
    let name = decoded.trim();
    ensure!(
        name.is_empty() || valid_batch_name(name),
        "use a batch name up to 80 characters without control characters"
    );
    Ok((!name.is_empty()).then(|| name.to_owned()))
}

fn batch_receipt_id(headers: &HeaderMap) -> Result<Option<Uuid>> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let mut values = headers.get_all("x-batch-receipt-id").iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    ensure!(values.next().is_none(), "expected one batch receipt ID");
    let id: Uuid = value.to_str()?.parse()?;
    ensure!(id.get_version_num() == 7, "expected a batch receipt UUIDv7");
    let (seconds, nanos) = id
        .get_timestamp()
        .context("missing batch receipt timestamp")?
        .to_unix();
    let created_ms = u128::from(seconds) * 1000 + u128::from(nanos / 1_000_000);
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    ensure!(
        created_ms <= now_ms + 5 * 60 * 1000,
        "batch receipt ID is dated in the future"
    );
    Ok(Some(id))
}

async fn submit_batch(
    State(s): State<Ui>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Reply<SavedReceipt> {
    let mut run = batch_body(&headers, &bytes)?.prepare().map_err(err)?;
    if let Some(id) = batch_receipt_id(&headers).map_err(err)? {
        run.id = id;
    }
    let name = batch_name(&headers).map_err(err)?;
    let journal = BatchJournal::connect(&s.dir, &s.api)
        .await
        .map_err(batch_journal_error)?;
    let _operation = journal
        .try_lock()
        .map_err(batch_journal_error)?
        .ok_or_else(|| batch_journal_error(BatchConflict::Busy.into()))?;
    let entry = journal.begin(&run, name).map_err(batch_journal_error)?;
    Ok(Json(
        journal
            .send_pending(&s.api, entry, run)
            .await
            .map_err(batch_journal_error)?,
    ))
}

async fn reconcile_batch(
    State(s): State<Ui>,
    Json(selection): Json<ReceiptRevision>,
) -> Reply<SavedReceipt> {
    let journal = BatchJournal::connect(&s.dir, &s.api)
        .await
        .map_err(batch_journal_error)?;
    Ok(Json(
        journal
            .retry(&s.api, selection)
            .await
            .map_err(batch_journal_error)?,
    ))
}

async fn latest_batch(State(s): State<Ui>) -> Reply<Option<SavedReceipt>> {
    let journal = BatchJournal::connect(&s.dir, &s.api)
        .await
        .map_err(batch_journal_error)?;
    Ok(Json(
        journal.visible_receipt(None).map_err(batch_journal_error)?,
    ))
}

async fn batch_receipt(State(s): State<Ui>, Path(id): Path<Uuid>) -> Reply<SavedReceipt> {
    let journal = BatchJournal::connect(&s.dir, &s.api)
        .await
        .map_err(batch_journal_error)?;
    let receipt = journal
        .visible_receipt(Some(id))
        .map_err(batch_journal_error)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error":"Batch receipt was not found in this account's history."})),
            )
        })?;
    Ok(Json(receipt))
}

async fn batch_history(
    State(s): State<Ui>,
    Query(filter): Query<HistoryQuery>,
) -> Reply<HistoryPage> {
    let journal = BatchJournal::connect(&s.dir, &s.api)
        .await
        .map_err(batch_journal_error)?;
    Ok(Json(journal.history(filter).await.map_err(err)?))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct JobProgress {
    jobs: Vec<Uuid>,
}

async fn job_progress(State(s): State<Ui>, Json(selection): Json<JobProgress>) -> Reply {
    if !(1..=MAX_BATCH_JOBS).contains(&selection.jobs.len()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Select 1 to 200 jobs."})),
        ));
    }
    Ok(Json(
        s.api
            .post("/v1/jobs/progress", &selection)
            .await
            .map_err(job_data_error)?,
    ))
}

async fn resolve_schedule_time(
    State(s): State<Ui>,
    Json(start): Json<LocalStart>,
) -> Reply<Vec<String>> {
    Ok(Json(
        s.api
            .post("/v1/schedules/resolve-time", &start)
            .await
            .map_err(job_data_error)?,
    ))
}

async fn preview(Json(t): Json<Timing>) -> Reply {
    Ok(Json(json!(
        upcoming(&t, UtcInstant::now(), 10).map_err(err)?
    )))
}

async fn quote(State(s): State<Ui>, Json(job): Json<JobDef>) -> Reply {
    job.validate().map_err(err)?;
    Ok(Json(s.api.post("/v1/quote", &job).await.map_err(err)?))
}

async fn copy_quote(
    State(s): State<Ui>,
    Path(id): Path<Uuid>,
    Query(options): Query<JobCopyOptions>,
) -> Reply {
    Ok(Json(s.api.job_copy(id, options, None).await.map_err(err)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopyJob {
    request_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobLabel {
    label: String,
}

async fn rename_job(
    State(s): State<Ui>,
    Path(id): Path<Uuid>,
    Json(body): Json<JobLabel>,
) -> Reply {
    Ok(Json(s.api.rename_job(id, &body.label).await.map_err(err)?))
}

async fn copy_job(
    State(s): State<Ui>,
    Path(id): Path<Uuid>,
    Query(options): Query<JobCopyOptions>,
    Json(copy): Json<CopyJob>,
) -> Reply {
    Ok(Json(
        s.api
            .job_copy(id, options, Some(copy.request_id))
            .await
            .map_err(err)?,
    ))
}

async fn cancel_job(State(s): State<Ui>, Path(id): Path<Uuid>) -> Reply {
    let receipt = s
        .api
        .post(&format!("/v1/jobs/{id}/cancel"), &json!({}))
        .await;
    match receipt {
        Ok(value) => Ok(Json(value)),
        Err(error) if crate::net::http_status(&error).is_some() => Err(job_data_error(error)),
        Err(error) => {
            tracing::warn!(
                reason = crate::diagnostics::failure(&error),
                "cancellation response unavailable"
            );
            Err((
                StatusCode::BAD_GATEWAY,
                Json(json!({"error":"The pool did not provide a cancellation response."})),
            ))
        }
    }
}
async fn trace(
    State(s): State<Ui>,
    Path(id): Path<Uuid>,
    Query(page): Query<AfterCursor>,
) -> Reply {
    Ok(Json(
        s.api
            .get_page(&format!("/v1/attempts/{id}/evidence"), page.after)
            .await
            .map_err(err)?,
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AfterCursor {
    after: Option<Uuid>,
}

async fn job_history(
    State(s): State<Ui>,
    Query(query): Query<crate::net::JobHistoryQuery>,
) -> Reply {
    Ok(Json(
        s.api.job_history(query).await.map_err(job_data_error)?,
    ))
}

async fn jobs(State(s): State<Ui>, Query(page): Query<AfterCursor>) -> Reply {
    Ok(Json(
        s.api.get_page("/v1/jobs", page.after).await.map_err(err)?,
    ))
}

async fn usage(State(s): State<Ui>, Query(page): Query<AfterCursor>) -> Reply {
    Ok(Json(
        s.api.get_page("/v1/usage", page.after).await.map_err(err)?,
    ))
}

async fn search_usage(
    State(s): State<Ui>,
    Query(search): Query<compute_protocol::usage::UsageSearch>,
) -> Reply {
    Ok(Json(
        s.api.search_usage(search).await.map_err(job_data_error)?,
    ))
}

async fn export_usage(
    State(s): State<Ui>,
    Query(search): Query<compute_protocol::usage::UsageSearch>,
) -> std::result::Result<Response, (StatusCode, Json<Value>)> {
    let csv = s.api.export_usage(search).await.map_err(job_data_error)?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                compute_protocol::usage::USAGE_CSV_CONTENT_TYPE,
            ),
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

async fn capacity(State(s): State<Ui>, Query(page): Query<AfterCursor>) -> Reply {
    Ok(Json(
        s.api
            .get_page("/v1/capacity", page.after)
            .await
            .map_err(err)?,
    ))
}

async fn pools(State(s): State<Ui>) -> Reply {
    Ok(Json(s.api.get("/v1/pools").await.map_err(err)?))
}

async fn schedules(State(s): State<Ui>, Query(page): Query<AfterCursor>) -> Reply {
    Ok(Json(
        s.api
            .get_page("/v1/schedules", page.after)
            .await
            .map_err(err)?,
    ))
}

async fn search_schedules(
    State(s): State<Ui>,
    Query(filters): Query<compute_protocol::schedule::ScheduleSearch>,
) -> Reply {
    Ok(Json(
        s.api
            .search_schedules(filters)
            .await
            .map_err(job_data_error)?,
    ))
}

async fn upcoming_schedules(
    State(s): State<Ui>,
    Query(query): Query<compute_protocol::schedule::UpcomingSchedulesQuery>,
) -> Reply<compute_protocol::schedule::UpcomingSchedulePage> {
    Ok(Json(
        s.api
            .upcoming_schedules(query)
            .await
            .map_err(job_data_error)?,
    ))
}

async fn machines(
    State(s): State<Ui>,
    Query(page): Query<compute_protocol::machines::MachineSearch>,
) -> Reply<compute_protocol::machines::MachinePage> {
    Ok(Json(s.api.machines(page).await.map_err(job_data_error)?))
}

async fn rename_machine(
    State(s): State<Ui>,
    Path(id): Path<Uuid>,
    Json(name): Json<compute_protocol::machines::MachineName>,
) -> Reply {
    Ok(Json(
        s.api
            .rename_machine(id, name)
            .await
            .map_err(job_data_error)?,
    ))
}

async fn schedule_definition(State(s): State<Ui>, Path(id): Path<Uuid>) -> Reply {
    Ok(Json(
        s.api
            .get(&format!("/v1/schedules/{id}/definition"))
            .await
            .map_err(job_data_error)?,
    ))
}

async fn schedule_history(
    State(s): State<Ui>,
    Path(id): Path<Uuid>,
    Query(page): Query<AfterCursor>,
) -> Reply {
    Ok(Json(
        s.api
            .get_page(&format!("/v1/schedules/{id}"), page.after)
            .await
            .map_err(err)?,
    ))
}

async fn schedule_occurrence(
    State(s): State<Ui>,
    Path((id, occurrence)): Path<(Uuid, Uuid)>,
) -> Reply {
    Ok(Json(
        s.api
            .get(&format!("/v1/schedules/{id}/occurrences/{occurrence}"))
            .await
            .map_err(err)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleControlQuery {
    if_control_revision: Option<i64>,
}

async fn control_schedule(
    State(s): State<Ui>,
    Path((id, control)): Path<(Uuid, ScheduleControl)>,
    Query(query): Query<ScheduleControlQuery>,
) -> Reply {
    Ok(Json(
        s.api
            .change_schedule_state(id, control, query.if_control_revision)
            .await
            .map_err(job_data_error)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleEdit {
    revision: i64,
    definition: ScheduleDefinition,
}

async fn edit_schedule(
    State(s): State<Ui>,
    Path(id): Path<Uuid>,
    Json(edit): Json<ScheduleEdit>,
) -> Reply {
    edit.definition.job.validate().map_err(err)?;
    edit.definition.options.validate().map_err(err)?;
    Ok(Json(
        s.api
            .edit_schedule(id, edit.revision, &edit.definition)
            .await
            .map_err(err)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobTasksQuery {
    after: Option<Uuid>,
    task_number: Option<i32>,
    #[serde(default)]
    ready_only: bool,
    #[serde(default)]
    needs_attention: bool,
}

async fn status(
    State(s): State<Ui>,
    Path(id): Path<Uuid>,
    Query(page): Query<JobTasksQuery>,
) -> Reply {
    Ok(Json(
        s.api
            .job_tasks(
                id,
                page.after,
                page.ready_only,
                page.needs_attention,
                page.task_number,
            )
            .await
            .map_err(job_data_error)?,
    ))
}
async fn result(
    State(s): State<Ui>,
    Path((sha, attempt)): Path<(String, Uuid)>,
    Query(query): Query<ResultQuery>,
    slot: TransferSlot,
) -> std::result::Result<Response, (StatusCode, Json<Value>)> {
    if !hash_ok(&sha) {
        return Err(collection_error(CollectionFailure::InvalidReference.into()));
    }
    let intent = match (query.pickup, query.task_number) {
        (None, None) if query.job.is_none() => None,
        (Some(id), Some(task_number)) => Some(pickup::Intent {
            id,
            job: query.job,
            task_number,
        }),
        _ => return Err(collection_error(CollectionFailure::InvalidReference.into())),
    };
    let result = consumer::download_for_pickup(&s.api, &s.dir, &sha, attempt, intent)
        .await
        .map_err(collection_error)?;
    result_response(
        &s,
        result.account,
        result.bytes,
        &result.plaintext_sha256,
        slot,
    )
    .await
}

async fn saved_result(
    State(s): State<Ui>,
    Path((job, task_number)): Path<(Uuid, i32)>,
    slot: TransferSlot,
) -> std::result::Result<Response, (StatusCode, Json<Value>)> {
    let saved = consumer::saved_output(&s.api, &s.dir, job, task_number)
        .await
        .map_err(collection_error)?;
    result_response(
        &s,
        saved.account,
        saved.bytes,
        &saved.plaintext_sha256,
        slot,
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResultQuery {
    pickup: Option<Uuid>,
    job: Option<Uuid>,
    task_number: Option<u32>,
}

async fn result_response(
    s: &Ui,
    account: String,
    bytes: Vec<u8>,
    sha256: &str,
    slot: TransferSlot,
) -> std::result::Result<Response, (StatusCode, Json<Value>)> {
    require_output_account(&s.api, &account)
        .await
        .map_err(collection_error)?;
    let digest = HeaderValue::from_str(sha256).map_err(|error| collection_error(error.into()))?;
    let length = HeaderValue::from(bytes.len());
    let stream = ResultStream {
        remaining: Bytes::from_owner(DownloadBuffer {
            bytes,
            _slot: slot.0,
        }),
        api: s.api.clone(),
        account,
        closed: s.closed.subscribe(),
        expires: s.expires,
    };
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            ),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=result"),
            ),
            (
                header::HeaderName::from_static("x-pool-plaintext-sha256"),
                digest,
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (header::CONTENT_LENGTH, length),
        ],
        Body::from_stream(futures_util::stream::try_unfold(
            stream,
            ResultStream::next_chunk,
        )),
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartPickup {
    id: Uuid,
    job: Uuid,
}

async fn local_pickup(
    s: &Ui,
) -> std::result::Result<(pickup::Journal, String), (StatusCode, Json<Value>)> {
    let account = local_journal::account_namespace(&s.api)
        .await
        .map_err(job_data_error)?;
    let journal = pickup::Journal::open(&s.dir, &account).map_err(pickup_unavailable)?;
    Ok((journal, account))
}

fn pickup_unavailable(error: anyhow::Error) -> (StatusCode, Json<Value>) {
    if crate::net::disk_capacity_exhausted(&error) {
        return collection_error(error.context(CollectionFailure::StorageFull));
    }
    tracing::warn!(
        reason = crate::diagnostics::failure(&error),
        "local result collection unavailable"
    );
    (
        StatusCode::CONFLICT,
        Json(
            json!({"error":"Local collection could not be read or updated. Wait for any active transfer and try again."}),
        ),
    )
}

fn pickup_conflict() -> (StatusCode, Json<Value>) {
    (
        StatusCode::CONFLICT,
        Json(json!({"error":"The local collection changed. Refresh and open the saved pickup."})),
    )
}

async fn saved_pickup(State(s): State<Ui>) -> Reply<Option<pickup::Batch>> {
    Ok(Json(
        local_pickup(&s)
            .await?
            .0
            .read()
            .map_err(pickup_unavailable)?,
    ))
}

async fn start_pickup(State(s): State<Ui>, Json(start): Json<StartPickup>) -> Reply {
    let (journal, _) = local_pickup(&s).await?;
    let ready = s
        .api
        .job_tasks(start.job, None, true, false, None)
        .await
        .map_err(job_data_error)?;
    if !journal
        .begin(start.id, start.job)
        .map_err(pickup_unavailable)?
    {
        return Err(pickup_conflict());
    }
    Ok(Json(ready))
}

async fn start_batch_pickup(
    State(s): State<Ui>,
    Json(start): Json<pickup::ReceiptSelection>,
) -> Reply {
    if !start.valid() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Select a batch receipt and 1 to 200 jobs."})),
        ));
    }
    let account = local_journal::account_namespace(&s.api)
        .await
        .map_err(job_data_error)?;
    let id = start.id;
    match start.begin(&s.dir, account).map_err(pickup_unavailable)? {
        pickup::Start::Started => Ok(Json(json!({"id":id}))),
        pickup::Start::Unavailable => Err((
            StatusCode::NOT_FOUND,
            Json(
                json!({"error":"These jobs are unavailable in this batch receipt. Reopen the receipt and refresh progress."}),
            ),
        )),
        pickup::Start::Conflict => Err(pickup_conflict()),
    }
}

async fn export_pickup(
    State(s): State<Ui>,
    Path(id): Path<Uuid>,
    Json(snapshot): Json<pickup::ExportSnapshot>,
) -> Reply {
    let exported = local_pickup(&s)
        .await?
        .0
        .exported(id, &snapshot)
        .map_err(pickup_unavailable)?
        .ok_or_else(pickup_conflict)?;
    Ok(Json(json!({"exported":exported})))
}

async fn discard_pickup(State(s): State<Ui>, Path(id): Path<Uuid>) -> Reply {
    if !local_pickup(&s)
        .await?
        .0
        .discard(id)
        .map_err(pickup_unavailable)?
    {
        return Err(pickup_conflict());
    }
    Ok(Json(json!({"discarded":true})))
}

async fn pickup_file(
    State(s): State<Ui>,
    Path((id, attempt)): Path<(Uuid, Uuid)>,
    slot: TransferSlot,
) -> std::result::Result<Response, (StatusCode, Json<Value>)> {
    let (journal, account) = local_pickup(&s).await?;
    let result = journal
        .file(&s.dir, id, attempt)
        .map_err(pickup_unavailable)?;
    let Some((output, bytes)) = result else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"This saved output is unavailable."})),
        ));
    };
    result_response(&s, account, bytes, &output.sha256, slot).await
}
fn collection_error(error: anyhow::Error) -> (StatusCode, Json<Value>) {
    let Some(failure) = error.downcast_ref::<CollectionFailure>().copied() else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(
                json!({"code":"result_failed","error":"The client could not complete the download."}),
            ),
        );
    };
    let status = match failure {
        CollectionFailure::InvalidReference => StatusCode::BAD_REQUEST,
        CollectionFailure::AccountAccess => StatusCode::FORBIDDEN,
        CollectionFailure::Pickup => StatusCode::CONFLICT,
        CollectionFailure::AlreadyDownloading => StatusCode::LOCKED,
        CollectionFailure::StorageFull | CollectionFailure::CacheFull(_) => {
            StatusCode::INSUFFICIENT_STORAGE
        }
        CollectionFailure::Unavailable | CollectionFailure::SavedCopyMissing => {
            StatusCode::NOT_FOUND
        }
        CollectionFailure::Coordinator
        | CollectionFailure::Interrupted
        | CollectionFailure::DirectRouteUnavailable
        | CollectionFailure::Evidence
        | CollectionFailure::Confirmation => StatusCode::BAD_GATEWAY,
        CollectionFailure::LocalIdentity
        | CollectionFailure::Authorization
        | CollectionFailure::OriginalInput
        | CollectionFailure::Verification
        | CollectionFailure::Save
        | CollectionFailure::SavedCopyUnreadable => StatusCode::UNPROCESSABLE_ENTITY,
    };
    (
        status,
        Json(json!({"code":failure.code(),"error":failure.to_string()})),
    )
}

pub async fn run(api: Api, dir: PathBuf, port: u16) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let host = format!("127.0.0.1:{}", listener.local_addr()?.port());
    let auth = LocalSession::new();
    let (router, shutdown) = workspace(api, dir, host.clone(), auth.clone(), true)?;
    println!("Client dashboard: http://{host}/");
    println!("Client unlock code: {}", auth.code());
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

pub(crate) fn workspace(
    api: Api,
    dir: PathBuf,
    host: String,
    auth: LocalSession,
    native: bool,
) -> Result<(Router, impl std::future::Future<Output = ()>)> {
    ensure!(
        dir.join("address.json").is_file(),
        "start peer-serve before dashboard"
    );
    let (closed, mut closing) = tokio::sync::watch::channel(false);
    let expires = auth.expires();
    let s = Ui {
        closed,
        artifact_transfers: Arc::new(Semaphore::new(1)),
        native_provider: native.then(|| Arc::new(Semaphore::new(1))),
        expires,
        api: Arc::new(api),
        dir,
        auth,
        host,
    };
    let private = Router::new()
        .route("/api", get(overview))
        .route("/balances", get(balances))
        .route(
            "/session-ready",
            get(|| async { Json(json!({"unlocked":true})) }),
        )
        .route("/payment-settings", get(payment_settings))
        .route("/payment-orders", get(payment_orders))
        .route("/payment-checkout", post(payment_checkout))
        .route("/payment-onboard", post(payment_onboard))
        .route("/payment-operation", post(payment_operation))
        .route("/payment-record/{kind}/{id}", get(payment_record))
        .route(
            "/peer-status",
            get(|State(s): State<Ui>| async move {
                crate::peer_budget::status(&s.dir).map(Json).map_err(err)
            }),
        )
        .route(
            "/logout",
            post(|State(s): State<Ui>| async move {
                s.closed.send_replace(true);
                StatusCode::NO_CONTENT
            }),
        )
        .route("/inputs", get(list_inputs))
        .route("/input", post(import))
        .route("/submit", post(submit))
        .route("/submission-recovery", get(submission_recovery))
        .route("/submission/{id}", get(submission_status))
        .route("/submission/{id}/acknowledge", post(acknowledge_submission))
        .route("/submission/{id}/withdraw", post(withdraw_submission))
        .route("/review-batch", post(review_batch))
        .route("/submit-batch", post(submit_batch))
        .route(
            "/batch-receipt-id",
            get(|| async { Json(json!({"id":Uuid::now_v7()})) }),
        )
        .route(
            "/reconcile-batch",
            post(reconcile_batch).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/latest-batch", get(latest_batch))
        .route("/batch-receipts", get(batch_history))
        .route("/batch-receipts/{id}", get(batch_receipt))
        .route(
            "/job-progress",
            post(job_progress).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/preview", post(preview))
        .route(
            "/resolve-schedule-time",
            post(resolve_schedule_time).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/quote", post(quote))
        .route("/trace/{id}", get(trace))
        .route("/jobs", get(jobs))
        .route("/jobs/history", get(job_history))
        .route("/jobs/overview", get(job_overview))
        .route("/schedules", get(schedules))
        .route("/schedules/search", get(search_schedules))
        .route("/schedules/upcoming", get(upcoming_schedules))
        .route("/machines", get(machines))
        .route("/local-worker", get(provider_status).post(start_provider))
        .route("/local-worker/registration", get(provider_registration))
        .route(
            "/local-worker/enrollment",
            post(enroll_provider).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/machines/{id}/label",
            axum::routing::put(rename_machine).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/schedule/{id}",
            get(schedule_definition).put(edit_schedule),
        )
        .route("/schedule/{id}/history", get(schedule_history))
        .route(
            "/schedule/{id}/history/{occurrence}",
            get(schedule_occurrence),
        )
        .route("/schedule/{id}/{control}", post(control_schedule))
        .route("/usage", get(usage))
        .route("/usage/search", get(search_usage))
        .route("/usage/export", get(export_usage))
        .route("/capacity", get(capacity))
        .route("/pools", get(pools))
        .route("/job/{id}", get(status))
        .route(
            "/job/{id}/label",
            axum::routing::put(rename_job).layer(DefaultBodyLimit::max(2048)),
        )
        .route("/job/{id}/copy-quote", post(copy_quote))
        .route(
            "/job/{id}/copy",
            post(copy_job).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/job/{id}/cancel", post(cancel_job))
        .route("/job/{id}/saved-result/{task_number}", get(saved_result))
        .route("/result/{sha}/{attempt}", post(result))
        .route(
            "/result-pickup",
            get(saved_pickup)
                .post(start_pickup)
                .layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/result-pickup/batch",
            post(start_batch_pickup).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/result-pickup/{id}", axum::routing::delete(discard_pickup))
        .route(
            "/result-pickup/{id}/exported",
            post(export_pickup).layer(DefaultBodyLimit::max(2048)),
        )
        .route("/result-pickup/{id}/files/{attempt}", get(pickup_file))
        .layer(middleware::from_fn_with_state(s.clone(), authorized));
    let router=Router::new()
        .route("/unlock-client",post(unlock_workspace).layer(DefaultBodyLimit::max(2048)))
        .route("/examples/job-batch.json",get(|| async {
            ([(header::CONTENT_TYPE, "application/json")],include_str!("../../../examples/job-batch.json"))
        }))
        .route("/examples/tone.wav",get(|| async {
            ([(header::CONTENT_TYPE, "audio/wav")],include_bytes!("../../../examples/tone.wav").as_slice())
        }))
        .route("/examples/job.schema.json",get(|| async {
            ([(header::CONTENT_TYPE, "application/json")],include_str!("../../../examples/job.schema.json"))
        }))
        .route("/examples/job-batch.schema.json",get(|| async {
            Json(crate::submission::batch_schema())
        }))
        .route("/",get(||async{let mut h=HeaderMap::new();h.insert(header::REFERRER_POLICY,HeaderValue::from_static("no-referrer"));h.insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static("default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src blob:; media-src blob:; frame-ancestors 'none'; base-uri 'none'"));(h,Html(include_str!("ui/index.html")))}))
 .route("/schedule-timing.js",get(||async{([(header::CONTENT_TYPE,"application/javascript")],include_str!("../../compute-protocol/web/schedule-timing.js"))}))
        .route("/attempt-activity.js",get(||async{([(header::CONTENT_TYPE,"application/javascript")],include_str!("../../compute-protocol/web/attempt-activity.js"))}))
        .route("/machine-directory.js",get(||async{([(header::CONTENT_TYPE,"application/javascript")],include_str!("../../compute-protocol/web/machine-directory.js"))}))
        .route("/job-copy-history.js",get(||async{([(header::CONTENT_TYPE,"application/javascript")],include_str!("../../compute-protocol/web/job-copy-history.js"))}))
        .route("/usage-history.js",get(||async{([(header::CONTENT_TYPE,"application/javascript")],include_str!("../../compute-protocol/web/usage-history.js"))}))
      .route("/checkout-recovery.js",get(||async{([(header::CONTENT_TYPE,"application/javascript")],include_str!("../../compute-protocol/web/checkout-recovery.js"))}))
        .route("/app.js",get(||async{([(header::CONTENT_TYPE,"application/javascript")],include_str!("ui/app.js"))}))
      .route("/client-unlock.js",get(client_bundle))
        .route("/fflate-0.8.2.js",get(||async{([(header::CONTENT_TYPE,"application/javascript")],concat!(
            "/*\n", include_str!("ui/vendor/fflate-LICENSE.txt"), "\n*/\n",
            include_str!("ui/vendor/fflate-0.8.2.js")
        ))}))
 .route("/app.css",get(||async{([(header::CONTENT_TYPE,"text/css")],include_str!("ui/app.css"))})).merge(private)
 .layer(DefaultBodyLimit::max(MAX_BLOB))
        .layer(middleware::map_response(|mut r: Response| async move {
            r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            r
        })).with_state(s.clone());
    let shutdown = async move {
        tokio::select! {
            _ = tokio::time::sleep_until(expires) => {},
            _ = closing.wait_for(|closed| *closed) => {},
        }
    };
    Ok((router, shutdown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_failures_return_safe_recovery_guidance() {
        let failure = consumer::InputFailure::CacheFull(crate::peer::CacheLimit::Artifacts);
        let (status, body) = err(anyhow::Error::new(failure).context("private input"));
        assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
        assert_eq!(body["code"], "input_cache_full");
        assert!(!body.to_string().contains("private"));
        let (status, body) = err(consumer::InputFailure::StorageFull.into());
        assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
        assert_eq!(body["code"], "input_storage_full");
        let failure = CollectionFailure::CacheFull(crate::peer::CacheLimit::DownloadBytes);
        let (status, body) =
            collection_error(anyhow::Error::new(failure).context("private output"));
        assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE);
        assert_eq!(body["code"], "result_storage_full");
        assert!(body.to_string().contains("256 MiB"));
        assert!(!body.to_string().contains("private"));
    }

    #[test]
    fn inactive_input_peer_reports_reconnection_guidance() {
        let (status, body) = err(consumer::InputFailure::CoordinatorUnavailable.into());
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["code"], "input_coordinator_unavailable");
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains("reconnect to the pool")
        );
    }

    #[test]
    fn batch_receipt_reference_is_optional_but_bound_to_one_uuidv7() {
        let mut headers = HeaderMap::new();
        assert_eq!(batch_receipt_id(&headers).unwrap(), None);
        let id = Uuid::now_v7();
        headers.insert("x-batch-receipt-id", id.to_string().parse().unwrap());
        assert_eq!(batch_receipt_id(&headers).unwrap(), Some(id));
        headers.append("x-batch-receipt-id", id.to_string().parse().unwrap());
        assert!(batch_receipt_id(&headers).is_err());
        headers.insert(
            "x-batch-receipt-id",
            Uuid::new_v4().to_string().parse().unwrap(),
        );
        assert!(batch_receipt_id(&headers).is_err());
    }

    #[test]
    fn expired_pairing_cannot_unlock_or_reuse_an_existing_cookie() {
        let auth = LocalSession::until(tokio::time::Instant::now());
        let host = "127.0.0.1:8787";
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, host.parse().unwrap());
        headers.insert("sec-fetch-site", "same-origin".parse().unwrap());
        headers.insert("x-pool-session", "1".parse().unwrap());
        headers.insert(header::ORIGIN, format!("http://{host}").parse().unwrap());
        headers.insert(
            header::COOKIE,
            format!("{}={}", auth.0.cookie_name, auth.0.cookie_value)
                .parse()
                .unwrap(),
        );
        assert_eq!(
            auth.check(&headers, host, false),
            Err(StatusCode::UNAUTHORIZED)
        );
        assert_eq!(
            auth.unlock(
                &headers,
                host,
                LocalUnlock {
                    code: auth.code().into()
                }
            )
            .unwrap_err(),
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn browser_requires_unambiguous_session_host_and_origin() {
        let host = "127.0.0.1:8787";
        let auth = LocalSession::new();
        let mut baseline = HeaderMap::new();
        baseline.insert(header::HOST, host.parse().unwrap());
        baseline.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        baseline.insert("x-pool-session", HeaderValue::from_static("1"));
        assert_eq!(
            auth.check(&baseline, host, false),
            Err(StatusCode::UNAUTHORIZED)
        );
        assert_eq!(
            auth.check(&baseline, host, true),
            Err(StatusCode::FORBIDDEN)
        );
        baseline.insert(header::ORIGIN, "http://127.0.0.1:8787".parse().unwrap());

        let unlocked = auth
            .unlock(
                &baseline,
                host,
                LocalUnlock {
                    code: auth.code().into(),
                },
            )
            .unwrap();
        let cookie = unlocked.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("; HttpOnly; SameSite=Strict; Path=/"));
        let cookie = cookie
            .split(';')
            .next()
            .unwrap()
            .parse::<HeaderValue>()
            .unwrap();
        baseline.insert(header::COOKIE, cookie.clone());

        for mutation in [false, true] {
            // The Docker setup and workspace share the same cookie.
            assert_eq!(auth.clone().check(&baseline, host, mutation), Ok(()));
            for (name, value, code) in [
                (
                    "host",
                    HeaderValue::from_static("other"),
                    StatusCode::FORBIDDEN,
                ),
                (
                    "origin",
                    HeaderValue::from_static("http://example.test"),
                    StatusCode::FORBIDDEN,
                ),
                (
                    "sec-fetch-site",
                    HeaderValue::from_static("cross-site"),
                    StatusCode::FORBIDDEN,
                ),
                (
                    "x-pool-session",
                    HeaderValue::from_static("other"),
                    StatusCode::UNAUTHORIZED,
                ),
                ("cookie", cookie.clone(), StatusCode::UNAUTHORIZED),
            ] {
                let mut ambiguous = baseline.clone();
                ambiguous.append(name, value);
                assert_eq!(auth.check(&ambiguous, host, mutation), Err(code), "{name}");
            }
        }
    }

    #[test]
    fn result_bytes_hold_the_transfer_slot_until_the_last_reference_is_dropped() {
        let slots = Arc::new(Semaphore::new(1));
        let slot = TransferSlot::acquire(&slots).unwrap();
        let check_busy = || {
            assert!(matches!(
                TransferSlot::acquire(&slots),
                Err((StatusCode::TOO_MANY_REQUESTS, _))
            ))
        };
        check_busy();
        let response = Bytes::from_owner(DownloadBuffer {
            bytes: vec![1, 2],
            _slot: slot.0,
        });
        let unsent = response.slice(1..);
        drop(response);
        check_busy();
        drop(unsent);
        assert!(TransferSlot::acquire(&slots).is_ok());
    }

    #[tokio::test]
    async fn desktop_result_stream_stops_after_access_changes() -> Result<()> {
        use futures_util::StreamExt;
        use std::sync::atomic::AtomicBool;

        let tenant = Uuid::new_v4();
        let denied = Arc::new(AtomicBool::new(false));
        let check = denied.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Arc::new(Api::loopback_fixture(listener.local_addr()?)?);
        let account = api.account_namespace(tenant);
        let coordinator = Router::new().route(
            "/v1/me",
            get(move || {
                let blocked = check.load(Ordering::Relaxed);
                async move {
                    if blocked {
                        StatusCode::FORBIDDEN.into_response()
                    } else {
                        Json(json!({"tenant":tenant})).into_response()
                    }
                }
            }),
        );
        let server = tokio::spawn(async { axum::serve(listener, coordinator).await });
        let slots = Arc::new(Semaphore::new(1));
        let output = vec![7; RESULT_CHUNK_BYTES + 5];
        let checksum = compute_protocol::domain::digest(&output);

        for close_dashboard in [false, true] {
            let (closed, _) = tokio::sync::watch::channel(false);
            let ui = Ui {
                api: api.clone(),
                dir: PathBuf::new(),
                auth: LocalSession::new(),
                host: "127.0.0.1:0".into(),
                expires: tokio::time::Instant::now() + std::time::Duration::from_secs(10),
                closed,
                artifact_transfers: slots.clone(),
                native_provider: None,
            };
            let response = result_response(
                &ui,
                account.clone(),
                output.clone(),
                &checksum,
                TransferSlot::acquire(&slots).unwrap(),
            )
            .await
            .expect("initial access is authorized");
            assert_eq!(
                response.headers()[header::CONTENT_LENGTH],
                output.len().to_string()
            );
            let mut body = response.into_body().into_data_stream();
            let first = body.next().await.expect("first chunk")?;
            assert_eq!(first, output[..RESULT_CHUNK_BYTES]);
            if close_dashboard {
                ui.closed.send_replace(true);
            } else {
                denied.store(true, Ordering::Relaxed);
            }
            assert!(body.next().await.expect("incomplete response").is_err());
            drop(body);
            assert_eq!(slots.available_permits(), 0);
            drop(first);
            assert_eq!(slots.available_permits(), 1);
            if !close_dashboard {
                let refusal = result_response(
                    &ui,
                    account.clone(),
                    output.clone(),
                    &checksum,
                    TransferSlot::acquire(&slots).unwrap(),
                )
                .await
                .unwrap_err();
                assert_eq!(refusal.0, StatusCode::FORBIDDEN);
                assert_eq!(refusal.1["code"], "result_account_access");
                denied.store(false, Ordering::Relaxed);
            }
        }
        server.abort();
        Ok(())
    }
}
