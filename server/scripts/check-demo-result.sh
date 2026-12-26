#!/bin/sh
# In the disposable Linux VM. Accepts a submission receipt file and a new destination.
set -eu
root=/var/lib/compute-pool-p2p-demo
cd "$root"
export POOL_CA=/etc/compute-pool-p2p-demo/ca.pem POOL_URL=https://localhost:59443 POOL_TOKEN_FILE="$root/consumer.token"
export POOL_PEER_DIR="$root/consumer-peer" POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1
cli=/usr/local/lib/compute-pool-test/compute-cli
id=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["job"])' "$1")
"$cli" status "$id" > "$2.status"
sha=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["tasks"][0]["output_sha256"] or "")' "$2.status")
cat "$2.status"
test -n "$sha"
"$cli" get "$sha" "$2"
cat "$2"
