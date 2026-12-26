#!/usr/bin/env bash
# Disposable Linux VM only. Test a verified static kit with a local AWS test
# transport, fixed service paths and a real TLS PostgreSQL container.
set -euo pipefail
umask 077
test "$EUID" = 0
if [[ $# -lt 2 || $# -gt 4 || ( $# -ge 3 && ${3:-} != --systemd ) ]]; then
  echo "Usage: $0 NATIVE_DIRECTORY CONTAINER_DIRECTORY [--systemd [NATIVE_CLIENT_DIRECTORY]]" >&2
  exit 2
fi
fixtures=$(realpath "$(dirname "$0")/fixtures")
test "$(readlink /proc/self/ns/net)" != "$(readlink /proc/1/ns/net)"
test "$(readlink /proc/self/ns/mnt)" != "$(readlink /proc/1/ns/mnt)"
package=$(realpath "${1:?Pass the verified native server kit directory}")
bundle=$(realpath "${2:?Pass the verified compute-pool-server container kit directory}")
test -x "$package/bin/compute-server"
client=
if [[ $# == 4 ]]; then
  client=$(realpath "${4:?Pass verified native client kit directory}")
  test -x "$client/bin/compute-agent"
  test -f "$client/deploy/compute-pool-agent.service"
  test -f "$client/deploy/compute-pool-helper.service"
fi
test -f "$bundle/start-container.py"
test -x /usr/bin/python3
work=$(mktemp -d /var/lib/ck-aws.XXXXXXXX)
cd "$work"
net=${work##*/}
engine=()
daemon=
runtime=
cleanup() {
  status=$?
  trap - EXIT
  if [[ -n $daemon ]]; then
    for id in "${engine[@]}"; do docker rm -fv "$id" >/dev/null 2>&1 || true; done
    kill "$daemon" 2>/dev/null || true
    wait "$daemon" || true
  fi
  if [[ -n $runtime ]]; then
    kill "$runtime" 2>/dev/null || true
    wait "$runtime" || true
  fi
  cd /
  if ! awk -v p="$work/" 'index($5, p) == 1 { exit 1 }' /proc/self/mountinfo; then
    echo "Mounts remain in $work. Discard the disposable VM." >&2
    exit 1
  fi
  case $work in /var/lib/ck-aws.*) rm -rf -- "$work";; esac
  exit "$status"
}
trap cleanup EXIT
trap 'echo "AWS runtime test failed at line $LINENO" >&2' ERR

# Only use a fresh engine inside private network and mount namespaces.
unset DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH
export DOCKER_HOST="unix://$work/docker.sock" DOCKER_CONFIG="$work/cli"
mkdir "$DOCKER_CONFIG"
ip link set lo up
containerd --address "$work/ctr.sock" --root "$work/ctr" --state "$work/ctr-state" \
  --config /dev/null >containerd.log 2>&1 &
runtime=$!
for i in {1..60}; do
  kill -0 "$runtime"
  if [[ -S ctr.sock ]]; then break; fi
  sleep .2
done
test -S ctr.sock
echo '{"features":{"containerd-snapshotter":false}}' >daemon.json
dockerd --config-file "$work/daemon.json" --host "$DOCKER_HOST" --data-root "$work/data" \
  --exec-root "$work/exec" --pidfile "$work/pid" --containerd "$work/ctr.sock" \
  --exec-opt native.cgroupdriver=cgroupfs --iptables=false --ip6tables=false --ip-forward=false \
  --ip-masq=false --bip=172.31.79.1/24 >daemon.log 2>&1 &
daemon=$!
for i in {1..60}; do
  kill -0 "$daemon"
  if docker info >/dev/null 2>&1; then break; fi
  sleep .2
done
images=$(docker image ls -aq)
test -z "$images"
pg=$(python3 -I -B - "$bundle" <<'PY' | tail -1
import os, runpy, sys
from pathlib import Path
load = runpy.run_path(str(Path(sys.argv[1]) / "start-container.py"))["load_bundle"]
print(load(["docker"], dict(os.environ))["postgres"])
PY
)
[[ $pg =~ ^sha256:[a-f0-9]{64}$ ]]
echo "Using offline PostgreSQL image $pg"
docker network create --internal --subnet 172.31.74.0/28 "$net" >/dev/null
address=172.31.74.4
dbhost=fixture.abcdefghijkl.us-west-2.rds.amazonaws.com
uid=10001
install -d -o "$uid" -g "$uid" -m 0700 state
install -d -g "$uid" -m 0750 config
install -D -m 0755 "$package/bin/compute-server" app/bin/compute-server
install -D -m 0644 "$package/deploy/aws/launch.py" app/aws/launch.py
chmod 0755 app app/bin app/aws
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out db.pem -subj /CN=Fixture -days 1 2>/dev/null
openssl req -newkey rsa:2048 -nodes -keyout pg.key -out pg.req -subj "/CN=$dbhost" 2>/dev/null
echo "subjectAltName=DNS:$dbhost" >san
openssl x509 -req -in pg.req -CA db.pem -CAkey ca.key -CAcreateserial -days 1 -extfile san -out pg.pem 2>/dev/null
for role in bootstrap pool_owner pool_runtime rotated admin; do openssl rand -hex 32 >"$role.login"; done
chown "$(docker run --rm --pull never --network none --entrypoint id "$pg" -u postgres)" pg.key
chmod 0444 pg.pem bootstrap.login
db=$(docker run -d --pull never --network "$net" --network-alias "$dbhost" \
  -e POSTGRES_DB=pool -e POSTGRES_PASSWORD_FILE=/pw -v "$work/bootstrap.login:/pw:ro" \
  -v "$work/pg.key:/pg.key:ro" -v "$work/pg.pem:/pg.pem:ro" "$pg" \
  -c ssl=on -c ssl_key_file=/pg.key -c ssl_cert_file=/pg.pem)
engine+=("$db")
sql() { docker exec -i "$db" psql -XqAt -U postgres -d pool -v ON_ERROR_STOP=1; }
for i in {1..60}; do
  if docker exec "$db" pg_isready -q -h 127.0.0.1 -U postgres -d pool; then break; fi
  sleep 1
done
{
  printf "CREATE ROLE pool_owner LOGIN PASSWORD '%s';\n" "$(<pool_owner.login)"
  printf "CREATE ROLE pool_runtime LOGIN PASSWORD '%s';\n" "$(<pool_runtime.login)"
  echo 'REVOKE TEMPORARY ON DATABASE pool FROM PUBLIC; GRANT USAGE, CREATE ON SCHEMA public TO pool_owner;'
} | sql

base=(--pull never --read-only --cap-drop ALL --security-opt no-new-privileges
      --user "$uid:$uid" --network "$net" --ip "$address" -v "$work/app:/opt/corekarma:ro")
docker run --rm "${base[@]}" -v "$work/state:/var/lib/corekarma" \
  --entrypoint /opt/corekarma/bin/compute-server "$pg" init-pki --dir /var/lib/corekarma/pki --host pool.test
# Reuse the kit's planner and fake CLI. Each role gets only its own fixtures.
python3 -I -B - "$package/deploy/aws" "$address" "$dbhost" <<'PY'
import hashlib, json, ssl, sys
from pathlib import Path
root = Path(sys.argv[1])
sys.path.insert(0, str(root))
import launch, test_launch

def digest(data):
    return hashlib.sha256(data).hexdigest()

cfg = launch.decode((root / "ec2.example.json").read_bytes())
cfg.update(bucket="fixture-trust", bind=sys.argv[2]+":9443", log_level="debug",
           database_url=f"postgresql://{sys.argv[3]}:5432/pool",
           pool_ca_sha256=digest(ssl.PEM_cert_to_DER_cert(Path("state/pki/ca.pem").read_text())))
files = {launch.CA: Path("db.pem").read_text(), launch.PUBLISHER: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"}
for name, data in files.items():
    cfg[name] = dict(version="-2.A+B=", sha256=digest(data.encode()))
Path("ec2.json").write_text(json.dumps(cfg))
Path("aws").write_text("#!/usr/bin/python3 -I\n"+test_launch.FAKE)
for role, login in (("pool_owner", "pool_owner"), ("pool_runtime", "pool_runtime"), ("pool_runtime", "rotated")):
    arn = cfg["secret_arn"]
    if role == "pool_owner":
        arn = launch.decode((root / "access.example.json").read_bytes())["owner_secret_arn"]
    objects = {k:v for k,v in files.items() if role != "pool_owner" or k != launch.PUBLISHER}
    meta = {k: dict(ContentLength=len(v), VersionId=cfg[k]["version"],
                    ContentRange=f"bytes 0-{len(v)-1}/{len(v)}") for k,v in objects.items()}
    fields = dict(username=role, password=Path(login+".login").read_text().strip(),
                  engine="postgres", host=sys.argv[3], port=5432, dbname="pool")
    secret = dict(ARN=arn, VersionStages=["AWSCURRENT"], SecretString=json.dumps(fields))
    Path(login+".json").write_text(json.dumps(dict(version="aws-cli/2.fixture", location=cfg["region"],
                                                  objects=objects, meta=meta, secret=secret)))
PY
aws="$package/deploy/aws"
for action in build check; do python3 -I -B "$aws/plan.py" "$action" ec2.json "$aws/access.example.json" plan; done
chmod 0755 aws
touch calls
chown "$uid" calls pool_owner.json pool_runtime.json rotated.json
use_plan() { install -g "$uid" -m 0640 "plan/$1.json" config/ec2.json; }
launch=(/usr/bin/python3 -I -B /opt/corekarma/aws/launch.py)
# Borrow the isolated Ubuntu guest's Python, loader and stat. Never mount a
# home, Docker socket, host /etc, real AWS configuration or credentials.
start() {
  local mode=$1 login=$2
  shift 2
  local options=(-v /usr/bin:/usr/bin:ro -v /usr/lib:/usr/lib:ro -v /usr/lib:/lib:ro
    -v "$work/config:/etc/corekarma:ro" -v "$work/aws:/usr/local/bin/aws:ro"
    -v "$work/$login.json:/usr/local/bin/responses:ro" -v "$work/calls:/usr/local/bin/calls"
    --tmpfs "/run/corekarma-$mode:rw,noexec,nosuid,nodev,uid=$uid,gid=$uid,mode=0700")
  if [[ -d /usr/lib64 ]]; then options+=(-v /usr/lib64:/lib64:ro); fi
  if [[ $mode == serve ]]; then options+=(-v "$work/state:/var/lib/corekarma:ro"); fi
  docker run "$@" "${base[@]}" "${options[@]}" --entrypoint "${launch[0]}" "$pg" "${launch[@]:1}" "$mode"
}
use_plan maintenance
if start check pool_owner --rm >pending 2>&1; then exit 1; fi
grep -q 'Pending PostgreSQL migrations' pending
start apply pool_owner --rm
start check pool_owner --rm
if grep -q 'publisher.pub' calls; then exit 1; fi
echo 'PASS separate maintenance login, pending schema, apply and check'
use_plan serve
# A readable-by-everyone deployment configuration must fail before the first AWS call.
count=$(wc -l <calls)
chmod 0644 config/ec2.json
if start serve pool_runtime --rm >permissions 2>&1; then exit 1; fi
grep -q 'configuration, credentials directory or PKI' permissions
test "$(wc -l <calls)" -eq "$count"
use_plan serve
# Simulate a valid secret response carrying another writer's identity.
python3 -I -B - <<'FIXTURE'
import json
from pathlib import Path
response = json.loads(Path("pool_runtime.json").read_bytes())
fields = json.loads(response["secret"]["SecretString"])
fields["host"] = "other.abcdefghijkl.us-west-2.rds.amazonaws.com"
response["secret"]["SecretString"] = json.dumps(fields)
Path("wrong.json").write_text(json.dumps(response))
FIXTURE
chown "$uid" wrong.json
if start serve wrong --rm >rejected 2>&1; then exit 1; fi
grep -q 'phase=database_login outcome=failed' rejected
grep -q 'Secrets Manager' rejected
echo 'PASS exposed configuration stopped before AWS and mismatched secret rejected'
serve() {
  app=$(start serve "$1" -d)
  engine+=("$app")
  for i in {1..60}; do
    if curl --noproxy '*' -fs --max-time 2 --resolve "pool.test:9443:$address" \
      --cacert state/pki/ca.pem https://pool.test:9443/ready | grep -q ready; then return; fi
    test "$(docker inspect -f '{{.State.Running}}' "$app")" = true || return 1
    sleep 1
  done
  return 1
}
operator() { docker exec -i "$app" "${launch[@]}" operator "$@"; }
serve pool_runtime
operator migrate --check
admin=$(operator account --name pool-admin)
operator console-password --account "$admin" --password-stdin --admin <admin.login
operator reconcile-credits
grep -q publisher.pub calls
test "$(sql <<<"SELECT count(*) FROM pg_stat_ssl s JOIN pg_stat_activity a ON a.pid=s.pid WHERE s.ssl AND a.usename='pool_runtime' AND a.application_name='compute-server'")" -ge 1
echo 'PASS private HTTPS readiness, TLS PostgreSQL, operator admin and reconciliation'
[[ "$admin" =~ ^[0-9a-f-]{36}$ ]]
if operator account-access "$admin" disabled >guarded 2>&1; then exit 1; fi
grep -q 'last enabled administrator' guarded
test "$(sql <<<"SELECT disabled FROM accounts WHERE id='$admin'")" = f
operator account-access "$admin" disabled --allow-adminless
mv admin.login original-admin.login
openssl rand -hex 32 >admin.login
operator console-password --account "$admin" --password-stdin --admin <admin.login
test "$(sql <<<"SELECT disabled FROM accounts WHERE id='$admin'")" = t
operator account-access "$admin" enabled
test "$(sql <<<"SELECT disabled FROM accounts WHERE id='$admin'")" = f
events=$(sql <<<"SELECT kind, data->>'disabled' FROM outbox WHERE entity='$admin'
    AND kind IN ('console.last_admin_suspended','console.account_access_changed')
    AND data->>'source'='operator_cli' AND data->>'database_login'='pool_runtime' ORDER BY id")
test "$events" = $'console.last_admin_suspended|\nconsole.account_access_changed|true\nconsole.account_access_changed|false'
echo 'PASS last administrator protected, emergency suspension, reset while disabled, audited reactivation'
sed -i 's/"debug"/"info"/' config/ec2.json
if operator migrate --check >mismatch 2>&1; then exit 1; fi
grep -q 'stale service inputs' mismatch
use_plan serve
operator migrate --check
printf "ALTER ROLE pool_runtime PASSWORD '%s';\n" "$(<rotated.login)" | sql
if operator migrate --check >stale 2>&1; then exit 1; fi
grep -q 'PostgreSQL connection failed' stale
docker stop "$app" >/dev/null
docker logs "$app" >first 2>&1
serve rotated
operator migrate --check
operator reconcile-credits
docker stop "$app" >/dev/null
docker logs "$app" >second 2>&1
for log in first second; do
  grep -q 'http.completed' "$log"
  for phase in cli bucket database_ca publisher database_login config_pin; do
    grep -Eq "^aws[.]staging phase=$phase outcome=passed duration_ms=[0-9]+$" "$log"
  done
done
for secret in *.login; do
  if grep -qF -f "$secret" pending permissions rejected guarded mismatch stale first second calls; then exit 1; fi
done
echo 'PASS stale configuration and login rejected, new password after restart, no fixture passwords in captured logs'

if [[ ${3:-} == --systemd ]]; then
  dbip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$db")
  bash "$fixtures/aws-systemd.sh" "$aws" "$address" "$dbip" "$dbhost" "$client" "$db"
fi
