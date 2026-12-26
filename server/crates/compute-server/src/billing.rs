//! Contribution credits use integer microcredits (1 credit = 1,000,000).
//! 1. `registration::award` issues ten credits once for an approved shared host.
//! 2. `authorize_reservation` checks the wallet and spending caps. Persisting
//!    the hold reduces available credit while the customer still owns it.
//! 3. On acceptance, `settle` prices measured CPU time. `capture_hold` pays
//!    the provider and releases the entire reservation in one transaction.
//!    Failed attempts release through the PostgreSQL release_failed trigger.
//! 4. `reconcile_credits` independently checks the records without writing.

use anyhow::{Result, ensure};
use compute_protocol::{
    clock::UtcInstant,
    domain::Manifest,
    usage::cpu_settlement,
    wire::{CpuSettlement, Finish},
};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;
type Tx<'a> = Transaction<'a, Postgres>;
pub const ISSUER: Uuid = Uuid::from_u128(1);
pub(crate) const MICRO_USD_PER_CENT: i64 = 10_000;
pub(super) const MAX_CREDIT_GRANT: i64 = 1_000_000_000;

/// Recompute charges from receipts, then check carried fractions, wallets and holds.
/// A single statement sees one PostgreSQL snapshot while jobs are settling.
pub(crate) async fn reconcile_credits<'a>(
    pg: impl sqlx::PgExecutor<'a>,
) -> Result<Vec<(String, Uuid, i64)>> {
    Ok(sqlx::query_as(include_str!("credit_reconciliation.sql"))
        .bind(ISSUER)
        .bind(MAX_CREDIT_GRANT)
        .bind(crate::registration::BONUS)
        .fetch_all(pg)
        .await?)
}

pub(crate) async fn audit_payment_ledger<'a>(
    pg: impl sqlx::PgExecutor<'a>,
) -> Result<Vec<(String, Uuid, i64)>> {
    Ok(sqlx::query_as(include_str!("payment_ledger_audit.sql"))
        .bind(ISSUER)
        .bind(MICRO_USD_PER_CENT)
        .fetch_all(pg)
        .await?)
}

async fn wallet(tx: &mut Tx<'_>, id: Uuid, asset: &str) -> Result<()> {
    sqlx::query("INSERT INTO wallets(account,asset) VALUES($1,$2) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(asset)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(crate) async fn transfer(
    tx: &mut Tx<'_>,
    key: &str,
    asset: &str,
    from: Uuid,
    to: Uuid,
    amount: i64,
) -> Result<bool> {
    post_transfer(tx, key, asset, from, to, amount, 0).await
}

/// Post one balanced movement. An exact replay changes neither balances nor holds.
/// A paid credit settlement releases its reservation in the same wallet debit.
async fn post_transfer(
    tx: &mut Tx<'_>,
    key: &str,
    asset: &str,
    from: Uuid,
    to: Uuid,
    amount: i64,
    release: i64,
) -> Result<bool> {
    ensure!(amount > 0 && from != to, "invalid transfer");
    ensure!(
        release == 0 || (asset == "contribution" && release >= amount),
        "invalid credit reservation release"
    );
    let id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO journals(id,business_key,asset) VALUES($1,$2,$3)
         ON CONFLICT(business_key) DO NOTHING",
    )
    .bind(id)
    .bind(key)
    .bind(asset)
    .execute(&mut **tx)
    .await?;
    if inserted.rows_affected() == 0 {
        let same: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM journals j JOIN transfers t ON t.journal=j.id
             WHERE j.business_key=$1 AND j.asset=$2 AND t.debit=$3 AND t.credit=$4 AND t.amount=$5)",
        )
        .bind(key)
        .bind(asset)
        .bind(from)
        .bind(to)
        .bind(amount)
        .fetch_one(&mut **tx)
        .await?;
        ensure!(same, "business key conflict");
        return Ok(false);
    }
    for id in [from.min(to), from.max(to)] {
        wallet(tx, id, asset).await?;
        sqlx::query("SELECT account FROM wallets WHERE account=$1 AND asset=$2 FOR UPDATE")
            .bind(id)
            .bind(asset)
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query("INSERT INTO transfers(journal,debit,credit,amount) VALUES($1,$2,$3,$4)")
        .bind(id)
        .bind(from)
        .bind(to)
        .bind(amount)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE wallets SET balance=balance-$3,held=held-$4 WHERE account=$1 AND asset=$2")
        .bind(from)
        .bind(asset)
        .bind(amount)
        .bind(release)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE wallets SET balance=balance+$3 WHERE account=$1 AND asset=$2")
        .bind(to)
        .bind(asset)
        .bind(amount)
        .execute(&mut **tx)
        .await?;
    Ok(true)
}
/// Restore a pre-migration grant in a disposable test schema. Never linked into the server.
#[cfg(test)]
pub async fn fund(tx: &mut Tx<'_>, to: Uuid, amount: i64, operation: Uuid) -> Result<()> {
    ensure!(
        (1..=MAX_CREDIT_GRANT).contains(&amount) && to != ISSUER,
        "invalid contribution credit grant"
    );
    sqlx::query("ALTER TABLE transfers DISABLE TRIGGER credit_issuance")
        .execute(&mut **tx)
        .await?;
    transfer(
        tx,
        &format!("private-grant/{operation}"),
        "contribution",
        ISSUER,
        to,
        amount,
    )
    .await?;
    sqlx::query("ALTER TABLE transfers ENABLE TRIGGER credit_issuance")
        .execute(&mut **tx)
        .await?;
    sqlx::query("INSERT INTO registration_credits(account) VALUES($1) ON CONFLICT DO NOTHING")
        .bind(to)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
pub fn upper_bound(m: &Manifest) -> Result<i64> {
    m.maximum()
}
pub enum Reservation {
    Owner,
    Paid {
        attempt: Uuid,
        job: Uuid,
        consumer: Uuid,
        provider: Uuid,
        asset: String,
        maximum: i64,
        authorized_at: UtcInstant,
    },
}

pub struct FundingShortfall {
    required: i64,
    remaining: i64,
}

pub enum ReservationDenial {
    OwnedMachineRequired,
    PaymentMethodIneligible,
    PoolAccessRequired,
    OfferPoolAccessUnavailable,
    InsufficientAvailableFunds(FundingShortfall),
    UsdAuthorizationUnavailable,
    JobSpendingCap(FundingShortfall),
    DailySpendingCap(FundingShortfall),
    MonthlySpendingCap(FundingShortfall),
}

impl ReservationDenial {
    pub fn finding(&self) -> (&'static str, &'static str) {
        match self {
            Self::OwnedMachineRequired => (
                "owned_machine_required",
                "This job can only run on a machine registered to your account.",
            ),
            Self::PaymentMethodIneligible => (
                "payment_method_ineligible",
                "The selected payment method could not be used for this dispatch.",
            ),
            Self::PoolAccessRequired => (
                "pool_access_required",
                "Your account needs access to the job’s selected pool before paid work can start.",
            ),
            Self::OfferPoolAccessUnavailable => (
                "offer_pool_access_unavailable",
                "The provider offer checked could not be used in the selected pool.",
            ),
            Self::InsufficientAvailableFunds(_) => (
                "insufficient_available_funds",
                "The available balance for this job’s payment method could not cover the next attempt’s reservation.",
            ),
            Self::UsdAuthorizationUnavailable => (
                "usd_authorization_unavailable",
                "USD payment could not be authorized for the provider offer checked.",
            ),
            Self::JobSpendingCap(_) => (
                "job_spending_cap",
                "The next attempt’s reservation would exceed this job’s spending cap.",
            ),
            Self::DailySpendingCap(_) => (
                "daily_spending_cap",
                "The next attempt’s reservation would exceed your daily spending cap for this payment method. The cap uses UTC.",
            ),
            Self::MonthlySpendingCap(_) => (
                "monthly_spending_cap",
                "The next attempt’s reservation would exceed your monthly spending cap for this payment method. The cap uses UTC.",
            ),
        }
    }

    pub fn funding_snapshot(&self, asset: &str) -> Option<serde_json::Value> {
        let shortfall = match self {
            Self::InsufficientAvailableFunds(amounts)
            | Self::JobSpendingCap(amounts)
            | Self::DailySpendingCap(amounts)
            | Self::MonthlySpendingCap(amounts) => amounts,
            _ => return None,
        };
        Some(serde_json::json!({
            "asset": asset,
            "required_base_units": shortfall.required.to_string(),
            "remaining_base_units": shortfall.remaining.to_string(),
        }))
    }
}

pub(crate) async fn cash_eligible(tx: &mut Tx<'_>, provider: Uuid) -> Result<bool> {
    let connected = sqlx::query_scalar::<_, bool>(
        "SELECT transfers_enabled FROM connected_accounts WHERE owner_id=$1 AND transfers_enabled FOR SHARE SKIP LOCKED"
    ).bind(provider).fetch_optional(&mut **tx).await?;
    if connected != Some(true) {
        return Ok(false);
    }
    let gate = sqlx::query_scalar::<_, bool>(
        "SELECT singleton FROM cash_authorization_gate WHERE singleton FOR SHARE SKIP LOCKED",
    )
    .fetch_optional(&mut **tx)
    .await?;
    // After taking the gate, a fresh READ COMMITTED snapshot sees prior risk inserts.
    Ok(gate == Some(true) && !crate::payment_operations::pending_risk(tx).await?)
}

// Call within the claim transaction. Its wallet lock protects the decision
// through the attempt insert and hold persistence.
pub async fn authorize_reservation(
    tx: &mut Tx<'_>,
    m: &Manifest,
    provider: Uuid,
) -> Result<Result<Reservation, ReservationDenial>> {
    use ReservationDenial::*;
    if m.quote.asset == "owner" {
        return Ok(if m.tenant == provider {
            Ok(Reservation::Owner)
        } else {
            Err(OwnedMachineRequired)
        });
    }
    if !matches!(m.quote.asset.as_str(), "contribution" | "purchased-usd")
        || provider == m.tenant
        || (m.resources.gpus != 0 && !m.result_tariff())
    {
        return Ok(Err(PaymentMethodIneligible));
    }
    let members: Vec<Uuid> =
        sqlx::query_scalar("SELECT account FROM pool_members WHERE pool=$1 AND account=ANY($2) ORDER BY account FOR KEY SHARE")
            .bind(&m.pool)
            .bind(&[m.tenant, provider][..])
            .fetch_all(&mut **tx)
            .await?;
    if !members.contains(&m.tenant) {
        return Ok(Err(PoolAccessRequired));
    }
    if !members.contains(&provider) {
        return Ok(Err(OfferPoolAccessUnavailable));
    }
    wallet(tx, m.tenant, &m.quote.asset).await?;
    let w=sqlx::query("SELECT balance-held AS available,daily_cap,monthly_cap FROM wallets WHERE account=$1 AND asset=$2 FOR UPDATE").bind(m.tenant).bind(&m.quote.asset).fetch_one(&mut **tx).await?;
    let upper = upper_bound(m)?;
    let available = w.get::<i64, _>("available");
    if upper > available {
        return Ok(Err(InsufficientAvailableFunds(FundingShortfall {
            required: upper,
            remaining: available.max(0),
        })));
    }
    if m.quote.asset == "purchased-usd" && !cash_eligible(tx, provider).await? {
        return Ok(Err(UsdAuthorizationUnavailable));
    }
    let authorized_at: UtcInstant = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut **tx)
        .await?;
    let blocked: Option<(i32, i64)> = sqlx::query_as(
        "WITH allowance AS (
           SELECT
             $6::bigint - job_spend AS job,
             $7::bigint - daily_spend AS day,
             $8::bigint - monthly_spend AS month
           FROM compute_spending_periods($1,$2,$4,$3)
         )
         SELECT priority,GREATEST(remaining,0)::bigint
         FROM allowance
         CROSS JOIN LATERAL (VALUES (1,job),(2,day),(3,month)) AS caps(priority,remaining)
         WHERE remaining < $5::bigint
         ORDER BY priority LIMIT 1",
    )
    .bind(m.tenant)
    .bind(&m.quote.asset)
    .bind(m.job)
    .bind(authorized_at)
    .bind(upper)
    .bind(m.quote.budget)
    .bind(w.get::<i64, _>("daily_cap"))
    .bind(w.get::<i64, _>("monthly_cap"))
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((priority, remaining)) = blocked {
        let shortfall = FundingShortfall {
            required: upper,
            remaining,
        };
        return Ok(Err(match priority {
            1 => JobSpendingCap(shortfall),
            2 => DailySpendingCap(shortfall),
            3 => MonthlySpendingCap(shortfall),
            _ => anyhow::bail!("unknown spending cap"),
        }));
    }
    Ok(Ok(Reservation::Paid {
        attempt: m.attempt,
        job: m.job,
        consumer: m.tenant,
        provider,
        asset: m.quote.asset.clone(),
        maximum: upper,
        authorized_at,
    }))
}

impl Reservation {
    pub async fn persist(self, tx: &mut Tx<'_>) -> Result<()> {
        let Self::Paid {
            attempt,
            job,
            consumer,
            provider,
            asset,
            maximum,
            authorized_at,
        } = self
        else {
            return Ok(());
        };
        sqlx::query("INSERT INTO holds(attempt,job,consumer,provider,asset,maximum,created) VALUES($1,$2,$3,$4,$5,$6,$7)")
            .bind(attempt).bind(job).bind(consumer).bind(provider).bind(&asset)
            .bind(maximum).bind(authorized_at).execute(&mut **tx).await?;
        sqlx::query("UPDATE wallets SET held=held+$3 WHERE account=$1 AND asset=$2")
            .bind(consumer)
            .bind(asset)
            .bind(maximum)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }
}
pub async fn settle(
    tx: &mut Tx<'_>,
    m: &Manifest,
    f: &Finish,
    signer: &ed25519_dalek::SigningKey,
) -> Result<i64> {
    ensure!(
        f.attempt == m.attempt && f.fence == m.fence,
        "receipt scope mismatch"
    );
    f.validate_gpu(m)?;
    if m.quote.asset == "owner" {
        let charge = if m.resources.gpus == 0 {
            cpu_settlement(&m.resources, &m.quote, f.cpu_us, 0)?.0
        } else {
            // GPU receipt validation requires owner pricing and zero rates.
            0
        };
        let owner_mode: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM attempts a JOIN nodes n ON n.id=a.node WHERE a.id=$1 AND a.node=$2 AND n.owner_id=$3 AND NOT EXISTS(SELECT FROM holds h WHERE h.attempt=a.id))")
            .bind(m.attempt).bind(m.node).bind(m.tenant).fetch_one(&mut **tx).await?;
        ensure!(owner_mode, "invalid owner settlement");
        return Ok(charge);
    }
    let h = sqlx::query("SELECT h.*,a.manifest,a.receipt FROM holds h JOIN attempts a ON a.id=h.attempt JOIN nodes n ON n.id=a.node AND n.owner_id=h.provider WHERE h.attempt=$1 AND a.node=$2 AND h.state='held' FOR UPDATE OF h")
        .bind(m.attempt)
        .bind(m.node)
        .fetch_one(&mut **tx)
        .await?;
    let frozen: Manifest = serde_json::from_value(h.get("manifest"))?;
    ensure!(
        frozen == *m
            && h.get::<Option<serde_json::Value>, _>("receipt") == Some(serde_json::to_value(f)?),
        "attempt terms or measurement changed"
    );
    let max: i64 = h.get("maximum");
    ensure!(
        max == upper_bound(m)?
            && max <= m.quote.budget
            && h.get::<Uuid, _>("consumer") == m.tenant
            && h.get::<Uuid, _>("job") == m.job
            && h.get::<String, _>("asset") == m.quote.asset,
        "hold mismatch"
    );
    if let Some(share) = &m.credit_share {
        let matches: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM tasks t JOIN jobs j ON j.id=t.job
             WHERE t.id=$1 AND t.job=$2 AND t.shard=$3
             AND t.state='accepted' AND t.accepted=$7 AND t.fence=$8
             AND EXISTS(SELECT FROM attempts a WHERE a.id=t.accepted AND a.state='accepted' AND a.task=t.id AND a.fence=t.fence)
             AND jsonb_array_length(j.definition->'tasks')=$4
             AND j.definition->'quote'=$5 AND j.tenant=$6)"
        ).bind(m.task).bind(m.job).bind(i32::try_from(share.index)?)
            .bind(i32::try_from(share.count)?).bind(serde_json::to_value(&m.quote)?)
            .bind(m.tenant).bind(m.attempt).bind(m.fence).fetch_one(&mut **tx).await?;
        ensure!(matches, "credit share does not match job");
    }
    let payee: Uuid = h.get("provider");
    let accumulates = m.quote.meter == "cpu-v2" || m.quote.is_cpu_minimum();
    let carry_in = if accumulates {
        // Serialize the fraction for this payer, provider and asset. Even a
        // settlement of zero whole units can change the next job's fraction.
        sqlx::query(
            "INSERT INTO cpu_tariff_carry(consumer,provider,asset,remainder)
             VALUES($1,$2,$3,0) ON CONFLICT DO NOTHING",
        )
        .bind(m.tenant)
        .bind(payee)
        .bind(&m.quote.asset)
        .execute(&mut **tx)
        .await?;
        sqlx::query_scalar(
            "SELECT remainder FROM cpu_tariff_carry
             WHERE consumer=$1 AND provider=$2 AND asset=$3 FOR UPDATE",
        )
        .bind(m.tenant)
        .bind(payee)
        .bind(&m.quote.asset)
        .fetch_one(&mut **tx)
        .await?
    } else {
        // Legacy cpu-v1 rounds down each attempt separately.
        0
    };

    let (charge, carry_out) = compute_protocol::usage::accepted_charge(m, f.cpu_us, carry_in)?;
    ensure!(charge <= max, "settlement exceeds hold");
    if accumulates {
        sqlx::query(
            "UPDATE cpu_tariff_carry SET remainder=$4
             WHERE consumer=$1 AND provider=$2 AND asset=$3",
        )
        .bind(m.tenant)
        .bind(payee)
        .bind(&m.quote.asset)
        .bind(carry_out)
        .execute(&mut **tx)
        .await?;
        let receipt = CpuSettlement {
            manifest_sha256: compute_protocol::domain::digest(&serde_jcs::to_vec(m)?),
            provider: payee,
            cpu_us: f.cpu_us,
            carry_in,
            carry_out,
            charge,
        };
        let proof = compute_protocol::crypto::sign(signer, "cpu-settlement-v2", &receipt)?;
        crate::db::record_evidence(
            tx,
            m.attempt,
            "cpu-settlement",
            serde_json::to_value(proof)?,
        )
        .await?;
    }
    capture_hold(tx, m, payee, max, charge, "accepted").await?;
    Ok(charge)
}

pub(crate) async fn settle_gpu_overflow(tx: &mut Tx<'_>, m: &Manifest, charge: i64) -> Result<()> {
    if charge == 0 {
        // The attempt termination releases an uncharged hold.
        return Ok(());
    }
    ensure!(
        charge > 0
            && matches!(m.quote.asset.as_str(), "contribution" | "purchased-usd")
            && m.quote
                .gpu_overflow
                .as_ref()
                .is_some_and(|terms| terms.charge_verified_usage),
        "overflow charge is not authorized"
    );
    let row = sqlx::query(
        "SELECT h.provider,h.maximum FROM holds h JOIN attempts a ON a.id=h.attempt
         JOIN nodes n ON n.id=a.node AND n.owner_id=h.provider
         WHERE h.attempt=$1 AND a.node=$2 AND h.job=$3 AND h.consumer=$4
           AND h.asset=$5 AND h.state='held' AND a.manifest=$6 FOR UPDATE OF h",
    )
    .bind(m.attempt)
    .bind(m.node)
    .bind(m.job)
    .bind(m.tenant)
    .bind(&m.quote.asset)
    .bind(serde_json::to_value(m)?)
    .fetch_one(&mut **tx)
    .await?;
    let maximum: i64 = row.get("maximum");
    ensure!(
        maximum == upper_bound(m)? && maximum <= m.quote.budget && charge <= maximum,
        "overflow charge exceeds the authorized hold"
    );
    capture_hold(
        tx,
        m,
        row.get("provider"),
        maximum,
        charge,
        "gpu-memory-exhausted",
    )
    .await
}

async fn capture_hold(
    tx: &mut Tx<'_>,
    m: &Manifest,
    payee: Uuid,
    maximum: i64,
    charge: i64,
    purpose: &str,
) -> Result<()> {
    if charge > 0 && m.quote.asset == "contribution" {
        // Lock both wallets in account order before changing either one. Two
        // members can buy from one another at the same time.
        let posted = post_transfer(
            tx,
            &format!("{purpose}/{}", m.attempt),
            &m.quote.asset,
            m.tenant,
            payee,
            charge,
            maximum,
        )
        .await?;
        ensure!(
            posted,
            "credit transfer already exists for an unsettled hold"
        );
    } else {
        sqlx::query("UPDATE wallets SET held=held-$3 WHERE account=$1 AND asset=$2")
            .bind(m.tenant)
            .bind(&m.quote.asset)
            .bind(maximum)
            .execute(&mut **tx)
            .await?;
        if charge > 0 {
            ensure!(m.quote.asset == "purchased-usd", "invalid settlement asset");
            transfer(
                tx,
                &format!("{purpose}/{}/capture", m.attempt),
                "purchased-usd",
                m.tenant,
                ISSUER,
                charge,
            )
            .await?;
            transfer(
                tx,
                &format!("{purpose}/{}/payable", m.attempt),
                "provider-payable-usd",
                ISSUER,
                payee,
                charge,
            )
            .await?;
        }
    }
    let hold = sqlx::query(
        "UPDATE holds SET charged=$1,state='settled' WHERE attempt=$2 AND state='held'",
    )
    .bind(charge)
    .bind(m.attempt)
    .execute(&mut **tx)
    .await?;
    ensure!(
        hold.rows_affected() == 1,
        "settlement requires one open hold"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
    async fn opposite_credit_transfers_release_each_reservation_once() -> Result<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let mut accounts = [Uuid::new_v4(), Uuid::new_v4()];
        accounts.sort_unstable();
        let [lower, higher] = accounts;
        let mut seed = app.pg.begin().await?;
        for payer in accounts {
            sqlx::query("INSERT INTO accounts(id,name) VALUES($1::uuid,$1::uuid::text)")
                .bind(payer)
                .execute(&mut *seed)
                .await?;
            fund(&mut seed, payer, 10, Uuid::new_v4()).await?;
        }
        sqlx::query("UPDATE wallets SET held=balance WHERE account=ANY($1)")
            .bind(&accounts[..])
            .execute(&mut *seed)
            .await?;
        seed.commit().await?;

        let pg = &app.pg;
        let settle = |from, to, key, charge| async move {
            let mut tx = pg.begin().await?;
            let posted = post_transfer(&mut tx, key, "contribution", from, to, charge, 10).await?;
            tx.commit().await?;
            Ok::<_, anyhow::Error>(posted)
        };
        let (outbound, inbound) = tokio::try_join!(
            settle(higher, lower, "fixture/higher-to-lower", 9),
            settle(lower, higher, "fixture/lower-to-higher", 3),
        )?;
        assert!(outbound && inbound);
        assert!(!settle(higher, lower, "fixture/higher-to-lower", 9).await?);
        let wallets: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT balance,held FROM wallets WHERE account=ANY($1) ORDER BY account",
        )
        .bind(&accounts[..])
        .fetch_all(&app.pg)
        .await?;
        assert_eq!(wallets, [(16, 0), (4, 0)]);
        app.pg.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&primary)
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
    async fn credit_reconciliation_detects_drift_and_grants_are_idempotent() -> Result<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let customer = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'credit-customer')")
            .bind(customer)
            .execute(&app.pg)
            .await?;
        let operation = Uuid::new_v4();
        let mut limits = app.pg.begin().await?;
        for amount in [-1, 0, MAX_CREDIT_GRANT + 1] {
            assert!(
                fund(&mut limits, customer, amount, operation)
                    .await
                    .is_err()
            );
        }
        assert!(fund(&mut limits, ISSUER, 1, operation).await.is_err());
        fund(&mut limits, customer, MAX_CREDIT_GRANT, operation).await?;
        limits.rollback().await?;

        let issue = || async {
            let mut tx = app.pg.begin().await?;
            fund(&mut tx, customer, 10, operation).await?;
            tx.commit().await?;
            anyhow::Ok(())
        };
        tokio::try_join!(issue(), issue())?;
        let mut replay = app.pg.begin().await?;
        fund(&mut replay, customer, 10, operation).await?;
        assert!(fund(&mut replay, customer, 11, operation).await.is_err());
        replay.rollback().await?;

        let balance: i64 = sqlx::query_scalar(
            "SELECT balance FROM wallets WHERE account=$1 AND asset='contribution'",
        )
        .bind(customer)
        .fetch_one(&app.pg)
        .await?;
        assert_eq!(balance, 10);
        assert!(reconcile_credits(&app.pg).await?.is_empty());

        let journal = Uuid::new_v4();
        let mut corrupt = app.pg.begin().await?;
        sqlx::query(
            "UPDATE wallets SET balance=11,held=1 WHERE account=$1 AND asset='contribution'",
        )
        .bind(customer)
        .execute(&mut *corrupt)
        .await?;
        sqlx::query("INSERT INTO journals(id,business_key,asset) VALUES($1,'incomplete-fixture','contribution')")
            .bind(journal)
            .execute(&mut *corrupt)
            .await?;
        corrupt.commit().await?;
        assert_eq!(
            reconcile_credits(&app.pg).await?,
            vec![
                ("journal_transfer".into(), journal, 3),
                ("wallet_balance".into(), customer, 3),
                ("wallet_holds".into(), customer, 3),
            ]
        );
        app.pg.close().await;
        sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
            .execute(&primary)
            .await?;
        Ok(())
    }
}
