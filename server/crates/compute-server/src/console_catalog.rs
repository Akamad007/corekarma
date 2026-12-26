use crate::{
    App,
    api::{self, Denial, Expiry, R},
    catalog,
    console_admin::admin_session,
    db,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use compute_protocol::{
    crypto::Envelope,
    domain::{Template, name_ok},
};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const REVIEW_LIMIT: usize = 16 * 1024;
const PAGE_SIZE: usize = 50;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CatalogPage {
    after: Option<String>,
    version: Option<i32>,
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(page): Query<CatalogPage>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, false).await?;
    let (after, version) = match (page.after, page.version) {
        (None, None) => (String::new(), 0),
        (Some(name), Some(version)) if name_ok(&name) && version > 0 => (name, version),
        _ => return Err(Denial(StatusCode::BAD_REQUEST, "invalid catalog cursor").into()),
    };
    let mut rows = sqlx::query_as::<_, (String, i32, bool, sqlx::types::Json<Envelope>)>(
        "SELECT name,version,revoked,review FROM catalog
         WHERE (name,version)>($1,$2) ORDER BY name,version LIMIT $3",
    )
    .bind(after)
    .bind(version)
    .bind(PAGE_SIZE as i64 + 1)
    .fetch_all(&mut *tx)
    .await?;
    let next = (rows.len() > PAGE_SIZE).then(|| {
        let (name, version, ..) = &rows[PAGE_SIZE - 1];
        json!({"after":name,"version":version})
    });
    rows.truncate(PAGE_SIZE);
    let records: Vec<Value> = rows
        .into_iter()
        .map(|(name, version, revoked, sqlx::types::Json(envelope))| {
            let review = serde_json::from_str::<Template>(&envelope.payload).ok();
            let trusted = catalog::verify_review(&app, &envelope).is_ok_and(|review| {
                review.kind.id() == name && review.version == version as u32
            });
            json!({"name":name,"version":version,"revoked":revoked,"trusted":trusted,"review":review})
        })
        .collect();
    db::event(
        &mut tx,
        "console.admin_viewed",
        operator,
        json!({"kind":"catalog"}),
    )
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({"records":records,"next":next})))
}

pub(super) async fn preview(
    State(app): State<App>,
    headers: HeaderMap,
    Json(envelope): Json<Envelope>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    let review = catalog::verify_review(&app, &envelope)?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM catalog WHERE name=$1 AND version=$2)")
            .bind(review.kind.id())
            .bind(i32::try_from(review.version)?)
            .fetch_one(&mut *tx)
            .await?;
    db::event(
        &mut tx,
        "catalog.review_verified",
        operator,
        json!({"template":review.kind.id(),"version":review.version,"image":review.image}),
    )
    .await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"review":review,"publisher_key":envelope.kid,"exists":exists}),
    ))
}

pub(super) async fn publish(
    State(app): State<App>,
    headers: HeaderMap,
    Json(envelope): Json<Envelope>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    catalog::publish(&app, &mut tx, operator, envelope).await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({"published":true})))
}

pub(super) async fn revoke(
    State(app): State<App>,
    headers: HeaderMap,
    Path((name, version)): Path<(String, i32)>,
) -> R<Json<Value>> {
    let mut tx = app.pg.begin().await?;
    let (operator, expires) = admin_session(&mut tx, &headers, true).await?;
    api::ensure_api(name_ok(&name) && version > 0, "invalid workload identifier")?;
    let count = catalog::revoke(&mut tx, operator, &name, version).await?;
    api::check_deadline(&mut tx, expires, Expiry::Credential).await?;
    tx.commit().await?;
    Ok(Json(json!({"count":count})))
}
