use crate::{batch_journal::BatchJournal, local_journal, net, peer, submission::MAX_BATCH_JOBS};
use anyhow::{Context, Result, ensure};
use compute_protocol::domain::{MAX_BLOB, digest, hash_ok};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_FILES: usize = 25;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 24 * 1024;

pub(crate) struct Journal(PathBuf);

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Intent {
    pub id: Uuid,
    pub job: Option<Uuid>,
    pub task_number: u32,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReceiptSelection {
    pub id: Uuid,
    pub receipt: Uuid,
    #[schemars(length(min = 1, max = "MAX_BATCH_JOBS"))]
    pub jobs: Vec<Uuid>,
}

pub(crate) enum Start {
    Started,
    Unavailable,
    Conflict,
}

impl ReceiptSelection {
    pub(crate) fn valid(&self) -> bool {
        !self.id.is_nil()
            && !self.receipt.is_nil()
            && (1..=MAX_BATCH_JOBS).contains(&self.jobs.len())
            && self.jobs.iter().all(|job| !job.is_nil())
    }

    pub(crate) fn begin(self, dir: &Path, account: String) -> Result<Start> {
        ensure!(self.valid(), "select a batch receipt and 1 to 200 jobs");
        let receipts = BatchJournal::open(dir, account.clone())?;
        if !receipts.contains_jobs(self.receipt, &self.jobs)? {
            return Ok(Start::Unavailable);
        }
        let journal = Journal::open(dir, &account)?;
        Ok(if journal.begin_batch(self.id, self.receipt, self.jobs)? {
            Start::Started
        } else {
            Start::Conflict
        })
    }
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExportSnapshot {
    #[schemars(length(min = 1, max = "MAX_FILES"))]
    pub attempts: Vec<Uuid>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Batch {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    jobs: Vec<Uuid>,
    pub exported: bool,
    pub files: Vec<Output>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Output {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<Uuid>,
    pub task: Uuid,
    pub task_number: u32,
    pub attempt: Uuid,
    pub ciphertext_sha256: String,
    pub sha256: String,
    pub bytes: usize,
    pub delivery_confirmed: bool,
}

impl Journal {
    pub(crate) fn open(dir: &Path, account: &str) -> Result<Self> {
        Ok(Self(local_journal::account_directory(
            dir, account, "pickup",
        )?))
    }

    fn path(&self) -> PathBuf {
        self.0.join("batch-v1.json")
    }

    fn lock(&self) -> Result<local_journal::OperationLock> {
        local_journal::try_lock(&self.0.join("lock"))?.context("a collection is in progress")
    }

    pub(crate) fn read(&self) -> Result<Option<Batch>> {
        local_journal::read_optional(&self.path(), MAX_RECORD_BYTES)?
            .map(|bytes| {
                let batch: Batch = serde_json::from_slice(&bytes)?;
                batch.validate()?;
                Ok(batch)
            })
            .transpose()
    }

    fn write(&self, batch: &Batch) -> Result<()> {
        batch.validate()?;
        for entry in self.0.read_dir()? {
            let entry = entry?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".pickup-staged-")
            {
                local_journal::remove(&entry.path())?;
            }
        }
        local_journal::write_atomic(
            &self.path(),
            &serde_json::to_vec(batch)?,
            MAX_RECORD_BYTES,
            ".pickup-staged-",
        )
    }

    /// Refuse to replace unsaved outputs, including across dashboard tabs.
    pub(crate) fn begin(&self, id: Uuid, job: Uuid) -> Result<bool> {
        self.begin_target(id, Some(job), None, Vec::new())
    }

    pub(crate) fn begin_batch(&self, id: Uuid, receipt: Uuid, mut jobs: Vec<Uuid>) -> Result<bool> {
        jobs.sort_unstable();
        jobs.dedup();
        self.begin_target(id, None, Some(receipt), jobs)
    }

    fn begin_target(
        &self,
        id: Uuid,
        job: Option<Uuid>,
        receipt: Option<Uuid>,
        jobs: Vec<Uuid>,
    ) -> Result<bool> {
        let _lock = self.lock()?;
        if let Some(batch) = self.read()? {
            if batch.id == id {
                return Ok(batch.job == job && batch.receipt == receipt && batch.jobs == jobs);
            }
            if !batch.exported && !batch.files.is_empty() {
                return Ok(false);
            }
        }
        self.write(&Batch {
            id,
            job,
            receipt,
            jobs,
            exported: false,
            files: Vec::new(),
        })?;
        Ok(true)
    }

    pub(crate) fn begin_file(&self, intent: Intent) -> Result<InFlight<'_>> {
        ensure!(
            (1..=10_000).contains(&intent.task_number),
            "invalid task number"
        );
        let lock = self.lock()?;
        let batch = self.read()?.context("local collection unavailable")?;
        ensure!(
            batch.id == intent.id && !batch.exported,
            "local collection changed"
        );
        ensure!(
            intent
                .job
                .map_or(batch.job.is_some(), |job| batch.contains_job(job)),
            "job is outside local collection"
        );
        Ok(InFlight {
            journal: self,
            batch,
            intent,
            _lock: lock,
        })
    }

    /// Mark a collection exported only if the caller saved every current file.
    pub(crate) fn exported(&self, id: Uuid, snapshot: &ExportSnapshot) -> Result<Option<bool>> {
        ensure!(
            (1..=MAX_FILES).contains(&snapshot.attempts.len()),
            "select between 1 and 25 saved attempts"
        );
        let _lock = self.lock()?;
        let Some(mut batch) = self.read()? else {
            return Ok(None);
        };
        if batch.id != id || batch.files.is_empty() {
            return Ok(None);
        }
        if batch.files.len() != snapshot.attempts.len()
            || !batch
                .files
                .iter()
                .all(|file| snapshot.attempts.contains(&file.attempt))
        {
            return Ok(Some(false));
        }
        batch.exported = true;
        self.write(&batch)?;
        Ok(Some(true))
    }

    pub(crate) fn discard(&self, id: Uuid) -> Result<bool> {
        let _lock = self.lock()?;
        if self.read()?.is_none_or(|batch| batch.id != id) {
            return Ok(false);
        }
        local_journal::remove(&self.path())?;
        Ok(true)
    }

    pub(crate) fn file(
        &self,
        dir: &Path,
        id: Uuid,
        attempt: Uuid,
    ) -> Result<Option<(Output, Vec<u8>)>> {
        let Some(batch) = self.read()?.filter(|batch| batch.id == id) else {
            return Ok(None);
        };
        let Some(output) = batch
            .files
            .into_iter()
            .find(|output| output.attempt == attempt)
        else {
            return Ok(None);
        };
        let file = peer::open_download(dir, &output.ciphertext_sha256, output.bytes)?;
        let bytes = net::read_bounded(&file)?;
        ensure!(
            digest(&bytes) == output.sha256,
            "verified local file checksum changed"
        );
        Ok(Some((output, bytes)))
    }
}

impl Batch {
    fn contains_job(&self, job: Uuid) -> bool {
        self.job == Some(job) || self.jobs.contains(&job)
    }

    fn validate(&self) -> Result<()> {
        let target_valid = match (self.job, self.receipt) {
            (Some(job), None) => !job.is_nil() && self.jobs.is_empty(),
            (None, Some(receipt)) => {
                !receipt.is_nil()
                    && (1..=MAX_BATCH_JOBS).contains(&self.jobs.len())
                    && self.jobs.iter().all(|job| !job.is_nil())
            }
            _ => false,
        };
        ensure!(
            !self.id.is_nil() && target_valid,
            "invalid local collection"
        );
        ensure!(
            self.files.len() <= MAX_FILES,
            "collection file limit reached"
        );
        let mut size = 0;
        for output in &self.files {
            ensure!(
                !output.task.is_nil()
                    && !output.attempt.is_nil()
                    && output
                        .job
                        .map_or(self.job.is_some(), |job| self.contains_job(job))
                    && (1..=10_000).contains(&output.task_number)
                    && hash_ok(&output.ciphertext_sha256)
                    && hash_ok(&output.sha256)
                    && output.bytes <= MAX_BLOB,
                "invalid local output"
            );
            size += output.bytes;
        }
        ensure!(size <= MAX_BYTES, "collection byte limit reached");
        Ok(())
    }
}

pub(crate) struct InFlight<'a> {
    journal: &'a Journal,
    batch: Batch,
    intent: Intent,
    _lock: local_journal::OperationLock,
}

impl InFlight<'_> {
    pub(crate) fn check(&self, job: Uuid, task: Uuid, attempt: Uuid) -> Result<()> {
        ensure!(
            self.batch.contains_job(job) && self.intent.job.is_none_or(|target| target == job),
            "dispatch job differs from local collection"
        );
        ensure!(
            !self.batch.files.iter().any(|entry| entry.attempt != attempt
                && (entry.task == task
                    || (entry.job.or(self.batch.job) == Some(job)
                        && entry.task_number == self.intent.task_number))),
            "a different attempt is already in this collection"
        );
        if !self
            .batch
            .files
            .iter()
            .any(|entry| entry.attempt == attempt)
        {
            ensure!(
                self.batch.files.len() < MAX_FILES,
                "collection file limit reached"
            );
            let used: usize = self.batch.files.iter().map(|entry| entry.bytes).sum();
            ensure!(
                used + MAX_BLOB <= MAX_BYTES,
                "collection byte limit reached"
            );
        }
        Ok(())
    }

    /// Record the digest before acknowledging delivery. A crash after this write
    /// still leaves an accurately labeled, independently verifiable local copy.
    pub(crate) fn record(
        &mut self,
        job: Uuid,
        task: Uuid,
        attempt: Uuid,
        sha: &str,
        bytes: &[u8],
    ) -> Result<()> {
        self.check(job, task, attempt)?;
        if let Some(entry) = self
            .batch
            .files
            .iter()
            .find(|entry| entry.attempt == attempt)
        {
            ensure!(
                entry.task == task
                    && entry.ciphertext_sha256 == sha
                    && entry.sha256 == digest(bytes),
                "verified output changed"
            );
            return Ok(());
        }
        self.batch.files.push(Output {
            job: self.batch.receipt.map(|_| job),
            task,
            task_number: self.intent.task_number,
            attempt,
            ciphertext_sha256: sha.into(),
            sha256: digest(bytes),
            bytes: bytes.len(),
            delivery_confirmed: false,
        });
        self.journal.write(&self.batch)
    }

    pub(crate) fn confirm(&mut self, attempt: Uuid) -> Result<()> {
        let output = self
            .batch
            .files
            .iter_mut()
            .find(|output| output.attempt == attempt)
            .context("local output missing from collection")?;
        output.delivery_confirmed = true;
        self.journal.write(&self.batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsaved_outputs_are_private_and_recoverable_before_acknowledgment() -> Result<()> {
        let root = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir()?;
        let a = digest(b"coordinator and account A");
        let b = digest(b"coordinator and account B");
        let journal = || Journal::open(root.path(), &a);
        let id = Uuid::new_v4();
        let job = Uuid::new_v4();
        let task = Uuid::new_v4();
        let attempt = Uuid::new_v4();
        let intent = Intent {
            id,
            job: None,
            task_number: 4,
        };
        let cipher = digest(b"ciphertext");
        let output = b"verified bytes";
        let first = journal()?;
        assert!(first.begin(id, job)?);
        {
            let mut transfer = first.begin_file(intent)?;
            assert!(transfer.check(Uuid::new_v4(), task, attempt).is_err());
            transfer.check(job, task, attempt)?;
            assert!(journal()?.discard(id).is_err());
            peer::save_download(root.path(), &cipher, output)?;
            transfer.record(job, task, attempt, &cipher, output)?;
        }
        // Reopen from disk without repeating transfer or acknowledgment.
        let reopened = journal()?;
        let (saved, bytes) = reopened.file(root.path(), id, attempt)?.unwrap();
        assert_eq!(bytes, output);
        assert_eq!(saved.task_number, 4);
        assert!(!saved.delivery_confirmed);
        assert!(
            Journal::open(root.path(), &b)?
                .file(root.path(), id, attempt)?
                .is_none()
        );
        assert!(!reopened.begin(Uuid::new_v4(), job)?);
        {
            let mut transfer = reopened.begin_file(intent)?;
            transfer.record(job, task, attempt, &cipher, output)?;
            transfer.confirm(attempt)?;
        }
        let record = reopened.read()?.unwrap();
        assert_eq!(record.files.len(), 1);
        assert!(record.files[0].delivery_confirmed);
        std::fs::write(
            root.path().join("downloads").join(&cipher),
            b"altered bytes!",
        )?;
        assert!(reopened.file(root.path(), id, attempt).is_err());
        assert_eq!(
            reopened.exported(
                id,
                &ExportSnapshot {
                    attempts: vec![attempt]
                }
            )?,
            Some(true)
        );
        let next = Uuid::new_v4();
        assert!(reopened.begin(next, job)?);
        assert!(reopened.file(root.path(), id, attempt)?.is_none());
        assert!(!reopened.discard(id)?);
        assert!(reopened.discard(next)?);
        assert!(root.path().join("downloads").join(cipher).is_file());
        Ok(())
    }

    #[test]
    fn receipt_collection_binds_signed_job_and_allows_equal_task_numbers() -> Result<()> {
        let root = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir()?;
        let journal = Journal::open(root.path(), &digest(b"fixture"))?;
        let (id, receipt, first, second) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        assert!(journal.begin_batch(id, receipt, vec![first, second])?);
        assert!(journal.begin_batch(id, receipt, vec![second, first])?);
        assert!(!journal.begin_batch(id, receipt, vec![first])?);
        let intent = |job| Intent {
            id,
            job,
            task_number: 1,
        };
        assert!(journal.begin_file(intent(None)).is_err());
        assert!(journal.begin_file(intent(Some(Uuid::new_v4()))).is_err());
        for (number, job) in [first, second].into_iter().enumerate() {
            let mut transfer = journal.begin_file(intent(Some(job)))?;
            let task = Uuid::new_v4();
            let attempt = Uuid::new_v4();
            let data = [number as u8];
            let sha = digest(&data);
            let other_job = if job == first { second } else { first };
            assert!(transfer.check(other_job, task, attempt).is_err());
            transfer.check(job, task, attempt)?;
            peer::save_download(root.path(), &sha, &data)?;
            transfer.record(job, task, attempt, &sha, &data)?;
            transfer.confirm(attempt)?;
        }
        let saved = journal.read()?.unwrap();
        assert_eq!(saved.receipt, Some(receipt));
        assert_eq!(
            saved.files.iter().map(|file| file.job).collect::<Vec<_>>(),
            [Some(first), Some(second)]
        );
        for (number, output) in saved.files.iter().enumerate() {
            assert_eq!(
                journal.file(root.path(), id, output.attempt)?.unwrap().1,
                [number as u8]
            );
        }
        let attempts: Vec<_> = saved.files.iter().map(|file| file.attempt).collect();
        for invalid in [vec![attempts[0]], vec![attempts[0]; 2]] {
            assert_eq!(
                journal.exported(id, &ExportSnapshot { attempts: invalid })?,
                Some(false)
            );
            assert!(!journal.read()?.unwrap().exported);
            assert!(!journal.begin_batch(Uuid::new_v4(), receipt, vec![first, second])?);
        }
        assert_eq!(
            journal.exported(
                id,
                &ExportSnapshot {
                    attempts: attempts.into_iter().rev().collect()
                }
            )?,
            Some(true)
        );
        assert!(journal.read()?.unwrap().exported);
        Ok(())
    }
}
