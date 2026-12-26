//! Expiry must keep running even while a schedule waits on account admission.
use crate::{App, db};
use anyhow::Result;
use compute_protocol::clock::UtcInstant;
use sqlx::Row;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(super) const PAGE: usize = 32;
const IDLE: Duration = Duration::from_secs(1);
const STALE: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Health {
    expiry: Mutex<Option<Instant>>,
    scheduling: Mutex<Option<Instant>>,
    pub failures: AtomicU64,
    pub expiry_failures: AtomicU64,
}

impl Health {
    pub fn ready(&self) -> bool {
        [&self.expiry, &self.scheduling].iter().all(|last| {
            last.lock()
                .is_ok_and(|t| t.is_some_and(|at| at.elapsed() < STALE))
        })
    }
}

#[derive(Default)]
pub(super) struct Sweep {
    // Freeze the upper bound so a continuous stream cannot starve skipped rows.
    cursor: Option<(UtcInstant, Uuid, UtcInstant)>,
}

#[derive(Default)]
pub(super) struct Batch {
    pub processed: usize,
    pub failures: usize,
}

impl Sweep {
    /// Keep only a keyset cursor between transactions. An edited, locked or
    /// paused row can never be launched from a stale list of definitions.
    pub async fn page(&mut self, app: &App) -> Result<Batch> {
        let mut batch = Batch::default();
        let started = Instant::now();
        while batch.processed < PAGE {
            let mut tx = app.pg.begin().await?;
            let row = sqlx::query(
                "SELECT s.*, COALESCE($3, now()) AS horizon FROM schedules s
                 WHERE NOT paused AND next_at <= COALESCE($3, now())
                   AND (next_at,id) > (COALESCE($1,'-infinity'::timestamptz), $2)
                 ORDER BY next_at,id LIMIT 1 FOR UPDATE SKIP LOCKED",
            )
            .bind(self.cursor.map(|c| c.0))
            .bind(self.cursor.map(|c| c.1).unwrap_or_default())
            .bind(self.cursor.map(|c| c.2))
            .fetch_optional(&mut *tx)
            .await?;
            let Some(row) = row else {
                tx.commit().await?;
                self.cursor = None;
                break;
            };
            let id: Uuid = row.try_get("id")?;
            self.cursor = Some((row.try_get("next_at")?, id, row.try_get("horizon")?));
            batch.processed += 1;
            sqlx::query("SET LOCAL lock_timeout = '5s'")
                .execute(&mut *tx)
                .await?;
            if db::materialize_schedule(app, tx, row).await.is_err() {
                tracing::warn!(schedule = %id, "schedule rolled back, retrying next sweep");
                app.scheduler.failures.fetch_add(1, Ordering::Relaxed);
                batch.failures += 1;
            }
            if started.elapsed() >= IDLE {
                break;
            }
        }
        Ok(batch)
    }
}

pub(super) async fn run(app: App) {
    let mut sweep = Sweep::default();
    loop {
        let delay = match sweep.page(&app).await {
            Ok(_) => {
                *app.scheduler.scheduling.lock().unwrap() = Some(Instant::now());
                if sweep.cursor.is_some() {
                    Duration::from_millis(25)
                } else {
                    IDLE
                }
            }
            Err(_) => {
                app.scheduler.failures.fetch_add(1, Ordering::Relaxed);
                tracing::warn!("schedule scan failed");
                IDLE
            }
        };
        tokio::time::sleep(delay).await;
    }
}

pub(super) async fn expire(app: App) {
    loop {
        if db::expire_work(&app).await.is_ok() {
            *app.scheduler.expiry.lock().unwrap() = Some(Instant::now());
        } else {
            app.scheduler
                .expiry_failures
                .fetch_add(1, Ordering::Relaxed);
            tracing::warn!("work expiry transaction failed");
        }
        tokio::time::sleep(IDLE).await;
    }
}

#[test]
fn ready_requires_both_current_workers() {
    let health = Health::default();
    assert!(!health.ready());
    *health.expiry.lock().unwrap() = Some(Instant::now());
    assert!(!health.ready());
    *health.scheduling.lock().unwrap() = Some(Instant::now());
    assert!(health.ready());
    *health.expiry.lock().unwrap() = Some(Instant::now() - STALE);
    assert!(!health.ready());
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL DATABASE_URL"]
async fn readiness_tracks_writer_loss_even_with_fresh_workers() -> Result<()> {
    use sqlx::Executor;
    let (session, schema, mut app, _) = crate::qualification::test_database().await?;
    // The fixture's primary pool has one connection. Change only that session.
    app.pg = session.clone();
    *app.scheduler.expiry.lock().unwrap() = Some(Instant::now());
    *app.scheduler.scheduling.lock().unwrap() = Some(Instant::now());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/ready", listener.local_addr()?);
    let router = crate::api::routes(app);
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(async move { axum::serve(listener, router).await });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()?;
    for (setting, expected) in [("off", 200), ("on", 503), ("off", 200)] {
        session
            .execute(format!("SET default_transaction_read_only = {setting}").as_str())
            .await?;
        let response = client.get(&url).send().await?;
        assert_eq!(response.status().as_u16(), expected);
        if expected == 200 {
            assert_eq!(response.text().await?, "ready");
        }
    }
    tasks.shutdown().await;
    session
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}
