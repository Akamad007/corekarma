#!/bin/sh
# Disposable Linux hosts only. All changes stay inside private namespaces.
set -eu
mode=default
if [ "${1:-}" = --no-tx-offload ]; then
    mode=software
    shift
fi
if [ "$#" -ne 1 ] || [ "$(uname -s)" != Linux ] || [ "$(id -u)" -ne 0 ]; then
    echo 'Usage: sudo sh scripts/test-peer-pair-netns.sh [--no-tx-offload] /absolute/path/to/peer_soak-HASH' >&2
    exit 2
fi
binary=$(realpath "$1")
driver=$(realpath "$(dirname "$0")/test-peer-pair.py")
test -x "$binary"
test -f "$driver"
exec unshare --net --mount --propagation private sh -eu -s "$binary" "$driver" "$mode" <<'NETWORK'
# A single private link, no gateway and no routes to real machines.
mount -t tmpfs -o mode=0755,nosuid,nodev,size=768m tmpfs /run
mkdir -m 700 /run/netns
install -m 755 "$1" /run/pair
install -m 644 "$2" /run/driver.py
mount -t tmpfs -o mode=1777,nosuid,nodev,noexec,size=192m tmpfs /tmp
cd /run
ip link add send type veth peer name receive
if [ "$3" = software ]; then
    # Reproduce virtual adapters that reject UDP_SEGMENT on send. Only
    # touch the newly created pair inside the disposable namespace.
    for name in send receive; do
        ethtool -K "$name" tx off >/dev/null
        ethtool -k "$name" | grep -q '^tx-checksumming: off'
    done
fi
for pair in send:1 receive:2; do
    name=${pair%:*}
    ip netns add "$name"
    ip link set "$name" netns "$name"
    ip -n "$name" link set lo up
    ip -n "$name" addr add "10.200.42.${pair#*:}/30" dev "$name"
    ip -n "$name" link set "$name" up
done
cat > /run/launch <<'WRAPPER'
#!/bin/sh
set -eu
name=${0##*/}
exec ip netns exec "$name" setpriv --reuid 65534 --regid 65534 --clear-groups \
    --no-new-privs --bounding-set=-all --inh-caps=-all --ambient-caps=-all \
    "$@" /run/pair --ignored --exact lan_results --nocapture
WRAPPER
chmod 700 /run/launch
ln /run/launch /run/send
ln /run/launch /run/receive
python3 -I -B /run/driver.py --sender /run/send --receiver /run/receive \
    --source 10.200.42.1 --return-ip 10.200.42.2 --bind 10.200.42.2
# The consumer started twice. Check that both endpoints received data.
for name in send receive; do
    ip netns exec "$name" awk -v dev="$name:" \
        '$1 == dev && $2 > 0 && $10 > 0 && ($2 + $10) > 33554432 { ok=1 } END {exit !ok}' /proc/net/dev
done
echo 'Verified encrypted restart across two private Linux network namespaces.'
NETWORK
