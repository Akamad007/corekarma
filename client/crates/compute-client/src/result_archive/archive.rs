//! A single private staging file and a small signed checkpoint. Each checkpoint
//! commits a synced tar prefix. An interrupted write may leave an unsigned tail.
use crate::{local_journal, net};
use anyhow::{Context, Result, ensure};
use compute_protocol::{
    crypto,
    domain::{MAX_BLOB, digest},
    peer::TransferProof,
};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const PURPOSE: &str = "local-result-archive-v1";
const CHECKPOINT: &str = "export.json";
const OUTPUT: &str = "results.tar";
// Only the most recent member can be waiting for confirmation. Allow one
// signed transfer proof in the signed checkpoint, independent of job size.
const MAX_RECORD: usize = 16 * 1024;
const BLOCK: usize = 512;
const END: [u8; BLOCK * 2] = [0; BLOCK * 2];

#[derive(Debug)]
pub(super) struct SizeLimit;

impl std::fmt::Display for SizeLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("archive exceeds --max-mib. Increase the limit to continue")
    }
}
impl std::error::Error for SizeLimit {}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Progress {
    selection: String,
    nonce: Uuid,
    done: usize,
    last_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transfer: Option<TransferProof>,
    bytes: u64,
    sha256: String,
    finished: bool,
}

impl Progress {
    fn verify_prefix(&self, mut file: &File) -> Result<Sha256> {
        file.rewind()?;
        let mut hasher = Sha256::new();
        let read = io::copy(&mut file.take(self.bytes), &mut hasher)?;
        ensure!(
            read == self.bytes && hex::encode(hasher.clone().finalize()) == self.sha256,
            "archive integrity check failed"
        );
        Ok(hasher)
    }

    fn save(&self, root: &Path, key: &SigningKey) -> Result<()> {
        let proof = crypto::sign(key, PURPOSE, self)?;
        local_journal::write_atomic(
            &root.join(CHECKPOINT),
            &serde_json::to_vec(&proof)?,
            MAX_RECORD,
            ".export-checkpoint-",
        )
    }
}

pub(super) struct Archive {
    _guard: local_journal::OperationLock,
    root: PathBuf,
    key: SigningKey,
    state: Progress,
    file: File,
    hasher: Sha256,
    limit: u64,
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn private_file(file: &File) -> Result<fs::Metadata> {
    let stat = file.metadata()?;
    ensure!(
        stat.is_file() && stat.uid() == unsafe { libc::geteuid() } && stat.mode() & 0o077 == 0,
        "archive must be a private regular file"
    );
    Ok(stat)
}

impl Archive {
    pub(super) fn open(
        root: &Path,
        key: SigningKey,
        selection: String,
        limit: u64,
        index: &[u8],
    ) -> Result<Self> {
        let guard = local_journal::try_lock(&root.join(".export.lock"))?
            .context("another export owns this directory")?;
        let published = exists(&root.join(OUTPUT))?;
        let checkpoint = local_journal::read_optional(&root.join(CHECKPOINT), MAX_RECORD)?;
        let state: Progress = if let Some(record) = checkpoint {
            let state: Progress = crypto::verify(
                &key.verifying_key(),
                PURPOSE,
                &net::decode_response(&record)?,
            )?;
            ensure!(
                state.selection == selection,
                "different account, job or result set. Use a separate directory"
            );
            state
        } else {
            ensure!(
                !published,
                "results.tar already exists. Use a separate directory"
            );
            let state = Progress {
                selection,
                nonce: Uuid::new_v4(),
                done: 0,
                last_sha256: String::new(),
                transfer: None,
                bytes: 0,
                sha256: digest(&[]),
                finished: false,
            };
            state.save(root, &key)?;
            state
        };
        ensure!(state.bytes <= limit, "checkpoint exceeds --max-mib");
        ensure!(!published || state.finished, "results.tar already exists");
        let stage = root.join(format!(".{}.part", state.nonce));
        let file = if published {
            net::open_leaf(&root.join(OUTPUT))?
        } else {
            OpenOptions::new()
                .read(true)
                .append(true)
                .create(state.bytes == 0)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&stage)?
        };
        let stat = private_file(&file)?;
        ensure!(
            stat.nlink() == 1 || (published && stat.nlink() == 2 && same_file(&stage, &stat)?),
            "unexpected archive link"
        );
        ensure!(
            stat.len() >= state.bytes && (!state.finished || stat.len() == state.bytes),
            "archive length changed"
        );
        let hasher = state.verify_prefix(&file)?;
        if stat.len() > state.bytes {
            file.set_len(state.bytes)?;
            file.sync_data()?;
        }
        let mut archive = Self {
            _guard: guard,
            root: root.to_owned(),
            key,
            state,
            file,
            hasher,
            limit,
        };
        if archive.state.bytes == 0 {
            archive.member("index.json", index)?;
            archive.commit()?;
        }
        Ok(archive)
    }

    pub(super) fn done(&self) -> usize {
        self.state.done
    }
    pub(super) fn finished(&self) -> bool {
        self.state.finished
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.file.write_all(bytes)?;
        self.hasher.update(bytes);
        self.state.bytes += bytes.len() as u64;
        Ok(())
    }

    fn member(&mut self, name: &str, data: &[u8]) -> Result<()> {
        let header = header(name, data.len())?;
        let pad = data.len().next_multiple_of(BLOCK) - data.len();
        let reserve = (BLOCK + data.len() + pad + END.len()) as u64;
        ensure!(self.state.bytes + reserve <= self.limit, SizeLimit);
        net::disk_headroom(&self.root, reserve)?;
        self.write(&header)?;
        self.write(data)?;
        self.write(&END[..pad])
    }

    fn commit(&mut self) -> Result<()> {
        self.file.sync_all()?;
        ensure!(
            self.file.metadata()?.len() == self.state.bytes,
            "archive changed during export"
        );
        self.state.sha256 = hex::encode(self.hasher.clone().finalize());
        self.state.save(&self.root, &self.key)
    }

    pub(super) fn last_transfer(&self) -> Option<&TransferProof> {
        self.state.transfer.as_ref()
    }

    pub(super) fn append(&mut self, number: usize, name: &str, data: &[u8]) -> Result<()> {
        self.append_verified(number, name, data, None)
    }

    pub(super) fn append_verified(
        &mut self,
        number: usize,
        name: &str,
        data: &[u8],
        transfer: Option<&TransferProof>,
    ) -> Result<()> {
        ensure!(!self.finished() && number > 0, "archive closed");
        let sha = digest(data);
        // Acknowledgement may have failed after the previous durable write.
        if number == self.done() {
            ensure!(
                sha == self.state.last_sha256,
                "result changed before confirmation"
            );
        } else {
            ensure!(number == self.done() + 1, "out-of-order task");
            self.member(name, data)?;
            self.state.done = number;
            self.state.last_sha256 = sha;
        }
        // This also upgrades an older checkpoint after a fresh delivery.
        self.state.transfer = transfer.cloned();
        self.commit()
    }

    pub(super) fn publish(mut self, count: usize) -> Result<(u64, String)> {
        ensure!(count > 0 && self.done() == count, "incomplete archive");
        if !self.finished() {
            self.write(&END)?;
            self.state.finished = true;
            self.state.transfer = None;
            self.file.sync_all()?;
            self.state.sha256 = hex::encode(self.hasher.clone().finalize());
            self.state.verify_prefix(&self.file)?;
            self.state.save(&self.root, &self.key)?;
        }
        let stage = self.root.join(format!(".{}.part", self.state.nonce));
        let output = self.root.join(OUTPUT);
        let stat = private_file(&self.file)?;
        ensure!(stat.len() == self.state.bytes, "archive changed");
        if !exists(&output)? {
            ensure!(same_file(&stage, &stat)?, "staging file replaced");
            fs::hard_link(&stage, &output)?;
            File::open(&self.root)?.sync_all()?;
        }
        ensure!(same_file(&output, &stat)?, "output conflict");
        if exists(&stage)? {
            ensure!(same_file(&stage, &stat)?, "staging file conflict");
            local_journal::remove(&stage)?;
        }
        Ok((self.state.bytes, self.state.sha256))
    }
}

fn same_file(path: &Path, stat: &fs::Metadata) -> Result<bool> {
    let other = fs::symlink_metadata(path)?;
    Ok(other.is_file() && stat.dev() == other.dev() && stat.ino() == other.ino())
}

// Fixed ustar regular-file subset. Never accept a directory, link, absolute
// path, device, timestamp or mode from a provider or server.
fn header(name: &str, len: usize) -> Result<[u8; BLOCK]> {
    ensure!(
        len <= MAX_BLOB
            && !name.is_empty()
            && name.len() < 100
            && !name.starts_with('.')
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-.".contains(&c)),
        "invalid archive member"
    );
    let mut h = [0; BLOCK];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..108].copy_from_slice(b"0000600\0");
    h[108..124].copy_from_slice(b"0000000\x000000000\0");
    h[124..135].copy_from_slice(format!("{len:011o}").as_bytes());
    h[136..147].fill(b'0');
    h[148..156].fill(b' ');
    h[156] = b'0';
    h[257..265].copy_from_slice(b"ustar\x0000");
    let sum = h.iter().map(|b| u32::from(*b)).sum::<u32>();
    h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    Ok(h)
}

#[cfg(test)]
mod tests;
