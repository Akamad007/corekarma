use crate::{local_journal, net::Api, submission::Submission};
use anyhow::{Context, Result, ensure};
use compute_protocol::domain::hash_ok;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_RECORD_BYTES: usize = 192;
const STAGING_PREFIX: &str = ".submission-staged-";

pub(crate) struct SubmissionRecovery(PathBuf);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    request_id: Uuid,
    request_digest: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum Receipt {
    Accepted {
        job: Option<Uuid>,
        schedule: Option<Uuid>,
    },
    Rejected {
        reason: String,
        message: String,
    },
    Withdrawn,
    Unconfirmed,
}

impl Receipt {
    pub(crate) async fn check(api: &Api, id: Uuid) -> Result<Self> {
        api.get(&format!("/v1/submissions/{id}")).await
    }

    pub(crate) fn terminal(&self) -> bool {
        match self {
            Self::Accepted { job, schedule } => match (job, schedule) {
                (Some(id), None) | (None, Some(id)) => !id.is_nil(),
                _ => false,
            },
            Self::Withdrawn | Self::Rejected { .. } => true,
            Self::Unconfirmed => false,
        }
    }
}

impl SubmissionRecovery {
    pub(crate) async fn connect(peer_dir: &Path, api: &Api) -> Result<Self> {
        let namespace = local_journal::account_namespace(api).await?;
        Ok(Self(local_journal::account_directory(
            peer_dir,
            &namespace,
            "submission",
        )?))
    }

    fn path(&self) -> PathBuf {
        self.0.join("pending-v1.json")
    }

    fn read(&self) -> Result<Option<Record>> {
        let Some(bytes) = local_journal::read_optional(&self.path(), MAX_RECORD_BYTES)? else {
            return Ok(None);
        };
        let record: Record =
            serde_json::from_slice(&bytes).context("read local submission receipt")?;
        ensure!(
            !record.request_id.is_nil() && hash_ok(&record.request_digest),
            "invalid local submission receipt"
        );
        Ok(Some(record))
    }

    pub(crate) fn pending(&self) -> Result<Option<Uuid>> {
        Ok(self.read()?.map(|record| record.request_id))
    }

    /// Checkpoint before send. Return the blocking reference when another request already owns
    /// the slot, including attempts to change the payload of a previously checkpointed request.
    pub(crate) fn checkpoint(&self, submission: &Submission) -> Result<Option<Uuid>> {
        let request_id = submission
            .request_id
            .filter(|id| !id.is_nil())
            .context("submission requires a request reference")?;
        let request_digest = submission.fingerprint()?;
        let _lock = local_journal::try_lock(&self.0.join("lock"))?
            .context("submission recovery is busy. Retry shortly")?;
        if let Some(record) = self.read()? {
            let same = record.request_id == request_id && record.request_digest == request_digest;
            return Ok((!same).then_some(record.request_id));
        }
        for entry in self.0.read_dir()? {
            let entry = entry?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(STAGING_PREFIX)
            {
                local_journal::remove(&entry.path())?;
            }
        }
        local_journal::write_atomic(
            &self.path(),
            &serde_json::to_vec(&Record {
                request_id,
                request_digest,
            })?,
            MAX_RECORD_BYTES,
            STAGING_PREFIX,
        )?;
        Ok(None)
    }

    /// Clear only this slot after the pool confirms a terminal state.
    pub(crate) async fn acknowledge(&self, api: &Api, id: Uuid) -> Result<bool> {
        if self.pending()? != Some(id) {
            return Ok(true);
        }
        if !Receipt::check(api, id).await?.terminal() {
            return Ok(false);
        }
        self.clear(id)?;
        Ok(true)
    }

    fn clear(&self, id: Uuid) -> Result<()> {
        let _lock = local_journal::try_lock(&self.0.join("lock"))?
            .context("submission recovery is busy. Retry shortly")?;
        if self.pending()? == Some(id) {
            local_journal::remove(&self.path())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use compute_protocol::domain::digest;

    #[test]
    fn receipt_survives_reopen_and_preserves_scope_and_payload() -> Result<()> {
        let root = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir()?;
        let a = digest(b"first account on this pool");
        let b = digest(b"second account on this pool");
        let open = |scope| {
            local_journal::account_directory(root.path(), scope, "submission")
                .map(SubmissionRecovery)
        };
        let mut batch: serde_json::Value =
            serde_json::from_str(include_str!("../../../examples/job-batch.json"))?;
        let mut job = batch["requests"][0].take();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        job["request_id"] = serde_json::json!(first);
        assert_eq!(
            open(&a)?.checkpoint(&serde_json::from_value(job.clone())?)?,
            None
        );
        assert_eq!(open(&a)?.pending()?, Some(first));
        assert_eq!(open(&b)?.pending()?, None);
        assert_eq!(
            open(&a)?.checkpoint(&serde_json::from_value(job.clone())?)?,
            None
        );
        job["label"] = serde_json::json!("Changed payload");
        assert_eq!(
            open(&a)?.checkpoint(&serde_json::from_value(job.clone())?)?,
            Some(first)
        );
        job["request_id"] = serde_json::json!(second);
        assert_eq!(
            open(&a)?.checkpoint(&serde_json::from_value(job.clone())?)?,
            Some(first)
        );
        open(&a)?.clear(first)?;
        assert_eq!(open(&a)?.checkpoint(&serde_json::from_value(job)?)?, None);
        open(&a)?.clear(first)?;
        assert_eq!(open(&a)?.pending()?, Some(second));
        Ok(())
    }
}
