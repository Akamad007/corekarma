use anyhow::{Context, Result, ensure};
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header::HOST},
};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use std::{net::SocketAddr, path::Path, sync::Arc};
use tokio::{net::TcpStream, task::JoinSet};
use tokio_rustls::TlsConnector;

/// Probe outside a read-only transaction. A replica can answer ordinary
/// queries and a primary can give this login read-only sessions.
pub(crate) async fn require_writer(pg: &sqlx::PgPool) -> Result<()> {
    let writable: bool = sqlx::query_scalar(
        "SELECT NOT pg_catalog.pg_is_in_recovery()
            AND pg_catalog.current_setting('transaction_read_only') = 'off'",
    )
    .fetch_one(pg)
    .await
    .context("Cannot check PostgreSQL writer status. Check the connection and login.")?;
    ensure!(
        writable,
        "PostgreSQL is read-only. Check the writer endpoint and transaction defaults."
    );
    Ok(())
}

pub(crate) async fn check_https(address: SocketAddr, ca: &Path, host: &str) -> Result<()> {
    ensure!(
        address.ip().is_loopback(),
        "HTTPS readiness requires a loopback address"
    );
    let name = ServerName::try_from(host.to_owned()).context("invalid readiness TLS name")?;
    let mut certs = CertificateDer::pem_file_iter(ca).context("open pool CA")?;
    let cert = certs.next().context("missing pool CA certificate")??;
    ensure!(certs.next().is_none(), "expected one pool CA certificate");
    let mut roots = RootCertStore::empty();
    roots.add(cert)?;
    let config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();

    let tcp = TcpStream::connect(address)
        .await
        .context("connect to coordinator")?;
    let tls = TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .context("authenticate coordinator TLS")?;
    let (mut sender, connection) = http1::Builder::new()
        .max_buf_size(8192)
        .handshake(TokioIo::new(tls))
        .await?;
    let mut driver = JoinSet::new();
    driver.spawn(connection);
    let authority = match host.parse::<std::net::Ipv6Addr>() {
        Ok(ip) => format!("[{ip}]:{}", address.port()),
        Err(_) => format!("{host}:{}", address.port()),
    };
    let request = Request::get("/ready")
        .header(HOST, authority)
        .body(Body::empty())?;
    let response = sender.send_request(request).await?;
    ensure!(
        response.status() == StatusCode::OK,
        "readiness returned HTTP {}",
        response.status()
    );
    let body = to_bytes(Body::new(response.into_body()), 5).await?;
    ensure!(body.as_ref() == b"ready", "unexpected readiness response");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use hyper_util::service::TowerToHyperService;
    use std::time::Duration;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    async fn probe(
        dir: &Path,
        ca: &Path,
        host: &str,
        status: StatusCode,
        body: &'static str,
    ) -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let acceptor = TlsAcceptor::from(Arc::new(crate::pki::tls(dir)?));
        let mut fixture = JoinSet::new();
        fixture.spawn(async move {
            let (socket, _) = listener.accept().await?;
            let tls = acceptor.accept(socket).await?;
            let router = Router::new().route("/ready", get(move || async move { (status, body) }));
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(tls), TowerToHyperService::new(router))
                .await?;
            anyhow::Ok(())
        });
        tokio::time::timeout(Duration::from_secs(3), check_https(address, ca, host)).await?
    }

    #[tokio::test]
    async fn verifies_the_configured_dns_or_ip_name_over_loopback() -> Result<()> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        for host in ["pool.example.invalid", "192.0.2.10", "fd00::42"] {
            let temp = tempfile::tempdir()?;
            let dir = temp.path().join("pki");
            crate::pki::init(&dir, host)?;
            probe(&dir, &dir.join("ca.pem"), host, StatusCode::OK, "ready").await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn rejects_untrusted_tls_and_incorrect_readiness_responses() -> Result<()> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("pki");
        let other = temp.path().join("other");
        for pki in [&dir, &other] {
            crate::pki::init(pki, "localhost")?;
        }
        let ca = dir.join("ca.pem");
        let other_ca = other.join("ca.pem");
        for (cert, host, status, body) in [
            (&other_ca, "localhost", StatusCode::OK, "ready"),
            (&ca, "wrong.example", StatusCode::OK, "ready"),
            (&ca, "localhost", StatusCode::SERVICE_UNAVAILABLE, "ready"),
            (&ca, "localhost", StatusCode::TEMPORARY_REDIRECT, "ready"),
            (&ca, "localhost", StatusCode::OK, "other"),
            (&ca, "localhost", StatusCode::OK, "ready and extra"),
        ] {
            assert!(probe(&dir, cert, host, status, body).await.is_err());
        }
        let external = check_https("192.0.2.10:443".parse()?, &ca, "localhost").await;
        assert!(external.unwrap_err().to_string().contains("loopback"));
        Ok(())
    }
}
