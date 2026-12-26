#!/bin/sh
# Run after local enrollment and host qualification.
set -eu
cd "$(dirname "$0")"
[ "$(uname -s)" = Linux ] || { echo 'Provider mode requires a qualified Linux host.' >&2; exit 1; }
: "${POOL_AGENT_UID:=$(id -u compute-pool)}" "${POOL_AGENT_GID:=$(id -g compute-pool)}"
for value in "$POOL_AGENT_UID" "$POOL_AGENT_GID"; do
  case "$value" in ''|*[!0-9]*) echo 'The provider service needs a numeric UID and GID.' >&2; exit 1;; esac
  [ "$value" -gt 0 ] || { echo 'Use a dedicated unprivileged provider service account.' >&2; exit 1; }
done
export POOL_AGENT_UID POOL_AGENT_GID
if systemctl is-active --quiet compute-pool-agent.service; then
  echo 'Drain the native poller and stop compute-pool-agent.service before switching it to Docker.' >&2
  exit 1
fi
. ./docker-local.sh
require_provider_engine
compose() { local_compose compose.provider.yaml "$@"; }
compose version >/dev/null || { echo 'Install the Docker Compose v2 plugin and try again.' >&2; exit 1; }
source_checkout=false
if [ -f Dockerfile ] && [ -f Cargo.toml ]; then
    source_checkout=true
else
    [ -f provider-image.tar.gz ] || { echo 'Incomplete offline kit: missing provider-image.tar.gz. Extract the verified provider archive again.' >&2; exit 1; }
  . ./provider-image.sh
  load_offline_provider reuse
fi
export POOL_PROVIDER_IMAGE="${POOL_PROVIDER_IMAGE:-compute-pool-provider:local}"
compose config --quiet
if [ "$source_checkout" = true ]; then
    if ! image_id=$(local_docker image inspect --format '{{.Id}}' -- "$POOL_PROVIDER_IMAGE" 2>/dev/null); then
        if [ "$POOL_PROVIDER_IMAGE" != compute-pool-provider:local ]; then
            echo 'Provider image missing from this Docker engine. Load the selected image or use the offline kit.' >&2
            exit 1
        fi
        image_id=$(local_build_image_id provider "$POOL_PROVIDER_IMAGE")
    fi
    valid_image_id "$image_id" || { echo 'Docker returned an invalid provider image ID.' >&2; exit 1; }
    export POOL_PROVIDER_IMAGE="$image_id"
fi
probe_worker() {
    if running=$(compose ps --status running -q provider) && [ -n "$running" ] &&
        desired=$(compose config --hash provider) && [ -n "$desired" ] &&
        current=$(local_docker inspect --type container --format '{{.Config.Image}} provider {{index .Config.Labels "com.docker.compose.config-hash"}}' "$running") &&
        [ "$current" = "$POOL_PROVIDER_IMAGE $desired" ]; then
        compose exec -T provider /usr/local/bin/compute-agent worker-health /run/compute-pool/worker.sock
    else
        compose run --pull never --rm --no-deps -T provider worker-health /run/compute-pool/worker.sock
    fi
}
if ! probe_worker >/dev/null; then
  echo 'Check the compute-pool-helper service and socket permissions. Use the image, host helper and launcher from the same release.' >&2
  echo 'If the helper restarted, see "Recover the helper connection" in PROVIDER-DOCKER.md before replacing a running poller.' >&2
  exit 1
fi
compose up -d --no-build --pull never
