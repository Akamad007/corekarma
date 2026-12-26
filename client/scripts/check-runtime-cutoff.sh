#!/bin/sh
# Disposable CPU guest only. Exercise an ordinary fixed watchdog workload.
set -eu
test "$(id -u)" = 0
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
image=$1
. "$(dirname "$0")/qualification-engine.sh"
require_probe_image "$image" cpu-meter-probe
agent=${POOL_TEST_AGENT:-/usr/local/lib/compute-pool-test/compute-agent}
state=$(mktemp -d /var/lib/compute-pool-runtime-cutoff.XXXXXX)
node=$(cat /proc/sys/kernel/random/uuid)
for phase in created running; do
    attempt=$(cat /proc/sys/kernel/random/uuid)
    owner=$(cat /proc/sys/kernel/random/uuid)
    name=cp-$node-$attempt
    group=/sys/fs/cgroup/$name
    dir=$state/attempts/$attempt
    install -d -m0700 "$dir"
    printf %s "$owner" > "$dir/container-owner"
    mkdir "$group"
    container=$(local_docker create --pull never --cgroup-parent="/$name" --name "$name" \
        --label "org.compute-pool.attempt=$attempt" --label "org.compute-pool.node=$node" \
        --label "org.compute-pool.owner=$owner" --runtime compute-pool-cpu --network none \
        --ipc none --user 65532:65532 --cap-drop ALL --security-opt no-new-privileges:true \
        --security-opt apparmor=docker-default --read-only --memory 256m --memory-swap 256m \
        --cpus 1 --pids-limit 128 "$image" watchdog)
    trap 'local_docker rm -f "$container" >/dev/null 2>&1 || true' EXIT
    if test "$phase" = running; then local_docker start "$container" >/dev/null; fi
    test "$(local_docker inspect -f '{{.State.Status}}' "$container")" = "$phase"
    python3 - "$dir" "$group" <<'PY'
import json, os, pathlib, sys, time
journal, group = map(pathlib.Path, sys.argv[1:])
boot = pathlib.Path('/proc/sys/kernel/random/boot_id').read_text().strip()
now = time.clock_gettime_ns(time.CLOCK_BOOTTIME) // 1_000_000
stat = group.stat()
(journal / 'cgroup-identity.json').write_text(json.dumps(dict(boot=boot, device=stat.st_dev, inode=stat.st_ino)))
(journal / 'lease.json').write_text(json.dumps(dict(boot=boot, until_ms=time.time_ns()//1_000_000+120000,
    uptime_deadline_ms=now+120000, runtime_deadline_ms=now+3000)))
PY
    start=$(date +%s)
    systemd-run --quiet --collect --wait --property=RuntimeMaxSec=25 \
        --unit="test-cp-runtime-$attempt" "$agent" guard "$state" "$node" "$attempt"
    elapsed=$(( $(date +%s) - start ))
    test "$elapsed" -lt 25
    remaining=$(local_docker ps -aq --no-trunc --filter "id=$container")
    test -z "$remaining"
    if local_docker start "$container" >/dev/null 2>&1; then exit 1; fi
    if test -d "$group"; then
        grep -qx 'populated 0' "$group/cgroup.events"
        rmdir "$group"
    fi
    trap - EXIT
    rm -f "$dir/container-owner" "$dir/cgroup-identity.json" "$dir/lease.json"
    rmdir "$dir"
    echo "PASS $phase container removed at local cutoff with recovery lease still valid (${elapsed}s)"
done
rmdir "$state/attempts" "$state"
