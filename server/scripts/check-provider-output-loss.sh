#!/bin/sh
# Recover two accepted CPU attempts with missing journal outputs in a disposable guest.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
test "$(id -u)" = 0
instance=${POOL_DEMO_INSTANCE:?disposable instance required}
case "$instance" in ''|*[!a-z0-9-]*) exit 2;; esac
port=${POOL_DEMO_PORT:-59443}
bin=/usr/local/lib/compute-pool-test
identity="/var/lib/$instance-peer/identity"
cd "/var/lib/$instance"
umask 077
export POOL_URL="https://localhost:$port" POOL_CA="/etc/$instance/ca.pem"
export POOL_TOKEN_FILE="$PWD/consumer.token" POOL_PEER_DIR="$PWD/consumer-peer"
export POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1 POOL_PEER_BIND=127.0.0.1:0

attempt_id() {
  python3 -c 'import json,sys,uuid; print(uuid.UUID(json.load(open(sys.argv[1]))["summary"]["attempt"]))' "$1"
}
cached=$(attempt_id first-accepted-trace.json)
lost=$(attempt_id accepted-trace.json)
test "$cached" != "$lost"
for second in $(seq 1 90); do
  if [ ! -e "attempts/$cached" ] && [ ! -e "attempts/$lost" ]; then break; fi
  sleep 1
done
test ! -e "attempts/$cached"
test ! -e "attempts/$lost"
systemctl stop "$instance-agent" "$instance-helper"
python3 - "$identity" <<'PY'
import hashlib, json, pathlib, sys, uuid

for label, remove_cache in (("first-accepted", False), ("accepted", True)):
    trace = json.loads(pathlib.Path(f"{label}-trace.json").read_text())
    assert trace["summary"]["status"] == "accepted"
    assert trace["summary"]["hold"] == "settled"
    dispatch = next(row["evidence"]["authorization"] for row in trace["evidence"] if row["kind"] == "dispatch")
    proof = next(row["evidence"] for row in trace["evidence"] if row["kind"] == "execution")
    manifest = json.loads(dispatch["payload"])
    receipt = json.loads(proof["payload"])["finish"]
    attempt = uuid.UUID(manifest["attempt"])
    tenant = uuid.UUID(manifest["tenant"])
    assert str(attempt) == trace["summary"]["attempt"] == receipt["attempt"]
    sha = receipt["output_sha256"]
    assert len(sha) == 64 and all(char in "0123456789abcdef" for char in sha)
    source = pathlib.Path(sys.argv[1]) / "peer" / "blobs" / f"result-{tenant}-{sha}"
    assert hashlib.sha256(source.read_bytes()).hexdigest() == sha
    journal = pathlib.Path("attempts") / str(attempt)
    journal.mkdir(mode=0o700)
    (journal / "manifest").write_text(dispatch["payload"])
    (journal / "execution-proof").write_text(json.dumps(proof))
    (journal / "finish").write_text(json.dumps(receipt))
    (journal / "terminated").write_text("confirmed")
    if remove_cache:
        source.unlink()
PY

helper="$instance-loss-helper"
agent="$instance-loss-agent"
trap 'systemctl stop "$agent" "$helper" 2>/dev/null || true' EXIT
systemd-run --quiet --unit="$helper" "$bin/compute-agent" supervisor "/etc/$instance/host.json" "/run/$instance/worker.sock"
systemd-run --quiet --unit="$agent" --uid=pooldemo \
  --setenv=POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1 --setenv=POOL_PEER_BIND=127.0.0.1:0 \
  --setenv=POOL_URL="$POOL_URL" --setenv=POOL_CA="$POOL_CA" \
  "$bin/compute-agent" run "$identity" "/run/$instance/worker.sock"
for second in $(seq 1 45); do
  if [ ! -e "attempts/$cached" ] && [ ! -e "attempts/$lost" ]; then break; fi
  sleep 1
done
test ! -e "attempts/$cached"
test ! -e "attempts/$lost"
systemctl is-active --quiet "$agent"
systemctl is-active --quiet "$helper"

"$bin/compute-cli" trace "$cached" >output-cache-recovery-trace.json
"$bin/compute-cli" trace "$lost" >output-loss-trace.json
for label in output-cache-recovery output-loss; do
  "$bin/compute-cli" verify-trace "$label-trace.json" \
    --server "/etc/$instance/dispatch.pub" --publisher "/etc/$instance/publisher.pub" \
    --supervisor "$PWD/supervisor.pub" --consumer "$POOL_PEER_DIR/peer.pub" >"$label-verification.json"
done
python3 - <<'PY'
import json, pathlib

trace = json.loads(pathlib.Path("output-loss-trace.json").read_text())
proof = next(event["details"]["proof"] for event in trace["events"] if event["kind"] == "result.copy_lost")
signature = proof["signature"]
proof["signature"] = ("0" if signature[0] != "0" else "1") + signature[1:]
pathlib.Path("output-loss-tampered-trace.json").write_text(json.dumps(trace))
PY
if "$bin/compute-cli" verify-trace output-loss-tampered-trace.json \
  --server "/etc/$instance/dispatch.pub" --publisher "/etc/$instance/publisher.pub" \
  --supervisor "$PWD/supervisor.pub" --consumer "$POOL_PEER_DIR/peer.pub" >/dev/null 2>&1; then
  echo 'Altered loss signature was accepted' >&2
  exit 1
fi
"$bin/compute-cli" balances >output-loss-balances.json
POOL_TOKEN_FILE="$PWD/provider-statement.token" "$bin/compute-cli" balances >output-loss-provider-balances.json
python3 - <<'PY'
import datetime, json, pathlib

def read(name):
    return json.loads(pathlib.Path(name).read_text())

for before_label, after_label, lost in (("first-accepted", "output-cache-recovery", False), ("accepted", "output-loss", True)):
    before = read(f"{before_label}-trace.json")
    after = read(f"{after_label}-trace.json")
    for key in ("attempt", "status", "charge", "hold"):
        assert before["summary"][key] == after["summary"][key]
    assert before["evidence"] == after["evidence"]
    assert read(f"{after_label}-verification.json")["supervisor_reported_result_loss"] == lost
    deadline = datetime.datetime.fromisoformat(after["summary"]["delivery_deadline"])
    now = datetime.datetime.fromisoformat(after["summary"]["coordinator_time"])
    assert (deadline <= now) == lost
assert read("balances.json") == read("output-loss-balances.json")
assert read("provider-balances.json") == read("output-loss-provider-balances.json")
PY
printf '%s\n' 'A verified cached copy survived recovery. A lost copy closed pickup through signed evidence. Both settlements stayed intact.'
