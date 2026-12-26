use crate::net::{self, Api};
use anyhow::{Result, anyhow, ensure};
use compute_protocol::{
    clock::UtcInstant,
    domain::JobDef,
    schedule::{ScheduleOptions, Timing},
};
use futures_util::{Stream, StreamExt, stream};
use schemars::{JsonSchema, schema::RootSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

pub(crate) const MAX_BATCH_JOBS: usize = 200;
const BATCH_REQUESTS_IN_FLIGHT: usize = 4;
const MAX_REQUEST_LABEL: usize = 64;

fn valid_request_label(label: &str) -> bool {
    !label.trim().is_empty()
        && label.chars().count() <= MAX_REQUEST_LABEL
        && !label.chars().any(char::is_control)
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Submission {
    #[serde(default, skip_serializing)]
    #[schemars(required, with = "Uuid")]
    pub(crate) request_id: Option<Uuid>,
    /// Optional name for a standalone job or schedule, or for a request in a batch receipt.
    #[serde(default, skip_serializing)]
    #[schemars(length(min = 1, max = "MAX_REQUEST_LABEL"))]
    label: Option<String>,
    pub(crate) job: JobDef,
    pub(crate) timing: Timing,
    #[serde(default)]
    pub(crate) options: ScheduleOptions,
}

impl Submission {
    fn validate(&self) -> Result<()> {
        self.job.validate()?;
        if !matches!(self.timing, Timing::Immediate) {
            self.options.validate()?;
            self.timing.validate()?;
        }
        Ok(())
    }

    pub(crate) async fn send(&self, api: &Api) -> Result<Value> {
        self.validate()?;
        self.send_with_label(api, None, true).await
    }

    pub(crate) fn fingerprint(&self) -> Result<String> {
        let payload = serde_json::to_vec(&(self, self.label.as_deref().map(str::trim)))?;
        Ok(compute_protocol::domain::digest(&payload))
    }

    pub(crate) fn validate_standalone(&self) -> Result<()> {
        if let Some(name) = &self.label {
            ensure!(
                !name.chars().any(char::is_control) && valid_request_label(name.trim()),
                "Enter a job name of 1 to 64 characters without line breaks"
            );
        }
        self.validate()
    }

    pub(crate) async fn send_standalone(&self, api: &Api) -> Result<Value> {
        self.validate_standalone()?;
        self.send_with_label(api, self.label.as_deref().map(str::trim), false)
            .await
    }

    pub(crate) async fn send_recoverably(&self, api: &Api) -> Result<Value> {
        self.validate_standalone()?;
        self.send_with_label(api, self.label.as_deref().map(str::trim), true)
            .await
    }

    async fn send_with_label(&self, api: &Api, label: Option<&str>, track: bool) -> Result<Value> {
        #[derive(Serialize)]
        struct Named<'a, T> {
            definition: &'a T,
            label: &'a str,
        }
        let (response, field): (Value, &str) =
            match (matches!(self.timing, Timing::Immediate), label) {
                (true, Some(label)) => (
                    api.submit_request(
                        "/v1/jobs",
                        &Named {
                            definition: &self.job,
                            label,
                        },
                        self.request_id,
                        track,
                    )
                    .await?,
                    "job",
                ),
                (true, None) => (
                    api.submit_request("/v1/jobs", &self.job, self.request_id, track)
                        .await?,
                    "job",
                ),
                (false, Some(label)) => (
                    api.submit_request(
                        "/v1/schedules",
                        &Named {
                            definition: self,
                            label,
                        },
                        self.request_id,
                        track,
                    )
                    .await?,
                    "schedule",
                ),
                (false, None) => (
                    api.submit_request("/v1/schedules", self, self.request_id, track)
                        .await?,
                    "schedule",
                ),
            };
        if track && response["state"] == "rejected" {
            ensure!(
                matches!(
                    net::response_value::<crate::submission_recovery::Receipt>(&response)?,
                    crate::submission_recovery::Receipt::Rejected { .. }
                ),
                "invalid submission rejection"
            );
            return Ok(response);
        }
        ensure!(
            response[field]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .is_some_and(|id| !id.is_nil()),
            "Pool response did not confirm a {field} ID"
        );
        Ok(response)
    }

    fn pool_request_hash(&self) -> Result<String> {
        let bytes = if matches!(self.timing, Timing::Immediate) {
            serde_jcs::to_vec(&("job", &self.job))?
        } else {
            serde_jcs::to_vec(&("schedule", self))?
        };
        Ok(compute_protocol::domain::digest(&bytes))
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Batch {
    #[schemars(range(min = 1, max = 1))]
    pub(crate) version: u16,
    #[schemars(length(min = 1, max = "MAX_BATCH_JOBS"))]
    pub(crate) requests: Vec<Submission>,
}

pub fn batch_schema() -> RootSchema {
    schema_for!(Batch)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum BatchStatus {
    Accepted { result: Value },
    NotConfirmed { message: String },
    NeedsChanges { message: String },
    Rejected { reason: String, message: String },
    Conflict { message: String },
    Withdrawn { message: String },
}

impl BatchStatus {
    fn from_failure(error: anyhow::Error) -> Self {
        match net::http_error_code(&error, reqwest::StatusCode::CONFLICT) {
            Some("submission_id_conflict") => Self::Conflict {
                message: "This request ID was already used for different content. Use a new ID to submit new work.".into(),
            },
            Some("submission_id_withdrawn") => Self::Withdrawn {
                message: "This request was withdrawn before admission. Use a new ID to submit it again.".into(),
            },
            _ => Self::NotConfirmed {
                message: receipt_message(error),
            },
        }
    }

    fn from_reply(result: Value) -> Result<Self> {
        use crate::submission_recovery::Receipt;

        if result["state"] != "rejected" {
            return Ok(Self::Accepted { result });
        }
        let Receipt::Rejected { reason, message } = net::response_value(&result)? else {
            anyhow::bail!("invalid batch rejection");
        };
        ensure!(
            !reason.is_empty()
                && reason.len() <= 64
                && reason
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
                && !message.trim().is_empty()
                && !message.chars().any(char::is_control),
            "invalid batch rejection"
        );
        Ok(Self::Rejected {
            reason,
            message: message.chars().take(240).collect(),
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct BatchRecord {
    request_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(flatten)]
    status: BatchStatus,
}

struct BatchEntry {
    record: BatchRecord,
    pending: Option<Arc<Submission>>,
}

pub(crate) struct BatchRun {
    pub(crate) id: Uuid,
    pub(crate) revision: u64,
    entries: Vec<BatchEntry>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BatchReference {
    request_id: Uuid,
    request_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

pub(crate) async fn register_pool_batch(
    api: &Api,
    id: Uuid,
    name: Option<&str>,
    requests: &[BatchReference],
) -> Result<bool> {
    #[derive(Deserialize, Serialize)]
    struct Confirmation {
        id: Uuid,
    }
    let body = serde_json::to_vec(&json!({"name":name,"requests":requests}))?;
    match api
        .bytes(
            reqwest::Method::PUT,
            &format!("/v1/batches/{id}"),
            Some((body.into(), "application/json")),
        )
        .await
    {
        Ok(reply) => {
            ensure!(
                net::decode_response::<Confirmation>(&reply)?.id == id,
                "pool batch acknowledgement did not match"
            );
            Ok(true)
        }
        Err(error)
            if net::http_status(&error)
                .is_some_and(|status| matches!(status.as_u16(), 404 | 507)) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct BatchReceipt {
    pub(crate) id: Uuid,
    pub(crate) revision: u64,
    pub(crate) sending: bool,
    pub(crate) accepted: usize,
    pub(crate) retryable: usize,
    pub(crate) total: usize,
    records: Vec<BatchRecord>,
}

#[derive(Default)]
pub(crate) struct BatchExceptionCounts {
    pub(crate) needs_changes: usize,
    pub(crate) rejected: usize,
    pub(crate) conflicts: usize,
    pub(crate) withdrawn: usize,
}

impl BatchReceipt {
    pub(crate) fn exception_counts(&self) -> BatchExceptionCounts {
        let mut counts = BatchExceptionCounts::default();
        for record in &self.records {
            match record.status {
                BatchStatus::NeedsChanges { .. } => counts.needs_changes += 1,
                BatchStatus::Rejected { .. } => counts.rejected += 1,
                BatchStatus::Conflict { .. } => counts.conflicts += 1,
                BatchStatus::Withdrawn { .. } => counts.withdrawn += 1,
                BatchStatus::Accepted { .. } | BatchStatus::NotConfirmed { .. } => {}
            }
        }
        counts
    }

    pub(crate) fn accepted_jobs(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.records.iter().filter_map(|row| match &row.status {
            BatchStatus::Accepted { result } => result["job"].as_str()?.parse().ok(),
            _ => None,
        })
    }

    pub(crate) fn matches_reference(&self, query: &str) -> bool {
        self.id.to_string().contains(query)
            || self.records.iter().any(|row| {
                row.request_id.to_string().contains(query)
                    || row
                        .label
                        .as_ref()
                        .is_some_and(|label| label.to_lowercase().contains(query))
                    || match &row.status {
                        BatchStatus::Accepted { result } => ["job", "schedule"].iter().any(|key| {
                            result[*key]
                                .as_str()
                                .is_some_and(|reference| reference.contains(query))
                        }),
                        _ => false,
                    }
            })
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let mut ids = HashSet::new();
        ensure!(
            !self.id.is_nil()
                && self.revision > 0
                && self.records.len() == self.total
                && (1..=MAX_BATCH_JOBS).contains(&self.total)
                && self.records.iter().all(|row| !row.request_id.is_nil()
                    && ids.insert(row.request_id)
                    && row.label.as_deref().is_none_or(valid_request_label)),
            "invalid stored batch receipt"
        );
        ensure!(
            self.accepted
                == self
                    .records
                    .iter()
                    .filter(|row| matches!(row.status, BatchStatus::Accepted { .. }))
                    .count()
                && self.retryable
                    == self
                        .records
                        .iter()
                        .filter(|row| matches!(row.status, BatchStatus::NotConfirmed { .. }))
                        .count(),
            "invalid stored batch counts"
        );
        Ok(())
    }
}

fn receipt_message(error: anyhow::Error) -> String {
    error.to_string().chars().take(240).collect()
}

impl BatchRun {
    pub(crate) fn pool_references(&self) -> Result<Vec<BatchReference>> {
        self.entries
            .iter()
            .map(|entry| {
                Ok(BatchReference {
                    request_id: entry.record.request_id,
                    label: entry.record.label.clone(),
                    request_hash: entry
                        .pending
                        .as_ref()
                        .map(|request| request.pool_request_hash())
                        .transpose()?,
                })
            })
            .collect()
    }

    pub(crate) fn recovery_bytes(&self) -> Result<Vec<u8>> {
        #[derive(Serialize)]
        struct RecoveryBatch<'a> {
            version: u16,
            requests: Vec<RecoveryRequest<'a>>,
        }

        #[derive(Serialize)]
        struct RecoveryRequest<'a> {
            request_id: Uuid,
            #[serde(skip_serializing_if = "Option::is_none")]
            label: Option<&'a str>,
            #[serde(flatten)]
            request: &'a Submission,
        }

        Ok(serde_json::to_vec(&RecoveryBatch {
            version: 1,
            requests: self
                .entries
                .iter()
                .filter_map(|entry| {
                    Some(RecoveryRequest {
                        request_id: entry.record.request_id,
                        label: entry.record.label.as_deref(),
                        request: entry.pending.as_deref()?,
                    })
                })
                .collect(),
        })?)
    }

    pub(crate) fn restore(receipt: BatchReceipt, requests: Batch) -> Result<Self> {
        receipt.validate()?;
        requests.validate_ids()?;
        let mut sources: BTreeMap<_, _> = requests
            .requests
            .into_iter()
            .map(|request| (request.request_id.expect("validated request ID"), request))
            .collect();
        let mut entries = Vec::with_capacity(receipt.total);
        for record in receipt.records {
            let original = sources.remove(&record.request_id);
            if let Some(original) = &original {
                ensure!(
                    original.label == record.label,
                    "stored request label does not match receipt"
                );
            }
            let pending = match record.status {
                BatchStatus::NotConfirmed { .. } => {
                    Some(Arc::new(original.ok_or_else(|| {
                        anyhow!("missing request for unconfirmed entry")
                    })?))
                }
                _ => None,
            };
            entries.push(BatchEntry { record, pending });
        }
        ensure!(sources.is_empty(), "stored requests do not match receipt");
        Ok(Self {
            id: receipt.id,
            revision: receipt.revision,
            entries,
        })
    }

    pub(crate) fn pending(&self) -> Vec<(usize, Arc<Submission>)> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| Some((index, entry.pending.as_ref()?.clone())))
            .collect()
    }

    pub(crate) fn pending_sends<'a>(
        &self,
        api: &'a Api,
    ) -> impl Stream<Item = (usize, Result<Value>)> + use<'a> {
        // Jobs are admitted independently. Keep the original index for ordered receipts.
        stream::iter(self.pending())
            .map(move |(index, request)| async move { (index, request.send(api).await) })
            .buffer_unordered(BATCH_REQUESTS_IN_FLIGHT)
    }

    pub(crate) fn record(&mut self, index: usize, outcome: Result<Value>) {
        let entry = &mut self.entries[index];
        let status = outcome
            .and_then(BatchStatus::from_reply)
            .unwrap_or_else(BatchStatus::from_failure);
        if !matches!(&status, BatchStatus::NotConfirmed { .. }) {
            entry.pending = None;
        }
        entry.record.status = status;
    }

    pub(crate) fn receipt(&self, sending: bool) -> BatchReceipt {
        BatchReceipt {
            id: self.id,
            revision: self.revision,
            sending,
            accepted: self
                .entries
                .iter()
                .filter(|entry| matches!(entry.record.status, BatchStatus::Accepted { .. }))
                .count(),
            retryable: self
                .entries
                .iter()
                .filter(|entry| entry.pending.is_some())
                .count(),
            total: self.entries.len(),
            records: self
                .entries
                .iter()
                .map(|entry| entry.record.clone())
                .collect(),
        }
    }
}

#[derive(Deserialize)]
struct WalletBalance {
    asset: String,
    available: i64,
    spending_allowances: Option<SpendingAllowances>,
}

#[derive(Deserialize)]
struct SpendingAllowances {
    observed_at: UtcInstant,
    daily: Option<SpendingAllowance>,
    monthly: Option<SpendingAllowance>,
}

#[derive(Deserialize)]
struct SpendingAllowance {
    remaining_base_units: String,
    resets_at: UtcInstant,
    #[serde(default)]
    over_limit: bool,
}

impl SpendingAllowance {
    fn check(&self, required: i128) -> Option<Value> {
        let remaining = self.remaining_base_units.parse::<i128>().ok()?;
        if remaining < 0 {
            return None;
        }
        Some(json!({
            "remaining_base_units": remaining.to_string(),
            "resets_at": self.resets_at,
            "over_limit": self.over_limit,
            "below_immediate_first_attempts": self.over_limit || required > remaining,
        }))
    }
}

impl SpendingAllowances {
    fn check(&self, required: i128) -> Value {
        json!({
            "observed_at": self.observed_at,
            "daily": self.daily.as_ref().and_then(|period| period.check(required)),
            "monthly": self.monthly.as_ref().and_then(|period| period.check(required)),
        })
    }
}

#[derive(Deserialize)]
struct PoolAccess {
    name: String,
    membership: bool,
    own_machines: bool,
}

#[derive(Deserialize)]
struct ReviewPools {
    pools: Vec<PoolAccess>,
}

#[derive(Deserialize)]
struct FitResponse {
    sampled_at: UtcInstant,
    statuses: Vec<String>,
}

#[derive(Default)]
struct ReviewAccount {
    wallets: Option<Vec<WalletBalance>>,
    pools: Option<Vec<PoolAccess>>,
    fit: Option<FitResponse>,
}

impl ReviewAccount {
    fn wallet(&self, asset: &str) -> Option<&WalletBalance> {
        self.wallets
            .as_ref()?
            .iter()
            .find(|wallet| wallet.asset == asset)
    }

    fn available(&self, asset: &str) -> Option<i64> {
        self.wallets
            .as_ref()
            .map(|_| self.wallet(asset).map_or(0, |wallet| wallet.available))
    }

    fn lists_pool(&self, name: &str, asset: &str) -> Option<bool> {
        self.pools.as_ref().map(|pools| {
            pools.iter().any(|pool| {
                pool.name == name
                    && if asset == "owner" {
                        pool.own_machines
                    } else {
                        pool.membership
                    }
            })
        })
    }
}

#[derive(Default)]
struct FundingTotals {
    caps: [i128; 3],
    immediate_first_attempts: i128,
    immediate_first_attempt_count: usize,
}

struct ReviewEntries<'a> {
    valid: Vec<(usize, &'a Submission)>,
    invalid: Vec<Value>,
}

impl Batch {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self> {
        crate::strict_json::parse(bytes).map_err(|error| {
            anyhow!(
                "Invalid batch JSON at line {}, column {}. Use unique field names.",
                error.line(),
                error.column()
            )
        })?;
        serde_json::from_slice(bytes).map_err(|error| anyhow!(
            "Batch does not match the job schema at line {}, column {}. Check the field name, type or required fields.",
            error.line(), error.column()
        ))
    }

    fn validate_ids(&self) -> Result<()> {
        ensure!(
            self.version == 1 && (1..=MAX_BATCH_JOBS).contains(&self.requests.len()),
            "batch version 1 requires 1 to 200 submissions"
        );
        let mut ids = HashSet::new();
        for (index, request) in self.requests.iter().enumerate() {
            ensure!(
                request
                    .request_id
                    .is_some_and(|id| !id.is_nil() && ids.insert(id)),
                "Entry {} requires a unique, non-nil request_id UUID",
                index + 1
            );
            ensure!(
                request.label.as_deref().is_none_or(valid_request_label),
                "Entry {} label must be 1 to {MAX_REQUEST_LABEL} characters without control characters",
                index + 1
            );
        }
        Ok(())
    }

    pub(crate) async fn review(&self, api: &Api) -> Result<Value> {
        self.validate_ids()?;
        let entries = self.review_entries();
        if entries.valid.is_empty() {
            return self.review_with_account(ReviewAccount::default(), entries);
        }
        let definitions = entries
            .valid
            .iter()
            .map(|(_, entry)| &entry.job)
            .collect::<Vec<_>>();
        let timeout = Duration::from_secs(3);
        let (wallets, pools, fit) = tokio::join!(
            tokio::time::timeout(timeout, api.get("/v1/balances")),
            tokio::time::timeout(timeout, api.get::<ReviewPools>("/v1/pools")),
            tokio::time::timeout(
                timeout,
                api.post::<FitResponse>("/v1/pools/fit", &definitions)
            ),
        );
        self.review_with_account(
            ReviewAccount {
                wallets: wallets.ok().and_then(Result::ok),
                pools: pools
                    .ok()
                    .and_then(Result::ok)
                    .map(|response| response.pools),
                fit: fit
                    .ok()
                    .and_then(Result::ok)
                    .filter(|response| response.statuses.len() == entries.valid.len()),
            },
            entries,
        )
    }

    fn review_entries(&self) -> ReviewEntries<'_> {
        let mut valid = Vec::with_capacity(self.requests.len());
        let mut invalid = Vec::new();
        for (index, entry) in self.requests.iter().enumerate() {
            let number = index + 1;
            if let Err(error) = entry.validate() {
                invalid.push(json!({
                    "entry": number, "request_id": entry.request_id, "message": error.to_string()
                }));
            } else {
                valid.push((number, entry));
            }
        }
        ReviewEntries { valid, invalid }
    }

    fn review_with_account(
        &self,
        account: ReviewAccount,
        entries: ReviewEntries<'_>,
    ) -> Result<Value> {
        let mut funding = BTreeMap::<&str, FundingTotals>::new();
        let mut warnings = Vec::new();
        let mut counts = [0; 3];
        let mut fit_entries = Vec::new();
        for (index, &(number, entry)) in entries.valid.iter().enumerate() {
            let bucket = match entry.timing {
                Timing::Immediate => 0,
                Timing::Once { .. } => 1,
                Timing::Cron { .. } => 2,
            };
            counts[bucket] += 1;
            let quote = &entry.job.quote;
            let asset = quote.asset.as_str();
            if let Some(terms) = &quote.gpu_overflow
                && terms.charge_verified_usage
            {
                warnings.push(json!({
                    "entry": number, "request_id": entry.request_id,
                    "code": "gpu_overflow_billable", "asset": asset,
                    "tariff": quote,
                    "retry_board_pricing": terms.retry_board_pricing(),
                }));
            }
            let total = funding.entry(asset).or_default();
            total.caps[bucket] += i128::from(quote.budget);
            let pool = &entry.job.pool;
            let pool_unlisted = account.lists_pool(pool, asset) == Some(false);
            if pool_unlisted {
                warnings.push(json!({
                    "entry": number, "request_id": entry.request_id, "code": "pool_not_listed",
                    "pool": pool, "asset": asset,
                }));
            }
            if let Some(fit) = &account.fit {
                let status = &fit.statuses[index];
                fit_entries.push(
                    json!({"entry": number, "request_id": entry.request_id, "status": status}),
                );
                let duplicate_access_warning =
                    status == "definition_unavailable" && pool_unlisted && asset != "owner";
                if !duplicate_access_warning
                    && !matches!(status.as_str(), "reported_match" | "budget_too_low")
                {
                    warnings.push(json!({
                        "entry": number, "request_id": entry.request_id, "code": "pool_fit",
                        "status": status, "pool": pool,
                    }));
                }
            }
            if asset == "owner" {
                continue;
            }
            let maximum = entry.job.first_maximum()?.total;
            if bucket == 0 && quote.budget >= maximum {
                total.immediate_first_attempts += i128::from(maximum);
                total.immediate_first_attempt_count += 1;
            }
            let available = account.available(asset);
            let warning = if quote.budget < maximum {
                Some("cap_below_first_attempt")
            } else if bucket == 0 && available.is_some_and(|balance| balance < maximum) {
                Some("balance_below_first_attempt")
            } else {
                None
            };
            if let Some(code) = warning {
                warnings.push(json!({
                    "entry": number, "request_id": entry.request_id,
                    "code": code, "asset": asset, "pool": pool,
                    "maximum_per_attempt": maximum.to_string(),
                    "available": available.map(|amount| amount.to_string()),
                }));
            }
        }
        let funding: Vec<_> = funding
            .into_iter()
            .map(|(asset, total)| {
                let [immediate, one_time, recurring] = total.caps;
                let available = (asset != "owner")
                    .then(|| account.available(asset))
                    .flatten();
                let spending_allowances = account
                    .wallet(asset)
                    .and_then(|wallet| wallet.spending_allowances.as_ref())
                    .filter(|_| total.immediate_first_attempt_count > 0)
                    .map(|allowances| allowances.check(total.immediate_first_attempts));
                json!({
                    "asset": asset, "immediate": immediate.to_string(),
                    "one_time": one_time.to_string(),
                    "recurring_per_occurrence": recurring.to_string(),
                    "available": available.map(|amount| amount.to_string()),
                    "immediate_first_attempt_count": total.immediate_first_attempt_count,
                    "immediate_first_attempt_total": total.immediate_first_attempts.to_string(),
                    "balance_below_immediate_first_attempts": available.is_some_and(
                        |balance| total.immediate_first_attempts > i128::from(balance)
                    ),
                    "spending_allowances": spending_allowances,
                })
            })
            .collect();
        Ok(json!({
            "total": self.requests.len(), "immediate": counts[0], "one_time": counts[1],
            "recurring": counts[2], "funding": funding, "invalid": entries.invalid,
            "warnings": warnings, "checked_at": UtcInstant::now(),
            "named_requests": self.requests.iter().enumerate().filter_map(|(index, request)| {
                request.label.as_deref().map(|label| json!({"entry": index + 1, "label": label}))
            }).collect::<Vec<_>>(),
            "balances_checked": account.wallets.is_some(), "pools_checked": account.pools.is_some(),
            "pool_fit": account.fit.map(|fit| json!({"sampled_at": fit.sampled_at, "entries": fit_entries})),
        }))
    }

    pub(crate) fn select_requests(mut self, ids: &[Uuid]) -> Result<Self> {
        self.validate_ids()?;
        ensure!(
            !ids.is_empty() && ids.len() <= self.requests.len(),
            "select 1 to {} request IDs from the original batch",
            self.requests.len()
        );
        let unique: HashSet<_> = ids.iter().copied().collect();
        ensure!(
            unique.len() == ids.len(),
            "selected request IDs must be unique"
        );
        self.requests
            .retain(|request| request.request_id.is_some_and(|id| unique.contains(&id)));
        ensure!(
            self.requests.len() == ids.len(),
            "selected request ID is missing from the original batch"
        );
        Ok(self)
    }

    pub(crate) fn prepare(self) -> Result<BatchRun> {
        self.validate_ids()?;
        let entries = self
            .requests
            .into_iter()
            .map(|request| {
                let request_id = request
                    .request_id
                    .expect("request IDs validated before preparing batch");
                let label = request.label.clone();
                let (status, pending) = match request.validate() {
                    Ok(()) => (
                        BatchStatus::NotConfirmed {
                            message: "No confirmation received yet.".into(),
                        },
                        Some(Arc::new(request)),
                    ),
                    Err(error) => (
                        BatchStatus::NeedsChanges {
                            message: receipt_message(error),
                        },
                        None,
                    ),
                };
                BatchEntry {
                    record: BatchRecord {
                        request_id,
                        label,
                        status,
                    },
                    pending,
                }
            })
            .collect();
        Ok(BatchRun {
            id: Uuid::now_v7(),
            revision: 1,
            entries,
        })
    }

    pub(crate) async fn replay_selection(self, api: &Api) -> Result<Value> {
        let mut run = self.prepare()?;
        let sends = run.pending_sends(api);
        futures_util::pin_mut!(sends);
        while let Some((index, outcome)) = sends.next().await {
            run.record(index, outcome);
        }
        let mut receipt = serde_json::to_value(run.receipt(false))?;
        receipt["pool_registered"] = Value::Bool(false);
        Ok(receipt)
    }
}

/// Submit a versioned batch file using the same path as the desktop and MCP.
pub async fn submit_file(
    api: &Api,
    peer: &std::path::Path,
    file: &std::path::Path,
) -> Result<Value> {
    let batch = Batch::parse(&crate::net::bounded_file(file)?)?;
    crate::batch_journal::submit(api, peer, batch).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_labels_survive_recovery_without_changing_execution_authorization() -> Result<()> {
        let example = include_bytes!("../../../examples/job-batch.json");
        let mut batch = Batch::parse(example)?;
        batch.requests[1].timing = Timing::Cron {
            expression: "0 22 * * *".into(),
            timezone: "America/Vancouver".into(),
        };
        for request in &mut batch.requests {
            let hash = request.pool_request_hash()?;
            request.label = Some("Compare baseline".into());
            assert_eq!(request.pool_request_hash()?, hash);
            assert!(serde_json::to_value(request)?.get("label").is_none());
        }
        let mut run = batch.prepare()?;
        run.record(0, Ok(json!({"job": Uuid::new_v4()})));
        let receipt = run.receipt(false);
        assert!(receipt.matches_reference("compare baseline"));
        let records = serde_json::to_value(&receipt)?;
        assert_eq!(records["records"][0]["label"], "Compare baseline");
        let recovered = BatchRun::restore(receipt, Batch::parse(&run.recovery_bytes()?)?)?;
        let pending = recovered.pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1.label.as_deref(), Some("Compare baseline"));
        Ok(())
    }

    #[test]
    fn batch_rejects_blank_long_or_control_character_labels() -> Result<()> {
        let example = include_bytes!("../../../examples/job-batch.json");
        for label in [" ".into(), "🙂".repeat(65), "line\nbreak".into()] {
            let mut batch = Batch::parse(example)?;
            batch.requests[1].label = Some(label);
            assert!(
                batch
                    .validate_ids()
                    .unwrap_err()
                    .to_string()
                    .contains("Entry 2 label")
            );
        }
        let mut batch = Batch::parse(example)?;
        batch.requests[1].label = Some("🙂".repeat(64));
        batch.validate_ids()?;
        Ok(())
    }

    #[test]
    fn recovery_preserves_confirmed_and_invalid_entries() -> Result<()> {
        let example = include_bytes!("../../../examples/job-batch.json");
        let mut batch = Batch::parse(example)?;
        let mut invalid = batch.requests.pop().unwrap();
        invalid.job.retries = 4;
        let mut unconfirmed = Batch::parse(example)?.requests.pop().unwrap();
        unconfirmed.request_id = Some(Uuid::new_v4());
        batch.requests.extend([invalid, unconfirmed]);
        let mut run = batch.prepare()?;
        let pending = run.pending();
        assert_eq!(
            pending.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            [0, 2]
        );
        run.record(0, Ok(json!({"job":"existing"})));
        run.record(2, Err(anyhow!("response interrupted")));
        let pending = run.pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, 2);
        let initial = serde_json::to_value(run.receipt(false))?;
        assert_eq!(initial["records"][1]["status"], "needs_changes");
        assert_eq!(initial["retryable"], 1);
        run.record(2, Ok(json!({"job":"recovered"})));
        let recovered = serde_json::to_value(run.receipt(false))?;
        assert_eq!(initial["records"][0], recovered["records"][0]);
        assert_eq!(initial["records"][1], recovered["records"][1]);
        assert_eq!(recovered["records"][2]["result"]["job"], "recovered");
        assert!(run.pending().is_empty());
        Ok(())
    }

    #[test]
    fn selects_exact_original_requests_for_mcp_recovery() -> Result<()> {
        let example = include_bytes!("../../../examples/job-batch.json");
        let batch = Batch::parse(example)?;
        let id = batch.requests[1].request_id.unwrap();
        let original = serde_jcs::to_vec(&batch.requests[1])?;
        let selected = batch.select_requests(&[id])?;
        assert_eq!(selected.requests.len(), 1);
        assert_eq!(selected.requests[0].request_id, Some(id));
        assert_eq!(serde_jcs::to_vec(&selected.requests[0])?, original);
        assert!(Batch::parse(example)?.select_requests(&[id, id]).is_err());
        assert!(
            Batch::parse(example)?
                .select_requests(&[Uuid::new_v4()])
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn batch_review_counts_one_shard_of_the_job_minimum_at_first_dispatch() -> Result<()> {
        let mut batch = Batch::parse(include_bytes!("../../../examples/job-batch.json"))?;
        batch.requests.truncate(1);
        let job = &mut batch.requests[0].job;
        job.quote.asset = "contribution".into();
        job.quote.meter = "cpu-v3".into();
        job.quote.cpu_rate = 30;
        job.quote.budget = 1_000_000;
        job.tasks.push(job.tasks[0].clone());
        job.validate()?;
        let report = batch.review_with_account(ReviewAccount::default(), batch.review_entries())?;
        assert_eq!(
            report["funding"][0]["immediate_first_attempt_total"],
            "500000"
        );
        Ok(())
    }

    #[test]
    fn reviews_exact_funding_pool_access_and_failed_lookups() -> Result<()> {
        let mut batch = Batch::parse(include_bytes!("../../../examples/job-batch.json"))?;
        for request in &mut batch.requests {
            request.timing = Timing::Immediate;
            request.job.quote.asset = "contribution".into();
            request.job.quote.cpu_rate = 2_500;
            request.job.quote.budget = 1_000_000;
        }
        batch.requests[0].job.pool = "private".into();
        let account = ReviewAccount {
            wallets: Some(vec![WalletBalance {
                asset: "contribution".into(),
                available: 600_000,
                spending_allowances: None,
            }]),
            pools: Some(vec![PoolAccess {
                name: "demo".into(),
                membership: true,
                own_machines: false,
            }]),
            fit: None,
        };
        let report = batch.review_with_account(account, batch.review_entries())?;
        assert_eq!(
            report["funding"][0]["immediate_first_attempt_total"],
            "910000"
        );
        assert_eq!(
            report["funding"][0]["balance_below_immediate_first_attempts"],
            true
        );
        assert_eq!(report["warnings"][0]["entry"], 1);
        assert_eq!(report["warnings"][0]["code"], "pool_not_listed");
        assert_eq!(report["warnings"].as_array().unwrap().len(), 1);

        batch.requests[0].job.quote.budget = 1;
        batch.requests[1].job.retries = 4;
        let offline =
            batch.review_with_account(ReviewAccount::default(), batch.review_entries())?;
        assert_eq!(
            offline["invalid"][0]["message"],
            "retries must be between 0 and 3"
        );
        assert_eq!(offline["warnings"][0]["code"], "cap_below_first_attempt");
        assert_eq!(offline["warnings"][0]["maximum_per_attempt"], "455000");
        assert_eq!(offline["pools_checked"], false);
        assert_eq!(offline["balances_checked"], false);
        assert!(offline["funding"][0]["available"].is_null());
        Ok(())
    }

    #[test]
    fn checks_shared_allowances_for_immediate_paid_attempts() -> Result<()> {
        let example = include_bytes!("../../../examples/job-batch.json");
        let mut batch = Batch::parse(example)?;
        for request in &mut batch.requests {
            request.job.quote.asset = "contribution".into();
            request.job.quote.cpu_rate = 2_500;
            request.job.quote.budget = 1_000_000;
        }
        let mut more = Batch::parse(example)?.requests;
        more[0].job.quote.asset = "contribution".into();
        more[0].job.quote.cpu_rate = 5_000;
        more[0].job.quote.budget = 1_000_000;
        more[0].timing = Timing::Cron {
            expression: "0 9 * * *".into(),
            timezone: "America/Vancouver".into(),
        };
        more[1].job.quote.asset = "purchased-usd".into();
        more[1].job.quote.cpu_rate = 0;
        for request in &mut more {
            request.request_id = Some(Uuid::new_v4());
        }
        batch.requests.extend(more);
        let observed_at = "2026-12-04T12:00:00Z".parse()?;
        let period = |remaining: &str, over_limit| SpendingAllowance {
            remaining_base_units: remaining.into(),
            resets_at: observed_at,
            over_limit,
        };
        let account = ReviewAccount {
            wallets: Some(vec![
                WalletBalance {
                    asset: "contribution".into(),
                    available: 1_000_000,
                    spending_allowances: Some(SpendingAllowances {
                        observed_at,
                        daily: Some(period("909999", false)),
                        monthly: Some(period("910000", false)),
                    }),
                },
                WalletBalance {
                    asset: "purchased-usd".into(),
                    available: 0,
                    spending_allowances: Some(SpendingAllowances {
                        observed_at,
                        daily: Some(period("0", true)),
                        monthly: Some(period("invalid", false)),
                    }),
                },
            ]),
            ..ReviewAccount::default()
        };
        let report = batch.review_with_account(account, batch.review_entries())?;
        assert_eq!(report["immediate"], 3);
        assert_eq!(report["recurring"], 1);
        assert_eq!(report["invalid"], json!([]));
        let credits = &report["funding"][0];
        assert_eq!(credits["immediate_first_attempt_count"], 2);
        assert_eq!(credits["immediate_first_attempt_total"], "910000");
        assert_eq!(credits["recurring_per_occurrence"], "1000000");
        assert_eq!(credits["balance_below_immediate_first_attempts"], false);
        let periods = &credits["spending_allowances"];
        assert_eq!(periods["daily"]["remaining_base_units"], "909999");
        assert_eq!(periods["daily"]["below_immediate_first_attempts"], true);
        assert_eq!(periods["monthly"]["below_immediate_first_attempts"], false);
        let cash = &report["funding"][1];
        assert_eq!(cash["immediate_first_attempt_count"], 1);
        assert_eq!(cash["immediate_first_attempt_total"], "0");
        assert_eq!(
            cash["spending_allowances"]["daily"]["below_immediate_first_attempts"],
            true
        );
        assert!(cash["spending_allowances"]["monthly"].is_null());
        Ok(())
    }

    #[test]
    fn keeps_review_results_on_original_file_entries() -> Result<()> {
        let mut batch = Batch::parse(include_bytes!("../../../examples/job-batch.json"))?;
        batch.requests[0].job.retries = 4;
        let account = ReviewAccount {
            fit: Some(FitResponse {
                sampled_at: UtcInstant::now(),
                statuses: vec!["no_policy_match".into()],
            }),
            ..ReviewAccount::default()
        };
        let report = batch.review_with_account(account, batch.review_entries())?;
        assert_eq!(report["invalid"][0]["entry"], 1);
        assert_eq!(report["pool_fit"]["entries"][0]["entry"], 2);
        assert_eq!(
            report["pool_fit"]["entries"][0]["request_id"],
            json!(batch.requests[1].request_id)
        );
        assert_eq!(report["warnings"][0]["entry"], 2);
        assert_eq!(report["warnings"][0]["status"], "no_policy_match");
        Ok(())
    }

    #[test]
    fn rejects_duplicate_nested_fields_and_preserves_large_caps() -> Result<()> {
        let sample = include_str!("../../../examples/job-batch.json");
        let duplicate = sample.replacen("\"budget\": 0", r#""budget": 0, "budg\u0065t": 100"#, 1);
        assert_ne!(duplicate, sample);
        assert!(Batch::parse(duplicate.as_bytes()).is_err());

        let mut batch = Batch::parse(sample.as_bytes())?;
        let first = &mut batch.requests[0];
        first.job.quote.asset = "contribution".into();
        first.job.quote.budget = i64::MAX;
        let definition = serde_json::to_value(&first.job)?;
        let recurring = Submission {
            request_id: Some(Uuid::new_v4()),
            label: None,
            job: serde_json::from_value(definition.clone())?,
            timing: Timing::Cron {
                expression: "0 22 * * *".into(),
                timezone: "America/Vancouver".into(),
            },
            options: ScheduleOptions::default(),
        };
        batch.requests.push(recurring);
        let mut another = serde_json::to_value(&batch.requests[0])?;
        another["request_id"] = json!(Uuid::new_v4());
        another["job"] = definition;
        batch.requests.push(serde_json::from_value(another)?);
        batch.requests[1].job.retries = 4;

        let report = batch.review_with_account(ReviewAccount::default(), batch.review_entries())?;
        assert_eq!(report["total"], 4);
        assert_eq!(report["immediate"], 2);
        assert_eq!(report["recurring"], 1);
        assert_eq!(report["invalid"][0]["entry"], 2);
        assert_eq!(report["funding"][0]["immediate"], "18446744073709551614");
        assert_eq!(
            report["funding"][0]["recurring_per_occurrence"],
            "9223372036854775807"
        );
        assert_eq!(report["funding"].as_array().unwrap().len(), 1);
        Ok(())
    }

    #[test]
    fn documented_batch_is_valid_and_duplicate_ids_are_rejected() -> Result<()> {
        let sample = include_str!("../../../examples/job-batch.json");
        let documented_schema: Value =
            serde_json::from_str(include_str!("../../../examples/job-batch.schema.json"))?;
        assert_eq!(documented_schema, json!(batch_schema()));
        let mut batch: Batch = serde_json::from_str(sample)?;
        batch.validate_ids()?;
        for request in &batch.requests {
            request.job.validate()?;
        }
        batch.requests[1].request_id = batch.requests[0].request_id;
        assert!(batch.validate_ids().is_err());
        let mut larger: Value = serde_json::from_str(sample)?;
        let requests = larger["requests"].as_array_mut().unwrap();
        let sample = requests[0].clone();
        requests.clear();
        for _ in 0..MAX_BATCH_JOBS {
            let mut request = sample.clone();
            request["request_id"] = json!(Uuid::new_v4());
            requests.push(request);
        }
        let mut batch: Batch = serde_json::from_value(larger)?;
        batch.validate_ids()?;
        let mut overflow: Submission = serde_json::from_value(sample)?;
        overflow.request_id = Some(Uuid::new_v4());
        batch.requests.push(overflow);
        assert!(batch.validate_ids().is_err());
        Ok(())
    }
}
