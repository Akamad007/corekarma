use crate::{
    local_journal::{self, read_optional},
    net::Api,
    submission::{Batch, BatchReceipt, BatchReference, BatchRun, register_pool_batch},
};
use anyhow::{Context, Result, ensure};
use compute_protocol::clock::UtcInstant;
use compute_protocol::domain::{MAX_BLOB, digest, hash_ok};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const VERSION: u16 = 1;
const MAX_RECEIPT_BYTES: usize = 1024 * 1024;
const MAX_REQUEST_BYTES: usize = 2 * MAX_BLOB;
const HISTORY_PAGE_SIZE: usize = 12;
pub(crate) const MAX_BATCH_NAME: usize = 80;

pub(crate) async fn submit(api: &Api, peer: &Path, batch: Batch) -> Result<serde_json::Value> {
    let run = batch.prepare()?;
    let journal = BatchJournal::connect(peer, api).await?;
    let _operation = journal.try_lock()?.ok_or(BatchConflict::Busy)?;
    let entry = journal.begin(&run, None)?;
    Ok(serde_json::to_value(
        journal.send_pending(api, entry, run).await?,
    )?)
}

pub(crate) struct BatchJournal {
    directory: PathBuf,
    namespace: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    version: u16,
    namespace: String,
    requests_sha256: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    created_at: Option<UtcInstant>,
    #[serde(default)]
    pool_requests: Vec<BatchReference>,
    #[serde(default)]
    pool_registered: bool,
    pub(crate) receipt: BatchReceipt,
}

#[derive(Serialize)]
pub(crate) struct SavedReceipt {
    #[serde(flatten)]
    receipt: BatchReceipt,
    name: Option<String>,
    created_at: Option<UtcInstant>,
    pool_registered: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReceiptId {
    pub(crate) id: Uuid,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum HistoryStatus {
    Unconfirmed,
    NeedsChanges,
    FullyAccepted,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct HistoryQuery {
    #[schemars(length(max = 120))]
    q: Option<String>,
    status: Option<HistoryStatus>,
    before: Option<Uuid>,
}

#[derive(Serialize)]
struct HistoryRow {
    id: Uuid,
    name: Option<String>,
    created_at: Option<UtcInstant>,
    accepted: usize,
    unconfirmed: usize,
    needs_changes: usize,
    rejected: usize,
    conflicts: usize,
    withdrawn: usize,
    total: usize,
}

#[derive(Serialize)]
pub(crate) struct HistoryPage {
    receipts: Vec<HistoryRow>,
    next_before: Option<Uuid>,
    unavailable: usize,
}

impl Entry {
    fn saved(self, sending: bool) -> SavedReceipt {
        let mut receipt = self.receipt;
        receipt.sending = sending;
        SavedReceipt {
            receipt,
            name: self.name,
            created_at: self.created_at,
            pool_registered: self.pool_registered,
        }
    }

    fn matches(&self, query: &str, status: Option<&HistoryStatus>) -> bool {
        let receipt = &self.receipt;
        let status_matches = match status {
            None => true,
            Some(HistoryStatus::Unconfirmed) => receipt.retryable > 0,
            Some(HistoryStatus::NeedsChanges) => {
                receipt.total > receipt.accepted + receipt.retryable
            }
            Some(HistoryStatus::FullyAccepted) => receipt.accepted == receipt.total,
        };
        status_matches
            && (query.is_empty()
                || self
                    .name
                    .as_ref()
                    .is_some_and(|name| name.to_lowercase().contains(query))
                || receipt.matches_reference(query))
    }

    fn summary(self) -> HistoryRow {
        let counts = self.receipt.exception_counts();
        HistoryRow {
            id: self.receipt.id,
            name: self.name,
            created_at: self.created_at,
            accepted: self.receipt.accepted,
            unconfirmed: self.receipt.retryable,
            needs_changes: counts.needs_changes,
            rejected: counts.rejected,
            conflicts: counts.conflicts,
            withdrawn: counts.withdrawn,
            total: self.receipt.total,
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReceiptRevision {
    id: Uuid,
    revision: u64,
}

#[derive(Debug)]
pub(crate) enum BatchConflict {
    Busy,
    Changed,
}

impl std::fmt::Display for BatchConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Busy => {
                "Another batch operation is in progress. Wait for it to finish before retrying."
            }
            Self::Changed => "This batch receipt has changed. Open it again before retrying.",
        })
    }
}

impl std::error::Error for BatchConflict {}

impl BatchJournal {
    pub(crate) async fn connect(peer_dir: &Path, api: &Api) -> Result<Self> {
        Self::open(peer_dir, local_journal::account_namespace(api).await?)
    }

    pub(crate) fn open(peer_dir: &Path, namespace: String) -> Result<Self> {
        let directory = local_journal::account_directory(peer_dir, &namespace, "batch")?;
        Ok(Self {
            directory,
            namespace,
        })
    }

    pub(crate) fn try_lock(&self) -> Result<Option<local_journal::OperationLock>> {
        local_journal::try_lock(&self.directory.join("lock"))
    }

    fn receipt_path(&self, id: Uuid) -> PathBuf {
        if id.get_version_num() == 7 {
            self.directory.join(format!("receipt-{id}.json"))
        } else {
            self.directory.join("receipt.json")
        }
    }

    fn read_receipt(&self, path: &Path) -> Result<Option<Entry>> {
        let Some(bytes) = read_optional(path, MAX_RECEIPT_BYTES)? else {
            return Ok(None);
        };
        let entry: Entry = serde_json::from_slice(&bytes).context("read local batch receipt")?;
        ensure!(
            entry.version == VERSION && entry.namespace == self.namespace,
            "batch receipt belongs to a different version or account"
        );
        ensure!(
            entry.name.as_deref().is_none_or(valid_batch_name),
            "invalid batch receipt name"
        );
        ensure!(
            match &entry.requests_sha256 {
                Some(hash) => entry.receipt.retryable > 0 && hash_ok(hash),
                None => entry.receipt.retryable == 0,
            },
            "invalid batch recovery reference"
        );
        entry.receipt.validate()?;
        Ok(Some(entry))
    }

    fn get(&self, id: Uuid) -> Result<Option<Entry>> {
        let entry = self.read_receipt(&self.receipt_path(id))?;
        if id.get_version_num() != 7 {
            return Ok(entry.filter(|entry| entry.receipt.id == id));
        }
        ensure!(
            entry.as_ref().is_none_or(|entry| entry.receipt.id == id),
            "batch receipt file does not match its ID"
        );
        Ok(entry)
    }

    fn new_ids(&self) -> Result<Vec<Uuid>> {
        let mut ids = Vec::new();
        for file in fs::read_dir(&self.directory)? {
            if let Some(id) = file_id(&file?.file_name(), "receipt-")
                && id.get_version_num() == 7
            {
                ids.push(id);
            }
        }
        ids.sort_unstable_by(|a, b| b.cmp(a));
        Ok(ids)
    }

    pub(crate) fn latest(&self) -> Result<Option<Entry>> {
        match self.new_ids()?.first() {
            Some(&id) => self.get(id),
            None => self.read_receipt(&self.directory.join("receipt.json")),
        }
    }

    pub(crate) fn visible_receipt(&self, id: Option<Uuid>) -> Result<Option<SavedReceipt>> {
        let selected = match id {
            Some(id) => self.get(id)?,
            None => self.latest()?,
        };
        selected
            .map(|entry| {
                let sending =
                    local_journal::try_lock(&self.receipt_lock_path(entry.receipt.id))?.is_none();
                Ok(entry.saved(sending))
            })
            .transpose()
    }

    pub(crate) fn contains_jobs(&self, receipt: Uuid, jobs: &[Uuid]) -> Result<bool> {
        Ok(self.get(receipt)?.is_some_and(|entry| {
            let accepted: std::collections::HashSet<_> = entry.receipt.accepted_jobs().collect();
            jobs.iter().all(|job| accepted.contains(job))
        }))
    }

    pub(crate) async fn history(self, filter: HistoryQuery) -> Result<HistoryPage> {
        tokio::task::spawn_blocking(move || self.read_history(filter)).await?
    }

    fn read_history(&self, filter: HistoryQuery) -> Result<HistoryPage> {
        let query = filter.q.as_deref().unwrap_or("").trim();
        ensure!(
            query.chars().count() <= 120,
            "search must be 120 characters or fewer"
        );
        let query = query.to_lowercase();
        let mut ids = self.new_ids()?;
        let mut unavailable = 0;
        match self.read_receipt(&self.directory.join("receipt.json")) {
            Ok(Some(legacy)) => ids.push(legacy.receipt.id),
            Ok(None) => {}
            Err(_) => unavailable += 1,
        }
        let start = match filter.before {
            Some(id) => {
                ids.iter()
                    .position(|candidate| *candidate == id)
                    .context("batch history cursor is no longer available")?
                    + 1
            }
            None => 0,
        };
        let mut receipts = Vec::new();
        let mut next_before = None;
        for &id in &ids[start..] {
            let entry = match self.get(id) {
                Ok(Some(entry)) => entry,
                _ => {
                    unavailable += 1;
                    continue;
                }
            };
            if !entry.matches(&query, filter.status.as_ref()) {
                continue;
            }
            if receipts.len() == HISTORY_PAGE_SIZE {
                next_before = receipts.last().map(|row: &HistoryRow| row.id);
                break;
            }
            receipts.push(entry.summary());
        }
        Ok(HistoryPage {
            receipts,
            next_before,
            unavailable,
        })
    }

    pub(crate) async fn send_pending(
        &self,
        api: &Api,
        mut entry: Entry,
        mut run: BatchRun,
    ) -> Result<SavedReceipt> {
        // The account lock is held by the caller. This second lock identifies the active receipt.
        let _receipt = local_journal::try_lock(&self.receipt_lock_path(entry.receipt.id))?
            .ok_or(BatchConflict::Busy)?;
        if !entry.pool_registered && !entry.pool_requests.is_empty() {
            entry.pool_registered = register_pool_batch(
                api,
                entry.receipt.id,
                entry.name.as_deref(),
                &entry.pool_requests,
            )
            .await?;
            self.checkpoint(&mut entry, &run)?;
        }
        let sends = run.pending_sends(api);
        futures_util::pin_mut!(sends);
        while let Some((index, outcome)) = sends.next().await {
            run.record(index, outcome);
            self.checkpoint(&mut entry, &run)?;
        }
        Ok(entry.saved(false))
    }

    fn receipt_lock_path(&self, id: Uuid) -> PathBuf {
        self.directory.join(format!("operation-{id}"))
    }

    pub(crate) async fn retry(
        &self,
        api: &Api,
        selection: ReceiptRevision,
    ) -> Result<SavedReceipt> {
        let _operation = self.try_lock()?.ok_or(BatchConflict::Busy)?;
        let entry = self
            .get(selection.id)?
            .filter(|entry| entry.receipt.revision == selection.revision)
            .ok_or(BatchConflict::Changed)?;
        if entry.receipt.retryable == 0 {
            return Ok(entry.saved(false));
        }
        let (mut run, mut entry) = self.restore(entry)?;
        run.revision = run
            .revision
            .checked_add(1)
            .context("batch receipt revision exhausted")?;
        self.checkpoint(&mut entry, &run)?;
        self.send_pending(api, entry, run).await
    }

    pub(crate) fn begin(&self, run: &BatchRun, name: Option<String>) -> Result<Entry> {
        ensure!(
            name.as_deref().is_none_or(valid_batch_name),
            "use a batch name up to {MAX_BATCH_NAME} characters"
        );
        if self.get(run.id)?.is_some() {
            return Err(BatchConflict::Changed.into());
        }
        self.remove_orphan_requests()?;
        let receipt = run.receipt(false);
        let requests_sha256 = if receipt.retryable > 0 {
            let requests = run.recovery_bytes()?;
            write_atomic(
                &self.requests_path(receipt.id),
                &requests,
                MAX_REQUEST_BYTES,
            )?;
            Some(digest(&requests))
        } else {
            None
        };
        let entry = Entry {
            version: VERSION,
            namespace: self.namespace.clone(),
            requests_sha256,
            name,
            created_at: Some(UtcInstant::now()),
            pool_requests: run.pool_references()?,
            pool_registered: false,
            receipt,
        };
        self.save(&entry)?;
        Ok(entry)
    }

    pub(crate) fn restore(&self, entry: Entry) -> Result<(BatchRun, Entry)> {
        let expected = entry
            .requests_sha256
            .as_ref()
            .context("batch has no unconfirmed requests")?;
        let bytes = read_optional(&self.requests_path(entry.receipt.id), MAX_REQUEST_BYTES)?
            .context("saved batch requests are missing")?;
        ensure!(
            &digest(&bytes) == expected,
            "saved batch requests have changed"
        );
        let run = BatchRun::restore(entry.receipt.clone(), Batch::parse(&bytes)?)?;
        Ok((run, entry))
    }

    pub(crate) fn checkpoint(&self, entry: &mut Entry, run: &BatchRun) -> Result<()> {
        entry.receipt = run.receipt(false);
        if entry.receipt.retryable == 0 {
            entry.requests_sha256 = None;
        }
        self.save(entry)?;
        if entry.receipt.retryable == 0 {
            self.remove_requests(entry.receipt.id);
        }
        Ok(())
    }

    fn save(&self, entry: &Entry) -> Result<()> {
        write_atomic(
            &self.receipt_path(entry.receipt.id),
            &serde_json::to_vec(entry)?,
            MAX_RECEIPT_BYTES,
        )
    }

    fn requests_path(&self, id: Uuid) -> PathBuf {
        self.directory.join(format!("requests-{id}.json"))
    }

    fn remove_requests(&self, id: Uuid) {
        if let Err(error) = self.remove_file(&self.requests_path(id)) {
            tracing::warn!(
                reason = crate::diagnostics::failure(&error),
                "could not remove superseded batch definitions"
            );
        }
    }

    fn remove_file(&self, path: &Path) -> Result<()> {
        local_journal::remove(path)
    }

    fn remove_orphan_requests(&self) -> Result<()> {
        for file in fs::read_dir(&self.directory)? {
            let file = file?;
            let name = file.file_name();
            if name
                .to_str()
                .is_some_and(|name| name.starts_with(".batch-staged-"))
            {
                self.remove_file(&file.path())?;
            } else if let Some(id) = file_id(&name, "requests-")
                && id.get_version_num() == 7
                && !self.receipt_path(id).try_exists()?
            {
                self.remove_requests(id);
            }
        }
        Ok(())
    }
}

fn file_id(name: &std::ffi::OsStr, prefix: &str) -> Option<Uuid> {
    let id = name.to_str()?.strip_prefix(prefix)?.strip_suffix(".json")?;
    let parsed = Uuid::parse_str(id).ok()?;
    (parsed.to_string() == id).then_some(parsed)
}

pub(crate) fn valid_batch_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_BATCH_NAME
        && !name.chars().any(char::is_control)
}

fn write_atomic(path: &Path, bytes: &[u8], limit: usize) -> Result<()> {
    local_journal::write_atomic(path, bytes, limit, ".batch-staged-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{io::Write, os::unix::fs::PermissionsExt};

    const EXAMPLE: &[u8] = include_bytes!("../../../examples/job-batch.json");

    #[tokio::test]
    async fn full_batch_checkpoints_and_retries_only_unconfirmed_request() -> Result<()> {
        use axum::{
            Json, Router,
            extract::{Path, State},
            http::{HeaderMap, StatusCode},
            response::IntoResponse,
            routing::{get, post, put},
        };
        use std::{
            collections::HashMap,
            sync::{
                Arc, Mutex,
                atomic::{AtomicUsize, Ordering::Relaxed},
            },
        };
        use tokio::sync::Barrier;

        struct Coordinator {
            unconfirmed: Uuid,
            jobs: Mutex<HashMap<Uuid, (Uuid, usize)>>,
            requests: AtomicUsize,
            first_wave: Barrier,
        }

        let count = crate::submission::MAX_BATCH_JOBS;
        let ids: Vec<_> = (0..count).map(|_| Uuid::new_v4()).collect();
        let tenant = Uuid::new_v4();
        let state = Arc::new(Coordinator {
            unconfirmed: ids[0],
            jobs: Mutex::default(),
            requests: AtomicUsize::default(),
            first_wave: Barrier::new(4),
        });
        let router = Router::new()
            .route(
                "/v1/me",
                get(move || async move { Json(json!({"tenant": tenant})) }),
            )
            .route(
                "/v1/batches/{id}",
                put(move |Path(id): Path<Uuid>| async move { Json(json!({"id": id})) }),
            )
            .route(
                "/v1/jobs",
                post(
                    |State(state): State<Arc<Coordinator>>, headers: HeaderMap| async move {
                        let id = headers["idempotency-key"]
                            .to_str()
                            .unwrap()
                            .parse::<Uuid>()
                            .unwrap();
                        if state.requests.fetch_add(1, Relaxed) < 4 {
                            state.first_wave.wait().await;
                        }
                        let mut jobs = state.jobs.lock().unwrap();
                        let (job, requests) = jobs.entry(id).or_insert_with(|| (Uuid::new_v4(), 0));
                        *requests += 1;
                        if id == state.unconfirmed && *requests == 1 {
                            // Model an admitted job whose acknowledgement could not be delivered.
                            return StatusCode::SERVICE_UNAVAILABLE.into_response();
                        }
                        Json(json!({"job": job})).into_response()
                    },
                ),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let api = Api::loopback_fixture(listener.local_addr()?)?;
        let server = tokio::spawn(async move { axum::serve(listener, router).await });
        let scratch = tempfile::tempdir()?;
        fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700))?;
        let mut input: serde_json::Value = serde_json::from_slice(EXAMPLE)?;
        let original = input["requests"][0].clone();
        input["requests"] = json!(
            ids.iter()
                .map(|id| {
                    let mut request = original.clone();
                    request["request_id"] = json!(id);
                    request
                })
                .collect::<Vec<_>>()
        );
        let batch = Batch::parse(&serde_json::to_vec(&input)?)?;

        let before = submit(&api, scratch.path(), batch).await?;
        let receipt_id: Uuid = serde_json::from_value(before["id"].clone())?;
        assert_eq!(before["accepted"], count - 1);
        assert_eq!(before["retryable"], 1);
        assert_eq!(before["pool_registered"], true);
        assert_eq!(before["records"][0]["status"], "not_confirmed");

        let reopened = BatchJournal::connect(scratch.path(), &api).await?;
        let receipt = reopened
            .get(receipt_id)?
            .context("missing saved receipt")?
            .receipt;
        let after = serde_json::to_value(
            reopened
                .retry(
                    &api,
                    ReceiptRevision {
                        id: receipt.id,
                        revision: receipt.revision,
                    },
                )
                .await?,
        )?;
        assert_eq!(after["accepted"], count);
        assert_eq!(after["retryable"], 0);
        assert!(!reopened.requests_path(receipt_id).exists());
        let jobs = state.jobs.lock().unwrap();
        assert_eq!(jobs.len(), count);
        for (index, id) in ids.iter().enumerate() {
            let (job, requests) = jobs[id];
            assert_eq!(after["records"][index]["request_id"], json!(id));
            assert_eq!(after["records"][index]["result"]["job"], json!(job));
            assert_eq!(requests, if *id == state.unconfirmed { 2 } else { 1 });
        }
        server.abort();
        Ok(())
    }

    #[test]
    fn confirmed_rejection_drops_only_its_retry_request() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700))?;
        let namespace = digest(b"batch rejection test account");
        let mut run = Batch::parse(EXAMPLE)?.prepare()?;
        let journal = BatchJournal::open(scratch.path(), namespace.clone())?;
        let mut entry = journal.begin(&run, None)?;
        run.record(0, Ok(json!({
            "state":"rejected", "reason":"dispatch_profile_unavailable", "message":"Runtime unavailable."
        })));
        run.record(1, Err(anyhow::anyhow!("response interrupted")));
        journal.checkpoint(&mut entry, &run)?;

        let journal = BatchJournal::open(scratch.path(), namespace)?;
        let saved = journal.latest()?.unwrap();
        let receipt = serde_json::to_value(&saved.receipt)?;
        assert_eq!(receipt["retryable"], 1);
        assert_eq!(receipt["records"][0]["status"], "rejected");
        assert_eq!(
            receipt["records"][0]["reason"],
            "dispatch_profile_unavailable"
        );
        assert_eq!(receipt["records"][1]["status"], "not_confirmed");
        let summary = saved.summary();
        assert_eq!(
            (summary.rejected, summary.unconfirmed, summary.needs_changes),
            (1, 1, 0)
        );

        let (mut recovered, mut entry) = journal.restore(journal.latest()?.unwrap())?;
        let pending = recovered.pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(
            pending[0].1.request_id,
            receipt["records"][1]["request_id"]
                .as_str()
                .and_then(|id| id.parse().ok())
        );
        recovered.record(1, Ok(json!({"job":Uuid::new_v4()})));
        journal.checkpoint(&mut entry, &recovered)?;
        assert!(!journal.requests_path(run.id).exists());
        Ok(())
    }

    #[test]
    fn a_repeated_receipt_id_cannot_replace_the_original_batch() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700))?;
        let journal = BatchJournal::open(scratch.path(), digest(b"receipt account"))?;
        let _operation = journal.try_lock()?.unwrap();
        let run = Batch::parse(EXAMPLE)?.prepare()?;
        let original = journal.begin(&run, Some("Original upload".into()))?;
        let mut retry = Batch::parse(EXAMPLE)?.prepare()?;
        retry.id = run.id;
        let error = journal
            .begin(&retry, Some("Repeated upload".into()))
            .err()
            .unwrap();
        assert!(matches!(error.downcast_ref(), Some(BatchConflict::Changed)));
        let saved = journal.get(run.id)?.unwrap();
        assert_eq!(saved.name.as_deref(), Some("Original upload"));
        assert_eq!(saved.requests_sha256, original.requests_sha256);
        Ok(())
    }

    #[test]
    fn history_keeps_legacy_and_older_pending_receipts_searchable() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700))?;
        let journal = BatchJournal::open(scratch.path(), digest(b"history account"))?;
        let _operation = journal.try_lock()?.unwrap();
        let mut legacy = Batch::parse(EXAMPLE)?.prepare()?;
        legacy.id = Uuid::new_v4();
        let mut legacy_entry = journal.begin(&legacy, None)?;
        legacy_entry.created_at = None;
        journal.save(&legacy_entry)?;
        let mut first = Batch::parse(EXAMPLE)?.prepare()?;
        let mut first_entry = journal.begin(&first, Some("Vancouver evening".into()))?;
        let job = Uuid::new_v4();
        first.record(0, Ok(json!({"job":job})));
        journal.checkpoint(&mut first_entry, &first)?;
        for _ in 0..HISTORY_PAGE_SIZE {
            let run = Batch::parse(EXAMPLE)?.prepare()?;
            journal.begin(&run, Some("Another batch".into()))?;
        }
        let read = |q, status, before| journal.read_history(HistoryQuery { q, status, before });
        let page = read(None, None, None)?;
        assert_eq!(page.receipts.len(), HISTORY_PAGE_SIZE);
        let next = read(None, None, page.next_before)?;
        assert_eq!(
            next.receipts.iter().map(|row| row.id).collect::<Vec<_>>(),
            [first.id, legacy.id]
        );
        assert!(next.next_before.is_none());
        let named = read(
            Some("VANCOUVER".into()),
            Some(HistoryStatus::Unconfirmed),
            None,
        )?;
        assert_eq!(named.receipts[0].id, first.id);
        assert_eq!(named.receipts[0].unconfirmed, 1);
        let by_job = read(Some(job.to_string()), None, None)?;
        assert_eq!(by_job.receipts[0].id, first.id);
        let (restored, _) = journal.restore(journal.get(first.id)?.unwrap())?;
        assert_eq!(restored.pending().len(), 1);
        assert!(journal.requests_path(legacy.id).is_file());
        assert_eq!(journal.get(legacy.id)?.unwrap().created_at, None);
        Ok(())
    }

    #[test]
    fn restart_restores_only_original_unconfirmed_requests() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700))?;
        let namespace = digest(b"test account at test coordinator");
        let mut batch = Batch::parse(EXAMPLE)?;
        batch.requests[1].job.quote.asset = "contribution".into();
        batch.requests[1].job.quote.budget = i64::MAX;
        let original_id = batch.requests[1].request_id;
        let original_body = serde_jcs::to_vec(&batch.requests[1])?;
        let mut run = batch.prepare()?;
        let journal = BatchJournal::open(scratch.path(), namespace.clone())?;
        let operation = journal.try_lock()?.unwrap();
        assert!(journal.try_lock()?.is_none());
        let mut entry = journal.begin(&run, None)?;
        let job = Uuid::new_v4();
        run.record(0, Ok(json!({"job":job})));
        journal.checkpoint(&mut entry, &run)?;
        drop(operation);
        drop(journal);

        let journal = BatchJournal::open(scratch.path(), namespace)?;
        let _operation = journal.try_lock()?.unwrap();
        let (mut recovered, mut entry) = journal.restore(journal.latest()?.unwrap())?;
        let pending = recovered.pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1.request_id, original_id);
        assert_eq!(serde_jcs::to_vec(pending[0].1.as_ref())?, original_body);
        let final_job = Uuid::new_v4();
        recovered.record(1, Ok(json!({"job":final_job})));
        journal.checkpoint(&mut entry, &recovered)?;
        assert!(!journal.requests_path(run.id).exists());
        let receipt = serde_json::to_value(journal.latest()?.unwrap().receipt)?;
        assert_eq!(receipt["records"][0]["result"]["job"], json!(job));
        assert_eq!(receipt["records"][1]["result"]["job"], json!(final_job));
        assert_eq!(receipt["retryable"], 0);
        Ok(())
    }

    #[test]
    fn journal_is_scoped_and_detects_changed_request_bytes() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        fs::set_permissions(scratch.path(), fs::Permissions::from_mode(0o700))?;
        let first = BatchJournal::open(scratch.path(), digest(b"account one"))?;
        let second = BatchJournal::open(scratch.path(), digest(b"account two"))?;
        let _operation = first.try_lock()?.unwrap();
        let entry = first.begin(&Batch::parse(EXAMPLE)?.prepare()?, None)?;
        assert!(second.latest()?.is_none());
        let path = first.requests_path(entry.receipt.id);
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        fs::OpenOptions::new()
            .append(true)
            .open(path)?
            .write_all(b"\n")?;
        assert!(first.restore(entry).is_err());
        Ok(())
    }
}
