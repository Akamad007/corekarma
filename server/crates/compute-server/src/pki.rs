use anyhow::{Context, Result, ensure};
use compute_protocol::{crypto, domain::digest};
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose,
};
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::WebPkiClientVerifier,
};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
    sync::Arc,
};
use uuid::Uuid;

pub fn private(p: &Path, v: impl AsRef<[u8]>) -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(p)?;
    f.write_all(v.as_ref())?;
    f.sync_all()?;
    Ok(())
}
/// Open the final path component once, then check and read that same descriptor.
pub(crate) fn read_private(path: &Path, max_bytes: u64) -> Result<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    let meta = file.metadata()?;
    // SAFETY: geteuid takes no arguments and always returns the effective UID.
    let uid = unsafe { libc::geteuid() };
    ensure!(
        meta.is_file() && (meta.uid() == uid || meta.uid() == 0) && meta.mode() & 0o077 == 0,
        "private regular file owned by the service or root required"
    );
    ensure!(meta.len() <= max_bytes, "private file exceeds size limit");
    read_bounded_text(file, max_bytes)
}

pub(crate) fn read_bounded_text(reader: impl Read, max_bytes: u64) -> Result<String> {
    let mut value = String::new();
    reader.take(max_bytes + 1).read_to_string(&mut value)?;
    ensure!(value.len() as u64 <= max_bytes, "input exceeds size limit");
    Ok(value)
}

const NODE_CERT_VALIDITY: time::Duration = time::Duration::days(7);
const MAX_KEY_BYTES: u64 = 64 * 1024;

pub fn init(dir: &Path, host: &str) -> Result<()> {
    let parent = dir
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent_directory = fs::File::open(parent)?;
    parent_directory.lock()?;
    match dir.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) => anyhow::bail!("identity directory exists"),
    }
    let staged = parent.join(format!(".pki-{}.tmp", Uuid::new_v4()));
    fs::DirBuilder::new().mode(0o700).create(&staged)?;
    let result = (|| {
        write_identity(&staged, host)?;
        fs::File::open(&staged)?.sync_all()?;
        fs::rename(&staged, dir)?;
        parent_directory.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staged);
    }
    result
}

fn write_identity(dir: &Path, host: &str) -> Result<()> {
    let ca = KeyPair::generate()?;
    let mut c = CertificateParams::default();
    c.distinguished_name
        .push(DnType::CommonName, "Compute Pool local CA");
    c.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    c.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let cert = c.self_signed(&ca)?;
    private(&dir.join("ca.key"), ca.serialize_pem())?;
    private(&dir.join("ca.pem"), cert.pem())?;
    let key = KeyPair::generate()?;
    private(&dir.join("server.pem"), server_pem(host, &key, &cert, &ca)?)?;
    private(&dir.join("server.key"), key.serialize_pem())?;
    let sign = crypto::generate_signing_key()?;
    private(&dir.join("dispatch.key"), hex::encode(sign.to_bytes()))?;
    private(
        &dir.join("dispatch.pub"),
        hex::encode(sign.verifying_key().to_bytes()),
    )?;
    Ok(())
}
fn server_pem(
    host: &str,
    key: &KeyPair,
    issuer: &rcgen::Certificate,
    ca: &KeyPair,
) -> Result<String> {
    let now = time::OffsetDateTime::now_utc();
    let mut p = CertificateParams::new(vec![host.into()])?;
    p.not_before = now - time::Duration::minutes(5);
    p.not_after = now + time::Duration::days(90);
    p.use_authority_key_identifier_extension = true;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    Ok(p.signed_by(key, issuer, ca)?.pem())
}

/// Replace only the server leaf after verifying the existing CA/key pair.
pub fn renew_server(dir: &Path, host: &str) -> Result<()> {
    let ca = KeyPair::from_pem(&read_private(&dir.join("ca.key"), MAX_KEY_BYTES)?)?;
    let pem = fs::read_to_string(dir.join("ca.pem"))?;
    let (_, original) = x509_parser::pem::parse_x509_pem(pem.as_bytes())?;
    let (_, cert) = x509_parser::parse_x509_certificate(&original.contents)?;
    ensure!(
        cert.public_key().raw == ca.public_key_der(),
        "CA key differs from pinned certificate"
    );
    let issuer = CertificateParams::from_ca_cert_pem(&pem)?.self_signed(&ca)?;
    let key = KeyPair::from_pem(&read_private(&dir.join("server.key"), MAX_KEY_BYTES)?)?;
    let temp = dir.join(format!("server-{}.tmp", Uuid::new_v4()));
    private(&temp, server_pem(host, &key, &issuer, &ca)?)?;
    fs::rename(temp, dir.join("server.pem"))?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub fn issue(dir: &Path, csr: &str, id: Uuid) -> Result<(String, String)> {
    let ca = KeyPair::from_pem(&read_private(&dir.join("ca.key"), MAX_KEY_BYTES)?)?;
    let cert = CertificateParams::from_ca_cert_pem(&fs::read_to_string(dir.join("ca.pem"))?)?
        .self_signed(&ca)?;
    let req = CertificateSigningRequestParams::from_pem(csr)?;
    let mut p = CertificateParams::default();
    p.distinguished_name
        .push(DnType::CommonName, id.to_string());
    p.use_authority_key_identifier_extension = true;
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.not_after = time::OffsetDateTime::now_utc().replace_nanosecond(0)? + NODE_CERT_VALIDITY;
    let out = p.signed_by(&req.public_key, &cert, &ca)?;
    Ok((out.pem(), digest(out.der())))
}
fn certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    Ok(CertificateDer::pem_file_iter(path)?.collect::<std::result::Result<_, _>>()?)
}

pub fn tls(dir: &Path) -> Result<ServerConfig> {
    tls_with_roots(dir, certificates(&dir.join("ca.pem"))?)
}

pub(crate) fn pinned_tls(dir: &Path, expected: &str) -> Result<ServerConfig> {
    ensure!(
        expected.len() == 64
            && expected
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "expected coordinator CA fingerprint must be 64 lowercase hex digits"
    );
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(dir.join("ca.pem"))
        .context("open pinned coordinator CA")?;
    ensure!(
        file.metadata()?.is_file(),
        "expected a regular coordinator CA certificate"
    );
    let mut pem = Vec::new();
    file.take(MAX_KEY_BYTES + 1).read_to_end(&mut pem)?;
    ensure!(
        pem.len() as u64 <= MAX_KEY_BYTES,
        "coordinator CA exceeds 64 KiB"
    );
    let mut certs = CertificateDer::pem_slice_iter(&pem);
    let ca = certs
        .next()
        .context("missing coordinator CA certificate")??;
    ensure!(
        certs.next().is_none(),
        "expected one coordinator CA certificate"
    );
    ensure!(
        digest(ca.as_ref()) == expected,
        "coordinator CA differs from the saved fingerprint"
    );
    tls_with_roots(dir, vec![ca])
}

fn tls_with_roots(
    dir: &Path,
    certificates_der: Vec<CertificateDer<'static>>,
) -> Result<ServerConfig> {
    let mut roots = RootCertStore::empty();
    for c in certificates_der {
        roots.add(c)?
    }
    let verifier = WebPkiClientVerifier::builder(Arc::new(roots))
        .allow_unauthenticated()
        .build()?;
    let key = PrivateKeyDer::from_pem_slice(
        read_private(&dir.join("server.key"), MAX_KEY_BYTES)?.as_bytes(),
    )?;
    Ok(ServerConfig::builder()
        .with_client_cert_verifier(verifier)
        .with_single_cert(certificates(&dir.join("server.pem"))?, key)?)
}
pub fn signing(dir: &Path) -> Result<ed25519_dalek::SigningKey> {
    crypto::signing(&read_private(&dir.join("dispatch.key"), MAX_KEY_BYTES)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn established_tls_uses_the_saved_der_fingerprint() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("pki");
        init(&dir, "localhost")?;
        let path = dir.join("ca.pem");
        let pem = fs::read_to_string(&path)?;
        let (_, certificate) = x509_parser::pem::parse_x509_pem(pem.as_bytes())?;
        let expected = digest(&certificate.contents);
        assert!(pinned_tls(&dir, &expected).is_ok());
        fs::write(&path, pem.replace('\n', "\r\n"))?;
        assert!(pinned_tls(&dir, &expected).is_ok());
        for invalid in [
            "",
            "invalid",
            &expected.to_uppercase(),
            &digest(pem.as_bytes()),
        ] {
            assert!(pinned_tls(&dir, invalid).is_err());
        }
        fs::write(&path, format!("{pem}{pem}"))?;
        assert!(pinned_tls(&dir, &expected).is_err());
        fs::write(&path, "not a certificate")?;
        assert!(pinned_tls(&dir, &expected).is_err());
        fs::write(&path, vec![b' '; MAX_KEY_BYTES as usize + 1])?;
        assert!(pinned_tls(&dir, &expected).is_err());
        Ok(())
    }

    #[test]
    fn established_tls_rejects_an_absent_or_redirected_ca_without_initializing_pki() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("pki");
        let pin = "0".repeat(64);
        assert!(pinned_tls(&dir, &pin).is_err());
        assert!(!dir.try_exists()?);
        init(&dir, "localhost")?;
        let ca = dir.join("ca.pem");
        let pem = fs::read(&ca)?;
        let (_, cert) = x509_parser::pem::parse_x509_pem(&pem)?;
        let expected = digest(&cert.contents);
        let other = root.path().join("other.pem");
        fs::rename(&ca, &other)?;
        std::os::unix::fs::symlink(other, &ca)?;
        assert!(pinned_tls(&dir, &expected).is_err());
        Ok(())
    }
    #[test]
    fn private_key_reads_enforce_type_permissions_and_length() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir()?;
        let key = dir.path().join("key");
        private(&key, b"test")?;
        assert_eq!(read_private(&key, 4)?, "test");
        assert!(read_private(&key, 3).is_err());
        let alias = dir.path().join("alias");
        symlink(&key, &alias)?;
        assert!(read_private(&alias, 4).is_err());
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644))?;
        assert!(read_private(&key, 4).is_err());
        assert!(read_private(dir.path(), 4).is_err());
        Ok(())
    }

    #[test]
    fn renewal_preserves_keys_and_strict_chain_verification() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("pki");
        init(&dir, "localhost")?;
        let ca = fs::read(dir.join("ca.pem"))?;
        let key = fs::read(dir.join("server.key"))?;
        for host in ["localhost", "pool.example.test"] {
            if host != "localhost" {
                renew_server(&dir, host)?;
            }
            let out = std::process::Command::new("openssl")
                .current_dir(&dir)
                .args([
                    "verify",
                    "-x509_strict",
                    "-purpose",
                    "sslserver",
                    "-verify_hostname",
                    host,
                    "-CAfile",
                    "ca.pem",
                    "server.pem",
                ])
                .output()?;
            ensure!(
                out.status.success(),
                "strict server certificate verification failed"
            );
        }
        assert_eq!(ca, fs::read(dir.join("ca.pem"))?);
        assert_eq!(key, fs::read(dir.join("server.key"))?);
        Ok(())
    }
}
