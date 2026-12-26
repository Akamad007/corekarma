//! Self-service browser access. Only a current password sign-in can manage sessions.
use crate::{
    App,
    api::{self, Denial, Expiry, R},
    console, db,
};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use compute_protocol::clock::UtcInstant;
use serde_json::{Value, json};
use uuid::Uuid;

struct Access {
    account: Uuid,
    scope: String,
    current: Uuid,
    expires: UtcInstant,
}

async fn authorize(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    h: &HeaderMap,
    mutation: bool,
) -> R<Access> {
    console::browser_request(h, mutation)?;
    let unauthorized = || Denial(StatusCode::UNAUTHORIZED, "sign-in required");
    let key = console::session_key(h)?.ok_or_else(unauthorized)?;
    console::require_session_view(h)?;
    if mutation {
        // Serialize opposing revocations before locking either session. Recheck
        // the caller after waiting in case another session just signed it out.
        sqlx::query(
            "SELECT a.id FROM accounts a JOIN console_sessions s ON s.password_account=a.id
             WHERE s.digest=$1 AND NOT a.disabled FOR UPDATE OF a",
        )
        .bind(&key)
        .execute(&mut **tx)
        .await?;
    }
    let (account, scope, expires) = console::active_session(tx, &key)
        .await?
        .ok_or_else(unauthorized)?;
    let current = sqlx::query_scalar(
        "SELECT management_id FROM console_sessions WHERE digest=$1 AND password_account=$2",
    )
    .bind(&key)
    .bind(account)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Denial(StatusCode::FORBIDDEN, "password sign-in required"))?;
    Ok(Access {
        account,
        scope,
        current,
        expires,
    })
}

pub(super) async fn list(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let mut tx = a.pg.begin().await?;
    let caller = authorize(&mut tx, &h, false).await?;
    // The session creation cap applies per sign-in credential. Exclude stale
    // bearer sessions using the same account checks as the client inventory.
    let sessions: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'id',s.management_id, 'current',s.management_id=$3,
            'method',CASE WHEN s.password_account IS NOT NULL THEN 'password' ELSE 'client_token' END,
            'issued_at',s.issued_at,'expires',LEAST(s.expires,t.expires))
         FROM console_sessions s
         LEFT JOIN tokens t ON t.digest=s.credential AND t.account=s.account AND t.scope=s.scope
         WHERE s.account=$1 AND s.scope=$2 AND s.expires>statement_timestamp()
           AND (s.password_account=$1 OR EXISTS (
             SELECT FROM active_client_tokens c WHERE c.account=$1 AND c.id=t.management_id))
         ORDER BY (s.management_id=$3) DESC, s.issued_at DESC NULLS LAST, s.management_id",
    )
    .bind(caller.account)
    .bind(caller.scope)
    .bind(caller.current)
    .fetch_all(&mut *tx)
    .await?;
    api::check_deadline(&mut tx, caller.expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({"sessions":sessions})))
}

pub(super) async fn revoke(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> R<StatusCode> {
    let mut tx = a.pg.begin().await?;
    let caller = authorize(&mut tx, &h, true).await?;
    if id == caller.current {
        return Err(Denial(
            StatusCode::UNPROCESSABLE_ENTITY,
            "use sign out for this session",
        )
        .into());
    }
    let method: Option<String> = sqlx::query_scalar(
        "DELETE FROM console_sessions
         WHERE account=$1 AND scope=$2 AND management_id=$3 AND expires>statement_timestamp()
         RETURNING CASE WHEN password_account IS NOT NULL THEN 'password' ELSE 'client_token' END",
    )
    .bind(caller.account)
    .bind(&caller.scope)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(method) = method {
        db::event(
            &mut tx,
            "console.browser_session_revoked",
            caller.account,
            json!({"session_id":id,"scope":caller.scope,"method":method}),
        )
        .await?;
    }
    api::check_deadline(&mut tx, caller.expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
