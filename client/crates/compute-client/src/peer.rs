//! Local artifact storage and authenticated peer-to-peer transfer.
use crate::net;
use anyhow::{Context, Result, ensure};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{Envelope, generate_signing_key, verify},
    domain::{MAX_BLOB, digest, hash_ok},
    peer::*,
};
use ed25519_dalek::{SigningKey, VerifyingKey};
use iroh::endpoint::{Connection, PeerEgress};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr, endpoint::presets,
};
use std::{
    collections::BTreeMap,
    env, fs,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};
use uuid::Uuid;
#[path = "result_chunks.rs"]
mod result_chunks;
#[path = "shared_pickup.rs"]
pub(crate) mod shared_pickup;
const ALPN: &[u8] = b"compute-pool/artifact/2";
const REVERSE_RESULT_ALPN: &[u8] = b"compute-pool/result-pickup/1";
const RENDEZVOUS_CONNECT: Duration = Duration::from_secs(12);
const RENDEZVOUS_WORKERS: usize = 4;

#[derive(Debug)]
pub(crate) struct DirectResultUnavailable;

impl std::fmt::Display for DirectResultUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Direct download unavailable")
    }
}

impl std::error::Error for DirectResultUnavailable {}
const CACHE_MIB: u64 = 256;
const DISK_LIMIT: u64 = CACHE_MIB * 1024 * 1024;
const CACHE_FILES: usize = 4096;

#[derive(Debug, Clone, Copy)]
pub(crate) enum CacheLimit {
    Artifacts,
    DownloadBytes,
    DownloadFiles,
}

impl std::fmt::Display for CacheLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Artifacts => write!(
                f,
                "The peer cache is limited to {CACHE_MIB} MiB and {CACHE_FILES} files. Reuse an existing input or archive unused files after all dependent jobs and schedules finish."
            ),
            Self::DownloadBytes => write!(
                f,
                "Saved results would exceed {CACHE_MIB} MiB. Export older results and move their verified copies out of downloads before retrying."
            ),
            Self::DownloadFiles => write!(
                f,
                "The downloads folder holds {CACHE_FILES} files. Export older results and move their verified copies out of downloads before retrying."
            ),
        }
    }
}

impl std::error::Error for CacheLimit {}
pub(crate) const REPORT_LIMIT: usize = 2048;
const RETENTION: Duration = Duration::from_secs(86400);
pub(crate) const MAX_RESULT_RETENTION: Duration = Duration::from_secs(3 * 86400);

#[derive(Debug)]
pub(crate) struct ResultCheckpointBusy;

impl std::fmt::Display for ResultCheckpointBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("partial result is already in use")
    }
}

impl std::error::Error for ResultCheckpointBusy {}

fn permit_deadline(permit: &Permit) -> Result<tokio::time::Instant> {
    let start = tokio::time::Instant::now();
    let remaining =
        Duration::try_from(permit.expires - UtcInstant::now()).context("peer grant expired")?;
    Ok(start + remaining.min(Duration::from_secs(20)))
}

pub(crate) fn check_transfer_time(permit: &Permit, deadline: tokio::time::Instant) -> Result<()> {
    ensure!(
        UtcInstant::now() < permit.expires && tokio::time::Instant::now() < deadline,
        "peer grant expired"
    );
    Ok(())
}

pub(crate) fn report_count(path: &Path) -> Result<usize> {
    match fs::read_dir(path) {
        Ok(items) => Ok(items
            .take(REPORT_LIMIT)
            .try_fold(0, |n, item| item.map(|_| n + 1))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e.into()),
    }
}

#[path = "desktop_identity.rs"]
mod desktop_identity;
pub use desktop_identity::desktop_identity;

pub fn init(dir: &Path) -> Result<()> {
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let lock = fs::File::open(parent)?;
    lock.lock()?;
    create_identity(dir)
}

fn create_identity(dir: &Path) -> Result<()> {
    use age::secrecy::ExposeSecret;
    ensure!(!dir.exists(), "peer identity directory exists");
    let key = generate_signing_key()?;
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    net::private(&dir.join("peer.key"), hex::encode(key.to_bytes()))?;
    net::private(
        &dir.join("peer.pub"),
        hex::encode(key.verifying_key().to_bytes()),
    )?;
    #[expect(deprecated, reason = "Compute Pool v1 peers use X25519 recipient keys")]
    let identity = age::x25519::Identity::generate();
    net::private(
        &dir.join("recipient.key"),
        identity.to_string().expose_secret().as_bytes(),
    )?;
    net::private(&dir.join("recipient.pub"), identity.to_public().to_string())?;
    fs::create_dir(dir.join("blobs"))?;
    Ok(())
}
pub(crate) fn check_private(dir: &Path) -> Result<()> {
    let stat = fs::symlink_metadata(dir)?;
    ensure!(
        stat.is_dir()
            && stat.permissions().mode() & 0o077 == 0
            && stat.uid() == unsafe { libc::geteuid() },
        "peer directory must be private and user-owned"
    );
    Ok(())
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum InputReceivers {
    Pinned(std::collections::BTreeSet<String>),
    Delegated(Delegation),
}

#[derive(serde::Serialize, serde::Deserialize)]
enum Delegation {
    #[serde(rename = "delegate-to-coordinator")]
    Coordinator,
}

pub fn configure_input_receivers(dir: &Path, keys: &[PathBuf], delegate: bool) -> Result<()> {
    check_private(dir)?;
    ensure!(
        keys.len() <= 10000 && (!delegate || keys.is_empty()),
        "choose provider keys or delegation"
    );
    let policy = if delegate {
        InputReceivers::Delegated(Delegation::Coordinator)
    } else {
        let mut pins = std::collections::BTreeSet::new();
        for file in keys {
            let contents = net::bounded_file(file)?;
            let key = compute_protocol::crypto::verifying(std::str::from_utf8(&contents)?.trim())?;
            pins.insert(hex::encode(key.to_bytes()));
        }
        InputReceivers::Pinned(pins)
    };
    let _lock = cache_lock(dir)?;
    let temp = dir.join(format!("staged-{}", Uuid::new_v4()));
    net::private(&temp, serde_json::to_vec(&policy)?)?;
    fs::rename(temp, dir.join("trusted-input-receivers.json"))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub(crate) fn input_trust_status(dir: &Path) -> serde_json::Value {
    match net::load_optional::<InputReceivers>(&dir.join("trusted-input-receivers.json")) {
        Ok(Some(InputReceivers::Pinned(keys))) => {
            serde_json::json!({"mode":"pinned","providers":keys.len()})
        }
        Ok(Some(InputReceivers::Delegated(_))) => {
            serde_json::json!({"mode":"delegate-to-coordinator"})
        }
        Ok(None) => serde_json::json!({"mode":"deny","reason":"missing policy"}),
        Err(_) => serde_json::json!({"mode":"deny","reason":"unreadable or invalid policy"}),
    }
}

// Called under the same lock as local trust replacement and quota reservation.
pub(crate) fn authorize_input(dir: &Path, p: &Permit) -> Result<()> {
    if p.content == Content::Input {
        ensure!(cfg!(test), "workload inputs must come from the coordinator");
        ensure!(
            p.result_recipient == recipient(dir)?,
            "consumer encryption identity mismatch"
        );
        let allowed = match net::load_optional(&dir.join("trusted-input-receivers.json"))? {
            Some(InputReceivers::Pinned(pins)) => pins.contains(&p.receiver),
            Some(InputReceivers::Delegated(Delegation::Coordinator)) => true,
            None => false,
        };
        ensure!(allowed, "receiver denied by local consumer policy");
    }
    Ok(())
}

fn blob(dir: &Path, t: Uuid, k: Content, sha: &str) -> Result<PathBuf> {
    ensure!(hash_ok(sha), "invalid digest");
    Ok(dir
        .join("blobs")
        .join(format!("{}-{t}-{sha}", k.directory())))
}
fn lock_file(dir: &Path) -> Result<fs::File> {
    Ok(fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("cache.lock"))?)
}
pub(crate) fn try_cache_lock(dir: &Path) -> Result<Option<fs::File>> {
    let lock = lock_file(dir)?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}
pub(crate) fn cache_lock(dir: &Path) -> Result<fs::File> {
    let lock = lock_file(dir)?;
    lock.lock()?;
    Ok(lock)
}
fn prune_transfer_starts(dir: &Path) -> Result<()> {
    let entries = match fs::read_dir(dir.join("transfer-started")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for item in entries {
        let item = item?;
        let name = item.file_name();
        if !name.to_str().is_some_and(|s| {
            let id = s.strip_suffix(".ready").unwrap_or(s);
            Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id)
        }) {
            continue;
        }
        // Another handler may have completed the transfer during this scan.
        let metadata = match fs::symlink_metadata(item.path()) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        if metadata.is_file()
            && SystemTime::now()
                .duration_since(metadata.modified()?)
                .unwrap_or_default()
                >= RETENTION
        {
            match fs::remove_file(item.path()) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(())
}
fn clear_cache_staging(dir: &Path) -> Result<()> {
    // All staging writers hold cache.lock. Recover space from a crash before rename.
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        let id = name.strip_prefix("staged-").or_else(|| {
            name.strip_suffix(".tmp").and_then(|n| {
                n.strip_prefix("usage-")
                    .or_else(|| n.strip_prefix("report-"))
            })
        });
        if id.is_some_and(|n| Uuid::parse_str(n).is_ok_and(|id| id.to_string() == n))
            && item.file_type()?.is_file()
        {
            fs::remove_file(item.path())?;
        }
    }
    Ok(())
}

fn result_identity(name: &str) -> Option<(Uuid, &str)> {
    let (tenant, sha) = name.strip_prefix("result-")?.rsplit_once('-')?;
    let id = Uuid::parse_str(tenant).ok()?;
    (id.to_string() == tenant && hash_ok(sha)).then_some((id, sha))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StoredFile {
    modified: SystemTime,
    device: u64,
    inode: u64,
}

impl StoredFile {
    fn read(meta: &fs::Metadata) -> Result<Self> {
        Ok(Self {
            modified: meta.modified()?,
            device: meta.dev(),
            inode: meta.ino(),
        })
    }
}

struct RetentionPage<'a> {
    after: Option<&'a str>,
    files: BTreeMap<String, (ResultRetentionKey, StoredFile)>,
}

impl RetentionPage<'_> {
    fn consider(&mut self, name: &str, tenant: Uuid, sha: &str, file: StoredFile) {
        if self.after.is_some_and(|cursor| name <= cursor) {
            return;
        }
        // Directory iteration is unordered. Keep only the next page in lexical order.
        if self.files.len() == RESULT_RETENTION_BATCH {
            if self
                .files
                .last_key_value()
                .is_some_and(|(last, _)| name >= last.as_str())
            {
                return;
            }
            self.files.pop_last();
        }
        let key = ResultRetentionKey {
            tenant,
            sha256: sha.to_owned(),
        };
        self.files.insert(name.to_owned(), (key, file));
    }
}

fn scan_blobs(dir: &Path, mut page: Option<&mut RetentionPage<'_>>) -> Result<(u64, usize)> {
    let mut total = 0u64;
    let mut count = 0;
    let mut first_error = None;
    let mut removed = false;
    for entry in fs::read_dir(dir)? {
        let outcome = (|| {
            let entry = entry?;
            let metadata = entry.metadata()?;
            ensure!(metadata.is_file(), "unexpected artifact entry");
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && let Some((tenant, sha)) = result_identity(name)
            {
                let file = StoredFile::read(&metadata)?;
                let age = file.modified.elapsed().unwrap_or_default();
                if age >= MAX_RESULT_RETENTION {
                    fs::remove_file(entry.path())?;
                    removed = true;
                    return Ok(());
                }
                if age >= RETENTION
                    && let Some(page) = page.as_deref_mut()
                {
                    page.consider(name, tenant, sha, file);
                }
            }
            total = total
                .checked_add(metadata.len())
                .context("cache size overflow")?;
            count += 1;
            Ok(())
        })();
        if let Err(error) = outcome {
            first_error.get_or_insert(error);
        }
    }
    if removed {
        fs::File::open(dir)?.sync_all()?;
    }
    first_error.map_or(Ok((total, count)), Err)
}

// Called with cache.lock held. Run each cleanup even if another area is
// damaged, but do not admit new files without trustworthy quota accounting.
fn scan(dir: &Path) -> Result<(u64, usize)> {
    scan_cache(dir, None)
}

fn scan_cache(dir: &Path, page: Option<&mut RetentionPage<'_>>) -> Result<(u64, usize)> {
    let blobs = scan_blobs(&dir.join("blobs"), page);
    let starts = prune_transfer_starts(dir);
    let partials = result_chunks::Checkpoint::prune(dir);
    let staging = clear_cache_staging(dir);
    let download = clear_download_stage(&dir.join("downloads"));
    starts?;
    partials?;
    staging?;
    download?;
    blobs
}
pub fn save(dir: &Path, t: Uuid, k: Content, data: &[u8]) -> Result<String> {
    Ok(save_artifact(dir, t, k, data, None)?.0)
}

pub fn save_result(dir: &Path, t: Uuid, data: &[u8], stored_at: SystemTime) -> Result<SystemTime> {
    if stored_at.elapsed()? >= MAX_RESULT_RETENTION {
        return Ok(stored_at);
    }
    Ok(save_artifact(dir, t, Content::EncryptedResult, data, Some(stored_at))?.1)
}
pub fn existing_result_time(
    dir: &Path,
    tenant: Uuid,
    sha: &str,
    bytes: u32,
) -> Result<Option<SystemTime>> {
    check_private(dir)?;
    let _lock = cache_lock(dir)?;
    let path = blob(dir, tenant, Content::EncryptedResult, sha)?;
    if net::matching_file(&path, bytes, sha)?.is_none() {
        return Ok(None);
    }
    let stored_at = fs::symlink_metadata(path)?.modified()?;
    Ok((stored_at.elapsed()? < MAX_RESULT_RETENTION).then_some(stored_at))
}

fn save_artifact(
    dir: &Path,
    t: Uuid,
    k: Content,
    data: &[u8],
    mut stored_at: Option<SystemTime>,
) -> Result<(String, SystemTime)> {
    check_private(dir)?;
    ensure!(data.len() <= MAX_BLOB, "artifact too large");
    if k == Content::EncryptedResult {
        ensure!(
            data.starts_with(b"age-encryption.org/v1\n"),
            "recipient-encrypted output required"
        )
    }
    let _lock = cache_lock(dir)?;
    let sha = digest(data);
    let dst = blob(dir, t, k, &sha)?;
    let replaceable = k == Content::EncryptedResult && stored_at.is_some();
    // Observe the old timestamp before scan can remove an expired copy.
    if let Some(time) = stored_at
        && let Some(meta) = cache_metadata(&dst)?
    {
        stored_at = Some(time.min(meta.modified()?));
    }
    let (mut total, mut count) = scan(dir)?;
    if let Some(time) = stored_at
        && time.elapsed()? >= MAX_RESULT_RETENTION
    {
        return Ok((sha, time));
    }
    if let Some(meta) = cache_metadata(&dst)? {
        if net::matching_file(&dst, data.len() as u32, &sha)?.is_some() {
            return Ok((sha, preserve_storage_time(&dst, stored_at)?));
        }
        ensure!(replaceable, "cache integrity failure");
        total = total
            .checked_sub(meta.len())
            .context("cache size accounting")?;
        count = count.checked_sub(1).context("cache entry accounting")?;
    }
    ensure!(
        total <= DISK_LIMIT - data.len() as u64 && count < CACHE_FILES,
        CacheLimit::Artifacts
    );
    net::disk_headroom(dir, data.len() as u64)?;
    let tmp = dir.join(format!("staged-{}", Uuid::new_v4()));
    net::private(&tmp, data)?;
    let modified = preserve_storage_time(&tmp, stored_at)?;
    fs::rename(tmp, &dst)?;
    fs::File::open(dir.join("blobs"))?.sync_all()?;
    Ok((sha, modified))
}

fn cache_metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(meta.is_file(), "unexpected cached artifact file type");
            Ok(Some(meta))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn preserve_storage_time(path: &Path, stored_at: Option<SystemTime>) -> Result<SystemTime> {
    let file = net::open_leaf(path)?;
    let modified = file.metadata()?.modified()?;
    if let Some(stored_at) = stored_at.filter(|time| *time < modified) {
        file.set_times(fs::FileTimes::new().set_modified(stored_at))?;
        file.sync_all()?;
        Ok(file.metadata()?.modified()?)
    } else {
        Ok(modified)
    }
}
pub fn original(dir: &Path, t: Uuid, sha: &str) -> Result<Vec<u8>> {
    let data = net::bounded_file(&blob(dir, t, Content::Input, sha)?)?;
    ensure!(digest(&data) == sha, "local input integrity");
    Ok(data)
}

fn retention_candidates(
    dir: &Path,
    after: Option<&str>,
) -> Result<BTreeMap<String, (ResultRetentionKey, StoredFile)>> {
    check_private(dir)?;
    let _lock = cache_lock(dir)?;
    let mut page = RetentionPage {
        after,
        files: BTreeMap::new(),
    };
    scan_cache(dir, Some(&mut page))?;
    Ok(page.files)
}

// A repair can replace a result while the coordinator is deciding. Repairs
// preserve the original timestamp, so check the underlying file as well.
fn remove_cleared(dir: &Path, cleared: Vec<(ResultRetentionKey, StoredFile)>) -> Result<()> {
    check_private(dir)?;
    let _lock = cache_lock(dir)?;
    let mut removed = false;
    let result = cleared
        .into_iter()
        .try_for_each(|(key, file)| -> Result<()> {
            let path = blob(dir, key.tenant, Content::EncryptedResult, &key.sha256)?;
            if let Some(meta) = cache_metadata(&path)?
                && StoredFile::read(&meta)? == file
                && file.modified.elapsed().unwrap_or_default() >= RETENTION
            {
                fs::remove_file(path)?;
                removed = true;
            }
            Ok(())
        });
    if removed {
        fs::File::open(dir.join("blobs"))?.sync_all()?;
    }
    result
}

/// Prune ciphertext only after the authenticated coordinator closes its pickup window.
pub async fn prune_provider_results(
    api: &net::Api,
    dir: &Path,
    after: &mut Option<String>,
) -> Result<()> {
    let root = dir.to_owned();
    let cursor = after.clone();
    let candidates =
        tokio::task::spawn_blocking(move || retention_candidates(&root, cursor.as_deref()))
            .await??;
    if candidates.is_empty() {
        *after = None;
        return Ok(());
    }
    let keys: Vec<_> = candidates.values().map(|(key, _)| key.clone()).collect();
    let batch = api.removable_results(&keys).await?;
    let mut approved = Vec::new();
    for (name, (key, file)) in candidates {
        // Advance even if a legacy lookup fails so the next sweep can reach other entries.
        *after = Some(name);
        if let Some(cleared) = &batch {
            if cleared.binary_search(&key).is_ok() {
                approved.push((key, file));
            }
        } else if api.result_removable(key.tenant, &key.sha256).await? {
            // Commit each legacy decision before the next fallible request.
            let root = dir.to_owned();
            tokio::task::spawn_blocking(move || remove_cleared(&root, vec![(key, file)])).await??;
        }
    }
    if !approved.is_empty() {
        let root = dir.to_owned();
        tokio::task::spawn_blocking(move || remove_cleared(&root, approved)).await??;
    }
    Ok(())
}

// The hard local expiry must run even when the coordinator is unavailable.
// Keep slow filesystem work off the peer's connection acceptance loop.
async fn maintain_cache(dir: &Path) -> Result<()> {
    let mut clean = tokio::time::interval(Duration::from_secs(60));
    clean.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        clean.tick().await;
        let root = dir.to_owned();
        let cleanup = tokio::task::spawn_blocking(move || {
            if let Some(_lock) = try_cache_lock(&root)? {
                scan(&root)?;
            }
            anyhow::Ok(())
        })
        .await?;
        if let Err(error) = cleanup {
            tracing::warn!(
                reason = crate::diagnostics::failure(&error),
                "peer cache cleanup will retry"
            );
        }
    }
}

// Only the internal publisher uses this exact basename, while holding cache.lock.
// Generic CLI staging can be live independently, even in this same directory.
fn clear_download_stage(downloads: &Path) -> Result<()> {
    let path = downloads.join(net::DOWNLOAD_STAGE);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    check_download_dir(downloads)?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.permissions().mode() & 0o077 == 0,
        "unsafe download staging file"
    );
    fs::remove_file(path)?;
    fs::File::open(downloads)?.sync_all()?;
    Ok(())
}

/// Browser downloads remain on the consumer after settlement. Serialize quota
/// admission across tabs and client processes that share the same peer identity.
pub(crate) fn save_download(dir: &Path, sha: &str, clear: &[u8]) -> Result<()> {
    ensure!(hash_ok(sha) && clear.len() <= MAX_BLOB, "invalid download");
    check_private(dir)?;
    let _lock = cache_lock(dir)?;
    let downloads = dir.join("downloads");
    match fs::DirBuilder::new().mode(0o700).create(&downloads) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    check_download_dir(&downloads)?;
    clear_download_stage(&downloads)?;
    fs::File::open(dir)?.sync_all()?;
    let dest = downloads.join(sha);
    match fs::symlink_metadata(&dest) {
        Ok(_) => return net::publish_download(&dest, clear),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let mut remaining = DISK_LIMIT - clear.len() as u64;
    for (i, item) in fs::read_dir(&downloads)?.enumerate() {
        ensure!(i < CACHE_FILES - 1, CacheLimit::DownloadFiles);
        let meta = fs::symlink_metadata(item?.path())?;
        ensure!(meta.is_file(), "unexpected download entry");
        remaining = remaining
            .checked_sub(meta.len())
            .context(CacheLimit::DownloadBytes)?;
    }
    net::disk_headroom(&downloads, clear.len() as u64)?;
    net::publish_download(&dest, clear)
}
fn check_download_dir(downloads: &Path) -> Result<()> {
    // Older versions used the process umask for this child of the private peer directory.
    let meta = fs::symlink_metadata(downloads)?;
    ensure!(
        meta.is_dir()
            && meta.uid() == unsafe { libc::geteuid() }
            && meta.permissions().mode() & 0o022 == 0,
        "unsafe download directory"
    );
    Ok(())
}

pub(crate) fn open_download(dir: &Path, sha: &str, size: usize) -> Result<fs::File> {
    ensure!(hash_ok(sha) && size <= MAX_BLOB, "invalid download");
    check_private(dir)?;
    let downloads = dir.join("downloads");
    check_download_dir(&downloads)?;
    let file = net::open_leaf(&downloads.join(sha))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() == size as u64 && meta.uid() == unsafe { libc::geteuid() },
        "verified local result has changed"
    );
    Ok(file)
}

pub fn decrypt(dir: &Path, cipher: &[u8]) -> Result<Vec<u8>> {
    check_private(dir)?;
    let key: age::x25519::Identity = fs::read_to_string(dir.join("recipient.key"))?
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid consumer identity"))?;
    Ok(age::decrypt(&key, cipher)?)
}
pub fn encrypt(key: &str, clear: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        compute_protocol::domain::result_recipient_ok(key),
        "invalid output recipient"
    );
    #[expect(deprecated, reason = "Compute Pool v1 peers use X25519 recipient keys")]
    let r: age::x25519::Recipient = key
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid output recipient"))?;
    Ok(age::encrypt(&r, clear)?)
}
#[derive(Clone)]
pub struct Peer {
    pub ep: Endpoint,
    routes: Arc<crate::peer_routes::PeerRoutes>,
    signer: SigningKey,
    advertised: Option<SocketAddr>,
    offers: tokio::sync::broadcast::Sender<(Uuid, Connection)>,
}
pub fn identity(dir: &Path) -> Result<SigningKey> {
    check_private(dir)?;
    compute_protocol::crypto::signing(&fs::read_to_string(dir.join("peer.key"))?)
}
fn local_setting(name: &str) -> Result<Option<String>> {
    env::var_os(name)
        .map(|s| {
            s.into_string()
                .map_err(|_| anyhow::anyhow!("invalid UTF-8 for {name}"))
        })
        .transpose()
}

impl Peer {
    pub fn acknowledge_coordinator_input(
        &self,
        report: SourceReport,
        server: &VerifyingKey,
        data: &[u8],
    ) -> Result<TransferProof> {
        use compute_protocol::crypto::{sign, verify};
        let permit: Permit = verify(server, "peer-read", &report.permit)?;
        let source = hex::encode(server.to_bytes());
        permit.authorize(&source, &self.address().id, UtcInstant::now())?;
        ensure!(
            permit.content == Content::Input
                && permit.bytes as usize == data.len()
                && permit.sha256 == digest(data),
            "coordinator input integrity"
        );
        permit.verify_source(&report.source)?;
        Ok(TransferProof {
            permit: report.permit,
            source: report.source,
            receipt: sign(&self.signer, "received", &permit)?,
        })
    }

    /// Own the socket until the operation has finished, including close on request cancellation.
    pub async fn with_endpoint<T>(
        dir: Option<&Path>,
        operation: impl AsyncFnOnce(Peer) -> Result<T>,
    ) -> Result<T> {
        let peer = Self::open(dir).await?;
        let endpoint = peer.ep.clone();
        let (finished, closing) = tokio::sync::oneshot::channel::<()>();
        let closer = tokio::spawn(async move {
            // Dropping the sender also wakes this task if the caller is cancelled.
            let _ = closing.await;
            endpoint.close().await;
        });
        let result = operation(peer).await;
        drop(finished);
        closer.await.context("peer shutdown task failed")?;
        result
    }

    /// Long-lived Linux services receive SIGTERM from Docker and systemd.
    pub async fn run_service(
        dir: &Path,
        operation: impl AsyncFnOnce(Peer) -> Result<()>,
    ) -> Result<()> {
        use tokio::signal::unix::{SignalKind, signal};
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        Self::with_endpoint(Some(dir), async move |peer| {
            tokio::select! {
                result = operation(peer) => result,
                _ = terminate.recv() => Ok(()),
                _ = interrupt.recv() => Ok(()),
            }
        })
        .await
    }

    pub async fn open(dir: Option<&Path>) -> Result<Self> {
        let key = if let Some(dir) = dir {
            identity(dir)?
        } else {
            generate_signing_key()?
        };
        let relay = local_setting("POOL_RELAY_URL")?
            .map(|s| {
                let u = reqwest::Url::parse(&s)?;
                ensure!(
                    u.scheme() == "https"
                        && u.username().is_empty()
                        && u.password().is_none()
                        && u.query().is_none()
                        && u.fragment().is_none()
                        && u.path() == "/",
                    "configured relay must use HTTPS"
                );
                Ok(s.parse::<iroh::RelayUrl>()?)
            })
            .transpose()?;
        Self::bind(
            key,
            relay,
            local_setting("POOL_PEER_BIND")?,
            &local_setting("POOL_RELAY_IPS")?.unwrap_or_default(),
            dir.is_some(),
        )
        .await
    }
    async fn bind(
        key: SigningKey,
        relay: Option<iroh::RelayUrl>,
        bind: Option<String>,
        relay_ips: &str,
        persistent: bool,
    ) -> Result<Self> {
        let routes = Arc::new(crate::peer_routes::PeerRoutes::from_env(relay.clone())?);
        let mut probes = iroh::NetReportConfig::minimal();
        probes.https_probes = relay.is_some();
        // Some VM NICs accept UDP_SEGMENT at socket setup but return EIO on
        // send. A handshake can succeed while every bulk transfer stalls.
        // Apply the same packetization to incoming and outgoing connections.
        let transport = iroh::endpoint::QuicTransportConfig::builder()
            .enable_segmentation_offload(false)
            .build();
        let mut b = Endpoint::builder(presets::Minimal)
            .transport_config(transport)
            .clear_address_lookup()
            .peer_egress(routes.clone())
            .dns_resolver(crate::relay_dns::RelayDns::resolver(&routes, relay_ips)?)
            .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
            .net_report_config(probes)
            .secret_key(SecretKey::from_bytes(&key.to_bytes()))
            .relay_mode(
                relay
                    .clone()
                    .map(|r| RelayMode::custom([r]))
                    .unwrap_or(RelayMode::Disabled),
            )
            .alpns(vec![
                result_chunks::SEGMENT_ALPN.to_vec(),
                result_chunks::ALPN.to_vec(),
                ALPN.to_vec(),
                REVERSE_RESULT_ALPN.to_vec(),
            ]);
        if let Some(ca) = local_setting("POOL_RELAY_CA")? {
            use rustls::pki_types::{CertificateDer, pem::PemObject};
            ensure!(relay.is_some(), "a relay CA requires a configured relay");
            let pem = net::bounded_file(Path::new(&ca))?;
            ensure!(pem.len() <= 65536, "relay CA bundle too large");
            let roots = CertificateDer::pem_slice_iter(&pem).collect::<Result<Vec<_>, _>>()?;
            ensure!(
                (1..=16).contains(&roots.len()),
                "relay CA bundle needs 1 to 16 certificates"
            );
            b = b.ca_tls_config(iroh::tls::CaTlsConfig::custom_roots(roots));
        }
        let mut advertised = None;
        if let Some(value) = local_setting("POOL_PEER_ADVERTISE")? {
            ensure!(
                bind.is_none(),
                "configure either POOL_PEER_ADVERTISE or POOL_PEER_BIND"
            );
            let lan = routes.lan_advertisement(&value)?;
            // Result pickups create one ephemeral receiver per transfer. Only the
            // identity that serves inputs or results owns the published UDP port.
            let port = if persistent { lan.port() } else { 0 };
            b = b
                .clear_ip_transports()
                .bind_addr(SocketAddr::from(([0, 0, 0, 0], port)))?;
            if persistent {
                advertised = Some(SocketAddr::V4(lan));
                b = b.external_addr(SocketAddr::V4(lan));
            }
        } else if let Some(bind) = bind {
            b = b
                .clear_ip_transports()
                .bind_addr(bind.parse::<SocketAddr>()?)?
        }
        let ep = b.bind().await?;
        Ok(Self {
            ep,
            routes,
            signer: key,
            advertised,
            offers: tokio::sync::broadcast::channel(8).0,
        })
    }
    /// Datagram attempts dropped locally, including retries and path probes.
    pub fn denied_route_packets(&self) -> u64 {
        self.routes.denied_count()
    }
    pub fn address(&self) -> Address {
        let addr = self.ep.addr();
        Address {
            id: hex::encode(self.signer.verifying_key().to_bytes()),
            direct: match self.advertised {
                Some(lan) => vec![lan],
                None => addr
                    .ip_addrs()
                    .copied()
                    .filter(|a| self.routes.advertises_ip(a))
                    .take(16)
                    .collect(),
            },
        }
    }
    pub(crate) fn result_candidates(&self) -> Result<Vec<SocketAddr>> {
        if !crate::private_lan::required()? {
            return Ok(Vec::new());
        }
        Ok(self
            .address()
            .direct
            .into_iter()
            .filter(|addr| {
                let ip = addr.ip().to_canonical();
                crate::private_lan::destination(ip) && !ip.is_loopback()
            })
            .take(4)
            .collect())
    }

    async fn provider_connection(
        &self,
        provider: EndpointId,
        transfer: Uuid,
    ) -> Result<Connection> {
        loop {
            let incoming = self.ep.accept().await.context("peer endpoint closed")?;
            let matched = tokio::time::timeout(Duration::from_secs(1), async {
                let conn = incoming.await?;
                ensure!(
                    conn.remote_id() == provider && conn.alpn() == REVERSE_RESULT_ALPN,
                    "unexpected result connection"
                );
                let mut request = conn.accept_uni().await?;
                let transfer_id = request.read_to_end(16).await?;
                ensure!(
                    transfer_id == transfer.as_bytes(),
                    "unexpected result transfer"
                );
                anyhow::Ok(conn)
            })
            .await;
            if let Ok(Ok(conn)) = matched {
                return Ok(conn);
            }
        }
    }

    pub fn receipt(&self, p: &Permit) -> Result<Envelope> {
        compute_protocol::crypto::sign(&self.signer, "received", p)
    }
    pub async fn fetch(
        &self,
        t: &Ticket,
        key: &VerifyingKey,
    ) -> Result<(Permit, Vec<u8>, TransferProof)> {
        self.fetch_inner(t, key, None, false, None).await
    }

    pub async fn fetch_result(
        &self,
        t: &Ticket,
        key: &VerifyingKey,
        storage: &Path,
        detailed_evidence: bool,
    ) -> Result<(Permit, Vec<u8>, TransferProof)> {
        self.fetch_inner(t, key, Some(storage), detailed_evidence, None)
            .await
    }

    async fn fetch_inner(
        &self,
        t: &Ticket,
        key: &VerifyingKey,
        storage: Option<&Path>,
        detailed_evidence: bool,
        incoming: Option<Connection>,
    ) -> Result<(Permit, Vec<u8>, TransferProof)> {
        let p: Permit = verify(key, "peer-read", &t.permit)?;
        ensure!(
            storage.is_none() || p.content == Content::EncryptedResult,
            "result permit required"
        );
        t.peer.validate()?;
        let me = self.address().id;
        ensure!(
            compute_protocol::domain::result_recipient_ok(&p.result_recipient),
            "invalid transfer recipient"
        );
        p.authorize(&t.peer.id, &me, UtcInstant::now())?;
        let deadline = permit_deadline(&p)?;
        let id: EndpointId = t.peer.id.parse()?;
        let mut addrs: Vec<_> = t
            .peer
            .direct
            .iter()
            .filter(|a| self.routes.allows(a))
            .copied()
            .map(TransportAddr::Ip)
            .collect();
        if let Some(r) = &self.routes.relay {
            addrs.push(TransportAddr::Relay(r.clone()))
        }
        let private_pickup = storage.is_some() && crate::private_lan::required()?;
        let reverse = private_pickup && detailed_evidence && !self.result_candidates()?.is_empty();
        let (data, source, segment) = tokio::time::timeout_at(deadline, async {
            let direct = async {
                ensure!(!addrs.is_empty(), "no locally permitted route to peer");
                let addr = EndpointAddr::from_parts(id, addrs);
                let conn = if storage.is_some() && detailed_evidence {
                self.ep.connect_with_opts(
                    addr,
                    result_chunks::SEGMENT_ALPN,
                    iroh::endpoint::ConnectOptions::new()
                        .with_additional_alpns(vec![result_chunks::ALPN.to_vec(), ALPN.to_vec()]),
                ).await?.await?
            } else if storage.is_some() {
                self.ep.connect_with_opts(
                    addr,
                    result_chunks::ALPN,
                    iroh::endpoint::ConnectOptions::new().with_additional_alpns(vec![ALPN.to_vec()]),
                ).await?.await?
            } else {
                self.ep.connect(addr, ALPN).await?
                };
                anyhow::Ok(conn)
            };
            let conn = if let Some(conn) = incoming {
                ensure!(conn.alpn() == REVERSE_RESULT_ALPN, "wrong pickup protocol");
                conn
            } else if reverse {
                tokio::time::timeout(RENDEZVOUS_CONNECT, async {
                    tokio::select! {
                        Ok(conn) = self.provider_connection(id, p.transfer) => Ok(conn),
                        Ok(conn) = direct => Ok(conn),
                        else => Err(DirectResultUnavailable),
                    }
                })
                .await.map_err(|_| DirectResultUnavailable)??
            } else if private_pickup {
                tokio::time::timeout(RENDEZVOUS_CONNECT, direct)
                    .await.context(DirectResultUnavailable)?
                    .context(DirectResultUnavailable)?
            } else {
                direct.await?
            };
            ensure!(conn.remote_id() == id, "peer identity mismatch");
            let (mut tx, mut rx) = conn.open_bi().await?;
            check_transfer_time(&p, deadline)?;
            let detailed = conn.alpn() == result_chunks::SEGMENT_ALPN || conn.alpn() == REVERSE_RESULT_ALPN;
            if detailed || conn.alpn() == result_chunks::ALPN {
                let storage = storage.context("missing checkpoint directory")?;
                let (mut checkpoint, mut data) = result_chunks::Checkpoint::load(storage, &p)?;
                let offset = data.len();
                if offset < p.bytes as usize {
                    net::disk_headroom(storage, u64::from(p.bytes) - offset as u64)?;
                }
                let prefix_sha256 = digest(&data);
                tx.write_all(&serde_json::to_vec(&result_chunks::Request {
                    permit: t.permit.clone(),
                    offset: offset as u32,
                    prefix_sha256: prefix_sha256.clone(),
                })?).await?;
                tx.finish()?;
                let mut status = [0];
                rx.read_exact(&mut status).await?;
                if status == [1] {
                    checkpoint.remove(offset)?;
                    anyhow::bail!("provider rejected checkpoint; retry from the beginning");
                }
                ensure!(status == [0], "invalid result resume response");
                // The signed permit bounds the final buffer. Read into it directly,
                // persisting only complete chunks whose digest has been checked.
                let total = p.bytes as usize;
                data.try_reserve_exact(total - offset)?;
                data.resize(total, 0);
                let mut position = offset;
                for chunk in data[offset..].chunks_mut(result_chunks::CHUNK) {
                    check_transfer_time(&p, deadline)?;
                    let mut sha = [0; 64];
                    rx.read_exact(&mut sha).await?;
                    rx.read_exact(chunk).await?;
                    ensure!(digest(chunk).as_bytes() == sha, "result chunk digest mismatch");
                    check_transfer_time(&p, deadline)?;
                    checkpoint.append(position, chunk)?;
                    position += chunk.len();
                }
                if digest(&data) != p.sha256 {
                    checkpoint.remove(data.len())?;
                    anyhow::bail!("result digest differs from coordinator permit");
                }
                let evidence = rx.read_to_end(4096).await?;
                tracing::info!(attempt=%p.attempt,transfer=%p.transfer,resumed_bytes=offset,received_bytes=data.len()-offset,"result chunks received");
                let segment = detailed.then(|| ResultSegment {
                    permit: p.clone(),
                    offset: offset as u32,
                    prefix_sha256,
                    suffix_sha256: if offset == 0 { p.sha256.clone() } else { digest(&data[offset..]) },
                });
                return Ok::<_, anyhow::Error>((data, serde_json::from_slice::<Envelope>(&evidence)?, segment));
            }
            if let Some(storage) = storage {
                net::disk_headroom(storage, u64::from(p.bytes))?;
            }
            tx.write_all(&serde_json::to_vec(&t.permit)?).await?;
            tx.finish()?;
            let mut frame = rx.read_to_end(p.bytes as usize + 4096).await?;
            ensure!(frame.len() > p.bytes as usize, "missing source receipt");
            let tail = frame.split_off(p.bytes as usize);
            ensure!(digest(&frame) == p.sha256, "peer artifact integrity failure");
            let source: Envelope = serde_json::from_slice(&tail)?;
            anyhow::Ok((frame, source, None))
        })
        .await??;
        check_transfer_time(&p, deadline)?;
        let proof = TransferProof {
            permit: t.permit.clone(),
            source,
            receipt: match segment {
                Some(segment) => {
                    compute_protocol::crypto::sign(&self.signer, RESULT_SEGMENT_RECEIVED, &segment)?
                }
                None => self.receipt(&p)?,
            },
        };
        proof.verify(key)?;
        check_transfer_time(&p, deadline)?;
        tracing::info!(attempt=%p.attempt,transfer=%p.transfer,bytes=p.bytes,"peer bytes verified");
        Ok((p, data, proof))
    }

    pub(crate) fn clear_result_checkpoint(storage: &Path, permit: &Permit) -> Result<()> {
        result_chunks::Checkpoint::complete(storage, permit)
    }

    pub async fn serve_rendezvous(
        &self,
        api: net::Api,
        dir: PathBuf,
        key: VerifyingKey,
    ) -> Result<()> {
        if !crate::private_lan::required()? {
            return Ok(());
        }
        let mut underway = tokio::task::JoinSet::new();
        let mut seen = BTreeMap::new();
        let mut poll = tokio::time::interval(Duration::from_secs(3));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            poll.tick().await;
            while underway.try_join_next().is_some() {}
            seen.retain(|_, deadline| *deadline > UtcInstant::now());
            if underway.len() == RENDEZVOUS_WORKERS || seen.len() >= 128 {
                continue;
            }
            let invitations: Vec<Envelope> = match api.get("/v1/node/results/rendezvous").await {
                Ok(invitations) => invitations,
                Err(error) => {
                    tracing::debug!(reason = %error, "result rendezvous deferred");
                    continue;
                }
            };
            for invitation in invitations.into_iter().take(16) {
                if underway.len() == RENDEZVOUS_WORKERS {
                    break;
                }
                let Ok(invitation) =
                    verify::<ResultRendezvous>(&key, "result-rendezvous", &invitation)
                else {
                    continue;
                };
                let Ok(permit) = verify::<Permit>(&key, "peer-read", &invitation.permit) else {
                    continue;
                };
                if permit.content != Content::EncryptedResult
                    || invitation.receiver.validate().is_err()
                    || permit
                        .authorize(
                            &self.address().id,
                            &invitation.receiver.id,
                            UtcInstant::now(),
                        )
                        .is_err()
                    || seen.contains_key(&permit.transfer)
                {
                    continue;
                }
                seen.insert(permit.transfer, permit.expires);
                let peer = self.clone();
                let dir = dir.clone();
                underway.spawn(async move {
                    if peer
                        .connect_to_receiver(&dir, &key, permit, invitation.receiver)
                        .await
                        .is_err()
                    {
                        tracing::debug!("direct result rendezvous did not complete");
                    }
                });
            }
        }
    }

    async fn connect_to_receiver(
        &self,
        dir: &Path,
        key: &VerifyingKey,
        permit: Permit,
        receiver: Address,
    ) -> Result<()> {
        let deadline = permit_deadline(&permit)?;
        let id: EndpointId = receiver.id.parse()?;
        let addresses: Vec<_> = receiver
            .direct
            .into_iter()
            .filter(|addr| crate::private_lan::destination(addr.ip()) && self.routes.allows(addr))
            .map(TransportAddr::Ip)
            .collect();
        ensure!(
            !addresses.is_empty(),
            "no locally permitted result receiver address"
        );
        let addr = EndpointAddr::from_parts(id, addresses);
        let conn = tokio::time::timeout_at(
            deadline.min(tokio::time::Instant::now() + RENDEZVOUS_CONNECT),
            async {
                let conn = self.ep.connect(addr, REVERSE_RESULT_ALPN).await?;
                ensure!(conn.remote_id() == id, "wrong result receiver identity");
                let mut offer = conn.open_uni().await?;
                offer.write_all(permit.transfer.as_bytes()).await?;
                offer.finish()?;
                anyhow::Ok(conn)
            },
        )
        .await??;
        tokio::time::timeout_at(
            deadline,
            self.serve_connection(dir, key, conn, Some(permit.transfer)),
        )
        .await?
    }

    pub async fn serve(&self, dir: PathBuf, key: VerifyingKey) -> Result<()> {
        let slots = Arc::new(tokio::sync::Semaphore::new(8));
        let mut connections = tokio::task::JoinSet::new();
        let cleanup = maintain_cache(&dir);
        tokio::pin!(cleanup);
        loop {
            let incoming = tokio::select! {
                Some(done) = connections.join_next() => { done.context("peer connection task failed")?; continue; }
                result = &mut cleanup => return result,
                incoming=self.ep.accept()=> match incoming {Some(i)=>i,None=>return Ok(())}
            };
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let dir = dir.clone();
            let serving = self.clone();
            connections.spawn(async move {
                let _slot = slot;
                match tokio::time::timeout(
                    Duration::from_secs(20),
                    serving.serve_transfer(&dir, &key, incoming),
                )
                .await
                {
                    Ok(Ok(())) => (),
                    Ok(Err(_)) => tracing::debug!("peer request rejected or interrupted"),
                    Err(_) => tracing::debug!("peer connection deadline elapsed"),
                }
            });
        }
    }
    async fn serve_transfer(
        &self,
        dir: &Path,
        key: &VerifyingKey,
        incoming: iroh::endpoint::Incoming,
    ) -> Result<()> {
        let conn = incoming.await?;
        if conn.alpn() == REVERSE_RESULT_ALPN {
            ensure!(
                self.offers.receiver_count() > 0,
                "unsolicited reverse result connection"
            );
            let mut request = conn.accept_uni().await?;
            let id = Uuid::from_slice(&request.read_to_end(16).await?)?;
            // The authenticated operator must independently present a signed ticket
            // matching both this transfer and the remote QUIC identity.
            let _ = self.offers.send((id, conn));
            return Ok(());
        }
        self.serve_connection(dir, key, conn, None).await
    }

    async fn serve_connection(
        &self,
        dir: &Path,
        key: &VerifyingKey,
        conn: Connection,
        expected: Option<Uuid>,
    ) -> Result<()> {
        let remote = hex::encode(conn.remote_id().as_bytes());
        let (mut tx, mut rx) = conn.accept_bi().await?;
        let request = rx.read_to_end(16384).await?;
        let detailed =
            conn.alpn() == result_chunks::SEGMENT_ALPN || conn.alpn() == REVERSE_RESULT_ALPN;
        let (envelope, resume) = if detailed || conn.alpn() == result_chunks::ALPN {
            let request: result_chunks::Request = serde_json::from_slice(&request)?;
            (
                request.permit,
                Some((request.offset as usize, request.prefix_sha256)),
            )
        } else {
            (serde_json::from_slice(&request)?, None)
        };
        let p: Permit = verify(key, "peer-read", &envelope)?;
        ensure!(
            expected.is_none_or(|id| id == p.transfer),
            "wrong result transfer"
        );
        ensure!(
            resume.is_none() || p.content == Content::EncryptedResult,
            "result permit required"
        );
        ensure!(
            compute_protocol::domain::result_recipient_ok(&p.result_recipient),
            "invalid transfer recipient"
        );
        p.authorize(&self.address().id, &remote, UtcInstant::now())?;
        let mut deadline = permit_deadline(&p)?;
        let file = net::open_leaf(&blob(dir, p.tenant, p.content, &p.sha256)?)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() == u64::from(p.bytes),
            "artifact unavailable"
        );
        if p.content == Content::EncryptedResult {
            let now = tokio::time::Instant::now();
            let remaining = MAX_RESULT_RETENTION
                .checked_sub(meta.modified()?.elapsed()?)
                .context("retention expired")?;
            deadline = deadline.min(now + remaining);
        }
        crate::peer_budget::reserve(dir, &p, &envelope, &self.signer, deadline).await?;
        let bytes = net::read_bounded(&file)?;
        ensure!(digest(&bytes) == p.sha256, "local artifact corrupt");
        let mut offset = 0;
        if let Some((start, prefix_digest)) = &resume {
            ensure!(
                *start <= bytes.len()
                    && (*start == bytes.len() || start.is_multiple_of(result_chunks::CHUNK)),
                "invalid resume offset"
            );
            if digest(&bytes[..*start]) != *prefix_digest {
                tokio::time::timeout_at(deadline, tx.write_all(&[1])).await??;
                tx.finish()?;
                let _ = tx.stopped().await?;
                return Ok(());
            }
            offset = *start;
            tokio::time::timeout_at(deadline, tx.write_all(&[0])).await??;
        }
        for chunk in bytes[offset..].chunks(result_chunks::CHUNK) {
            check_transfer_time(&p, deadline)?;
            if resume.is_some() {
                tokio::time::timeout_at(deadline, tx.write_all(digest(chunk).as_bytes())).await??;
            }
            tokio::time::timeout_at(deadline, tx.write_all(chunk)).await??;
        }
        check_transfer_time(&p, deadline)?;
        let evidence = if detailed {
            let segment = ResultSegment {
                permit: p.clone(),
                offset: offset as u32,
                prefix_sha256: digest(&bytes[..offset]),
                suffix_sha256: digest(&bytes[offset..]),
            };
            compute_protocol::crypto::sign(&self.signer, RESULT_SEGMENT_SENT, &segment)?
        } else {
            compute_protocol::crypto::sign(&self.signer, "peer-served", &p)?
        };
        queue_source_report(
            dir,
            p.transfer,
            &SourceReport {
                permit: envelope,
                source: evidence.clone(),
            },
        )?;
        check_transfer_time(&p, deadline)?;
        tokio::time::timeout_at(deadline, tx.write_all(&serde_json::to_vec(&evidence)?)).await??;
        tx.finish()?;
        let _ = tx.stopped().await?;
        tracing::info!(attempt=%p.attempt,transfer=%p.transfer,bytes=p.bytes,resumed_bytes=offset,sent_bytes=bytes.len()-offset,"peer stream delivered");
        Ok(())
    }
}
pub fn recipient(dir: &Path) -> Result<String> {
    Ok(fs::read_to_string(dir.join("recipient.pub"))
        .context("initialize a peer directory first")?
        .trim()
        .into())
}

fn queue_source_report(dir: &Path, id: Uuid, report: &SourceReport) -> Result<()> {
    // The signed start already reserved this slot, and this transfer has one
    // writer. A unique staging name keeps an incomplete write invisible to
    // the uploader without holding the shared cache lock during receipt I/O.
    let starts = dir.join("transfer-started");
    let spool = dir.join("transfer-reports");
    let staged = starts.join(format!("{id}.ready"));
    net::private(&staged, serde_json::to_vec(report)?)?;
    // Publish without replacing a record an uploader may be acknowledging.
    fs::hard_link(&staged, spool.join(id.to_string()))?;
    fs::remove_file(&staged)?;
    fs::File::open(spool)?.sync_all()?;
    fs::remove_file(starts.join(id.to_string()))?;
    fs::File::open(starts)?.sync_all()?;
    Ok(())
}

pub async fn send_reports(api: &net::Api, dir: &Path, path: &str) -> Result<()> {
    let submit = |report| async move { api.post::<SourceReportAck>(path, &report).await };
    let reports = dir.join("transfer-reports");
    let admissions = dir.join("transfer-admissions");
    let (served, admitted) = tokio::join!(
        send_report_batch(&reports, "peer-served", submit),
        send_report_batch(&admissions, "peer-admitted", submit),
    );
    served.and(admitted)
}

const REPORTS_PER_SWEEP: usize = 32;
const REPORTS_IN_FLIGHT: usize = 2;
const REPORT_DEADLINE: Duration = Duration::from_secs(10);

async fn send_report_batch<F, Fut>(spool: &Path, purpose: &str, submit: F) -> Result<()>
where
    F: Fn(SourceReport) -> Fut,
    Fut: std::future::Future<Output = Result<SourceReportAck>>,
{
    use futures_util::{StreamExt, stream::FuturesUnordered};

    let entries = match fs::read_dir(spool) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut first_error = None;
    let mut queue = Vec::new();
    for item in entries {
        let entry = (|| {
            let path = item?.path();
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() => Ok(Some((meta.modified()?, path))),
                Ok(_) => Ok(None),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        })();
        match entry {
            Ok(Some(record)) => queue.push(record),
            Ok(None) => (),
            Err(error) => {
                first_error.get_or_insert_with(|| anyhow::Error::from(error));
            }
        }
    }
    queue.sort_unstable();
    let mut pending = queue.into_iter().take(REPORTS_PER_SWEEP);
    let mut uploads = FuturesUnordered::new();
    let upload = |(_, file)| send_source_report(spool, file, purpose, &submit);
    uploads.extend(pending.by_ref().take(REPORTS_IN_FLIGHT).map(upload));

    let mut coordinator_unavailable = false;
    while let Some(outcome) = uploads.next().await {
        if let Err(error) = outcome {
            // Let outstanding requests finish. Stop opening more when the
            // coordinator is unreachable or explicitly asks us to slow down.
            coordinator_unavailable |= net::http_status(&error)
                == Some(reqwest::StatusCode::TOO_MANY_REQUESTS)
                || error
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(reqwest::Error::is_connect);
            first_error.get_or_insert(error);
        }
        if !coordinator_unavailable && let Some(entry) = pending.next() {
            uploads.push(upload(entry));
        }
    }
    first_error.map_or(Ok(()), Err)
}

async fn send_source_report<F, Fut>(
    spool: &Path,
    file: PathBuf,
    purpose: &str,
    submit: &F,
) -> Result<()>
where
    F: Fn(SourceReport) -> Fut,
    Fut: std::future::Future<Output = Result<SourceReportAck>>,
{
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    // Two signed envelopes, each bounded to 16 KiB on the peer wire.
    const MAX_REPORT_BYTES: u64 = 64 * 1024;
    let record = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&file)
    {
        Ok(record) => record,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let meta = record.metadata()?;
    ensure!(meta.is_file(), "unexpected source report file type");
    // Move this attempt behind records that have not had a turn yet.
    record.set_modified(SystemTime::now())?;
    ensure!(meta.len() <= MAX_REPORT_BYTES, "source report too large");
    let mut bytes = Vec::new();
    (&record)
        .take(MAX_REPORT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_REPORT_BYTES,
        "source report too large"
    );
    let report: SourceReport = serde_json::from_slice(&bytes)?;
    let permit: Permit = serde_json::from_str(&report.permit.payload)?;
    ensure!(
        file.file_name().and_then(|n| n.to_str()) == Some(&permit.transfer.to_string())
            && report.permit.purpose == "peer-read",
        "source report does not match queue entry"
    );
    let actual_purpose = report.source.purpose.clone();
    if purpose == "peer-served" && actual_purpose == RESULT_SEGMENT_SENT {
        permit.verify_source(&report.source)?;
    } else {
        ensure!(
            actual_purpose == purpose && report.permit.payload == report.source.payload,
            "source report does not match queue entry"
        );
    }
    let signature = report.source.signature.clone();
    let ack = tokio::time::timeout(REPORT_DEADLINE, submit(report))
        .await
        .context("source report acknowledgment timed out")??;
    ensure!(
        ack.recorded == permit.transfer
            && ack.purpose == actual_purpose
            && ack.signature == signature,
        "coordinator acknowledged a different source report"
    );
    tracing::debug!(
        attempt = %permit.attempt,
        transfer = %permit.transfer,
        admission = purpose == "peer-admitted",
        "coordinator acknowledged source evidence"
    );
    // Another uploader may have finished during the round trip. Remove
    // only the original acknowledged inode.
    let Some(_lock) = try_cache_lock(spool.parent().context("missing peer directory")?)? else {
        return Ok(());
    };
    match fs::symlink_metadata(&file) {
        Ok(current) if current.dev() == meta.dev() && current.ino() == meta.ino() => (),
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    match fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub async fn report_loop(api: net::Api, dir: PathBuf, path: &'static str) {
    let mut retry_log = crate::diagnostics::RetryLog::default();
    loop {
        retry_log.observe("peer_source_reports", &send_reports(&api, &dir, path).await);
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;
    use tokio::{net::TcpListener, time::timeout};

    #[tokio::test]
    #[ignore = "uses two local TCP listeners to observe relay connection attempts"]
    async fn only_configured_relay_can_receive_tcp() -> Result<()> {
        let allowed = TcpListener::bind("127.0.0.1:0").await?;
        let denied = TcpListener::bind("127.0.0.1:0").await?;
        let local = format!(
            "https://pool-relay.invalid:{}",
            allowed.local_addr()?.port()
        )
        .parse()?;
        let other =
            format!("https://pool-relay.invalid:{}", denied.local_addr()?.port()).parse()?;
        let peer = Peer::bind(
            generate_signing_key()?,
            Some(local),
            Some("127.0.0.1:0".into()),
            "127.0.0.1",
            false,
        )
        .await?;
        let remote = SecretKey::from_bytes(&[49; 32]).public();
        let target = EndpointAddr::from_parts(remote, [TransportAddr::Relay(other)]);
        let ep = peer.ep.clone();
        let attempt = tokio::spawn(async move { ep.connect(target, ALPN).await });
        let _configured_relay_connection =
            timeout(Duration::from_secs(8), allowed.accept()).await??;
        timeout(Duration::from_secs(8), async {
            while peer.denied_route_packets() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        ensure!(
            timeout(Duration::from_millis(250), denied.accept())
                .await
                .is_err()
        );
        attempt.abort();
        peer.ep.close().await;
        Ok(())
    }
}

#[cfg(test)]
#[path = "peer_deadline_tests.rs"]
mod deadline_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "peer_lan_tests.rs"]
mod lan_tests;
