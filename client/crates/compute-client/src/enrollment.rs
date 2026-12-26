use crate::{
    local_journal,
    net::{self, Api, Connection},
    peer,
};
use anyhow::{Context, Result, ensure};
use compute_protocol::wire::{Enroll, Identity};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{CString, OsStr},
    fs::{self, File},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::Path,
};
use uuid::Uuid;

const RECORD_LIMIT: usize = 16 * 1024;
const REQUEST: &str = "enrollment-request.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    coordinator: String,
    csr: String,
}

pub async fn enroll(connection: &Connection, dir: &Path) -> Result<Uuid> {
    ensure!(
        connection.token.is_some(),
        "an enrollment token file is required"
    );
    let api = Api::new(connection, None)?;
    let name = dir.file_name().context("choose a new identity directory")?;
    let parent = dir
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent_metadata = fs::metadata(parent).context("read identity parent directory")?;
    // SAFETY: geteuid has no preconditions.
    ensure!(
        parent_metadata.is_dir()
            && parent_metadata.uid() == unsafe { libc::geteuid() }
            && parent_metadata.mode() & 0o022 == 0,
        "identity parent must be owned by the enrolling user and protected from other users' writes"
    );
    let pending = parent.join(local_name(name, ".enrolling"));
    let lock = parent.join(local_name(name, ".enrollment.lock"));
    let _lock = local_journal::try_lock(&lock)?.context("this identity is already enrolling")?;
    require_vacant(dir)?;

    let draft = prepare(parent, &pending, api.coordinator_namespace())?;
    let id = api
        .post::<Identity>(
            "/v1/enroll",
            &Enroll {
                version: compute_protocol::PROTOCOL,
                csr: draft.csr,
            },
        )
        .await
        .map_err(|error| {
            if net::http_status(&error) == Some(reqwest::StatusCode::FORBIDDEN) {
                error.context("enrollment access was rejected. Check the token and whether this machine is listed in the pool before requesting a replacement token")
            } else {
                error.context("enrollment response unavailable. Retry with the same pool, token and identity directory before the token expires")
            }
        })?;
    install(&pending, dir, parent, &id)?;
    Ok(id.node)
}

fn local_name(name: &OsStr, suffix: &str) -> std::ffi::OsString {
    let mut local = std::ffi::OsString::from(".");
    local.push(name);
    local.push(suffix);
    local
}

fn require_vacant(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => anyhow::bail!(
            "identity directory already exists; choose a new path or use the enrolled identity"
        ),
        Err(error) => Err(error.into()),
    }
}

fn prepare(parent: &Path, pending: &Path, coordinator: &str) -> Result<Draft> {
    match fs::symlink_metadata(pending) {
        Ok(_) => {
            peer::check_private(pending)?;
            let bytes = local_journal::read_optional(&pending.join(REQUEST), RECORD_LIMIT)?
                .context("pending enrollment request is missing")?;
            let draft: Draft = serde_json::from_slice(&bytes)?;
            ensure!(
                draft.coordinator == coordinator,
                "retry enrollment with the original pool address and CA certificate"
            );
            return Ok(draft);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    let workspace = tempfile::Builder::new()
        .prefix(".compute-pool-enroll-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    peer::check_private(workspace.path())?;
    let key = rcgen::KeyPair::generate()?;
    let csr = rcgen::CertificateParams::default()
        .serialize_request(&key)?
        .pem()?;
    let draft = Draft {
        coordinator: coordinator.to_owned(),
        csr,
    };
    net::private(&workspace.path().join("node.key"), key.serialize_pem())?;
    peer::init(&workspace.path().join("peer"))?;
    File::open(workspace.path().join("peer"))?.sync_all()?;
    save(workspace.path(), REQUEST, &serde_json::to_vec(&draft)?)?;
    rename_new(workspace.path(), pending)?;
    File::open(parent)?.sync_all()?;
    Ok(draft)
}

fn install(pending: &Path, dir: &Path, parent: &Path, id: &Identity) -> Result<()> {
    save(pending, "node.pem", id.certificate.as_bytes())?;
    save(pending, "dispatch.pub", id.dispatch_public.as_bytes())?;
    save(pending, "identity.json", &serde_json::to_vec(id)?)?;
    rename_new(pending, dir).context("install enrolled identity")?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn save(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    local_journal::write_atomic(&dir.join(name), bytes, RECORD_LIMIT, ".enrollment-write-")
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: Both path pointers refer to live, NUL-terminated byte strings.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn rename_new(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_preserves_the_pending_request_and_installs_once() -> Result<()> {
        let root = tempfile::tempdir()?;
        let parent = root.path();
        let dir = parent.join("identity");
        let pending = parent.join(".identity.enrolling");
        let prepare_for = |coordinator: &str| prepare(parent, &pending, coordinator);
        let first = prepare_for("first-coordinator")?;
        let key = fs::read(pending.join("node.key"))?;
        assert!(!dir.exists());
        assert!(prepare_for("other-coordinator").is_err());
        let retry = prepare_for("first-coordinator")?;
        assert_eq!(first.csr, retry.csr);
        assert_eq!(key, fs::read(pending.join("node.key"))?);

        let identity = Identity {
            node: Uuid::new_v4(),
            certificate: "synthetic certificate".into(),
            dispatch_public: "synthetic dispatch key".into(),
        };
        fs::create_dir(&dir)?;
        assert!(install(&pending, &dir, parent, &identity).is_err());
        assert!(fs::read_dir(&dir)?.next().is_none());
        fs::remove_dir(&dir)?;
        install(&pending, &dir, parent, &identity)?;
        let saved: Identity = serde_json::from_slice(&fs::read(dir.join("identity.json"))?)?;
        assert_eq!(identity.node, saved.node);
        assert_eq!(key, fs::read(dir.join("node.key"))?);
        peer::check_private(&dir.join("peer"))?;
        assert!(!pending.exists());
        assert!(require_vacant(&dir).is_err());
        Ok(())
    }
}
