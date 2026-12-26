#!/bin/sh
# The submitting process exits. A systemd service must enforce the local lease.
set -eu
test "$(id -u)" = 0
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
image=$1
. "$(dirname "$0")/qualification-engine.sh"
require_probe_image "$image" cpu-meter-probe
agent=${POOL_TEST_AGENT:-/usr/local/lib/compute-pool-test/compute-agent}
state=$(mktemp -d /var/lib/compute-pool-guard-test.XXXXXX)
attempt=$(cat /proc/sys/kernel/random/uuid)
node=$(cat /proc/sys/kernel/random/uuid)
dir=$state/attempts/$attempt
install -d -m 0700 "$dir"
owner=$(cat /proc/sys/kernel/random/uuid)
printf %s "$owner" >"$dir/container-owner"
python3 - "$dir/lease.json" <<'PY'
import json,pathlib,sys,time
boot=pathlib.Path('/proc/sys/kernel/random/boot_id').read_text().strip()
uptime=int(float(pathlib.Path('/proc/uptime').read_text().split()[0])*1000)
pathlib.Path(sys.argv[1]).write_text(json.dumps(dict(boot=boot,until_ms=time.time_ns()//1000000+120000,uptime_deadline_ms=uptime+120000)))
PY
local_docker run --pull never -d --cgroup-parent="/cp-$node-$attempt" --name "cp-$node-$attempt" --label "org.compute-pool.attempt=$attempt" --label "org.compute-pool.node=$node" --label "org.compute-pool.owner=$owner" --runtime compute-pool-cpu --user 65532:65532 --cap-drop ALL --security-opt no-new-privileges:true --security-opt apparmor=docker-default --network none --ipc none --read-only --memory 256m --memory-swap 256m --cpus 1 --pids-limit 128 "$image" watchdog >/dev/null
group=/sys/fs/cgroup/cp-$node-$attempt
python3 - "$dir" "$group" <<'PYCODE'
import json,pathlib,sys
journal,group=map(pathlib.Path,sys.argv[1:])
stat=group.stat()
(journal/'cgroup-identity.json').write_text(json.dumps(dict(boot=pathlib.Path('/proc/sys/kernel/random/boot_id').read_text().strip(),device=stat.st_dev,inode=stat.st_ino)))
PYCODE
unit=test-cp-guard-$attempt
# Only the guard's mount namespace loses the engine socket.
systemd-run --quiet --collect --property=InaccessiblePaths=/run/docker.sock --unit="$unit" "$agent" guard "$state" "$node" "$attempt"
sleep 15
test "$(local_docker inspect --format '{{.State.Running}}' "cp-$node-$attempt")" = true
printf '%s\n' "Running during the reconnect grace."
sleep 107
empty_group() {
  test ! -d "$group" || grep -qx 'populated 0' "$group/cgroup.events"
}
for n in $(seq 1 15); do
  if empty_group && [ "$(local_docker inspect --format '{{.State.Running}}' "cp-$node-$attempt")" = false ]; then break; fi
  sleep 1
done
empty_group
test "$(local_docker inspect --format '{{.State.Running}}' "cp-$node-$attempt")" = false
test "$(local_docker inspect --format '{{.State.ExitCode}}' "cp-$node-$attempt")" = 137
systemctl is-active --quiet "$unit"
systemctl stop "$unit"
"$agent" expire "$state" "$node" "$attempt"
if local_docker inspect "cp-$node-$attempt" >/dev/null 2>&1; then echo 'Expired sandbox still present' >&2; exit 1; fi
if test -d "$group"; then rmdir "$group"; fi
rm -f "$dir/container-owner" "$dir/cgroup-identity.json" "$dir/lease.json"
rmdir "$dir" "$state/attempts" "$state"
echo 'Owned sandbox stopped at lease expiry with the engine socket inaccessible. Cleanup completed when engine access returned.'
