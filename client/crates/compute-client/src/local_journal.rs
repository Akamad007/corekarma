use crate::{
    net::{self, Api},
    peer,
};
use anyhow::{Context, Result, ensure};
use compute_protocol::domain::hash_ok;
use serde::Deserialize;
use std::{
    fs::{self, File, TryLockError},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

pub(crate) async fn account_namespace(api: &Api) -> Result<String> {
    #[derive(Deserialize)]
    struct Account {
        tenant: Uuid,
    }

    let account = tokio::time::timeout(Duration::from_secs(5), api.get::<Account>("/v1/me"))
        .await
        .context("pool account check timed out")??;
    ensure!(!account.tenant.is_nil(), "pool did not confirm an account");
    Ok(api.account_namespace(account.tenant))
}

pub(crate) fn account_directory(peer_dir: &Path, namespace: &str, prefix: &str) -> Result<PathBuf> {
    peer::check_private(peer_dir)?;
    ensure!(hash_ok(namespace), "invalid local account namespace");
    let directory = peer_dir.join(format!("{prefix}-{namespace}"));
    match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => File::open(peer_dir)?.sync_all()?,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    peer::check_private(&directory)?;
    Ok(directory)
}

/// Owns an exclusive file lock and releases it before closing the descriptor.
#[must_use = "keep the guard alive until the operation finishes"]
pub struct OperationLock(pub(crate) File);

impl Drop for OperationLock {
    fn drop(&mut self) {
        // A subprocess between fork and exec can briefly hold a duplicate.
        // Closing our descriptor alone would leave the next operation busy.
        if let Err(error) = self.0.unlock() {
            tracing::warn!(reason = ?error.kind(), "could not release file lock before close");
        }
    }
}

pub(crate) fn try_lock(path: &Path) -> Result<Option<OperationLock>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    check_private_file(&file)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(OperationLock(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

pub(crate) fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {
            File::open(path.parent().context("local journal directory missing")?)?.sync_all()?
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn check_private_file(file: &File) -> Result<()> {
    let stat = file.metadata()?;
    // SAFETY: geteuid reads the effective user ID and has no preconditions.
    ensure!(
        stat.is_file()
            && stat.uid() == unsafe { libc::geteuid() }
            && stat.permissions().mode() & 0o077 == 0,
        "local journal file must be private and user-owned"
    );
    Ok(())
}

pub(crate) fn read_optional(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    let file = match net::open_leaf(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    check_private_file(&file)?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "local journal file exceeds size limit"
    );
    Ok(Some(bytes))
}

pub(crate) fn write_atomic(
    path: &Path,
    bytes: &[u8],
    limit: usize,
    staged_prefix: &str,
) -> Result<()> {
    ensure!(
        bytes.len() <= limit,
        "local journal file exceeds size limit"
    );
    let directory = path.parent().context("local journal directory missing")?;
    let mut temp = tempfile::Builder::new()
        .prefix(staged_prefix)
        .tempfile_in(directory)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    File::open(directory)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releasing_operation_unlocks_even_with_a_duplicate_handle() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("operation");
        let first = try_lock(&path)?.context("first lock")?;
        // Simulate a child holding a duplicate between fork and exec.
        let duplicate = first.0.try_clone()?;
        assert!(try_lock(&path)?.is_none());
        drop(first);
        let next = try_lock(&path)?.context("finished operation still blocks recovery")?;
        drop(duplicate);
        assert!(try_lock(&path)?.is_none());
        drop(next);
        assert!(try_lock(&path)?.is_some());
        Ok(())
    }
}
