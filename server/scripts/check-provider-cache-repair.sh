#!/bin/sh
# Fault injection after the native paid CPU demo, only in a disposable guest.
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

attempt=$(python3 -c 'import json,uuid; print(uuid.UUID(json.load(open("first-accepted-trace.json"))["summary"]["attempt"]))')
for second in $(seq 1 90); do
  [ ! -e "attempts/$attempt" ] && break
  sleep 1
done
test ! -e "attempts/$attempt"
systemctl stop "$instance-agent" "$instance-helper"
sha=$(python3 - "$identity" "$attempt" <<'PY'
import hashlib, json, os, pathlib, shutil, sys, uuid

trace = json.loads(pathlib.Path("first-accepted-trace.json").read_text())
assert trace["summary"]["status"] == "accepted"
assert trace["summary"]["hold"] == "settled"
dispatch = next(row["evidence"]["authorization"] for row in trace["evidence"] if row["kind"] == "dispatch")
proof = next(row["evidence"] for row in trace["evidence"] if row["kind"] == "execution")
manifest = json.loads(dispatch["payload"])
receipt = json.loads(proof["payload"])["finish"]
assert sys.argv[2] == manifest["attempt"] == receipt["attempt"]
tenant = uuid.UUID(manifest["tenant"])
sha = receipt["output_sha256"]
assert len(sha) == 64 and all(char in "0123456789abcdef" for char in sha)
source = pathlib.Path(sys.argv[1]) / "peer" / "blobs" / f"result-{tenant}-{sha}"
data = source.read_bytes()
assert hashlib.sha256(data).hexdigest() == sha
journal = pathlib.Path("attempts") / sys.argv[2]
journal.mkdir(mode=0o700)
(journal / "manifest").write_text(dispatch["payload"])
(journal / "terminated").write_text("confirmed")
shutil.copy2(source, journal / "output")
(journal / "execution-proof").write_text(json.dumps(proof))
(journal / "finish").write_text(json.dumps(receipt))
prior = source.stat()
source.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
os.utime(source, ns=(prior.st_atime_ns, prior.st_mtime_ns - 120_000_000_000))
stat = source.stat()
pathlib.Path("damaged-cache.json").write_text(json.dumps({
    "path": str(source), "inode": stat.st_ino, "storage_ns": stat.st_mtime_ns
}))
print(sha)
PY
)

helper="$instance-cache-helper"
agent="$instance-cache-agent"
trap 'systemctl stop "$agent" "$helper" 2>/dev/null || true' EXIT
systemd-run --quiet --unit="$helper" "$bin/compute-agent" supervisor "/etc/$instance/host.json" "/run/$instance/worker.sock"
systemd-run --quiet --unit="$agent" --uid=pooldemo \
  --setenv=POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1 --setenv=POOL_PEER_BIND=127.0.0.1:0 \
  --setenv=POOL_URL="$POOL_URL" --setenv=POOL_CA="$POOL_CA" \
  "$bin/compute-agent" run "$identity" "/run/$instance/worker.sock"
for second in $(seq 1 45); do
  [ ! -e "attempts/$attempt" ] && break
  sleep 1
done
test ! -e "attempts/$attempt"
systemctl is-active --quiet "$agent"
systemctl is-active --quiet "$helper"
python3 - "$sha" <<'PY'
import hashlib, json, pathlib, sys

old = json.loads(pathlib.Path("damaged-cache.json").read_text())
source = pathlib.Path(old["path"])
assert hashlib.sha256(source.read_bytes()).hexdigest() == sys.argv[1]
stat = source.stat()
assert stat.st_mtime_ns == old["storage_ns"]
assert stat.st_ino != old["inode"]
PY
python3 - "$POOL_PEER_DIR" <<'PY'
import hashlib, json, pathlib, sys

trace = json.loads(pathlib.Path("first-accepted-trace.json").read_text())
permit = json.loads(trace["accepted_delivery"]["permit"]["payload"])
identity = [permit[key] for key in ("tenant", "attempt", "fence", "source", "result_recipient", "sha256", "bytes")]
checkpoint = hashlib.sha256(json.dumps(identity, separators=(",", ":")).encode()).hexdigest()
(pathlib.Path(sys.argv[1]) / "partial-results" / checkpoint).unlink(missing_ok=True)
PY
"$bin/compute-cli" get "$sha" cache-repaired-result.json --attempt "$attempt"
cmp cache-repaired-result.json result.json
"$bin/compute-cli" trace "$attempt" >cache-repair-trace.json
"$bin/compute-cli" verify-trace cache-repair-trace.json \
  --server "/etc/$instance/dispatch.pub" --publisher "/etc/$instance/publisher.pub" \
  --supervisor "$PWD/supervisor.pub" --consumer "$POOL_PEER_DIR/peer.pub" >cache-repair-verification.json
"$bin/compute-cli" balances >cache-repair-balances.json
POOL_TOKEN_FILE="$PWD/provider-statement.token" "$bin/compute-cli" balances >cache-repair-provider-balances.json
python3 - <<'PY'
import json, pathlib

def read(name):
    return json.loads(pathlib.Path(name).read_text())

before = read("first-accepted-trace.json")
after = read("cache-repair-trace.json")
for key in ("attempt", "status", "charge", "hold"):
    assert before["summary"][key] == after["summary"][key]
assert before["evidence"] == after["evidence"]
known = {row["id"] for row in before["transfers"]}
received = [row for row in read("cache-repair-verification.json")["result_segments_on_page"] if row["transfer"] not in known]
assert len(received) == 1
assert received[0]["resumed_bytes"] == 0
permit = json.loads(before["accepted_delivery"]["permit"]["payload"])
assert received[0]["transferred_bytes"] == permit["bytes"]
assert received[0]["suffix_sha256"] == permit["sha256"]
assert read("balances.json") == read("cache-repair-balances.json")
assert read("provider-balances.json") == read("cache-repair-provider-balances.json")
PY
printf '%s\n' 'Recovered the verified cache via atomic replacement, preserved its storage time, and downloaded identical output without charging again.'
