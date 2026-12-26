//! Ordered export of independent, authorized results. No workload-supplied paths.
use crate::{
    consumer,
    net::{self, Api},
    peer, saved_result,
};
use anyhow::{Context, Result, ensure};
use compute_protocol::domain::{Manifest, Parameters, Shard, digest, hash_ok};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path};
use uuid::Uuid;

mod archive;
use archive::Archive;

const MAX_TASKS: usize = 10_000;
const MIB: u64 = 1024 * 1024;
// At most 10,000 8-MiB members plus the index, headers and padding.
const MAX_MIB: u64 = MAX_TASKS as u64 * (compute_protocol::domain::MAX_BLOB as u64 / MIB) + 32;

#[derive(Deserialize, Serialize)]
struct Task {
    shard: usize,
    task: Uuid,
    attempt: Uuid,
    output_sha256: String,
    input: Shard,
    #[serde(skip_serializing)]
    state: String,
    #[serde(skip_serializing)]
    can_download: bool,
}

impl Task {
    fn matches(&self, job: Uuid, manifest: &Manifest) -> bool {
        manifest.job == job
            && manifest.task == self.task
            && manifest.attempt == self.attempt
            && manifest.shard == self.input
    }

    fn saved<'a>(&'a self, account: &'a str, job: Uuid) -> saved_result::Reference<'a> {
        saved_result::Reference {
            account,
            job,
            attempt: self.attempt,
            ciphertext_sha256: &self.output_sha256,
        }
    }

    fn filename(&self) -> Result<String> {
        let extension = match self.input.parameters {
            Parameters::LineStats {} => "json",
            Parameters::WavFlac { compression: 0..=8 } => "flac",
            _ => anyhow::bail!("this workload has no approved export format"),
        };
        Ok(format!("task-{:05}.{extension}", self.shard + 1))
    }
}

#[derive(Default)]
struct Plan {
    tasks: Vec<Task>,
    count: Option<usize>,
    ids: HashSet<Uuid>,
}

impl Plan {
    fn page(&mut self, job: Uuid, page: &Value) -> Result<Option<Uuid>> {
        let count: usize = net::response_value(&page["detail"]["task_count"])?;
        ensure!(
            net::response_value::<Uuid>(&page["job"])? == job
                && (1..=MAX_TASKS).contains(&count)
                && *self.count.get_or_insert(count) == count,
            "job or task count changed"
        );
        let rows = page["tasks"].as_array().context("missing task page")?;
        ensure!(
            !rows.is_empty() && self.tasks.len() + rows.len() <= count,
            "incomplete or oversized task page"
        );
        for row in rows {
            let number = self.tasks.len() + 1;
            ensure!(
                matches!(
                    row["state"].as_str(),
                    Some("accepted" | "awaiting_delivery")
                ),
                "task {number} has no completed result. Check job status before exporting all tasks"
            );
            let item: Task = net::response_value(row)?;
            ensure!(
                item.shard == number - 1
                    && !item.task.is_nil()
                    && !item.attempt.is_nil()
                    && self.ids.insert(item.task)
                    && self.ids.insert(item.attempt)
                    && hash_ok(&item.output_sha256)
                    && hash_ok(&item.input.input_sha256),
                "invalid, repeated or unordered task {number}"
            );
            item.filename()?;
            self.tasks.push(item);
        }
        let cursor: Option<Uuid> = net::response_value(&page["next_after"])?;
        let expected = (self.tasks.len() < count).then(|| self.tasks.last().unwrap().task);
        ensure!(cursor == expected, "inconsistent task cursor");
        Ok(cursor)
    }

    async fn load(api: &Api, job: Uuid) -> Result<Self> {
        let mut plan = Self::default();
        let mut after = None;
        loop {
            let page = api.job_tasks(job, after, false, false, None).await?;
            after = plan.page(job, &page)?;
            if after.is_none() {
                return Ok(plan);
            }
        }
    }

    fn index(&self, job: Uuid) -> Result<Vec<u8>> {
        let mut files = Vec::with_capacity(self.tasks.len());
        for task in &self.tasks {
            files.push(
                json!({"file":task.filename()?,"task":task.task,"attempt":task.attempt,
                "ciphertext_sha256":task.output_sha256}),
            );
        }
        Ok(serde_json::to_vec(
            &json!({"version":1,"job":job,"files":files}),
        )?)
    }
}

// Only settled tasks can bypass the provider. A saved file can also be present
// after a failed ACK, so possession of a local copy alone is insufficient.
struct Recovery<'a> {
    api: &'a Api,
    peer: &'a Path,
    authority: consumer::ResultAuthority,
    account: String,
    job: Uuid,
}

impl Recovery<'_> {
    // Reopening the signed checkpoint already authenticated the ordered task
    // selection and rehashed the entire saved prefix. Only this exact last
    // member may retry a confirmation. The server checks the recorded time
    // of transfer, current attempt fence and delivery deadline.
    async fn confirm_saved(
        &self,
        task: &Task,
        proof: &compute_protocol::peer::TransferProof,
    ) -> Result<()> {
        let permit = proof.verify(&self.authority.key)?;
        ensure!(
            permit.content == compute_protocol::peer::Content::EncryptedResult
                && permit.tenant == self.authority.tenant
                && permit.attempt == task.attempt
                && permit.sha256 == task.output_sha256
                && permit.result_recipient == peer::recipient(self.peer)?,
            "saved transfer does not match the requested result"
        );
        consumer::acknowledge_result(self.api, &peer::identity(self.peer)?, &permit, proof).await?;
        if let Err(error) = peer::Peer::clear_result_checkpoint(self.peer, &permit) {
            tracing::warn!(attempt=%permit.attempt, reason=crate::diagnostics::failure(&error), "could not remove completed result checkpoint");
        }
        tracing::info!(job=%self.job, attempt=%permit.attempt, transfer=%permit.transfer, "coordinator confirmed saved archive result");
        Ok(())
    }

    async fn verified_copy(&self, task: &Task) -> Result<Option<String>> {
        if task.state != "accepted" {
            return Ok(None);
        }
        let Some((bytes, sha)) =
            saved_result::read(self.peer, &task.saved(&self.account, self.job))?
        else {
            return Ok(None);
        };
        // The historical dispatch authenticates the computation. This does
        // not issue a transfer permit or authorize running an expired job.
        let proof = self
            .api
            .get(&format!("/v1/attempts/{}/dispatch", task.attempt))
            .await?;
        let manifest: Manifest =
            compute_protocol::crypto::verify(&self.authority.key, "dispatch", &proof)?;
        ensure!(
            task.matches(self.job, &manifest)
                && manifest.tenant == self.authority.tenant
                && manifest.result_recipient == peer::recipient(self.peer)?
                && bytes.len() <= manifest.max_output_bytes as usize,
            "saved result does not match dispatch"
        );
        consumer::replay_output(self.peer, &manifest, &bytes)
            .map_err(|_| anyhow::anyhow!("could not verify saved output against original input"))?;
        Ok(Some(sha))
    }

    // Keep only digests while preflighting the whole selection. Re-read
    // one bounded file at append time and reject changes to either record.
    fn read(&self, task: &Task, expected: &str) -> Result<Vec<u8>> {
        let (bytes, sha) = saved_result::read(self.peer, &task.saved(&self.account, self.job))?
            .context("saved result disappeared during export")?;
        ensure!(sha == expected, "saved result changed during export");
        Ok(bytes)
    }
}

/// Export to a dedicated owner-only directory. The caller authorizes per-task
/// delivery confirmations, even if a later pickup fails.
pub async fn export(
    api: &Api,
    peer_dir: &Path,
    job: Uuid,
    directory: &Path,
    max_mib: u64,
) -> Result<Value> {
    ensure!(
        !job.is_nil() && (1..=MAX_MIB).contains(&max_mib),
        "provide a job and --max-mib between 1 and {MAX_MIB}"
    );
    peer::check_private(peer_dir)?;
    peer::check_private(directory).context("create a dedicated export directory with mode 0700")?;
    let authority = consumer::result_authority(api).await?;
    let recovery = Recovery {
        api,
        peer: peer_dir,
        job,
        account: api.account_namespace(authority.tenant),
        authority,
    };
    let account = &recovery.account;
    let plan = Plan::load(api, job).await?;
    let selection = digest(&serde_json::to_vec(&(account, job, &plan.tasks))?);
    consumer::require_output_account(api, account).await?;
    let mut archive = Archive::open(
        directory,
        peer::identity(peer_dir)?,
        selection,
        max_mib * MIB,
        &plan.index(job)?,
    )?;
    ensure!(
        archive.done() <= plan.tasks.len(),
        "invalid export progress"
    );
    // Avoid settling earlier tasks if a later one is already known to be unavailable.
    let mut resume = None;
    let mut pending = Vec::new();
    for task in &plan.tasks {
        let number = task.shard + 1;
        if number <= archive.done() {
            if task.state == "accepted" {
                continue;
            }
            ensure!(
                number == archive.done() && !archive.finished(),
                "previously settled task changed. Check job history"
            );
            if let Some(proof) = archive.last_transfer() {
                resume = Some((task, proof));
                continue;
            }
        }
        let cached = match recovery.verified_copy(task).await {
            Ok(sha) => sha,
            Err(_) if task.can_download => {
                tracing::warn!(%job, task_number=number, "saved copy unavailable, requesting fresh delivery");
                None
            }
            Err(_) => anyhow::bail!(
                "task {number} could not be verified locally. Check the saved copy, original input and dispatch access"
            ),
        };
        ensure!(
            cached.is_some() || task.can_download,
            "task {number} needs delivery but is unavailable from its provider. Check its pickup deadline and local copies"
        );
        pending.push((task, cached));
    }
    if let Some((task, proof)) = resume {
        recovery.confirm_saved(task, proof).await.with_context(||format!(
            "task {} confirmation failed. Check account access and the delivery deadline, then retry in the same directory",
            task.shard + 1
        ))?;
    }
    for (task, cached) in pending {
        let number = task.shard + 1;
        let name = task.filename()?;
        if let Some(sha) = cached {
            archive.append(number, &name, &recovery.read(task, &sha)?)?;
            tracing::info!(%job,task_number=number,task_count=plan.tasks.len(),"verified local result added to archive");
            continue;
        }
        let result = consumer::receive_result(
            api,
            peer_dir,
            &task.output_sha256,
            Some(task.attempt),
            None,
            |reference, manifest, data, proof| {
                ensure!(
                    reference.account == account && task.matches(job, manifest),
                    "delivery does not match the selected task"
                );
                archive.append_verified(number, &name, data, Some(proof))
            },
        )
        .await;
        if let Err(error) = result {
            if error.is::<archive::SizeLimit>() {
                anyhow::bail!(
                    "task {number} would exceed --max-mib. Retry with a larger limit in the same directory"
                );
            }
            let reason = error
                .downcast_ref::<consumer::CollectionFailure>()
                .copied()
                .unwrap_or(consumer::CollectionFailure::Interrupted);
            anyhow::bail!(
                "task {number} could not be collected. {reason} Retry with the same directory"
            );
        }
        tracing::info!(%job,task_number=number,task_count=plan.tasks.len(),"verified task saved to local archive");
    }
    consumer::require_output_account(api, account).await?;
    let (bytes, sha256) = archive.publish(plan.tasks.len())?;
    Ok(
        json!({"job":job,"file":"results.tar","bytes":bytes,"sha256":sha256,"tasks":plan.tasks.len()}),
    )
}

#[cfg(test)]
mod tests;
