//! A single first-offer award per provider account and approved host.
//! Only the authenticated poll path calls this, after capacity verification.
//! Enrollment alone, closed hours, a self-only policy or an idle heartbeat
//! without an approved offer cannot earn credits.
use crate::{App, billing, db, dispatch_profiles::offers_credit_cpu};
use anyhow::{Result, ensure};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{Envelope, verify},
    domain::Template,
    wire::Poll,
};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(super) const BONUS: i64 = 10_000_000;

pub(super) async fn award(
    tx: &mut Transaction<'_, Postgres>,
    app: &App,
    node: Uuid,
    poll: &Poll,
) -> Result<bool> {
    let policy = &poll.policy;
    let owner = policy.owner;
    if !app.contribution_credits
        || !offers_credit_cpu(poll)
        || policy.max_seconds == 0
        || policy.templates.is_empty()
        || policy.images.is_empty()
        || policy.pools.is_empty()
        || !policy.organizations.iter().any(|&id| id != owner)
        || !poll.capacity.limits.valid_host()
        || !poll.capacity.limits.fits(&policy.limits)
    {
        return Ok(false);
    }

    // Keep the frequent, already-funded path to a primary key lookup.
    let funded: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT FROM registration_credits WHERE account=$1)")
            .bind(owner)
            .fetch_one(&mut **tx)
            .await?;
    if funded {
        return Ok(false);
    }
    // The window can close while capacity and prior awards are checked.
    if !db::offer_open(policy, UtcInstant::now()) {
        return Ok(false);
    }

    let shared = sqlx::query(
        "SELECT provider.pool FROM pool_members provider
         JOIN pool_members member USING(pool)
         JOIN accounts other ON other.id=member.account
         JOIN accounts owner ON owner.id=provider.account
         WHERE provider.account=$1 AND member.account<>$1
           AND NOT owner.disabled AND NOT other.disabled
           AND member.account=ANY($2) AND provider.pool=ANY($3)
         LIMIT 1 FOR SHARE SKIP LOCKED",
    )
    .bind(owner)
    .bind(policy.organizations.iter().copied().collect::<Vec<_>>())
    .bind(policy.pools.iter().collect::<Vec<_>>())
    .fetch_optional(&mut **tx)
    .await?;
    if shared.is_none() {
        return Ok(false);
    }

    // A policy naming a missing, revoked, GPU-only or different image is
    // not an offer that a member can actually use on the CPU profile.
    let (names, versions): (Vec<_>, Vec<i32>) = policy
        .templates
        .iter()
        .filter_map(|key| {
            let (name, version) = key.split_once('/')?;
            Some((name, version.parse::<i32>().ok()?))
        })
        .unzip();
    let reviews: Vec<sqlx::types::Json<Envelope>> = sqlx::query_scalar(
        "SELECT c.review FROM unnest($1::text[], $2::int[]) wanted(name,version)
         JOIN catalog c USING(name,version) WHERE NOT c.revoked FOR SHARE OF c SKIP LOCKED",
    )
    .bind(names)
    .bind(versions)
    .fetch_all(&mut **tx)
    .await?;
    if !reviews.iter().any(|review| {
        verify::<Template>(&app.publisher, "catalog", review).is_ok_and(|template| {
            template.validate().is_ok()
                && !template.kind.gpu()
                && policy.images.contains(&template.image)
                && policy.templates.contains(&format!(
                    "{}/{}",
                    template.kind.id(),
                    template.version
                ))
        })
    }) {
        return Ok(false);
    }

    // Both concurrent polls and re-registration compete on durable unique keys.
    let saved = sqlx::query(
        "INSERT INTO registration_credits(account,node,host_fingerprint,report_id,approved_by)
         SELECT n.owner_id,n.id,a.host_fingerprint,r.report_id,a.approved_by
         FROM nodes n JOIN node_capacity_approvals a ON a.node=n.id
         JOIN node_capacity_reports r ON r.node=n.id
         WHERE n.id=$1 AND n.owner_id=$2 AND NOT n.revoked AND NOT n.draining
           AND n.admission_block IS NULL AND n.execution_key IS NOT NULL
           AND r.cpu_matches AND r.reported_at>clock_timestamp()-interval '15 minutes'
           AND r.evidence->>'host_fingerprint'=a.host_fingerprint
         ON CONFLICT DO NOTHING",
    )
    .bind(node)
    .bind(owner)
    .execute(&mut **tx)
    .await?;
    if saved.rows_affected() == 0 {
        return Ok(false);
    }
    ensure!(
        billing::transfer(
            tx,
            &format!("registration/{owner}"),
            "contribution",
            billing::ISSUER,
            owner,
            BONUS,
        )
        .await?,
        "registration journal already exists"
    );
    db::event(
        tx,
        "credits.registration_awarded",
        owner,
        serde_json::json!({"node":node,"microcredits":BONUS,"policy_revision":policy.revision}),
    )
    .await?;
    Ok(true)
}
