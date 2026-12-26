use super::{RETENTION, ResultCheckpointBusy, cache_lock, check_private};
use crate::net;
use anyhow::{Context, Result, ensure};
use compute_protocol::{crypto::Envelope, domain::digest, peer::Permit};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub(super) const ALPN: &[u8] = b"compute-pool/result/3";
pub(super) const SEGMENT_ALPN: &[u8] = b"compute-pool/result/4";
pub(super) use compute_protocol::peer::RESULT_CHUNK_BYTES as CHUNK;
const MAX_PARTIAL_RESULTS: usize = 32;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub permit: Envelope,
    pub offset: u32,
    pub prefix_sha256: String,
}

pub(super) struct Checkpoint {
    root: PathBuf,
    path: PathBuf,
    file: Option<File>,
}

impl Checkpoint {
    pub fn load(root: &Path, p: &Permit) -> Result<(Self, Vec<u8>)> {
        check_private(root)?;
        let _lock = cache_lock(root)?;
        let dir = root.join("partial-results");
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => File::open(root)?.sync_all()?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        check_private(&dir)?;
        // A retry uses a fresh recipient endpoint and permit. The artifact and its
        // producer, tenant, execution fence, and encryption recipient stay fixed.
        let path = Self::path_for(&dir, p)?;
        let count = Self::prune(root)?;
        let mut checkpoint = Self {
            root: root.to_owned(),
            path,
            file: None,
        };
        let mut file = match Self::open(&checkpoint.path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if count >= MAX_PARTIAL_RESULTS {
                    return Ok((checkpoint, Vec::new()));
                }
                net::private(&checkpoint.path, [])?;
                File::open(&dir)?.sync_all()?;
                Self::open(&checkpoint.path)?
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(Self::try_lock(&file)?, ResultCheckpointBusy);
        let len = Self::size(&file)?;
        let total = u64::from(p.bytes);
        ensure!(len <= total, "partial result exceeds authorized size");
        // A crash during an append can leave an incomplete last chunk.
        let prefix = if len == total {
            len
        } else {
            len / CHUNK as u64 * CHUNK as u64
        };
        if prefix != len {
            file.set_len(prefix)?;
            file.sync_data()?;
        }
        let mut data = Vec::with_capacity(prefix as usize);
        Read::take(&mut file, prefix).read_to_end(&mut data)?;
        ensure!(
            data.len() as u64 == prefix,
            "partial result changed while reading"
        );
        checkpoint.file = Some(file);
        Ok((checkpoint, data))
    }

    // Callers hold the cache lock while enumerating or removing checkpoint files.
    pub fn prune(root: &Path) -> Result<usize> {
        let dir = root.join("partial-results");
        if !dir.try_exists()? {
            return Ok(0);
        }
        check_private(&dir)?;
        let mut count = 0;
        let mut removed = false;
        for item in fs::read_dir(&dir)? {
            let path = item?.path();
            let file = Self::open(&path)?;
            let size = Self::size(&file)?;
            let stale = size == 0
                || file.metadata()?.modified()?.elapsed().unwrap_or_default() >= RETENTION;
            if stale && Self::try_lock(&file)? {
                fs::remove_file(&path)?;
                removed = true;
            } else {
                count += 1;
            }
        }
        if removed {
            File::open(dir)?.sync_all()?;
        }
        Ok(count)
    }

    fn try_lock(file: &File) -> Result<bool> {
        match file.try_lock() {
            Ok(()) => Ok(true),
            Err(fs::TryLockError::WouldBlock) => Ok(false),
            Err(fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    fn path_for(dir: &Path, p: &Permit) -> Result<PathBuf> {
        Ok(dir.join(digest(&serde_json::to_vec(&(
            p.tenant,
            p.attempt,
            p.fence,
            &p.source,
            &p.result_recipient,
            &p.sha256,
            p.bytes,
        ))?)))
    }

    fn open(path: &Path) -> std::io::Result<File> {
        OpenOptions::new()
            .read(true)
            .append(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    }

    fn size(file: &File) -> Result<u64> {
        let m = file.metadata()?;
        ensure!(
            m.is_file()
                && m.uid() == unsafe { libc::geteuid() }
                && m.permissions().mode() & 0o077 == 0
                && m.nlink() == 1,
            "private regular partial result required"
        );
        Ok(m.len())
    }

    pub fn append(&mut self, offset: usize, data: &[u8]) -> Result<()> {
        let Some(file) = self.file.as_mut() else {
            return Ok(());
        };
        let _lock = cache_lock(&self.root)?;
        ensure!(
            Self::size(file)? == offset as u64,
            "partial result changed while downloading"
        );
        net::disk_headroom(&self.root, data.len() as u64)?;
        file.write_all(data)?;
        file.sync_data()?;
        Ok(())
    }

    pub fn remove(self, offset: usize) -> Result<()> {
        let Some(file) = self.file else {
            return Ok(());
        };
        let _lock = cache_lock(&self.root)?;
        Self::remove_file(&file, &self.path, offset)
    }

    fn remove_file(file: &File, path: &Path, offset: usize) -> Result<()> {
        ensure!(
            Self::size(file)? == offset as u64,
            "partial result changed while downloading"
        );
        fs::remove_file(path)?;
        File::open(path.parent().context("partial result directory missing")?)?.sync_all()?;
        Ok(())
    }

    pub fn complete(root: &Path, p: &Permit) -> Result<()> {
        check_private(root)?;
        let _lock = cache_lock(root)?;
        let dir = root.join("partial-results");
        if !dir.try_exists()? {
            return Ok(());
        }
        check_private(&dir)?;
        let path = Self::path_for(&dir, p)?;
        let file = match Self::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if Self::try_lock(&file)? {
            Self::remove_file(&file, &path, p.bytes as usize)?;
        }
        Ok(())
    }
}
