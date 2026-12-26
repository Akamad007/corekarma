use anyhow::{Result, bail, ensure};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::{
    env, io,
    net::{IpAddr, SocketAddr},
};

pub(crate) fn required() -> Result<bool> {
    match env::var("POOL_NETWORK_SCOPE").as_deref() {
        Ok("private-lan") | Err(env::VarError::NotPresent) => Ok(true),
        Ok("operator-routes") => Ok(false),
        _ => bail!("POOL_NETWORK_SCOPE must be private-lan or operator-routes"),
    }
}

pub(crate) fn destination(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        // Exclude the cloud service range even though its addresses are ULA.
        IpAddr::V6(ip) => {
            ip.is_loopback() || (ip.is_unique_local() && ip.segments()[..2] != [0xfd00, 0x0ec2])
        }
    }
}

pub(crate) fn check_origin(url: &reqwest::Url) -> Result<()> {
    // The HTTP connector handles IP literals without consulting its DNS resolver.
    let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
    if let Ok(ip) = host.parse::<IpAddr>() {
        ensure!(
            destination(ip),
            "use a private LAN or loopback coordinator address"
        );
    }
    Ok(())
}

pub(crate) struct PrivateLanDns;

fn checked_answers(answers: impl Iterator<Item = SocketAddr>) -> io::Result<Addrs> {
    let mut approved = Vec::new();
    for address in answers {
        if !destination(address.ip()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "coordinator DNS returned an address outside the private LAN policy",
            ));
        }
        approved.push(address);
    }
    if approved.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "coordinator DNS returned no addresses",
        ));
    }
    Ok(Box::new(approved.into_iter()))
}

impl Resolve for PrivateLanDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let answers = tokio::net::lookup_host((name.as_str(), 0)).await?;
            // The connector consumes these exact addresses for this connection.
            Ok(checked_answers(answers)?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_origins_include_desktop_and_exclude_external_and_metadata_literals() {
        for host in [
            "localhost",
            "host.docker.internal",
            "127.0.0.1",
            "192.168.3.4",
            "[::1]",
            "[fd12::42]",
            "[::ffff:10.2.3.4]",
        ] {
            assert!(
                check_origin(&format!("https://{host}:9443").parse().unwrap()).is_ok(),
                "{host}"
            );
        }
        for host in [
            "0.0.0.0",
            "0x08080808",
            "[::]",
            "[::ffff:8.8.8.8]",
            "169.254.169.254",
            "100.100.100.200",
            "[fd00:ec2::254]",
            "[fe80::1]",
            "[2001:db8::4]",
        ] {
            assert!(
                check_origin(&format!("https://{host}:9443").parse().unwrap()).is_err(),
                "{host}"
            );
        }
    }

    #[test]
    fn every_dns_answer_must_be_allowed_including_after_a_change() {
        let private: SocketAddr = "192.168.7.9:0".parse().unwrap();
        let other = "[2001:db8::1]:0".parse().unwrap();
        assert_eq!(
            checked_answers([private].into_iter())
                .unwrap()
                .collect::<Vec<_>>(),
            [private]
        );
        assert!(checked_answers([private, other].into_iter()).is_err());
        assert!(checked_answers([other, private].into_iter()).is_err());
        assert!(checked_answers([other].into_iter()).is_err());
        assert!(checked_answers([].into_iter()).is_err());
    }

    #[tokio::test]
    async fn private_hostname_connects_with_the_supplied_https_identity() -> Result<()> {
        use std::{
            io::{BufRead, BufReader, Write},
            sync::Arc,
            time::Duration,
        };
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("https://localhost:{}", listener.local_addr()?.port());
        let client = crate::net::Api::consumer(&url, cert.cert.pem().as_bytes(), "a".repeat(64))?;
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
        )?;
        let server = tokio::spawn(async move {
            let socket = listener.accept().await?.0.into_std()?;
            tokio::task::spawn_blocking(move || -> Result<()> {
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(Duration::from_secs(5)))?;
                socket.set_write_timeout(Some(Duration::from_secs(5)))?;
                let mut stream = rustls::StreamOwned::new(
                    rustls::ServerConnection::new(Arc::new(config))?,
                    socket,
                );
                let mut lines = BufReader::new(&mut stream).lines();
                assert_eq!(
                    lines.next().transpose()?.as_deref(),
                    Some("GET /v1/me HTTP/1.1")
                );
                for line in lines {
                    if line?.is_empty() {
                        break;
                    }
                }
                stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntrue",
                )?;
                stream.flush()?;
                Ok(())
            })
            .await?
        });
        assert!(client.get::<bool>("/v1/me").await?);
        server.await??;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires private-lan policy and the mixed-address test hosts entry"]
    async fn scoped_https_client_denies_mixed_dns_before_connecting() -> Result<()> {
        assert!(required()?);
        let host = "pool-mixed.invalid";
        let addresses: Vec<_> = tokio::net::lookup_host((host, 443)).await?.collect();
        assert!(addresses.iter().any(|a| a.ip().is_loopback()));
        assert!(addresses.iter().any(|a| !destination(a.ip())));
        let ca = rcgen::generate_simple_self_signed(vec![host.into()])?
            .cert
            .pem();
        let api =
            crate::net::Api::consumer(&format!("https://{host}"), ca.as_bytes(), "a".repeat(64))?;
        let error = api.get::<bool>("/v1/me").await.unwrap_err();
        assert!(
            error
                .chain()
                .any(|e| e.to_string().contains("outside the private LAN policy")),
            "{error:#}"
        );
        Ok(())
    }
}
