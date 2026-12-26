use crate::{
    App,
    api::R,
    console::{self, Session},
    db,
    operator_access::{self, PasswordRole},
};
use anyhow::{Context, Result, ensure};
use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use compute_protocol::domain::name_ok;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

static PASSWORD_WORK: Semaphore = Semaphore::const_new(2);
const DUMMY: &str = "$argon2id$v=19$m=19456,t=2,p=1$Y29tcHV0ZS1wb29sLWR1bW15$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Credentials {
    username: String,
    password: String,
}

fn valid_password(password: &str) -> bool {
    password.len() <= 1024 && password.chars().count() >= 15 && !password.contains(char::is_control)
}

fn verifier(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut rand::rngs::OsRng);
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| anyhow::anyhow!("password hashing failed"))?
        .to_string())
}

fn signup_enabled() -> bool {
    std::env::var("POOL_ALLOW_SIGNUP").is_ok_and(|value| value == "1")
}

pub(super) async fn settings() -> Json<Value> {
    Json(json!({"signup": signup_enabled()}))
}

pub(super) async fn signup(
    State(app): State<App>,
    headers: HeaderMap,
    Json(credentials): Json<Credentials>,
) -> R<Response> {
    console::browser_request(&headers, true)?;
    if !signup_enabled() {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    register(&app.pg, &headers, credentials, None).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct InvitationCredentials {
    username: String,
    password: String,
    invitation: String,
}

pub(super) async fn accept_invitation(
    State(app): State<App>,
    headers: HeaderMap,
    Json(req): Json<InvitationCredentials>,
) -> R<Response> {
    console::browser_request(&headers, true)?;
    if !compute_protocol::domain::hash_ok(&req.invitation) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    register(
        &app.pg,
        &headers,
        Credentials {
            username: req.username,
            password: req.password,
        },
        Some(&compute_protocol::domain::digest(req.invitation.as_bytes())),
    )
    .await
}

async fn register(
    pg: &PgPool,
    headers: &HeaderMap,
    credentials: Credentials,
    invitation: Option<&str>,
) -> R<Response> {
    let username = credentials.username.trim().to_ascii_lowercase();
    if username.len() < 3 || !name_ok(&username) || !valid_password(&credentials.password) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let Ok(slot) = PASSWORD_WORK.try_acquire() else {
        return Ok(StatusCode::TOO_MANY_REQUESTS.into_response());
    };
    let hash = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        verifier(&credentials.password)
    })
    .await
    .context("registration interrupted")??;
    let mut tx = pg.begin().await?;
    db::login_name_lock(&mut tx, &username).await?;
    let accepted = if let Some(digest) = invitation {
        let row: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM console_invitations WHERE digest=$1 AND username=$2
             AND NOT revoked AND accepted_by IS NULL AND expires>clock_timestamp() FOR UPDATE",
        )
        .bind(digest)
        .bind(&username)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(StatusCode::FORBIDDEN.into_response());
        };
        Some(row)
    } else {
        if db::name_reserved(&mut tx, &username).await? {
            return Ok(StatusCode::CONFLICT.into_response());
        }
        None
    };
    let account = Uuid::new_v4();
    let inserted =
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2) ON CONFLICT(name) DO NOTHING")
            .bind(account)
            .bind(username)
            .execute(&mut *tx)
            .await?;
    if inserted.rows_affected() == 0 {
        return Ok(StatusCode::CONFLICT.into_response());
    }
    let session: Session = sqlx::query_as(
        "INSERT INTO console_passwords(account,verifier,scope) VALUES($1,$2,'consumer')
         RETURNING account,scope,clock_timestamp()+interval '15 minutes'",
    )
    .bind(account)
    .bind(hash)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(invitation) = accepted {
        let changed = sqlx::query(
            "UPDATE console_invitations SET accepted_by=$2 WHERE id=$1 AND expires>clock_timestamp()",
        )
        .bind(invitation)
        .bind(account)
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Ok(StatusCode::FORBIDDEN.into_response());
        }
        db::event(
            &mut tx,
            "console.invitation_accepted",
            invitation,
            json!({"account":account}),
        )
        .await?;
    }
    db::event(&mut tx, "account.signed_up", account, json!({})).await?;
    console::create_session(tx, headers, session, None, false).await
}

pub(super) async fn login<const DATABASE: bool>(
    State(app): State<App>,
    headers: HeaderMap,
    Json(credentials): Json<Credentials>,
) -> R<Response> {
    console::browser_request(&headers, true)?;
    let username = credentials.username.trim().to_ascii_lowercase();
    if !name_ok(&username) || !valid_password(&credentials.password) {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let Ok(slot) = PASSWORD_WORK.try_acquire() else {
        return Ok(StatusCode::TOO_MANY_REQUESTS.into_response());
    };
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "UPDATE console_passwords p SET
           attempts=CASE WHEN p.window_started<=statement_timestamp()-interval '1 minute' THEN 1 ELSE p.attempts+1 END,
           window_started=CASE WHEN p.window_started<=statement_timestamp()-interval '1 minute' THEN statement_timestamp() ELSE p.window_started END
         FROM accounts a WHERE a.name=$1 AND a.id=p.account AND NOT a.disabled
         AND (p.attempts<12 OR p.window_started<=statement_timestamp()-interval '1 minute')
         RETURNING p.account,p.verifier",
    )
    .bind(username)
    .fetch_optional(&app.pg)
    .await?;
    let expected = row.as_ref().map_or(DUMMY, |(_, hash)| hash).to_owned();
    let verified = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        PasswordHash::new(&expected).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(credentials.password.as_bytes(), &hash)
                .is_ok()
        })
    })
    .await
    .context("sign-in interrupted")?;
    let Some((account, hash)) = row.filter(|_| verified) else {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    };
    let mut tx = app.pg.begin().await?;
    let enabled: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM accounts WHERE id=$1 AND NOT disabled FOR SHARE")
            .bind(account)
            .fetch_optional(&mut *tx)
            .await?;
    if enabled.is_none() {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let session: Option<Session> = sqlx::query_as(
        "SELECT account,scope,clock_timestamp()+interval '15 minutes' FROM console_passwords
         WHERE account=$1 AND verifier=$2 FOR UPDATE",
    )
    .bind(account)
    .bind(hash)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(session) = session else {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    };
    if DATABASE && session.1 != "admin" {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    console::create_session(tx, &headers, session, None, DATABASE).await
}

pub(super) async fn configure(
    pg: &PgPool,
    account: Uuid,
    password: String,
    role: PasswordRole,
) -> Result<()> {
    ensure!(
        valid_password(&password),
        "password must have at least 15 characters and at most 1024 UTF-8 bytes without control characters"
    );
    let hash = tokio::task::spawn_blocking(move || verifier(&password)).await??;
    operator_access::set_password(pg, account, hash, role).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header;
    use std::{sync::Arc, time::Duration};

    fn cookie(response: &HeaderMap) -> Result<&str> {
        let header = response
            .get(header::SET_COOKIE)
            .context("missing session")?
            .to_str()?;
        ensure!(
            header.contains("; Secure; HttpOnly; SameSite=Strict;"),
            "missing cookie protections"
        );
        header.split(';').next().context("missing cookie")
    }

    #[tokio::test]
    #[ignore = "uses disposable PostgreSQL schema and loopback HTTPS in DATABASE_URL"]
    async fn password_signup_sessions_and_admin_records_are_separated() -> Result<()> {
        let (primary, schema, mut app, publisher) = crate::qualification::test_database().await?;
        // This fixture checks which shared offers a customer can see in an opt-in pool.
        app.contribution_credits = true;
        let test_passphrase = "testing with a long passphrase";
        let name = "new-member";
        let signup = |username: &str| Credentials {
            username: username.into(),
            password: test_passphrase.into(),
        };
        let created = register(&app.pg, &HeaderMap::new(), signup(name), None)
            .await
            .map_err(|_| anyhow::anyhow!("registration failed"))?;
        assert_eq!(created.status(), StatusCode::NO_CONTENT);
        let regular_session = cookie(created.headers())?;
        let duplicate = register(&app.pg, &HeaderMap::new(), signup("New-Member"), None)
            .await
            .map_err(|_| anyhow::anyhow!("duplicate registration failed"))?;
        assert_eq!(duplicate.status(), StatusCode::CONFLICT);
        let (member, verifier, scope): (Uuid, String, String) = sqlx::query_as(
            "SELECT a.id,p.verifier,p.scope FROM accounts a JOIN console_passwords p ON p.account=a.id WHERE name=$1",
        ).bind(name).fetch_one(&app.pg).await?;
        assert_eq!(scope, "consumer");
        assert!(verifier.starts_with("$argon2id$"));
        assert!(!verifier.contains(test_passphrase));

        let admin = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'pool-admin')")
            .bind(admin)
            .execute(&app.pg)
            .await?;
        sqlx::query("INSERT INTO accounts(id,name) SELECT gen_random_uuid(),'sample-'||n FROM generate_series(1,55) n")
            .execute(&app.pg).await?;
        configure(&app.pg, admin, test_passphrase.into(), PasswordRole::Admin).await?;

        let scratch = tempfile::tempdir()?;
        let dir = scratch.path().join("pki");
        crate::pki::init(&dir, "127.0.0.1")?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .https_only(true)
            .timeout(Duration::from_secs(8))
            .add_root_certificate(reqwest::Certificate::from_pem(&std::fs::read(
                dir.join("ca.pem"),
            )?)?)
            .build()?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("https://{}", listener.local_addr()?);
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(crate::pki::tls(&dir)?));
        let serving = tokio::spawn(crate::transport::serve(
            listener,
            tls,
            crate::api::routes(app.clone()),
        ));
        let auth = |username: &str, password: &str| {
            client
                .post(format!("{base}/console/password-session"))
                .header("x-compute-console", "1")
                .header(header::ORIGIN, &base)
                .json(&json!({"username":username,"password":password}))
        };
        let get = |session: &str, path: &str| {
            client
                .get(format!("{base}{path}"))
                .header("x-compute-console", "1")
                .header(header::COOKIE, session)
        };
        let post = |session: &str, path: &str| {
            client
                .post(format!("{base}{path}"))
                .header("x-compute-console", "1")
                .header(header::ORIGIN, &base)
                .header(header::COOKIE, session)
        };
        let overview = get(regular_session, "/console/overview")
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(overview["account"], member.to_string());
        assert_eq!(overview["scope"], "consumer");
        assert_eq!(overview["can_issue_client_token"], true);
        assert_eq!(overview["registration_bonus_status"], "pending");
        assert_eq!(overview["contribution_credits"], true);
        for key in ["has_node", "has_peer", "has_inputs"] {
            assert_eq!(overview[key], false);
        }
        assert!(overview["wallets"].as_array().unwrap().is_empty());
        assert_eq!(
            get(regular_session, "/console/admin?kind=accounts")
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        let token = post(regular_session, "/console/client-token")
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        let token = token["token"].as_str().context("missing client token")?;
        let identity = client
            .get(format!("{base}/v1/me"))
            .bearer_auth(token)
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(identity["tenant"], member.to_string());
        let monitoring = post(regular_session, "/console/client-token?access=read_only")
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(monitoring["scope"], "consumer_read");
        let monitoring = monitoring["token"]
            .as_str()
            .context("missing monitoring token")?;
        let list_jobs = || {
            client
                .get(format!("{base}/v1/jobs"))
                .bearer_auth(monitoring)
        };
        let create_job = |owner| {
            sqlx::query_scalar::<_, Uuid>(
                "WITH occurrence AS (
                INSERT INTO occurrences(id,scheduled_for,revision,status)
                VALUES(gen_random_uuid(),now(),1,'eligible') RETURNING id
             )
             INSERT INTO jobs(id,tenant,occurrence,definition,deadline)
             SELECT gen_random_uuid(),$1,id,'{\"template\":\"line-stats\",\"tasks\":[]}',now()
             FROM occurrence RETURNING id",
            )
            .bind(owner)
            .fetch_one(&app.pg)
        };
        let other_job = create_job(admin).await?;
        let own_job = create_job(member).await?;
        let jobs: Vec<Value> = list_jobs().send().await?.error_for_status()?.json().await?;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0]["job"], own_job.to_string());
        sqlx::query(
            "INSERT INTO artifacts (tenant,sha,bytes,peer,recipient)
             SELECT $1,lpad(to_hex(i),64,'0'),i,'{}'::jsonb,'fixture-recipient'
             FROM generate_series(1,26) AS i
             UNION ALL SELECT $2,repeat('0',64),1,'{}'::jsonb,'other-account'
             UNION ALL SELECT $1,repeat('f',64),1,NULL::jsonb,NULL",
        )
        .bind(member)
        .bind(admin)
        .execute(&app.pg)
        .await?;
        let inputs_url = format!("{base}/v1/inputs");
        assert_eq!(
            client.get(&inputs_url).send().await?.status(),
            StatusCode::UNAUTHORIZED,
        );
        let fetch_inputs = || client.get(&inputs_url).bearer_auth(monitoring);
        let first: Value = fetch_inputs()
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let expected: Vec<Value> = (1..=25)
            .map(|i| json!({"sha256":format!("{i:064x}"),"bytes":i}))
            .collect();
        assert_eq!(first["inputs"], json!(expected));
        assert_eq!(first["next_after"], expected[24]["sha256"]);
        let second: Value = fetch_inputs()
            .query(&[("after", first["next_after"].as_str().unwrap())])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(
            second,
            json!({"inputs":[{"sha256":format!("{:064x}",26),"bytes":26}],"next_after":null})
        );
        assert_eq!(
            fetch_inputs()
                .query(&[("after", "invalid")])
                .send()
                .await?
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY,
        );
        for path in [
            "/v1/catalog",
            "/v1/schedules",
            "/v1/capacity",
            "/v1/balances",
            "/v1/usage",
            "/v1/payments/settings",
        ] {
            assert_eq!(
                client
                    .get(format!("{base}{path}"))
                    .bearer_auth(monitoring)
                    .send()
                    .await?
                    .status(),
                StatusCode::OK,
                "{path}",
            );
        }
        assert_eq!(
            client
                .get(format!("{base}/v1/jobs/{other_job}"))
                .bearer_auth(monitoring)
                .send()
                .await?
                .status(),
            StatusCode::NOT_FOUND,
        );
        let forbidden = [
            (format!("/v1/jobs/{own_job}/cancel"), None),
            (format!("/v1/schedules/{}/pause", Uuid::nil()), None),
            ("/v1/payments/onboard".into(), None),
            (
                "/v1/inputs".into(),
                Some(json!({
                    "sha256":"a".repeat(64), "bytes":1, "peer":{"id":"b".repeat(64),"direct":[]},
                    "recipient":"c".repeat(64)
                })),
            ),
            (
                "/v1/payments/checkout".into(),
                Some(json!({"id":Uuid::new_v4(),"cents":100})),
            ),
            (
                format!("/v1/results/{}/ticket", "a".repeat(64)),
                Some(json!({
                    "attempt": null, "authorization":{"kid":"","purpose":"","payload":"","signature":""}
                })),
            ),
        ];
        for (path, body) in forbidden {
            let mut request = client.post(format!("{base}{path}")).bearer_auth(monitoring);
            if let Some(body) = body {
                request = request.json(&body);
            }
            assert_eq!(
                request.send().await?.status(),
                StatusCode::FORBIDDEN,
                "{path}"
            );
        }
        let independent = "d".repeat(64);
        sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,'consumer',clock_timestamp()+interval '1 hour')")
            .bind(compute_protocol::domain::digest(independent.as_bytes()))
            .bind(member)
            .execute(&app.pg)
            .await?;
        let token_login = |bearer: &str| {
            client
                .post(format!("{base}/console/session"))
                .header("x-compute-console", "1")
                .header(header::ORIGIN, &base)
                .bearer_auth(bearer)
        };
        let desktop_web = token_login(token).send().await?.error_for_status()?;
        assert_eq!(
            token_login(monitoring).send().await?.status(),
            StatusCode::UNAUTHORIZED,
        );
        let desktop_cookie = cookie(desktop_web.headers())?;
        let independent_web = token_login(&independent).send().await?.error_for_status()?;
        let independent_cookie = cookie(independent_web.headers())?;
        assert_eq!(
            get(desktop_cookie, "/console/overview")
                .send()
                .await?
                .status(),
            StatusCode::OK
        );

        assert_eq!(
            auth(name, "invalid but sufficiently long")
                .send()
                .await?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let password_login = auth(name, test_passphrase).send().await?;
        assert_eq!(password_login.status(), StatusCode::NO_CONTENT);
        let logged_in = cookie(password_login.headers())?;
        assert_eq!(
            post(logged_in, "/console/logout").send().await?.status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            get(logged_in, "/console/overview").send().await?.status(),
            StatusCode::UNAUTHORIZED
        );
        let next_password = "different long passphrase";
        // Pause the real reset after it updates the account but before it commits.
        let mut password_lock = app.pg.begin().await?;
        let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *password_lock)
            .await?;
        sqlx::query("SELECT account FROM console_passwords WHERE account=$1 FOR UPDATE")
            .bind(member)
            .fetch_one(&mut *password_lock)
            .await?;
        let reset = tokio::spawn({
            let pg = app.pg.clone();
            async move { configure(&pg, member, next_password.into(), PasswordRole::Customer).await }
        });
        crate::qualification::wait_for_lock(&app, blocker).await?;
        let reset_backend: i32 = sqlx::query_scalar(
            "SELECT pid FROM pg_stat_activity WHERE datname=current_database() AND $1=ANY(pg_blocking_pids(pid))",
        )
        .bind(blocker)
        .fetch_one(&app.pg)
        .await?;
        let concurrent = tokio::spawn(
            client
                .get(format!("{base}/v1/me"))
                .bearer_auth(token)
                .send(),
        );
        crate::qualification::wait_for_lock(&app, reset_backend).await?;
        password_lock.rollback().await?;
        reset.await??;
        assert_eq!(list_jobs().send().await?.status(), StatusCode::FORBIDDEN);
        assert_eq!(concurrent.await??.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            token_login(token).send().await?.status(),
            StatusCode::UNAUTHORIZED
        );
        for expired in [regular_session, desktop_cookie] {
            assert_eq!(
                get(expired, "/console/overview").send().await?.status(),
                StatusCode::UNAUTHORIZED
            );
        }
        for path in [
            "/v1/me".into(),
            format!("/v1/attempts/{}/evidence", Uuid::nil()),
        ] {
            assert_eq!(
                client
                    .get(format!("{base}{path}"))
                    .bearer_auth(token)
                    .send()
                    .await?
                    .status(),
                StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            get(independent_cookie, "/console/overview")
                .send()
                .await?
                .status(),
            StatusCode::OK
        );
        client
            .get(format!("{base}/v1/me"))
            .bearer_auth(&independent)
            .send()
            .await?
            .error_for_status()?;
        assert_eq!(
            auth(name, test_passphrase).send().await?.status(),
            StatusCode::UNAUTHORIZED
        );
        let fresh_login = auth(name, next_password).send().await?.error_for_status()?;
        let fresh: Value = post(cookie(fresh_login.headers())?, "/console/client-token")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        client
            .get(format!("{base}/v1/me"))
            .bearer_auth(
                fresh["token"]
                    .as_str()
                    .context("missing new client token")?,
            )
            .send()
            .await?
            .error_for_status()?;

        let admin_login = auth("pool-admin", test_passphrase).send().await?;
        let admin_session = cookie(admin_login.headers())?;
        let workspace_login = auth(name, next_password).send().await?.error_for_status()?;
        let workspace_session = cookie(workspace_login.headers())?;
        for path in [
            "/console/workspace",
            "/v1/jobs",
            "/v1/balances",
            "/v1/capacity",
            "/v1/payments/settings",
        ] {
            let browser = get(workspace_session, path)
                .header("sec-fetch-site", "same-origin")
                .send()
                .await?;
            assert_eq!(browser.status(), StatusCode::OK, "{path}");
            let foreign = get(workspace_session, path)
                .header("sec-fetch-site", "cross-site")
                .send()
                .await?;
            assert_eq!(foreign.status(), StatusCode::UNAUTHORIZED, "{path}");
            assert_eq!(
                get(admin_session, path)
                    .header("sec-fetch-site", "same-origin")
                    .send()
                    .await?
                    .status(),
                StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            get(
                workspace_session,
                &format!("/console/attempts/{}", Uuid::new_v4())
            )
            .header("sec-fetch-site", "same-origin")
            .send()
            .await?
            .status(),
            StatusCode::NOT_FOUND,
        );
        let preview: Value = post(workspace_session, "/console/schedule-preview")
            .header("sec-fetch-site", "same-origin")
            .json(&json!({"kind":"cron","expression":"0 9 * * 1","timezone":"America/Vancouver"}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(preview.as_array().unwrap().len(), 10);
        assert_eq!(
            get(workspace_session, "/console/admin/invitations")
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        let issued: Value = post(admin_session, "/console/admin/invitations")
            .json(&json!({"username":"invited-sample"}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let invite_rows: Value = get(admin_session, "/console/admin/invitations")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(invite_rows[0]["state"], "pending");
        assert!(invite_rows[0].get("code").is_none());
        let accept = |username: &str| {
            client
            .post(format!("{base}/console/invitation/accept"))
            .header("x-compute-console", "1")
            .header(header::ORIGIN, &base)
            .json(&json!({"username":username,"password":test_passphrase,"invitation":issued["code"]}))
        };
        assert_eq!(
            accept("other-sample").send().await?.status(),
            StatusCode::FORBIDDEN
        );
        let accepted = accept("invited-sample").send().await?;
        assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            accept("invited-sample").send().await?.status(),
            StatusCode::FORBIDDEN
        );
        let invited: Uuid =
            sqlx::query_scalar("SELECT id FROM accounts WHERE name='invited-sample'")
                .fetch_one(&app.pg)
                .await?;
        let grant_path = format!("/console/admin/accounts/{invited}/credit-grants");
        let operation = Uuid::new_v4();
        let grant =
            json!({"operation":operation,"credits":10,"reason":"Synthetic integration test"});
        assert_eq!(
            post(workspace_session, &grant_path)
                .json(&grant)
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN,
        );
        assert_eq!(
            post(admin_session, &grant_path)
                .json(&json!({"operation":operation,"credits":0,"reason":"Testing"}))
                .send()
                .await?
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY,
        );
        for replayed in [false, true] {
            let receipt: Value = post(admin_session, &grant_path)
                .json(&grant)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            assert_eq!(
                receipt,
                json!({"grant":operation,"credits":10,"replayed":replayed})
            );
        }
        assert_eq!(
            post(admin_session, &grant_path).json(&json!({"operation":operation,"credits":11,"reason":"Synthetic integration test"})).send().await?.status(),
            StatusCode::CONFLICT,
        );
        let (balance, events, registrations): (i64, i64, i64) = sqlx::query_as(
            "SELECT balance,
                (SELECT count(*) FROM outbox WHERE entity=$1 AND kind='console.credits_granted'),
                (SELECT count(*) FROM registration_credits WHERE account=$1)
             FROM wallets WHERE account=$1 AND asset='contribution'",
        )
        .bind(invited)
        .fetch_one(&app.pg)
        .await?;
        assert_eq!((balance, events, registrations), (10_000_000, 1, 0));
        assert!(crate::billing::reconcile_credits(&app.pg).await?.is_empty());
        for change in [
            json!({"action":"pool","pool":"example-pool","grant":true}),
            json!({"action":"revoke_sessions"}),
            json!({"action":"admission_limits","outstanding_tasks":200,"schedules":4}),
            json!({"action":"rename","username":"invited-renamed"}),
        ] {
            post(
                admin_session,
                &format!("/console/admin/accounts/{invited}/manage"),
            )
            .json(&change)
            .send()
            .await?
            .error_for_status()?;
        }
        assert_eq!(
            get(cookie(accepted.headers())?, "/console/overview")
                .send()
                .await?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let account_status: Value = get(
            admin_session,
            &format!("/console/admin/accounts/{invited}/activity"),
        )
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
        assert_eq!(account_status["username"], "invited-renamed");
        assert_eq!(
            account_status["access"]["admission_limits"]["outstanding_tasks"],
            200
        );
        assert_eq!(account_status["access"]["pools"], json!(["example-pool"]));
        let enrollment = format!("/console/admin/accounts/{invited}/provider-enrollment");
        assert_eq!(
            post(workspace_session, &enrollment).send().await?.status(),
            StatusCode::FORBIDDEN
        );
        for pending in 1..=5 {
            let issued: Value = post(admin_session, &enrollment)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let secret = issued["token"].as_str().unwrap();
            assert_eq!(issued["pending"], pending);
            assert!(compute_protocol::domain::hash_ok(secret));
            let stored: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM tokens WHERE digest=$1 AND account=$2
                 AND scope='enroll' AND NOT consumed AND expires>clock_timestamp()
                 AND expires<=clock_timestamp()+interval '10 minutes')",
            )
            .bind(compute_protocol::domain::digest(secret.as_bytes()))
            .bind(invited)
            .fetch_one(&app.pg)
            .await?;
            assert!(stored);
        }
        assert_eq!(
            post(admin_session, &enrollment).send().await?.status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        let manage = format!("/console/admin/accounts/{invited}/manage");
        post(admin_session, &manage)
            .json(&json!({"action":"revoke_enroll_tokens"}))
            .send()
            .await?
            .error_for_status()?;
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tokens WHERE account=$1 AND scope='enroll' AND NOT consumed",
        )
        .bind(invited)
        .fetch_one(&app.pg)
        .await?;
        assert_eq!(pending, 0);
        let admin_overview: Value = get(admin_session, "/console/overview")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(admin_overview["scope"], "admin");
        assert_eq!(
            admin_overview["customers"],
            json!({"total":57,"active":57,"suspended":0}),
        );
        assert!(admin_overview.get("wallets").is_none());
        assert!(admin_overview.get("registration_bonus_status").is_none());
        assert_eq!(
            get(regular_session, "/console/capacity")
                .send()
                .await?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            get(cookie(fresh_login.headers())?, "/console/capacity")
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        let online_node = Uuid::new_v4();
        for (node, cpu, age, revoked) in [
            (online_node, 1500, 0, false),
            (Uuid::new_v4(), 2000, 120, false),
            (Uuid::new_v4(), 8000, 0, true),
        ] {
            sqlx::query(
                "INSERT INTO nodes(id,owner_id,fingerprint,last_seen,revoked,inventory,capacity_reported_at)
                 VALUES($1,$2,$3,clock_timestamp()-make_interval(secs=>$4),$5,$6,clock_timestamp()-make_interval(secs=>$4))",
            )
            .bind(node).bind(member).bind(node.to_string()).bind(f64::from(age)).bind(revoked)
            .bind(json!({"arch":"x86_64","limits":{"cpu_millis":cpu,"ram_mib":256,"scratch_mib":8,"gpus":0},"gpu_uuids":[],"profiles":["runsc-cpu-v1"]}))
            .execute(&app.pg).await?;
        }
        let capacity: Value = get(admin_session, "/console/capacity")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(capacity["summary"]["registered"]["cpu_millis"], 3500);
        assert_eq!(capacity["summary"]["registered"]["providers"], 2);
        assert_eq!(capacity["summary"]["online"]["cpu_millis"], 1500);
        assert_eq!(capacity["summary"]["online"]["gpus"], 0);
        assert_eq!(capacity["records"].as_array().unwrap().len(), 3);
        let activity_path = format!("/console/admin/accounts/{member}/activity");
        assert_eq!(
            get(cookie(fresh_login.headers())?, &activity_path)
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        let activity: Value = get(admin_session, &activity_path)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(activity["account"], json!(member));
        assert_eq!(activity["capacity"]["providers"][0]["cpu_millis"], 3500);
        assert_eq!(
            activity["capacity"]["providers"][0]["online_cpu_millis"],
            1500
        );
        assert_eq!(activity["fleet"]["summary"], capacity["summary"]);
        assert_eq!(activity["fleet"]["records"], json!([]));
        let other_node = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO nodes(id,owner_id,fingerprint,last_seen,inventory)
             VALUES($1,$2,$3,clock_timestamp(),$4)",
        )
        .bind(other_node)
        .bind(admin)
        .bind(other_node.to_string())
        .bind(json!({"limits":{"cpu_millis":4000,"ram_mib":512,"scratch_mib":8},"gpu_uuids":[]}))
        .execute(&app.pg)
        .await?;
        let read_capacity = async |query: String| {
            get(admin_session, &query)
                .send()
                .await?
                .error_for_status()?
                .json::<Value>()
                .await
        };
        let expanded = read_capacity("/console/capacity".to_owned()).await?;
        assert_eq!(expanded["summary"]["registered"]["cpu_millis"], 7500);
        assert_eq!(expanded["summary"]["online"]["cpu_millis"], 5500);
        let narrowed = read_capacity(format!("/console/capacity?account={member}")).await?;
        assert_eq!(narrowed["summary"], activity["fleet"]["summary"]);
        let machine_records = narrowed["records"].as_array().expect("machine records");
        assert_eq!(machine_records.len(), 3);
        assert!(
            machine_records
                .iter()
                .all(|row| row["owner_account"] == json!(member))
        );
        assert!(machine_records.iter().any(|row| row["revoked"] == true));
        let single = read_capacity(format!(
            "/console/capacity?account={member}&id={online_node}"
        ))
        .await?;
        assert_eq!(single["summary"]["registered"]["cpu_millis"], 1500);
        assert_eq!(single["records"].as_array().unwrap().len(), 1);
        let unrelated = read_capacity(format!(
            "/console/capacity?account={member}&id={other_node}"
        ))
        .await?;
        assert_eq!(unrelated["summary"]["registered"]["providers"], 0);
        assert_eq!(unrelated["records"], json!([]));
        assert_eq!(single["records"][0]["fleet_state"], "capacity_review");
        assert_eq!(
            single["records"][0]["capacity_review"]["review_state"],
            "pending_report"
        );
        assert_eq!(single["records"][0]["reserved_attempts"], 0);
        let foreign_session = cookie(fresh_login.headers())?;
        assert_eq!(
            get(foreign_session, "/console/capacity?state=offline")
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            get(admin_session, "/console/capacity?state=bogus")
                .send()
                .await?
                .status(),
            StatusCode::BAD_REQUEST
        );

        // Populate more than one list page within the owner scope, plus a paused,
        // connected machine outside it. The filter must run before the cursor.
        sqlx::query(
            "INSERT INTO nodes(id,owner_id,fingerprint,last_seen)
             SELECT id,$1,id::text,now()-interval '2 minutes'
             FROM (SELECT gen_random_uuid() AS id FROM generate_series(1,52)) missing",
        )
        .bind(member)
        .execute(&app.pg)
        .await?;
        sqlx::query(
            "UPDATE nodes SET reported_policy='{\"paused\":true}',capacity_reported_at=now(),
                 admission_block='local_pause',admission_block_at=now()
             WHERE id=$1",
        )
        .bind(other_node)
        .execute(&app.pg)
        .await?;
        let paused = read_capacity(format!(
            "/console/capacity?state=restricted&id={other_node}"
        ))
        .await?;
        assert_eq!(paused["records"][0]["fleet_state"], "paused");
        assert!(paused["records"][0].get("reported_policy").is_none());
        let offline_path = format!("/console/capacity?account={member}&state=offline");
        let offline_first = read_capacity(offline_path.clone()).await?;
        let first_rows = offline_first["records"].as_array().unwrap();
        assert_eq!(first_rows.len(), 50);
        let after = offline_first["next"].as_str().unwrap();
        let offline_last = read_capacity(format!("{offline_path}&after={after}")).await?;
        assert_eq!(offline_last["records"].as_array().unwrap().len(), 3);
        assert!(offline_last["next"].is_null());
        for row in first_rows
            .iter()
            .chain(offline_last["records"].as_array().unwrap())
        {
            assert_eq!(row["fleet_state"], "offline");
            assert_eq!(row["owner_account"], json!(member));
        }
        assert_eq!(offline_first["summary"]["registered"]["providers"], 54);

        let owner_token = fresh["token"].as_str().context("missing consumer token")?;
        let candidate: Uuid = sqlx::query_scalar(
            "SELECT id FROM nodes WHERE owner_id=$1 AND NOT revoked AND inventory IS NULL
             ORDER BY id DESC LIMIT 1",
        )
        .bind(member)
        .fetch_one(&app.pg)
        .await?;
        let owner_list = |query: &[(&str, String)]| {
            client
                .get(format!("{base}/v1/machines"))
                .bearer_auth(owner_token)
                .query(query)
        };
        let rename_path = format!("/v1/machines/{candidate}/label");
        let rename = |id, token: &str, label: &str| {
            client
                .put(format!("{base}/v1/machines/{id}/label"))
                .bearer_auth(token)
                .json(&json!({"label":label}))
        };
        let listed: Value = owner_list(&[])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(listed["can_rename"], true);
        assert_eq!(listed["machines"].as_array().unwrap().len(), 50);
        assert!(
            !listed["machines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == json!(candidate))
        );
        let tail: Value =
            owner_list(&[("after", listed["next_after"].as_str().unwrap().to_owned())])
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
        assert_eq!(tail["machines"].as_array().unwrap().len(), 5);
        assert!(tail["next_after"].is_null());
        assert_eq!(
            owner_list(&[("after", other_node.to_string())])
                .send()
                .await?
                .status(),
            StatusCode::NOT_FOUND
        );

        let view: Value = get(foreign_session, "/console/overview")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let browser_rename = || {
            client
                .put(format!("{base}{rename_path}"))
                .header(header::COOKIE, foreign_session)
                .header("x-compute-console", "1")
                .header(
                    "x-compute-session-view",
                    view["session_view"].as_str().unwrap(),
                )
                .header("sec-fetch-site", "same-origin")
                .json(&json!({"label":" Render %_ Desk  "}))
        };
        assert_eq!(
            browser_rename()
                .header(header::ORIGIN, "https://example.invalid")
                .send()
                .await?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let renamed: Value = browser_rename()
            .header(header::ORIGIN, &base)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(renamed["label"], "Render %_ Desk");
        rename(candidate, owner_token, "Render %_ Desk")
            .send()
            .await?
            .error_for_status()?;
        assert_eq!(
            rename(other_node, owner_token, "Other machine")
                .send()
                .await?
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            rename(candidate, owner_token, "unsafe\u{202e}label")
                .send()
                .await?
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        let found: Value = owner_list(&[("q", "%_ dEsK".into())])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(found["machines"].as_array().unwrap().len(), 1);
        assert_eq!(found["machines"][0]["id"], json!(candidate));
        let fleet_match = read_capacity(format!(
            "/console/capacity?account={member}&state=offline&q=%25_+Desk"
        ))
        .await?;
        assert_eq!(fleet_match["records"].as_array().unwrap().len(), 1);
        assert_eq!(fleet_match["records"][0]["label"], "Render %_ Desk");
        assert_eq!(
            read_capacity(format!("/console/capacity?account={admin}&q=%25_+Desk")).await?["records"],
            json!([])
        );
        let read_only: Value = post(foreign_session, "/console/client-token?access=read_only")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let read_only = read_only["token"].as_str().unwrap();
        let readonly_list: Value = client
            .get(format!("{base}/v1/machines"))
            .bearer_auth(read_only)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(readonly_list["can_rename"], false);
        assert_eq!(
            rename(candidate, read_only, "Read-only change")
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        let cleared: Value = rename(candidate, owner_token, "")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert!(cleared["label"].is_null());
        let edits: Vec<Value> = sqlx::query_scalar(
            "SELECT data FROM outbox WHERE kind='node.name_updated' AND entity=$1 ORDER BY id",
        )
        .bind(candidate)
        .fetch_all(&app.pg)
        .await?;
        assert_eq!(
            edits,
            vec![
                json!({"actor":member,"previous_custom_name":false,"custom_name":true}),
                json!({"actor":member,"previous_custom_name":true,"custom_name":false})
            ]
        );

        let offered_limits = json!({"cpu_millis":1500,"ram_mib":256,"scratch_mib":8,"gpus":0});
        let host_fingerprint = online_node.to_string();
        sqlx::query(
            "INSERT INTO node_capacity_reports(node,report_id,evidence,signed_envelope,cpu_matches)
             VALUES($1,gen_random_uuid(),$2,'{}',true)",
        )
        .bind(online_node)
        .bind(json!({
            "host_fingerprint": host_fingerprint,
            "arch": "x86_64",
            "offered": offered_limits
        }))
        .execute(&app.pg)
        .await?;
        sqlx::query(
            "INSERT INTO node_capacity_approvals(node,host_fingerprint,arch,limits,approved_by)
             VALUES($1,$2,'x86_64',$3,$4)",
        )
        .bind(online_node)
        .bind(host_fingerprint)
        .bind(offered_limits)
        .bind(admin)
        .execute(&app.pg)
        .await?;
        sqlx::query(
            "UPDATE nodes SET offer_pools=ARRAY['fleet-audit-only'],capacity_reported_at=now()
             WHERE id=$1",
        )
        .bind(online_node)
        .execute(&app.pg)
        .await?;
        let offered =
            read_capacity(format!("/console/capacity?state=offering&id={online_node}")).await?;
        assert_eq!(offered["records"][0]["fleet_state"], "offering");
        assert_eq!(offered["summary"]["unreserved"]["cpu_millis"], 1500);

        sqlx::query(
            "WITH occurrence AS (
                INSERT INTO occurrences(id,scheduled_for,revision,status)
                VALUES(gen_random_uuid(),now(),1,'materialized') RETURNING id
             ), job AS (
                INSERT INTO jobs(id,tenant,occurrence,definition,deadline)
                SELECT gen_random_uuid(),$1,id,'{}',now() FROM occurrence RETURNING id
             ), task AS (
                INSERT INTO tasks(id,job,shard)
                SELECT gen_random_uuid(),id,0 FROM job RETURNING id
             )
             INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until)
             SELECT gen_random_uuid(),sample.node,task.id,sample.fence,
                    '{\"resources\":{\"cpu_millis\":250,\"ram_mib\":64,\"scratch_mib\":1,\"gpus\":0}}',
                    sample.state,now(),now()
             FROM task CROSS JOIN (VALUES ($2::uuid,1,'termination_unconfirmed'),
                 ($2::uuid,2,'terminated'),($3::uuid,3,'started')) AS sample(node,fence,state)",
        )
        .bind(member)
        .bind(online_node)
        .bind(other_node)
        .execute(&app.pg)
        .await?;
        let reserved =
            read_capacity(format!("/console/capacity?state=reserved&id={online_node}")).await?;
        assert_eq!(reserved["records"][0]["reserved_attempts"], 1);
        assert_eq!(reserved["records"][0]["allocated_cpu_millis"], 250);
        assert_eq!(reserved["summary"]["unreserved"]["cpu_millis"], 0);
        let attempts_path =
            format!("/console/admin?kind=attempts&reservation_provider={online_node}");
        let attempts = read_capacity(attempts_path.clone()).await?;
        assert_eq!(attempts["records"].as_array().unwrap().len(), 1);
        assert_eq!(attempts["records"][0]["state"], "termination_unconfirmed");
        assert_eq!(attempts["records"][0]["provider"], json!(online_node));
        assert_eq!(
            get(foreign_session, &attempts_path).send().await?.status(),
            StatusCode::FORBIDDEN
        );
        assert!(activity.get("wallets").is_none());
        assert!(activity.get("balances").is_none());
        let audit_actor: String = sqlx::query_scalar(
            "SELECT data->>'operator' FROM outbox WHERE kind='console.account_activity_viewed' AND entity=$1",
        )
        .bind(member)
        .fetch_one(&app.pg)
        .await?;
        assert_eq!(audit_actor, admin.to_string());

        // One shared owner has visible, private and stale nodes. A shared pool
        // alone is insufficient, and a peer heartbeat cannot refresh an offer.
        sqlx::query("INSERT INTO pool_members VALUES($1,'test-pool'),($2,'test-pool')")
            .bind(member)
            .bind(admin)
            .execute(&app.pg)
            .await?;
        for (audience, pool, age, asset, draining) in [
            (member, "test-pool", 0, "contribution", false),
            (admin, "test-pool", 0, "contribution", false),
            (member, "another-pool", 0, "contribution", false),
            (member, "test-pool", 120, "contribution", false),
            (member, "test-pool", 0, "purchased-usd", false),
            (member, "test-pool", 0, "contribution", true),
        ] {
            let node = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO nodes(id,owner_id,fingerprint,last_seen,inventory,capacity_reported_at,offer_accounts,offer_pools,offer_assets,draining)
                 VALUES($1,$2,$3,clock_timestamp(),$4,clock_timestamp()-make_interval(secs=>$5),ARRAY[$6],ARRAY[$7],ARRAY[$8],$9)",
            )
            .bind(node)
            .bind(admin)
            .bind(node.to_string())
            .bind(json!({"limits":{"cpu_millis":1200,"ram_mib":256,"scratch_mib":8},"gpu_uuids":[]}))
            .bind(f64::from(age))
            .bind(audience)
            .bind(pool)
            .bind(asset)
            .bind(draining)
            .execute(&app.pg)
            .await?;
        }
        let member_token = fresh["token"].as_str().context("missing consumer token")?;
        let member_session = cookie(fresh_login.headers())?;
        let stale_view = admin_overview["session_view"]
            .as_str()
            .context("missing admin session view")?;
        let stale_action = post(member_session, "/v1/schedules/resolve-time")
            .header("sec-fetch-site", "same-origin")
            .header("x-compute-session-view", stale_view)
            .json(&json!({"date":"2030-04-02","time":"09:00","timezone":"America/Vancouver"}))
            .send()
            .await?;
        assert_eq!(stale_action.status(), StatusCode::CONFLICT);
        assert_eq!(
            stale_action.json::<Value>().await?["code"],
            "console_session_changed"
        );
        let stale_logout = post(member_session, "/console/logout")
            .header("x-compute-session-view", stale_view)
            .send()
            .await?;
        assert_eq!(stale_logout.status(), StatusCode::CONFLICT);
        assert!(!stale_logout.headers().contains_key(header::SET_COOKIE));
        let member_overview = get(member_session, "/console/overview")
            .send()
            .await?
            .error_for_status()?
            .json::<Value>()
            .await?;
        assert_eq!(member_overview["account"], member.to_string());
        check_catalog_workflow(
            &app,
            &publisher,
            &get,
            &post,
            (admin_session, member_session),
            &client,
            || {
                client
                    .get(format!("{base}/v1/catalog"))
                    .bearer_auth(member_token)
            },
        )
        .await?;
        let discovery = || {
            client
                .get(format!("{base}/v1/capacity"))
                .bearer_auth(member_token)
        };
        let visible: Value = discovery().send().await?.error_for_status()?.json().await?;
        let providers = visible["providers"]
            .as_array()
            .context("missing capacity page")?;
        assert_eq!(providers.len(), 2);
        let shared = providers
            .iter()
            .find(|row| row["account"] == json!(admin))
            .context("shared capacity missing")?;
        assert_eq!(shared["providers"], 1);
        assert_eq!(shared["online_cpu_millis"], 1200);
        assert!(shared.get("offer_accounts").is_none());
        assert!(shared.get("balance").is_none());
        sqlx::query("DELETE FROM pool_members WHERE account=$1 AND pool='test-pool'")
            .bind(member)
            .execute(&app.pg)
            .await?;
        let visible: Value = discovery().send().await?.error_for_status()?.json().await?;
        assert_eq!(visible["providers"].as_array().unwrap().len(), 1);
        assert_eq!(visible["providers"][0]["account"], json!(member));
        let first: Value = get(admin_session, "/console/admin?kind=accounts")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let cursor = first["next"].as_str().context("missing account cursor")?;
        assert_eq!(
            first["records"]
                .as_array()
                .context("missing records")?
                .len(),
            50
        );
        let second: Value = get(
            admin_session,
            &format!("/console/admin?kind=accounts&after={cursor}"),
        )
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
        assert!(second["next"].is_null());
        let rows = first["records"]
            .as_array()
            .unwrap()
            .iter()
            .chain(second["records"].as_array().unwrap());
        assert!(rows.clone().any(|row| row["account"] == member.to_string()));
        assert!(rows.clone().all(|row| row.get("verifier").is_none()));
        assert!(rows.clone().all(|row| row.get("balances").is_none()));
        assert!(
            rows.clone()
                .all(|row| row["account"] != json!(crate::billing::ISSUER))
        );
        let filtered: Value = get(
            admin_session,
            &format!("/console/admin?kind=accounts&id={member}&role=consumer&disabled=false"),
        )
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
        assert_eq!(filtered["records"].as_array().unwrap().len(), 1);
        assert_eq!(filtered["records"][0]["account"], json!(member));
        for path in [
            format!("/console/admin?kind=accounts&id={member}&disabled=true"),
            format!("/console/admin?kind=accounts&id={member}&name=unknown-filter"),
            format!(
                "/console/admin?kind=jobs&related={member}&id={}",
                Uuid::new_v4()
            ),
        ] {
            let result: Value = get(admin_session, &path)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            assert_eq!(result["records"], json!([]));
        }
        let capacity: Value = get(admin_session, "/console/capacity")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert!(capacity["summary"]["allocated"]["cpu_millis"].is_number());
        assert!(capacity["summary"]["unreserved"]["cpu_millis"].is_number());
        let settings: Value = client
            .get(format!("{base}/v1/payments/settings"))
            .bearer_auth(&independent)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(
            settings,
            json!({"account":member,"can_purchase":false,"enabled":false,"mode":"test"})
        );
        assert_eq!(
            client
                .get(format!("{base}/v1/payments/settings"))
                .send()
                .await?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let system_account = format!("/console/admin/accounts/{}", crate::billing::ISSUER);
        assert_eq!(
            get(admin_session, &format!("{system_account}/activity"))
                .send()
                .await?
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            post(admin_session, &format!("{system_account}/access"))
                .json(&json!({"disabled":false}))
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        let access = format!("/console/admin/accounts/{member}/access");
        let fresh_cookie = cookie(fresh_login.headers())?;
        assert_eq!(
            post(fresh_cookie, &access)
                .json(&json!({"disabled":true}))
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        let mut cross_origin = post(admin_session, &access)
            .json(&json!({"disabled":true}))
            .build()?;
        cross_origin
            .headers_mut()
            .insert(header::ORIGIN, "https://example.invalid".parse()?);
        let mut missing_origin = cross_origin.try_clone().context("clone access request")?;
        missing_origin.headers_mut().remove(header::ORIGIN);
        for denied in [cross_origin, missing_origin] {
            assert_eq!(
                client.execute(denied).await?.status(),
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(
            post(
                admin_session,
                &format!("/console/admin/accounts/{admin}/access")
            )
            .json(&json!({"disabled":true}))
            .send()
            .await?
            .status(),
            StatusCode::FORBIDDEN
        );
        for disabled in [true, true, false] {
            let changed: Value = post(admin_session, &access)
                .json(&json!({"disabled":disabled}))
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            assert_eq!(changed["disabled"], disabled);
            assert_eq!(
                get(fresh_cookie, "/console/overview")
                    .send()
                    .await?
                    .status(),
                StatusCode::UNAUTHORIZED
            );
        }
        let access_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM outbox WHERE kind='console.account_access_changed'
             AND entity=$1 AND data->>'operator'=$2",
        )
        .bind(member)
        .bind(admin.to_string())
        .fetch_one(&app.pg)
        .await?;
        assert_eq!(access_events, 2);
        assert_eq!(
            auth(name, next_password).send().await?.status(),
            StatusCode::NO_CONTENT
        );
        for kind in [
            "jobs",
            "providers",
            "schedules",
            "occurrences",
            "tasks",
            "attempts",
            "transfers",
            "holds",
            "ledger",
            "audit",
            "purchases",
            "payment_operations",
        ] {
            get(admin_session, &format!("/console/admin?kind={kind}"))
                .send()
                .await?
                .error_for_status()?;
        }
        assert_eq!(
            post(admin_session, "/console/client-token")
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        // A table filter includes CLI activity, with only reviewed fields projected.
        let cli = crate::operator_access::create_account(&app.pg, "audit-cli").await?;
        let private = "sensitive-test-material";
        crate::operator_access::set_password(
            &app.pg,
            cli,
            private.into(),
            crate::operator_access::PasswordRole::Customer,
        )
        .await?;
        for table in ["accounts", "console_passwords"] {
            let history = format!("/console/admin?kind=audit&related={cli}&database_table={table}");
            let body: Value = get(admin_session, &history)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let records = body["records"].as_array().unwrap();
            assert_eq!(records.len(), 1);
            let details = &records[0]["details"];
            assert_eq!(details["source"], "operator_cli");
            assert_eq!(details["table"], table);
            assert!(details["database_login"].is_string());
            assert!(!body.to_string().contains(private));
        }
        // The response encodes IDs as text for JavaScript. Pagination must
        // still use the numeric primary key across changes in digit count.
        let affected = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO outbox(id,kind,entity,data)
             SELECT n,'console.database_table_viewed',$1,jsonb_build_object('table','pool_members')
             FROM generate_series(9975,10025) n",
        )
        .bind(affected)
        .execute(&app.pg)
        .await?;
        let history =
            format!("/console/admin?kind=audit&related={affected}&database_table=pool_members");
        let first: Value = get(admin_session, &history)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(first["records"][0]["sequence"], "10025");
        assert_eq!(first["next"], "9976");
        let last: Value = get(admin_session, &format!("{history}&after=9976"))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(last["records"].as_array().unwrap().len(), 1);
        assert_eq!(last["records"][0]["sequence"], "9975");
        assert!(last["next"].is_null());

        let backup = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'backup-admin')")
            .bind(backup)
            .execute(&app.pg)
            .await?;
        configure(&app.pg, backup, test_passphrase.into(), PasswordRole::Admin).await?;
        configure(
            &app.pg,
            admin,
            "new password after removal".into(),
            PasswordRole::Demote,
        )
        .await?;
        assert_eq!(
            get(admin_session, "/console/admin?kind=accounts")
                .send()
                .await?
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            auth("pool-admin", test_passphrase).send().await?.status(),
            StatusCode::UNAUTHORIZED
        );
        let after = auth("pool-admin", "new password after removal")
            .send()
            .await?;
        assert_eq!(
            get(cookie(after.headers())?, "/console/admin?kind=accounts")
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        serving.abort();
        assert!(serving.await.unwrap_err().is_cancelled());
        app.pg.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&primary)
            .await?;
        Ok(())
    }

    async fn check_catalog_workflow(
        app: &App,
        publisher: &ed25519_dalek::SigningKey,
        get: &impl Fn(&str, &str) -> reqwest::RequestBuilder,
        post: &impl Fn(&str, &str) -> reqwest::RequestBuilder,
        sessions: (&str, &str),
        client: &reqwest::Client,
        discover: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<()> {
        use compute_protocol::{
            crypto::sign,
            domain::{Kind, Resources, Template},
        };
        let (admin, consumer) = sessions;
        let list = "/console/admin/catalog";
        let preview = "/console/admin/catalog/preview";
        let revoke = "/console/admin/catalog/line-stats/9/revoke";
        let hash = "a".repeat(64);
        let envelope = sign(
            publisher,
            "catalog",
            &Template {
                kind: Kind::LineStats,
                version: 9,
                publisher: "fixture".into(),
                image: format!("pool/stats@sha256:{hash}"),
                sbom_sha256: hash.clone(),
                provenance_sha256: hash,
                license: "Apache-2.0".into(),
                max: Resources {
                    cpu_millis: 1000,
                    ram_mib: 256,
                    scratch_mib: 8,
                    gpus: 0,
                },
                timeout_s: 30,
                output_bytes: 1024,
            },
        )?;
        assert_eq!(
            get(consumer, list).send().await?.status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post(consumer, list).json(&envelope).send().await?.status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post(consumer, revoke).send().await?.status(),
            StatusCode::FORBIDDEN
        );
        let mut altered = envelope.clone();
        altered.payload = altered.payload.replace("Apache-2.0", "MIT");
        for path in [preview, list] {
            assert_eq!(
                post(admin, path).json(&altered).send().await?.status(),
                StatusCode::UNPROCESSABLE_ENTITY
            );
        }
        let mut other_origin = post(admin, list).json(&envelope).build()?;
        other_origin
            .headers_mut()
            .insert(header::ORIGIN, "https://example.invalid".parse()?);
        assert_eq!(
            client.execute(other_origin).await?.status(),
            StatusCode::BAD_REQUEST
        );
        let review: Value = post(admin, preview)
            .json(&envelope)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(review["exists"], false);
        assert_eq!(review["review"]["version"], 9);
        assert!(
            discover()
                .send()
                .await?
                .error_for_status()?
                .json::<Vec<Value>>()
                .await?
                .is_empty()
        );
        post(admin, list)
            .json(&envelope)
            .send()
            .await?
            .error_for_status()?;
        assert_eq!(
            post(admin, list).json(&envelope).send().await?.status(),
            StatusCode::CONFLICT
        );
        let visible: Vec<Value> = discover().send().await?.error_for_status()?.json().await?;
        assert_eq!(visible, [serde_json::to_value(&envelope)?]);
        let account: Uuid = sqlx::query_scalar("SELECT id FROM accounts WHERE name='new-member'")
            .fetch_one(&app.pg)
            .await?;
        let job = serde_json::from_value(json!({
            "version":1,"confidentiality":"recipient-encrypted",
            "template":"line-stats","template_version":9,
            "tasks":[{"input_sha256":"b".repeat(64),"parameters":{"kind":"line-stats"}}],
            "concurrency":1,"retries":0,"timeout_s":30,"max_start_delay_s":120,
            "resources":{"cpu_millis":1000,"ram_mib":256,"scratch_mib":8,"gpus":0},
            "pool":"demo","isolation":"runsc-cpu-v1","max_output_bytes":1024,
            "quote":{"asset":"owner","meter":"cpu-v1","cpu_rate":0,"gpu_rate":0,"budget":0}
        }))?;
        let mut admission = app.pg.begin().await?;
        crate::db::approved(&mut admission, app, account, &job).await?;
        admission.rollback().await?;
        for sha in ["b".repeat(64), "c".repeat(64)] {
            sqlx::query(
                "INSERT INTO artifacts(tenant,sha,bytes,peer,recipient) VALUES($1,$2,1,$3,$4)",
            )
            .bind(account)
            .bind(sha)
            .bind(json!({"id":hex::encode(publisher.verifying_key().to_bytes()),"direct":[]}))
            .bind("age137accmw8f6r4u2zll68n83g94gvs9zq577dpfd4shh976n0r43usyufz29")
            .execute(&app.pg)
            .await?;
        }
        let key = Uuid::new_v4();
        let mut parallel = job.clone();
        parallel.concurrency = 2;
        parallel.quote.budget = 9_007_199_254_740_993;
        parallel.tasks.push(parallel.tasks[0].clone());
        parallel.tasks[1].input_sha256 = "c".repeat(64);
        let submit = || {
            post(consumer, "/v1/jobs")
                .header("sec-fetch-site", "same-origin")
                .header("idempotency-key", key.to_string())
                .json(&parallel)
        };
        let mut cross_origin = submit().build()?;
        cross_origin
            .headers_mut()
            .insert(header::ORIGIN, "https://example.invalid".parse()?);
        assert_eq!(
            client.execute(cross_origin).await?.status(),
            StatusCode::UNAUTHORIZED
        );
        let submitted: Value = submit().send().await?.error_for_status()?.json().await?;
        let replayed: Value = submit().send().await?.error_for_status()?.json().await?;
        assert_eq!(submitted, replayed);
        let detail: Value = get(
            consumer,
            &format!("/v1/jobs/{}", submitted["job"].as_str().unwrap()),
        )
        .header("sec-fetch-site", "same-origin")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
        assert_eq!(detail["tasks"].as_array().unwrap().len(), 2);
        let source = submitted["job"].as_str().unwrap();
        let quote_path = format!("/v1/jobs/{source}/copy-quote");
        let quote: Value = post(consumer, &quote_path)
            .header("sec-fetch-site", "same-origin")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(quote["tasks"], 2);
        assert_eq!(quote["budget"], "9007199254740993");
        assert_eq!(
            post(admin, &quote_path)
                .header("sec-fetch-site", "same-origin")
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN,
        );
        let other_token = "f".repeat(64);
        let foreign_token = sqlx::query(
            "INSERT INTO tokens(digest,account,scope,expires)
         SELECT $1,id,'consumer',clock_timestamp()+interval '5 minutes'
         FROM accounts WHERE name='invited-renamed'",
        )
        .bind(compute_protocol::domain::digest(other_token.as_bytes()))
        .execute(&app.pg)
        .await?;
        assert_eq!(foreign_token.rows_affected(), 1);
        let copy_path = format!("/v1/jobs/{source}/copy");
        for path in [&quote_path, &copy_path] {
            assert_eq!(
                post("", path)
                    .bearer_auth(&other_token)
                    .send()
                    .await?
                    .status(),
                StatusCode::NOT_FOUND,
            );
        }
        let copy_key = Uuid::new_v4().to_string();
        let submit_copy = || {
            post(consumer, &copy_path)
                .header("sec-fetch-site", "same-origin")
                .header("idempotency-key", &copy_key)
        };
        let copy: Value = submit_copy()
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_ne!(copy["job"], submitted["job"]);
        let saved: Value =
            sqlx::query_scalar("SELECT definition FROM jobs WHERE id=$1 AND tenant=$2")
                .bind(serde_json::from_value::<Uuid>(copy["job"].clone())?)
                .bind(account)
                .fetch_one(&app.pg)
                .await?;
        assert_eq!(saved, serde_json::to_value(&parallel)?);
        assert_eq!(
            submit_copy()
                .send()
                .await?
                .error_for_status()?
                .json::<Value>()
                .await?,
            copy,
        );
        let scheduled: Value = post(consumer, "/v1/schedules")
            .header("sec-fetch-site", "same-origin")
            .header("idempotency-key", Uuid::new_v4().to_string())
            .json(&json!({"job":parallel,"timing":{"kind":"cron","expression":"0 9 * * 1","timezone":"America/Vancouver"}}))
            .send().await?.error_for_status()?.json().await?;
        let schedule = scheduled["schedule"].as_str().unwrap();
        post(consumer, &format!("/v1/schedules/{schedule}/pause"))
            .header("sec-fetch-site", "same-origin")
            .send()
            .await?
            .error_for_status()?;
        let entry: Value = get(consumer, &format!("/v1/schedules/{schedule}/definition"))
            .header("sec-fetch-site", "same-origin")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        assert_eq!(entry["timing"]["timezone"], "America/Vancouver");
        assert_eq!(entry["paused"], true);
        let mut accepted = std::collections::HashSet::new();
        for _ in 0..200 {
            let result: Value = post(consumer, "/v1/jobs")
                .header("sec-fetch-site", "same-origin")
                .header("idempotency-key", Uuid::new_v4().to_string())
                .json(&job)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            assert!(accepted.insert(result["job"].as_str().unwrap().to_owned()));
        }
        assert_eq!(accepted.len(), 200);
        for count in [1, 0] {
            let result: Value = post(admin, revoke)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            assert_eq!(result["count"], count);
        }
        let mut admission = app.pg.begin().await?;
        assert!(
            crate::db::approved(&mut admission, app, account, &job)
                .await
                .is_err()
        );
        admission.rollback().await?;
        assert!(
            discover()
                .send()
                .await?
                .error_for_status()?
                .json::<Vec<Value>>()
                .await?
                .is_empty()
        );
        let page: Value = get(admin, list)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let row = &page["records"][0];
        assert_eq!(row["review"]["license"], "Apache-2.0");
        assert_eq!(row["trusted"], true);
        assert_eq!(row["revoked"], true);
        assert_eq!(
            get(admin, &format!("{list}?after=line-stats"))
                .send()
                .await?
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            post(admin, list).json(&envelope).send().await?.status(),
            StatusCode::CONFLICT
        );
        let events: Vec<String> = sqlx::query_scalar(
            "SELECT o.kind FROM outbox o JOIN accounts a ON a.id=o.entity
             WHERE a.name='pool-admin' AND o.kind LIKE 'catalog.%' ORDER BY o.id",
        )
        .fetch_all(&app.pg)
        .await?;
        assert_eq!(
            events,
            [
                "catalog.review_verified",
                "catalog.published",
                "catalog.revoked"
            ]
        );
        let operator: Uuid = sqlx::query_scalar("SELECT id FROM accounts WHERE name='pool-admin'")
            .fetch_one(&app.pg)
            .await?;
        let audit: Value = get(
            admin,
            &format!("/console/admin?kind=audit&related={operator}"),
        )
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
        let rows = audit["records"]
            .as_array()
            .context("missing audit records")?;
        let event = rows
            .iter()
            .find(|row| row["event"] == "catalog.revoked")
            .context("missing revocation audit")?;
        assert_eq!(
            event["details"],
            json!({"workload":"line-stats","version":9})
        );
        Ok(())
    }
}
