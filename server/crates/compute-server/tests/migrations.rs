//! Exercise the packaged command's exit status, read-only checks and upgrade guard.
use anyhow::Result;
use sqlx::{Connection, Executor, PgConnection};
use std::process::Command;
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires DATABASE_URL for a disposable PostgreSQL database"]
async fn migration_cli_preflights_before_writes() -> Result<()> {
    let mut url = reqwest::Url::parse(&std::env::var("DATABASE_URL")?)?;
    let mut db = PgConnection::connect(url.as_str()).await?;
    let schema = format!("migration_{}", Uuid::new_v4().simple());
    db.execute(format!("CREATE SCHEMA {schema}").as_str())
        .await?;
    db.execute(format!("SET search_path TO {schema}").as_str())
        .await?;
    let mut readonly = url.clone();
    url.query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    readonly.query_pairs_mut().append_pair(
        "options",
        &format!("-csearch_path={schema} -cdefault_transaction_read_only=on"),
    );
    let run = |args: &[&str], ok: bool, message: &str| -> Result<()> {
        let database = if args.contains(&"--check") || args.contains(&"serve") {
            &readonly
        } else {
            &url
        };
        let result = Command::new(env!("CARGO_BIN_EXE_compute-server"))
            .env("DATABASE_URL", database.as_str())
            .env_remove("POOL_DATABASE_PASSWORD_FILE")
            .args(args)
            .output()?;
        let out = String::from_utf8(result.stdout)? + &String::from_utf8(result.stderr)?;
        assert_eq!(result.status.success(), ok, "{args:?}: {out}");
        assert!(out.contains(message), "{args:?}: {out}");
        Ok(())
    };
    let check = &["migrate", "--check"];
    let apply = &["migrate"];
    // Reject a read-only target before implicit migration or opening any files.
    let serve = &[
        "serve",
        "--pki",
        "missing-pki",
        "--publisher",
        "missing-key",
    ];
    run(serve, false, "PostgreSQL is read-only")?;
    run(check, false, "Pending PostgreSQL migrations 1..=")?;
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT to_regclass('_sqlx_migrations') IS NULL")
            .fetch_one(&mut db)
            .await?
    );
    run(apply, true, "current through version")?;
    run(check, true, "current through version")?;
    run(serve, false, "PostgreSQL is read-only")?;
    run(apply, true, "current through version")?;

    // Return to the same clean history between independent corruption fixtures.
    db.execute("CREATE TEMP TABLE original AS SELECT * FROM _sqlx_migrations")
        .await?;
    for (change, reason) in [
        (
            "UPDATE _sqlx_migrations SET success=false WHERE version=2",
            "migration 2 failed",
        ),
        (
            "UPDATE _sqlx_migrations SET checksum='bad' WHERE version=2",
            "Checksum mismatch",
        ),
        (
            "UPDATE _sqlx_migrations SET version=999999 WHERE version=(SELECT max(version) FROM _sqlx_migrations)",
            "found 999999",
        ),
        ("DELETE FROM _sqlx_migrations WHERE version=2", "found 3"),
        ("DELETE FROM _sqlx_migrations", "accounts table disagree"),
    ] {
        db.execute(change).await?;
        run(check, false, reason)?;
        run(apply, false, reason)?;
        run(&["account", "--name", "should-never-exist"], false, reason)?;
        db.execute("TRUNCATE _sqlx_migrations").await?;
        db.execute("INSERT INTO _sqlx_migrations SELECT * FROM original")
            .await?;
    }
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT NOT EXISTS(SELECT FROM accounts WHERE name='should-never-exist')"
        )
        .fetch_one(&mut db)
        .await?
    );
    run(check, true, "current through version")?;
    db.execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}
