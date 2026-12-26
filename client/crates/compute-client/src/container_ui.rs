//! First-run desktop pairing. The scoped token stays in memory.
use crate::{
    net::{self, Api},
    ui::{LocalSession, LocalUnlock},
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware,
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use compute_protocol::{
    crypto::verifying,
    domain::{digest, hash_ok},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tower::ServiceExt;
use uuid::Uuid;

const HOST: &str = "127.0.0.1:8787";

/// Keep native credentials and artifacts under the logged-in user's private state.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn native_identity() -> Result<PathBuf> {
    use std::{io::ErrorKind, os::unix::fs::DirBuilderExt};

    // SAFETY: geteuid has no preconditions.
    ensure!(
        unsafe { libc::geteuid() } != 0,
        "Run CoreKarma as your desktop user"
    );
    #[cfg(target_os = "linux")]
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/state")));
    #[cfg(target_os = "macos")]
    let state_home = std::env::home_dir().map(|home| home.join("Library/Application Support"));
    let state_home = state_home.context("Local state directory is unavailable")?;
    ensure!(
        state_home.is_absolute(),
        "Local state directory must be absolute"
    );
    fs::create_dir_all(&state_home)?;
    let state = state_home.join("corekarma-client");
    match fs::DirBuilder::new().mode(0o700).create(&state) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    crate::peer::check_private(&state)?;
    crate::peer::desktop_identity(&state)
}

pub async fn desktop_health() -> Result<()> {
    check_desktop_http(HOST).await
}

async fn check_desktop_http(address: &str) -> Result<()> {
    let response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(2))
        .build()?
        .head(format!("http://{address}/"))
        .send()
        .await
        .context("local dashboard did not answer the health check")?;
    anyhow::ensure!(
        response.status() == StatusCode::OK,
        "local dashboard returned {}",
        response.status()
    );
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    url: String,
    ca: String,
    token: String,
    provider: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Binding {
    url: String,
    ca: String,
    tenant: Uuid,
    dispatch: String,
}

impl Binding {
    fn persist(&self, dir: &Path) -> Result<()> {
        let file = dir.join("coordinator.json");
        let temp = dir.join(format!("staged-{}", Uuid::new_v4()));
        net::private(&temp, serde_json::to_vec(self)?)?;
        let published = fs::hard_link(&temp, &file);
        fs::remove_file(temp)?;
        match published {
            Ok(()) => fs::File::open(dir)?.sync_all()?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                ensure!(
                    net::load::<Binding>(&file)? == *self,
                    "peer volume belongs to another account or coordinator"
                );
            }
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }
}

/// Check the second authenticated account lookup used to start the live peer.
pub fn check_account(dir: &Path, tenant: Uuid, dispatch: &str) -> Result<()> {
    let pin: Binding = net::load(&dir.join("coordinator.json"))?;
    ensure!(
        pin.tenant == tenant && pin.dispatch == dispatch,
        "registered account differs from paired volume"
    );
    Ok(())
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Details,
    Checking,
    StartingPeer,
    RetryPeer,
}

#[derive(Debug, Serialize)]
pub(crate) struct SetupIssue {
    #[serde(skip)]
    pub(crate) code: &'static str,
    field: Option<&'static str>,
    error: &'static str,
}

impl std::fmt::Display for SetupIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code)
    }
}

impl std::error::Error for SetupIssue {}

impl SetupIssue {
    const URL: Self = Self {
        code: "desktop_url",
        field: Some("url"),
        error: "Enter the pool's private HTTPS address with no path, query, or sign-in information.",
    };
    const CA: Self = Self {
        code: "desktop_ca",
        field: Some("ca"),
        error: "Select the pool's public CA certificate as a single PEM file up to 32 KiB.",
    };
    const TOKEN: Self = Self {
        code: "desktop_token",
        field: Some("token"),
        error: "The pool did not accept this consumer token. Generate a client token for this account and check that it is active.",
    };
    const PROVIDER: Self = Self {
        code: "desktop_provider",
        field: Some("provider"),
        error: "Use the verified provider's 64-character public key, or leave this field blank.",
    };
    const UNREACHABLE: Self = Self {
        code: "desktop_unreachable",
        field: None,
        error: "Could not verify the pool. Check the CA certificate and that its hostname resolves only to private addresses reachable from Docker.",
    };
    const BINDING: Self = Self {
        code: "desktop_binding",
        field: None,
        error: "This client data volume is already paired. Reuse its original server and account, or use a separate volume.",
    };
    const LOCAL: Self = Self {
        code: "desktop_local",
        field: None,
        error: "The client could not read or save its local settings. Check the Docker volume and try again.",
    };
}

#[derive(Clone)]
pub struct WorkspacePortal {
    auth: LocalSession,
    workspace: Arc<Mutex<Option<Router>>>,
    native: bool,
}

impl WorkspacePortal {
    pub async fn open(self, api: Api, dir: PathBuf) -> Result<()> {
        let (router, shutdown) =
            crate::ui::workspace(api, dir, HOST.into(), self.auth, self.native)?;
        *self.workspace.lock().await = Some(router);
        shutdown.await;
        Ok(())
    }
}

#[derive(Clone)]
struct Pairing {
    dir: PathBuf,
    auth: LocalSession,
    phase: watch::Sender<Phase>,
    attempt: Arc<Mutex<()>>,
    pending: mpsc::Sender<Api>,
}

fn check_scope(
    actual_scope: Option<&str>,
    mcp_scope: Option<&str>,
) -> std::result::Result<(), SetupIssue> {
    if mcp_scope.is_some() && actual_scope.is_none() {
        return Err(SetupIssue {
            code: "desktop_upgrade_required",
            field: None,
            error: "Upgrade the coordinator to confirm the MCP credential scope.",
        });
    }
    // Previous coordinators admitted only write credentials to this identity
    // endpoint. Their browser pairings remain valid without a scope field.
    if actual_scope.is_some() && actual_scope != Some(mcp_scope.unwrap_or("consumer")) {
        return Err(SetupIssue {
            code: "desktop_scope",
            field: Some("token"),
            error: "Use a Monitor jobs and usage token for monitoring or a Submit and manage jobs token for desktop setup and job automation.",
        });
    }
    Ok(())
}

async fn verified_connection(
    dir: &Path,
    origin: &str,
    pem: &str,
    token: String,
    mcp_scope: Option<&str>,
) -> std::result::Result<(Api, Binding), SetupIssue> {
    if origin.len() > 2048 {
        return Err(SetupIssue::URL);
    }
    if pem.len() > 32 * 1024 {
        return Err(SetupIssue::CA);
    }
    if !hash_ok(&token) {
        return Err(SetupIssue::TOKEN);
    }
    let url = net::coordinator_origin(origin.trim()).map_err(|_| SetupIssue::URL)?;

    // X.509 DER gives the pin a single representation across CRLF and LF files.
    let mut reader = std::io::BufReader::new(pem.as_bytes());
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    let certs = CertificateDer::pem_reader_iter(&mut reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| SetupIssue::CA)?;
    if certs.len() != 1 {
        return Err(SetupIssue::CA);
    }
    let ca = digest(certs[0].as_ref());
    let path = dir.join("coordinator.json");
    let prior: Option<Binding> = net::load_optional(&path).map_err(|_| SetupIssue::LOCAL)?;
    if mcp_scope.is_some() && prior.is_none() {
        return Err(SetupIssue {
            code: "desktop_unpaired",
            field: None,
            error: "Pair the desktop in your browser before connecting MCP.",
        });
    }
    if prior
        .as_ref()
        .is_some_and(|pin| pin.url != url.as_str() || pin.ca != ca)
    {
        return Err(SetupIssue::BINDING);
    }
    let api = Api::consumer(url.as_str(), pem.as_bytes(), token).map_err(|_| SetupIssue::CA)?;
    let me: serde_json::Value =
        api.get("/v1/me").await.map_err(|error| {
            match net::http_status(&error).map(|status| status.as_u16()) {
                Some(401 | 403) => SetupIssue::TOKEN,
                _ => SetupIssue::UNREACHABLE,
            }
        })?;
    check_scope(me["scope"].as_str(), mcp_scope)?;
    let tenant =
        serde_json::from_value(me["tenant"].clone()).map_err(|_| SetupIssue::UNREACHABLE)?;
    let dispatch = me["dispatch_public"]
        .as_str()
        .ok_or(SetupIssue::UNREACHABLE)?;
    verifying(dispatch).map_err(|_| SetupIssue::UNREACHABLE)?;
    let current = Binding {
        url: url.to_string(),
        ca,
        tenant,
        dispatch: dispatch.into(),
    };
    if prior.is_some_and(|pin| pin != current) {
        return Err(SetupIssue::BINDING);
    }
    Ok((api, current))
}

/// Automation may verify an existing pairing but cannot create or change one.
pub(crate) async fn automation_connection(dir: &Path, frame: &[u8], jobs: bool) -> Result<Api> {
    let request: Setup = crate::strict_json::parse(frame)
        .and_then(serde_json::from_value)
        .map_err(|_| anyhow::anyhow!("Invalid desktop MCP connection settings"))?;
    ensure!(
        request.provider.is_none(),
        "MCP cannot change input peer permissions"
    );
    let scope = if jobs { "consumer" } else { "consumer_read" };
    let (api, _) =
        verified_connection(dir, &request.url, &request.ca, request.token, Some(scope)).await?;
    Ok(api)
}

impl Pairing {
    async fn connect(&self, request: Setup) -> std::result::Result<Api, SetupIssue> {
        if let Some(ref provider) = request.provider {
            verifying(provider).map_err(|_| SetupIssue::PROVIDER)?;
        }
        let (api, current) =
            verified_connection(&self.dir, &request.url, &request.ca, request.token, None).await?;
        current.persist(&self.dir).map_err(|_| SetupIssue::LOCAL)?;
        if let Some(provider) = request.provider {
            // An explicit pin on setup replaces the local input allowlist.
            let keyfile = self.dir.join(format!("staged-{}", Uuid::new_v4()));
            net::private(&keyfile, provider).map_err(|_| SetupIssue::LOCAL)?;
            let result = crate::peer::configure_input_receivers(
                &self.dir,
                std::slice::from_ref(&keyfile),
                false,
            );
            let _ = fs::remove_file(keyfile);
            result.map_err(|_| SetupIssue::LOCAL)?;
        }
        Ok(api)
    }
}

async fn setup(State(s): State<Pairing>, h: HeaderMap, Json(req): Json<Setup>) -> Response {
    if let Err(code) = s.auth.check(&h, HOST, true) {
        return code.into_response();
    }
    let Ok(_attempt) = s.attempt.try_lock() else {
        return StatusCode::CONFLICT.into_response();
    };
    if matches!(*s.phase.borrow(), Phase::StartingPeer) {
        return StatusCode::CONFLICT.into_response();
    }
    let Ok(connection) = tokio::time::timeout_at(s.auth.expires(), s.connect(req)).await else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    match connection {
        Ok(api) => {
            s.phase.send_replace(Phase::StartingPeer);
            if s.pending.try_send(api).is_ok() {
                StatusCode::ACCEPTED.into_response()
            } else {
                s.phase.send_replace(Phase::RetryPeer);
                StatusCode::SERVICE_UNAVAILABLE.into_response()
            }
        }
        Err(issue) => (StatusCode::BAD_REQUEST, Json(issue)).into_response(),
    }
}

async fn unlock(
    State(s): State<Pairing>,
    headers: HeaderMap,
    Json(req): Json<LocalUnlock>,
) -> Result<Response, StatusCode> {
    s.auth.unlock(&headers, HOST, req)
}

async fn session_ready(
    State(s): State<Pairing>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, StatusCode> {
    s.auth.check(&headers, HOST, false)?;
    let mut phase = *s.phase.borrow();
    if !matches!(phase, Phase::StartingPeer) && s.attempt.try_lock().is_err() {
        phase = Phase::Checking;
    }
    Ok(Json(serde_json::json!({"phase": phase})))
}

pub async fn run<F, Future>(dir: &Path, native: bool, mut open_peer: F) -> Result<()>
where
    F: FnMut(Api, WorkspacePortal) -> Future,
    Future: std::future::Future<Output = Result<()>>,
{
    let listener =
        tokio::net::TcpListener::bind((if native { "127.0.0.1" } else { "0.0.0.0" }, 8787)).await?;
    let auth = LocalSession::new();
    if native {
        println!("CoreKarma setup: http://{HOST}/");
        println!("Client unlock code: {}", auth.code());
    } else {
        let runtime = Path::new("/run/compute-client");
        let code_file = runtime.join(format!("code-{}", Uuid::new_v4()));
        net::private(&code_file, auth.code())?;
        fs::rename(&code_file, runtime.join("unlock-code"))?;
    }
    let (pending, mut attempts) = mpsc::channel(1);
    let (phase, _) = watch::channel(Phase::Details);
    let machine_controls = native && cfg!(all(feature = "provider", target_os = "linux"));
    let setup = Router::new()
        .route("/",get(move || async move {
            let page = include_str!("ui/setup.html");
            if machine_controls {
                Html(page.replace("id=\"setup-machine-controls\" hidden", "id=\"setup-machine-controls\""))
            } else {
                Html(page.to_owned())
            }
        }))
        .route("/client-unlock.js",get(crate::ui::client_bundle))
        .route("/app.css",get(||async{([(header::CONTENT_TYPE,"text/css")],include_str!("ui/app.css"))}))
        .route("/setup",post(setup))
        .route("/session-ready",get(session_ready))
        .route("/unlock-client",post(unlock).layer(DefaultBodyLimit::max(2048)))
        .layer(DefaultBodyLimit::max(40*1024))
        .layer(middleware::map_response(|mut r:Response|async move{
            r.headers_mut().insert(header::CACHE_CONTROL,"no-store".parse().unwrap());
            r.headers_mut().insert(header::REFERRER_POLICY,"no-referrer".parse().unwrap());
            r.headers_mut().insert(header::CONTENT_SECURITY_POLICY,"default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'".parse().unwrap());
            r.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS,"nosniff".parse().unwrap());
            r
        }))
        .with_state(Pairing { dir: dir.into(), auth: auth.clone(), phase: phase.clone(), attempt: Arc::default(), pending });
    let portal = WorkspacePortal {
        auth,
        workspace: Arc::default(),
        native,
    };
    let router = Router::new().fallback({
        let workspace = portal.workspace.clone();
        move |req: Request| {
            let setup = setup.clone();
            let workspace = workspace.clone();
            async move {
                let current = workspace.lock().await.clone().unwrap_or(setup);
                current
                    .oneshot(req)
                    .await
                    .unwrap_or_else(|error| match error {})
            }
        }
    });
    #[cfg(all(feature = "provider", target_os = "linux"))]
    let router = if machine_controls {
        router.merge(crate::machine::installed_router(HOST, portal.auth.clone()))
    } else {
        router
    };
    let (stop, stopping) = oneshot::channel();
    let mut serving = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = stopping.await;
            })
            .await
    });
    tracing::info!("Client setup ready. Use the desktop launcher for the address and unlock code.");
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let result = tokio::select! {
        // First-run setup and the workspace share the original unlock deadline.
        _ = tokio::time::sleep_until(portal.auth.expires()) => Ok(()),
        _ = terminate.recv() => Ok(()),
        _ = interrupt.recv() => Ok(()),
        finished = &mut serving => return finished?.context("client setup listener stopped"),
        result = async {
            while let Some(api) = attempts.recv().await {
                let result = open_peer(api, portal.clone()).await;
                if result.is_ok() || portal.workspace.lock().await.is_some() {
                    return result;
                }
                tracing::warn!("Client could not register its peer. Setup remains open for retry.");
                phase.send_replace(Phase::RetryPeer);
            }
            anyhow::bail!("client setup listener disconnected")
        } => result,
    };
    let _ = stop.send(());
    match tokio::time::timeout(std::time::Duration::from_secs(5), &mut serving).await {
        Ok(done) => done??,
        Err(_) => {
            serving.abort();
            let _ = serving.await;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_token_scope_must_match_the_session() {
        for (expected, wrong) in [("consumer", "consumer_read"), ("consumer_read", "consumer")] {
            assert!(check_scope(Some(expected), Some(expected)).is_ok());
            let mismatch = check_scope(Some(wrong), Some(expected)).unwrap_err();
            let missing = check_scope(None, Some(expected)).unwrap_err();
            assert_eq!(
                crate::diagnostics::failure(&mismatch.into()),
                "desktop_scope"
            );
            assert_eq!(missing.code, "desktop_upgrade_required");
        }
        assert!(check_scope(None, None).is_ok());
        assert!(check_scope(Some("consumer_read"), None).is_err());
    }

    #[test]
    fn pairing_errors_keep_web_fields_and_distinct_mcp_reasons() {
        let issue = SetupIssue::BINDING;
        let web = serde_json::to_value(&issue).unwrap();
        assert!(web.get("code").is_none());
        assert_eq!(web["error"], issue.error);
        let error = anyhow::Error::new(issue).context("private context");
        assert_eq!(crate::diagnostics::failure(&error), "desktop_binding");
        let unrelated = anyhow::anyhow!("desktop_binding");
        assert_eq!(crate::diagnostics::failure(&unrelated), "other");
    }

    #[tokio::test]
    async fn desktop_health_requires_an_answer_from_the_local_ui() -> Result<()> {
        use axum::http::Method;

        for status in [
            StatusCode::OK,
            StatusCode::FOUND,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
            let address = listener.local_addr()?.to_string();
            let router = Router::new()
                .route(
                    "/",
                    get(move |method: Method, headers: HeaderMap| async move {
                        assert_eq!(method, Method::HEAD);
                        assert!(!headers.contains_key(header::AUTHORIZATION));
                        assert!(!headers.contains_key(header::COOKIE));
                        (status, [(header::LOCATION, "/other")])
                    }),
                )
                .route("/other", get(|| async { StatusCode::OK }));
            let server = tokio::spawn(async move { axum::serve(listener, router).await });
            assert_eq!(
                check_desktop_http(&address).await.is_ok(),
                status == StatusCode::OK
            );
            server.abort();
            let _ = server.await;
            assert!(check_desktop_http(&address).await.is_err());
        }
        Ok(())
    }
    #[test]
    fn persisted_volume_binds_authority_account_and_dispatch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let pin = Binding {
            url: "https://pool.test/".into(),
            ca: "a".repeat(64),
            tenant: Uuid::new_v4(),
            dispatch: "b".repeat(64),
        };
        pin.persist(dir.path())?;
        pin.persist(dir.path())?;
        check_account(dir.path(), pin.tenant, &pin.dispatch)?;
        for modified in [
            Binding {
                url: "https://another.test/".into(),
                ..pin.clone()
            },
            Binding {
                ca: "c".repeat(64),
                ..pin.clone()
            },
            Binding {
                tenant: Uuid::new_v4(),
                ..pin.clone()
            },
            Binding {
                dispatch: "d".repeat(64),
                ..pin.clone()
            },
        ] {
            assert!(modified.persist(dir.path()).is_err());
        }
        assert!(check_account(dir.path(), Uuid::new_v4(), &pin.dispatch).is_err());
        assert!(check_account(dir.path(), pin.tenant, &"c".repeat(64)).is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }
}
