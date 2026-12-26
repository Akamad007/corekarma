//! Cash operations in Stripe test mode use a durable intent and ledger hold.
use crate::{
    App,
    api::{self, R},
    billing, db,
};
use anyhow::{Context, Result, ensure};
use axum::{Json, extract::State, http::HeaderMap};
use compute_protocol::clock::UtcInstant;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    operation: Uuid,
    cents: i64,
    order: Option<Uuid>,
}
pub(crate) async fn withdraw(
    State(a): State<App>,
    h: HeaderMap,
    Json(req): Json<Request>,
) -> R<Json<Value>> {
    let (tx, who) = api::user_tx(&a, &h, "consumer").await?;
    api::ensure_api(req.order.is_none(), "withdrawal has no purchase order")?;
    Ok(Json(queue(&a, tx, who, "transfer", req).await?))
}
pub(crate) async fn refund(
    State(a): State<App>,
    h: HeaderMap,
    Json(req): Json<Request>,
) -> R<Json<Value>> {
    let (tx, who) = api::user_tx(&a, &h, "consumer").await?;
    Ok(Json(queue(&a, tx, who, "refund", req).await?))
}
async fn queue(a: &App, mut tx: api::UserTx, who: Uuid, kind: &str, r: Request) -> Result<Value> {
    ensure!(
        a.payment.is_some() && (1..=100000).contains(&r.cents),
        "test payment unavailable or invalid amount"
    );
    let result = json!({"operation":r.operation,"mode":"test"});
    // Serialize contenders before reading mutable risk or eligibility. A hash
    // collision only serializes unrelated requests.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 1718))")
        .bind(r.operation.to_string())
        .execute(&mut *tx.db)
        .await?;
    if let Some((owner, saved_kind, cents, order)) =
        sqlx::query_as::<_, (Uuid, String, i64, Option<Uuid>)>(
            "SELECT account,kind,cents,order_id FROM payment_operations WHERE id=$1",
        )
        .bind(r.operation)
        .fetch_optional(&mut *tx.db)
        .await?
    {
        ensure!(
            owner == who
                && saved_kind == kind
                && cents == r.cents
                && order == r.order
                && (kind != "refund" || order.is_some()),
            "operation id reused"
        );
        tx.commit().await?;
        return Ok(result);
    }
    let related = if kind == "refund" {
        let order = r.order.context("purchase order required")?;
        let p=sqlx::query("SELECT payment_intent,cents FROM purchases WHERE customer=$1 AND id=$2 AND state='credited' FOR UPDATE").bind(who).bind(order).fetch_one(&mut *tx.db).await?;
        let intent: String = p.try_get("payment_intent")?;
        let used:i64=sqlx::query_scalar("SELECT COALESCE(sum(cents),0)::bigint FROM payment_operations WHERE related_id=$1 AND kind='refund' AND state<>'failed'").bind(&intent).fetch_one(&mut *tx.db).await?;
        ensure!(
            r.cents <= p.get::<i64, _>("cents") - used,
            "refund exceeds purchase"
        );
        intent
    } else {
        sqlx::query_scalar("SELECT stripe_id FROM connected_accounts WHERE owner_id=$1 AND transfers_enabled FOR SHARE").bind(who).fetch_one(&mut *tx.db).await?
    };
    ensure!(
        !payment_risk(&mut tx.db).await?,
        "operator reconciliation required"
    );
    sqlx::query(
        "INSERT INTO payment_operations(id,kind,account,cents,related_id,order_id)
        VALUES($1,$2,$3,$4,$5,$6)",
    )
    .bind(r.operation)
    .bind(kind)
    .bind(who)
    .bind(r.cents)
    .bind(&related)
    .bind(r.order)
    .execute(&mut *tx.db)
    .await?;
    let asset = if kind == "refund" {
        "purchased-usd"
    } else {
        "provider-payable-usd"
    };
    let n = sqlx::query(
        "UPDATE wallets SET held=held+$3 WHERE account=$1 AND asset=$2 AND balance-held>=$3",
    )
    .bind(who)
    .bind(asset)
    .bind(r.cents * billing::MICRO_USD_PER_CENT)
    .execute(&mut *tx.db)
    .await?;
    ensure!(n.rows_affected() == 1, "insufficient eligible balance");
    db::event(
        &mut tx.db,
        "payment.requested",
        r.operation,
        json!({"kind":kind}),
    )
    .await?;
    tx.commit().await?;
    Ok(result)
}

pub(crate) async fn pending_risk(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<bool> {
    let risk: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM payment_events WHERE blocks_cash(kind,state))",
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(risk)
}

// Payment admission and the first upstream submission must order against a
// concurrent risk writer. Compute dispatch already takes this gate with SKIP
// LOCKED. Here a rolled-back risk insert should allow the payment to proceed.
async fn payment_risk(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<bool> {
    sqlx::query("SELECT singleton FROM cash_authorization_gate WHERE singleton FOR SHARE")
        .fetch_one(&mut **tx)
        .await?;
    pending_risk(tx).await
}

pub(crate) async fn reconcile(a: &App) -> Result<()> {
    let Some(provider) = a.payment.as_ref() else {
        return Ok(());
    };
    // Persist the retry deadline before external calls. A rollback or process crash
    // leaves independent business operations eligible to run.
    let claim = sqlx::query_as::<_,(Uuid,i32)>("WITH item AS (SELECT id FROM payment_operations WHERE state IN ('requested','submitted') AND next_check<=clock_timestamp() ORDER BY next_check,created,id LIMIT 1 FOR UPDATE SKIP LOCKED) UPDATE payment_operations p SET tries=tries+1,next_check=clock_timestamp()+make_interval(secs=>LEAST(3600,15*(1 << LEAST(tries,8)))),state=CASE WHEN tries>=16 THEN 'requires_reconciliation' ELSE state END,review_reason=CASE WHEN tries>=16 THEN 'retry limit reached' ELSE NULL END FROM item WHERE p.id=item.id RETURNING p.id,p.tries").fetch_optional(&a.pg).await?;
    let Some((claimed, tries)) = claim else {
        return Ok(());
    };
    let mut tx = a.pg.begin().await?;
    let Some(r) = sqlx::query("SELECT * FROM payment_operations WHERE id=$1 AND tries=$2 AND state IN ('requested','submitted') FOR UPDATE").bind(claimed).bind(tries).fetch_optional(&mut *tx).await? else {return Ok(())};
    let id: Uuid = r.get("id");

    let external: Option<String> = r.get("external_id");
    let kind: String = r.get("kind");
    let related: String = r.get("related_id");
    let cents: i64 = r.get("cents");
    let owner: Uuid = r.get("account");
    if external.is_none() {
        let owner_active = sqlx::query_scalar::<_, bool>(
            "SELECT NOT disabled FROM accounts WHERE id=$1 FOR SHARE",
        )
        .bind(owner)
        .fetch_one(&mut *tx)
        .await?;
        let eligible = if kind == "transfer" {
            sqlx::query_scalar::<_, bool>(
                "SELECT transfers_enabled FROM connected_accounts
                WHERE owner_id=$1 AND stripe_id=$2 FOR SHARE",
            )
            .bind(owner)
            .bind(&related)
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or(false)
        } else {
            sqlx::query_scalar::<_, bool>(
                "SELECT state='credited' FROM purchases
                WHERE id=$1 AND customer=$2 AND payment_intent=$3 FOR SHARE",
            )
            .bind(r.get::<Option<Uuid>, _>("order_id"))
            .bind(owner)
            .bind(&related)
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or(false)
        };
        let young: bool =
            sqlx::query_scalar("SELECT $1::timestamptz + interval '23 hours' > clock_timestamp()")
                .bind(r.get::<UtcInstant, _>("created"))
                .fetch_one(&mut *tx)
                .await?;
        if !owner_active || !eligible || !young || payment_risk(&mut tx).await? {
            // An earlier response might have been lost. Keep the hold until
            // the upstream outcome is known.
            sqlx::query(
                "UPDATE payment_operations SET state='requires_reconciliation',
                review_reason='eligibility, risk or retry window changed' WHERE id=$1",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(());
        }
    }
    let v = if let Some(external) = &external {
        provider.operation_status(&kind, external).await?
    } else if kind == "refund" {
        provider.refund(id, &related, cents).await?
    } else {
        provider.transfer(id, &related, cents).await?
    };
    let ext = v["id"].as_str().context("external id missing")?;
    crate::payments::object_id(ext, if kind == "refund" { "re_" } else { "tr_" })?;
    ensure!(
        external.as_deref().is_none_or(|saved| saved == ext)
            && v["object"] == kind
            && v["livemode"] != true
            && v["amount"] == cents
            && v["currency"] == "usd",
        "financial object mismatch"
    );
    let state = if kind == "refund" {
        ensure!(v["payment_intent"] == related, "refund reference mismatch");
        match v["status"].as_str() {
            Some("succeeded") => "settled",
            Some("failed" | "canceled") => "failed",
            _ => "submitted",
        }
    } else {
        ensure!(v["destination"] == related, "transfer destination mismatch");
        if v["reversed"] == false && v["amount_reversed"] == 0 {
            "settled"
        } else {
            "requires_reconciliation"
        }
    };
    if matches!(state, "settled" | "failed") {
        let asset = if kind == "refund" {
            "purchased-usd"
        } else {
            "provider-payable-usd"
        };
        sqlx::query("UPDATE wallets SET held=held-$3 WHERE account=$1 AND asset=$2")
            .bind(owner)
            .bind(asset)
            .bind(cents * billing::MICRO_USD_PER_CENT)
            .execute(&mut *tx)
            .await?;
        if state == "settled" {
            billing::transfer(
                &mut tx,
                &format!("stripe/{kind}/{id}"),
                asset,
                owner,
                billing::ISSUER,
                cents * billing::MICRO_USD_PER_CENT,
            )
            .await?;
        }
    }
    sqlx::query("UPDATE payment_operations SET state=$2,external_id=$3,
        review_reason=CASE WHEN $2='requires_reconciliation' THEN 'transfer reversal requires review' END WHERE id=$1")
        .bind(id)
        .bind(state)
        .bind(ext)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
