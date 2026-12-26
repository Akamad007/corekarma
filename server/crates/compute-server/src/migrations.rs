//! Verify a complete prefix before SQLx gets a chance to fill any holes.
use anyhow::{Context, Result, ensure};
use sqlx::{PgPool, migrate::Migrator};

static MIGRATIONS: Migrator = sqlx::migrate!();

/// Only SQLx writes migration history and coordinates concurrent upgrades.
pub(super) async fn apply(pg: &PgPool) -> Result<()> {
    if pending(pg).await?.is_some() {
        MIGRATIONS.run(pg).await?;
    }
    Ok(())
}

pub(super) async fn check(pg: &PgPool) -> Result<()> {
    let latest = require_current(pg).await?;
    println!("PostgreSQL migration history is current through version {latest}");
    Ok(())
}

pub(super) async fn require_current(pg: &PgPool) -> Result<i64> {
    let latest = MIGRATIONS
        .iter()
        .last()
        .context("no embedded migrations")?
        .version;
    if let Some(first) = pending(pg).await? {
        anyhow::bail!(
            "Pending PostgreSQL migrations {first}..={latest}. Check the target database and back up before upgrading."
        );
    }
    Ok(latest)
}

// SQLx's normal runner creates the tracking table even on a new database.
// Never call it for --check, including when the database is completely empty.
async fn pending(pg: &PgPool) -> Result<Option<i64>> {
    let mut tx = pg.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    sqlx::query("SET LOCAL statement_timeout = '5s'")
        .execute(&mut *tx)
        .await?;
    let (history, accounts): (bool, bool) = sqlx::query_as(
        "SELECT to_regclass('_sqlx_migrations') IS NOT NULL, to_regclass('accounts') IS NOT NULL",
    )
    .fetch_one(&mut *tx)
    .await?;
    let mut expected = MIGRATIONS.iter();
    let mut initialized = false;
    if history {
        let rows: Vec<(i64, bool, Vec<u8>)> = sqlx::query_as(
            "SELECT version, success, checksum
               FROM _sqlx_migrations ORDER BY version LIMIT $1",
        )
        .bind(i64::try_from(MIGRATIONS.iter().count())? + 1)
        .fetch_all(&mut *tx)
        .await?;
        initialized = !rows.is_empty();
        for (version, success, checksum) in rows {
            let Some(migration) = expected.next() else {
                anyhow::bail!("Unknown PostgreSQL migration {version}. Check the server release.");
            };
            ensure!(
                migration.version == version,
                "Expected PostgreSQL migration {}, found {version}. Check for a gap or incompatible release.",
                migration.version
            );
            ensure!(success, "PostgreSQL migration {version} failed");
            ensure!(
                migration.checksum.as_ref() == checksum,
                "Checksum mismatch for PostgreSQL migration {version}"
            );
        }
    }
    ensure!(
        initialized == accounts,
        "PostgreSQL migration history and accounts table disagree. Verify the database and search path."
    );
    tx.commit().await?;
    Ok(expected.next().map(|m| m.version))
}

/// Only for the dedicated Compose database. Keep cluster-level role management
/// outside the portable SQLx migrations used by native and hosted PostgreSQL.
pub(super) async fn prepare_container(pg: &PgPool) -> Result<()> {
    let dedicated: bool = sqlx::query_scalar(
        "SELECT current_database()='pool' AND session_user='pool' AND current_user=session_user
         AND current_schema()='public' AND current_setting('is_superuser')='on'",
    )
    .fetch_one(pg)
    .await?;
    ensure!(
        dedicated,
        "The Docker migrator requires the dedicated pool database and owner"
    );
    apply(pg).await?;
    check(pg).await?;
    let mut tx = pg.begin().await?;
    sqlx::raw_sql(include_str!("container_grants.sql"))
        .execute(&mut *tx)
        .await
        .context("prepare the Docker runtime login and grants")?;
    grants(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

async fn grants(tx: &mut sqlx::PgConnection) -> Result<()> {
    sqlx::raw_sql(include_str!("runtime_grants.sql"))
        .execute(&mut *tx)
        .await
        .context("grant application access to the existing pool_runtime role")?;
    check_role(tx, "grant").await
}

pub(super) async fn grant_runtime(pg: &PgPool) -> Result<()> {
    let mut tx = pg.begin().await?;
    sqlx::query("SET LOCAL lock_timeout = '5s'")
        .execute(&mut *tx)
        .await?;
    grants(&mut tx).await?;
    tx.commit().await?;
    println!("Granted application privileges to pool_runtime");
    Ok(())
}

pub(super) async fn require_runtime(pg: &PgPool, external: bool) -> Result<()> {
    let profile = if external { "external" } else { "container" };
    let mut connection = pg.acquire().await?;
    check_role(&mut connection, profile).await
}

async fn check_role(pg: &mut sqlx::PgConnection, profile: &str) -> Result<()> {
    let restricted: Option<bool> = sqlx::query_scalar(include_str!("container_role.sql"))
        .bind(profile)
        .fetch_optional(pg)
        .await?;
    ensure!(
        restricted == Some(true),
        "Expected the restricted pool_runtime login. Check role memberships, CREATE, TEMPORARY and history grants."
    );
    Ok(())
}
