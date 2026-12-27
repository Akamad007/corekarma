#!/bin/sh
# Exercise a disposable coordinator image and PostgreSQL under Docker Compose.
set -eu
umask 077
# Keep assertions enabled in subprocesses, including the restore rehearsal.
unset PYTHONOPTIMIZE PYTHONPATH PYTHONHOME
export PYTHONNOUSERSITE=1 PYTHONDONTWRITEBYTECODE=1

repo=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
release_name=
if [ "$#" != 0 ]; then
  if [ "$#" != 4 ] || { [ "$1" != --release ] && [ "$1" != --check-only ]; } || [ -z "$4" ]; then
    echo "Usage: $0 [--release|--check-only TRUSTED_RELEASE_PUBLIC_KEY RELEASE_DIRECTORY ARCHIVE_NAME]" >&2
    exit 2
  fi
  release_name=$4
fi
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
if [ -n "$release_name" ]; then
  mode=$1
  shift
  verifier="$repo/scripts/verify-release.sh"
  if [ "$mode" = --check-only ]; then
    sh "$verifier" "$@" --install-server "$scratch/install"
  else
    # Exercise the two-file handoff without exposing the rest of the release to the installer.
    mkdir "$scratch/offline"
    installer="$scratch/offline/install-server.pyz"
    sh "$verifier" "$@" --package-server "$installer"
    sh "$verifier" "$@" --stage "$scratch/offline"
    python3 -I "$installer" --destination "$scratch/install"
  fi
  kit="$scratch/install/compute-pool-server"
  python3 -E -s -B "$repo/scripts/check-server-candidate.py" "$kit"
  if [ "$mode" = --check-only ]; then exit 0; fi
fi
if [ -n "${DOCKER_CONTEXT:-}" ]; then
    engine=$(docker context inspect "$DOCKER_CONTEXT" --format '{{.Endpoints.docker.Host}}')
else
    engine=${DOCKER_HOST:-$(docker context inspect --format '{{.Endpoints.docker.Host}}')}
fi
case "$engine" in
    unix:///?*) ;;
    *) echo 'Run the container check on a local Docker Engine.' >&2; exit 1 ;;
esac
unset DOCKER_CONTEXT
export DOCKER_HOST="$engine"
project="pool-check-$(python3 -I -c 'import uuid; print(uuid.uuid4().hex)')"
export COMPOSE_PROJECT_NAME="$project"
compose_file="$repo/compose.container.yaml"
export POOL_SERVER_IMAGE="${POOL_CONTAINER_SMOKE_IMAGE:-compute-pool-server:$project}"
export POOL_CONTAINER_SECRETS_DIR="$scratch/.local/container"
export POOL_BIND_ADDRESS=127.0.0.1 POOL_PORT=0 POOL_TLS_HOST=localhost POOL_ALLOW_SIGNUP=0
export POOL_RECOVERY_SECONDS=180

compose() {
  docker compose --project-name "$project" --env-file /dev/null --file "$compose_file" "$@"
}
stage='Compose startup'
cleanup() {
  rc=$?
  if [ "$rc" -ne 0 ]; then
    echo "Container check failed during $stage (exit $rc)." >&2
    compose ps --all >&2 || :
    compose logs --no-color --tail 30 server migrate >&2 || :
    failed_server=$(compose ps --all --quiet server 2>/dev/null) || failed_server=
    if [ -n "$failed_server" ]; then
      docker inspect --format '{{json .State.Health}}' "$failed_server" >&2 || :
    fi
  fi
  trap - EXIT
    if ! compose down --volumes --timeout 5 >/dev/null 2>&1; then
    echo "Could not clean up disposable project $project." >&2
    rc=1
  fi
  if [ -z "$release_name" ] && [ -z "${POOL_CONTAINER_SMOKE_IMAGE:-}" ]; then
        docker image rm "$POOL_SERVER_IMAGE" >/dev/null 2>&1 || :
    fi
    rm -rf -- "$scratch" || rc=1
  exit "$rc"
}
trap cleanup EXIT

# Public Ed25519 key from RFC 8032's first test vector.
printf '%s\n' d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a >"$scratch/publisher.pub"
if [ -n "$release_name" ]; then
  compose_file="$kit/compose.container.yaml"
  export POOL_CONTAINER_SECRETS_DIR="$kit/.local/container"
  POOL_PORT=$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
  export POOL_PORT
  external_image=$(python3 "$kit/start-container.py" --external-image-id)
  test "$external_image" = "$(python3 "$kit/start-container.py" --external-image-id)"
  POOL_SERVER_IMAGE="$external_image" POOL_STATE="$scratch" POOL_PUBLISHER_FILE="$scratch/publisher.pub" \
    DATABASE_URL=postgresql://db.invalid/pool POOL_DATABASE_USER=pool_runtime \
    POOL_DATABASE_CA_FILE="$scratch/ca.pem" POOL_DATABASE_PASSWORD_FILE="$scratch/password" \
    docker compose --env-file /dev/null -f "$kit/compose.external.yaml" config --format json >"$scratch/external.json"
  python3 -I - "$scratch/external.json" "$external_image" <<'PY'
import json, sys
with open(sys.argv[1]) as handle:
    services = json.load(handle)["services"]
assert set(services) == {"server"}
server = services["server"]
assert server["image"] == sys.argv[2] and server["pull_policy"] == "never"
assert server["command"][:2] == ["--require-runtime-role", "serve"]
assert [port["host_ip"] for port in server["ports"]] == ["127.0.0.1"]
assert server["read_only"] and server["user"] == "10001:10001"
print("PASS external Compose uses only the verified coordinator on loopback with the runtime role")
PY
  python3 "$kit/start-container.py" --check-images
  test ! -e "$POOL_CONTAINER_SECRETS_DIR"
  project_containers=$(compose ps --all --quiet)
  project_volumes=$(docker volume ls --quiet --filter "label=com.docker.compose.project=$project")
  test -z "$project_containers"
  test -z "$project_volumes"
  python3 "$kit/start-container.py" --bundle "$scratch/publisher.pub" --export-ca "$scratch/verified-ca.pem"
else
  (cd "$scratch" && python3 "$repo/scripts/init-local.py" --container-publisher publisher.pub)
  if [ -n "${POOL_CONTAINER_SMOKE_IMAGE:-}" ]; then
    compose up -d --no-build --wait --wait-timeout 120
  else
    compose up -d --build --wait --wait-timeout 120
  fi
fi
stage='container discovery'
container_id() {
  id=$(compose ps --all --quiet "$1") || return 1
  case "$id" in
    ''|*[!0-9a-f]*) echo "Expected one container for $1." >&2; return 1 ;;
  esac
  printf '%s\n' "$id"
}
server=$(container_id server)
database=$(container_id db)
migrator=$(container_id migrate)
stage='release identity checks'
if [ -n "$release_name" ]; then
    pin=$(cat "$kit/.local/container/ca.sha256")
    configured_pin=$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$server" |
        sed -n 's/^POOL_EXPECTED_CA_SHA256=//p')
    test "$pin" = "$configured_pin"
    docker inspect --format '{{json .Config.Cmd}}' "$server" |
      python3 -I -c 'import json, sys; sys.exit(json.load(sys.stdin)[-2:] != ["--expected-ca-sha256", sys.argv[1]])' "$pin"
    running_image=$(docker inspect --format '{{.Config.Image}}' "$server")
    wrong_pin=$(printf '%064d' 0)
    if docker run --rm --pull never --network none --read-only --cap-drop ALL \
        --mount "type=volume,source=${project}_coordinator,target=/state,readonly" \
        "$running_image" serve --pki /state/pki --publisher /unavailable --bind 127.0.0.1:9443 \
        --init-host localhost --expected-ca-sha256 "$wrong_pin" >"$scratch/wrong-ca.log" 2>&1; then
        echo 'The coordinator started with a mismatched CA fingerprint.' >&2
        exit 1
    fi
    grep -q 'coordinator CA differs from the saved fingerprint' "$scratch/wrong-ca.log"
    if docker run --rm --pull never --network none --read-only --cap-drop ALL \
        "$running_image" serve --pki /state/pki --publisher /unavailable --bind 127.0.0.1:9443 \
        --init-host localhost --expected-ca-sha256 "$pin" >"$scratch/missing-ca.log" 2>&1; then
        echo 'The coordinator initialized missing PKI on a pinned launch.' >&2
        exit 1
    fi
    grep -q 'open pinned coordinator CA' "$scratch/missing-ca.log"
    echo 'PASS coordinator recorded a durable startup pin and refused wrong or absent CA before opening PostgreSQL'
  test "$external_image" = "$running_image"
  python3 -I - "$kit/release.json" "$(docker inspect -f '{{.Image}} {{.Config.Image}}' "$server")" \
        "$(docker inspect -f '{{.Image}} {{.Config.Image}}' "$database")" <<'PY'
import json, sys
with open(sys.argv[1]) as handle:
    records = json.load(handle)["images"]
for service, pair in zip(("server", "postgres"), sys.argv[2:], strict=True):
    actual, reference = pair.split()
    if actual != reference or actual not in (records[service]["config"], records[service]["manifest"]):
        sys.exit(f"The running {service} container does not use its verified image ID.")
PY
fi
stage='container isolation and migration checks'
# Inspect structured engine state. Never log the full inspection or environment.
internal=$(docker network inspect --format '{{json .Internal}}' "${project}_database")
docker container inspect "$server" "$database" "$migrator" |
  python3 -I -B "$repo/scripts/check-container-state.py" "$internal"
stage='PostgreSQL runtime permissions'
compose exec -T db psql -U pool_runtime -d pool -XqAt -v ON_ERROR_STOP=1 \
    < "$repo/scripts/check-container-role.sql"
stage='CA export'
docker cp "$server:/state/pki/ca.pem" "$scratch/ca.pem"
if [ -n "$release_name" ]; then
  python3 -I - "$scratch/verified-ca.pem" "$scratch/ca.pem" "$pin" <<'PY'
import hashlib, ssl, sys
from pathlib import Path
for path in sys.argv[1:3]:
    der = ssl.PEM_cert_to_DER_cert(Path(path).read_text())
    if hashlib.sha256(der).hexdigest() != sys.argv[3]:
        sys.exit("The exported or running coordinator CA differs from the installation pin.")
PY
fi
stage='image notices and SBOM'
docker cp "$server:/usr/share/doc/compute-pool" "$scratch/docs"
docker cp "$server:/usr/local/bin/compute-server" "$scratch/compute-server"
elf_hash=$(sha256sum "$scratch/compute-server")
runtime=$(docker inspect --format '{{ index .Config.Labels "io.compute-pool.runtime" }}' "$server")
python3 -I - "$scratch/docs" "${elf_hash%% *}" "$repo" "$runtime" <<'PY'
import hashlib
import json
import sys
import tarfile
from pathlib import Path

docs, repo = Path(sys.argv[1]), Path(sys.argv[3])
bom = json.loads((docs / "SBOM.cdx.json").read_text())
subject = bom["metadata"]["component"]
assert subject["name"] == "compute-server"
assert subject["hashes"] == [{"alg": "SHA-256", "content": sys.argv[2]}]
props = {item["name"]: item["value"] for item in bom["metadata"]["properties"]}
archive = docs / "notices.tar.gz"
assert hashlib.sha256(archive.read_bytes()).hexdigest() == props["compute-pool:notices-sha256"]
assert hashlib.sha256((repo / "Cargo.lock").read_bytes()).hexdigest() == props["compute-pool:cargo-lock-sha256"]
static = sys.argv[4] == "static-musl"
assert props["compute-pool:target-triple"].endswith("-linux-musl" if static else "-linux-gnu")
listed = {component["name"] for component in bom["components"]}
assert {"compute-server", "compute-protocol", "axum", "server-signin.js"} <= listed
npm = {component["name"] for component in bom["components"] if component.get("purl", "").startswith("pkg:npm/")}
assert npm == {"react", "react-dom", "scheduler"}, npm
assert "proptest" not in listed
with tarfile.open(archive) as notices:
    if static:
        assert notices.getmember("musl-COPYRIGHT").size > 0
    assert notices.getmember("rust/COPYRIGHT-library.html").size > 0
    assert notices.getmember("cargo/crc-catalog-2.5.0/LICENSES/MIT.txt").size > 0
    frontend = repo / "crates/compute-server/src/console/generated/server-signin.license.md"
    assert notices.extractfile("frontend-LICENSES.md").read() == frontend.read_bytes()
PY
stage='loopback HTTPS readiness'
address=$(compose port server 9443)
case "$address" in 127.0.0.1:*) ;; *) exit 1 ;; esac
port=${address##*:}
if [ -n "$release_name" ]; then
  python3 "$kit/start-container.py" --check-images
  test "$(compose ps -q server)" = "$server"
  test "$(compose ps -q db)" = "$database"
fi
test "$(curl --fail --silent --show-error --max-time 5 --cacert "$scratch/ca.pem" "https://localhost:$port/ready")" = ready
if docker exec -e POOL_TLS_HOST=wrong-name.invalid "$server" \
    /usr/local/bin/compute-server health-check --ca /state/pki/ca.pem >/dev/null 2>&1; then
 echo 'The coordinator health check accepted the wrong TLS identity.' >&2
 exit 1
fi
# Exercise reconnection in the original process. A full Compose up can
# recreate the coordinator and move its dynamically assigned HTTPS port.
stage='stopping PostgreSQL'
started=$(docker inspect -f '{{.State.StartedAt}}' "$server")
compose stop db
stage='readiness during PostgreSQL outage'
status=$(curl --silent --show-error --max-time 6 --cacert "$scratch/ca.pem" \
  --output /dev/null --write-out '%{http_code}' "https://localhost:$port/ready")
if [ "$status" != 503 ]; then
  echo "Expected HTTP 503 while PostgreSQL was stopped, got $status." >&2
  exit 1
fi
if docker exec "$server" /usr/local/bin/compute-server health-check --ca /state/pki/ca.pem >/dev/null 2>&1; then
  echo 'The coordinator health check succeeded while PostgreSQL was stopped.' >&2
  exit 1
fi
stage='restarting only PostgreSQL'
docker start "$database" >/dev/null
stage='waiting for coordinator reconnection'
deadline=$(( $(date +%s) + 120 ))
while :; do
  health=$(docker inspect -f '{{.State.Health.Status}}' "$database" "$server")
  if [ "$health" = "$(printf 'healthy\nhealthy')" ] &&
     body=$(curl --fail --silent --max-time 5 --cacert "$scratch/ca.pem" "https://localhost:$port/ready") &&
     [ "$body" = ready ]; then
    break
  fi
  if [ "$(date +%s)" -ge "$deadline" ]; then
    echo "Recovery timed out. Database and server health in order: $health" >&2
    exit 1
  fi
  sleep 1
done
stage='verifying coordinator process continuity'
if [ "$(container_id server)" != "$server" ] ||
   [ "$(docker inspect -f '{{.State.StartedAt}}' "$server")" != "$started" ]; then
  echo 'The coordinator was replaced or restarted during database recovery.' >&2
  exit 1
fi
echo 'PASS PostgreSQL outage returned HTTP 503 and the same coordinator recovered'
stage='checking sign-in bundle after recovery'
curl --fail --silent --show-error --max-time 5 --cacert "$scratch/ca.pem" \
  "https://localhost:$port/server-signin.js" -o "$scratch/server-signin.js"
cmp "$scratch/server-signin.js" "$repo/crates/compute-server/src/console/generated/server-signin.js"
stage='administrator creation and access checks'
account=$(compose exec -T server /usr/local/bin/compute-server account --name image-check)
python3 -I -c 'import secrets; print(secrets.token_urlsafe(24))' >"$scratch/admin-password"
compose exec -T server compute-server console-password --account "$account" \
  --password-stdin --admin <"$scratch/admin-password"
# A failed reset must leave both the only administrator and its password intact.
for option in "" "--demote"; do
  if compose exec -T server compute-server console-password --account "$account" \
    --password-stdin ${option:+"$option"} <"$scratch/admin-password" 2>"$scratch/refusal"; then
    echo "An unsafe administrator password change succeeded" >&2
    exit 1
  fi
  grep -q administrator "$scratch/refusal"
done
if compose exec -T server compute-server account-access "$account" disabled 2>"$scratch/refusal"; then
  echo "The last administrator was suspended without an explicit override" >&2
  exit 1
fi
grep -q 'last enabled administrator' "$scratch/refusal"
stage='console integration'
python3 "$repo/scripts/check-container-console.py" "$scratch" "$port"
# docker cp cannot reliably read the running process's /tmp tmpfs. Use
# the same disposable volume as the CA, outside the backed-up pki directory.
# The CLI creates the token exclusively with mode 0600. Cleanup removes
# both the project volume and private scratch directory on success or failure.
stage='issuing scoped metrics token'
metrics_path=/state/metrics.token
compose exec -T server compute-server token --account "$account" --scope metrics --out "$metrics_path"
stage='copying scoped metrics token'
docker cp "$server:$metrics_path" "$scratch/metrics.token"
stage='scraping scoped metrics over HTTPS'
python3 -I - "$scratch" "$port" <<'PY'
from contextlib import closing
from http.client import HTTPSConnection
from pathlib import Path
import re, ssl, sys
root = Path(sys.argv[1])
tls = ssl.create_default_context(cafile=root / "ca.pem")
token = (root / "metrics.token").read_text().strip()
if not re.fullmatch(r"[0-9a-f]{64}", token):
    sys.exit("Invalid metrics token file")
with closing(HTTPSConnection("localhost", int(sys.argv[2]), context=tls, timeout=6)) as client:
    client.request("GET", "/metrics", headers={"Authorization": "Bearer " + token})
    response = client.getresponse()
    if response.status != 200:
        sys.exit(f"Metrics request returned HTTP {response.status}")
    if response.getheader("Cache-Control") != "no-store":
        sys.exit("Missing no-store on metrics response")
    raw = response.read(8193)
    if len(raw) > 8192 or token.encode() in raw:
        sys.exit("Metrics response exceeded size or secrecy limit")
    samples = raw.splitlines()
    for metric in ("allocations", "policy_denials_total", "payment_operations_requiring_reconciliation"):
        if f"compute_pool_{metric} 0".encode() not in samples:
            sys.exit(f"Expected a zero sample for {metric}")
print("PASS scoped metrics over HTTPS with restricted database grants")
PY
stage='checking coordinator image size'
running_image=$(docker inspect --format '{{.Config.Image}}' "$server")
docker image inspect --format 'Coordinator image bytes: {{.Size}}' "$running_image"
limit=64
if [ "$runtime" = static-musl ]; then limit=32; fi
stage='runtime footprint'
docker export "$server" | python3 "$repo/scripts/check-runtime-footprint.py" compute-server "$limit" \
  --absent bin/sh --absent usr/bin/sh --absent usr/bin/bash --absent src \
  --absent usr/bin/apt-get --absent usr/bin/dpkg --absent usr/bin/python3 \
  --absent usr/bin/node --absent usr/local/bin/cargo --absent var/run/docker.sock
stage='shutdown and restart'
compose stop
test "$(docker inspect -f '{{.State.ExitCode}} {{.State.OOMKilled}}' "$server")" = '0 false'
if [ -n "$release_name" ]; then
  python3 "$kit/start-container.py" --bundle "$scratch/publisher.pub"
else
  compose up -d --no-build --wait --wait-timeout 120
fi
server=$(compose ps -q server)
test "$(docker inspect -f '{{.State.Health.Status}}' "$server")" = healthy
docker cp "$server:/state/pki/ca.pem" "$scratch/ca-after.pem"
cmp "$scratch/ca.pem" "$scratch/ca-after.pem"
test "$(compose exec -T db psql -U pool -d pool -XqAt -c "SELECT id FROM accounts WHERE name='image-check'")" = "$account"
compose exec -T db psql -U pool -d pool -XqAt -v ON_ERROR_STOP=1 \
    -c "SELECT version, encode(checksum, 'hex'), success FROM _sqlx_migrations ORDER BY version" \
    > "$scratch/applied-migrations"
python3 "$repo/scripts/check_migrations.py" --applied "$scratch/applied-migrations"
# Membership alone must never issue sharing credits.
compose exec -T server compute-server pool-member "$account" restore-check
compose exec -T server compute-server migrate --check
compose exec -T server compute-server reconcile-credits
stage='backup and restore'
sh "$repo/scripts/check-container-restore.sh" "$project" "$compose_file" "$scratch"
printf '%s\n' 'PASS private PostgreSQL, verified TLS readiness, clean coordinator shutdown, sign-in, and persisted PKI and account'
