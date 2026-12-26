#!/bin/sh
# Build both independent projects into a disposable VM's private tool directory.
set -eu
test "$(id -u)" = 0
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
server=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
client=$(realpath "${POOL_CLIENT_CHECKOUT:-$server/../client}")
. "$client/docker-local.sh"
require_provider_engine
compiler='rust@sha256:6258907abe69656e41cd992e0b705cdcfabcbbe3db374f92ed2d47121282d4a1'
bin=/usr/local/lib/compute-pool-test
install -d -m0755 "$bin"
for side in client server; do
 if [ "$side" = client ]; then src=$client; else src=$server; fi
 container=$(local_docker create -v "$src:/src:ro" -v pool-cargo:/usr/local/cargo/registry -v pool-target:/target -e CARGO_TARGET_DIR=/target -e CARGO_BUILD_JOBS=3 -w /src "$compiler" cargo build --locked --bins --examples)
 local_docker start -a "$container"
 test "$(local_docker inspect --format '{{.State.ExitCode}}' "$container")" = 0
 if [ "$side" = client ]; then apps="compute-agent compute-cli line-stats wav-flac cpu-profile-probe cpu-meter-probe examples/fixture examples/check-stop"; else apps=compute-server; fi
 for app in $apps; do
  name=$(basename "$app");local_docker cp "$container:/target/debug/$app" "$bin/.$name.new";chmod 0755 "$bin/.$name.new";mv "$bin/.$name.new" "$bin/$name"
 done
 local_docker rm "$container" >/dev/null
done
