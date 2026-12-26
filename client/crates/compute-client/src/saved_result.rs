use crate::{local_journal, peer};
use anyhow::{Result, ensure};
use compute_protocol::domain::{MAX_BLOB, digest, hash_ok};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Read},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MAX_RECORD_BYTES: usize = 512;
const MAX_RECORDS: usize = 4096;
const STAGED_PREFIX: &str = ".saved-result-staged-";

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reference<'a> {
    pub account: &'a str,
    pub job: Uuid,
    pub attempt: Uuid,
    pub ciphertext_sha256: &'a str,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<'a> {
    #[serde(borrow)]
    reference: Reference<'a>,
    plaintext_sha256: String,
    bytes: usize,
}

impl Reference<'_> {
    fn key(&self) -> Result<String> {
        ensure!(
            hash_ok(self.account)
                && hash_ok(self.ciphertext_sha256)
                && !self.job.is_nil()
                && !self.attempt.is_nil(),
            "invalid saved result reference"
        );
        Ok(format!(
            "{}.{}",
            self.ciphertext_sha256,
            digest(&serde_json::to_vec(self)?)
        ))
    }
}

fn directory(peer_dir: &Path) -> PathBuf {
    peer_dir.join("result-records-v1")
}

fn prune_stale_records(peer_dir: &Path, directory: &Path) -> Result<usize> {
    let mut count = 0;
    for entry in directory.read_dir()? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let stale = name.starts_with(STAGED_PREFIX)
            || name.split_once('.').is_some_and(|(cipher, key)| {
                hash_ok(cipher)
                    && hash_ok(key)
                    && fs::symlink_metadata(peer_dir.join("downloads").join(cipher))
                        .is_err_and(|error| error.kind() == ErrorKind::NotFound)
            });
        if stale {
            local_journal::remove(&entry.path())?;
        } else {
            count += 1;
        }
    }
    Ok(count)
}

pub(crate) fn remember(peer_dir: &Path, reference: Reference<'_>, bytes: &[u8]) -> Result<()> {
    let key = reference.key()?;
    ensure!(bytes.len() <= MAX_BLOB, "invalid saved result size");
    peer::check_private(peer_dir)?;
    let _lock = peer::cache_lock(peer_dir)?;
    let directory = directory(peer_dir);
    match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => fs::File::open(peer_dir)?.sync_all()?,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    peer::check_private(&directory)?;
    let path = directory.join(key);
    if !path.exists() && directory.read_dir()?.take(MAX_RECORDS).count() == MAX_RECORDS {
        ensure!(
            prune_stale_records(peer_dir, &directory)? < MAX_RECORDS,
            "saved result index capacity exhausted"
        );
    }
    let record = Record {
        reference,
        plaintext_sha256: digest(bytes),
        bytes: bytes.len(),
    };
    local_journal::write_atomic(
        &path,
        &serde_json::to_vec(&record)?,
        MAX_RECORD_BYTES,
        STAGED_PREFIX,
    )
}

pub(crate) fn read(
    peer_dir: &Path,
    reference: &Reference<'_>,
) -> Result<Option<(Vec<u8>, String)>> {
    let key = reference.key()?;
    peer::check_private(peer_dir)?;
    let directory = directory(peer_dir);
    match fs::symlink_metadata(&directory) {
        Ok(_) => peer::check_private(&directory)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let Some(contents) = local_journal::read_optional(&directory.join(key), MAX_RECORD_BYTES)?
    else {
        return Ok(None);
    };
    let record: Record<'_> = serde_json::from_slice(&contents)?;
    ensure!(
        record.reference == *reference,
        "saved result reference changed"
    );
    let file = match peer::open_download(peer_dir, reference.ciphertext_sha256, record.bytes) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::with_capacity(record.bytes);
    file.take(record.bytes as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() == record.bytes && digest(&bytes) == record.plaintext_sha256,
        "verified local result has changed"
    );
    Ok(Some((bytes, record.plaintext_sha256)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_are_bound_to_the_account_job_and_attempt_and_checked_against_the_digest() -> Result<()>
    {
        let directory = tempfile::tempdir()?;
        let peer = directory.path().join("peer");
        fs::DirBuilder::new().mode(0o700).create(&peer)?;
        let cipher = digest(b"encrypted result");
        let other_cipher = digest(b"other encrypted result");
        let account = digest(b"pool and account");
        let other_account = digest(b"other pool or account");
        let job = Uuid::new_v4();
        let attempt = Uuid::new_v4();
        let reference = || Reference {
            account: &account,
            job,
            attempt,
            ciphertext_sha256: &cipher,
        };
        assert!(read(&peer, &reference())?.is_none());
        peer::save_download(&peer, &cipher, b"original")?;
        remember(&peer, reference(), b"original")?;
        assert_eq!(
            read(&peer, &reference())?,
            Some((b"original".to_vec(), digest(b"original")))
        );
        for wrong in [
            Reference {
                account: &other_account,
                ..reference()
            },
            Reference {
                job: Uuid::new_v4(),
                ..reference()
            },
            Reference {
                attempt: Uuid::new_v4(),
                ..reference()
            },
            Reference {
                ciphertext_sha256: &other_cipher,
                ..reference()
            },
        ] {
            assert!(read(&peer, &wrong)?.is_none());
        }
        let path = peer.join("downloads").join(&cipher);
        fs::write(&path, b"modified")?;
        assert!(read(&peer, &reference()).is_err());
        fs::remove_file(&path)?;
        assert!(read(&peer, &reference())?.is_none());
        Ok(())
    }
}
