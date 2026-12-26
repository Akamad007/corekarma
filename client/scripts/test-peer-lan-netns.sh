#!/bin/sh
# On a disposable Linux test host: sudo sh scripts/test-peer-lan-netns.sh /path/to/compute_client-<hash>
set -eu
if [ "$#" -ne 1 ] || [ "$(uname -s)" != Linux ]; then
    echo 'Usage on Linux: test-peer-lan-netns.sh /path/to/compute-client-library-test-executable' >&2
    exit 2
fi
binary=$(realpath "$1")
test -x "$binary"
for tool in unshare ip iptables sysctl setpriv timeout mount awk; do
    command -v "$tool" >/dev/null || { echo "Missing test tool: $tool" >&2; exit 1; }
done
# All interfaces, firewall rules, forwarding settings and namespace mounts are private
# to this test. There is no interface or default route connecting it to the host.
unshare --net --mount --propagation private sh -eu -s -- "$binary" <<'NETWORK'
binary=$1
mount -t tmpfs -o mode=0755,size=96m tmpfs /run
mkdir -m 700 /run/netns /run/peer-fixture
# Include an external-class test address in local DNS without giving this
# namespace any external route. The Rust HTTPS client must reject the answer.
cp /etc/hosts /run/pool-fixture-hosts
printf '\n127.0.0.1 pool-mixed.invalid\n192.0.2.9 pool-mixed.invalid\n' >> /run/pool-fixture-hosts
mount --bind /run/pool-fixture-hosts /etc/hosts
ip link set lo up
env POOL_NETWORK_SCOPE=private-lan timeout 15 "$binary" --ignored --exact \
    private_lan::tests::scoped_https_client_denies_mixed_dns_before_connecting
fixture_uid=${SUDO_UID:-$(id -u)}
fixture_gid=${SUDO_GID:-$(id -g)}
chown "$fixture_uid:$fixture_gid" /run/peer-fixture
for ns in provider provider_gw desktop desktop_gw; do
    ip netns add "$ns"
    ip -n "$ns" link set lo up
done
link() {
    ip link add name a type veth peer name b
    ip link set dev a netns "$1"
    ip -n "$1" link set dev a name "$2"
    ip -n "$1" link set dev "$2" up
    ip link set dev b netns "$3"
    ip -n "$3" link set dev b name "$4"
    ip -n "$3" link set dev "$4" up
}
link provider eth0 provider_gw inside
link desktop eth0 desktop_gw inside
link provider_gw lan desktop_gw lan

gateway() {
    machine=$1 subnet=$2 local_ip=$3 other_ip=$4
    gw=${machine}_gw
    ip -n "$machine" addr add "$subnet.2/24" dev eth0
    ip -n "$gw" addr add "$subnet.1/24" dev inside
    ip -n "$gw" addr add "$local_ip/24" dev lan
    ip -n "$machine" route add default via "$subnet.1"
    ip netns exec "$gw" sysctl -qw net.ipv4.ip_forward=1
    rule() { ip netns exec "$gw" iptables "$@"; }
    rule -P FORWARD DROP
    rule -A FORWARD -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT
    rule -A FORWARD -i inside -o lan -s "$subnet.2" -d "$other_ip" -p udp -j ACCEPT
    rule -A FORWARD -i lan -o inside -s "$other_ip" -d "$subnet.2" -p udp --dport 49152 -j ACCEPT
    rule -t nat -A PREROUTING -i lan -s "$other_ip" -d "$local_ip" -p udp --dport 49152 \
        -j DNAT --to-destination "$subnet.2:49152"
    rule -t nat -A POSTROUTING -o lan -s "$subnet.2" -d "$other_ip" -p udp -j SNAT --to-source "$local_ip"
}
gateway provider 172.20.1 192.168.7.9 192.168.7.8
gateway desktop 172.20.2 192.168.7.8 192.168.7.9

peer() {
    role=$1 address=$2 test_name=peer::lan_tests::$3
    ip netns exec "$role" env -i PATH="$PATH" HOME=/run/peer-fixture \
        POOL_NETNS_FIXTURE=/run/peer-fixture POOL_PEER_ADVERTISE="$address:49152" \
        POOL_ALLOWED_PRIVATE_PEERS=192.168.7.8,192.168.7.9 \
        setpriv --reuid "$fixture_uid" --regid "$fixture_gid" --clear-groups \
        --no-new-privs --bounding-set=-all --inh-caps=-all --ambient-caps=-all \
        timeout -k 2 45 "$binary" --exact "$test_name" --ignored --nocapture
}
peer provider 192.168.7.9 send_result &
source_pid=$!
trap 'kill "$source_pid" 2>/dev/null || :; wait "$source_pid" 2>/dev/null || :' EXIT
peer desktop 192.168.7.8 collect_result
wait "$source_pid"
trap - EXIT
# libtest accepts an empty --exact selection. Require the completed exchange.
test -s /run/peer-fixture/collected.json
# Confirm the actual incoming port publication and the receiver's source translation.
counter() {
    ip netns exec "$1" iptables -t nat -vnxL "$2" |
        awk -v target="$3" '$3 == target && $1 > 0 { seen=1 } END {exit !seen}'
}
counter provider_gw PREROUTING DNAT
counter desktop_gw POSTROUTING SNAT
echo 'Verified encrypted chunked result and signed transfer receipts across two private NAT gateways.'
NETWORK
