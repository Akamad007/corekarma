//! Payment boundary tests with an in-process provider and real PostgreSQL.
use super::*;
use crate::payment_operations as ops;
use sqlx::Executor;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
};
use tokio::sync::Notify;

#[derive(Default)]
pub(crate) struct Provider {
    checkout_creates: AtomicUsize,
    account_creates: AtomicUsize,
    account: Mutex<Value>,
    links: AtomicUsize,
    sends: AtomicUsize,
    session: Mutex<Value>,
    operation: Mutex<Value>,
    pause_next: AtomicBool,
    entered: Notify,
    release: Notify,
}

impl Provider {
    async fn boundary(&self) {
        if self.pause_next.swap(false, SeqCst) {
            self.entered.notify_one();
            self.release.notified().await;
        }
    }
    fn response(&self, order: Uuid, cents: i64) -> Value {
        json!({"id":format!("cs_test_{}",order.simple()),"object":"checkout.session",
            "mode":"payment","status":"open","livemode":false,"payment_status":"unpaid",
            "client_reference_id":order,"metadata":{"order":order},"currency":"usd",
            "amount_total":cents,"url":"https://checkout.stripe.com/c/test"})
    }
}

#[async_trait]
impl PaymentProvider for Provider {
    async fn checkout(&self, order: Uuid, cents: i64) -> Result<Value> {
        self.checkout_creates.fetch_add(1, SeqCst);
        let v = self.response(order, cents);
        *self.session.lock().unwrap() = v.clone();
        self.boundary().await;
        Ok(v)
    }
    async fn checkout_status(&self, _: &str) -> Result<Value> {
        let v = self.session.lock().unwrap().clone();
        self.boundary().await;
        Ok(v)
    }
    async fn connect_account(&self, owner: Uuid) -> Result<Value> {
        self.account_creates.fetch_add(1, SeqCst);
        self.boundary().await;
        Ok(json!({"id":"acct_candidate","object":"account","metadata":{"pool_owner":owner}}))
    }
    async fn onboarding_link(&self, account: &str) -> Result<Value> {
        self.links.fetch_add(1, SeqCst);
        self.boundary().await;
        Ok(json!({"url":format!("https://connect.stripe.com/setup/{account}")}))
    }
    async fn account_status(&self, _: &str) -> Result<Value> {
        let account = self.account.lock().unwrap().clone();
        self.boundary().await;
        Ok(account)
    }
    async fn operation_status(&self, _: &str, _: &str) -> Result<Value> {
        Ok(self.operation.lock().unwrap().clone())
    }
    async fn refund(&self, _: Uuid, _: &str, _: i64) -> Result<Value> {
        self.sends.fetch_add(1, SeqCst);
        Ok(self.operation.lock().unwrap().clone())
    }
    async fn transfer(&self, _: Uuid, _: &str, _: i64) -> Result<Value> {
        self.sends.fetch_add(1, SeqCst);
        Ok(self.operation.lock().unwrap().clone())
    }
    fn verify_webhook(&self, header: &str, body: &[u8]) -> Result<()> {
        authenticate("fixture", header, body, UtcInstant::now().timestamp())
    }
}
async fn deliver(a: &App, event: &str, object: &str, kind: &str, secret: &[u8]) -> bool {
    let body = serde_json::to_vec(
        &json!({"id":event,"type":kind,"livemode":false,"data":{"object":{"id":object}}}),
    )
    .unwrap();
    let timestamp = UtcInstant::now().timestamp();
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
    mac.update(format!("{timestamp}.").as_bytes());
    mac.update(&body);
    let sig = hex::encode(mac.finalize().into_bytes());
    let mut headers = HeaderMap::new();
    headers.insert(
        "stripe-signature",
        format!("t={timestamp},v1={sig}").parse().unwrap(),
    );
    webhook(State(a.clone()), headers, Bytes::from(body))
        .await
        .is_ok()
}
async fn identity(a: &App) -> Result<(Uuid, HeaderMap)> {
    let id = Uuid::new_v4();
    let token = compute_protocol::domain::digest(id.as_bytes());
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2)")
        .bind(id)
        .bind(id.to_string())
        .execute(&a.pg)
        .await?;
    sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,'consumer',now()+interval '1 hour')")
        .bind(compute_protocol::domain::digest(token.as_bytes())).bind(id).execute(&a.pg).await?;
    let mut h = HeaderMap::new();
    h.insert("authorization", format!("Bearer {token}").parse()?);
    Ok((id, h))
}
async fn database() -> Result<(sqlx::PgPool, String, App, Arc<Provider>)> {
    let (primary, schema, mut app, _) = crate::qualification::test_database().await?;
    let provider = Arc::new(Provider::default());
    app.payment = Some(provider.clone());
    Ok((primary, schema, app, provider))
}
async fn suspend(a: &App, who: Uuid, disabled: bool) -> Result<()> {
    sqlx::query("UPDATE accounts SET disabled=$2 WHERE id=$1")
        .bind(who)
        .bind(disabled)
        .execute(&a.pg)
        .await?;
    Ok(())
}
async fn destroy(primary: sqlx::PgPool, schema: String, a: App) -> Result<()> {
    a.pg.close().await;
    primary
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn recent_orders_are_bounded_private_and_available_without_a_payment_provider() -> Result<()>
{
    let (primary, schema, mut a, provider) = database().await?;
    let (owner, auth) = identity(&a).await?;
    let (other, other_auth) = identity(&a).await?;
    let mut ids = Vec::new();
    for hour in 0..30 {
        let order = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO purchases(id,customer,cents,checkout_started)
             VALUES($1,$2,100,statement_timestamp()-make_interval(hours=>$3))",
        )
        .bind(order)
        .bind(owner)
        .bind(hour)
        .execute(&a.pg)
        .await?;
        ids.push(order);
    }
    let unrelated = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO purchases(id,customer,cents,checkout_started)
         VALUES($1,$2,250,statement_timestamp())",
    )
    .bind(unrelated)
    .bind(other)
    .execute(&a.pg)
    .await?;
    sqlx::query("UPDATE tokens SET scope='consumer_read' WHERE account=$1")
        .bind(other)
        .execute(&a.pg)
        .await?;
    let Json(other_settings) = settings(State(a.clone()), other_auth.clone())
        .await
        .unwrap();
    assert_eq!(other_settings["account"], json!(other));
    assert_eq!(other_settings["can_purchase"], false);
    a.payment = None;
    let Json(history) = recent_orders(State(a.clone()), auth.clone()).await.unwrap();
    let rows = history["orders"].as_array().unwrap();
    assert_eq!(rows.len(), 25);
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row["order"], json!(ids[index]));
        assert_eq!(row["mode"], "test");
        if index == 0 {
            assert_eq!(row["state"], "pending");
        } else if index >= 23 {
            assert_eq!(row["state"], "requires_reconciliation");
        }
        assert!(row["started_at"].is_string());
    }
    assert!(
        order_status(State(a.clone()), auth, axum::extract::Path(unrelated))
            .await
            .is_err()
    );
    let Json(history) = recent_orders(State(a.clone()), other_auth).await.unwrap();
    let other_rows = history["orders"].as_array().unwrap();
    assert_eq!(other_rows.len(), 1);
    assert_eq!(other_rows[0]["order"], json!(unrelated));
    assert_eq!(provider.checkout_creates.load(SeqCst), 0);
    destroy(primary, schema, a).await
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn checkout_and_connect_bind_the_returned_link_after_network_io() -> Result<()> {
    let (primary, schema, a, p) = database().await?;
    let (who, h) = identity(&a).await?;
    let id = Uuid::new_v4();
    let buy = |id| {
        checkout(
            State(a.clone()),
            h.clone(),
            Json(Purchase { id, cents: 100 }),
        )
    };
    assert!(buy(id).await.is_ok());
    sqlx::query("UPDATE purchases SET checkout_started=now()-interval '2 days' WHERE id=$1")
        .bind(id)
        .execute(&a.pg)
        .await?;
    assert!(buy(id).await.is_ok());
    let unknown = Uuid::new_v4();
    sqlx::query("INSERT INTO purchases(id,customer,cents) VALUES($1,$2,100)")
        .bind(unknown)
        .bind(who)
        .execute(&a.pg)
        .await?;
    assert!(buy(unknown).await.is_err());
    p.session.lock().unwrap()["amount_total"] = json!(101);
    assert!(buy(id).await.is_err());
    p.session.lock().unwrap()["amount_total"] = json!(100);
    assert_eq!(p.checkout_creates.load(SeqCst), 1);
    p.pause_next.store(true, SeqCst);
    let (link, ()) = tokio::join!(buy(id), async {
        p.entered.notified().await;
        suspend(&a, who, true).await.unwrap();
        p.release.notify_one();
    });
    assert!(link.is_err());
    suspend(&a, who, false).await?;
    let other = Uuid::new_v4();
    p.pause_next.store(true, SeqCst);
    let (link, ()) = tokio::join!(buy(other), async {
        p.entered.notified().await;
        sqlx::query("UPDATE purchases SET session='cs_test_other' WHERE id=$1")
            .bind(other)
            .execute(&a.pg)
            .await
            .unwrap();
        p.release.notify_one();
    });
    assert!(link.is_err());
    // Publish a paid event before the create response returns. Two distinct
    // deliveries still settle once and the late response yields no pay link.
    let paid = Uuid::new_v4();
    p.pause_next.store(true, SeqCst);
    let (link, ()) = tokio::join!(buy(paid), async {
        p.entered.notified().await;
        let object = format!("cs_test_{}", paid.simple());
        {
            let mut v = p.session.lock().unwrap();
            v["status"] = json!("complete");
            v["payment_status"] = json!("paid");
            v["payment_intent"] = json!("pi_paid");
        }
        for event in ["evt_paid1", "evt_paid2", "evt_changed"] {
            let kind = "checkout.session.completed";
            assert!(!deliver(&a, event, &object, kind, b"wrong").await);
            assert!(deliver(&a, event, &object, kind, b"fixture").await);
            assert!(deliver(&a, event, &object, kind, b"fixture").await);
            assert!(!deliver(&a, event, "cs_test_conflicting", kind, b"fixture").await);
            if event == "evt_changed" {
                p.session.lock().unwrap()["payment_intent"] = json!("pi_different");
                assert!(reconcile(&a).await.is_err());
            } else {
                reconcile(&a).await.unwrap();
            }
        }
        p.release.notify_one();
    });
    assert!(link.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT balance FROM wallets WHERE account=$1 AND asset='purchased-usd'"
        )
        .bind(who)
        .fetch_one(&a.pg)
        .await?,
        1_000_000
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM outbox WHERE kind='purchase.verified'")
            .fetch_one(&a.pg)
            .await?,
        1
    );
    assert!(billing::audit_payment_ledger(&a.pg).await?.is_empty());
    let refund = Uuid::new_v4();
    let Json(queued) = ops::refund(State(a.clone()), h.clone(), request(refund, 25, Some(paid)))
        .await
        .unwrap();
    assert_eq!(queued, json!({"operation": refund, "mode": "test"}));
    assert!(billing::audit_payment_ledger(&a.pg).await?.is_empty());
    // Bind the result to the payment intent the checkout webhook actually credited.
    let intent: String = sqlx::query_scalar("SELECT payment_intent FROM purchases WHERE id=$1")
        .bind(paid)
        .fetch_one(&a.pg)
        .await?;
    *p.operation.lock().unwrap() = json!({
        "id":"re_audit_fixture", "object":"refund", "amount":25, "currency":"usd",
        "payment_intent":intent, "status":"succeeded"
    });
    ops::reconcile(&a).await?;
    let (balance, held): (i64, i64) = sqlx::query_as(
        "SELECT balance,held FROM wallets WHERE account=$1 AND asset='purchased-usd'",
    )
    .bind(who)
    .fetch_one(&a.pg)
    .await?;
    assert_eq!((balance, held), (750_000, 0));
    assert!(billing::audit_payment_ledger(&a.pg).await?.is_empty());

    let mut drift = a.pg.begin().await?;
    sqlx::query(
        "UPDATE wallets SET balance=balance+1,held=1 WHERE account=$1 AND asset='purchased-usd'",
    )
    .bind(who)
    .execute(&mut *drift)
    .await?;
    sqlx::query("UPDATE payment_operations SET cents=cents+1 WHERE id=$1")
        .bind(refund)
        .execute(&mut *drift)
        .await?;
    assert_eq!(
        billing::audit_payment_ledger(&mut *drift).await?,
        [
            ("payment_movement_mismatch".into(), refund, 3),
            ("wallet_balance/purchased-usd".into(), who, 3),
            ("wallet_holds/purchased-usd".into(), who, 3),
        ]
    );
    drift.rollback().await?;
    assert!(billing::audit_payment_ledger(&a.pg).await?.is_empty());

    let expired = Uuid::new_v4();
    assert!(buy(expired).await.is_ok());
    p.session.lock().unwrap()["status"] = json!("expired");
    assert!(
        deliver(
            &a,
            "evt_expired",
            &format!("cs_test_{}", expired.simple()),
            "checkout.session.expired",
            b"fixture"
        )
        .await
    );
    reconcile(&a).await?;
    let saved = |id, h| order_status(State(a.clone()), h, axum::extract::Path(id));
    assert_eq!(
        saved(expired, h.clone())
            .await
            .ok()
            .context("expired status")?
            .0["state"],
        "expired"
    );
    assert_eq!(
        saved(paid, h.clone())
            .await
            .ok()
            .context("credited status")?
            .0["state"],
        "credited"
    );
    assert_eq!(
        saved(unknown, h.clone())
            .await
            .ok()
            .context("legacy status")?
            .0["state"],
        "requires_reconciliation"
    );
    let (_, stranger) = identity(&a).await?;
    assert!(saved(paid, stranger).await.is_err());
    assert!(buy(expired).await.is_err());
    let onboard = || super::onboard(State(a.clone()), h.clone());
    p.pause_next.store(true, SeqCst);
    let (link, ()) = tokio::join!(onboard(), async {
        p.entered.notified().await;
        sqlx::query(
            "INSERT INTO connected_accounts(owner_id,stripe_id) VALUES($1,'acct_authoritative')",
        )
        .bind(who)
        .execute(&a.pg)
        .await
        .unwrap();
        p.release.notify_one();
    });
    assert!(link.is_err());
    assert_eq!(p.links.load(SeqCst), 0);
    p.pause_next.store(true, SeqCst);
    let (link, ()) = tokio::join!(onboard(), async {
        p.entered.notified().await;
        suspend(&a, who, true).await.unwrap();
        p.release.notify_one();
    });
    assert!(link.is_err());
    suspend(&a, who, false).await?;
    assert_eq!(
        onboard()
            .await
            .map_err(|_| anyhow::anyhow!("expected canonical link"))?
            .0["url"],
        "https://connect.stripe.com/setup/acct_authoritative"
    );
    let (old, old_h) = identity(&a).await?;
    sqlx::query(
        "INSERT INTO onboarding_intents(owner_id,started) VALUES($1,now()-interval '24 hours')",
    )
    .bind(old)
    .execute(&a.pg)
    .await?;
    assert!(super::onboard(State(a.clone()), old_h).await.is_err());
    assert_eq!(p.account_creates.load(SeqCst), 1);
    destroy(primary, schema, a).await
}

fn request(key: Uuid, cents: i64, order: Option<Uuid>) -> Json<ops::Request> {
    Json(serde_json::from_value(json!({"operation":key,"cents":cents,"order":order})).unwrap())
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn risk_writers_order_cash_holds_and_provider_sends() -> Result<()> {
    let (primary, schema, a, p) = database().await?;
    let (owner, h) = identity(&a).await?;
    let mut funding = a.pg.begin().await?;
    sqlx::query("INSERT INTO connected_accounts(owner_id,stripe_id,transfers_enabled) VALUES($1,'acct_gate',true)")
        .bind(owner).execute(&mut *funding).await?;
    billing::transfer(
        &mut funding,
        "fund",
        "provider-payable-usd",
        billing::ISSUER,
        owner,
        100_000,
    )
    .await?;
    funding.commit().await?;

    let dispute = "INSERT INTO payment_events(id,kind,object_id,digest) VALUES('evt_gate','charge.dispute.funds_withdrawn','dp_gate','example')";
    let key = Uuid::new_v4();
    let mut risk = a.pg.begin().await?;
    sqlx::query(dispute).execute(&mut *risk).await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *risk)
        .await?;
    let queue = {
        let app = a.clone();
        let h = h.clone();
        tokio::spawn(async move {
            ops::withdraw(State(app), h, request(key, 5, None))
                .await
                .is_ok()
        })
    };
    crate::qualification::wait_for_lock(&a, blocker).await?;
    risk.rollback().await?;
    assert!(queue.await?);

    let mut risk = a.pg.begin().await?;
    sqlx::query(dispute).execute(&mut *risk).await?;
    let blocker = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *risk)
        .await?;
    let worker = {
        let app = a.clone();
        tokio::spawn(async move { ops::reconcile(&app).await })
    };
    crate::qualification::wait_for_lock(&a, blocker).await?;
    risk.commit().await?;
    worker.await??;
    assert_eq!(p.sends.load(SeqCst), 0);
    reconcile(&a).await?;
    let review: String = sqlx::query_scalar("SELECT state FROM payment_events WHERE id='evt_gate'")
        .fetch_one(&a.pg)
        .await?;
    assert_eq!(review, "requires_reconciliation");
    assert!(
        ops::withdraw(State(a.clone()), h, request(Uuid::new_v4(), 5, None))
            .await
            .is_err()
    );
    let (state, balance, held): (String, i64, i64) = sqlx::query_as(
        "SELECT o.state,w.balance,w.held FROM payment_operations o JOIN wallets w ON w.account=o.account
         WHERE o.id=$1 AND w.asset='provider-payable-usd'",
    ).bind(key).fetch_one(&a.pg).await?;
    assert_eq!(
        (state.as_str(), balance, held),
        ("requires_reconciliation", 100_000, 50_000)
    );
    destroy(primary, schema, a).await
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn connect_updates_wait_for_mapping_and_serialize_status_reads() -> Result<()> {
    let (primary, schema, a, p) = database().await?;
    let (owner, _) = identity(&a).await?;
    let account = "acct_sequence";
    assert!(deliver(&a, "evt_first", account, "account.updated", b"fixture").await);
    assert!(reconcile(&a).await.is_err());
    let state: String = sqlx::query_scalar("SELECT state FROM payment_events WHERE id='evt_first'")
        .fetch_one(&a.pg)
        .await?;
    assert_eq!(state, "received");
    sqlx::query(
        "INSERT INTO connected_accounts(owner_id,stripe_id,transfers_enabled) VALUES($1,$2,true)",
    )
    .bind(owner)
    .bind(account)
    .execute(&a.pg)
    .await?;
    sqlx::query("UPDATE payment_events SET next_check=clock_timestamp() WHERE id='evt_first'")
        .execute(&a.pg)
        .await?;
    assert!(deliver(&a, "evt_second", account, "account.updated", b"fixture").await);
    let eligible = || {
        sqlx::query_scalar::<_, bool>(
            "SELECT transfers_enabled FROM connected_accounts WHERE owner_id=$1",
        )
        .bind(owner)
        .fetch_one(&a.pg)
    };
    assert!(!eligible().await?);
    *p.account.lock().unwrap() = json!({"id":account,"object":"account","payouts_enabled":true,"capabilities":{"transfers":"active"}});
    p.pause_next.store(true, SeqCst);
    let first = {
        let app = a.clone();
        tokio::spawn(async move { reconcile(&app).await })
    };
    tokio::time::timeout(Duration::from_secs(5), p.entered.notified()).await?;
    // While the first lookup is paused the mapping row belongs to that worker.
    let unlocked: Option<Uuid> = sqlx::query_scalar(
        "SELECT owner_id FROM connected_accounts WHERE stripe_id=$1 FOR UPDATE SKIP LOCKED",
    )
    .bind(account)
    .fetch_optional(&a.pg)
    .await?;
    assert!(unlocked.is_none());
    let blocker: i32 = sqlx::query_scalar(
        "SELECT pid FROM pg_locks WHERE relation='connected_accounts'::regclass
         AND mode='RowShareLock' AND granted",
    )
    .fetch_one(&a.pg)
    .await?;
    p.account.lock().unwrap()["payouts_enabled"] = json!(false);
    let second = {
        let app = a.clone();
        tokio::spawn(async move { reconcile(&app).await })
    };
    crate::qualification::wait_for_lock(&a, blocker).await?;
    p.release.notify_one();
    first.await??;
    second.await??;
    assert!(!eligible().await?);
    let done: i64 =
        sqlx::query_scalar("SELECT count(*) FROM payment_events WHERE state='processed'")
            .fetch_one(&a.pg)
            .await?;
    assert_eq!(done, 2);
    p.account.lock().unwrap()["payouts_enabled"] = json!(true);
    assert!(deliver(&a, "evt_latest", account, "account.updated", b"fixture").await);
    reconcile(&a).await?;
    assert!(eligible().await?);
    assert!(deliver(&a, "evt_latest", account, "account.updated", b"fixture").await);
    assert!(eligible().await?);
    destroy(primary, schema, a).await
}
#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn cash_retries_preserve_the_original_hold_and_settlement() -> Result<()> {
    let (primary, schema, a, p) = database().await?;
    let (who, h) = identity(&a).await?;
    let (_, stranger) = identity(&a).await?;
    let order = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO purchases(id,customer,cents,state,payment_intent)
        VALUES($1,$2,100,'credited','pi_paid')",
    )
    .bind(order)
    .bind(who)
    .execute(&a.pg)
    .await?;
    sqlx::query(
        "INSERT INTO connected_accounts(owner_id,stripe_id,transfers_enabled)
        VALUES($1,'acct_wallet',true)",
    )
    .bind(who)
    .execute(&a.pg)
    .await?;
    let mut tx = a.pg.begin().await?;
    for asset in ["purchased-usd", "provider-payable-usd"] {
        billing::transfer(&mut tx, asset, asset, billing::ISSUER, who, 1_000_000).await?;
    }
    tx.commit().await?;
    let key = Uuid::new_v4();
    let refund = |headers: HeaderMap, cents, order| {
        ops::refund(State(a.clone()), headers, request(key, cents, order))
    };
    let (r1, r2) = tokio::join!(
        refund(h.clone(), 60, Some(order)),
        refund(h.clone(), 60, Some(order))
    );
    assert!(r1.is_ok() && r2.is_ok());
    assert!(refund(stranger.clone(), 60, Some(order)).await.is_err());
    assert!(refund(h.clone(), 61, Some(order)).await.is_err());
    assert!(refund(h.clone(), 60, Some(Uuid::new_v4())).await.is_err());
    assert!(
        ops::withdraw(State(a.clone()), h.clone(), request(key, 60, None))
            .await
            .is_err()
    );
    assert!(
        ops::refund(
            State(a.clone()),
            h.clone(),
            request(Uuid::new_v4(), 41, Some(order))
        )
        .await
        .is_err()
    );
    let wallet = |asset: &'static str| {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT balance,held FROM wallets WHERE account=$1 AND asset=$2",
        )
        .bind(who)
        .bind(asset)
        .fetch_one(&a.pg)
    };
    assert_eq!(wallet("purchased-usd").await?, (1_000_000, 600_000));
    *p.operation.lock().unwrap() = json!({"id":"re_known","object":"refund","amount":60,"currency":"usd","payment_intent":"pi_paid","status":"pending"});
    ops::reconcile(&a).await?;
    let due = |id| {
        sqlx::query("UPDATE payment_operations SET next_check=clock_timestamp() WHERE id=$1")
            .bind(id)
            .execute(&a.pg)
    };
    p.operation.lock().unwrap()["id"] = json!("re_other");
    p.operation.lock().unwrap()["status"] = json!("succeeded");
    due(key).await?;
    assert!(ops::reconcile(&a).await.is_err());
    assert_eq!(wallet("purchased-usd").await?, (1_000_000, 600_000));
    p.operation.lock().unwrap()["id"] = json!("re_known");
    due(key).await?;
    ops::reconcile(&a).await?;
    assert_eq!(wallet("purchased-usd").await?, (400_000, 0));
    let failed = Uuid::new_v4();
    assert!(
        ops::refund(
            State(a.clone()),
            h.clone(),
            request(failed, 10, Some(order))
        )
        .await
        .is_ok()
    );
    assert_eq!(wallet("purchased-usd").await?, (400_000, 100_000));
    *p.operation.lock().unwrap() = json!({"id":"re_failed","object":"refund","amount":10,"currency":"usd","payment_intent":"pi_paid","status":"failed"});
    ops::reconcile(&a).await?;
    assert_eq!(wallet("purchased-usd").await?, (400_000, 0));
    assert!(
        ops::refund(
            State(a.clone()),
            h.clone(),
            request(failed, 10, Some(order))
        )
        .await
        .is_ok()
    );
    let saved = |id, h| operation_status(State(a.clone()), h, axum::extract::Path(id));
    assert_eq!(
        saved(failed, h.clone())
            .await
            .ok()
            .context("failed status")?
            .0["state"],
        "failed"
    );
    assert!(saved(failed, stranger).await.is_err());
    sqlx::query("UPDATE purchases SET state='review' WHERE id=$1")
        .bind(order)
        .execute(&a.pg)
        .await?;
    assert!(refund(h.clone(), 60, Some(order)).await.is_ok());
    let payout = Uuid::new_v4();
    let withdraw = |id| ops::withdraw(State(a.clone()), h.clone(), request(id, 5, None));
    assert!(withdraw(payout).await.is_ok());
    sqlx::query("UPDATE connected_accounts SET transfers_enabled=false WHERE owner_id=$1")
        .bind(who)
        .execute(&a.pg)
        .await?;
    assert!(withdraw(payout).await.is_ok());
    assert!(withdraw(Uuid::new_v4()).await.is_err());
    ops::reconcile(&a).await?;
    assert_eq!(p.sends.load(SeqCst), 2);
    let state = |id| {
        sqlx::query_scalar::<_, String>("SELECT state FROM payment_operations WHERE id=$1")
            .bind(id)
            .fetch_one(&a.pg)
    };
    assert_eq!(state(payout).await?, "requires_reconciliation");
    assert_eq!(wallet("provider-payable-usd").await?, (1_000_000, 50_000));
    sqlx::query("UPDATE connected_accounts SET transfers_enabled=true WHERE owner_id=$1")
        .bind(who)
        .execute(&a.pg)
        .await?;
    let partial = Uuid::new_v4();
    assert!(withdraw(partial).await.is_ok());
    *p.operation.lock().unwrap() = json!({"id":"tr_partial","object":"transfer","amount":5,"currency":"usd","destination":"acct_wallet","reversed":false,"amount_reversed":1});
    ops::reconcile(&a).await?;
    assert_eq!(state(partial).await?, "requires_reconciliation");
    let risk = Uuid::new_v4();
    assert!(withdraw(risk).await.is_ok());
    sqlx::query("INSERT INTO payment_events(id,kind,object_id,digest) VALUES('evt_dispute','charge.dispute.created','dp_fixture','d')").execute(&a.pg).await?;
    ops::reconcile(&a).await?;
    assert!(withdraw(risk).await.is_ok());
    assert!(withdraw(Uuid::new_v4()).await.is_err());
    assert_eq!(state(risk).await?, "requires_reconciliation");
    assert_eq!(p.sends.load(SeqCst), 3);
    assert_eq!(wallet("provider-payable-usd").await?, (1_000_000, 150_000));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM outbox WHERE kind='payment.requested'")
            .fetch_one(&a.pg)
            .await?,
        5
    );
    destroy(primary, schema, a).await
}

#[tokio::test]
#[ignore = "uses disposable PostgreSQL schema in DATABASE_URL"]
async fn payment_upgrade_preserves_bound_orders_and_holds() -> Result<()> {
    let pg = sqlx::PgPool::connect(&std::env::var("DATABASE_URL")?).await?;
    let mut tx = pg.begin().await?;
    let schema = format!("legacy_{}", Uuid::new_v4().simple());
    tx.execute(format!("CREATE SCHEMA {schema}").as_str())
        .await?;
    tx.execute(format!("SET LOCAL search_path TO {schema}").as_str())
        .await?;
    let migrations = sqlx::migrate!();
    for migration in migrations.iter().filter(|m| m.version < 18) {
        sqlx::raw_sql(&migration.sql).execute(&mut *tx).await?;
    }
    let owner = Uuid::new_v4();
    let old_order = Uuid::new_v4();
    let pending = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO accounts(id,name,last_dispatch) VALUES($1,'before upgrade',clock_timestamp())",
    )
    .bind(owner)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO purchases(id,customer,cents,session,payment_intent,state)
        VALUES($1,$2,100,'cs_test_known','pi_known','credited'),($3,$2,100,NULL,NULL,'pending')",
    )
    .bind(old_order)
    .bind(owner)
    .bind(pending)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO wallets(account,asset,balance,held) VALUES($1,'purchased-usd',1000000,20000)",
    )
    .bind(owner)
    .execute(&mut *tx)
    .await?;
    let known = Uuid::new_v4();
    let unknown = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO payment_operations(id,kind,account,cents,related_id) VALUES
        ($1,'refund',$2,1,'pi_known'),($3,'refund',$2,1,'pi_unknown')",
    )
    .bind(known)
    .bind(owner)
    .bind(unknown)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO connected_accounts(owner_id,stripe_id,transfers_enabled) VALUES($1,'acct_upgrade',true)")
        .bind(owner).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO payment_events(id,kind,object_id,digest) VALUES('evt_upgrade','account.updated','acct_upgrade','example')")
        .execute(&mut *tx).await?;
    let previous_owner = Uuid::new_v4();
    sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'previous Connect approval')")
        .bind(previous_owner)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO connected_accounts(owner_id,stripe_id,transfers_enabled) VALUES($1,'acct_previous',true)")
        .bind(previous_owner).execute(&mut *tx).await?;
    sqlx::query(
        "INSERT INTO payment_events(id,kind,object_id,digest,state) VALUES
         ('evt_previous1','account.updated','acct_previous','original1','processed'),
         ('evt_previous2','account.updated','acct_previous','original2','processed')",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO payment_events(id,kind,object_id,digest,state) VALUES
         ('evt_old_failure','refund.failed','re_old','example','observed'),
         ('evt_old_cleared','refund.failed','re_cleared','example','reconciled'),
         ('evt_unrelated','customer.updated','cus_older','example','observed')",
    )
    .execute(&mut *tx)
    .await?;
    for migration in migrations.iter().filter(|m| m.version >= 18) {
        sqlx::raw_sql(&migration.sql).execute(&mut *tx).await?;
    }
    let enabled: bool =
        sqlx::query_scalar("SELECT transfers_enabled FROM connected_accounts WHERE owner_id=$1")
            .bind(owner)
            .fetch_one(&mut *tx)
            .await?;
    assert!(!enabled);
    let refresh: (bool, String, String) = sqlx::query_as(
        "SELECT c.transfers_enabled,e.id,e.digest FROM connected_accounts c
         JOIN outbox o ON o.entity=c.owner_id AND o.kind='connect.refresh_requested'
         JOIN payment_events e ON e.id=o.data->>'event' AND e.state='received' WHERE c.owner_id=$1",
    )
    .bind(previous_owner)
    .fetch_one(&mut *tx)
    .await?;
    assert_eq!(refresh, (false, "evt_previous2".into(), "original2".into()));
    let states: Vec<String> = sqlx::query_scalar(
        "SELECT state FROM payment_events WHERE id IN ('evt_old_failure','evt_old_cleared','evt_unrelated') ORDER BY id",
    ).fetch_all(&mut *tx).await?;
    assert_eq!(
        states,
        ["reconciled", "requires_reconciliation", "observed"]
    );
    assert_eq!(
        sqlx::query_as::<_, (String, Uuid)>(
            "SELECT state,order_id FROM payment_operations WHERE id=$1"
        )
        .bind(known)
        .fetch_one(&mut *tx)
        .await?,
        ("requested".into(), old_order)
    );
    assert_eq!(
        sqlx::query_as::<_, (String, Option<Uuid>)>(
            "SELECT state,order_id FROM payment_operations WHERE id=$1"
        )
        .bind(unknown)
        .fetch_one(&mut *tx)
        .await?,
        ("requires_reconciliation".into(), None)
    );
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT checkout_started IS NULL AND session IS NULL FROM purchases WHERE id=$1"
        )
        .bind(pending)
        .fetch_one(&mut *tx)
        .await?
    );
    assert!(sqlx::query_scalar::<_,bool>("SELECT f.last_dispatch=a.last_dispatch FROM dispatch_fairness f JOIN accounts a ON a.id=f.tenant WHERE a.id=$1").bind(owner).fetch_one(&mut *tx).await?);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT held FROM wallets WHERE account=$1")
            .bind(owner)
            .fetch_one(&mut *tx)
            .await?,
        20_000
    );
    tx.rollback().await?;
    Ok(())
}
