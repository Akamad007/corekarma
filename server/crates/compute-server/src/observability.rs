use crate::{
    App,
    api::{R, user_tx},
};
use axum::{
    extract::{MatchedPath, Request, State},
    http::{HeaderMap, Method},
    middleware::Next,
    response::{IntoResponse, Response},
};
use compute_protocol::domain::Manifest;
use sqlx::Row;
use std::time::{Duration, Instant};
use tracing::Instrument;
use uuid::Uuid;

const REQUEST_ID_HEADER: &str = "x-request-id";
const SLOW_REQUEST: Duration = Duration::from_secs(1);

tokio::task_local!(static REQUEST_ID: Uuid);

pub(crate) fn request_id() -> Uuid {
    REQUEST_ID
        .try_with(|id| *id)
        .unwrap_or_else(|_| Uuid::new_v4())
}

// Neither raw paths (including unknown routes) nor custom HTTP verbs are safe
// log fields. MatchedPath comes from Axum's registered route templates.
pub(crate) async fn trace_http(request: Request, next: Next) -> Response {
    let method = match *request.method() {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::POST => "POST",
        Method::DELETE => "DELETE",
        _ => "OTHER",
    };
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("unmatched", MatchedPath::as_str);
    let id = Uuid::new_v4();
    let span = tracing::warn_span!("http", request_id = %id, method, route);
    REQUEST_ID
        .scope(
            id,
            async move {
                let start = Instant::now();
                let mut response = next.run(request).await;
                let elapsed = start.elapsed();
                let duration_ms = elapsed.as_millis() as u64;
                let status = response.status().as_u16();
                response.headers_mut().insert(
                    REQUEST_ID_HEADER,
                    id.to_string().parse().expect("UUID header"),
                );
                if response.status().is_server_error() {
                    tracing::warn!(status, duration_ms, "http.failed");
                } else if elapsed >= SLOW_REQUEST {
                    tracing::info!(status, duration_ms, "http.slow");
                } else {
                    tracing::debug!(status, duration_ms, "http.completed");
                }
                response
            }
            .instrument(span),
        )
        .await
}

/// Call only after commit. Never serialize a manifest, proof or customer label.
pub(crate) fn attempt(event: &'static str, manifest: &Manifest, outcome: &'static str) {
    tracing::info!(
        event,
        job = %manifest.job,
        task = %manifest.task,
        attempt = %manifest.attempt,
        node = %manifest.node,
        fence = manifest.fence,
        outcome,
        "attempt transition"
    );
}

// Keep diagnostic queries from occupying all twelve coordinator connections.
// Acquire only after authorization. Never share snapshots across requests.
static SCRAPES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub(crate) async fn metrics(State(a): State<App>, h: HeaderMap) -> R<Response> {
    use axum::http::{StatusCode, header};
    use std::{fmt::Write, sync::atomic::Ordering};

    let (mut tx, _) = user_tx(&a, &h, "metrics").await?;
    let unavailable = || {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "metrics temporarily unavailable",
        )
            .into_response()
    };
    let Ok(_permit) = SCRAPES.try_acquire() else {
        return Ok(unavailable());
    };
    // Bound the work in PostgreSQL even if the monitoring client disconnects.
    // pg_settings reports statement_timeout in milliseconds. Respect lower operator limits.
    sqlx::query(
        "SELECT pg_catalog.set_config('statement_timeout',
            LEAST(NULLIF(setting::int,0),2000)::text,true)
         FROM pg_catalog.pg_settings WHERE name='statement_timeout'",
    )
    .fetch_one(&mut *tx.db)
    .await?;
    let row = match sqlx::query(include_str!("metrics.sql"))
        .fetch_one(&mut *tx.db)
        .await
    {
        Ok(row) => row,
        Err(sqlx::Error::Database(db))
            if matches!(db.code().as_deref(), Some("57014" | "55P03")) =>
        {
            tracing::warn!("metrics.query_interrupted");
            return Ok(unavailable());
        }
        Err(error) => return Err(error.into()),
    };
    tx.commit().await?;

    let mut body = String::with_capacity(1536);
    let mut sample = |name: &str, value: u64| {
        let kind = if name.ends_with("_total") {
            "counter"
        } else {
            "gauge"
        };
        writeln!(
            body,
            "# TYPE compute_pool_{name} {kind}\ncompute_pool_{name} {value}"
        )
        .expect("writing to a string");
    };
    // Column aliases are fixed in the embedded query. No account IDs or user strings.
    for name in [
        "queued_tasks",
        "allocations",
        "failed_tasks",
        "fenced_attempts_total",
        "active_holds",
        "payment_events_requiring_reconciliation",
        "scheduler_lag_seconds",
        "oldest_queued_job_seconds",
        "policy_denials_total",
        "cancellation_requests_pending",
        "terminations_unconfirmed",
        "recovering_attempts",
        "results_awaiting_delivery",
        "payment_operations_requiring_reconciliation",
    ] {
        sample(name, row.try_get::<i64, _>(name)?.try_into()?);
    }
    sample(
        "scheduler_failures_total",
        a.scheduler.failures.load(Ordering::Relaxed),
    );
    sample(
        "expiry_failures_total",
        a.scheduler.expiry_failures.load(Ordering::Relaxed),
    );
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, middleware, routing::post};
    use std::{
        io,
        net::Ipv4Addr,
        sync::{Arc, Mutex},
    };

    #[tokio::test]
    #[ignore = "uses disposable PostgreSQL DATABASE_URL"]
    async fn private_scrape_counts_arrays_and_recovers_from_contention() -> anyhow::Result<()> {
        use compute_protocol::domain::digest;
        use sqlx::Executor;
        let (session, schema, mut app, _) = crate::qualification::test_database().await?;
        let pg = app.pg.clone();
        pg.execute(
            "INSERT INTO accounts(id,name) VALUES(md5('user')::uuid,'private-label');
             INSERT INTO nodes(id,owner_id,fingerprint) VALUES(md5('node')::uuid,md5('user')::uuid,'private-node');
             INSERT INTO occurrences(id,scheduled_for,revision,status)
                SELECT md5(i::text)::uuid,now(),1,'eligible' FROM generate_series(1,2) i;
             INSERT INTO jobs(id,tenant,occurrence,definition,created,deadline)
                SELECT id,md5('user')::uuid,id,'{}',now()-interval '2 minutes',now()+interval '1 hour' FROM occurrences;
             INSERT INTO tasks(id,job,shard,fence,state)
                SELECT gen_random_uuid(),md5('1')::uuid,i,1,
                    CASE WHEN i<=6 THEN 'leased' WHEN i=7 THEN 'failed' ELSE 'queued' END
                FROM generate_series(1,10000) i;
             INSERT INTO tasks(id,job,shard) VALUES(gen_random_uuid(),md5('2')::uuid,1);
             INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until)
                SELECT gen_random_uuid(),md5('node')::uuid,id,1,'{}',
                    (ARRAY['leased','started','cancel_requested','termination_unconfirmed',
                           'recovering','awaiting_delivery'])[shard],now(),now()
                FROM tasks WHERE state='leased';
             INSERT INTO outbox(kind,entity,data) SELECT kind,gen_random_uuid(),'{\"reason\":\"private-detail\"}'
                FROM unnest(ARRAY['attempt.fenced','policy.denied','policy.denied','ignored']) kind;"
        ).await?;
        let token = digest(Uuid::new_v4().as_bytes());
        sqlx::query(
            "INSERT INTO tokens(digest,account,scope,expires)
                    VALUES($1,md5('user')::uuid,'consumer',now()+interval '1 hour')",
        )
        .bind(digest(token.as_bytes()))
        .execute(&pg)
        .await?;
        session
            .execute(format!("SET search_path TO {schema}").as_str())
            .await?;
        app.pg = session.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/metrics", listener.local_addr()?);
        let router = crate::api::routes(app);
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(async move { axum::serve(listener, router).await });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(6))
            .build()?;
        let scrape = || client.get(&url).bearer_auth(&token).send();
        assert_eq!(client.get(&url).send().await?.status(), 401);
        assert_eq!(scrape().await?.status(), 403);
        pg.execute("UPDATE tokens SET scope='metrics'").await?;
        let response = scrape().await?;
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let text = response.text().await?;
        for (metric, count) in [
            ("queued_tasks", 9994),
            ("allocations", 4),
            ("terminations_unconfirmed", 1),
            ("cancellation_requests_pending", 1),
            ("recovering_attempts", 1),
            ("results_awaiting_delivery", 1),
            ("failed_tasks", 1),
            ("fenced_attempts_total", 1),
            ("policy_denials_total", 2),
            ("payment_operations_requiring_reconciliation", 0),
        ] {
            let kind = if metric.ends_with("_total") {
                "counter"
            } else {
                "gauge"
            };
            assert!(
                text.contains(&format!(
                    "# TYPE compute_pool_{metric} {kind}\ncompute_pool_{metric} {count}\n"
                )),
                "{metric}"
            );
        }
        assert!(!text.contains("private-") && !text.contains(&token));
        let age: u64 = text
            .lines()
            .find_map(|line| line.strip_prefix("compute_pool_oldest_queued_job_seconds "))
            .unwrap()
            .parse()?;
        assert!(age >= 120);

        let mut lock = pg.begin().await?;
        lock.execute("LOCK TABLE tasks IN ACCESS EXCLUSIVE MODE")
            .await?;
        session.execute("SET statement_timeout='300ms'").await?;
        let response = scrape().await?;
        assert_eq!(response.status(), 503);
        assert_eq!(response.text().await?, "metrics temporarily unavailable");
        lock.rollback().await?;
        assert_eq!(
            sqlx::query_scalar::<_, String>("SHOW statement_timeout")
                .fetch_one(&session)
                .await?,
            "300ms"
        );
        session.execute("RESET statement_timeout").await?;
        assert_eq!(scrape().await?.status(), 200);
        pg.execute("UPDATE tokens SET consumed=true").await?;
        assert_eq!(scrape().await?.status(), 403);
        tasks.shutdown().await;
        session
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // Keep the subscriber and loopback server on a single test thread.
    #[tokio::test(flavor = "current_thread")]
    async fn request_logs_correlate_without_recording_untrusted_fields() -> anyhow::Result<()> {
        let capture = Capture::default();
        let writer = capture.clone();
        let _guard = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .without_time()
                .with_ansi(false)
                .with_env_filter("compute_server=debug")
                .with_writer(move || writer.clone())
                .finish(),
        );
        let router = Router::new()
            .route(
                "/jobs/{id}",
                post(|| async {
                    crate::api::Error::from(sqlx::Error::Protocol("hidden-driver-message".into()))
                        .into_response()
                }),
            )
            .layer(middleware::from_fn(trace_http));
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let root = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move { axum::serve(listener, router).await });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()?;
        let request = || {
            client
                .post(format!("{root}/jobs/hidden-account?key=hidden-query"))
                .header(REQUEST_ID_HEADER, "hidden-correlation")
                .header("cookie", "hidden-cookie")
                .bearer_auth("hidden-token")
                .body("hidden-password")
                .send()
        };
        let (first, second) = tokio::try_join!(request(), request())?;
        let mut ids = Vec::new();
        for response in [first, second] {
            assert_eq!(response.status(), 500);
            let id = response.headers()[REQUEST_ID_HEADER]
                .to_str()?
                .parse::<Uuid>()?;
            let body: serde_json::Value = response.json().await?;
            assert_eq!(body["request_id"], id.to_string());
            assert_eq!(body["code"], "database_error");
            ids.push(id);
        }
        assert_ne!(ids[0], ids[1]);
        let missing = client
            .request(
                Method::from_bytes(b"HIDDENMETHOD")?,
                format!("{root}/hidden-route"),
            )
            .send()
            .await?;
        assert_eq!(missing.status(), 404);
        assert!(missing.headers().contains_key(REQUEST_ID_HEADER));
        server.abort();
        let logs = String::from_utf8(capture.0.lock().unwrap().clone())?;
        assert!(logs.contains("/jobs/{id}"));
        assert!(logs.contains("unmatched"));
        assert!(logs.contains("http.failed"));
        assert!(logs.contains("duration_ms="));
        assert!(logs.contains("database_error"));
        for id in ids {
            assert!(logs.contains(&id.to_string()));
        }
        assert!(!logs.to_lowercase().contains("hidden"));
        assert!(!logs.contains(&root));
        Ok(())
    }
}
