#!/bin/sh
# Run only in a disposable Linux guest with the reviewed runsc profile and meter probe.
set -eu
test "$(id -u)" = 0
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
image=$1
policy_file=$2
fixture=$3
. "$(dirname "$0")/qualification-engine.sh"
require_probe_image "$image" cpu-meter-probe
state=$(mktemp -d /var/lib/compute-pool-restart.XXXXXX)
attempt=$(cat /proc/sys/kernel/random/uuid)
other=$(cat /proc/sys/kernel/random/uuid)
outsider=cp-$attempt-$other
owner=$(cat /proc/sys/kernel/random/uuid)
helper=cp-helper-test-$attempt
agent=/usr/local/lib/compute-pool-test/compute-agent
dir=$state/attempts/$attempt
install -d -m0700 "$dir"
printf %s "$owner" >"$dir/container-owner"
install -m600 "$policy_file" "$state/policy"
"/usr/local/lib/compute-pool-test/compute-cli" publisher-keygen "$state/dispatch.key" "$state/dispatch.pub" >/dev/null
install -m600 "$fixture/publisher.pub" "$state/publisher.pub"
"$agent" supervisor-key "$state" > "$state/supervisor.pub"
python3 - "$state" "$attempt" "$fixture/trace.json" <<'PY'
import json,pathlib,sys
p=pathlib.Path(sys.argv[1])
qualified=json.loads(pathlib.Path('/etc/compute-pool/cpu-qualification.json').read_text())
trace=json.loads(pathlib.Path(sys.argv[3]).read_text())
manifest=json.loads(next(r['evidence']['authorization']['payload'] for r in trace['evidence'] if r['kind']=='dispatch'))
manifest['attempt']=sys.argv[2]
manifest['node']=sys.argv[2]
(p/'attempts'/sys.argv[2]/'manifest').write_text(json.dumps(manifest))
(p/'host.json').write_text(json.dumps(dict(node=sys.argv[2],network_uid=0,runtime_sha256=qualified['runtime'],sidecar_hashes=qualified['sidecars'],policy=str(p/'policy'),dispatch_public=str(p/'dispatch.pub'),publisher_public=str(p/'publisher.pub'),state=str(p))))
PY
probe() {
    local_docker run --pull never -d --cgroup-parent="/$1" --name "$1" --label "org.compute-pool.attempt=$2" --label "org.compute-pool.node=$attempt" --label "org.compute-pool.owner=$3" --runtime compute-pool-cpu --user 65532:65532 --cap-drop ALL --security-opt no-new-privileges:true --security-opt apparmor=docker-default --network none --ipc none --read-only --memory 256m --memory-swap 256m --cpus 1 --pids-limit 128 "$image" watchdog >/dev/null
}
record_group() {
python3 - "$1" "/sys/fs/cgroup/$2" <<'PYCODE'
import json,pathlib,sys
journal,group=map(pathlib.Path,sys.argv[1:])
stat=group.stat()
(journal/'cgroup-identity.json').write_text(json.dumps(dict(boot=pathlib.Path('/proc/sys/kernel/random/boot_id').read_text().strip(),device=stat.st_dev,inode=stat.st_ino)))
PYCODE
}
local_id=$(cat /proc/sys/kernel/random/uuid)
local_name=cp-$attempt-$local_id
cleanup() {
    systemctl stop "$helper" 2>/dev/null || true
    local_docker rm -f "$outsider" "cp-$attempt-$attempt" "$local_name" >/dev/null 2>&1 || true
}
trap cleanup EXIT
# Match the durable state at helper startup after the executor has been interrupted.
probe "cp-$attempt-$attempt" "$attempt" "$owner"
record_group "$dir" "cp-$attempt-$attempt"
probe "$outsider" "$other" "$(cat /proc/sys/kernel/random/uuid)"
stage="$state/journal-staging-$(cat /proc/sys/kernel/random/uuid)"
unrelated="$state/journal-staging-operator-notes"
mkdir -m700 "$stage" "$unrelated"

systemd-run --quiet --collect --unit="$helper" "$agent" supervisor "$state/host.json" "$state/ipc.sock"
for n in $(seq 1 60); do test -f "$dir/terminated" && break; sleep 1; done
test ! -e "$stage"
test -d "$unrelated"
test -f "$dir/terminated"
test ! -d "/sys/fs/cgroup/cp-$attempt-$attempt"
systemctl is-active --quiet "$helper"
if local_docker inspect "cp-$attempt-$attempt" >/dev/null 2>&1; then exit 1; fi
"/usr/local/lib/compute-pool-test/check-stop" "$state" "$dir/manifest" "$other"
# A copied name and public node/attempt labels do not establish ownership.
different=$(mktemp -d /var/lib/compute-pool-owner-check.XXXXXX)
install -d -m0700 "$different/attempts/$other"
cat /proc/sys/kernel/random/uuid >"$different/attempts/$other/container-owner"
if "$agent" expire "$different" "$attempt" "$other" >"$different/denial" 2>&1; then exit 1; fi
grep -Fq 'refusing unrelated container' "$different/denial"
systemctl stop "$helper"

# With the helper and coordinator offline, control only the journaled probe.
local_dir="$state/attempts/$local_id"
install -d -m0700 "$local_dir"
local_owner=$(cat /proc/sys/kernel/random/uuid)
printf %s "$local_owner" >"$local_dir/container-owner"
python3 - "$dir/manifest" "$local_dir" <<'PY'
import json, pathlib, sys
dest = pathlib.Path(sys.argv[2])
manifest = json.loads(pathlib.Path(sys.argv[1]).read_bytes())
manifest["attempt"] = dest.name
(dest / "manifest").write_text(json.dumps(manifest))
PY
probe "$local_name" "$local_id" "$local_owner"
record_group "$local_dir" "$local_name"
"$agent" pause-new "$state"
test "$(head -n 1 "$state/PAUSE")" = pause
test ! -e "$state/STOP"
"$agent" drain "$state"
test "$(head -n 1 "$state/PAUSE")" = drain
"$agent" resume "$state"
test ! -e "$state/PAUSE"
test "$(local_docker inspect --format '{{.State.Running}}' "$local_name")" = true
"$agent" stop "$state"
test -f "$state/STOP"
test ! -e "$local_dir/terminated"
if local_docker inspect "$local_name" >/dev/null 2>&1; then exit 1; fi
if "$agent" resume "$state" >"$state/blocked" 2>&1; then exit 1; fi
grep -Fq 'termination not confirmed' "$state/blocked"
test -f "$state/STOP"
test "$(local_docker inspect --format '{{.State.Running}}' "$outsider")" = true
helper=cp-helper-resume-$attempt
systemd-run --quiet --collect --unit="$helper" "$agent" supervisor "$state/host.json" "$state/ipc.sock"
for n in $(seq 1 30); do
  test ! -f "$local_dir/terminated" || break
  sleep 1
done
test -f "$local_dir/terminated"
test ! -d "/sys/fs/cgroup/$local_name"
"$agent" resume "$state"
test ! -e "$state/STOP"
echo 'PASS native pause and drain preserved work, stop interrupted only the owned probe, resume waited for supervisor reconciliation'
for n in $(seq 1 30); do
  if "/usr/local/lib/compute-pool-test/check-stop" "$state" "$dir/manifest" "$other" >/dev/null 2>&1; then break; fi
  sleep 1
done
"/usr/local/lib/compute-pool-test/check-stop" "$state" "$dir/manifest" "$other"
test "$(local_docker inspect --format '{{.State.Running}}' "$outsider")" = true
echo 'PASS restarted helper reconciled its journaled container and preserved an independent live sandbox through signed prelaunch cancellation and replay'
