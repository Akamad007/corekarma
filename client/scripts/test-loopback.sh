#!/bin/sh
# Only run the named loopback suites. Other ignored tests need a disposable host.
set -eu
cd "$(dirname "$0")/.."
unset POOL_RELAY_URL POOL_RELAY_IPS POOL_RELAY_CA POOL_PEER_ADVERTISE
export POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1
export POOL_PUBLIC_PEERS=deny POOL_NETWORK_SCOPE=private-lan

cargo test --locked -p compute-client --lib -- --ignored peer::deadline_tests:: result_archive::tests::verified_media_delivery
cargo test --locked -p compute-client --test peer_routes --test peer_transfer -- --ignored

# Private LAN policy rejects all relays. Only this test pins a fake relay to
# a loopback listener and checks that the second listener receives nothing.
POOL_NETWORK_SCOPE=operator-routes cargo test --locked -p compute-client --lib -- \
  --ignored --exact peer::route_tests::only_configured_relay_can_receive_tcp
