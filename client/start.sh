#!/bin/sh
# Run from any directory. Only the local user should receive the unlock code.
set -eu
action=${1-start}
case "$#:$action" in
    0:start|1:start|1:stop|1:remove) ;;
    *) echo 'Usage: start.sh [start|stop|remove]' >&2; exit 2 ;;
esac
cd "$(dirname "$0")"
. ./docker-local.sh
compose() { local_compose compose.yaml "$@"; }
compose version >/dev/null || { echo 'Install the Docker Compose v2 plugin and try again.' >&2; exit 1; }
case "$action" in
    stop) compose stop client; exit 0 ;;
    remove) compose down; exit 0 ;;
esac
platform=$(local_docker info --format '{{.OSType}}/{{.Architecture}}') || {
    echo 'Cannot read the selected local Docker engine. Start Docker and try again.' >&2
    exit 1
}
case "$platform" in
    linux/x86_64|linux/amd64) arch=amd64 ;;
    linux/aarch64|linux/arm64) arch=arm64 ;;
    *) echo "A Linux amd64 or arm64 Docker engine is required." >&2; exit 1 ;;
esac
name="client-linux-$arch.tar.gz"
archive="dist/docker/$name"
# Release kits omit both source manifests. A checkout may retain old packaging output.
if [ ! -f Dockerfile ] || [ ! -f Cargo.toml ]; then
    [ -f "$archive" ] || { echo "Incomplete offline kit for $arch: missing $name. Extract the verified $arch or universal desktop ZIP." >&2; exit 1; }
    [ -f dist/docker/SHA256SUMS ] || { echo 'Incomplete offline kit: missing image checksums. Extract the verified desktop ZIP again.' >&2; exit 1; }
    expected=$(awk -v file="$name" '$2==file {print $1}' dist/docker/SHA256SUMS)
    if command -v sha256sum >/dev/null; then actual=$(sha256sum "$archive"); else actual=$(shasum -a 256 "$archive"); fi
    [ "${actual%% *}" = "$expected" ] || { echo "Client image checksum mismatch." >&2; exit 1; }
    ids="dist/docker/client-linux-$arch.ids"
    [ -f "$ids" ] || { echo "Incomplete offline kit: missing image identities. Extract the verified desktop ZIP again." >&2; exit 1; }
    if ! POOL_CLIENT_IMAGE=$(local_offline_image_id "compute-pool-client:offline-$arch" "$ids" 2>/dev/null); then
        local_docker image load --input "$archive" >/dev/null
        POOL_CLIENT_IMAGE=$(local_offline_image_id "compute-pool-client:offline-$arch" "$ids") || exit 1
    fi
else
    export POOL_CLIENT_IMAGE="${POOL_CLIENT_IMAGE:-compute-pool-client:local}"
    if ! image_id=$(local_docker image inspect --format '{{.Id}}' -- "$POOL_CLIENT_IMAGE" 2>/dev/null); then
        if [ "$(uname -s)" != Linux ] || [ "$POOL_CLIENT_IMAGE" != compute-pool-client:local ]; then
            echo 'Client image is missing from this Docker engine. Load the selected image or use the offline kit.' >&2
            exit 1
        fi
        image_id=$(local_build_image_id desktop "$POOL_CLIENT_IMAGE") || exit 1
    fi
    if ! valid_image_id "$image_id"; then
        echo 'Docker returned an invalid client image ID.' >&2
        exit 1
    fi
    POOL_CLIENT_IMAGE="$image_id"
fi
export POOL_CLIENT_IMAGE
compose up -d --no-build --pull never
for i in $(seq 1 60); do
    if compose exec -T client /usr/local/bin/compute-cli desktop-health >/dev/null 2>&1; then
        compose exec -T client /usr/local/bin/compute-cli desktop-url && exit 0
    elif [ "$?" -eq 2 ]; then
        echo 'This client image does not support the desktop readiness check. Use the image and launcher from the same release.' >&2
        exit 1
    fi
    sleep 1
done
echo "Client startup is pending. Run docker compose logs client to inspect startup." >&2
exit 1
