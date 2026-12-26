#!/bin/sh
# Run in the existing disposable demo VM. Verify the installed release binaries.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
instance=${POOL_DEMO_INSTANCE:-compute-pool-p2p-demo}
port=${POOL_DEMO_PORT:-59443}
root="/var/lib/$instance"
cli=/usr/local/lib/compute-pool-test/compute-cli
export POOL_CA="/etc/$instance/ca.pem" POOL_URL="https://localhost:$port" POOL_TOKEN_FILE="$root/consumer.token" POOL_PEER_DIR="$root/consumer-peer" POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1
systemctl restart "$instance-server"
for _ in $(seq 1 20); do curl -fsS --cacert "$POOL_CA" "$POOL_URL/ready" >/dev/null 2>&1 && break; sleep 1; done
touch "$root/peer-restart-marker"
systemctl restart "$instance-helper" "$instance-agent" "$instance-consumer"
for _ in $(seq 1 30); do test "$POOL_PEER_DIR/address.json" -nt "$root/peer-restart-marker" && break; sleep 1; done
test "$POOL_PEER_DIR/address.json" -nt "$root/peer-restart-marker"
cd "$root"
# Reuse the existing input registration after restart; reupload would mask stale rendezvous metadata.
"$cli" quote job.json > release-quote.json
"$cli" submit job.json > release-submission.json
id=$(python3 -c 'import json;print(json.load(open("release-submission.json"))["job"])')
for _ in $(seq 1 40); do
 "$cli" status "$id" > release-status.json
 sha=$(python3 -c 'import json;print(json.load(open("release-status.json"))["tasks"][0]["output_sha256"] or "")')
 if [ -n "$sha" ]; then
  "$cli" get "$sha" "release-$id.json" >/dev/null
  "$cli" status "$id" > release-status.json
  python3 - "$id" <<'PY'
import json,sys
status=json.load(open('release-status.json'))
result=json.load(open('release-'+sys.argv[1]+'.json'))
assert status['tasks'][0]['state']=='accepted'
assert (result['bytes'],result['words'],result['lines'])==(17,3,2)
print(json.dumps(dict(job=status,result=result,quote=json.load(open('release-quote.json')))))
PY
  exit 0
 fi
 sleep 2
done
cat release-status.json
exit 1
