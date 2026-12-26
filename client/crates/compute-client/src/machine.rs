//! Authenticated loopback console for an explicitly authorized machine owner.
use crate::{
    supervisor,
    ui::{LocalSession, LocalUnlock},
};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

#[derive(Clone)]
struct Console {
    socket: PathBuf,
    host: String,
    auth: LocalSession,
}

type Denied = (StatusCode, Json<Value>);

fn denied(status: StatusCode, message: &'static str) -> Denied {
    (status, Json(json!({"error":message})))
}

impl Console {
    fn authenticated(
        &self,
        headers: &HeaderMap,
        mutation: bool,
    ) -> std::result::Result<(), Denied> {
        self.auth
            .check(headers, &self.host, mutation)
            .map_err(|status| {
                denied(
                    status,
                    "Unlock the local CoreKarma app to manage this machine.",
                )
            })
    }
}

async fn login(
    State(console): State<Console>,
    headers: HeaderMap,
    Json(unlock): Json<LocalUnlock>,
) -> std::result::Result<Response, Denied> {
    console
        .auth
        .unlock(&headers, &console.host, unlock)
        .map_err(|status| {
            denied(
                status,
                "Use the local unlock code shown when CoreKarma started.",
            )
        })
}

async fn current(
    State(c): State<Console>,
    headers: HeaderMap,
) -> std::result::Result<Json<Value>, Denied> {
    relay(&c, headers, supervisor::OperatorOp::Status, false).await
}

async fn session(
    State(c): State<Console>,
    headers: HeaderMap,
) -> std::result::Result<Json<Value>, Denied> {
    c.authenticated(&headers, false)?;
    Ok(Json(json!({"unlocked":true})))
}

async fn hardware(
    State(c): State<Console>,
    headers: HeaderMap,
) -> std::result::Result<Json<Value>, Denied> {
    relay(&c, headers, supervisor::OperatorOp::Hardware, false).await
}

async fn control(
    State(c): State<Console>,
    headers: HeaderMap,
    Json(op): Json<supervisor::OperatorOp>,
) -> std::result::Result<Json<Value>, Denied> {
    relay(&c, headers, op, true).await
}

async fn relay(
    c: &Console,
    headers: HeaderMap,
    op: supervisor::OperatorOp,
    mutation: bool,
) -> std::result::Result<Json<Value>, Denied> {
    c.authenticated(&headers, mutation)?;
    let result = tokio::time::timeout(
        Duration::from_secs(12),
        supervisor::operator_request(&c.socket, op),
    )
    .await;
    match result {
        Ok(Ok(data)) => Ok(Json(data)),
        Ok(Err(error)) => {
            if error.is::<supervisor::AdmissionChanged>() {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({"code":"admission_changed","error":error.to_string()})),
                ));
            }
            use supervisor::SharingEditError;
            if let Some(reason) = error.downcast_ref::<SharingEditError>() {
                let status = match reason {
                    SharingEditError::Changed => StatusCode::CONFLICT,
                    SharingEditError::Invalid => StatusCode::UNPROCESSABLE_ENTITY,
                };
                return Err((
                    status,
                    Json(json!({"code":reason.code(),"error":reason.to_string()})),
                ));
            }
            Err(supervisor_unavailable())
        }
        Err(_) => Err(supervisor_unavailable()),
    }
}

fn supervisor_unavailable() -> Denied {
    denied(
        StatusCode::SERVICE_UNAVAILABLE,
        "The local supervisor did not confirm the request. Check its service and operator socket, then refresh.",
    )
}

pub(crate) fn installed_router(host: &str, auth: LocalSession) -> Router {
    router(Console {
        socket: PathBuf::from("/run/compute-pool/operator.sock"),
        host: host.into(),
        auth,
    })
}

fn router(c: Console) -> Router {
    Router::new()
        .route("/machine", get(|| async {
            Html(include_str!("ui/machine.html"))
        }))
        .route("/machine/app.css", get(|| async {
            ([(header::CONTENT_TYPE, "text/css")], include_str!("ui/app.css"))
        }))
        .route("/machine/app.js", get(|| async {
            ([(header::CONTENT_TYPE, "application/javascript")], include_str!("ui/machine.js"))
        }))
        .route("/machine/unlock", post(login))
        .route("/machine/status", get(current))
        .route("/machine/session", get(session))
        .route("/machine/hardware", get(hardware))
        .route("/machine/control", post(control))
        .layer(DefaultBodyLimit::max(16384))
        .layer(axum::middleware::map_response(|mut r: Response| async move {
            let h = r.headers_mut();
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
            h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
            h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
                "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'"
            ));
            r
        })).with_state(c)
}

pub async fn serve(socket: PathBuf, port: u16) -> Result<()> {
    // SAFETY: geteuid takes no arguments and only reads the process identity.
    ensure!(
        unsafe { libc::geteuid() } != 0,
        "run machine-dashboard as its designated local owner"
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let host = format!("127.0.0.1:{}", listener.local_addr()?.port());
    let auth = LocalSession::new();
    println!("Machine console: http://{host}/machine");
    println!("Local unlock code: {}", auth.code());
    let expires = auth.expires();
    axum::serve(listener, router(Console { socket, host, auth }))
        .with_graceful_shutdown(tokio::time::sleep_until(expires))
        .await?;
    Ok(())
}
