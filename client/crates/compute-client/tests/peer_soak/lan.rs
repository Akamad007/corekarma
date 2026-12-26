//! Test control frames only. Keep stdout connected to the paired test through
//! authenticated pipes. Never log frames. The data path remains peer QUIC.
use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    env,
    io::{self, BufRead, Read, Write},
    net::Ipv4Addr,
};

const MODE: &str = "POOL_SOAK_ROLE";
const FRAME: u64 = 16 * 1024;

pub fn enabled() -> bool {
    env::var_os(MODE).is_some()
}
pub fn receiving() -> bool {
    env::var(MODE).as_deref() == Ok("receiver")
}

pub fn relay() -> bool {
    enabled() && env::var("POOL_SOAK_RELAY").as_deref() == Ok("loopback")
}

pub fn check() -> Result<()> {
    ensure!(matches!(
        env::var(MODE).as_deref(),
        Ok("sender" | "receiver")
    ));
    let bind: std::net::SocketAddrV4 = env::var("POOL_PEER_BIND")?.parse()?;
    let pins = env::var("POOL_ALLOWED_PRIVATE_PEERS")?;
    ensure!(env::var("POOL_PUBLIC_PEERS")? == "deny");
    if relay() {
        // The fixture only allows a local TLS endpoint. Never accept direct
        // candidates or fall back to a public relay if the tunnel goes away.
        ensure!(env::var("POOL_NETWORK_SCOPE")? == "operator-routes");
        ensure!(bind.to_string() == "127.0.0.1:0" && pins.is_empty());
        ensure!(env::var("POOL_RELAY_URL")? == "https://pool-relay.invalid:19182");
        ensure!(env::var("POOL_RELAY_IPS")? == "127.0.0.1");
        ensure!(std::path::Path::new(&env::var("POOL_RELAY_CA")?).is_absolute());
        return Ok(());
    }
    ensure!(env::var_os("POOL_SOAK_RELAY").is_none());
    let ips = pins
        .split(',')
        .map(str::parse::<Ipv4Addr>)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        bind.port() == if receiving() { 0 } else { 49152 }
            && ips.len() == 2
            && ips[0] == *bind.ip()
            && ips[0] != ips[1]
            && ips.iter().all(Ipv4Addr::is_private)
    );
    Ok(())
}

pub fn send(name: &str, record: &impl Serialize) -> Result<()> {
    let frame = serde_json::to_string(&(name, record))?;
    ensure!(frame.len() + 1 < FRAME as usize);
    let mut out = io::stdout().lock();
    writeln!(out, "\nPOOL_FRAME {frame}")?;
    out.flush()?;
    Ok(())
}

pub async fn receive<T: DeserializeOwned>(name: &str) -> Result<T> {
    // The paired launcher also puts an absolute deadline on both processes.
    let frame = tokio::task::spawn_blocking(|| -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        io::stdin().lock().take(FRAME).read_until(b'\n', &mut buf)?;
        ensure!(buf.ends_with(b"\n") && buf.len() < FRAME as usize);
        Ok(buf)
    })
    .await??;
    let (label, record): (String, T) = serde_json::from_slice(&frame)?;
    ensure!(label == name, "unexpected transfer phase");
    Ok(record)
}
