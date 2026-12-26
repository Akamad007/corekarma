//! Crash-safe initialization of keys in the installed desktop's private volume.
use super::{check_private, create_identity};
use crate::net;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const STAGE: &str = ".compute-pool-peer-initializing";

pub fn desktop_identity(state: &Path) -> Result<PathBuf> {
    let parent = fs::File::open(state)?;
    parent.lock()?;
    let dir = state.join("peer");
    match fs::symlink_metadata(&dir) {
        Ok(_) => {
            validate_keys(&dir).context("Stored peer identity is incomplete or invalid. Restore /state/peer from the original volume backup.")?;
            // Older initializers created the cache after flushing both key pairs.
            let blobs = dir.join("blobs");
            match fs::create_dir(&blobs) {
                Ok(()) => fs::File::open(&dir)?.sync_all()?,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    ensure!(
                        fs::symlink_metadata(blobs)?.is_dir(),
                        "Invalid peer cache directory"
                    );
                }
                Err(e) => return Err(e.into()),
            }
            return Ok(dir);
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let stage = state.join(STAGE);
    discard_interrupted_stage(&stage)?;
    create_identity(&stage)?;
    fs::File::open(&stage)?.sync_all()?;
    fs::rename(&stage, &dir)?;
    parent.sync_all()?;
    Ok(dir)
}

fn discard_interrupted_stage(stage: &Path) -> Result<()> {
    match fs::symlink_metadata(stage) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        other => {
            other?;
        }
    }
    check_private(stage)?;
    // Unknown files or a populated cache could belong to an existing installation.
    let mut files = Vec::new();
    for entry in fs::read_dir(stage)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let known = match entry.file_name().to_str() {
            Some("peer.key" | "peer.pub" | "recipient.key" | "recipient.pub") => kind.is_file(),
            Some("blobs") => kind.is_dir() && fs::read_dir(entry.path())?.next().is_none(),
            _ => false,
        };
        ensure!(
            known,
            "Unexpected files in desktop identity staging directory. Inspect the volume before retrying."
        );
        files.push((entry.path(), kind.is_dir()));
    }
    for (path, is_directory) in files {
        if is_directory {
            fs::remove_dir(path)?;
        } else {
            fs::remove_file(path)?;
        }
    }
    fs::remove_dir(stage)?;
    Ok(())
}

fn validate_keys(dir: &Path) -> Result<()> {
    check_private(dir)?;
    let read_key = |name: &str| -> Result<String> {
        let file = net::open_leaf(&dir.join(name))?;
        ensure!(file.metadata()?.len() <= 256, "invalid peer key length");
        Ok(String::from_utf8(net::read_bounded(&file)?)?)
    };
    let signer = compute_protocol::crypto::signing(&read_key("peer.key")?)?;
    let recipient: age::x25519::Identity = read_key("recipient.key")?
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid result decryption key"))?;
    ensure!(
        hex::encode(signer.verifying_key().to_bytes()) == read_key("peer.pub")?.trim()
            && recipient.to_public().to_string() == read_key("recipient.pub")?.trim(),
        "peer public keys do not match stored identities"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, symlink};

    #[test]
    fn interrupted_first_run_recovers_and_concurrent_starts_share_the_keys() -> Result<()> {
        let state = tempfile::tempdir()?;
        let stage = state.path().join(STAGE);
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        fs::write(stage.join("peer.key"), b"incomplete")?;
        let keys = std::thread::scope(|scope| {
            let runs: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let dir = desktop_identity(state.path())?;
                        Ok::<_, anyhow::Error>((
                            fs::read(dir.join("peer.pub"))?,
                            fs::read(dir.join("recipient.pub"))?,
                        ))
                    })
                })
                .collect();
            runs.into_iter()
                .map(|r| r.join().unwrap())
                .collect::<Result<Vec<_>>>()
        })?;
        assert!(keys.windows(2).all(|pair| pair[0] == pair[1]));
        assert!(!stage.try_exists()?);
        let dir = state.path().join("peer");
        fs::remove_dir(dir.join("blobs"))?;
        assert_eq!(desktop_identity(state.path())?, dir);
        assert_eq!(fs::read(dir.join("peer.pub"))?, keys[0].0);
        assert!(dir.join("blobs").is_dir());
        Ok(())
    }

    #[test]
    fn preserves_damaged_existing_identity_and_unrecognized_stage() -> Result<()> {
        let state = tempfile::tempdir()?;
        let stage = state.path().join(STAGE);
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        fs::write(stage.join("saved-result"), b"preserve")?;
        assert!(desktop_identity(state.path()).is_err());
        assert_eq!(fs::read(stage.join("saved-result"))?, b"preserve");
        assert!(!state.path().join("peer").try_exists()?);
        let dir = state.path().join("peer");
        super::super::init(&dir)?;
        let before = fs::read(dir.join("recipient.key"))?;
        fs::write(dir.join("peer.pub"), "00".repeat(32))?;
        assert!(desktop_identity(state.path()).is_err());
        fs::remove_file(dir.join("peer.pub"))?;
        assert!(desktop_identity(state.path()).is_err());
        symlink(stage.join("saved-result"), dir.join("peer.pub"))?;
        assert!(desktop_identity(state.path()).is_err());
        assert_eq!(fs::read(dir.join("recipient.key"))?, before);
        assert_eq!(fs::read(stage.join("saved-result"))?, b"preserve");
        Ok(())
    }
}
