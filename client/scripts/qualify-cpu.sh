#!/bin/sh
# Run inside an operator-approved disposable Linux VM. Supply a reviewed,
# digest-pinned scratch probe image containing /work/cpu-profile-probe.
set -eu
test "$(id -u)" = 0
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
case "$#:${2:-}" in
    1:|2:--check-bandwidth) ;;
    *) echo "Usage: $0 PROBE_DIGEST [--check-bandwidth]" >&2; exit 2 ;;
esac
image=$1
. "$(dirname "$0")/qualification-engine.sh"
require_probe_image "$image" cpu-profile-probe
# Fixtures exist on the host only. Refuse to overwrite any existing paths.
umask 077
host_canary=
tenant_canary=
fixture_pid=
group=
probe=
cleanup() {
    rc=$?
    trap - EXIT
    if test -n "$probe"; then local_docker rm -fv "$probe" >/dev/null || rc=1; fi
    if test -n "$group"; then rmdir "$group" || rc=1; fi
    if test -n "$fixture_pid"; then
        kill "$fixture_pid" 2>/dev/null || true
        wait "$fixture_pid" 2>/dev/null || true
    fi
    if test -n "$host_canary"; then rm -f "$host_canary" || rc=1; fi
    if test -n "$tenant_canary"; then rm -f "$tenant_canary" || rc=1; fi
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
write_canary() {
    python3 - "$1" <<'PYCANARY'
import os
import sys

flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
with os.fdopen(os.open(sys.argv[1], flags, 0o600), "w") as handle:
    handle.write("qualification only\n")
PYCANARY
}
write_canary /etc/compute-pool-host-canary
host_canary=/etc/compute-pool-host-canary
write_canary /run/compute-pool-other-tenant
tenant_canary=/run/compute-pool-other-tenant
python3 -m http.server 39419 --bind 127.0.0.1 --directory /var/empty >/dev/null 2>&1 &
fixture_pid=$!
sleep 0.3
kill -0 "$fixture_pid"

# Exercise the same parent placement and resource controls as the executor.
uuid() { cat /proc/sys/kernel/random/uuid; }
check_cpu() {
    quota=$1 period=$2 deadline=$3
    parent="cp-$(uuid)-$(uuid)-$(uuid)"
    mkdir "/sys/fs/cgroup/$parent"
    group="/sys/fs/cgroup/$parent"
    printf '%s' "$quota $period" >"$group/cpu.max"
    printf '%s' '268435456' >"$group/memory.max"
    printf '%s' '0' >"$group/memory.swap.max"
    printf '%s' '128' >"$group/pids.max"
    printf '%s' '+memory +pids +cpu' >"$group/cgroup.subtree_control"
    cpu_usage() { awk '$1=="usage_usec"{print $2}' "$group/cpu.stat"; }
    test "$(cat "$group/cpu.max")" = "$quota $period"
    baseline=$(cpu_usage)
    probe=$(local_docker create --pull never --runtime compute-pool-cpu --cgroup-parent="/$parent" \
      --user 65532:65532 --network none --ipc none \
      --cap-drop ALL --security-opt no-new-privileges:true --security-opt apparmor=docker-default \
      --read-only --pids-limit 128 --memory 256m --memory-swap 256m --cpu-period "$period" --cpu-quota "$quota" --ulimit nofile=64:64 \
      --tmpfs /tmp:rw,noexec,nosuid,nodev,size=8m,nr_inodes=256 --entrypoint /work/cpu-profile-probe "$image")
    test "$(local_docker inspect --format '{{.HostConfig.CpuQuota}} {{.HostConfig.CpuPeriod}}' "$probe")" = "$quota $period"
    timeout "$deadline" docker --host "$pool_engine" start --attach "$probe"
    test "$(local_docker inspect --format '{{.State.ExitCode}}' "$probe")" = 0
    local_docker rm -v "$probe" >/dev/null
    probe=
    last=$(cpu_usage)
    test "$last" -gt "$baseline"
    grep -qx 'populated 0' "$group/cgroup.events"
    rmdir "$group"
    group=
    usage=$((last-baseline))
    printf 'CPU quota %s/%s us, measured %s CPU us\n' "$quota" "$period" "$usage"
}

# Separate release regression. It must never issue a qualification record.
if test "${2:-}" = --check-bandwidth; then
    check_cpu 1000 1000000 120  # 1 millicore
    check_cpu 1008 112000 60   # 9 millicores
    exit 0
fi
check_cpu 100000 100000 45
printf 'Qualified cgroup CPU usage: %s microseconds\n' "$usage"
install -d -m 0755 /etc/compute-pool
python3 - "$1" "$usage" "$pool_engine" <<'PYPROFILE'
import hashlib,json,pathlib,subprocess,sys,os
p=pathlib.Path("/etc/compute-pool/cpu-qualification.json")
digest=lambda f:hashlib.file_digest(f.open("rb"),"sha256").hexdigest()
profile=dict(profile="runsc-cpu-v1",probe=sys.argv[1],boot=pathlib.Path("/proc/sys/kernel/random/boot_id").read_text().strip(),engine=subprocess.check_output(["docker","--host",sys.argv[3],"version","--format","{{.Server.Version}}"],text=True).strip(),runtime=digest(pathlib.Path("/usr/local/bin/compute-pool-runsc")),sidecars={f.name:digest(f) for f in pathlib.Path("/usr/local/bin/gvisor-bin").iterdir()})
profile["cgroup_cpu_usage_usec"]=int(sys.argv[2])
tmp=p.with_suffix(".tmp");tmp.write_text(json.dumps(profile));os.chmod(tmp,0o644);tmp.replace(p)
PYPROFILE
