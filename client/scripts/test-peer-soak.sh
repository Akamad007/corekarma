#!/bin/sh
# This is a bandwidth and disk test. Use a disposable Linux workspace.
set -eu
cd "$(dirname "$0")/.."
umask 077
unset POOL_RELAY_URL POOL_RELAY_IPS POOL_RELAY_CA POOL_PEER_ADVERTISE POOL_SOAK_CHILD POOL_SOAK_ROLE
export POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1
export POOL_PUBLIC_PEERS=deny POOL_NETWORK_SCOPE=private-lan
cargo test --locked --release -p compute-client --test peer_soak -- --ignored --exact encrypted_results --nocapture
