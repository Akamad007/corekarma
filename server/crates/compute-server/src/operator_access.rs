//! Host operator changes to the set of enabled password administrators.
//! Browser operators cannot change administrator roles or suspend administrators.
use crate::{billing, db};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// PostgreSQL authenticates the login. Never accept an actor supplied by a caller.
/// A shared database login identifies the service, not an individual operator.
pub(super) async fn record(
    tx: &mut Transaction<'_, Postgres>,
    table: &'static str,
    kind: &'static str,
    entity: Uuid,
    details: Value,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO outbox(kind,entity,data)
         VALUES ($1,$2,$3::jsonb || jsonb_build_object(
           'source','operator_cli','database_login',session_user,'table',$4::text))",
    )
    .bind(kind)
    .bind(entity)
    .bind(details)
    .bind(table)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) async fn create_account(pg: &PgPool, name: &str) -> Result<Uuid> {
    ensure!(compute_protocol::domain::name_ok(name), "invalid name");
    let id = Uuid::new_v4();
    let mut tx = pg.begin().await?;
    db::login_name_lock(&mut tx, name).await?;
    ensure!(
        !db::name_reserved(&mut tx, name).await?,
        "username reserved by an active invitation"
    );
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2)")
        .bind(id)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    record(&mut tx, "accounts", "account.created", id, json!({})).await?;
    tx.commit().await?;
    Ok(id)
}

pub(super) async fn pool_member(pg: &PgPool, account: Uuid, pool: &str, grant: bool) -> Result<()> {
    ensure!(compute_protocol::domain::name_ok(pool), "invalid pool");
    ensure!(
        account != billing::ISSUER,
        "the credit issuer is a system account"
    );
    let mut tx = pg.begin().await?;
    sqlx::query("SELECT id FROM accounts WHERE id=$1 FOR UPDATE")
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?
        .context("unknown account")?;
    let changed = db::set_pool_member(&mut tx, account, pool, grant).await?;
    record(
        &mut tx,
        "pool_members",
        "console.membership_changed",
        account,
        json!({"pool":pool,"granted":grant,"changed":changed}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn trust_supervisor(pg: &PgPool, node: Uuid, public: &str) -> Result<()> {
    let mut tx = pg.begin().await?;
    let previous: Option<String> = sqlx::query_scalar(
        "SELECT execution_key FROM nodes WHERE id=$1 AND NOT revoked FOR UPDATE",
    )
    .bind(node)
    .fetch_optional(&mut *tx)
    .await?
    .context("unknown or revoked node")?;
    ensure!(
        previous.as_deref().is_none_or(|key| key == public),
        "differently pinned node"
    );
    if previous.is_none() {
        sqlx::query("UPDATE nodes SET execution_key=$1 WHERE id=$2")
            .bind(public)
            .bind(node)
            .execute(&mut *tx)
            .await?;
    }
    record(
        &mut tx,
        "nodes",
        "supervisor.trusted",
        node,
        json!({"execution_public":public,"changed":previous.is_none()}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn revoke_node(pg: &PgPool, node: Uuid) -> Result<()> {
    let mut tx = pg.begin().await?;
    let changed = db::revoke_node(&mut tx, node)
        .await
        .context("cannot revoke node, check the node ID")?;
    let kind = if changed {
        "node.revoked"
    } else {
        "node.already_revoked"
    };
    record(
        &mut tx,
        "nodes",
        kind,
        node,
        json!({"before":!changed,"after":true,"changed":changed}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum PasswordRole {
    Customer,
    Admin,
    Demote,
}

struct Target {
    disabled: bool,
    scope: Option<String>,
}

impl Target {
    fn admin(&self) -> bool {
        self.scope.as_deref() == Some("admin")
    }
}

async fn lock_target(tx: &mut Transaction<'_, Postgres>, account: Uuid) -> Result<Target> {
    ensure!(
        account != billing::ISSUER,
        "the credit issuer is a system account"
    );
    // Two different accounts may be the last two admins. Serialize before
    // taking either account lock, and read a fresh snapshot after waiting.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .execute(&mut **tx)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(193898107,1)")
        .execute(&mut **tx)
        .await?;
    let disabled = sqlx::query_scalar("SELECT disabled FROM accounts WHERE id=$1 FOR UPDATE")
        .bind(account)
        .fetch_optional(&mut **tx)
        .await?
        .context("unknown account")?;
    let scope = sqlx::query_scalar("SELECT scope FROM console_passwords WHERE account=$1")
        .bind(account)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(Target { disabled, scope })
}

async fn removing_last(
    tx: &mut Transaction<'_, Postgres>,
    account: Uuid,
    target: &Target,
) -> Result<bool> {
    if target.disabled || !target.admin() {
        return Ok(false);
    }
    Ok(sqlx::query_scalar(
        "SELECT NOT EXISTS(SELECT FROM console_passwords p JOIN accounts a ON a.id=p.account
         WHERE p.scope='admin' AND NOT a.disabled AND a.id<>$1)",
    )
    .bind(account)
    .fetch_one(&mut **tx)
    .await?)
}

pub(super) async fn set_disabled(
    pg: &PgPool,
    account: Uuid,
    disabled: bool,
    allow_adminless: bool,
) -> Result<()> {
    ensure!(
        disabled || !allow_adminless,
        "--allow-adminless requires disabled"
    );
    let mut tx = pg.begin().await?;
    let target = lock_target(&mut tx, account).await?;
    if disabled != target.disabled {
        if disabled && removing_last(&mut tx, account, &target).await? {
            ensure!(
                allow_adminless,
                "last enabled administrator: create and test another administrator before suspension, or use --allow-adminless for emergency lockout"
            );
            record(
                &mut tx,
                "accounts",
                "console.last_admin_suspended",
                account,
                json!({}),
            )
            .await?;
        }
        // The account_access_changed trigger audits the transition and fences work.
        sqlx::query("UPDATE accounts SET disabled=$2 WHERE id=$1")
            .bind(account)
            .bind(disabled)
            .execute(&mut *tx)
            .await?;
    }
    record(
        &mut tx,
        "accounts",
        "console.account_access_changed",
        account,
        json!({"disabled":disabled,"changed":target.disabled != disabled}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn set_password(
    pg: &PgPool,
    account: Uuid,
    hash: String,
    role: PasswordRole,
) -> Result<()> {
    let mut tx = pg.begin().await?;
    let target = lock_target(&mut tx, account).await?;
    let scope = match role {
        PasswordRole::Admin => "admin",
        PasswordRole::Customer => {
            ensure!(
                !target.admin(),
                "administrator account: use --admin to reset its password or --demote to remove access"
            );
            "consumer"
        }
        PasswordRole::Demote => {
            ensure!(target.admin(), "--demote requires an administrator account");
            ensure!(
                !removing_last(&mut tx, account, &target).await?,
                "last enabled administrator: create and test another administrator before demotion"
            );
            "consumer"
        }
    };
    sqlx::query("UPDATE accounts SET password_generation=password_generation+1 WHERE id=$1")
        .bind(account)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO console_passwords(account,verifier,scope) VALUES($1,$2,$3)
         ON CONFLICT(account) DO UPDATE SET verifier=EXCLUDED.verifier,scope=EXCLUDED.scope,attempts=0",
    )
    .bind(account)
    .bind(hash)
    .bind(scope)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM console_sessions WHERE password_account=$1")
        .bind(account)
        .execute(&mut *tx)
        .await?;
    record(
        &mut tx,
        "console_passwords",
        "console.credentials_configured",
        account,
        json!({"scope":scope,"previous_scope":target.scope}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use PasswordRole::{Admin, Customer, Demote};

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL schema in DATABASE_URL"]
    async fn cli_history_is_atomic_and_distinguishes_retries() -> Result<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let pg = &app.pg;
        let owner = create_account(pg, "cli-owner").await?;
        let mut invite = pg.begin().await?;
        db::login_name_lock(&mut invite, "reserved").await?;
        sqlx::query(
            "INSERT INTO console_invitations(id,username,digest,created_by,expires)
                     VALUES(gen_random_uuid(),'reserved','fixture',$1,now()+interval '1 hour')",
        )
        .bind(owner)
        .execute(&mut *invite)
        .await?;
        let pending = create_account(pg, "reserved");
        tokio::pin!(pending);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut pending)
                .await
                .is_err()
        );
        invite.commit().await?;
        assert!(
            pending
                .await
                .unwrap_err()
                .to_string()
                .contains("active invitation")
        );

        sqlx::query(
            "ALTER TABLE outbox ADD CONSTRAINT reject_cli
                     CHECK(data->>'source' IS DISTINCT FROM 'operator_cli') NOT VALID",
        )
        .execute(pg)
        .await?;
        assert!(create_account(pg, "rollback").await.is_err());
        assert!(pool_member(pg, owner, "pool", true).await.is_err());
        let rolled_back: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS(SELECT FROM accounts WHERE name IN ('reserved','rollback'))
            AND NOT EXISTS(SELECT FROM pool_members WHERE account=$1)
            AND NOT EXISTS(SELECT FROM outbox WHERE entity=$1 AND kind='pool.member_added')",
        )
        .bind(owner)
        .fetch_one(pg)
        .await?;
        assert!(rolled_back);
        sqlx::query("ALTER TABLE outbox DROP CONSTRAINT reject_cli")
            .execute(pg)
            .await?;
        for grant in [true, true, false] {
            pool_member(pg, owner, "pool", grant).await?;
        }
        assert!(
            pool_member(pg, billing::ISSUER, "pool", true)
                .await
                .is_err()
        );
        let changes: Vec<bool> = sqlx::query_scalar(
            "SELECT (data->>'changed')::bool FROM outbox
            WHERE entity=$1 AND kind='console.membership_changed' ORDER BY id",
        )
        .bind(owner)
        .fetch_all(pg)
        .await?;
        assert_eq!(changes, [true, false, true]);

        let node = Uuid::new_v4();
        assert!(revoke_node(pg, node).await.is_err());
        sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint) VALUES ($1,$2,'audit-fixture')")
            .bind(node)
            .bind(owner)
            .execute(pg)
            .await?;
        let public = "a".repeat(64);
        trust_supervisor(pg, node, &public).await?;
        trust_supervisor(pg, node, &public).await?;
        assert!(trust_supervisor(pg, node, &"b".repeat(64)).await.is_err());
        tokio::try_join!(revoke_node(pg, node), revoke_node(pg, node))?;
        assert!(trust_supervisor(pg, node, &public).await.is_err());
        let events: Vec<(String, bool)> = sqlx::query_as(
            "SELECT kind,(data->>'changed')::bool FROM outbox WHERE entity=$1 ORDER BY id",
        )
        .bind(node)
        .fetch_all(pg)
        .await?;
        assert_eq!(
            events,
            [
                ("supervisor.trusted".into(), true),
                ("supervisor.trusted".into(), false),
                ("node.revoked".into(), true),
                ("node.already_revoked".into(), false)
            ]
        );
        let issuer = "https://private.invalid";
        let subject = "private-subject";
        crate::oidc::map(pg, owner, issuer, subject).await?;
        assert!(crate::oidc::unmap(pg, owner, issuer, subject).await?);
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM outbox WHERE entity IN ($1,$2)
             AND data->>'source'='operator_cli' AND data->>'database_login'=session_user::text
             AND data->>'table' IN ('accounts','nodes','pool_members','oidc_identities')
             AND NOT data::text LIKE '%private%'",
        )
        .bind(owner)
        .bind(node)
        .fetch_one(pg)
        .await?;
        assert_eq!(count, 10);
        pg.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&primary)
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL schema in DATABASE_URL"]
    async fn competing_operator_changes_preserve_the_last_admin_and_audit() -> Result<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let pg = &app.pg;
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES ($1,'admin-a'),($2,'admin-b')")
            .bind(a)
            .bind(b)
            .execute(pg)
            .await?;
        let reset = |account, role| set_password(pg, account, "unused-fixture".into(), role);
        let disable = |account| set_disabled(pg, account, true, false);
        reset(a, Admin).await?;
        assert!(reset(a, Customer).await.is_err());
        assert!(reset(b, Demote).await.is_err());
        assert!(reset(a, Demote).await.is_err());
        assert!(disable(a).await.is_err());
        assert!(set_disabled(pg, a, false, true).await.is_err());
        assert!(reset(billing::ISSUER, Admin).await.is_err());
        assert!(
            set_disabled(pg, billing::ISSUER, false, false)
                .await
                .is_err()
        );
        let err = sqlx::query("UPDATE accounts SET disabled=false WHERE id=$1")
            .bind(billing::ISSUER)
            .execute(pg)
            .await
            .unwrap_err();
        assert_eq!(
            err.as_database_error().and_then(|e| e.constraint()),
            Some("issuance_account_disabled")
        );
        let generation: i64 =
            sqlx::query_scalar("SELECT password_generation FROM accounts WHERE id=$1")
                .bind(a)
                .fetch_one(pg)
                .await?;
        assert_eq!(generation, 1);
        reset(b, Admin).await?;
        let (demotion, suspension) = tokio::join!(reset(a, Demote), disable(b));
        assert_ne!(demotion.is_ok(), suspension.is_ok());
        let last = if demotion.is_ok() { b } else { a };
        let remaining:Vec<Uuid> = sqlx::query_scalar("SELECT account FROM console_passwords p JOIN accounts a ON a.id=p.account WHERE NOT disabled AND scope='admin'")
            .fetch_all(pg).await?;
        assert_eq!(remaining, vec![last]);
        assert!(disable(last).await.is_err());
        reset(last, Admin).await?;
        sqlx::query("ALTER TABLE outbox ADD CONSTRAINT reject_emergency CHECK(kind<>'console.last_admin_suspended')").execute(pg).await?;
        assert!(set_disabled(pg, last, true, true).await.is_err());
        assert!(
            !sqlx::query_scalar::<_, bool>("SELECT disabled FROM accounts WHERE id=$1")
                .bind(last)
                .fetch_one(pg)
                .await?
        );
        sqlx::query("ALTER TABLE outbox DROP CONSTRAINT reject_emergency")
            .execute(pg)
            .await?;
        set_disabled(pg, last, true, true).await?;
        set_disabled(pg, last, true, true).await?;
        let records: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM outbox WHERE kind='console.last_admin_suspended' AND entity=$1",
        )
        .bind(last)
        .fetch_one(pg)
        .await?;
        assert_eq!(records, 1);
        set_disabled(pg, last, false, false).await?;
        assert!(reset(last, Demote).await.is_err());
        pg.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&primary)
            .await?;
        Ok(())
    }
}
