//! Local destination policy, shared by ticket validation and the final QUIC sender.
use anyhow::{Context, Result, bail, ensure};
use ipnet::IpNet;
use iroh::{RelayUrl, endpoint::PeerEgress};
use std::{
    collections::HashSet,
    env,
    net::{IpAddr, SocketAddr, SocketAddrV4},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Debug)]
pub(crate) struct PeerRoutes {
    pinned: HashSet<IpAddr>,
    on_link: std::sync::RwLock<Vec<IpNet>>,
    denied: Vec<IpNet>,
    public: bool,
    pub(crate) relay: Option<RelayUrl>,
    denied_packets: AtomicU64,
}

fn setting(name: &str) -> Result<String> {
    match env::var(name) {
        Ok(value) => Ok(value),
        Err(env::VarError::NotPresent) => Ok(String::new()),
        Err(error) => Err(error).context("peer route setting must be UTF-8"),
    }
}

const MAX_PINNED_PEERS: usize = 1024;
const MAX_INFRASTRUCTURE_ROUTES: usize = 64;

pub(crate) fn infrastructure_routes(value: &str) -> Result<Vec<&str>> {
    route_list(value, MAX_INFRASTRUCTURE_ROUTES)
}

fn route_list(value: &str, max_entries: usize) -> Result<Vec<&str>> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    ensure!(value.len() <= max_entries * 64, "peer setting too long");
    let items: Vec<_> = value.splitn(max_entries + 1, ',').map(str::trim).collect();
    ensure!(
        items.len() <= max_entries,
        "at most {max_entries} peer route entries are allowed"
    );
    ensure!(items.iter().all(|s| !s.is_empty()), "empty peer route");
    Ok(items)
}

impl PeerRoutes {
    pub(crate) fn from_env(relay: Option<RelayUrl>) -> Result<Self> {
        let routes = Self::new(
            &setting("POOL_ALLOWED_PRIVATE_PEERS")?,
            &setting("POOL_DENIED_PEER_NETWORKS")?,
            &setting("POOL_PUBLIC_PEERS")?,
            relay,
        )?;
        if crate::private_lan::required()? {
            routes.check_private_lan()?;
        }
        Ok(routes)
    }

    fn check_private_lan(&self) -> Result<()> {
        ensure!(
            !self.public
                && self.relay.is_none()
                && self
                    .pinned
                    .iter()
                    .copied()
                    .all(crate::private_lan::destination),
            "private LAN mode requires private peer pins, disabled public peers and no relay"
        );
        Ok(())
    }

    pub(crate) fn new(
        private: &str,
        denied: &str,
        public: &str,
        relay: Option<RelayUrl>,
    ) -> Result<Self> {
        let pinned = route_list(private, MAX_PINNED_PEERS)?
            .into_iter()
            .map(|s| {
                let ip = s.parse::<IpAddr>()?.to_canonical();
                ensure!(pinnable(ip), "peer exception uses a prohibited address");
                Ok(ip)
            })
            .collect::<Result<_>>()?;
        let denied = infrastructure_routes(denied)?
            .into_iter()
            .map(|s| {
                let network = s.parse::<IpNet>().context("invalid peer deny CIDR")?;
                ensure!(
                    network.addr() == network.network()
                        && network.addr().to_canonical() == network.addr(),
                    "use canonical peer deny CIDRs"
                );
                Ok(network)
            })
            .collect::<Result<_>>()?;
        let public = match public {
            "allow" => true,
            "" | "deny" => false,
            _ => bail!("POOL_PUBLIC_PEERS must be allow or deny"),
        };
        Ok(Self {
            pinned,
            on_link: Default::default(),
            denied,
            public,
            relay,
            denied_packets: AtomicU64::new(0),
        })
    }

    pub(crate) fn relay_ip_allowed(&self, ip: IpAddr) -> bool {
        pinnable(ip) && !self.denied.iter().any(|net| net.contains(&ip))
    }

    pub(crate) fn lan_advertisement(&self, value: &str) -> Result<SocketAddrV4> {
        let addr: SocketAddrV4 = value
            .parse()
            .context("POOL_PEER_ADVERTISE requires a private IPv4 address and UDP port")?;
        ensure!(
            addr.ip().is_private() && addr.port() != 0,
            "POOL_PEER_ADVERTISE requires an RFC 1918 IPv4 address and a nonzero UDP port"
        );
        self.check_private_lan()?;
        ensure!(
            self.allows(&SocketAddr::V4(addr)),
            "advertised LAN address must be explicitly allowed by the local peer route policy"
        );
        Ok(addr)
    }

    fn candidate(&self, addr: &SocketAddr) -> bool {
        let ip = addr.ip().to_canonical();
        addr.port() != 0
            && !matches!(addr, SocketAddr::V6(v6) if v6.scope_id() != 0 || v6.flowinfo() != 0)
            && !self.denied.iter().any(|network| network.contains(&ip))
            && (self.pinned.contains(&ip) || (self.public && public_peer(ip)))
    }

    pub(crate) fn allows(&self, addr: &SocketAddr) -> bool {
        let ip = addr.ip().to_canonical();
        self.candidate(addr)
            && (self.pinned.contains(&ip)
                || self.on_link.read().is_ok_and(|nets| {
                    !nets.is_empty() && !nets.iter().any(|net| net.contains(&ip))
                }))
    }

    pub(crate) fn denied_count(&self) -> u64 {
        self.denied_packets.load(Ordering::Relaxed)
    }

    fn record(&self, allowed: bool) -> bool {
        if !allowed {
            let count = self
                .denied_packets
                .fetch_add(1, Ordering::Relaxed)
                .saturating_add(1);
            if count.is_power_of_two() {
                tracing::warn!(
                    denied_peer_datagrams = count,
                    "local peer egress policy dropped a datagram"
                );
            }
        }
        allowed
    }
}

impl PeerEgress for PeerRoutes {
    fn update_on_link(&self, prefixes: Vec<IpNet>) {
        if let Ok(mut local) = self.on_link.write() {
            *local = prefixes;
        }
    }
    fn advertises_ip(&self, local: &SocketAddr) -> bool {
        self.candidate(local)
    }
    fn permits_ip(&self, remote: &SocketAddr) -> bool {
        self.record(self.allows(remote))
    }
    fn permits_relay(&self, url: &RelayUrl) -> bool {
        self.record(self.relay.as_ref() == Some(url))
    }
}

fn pinnable(ip: IpAddr) -> bool {
    // Cloud infrastructure inside otherwise pinnable address ranges.
    let service = match ip {
        IpAddr::V4(ip) => matches!(ip.octets(), [100, 100, 100, 200] | [168, 63, 129, 16]),
        IpAddr::V6(ip) => ip.segments()[..2] == [0xfd00, 0x0ec2],
    };
    !service && (private_peer(ip) || public_peer(ip))
}

fn private_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_private() || v4.is_loopback() || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
    }
}

fn public_peer(ip: IpAddr) -> bool {
    if private_peer(ip) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            a != 0
                && a < 224
                && !v4.is_link_local()
                && !v4.is_documentation()
                && !matches!(
                    (a, b, c),
                    (192, 0, 0) | (192, 31, 196) | (192, 52, 193) | (192, 88, 99) | (192, 175, 48)
                )
                && v4.octets() != [168, 63, 129, 16]
                && !(a == 198 && (18..=19).contains(&b))
        }
        IpAddr::V6(v6) => {
            let [a, b, c, ..] = v6.segments();
            // Global unicast only, excluding transition, protocol and documentation ranges.
            a & 0xe000 == 0x2000
                && a != 0x2002
                && (a, b, c) != (0x2620, 0x4f, 0x8000)
                && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
                && !(a == 0x3fff && b < 0x1000)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_private_fleet_requires_individual_pins() {
        let peers = (0..1024)
            .map(|i| format!("10.20.{}.{}", i / 254, 1 + i % 254))
            .collect::<Vec<_>>()
            .join(",");
        let routes = PeerRoutes::new(&peers, "", "deny", None).unwrap();
        routes.check_private_lan().unwrap();
        assert_eq!(routes.pinned.len(), 1024);
        assert!(routes.allows(&addr("10.20.4.8")));
        assert!(!routes.allows(&addr("10.20.4.9")));
        assert!(PeerRoutes::new(&format!("{peers},10.20.4.9"), "", "deny", None).is_err());
        assert!(PeerRoutes::new("10.20.0.0/16", "", "deny", None).is_err());
        assert!(route_list(&" ".repeat(65_537), MAX_PINNED_PEERS).is_err());
        let small = ["10.20.0.1"; 64].join(",");
        assert_eq!(infrastructure_routes(&small).unwrap().len(), 64);
        assert!(infrastructure_routes(&format!("{small},10.20.0.2")).is_err());
        assert!(infrastructure_routes(&" ".repeat(4097)).is_err());
    }

    #[test]
    fn published_lan_socket_must_match_private_local_policy() {
        let lan = "192.168.7.8:49152";
        let private = PeerRoutes::new("192.168.7.8,192.168.7.9", "", "deny", None).unwrap();
        assert_eq!(private.lan_advertisement(lan).unwrap().to_string(), lan);
        for value in [
            "192.168.7.8:0",
            "192.168.7.9",
            "192.168.7.10:49152",
            "0.0.0.0:49152",
            "127.0.0.1:49152",
            "169.254.169.254:49152",
            "10.0.0.1.example:49152",
            "[::ffff:192.168.7.8]:49152",
            "8.8.8.8:49152",
        ] {
            assert!(private.lan_advertisement(value).is_err(), "{value}");
        }
        for policy in [
            PeerRoutes::new("192.168.7.8", "192.168.7.0/24", "deny", None),
            PeerRoutes::new("192.168.7.8", "", "allow", None),
            PeerRoutes::new("192.168.7.8,8.8.8.8", "", "deny", None),
            PeerRoutes::new(
                "192.168.7.8",
                "",
                "deny",
                Some("https://relay.invalid/".parse().unwrap()),
            ),
        ] {
            assert!(policy.unwrap().lan_advertisement(lan).is_err());
        }
    }
    fn addr(ip: &str) -> SocketAddr {
        SocketAddr::new(ip.parse().unwrap(), 43210)
    }

    #[test]
    fn default_routes_only_advertise_and_contact_approved_addresses() {
        let routes = PeerRoutes::new("192.168.7.8", "", "", None).unwrap();
        routes.update_on_link(vec!["192.168.7.0/24".parse().unwrap()]);
        assert!(routes.advertises_ip(&addr("192.168.7.8")));
        assert!(routes.permits_ip(&addr("192.168.7.8")));
        for ip in ["192.168.7.9", "8.8.8.8", "2606:4700:4700::1111"] {
            assert!(!routes.advertises_ip(&addr(ip)));
            assert!(!routes.permits_ip(&addr(ip)));
        }
    }

    #[test]
    fn packet_policy_canonicalizes_and_honors_local_denials() {
        let p = PeerRoutes::new(
            "127.0.0.1,fd00::4",
            "127.0.0.1/32,9.9.9.0/24",
            "allow",
            None,
        )
        .unwrap();
        assert!(!p.permits_ip(&addr("8.8.8.8")));
        p.update_on_link(vec!["11.12.13.0/24".parse().unwrap()]);
        assert!(p.advertises_ip(&addr("11.12.13.4")));
        assert!(!p.permits_ip(&addr("11.12.13.4")));
        for ip in [
            "168.63.129.16",
            "0.0.0.0",
            "127.0.0.1",
            "::ffff:127.0.0.1",
            "10.1.2.3",
            "100.64.1.2",
            "169.254.169.254",
            "192.88.99.4",
            "9.9.9.9",
            "224.0.0.1",
            "255.255.255.255",
            "fe80::1",
            "ff02::1",
            "64:ff9b::a00:1",
            "2001::1",
            "2001:db8::1",
            "2002:a00:1::1",
            "3fff::1",
        ] {
            assert!(!p.permits_ip(&addr(ip)), "{ip}");
        }
        for ip in [
            "fd00::4",
            "8.8.8.8",
            "::ffff:8.8.8.8",
            "2606:4700:4700::1111",
        ] {
            assert!(p.permits_ip(&addr(ip)));
        }
        p.update_on_link(Vec::new());
        assert!(!p.permits_ip(&addr("8.8.8.8")));
        assert!(!p.permits_ip(&"8.8.8.8:0".parse().unwrap()));
        let p = PeerRoutes::new("127.0.0.1", "", "deny", None).unwrap();
        assert!(p.permits_ip(&addr("::ffff:127.0.0.1")));
        assert!(!p.permits_ip(&addr("8.8.8.8")));
        for s in ["127.0.0.1,", "invalid", "169.254.169.254", "ff02::1"] {
            assert!(PeerRoutes::new(s, "", "", None).is_err());
        }
        assert!(PeerRoutes::new("", "10.0.0.4/8", "", None).is_err());
        assert!(PeerRoutes::new("", "", "true", None).is_err());
        let relay: RelayUrl = "https://relay.example:9443".parse().unwrap();
        let p = PeerRoutes::new("", "", "", Some(relay.clone())).unwrap();
        assert!(p.permits_relay(&relay));
        assert!(!p.permits_relay(&"https://relay.example:9444".parse().unwrap()));
    }
}
