use compute_protocol::{
    clock::UtcInstant,
    domain::{JobDef, Manifest, Policy, PolicyEvaluator, Template},
    wire::Capacity,
};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use time::Duration;
use uuid::Uuid;

pub(crate) const ONLINE_WINDOW_SECONDS: i32 = 30;

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct PoolAccess {
    pub name: String,
    pub membership: bool,
    pub own_machines: bool,
}

pub(crate) async fn pools(db: &mut PgConnection, tenant: Uuid) -> sqlx::Result<Vec<PoolAccess>> {
    sqlx::query_as(
        "SELECT name, bool_or(membership) AS membership, bool_or(own_machines) AS own_machines
         FROM (
             SELECT pool AS name, true AS membership, false AS own_machines
             FROM pool_members WHERE account=$1
             UNION ALL
             SELECT jsonb_array_elements_text(reported_policy->'pools'), false, true
             FROM nodes WHERE owner_id=$1 AND NOT revoked
                 AND reported_policy->'assets' ? 'owner'
                 AND reported_policy->'organizations' ? ($1::uuid::text)
         ) AS access GROUP BY name ORDER BY name",
    )
    .bind(tenant)
    .fetch_all(db)
    .await
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FitStatus {
    ProfileUnavailable,
    FundingUnavailable,
    BudgetTooLow,
    NoRecentReport,
    OwnedRuntimeUnavailable,
    NoPolicyMatch,
    ReportedMatch,
    SampleInconclusive,
    DefinitionUnavailable,
}

#[derive(Serialize)]
pub(crate) struct PoolFit {
    status: FitStatus,
    sampled_at: UtcInstant,
}

/// Compare a validated quote against recent reports without reserving a slot or
/// returning provider identities or policy contents.
pub(crate) async fn pool_fit(
    db: &mut PgConnection,
    tenant: Uuid,
    job: &JobDef,
    template: Template,
    maximum: i64,
    app: &crate::App,
) -> sqlx::Result<PoolFit> {
    let mut sample = PoolFitSample::new(tenant);
    let status = sample.check(db, job, template, maximum, app).await?;
    Ok(PoolFit {
        status,
        sampled_at: sample.sampled_at,
    })
}

const REPORT_LIMIT: usize = 128;
type ProviderReport = (
    Uuid,
    sqlx::types::Json<Policy>,
    sqlx::types::Json<Capacity>,
    bool,
);

struct PoolReports {
    pool: String,
    asset: String,
    reports: Vec<ProviderReport>,
    empty_status: FitStatus,
}

/// Keep one pool and payment asset in memory. Batch review groups jobs by
/// this scope, so the same provider reports can be checked against each job.
pub(crate) struct PoolFitSample {
    tenant: Uuid,
    pub(crate) sampled_at: UtcInstant,
    cached: Option<PoolReports>,
}

impl PoolFitSample {
    pub(crate) fn new(tenant: Uuid) -> Self {
        Self {
            tenant,
            sampled_at: UtcInstant::now(),
            cached: None,
        }
    }

    pub(crate) async fn check(
        &mut self,
        db: &mut PgConnection,
        job: &JobDef,
        template: Template,
        maximum: i64,
        app: &crate::App,
    ) -> sqlx::Result<FitStatus> {
        let tenant = self.tenant;
        let sampled_at = self.sampled_at;
        let status = if !crate::dispatch_profiles::qualified(app, job) {
            FitStatus::ProfileUnavailable
        } else if !crate::dispatch_profiles::funding_available(app, &job.quote.asset) {
            FitStatus::FundingUnavailable
        } else if maximum > job.quote.budget {
            FitStatus::BudgetTooLow
        } else {
            let attempt = Uuid::nil();
            let shard = &job.tasks[0];
            let result_recipient = sqlx::query_scalar::<_, String>(
            "SELECT recipient FROM artifacts WHERE tenant=$1 AND sha=$2 AND recipient IS NOT NULL",
        )
        .bind(tenant)
        .bind(&shard.input_sha256)
        .fetch_optional(&mut *db)
        .await?;
            let Some(result_recipient) = result_recipient else {
                return Ok(FitStatus::SampleInconclusive);
            };
            // Use the dispatch policy predicate. This value is never signed, persisted
            // as an attempt, or delivered to a provider.
            let probe = Manifest {
                credit_share: job.quote.credit_share(0, job.tasks.len()),
                protocol: compute_protocol::PROTOCOL,
                node: Uuid::nil(),
                tenant,
                job: Uuid::nil(),
                occurrence: Uuid::nil(),
                task: Uuid::nil(),
                attempt,
                fence: 1,
                template,
                shard: shard.clone(),
                pool: job.pool.clone(),
                isolation: job.isolation.clone(),
                resources: job.resources.clone(),
                gpu_vram_mib: job.gpu_vram_mib,
                gpu_uuids: vec![],
                quote: job.quote.clone(),
                max_output_bytes: job.max_output_bytes,
                output: format!("attempts/{tenant}/{attempt}/result"),
                timeout_s: job.timeout_s,
                recovery_s: app.recovery_s,
                result_recipient,
                issued: sampled_at,
                launch_by: sampled_at + Duration::seconds(crate::db::LAUNCH_GRACE_SECONDS),
                expires: sampled_at
                    + Duration::seconds(i64::from(job.timeout_s) + crate::db::LAUNCH_GRACE_SECONDS),
            };
            self.check_reports(db, app, probe).await?
        };
        Ok(status)
    }

    async fn check_reports(
        &mut self,
        db: &mut PgConnection,
        app: &crate::App,
        mut probe: Manifest,
    ) -> sqlx::Result<FitStatus> {
        if self
            .cached
            .as_ref()
            .is_none_or(|cache| cache.pool != probe.pool || cache.asset != probe.quote.asset)
        {
            let reports = load_reports(db, &probe).await?;
            let empty_status = if reports.is_empty()
                && probe.quote.asset == "owner"
                && owned_runtime_outage(db, probe.tenant, &probe.pool)
                    .await?
                    .is_some()
            {
                FitStatus::OwnedRuntimeUnavailable
            } else {
                FitStatus::NoRecentReport
            };
            self.cached = Some(PoolReports {
                pool: probe.pool.clone(),
                asset: probe.quote.asset.clone(),
                reports,
                empty_status,
            });
        }
        let sample = self.cached.as_ref().expect("sample initialized");
        let reports = &sample.reports;
        if reports.is_empty() {
            return Ok(sample.empty_status);
        }
        for (node, policy, inventory, gpu_matched) in reports.iter().take(REPORT_LIMIT) {
            if probe.resources.gpus == 1 {
                if !*gpu_matched
                    || !crate::dispatch_profiles::valid_inventory(app, *node, inventory)
                {
                    continue;
                }
                probe.node = *node;
                let minimum = compute_protocol::gpu_memory::start_vram_mib(
                    probe
                        .gpu_vram_mib
                        .unwrap_or(compute_protocol::gpu_memory::DEFAULT_VRAM_REQUIREMENT_MIB),
                );
                let Some(id) = inventory.gpu_uuids.iter().find(|id| {
                    policy.gpu_uuids.contains(*id)
                        && inventory
                            .gpu_free_mib
                            .get(*id)
                            .is_some_and(|mib| *mib >= minimum)
                }) else {
                    continue;
                };
                probe.gpu_uuids = vec![id.clone()];
            } else if !probe.quote.class(false).allows_cpu(&inventory.arch) {
                continue;
            }
            if inventory.profiles.contains(&probe.isolation)
                && probe.resources.fits(&inventory.limits)
                && policy.evaluate(&probe, probe.issued).is_ok()
            {
                return Ok(FitStatus::ReportedMatch);
            }
        }
        Ok(if reports.len() > REPORT_LIMIT {
            FitStatus::SampleInconclusive
        } else {
            FitStatus::NoPolicyMatch
        })
    }
}

/// Report only an owner's pool with a fresh runtime failure and no fresh
/// qualified offer. A past policy establishes pool scope, not job compatibility.
pub(crate) async fn owned_runtime_outage(
    db: &mut PgConnection,
    tenant: Uuid,
    pool: &str,
) -> sqlx::Result<Option<UtcInstant>> {
    sqlx::query_scalar(
        "WITH scoped AS MATERIALIZED (
           SELECT n.admission_block,n.admission_block_at,n.capacity_reported_at,n.offer_assets
           FROM nodes n JOIN accounts a ON a.id=n.owner_id AND NOT a.disabled
           JOIN node_capacity_review r ON r.node=n.id AND r.review_state='approved'
           WHERE n.owner_id=$1 AND NOT n.revoked AND NOT n.draining AND n.execution_key IS NOT NULL
             AND n.reported_policy->'assets' ? 'owner' AND n.reported_policy->'pools' ? $2
             AND n.reported_policy->'organizations' ? ($1::uuid::text)
             AND n.last_seen > statement_timestamp()-make_interval(secs=>$3)
         )
         SELECT CASE WHEN NOT COALESCE(bool_or(
             offer_assets @> ARRAY['owner']::text[]
             AND capacity_reported_at > statement_timestamp()-make_interval(secs=>$3)),false)
           THEN max(admission_block_at) FILTER (
             WHERE admission_block='runtime_unavailable'
               AND admission_block_at > statement_timestamp()-make_interval(secs=>$3)) END
         FROM scoped",
    )
    .bind(tenant)
    .bind(pool)
    .bind(f64::from(ONLINE_WINDOW_SECONDS))
    .fetch_one(db)
    .await
}

async fn load_reports(
    db: &mut PgConnection,
    probe: &Manifest,
) -> sqlx::Result<Vec<ProviderReport>> {
    sqlx::query_as(
        "SELECT n.id, n.reported_policy, n.inventory, r.gpu_review_state='matched' FROM nodes n
         JOIN accounts a ON a.id=n.owner_id AND NOT a.disabled
         JOIN node_capacity_review r ON r.node=n.id AND r.review_state='approved'
         WHERE NOT n.revoked AND NOT n.draining AND n.execution_key IS NOT NULL
           AND n.capacity_reported_at >= $4::timestamptz - make_interval(secs=>$5)
           AND n.reported_policy IS NOT NULL AND n.inventory IS NOT NULL
  AND n.offer_assets @> ARRAY[$2]::text[]

           AND n.reported_policy->'pools' ? $3
           AND (($2='owner' AND n.owner_id=$1) OR
                ($2<>'owner' AND n.owner_id<>$1
                 AND n.offer_accounts @> ARRAY[$1]::uuid[]
                 AND n.offer_assets @> ARRAY[$2]::text[]
                 AND n.offer_pools @> ARRAY[$3]::text[]
                 AND EXISTS (SELECT 1 FROM pool_members m WHERE m.account=n.owner_id AND m.pool=$3)))
         ORDER BY n.capacity_reported_at DESC, n.id LIMIT $6",
    )
    .bind(probe.tenant)
    .bind(&probe.quote.asset)
    .bind(&probe.pool)
    .bind(probe.issued)
    .bind(f64::from(ONLINE_WINDOW_SECONDS))
    .bind((REPORT_LIMIT + 1) as i64)
    .fetch_all(db)
    .await
}

pub(crate) async fn page(
    db: &mut PgConnection,
    app: &crate::App,
    account: Uuid,
    after: Option<Uuid>,
    include_shared: bool,
) -> sqlx::Result<Value> {
    // Share only the matching nodes of each owner. A shared owner with a
    // second private provider must never expose that provider's capacity.
    let (mut providers, sampled_at, totals): (Vec<Value>, UtcInstant, Value) = sqlx::query_as(
        "WITH visible AS (
           SELECT n.owner_id AS account,a.name AS owner,(n.owner_id=$1) AS mine,
             n.inventory->'limits' AS limits,
             CASE WHEN n.owner_id=$1 THEN COALESCE(jsonb_array_length(n.inventory->'gpu_uuids'),0) ELSE 0 END AS gpus,
             NOT a.disabled AND NOT n.draining
               AND COALESCE(n.capacity_reported_at > statement_timestamp()-make_interval(secs=>$4),false)
               AS online
           FROM nodes n JOIN accounts a ON a.id=n.owner_id
             WHERE NOT n.revoked
             AND (n.owner_id=$1 OR (
                $3 AND NOT a.disabled AND NOT n.draining AND n.offer_accounts @> ARRAY[$1]::uuid[]
                AND n.capacity_reported_at > statement_timestamp()-make_interval(secs=>$4)
                AND n.offer_assets @> ARRAY['contribution']
                AND EXISTS (
                    SELECT 1 FROM pool_members viewer JOIN pool_members provider USING(pool)
                    WHERE viewer.account=$1 AND provider.account=n.owner_id AND viewer.pool=ANY(n.offer_pools)
                )
             ))
         ), summary AS (
           SELECT account,owner,mine,count(*) AS providers,count(*) FILTER(WHERE online) AS online_providers,
             COALESCE(sum((limits->>'cpu_millis')::bigint),0) AS cpu_millis,
             COALESCE(sum((limits->>'cpu_millis')::bigint) FILTER(WHERE online),0) AS online_cpu_millis,
             COALESCE(sum(gpus),0) AS gpus,COALESCE(sum(gpus) FILTER(WHERE online),0) AS online_gpus,
             COALESCE(sum((limits->>'ram_mib')::bigint),0) AS ram_mib,
             COALESCE(sum((limits->>'ram_mib')::bigint) FILTER(WHERE online),0) AS online_ram_mib,
             COALESCE(sum((limits->>'scratch_mib')::bigint),0) AS scratch_mib,
             COALESCE(sum((limits->>'scratch_mib')::bigint) FILTER(WHERE online),0) AS online_scratch_mib
             FROM visible GROUP BY account,owner,mine
         )
         SELECT ARRAY(
             SELECT to_jsonb(s) FROM summary s WHERE $2::uuid IS NULL OR s.account>$2 ORDER BY s.account LIMIT 51
           ), statement_timestamp(),
           (SELECT jsonb_build_object(
              'providers',COALESCE(sum(providers),0),'online_providers',COALESCE(sum(online_providers),0),
              'cpu_millis',COALESCE(sum(cpu_millis),0),'online_cpu_millis',COALESCE(sum(online_cpu_millis),0),
              'gpus',COALESCE(sum(gpus),0),'online_gpus',COALESCE(sum(online_gpus),0),
              'ram_mib',COALESCE(sum(ram_mib),0),'online_ram_mib',COALESCE(sum(online_ram_mib),0)
            ) FROM summary)",
    )
    .bind(account)
    .bind(after)
    .bind(include_shared && app.contribution_credits)
    .bind(f64::from(ONLINE_WINDOW_SECONDS))
    .fetch_one(db)
    .await?;
    let next = (providers.len() > 50).then(|| providers[49]["account"].clone());
    providers.truncate(50);
    Ok(json!({
        "providers":providers,"next":next,"sampled_at":sampled_at,"online_window_seconds":ONLINE_WINDOW_SECONDS,
        "totals":totals,
        "dispatch_profiles":crate::dispatch_profiles::report(app),
    }))
}
