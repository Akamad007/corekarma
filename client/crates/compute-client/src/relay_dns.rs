//! Immutable local relay addresses for TLS, HTTPS probes and QUIC address discovery.
use crate::peer_routes::PeerRoutes;
use anyhow::{Result, ensure};
use iroh::dns::{BoxIter, DnsError, DnsResolver, Resolver, TxtRecordData};
use std::{
    collections::BTreeSet,
    future::Future,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    pin::Pin,
};

type Lookup<T> = Pin<Box<dyn Future<Output = Result<BoxIter<T>, DnsError>> + Send>>;

#[derive(Debug, Clone)]
pub(crate) struct RelayDns {
    hostname: Option<String>,
    v4: Vec<Ipv4Addr>,
    v6: Vec<Ipv6Addr>,
}

impl RelayDns {
    pub(crate) fn resolver(routes: &PeerRoutes, pins: &str) -> Result<DnsResolver> {
        Ok(DnsResolver::custom(Self::new(routes, pins)?))
    }

    fn new(routes: &PeerRoutes, pins: &str) -> Result<Self> {
        let mut ips = BTreeSet::new();
        for value in crate::peer_routes::infrastructure_routes(pins)? {
            let ip = value.parse::<IpAddr>()?.to_canonical();
            ensure!(routes.relay_ip_allowed(ip), "prohibited pinned relay IP");
            ips.insert(ip);
        }
        let mut hostname = None;
        if let Some(url) = &routes.relay {
            if let Some(domain) = url.domain() {
                ensure!(
                    !ips.is_empty(),
                    "set POOL_RELAY_IPS to locally approved addresses for the relay hostname"
                );
                hostname = Some(domain.trim_end_matches('.').to_owned());
            } else {
                let ip = url
                    .host_str()
                    .ok_or_else(|| anyhow::anyhow!("relay missing host"))?
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<IpAddr>()?
                    .to_canonical();
                ensure!(routes.relay_ip_allowed(ip), "prohibited relay IP");
                ensure!(
                    ips.is_empty() || ips == BTreeSet::from([ip]),
                    "relay pin differs from URL address"
                );
            }
        } else {
            ensure!(
                ips.is_empty(),
                "relay IPs require a locally configured relay"
            );
        }
        let mut v4 = Vec::new();
        let mut v6 = Vec::new();
        for ip in ips {
            match ip {
                IpAddr::V4(ip) => v4.push(ip),
                IpAddr::V6(ip) => v6.push(ip),
            }
        }
        Ok(Self { hostname, v4, v6 })
    }

    fn matches(&self, name: &str) -> bool {
        self.hostname
            .as_ref()
            .is_some_and(|h| h.eq_ignore_ascii_case(name.trim_end_matches('.')))
    }
}

fn answers<T: Send + 'static>(addresses: Vec<T>) -> Lookup<T> {
    Box::pin(async move { Ok(Box::new(addresses.into_iter()) as BoxIter<T>) })
}

impl Resolver for RelayDns {
    fn lookup_ipv4(&self, host: String) -> Lookup<Ipv4Addr> {
        answers(if self.matches(&host) {
            self.v4.clone()
        } else {
            Vec::new()
        })
    }
    fn lookup_ipv6(&self, host: String) -> Lookup<Ipv6Addr> {
        answers(if self.matches(&host) {
            self.v6.clone()
        } else {
            Vec::new()
        })
    }
    fn lookup_txt(&self, _: String) -> Lookup<TxtRecordData> {
        answers(Vec::new())
    }
    fn clear_cache(&self) {}
    fn reset(&self) -> Box<dyn Resolver> {
        Box::new(self.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn relay_dns_stays_pinned_after_reset() -> Result<()> {
        let routes = PeerRoutes::new(
            "",
            "192.168.2.0/24",
            "",
            Some("https://pool.invalid".parse()?),
        )?;
        for setting in [
            "",
            "169.254.169.254",
            "fd00:ec2::254",
            "100.100.100.200",
            "192.168.2.4",
        ] {
            assert!(RelayDns::new(&routes, setting).is_err());
        }
        let dns = RelayDns::new(&routes, "127.0.0.1,::1")?.reset();
        assert_eq!(
            dns.lookup_ipv4("POOL.INVALID.".into())
                .await?
                .collect::<Vec<_>>(),
            [Ipv4Addr::LOCALHOST]
        );
        assert_eq!(
            dns.lookup_ipv6("pool.invalid".into())
                .await?
                .collect::<Vec<_>>(),
            [Ipv6Addr::LOCALHOST]
        );
        assert_eq!(dns.lookup_ipv4("other.invalid".into()).await?.count(), 0);
        assert_eq!(dns.lookup_txt("pool.invalid".into()).await?.count(), 0);
        let literal = PeerRoutes::new("", "", "", Some("https://[::1]:8443".parse()?))?;
        assert!(RelayDns::new(&literal, "127.0.0.2").is_err());
        assert!(RelayDns::new(&literal, "").is_ok());
        Ok(())
    }
}
