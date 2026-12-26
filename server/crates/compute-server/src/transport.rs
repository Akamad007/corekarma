use crate::{api::Peer, limits::ClientIp};
use axum::{Extension, Router, serve::Listener};
use hyper_util::{
    rt::{TokioExecutor, TokioIo, TokioTimer},
    server::conn::auto::Builder,
    service::TowerToHyperService,
};
use std::{
    collections::HashMap,
    hash::Hash,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinSet,
};
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

struct Active<K> {
    capacity: usize,
    total: usize,
    by_key: HashMap<K, usize>,
}

#[derive(Clone)]
struct Slots<K>(Arc<Mutex<Active<K>>>);

impl<K: Clone + Eq + Hash> Slots<K> {
    fn new(capacity: usize) -> Self {
        Self(Arc::new(Mutex::new(Active {
            capacity,
            total: 0,
            by_key: HashMap::new(),
        })))
    }

    fn take(&self, key: K, per_key: usize) -> Option<Slot<K>> {
        let mut active = self.0.lock().ok()?;
        let used = active.by_key.get(&key).copied().unwrap_or(0);
        if active.total >= active.capacity || used >= per_key {
            return None;
        }
        active.by_key.insert(key.clone(), used + 1);
        active.total += 1;
        Some(Slot {
            slots: self.clone(),
            key,
        })
    }
}

struct Slot<K: Eq + Hash> {
    slots: Slots<K>,
    key: K,
}

impl<K: Eq + Hash> Drop for Slot<K> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.slots.0.lock()
            && let Some(used) = active.by_key.get_mut(&self.key)
        {
            *used -= 1;
            if *used == 0 {
                active.by_key.remove(&self.key);
            }
            active.total -= 1;
        }
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
enum EstablishedPeer {
    Public,
    Provider(Uuid),
}

#[derive(Clone)]
struct Admission {
    handshakes: Slots<IpAddr>,
    handshakes_per_address: usize,
    connections: Slots<EstablishedPeer>,
    public_connections: usize,
    connections_per_provider: usize,
    http_header_timeout: Duration,
}

impl Default for Admission {
    fn default() -> Self {
        Self {
            handshakes: Slots::new(64),
            handshakes_per_address: 8,
            connections: Slots::new(64),
            public_connections: 48,
            connections_per_provider: 8,
            http_header_timeout: Duration::from_secs(10),
        }
    }
}

impl Admission {
    fn handshake(&self, address: IpAddr) -> Option<Slot<IpAddr>> {
        self.handshakes
            .take(address.to_canonical(), self.handshakes_per_address)
    }

    fn established(&self, peer: &Peer) -> Option<Slot<EstablishedPeer>> {
        let (key, slots) = match peer.provider_id() {
            Some(id) => (EstablishedPeer::Provider(id), self.connections_per_provider),
            None => (EstablishedPeer::Public, self.public_connections),
        };
        self.connections.take(key, slots)
    }
}

const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

pub(crate) async fn serve(
    listener: TcpListener,
    tls: TlsAcceptor,
    router: Router,
) -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let shutdown = async move {
        tokio::select! {
            _ = terminate.recv() => (),
            _ = interrupt.recv() => (),
        }
    };
    serve_with_admission(
        listener,
        tls,
        router,
        Admission::default(),
        shutdown,
        SHUTDOWN_GRACE,
    )
    .await;
    Ok(())
}

async fn serve_with_admission(
    mut listener: TcpListener,
    tls: TlsAcceptor,
    router: Router,
    admission: Admission,
    shutdown: impl Future<Output = ()>,
    grace: Duration,
) {
    let mut connections = JoinSet::new();
    let (running, stopped) = watch::channel(());
    tokio::pin!(shutdown);
    loop {
        let (stream, addr) = tokio::select! {
            biased;
            _ = &mut shutdown => break,
            _ = connections.join_next(), if !connections.is_empty() => continue,
            // Axum retries failed accepts and backs off on resource errors.
            accepted = Listener::accept(&mut listener) => accepted,
        };
        let Some(handshake) = admission.handshake(addr.ip()) else {
            continue;
        };
        connections.spawn(serve_connection(
            stream,
            addr,
            tls.clone(),
            router.clone(),
            admission.clone(),
            handshake,
            stopped.clone(),
        ));
    }
    drop(listener);
    drop(running);
    if tokio::time::timeout(grace, async {
        while connections.join_next().await.is_some() {}
    })
    .await
    .is_err()
    {
        tracing::warn!(
            remaining = connections.len(),
            "HTTPS shutdown deadline reached"
        );
        // Dropping the JoinSet cancels any outstanding connection tasks.
    }
}

async fn serve_connection(
    stream: TcpStream,
    addr: SocketAddr,
    tls: TlsAcceptor,
    router: Router,
    admission: Admission,
    handshake: Slot<IpAddr>,
    mut stopped: watch::Receiver<()>,
) {
    let handshake_result = tokio::select! {
        biased;
        _ = stopped.changed() => return,
        result = tokio::time::timeout(Duration::from_secs(5), tls.accept(stream)) => result,
    };
    let Ok(Ok(stream)) = handshake_result else {
        return;
    };
    let leaf = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|chain| chain.first());
    let Ok(peer) = Peer::from_tls(leaf.map(|cert| cert.as_ref())) else {
        return;
    };
    // Only a certificate verified by rustls qualifies for the reserved capacity.
    let Some(_connection) = admission.established(&peer) else {
        return;
    };
    drop(handshake);
    let service = TowerToHyperService::new(
        router
            .layer(Extension(peer))
            .layer(Extension(ClientIp(addr.ip()))),
    );
    // TLS serves HTTP/1.x. Starting that parser immediately avoids waiting for
    // protocol detection before the request header timer starts.
    let mut builder = Builder::new(TokioExecutor::new()).http1_only();
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(admission.http_header_timeout);
    let _ = tokio::time::timeout(Duration::from_secs(90), async {
        let connection = builder.serve_connection(TokioIo::new(stream), service);
        tokio::pin!(connection);
        tokio::select! {
            biased;
            _ = stopped.changed() => {
                connection.as_mut().graceful_shutdown();
                let _ = connection.await;
            }
            _ = &mut connection => (),
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::NODE_LEASES,
        limits::{self, Limits},
    };
    use axum::{http::StatusCode, middleware, routing::get};
    use std::{net::Ipv4Addr, path::Path};
    use tokio::sync::Semaphore;

    fn small_pool() -> Admission {
        Admission {
            handshakes: Slots::new(2),
            handshakes_per_address: 1,
            connections: Slots::new(3),
            public_connections: 1,
            connections_per_provider: 1,
            http_header_timeout: Duration::from_secs(1),
        }
    }

    #[test]
    fn handshakes_are_capped_and_slots_release() {
        let admission = small_pool();
        let original = Ipv4Addr::LOCALHOST;
        let first = admission.handshake(original.into()).unwrap();
        assert!(
            admission
                .handshake(original.to_ipv6_mapped().into())
                .is_none()
        );
        let second = admission
            .handshake(Ipv4Addr::new(192, 0, 2, 1).into())
            .unwrap();
        let third = Ipv4Addr::new(192, 0, 2, 2);
        assert!(admission.handshake(third.into()).is_none());
        drop(first);
        assert!(admission.handshake(third.into()).is_some());
        drop(second);
        let active = admission.handshakes.0.lock().unwrap();
        assert_eq!(active.total, 0);
        assert!(active.by_key.is_empty());
    }

    fn https_client(dir: &Path, provider: Option<Uuid>) -> anyhow::Result<reqwest::Client> {
        let ca = std::fs::read(dir.join("ca.pem"))?;
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .https_only(true)
            .http1_only()
            .pool_max_idle_per_host(0)
            .timeout(Duration::from_secs(5))
            .add_root_certificate(reqwest::Certificate::from_pem(&ca)?);
        if let Some(id) = provider {
            let key = rcgen::KeyPair::generate()?;
            let csr = rcgen::CertificateParams::default()
                .serialize_request(&key)?
                .pem()?;
            let (certificate, _) = crate::pki::issue(dir, &csr, id)?;
            let pem = format!("{certificate}{}", key.serialize_pem());
            builder = builder.identity(reqwest::Identity::from_pem(pem.as_bytes())?);
        }
        Ok(builder.build()?)
    }

    #[tokio::test]
    async fn shutdown_drains_active_https_and_cancels_requests_past_deadline() -> anyhow::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let pki = temp.path().join("pki");
        crate::pki::init(&pki, "localhost")?;
        let client = https_client(&pki, None)?;
        let tls = TlsAcceptor::from(Arc::new(crate::pki::tls(&pki)?));
        for finish_request in [true, false] {
            let entered = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let router = Router::new().route(
                "/hold",
                get({
                    let entered = entered.clone();
                    let release = release.clone();
                    move || async move {
                        entered.notify_one();
                        release.notified().await;
                        StatusCode::NO_CONTENT
                    }
                }),
            );
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
            let address = listener.local_addr()?;
            let (stop, stopped) = tokio::sync::oneshot::channel();
            let grace = if finish_request {
                SHUTDOWN_GRACE
            } else {
                Duration::from_millis(150)
            };
            let serving = tokio::spawn(serve_with_admission(
                listener,
                tls.clone(),
                router,
                small_pool(),
                async {
                    let _ = stopped.await;
                },
                grace,
            ));
            let request = tokio::spawn(
                client
                    .get(format!("https://localhost:{}/hold", address.port()))
                    .send(),
            );
            tokio::time::timeout(Duration::from_secs(3), entered.notified()).await?;
            stop.send(()).expect("listener exited before shutdown");
            tokio::time::timeout(Duration::from_secs(2), async {
                while TcpStream::connect(address).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await?;
            if finish_request {
                assert!(!serving.is_finished());
                release.notify_one();
                assert_eq!(request.await??.status(), StatusCode::NO_CONTENT);
                tokio::time::timeout(Duration::from_secs(2), serving).await??;
            } else {
                tokio::time::timeout(Duration::from_secs(2), serving).await??;
                assert!(
                    tokio::time::timeout(Duration::from_secs(2), request)
                        .await??
                        .is_err()
                );
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn idle_tls_connection_releases_its_slot_after_header_timeout() -> anyhow::Result<()> {
        use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
        use tokio::io::AsyncReadExt;

        let temp = tempfile::tempdir()?;
        let pki = temp.path().join("pki");
        crate::pki::init(&pki, "127.0.0.1")?;
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from_pem_file(pki.join("ca.pem"))?)?;
        let config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let tls = TlsAcceptor::from(Arc::new(crate::pki::tls(&pki)?));
        let router = Router::new().route("/ready", get(|| async { StatusCode::NO_CONTENT }));
        let admission = small_pool();
        let serving = tokio::spawn(serve_with_admission(
            listener,
            tls,
            router,
            admission.clone(),
            std::future::pending(),
            SHUTDOWN_GRACE,
        ));

        let socket = TcpStream::connect(address).await?;
        let mut idle = connector
            .connect(ServerName::IpAddress(address.ip().into()), socket)
            .await?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while admission.connections.0.lock().unwrap().total != 1 {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        let end = tokio::time::timeout(Duration::from_secs(5), idle.read(&mut [0])).await?;
        match end {
            Ok(n) => assert_eq!(n, 0),
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof),
        }
        assert_eq!(admission.connections.0.lock().unwrap().total, 0);
        assert_eq!(
            https_client(&pki, None)?
                .get(format!("https://{address}/ready"))
                .send()
                .await?
                .status(),
            StatusCode::NO_CONTENT
        );

        serving.abort();
        assert!(serving.await.unwrap_err().is_cancelled());
        Ok(())
    }

    #[tokio::test]
    async fn real_tls_keeps_http_quotas_across_certificate_rotation() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let pki = temp.path().join("pki");
        crate::pki::init(&pki, "localhost")?;
        let node = Uuid::new_v4();
        let original = https_client(&pki, Some(node))?;
        let rotated = https_client(&pki, Some(node))?;
        let other = https_client(&pki, Some(Uuid::new_v4()))?;
        let limits = Limits::default();
        limits.exhaust_provider_quotas(node);
        let reply = || async { StatusCode::NO_CONTENT };
        let app = Router::new()
            .route("/v1/node/inventory", get(reply))
            .route(NODE_LEASES, get(reply))
            .layer(middleware::from_fn_with_state(limits, limits::check));
        let acceptor = TlsAcceptor::from(Arc::new(crate::pki::tls(&pki)?));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let base = format!("https://localhost:{}", listener.local_addr()?.port());
        let serving = tokio::spawn(serve(listener, acceptor, app));

        for path in ["/v1/node/inventory", NODE_LEASES] {
            let url = format!("{base}{path}");
            for (client, expected) in [
                (&original, StatusCode::TOO_MANY_REQUESTS),
                (&rotated, StatusCode::TOO_MANY_REQUESTS),
                (&other, StatusCode::NO_CONTENT),
            ] {
                assert_eq!(client.get(&url).send().await?.status(), expected);
            }
        }

        serving.abort();
        assert!(serving.await.unwrap_err().is_cancelled());
        Ok(())
    }

    #[tokio::test]
    async fn real_tls_reserves_provider_connections_across_certificate_rotation()
    -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let pki = temp.path().join("pki");
        crate::pki::init(&pki, "127.0.0.1")?;
        let public = https_client(&pki, None)?;
        let first_id = Uuid::new_v4();
        let first_provider = https_client(&pki, Some(first_id))?;
        let rotated_provider = https_client(&pki, Some(first_id))?;
        let second_provider = https_client(&pki, Some(Uuid::new_v4()))?;

        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let router = Router::new()
            .route(
                "/hold",
                get({
                    let entered = entered.clone();
                    let release = release.clone();
                    move || async move {
                        entered.add_permits(1);
                        release.acquire().await.unwrap().forget();
                        (StatusCode::NO_CONTENT, [("connection", "close")])
                    }
                }),
            )
            .route(
                "/public",
                get(|| async { (StatusCode::NO_CONTENT, [("connection", "close")]) }),
            )
            .route(
                "/provider",
                get(|Extension(peer): Extension<Peer>| async move {
                    if peer.provider_id().is_some() {
                        StatusCode::NO_CONTENT
                    } else {
                        StatusCode::UNAUTHORIZED
                    }
                }),
            );
        let tls = TlsAcceptor::from(Arc::new(crate::pki::tls(&pki)?));
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let base = format!("https://{}", listener.local_addr()?);
        let admission = small_pool();
        let serving = tokio::spawn(serve_with_admission(
            listener,
            tls,
            router,
            admission.clone(),
            std::future::pending(),
            SHUTDOWN_GRACE,
        ));

        let public_hold = tokio::spawn(public.get(format!("{base}/hold")).send());
        tokio::time::timeout(Duration::from_secs(5), entered.acquire())
            .await??
            .forget();
        assert!(public.get(format!("{base}/public")).send().await.is_err());
        let provider_hold = tokio::spawn(first_provider.get(format!("{base}/hold")).send());
        tokio::time::timeout(Duration::from_secs(5), entered.acquire())
            .await??
            .forget();
        assert!(
            first_provider
                .get(format!("{base}/provider"))
                .send()
                .await
                .is_err()
        );
        assert!(
            rotated_provider
                .get(format!("{base}/provider"))
                .send()
                .await
                .is_err()
        );
        assert_eq!(
            second_provider
                .get(format!("{base}/provider"))
                .send()
                .await?
                .status(),
            StatusCode::NO_CONTENT
        );

        release.add_permits(2);
        assert_eq!(public_hold.await??.status(), StatusCode::NO_CONTENT);
        assert_eq!(provider_hold.await??.status(), StatusCode::NO_CONTENT);
        tokio::time::timeout(Duration::from_secs(5), async {
            while admission.connections.0.lock().unwrap().total != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert_eq!(
            rotated_provider
                .get(format!("{base}/provider"))
                .send()
                .await?
                .status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            public.get(format!("{base}/public")).send().await?.status(),
            StatusCode::NO_CONTENT
        );
        serving.abort();
        assert!(serving.await.unwrap_err().is_cancelled());
        Ok(())
    }
}
