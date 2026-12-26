//! Stripe test-mode boundary. A checkout redirect never updates a wallet.
use crate::{
    App,
    api::{self, R},
    billing, db,
};
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::HeaderMap,
    routing::{get, post},
};
use compute_protocol::clock::UtcInstant;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::Row;
use std::{path::Path, sync::Arc, time::Duration};
use uuid::Uuid;

#[async_trait]
pub trait PaymentProvider: Send + Sync {
    async fn checkout(&self, order: Uuid, cents: i64) -> Result<Value>;
    async fn checkout_status(&self, id: &str) -> Result<Value>;
    async fn connect_account(&self, owner: Uuid) -> Result<Value>;
    async fn onboarding_link(&self, account: &str) -> Result<Value>;
    async fn account_status(&self, account: &str) -> Result<Value>;
    async fn operation_status(&self, kind: &str, id: &str) -> Result<Value>;
    async fn refund(&self, id: Uuid, intent: &str, cents: i64) -> Result<Value>;
    async fn transfer(&self, id: Uuid, account: &str, cents: i64) -> Result<Value>;
    fn verify_webhook(&self, header: &str, body: &[u8]) -> Result<()>;
}
struct Stripe {
    client: reqwest::Client,
    key: String,
    webhook: String,
    return_url: String,
}
pub fn configured() -> Result<Option<Arc<dyn PaymentProvider>>> {
    let Some(path) = std::env::var_os("POOL_STRIPE_TEST_KEY_FILE") else {
        return Ok(None);
    };
    fn secret(p: &Path) -> Result<String> {
        Ok(crate::pki::read_private(p, 4096)?.trim().to_owned())
    }
    let key = secret(Path::new(&path))?;
    ensure!(key.starts_with("sk_test_"), "Stripe test secret required");
    let webhook = secret(Path::new(&std::env::var("POOL_STRIPE_WEBHOOK_FILE")?))?;
    ensure!(webhook.starts_with("whsec_"), "webhook secret required");
    let ret = std::env::var("POOL_STRIPE_RETURN_URL")?;
    let url = reqwest::Url::parse(&ret)?;
    ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "operator HTTPS return URL required"
    );
    Ok(Some(Arc::new(Stripe {
        key,
        webhook,
        return_url: ret,
        client: reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(12))
            .build()?,
    })))
}
pub(crate) fn object_id(id: &str, prefix: &str) -> Result<()> {
    ensure!(
        id.starts_with(prefix)
            && id.len() > prefix.len()
            && id.len() <= 255
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "invalid Stripe resource identifier"
    );
    Ok(())
}
const MAX_STRIPE_RESPONSE: usize = 256 * 1024;

async fn stripe_response(path: &str, response: reqwest::Response) -> Result<Value> {
    let value: Value = crate::http_body::bounded_json(response, MAX_STRIPE_RESPONSE).await?;
    let resource = path.strip_prefix("checkout/").unwrap_or(path);
    let (collection, id) = resource
        .split_once('/')
        .map_or((resource, None), |(collection, id)| (collection, Some(id)));
    let object = match collection {
        "sessions" => "checkout.session",
        "accounts" => "account",
        "account_links" => "account_link",
        "refunds" => "refund",
        "transfers" => "transfer",
        _ => anyhow::bail!("unknown Stripe resource"),
    };
    ensure!(
        value["object"].as_str() == Some(object),
        "unexpected Stripe resource"
    );
    if let Some(id) = id {
        ensure!(
            value["id"].as_str() == Some(id),
            "Stripe resource identifier mismatch"
        );
    }
    match value.get("livemode") {
        Some(flag) => ensure!(flag.as_bool() == Some(false), "test resource required"),
        None => ensure!(
            !matches!(object, "checkout.session" | "transfer"),
            "Stripe mode missing"
        ),
    }
    Ok(value)
}

impl Stripe {
    async fn send(
        &self,
        path: &str,
        key: Option<String>,
        form: Option<&[(&str, String)]>,
    ) -> Result<Value> {
        let url = format!("https://api.stripe.com/v1/{path}");
        let mut req = if let Some(f) = form {
            self.client.post(url).form(f)
        } else {
            self.client.get(url)
        };
        req = req
            .bearer_auth(&self.key)
            .header("Stripe-Version", "2024-06-20");
        if let Some(k) = key {
            req = req.header("Idempotency-Key", k)
        }
        let response = req.send().await?;
        ensure!(
            response.status().is_success(),
            "Stripe operation pending reconciliation"
        );
        stripe_response(path, response).await
    }
}
#[async_trait]
impl PaymentProvider for Stripe {
    async fn checkout(&self, order: Uuid, cents: i64) -> Result<Value> {
        self.send(
            "checkout/sessions",
            Some(format!("checkout-{order}")),
            Some(&[
                ("mode", "payment".into()),
                ("success_url", self.return_url.clone()),
                ("cancel_url", self.return_url.clone()),
                ("client_reference_id", order.to_string()),
                ("metadata[order]", order.to_string()),
                ("payment_method_types[0]", "card".into()),
                ("line_items[0][quantity]", "1".into()),
                ("line_items[0][price_data][currency]", "usd".into()),
                ("line_items[0][price_data][unit_amount]", cents.to_string()),
                (
                    "line_items[0][price_data][product_data][name]",
                    "Compute Pool test balance".into(),
                ),
            ]),
        )
        .await
    }
    async fn checkout_status(&self, id: &str) -> Result<Value> {
        object_id(id, "cs_test_")?;
        self.send(&format!("checkout/sessions/{id}"), None, None)
            .await
    }
    async fn connect_account(&self, owner: Uuid) -> Result<Value> {
        self.send(
            "accounts",
            Some(format!("connect-{owner}")),
            Some(&[
                ("type", "express".into()),
                ("capabilities[transfers][requested]", "true".into()),
                ("metadata[pool_owner]", owner.to_string()),
            ]),
        )
        .await
    }
    async fn onboarding_link(&self, account: &str) -> Result<Value> {
        object_id(account, "acct_")?;
        self.send(
            "account_links",
            None,
            Some(&[
                ("account", account.into()),
                ("type", "account_onboarding".into()),
                ("refresh_url", self.return_url.clone()),
                ("return_url", self.return_url.clone()),
            ]),
        )
        .await
    }
    async fn account_status(&self, id: &str) -> Result<Value> {
        object_id(id, "acct_")?;
        self.send(&format!("accounts/{id}"), None, None).await
    }
    async fn operation_status(&self, kind: &str, id: &str) -> Result<Value> {
        let coll = if kind == "refund" {
            object_id(id, "re_")?;
            "refunds"
        } else {
            object_id(id, "tr_")?;
            "transfers"
        };
        self.send(&format!("{coll}/{id}"), None, None).await
    }
    async fn refund(&self, id: Uuid, intent: &str, cents: i64) -> Result<Value> {
        object_id(intent, "pi_")?;
        self.send(
            "refunds",
            Some(format!("refund-{id}")),
            Some(&[
                ("payment_intent", intent.into()),
                ("amount", cents.to_string()),
            ]),
        )
        .await
    }
    async fn transfer(&self, id: Uuid, account: &str, cents: i64) -> Result<Value> {
        object_id(account, "acct_")?;
        self.send(
            "transfers",
            Some(format!("transfer-{id}")),
            Some(&[
                ("destination", account.into()),
                ("currency", "usd".into()),
                ("amount", cents.to_string()),
            ]),
        )
        .await
    }
    fn verify_webhook(&self, header: &str, body: &[u8]) -> Result<()> {
        authenticate(&self.webhook, header, body, UtcInstant::now().timestamp())
    }
}
fn authenticate(secret: &str, header: &str, body: &[u8], now: i64) -> Result<()> {
    let fields: Vec<_> = header
        .split(',')
        .filter_map(|v| v.split_once('='))
        .collect();
    let times: Vec<_> = fields.iter().filter(|(k, _)| *k == "t").collect();
    ensure!(times.len() == 1, "ambiguous timestamp");
    let raw = times[0].1;
    let timestamp: i64 = raw.parse()?;
    ensure!(now.abs_diff(timestamp) <= 300, "webhook outside tolerance");
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())?;
    mac.update(raw.as_bytes());
    mac.update(b".");
    mac.update(body);
    ensure!(
        fields
            .iter()
            .filter(|(k, _)| *k == "v1")
            .filter_map(|(_, v)| hex::decode(v).ok())
            .any(|v| mac.clone().verify_slice(&v).is_ok()),
        "invalid webhook signature"
    );
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Purchase {
    id: Uuid,
    cents: i64,
}
pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/v1/payments/settings", get(settings))
        .route("/v1/payments/checkout", post(checkout))
        .route("/v1/payments/orders", get(recent_orders))
        .route("/v1/payments/orders/{id}", get(order_status))
        .route("/v1/payments/operations/{id}", get(operation_status))
        .route(
            "/v1/payments/refund",
            post(crate::payment_operations::refund),
        )
        .route(
            "/v1/payments/withdraw",
            post(crate::payment_operations::withdraw),
        )
        .route("/v1/payments/onboard", post(onboard))
        .route("/v1/payments/webhook", post(webhook))
        .layer(DefaultBodyLimit::max(128 * 1024))
}
async fn settings(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let (tx, account) = api::web_consumer(&a, &h, false).await?;
    let can_purchase = tx.can_manage && a.payment.is_some();
    tx.commit().await?;
    Ok(Json(
        json!({"enabled":a.payment.is_some(),"mode":"test","account":account,"can_purchase":can_purchase}),
    ))
}

async fn recent_orders(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let (mut tx, owner) = api::web_consumer(&a, &h, false).await?;
    let rows = read_orders(&mut tx.db, owner, None).await?;
    tx.commit().await?;
    Ok(Json(json!({"orders":rows})))
}

async fn order_status(
    State(a): State<App>,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
) -> R<Json<Value>> {
    let (mut tx, owner) = api::web_consumer(&a, &h, false).await?;
    let row = read_orders(&mut tx.db, owner, Some(id))
        .await?
        .pop()
        .ok_or(sqlx::Error::RowNotFound)?;
    tx.commit().await?;
    Ok(Json(row))
}

async fn read_orders(
    tx: &mut sqlx::PgConnection,
    owner: Uuid,
    id: Option<Uuid>,
) -> Result<Vec<Value>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT jsonb_build_object('order',id,'cents',cents,'mode','test',
          'started_at',checkout_started,'state',
          CASE WHEN state='pending' AND session IS NULL AND (checkout_started IS NULL OR
          checkout_started + interval '23 hours' <= statement_timestamp())
          THEN 'requires_reconciliation' ELSE state END)
          FROM purchases WHERE customer=$1 AND ($2::uuid IS NULL OR id=$2)
          ORDER BY checkout_started DESC NULLS LAST,id DESC LIMIT 25",
    )
    .bind(owner)
    .bind(id)
    .fetch_all(tx)
    .await
}

async fn operation_status(
    State(a): State<App>,
    h: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<Uuid>,
) -> R<Json<Value>> {
    let (mut tx, owner) = api::consumer_read_tx(&a, &h).await?;
    let row:Value=sqlx::query_scalar("SELECT jsonb_build_object('operation',id,'kind',kind,'order',order_id,
        'cents',cents,'mode','test','state',state,'tries',tries,'created',created,'next_check',
        CASE WHEN state IN ('requested','submitted') THEN next_check END,'review_reason',review_reason)
        FROM payment_operations WHERE id=$1 AND account=$2")
        .bind(id).bind(owner).fetch_one(&mut *tx.db).await?;
    tx.commit().await?;
    Ok(Json(row))
}

async fn checkout(State(a): State<App>, h: HeaderMap, Json(p): Json<Purchase>) -> R<Json<Value>> {
    let (mut tx, tenant) = api::web_consumer(&a, &h, true).await?;
    api::ensure_api((100..=100000).contains(&p.cents), "purchase bounds")?;
    let provider = a.payment.as_ref().context("test payments disabled")?;
    let (state, session, retryable) = sqlx::query_as::<_, (String, Option<String>, bool)>(
        "INSERT INTO purchases(id,customer,cents,checkout_started) VALUES($1,$2,$3,clock_timestamp())
         ON CONFLICT(id) DO UPDATE SET id=purchases.id
         WHERE purchases.customer=excluded.customer AND purchases.cents=excluded.cents
         RETURNING state,session,COALESCE(checkout_started + interval '23 hours' > clock_timestamp(), false)"
    ).bind(p.id).bind(tenant).bind(p.cents).fetch_one(&mut *tx.db).await?;
    api::ensure_api(state == "pending", "order already processed")?;
    tx.commit().await?;
    let v = if let Some(known) = session {
        let v = provider.checkout_status(&known).await?;
        api::ensure_api(v["id"] == known, "checkout session mismatch")?;
        v
    } else {
        api::ensure_api(retryable, "checkout requires reconciliation")?;
        provider.checkout(p.id, p.cents).await?
    };
    let id = v["id"].as_str().context("missing session")?;
    object_id(id, "cs_test_")?;
    verify_checkout(&v, p.id, p.cents)?;
    // A webhook may have settled the order, or another request may already
    // have bound a different session while Stripe was responding.
    let (mut tx, current) = api::web_consumer(&a, &h, true).await?;
    let bound = sqlx::query(
        "UPDATE purchases SET session=$1, state=CASE WHEN $4 THEN 'expired' ELSE state END
        WHERE id=$2 AND customer=$3 AND state='pending' AND (session IS NULL OR session=$1)",
    )
    .bind(id)
    .bind(p.id)
    .bind(current)
    .bind(v["status"] == "expired" && v["payment_status"] == "unpaid")
    .execute(&mut *tx.db)
    .await?;
    api::ensure_api(bound.rows_affected() == 1, "checkout no longer available")?;
    tx.commit().await?;
    api::ensure_api(
        v["status"] == "open" && v["payment_status"] == "unpaid",
        "checkout is closed",
    )?;
    let url = hosted_url(&v, "checkout.stripe.com")?;
    Ok(Json(json!({"order":p.id,"url":url,"mode":"test"})))
}

fn verify_checkout(v: &Value, order: Uuid, cents: i64) -> Result<()> {
    let reference = order.to_string();
    ensure!(
        v["object"] == "checkout.session"
            && v["mode"] == "payment"
            && v["livemode"] == false
            && v["client_reference_id"] == reference
            && v["metadata"]["order"] == reference
            && v["currency"] == "usd"
            && v["amount_total"] == cents,
        "checkout terms mismatch"
    );
    Ok(())
}

fn hosted_url<'a>(v: &'a Value, host: &str) -> Result<&'a str> {
    let raw = v["url"].as_str().context("provider link missing")?;
    let url = reqwest::Url::parse(raw)?;
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some(host)
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none(),
        "unexpected provider link"
    );
    Ok(raw)
}

async fn onboard(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let (mut tx, owner) = api::user_tx(&a, &h, "consumer").await?;
    let provider = a.payment.as_ref().context("test payments disabled")?;
    let existing: Option<String> =
        sqlx::query_scalar("SELECT stripe_id FROM connected_accounts WHERE owner_id=$1")
            .bind(owner)
            .fetch_optional(&mut *tx.db)
            .await?;
    let id = if let Some(id) = existing {
        tx.commit().await?;
        id
    } else {
        let retryable: bool = sqlx::query_scalar(
            "INSERT INTO onboarding_intents(owner_id) VALUES($1)
             ON CONFLICT(owner_id) DO UPDATE SET owner_id=excluded.owner_id
             RETURNING started + interval '23 hours' > clock_timestamp()",
        )
        .bind(owner)
        .fetch_one(&mut *tx.db)
        .await?;
        tx.commit().await?;
        api::ensure_api(retryable, "onboarding requires reconciliation")?;
        let account = provider.connect_account(owner).await?;
        let id = account["id"].as_str().context("missing account")?;
        object_id(id, "acct_")?;
        api::ensure_api(
            account["object"] == "account"
                && account["metadata"]["pool_owner"] == owner.to_string(),
            "connected account owner mismatch",
        )?;
        let (mut tx, current) = api::user_tx(&a, &h, "consumer").await?;
        sqlx::query(
            "INSERT INTO connected_accounts(owner_id,stripe_id) VALUES($1,$2)
            ON CONFLICT(owner_id) DO NOTHING",
        )
        .bind(current)
        .bind(id)
        .execute(&mut *tx.db)
        .await?;
        let saved: String = sqlx::query_scalar(
            "SELECT stripe_id FROM connected_accounts WHERE owner_id=$1 FOR SHARE",
        )
        .bind(current)
        .fetch_one(&mut *tx.db)
        .await?;
        api::ensure_api(saved == id, "connected account mapping changed")?;
        tx.commit().await?;
        saved
    };
    let link = provider.onboarding_link(&id).await?;
    let url = hosted_url(&link, "connect.stripe.com")?;
    let (mut tx, current) = api::user_tx(&a, &h, "consumer").await?;
    sqlx::query("SELECT 1 FROM connected_accounts WHERE owner_id=$1 AND stripe_id=$2 FOR SHARE")
        .bind(current)
        .bind(id)
        .fetch_one(&mut *tx.db)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"url":url,"mode":"test"})))
}
async fn webhook(State(a): State<App>, h: HeaderMap, b: Bytes) -> R<Json<Value>> {
    let provider = a.payment.as_ref().context("test payments disabled")?;
    provider.verify_webhook(
        api::single_header(&h, "stripe-signature").context("one signature header required")?,
        &b,
    )?;
    let v: Value = serde_json::from_slice(&b)?;
    api::ensure_api(v["livemode"] == false, "test event required")?;
    let id = v["id"].as_str().context("missing event")?;
    object_id(id, "evt_")?;
    let kind = v["type"].as_str().context("event type")?;
    let obj = v["data"]["object"]["id"].as_str().context("object id")?;
    api::ensure_api(kind.len() < 128 && obj.len() < 256, "event bounds")?;
    let saved = sqlx::query(
        "INSERT INTO payment_events(id,kind,object_id,digest) VALUES($1,$2,$3,$4)
        ON CONFLICT (id) DO NOTHING",
    )
    .bind(id)
    .bind(kind)
    .bind(obj)
    .bind(compute_protocol::domain::digest(&b))
    .execute(&a.pg)
    .await?;
    if saved.rows_affected() == 0 {
        let matches: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM payment_events WHERE id=$1 AND kind=$2 AND object_id=$3)",
        )
        .bind(id)
        .bind(kind)
        .bind(obj)
        .fetch_one(&a.pg)
        .await?;
        api::ensure_api(matches, "event identity mismatch")?;
    }
    Ok(Json(json!({"received":true})))
}
pub(crate) async fn reconcile(a: &App) -> Result<()> {
    let Some(provider) = a.payment.as_ref() else {
        return Ok(());
    };
    // Persist the retry deadline before external calls. A rollback or process crash
    // leaves independent business operations eligible to run.
    let claim = sqlx::query_as::<_,(String,i32)>("WITH item AS (SELECT id FROM payment_events WHERE state='received' AND next_check<=clock_timestamp() ORDER BY next_check,received,id LIMIT 1 FOR UPDATE SKIP LOCKED) UPDATE payment_events p SET tries=tries+1,next_check=clock_timestamp()+make_interval(secs=>LEAST(3600,15*(1 << LEAST(tries,8)))),state=CASE WHEN tries>=16 THEN 'requires_reconciliation' ELSE state END,review_reason=CASE WHEN tries>=16 THEN 'retry limit reached' ELSE NULL END FROM item WHERE p.id=item.id RETURNING p.id,p.tries").fetch_optional(&a.pg).await?;
    let Some((claimed, tries)) = claim else {
        return Ok(());
    };
    let mut tx = a.pg.begin().await?;
    let Some(r) = sqlx::query(
        "SELECT *,blocks_cash(kind,state) AS cash_risk FROM payment_events
         WHERE id=$1 AND tries=$2 AND state='received' FOR UPDATE",
    )
    .bind(claimed)
    .bind(tries)
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(());
    };
    let kind: String = r.get("kind");
    let object: String = r.get("object_id");
    let state = match kind.as_str() {
        "checkout.session.completed"
        | "checkout.session.async_payment_succeeded"
        | "checkout.session.expired" => {
            let v = provider.checkout_status(&object).await?;
            let order: Uuid = v["client_reference_id"]
                .as_str()
                .context("order reference")?
                .parse()?;
            let p = sqlx::query("SELECT * FROM purchases WHERE id=$1 FOR UPDATE")
                .bind(order)
                .fetch_one(&mut *tx)
                .await?;
            let cents: i64 = p.get("cents");
            let customer = p.get("customer");
            verify_checkout(&v, order, cents)?;
            ensure!(
                v["id"] == object
                    && p.get::<Option<String>, _>("session")
                        .as_ref()
                        .is_none_or(|s| s == &object),
                "checkout reconciliation mismatch"
            );
            if v["payment_status"] == "paid" {
                let intent = v["payment_intent"].as_str().context("payment intent")?;
                object_id(intent, "pi_")?;
                ensure!(
                    v["status"] == "complete"
                        && p.get::<Option<String>, _>("payment_intent")
                            .as_deref()
                            .is_none_or(|stored| stored == intent),
                    "payment intent mismatch"
                );
                if p.get::<String, _>("state") == "pending" {
                    billing::transfer(
                        &mut tx,
                        &format!("purchase/{order}"),
                        "purchased-usd",
                        billing::ISSUER,
                        customer,
                        cents * billing::MICRO_USD_PER_CENT,
                    )
                    .await?;
                    sqlx::query("UPDATE purchases SET session=$1,payment_intent=$2,state='credited' WHERE id=$3").bind(&object).bind(intent).bind(order).execute(&mut *tx).await?;
                    db::event(&mut tx, "purchase.verified", order, json!({"cents":cents})).await?;
                } else {
                    ensure!(
                        p.get::<String, _>("state") == "credited",
                        "order requires reconciliation"
                    );
                }
            } else if v["status"] == "expired" && v["payment_status"] == "unpaid" {
                ensure!(
                    matches!(p.get::<String, _>("state").as_str(), "pending" | "expired"),
                    "expired session conflicts with local order"
                );
                sqlx::query("UPDATE purchases SET session=$1,state='expired' WHERE id=$2")
                    .bind(&object)
                    .bind(order)
                    .execute(&mut *tx)
                    .await?;
            }
            "processed"
        }
        "account.updated" => {
            // Order current-state reads for this account. Locking only the
            // event lets two workers apply their provider replies in reverse.
            // A notification can arrive before onboarding commits the mapping.
            // In that case keep the event eligible for the normal bounded retry.
            sqlx::query("SELECT owner_id FROM connected_accounts WHERE stripe_id=$1 FOR UPDATE")
                .bind(&object)
                .fetch_one(&mut *tx)
                .await?;
            let v = provider.account_status(&object).await?;
            ensure!(
                v["id"] == object && v["object"] == "account",
                "connected account mismatch"
            );
            sqlx::query(
                "UPDATE connected_accounts SET transfers_enabled=$1 AND NOT EXISTS (
                    SELECT FROM payment_events WHERE kind='account.updated' AND object_id=$2
                    AND id<>$3 AND state IN ('received','requires_reconciliation')
                ) WHERE stripe_id=$2",
            )
            .bind(v["capabilities"]["transfers"] == "active" && v["payouts_enabled"] == true)
            .bind(object)
            .bind(r.get::<String, _>("id"))
            .execute(&mut *tx)
            .await?;
            "processed"
        }
        _ if r.get::<bool, _>("cash_risk") => "requires_reconciliation",
        _ => "observed",
    };
    sqlx::query("UPDATE payment_events SET state=$1 WHERE id=$2")
        .bind(state)
        .bind(r.get::<String, _>("id"))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn responses_bind_resource_identity_mode_and_stream_size() -> Result<()> {
        fn reply(body: String) -> reqwest::Response {
            axum::http::Response::new(reqwest::Body::from(body)).into()
        }
        let mut account = json!({"object":"account", "id":"acct_test"});
        assert!(
            stripe_response("accounts/acct_test", reply(account.to_string()))
                .await
                .is_ok()
        );
        assert!(
            stripe_response("accounts/acct_other", reply(account.to_string()))
                .await
                .is_err()
        );
        assert!(
            stripe_response("refunds", reply(account.to_string()))
                .await
                .is_err()
        );
        for flag in [Value::Null, json!(true), json!("false"), json!(0)] {
            account["livemode"] = flag;
            assert!(
                stripe_response("accounts", reply(account.to_string()))
                    .await
                    .is_err()
            );
        }
        for (route, kind) in [
            ("checkout/sessions", "checkout.session"),
            ("transfers", "transfer"),
        ] {
            let mut obj = json!({"object":kind});
            assert!(
                stripe_response(route, reply(obj.to_string()))
                    .await
                    .is_err()
            );
            obj["livemode"] = json!(false);
            assert!(stripe_response(route, reply(obj.to_string())).await.is_ok());
        }

        let first = br#"{"object":"account","padding":""#;
        let chunks = [
            Bytes::from_static(first),
            Bytes::from(vec![b' '; MAX_STRIPE_RESPONSE]),
            Bytes::from_static(br#""}"#),
        ];
        let body = reqwest::Body::wrap_stream(futures_util::stream::iter(
            chunks.map(Ok::<_, std::io::Error>),
        ));
        let response: reqwest::Response = axum::http::Response::new(body).into();
        assert!(response.content_length().is_none());
        let error = stripe_response("accounts", response).await.unwrap_err();
        assert!(error.to_string().contains("too large"));
        Ok(())
    }

    #[test]
    fn rejects_forged_and_expired() {
        let body = b"event";
        let mut mac = Hmac::<Sha256>::new_from_slice(b"secret").unwrap();
        mac.update(b"100.event");
        let hdr = format!("t=100,v1={}", hex::encode(mac.finalize().into_bytes()));
        assert!(authenticate("secret", &hdr, body, 100).is_ok());
        assert!(authenticate("secret", &hdr, b"edited", 100).is_err());
        assert!(authenticate("secret", &hdr, body, 401).is_err());
        assert!(authenticate("secret", &format!("{hdr},t=100"), body, 100).is_err());
    }
}

#[cfg(test)]
#[path = "payment_qualification.rs"]
mod qualification;
#[cfg(test)]
pub(crate) use qualification::Provider as TestPaymentProvider;
