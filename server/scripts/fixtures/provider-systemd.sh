#!/bin/bash
# Sourced by aws-systemd.sh only. "inside" and "ctl" always target the
# disposable nested manager. No workload engine is present in that root.
set -Eeuo pipefail
[[ $stage == /var/lib/ck-aws.* && $PWD == "$stage" ]]
test "$(readlink "/proc/$pid/root")" = "$stage/root"
test "$DOCKER_HOST" = "unix://$stage/docker.sock"
agent=compute-pool-agent.service
helper=compute-pool-helper.service
program=/usr/local/bin/compute-agent
identity=/var/lib/compute-pool-agent
state=/var/lib/compute-pool
config=/etc/compute-pool
uid=10002
netuser(){ inside setpriv --reuid="$uid" --regid="$uid" --clear-groups "$@"; }
sql(){ docker exec -i "$db" psql -XqAt -U postgres -d pool -v ON_ERROR_STOP=1; }
clock(){ sql <<<"SELECT clock_timestamp()"; }
property(){ ctl show "$1" -p "$2" --value; }
health(){ netuser "$program" worker-health /run/compute-pool/worker.sock; }
trap 'echo "Provider test failed at line $LINENO" >&2' ERR

# Before issuing credentials, check the real service root for local blockers.
if inside "$program" preflight --minimum-free-disk-gib 1 >preflight.json 2>preflight.log; then
  exit 1
fi
python3 -I -B - <<'PY'
import json
with open("preflight.json", encoding="utf-8") as stream:
    report = json.load(stream)
checks = {row["name"]: row["passed"] for row in report["checks"]}
if not (checks["state_directory"] is True and checks["disk_reserve"] is False
        and report["required_disk_mib"] == 1024 and report["available_disk_mib"] <= 128
        and checks["docker"] is False
        and all(checks[key] is None for key in ("docker_cgroups", "docker_security", "active_cpu_runtime"))):
    raise SystemExit("Incorrect pre-enrollment readiness report")
PY
test -z "$(ls -A "root$state")"
test ! -e "root$identity/identity"
echo 'PASS pre-enrollment checks identified low disk and absent engine without writing state'

# Issue one short-lived token through the actual operator web session.
# The fixture password and session cookie stay out of argv and logs.
owner=$(operator account --name service-owner)
inside python3 -I -B -c '
import http.client
import json
import ssl
import sys

tls = ssl.create_default_context(cafile="/var/lib/corekarma/pki/ca.pem")
headers = {"origin": "https://pool.test:9443", "x-compute-console": "1",
           "Content-Type": "application/json"}

def post(path, body=None):
    conn = http.client.HTTPSConnection("pool.test", 9443, context=tls, timeout=8)
    conn.request("POST", "/console/" + path, body, headers)
    response = conn.getresponse()
    if response.status not in (200, 201, 204):
        raise SystemExit(f"Console request failed with HTTP {response.status}")
    return response

login = json.dumps(dict(username="pool-admin", password=sys.stdin.read().strip()))
headers["cookie"] = post("password-session", login).getheader("set-cookie").split(";")[0]
print(json.load(post(f"admin/accounts/{sys.argv[1]}/provider-enrollment"))["token"])
' "$owner" <admin.login >enroll.login
test -s enroll.login
install -d -m 0700 -o "$uid" -g "$uid" "root$identity"
install -d -m 0755 "root$config"
install -m 0644 state/pki/ca.pem "root$config/"
install -m 0600 -o "$uid" -g "$uid" enroll.login "root$identity/enrollment.token"
enroll(){
  netuser env POOL_URL=https://pool.test:9443 POOL_CA="$config/ca.pem" \
    POOL_TOKEN_FILE="$identity/enrollment.token" "$program" enroll "$identity/$1"
}
node=$(enroll identity)
[[ $node =~ ^[a-f0-9-]{36}$ ]]
if enroll second >/dev/null 2>&1; then exit 1; fi
rm "root$identity/enrollment.token"
install -m 0644 "root$identity/identity/dispatch.pub" "root$config/dispatch.pub"
inside "$program" supervisor-key "$state" >supervisor.pub
operator trust-supervisor "$node" --public-key-stdin <supervisor.pub
echo 'PASS admin login, single-use enrollment and supervisor trust'

echo d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a >"root$config/publisher.pub"
sed "s/00000000-0000-4000-8000-000000000010/$owner/g" "$client/examples/overnight-provider.json" >"root$config/policy.json"
cat >"root$config/host.json" <<JSON
{
  "node":"$node","network_uid":$uid,"runtime_sha256":"$(printf %064d 0)",
  "sidecar_hashes":{},"state":"$state","policy":"$config/policy.json",
  "dispatch_public":"$config/dispatch.pub","publisher_public":"$config/publisher.pub",
  "minimum_free_disk_gib":1
}
JSON
cat >"root$config/agent.env" <<ENV
POOL_URL=https://pool.test:9443
POOL_CA=$config/ca.pem
POOL_NETWORK_SCOPE=private-lan
POOL_PUBLIC_PEERS=deny
POOL_ALLOWED_PRIVATE_PEERS=172.31.74.8,172.31.74.9
ENV
doctor(){ inside "$program" doctor "$config/host.json" >doctor.log 2>&1; }
if doctor; then exit 1; fi
grep -q 'low_disk: .* MiB available, 1024 MiB required' doctor.log

# Check a fresh coordinator report, not merely a healthy Unix socket.
closed(){
  local reason=$1 since=$2
  for i in {1..60}; do
    if [[ $(sql <<<"SELECT count(*) FROM nodes WHERE id='$node'
      AND admission_block='$reason' AND admission_block_at > '$since'
      AND offer_assets='{}'") == 1 ]]; then return; fi
    sleep .5
  done
  echo "Missing fresh $reason report" >&2
  return 1
}
ctl daemon-reload
ctl enable --now "$helper" "$agent"
closed low_disk '-infinity'
health
echo 'PASS disk reserve blocked preflight and admission'
sed -i 's/"minimum_free_disk_gib":1/"minimum_free_disk_gib":0/' "root$config/host.json"
if doctor || grep -q low_disk doctor.log; then exit 1; fi
ctl restart "$helper"
closed runtime_unavailable "$(clock)"
health
echo 'PASS missing runtime blocked admission after supervisor restart'

for unit in "$helper" "$agent"; do
  original=$(property "$unit" MainPID)
  test "$original" -gt 1
  ctl kill --kill-whom=main --signal=SIGKILL "$unit"
  for i in {1..60}; do
    current=$(property "$unit" MainPID)
    if [[ $current -gt 1 && $current != "$original" ]]; then break; fi
    sleep .25
  done
  test "$current" -gt 1 && test "$current" != "$original" || exit 1
  closed runtime_unavailable "$(clock)"
  health
  test "$(property "$unit" NRestarts)" = 1
  echo "PASS $unit recovered after one restart"
done
main=$(property "$agent" MainPID)
inside cat "/proc/$main/status" | awk -v uid="$uid" '
  $1 == "CapEff:" { caps = $2 ~ /^0+$/ }
  $1 == "NoNewPrivs:" { nnp = $2 == 1 }
  $1 == "Uid:" { user = $3 == uid }
  END { exit !(caps && nnp && user) }
'
ctl stop "$helper"
test "$(property "$agent" ActiveState)" = inactive
inside journalctl -q -u "$helper" -u "$agent" --no-pager >provider.journal
grep -q 'reported worker admission' provider.journal
for f in *.login; do if grep -qF -f "$f" provider.journal; then exit 1; fi; done
echo 'PASS non-root agent, no effective capabilities, no new privileges, clean stop and journal redaction'
