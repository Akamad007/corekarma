# Sourced by the POSIX launchers. Context inspection only reads Docker CLI metadata.
command -v docker >/dev/null || { echo 'Install Docker Desktop or Docker Engine with Compose.' >&2; exit 1; }

if [ -n "${POOL_PEER_LAN_IP:-}" ] && ! awk 'BEGIN {
    if (split(ENVIRON["POOL_PEER_LAN_IP"], octet, /[.]/) != 4) exit 1
    for (i = 1; i <= 4; i++) {
        if (octet[i] !~ /^(0|[1-9][0-9]?[0-9]?)$/ || octet[i] > 255) exit 1
    }
    if (!(octet[1] == 10 || (octet[1] == 172 && octet[2] >= 16 && octet[2] <= 31) ||
          (octet[1] == 192 && octet[2] == 168))) exit 1
    port = ENVIRON["POOL_PEER_LAN_PORT"]
    if (port != "" && (port !~ /^[1-9][0-9]*$/ || port > 65535)) exit 1
}' </dev/null; then
    echo 'Set POOL_PEER_LAN_IP to a private IPv4 address and POOL_PEER_LAN_PORT to a valid UDP port.' >&2
    exit 1
fi
pool_engine=$(docker context inspect --format '{{.Endpoints.docker.Host}}') || {
    echo 'Cannot resolve the selected Docker context.' >&2
    exit 1
}
case "$pool_engine" in
    unix:////*) echo 'Select a local Docker context with a Unix socket.' >&2; exit 1 ;;
    unix:///?*) ;;
    *) echo 'Select a local Docker context with a Unix socket.' >&2; exit 1 ;;
esac
unset DOCKER_CONTEXT BUILDKIT_HOST
export DOCKER_HOST="$pool_engine"
# Restrict checkout builds to this engine even when the user's selected builder is remote.
export BUILDX_BUILDER=default

# A concurrent "docker context use" must not redirect subsequent commands.
local_docker() { docker --host "$pool_engine" "$@"; }

# The native supervisor always uses this socket. Only aliases of the same
# socket can safely share its image store and container lifecycle.
require_provider_engine() {
    supervisor_engine=unix:///var/run/docker.sock
    if [ "$pool_engine" != "$supervisor_engine" ] &&
        ! [ "${pool_engine#unix://}" -ef /var/run/docker.sock ]; then
        echo 'Select the provider supervisor Docker context at unix:///var/run/docker.sock before installing or starting.' >&2
        return 1
    fi
    pool_engine=$supervisor_engine
    export DOCKER_HOST="$pool_engine"
}

valid_image_id() {
    [ "${#1}" -eq 71 ] && printf '%s\n' "$1" | LC_ALL=C grep -Eq '^sha256:[0-9a-f]{64}$'
}

# Buildx writes an identity for this invocation even if another checkout builds the same tag.
# Keep progress on stderr so callers capture only the validated immutable Docker image ID.
local_build_image_id() (
    case "$1" in desktop|provider) ;; *) return 1 ;; esac
    command -v python3 >/dev/null || { echo 'Install Python 3 to read the local Buildx result.' >&2; return 1; }
    pool_build_dir=$(mktemp -d) || return 1
    trap 'rm -f -- "$pool_build_dir/build.json" "$pool_build_dir/image.ids"; rmdir -- "$pool_build_dir"' EXIT
    local_docker buildx build --builder default --load --target "$1" \
        --tag "$2" --metadata-file "$pool_build_dir/build.json" . >&2 || return 1
    python3 -I - "$pool_build_dir/build.json" > "$pool_build_dir/image.ids" <<'PYTHON' || return 1
import json
import re
import sys

with open(sys.argv[1], encoding="utf-8") as source:
    metadata = json.load(source)
identities = [metadata.get("containerimage.digest")]
# An OCI index can contain attestations and has no single image config.
if "containerimage.config.digest" in metadata:
    identities.append(metadata["containerimage.config.digest"])
if not all(isinstance(value, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", value) for value in identities):
    sys.exit("The build returned an incomplete or invalid image ID.")
print(*identities, sep="\n")
PYTHON
    local_offline_image_id "$2" "$pool_build_dir/image.ids"
)

# The classic engine and containerd store can use different immutable IDs.
# Only return an ID recorded for this specific build or verified archive.
local_offline_image_id() {
    while IFS= read -r pool_expected_id; do
        valid_image_id "$pool_expected_id" || continue
        pool_loaded_id=$(local_docker image inspect --format '{{.Id}}' "$pool_expected_id" 2>/dev/null) || continue
        if [ "$pool_expected_id" = "$pool_loaded_id" ]; then
            printf '%s\n' "$pool_loaded_id"
            return 0
        fi
    done < "$2"
    echo "Docker did not expose a verified image ID for $1." >&2
    return 1
}

pool_compose_checked=
kit_compose() {
    pool_compose_file=$1
    shift
    if [ -n "${POOL_PEER_LAN_IP:-}" ]; then
        set -- -f "${pool_compose_file%.yaml}.lan.yaml" "$@"
    fi
    local_docker compose -f "$pool_compose_file" "$@"
}

local_compose() {
    if [ "${pool_compose_checked:-}" != "$1" ] &&
       { [ -e .env ] || [ -L .env ] || [ -n "${COMPOSE_ENV_FILES:-}" ]; }; then
        pool_compare_error='Stored Compose settings differ from the explicit environment. Export the original COMPOSE_PROJECT_NAME and required POOL_* settings to keep your existing volumes and network policy, then retry.'
        pool_previous=$(kit_compose "$1" config --format json 2>/dev/null) &&
            pool_explicit=$(COMPOSE_ENV_FILES= COMPOSE_DISABLE_ENV_FILE=1 kit_compose "$1" config --format json 2>/dev/null) &&
            [ -n "$pool_previous" ] && [ "$pool_previous" = "$pool_explicit" ] || {
                echo "$pool_compare_error" >&2; return 1
            }
        unset pool_previous pool_explicit
        pool_compose_checked=$1
    fi
    # An inherited prune setting can delete services from other Compose files on up.
    COMPOSE_REMOVE_ORPHANS=0 COMPOSE_ENV_FILES= COMPOSE_DISABLE_ENV_FILE=1 kit_compose "$@"
}
