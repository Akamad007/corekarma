use crate::{
    App,
    api::{Denial, R},
    db,
};
use axum::http::StatusCode;
use compute_protocol::{
    crypto::{Envelope, verify},
    domain::Template,
};
use serde_json::json;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(crate) fn verify_review(app: &App, envelope: &Envelope) -> R<Template> {
    let review: Template = verify(&app.publisher, "catalog", envelope).map_err(|_| {
        Denial(
            StatusCode::UNPROCESSABLE_ENTITY,
            "trusted publisher signature required",
        )
    })?;
    review
        .validate()
        .map_err(|_| Denial(StatusCode::UNPROCESSABLE_ENTITY, "invalid workload review"))?;
    if review.version > i32::MAX as u32 {
        return Err(Denial(StatusCode::UNPROCESSABLE_ENTITY, "version out of range").into());
    }
    Ok(review)
}

pub(crate) async fn publish(
    app: &App,
    tx: &mut Transaction<'_, Postgres>,
    operator: Uuid,
    envelope: Envelope,
) -> R<()> {
    let review = verify_review(app, &envelope)?;
    sqlx::query("INSERT INTO catalog(name,version,review) VALUES($1,$2,$3)")
        .bind(review.kind.id())
        .bind(i32::try_from(review.version)?)
        .bind(serde_json::to_value(envelope)?)
        .execute(&mut **tx)
        .await?;
    db::event(
        tx,
        "catalog.published",
        operator,
        serde_json::to_value(review)?,
    )
    .await?;
    Ok(())
}

pub(crate) async fn revoke(
    tx: &mut Transaction<'_, Postgres>,
    operator: Uuid,
    name: &str,
    version: i32,
) -> R<u64> {
    let changed =
        sqlx::query("UPDATE catalog SET revoked=true WHERE name=$1 AND version=$2 AND NOT revoked")
            .bind(name)
            .bind(version)
            .execute(&mut **tx)
            .await?
            .rows_affected();
    if changed != 0 {
        db::event(
            tx,
            "catalog.revoked",
            operator,
            json!({"template":name,"version":version}),
        )
        .await?;
    }
    Ok(changed)
}
