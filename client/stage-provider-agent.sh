#!/bin/sh
# Extract the host helper without starting a container or overwriting a binary.
set -eu
umask 077
cd "$(dirname "$0")"
. ./docker-local.sh
require_provider_engine
. ./provider-image.sh
if [ -e compute-agent ] || [ -L compute-agent ]; then
    echo "compute-agent already exists. Use a freshly extracted provider kit." >&2; exit 1
fi
load_offline_provider fresh
temp=$(mktemp -d ./.host-agent.XXXXXXXX)
container=
cleanup() {
    rc=$?
    trap - EXIT
    if [ -n "$container" ]; then local_docker rm -v "$container" >/dev/null || rc=1; fi
    rm -rf -- "$temp"
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
container=$(local_docker create --pull=never --platform "linux/$provider_arch" --network none --read-only --cap-drop ALL "$POOL_PROVIDER_IMAGE")
local_docker cp "$container:/usr/local/bin/compute-agent" "$temp/compute-agent"
chmod 0700 "$temp/compute-agent"
ln -T -- "$temp/compute-agent" compute-agent
echo "Staged compute-agent in the kit directory. Follow PROVIDER-DOCKER.md to install and qualify this host."
