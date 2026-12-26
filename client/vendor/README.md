# Iroh transport patch

The client uses the BSD-3-Clause Iroh 1.5.0 registry release. The upstream crate SHA-256 is `40ac5d8330439176254581b6db4bc6f1d947d7cc741fda4e04b96d758addf1db`. The local Cargo patch adds a send policy for UDP and relays, filters advertised NAT candidates, and passes observed interface prefixes to the application. A library address publication filter alone cannot govern packets on learned paths. The policy itself lives in the client crate.

To review or upgrade, compare the small patch with the upstream send paths, including QUIC, Initial fanout, hole punching, relay queuing, and infrastructure probes. Run the vendor comparison, loopback integration tests and the disposable network namespace test on Linux. Keep the upstream license with redistributions. Audit the upstream version separately when checking advisories, since Cargo records the local package as a path dependency.

```sh
curl -fsSL --proto '=https' https://static.crates.io/crates/iroh/iroh-1.5.0.crate -o /tmp/iroh-1.5.0.crate
python3 scripts/verify-iroh-vendor.py /tmp/iroh-1.5.0.crate
```

The verifier checks the registry checksum before comparing files. It never extracts the input archive.

## Reproduce the packet evidence

Run the client workspace on Linux with `POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1 cargo test --locked --workspace -- --include-ignored`. The route-change test opens a real authenticated connection, announces another permitted local receiver, and then announces a denied local receiver.

For topology qualification, build the example with `cargo build --locked --example check-peer-topology`. On a disposable Linux host with iproute2 and util-linux, run `sudo env COMPUTE_POOL_DISPOSABLE=yes sh scripts/check-peer-topology.sh "$PWD/target/debug/examples/check-peer-topology"`. Each case uses a fresh network namespace containing only loopback.

The TLS relay check uses the official `iroh-relay` 1.5.0 binary built with the upstream `server` feature and the client integration-test executable printed by `cargo test --locked --test peer_transfer --no-run`. Pass their absolute paths to the command below on a disposable Linux host. The fixture creates a one-day CA, checks the certificate hostname and removes its temporary private keys when it exits. A fresh namespace confines all traffic to that host.

```sh
sudo env COMPUTE_POOL_DISPOSABLE=yes unshare --net --mount --propagation private \
  sh -eu -c 'mount -t sysfs sysfs /sys; ip link set lo up; exec sh scripts/check-peer-relay.sh "$1" "$2"' \
  check /absolute/path/to/iroh-relay /absolute/path/to/peer_transfer-test-binary
```
