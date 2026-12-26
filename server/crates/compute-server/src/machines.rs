use crate::{
    App,
    account_capacity::ONLINE_WINDOW_SECONDS,
    api::{self, Denial, R},
    db,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use compute_protocol::clock::UtcInstant;
use compute_protocol::machines::{Machine, MachineName, MachinePage, MachineSearch};
use serde_json::json;
use uuid::Uuid;

const PAGE_SIZE: usize = 50;

fn unreadable(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub(crate) fn search_query(q: Option<&str>) -> R<Option<&str>> {
    if q.is_some_and(|q| q.chars().count() > 128 || q.chars().any(unreadable)) {
        return Err(Denial(
            StatusCode::BAD_REQUEST,
            "machine search must be 128 characters or fewer without control characters",
        )
        .into());
    }
    Ok(q.map(str::trim).filter(|q| !q.is_empty()))
}

pub(crate) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<MachineSearch>,
) -> R<Json<MachinePage>> {
    let (mut tx, owner) = api::web_consumer(&app, &headers, false).await?;
    let q = search_query(query.q.as_deref())?;
    if query.id.is_some() && (q.is_some() || query.after.is_some()) {
        return Err(Denial(StatusCode::BAD_REQUEST, "use a machine ID by itself").into());
    }
    if let Some(cursor) = query.after {
        let known: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM nodes WHERE owner_id=$1 AND id=$2)")
                .bind(owner)
                .bind(cursor)
                .fetch_one(&mut *tx.db)
                .await?;
        if !known {
            return Err(Denial(StatusCode::NOT_FOUND, "machine page is unavailable").into());
        }
    }
    let mut machines: Vec<_> = sqlx::query_as::<_, (Uuid, Option<String>, Option<UtcInstant>, bool, bool, bool)>(
        "SELECT id,label,last_seen,revoked,draining,
                NOT revoked AND COALESCE(last_seen>statement_timestamp()-make_interval(secs=>$4),false)
         FROM nodes WHERE owner_id=$1 AND ($2::uuid IS NULL OR id>$2)
          AND ($6::uuid IS NULL OR id=$6)
           AND ($3::text IS NULL OR strpos(lower(COALESCE(label,'')),lower($3))>0
                OR strpos(id::text,lower($3))>0)
         ORDER BY id LIMIT $5",
    )
    .bind(owner).bind(query.after).bind(q).bind(f64::from(ONLINE_WINDOW_SECONDS))
    .bind((PAGE_SIZE + 1) as i64).bind(query.id)
    .fetch_all(&mut *tx.db).await?
    .into_iter().map(|(id, label, last_seen, revoked, draining, online)| Machine {
        id, label, last_seen, online, revoked, draining,
    }).collect();
    let next_after = (machines.len() > PAGE_SIZE).then(|| machines[PAGE_SIZE - 1].id);
    machines.truncate(PAGE_SIZE);
    let can_rename = tx.can_manage;
    tx.commit().await?;
    Ok(Json(MachinePage {
        machines,
        next_after,
        can_rename,
    }))
}

pub(crate) async fn rename(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<MachineName>,
) -> R<Json<MachineNameResult>> {
    let (mut tx, owner) = api::web_consumer(&app, &headers, true).await?;
    let label = body.label.trim();
    if label.chars().count() > 64 || body.label.chars().any(unreadable) {
        return Err(Denial(
            StatusCode::UNPROCESSABLE_ENTITY,
            "use a machine name of 64 characters or fewer without control characters",
        )
        .into());
    }
    let label = (!label.is_empty()).then_some(label);
    let (previous, revoked): (Option<String>, bool) =
        sqlx::query_as("SELECT label,revoked FROM nodes WHERE id=$1 AND owner_id=$2 FOR UPDATE")
            .bind(id)
            .bind(owner)
            .fetch_optional(&mut *tx.db)
            .await?
            .ok_or(Denial(StatusCode::NOT_FOUND, "machine not found"))?;
    if revoked {
        return Err(Denial(
            StatusCode::CONFLICT,
            "revoked machines retain their last saved name",
        )
        .into());
    }
    if previous.as_deref() != label {
        sqlx::query("UPDATE nodes SET label=$3 WHERE id=$1 AND owner_id=$2")
            .bind(id)
            .bind(owner)
            .bind(label)
            .execute(&mut *tx.db)
            .await?;
        db::event(&mut tx.db, "node.name_updated", id, json!({
            "actor":owner, "previous_custom_name":previous.is_some(), "custom_name":label.is_some()
        })).await?;
    }
    tx.commit().await?;
    Ok(Json(MachineNameResult {
        label: label.map(str::to_owned),
    }))
}

#[derive(serde::Serialize)]
pub(crate) struct MachineNameResult {
    label: Option<String>,
}
