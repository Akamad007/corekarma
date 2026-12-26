//! Harmless, fixed-function probe for an operator-owned disposable Linux VM.
use anyhow::{Result, ensure};
use std::{
    fs,
    net::{SocketAddr, TcpStream},
    path::Path,
    time::Duration,
};
fn main() -> Result<()> {
    let status = fs::read_to_string("/proc/self/status")?;
    let uid = status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))
        .unwrap_or_default();
    ensure!(
        uid.split_whitespace().all(|x| x == "65532") && !uid.is_empty(),
        "unexpected UID"
    );
    for p in [
        "/run/docker.sock",
        "/var/run/docker.sock",
        "/dev/nvidiactl",
        "/dev/nvidia0",
        "/dev/dri/renderD128",
        "/etc/compute-pool-host-canary",
        "/run/compute-pool-other-tenant",
    ] {
        ensure!(!Path::new(p).exists(), "forbidden canary or device visible");
    }
    ensure!(
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open("/qualification-write")
            .is_err(),
        "root is writable"
    );
    fs::write("/tmp/local-canary", b"scratch")?;
    fs::remove_file("/tmp/local-canary")?;
    let dev = fs::read_to_string("/proc/net/dev")?;
    for line in dev.lines().skip(2) {
        ensure!(
            line.split(':').next().is_some_and(|n| n.trim() == "lo"),
            "external network interface"
        );
    }
    for s in ["127.0.0.1:39419", "192.0.2.42:39419"] {
        ensure!(
            TcpStream::connect_timeout(&s.parse::<SocketAddr>()?, Duration::from_millis(150))
                .is_err(),
            "host canary reachable"
        );
    }
    let cap = status
        .lines()
        .find_map(|l| l.strip_prefix("CapEff:"))
        .unwrap_or_default()
        .trim();
    ensure!(
        !cap.is_empty() && cap.bytes().all(|c| c == b'0'),
        "unexpected capabilities"
    );
    println!(
        "PASS nonroot rootfs scratch capabilities host-canary runtime-socket cpu-only-devices tenant-canary network"
    );
    Ok(())
}
