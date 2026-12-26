//! Used only by scripts/check-peer-topology.sh inside an isolated network namespace.
use anyhow::{Result, ensure};
use compute_client::peer::Peer;
use iroh::{EndpointAddr, SecretKey, TransportAddr};
use std::{fs, path::Path, process::Command, time::Duration};
use tokio::{
    net::UdpSocket,
    time::{sleep, timeout},
};

#[tokio::main]
async fn main() -> Result<()> {
    ensure!(
        cfg!(target_os = "linux")
            && std::env::var("COMPUTE_POOL_DISPOSABLE").as_deref() == Ok("yes")
    );
    ensure!(fs::read_link("/proc/self/ns/net")? != fs::read_link("/proc/1/ns/net")?);
    ensure!(
        fs::read_dir("/sys/class/net")?.count() == 1 && Path::new("/sys/class/net/lo").exists()
    );
    let expect_delivery = std::env::args().nth(1).as_deref() == Some("pinned");
    let peer = Peer::open(None).await?;
    let control = UdpSocket::bind("127.0.0.1:0").await?;
    let endpoint = peer.ep.clone();
    let id = SecretKey::from_bytes(&[3; 32]).public();
    let initial_target = EndpointAddr::from_parts(id, [TransportAddr::Ip(control.local_addr()?)]);
    let initial =
        tokio::spawn(async move { endpoint.connect(initial_target, b"local-test").await });
    let mut packet = [0u8; 2048];
    ensure!(timeout(Duration::from_secs(10), control.recv(&mut packet)).await?? > 0);
    initial.abort();

    // There is no external NIC in this namespace. These global-unicast-format
    // addresses exist only inside it. The peer is already running at this point.
    ensure!(
        Command::new("ip")
            .args(["addr", "add", "11.207.42.1/24", "dev", "lo"])
            .status()?
            .success()
    );
    ensure!(
        Command::new("ip")
            .args(["route", "add", "local", "11.207.42.9/32", "dev", "lo"])
            .status()?
            .success()
    );
    // Wait for proof this endpoint observed the interface update. The selected
    // sink is a different host address inside the newly added prefix.
    timeout(Duration::from_secs(30), async {
        while !peer
            .ep
            .addr()
            .ip_addrs()
            .any(|a| a.ip().to_string() == "11.207.42.1")
        {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;
    let sink = UdpSocket::bind("11.207.42.9:0").await?;
    let endpoint = peer.ep.clone();
    let target = EndpointAddr::from_parts(
        SecretKey::from_bytes(&[4; 32]).public(),
        [TransportAddr::Ip(sink.local_addr()?)],
    );
    let before = peer.denied_route_packets();
    let attempt = tokio::spawn(async move { endpoint.connect(target, b"local-test").await });
    if expect_delivery {
        ensure!(timeout(Duration::from_secs(8), sink.recv(&mut packet)).await?? > 0);
        println!("Explicitly pinned on-link receiver observed a QUIC datagram");
    } else {
        timeout(Duration::from_secs(8), async {
            while peer.denied_route_packets() == before {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        ensure!(
            timeout(Duration::from_millis(300), sink.recv(&mut packet))
                .await
                .is_err()
        );
        println!("Newly attached public-format subnet blocked, receiver observed zero datagrams");
    }
    attempt.abort();
    peer.ep.close().await;
    Ok(())
}
