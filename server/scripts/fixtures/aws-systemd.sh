#!/bin/bash
# Invoked only by check-aws-runtime.sh from the private fixture directory.
# The outer VM sees one transient scope. All service operations target a
# separate system manager with its own journal, unit files and /run.
set -Eeuo pipefail
test "$(readlink /proc/self/ns/net)" != "$(readlink /proc/1/ns/net)"
test "$(readlink /proc/self/ns/mnt)" != "$(readlink /proc/1/ns/mnt)"
test "$EUID" = 0
stage=$PWD
[[ $stage == /var/lib/ck-aws.* && ! -e root && ! -e child ]]
init=$(dirname "$0")/aws-systemd-init.sh
pkg=$1
address=$2
dbip=$3
dbhost=$4
client=$5
db=$6
test -n "$dbip"

cleanup(){
  # unshare --kill-child owns the nested PID namespace. During startup the
  # child may still have the VM root and unshare can ignore SIGTERM.
  if [[ $(readlink "/proc/$runner/cwd") == "$stage" ]]; then
    kill -KILL "$runner" 2>/dev/null || true
  fi
  wait "$runner" || true
}
ip addr add "$address/32" dev lo
systemd-run --quiet --scope --unit="${stage##*/}" -p Delegate=yes \
  unshare --mount --pid --ipc --uts --cgroup --propagation private --kill-child --fork \
  bash "$init" "$pkg" "$dbip" "$dbhost" "$client" "$address" >boot.log 2>&1 &
runner=$!
trap cleanup EXIT
wait_for_manager(){
  for i in {1..100}; do
    kill -0 "$runner" || return 1
    if [[ -s child ]]; then
      pid=$(<child)
      # Before chroot the same path resolves to the outer systemd socket.
      if [[ $pid =~ ^[0-9]+$ && $(readlink "/proc/$pid/root") == "$stage/root" &&
            -S /proc/$pid/root/run/systemd/private ]]; then return 0; fi
    fi
    sleep .2
  done
  echo "Nested system manager did not become ready in 20 seconds" >&2
  return 1
}
wait_for_manager
inside(){
  test "$(readlink "/proc/$pid/root")" = "$stage/root" || return 1
  nsenter -t "$pid" --mount --pid --uts --ipc --cgroup --root --wd="/proc/$pid/root" \
    /usr/bin/env -i PATH=/usr/sbin:/usr/bin "$@"
}
inside timeout 20 systemctl is-active --wait default.target
inside systemctl is-active systemd-journald.service
inside systemctl --version | sed -n '1p'
service=corekarma@serve.service
ctl(){ inside systemctl "$@"; }
logs(){ inside journalctl -q -u "$service" -u corekarma@check -u corekarma@apply --no-pager; }
failure(){
  echo "Service check failed at line $1" >&2
  trap - ERR
  ctl show corekarma@check "$service" -p Result -p ExecMainStatus || true
}
trap 'failure "$LINENO"' ERR
configure(){
  install -g 10001 -m 0640 "plan/$1.json" root/etc/corekarma/ec2.json
  install -o 10001 -m 0600 "$2.json" root/usr/local/bin/responses
}
removed(){
  for i in {1..50}; do
    kill -0 "$pid"
    if [[ ! -e $1 ]]; then return; fi
    sleep .1
  done
  return 1
}
configure maintenance pool_owner
ctl start corekarma@check
ctl start corekarma@apply
removed "/proc/$pid/root/run/corekarma-check"
removed "/proc/$pid/root/run/corekarma-apply"
echo "PASS systemd isolated check and apply with credential removal"
configure serve rotated
runtime="/proc/$pid/root/run/corekarma-serve"
ready(){
  for i in {1..80}; do
    if curl --noproxy '*' -fs --max-time 2 --resolve "pool.test:9443:$address" \
      --cacert state/pki/ca.pem https://pool.test:9443/ready | grep -q ready; then return; fi
    sleep .5
  done
  return 1
}
# Exercise the documented command, including the instance-specific drop-in.
ctl enable --now corekarma@serve
ctl is-enabled corekarma@serve
for mode in check apply; do
  state=$(ctl is-enabled "corekarma@$mode" || true)
  [[ $state == static || $state == disabled ]]
done
ready
test "$(stat -c %u:%a "$runtime")" = 10001:700
test "$(stat -c %u:%a "$runtime/inputs/password")" = 10001:600
mainpid=$(ctl show "$service" -p MainPID --value)
test "$mainpid" -gt 1
# Check the live Rust process inside the same PID namespace.
inside cat "/proc/$mainpid/status" | awk '
  $1 == "CapEff:" { caps = $2 ~ /^0+$/ }
  $1 == "NoNewPrivs:" { nnp = $2 == 1 }
  $1 == "Uid:" { user = $3 == 10001 }
  END { exit !(caps && nnp && user) }
'
inside cat "/proc/$mainpid/mountinfo" | awk '$5 == "/var/lib/corekarma" && $6 ~ /^ro,/ { found = 1 }
  END { exit !found }'
echo "PASS systemd HTTPS, non-root, no effective capabilities, no new privileges and read-only PKI"

# Measure the restart from the crash to a new, pinned HTTPS response.
start=$SECONDS
ctl kill --kill-whom=main --signal=SIGKILL "$service"
removed "$runtime/inputs/password"
ready
test "$(ctl show "$service" -p MainPID --value)" != "$mainpid"
test "$(ctl show "$service" -p NRestarts --value)" = 1
echo "PASS systemd crash recovery in $((SECONDS-start)) seconds after one restart"
ctl stop "$service"
removed "$runtime"
logs >journal
grep -q 'http.completed' journal
test "$(grep -c 'phase=config_pin outcome=passed' journal)" = 2
for f in *.login; do if grep -qF -f "$f" journal; then exit 1; fi; done
echo 'PASS clean stop, credential removal, two credential fetches and journal redaction'
install -d -m 0700 root/var/log/corekarma
install -m 0644 "$pkg/cloudwatch.conf" root/etc/systemd/system/corekarma@serve.service.d/
ctl daemon-reload
# The new log sink must also handle failures without disclosing the response.
log=root/var/log/corekarma/server.log
configure serve wrong
ctl start "$service"
for i in {1..50}; do
  if [[ -f $log && $(ctl show "$service" -p SubState --value) == auto-restart ]]; then break; fi
  sleep .1
done
grep -q 'phase=database_login outcome=failed' "$log"
test "$(ctl show "$service" -p SubState --value)" = auto-restart
removed "$runtime"
configure serve rotated
ready
operator(){
  inside setpriv --reuid=10001 --regid=10001 --clear-groups \
    /usr/bin/python3 -I -B /opt/corekarma/aws/launch.py operator "$@"
}
operator migrate --check
if [[ -n $client ]]; then
  # Keep fixture variables and traps separate from the server lifecycle.
  ( source "$(dirname "$0")/provider-systemd.sh" )
fi
test "$(stat -c %u:%a "$log")" = 0:600
grep -q 'phase=config_pin outcome=passed' "$log"
grep -q 'http.completed' "$log"
ctl stop "$service"
removed "$runtime"
for f in *.login; do if grep -qF -f "$f" "$log"; then exit 1; fi; done
echo 'PASS private CloudWatch log file, mismatched secret recovery, operator access and credential removal'
