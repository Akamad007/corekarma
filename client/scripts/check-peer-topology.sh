#!/bin/sh
# Run as root inside a disposable Linux VM with the compiled example.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
test "$(uname -s)" = Linux
test "$(id -u)" = 0
test "$#" = 1 && test -x "$1"
for mode in default pinned; do
    pins=127.0.0.1
    if test "$mode" = pinned; then pins=127.0.0.1,11.207.42.9; fi
    env -u POOL_PEER_BIND -u POOL_RELAY_URL -u POOL_DENIED_PEER_NETWORKS \
        POOL_NETWORK_SCOPE=operator-routes POOL_PUBLIC_PEERS=allow POOL_ALLOWED_PRIVATE_PEERS="$pins" \
        unshare --net --mount --propagation private sh -eu -c '
            mount -t sysfs sysfs /sys
            ip link set lo up
            exec "$1" "$2"
        ' topology "$1" "$mode"
done
