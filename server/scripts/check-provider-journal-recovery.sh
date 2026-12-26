#!/bin/sh
# After the native paid CPU demo, model an interrupted legacy journal write and restart.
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
export POOL_URL="https://localhost:$port"
export POOL_CA="/etc/$instance/ca.pem"
export POOL_TOKEN_FILE="$PWD/consumer.token"
export POOL_PEER_DIR="$PWD/consumer-peer"
export POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1 POOL_PEER_BIND=127.0.0.1:0

attempt=$(python3 -c 'import json,uuid; print(uuid.UUID(json.load(open("first-accepted-trace.json"))["summary"]["attempt"]))')
for second in $(seq 1 90); do
  [ ! -e "attempts/$attempt" ] && break
  sleep 1
done
test ! -e "attempts/$attempt"
systemctl stop "$instance-agent" "$instance-helper"
python3 - "$identity" "$attempt" <<'PY'
import hashlib, json, pathlib, shutil, sys

identity = pathlib.Path(sys.argv[1])
attempt = sys.argv[2]
trace = json.loads(pathlib.Path("first-accepted-trace.json").read_text())
assert trace["summary"]["status"] == "accepted"
assert trace["summary"]["hold"] == "settled"
dispatch = next(row["evidence"]["authorization"] for row in trace["evidence"] if row["kind"] == "dispatch")
proof = next(row["evidence"] for row in trace["evidence"] if row["kind"] == "execution")
manifest = json.loads(dispatch["payload"])
receipt = json.loads(proof["payload"])["finish"]
assert attempt == manifest["attempt"] == receipt["attempt"]
sha = receipt["output_sha256"]
assert len(sha) == 64 and all(char in "0123456789abcdef" for char in sha)
source = identity / "peer" / "blobs" / f"result-{manifest['tenant']}-{sha}"
assert hashlib.sha256(source.read_bytes()).hexdigest() == sha
journal = pathlib.Path("attempts") / attempt
journal.mkdir(mode=0o700)
(journal / "manifest").write_text(dispatch["payload"])
(journal / "terminated").write_text("confirmed")
shutil.copy2(source, journal / "output")
(journal / "execution-proof").write_text(json.dumps(proof))
(journal / "finish").write_text("{")
PY

helper="$instance-journal-helper"
agent="$instance-journal-agent"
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
"$bin/compute-cli" trace "$attempt" >journal-recovery-trace.json
"$bin/compute-cli" balances >journal-recovery-balances.json
POOL_TOKEN_FILE="$PWD/provider-statement.token" "$bin/compute-cli" balances >journal-recovery-provider-balances.json
python3 - <<'PY'
import json, pathlib

def read(name):
    return json.loads(pathlib.Path(name).read_text())

before = read("first-accepted-trace.json")
after = read("journal-recovery-trace.json")
for key in ("attempt", "status", "charge", "hold"):
    assert before["summary"][key] == after["summary"][key]
for kind in ("execution", "cpu-settlement"):
    select = lambda page: [row["evidence"] for row in page["evidence"] if row["kind"] == kind]
    assert len(select(before)) == 1
    assert select(before) == select(after)
assert read("balances.json") == read("journal-recovery-balances.json")
assert read("provider-balances.json") == read("journal-recovery-provider-balances.json")
PY
printf '%s\n' 'Provider recovered the torn journal and removed it. The accepted receipt and both balances stayed intact.'
