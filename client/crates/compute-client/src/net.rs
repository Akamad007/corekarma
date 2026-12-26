use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use compute_protocol::clock::UtcInstant;
use compute_protocol::domain::{JobCopyOptions, JobCopySelection, MAX_BLOB};
use compute_protocol::peer::ResultRetentionKey;
use futures_util::StreamExt;
use reqwest::{Client, Method, Url, header};
use serde::de::DeserializeOwned;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

enum RequestMetadata {
    ResultStoredAt(i64),
    TrackedSubmission,
}

#[derive(Debug)]
struct HttpFailure {
    status: reqwest::StatusCode,
    code: Option<&'static str>,
    request_id: Option<uuid::Uuid>,
}

impl HttpFailure {
    fn from_response(status: reqwest::StatusCode, body: &[u8]) -> Self {
        // Keep only known coordinator codes. Error chains are printed by main.
        const CODES: &[&str] = &[
            "authorization_or_validation_denied",
            "admission_denied",
            "dispatch_profile_unavailable",
            "console_session_changed",
            "submission_id_conflict",
            "submission_id_withdrawn",
            "submission_recovery_conflict",
            "schedule_revision_conflict",
            "schedule_control_conflict",
            "schedule_deadline_elapsed",
            "resource_unavailable",
            "database_unavailable",
            "transaction_retry",
            "record_conflict",
            "database_error",
            "request_rejected",
        ];
        #[derive(serde::Deserialize)]
        struct Problem {
            request_id: uuid::Uuid,
            code: Option<String>,
        }
        let problem = serde_json::from_slice::<Problem>(body).ok();
        let code = problem
            .as_ref()
            .and_then(|problem| problem.code.as_deref())
            .and_then(|code| CODES.iter().copied().find(|known| *known == code));
        Self {
            status,
            code,
            request_id: problem.map(|problem| problem.request_id),
        }
    }
}

impl std::fmt::Display for HttpFailure {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(fmt, "server returned {}", self.status)?;
        if let Some(id) = self.request_id {
            if let Some(code) = self.code {
                write!(fmt, " ({code}, request {id})")?;
            } else {
                write!(fmt, " (request {id})")?;
            }
        }
        if self.code == Some("dispatch_profile_unavailable") {
            fmt.write_str(". Choose a workload with a qualified runtime or contact the operator.")?;
        }
        Ok(())
    }
}
impl std::error::Error for HttpFailure {}

// A schema mismatch can quote the offending value. Replace the error so that
// CLI and MCP keep the decode classification without retaining a private cause.
fn invalid_response(_: serde_json::Error) -> anyhow::Error {
    use serde::de::Error as _;
    serde_json::Error::custom("coordinator response did not match the expected schema").into()
}

pub fn decode_response<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(invalid_response)
}

pub fn response_value<T: DeserializeOwned>(value: &serde_json::Value) -> Result<T> {
    T::deserialize(value).map_err(invalid_response)
}

pub(crate) fn coordinator_origin(url: &str) -> Result<Url> {
    let base = Url::parse(url)?;
    ensure!(
        base.scheme() == "https"
            && base.host_str().is_some()
            && base.path() == "/"
            && base.query().is_none()
            && base.fragment().is_none()
            && base.username().is_empty()
            && base.password().is_none(),
        "configure a local administrator-approved HTTPS origin"
    );
    if crate::private_lan::required()? {
        crate::private_lan::check_origin(&base)?;
    }
    Ok(base)
}

pub(crate) fn http_status(error: &anyhow::Error) -> Option<reqwest::StatusCode> {
    error
        .downcast_ref::<HttpFailure>()
        .map(|failure| failure.status)
}

pub(crate) fn http_error_code(error: &anyhow::Error, status: reqwest::StatusCode) -> Option<&str> {
    error
        .downcast_ref::<HttpFailure>()
        .filter(|failure| failure.status == status)?
        .code
}

fn retry_peer_start(error: &anyhow::Error) -> bool {
    if let Some(status) = http_status(error) {
        return matches!(status.as_u16(), 408 | 429 | 502 | 503 | 504);
    }
    error
        .downcast_ref::<reqwest::Error>()
        .is_some_and(|e| e.is_timeout() || e.is_connect())
}

#[derive(Debug)]
pub(crate) enum ResultReport {
    Transfer,
    Acknowledgement,
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleControl {
    Pause,
    Resume,
}

#[derive(clap::Args, Clone)]
pub struct Connection {
    #[arg(
        long,
        env = "POOL_URL",
        default_value = "https://localhost:9443",
        global = true
    )]
    pub url: String,
    #[arg(long, env = "POOL_CA", global = true)]
    pub ca: Option<PathBuf>,
    #[arg(long, env = "POOL_TOKEN_FILE", global = true)]
    pub token: Option<PathBuf>,
}
#[cfg(feature = "provider")]
pub mod rotation;

fn node_pem(dir: &Path) -> Result<Vec<u8>> {
    use crate::local_journal::read_optional;
    if let Some(pem) = read_optional(&dir.join("identity.pem"), 16_384)? {
        return Ok(pem);
    }
    let mut pem =
        read_optional(&dir.join("node.pem"), 8192)?.context("missing node certificate")?;
    pem.extend(read_optional(&dir.join("node.key"), 8192)?.context("missing node key")?);
    Ok(pem)
}

#[derive(Clone)]
pub struct Api {
    base: Url,
    c: tokio::sync::watch::Sender<Client>,
    token: Option<String>,
    coordinator_namespace: String,
}
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct JobHistoryQuery {
    /// Pass next_after from the previous page with the same filters.
    after: Option<uuid::Uuid>,
    /// Match a job name, ID, workload name or workload identifier. Up to 128 characters.
    q: Option<String>,
    /// One of active, queued, pickup, verified, stop_unconfirmed, cancelled, scheduled, immediate.
    status: Option<String>,
    /// Use desc for newest first (the default) or asc for oldest first.
    sort: Option<String>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InputCursor {
    /// Previous page's next_after value. Omit for the first page.
    after: Option<String>,
}

#[derive(serde::Deserialize, serde::Serialize)]
pub(crate) struct RegisteredInputPage {
    inputs: Vec<RegisteredInput>,
    next_after: Option<String>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct RegisteredInput {
    sha256: String,
    bytes: u32,
}

impl Api {
    #[cfg(test)]
    pub(crate) fn loopback_fixture(address: std::net::SocketAddr) -> Result<Self> {
        ensure!(address.ip().is_loopback(), "test server must use loopback");
        Ok(Self {
            base: Url::parse(&format!("http://{address}"))?,
            c: tokio::sync::watch::Sender::new(
                Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(5))
                    .build()?,
            ),
            token: None,
            coordinator_namespace: "loopback-fixture".into(),
        })
    }

    pub fn new(config: &Connection, identity: Option<&Path>) -> Result<Self> {
        let ca = fs::read(
            config
                .ca
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("POOL_CA required"))?,
        )?;
        // Once enrolled, a worker authenticates only with its node certificate.
        // An inherited POOL_TOKEN_FILE may still name an account or enrollment token.
        let token = if identity.is_some() {
            None
        } else {
            config.token.as_deref().map(read_token).transpose()?
        };
        let identity = identity.map(node_pem).transpose()?;
        Self::connect(&config.url, &ca, token, identity.as_deref())
    }

    /// The identity provider JWT may only go to the exchange endpoint.
    /// Ignore any inherited pool token and return only the expiry to the CLI.
    pub async fn exchange_oidc(config: &Connection, input: &Path, out: &Path) -> Result<i64> {
        #[derive(serde::Deserialize)]
        struct Issued {
            token: String,
            expires: i64,
        }
        let connection = Connection {
            token: None,
            ..config.clone()
        };
        let mut api = Self::new(&connection, None)?;
        api.token = Some(read_identity_token(input)?);
        let issued: Issued = api.post("/v1/oidc/exchange", &()).await?;
        ensure!(
            compute_protocol::domain::hash_ok(&issued.token),
            "invalid API credential"
        );
        private(out, issued.token)?;
        Ok(issued.expires)
    }

    /// The local setup screen supplies the user's pinned TLS CA and scoped token.
    pub fn consumer(url: &str, ca: &[u8], token: String) -> Result<Self> {
        ensure!(
            compute_protocol::domain::hash_ok(&token),
            "expected a scoped CoreKarma token"
        );
        Self::connect(url, ca, Some(token), None)
    }

    fn connect(
        url: &str,
        ca: &[u8],
        token: Option<String>,
        identity: Option<&[u8]>,
    ) -> Result<Self> {
        let base = coordinator_origin(url)?;
        let mut b = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_pem(ca)?)
            .timeout(Duration::from_secs(25));
        if crate::private_lan::required()? {
            b = b.dns_resolver(std::sync::Arc::new(crate::private_lan::PrivateLanDns));
        }
        if let Some(pem) = identity {
            b = b.identity(reqwest::Identity::from_pem(pem)?)
        }
        Ok(Self {
            coordinator_namespace: compute_protocol::domain::digest(
                &[base.as_str().as_bytes(), b"\0", ca].concat(),
            ),
            base,
            c: tokio::sync::watch::Sender::new(b.build()?),
            token,
        })
    }
    pub async fn bytes(&self, m: Method, path: &str, data: Option<(Bytes, &str)>) -> Result<Bytes> {
        self.bytes_keyed(m, path, data, None, None, None).await
    }
    async fn bytes_keyed<'a>(
        &self,
        m: Method,
        path: &str,
        data: Option<(Bytes, &str)>,
        key: Option<uuid::Uuid>,
        query: impl IntoIterator<Item = (&'a str, String)>,
        metadata: Option<RequestMetadata>,
    ) -> Result<Bytes> {
        ensure!(
            path.starts_with("/v1/") && !path.contains("..") && !path.contains('?'),
            "invalid resource"
        );
        let mut url = self.base.clone();
        url.set_path(path);
        for (name, value) in query {
            url.query_pairs_mut().append_pair(name, &value);
        }
        // Each request owns a client clone. In-flight requests finish on the old TLS pool.
        let mut req = self.c.borrow().request(m, url);
        if let Some(id) = key {
            req = req.header("idempotency-key", id.to_string());
        }
        req = match metadata {
            Some(RequestMetadata::ResultStoredAt(time)) => req.header(
                compute_protocol::wire::RESULT_STORED_AT_HEADER,
                time.to_string(),
            ),
            Some(RequestMetadata::TrackedSubmission) => {
                req.header("x-pool-submission-recovery", "tracked")
            }
            None => req,
        };
        if let Some(t) = &self.token {
            req = req.bearer_auth(t.trim())
        }
        if let Some((body, mime)) = data {
            ensure!(body.len() <= MAX_BLOB, "request too large");
            req = req.header(header::CONTENT_TYPE, mime).body(body)
        }
        let resp = req
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .inspect_err(|error| {
                tracing::debug!(
                    timeout = error.is_timeout(),
                    connect = error.is_connect(),
                    "coordinator request interrupted"
                );
            })?;
        let status = resp.status();
        ensure!(
            resp.content_length().is_none_or(|l| l <= MAX_BLOB as u64),
            "response too large"
        );
        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(reqwest::Error::without_url)?;
            ensure!(buf.len() + chunk.len() <= MAX_BLOB, "transfer limit");
            buf.extend_from_slice(&chunk)
        }
        if !status.is_success() {
            let error = HttpFailure::from_response(status, &buf);
            if let Some(id) = error.request_id {
                tracing::debug!(request_id = %id, status = status.as_u16(), "coordinator rejected request");
            }
            return Err(error.into());
        }
        Ok(buf.into())
    }

    pub(crate) async fn pool_batch_history(
        &self,
        query: Option<String>,
        before: Option<uuid::Uuid>,
    ) -> Result<serde_json::Value> {
        let filters = [
            query.map(|query| ("q", query)),
            before.map(|id| ("before", id.to_string())),
        ];
        let response = self
            .bytes_keyed(
                Method::GET,
                "/v1/batches",
                None,
                None,
                filters.into_iter().flatten(),
                None,
            )
            .await?;
        decode_response(&response)
    }
    /// Keep the peer offline until its tenant and signing key are authenticated.
    pub async fn peer_account(&self) -> Result<serde_json::Value> {
        let mut seconds = 1;
        loop {
            match self.get("/v1/me").await {
                Ok(account) => return Ok(account),
                Err(e) if retry_peer_start(&e) => {
                    tracing::warn!(
                        retry_seconds = seconds,
                        "consumer peer awaiting authenticated coordinator"
                    );
                    tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
                    seconds = (seconds * 2).min(30);
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub(crate) fn coordinator_namespace(&self) -> &str {
        &self.coordinator_namespace
    }

    #[cfg(all(feature = "provider", target_os = "linux"))]
    pub(crate) fn matches_origin(&self, url: &Url) -> bool {
        self.base.origin() == url.origin()
    }

    pub(crate) fn account_namespace(&self, tenant: uuid::Uuid) -> String {
        compute_protocol::domain::digest(
            &[self.coordinator_namespace().as_bytes(), tenant.as_bytes()].concat(),
        )
    }

    pub async fn get_page<T: DeserializeOwned>(
        &self,
        path: &str,
        after: Option<uuid::Uuid>,
    ) -> Result<T> {
        decode_response(
            &self
                .bytes_keyed(
                    Method::GET,
                    path,
                    None,
                    None,
                    after.map(|id| ("after", id.to_string())),
                    None,
                )
                .await?,
        )
    }

    pub(crate) async fn job_history(&self, page: JobHistoryQuery) -> Result<serde_json::Value> {
        let query = [
            ("after", page.after.map(|id| id.to_string())),
            ("q", page.q),
            ("status", page.status),
            ("sort", page.sort),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)));
        let bytes = self
            .bytes_keyed(Method::GET, "/v1/jobs/history", None, None, query, None)
            .await?;
        decode_response(&bytes)
    }

    pub(crate) async fn job_overview(&self) -> Result<serde_json::Value> {
        self.get("/v1/jobs/overview").await
    }

    pub(crate) async fn search_usage(
        &self,
        search: compute_protocol::usage::UsageSearch,
    ) -> Result<serde_json::Value> {
        let bytes = self.usage_request("/v1/usage/search", search).await?;
        decode_response(&bytes)
    }

    pub(crate) async fn export_usage(
        &self,
        search: compute_protocol::usage::UsageSearch,
    ) -> Result<Bytes> {
        self.usage_request("/v1/usage/export", search).await
    }

    async fn usage_request(
        &self,
        path: &str,
        search: compute_protocol::usage::UsageSearch,
    ) -> Result<Bytes> {
        let query = [
            ("job", search.job.map(|id| id.to_string())),
            ("machine", search.machine.map(|id| id.to_string())),
            ("q", search.q),
            ("role", search.role.map(|role| role.as_str().to_owned())),
            ("asset", search.asset.map(|asset| asset.as_str().to_owned())),
            ("from", search.from.map(|date| date.to_string())),
            ("through", search.through.map(|date| date.to_string())),
            ("after", search.after.map(|id| id.to_string())),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)));
        self.bytes_keyed(Method::GET, path, None, None, query, None)
            .await
    }

    pub(crate) async fn machines(
        &self,
        page: compute_protocol::machines::MachineSearch,
    ) -> Result<compute_protocol::machines::MachinePage> {
        let query = [
            ("q", page.q),
            ("after", page.after.map(|id| id.to_string())),
            ("id", page.id.map(|id| id.to_string())),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)));
        let bytes = self
            .bytes_keyed(Method::GET, "/v1/machines", None, None, query, None)
            .await?;
        decode_response(&bytes)
    }

    pub(crate) async fn rename_machine(
        &self,
        id: uuid::Uuid,
        name: compute_protocol::machines::MachineName,
    ) -> Result<serde_json::Value> {
        let bytes = self
            .bytes(
                Method::PUT,
                &format!("/v1/machines/{id}/label"),
                Some((serde_json::to_vec(&name)?.into(), "application/json")),
            )
            .await?;
        decode_response(&bytes)
    }

    pub(crate) async fn search_schedules(
        &self,
        filters: compute_protocol::schedule::ScheduleSearch,
    ) -> Result<serde_json::Value> {
        let query = [
            ("after", filters.after.map(|id| id.to_string())),
            ("q", filters.q),
            (
                "status",
                filters.status.map(|status| status.as_str().to_owned()),
            ),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)));
        let bytes = self
            .bytes_keyed(Method::GET, "/v1/schedules/search", None, None, query, None)
            .await?;
        decode_response(&bytes)
    }

    pub(crate) async fn upcoming_schedules(
        &self,
        filters: compute_protocol::schedule::UpcomingSchedulesQuery,
    ) -> Result<compute_protocol::schedule::UpcomingSchedulePage> {
        let query = [
            ("q", filters.q),
            ("limit", filters.limit.map(|value| value.to_string())),
            ("after_time", filters.after_time.map(|at| at.to_rfc3339())),
            ("after_id", filters.after_id.map(|id| id.to_string())),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key, value)));
        let bytes = self
            .bytes_keyed(
                Method::GET,
                "/v1/schedules/upcoming",
                None,
                None,
                query,
                None,
            )
            .await?;
        decode_response(&bytes)
    }

    pub async fn job_tasks(
        &self,
        job: uuid::Uuid,
        after: Option<uuid::Uuid>,
        ready_only: bool,
        needs_attention: bool,
        task_number: Option<i32>,
    ) -> Result<serde_json::Value> {
        let query = [
            after.map(|id| ("after", id.to_string())),
            ready_only.then(|| ("ready_only", "true".into())),
            needs_attention.then(|| ("needs_attention", "true".into())),
            task_number.map(|number| ("task_number", number.to_string())),
        ];
        let bytes = self
            .bytes_keyed(
                Method::GET,
                &format!("/v1/jobs/{job}"),
                None,
                None,
                query.into_iter().flatten(),
                None,
            )
            .await?;
        decode_response(&bytes)
    }

    pub(crate) async fn list_inputs(&self, page: InputCursor) -> Result<RegisteredInputPage> {
        use compute_protocol::domain::hash_ok;
        ensure!(
            page.after.as_deref().is_none_or(hash_ok),
            "Invalid input cursor. Use next_after from the previous page."
        );
        let response = self
            .bytes_keyed(
                Method::GET,
                "/v1/inputs",
                None,
                None,
                page.after.map(|sha| ("after", sha)),
                None,
            )
            .await?;
        let page: RegisteredInputPage = decode_response(&response)?;
        ensure!(
            page.inputs.len() <= 25
                && page
                    .inputs
                    .iter()
                    .all(|input| { hash_ok(&input.sha256) && input.bytes as usize <= MAX_BLOB })
                && page.next_after.as_deref().is_none_or(hash_ok),
            "Coordinator returned an invalid input page."
        );
        Ok(page)
    }

    pub(crate) async fn result_removable(&self, tenant: uuid::Uuid, sha: &str) -> Result<bool> {
        #[derive(serde::Deserialize)]
        struct RetentionDecision {
            removable: bool,
        }

        ensure!(
            compute_protocol::domain::hash_ok(sha),
            "invalid result digest"
        );
        let response = self
            .bytes_keyed(
                Method::GET,
                &format!("/v1/node/results/{sha}/retention"),
                None,
                None,
                Some(("tenant", tenant.to_string())),
                None,
            )
            .await?;
        Ok(decode_response::<RetentionDecision>(&response)?.removable)
    }

    pub(crate) async fn removable_results(
        &self,
        keys: &[ResultRetentionKey],
    ) -> Result<Option<Vec<ResultRetentionKey>>> {
        let response = match self.post("/v1/node/results/retention", &keys).await {
            Ok(response) => response,
            Err(error)
                if error
                    .downcast_ref::<HttpFailure>()
                    .is_some_and(|failure| failure.status == reqwest::StatusCode::NOT_FOUND) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let mut cleared: Vec<ResultRetentionKey> = response;
        ensure!(
            cleared.len() <= keys.len() && cleared.iter().all(|key| keys.contains(key)),
            "coordinator returned an unexpected retention decision"
        );
        cleared.sort_unstable();
        ensure!(
            cleared.windows(2).all(|pair| pair[0] != pair[1]),
            "coordinator returned a duplicate retention decision"
        );
        Ok(Some(cleared))
    }
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        decode_response(&self.bytes(Method::GET, path, None).await?)
    }

    pub(crate) async fn upload_input(
        &self,
        peer: String,
        recipient: String,
        data: &[u8],
    ) -> Result<serde_json::Value> {
        let response = self
            .bytes_keyed(
                Method::POST,
                "/v1/inputs/upload",
                Some((Bytes::copy_from_slice(data), "application/octet-stream")),
                None,
                [("peer", peer), ("recipient", recipient)],
                None,
            )
            .await?;
        decode_response(&response)
    }

    pub async fn coordinator_input(
        &self,
        attempt: uuid::Uuid,
        transfer: uuid::Uuid,
    ) -> Result<Bytes> {
        self.bytes(
            Method::GET,
            &format!("/v1/node/{attempt}/input-data/{transfer}"),
            None,
        )
        .await
    }

    pub(crate) async fn rename_job(
        &self,
        id: uuid::Uuid,
        label: &str,
    ) -> Result<serde_json::Value> {
        let label = label.trim();
        let json = serde_json::json!({"label": (!label.is_empty()).then_some(label)});
        let bytes = self
            .bytes(
                Method::PUT,
                &format!("/v1/jobs/{id}/label"),
                Some((serde_json::to_vec(&json)?.into(), "application/json")),
            )
            .await?;
        decode_response(&bytes)
    }
    pub(crate) async fn edit_schedule<T: DeserializeOwned>(
        &self,
        id: uuid::Uuid,
        revision: i64,
        definition: &compute_protocol::schedule::ScheduleDefinition,
    ) -> Result<T> {
        decode_response(
            &self
                .bytes_keyed(
                    Method::PUT,
                    &format!("/v1/schedules/{id}"),
                    Some((serde_json::to_vec(definition)?.into(), "application/json")),
                    None,
                    Some(("revision", revision.to_string())),
                    None,
                )
                .await?,
        )
    }
    pub async fn submit<T: DeserializeOwned>(
        &self,
        path: &str,
        value: &impl serde::Serialize,
        key: Option<uuid::Uuid>,
    ) -> Result<T> {
        self.submit_request(path, value, key, false).await
    }

    pub async fn change_schedule_state(
        &self,
        id: uuid::Uuid,
        control: ScheduleControl,
        revision: Option<i64>,
    ) -> Result<serde_json::Value> {
        let revision = match revision {
            Some(revision) => revision,
            None => {
                #[derive(serde::Deserialize)]
                struct Snapshot {
                    id: uuid::Uuid,
                    control_revision: Option<String>,
                }
                let snapshot: Snapshot =
                    self.get(&format!("/v1/schedules/{id}/definition")).await?;
                ensure!(snapshot.id == id, "unexpected schedule status");
                snapshot
                    .control_revision
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Update the pool to a version that supports schedule control revisions."
                        )
                    })?
                    .parse()?
            }
        };
        ensure!(revision > 0, "invalid schedule control revision");
        let action = match control {
            ScheduleControl::Pause => "pause",
            ScheduleControl::Resume => "resume",
        };
        let bytes = self
            .bytes_keyed(
                Method::POST,
                &format!("/v1/schedules/{id}/{action}"),
                Some((Bytes::from_static(b"null"), "application/json")),
                None,
                Some(("if_control_revision", revision.to_string())),
                None,
            )
            .await?;
        decode_response(&bytes)
    }

    pub(crate) async fn submit_request<T: DeserializeOwned>(
        &self,
        path: &str,
        value: &impl serde::Serialize,
        key: Option<uuid::Uuid>,
        track: bool,
    ) -> Result<T> {
        let body = serde_jcs::to_vec(value)?;
        let hash = compute_protocol::domain::digest(&serde_jcs::to_vec(&(path, value))?);
        let id = key.unwrap_or(uuid::Uuid::parse_str(&hash[..32])?);
        decode_response(
            &self
                .bytes_keyed(
                    Method::POST,
                    path,
                    Some((body.into(), "application/json")),
                    Some(id),
                    None,
                    track.then_some(RequestMetadata::TrackedSubmission),
                )
                .await?,
        )
    }
    pub(crate) async fn job_copy(
        &self,
        job: uuid::Uuid,
        options: JobCopyOptions,
        request_id: Option<uuid::Uuid>,
    ) -> Result<serde_json::Value> {
        let action = if request_id.is_some() {
            "copy"
        } else {
            "copy-quote"
        };
        let selection = (options.selection == JobCopySelection::Missed)
            .then(|| ("selection", "missed".to_owned()));
        let response = self
            .bytes_keyed(
                Method::POST,
                &format!("/v1/jobs/{job}/{action}"),
                Some((Bytes::from_static(b"null"), "application/json")),
                request_id,
                selection,
                None,
            )
            .await?;
        decode_response(&response)
    }

    pub async fn poll(
        &self,
        poll: &compute_protocol::wire::Poll,
        block: Option<compute_protocol::wire::AdmissionBlock>,
    ) -> Result<Option<compute_protocol::wire::Dispatch>> {
        let body = Bytes::from(serde_json::to_vec(poll)?);
        let response = self
            .bytes_keyed(
                Method::POST,
                "/v1/node/poll",
                Some((body.clone(), "application/json")),
                None,
                block.map(|reason| ("admission_block", reason.as_str().to_owned())),
                None,
            )
            .await;
        // Older coordinators reject the new query value before handling the poll.
        // The unchanged paused body still closes admission on those versions.
        let response = match response {
            Err(error)
                if block == Some(compute_protocol::wire::AdmissionBlock::LocalRecovery)
                    && poll.policy.paused
                    && http_status(&error) == Some(reqwest::StatusCode::BAD_REQUEST) =>
            {
                self.bytes_keyed(
                    Method::POST,
                    "/v1/node/poll",
                    Some((body, "application/json")),
                    None,
                    None,
                    None,
                )
                .await?
            }
            other => other?,
        };
        decode_response(&response)
    }

    pub async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        value: &impl serde::Serialize,
    ) -> Result<T> {
        decode_response(
            &self
                .bytes(
                    Method::POST,
                    path,
                    Some((serde_json::to_vec(value)?.into(), "application/json")),
                )
                .await?,
        )
    }

    pub(crate) async fn post_result_report(
        &self,
        report: ResultReport,
        value: &impl serde::Serialize,
    ) -> Result<serde_json::Value> {
        let path = match report {
            ResultReport::Transfer => "/v1/results/transfer",
            ResultReport::Acknowledgement => "/v1/results/ack",
        };
        let body = Bytes::from(serde_json::to_vec(value)?);
        // The coordinator deduplicates the signed proof. Keep the body fixed
        // even when a write may have committed before the response was lost.
        let mut retry_delays = [250, 500].into_iter();
        loop {
            match self
                .bytes(Method::POST, path, Some((body.clone(), "application/json")))
                .await
            {
                Ok(response) => return decode_response(&response),
                Err(error)
                    if retry_peer_start(&error)
                        || error.downcast_ref::<reqwest::Error>().is_some_and(|error| {
                            error.is_request() || error.is_body() || error.is_decode()
                        }) =>
                {
                    let Some(delay_ms) = retry_delays.next() else {
                        return Err(error);
                    };
                    tracing::debug!(?report, delay_ms, "retrying identical result report");
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    pub async fn finish(
        &self,
        proof: &compute_protocol::crypto::Envelope,
        stored_at: std::time::SystemTime,
    ) -> Result<()> {
        let time = UtcInstant::from(stored_at);
        self.bytes_keyed(
            Method::POST,
            "/v1/node/finish",
            Some((serde_json::to_vec(proof)?.into(), "application/json")),
            None,
            None,
            Some(RequestMetadata::ResultStoredAt(time.timestamp_millis())),
        )
        .await?;
        Ok(())
    }
}
pub fn load<T: DeserializeOwned>(p: &Path) -> Result<T> {
    let bytes = bounded_file(p)?;
    if matches!(p.extension().and_then(|x| x.to_str()), Some("yaml" | "yml")) {
        Ok(serde_yaml_ng::from_slice(&bytes)?)
    } else {
        Ok(serde_json::from_slice(&bytes)?)
    }
}
/// Only a missing leaf selects the default. Open the leaf once with O_NOFOLLOW.
pub(crate) fn load_optional<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match load(path) {
        Ok(value) => Ok(Some(value)),
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// A marker is active even when it is a dangling link or cannot be inspected.
pub fn stop_marker(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}
/// Apply the same file policy as the desktop MCP bridge. Inspect the opened
/// descriptor and bound the actual read even if the file grows concurrently.
fn read_credential(path: &Path, limit: u64) -> Result<String> {
    use std::{io::Read, os::unix::fs::MetadataExt};
    let file = open_leaf(path)?;
    let meta = file.metadata()?;
    // SAFETY: geteuid reads the effective uid with no pointer arguments.
    let owner = unsafe { libc::geteuid() };
    ensure!(
        meta.is_file() && meta.uid() == owner && meta.mode() & 0o077 == 0,
        "use a regular token file owned by the current user with permissions 0600"
    );
    ensure!(meta.len() <= limit, "invalid token file size");
    let mut value = String::new();
    file.take(limit + 1).read_to_string(&mut value)?;
    ensure!(value.len() as u64 <= limit, "invalid token file size");
    Ok(value.trim().to_owned())
}

fn read_token(path: &Path) -> Result<String> {
    let token = read_credential(path, 128)?;
    ensure!(
        compute_protocol::domain::hash_ok(&token),
        "expected a scoped CoreKarma token"
    );
    Ok(token)
}

fn read_identity_token(path: &Path) -> Result<String> {
    // The coordinator verifies the JWT signature and claims. Here we only
    // check the bounded transport format, allowing a trailing CRLF in the file.
    let value = read_credential(path, 16384 + 2)?;
    ensure!(
        value.len() <= 16384
            && value.split('.').count() == 3
            && value.split('.').all(|part| !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))),
        "expected a compact signed identity access token"
    );
    Ok(value)
}

pub fn private(path: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes.as_ref())?;
    f.sync_all()?;
    Ok(())
}
pub fn bounded_file(p: &Path) -> Result<Vec<u8>> {
    read_bounded(&open_leaf(p)?)
}
pub(crate) fn matching_file(path: &Path, len: u32, sha: &str) -> Result<Option<Vec<u8>>> {
    let file = match open_leaf(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "unexpected artifact file type");
    if metadata.len() != u64::from(len) {
        return Ok(None);
    }
    let bytes = read_bounded(&file)?;
    Ok(
        (bytes.len() == len as usize && compute_protocol::domain::digest(&bytes) == sha)
            .then_some(bytes),
    )
}
pub(crate) fn open_leaf(p: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(p)
}
pub(crate) fn read_bounded(f: &fs::File) -> Result<Vec<u8>> {
    use std::io::Read;
    let metadata = f.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_BLOB as u64,
        "bounded regular file required"
    );
    let mut v = Vec::new();
    f.take(MAX_BLOB as u64 + 1).read_to_end(&mut v)?;
    ensure!(v.len() <= MAX_BLOB, "input size limit");
    Ok(v)
}

pub(crate) const RESULT_STAGING_PREFIX: &str = ".compute-pool-staging-";
pub(crate) const RESULT_STAGING_SUFFIX_LEN: usize = 6;
pub(crate) const DOWNLOAD_STAGE: &str = ".compute-pool-download-staging";

/// Publish in the chosen directory only after every byte has been written.
/// A concurrent publisher can win only by creating the same verified content.
pub(crate) fn publish_result(path: &Path, clear: &[u8]) -> Result<()> {
    publish_staged(
        path,
        clear,
        RESULT_STAGING_PREFIX,
        RESULT_STAGING_SUFFIX_LEN,
    )
}

/// The caller holds the peer's cache lock throughout this publication.
pub(crate) fn publish_download(path: &Path, clear: &[u8]) -> Result<()> {
    publish_staged(path, clear, DOWNLOAD_STAGE, 0)
}

fn publish_staged(path: &Path, clear: &[u8], prefix: &str, random_bytes: usize) -> Result<()> {
    use std::io::{ErrorKind, Write};
    ensure!(clear.len() <= MAX_BLOB, "result size limit");
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory = fs::File::open(parent)?;
    let existing = match open_leaf(path) {
        Ok(file) => Some(file),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let mut staged = tempfile::Builder::new()
                .prefix(prefix)
                .rand_bytes(random_bytes)
                .tempfile_in(parent)?;
            staged.as_file_mut().write_all(clear)?;
            staged.as_file().sync_all()?;
            match staged.persist_noclobber(path) {
                Ok(_) => None,
                Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Some(open_leaf(path)?),
                Err(e) => return Err(e.error.into()),
            }
        }
        Err(e) => return Err(e.into()),
    };
    if let Some(file) = existing {
        ensure!(
            read_bounded(&file)? == clear,
            "destination contains different content"
        );
        file.sync_all()?;
    }
    directory.sync_all()?;
    Ok(())
}

/// Account for blocks available to unprivileged users on the actual target filesystem.
pub(crate) fn disk_space(dir: &Path) -> Result<(u128, u128)> {
    use std::os::fd::AsRawFd;
    let file = fs::File::open(dir)?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the open descriptor and output buffer remain valid for the call.
    if unsafe { libc::fstatvfs(file.as_raw_fd(), stats.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: fstatvfs initialized the buffer on its successful return.
    let stats = unsafe { stats.assume_init() };
    let unit = u128::from(stats.f_frsize);
    Ok((
        u128::from(stats.f_blocks) * unit,
        u128::from(stats.f_bavail) * unit,
    ))
}

pub(crate) fn disk_headroom(dir: &Path, additional: u64) -> Result<()> {
    disk_headroom_with_floor(dir, additional, 0)
}

pub(crate) const DISK_RESERVE_BYTES: u128 = 64 * 1024 * 1024;

pub(crate) fn disk_headroom_with_floor(
    dir: &Path,
    additional: u64,
    minimum_gib: u32,
) -> Result<()> {
    let (_, available) = disk_space(dir)?;
    ensure!(
        available >= required_free_disk(additional, minimum_gib),
        DiskHeadroomExhausted
    );
    Ok(())
}

pub(crate) fn required_free_disk(additional: u64, minimum_gib: u32) -> u128 {
    u128::from(additional) + (u128::from(minimum_gib) << 30).max(DISK_RESERVE_BYTES)
}

#[derive(Debug)]
struct DiskHeadroomExhausted;

impl std::fmt::Display for DiskHeadroomExhausted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("local disk headroom exhausted")
    }
}

impl std::error::Error for DiskHeadroomExhausted {}

pub(crate) fn disk_capacity_exhausted(error: &anyhow::Error) -> bool {
    use std::io::{Error, ErrorKind};
    error.downcast_ref::<DiskHeadroomExhausted>().is_some()
        || error.chain().any(|cause| {
            cause.downcast_ref::<Error>().is_some_and(|error| {
                matches!(
                    error.kind(),
                    ErrorKind::StorageFull | ErrorKind::QuotaExceeded
                )
            })
        })
}
#[cfg(test)]
mod file_tests {
    use super::*;
    #[test]
    fn local_stop_marker_treats_a_dangling_entry_as_active() {
        let dir = tempfile::tempdir().unwrap();
        let stop = dir.path().join("STOP");
        assert!(!stop_marker(&stop));
        std::os::unix::fs::symlink("absent", &stop).unwrap();
        assert!(stop_marker(&stop));
    }

    #[test]
    fn accepts_only_bounded_regular_files() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        private(&source, b"ordinary input").unwrap();
        assert_eq!(bounded_file(&source).unwrap(), b"ordinary input");
        let link = dir.path().join("link");
        symlink(&source, &link).unwrap();
        assert!(bounded_file(&link).is_err());
        assert!(bounded_file(dir.path()).is_err());
        fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .unwrap()
            .set_len(MAX_BLOB as u64 + 1)
            .unwrap();
        assert!(bounded_file(&source).is_err());
    }
}

#[cfg(test)]
mod peer_bootstrap_tests {
    use super::*;

    #[test]
    fn coordinator_errors_preserve_known_conflicts_and_guidance() {
        use reqwest::StatusCode;

        let id = uuid::Uuid::new_v4();
        for code in ["submission_id_conflict", "submission_id_withdrawn"] {
            let body = serde_json::json!({"request_id": id, "code": code, "error": "private"});
            let error = anyhow::Error::new(HttpFailure::from_response(
                StatusCode::CONFLICT,
                body.to_string().as_bytes(),
            ));
            assert_eq!(http_error_code(&error, StatusCode::CONFLICT), Some(code));
            assert_eq!(http_error_code(&error, StatusCode::FORBIDDEN), None);
            assert!(!format!("{error:?}").contains("private"));
        }
        let body = serde_json::json!({"request_id": id, "code":"dispatch_profile_unavailable"});
        let error = HttpFailure::from_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            body.to_string().as_bytes(),
        );
        assert!(error.to_string().contains("qualified runtime"));
    }

    #[tokio::test]
    async fn coordinator_errors_exclude_path_code_and_invalid_response_values() -> Result<()> {
        use axum::{Json, Router, http::StatusCode, routing::post};
        use serde_json::{Value, json};

        let id = uuid::Uuid::new_v4();
        let app = Router::new()
            .route(
                "/v1/results/{hash}/ticket",
                post(move || async move {
                    (
                        StatusCode::FORBIDDEN,
                        Json(json!({
                            "request_id":id, "code":"private_code", "error":"private detail"
                        })),
                    )
                }),
            )
            .route(
                "/v1/oidc/exchange",
                post(|| async { Json(json!("private credential")) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api::loopback_fixture(listener.local_addr()?)?;
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let digest = "a".repeat(64);
        let path = format!("/v1/results/{digest}/ticket");
        let rejection = api
            .post::<Value>(&path, &())
            .await
            .unwrap_err()
            .context("pickup failed");
        let invalid = api.post::<i64>("/v1/oidc/exchange", &()).await.unwrap_err();
        server.abort();
        let rendered = format!("{rejection:?}");
        assert!(rendered.contains("403") && rendered.contains(&id.to_string()));
        assert!(!rendered.contains("private") && !rendered.contains(&digest));
        assert!(!rendered.contains("/v1/"));
        assert_eq!(http_error_code(&rejection, StatusCode::FORBIDDEN), None);
        assert_eq!(crate::diagnostics::failure(&rejection), "access_denied");

        let invalid_field = response_value::<i64>(&json!("private field")).unwrap_err();
        for error in [invalid, invalid_field] {
            assert_eq!(crate::diagnostics::failure(&error), "json");
            assert!(!format!("{error:?}").contains("private"));
        }
        Ok(())
    }

    #[tokio::test]
    async fn coordinator_errors_strip_transport_urls_even_when_body_is_interrupted() -> Result<()> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api::loopback_fixture(listener.local_addr()?)?;
        let server = tokio::spawn(async move {
            for send_headers in [false, true] {
                let (mut stream, _) = listener.accept().await?;
                let mut request = [0; 1024];
                assert!(stream.read(&mut request).await? > 0);
                if send_headers {
                    stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 123\r\n\r\npartial")
                        .await?;
                }
                stream.shutdown().await?;
            }
            Ok::<_, std::io::Error>(())
        });
        for _ in 0..2 {
            let error = api
                .pool_batch_history(Some("private_query".into()), None)
                .await
                .unwrap_err();
            let transport = error
                .downcast_ref::<reqwest::Error>()
                .expect("expected transport failure");
            assert!(transport.url().is_none());
            let rendered = format!("{error:?}");
            assert!(!rendered.contains("private_query") && !rendered.contains("/v1/"));
        }
        server.await??;
        Ok(())
    }

    #[tokio::test]
    async fn older_coordinator_still_receives_paused_poll_during_local_recovery() -> Result<()> {
        use axum::{
            Router, extract::OriginalUri, http::StatusCode, response::IntoResponse, routing::post,
        };
        use compute_protocol::wire::{AdmissionBlock, Capacity, Poll};
        use std::sync::{Arc, Mutex};

        let requests = Arc::new(Mutex::new(Vec::new()));
        let observed = requests.clone();
        let app = Router::new().route(
            "/v1/node/poll",
            post(
                move |OriginalUri(uri): OriginalUri, body: Bytes| async move {
                    let query = uri.query().map(str::to_owned);
                    let rejected = query.is_some();
                    observed.lock().unwrap().push((query, body));
                    if rejected {
                        StatusCode::BAD_REQUEST.into_response()
                    } else {
                        axum::Json(serde_json::Value::Null).into_response()
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api {
            base: Url::parse(&format!("http://{}/", listener.local_addr()?))?,
            coordinator_namespace: "old-coordinator".into(),
            c: tokio::sync::watch::Sender::new(
                Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(5))
                    .build()?,
            ),
            token: None,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let mut policy: compute_protocol::domain::Policy =
            serde_json::from_str(include_str!("../../../examples/overnight-provider.json"))?;
        policy.paused = true;
        let poll = Poll {
            protocol: compute_protocol::PROTOCOL,
            capacity: Capacity {
                arch: std::env::consts::ARCH.into(),
                limits: policy.limits.clone(),
                gpu_uuids: vec![],
                gpu_free_mib: Default::default(),
                profiles: policy.profiles.clone().into_iter().collect(),
            },
            policy,
        };
        let result = api.poll(&poll, Some(AdmissionBlock::LocalRecovery)).await;
        server.abort();
        assert!(result?.is_none());
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].0.as_deref(),
            Some("admission_block=local_recovery")
        );
        assert!(requests[1].0.is_none());
        assert_eq!(requests[0].1, requests[1].1);
        assert!(
            serde_json::from_slice::<Poll>(&requests[1].1)?
                .policy
                .paused
        );
        Ok(())
    }

    #[tokio::test]
    async fn schedule_controls_forward_exact_revisions_and_preserve_conflicts() -> Result<()> {
        use axum::{
            Json, Router,
            extract::OriginalUri,
            http::StatusCode,
            routing::{get, post},
        };
        use serde_json::json;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use uuid::Uuid;

        let id = Uuid::new_v4();
        let reads = Arc::new(AtomicUsize::new(0));
        let snapshot_reads = reads.clone();
        let version = i64::MAX - 1;
        let fixture = Router::new()
            .route(
                &format!("/v1/schedules/{id}/definition"),
                get(move || {
                    let count = snapshot_reads.fetch_add(1, Ordering::Relaxed);
                    async move {
                        if count == 0 {
                            Json(json!({"id":id,"control_revision":version.to_string()}))
                        } else {
                            Json(json!({"id":id}))
                        }
                    }
                }),
            )
            .route(
                &format!("/v1/schedules/{id}/pause"),
                post(move |OriginalUri(uri): OriginalUri| async move {
                    assert_eq!(
                        uri.query(),
                        Some(format!("if_control_revision={version}").as_str())
                    );
                    Json(json!({"paused":1}))
                }),
            )
            .route(
                &format!("/v1/schedules/{id}/resume"),
                post(|OriginalUri(uri): OriginalUri| async move {
                    assert_eq!(uri.query(), Some("if_control_revision=7"));
                    (
                        StatusCode::CONFLICT,
                        Json(json!({"error":"Schedule changed since it was checked."})),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api {
            base: Url::parse(&format!("http://{}", listener.local_addr()?))?,
            coordinator_namespace: "schedule-control-test".into(),
            c: tokio::sync::watch::Sender::new(
                Client::builder().timeout(Duration::from_secs(5)).build()?,
            ),
            token: None,
        };
        let server = tokio::spawn(async move { axum::serve(listener, fixture).await });
        assert_eq!(
            api.change_schedule_state(id, ScheduleControl::Pause, None)
                .await?,
            json!({"paused":1})
        );
        let conflict = api
            .change_schedule_state(id, ScheduleControl::Resume, Some(7))
            .await
            .unwrap_err();
        assert_eq!(http_status(&conflict), Some(StatusCode::CONFLICT));
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        let unsupported = api
            .change_schedule_state(id, ScheduleControl::Pause, None)
            .await
            .unwrap_err();
        assert!(unsupported.to_string().contains("Update the pool"));
        assert_eq!(reads.load(Ordering::Relaxed), 2);
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn saved_copy_rechecks_coordinator_access_and_current_accepted_attempt() -> Result<()> {
        use crate::{consumer, peer, saved_result};
        use axum::{
            Json, Router, extract::OriginalUri, http::StatusCode, response::IntoResponse,
            routing::get,
        };
        use serde_json::json;
        use std::{
            os::unix::fs::DirBuilderExt,
            sync::{
                Arc,
                atomic::{AtomicU8, Ordering},
            },
        };
        use uuid::Uuid;

        let dir = tempfile::tempdir()?;
        let peer_dir = dir.path().join("peer");
        fs::DirBuilder::new().mode(0o700).create(&peer_dir)?;
        let job = Uuid::new_v4();
        let attempt = Uuid::new_v4();
        let tenant = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let cipher = compute_protocol::domain::digest(b"ciphertext");
        let mode = Arc::new(AtomicU8::new(0));
        let job_mode = mode.clone();
        let account_mode = mode.clone();
        let fixture_cipher = cipher.clone();
        let app = Router::new()
            .route(
                &format!("/v1/jobs/{job}"),
                get(move |OriginalUri(uri): OriginalUri| async move {
                    assert_eq!(uri.query(), Some("task_number=3"));
                    let mode = job_mode.load(Ordering::Relaxed);
                    if mode == 1 {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    Json(json!({"tasks":[{
                        "shard":2,
                        "state": if mode == 2 {"awaiting_delivery"} else {"accepted"},
                        "attempt": if mode == 3 {Uuid::new_v4()} else {attempt},
                        "output_sha256":fixture_cipher,
                        "can_download":false
                    }]}))
                    .into_response()
                }),
            )
            .route(
                "/v1/me",
                get(move || async move {
                    let scoped = if account_mode.load(Ordering::Relaxed) == 4 {
                        other_tenant
                    } else {
                        tenant
                    };
                    Json(json!({"tenant":scoped}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api {
            coordinator_namespace: "saved result test".into(),
            base: Url::parse(&format!("http://{}/", listener.local_addr()?))?,
            c: tokio::sync::watch::Sender::new(
                Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(5))
                    .build()?,
            ),
            token: None,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let account = api.account_namespace(tenant);
        peer::save_download(&peer_dir, &cipher, b"verified result")?;
        saved_result::remember(
            &peer_dir,
            saved_result::Reference {
                account: &account,
                job,
                attempt,
                ciphertext_sha256: &cipher,
            },
            b"verified result",
        )?;
        let output = consumer::saved_output(&api, &peer_dir, job, 3).await?;
        assert_eq!(output.bytes, b"verified result");
        assert_eq!(output.attempt, attempt);
        for (setting, code) in [
            (1, "result_account_access"),
            (2, "result_no_saved_copy"),
            (3, "result_no_saved_copy"),
            (4, "result_no_saved_copy"),
        ] {
            mode.store(setting, Ordering::Relaxed);
            let result = consumer::saved_output(&api, &peer_dir, job, 3).await;
            assert_eq!(
                result.err().and_then(|error| error
                    .downcast_ref::<consumer::CollectionFailure>()
                    .map(|failure| failure.code())),
                Some(code)
            );
        }
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn result_reports_replay_the_same_body_after_a_lost_response() -> Result<()> {
        use axum::{
            Router,
            body::Body,
            extract::{OriginalUri, State},
            http::StatusCode,
            response::{IntoResponse, Response},
            routing::post,
        };
        use std::{
            collections::HashMap,
            sync::{Arc, Mutex},
        };

        type Reports = Arc<Mutex<HashMap<String, Vec<Bytes>>>>;
        let observed = Reports::default();
        let report = |OriginalUri(uri): OriginalUri,
                      State(observed): State<Reports>,
                      body: Bytes| async move {
            let path = uri.path();
            let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
            let count = {
                let mut observed = observed.lock().unwrap();
                let attempts = observed.entry(path.into()).or_default();
                attempts.push(body);
                attempts.len()
            };
            if value["policy"] == "denied" {
                return StatusCode::UNPROCESSABLE_ENTITY.into_response();
            }
            if path == "/v1/results/transfer" {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            if count == 1 {
                // Record the report, send part of the success response, then disconnect.
                let chunks = futures_util::stream::unfold(false, |started| async move {
                    if started {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        Some((
                            Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset)),
                            true,
                        ))
                    } else {
                        Some((Ok(Bytes::from_static(b"{")), true))
                    }
                });
                return Response::new(Body::from_stream(chunks));
            }
            axum::Json(serde_json::json!({"accepted": true})).into_response()
        };
        let app = Router::new()
            .route("/v1/results/ack", post(report))
            .route("/v1/results/transfer", post(report))
            .with_state(observed.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api {
            coordinator_namespace: String::new(),
            base: Url::parse(&format!("http://{}/", listener.local_addr()?))?,
            c: tokio::sync::watch::Sender::new(
                Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(5))
                    .build()?,
            ),
            token: None,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let body = serde_json::json!({"test_receipt": "unchanged"});
        let accepted = api
            .post_result_report(ResultReport::Acknowledgement, &body)
            .await?;
        assert_eq!(accepted["accepted"], true);
        let error = api
            .post_result_report(ResultReport::Transfer, &body)
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<HttpFailure>().unwrap().status,
            StatusCode::SERVICE_UNAVAILABLE
        );
        let denied = serde_json::json!({"policy": "denied"});
        let error = api
            .post_result_report(ResultReport::Acknowledgement, &denied)
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<HttpFailure>().unwrap().status,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        server.abort();

        let body = Bytes::from(serde_json::to_vec(&body)?);
        let observed = observed.lock().unwrap();
        assert_eq!(
            observed["/v1/results/ack"],
            [
                body.clone(),
                body.clone(),
                Bytes::from(serde_json::to_vec(&denied)?)
            ]
        );
        assert_eq!(
            observed["/v1/results/transfer"],
            [body.clone(), body.clone(), body]
        );
        Ok(())
    }

    #[tokio::test]
    async fn retention_checks_send_the_tenant_and_a_failed_lookup_does_not_block_pruning()
    -> Result<()> {
        use crate::peer;
        use axum::{
            Json, Router,
            extract::{Path as RoutePath, Query},
            http::StatusCode,
            routing::get,
        };
        use compute_protocol::domain::digest;
        use std::time::SystemTime;
        use uuid::Uuid;

        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("peer");
        peer::init(&dir)?;
        let stored_at = SystemTime::now() - Duration::from_secs(25 * 3600);
        let stage = |id, output: &[u8], time| -> Result<(Uuid, String, PathBuf)> {
            let tenant = Uuid::from_u128(id);
            let sha = digest(output);
            peer::save_result(&dir, tenant, output, time)?;
            let path = dir.join("blobs").join(format!("result-{tenant}-{sha}"));
            Ok((tenant, sha, path))
        };
        let (failed, failed_sha, failed_path) = stage(1, b"age-encryption.org/v1\na", stored_at)?;
        let (closed, closed_sha, closed_path) = stage(2, b"age-encryption.org/v1\nb", stored_at)?;
        let (open, open_sha, open_path) = stage(3, b"age-encryption.org/v1\nc", stored_at)?;
        let (_, _, young_path) = stage(4, b"age-encryption.org/v1\nd", SystemTime::now())?;
        let (_, _, capped_path) = stage(5, b"age-encryption.org/v1\ne", stored_at)?;
        fs::File::open(&capped_path)?.set_times(
            fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(73 * 3600)),
        )?;

        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RetentionQuery {
            tenant: Uuid,
        }

        let router = Router::new().route(
            "/v1/node/results/{sha}/retention",
            get(
                move |RoutePath(sha): RoutePath<String>, Query(query): Query<RetentionQuery>| {
                    let status = match (query.tenant, &sha) {
                        (id, sha) if id == failed && sha == &failed_sha => {
                            Err(StatusCode::SERVICE_UNAVAILABLE)
                        }
                        (id, sha) if id == closed && sha == &closed_sha => Ok(true),
                        (id, sha) if id == open && sha == &open_sha => Ok(false),
                        _ => Err(StatusCode::BAD_REQUEST),
                    };
                    async move {
                        status.map(|removable| Json(serde_json::json!({"removable": removable})))
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api {
            coordinator_namespace: String::new(),
            base: Url::parse(&format!("http://{}", listener.local_addr()?))?,
            c: tokio::sync::watch::Sender::new(
                Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(5))
                    .build()?,
            ),
            token: None,
        };
        let server = tokio::spawn(async move { axum::serve(listener, router).await });
        let mut cursor = None;
        let error = peer::prune_provider_results(&api, &dir, &mut cursor)
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<HttpFailure>().unwrap().status,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(failed_path.is_file());
        assert!(closed_path.is_file());
        assert!(!capped_path.exists());
        peer::prune_provider_results(&api, &dir, &mut cursor).await?;
        assert!(!closed_path.exists());
        assert!(failed_path.is_file());
        assert!(open_path.is_file());
        assert!(young_path.is_file());
        peer::prune_provider_results(&api, &dir, &mut cursor).await?;
        assert!(cursor.is_none());
        server.abort();
        Ok(())
    }
    #[tokio::test]
    async fn batched_retention_checks_delete_only_authorized_cache_entries() -> Result<()> {
        use axum::{Json, Router, routing::post};
        use std::sync::{Arc, Mutex};
        use std::time::SystemTime;
        use uuid::Uuid;

        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("peer");
        crate::peer::init(&dir)?;
        let stored_at = SystemTime::now() - Duration::from_secs(25 * 3600);
        let output = b"age-encryption.org/v1\nrecord";
        let stage = |tenant: Uuid| -> Result<(ResultRetentionKey, PathBuf)> {
            crate::peer::save_result(&dir, tenant, output, stored_at)?;
            let sha256 = compute_protocol::domain::digest(output);
            let path = dir.join("blobs").join(format!("result-{tenant}-{sha256}"));
            Ok((ResultRetentionKey { tenant, sha256 }, path))
        };
        let (closed, closed_path) = stage(Uuid::from_u128(1))?;
        let (open, open_path) = stage(Uuid::from_u128(2))?;
        let trace = Arc::new(Mutex::new(Vec::new()));
        let observed = trace.clone();
        let response = Arc::new(Mutex::new(vec![ResultRetentionKey {
            tenant: Uuid::from_u128(3),
            sha256: closed.sha256.clone(),
        }]));
        let sent = response.clone();
        let router = Router::new().route(
            "/v1/node/results/retention",
            post(move |Json(keys): Json<Vec<ResultRetentionKey>>| {
                observed.lock().unwrap().push(keys);
                let decisions = sent.lock().unwrap().clone();
                async move { Json(decisions) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api {
            coordinator_namespace: String::new(),
            base: Url::parse(&format!("http://{}", listener.local_addr()?))?,
            c: tokio::sync::watch::Sender::new(
                Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(5))
                    .build()?,
            ),
            token: None,
        };
        let server = tokio::spawn(async move { axum::serve(listener, router).await });
        let mut cursor = None;
        assert!(
            crate::peer::prune_provider_results(&api, &dir, &mut cursor)
                .await
                .is_err()
        );
        assert!(closed_path.is_file() && open_path.is_file());
        assert!(cursor.is_none());

        *response.lock().unwrap() = vec![closed.clone()];
        crate::peer::prune_provider_results(&api, &dir, &mut cursor).await?;
        assert!(!closed_path.exists() && open_path.is_file());
        assert_eq!(
            *trace.lock().unwrap(),
            [vec![closed.clone(), open.clone()], vec![closed, open]]
        );
        server.abort();
        Ok(())
    }

    #[test]
    fn oidc_exchange_keeps_identity_tokens_separate_from_pool_credentials() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("identity");
        let compact = format!("e30.{}.fixture_signature", "a".repeat(200));
        private(&path, format!("{compact}\r\n"))?;
        assert_eq!(read_identity_token(&path)?, compact);
        assert!(read_token(&path).is_err());
        for invalid in [
            "a".repeat(64),
            "x.y.\nz".into(),
            "x..z".into(),
            format!("a.b.{}", "c".repeat(16381)),
        ] {
            fs::write(&path, invalid)?;
            assert!(read_identity_token(&path).is_err());
        }
        Ok(())
    }

    #[test]
    fn credentials_require_a_private_bounded_regular_file() -> anyhow::Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir()?;
        let secret = dir.path().join("credential");
        let alias = dir.path().join("alias");
        let value = "b".repeat(64);
        private(&secret, &value)?;
        assert_eq!(read_token(&secret)?, value);
        symlink(&secret, &alias)?;
        assert!(read_token(&alias).is_err());
        assert!(read_token(dir.path()).is_err());
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o640))?;
        assert!(read_token(&secret).is_err());
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o600))?;
        for invalid in [
            format!("{value}\n{value}"),
            "invalid".into(),
            format!("{value}{}", " ".repeat(65)),
        ] {
            fs::write(&secret, invalid)?;
            assert!(read_token(&secret).is_err());
        }
        Ok(())
    }

    #[test]
    fn enrolled_worker_never_loads_or_attaches_account_bearer() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
        let ca = dir.path().join("ca.pem");
        fs::write(&ca, cert.cert.pem())?;
        private(&dir.path().join("node.pem"), cert.cert.pem())?;
        private(&dir.path().join("node.key"), cert.key_pair.serialize_pem())?;
        let token = dir.path().join("token");
        let config = Connection {
            url: "https://localhost:9443".into(),
            ca: Some(ca),
            token: Some(token.clone()),
        };
        let worker = Api::new(&config, Some(dir.path()))?;
        assert!(worker.token.is_none());
        assert!(Api::new(&config, None).is_err());
        let credential = "a".repeat(64);
        private(&token, format!("{credential}\n"))?;
        assert!(Api::new(&config, Some(dir.path()))?.token.is_none());
        assert_eq!(
            Api::new(&config, None)?.token.as_deref(),
            Some(credential.as_str())
        );
        Ok(())
    }

    #[test]
    fn denied_credentials_are_terminal_and_temporary_failures_retry() {
        for (status, retry) in [
            (401, false),
            (403, false),
            (404, false),
            (429, true),
            (503, true),
        ] {
            let error = HttpFailure {
                status: reqwest::StatusCode::from_u16(status).unwrap(),
                code: None,
                request_id: None,
            };
            assert_eq!(retry_peer_start(&error.into()), retry);
        }
    }
}
