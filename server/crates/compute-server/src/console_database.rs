//! Database administration is a password-only step up. Clients never send SQL.
use crate::{
    App,
    api::{self, Denial, Expiry, R},
    billing, console, console_admin, database_tables, db,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use compute_protocol::clock::UtcInstant;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

type Tx<'a> = Transaction<'a, Postgres>;

async fn authorize(tx: &mut Tx<'_>, headers: &HeaderMap, mutation: bool) -> R<(Uuid, UtcInstant)> {
    let session = console_admin::admin_session(tx, headers, mutation).await?;
    console::require_session_view(headers)?;
    let key = console::session_key(headers)?;
    let enabled: bool =
        sqlx::query_scalar("SELECT admin_database FROM console_sessions WHERE digest=$1")
            .bind(key)
            .fetch_one(&mut **tx)
            .await?;
    if !enabled {
        return Err(Denial(
            StatusCode::FORBIDDEN,
            "Sign in at /admin to access database tables",
        )
        .into());
    }
    Ok(session)
}

async fn commit(mut tx: Tx<'_>, expires: UtcInstant) -> R<()> {
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn inventory(State(app): State<App>, headers: HeaderMap) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = authorize(&mut tx, &headers, false).await?;
    let data = database_tables::inventory(&mut tx).await?;
    db::event(
        &mut tx,
        "console.database_opened",
        operator,
        json!({"operator":operator}),
    )
    .await?;
    commit(tx, expires).await?;
    Ok(Json(data))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    page: u32,
}

pub(super) async fn browse(
    State(app): State<App>,
    headers: HeaderMap,
    Path(table): Path<String>,
    Query(Page { page }): Query<Page>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = authorize(&mut tx, &headers, false).await?;
    if !(1..=database_tables::MAX_PAGE).contains(&page) {
        return Err(Denial(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Page is outside the browsing limit",
        )
        .into());
    }
    let data = database_tables::page(&mut tx, &table, page)
        .await?
        .ok_or(Denial(StatusCode::NOT_FOUND, "Unknown application table"))?;
    db::event(
        &mut tx,
        "console.database_table_viewed",
        operator,
        json!({"operator":operator,"table":table,"page":page}),
    )
    .await?;
    commit(tx, expires).await?;
    Ok(Json(data))
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Add,
    Delete,
    Revoke,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    action: Action,
    values: Value,
    reason: String,
    version: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Membership {
    account: Uuid,
    pool: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    tenant: Uuid,
    outstanding_tasks: String,
    schedules: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    account: Uuid,
    management_id: Uuid,
    scope: String,
}

enum Row {
    Session(Credential),
    Token(Credential),
    Membership(Membership),
    Limits(Uuid, i32, i32),
}

impl Row {
    fn parse(table: &str, values: &Value) -> Result<Self, Denial> {
        let invalid = || {
            Denial(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Check the account ID and all column values",
            )
        };
        let row = match table {
            "pool_members" => {
                let data: Membership =
                    serde_json::from_value(values.clone()).map_err(|_| invalid())?;
                if !compute_protocol::domain::name_ok(&data.pool)
                    || values != &json!({"account":data.account,"pool":data.pool})
                {
                    return Err(invalid());
                }
                Self::Membership(data)
            }
            "admission_limits" => {
                let data: Limits = serde_json::from_value(values.clone()).map_err(|_| invalid())?;
                let tasks: i32 = data.outstanding_tasks.parse().map_err(|_| invalid())?;
                let schedules: i32 = data.schedules.parse().map_err(|_| invalid())?;
                if !console_admin::valid_limits(tasks, schedules)
                    || values
                        != &json!({"tenant":data.tenant,"outstanding_tasks":tasks.to_string(),"schedules":schedules.to_string()})
                {
                    return Err(invalid());
                }
                Self::Limits(data.tenant, tasks, schedules)
            }
            "console_sessions" | "tokens" => {
                let c: Credential =
                    serde_json::from_value(values.clone()).map_err(|_| invalid())?;
                if *values != json!(c) {
                    return Err(invalid());
                }
                match (table, c.scope.as_str()) {
                    ("console_sessions", "consumer") => Self::Session(c),
                    ("tokens", "consumer" | "consumer_read") => Self::Token(c),
                    _ => return Err(invalid()),
                }
            }
            _ => return Err(Denial(StatusCode::FORBIDDEN, "This table is protected")),
        };
        Ok(row)
    }

    fn account(&self) -> Uuid {
        match self {
            Self::Membership(member) => member.account,
            Self::Limits(tenant, ..) => *tenant,
            Self::Session(c) | Self::Token(c) => c.account,
        }
    }

    async fn write(self, tx: &mut Tx<'_>, action: Action, version: Option<&str>) -> R<bool> {
        let result=match (self,action) {
            (Self::Membership(m), Action::Add)=> sqlx::query(
                "INSERT INTO pool_members(account,pool) VALUES($1,$2) ON CONFLICT DO NOTHING"
            ).bind(m.account).bind(m.pool).execute(&mut **tx).await?,
            (Self::Membership(m), Action::Delete)=> sqlx::query(
                "DELETE FROM pool_members WHERE account=$1 AND pool=$2 AND xmin::text=$3"
            ).bind(m.account).bind(m.pool).bind(version).execute(&mut **tx).await?,
            (Self::Limits(tenant,tasks,schedules), Action::Add)=> sqlx::query(
                "INSERT INTO admission_limits(tenant,outstanding_tasks,schedules) VALUES($1,$2,$3) ON CONFLICT DO NOTHING"
            ).bind(tenant).bind(tasks).bind(schedules).execute(&mut **tx).await?,
            (Self::Limits(tenant,tasks,schedules), Action::Delete)=> sqlx::query(
                "DELETE FROM admission_limits WHERE tenant=$1 AND outstanding_tasks=$2 AND schedules=$3 AND xmin::text=$4"
            ).bind(tenant).bind(tasks).bind(schedules).bind(version).execute(&mut **tx).await?,
            (Self::Session(c), Action::Revoke) => sqlx::query(
                "DELETE FROM console_sessions s
                 USING revocable_customer_credentials v
                 WHERE v.kind='console_sessions' AND v.account=s.account AND v.management_id=s.management_id
                   AND s.account=$1 AND s.management_id=$2 AND s.scope=$3 AND s.xmin::text=$4"
            ).bind(c.account).bind(c.management_id).bind(c.scope).bind(version).execute(&mut **tx).await?,
            // The FK on console_sessions.credential closes only sessions derived from this token.
            (Self::Token(c), Action::Revoke) => sqlx::query(
                "DELETE FROM tokens t
                 USING revocable_customer_credentials v
                 WHERE v.kind='tokens' AND v.account=t.account AND v.management_id=t.management_id
                   AND t.account=$1 AND t.management_id=$2 AND t.scope=$3 AND t.xmin::text=$4
                   AND t.scope IN ('consumer','consumer_read')"
            ).bind(c.account).bind(c.management_id).bind(c.scope).bind(version).execute(&mut **tx).await?,
            _ => return Err(Denial(StatusCode::FORBIDDEN,"This action is not permitted for this table").into()),
        };
        Ok(result.rows_affected() == 1)
    }
}

async fn apply(tx: &mut Tx<'_>, operator: Uuid, table: &str, change: &Change) -> R<()> {
    let row = Row::parse(table, &change.values)?;
    let subject = row.account();
    let reason = change.reason.trim();
    if !(8..=240).contains(&reason.chars().count()) || change.reason.contains(char::is_control) {
        return Err(Denial(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Give a reason of 8 to 240 characters on one line",
        )
        .into());
    }
    let version = change.version.as_deref();
    match (change.action, version) {
        (Action::Add, None) => {}
        (Action::Delete | Action::Revoke, Some(v))
            if v.parse::<u32>().is_ok_and(|n| n.to_string() == v) => {}
        _ => {
            return Err(Denial(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Refresh the table and select the current row before continuing",
            )
            .into());
        }
    }
    if subject == operator || subject == billing::ISSUER {
        return Err(Denial(StatusCode::FORBIDDEN, "Select a regular customer account").into());
    }
    // Reject privileged targets before taking a conflicting lock on another
    // operator's account. Re-check under the lock in case a role changed.
    console_admin::require_regular_account(tx, subject).await?;
    sqlx::query("SELECT id FROM accounts WHERE id=$1 FOR UPDATE")
        .bind(subject)
        .fetch_one(&mut **tx)
        .await?;
    console_admin::require_regular_account(tx, subject).await?;
    if !row.write(tx, change.action, version).await? {
        return Err(Denial(
            StatusCode::CONFLICT,
            "Row already exists or changed. Refresh the table and review it again",
        )
        .into());
    }
    let (kind, before, after) = match change.action {
        Action::Add => ("console.database_row_added", &Value::Null, &change.values),
        Action::Delete => ("console.database_row_deleted", &change.values, &Value::Null),
        Action::Revoke => ("console.database_row_revoked", &change.values, &Value::Null),
    };
    db::event(
        tx,
        kind,
        subject,
        json!({"operator":operator,"table":table,"reason":reason,"before":before,"after":after}),
    )
    .await?;
    Ok(())
}

pub(super) async fn change(
    State(app): State<App>,
    headers: HeaderMap,
    Path(table): Path<String>,
    Json(change): Json<Change>,
) -> R<StatusCode> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = authorize(&mut tx, &headers, true).await?;
    // Roll back rejected edits before recording the failure. Never archive an
    // unvalidated table name, arbitrary payload or rejected free-text reason.
    use sqlx::Acquire;
    let mut edit = tx.begin().await?;
    let result = apply(&mut edit, operator, &table, &change).await;
    if result.is_ok() {
        edit.commit().await?;
    } else {
        edit.rollback().await?;
        let target = match table.as_str() {
            "pool_members" | "admission_limits" | "console_sessions" | "tokens" => table.as_str(),
            _ => "protected",
        };
        db::event(
            &mut tx,
            "console.database_change_rejected",
            operator,
            json!({"operator":operator,"table":target,"action":change.action}),
        )
        .await?;
    }
    commit(tx, expires).await?;
    result?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_are_typed_and_never_accept_bearer_material() {
        let mut values =
            json!({"management_id":Uuid::new_v4(),"account":Uuid::new_v4(),"scope":"consumer"});
        assert!(Row::parse("tokens", &values).is_ok());
        assert!(Row::parse("console_sessions", &values).is_ok());
        values["scope"] = json!("consumer_read");
        assert!(Row::parse("tokens", &values).is_ok());
        assert!(Row::parse("console_sessions", &values).is_err());
        for scope in ["admin", "audit", "enroll"] {
            values["scope"] = json!(scope);
            assert!(Row::parse("tokens", &values).is_err());
            assert!(Row::parse("console_sessions", &values).is_err());
        }
        values["scope"] = json!("consumer");
        values["digest"] = json!("unexpected");
        assert!(Row::parse("tokens", &values).is_err());
    }

    #[test]
    fn edits_require_exact_whitelisted_columns_and_bounds() {
        let a = Uuid::new_v4();
        let ok = json!({"tenant":a,"outstanding_tasks":"1000000","schedules":"1"});
        assert!(Row::parse("admission_limits", &ok).is_ok());
        assert!(Row::parse("wallets", &ok).is_err());
        for tasks in ["0001", "-1", "0", "1000001", "1.5"] {
            assert!(
                Row::parse(
                    "admission_limits",
                    &json!({"outstanding_tasks":tasks,"tenant":a,"schedules":"1"})
                )
                .is_err()
            );
        }
        let member = json!({"account":a,"pool":"night-1"});
        assert!(Row::parse("pool_members", &member).is_ok());
        assert!(
            Row::parse(
                "pool_members",
                &json!({"account":a,"pool":"night-1","admin":true})
            )
            .is_err()
        );
        assert!(Row::parse("pool_members", &json!({"account":a,"pool":"invalid name"})).is_err());
    }
}
