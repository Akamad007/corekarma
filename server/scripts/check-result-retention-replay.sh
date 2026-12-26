#!/bin/sh
# After the paid CPU demo, replay the real provider proof over node mTLS.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
test "$(id -u)" = 0
instance=${POOL_DEMO_INSTANCE:?disposable instance required}
case "$instance" in ''|*[!a-z0-9-]*) exit 2;; esac
port=${POOL_DEMO_PORT:-59443}
bin=/usr/local/lib/compute-pool-test/compute-cli
identity="/var/lib/$instance-peer/identity"
cert="$identity/node.pem"
key="$identity/node.key"
if [ -f "$identity/identity.pem" ]; then
  cert="$identity/identity.pem"
  key="$cert"
fi
cd "/var/lib/$instance"
umask 077
export POOL_URL="https://localhost:$port" POOL_CA="/etc/$instance/ca.pem"
export POOL_TOKEN_FILE="$PWD/consumer.token" POOL_PEER_DIR="$PWD/consumer-peer"
export POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1 POOL_PEER_BIND=127.0.0.1:0

python3 - <<'PY'
import json, pathlib, time, uuid

trace = json.loads(pathlib.Path("first-accepted-trace.json").read_text())
assert trace["summary"]["status"] == "accepted"
proof = next(row["evidence"] for row in trace["evidence"] if row["kind"] == "execution")
receipt = json.loads(proof["payload"])["finish"]
assert trace["summary"]["attempt"] == receipt["attempt"]
data = {"attempt": str(uuid.UUID(receipt["attempt"])), "job": str(uuid.UUID(trace["summary"]["job"])), "sha": receipt["output_sha256"]}
now = time.time_ns() // 1_000_000
data.update({key: now - age * 3_600_000 for key, age in (("older", 60), ("expired", 73), ("newer", 1))})
pathlib.Path("retention-replay-proof.json").write_text(json.dumps(proof))
pathlib.Path("retention-replay-fixture.json").write_text(json.dumps(data))
PY

field() {
  python3 -c 'import json,sys; print(json.load(open("retention-replay-fixture.json"))[sys.argv[1]])' "$1"
}
attempt=$(field attempt)
job=$(field job)
sha=$(field sha)
replay() {
  curl --max-time 5 --fail --silent --show-error --cacert "$POOL_CA" \
    --cert "$cert" --key "$key" \
    --header 'content-type: application/json' --header "x-compute-result-stored-at-ms: $(field "$1")" \
    --data-binary @retention-replay-proof.json "$POOL_URL/v1/node/finish"
}

test "$(replay older)" = '{"accepted":true,"available":true}'
"$bin" trace "$attempt" >retention-replay-shorter.json
test "$(replay newer)" = '{"accepted":true,"available":true}'
"$bin" trace "$attempt" >retention-replay-newer.json
test "$(replay expired)" = '{"accepted":true,"available":false}'
test "$(replay newer)" = '{"accepted":true,"available":false}'
"$bin" trace "$attempt" >retention-replay-closed.json
"$bin" status "$job" >retention-replay-status.json
if "$bin" get "$sha" retention-replay-output --attempt "$attempt" >retention-replay-get.log 2>&1; then
  echo 'Closed pickup unexpectedly returned an output' >&2
  exit 1
fi
grep -Fq "422 Unprocessable Entity for /v1/results/$sha/ticket" retention-replay-get.log
test ! -e retention-replay-output
"$bin" balances >retention-replay-balances.json
POOL_TOKEN_FILE="$PWD/provider-statement.token" "$bin" balances >retention-replay-provider-balances.json

python3 - <<'PY'
import datetime, json, pathlib

def read(name):
    return json.loads(pathlib.Path(name).read_text())

fixture = read("retention-replay-fixture.json")
before = read("first-accepted-trace.json")
shorter = read("retention-replay-shorter.json")
newer = read("retention-replay-newer.json")
closed = read("retention-replay-closed.json")
for page in (shorter, newer, closed):
    for key in ("attempt", "status", "charge", "hold"):
        assert before["summary"][key] == page["summary"][key]
    assert before["evidence"] == page["evidence"]

def millis(page, key):
    return round(datetime.datetime.fromisoformat(page["summary"][key]).timestamp() * 1000)

assert millis(shorter, "delivery_deadline") < millis(before, "delivery_deadline")
assert millis(shorter, "provider_storage_started_at") == fixture["older"]
assert millis(newer, "delivery_deadline") == millis(shorter, "delivery_deadline")
assert millis(closed, "provider_storage_started_at") == fixture["expired"]
assert millis(closed, "delivery_deadline") == fixture["expired"] + 72 * 3_600_000
task, = read("retention-replay-status.json")["tasks"]
assert task["attempt"] == fixture["attempt"] and task["state"] == "accepted" and task["can_download"] is False
assert read("balances.json") == read("retention-replay-balances.json")
assert read("provider-balances.json") == read("retention-replay-provider-balances.json")
PY
printf '%s\n' 'Authenticated replay shortened pickup, later reports could not reopen it, and both balances stayed intact.'
