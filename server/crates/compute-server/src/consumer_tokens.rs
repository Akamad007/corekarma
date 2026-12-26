use crate::{
    api::{Denial, Expiry, R, check_deadline},
    db,
};
use axum::http::StatusCode;
use compute_protocol::clock::UtcInstant;
use compute_protocol::domain::digest;
use rand::RngCore;
use serde_json::json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(crate) const ACTIVE_LIMIT: i64 = 8;
pub(crate) const READ_SCOPES: &[&str] = &["consumer", "consumer_read"];

#[derive(Clone, Copy, Default, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Access {
    #[default]
    Work,
    ReadOnly,
}

impl Access {
    pub(crate) fn scope(self) -> &'static str {
        match self {
            Self::Work => "consumer",
            Self::ReadOnly => "consumer_read",
        }
    }
}

pub(crate) enum Origin<'a> {
    PasswordSession {
        expires: UtcInstant,
    },
    Oidc {
        issuer: &'a str,
        subject: &'a str,
        expires: UtcInstant,
    },
}

pub(crate) struct IssuedToken {
    pub(crate) id: Uuid,
    pub(crate) secret: String,
    pub(crate) expires: UtcInstant,
}

/// All issuers, including the host CLI, serialize the quota check through commit.
/// Acquire a shared lock on the active account before calling this function.
pub(crate) async fn reserve_slot(
    tx: &mut Transaction<'_, Postgres>,
    account: Uuid,
) -> anyhow::Result<()> {
    // A separate statement after the lock sees tokens committed by the previous issuer.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text,8392391))")
        .bind(account)
        .execute(&mut **tx)
        .await?;
    let at_limit: bool = sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM active_client_tokens WHERE account=$1
             LIMIT 1 OFFSET $2
         )",
    )
    .bind(account)
    .bind(ACTIVE_LIMIT - 1)
    .fetch_one(&mut **tx)
    .await?;
    if at_limit {
        return Err(Denial(
            StatusCode::TOO_MANY_REQUESTS,
            "active consumer token limit reached",
        )
        .into());
    }
    Ok(())
}

// The caller supplies a transaction holding the account and the source grant locks.
pub(crate) async fn issue(
    mut tx: Transaction<'_, Postgres>,
    account: Uuid,
    origin: Origin<'_>,
    access: Access,
) -> R<IssuedToken> {
    let (authorization_expires, token_expires, issuer, subject) = match origin {
        Origin::PasswordSession { expires } => (expires, None, None, None),
        Origin::Oidc {
            issuer,
            subject,
            expires,
        } => (expires, Some(expires), Some(issuer), Some(subject)),
    };

    reserve_slot(&mut tx, account).await?;
    check_deadline(&mut tx, authorization_expires, Expiry::Credential).await?;
    let mut random = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut random);
    let secret = hex::encode(random);
    let (id, expires): (Uuid, UtcInstant) = sqlx::query_as(
        "INSERT INTO tokens(digest,account,scope,expires,password_generation,oidc_issuer,oidc_subject)
         SELECT $1,id,$6,LEAST($3,clock_timestamp()+interval '1 hour'),
                CASE WHEN $4::text IS NULL THEN password_generation END,$4,$5
         FROM accounts WHERE id=$2 AND NOT disabled RETURNING management_id,expires",
    )
    .bind(digest(secret.as_bytes()))
    .bind(account)
    .bind(token_expires)
    .bind(issuer)
    .bind(subject)
    .bind(access.scope())
    .fetch_one(&mut *tx)
    .await?;
    let (event, details) = match origin {
        Origin::PasswordSession { .. } => (
            "console.client_token_issued",
            json!({"token_id":id,"scope":access.scope()}),
        ),
        Origin::Oidc { .. } => (
            "oidc.exchanged",
            json!({"token_id":id,"expires":expires.timestamp()}),
        ),
    };
    db::event(&mut tx, event, account, details).await?;
    check_deadline(&mut tx, authorization_expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(IssuedToken {
        id,
        secret,
        expires,
    })
}
