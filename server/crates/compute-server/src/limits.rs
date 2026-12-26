use axum::{
    extract::{MatchedPath, Request, State},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{
    collections::{BTreeSet, HashMap},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Clone)]
pub struct ClientIp(pub IpAddr);
#[derive(Clone, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum Principal {
    Address(IpAddr),
    BrowserCredentials(IpAddr),
    Node(Provider),
    Lease(Provider),
}

#[derive(Clone, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum Provider {
    Node(Uuid),
    Certificate(String),
}
const WINDOW: Duration = Duration::from_secs(60);
const REQUESTS_PER_WINDOW: u32 = 600;
const BROWSER_CREDENTIALS_PER_WINDOW: u32 = 12;
const CLEANUP_BATCH: usize = 32;

struct Window {
    until: Instant,
    requests: u32,
}

struct Bucket {
    windows: HashMap<Principal, Window>,
    expiries: BTreeSet<(Instant, Principal)>,
    capacity: usize,
}

impl Bucket {
    fn new(capacity: usize) -> Self {
        Self {
            windows: HashMap::new(),
            expiries: BTreeSet::new(),
            capacity,
        }
    }

    fn allow(&mut self, principal: Principal, now: Instant) -> bool {
        let limit = if matches!(principal, Principal::BrowserCredentials(_)) {
            BROWSER_CREDENTIALS_PER_WINDOW
        } else {
            REQUESTS_PER_WINDOW
        };
        // Maintain one expiry per principal and bound the work per request,
        // including requests that arrive while the table is full.
        for _ in 0..CLEANUP_BATCH {
            let Some((until, _)) = self.expiries.first() else {
                break;
            };
            if *until > now {
                break;
            }
            if let Some((_, expired)) = self.expiries.pop_first() {
                self.windows.remove(&expired);
            }
        }
        if let Some(window) = self.windows.get_mut(&principal) {
            if window.until > now {
                if window.requests == limit {
                    return false;
                }
                window.requests += 1;
                return true;
            }
            // A known principal might be beyond the cleanup batch. Replacing
            // its own window must remove the old expiry too.
            self.expiries.remove(&(window.until, principal.clone()));
        } else if self.windows.len() == self.capacity {
            return false;
        }
        let until = now + WINDOW;
        self.expiries.insert((until, principal.clone()));
        self.windows
            .insert(principal, Window { until, requests: 1 });
        true
    }
}

struct Buckets {
    addresses: Mutex<Bucket>,
    browser_credentials: Mutex<Bucket>,
    nodes: Mutex<Bucket>,
    leases: Mutex<Bucket>,
}

#[derive(Clone)]
pub struct Limits(Arc<Buckets>);

impl Default for Limits {
    fn default() -> Self {
        Self::new(65_536, 16_384, 16_384)
    }
}

impl Limits {
    fn new(address_capacity: usize, node_capacity: usize, lease_capacity: usize) -> Self {
        Self(Arc::new(Buckets {
            addresses: Mutex::new(Bucket::new(address_capacity)),
            browser_credentials: Mutex::new(Bucket::new(address_capacity)),
            nodes: Mutex::new(Bucket::new(node_capacity)),
            leases: Mutex::new(Bucket::new(lease_capacity)),
        }))
    }

    fn allow(&self, principal: Principal, now: Instant) -> bool {
        let bucket = match principal {
            Principal::Address(_) => &self.0.addresses,
            Principal::BrowserCredentials(_) => &self.0.browser_credentials,
            Principal::Node(_) => &self.0.nodes,
            Principal::Lease(_) => &self.0.leases,
        };
        bucket
            .lock()
            .is_ok_and(|mut bucket| bucket.allow(principal, now))
    }

    #[cfg(test)]
    pub(crate) fn exhaust_provider_quotas(&self, node: Uuid) {
        let now = Instant::now();
        for _ in 0..REQUESTS_PER_WINDOW {
            assert!(self.allow(Principal::Node(Provider::Node(node)), now));
            assert!(self.allow(Principal::Lease(Provider::Node(node)), now));
        }
    }
}
pub async fn check(State(l): State<Limits>, req: Request, next: Next) -> Response {
    // This extension is populated from the peer certificate validated by rustls.
    let provider = req.extensions().get::<crate::api::Peer>().and_then(|peer| {
        peer.provider_id().map(Provider::Node).or_else(|| {
            peer.fingerprint()
                .map(|fingerprint| Provider::Certificate(fingerprint.clone()))
        })
    });
    let principal = match provider {
        Some(provider) if req.uri().path().starts_with("/v1/node/") => {
            let route = req
                .extensions()
                .get::<MatchedPath>()
                .map(MatchedPath::as_str);
            let lease_control = match route {
                Some(crate::api::NODE_LEASES) => req.method() == Method::GET,
                Some(crate::api::NODE_HEARTBEAT | crate::api::NODE_TERMINATED) => {
                    req.method() == Method::POST
                }
                _ => false,
            };
            if lease_control {
                Principal::Lease(provider)
            } else {
                Principal::Node(provider)
            }
        }
        _ => match req.extensions().get::<ClientIp>() {
            Some(ip) => {
                let addr = ip.0.to_canonical();
                if req.method() == Method::POST
                    && matches!(
                        req.uri().path(),
                        "/console/password-session"
                            | "/console/admin/password-session"
                            | "/console/signup"
                            | "/console/invitation/accept"
                    )
                {
                    Principal::BrowserCredentials(addr)
                } else {
                    Principal::Address(addr)
                }
            }
            None => return StatusCode::TOO_MANY_REQUESTS.into_response(),
        },
    };
    if !l.allow(principal, Instant::now()) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Extension, Router,
        routing::{get, post},
    };
    use std::net::Ipv4Addr;

    fn address(number: usize) -> Principal {
        Principal::Address(Ipv4Addr::new(192, 0, 2, number as u8).into())
    }

    #[test]
    fn browser_credentials_quota_preserves_other_requests() {
        let limits = Limits::default();
        let ip = Ipv4Addr::LOCALHOST.into();
        let now = Instant::now();
        for _ in 0..BROWSER_CREDENTIALS_PER_WINDOW {
            assert!(limits.allow(Principal::BrowserCredentials(ip), now));
        }
        assert!(!limits.allow(Principal::BrowserCredentials(ip), now));
        assert!(limits.allow(Principal::Address(ip), now));
        assert!(limits.allow(Principal::BrowserCredentials(ip), now + WINDOW));
    }

    fn provider(fingerprint: &str) -> Provider {
        Provider::Certificate(fingerprint.into())
    }
    #[test]
    fn one_busy_node_cannot_starve_lease_renewals_or_another_node() {
        let limits = Limits::default();
        let now = Instant::now();
        for _ in 0..REQUESTS_PER_WINDOW {
            assert!(limits.allow(Principal::Node(provider("a")), now));
        }
        assert!(!limits.allow(Principal::Node(provider("a")), now));
        assert!(limits.allow(Principal::Lease(provider("a")), now));
        assert!(limits.allow(Principal::Node(provider("b")), now));
        assert!(limits.allow(Principal::Node(provider("a")), now + WINDOW));
    }

    #[test]
    fn full_buckets_do_not_share_admission_slots() {
        let limits = Limits::new(1, 1, 1);
        let now = Instant::now();
        assert!(limits.allow(address(1), now));
        assert!(!limits.allow(address(2), now));
        assert!(limits.allow(Principal::Node(provider("a")), now));
        assert!(!limits.allow(Principal::Node(provider("b")), now));
        assert!(limits.allow(Principal::Lease(provider("b")), now));
        assert!(!limits.allow(Principal::Lease(provider("a")), now));
        assert!(limits.allow(address(1), now));
        assert!(limits.allow(Principal::Node(provider("a")), now));
        assert!(limits.allow(Principal::Lease(provider("b")), now));
    }

    #[test]
    fn cleanup_is_bounded_and_a_renewed_window_has_one_expiry() {
        let capacity = CLEANUP_BATCH + 2;
        let mut bucket = Bucket::new(capacity);
        let now = Instant::now();
        for index in 0..capacity {
            assert!(bucket.allow(address(index), now));
        }
        assert!(!bucket.allow(address(capacity), now));
        assert_eq!(bucket.windows.len(), capacity);
        assert_eq!(bucket.expiries.len(), capacity);

        let key = address(capacity - 1);
        let renewed = now + WINDOW;
        assert!(bucket.allow(key.clone(), renewed));
        assert_eq!(bucket.windows.len(), 2);
        assert_eq!(bucket.expiries.len(), 2);
        assert!(!bucket.expiries.contains(&(renewed, key.clone())));
        assert!(bucket.expiries.contains(&(renewed + WINDOW, key.clone())));
        for _ in 1..REQUESTS_PER_WINDOW {
            assert!(bucket.allow(key.clone(), renewed));
        }
        assert_eq!(bucket.windows.len(), 1);
        assert_eq!(bucket.expiries.len(), 1);
        assert!(!bucket.allow(key.clone(), renewed));
        assert!(bucket.allow(key, renewed + WINDOW));
    }

    #[tokio::test]
    async fn matched_lease_routes_bypass_the_ordinary_node_quota() -> anyhow::Result<()> {
        use crate::api::{NODE_HEARTBEAT, NODE_LEASES, NODE_TERMINATED, Peer};

        let limits = Limits::new(1, 1, 1);
        let now = Instant::now();
        assert!(limits.allow(address(1), now));
        for _ in 0..REQUESTS_PER_WINDOW {
            assert!(limits.allow(Principal::Node(provider("worker")), now));
        }
        let reply = || async { StatusCode::NO_CONTENT };
        let router = Router::new()
            .route(NODE_LEASES, get(reply))
            .route(NODE_HEARTBEAT, post(reply))
            .route(NODE_TERMINATED, post(reply))
            .route("/v1/node/test", post(reply))
            .layer(axum::middleware::from_fn_with_state(limits, check))
            .layer(Extension(Peer::fixture("worker".into())))
            .layer(Extension(ClientIp(Ipv4Addr::LOCALHOST.into())));
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let base = format!("http://{}", listener.local_addr()?);
        let serve = tokio::spawn(async move { axum::serve(listener, router).await });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()?;
        let attempt = uuid::Uuid::new_v4();
        let heartbeat = format!("/v1/node/{attempt}/heartbeat");
        let termination = format!("/v1/node/{attempt}/terminated");
        for (method, path, status) in [
            (Method::POST, "/v1/node/test", StatusCode::TOO_MANY_REQUESTS),
            (Method::GET, &heartbeat, StatusCode::TOO_MANY_REQUESTS),
            (Method::GET, NODE_LEASES, StatusCode::NO_CONTENT),
            (Method::POST, &heartbeat, StatusCode::NO_CONTENT),
            (Method::POST, &termination, StatusCode::NO_CONTENT),
        ] {
            assert_eq!(
                client
                    .request(method, format!("{base}{path}"))
                    .send()
                    .await?
                    .status(),
                status
            );
        }
        serve.abort();
        Ok(())
    }
}
