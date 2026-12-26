#!/bin/sh
set -eu
umask 077
repo=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
. "$repo/docker-local.sh"
tmp=$(mktemp -d)
id="pool-client-check-$(python3 -c 'import secrets; print(secrets.token_hex(8))')"
desktop=${POOL_DESKTOP_SMOKE_IMAGE:-compute-pool-client:$id}
provider=${POOL_PROVIDER_SMOKE_IMAGE:-compute-pool-provider:$id}
export POOL_CLIENT_IMAGE="$desktop"
unset POOL_PUBLIC_PEERS POOL_ALLOWED_PRIVATE_PEERS POOL_DENIED_PEER_NETWORKS POOL_RELAY_URL POOL_RELAY_IPS
compose() { local_docker compose --env-file /dev/null -p "$id" -f "$repo/compose.yaml" "$@"; }
check_compose() {
    POOL_NETWORK_SCOPE=operator-routes POOL_PUBLIC_PEERS=allow \
        POOL_RELAY_URL=https://relay.invalid POOL_RELAY_IPS=192.0.2.1 \
        POOL_URL=https://localhost:9443 POOL_CA=/fixture/ca.pem POOL_AGENT_UID=10001 POOL_AGENT_GID=10001 \
        local_docker compose --env-file /dev/null -f "$repo/$1" config --format json >"$tmp/model.json"
    python3 - "$tmp/model.json" "$2" <<'PY'
import json, sys
from pathlib import Path
service = json.loads(Path(sys.argv[1]).read_text())["services"][sys.argv[2]]
settings = service["environment"]
assert settings["POOL_NETWORK_SCOPE"] == "private-lan"
assert settings["POOL_PUBLIC_PEERS"] == "deny"
assert not any(name.startswith("POOL_RELAY_") for name in settings)
assert service["logging"] == {
    "driver": "local",
    "options": {"max-size": "4m", "max-file": "2", "compress": "true"},
}
if sys.argv[2] == "client":
    assert service["healthcheck"]["test"] == ["CMD", "/usr/local/bin/compute-cli", "desktop-health"]
PY
}
project_started=false
footprint_container=
cleanup() {
    result=$?
    trap - EXIT
    if [ -n "$footprint_container" ]; then
        local_docker rm "$footprint_container" >/dev/null || result=1
    fi
    if [ "$project_started" = true ]; then
        # Detached one-off containers can survive an interrupted Compose run.
        local_docker rm -f "$id" >/dev/null 2>&1 || :
        compose down --volumes || result=1
        for kind in container volume network; do
            case "$kind" in container) flags=-aq ;; *) flags=-q ;; esac
            if ! remaining=$(local_docker "$kind" ls "$flags" --filter "label=com.docker.compose.project=$id") ||
               [ -n "$remaining" ]; then
                echo "Could not verify $kind cleanup for smoke project $id." >&2
                result=1
            fi
        done
    fi
    if [ -z "${POOL_DESKTOP_SMOKE_IMAGE:-}" ]; then local_docker image rm "$desktop" >/dev/null 2>&1 || :; fi
    if [ -z "${POOL_PROVIDER_SMOKE_IMAGE:-}" ]; then local_docker image rm "$provider" >/dev/null 2>&1 || :; fi
    rm -rf -- "$tmp"
    exit "$result"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
runtime_mib=$(PYTHONPATH="$repo/scripts" python3 -c 'from release_evidence import MAX_RUNTIME_MIB; print(MAX_RUNTIME_MIB)')
check_compose compose.yaml client
check_compose compose.provider.yaml provider
if [ -z "${POOL_DESKTOP_SMOKE_IMAGE:-}" ] || [ -z "${POOL_PROVIDER_SMOKE_IMAGE:-}" ]; then
  source_digest=$(cd "$repo" && python3 scripts/build_inputs.py)
fi
if [ -z "${POOL_DESKTOP_SMOKE_IMAGE:-}" ]; then
  local_docker build --target desktop --build-arg "POOL_SOURCE_SHA256=$source_digest" -t "$desktop" "$repo"
fi
if [ -z "${POOL_PROVIDER_SMOKE_IMAGE:-}" ]; then
  local_docker build --target provider --build-arg "POOL_SOURCE_SHA256=$source_digest" -t "$provider" "$repo"
fi
for role in desktop provider; do
  case "$role" in
    desktop) image=$desktop; binary=compute-cli; other=compute-agent ;;
    provider) image=$provider; binary=compute-agent; other=compute-cli ;;
  esac
    checked_image=$(local_docker image inspect --format '{{.Id}}' "$image")
    diff_ids=$(local_docker image inspect --format '{{json .RootFS.Layers}}' "$checked_image")
    (local_docker image save "$checked_image" && touch "$tmp/$role-save-complete") |
        python3 "$repo/scripts/check-image-layers.py" "$binary" "$diff_ids" "$runtime_mib"
    test -f "$tmp/$role-save-complete"
    footprint_container=$(local_docker create --pull never --network none --read-only "$checked_image")
  test "$(local_docker inspect --format '{{.Config.User}}' "$footprint_container")" = "10001:10001"
  local_docker export "$footprint_container" | python3 "$repo/scripts/check-runtime-footprint.py" "$binary" "$runtime_mib" \
    --absent bin/sh --absent usr/bin/sh --absent usr/bin/bash --absent src \
    --absent usr/bin/apt-get --absent usr/bin/dpkg --absent usr/bin/python3 \
    --absent usr/bin/node --absent usr/local/bin/cargo --absent var/run/docker.sock \
    --absent "usr/local/bin/$other"
  local_docker cp "$footprint_container:/usr/share/doc/compute-pool" "$tmp/$role-docs"
  local_docker cp "$footprint_container:/usr/local/bin/$binary" "$tmp/$binary"
  local_docker rm "$footprint_container" >/dev/null
  footprint_container=
  arch=$(local_docker image inspect --format '{{.Architecture}}' "$checked_image")
  PYTHONPATH="$repo/scripts" python3 - "$tmp/$role-docs" "$tmp/$binary" "$arch" <<'PYTHON'
import hashlib
import json
from pathlib import Path
import sys
import tarfile

from release_evidence import MAX_RUNTIME_BYTES, elf_sha256
docs, executable = map(Path, sys.argv[1:3])
arch = sys.argv[3]
with executable.open("rb") as stream:
    executable_sha256 = elf_sha256(stream, arch, MAX_RUNTIME_BYTES)

def checksum(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()

assert (docs / "LICENSE").stat().st_size > 0
notices = docs / "notices.tar.gz"
required = {"iroh-peer-egress.patch", "cargo/iroh-1.5.0/LICENSE-BSD3", "rust/COPYRIGHT-library.html", "musl-COPYRIGHT"}
frontend = {"frontend-LICENSES.md", "fflate-LICENSE.txt"}
desktop = executable.name == "compute-cli"
with tarfile.open(notices, "r:gz") as archive:
    entries = set(archive.getnames())
    assert required <= entries
    assert (entries & frontend) == (frontend if desktop else set())

sbom = json.loads((docs / "SBOM.cdx.json").read_text())
metadata = sbom["metadata"]
assert sbom["bomFormat"] == "CycloneDX"
assert metadata["component"]["name"] == executable.name
assert metadata["component"]["hashes"] == [{"alg": "SHA-256", "content": executable_sha256}]
properties = {item["name"]: item["value"] for item in metadata["properties"]}
assert properties["compute-pool:notices-sha256"] == checksum(notices)
npm = {component["name"] for component in sbom["components"] if component.get("purl", "").startswith("pkg:npm/")}
assert npm == ({"react", "react-dom", "scheduler", "fflate"} if desktop else set()), npm
cargo = {component["name"] for component in sbom["components"] if component.get("purl", "").startswith("pkg:cargo/")}
runtime = {"bollard", "nvml-wrapper"}
assert cargo & runtime == (set() if desktop else {"bollard"}), (executable.name, cargo & runtime)
PYTHON
done
local_docker run --rm --pull never --network none --cap-drop ALL --read-only "$provider" --help >/dev/null

project_started=true
compose run --rm -d --no-deps --pull never --name "$id" -p 127.0.0.1::8787 client >/dev/null
test "$(local_docker inspect --format '{{.HostConfig.ReadonlyRootfs}} {{.HostConfig.CapDrop}} {{.Config.User}}' "$id")" = 'true [ALL] 10001:10001'
local_docker inspect --format '{{json .Config.Env}}' "$id" | python3 -c '
import json
import sys

settings = dict(item.split("=", 1) for item in json.load(sys.stdin) if "=" in item)
assert settings["POOL_PUBLIC_PEERS"] == "deny"
assert settings["POOL_NETWORK_SCOPE"] == "private-lan"
'
address=$(local_docker port "$id" 8787/tcp)
case "$address" in 127.0.0.1:*) ;; *) exit 1 ;; esac
port=${address##*:}
for i in $(seq 1 25); do
 if local_docker exec "$id" /usr/local/bin/compute-cli desktop-health >/dev/null 2>&1 &&
    local_docker exec "$id" /usr/local/bin/compute-cli desktop-url >"$tmp/launch" 2>/dev/null; then
    sed -n 's/^Client unlock code: //p' "$tmp/launch" >"$tmp/code"
    break
  fi
  sleep 0.2
done
test -s "$tmp/code"
python3 - "$port" "$tmp/code" <<'PY'
import http.client
import json
from pathlib import Path
import sys
from contextlib import closing

with closing(http.client.HTTPConnection("127.0.0.1", int(sys.argv[1]), timeout=5)) as conn:
    headers = {"Host": "127.0.0.1:8787", "Sec-Fetch-Site": "same-origin", "X-Pool-Session": "1"}
    conn.request("GET", "/session-ready", headers=headers)
    result = conn.getresponse()
    assert result.status == 401, result.status
    result.read()
    data = json.dumps({"code": Path(sys.argv[2]).read_text().strip()})
    conn.request("POST", "/unlock-client", data, headers={**headers, "Content-Type": "application/json", "Origin": "http://127.0.0.1:8787"})
    result = conn.getresponse()
    assert result.status == 204, result.status
    cookie = result.getheader("Set-Cookie").split(";", 1)[0]
    result.read()
    conn.request("GET", "/session-ready", headers={**headers, "Cookie": cookie})
    result = conn.getresponse()
    assert result.status == 200 and json.loads(result.read())["phase"] == "details"
print("PASS exact desktop image opens the locked local dashboard with a real local session")
PY
