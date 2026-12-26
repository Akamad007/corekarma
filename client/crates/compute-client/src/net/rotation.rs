//! The provider owns its key and CSR. A retry must use the exact same CSR, even
//! after the coordinator has committed or the local PEM has been replaced.
use super::{Api, Connection, node_pem};
use crate::{local_journal, net, peer};
use anyhow::{Context, Result, ensure};
use compute_protocol::{
    clock::UtcInstant,
    domain::digest,
    wire::{Enroll, Identity},
};
use rcgen::{
    CertificateParams, CertificateSigningRequestParams, DnType, DnValue, KeyPair, PublicKeyData,
};
use rustls::{
    RootCertStore,
    crypto::ring,
    pki_types::{CertificateDer, PrivateKeyDer, UnixTime, pem::PemObject},
    server::WebPkiClientVerifier,
    sign::CertifiedKey,
};
use std::{
    fs,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const LIMIT: usize = 16 * 1024;
const RENEW_BEFORE: time::Duration = time::Duration::hours(48);
const CHECK_INTERVAL: Duration = Duration::from_secs(60);

pub struct NodeSession {
    dir: PathBuf,
    ca: Vec<u8>,
    identity: Identity,
    api: Api,
    installed: String,
    expires: UtcInstant,
}

fn verify_leaf(ca: &[u8], pem: &[u8], identity: &Identity) -> Result<UtcInstant> {
    let mut certs = CertificateDer::pem_slice_iter(pem);
    let leaf = certs.next().context("missing node certificate")??;
    ensure!(certs.next().is_none(), "expected one node certificate");
    let provider = Arc::new(ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_slice(ca)?)?;
    WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()?
        .verify_client_cert(&leaf, &[], UnixTime::now())
        .context("invalid node certificate, check expiry, pool CA and system clock")?;
    let params = CertificateParams::from_ca_cert_der(&leaf)?;
    ensure!(
        params.distinguished_name.get(&DnType::CommonName)
            == Some(&DnValue::Utf8String(identity.node.to_string())),
        "node certificate belongs to a different machine"
    );
    let key = PrivateKeyDer::from_pem_slice(pem)?;
    CertifiedKey::from_der(vec![leaf], key, &provider)?.keys_match()?;
    UtcInstant::from_timestamp(params.not_after.unix_timestamp(), 0)
        .context("invalid certificate expiry")
}

fn request(dir: &Path, due: bool) -> Result<Option<(String, String)>> {
    let path = dir.join("rotation.pending");
    if let Some(bytes) = local_journal::read_optional(&path, LIMIT)? {
        let pair: (String, String) = serde_json::from_slice(&bytes)?;
        let pending = CertificateSigningRequestParams::from_pem(&pair.1)?;
        let key = KeyPair::from_pem(&pair.0)?;
        ensure!(
            pending.public_key.der_bytes() == key.public_key_raw()
                && pending.public_key.algorithm() == key.algorithm(),
            "pending certificate request and key do not match"
        );
        return Ok(Some(pair));
    }
    if !due {
        return Ok(None);
    }
    let key = KeyPair::generate()?;
    let csr = CertificateParams::default()
        .serialize_request(&key)?
        .pem()?;
    let pair = (key.serialize_pem(), csr);
    local_journal::write_atomic(&path, &serde_json::to_vec(&pair)?, LIMIT, ".rotate-")?;
    Ok(Some(pair))
}

impl NodeSession {
    pub fn open(config: &Connection, dir: &Path) -> Result<Self> {
        peer::check_private(dir)?;
        let identity: Identity = net::load(&dir.join("identity.json"))?;
        ensure!(
            fs::read(dir.join("dispatch.pub"))? == identity.dispatch_public.as_bytes(),
            "dispatch key pin mismatch"
        );
        let ca = fs::read(config.ca.as_deref().context("POOL_CA required")?)?;
        let pem = node_pem(dir)?;
        let expires = verify_leaf(&ca, &pem, &identity)?;
        let api = Api::connect(&config.url, &ca, None, Some(&pem))?;
        Ok(Self {
            dir: dir.to_owned(),
            ca,
            identity,
            api,
            installed: digest(&pem),
            expires,
        })
    }

    pub fn api(&self) -> Api {
        self.api.clone()
    }

    fn install(&mut self, pem: &[u8], persist: bool) -> Result<()> {
        let expires = verify_leaf(&self.ca, pem, &self.identity)?;
        let next = Api::connect(self.api.base.as_str(), &self.ca, None, Some(pem))?;
        if persist {
            local_journal::write_atomic(&self.dir.join("identity.pem"), pem, LIMIT, ".identity-")?;
        }
        self.api.c.send_replace(next.c.borrow().clone());
        self.installed = digest(pem);
        self.expires = expires;
        tracing::info!(%expires, "loaded provider TLS certificate");
        Ok(())
    }

    // Also pick up a manual rotation by another process. Take the lock before
    // reading the current key, so a stale caller cannot initiate a second CSR.
    async fn refresh(&mut self, force: bool) -> Result<()> {
        // Older agents created this non-secret lock with the system umask.
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.dir.join("rotation.lock"))?;
        ensure!(lock.metadata()?.is_file(), "invalid rotation lock");
        lock.try_lock()
            .context("another process is rotating the node certificate")?;
        let current = node_pem(&self.dir)?;
        if digest(&current) != self.installed {
            self.install(&current, false)?;
        }
        let now = UtcInstant::now();
        ensure!(
            now < self.expires,
            "node certificate expired, re-enroll this machine"
        );
        let Some((key, csr)) = request(&self.dir, force || self.expires - now <= RENEW_BEFORE)?
        else {
            return Ok(());
        };
        let issued: Identity = self
            .api
            .post(
                "/v1/node/rotate",
                &Enroll {
                    version: compute_protocol::PROTOCOL,
                    csr,
                },
            )
            .await?;
        ensure!(
            issued.node == self.identity.node
                && issued.dispatch_public == self.identity.dispatch_public,
            "unexpected identity rotation response"
        );
        self.install(format!("{}{}", issued.certificate, key).as_bytes(), true)?;
        local_journal::remove(&self.dir.join("rotation.pending"))
    }

    pub async fn rotate(&mut self) -> Result<UtcInstant> {
        self.refresh(true).await?;
        Ok(self.expires)
    }

    pub async fn maintain(mut self) {
        tracing::info!(expires = %self.expires, "provider certificate renewal enabled");
        loop {
            if let Err(error) = self.refresh(false).await {
                tracing::warn!(reason = crate::diagnostics::failure(&error), expires = %self.expires, "provider certificate refresh failed, retrying in 60 seconds");
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{BasicConstraints, Certificate, ExtendedKeyUsagePurpose, IsCa};
    use uuid::Uuid;

    struct Signer(Certificate, KeyPair);

    impl Signer {
        fn new() -> Result<Self> {
            let mut params = CertificateParams::default();
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            let key = KeyPair::generate()?;
            Ok(Self(params.self_signed(&key)?, key))
        }

        fn issue(
            &self,
            node: Uuid,
            key: &KeyPair,
            hours: i64,
            usage: ExtendedKeyUsagePurpose,
        ) -> Result<String> {
            let mut params = CertificateParams::default();
            params
                .distinguished_name
                .push(DnType::CommonName, node.to_string());
            params.extended_key_usages = vec![usage];
            params.not_after = time::OffsetDateTime::now_utc() + time::Duration::hours(hours);
            Ok(params.signed_by(key, &self.0, &self.1)?.pem())
        }

        fn enrolled(&self, dir: &Path, hours: i64) -> Result<NodeSession> {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            let node = Uuid::new_v4();
            let key = KeyPair::generate()?;
            let certificate = self.issue(node, &key, hours, ExtendedKeyUsagePurpose::ClientAuth)?;
            let identity = Identity {
                node,
                certificate,
                dispatch_public: "a".repeat(64),
            };
            let ca = dir.join("ca.pem");
            net::private(&ca, self.0.pem())?;
            net::private(&dir.join("dispatch.pub"), &identity.dispatch_public)?;
            net::private(&dir.join("identity.json"), serde_json::to_vec(&identity)?)?;
            net::private(&dir.join("node.pem"), &identity.certificate)?;
            net::private(&dir.join("node.key"), key.serialize_pem())?;
            NodeSession::open(
                &Connection {
                    url: "https://127.0.0.1:9443".into(),
                    ca: Some(ca),
                    token: Some(dir.join("absent.token")),
                },
                dir,
            )
        }
    }

    #[tokio::test]
    async fn reloads_external_rotation_in_every_clone_without_requesting_another_key() -> Result<()>
    {
        let signer = Signer::new()?;
        let dir = tempfile::tempdir()?;
        let mut session = signer.enrolled(dir.path(), 144)?;
        let api = session.api();
        assert!(api.token.is_none());
        let mut updates = api.c.subscribe();
        session.refresh(false).await?;
        assert!(!dir.path().join("rotation.pending").exists());
        assert!(!updates.has_changed()?);
        let key = KeyPair::generate()?;
        let cert = signer.issue(
            session.identity.node,
            &key,
            168,
            ExtendedKeyUsagePurpose::ClientAuth,
        )?;
        let replacement = cert + &key.serialize_pem();
        net::private(&dir.path().join("identity.pem"), &replacement)?;
        session.refresh(false).await?;
        assert_eq!(session.installed, digest(replacement.as_bytes()));
        assert!(updates.has_changed()?);
        updates.mark_unchanged();
        session.refresh(false).await?;
        assert!(!updates.has_changed()?);
        Ok(())
    }

    #[tokio::test]
    async fn due_renewal_retries_exact_request_and_preserves_active_key_when_offline() -> Result<()>
    {
        let signer = Signer::new()?;
        let dir = tempfile::tempdir()?;
        let mut session = signer.enrolled(dir.path(), 47)?;
        // Use an isolated loopback listener that drops the request both times.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        session.api = Api::loopback_fixture(listener.local_addr()?)?;
        let drops = tokio::spawn(async move {
            for _ in 0..2 {
                drop(listener.accept().await.unwrap());
            }
        });
        let before = node_pem(dir.path())?;
        assert!(session.refresh(false).await.is_err());
        let pair = request(dir.path(), false)?.context("missing recovery request")?;
        // A pending request takes precedence even after the local clock changes.
        session.expires = UtcInstant::now() + time::Duration::days(6);
        assert!(session.refresh(false).await.is_err());
        tokio::time::timeout(Duration::from_secs(5), drops).await??;
        assert_eq!(Some(pair), request(dir.path(), false)?);
        assert_eq!(node_pem(dir.path())?, before);
        Ok(())
    }

    #[test]
    fn rejects_wrong_key_node_ca_purpose_and_expiry_before_replacing_transport() -> Result<()> {
        let signer = Signer::new()?;
        let dir = tempfile::tempdir()?;
        let mut session = signer.enrolled(dir.path(), 124)?;
        let original = node_pem(dir.path())?;
        let updates = session.api.c.subscribe();
        let key = KeyPair::generate()?;
        let node = session.identity.node;
        use ExtendedKeyUsagePurpose::{ClientAuth, ServerAuth};
        for cert in [
            signer.issue(Uuid::new_v4(), &key, 168, ClientAuth)?,
            signer.issue(node, &KeyPair::generate()?, 168, ClientAuth)?,
            Signer::new()?.issue(node, &key, 168, ClientAuth)?,
            signer.issue(node, &key, 168, ServerAuth)?,
            signer.issue(node, &key, -1, ClientAuth)?,
        ] {
            assert!(
                session
                    .install((cert + &key.serialize_pem()).as_bytes(), true)
                    .is_err()
            );
            assert_eq!(node_pem(dir.path())?, original);
            assert!(!updates.has_changed()?);
        }
        Ok(())
    }

    #[test]
    fn corrupt_pending_request_and_symlinks_fail_closed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let pending = dir.path().join("rotation.pending");
        let (_, csr) = request(dir.path(), true)?.unwrap();
        fs::write(
            &pending,
            serde_json::to_vec(&(KeyPair::generate()?.serialize_pem(), csr))?,
        )?;
        assert!(request(dir.path(), true).is_err());
        std::os::unix::fs::symlink(&pending, dir.path().join("identity.pem"))?;
        assert!(node_pem(dir.path()).is_err());
        Ok(())
    }
}
