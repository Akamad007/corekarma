#!/bin/sh
# Compare or copy the client repository's canonical protocol.
set -eu
check_only=false
if [ "${1:-}" = --check ]; then
    check_only=true
    shift
fi
if [ "$#" -ne 1 ] || [ ! -f "$1/crates/compute-protocol/Cargo.toml" ]; then
    printf 'Usage: %s [--check] CLIENT_CHECKOUT\n' "$0" >&2
    exit 2
fi
client_protocol=$1/crates/compute-protocol
server_protocol=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)/vendor/compute-protocol
if [ "$check_only" = true ]; then
    exec diff -qr -x target -- "$client_protocol" "$server_protocol"
fi
mkdir -p "$server_protocol"
rsync -a --delete --exclude target/ "$client_protocol/" "$server_protocol/"
