//! Benign loopback packet checks at the transport boundary. No customer data.
use anyhow::{Result, ensure};
use compute_client::peer::Peer;
use iroh::{Endpoint, EndpointAddr, RelayMode, TransportAddr, endpoint::presets};
use std::{net::SocketAddr, time::Duration};
use tokio::{net::UdpSocket, time::timeout};

const TEST_ALPN: &[u8] = b"compute-pool/test/route";

#[tokio::test]
#[ignore = "requires loopback on Linux with POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1"]
async fn direct_sender_checks_destination_even_without_ticket_prefilter() -> Result<()> {
    let client = Peer::open(None).await?;
    let permitted = UdpSocket::bind("127.0.0.1:0").await?;
    let denied = UdpSocket::bind("127.0.0.2:0").await?;
    let remote = iroh::SecretKey::from_bytes(&[37; 32]).public();
    let target = EndpointAddr::from_parts(
        remote,
        [
            TransportAddr::Ip(denied.local_addr()?),
            TransportAddr::Ip(permitted.local_addr()?),
        ],
    );
    let ep = client.ep.clone();
    let attempt = tokio::spawn(async move { ep.connect(target, TEST_ALPN).await });
    let mut buf = [0u8; 2048];
    let bytes = timeout(Duration::from_secs(5), permitted.recv(&mut buf)).await??;
    ensure!(bytes > 0);
    timeout(Duration::from_secs(5), async {
        while client.denied_route_packets() == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    ensure!(
        timeout(Duration::from_millis(200), denied.recv(&mut buf))
            .await
            .is_err()
    );
    attempt.abort();
    client.ep.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires loopback on Linux with POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1"]
async fn authenticated_peer_path_update_obeys_packet_policy() -> Result<()> {
    let client = Peer::open(None).await?;
    // An independent endpoint using normal Iroh address updates.
    let peer = Endpoint::builder(presets::Minimal)
        .clear_address_lookup()
        .relay_mode(RelayMode::Disabled)
        .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
        .net_report_config(iroh::NetReportConfig::minimal())
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0".parse::<SocketAddr>()?)?
        .alpns(vec![TEST_ALPN.to_vec()])
        .bind()
        .await?;
    let initial = peer
        .bound_sockets()
        .into_iter()
        .find(|s| s.ip().is_loopback())
        .unwrap();
    let target = EndpointAddr::from_parts(peer.id(), [TransportAddr::Ip(initial)]);
    let exchange = async {
        let (outbound, inbound) = tokio::join!(client.ep.connect(target, TEST_ALPN), async {
            peer.accept().await.unwrap().await
        });
        let outbound = outbound?;
        let inbound = inbound?;
        ensure!(outbound.remote_id() == peer.id() && inbound.remote_id() == client.ep.id());
        let denied = UdpSocket::bind("127.0.0.2:0").await?;
        // A positive control ensures this peer actually sends probes on newly
        // announced paths. Both receivers belong to this test process.
        let permitted = UdpSocket::bind("127.0.0.1:0").await?;
        peer.add_external_addr(permitted.local_addr()?).await;
        let mut buf = [0; 2048];
        ensure!(timeout(Duration::from_secs(10), permitted.recv(&mut buf)).await?? > 0);
        let before = client.denied_route_packets();
        peer.add_external_addr(denied.local_addr()?).await;
        timeout(Duration::from_secs(12), async {
            while client.denied_route_packets() == before {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        ensure!(
            timeout(Duration::from_millis(250), denied.recv(&mut buf))
                .await
                .is_err()
        );
        let mut send = outbound.open_uni().await?;
        send.write_all(b"permitted path").await?;
        send.finish()?;
        ensure!(inbound.accept_uni().await?.read_to_end(32).await? == b"permitted path");
        Ok::<(), anyhow::Error>(())
    };
    let result = timeout(Duration::from_secs(20), exchange).await;
    tokio::join!(client.ep.close(), peer.close());
    result??;
    Ok(())
}

#[tokio::test]
#[ignore = "requires loopback with POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1"]
async fn private_candidates_stay_out_of_transport_updates() -> Result<()> {
    let client = Peer::open(None).await?;
    let denied = UdpSocket::bind("127.0.0.2:0").await?.local_addr()?;
    let permitted = UdpSocket::bind("127.0.0.1:0").await?.local_addr()?;
    client.ep.add_external_addr(denied).await;
    client.ep.add_external_addr(permitted).await;
    timeout(Duration::from_secs(5), async {
        loop {
            // Read the underlying endpoint's published candidate set, before
            // Compute Pool constructs or filters a ticket address.
            let candidates = client.ep.addr();
            if candidates.ip_addrs().any(|s| *s == permitted) {
                ensure!(!candidates.ip_addrs().any(|s| *s == denied));
                return Ok::<(), anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    client.ep.close().await;
    Ok(())
}
