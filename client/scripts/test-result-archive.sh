#!/bin/sh
# Opt-in Linux CPU, storage and loopback test. Use a private disposable checkout.
set -eu
cd "$(dirname "$0")/.."
umask 077
unset POOL_RELAY_URL POOL_RELAY_IPS POOL_RELAY_CA POOL_PEER_ADVERTISE
export POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1
export POOL_NETWORK_SCOPE=private-lan POOL_PUBLIC_PEERS=deny
python3 -I -B - <<'PY'
import shutil
import sys
import tempfile

if sys.version_info < (3, 11):
    sys.exit("The independent tar verifier needs Python 3.11 or later.")
if shutil.disk_usage(tempfile.gettempdir()).free < 3 * 2**30:
    sys.exit("Set TMPDIR to a private test directory with 3 GiB free.")
PY
cargo test --locked --release -p compute-client --lib result_archive -- \
    --include-ignored --test-threads=1 --nocapture
