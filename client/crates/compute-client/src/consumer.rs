use crate::{
    local_journal,
    net::{self, Api, ResultReport},
    peer::{self, Peer},
    pickup, saved_result,
};
use anyhow::{Context, Result, ensure};
use compute_protocol::{
    clock::UtcInstant,
    crypto::verifying,
    domain::{Parameters, digest, hash_ok, line_stats},
    peer::*,
};
use serde_json::{Value, json};
use std::path::Path;
use uuid::Uuid;

#[derive(Clone, Copy, Debug)]
pub(crate) enum CollectionFailure {
    InvalidReference,
    AccountAccess,
    Unavailable,
    Coordinator,
    LocalIdentity,
    Authorization,
    Interrupted,
    DirectRouteUnavailable,
    AlreadyDownloading,
    StorageFull,
    CacheFull(peer::CacheLimit),
    Evidence,
    OriginalInput,
    Verification,
    Save,
    Pickup,
    Confirmation,
    SavedCopyMissing,
    SavedCopyUnreadable,
}

impl CollectionFailure {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::InvalidReference => "result_invalid_reference",
            Self::AccountAccess => "result_account_access",
            Self::Unavailable => "result_unavailable",
            Self::Coordinator => "result_coordinator_unavailable",
            Self::LocalIdentity => "result_identity_unavailable",
            Self::Authorization => "result_authorization_invalid",
            Self::Interrupted => "result_transfer_interrupted",
            Self::DirectRouteUnavailable => "result_direct_route_unavailable",
            Self::AlreadyDownloading => "result_already_downloading",
            Self::StorageFull | Self::CacheFull(_) => "result_storage_full",
            Self::Evidence => "result_evidence_pending",
            Self::OriginalInput => "result_input_unavailable",
            Self::Verification => "result_verification_failed",
            Self::Save => "result_save_failed",
            Self::Pickup => "result_pickup_changed",
            Self::Confirmation => "result_confirmation_unverified",
            Self::SavedCopyMissing => "result_no_saved_copy",
            Self::SavedCopyUnreadable => "result_saved_copy_unreadable",
        }
    }

    pub(crate) fn coordinator(error: anyhow::Error) -> anyhow::Error {
        let failure = match net::http_status(&error).map(|status| status.as_u16()) {
            Some(401 | 403) => Self::AccountAccess,
            Some(400 | 404 | 409 | 410 | 422) => Self::Unavailable,
            _ => Self::Coordinator,
        };
        error.context(failure)
    }

    fn transfer_failure(error: &anyhow::Error, retries: u64) -> Option<Self> {
        if net::disk_capacity_exhausted(error) {
            Some(Self::StorageFull)
        } else if error.downcast_ref::<peer::ResultCheckpointBusy>().is_some() {
            Some(Self::AlreadyDownloading)
        } else if retries >= 2 {
            Some(
                if error
                    .downcast_ref::<peer::DirectResultUnavailable>()
                    .is_some()
                {
                    Self::DirectRouteUnavailable
                } else {
                    Self::Interrupted
                },
            )
        } else {
            None
        }
    }

    fn storage(error: anyhow::Error, fallback: Self) -> anyhow::Error {
        let failure = if let Some(limit) = error.downcast_ref::<peer::CacheLimit>() {
            Self::CacheFull(*limit)
        } else if net::disk_capacity_exhausted(&error) {
            Self::StorageFull
        } else {
            fallback
        };
        error.context(failure)
    }
}

impl std::fmt::Display for CollectionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::SavedCopyMissing => "There is no verified copy saved by this client for this task.",
            Self::SavedCopyUnreadable => "The saved copy could not be verified. Use a copy you exported, or move the damaged file out of the client’s downloads folder before collecting again.",
            Self::InvalidReference => "The result reference is invalid. Refresh the task.",
            Self::AccountAccess => "This account or credential cannot collect the result. Check your access.",
            Self::Unavailable => "The result could not be authorized for pickup. Check the task status and pickup window, and use the client that submitted the input.",
            Self::Coordinator => "The coordinator could not complete the download request. Check the connection and try again.",
            Self::LocalIdentity => "The local peer identity is unavailable. Open the client that submitted the input.",
            Self::Authorization => "The result authorization could not be verified. Check the task evidence.",
            Self::Interrupted => "The peer download did not finish. Retry to reuse any saved chunks.",
            Self::DirectRouteUnavailable => "Direct download unavailable. Confirm both clients are connected to the private network and retry before the pickup window closes.",
            Self::Evidence => "The file arrived, but its transfer receipt could not be confirmed. Check the connection and try again.",
            Self::OriginalInput => "The original input is unavailable for verification. Use the client that still holds the submitted input.",
            Self::Verification => "The downloaded file did not pass verification. Check the task evidence.",
            Self::Save => "The verified file could not be saved. Check free space and client file permissions.",
            Self::CacheFull(limit) => return limit.fmt(f),
            Self::StorageFull => "Local storage is full, over quota, or below the client's free-space limit. Free space, then retry while pickup is open. Saved chunks can be reused.",
            Self::AlreadyDownloading => "Another download on this client is collecting this result. Wait for it to finish, then try again.",
            Self::Pickup => "The local collection changed or could not be saved. Check batch pickup before retrying.",
            Self::Confirmation => "The verified file was saved locally. Delivery could not be confirmed. Check the task status before trying again.",
        })
    }
}

impl std::error::Error for CollectionFailure {}

fn confirm_delivery(ack: Value) -> Result<Value> {
    ensure!(
        ack.get("accepted").and_then(Value::as_bool) == Some(true),
        CollectionFailure::Confirmation
    );
    Ok(ack)
}

pub use crate::local_journal::OperationLock as InputRegistration;

/// Hold the returned guard while serving the advertised input address.
/// Dropping it explicitly unlocks this inode even if a child inherited a copy.
pub fn publish_input_address(dir: &Path, address: &Address) -> Result<InputRegistration> {
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(staged.as_file_mut(), address)?;
    staged.as_file().sync_all()?;
    staged.as_file().try_lock()?;
    Ok(InputRegistration(staged.persist(dir.join("address.json"))?))
}

#[derive(Debug)]
pub(crate) enum InputFailure {
    CoordinatorUnavailable,
    CacheFull(peer::CacheLimit),
    StorageFull,
}

impl InputFailure {
    fn coordinator(error: anyhow::Error) -> anyhow::Error {
        if error
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|error| error.is_connect() || error.is_timeout())
        {
            error.context(Self::CoordinatorUnavailable)
        } else {
            error
        }
    }

    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::CoordinatorUnavailable => "input_coordinator_unavailable",
            Self::CacheFull(_) => "input_cache_full",
            Self::StorageFull => "input_storage_full",
        }
    }

    fn storage(error: anyhow::Error) -> anyhow::Error {
        if let Some(&limit) = error.downcast_ref::<peer::CacheLimit>() {
            error.context(Self::CacheFull(limit))
        } else if net::disk_capacity_exhausted(&error) {
            error.context(Self::StorageFull)
        } else {
            error
        }
    }
}

impl std::fmt::Display for InputFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CoordinatorUnavailable => f.write_str(
                "The coordinator is unreachable. Please reconnect to the pool, then retry the input upload.",
            ),
            Self::CacheFull(limit) => limit.fmt(f),
            Self::StorageFull => write!(
                f,
                "Free space or increase the disk quota on the client volume, then register the input again. Keep at least {} MiB free after the write.",
                net::DISK_RESERVE_BYTES >> 20
            ),
        }
    }
}

impl std::error::Error for InputFailure {}

#[cfg(test)]
fn active_input_address(dir: &Path) -> Result<Address> {
    let address =
        net::open_leaf(&dir.join("address.json")).context(InputFailure::CoordinatorUnavailable)?;
    // Readers test a shared lock so they can never mistake another reader
    // for the serving process. Read from that same inode across replacements.
    match address.try_lock_shared() {
        Err(std::fs::TryLockError::WouldBlock) => {
            Ok(serde_json::from_slice(&net::read_bounded(&address)?)?)
        }
        Ok(()) => Err(InputFailure::CoordinatorUnavailable.into()),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

pub async fn put(api: &Api, dir: &Path, bytes: &[u8], wav_pcm: bool) -> Result<Value> {
    if wav_pcm {
        compute_workloads::media::validate_wav(bytes)?;
    }
    let me: Value = api.get("/v1/me").await.map_err(InputFailure::coordinator)?;
    let tenant: Uuid = net::response_value(&me["tenant"])?;
    let sha = peer::save(dir, tenant, Content::Input, bytes).map_err(InputFailure::storage)?;
    let result = api
        .upload_input(
            hex::encode(peer::identity(dir)?.verifying_key().to_bytes()),
            peer::recipient(dir)?,
            bytes,
        )
        .await
        .map_err(InputFailure::coordinator)?;
    ensure!(result["sha256"] == sha, "coordinator input digest differs");
    Ok(result)
}
pub async fn receive(
    api: &Api,
    dir: &Path,
    sha: &str,
    out: &Path,
    attempt: Option<Uuid>,
) -> Result<Value> {
    let result = receive_result(api, dir, sha, attempt, None, |_, _, data, _| {
        net::publish_result(out, data)
    })
    .await?;
    Ok(
        json!({"ciphertext_sha256":sha,"plaintext_sha256":result.plaintext_sha256,"delivery":result.delivery}),
    )
}

pub(crate) async fn require_output_account(api: &Api, expected: &str) -> Result<()> {
    let current = local_journal::account_namespace(api)
        .await
        .map_err(CollectionFailure::coordinator)?;
    ensure!(current == expected, CollectionFailure::AccountAccess);
    Ok(())
}

pub(crate) struct VerifiedResult {
    pub account: String,
    pub bytes: Vec<u8>,
    pub plaintext_sha256: String,
    pub delivery: Value,
}

pub(crate) struct SavedResult {
    pub account: String,
    pub attempt: Uuid,
    pub ciphertext_sha256: String,
    pub plaintext_sha256: String,
    pub bytes: Vec<u8>,
}

pub(crate) async fn saved_output(
    api: &Api,
    dir: &Path,
    job: Uuid,
    task_number: i32,
) -> Result<SavedResult> {
    ensure!(
        (1..=10_000).contains(&task_number),
        CollectionFailure::InvalidReference
    );
    let page = api
        .job_tasks(job, None, false, false, Some(task_number))
        .await
        .map_err(CollectionFailure::coordinator)?;
    let task = page["tasks"]
        .as_array()
        .and_then(|tasks| tasks.first())
        .filter(|task| {
            task["shard"].as_i64() == Some(i64::from(task_number - 1))
                && task["state"].as_str() == Some("accepted")
        })
        .context(CollectionFailure::SavedCopyMissing)?;
    let attempt =
        net::response_value(&task["attempt"]).context(CollectionFailure::SavedCopyMissing)?;
    let ciphertext_sha256 = task["output_sha256"]
        .as_str()
        .filter(|sha| hash_ok(sha))
        .context(CollectionFailure::SavedCopyMissing)?;
    let account = local_journal::account_namespace(api)
        .await
        .map_err(CollectionFailure::coordinator)?;
    let reference = saved_result::Reference {
        account: &account,
        job,
        attempt,
        ciphertext_sha256,
    };
    let (bytes, plaintext_sha256) = saved_result::read(dir, &reference)
        .context(CollectionFailure::SavedCopyUnreadable)?
        .context(CollectionFailure::SavedCopyMissing)?;
    Ok(SavedResult {
        account,
        attempt,
        ciphertext_sha256: ciphertext_sha256.to_owned(),
        plaintext_sha256,
        bytes,
    })
}

pub(crate) async fn download_for_pickup(
    api: &Api,
    dir: &Path,
    sha: &str,
    attempt: Uuid,
    intent: Option<pickup::Intent>,
) -> Result<VerifiedResult> {
    receive_result(
        api,
        dir,
        sha,
        Some(attempt),
        intent,
        |reference, _, data, _| {
            peer::save_download(dir, sha, data)?;
            saved_result::remember(dir, reference, data)
        },
    )
    .await
}

pub(crate) struct ResultAuthority {
    pub key: ed25519_dalek::VerifyingKey,
    pub tenant: Uuid,
    detailed_evidence: bool,
    direct_rendezvous: bool,
}

pub(crate) async fn result_authority(api: &Api) -> Result<ResultAuthority> {
    let me: Value = api
        .get("/v1/me")
        .await
        .map_err(CollectionFailure::coordinator)?;
    let detailed_evidence = me["result_segment_evidence"].as_bool().unwrap_or(false);
    let direct_rendezvous = me["result_direct_rendezvous"].as_bool().unwrap_or(false);
    let key = verifying(
        me["dispatch_public"]
            .as_str()
            .context(CollectionFailure::Authorization)?,
    )
    .context(CollectionFailure::Authorization)?;
    let tenant: Uuid =
        net::response_value(&me["tenant"]).context(CollectionFailure::Authorization)?;
    ensure!(!tenant.is_nil(), CollectionFailure::Authorization);
    Ok(ResultAuthority {
        key,
        tenant,
        detailed_evidence,
        direct_rendezvous,
    })
}

pub(crate) fn replay_output(
    dir: &Path,
    manifest: &compute_protocol::domain::Manifest,
    clear: &[u8],
) -> Result<(), ValidationFailure> {
    // Structural validation of an embedding cannot authorize a result fee.
    if manifest.quote.is_gpu_result() && !manifest.result_tariff() {
        return Err(ValidationFailure::OutputMismatch);
    }
    let original = peer::original(dir, manifest.tenant, &manifest.shard.input_sha256)
        .map_err(|_| ValidationFailure::OriginalUnavailable)?;
    validate_output(
        manifest.template.kind.id(),
        &manifest.shard.parameters,
        &original,
        clear,
    )
    .map_err(|_| ValidationFailure::OutputMismatch)
}

/// The caller must already have validated the plaintext and made it durable.
/// A retry must use the original signed transfer, even after a restart.
pub(crate) async fn acknowledge_result(
    api: &Api,
    owner: &ed25519_dalek::SigningKey,
    permit: &Permit,
    transfer: &TransferProof,
) -> Result<Value> {
    let validation = compute_protocol::crypto::sign(owner, "validated-result", permit)
        .context(CollectionFailure::Confirmation)?;
    let ack = api
        .post_result_report(
            ResultReport::Acknowledgement,
            &json!({"permit":transfer.permit,"receipt":transfer.receipt,"validation":validation}),
        )
        .await
        .context(CollectionFailure::Confirmation)?;
    confirm_delivery(ack)
}

pub(crate) async fn receive_result(
    api: &Api,
    dir: &Path,
    sha: &str,
    attempt: Option<Uuid>,
    intent: Option<pickup::Intent>,
    save: impl FnOnce(
        saved_result::Reference<'_>,
        &compute_protocol::domain::Manifest,
        &[u8],
        &TransferProof,
    ) -> Result<()>,
) -> Result<VerifiedResult> {
    ensure!(hash_ok(sha), CollectionFailure::InvalidReference);
    let ResultAuthority {
        key,
        tenant,
        detailed_evidence,
        direct_rendezvous,
    } = result_authority(api).await?;
    let owner = crate::peer::identity(dir).context(CollectionFailure::LocalIdentity)?;
    let account = api.account_namespace(tenant);
    let recipient = peer::recipient(dir).context(CollectionFailure::LocalIdentity)?;
    let journal = intent
        .map(|_| pickup::Journal::open(dir, &account))
        .transpose()
        .map_err(|error| CollectionFailure::storage(error, CollectionFailure::Pickup))?;
    Peer::with_endpoint(None, async move |receiver| {
        let mut batch = journal.as_ref().zip(intent)
            .map(|(journal, intent)| journal.begin_file(intent))
            .transpose()
            .map_err(|error| CollectionFailure::storage(error, CollectionFailure::Pickup))?;
        let mut attempt = attempt;
        let mut retry = 0;
        let mut use_listener = false;
        let (manifest, permit, bytes, transfer) = loop {
            // A fresh authorization binds a retry to the installed listener.
            let shared = if use_listener && direct_rendezvous && detailed_evidence {
                peer::shared_pickup::connect(&key).await
            } else { None };
            let read = ResultRead {
                attempt,
                tenant,
                receiver: shared.as_ref().map_or_else(|| receiver.address().id, |s| s.address.id.clone()),
                result_sha256: sha.into(),
                expires: UtcInstant::now() + time::Duration::seconds(60),
                direct: if let Some(s) = &shared {
                    s.address.direct.clone()
                } else if direct_rendezvous && detailed_evidence {
                    receiver.result_candidates().context(CollectionFailure::LocalIdentity)?
                } else {
                    Vec::new()
                },
            };
            let delivery: Delivery = api
                .post(
                    &format!("/v1/results/{sha}/ticket"),
                    &ResultRequest {
                        attempt,
                    authorization: compute_protocol::crypto::sign(&owner, "result-read", &read)
                        .context(CollectionFailure::Authorization)?,
                    },
                )
            .await
            .map_err(CollectionFailure::coordinator)?;
            let ticket: Permit =
                compute_protocol::crypto::verify(&key, "peer-read", &delivery.ticket.permit)
                    .context(CollectionFailure::Authorization)?;
            let dispatch = api.get(&format!("/v1/attempts/{}/dispatch", ticket.attempt))
                .await.map_err(CollectionFailure::coordinator)?;
            let manifest = delivery.verify_dispatch(&key, &dispatch, &read, &recipient, UtcInstant::now())
                .context(CollectionFailure::Authorization)?;
            if let Some(batch) = &batch {
                batch.check(manifest.job, manifest.task, manifest.attempt).context(CollectionFailure::Pickup)?;
            }
            let fetched = if let Some(s) = shared {
                s.receive(&delivery.ticket, &ticket, &key).await
            } else {
                receiver.fetch_result(&delivery.ticket, &key, dir, detailed_evidence).await
            };
            match fetched {
                Ok((permit, bytes, transfer)) => break (manifest, permit, bytes, transfer),
                Err(error) => {
                    use_listener |= error.downcast_ref::<peer::DirectResultUnavailable>().is_some();
                    if let Some(failure) = CollectionFailure::transfer_failure(&error, retry) {
                        return Err(error.context(failure));
                    }
                    tracing::info!(attempt=%ticket.attempt,reason = crate::diagnostics::failure(&error),"retrying interrupted result download");
                    retry += 1;
                    attempt = Some(ticket.attempt);
                    tokio::time::sleep(std::time::Duration::from_millis(250 * retry)).await;
                }
            }
        };
        api.post_result_report(ResultReport::Transfer, &transfer)
            .await.context(CollectionFailure::Evidence)?;
    let verified = (|| {
        let clear = peer::decrypt(dir, &bytes).map_err(|_| ValidationFailure::DecryptionFailed)?;
        replay_output(dir, &manifest, &clear)?;
        Ok::<_, ValidationFailure>(clear)
    })();
    let clear = match verified {
        Ok(clear) => clear,
        Err(failure) => {
            let outcome = Rejection {
                transfer: permit.transfer,
                attempt: permit.attempt,
                failure,
            };
                let report = async {
                    let signed = compute_protocol::crypto::sign(&owner, "validation-rejected", &outcome)?;
                    api.post::<Value>("/v1/results/rejection", &signed).await
                }.await;
                if let Err(error) = report {
                    tracing::warn!(attempt=%permit.attempt,reason = crate::diagnostics::failure(&error),"could not record result rejection");
                }
                let error = match failure {
                    ValidationFailure::OriginalUnavailable => CollectionFailure::OriginalInput,
                    _ => CollectionFailure::Verification,
                };
                anyhow::bail!(error);
        }
    };
    save(
        saved_result::Reference {
                account: &account,
            job: manifest.job,
            attempt: manifest.attempt,
            ciphertext_sha256: sha,
        },
        &manifest, &clear, &transfer,
    )
        .map_err(|error| CollectionFailure::storage(error, CollectionFailure::Save))?;
        if let Some(batch) = &mut batch {
            batch.record(manifest.job, manifest.task, manifest.attempt, sha, &clear)
                .map_err(|error| CollectionFailure::storage(error, CollectionFailure::Pickup))?;
        }
        let ack = acknowledge_result(api, &owner, &permit, &transfer).await?;
        tracing::info!(
            job = %manifest.job,
            task = %manifest.task,
            attempt = %manifest.attempt,
            transfer = %permit.transfer,
            "coordinator confirmed result delivery"
        );
        if let Some(batch) = &mut batch
            && let Err(error) = batch.confirm(manifest.attempt)
        {
            tracing::warn!(attempt=%manifest.attempt,reason = crate::diagnostics::failure(&error),"could not record local delivery confirmation");
        }
    if let Err(error) = Peer::clear_result_checkpoint(dir, &permit) {
        tracing::warn!(attempt=%permit.attempt,reason = crate::diagnostics::failure(&error),"could not remove completed result checkpoint");
    }
        Ok(VerifiedResult {
            account,
            plaintext_sha256: digest(&clear),
            bytes: clear,
            delivery: ack,
        })
    }).await
        .map_err(|error| {
            if error.downcast_ref::<CollectionFailure>().is_some() {
                error
            } else {
                error.context(CollectionFailure::Interrupted)
            }
        })
}

fn validate_output(
    template: &str,
    parameters: &Parameters,
    input: &[u8],
    actual: &[u8],
) -> Result<()> {
    ensure!(
        parameters.kind().id() == template,
        "result template mismatch"
    );
    let expected = match parameters {
        Parameters::LineStats {} => line_stats(input)?,
        Parameters::WavFlac { compression } => compute_workloads::media::flac(input, *compression)?,
        Parameters::VectorAdd { elements, seed } => {
            return compute_workloads::gpu::verify_vector(input, *elements, *seed, actual);
        }
        Parameters::Embeddings { .. } => {
            return compute_workloads::gpu::verify_embedding(actual);
        }
    };
    ensure!(
        expected == actual,
        "result differs from deterministic replay"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_registration_requires_the_current_serving_process() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut address = Address {
            id: "a".repeat(64),
            direct: vec!["127.0.0.1:49152".parse()?],
        };
        let path = dir.path().join("address.json");
        std::fs::write(&path, serde_json::to_vec(&address)?)?;
        assert!(active_input_address(dir.path()).is_err());

        let first = publish_input_address(dir.path(), &address)?;
        assert_eq!(active_input_address(dir.path())?, address);
        address.direct[0].set_port(49153);
        let second = publish_input_address(dir.path(), &address)?;
        drop(first);
        assert_eq!(active_input_address(dir.path())?, address);
        // Model a child between fork and exec holding the same file description.
        let inherited = second.0.try_clone()?;
        drop(second);
        assert!(path.is_file());
        assert!(active_input_address(dir.path()).is_err());
        drop(inherited);
        Ok(())
    }

    #[test]
    fn input_capacity_preserves_existing_content_and_distinguishes_disk_errors() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = dir.path().join("origin");
        peer::init(&cache)?;
        let tenant = Uuid::new_v4();
        let input = Content::Input;
        let first = peer::save(&cache, tenant, input, b"first")?;
        let sparse = cache.join("blobs/existing");
        fs::File::create(&sparse)?.set_len(256 * 1024 * 1024 - 5)?;
        let failure = peer::save(&cache, tenant, input, b"x")
            .map_err(InputFailure::storage)
            .unwrap_err();
        assert_eq!(
            failure.downcast_ref::<InputFailure>().unwrap().code(),
            "input_cache_full"
        );
        assert_eq!(crate::diagnostics::failure(&failure), "cache_full");
        assert_eq!(peer::save(&cache, tenant, input, b"first")?, first);
        assert_eq!(fs::read_dir(cache.join("blobs"))?.count(), 2);
        fs::remove_file(sparse)?;
        peer::save(&cache, tenant, input, b"x")?;
        for error in [
            net::disk_headroom(&cache, u64::MAX).unwrap_err(),
            std::io::Error::from_raw_os_error(libc::EDQUOT).into(),
            std::io::Error::from_raw_os_error(libc::ENOSPC).into(),
        ] {
            let failure = InputFailure::storage(error.context("private input path"));
            assert_eq!(
                failure.downcast_ref::<InputFailure>().unwrap().code(),
                "input_storage_full"
            );
            assert_eq!(crate::diagnostics::failure(&failure), "storage_full");
            assert!(!failure.to_string().contains("private"));
        }
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(!InputFailure::storage(denied.into()).is::<InputFailure>());
        Ok(())
    }

    #[test]
    fn local_storage_failures_do_not_retry_result_pickup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let headroom = net::disk_headroom(dir.path(), u64::MAX).unwrap_err();
        for error in [
            headroom,
            std::io::Error::from_raw_os_error(libc::ENOSPC).into(),
            std::io::Error::from_raw_os_error(libc::EDQUOT).into(),
        ] {
            let error = error.context("writing the result");
            assert!(matches!(
                CollectionFailure::transfer_failure(&error, 0),
                Some(CollectionFailure::StorageFull)
            ));
            let saved = CollectionFailure::storage(error, CollectionFailure::Save);
            assert!(matches!(
                saved.downcast_ref(),
                Some(CollectionFailure::StorageFull)
            ));
        }
        assert!(matches!(
            CollectionFailure::transfer_failure(&peer::ResultCheckpointBusy.into(), 0),
            Some(CollectionFailure::AlreadyDownloading)
        ));

        let interrupted = std::io::Error::from(std::io::ErrorKind::ConnectionReset).into();
        assert!(CollectionFailure::transfer_failure(&interrupted, 0).is_none());
        assert!(CollectionFailure::transfer_failure(&interrupted, 1).is_none());
        assert!(matches!(
            CollectionFailure::transfer_failure(&interrupted, 2),
            Some(CollectionFailure::Interrupted)
        ));
        Ok(())
    }

    #[test]
    fn delivery_requires_explicit_acceptance() -> Result<()> {
        for ack in [
            json!({}),
            json!({"accepted":false}),
            json!({"accepted":"true"}),
            json!(true),
        ] {
            let error = confirm_delivery(ack).unwrap_err();
            assert!(matches!(
                error.downcast_ref(),
                Some(CollectionFailure::Confirmation)
            ));
        }
        let acknowledgement = json!({"accepted":true});
        assert_eq!(confirm_delivery(acknowledgement.clone())?, acknowledgement);
        Ok(())
    }
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        sync::Barrier,
        thread,
    };

    #[test]
    fn result_publication_is_private_and_idempotent_under_contention() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let out = dir.path().join("output");
        let start = Barrier::new(4);
        thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        net::publish_result(&out, b"verified")
                    })
                })
                .collect();
            for worker in workers {
                worker.join().unwrap()?;
            }
            Ok::<_, anyhow::Error>(())
        })?;
        assert_eq!(fs::metadata(&out)?.permissions().mode() & 0o777, 0o600);
        assert!(net::publish_result(&out, b"different").is_err());
        let alias = dir.path().join("alias");
        symlink(&out, &alias)?;
        assert!(net::publish_result(&alias, b"verified").is_err());
        assert_eq!(fs::read(out)?, b"verified");
        Ok(())
    }

    #[test]
    fn failed_write_leaves_result_retryable() -> Result<()> {
        const CHILD_DIR: &str = "COMPUTE_POOL_TEST_RESULT_WRITE_LIMIT_DIR";
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            // This branch runs only in the dedicated child test process.
            let limit = libc::rlimit {
                rlim_cur: 1024,
                rlim_max: 1024,
            };
            unsafe {
                assert_ne!(libc::signal(libc::SIGXFSZ, libc::SIG_IGN), libc::SIG_ERR);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            let error =
                net::publish_result(&Path::new(&dir).join("output"), &[1; 4096]).unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<std::io::Error>()
                    .and_then(|e| e.raw_os_error()),
                Some(libc::EFBIG),
                "{error:#}"
            );
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        // Pipes keep the test harness output outside the child's file limit.
        let child = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "consumer::tests::failed_write_leaves_result_retryable",
            ])
            .env(CHILD_DIR, dir.path())
            .output()?;
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "{child:?}"
        );
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        let out = dir.path().join("output");
        net::publish_result(&out, &[1; 4096])?;
        assert_eq!(fs::read(out)?, [1; 4096]);
        Ok(())
    }

    #[test]
    fn interrupted_desktop_download_reclaims_only_its_reserved_stage() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let peer = dir.path().join("peer");
        peer::init(&peer)?;
        let saved = digest(b"existing ciphertext");
        peer::save_download(&peer, &saved, b"accepted")?;
        let downloads = peer.join("downloads");
        let stage = downloads.join(net::DOWNLOAD_STAGE);
        net::private(&stage, b"")?;
        fs::OpenOptions::new()
            .write(true)
            .open(&stage)?
            .set_len(256 * 1024 * 1024)?;
        let external = downloads.join(format!("{}aB12cD", net::RESULT_STAGING_PREFIX));
        net::private(&external, b"possibly live CLI transfer")?;
        peer::save_download(&peer, &digest(b"next ciphertext"), b"next")?;
        assert!(!stage.exists());
        assert_eq!(fs::read(downloads.join(&saved))?, b"accepted");
        assert_eq!(fs::read(&external)?, b"possibly live CLI transfer");

        // The periodic cache sweep runs the same cleanup without a new download.
        net::private(&stage, b"partial")?;
        peer::save(&peer, Uuid::new_v4(), Content::Input, b"input")?;
        assert!(!stage.exists());
        let outside = dir.path().join("personal-output");
        net::private(&outside, b"keep")?;
        symlink(&outside, &stage)?;
        assert!(peer::save_download(&peer, &saved, b"accepted").is_err());
        assert!(stage.is_symlink());
        assert_eq!(fs::read(outside)?, b"keep");
        Ok(())
    }

    #[test]
    fn browser_rejects_redirected_directory_and_bounds_empty_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let peer = dir.path().join("peer");
        peer::init(&peer)?;
        let downloads = peer.join("downloads");
        symlink(dir.path(), &downloads)?;
        let sha = digest(b"new");
        assert!(peer::save_download(&peer, &sha, b"").is_err());
        assert!(!dir.path().join(&sha).exists());
        fs::remove_file(&downloads)?;
        fs::create_dir(&downloads)?;
        fs::set_permissions(&downloads, fs::Permissions::from_mode(0o700))?;
        for i in 0..4095 {
            fs::File::create(downloads.join(i.to_string()))?;
        }
        peer::save_download(&peer, &sha, b"")?;
        let error = peer::save_download(&peer, &digest(b"extra"), b"").unwrap_err();
        let failure = CollectionFailure::storage(error, CollectionFailure::Save);
        assert!(matches!(
            failure.downcast_ref(),
            Some(CollectionFailure::CacheFull(
                peer::CacheLimit::DownloadFiles
            ))
        ));
        assert!(failure.to_string().contains("4096 files"));
        peer::save_download(&peer, &sha, b"")?;
        Ok(())
    }

    #[test]
    fn browser_download_quota_serializes_admission_and_allows_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let peer = dir.path().join("peer");
        peer::init(&peer)?;
        let old = digest(b"first ciphertext");
        peer::save_download(&peer, &old, b"first")?;
        let downloads = peer.join("downloads");
        fs::File::create(downloads.join(digest(b"older ciphertext")))?
            .set_len(256 * 1024 * 1024 - 6)?;
        let start = Barrier::new(2);
        let outcomes = thread::scope(|scope| {
            let workers: Vec<_> = [b"a", b"b"]
                .into_iter()
                .map(|content| {
                    let (start, peer) = (&start, &peer);
                    scope.spawn(move || {
                        start.wait();
                        peer::save_download(peer, &digest(content), content)
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1);
        let error = outcomes.into_iter().find_map(Result::err).unwrap();
        let failure = CollectionFailure::storage(error, CollectionFailure::Save);
        assert!(matches!(
            failure.downcast_ref(),
            Some(CollectionFailure::CacheFull(
                peer::CacheLimit::DownloadBytes
            ))
        ));
        assert!(failure.to_string().contains("256 MiB"));
        peer::save_download(&peer, &old, b"first")?;
        assert_eq!(fs::read_dir(downloads)?.count(), 3);
        Ok(())
    }
    #[test]
    fn vector_acceptance_requires_the_original_offsets_seed_and_exact_result() {
        let params = Parameters::VectorAdd {
            elements: 8,
            seed: 17,
        };
        let input = b"[-7,5]";
        let output = br#"{"elements":8,"sum":176,"device":"cuda"}"#;
        validate_output("vector-add", &params, input, output).unwrap();
        assert!(validate_output("vector-add", &params, b"[-7,6]", output).is_err());
        let other_seed = Parameters::VectorAdd {
            elements: 8,
            seed: 18,
        };
        assert!(validate_output("vector-add", &other_seed, input, output).is_err());
        let altered = br#"{"elements":8,"sum":175,"device":"cuda"}"#;
        assert!(validate_output("vector-add", &params, input, altered).is_err());
    }

    #[test]
    fn media_acceptance_requires_exact_transformation() {
        let wav = include_bytes!("../../../examples/tone.wav");
        let params = Parameters::WavFlac { compression: 5 };
        let valid = compute_workloads::media::flac(wav, 5).unwrap();
        validate_output("wav-flac", &params, wav, &valid).unwrap();
        let mut other = wav.to_vec();
        other[44] ^= 1;
        assert!(validate_output("wav-flac", &params, &other, &valid).is_err());
        assert!(validate_output("wav-flac", &params, wav, &valid[1..]).is_err());
        assert!(validate_output("line-stats", &params, wav, &valid).is_err());
        assert!(
            validate_output(
                "embeddings",
                &Parameters::Embeddings { max_tokens: 1 },
                wav,
                &valid
            )
            .is_err()
        );
    }
}
