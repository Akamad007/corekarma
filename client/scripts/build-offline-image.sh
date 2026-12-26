#!/bin/sh
# Build one architecture on its native local Linux Docker engine. Run both native
# desktop builds before calling package-desktop-kit.py on the combined directory.
set -eu
if [ "$#" != 2 ]; then
    echo "Usage: sh scripts/build-offline-image.sh desktop|provider OUTPUT_DIRECTORY" >&2
    exit 2
fi
role=$1
case "$role" in
    desktop) binary=compute-cli ;;
    provider) binary=compute-agent ;;
    *) exit 2 ;;
esac
mkdir -p -- "$2"
output=$(cd -- "$2" && pwd -P)
cd "$(dirname "$0")/.."
. ./docker-local.sh
case "$(local_docker info --format '{{.OSType}}/{{.Architecture}}')" in
    linux/aarch64|linux/arm64) arch=arm64 ;;
    linux/x86_64|linux/amd64) arch=amd64 ;;
    *) echo "Select a native Linux amd64 or arm64 Docker engine." >&2; exit 2 ;;
esac
if [ -n "${POOL_EXPECTED_BUILD_ARCH:-}" ] && [ "$arch" != "$POOL_EXPECTED_BUILD_ARCH" ]; then
    echo "This Docker engine is $arch. This build requires $POOL_EXPECTED_BUILD_ARCH." >&2
    exit 2
fi
case "$role" in
 desktop) image=compute-pool-client:offline-$arch; name=client-linux-$arch.tar.gz; profile=consumer ;;
 provider) image=compute-pool-provider:offline-$arch; name=provider-linux-$arch.tar.gz; profile=provider ;;
esac
if [ -e "$output/$name" ] || [ -L "$output/$name" ]; then
    echo "Release image already exists: $output/$name" >&2
    exit 1
fi
work=$(mktemp -d "$output/.static-build.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
# Pin buildx to the selected local engine rather than a separately configured builder.
source_digest=$(python3 scripts/build_inputs.py)
local_docker buildx build --builder default --platform "linux/$arch" --target "$role-artifacts" \
  --build-arg "POOL_SOURCE_SHA256=$source_digest" \
    --output "type=local,dest=$work/export" .
sh scripts/save-desktop-image.sh --role "$role" --gzip "$arch" "$work/export/rootfs.tar" "$work/image.tar.gz"
rm -- "$work/export/rootfs.tar"
# Verify the actual archive prior to testing/publishing it. A hard link publishes
# atomically in this directory and refuses an existing output even in a race.
PYTHONPATH=scripts python3 - "$work/image.tar.gz" "$image" "$profile" "$arch" > "$work/image.ids" <<'PY'
import sys
from offline_image import inspect_image

path, tag, role, arch = sys.argv[1:]
# mktemp created a private work directory. Validation, Docker load and the
# publication link can use its original archive directly.
print(*inspect_image(path, tag, release=(role, arch)).ids, sep="\n")
PY
local_docker image load --input "$work/image.tar.gz" >/dev/null
loaded_id=$(local_offline_image_id "$image" "$work/image.ids")
if [ "$binary" = compute-cli ]; then set -- desktop-mcp --help; else set -- --help; fi
local_docker run --rm --pull=never --network=none --read-only --cap-drop=ALL \
    --security-opt=no-new-privileges --pids-limit=64 --memory=192m "$loaded_id" "$@" >/dev/null
ln "$work/image.tar.gz" "$output/$name"
printf 'Verified %s\n' "$output/$name"
