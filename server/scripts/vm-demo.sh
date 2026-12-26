#!/bin/sh
# Test fixture for a disposable VM. All secrets and state stay on that VM.
# Usage: sudo env COMPUTE_POOL_DISPOSABLE=yes sh vm-demo.sh INIT_DIR
# INIT_DIR contains db.url, publisher.pub, review.json and the image ref.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
test "$(id -u)" = 0
if [ "${POOL_DEMO_TARIFF:-owner}" != owner ]; then
  echo 'The demo admits owner-funded jobs only.' >&2
  exit 2
fi
scripts=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
if [ -n "${POOL_DEMO_PROVIDER_KIT:-}" ]; then
    POOL_DEMO_PROVIDER_KIT=$(realpath "$POOL_DEMO_PROVIDER_KIT")
    . "$POOL_DEMO_PROVIDER_KIT/docker-local.sh"
    require_provider_engine
fi
init=$(realpath "$1")
gpu=${POOL_DEMO_GPU_UUID:-}
second_gpu=${POOL_DEMO_SECOND_GPU_UUID:-}
app_only=${POOL_DEMO_APP_ONLY:-no}
if [ -n "$second_gpu" ]; then
  test -n "$gpu" && test "$gpu" != "$second_gpu" || { echo 'Select two distinct physical GPUs.' >&2; exit 2; }
fi
if [ -n "$gpu" ]; then
  test -z "${POOL_DEMO_PROVIDER_KIT:-}"
  test -s "$init/vector-image.log"
  test -s "$init/vector-review.json"
    python3 -I -B - "$gpu" "$init/vector-image.log" "$init/vector-review.json" "$scripts/check-gpu-mcp.py" "$second_gpu" <<'PY'
import json
from pathlib import Path
import runpy
from sys import argv
from uuid import UUID

boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
image = Path(argv[2]).read_text().strip()
for gpu in filter(None, (argv[1], argv[5])):
    try:
        key = UUID(gpu.removeprefix("GPU-"))
    except ValueError:
        raise SystemExit("Expected a canonical physical GPU UUID")
    if not key.int or gpu != f"GPU-{key}":
        raise SystemExit("Expected a canonical physical GPU UUID")
    record = Path("/etc/compute-pool/nvidia-qualification") / f"{gpu}.json"
    try:
        qualified = json.loads(record.read_text())
        if (
            qualified["profile"], qualified["boot"], qualified["uuid"],
            qualified["images"]["vector-add"],
        ) != ("runsc-nvidia-v1", boot, gpu, image):
            raise ValueError("Stale qualification, different device or different image")
    except (KeyError, OSError, TypeError, ValueError):
        raise SystemExit("Qualify this CUDA image and each selected GPU on the current boot")

try:
    review = json.loads(Path(argv[3]).read_text())
    runpy.run_path(argv[4])["require_review_limits"](review, image)
except (AssertionError, OSError, ValueError) as error:
    raise SystemExit(str(error)) from None
PY
fi
instance=${POOL_DEMO_INSTANCE:-compute-pool-p2p-demo}
case "$instance" in ""|*[!a-z0-9-]*) exit 2;; esac
export POOL_DEMO_INSTANCE="$instance"
port=${POOL_DEMO_PORT:-59443}
root="/var/lib/$instance"
bin=$(realpath "${POOL_DEMO_BIN_DIR:-/usr/local/lib/compute-pool-test}")
export PATH="$bin:$PATH"
mkdir -m 700 "$root"
cd "$root"
umask 077
id pooldemo >/dev/null 2>&1 || useradd --system --shell /usr/sbin/nologin --home-dir /var/lib/$instance-peer pooldemo
install -d -m 0700 -o pooldemo -g pooldemo /var/lib/$instance-peer
install -d -m 0750 -o root -g pooldemo /etc/$instance
install -d -m 2750 -o root -g pooldemo /run/$instance
test -x "$bin/compute-server"
export DATABASE_URL="$(cat "$init/db.url")"
api_host=localhost
api_bind=127.0.0.1
if [ -n "${POOL_DEMO_PROVIDER_KIT:-}" ]; then
  api_bind=$(local_docker network inspect bridge --format '{{(index .IPAM.Config 0).Gateway}}')
  api_host=$api_bind
fi
export POOL_URL=https://$api_host:$port
export POOL_CA=/etc/$instance/ca.pem
export POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1 POOL_PEER_BIND=127.0.0.1:0 POOL_PEER_DIR="$root/consumer-peer"
compute-server init-pki --dir pki --host "$api_host"
install -m644 pki/ca.pem "$POOL_CA"
install -m644 "$init/publisher.pub" /etc/$instance/publisher.pub
owner=$(compute-server account --name owner)
printf '%s\n' "$owner" > owner
printf '%s\n' "$owner" > payer
compute-server token --account "$owner" --scope enroll --out enroll.token
compute-server token --account "$owner" --scope consumer --out consumer.token
compute-server token --account "$owner" --scope catalog --out catalog.token
printf 'DATABASE_URL=%s\nRUST_LOG=info\n' "$DATABASE_URL" > server.env
server_ready() {
  if [ -n "${POOL_DEMO_PROVIDER_KIT:-}" ]; then
    curl -fsS --cacert "$POOL_CA" "$POOL_URL/ready" >/dev/null
  else
    compute-server health-check --address "$api_bind:$port" --ca "$POOL_CA" --tls-host "$api_host"
  fi
}
wait_for_server() {
  for t in $(seq 1 30); do server_ready >/dev/null 2>&1 && return 0; sleep 1; done
  server_ready
}
systemd-run --quiet --unit="$instance"-server --property=EnvironmentFile="$root/server.env" "$bin/compute-server" serve --pki "$root/pki" --publisher /etc/$instance/publisher.pub --bind "$api_bind:$port"
wait_for_server
POOL_TOKEN_FILE="$root/catalog.token" compute-cli publish "$init/review.json"
if [ -f "$init/media-review.json" ]; then
  POOL_TOKEN_FILE="$root/catalog.token" compute-cli publish "$init/media-review.json"
fi
install -o pooldemo -g pooldemo -m600 enroll.token /var/lib/$instance-peer/enroll.token
sudo -u pooldemo env POOL_CA="$POOL_CA" POOL_URL="$POOL_URL" POOL_TOKEN_FILE=/var/lib/$instance-peer/enroll.token "$bin/compute-agent" enroll /var/lib/$instance-peer/identity >node
install -m644 /var/lib/$instance-peer/identity/dispatch.pub /etc/$instance/dispatch.pub
if [ -n "$gpu" ]; then
  # Enrollment creates the node ID. Keep the first server CPU-only, then
  # restart with exactly this node and hardware device on the allowlist.
  node=$(cat node)
  offers="$node=$gpu"
  if [ -n "$second_gpu" ]; then offers="$offers,$node=$second_gpu"; fi
  printf 'POOL_OWNER_GPUS=%s\n' "$offers" >>server.env
  systemctl restart "$instance"-server
  wait_for_server
  POOL_TOKEN_FILE="$root/catalog.token" compute-cli publish "$init/vector-review.json"
fi
if [ "${POOL_DEMO_ROTATION:-no}" = yes ]; then
  client=${POOL_CLIENT_CHECKOUT:-"$scripts/../../client"}
  sudo -u pooldemo env COMPUTE_POOL_DISPOSABLE=yes POOL_CA="$POOL_CA" POOL_URL="$POOL_URL" \
    python3 - "$bin/compute-agent" "/var/lib/$instance-peer/identity" < "$client/scripts/check-provider-rotation.py"
fi
python3 - "$init" "$gpu" "$second_gpu" <<'PY'
import pathlib,json,sys,pwd,hashlib,os
read=lambda p:pathlib.Path(p).read_text().strip()
instance=os.environ['POOL_DEMO_INSTANCE']
directory=pathlib.Path('/etc')/instance
image=read(pathlib.Path(sys.argv[1])/'cpu-image.log')
owner=read('owner')
resources=dict(cpu_millis=1000,ram_mib=256,scratch_mib=8,gpus=0)
policy=dict(revision=1,owner=owner,organizations=[owner],pools=['demo'],templates=['line-stats/1'],images=[image],profiles=['runsc-cpu-v1'],gpu_uuids=[],limits=resources,concurrency=1,max_seconds=300,timezone='UTC',windows=[dict(weekdays=list(range(1,8)),start='00:00:00',end='00:00:00')],finish_before_close=False,assets=['owner'],min_cpu_rate=0,min_gpu_rate=0,paused=False)
if (pathlib.Path(sys.argv[1])/'media-review.json').is_file():
    policy['templates'].append('wav-flac/1')
    policy['images'].append(read(pathlib.Path(sys.argv[1])/'media-image.log'))
if gpu := sys.argv[2]:
    policy['templates'].append('vector-add/1')
    policy['images'].append(read(pathlib.Path(sys.argv[1])/'vector-image.log'))
    policy['profiles'].append('runsc-nvidia-v1')
    policy['gpu_uuids'] = [device for device in sys.argv[2:4] if device]
    count = len(policy['gpu_uuids'])
    policy['concurrency'] = count
    policy['limits'] = dict(cpu_millis=1000*count,ram_mib=4096*count,scratch_mib=256*count,gpus=count)
(directory/'policy.json').write_text(json.dumps(policy))
runtime_hash=hashlib.file_digest(open('/usr/local/bin/compute-pool-runsc','rb'),'sha256').hexdigest()
host=dict(node=read('node'),network_uid=pwd.getpwnam('pooldemo').pw_uid,runtime_sha256=runtime_hash,sidecar_hashes={p.name:hashlib.file_digest(p.open('rb'),'sha256').hexdigest() for p in pathlib.Path('/usr/local/bin/gvisor-bin').iterdir()},policy=str(directory/'policy.json'),state=str(pathlib.Path('/var/lib')/instance),dispatch_public=str(directory/'dispatch.pub'),publisher_public=str(directory/'publisher.pub'))
(directory/'host.json').write_text(json.dumps(host))
PY
compute-agent supervisor-key "$root" > supervisor.pub
compute-server trust-supervisor "$(cat node)" supervisor.pub
compute-agent doctor /etc/$instance/host.json
systemd-run --quiet --unit="$instance"-helper \
  --setenv=RUST_LOG=info,compute_client::supervisor=debug \
  "$bin/compute-agent" supervisor /etc/$instance/host.json /run/$instance/worker.sock
if [ -n "${POOL_DEMO_PROVIDER_KIT:-}" ]; then
  export COMPOSE_PROJECT_NAME="$instance"
  export POOL_AGENT_UID=$(id -u pooldemo) POOL_AGENT_GID=$(id -g pooldemo)
  export POOL_AGENT_IDENTITY=/var/lib/$instance-peer/identity POOL_HELPER_DIR=/run/$instance
  export POOL_ALLOWED_PRIVATE_PEERS="$api_bind"
  for t in $(seq 1 30); do [ -S "$POOL_HELPER_DIR/worker.sock" ] && break; sleep 1; done
  trap '(cd "$POOL_DEMO_PROVIDER_KIT" && local_compose compose.provider.yaml logs --no-color --tail=80 provider) >"$root/provider.log"; (cd "$POOL_DEMO_PROVIDER_KIT" && local_compose compose.provider.yaml down)' EXIT
  (cd "$POOL_DEMO_PROVIDER_KIT" && ./start-provider.sh)
  container=$(cd "$POOL_DEMO_PROVIDER_KIT" && local_compose compose.provider.yaml ps -q provider)
  # Both private addresses must be approved for advertisement and direct traffic.
  provider_ip=$(local_docker inspect --format '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$container")
  peer_gateway=$(local_docker inspect --format '{{range .NetworkSettings.Networks}}{{.Gateway}}{{end}}' "$container")
  test -n "$provider_ip" && test -n "$peer_gateway"
  export POOL_ALLOWED_PRIVATE_PEERS="$peer_gateway,$provider_ip"
  (cd "$POOL_DEMO_PROVIDER_KIT" && ./start-provider.sh)
  container=$(cd "$POOL_DEMO_PROVIDER_KIT" && local_compose compose.provider.yaml ps -q provider)
  test "$(local_docker inspect --format '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$container")" = "$provider_ip"
  # Wait until the poller has opened its identity before checking exclusivity.
  for t in $(seq 1 30); do [ -f "$POOL_AGENT_IDENTITY/poller.lock" ] && break; sleep 1; done
  test -f "$POOL_AGENT_IDENTITY/poller.lock"
  if local_docker exec "$container" compute-agent run /state /run/compute-pool/worker.sock --once >poller-check.log 2>&1; then
    echo 'A second poller used the enrolled identity.' >&2
    exit 1
  fi
  grep -q 'another provider agent is using this identity' poller-check.log
  export POOL_PEER_BIND="$peer_gateway:0"
else
  systemd-run --quiet --unit="$instance"-agent --uid=pooldemo --setenv=POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1 --setenv=POOL_PEER_BIND=127.0.0.1:0 --setenv=RUST_LOG=info --setenv=POOL_URL="$POOL_URL" --setenv=POOL_CA="$POOL_CA" "$bin/compute-agent" run /var/lib/$instance-peer/identity /run/$instance/worker.sock
fi
if [ "${POOL_DEMO_ROTATION:-no}" = yes ]; then
  identity="/var/lib/$instance-peer/identity"
  for t in $(seq 1 30); do [ -f "$identity/rotation.pending" ] || break; sleep 1; done
  test ! -e "$identity/rotation.pending"
  test -s "$identity/identity.pem"
  sudo -u pooldemo curl -fsS --max-time 5 --cert "$identity/identity.pem" --cacert "$POOL_CA" "$POOL_URL/v1/node/leases" >/dev/null
fi
# Wait for the signed hardware report before approving the disposable fixture.
python3 "$scripts/approve-demo-capacity.py" "$(cat node)"
if [ "$app_only" = yes ]; then
  printf 'Private coordinator ready on %s. Submissions are delegated to the client.\n' "$POOL_URL"
  exit 0
fi
printf 'alpha beta\ngamma\n' > input.txt
export POOL_TOKEN_FILE="$root/consumer.token"
compute-cli peer-init
compute-cli peer-trust "/var/lib/$instance-peer/identity/peer/peer.pub"
systemd-run --quiet --unit="$instance"-consumer --setenv=POOL_ALLOWED_PRIVATE_PEERS="$POOL_ALLOWED_PRIVATE_PEERS" --setenv=POOL_PEER_BIND="$POOL_PEER_BIND" --setenv=POOL_PEER_DIR="$POOL_PEER_DIR" --setenv=POOL_TOKEN_FILE="$POOL_TOKEN_FILE" --setenv=POOL_URL="$POOL_URL" --setenv=POOL_CA="$POOL_CA" "$bin/compute-cli" peer-serve
for t in $(seq 1 30); do test -f "$POOL_PEER_DIR/address.json" && break; sleep 1; done
test -f "$POOL_PEER_DIR/address.json" || { echo 'Consumer peer did not come online.' >&2; exit 1; }
if [ -n "$gpu" ]; then
  set -- --jobs "${POOL_DEMO_GPU_JOBS:-1}"
  if [ -n "$second_gpu" ]; then set -- --second-gpu "$second_gpu"; fi
  POOL_NETWORK_SCOPE=private-lan POOL_PUBLIC_PEERS=deny \
    python3 -I -B "$scripts/check-gpu-mcp.py" --pool demo --gpu "$gpu" \
      "$@" \
      --vram-mib "${POOL_DEMO_GPU_VRAM_MIB:-4096}" --receipt "$root/vector-receipt.json"
  python3 -I -B - "$gpu" "$second_gpu" "$instance" "$POOL_PEER_DIR" <<'PY'
import json
from pathlib import Path
import subprocess
import sys
from uuid import UUID

gpu, second_gpu, instance, peer = sys.argv[1:]
qual_dir = Path("/etc/compute-pool/nvidia-qualification")
qualified = {card: json.loads((qual_dir / f"{card}.json").read_text())
             for card in (gpu, second_gpu) if card}
receipt = json.loads(Path("vector-receipt.json").read_text())
jobs = receipt.get("jobs", [receipt])
keys = Path("/etc") / instance
for index, job in enumerate(jobs, 1):
    suffix = "" if len(jobs) == 1 else f"-{index}"
    trace = Path(f"vector-trace{suffix}.json")
    verification = Path(f"vector-verification{suffix}.json")
    with trace.open("wb") as handle:
        subprocess.run(["compute-cli", "trace", str(UUID(job["attempt"]))],
                       stdout=handle, timeout=40, check=True)
    with verification.open("wb") as handle:
        subprocess.run(
            ["compute-cli", "verify-trace", trace, "--server", keys / "dispatch.pub",
             "--publisher", keys / "publisher.pub", "--supervisor", "supervisor.pub",
             "--consumer", Path(peer) / "peer.pub"],
            stdout=handle, timeout=30, check=True,
        )
    proof = json.loads(verification.read_text())
    if not (
        proof["dispatch_and_publisher_verified"]
        and proof["supervisor_signed_execution"]
        and proof["consumer_signed_acceptance"]
        and proof["validated_transfer"]
        and proof["confirmed_transfers_on_page"]
        and proof["gpu"]["allocated_us"] > 0
    ):
        raise SystemExit("The GPU result lacks a verified execution and delivery trace")
    if qualified[proof["gpu"]["uuid"]].get("shared", False) and (
        proof["gpu"]["covered_us"] != 0 or proof["gpu"]["active_pct_us"] != 0
    ):
        raise SystemExit("Shared GPU reported attributable activity")
PY
fi
compute-cli put input.txt > input.json
python3 - <<'PY'
import json,pathlib
sha=json.loads(pathlib.Path('input.json').read_text())['sha256']
j=dict(version=1,template='line-stats',template_version=1,tasks=[dict(input_sha256=sha,parameters={'kind':'line-stats'})],concurrency=1,retries=0,timeout_s=180,max_start_delay_s=120,resources=dict(cpu_millis=1000,ram_mib=256,scratch_mib=8,gpus=0),pool='demo',isolation='runsc-cpu-v1',quote=dict(asset='owner',meter='cpu-v1',cpu_rate=0,gpu_rate=0,budget=0),max_output_bytes=1024)
pathlib.Path('job.json').write_text(json.dumps(j))
PY
sh "$scripts/run-demo-jobs.sh"
if [ -f "$init/media-review.json" ]; then
    sh "$scripts/check-media.sh" "$init/media.json" "$init/tone.wav"
fi
if [ "${POOL_DEMO_CPU_MCP:-no}" = yes ]; then
    python3 "$scripts/check-cpu-mcp.py" --receipt cpu-mcp-receipt.json
fi
if [ "${POOL_DEMO_SCHEDULE:-}" = yes ]; then
    sh "$scripts/check-schedule.sh"
fi
