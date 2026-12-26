#!/bin/sh
# Run from a signature-verified native client release.
set -eu
PATH=/usr/sbin:/usr/bin:/sbin:/bin
export PATH
umask 077

service_user=compute-pool
agent_state=/var/lib/compute-pool-agent
helper_state=/var/lib/compute-pool
settings=/etc/compute-pool
unit_dir=/etc/systemd/system
bin_dir=/usr/local/bin

fail() { printf '%s\n' "$*" >&2; exit 1; }

case "${1:-}" in
    --check|--install) [ "$#" -eq 1 ] || fail 'Pass one operation.' ;;
    *) fail 'Usage: sh install-provider.sh --check|--install' ;;
esac
operation=$1
[ "$(uname -s)" = Linux ] || fail 'Run this installer on Linux or inside the Linux provider VM.'
systemctl --version >/dev/null || fail 'This installer requires systemd.'
if [ "$operation" = --install ]; then
    [ "$(id -u)" -eq 0 ] || fail 'Run sudo sh install-provider.sh --install on this machine.'
    [ -d /run/systemd/system ] || fail 'Boot the systemd host before installing.'
fi
cd -- "$(dirname -- "$0")"

check_payload() {
    source_path=$1
    destination=$2
    [ -f "$source_path" ] && [ ! -L "$source_path" ] && [ -s "$source_path" ] ||
        fail "Missing regular signed release file: $source_path"
    if [ -e "$destination" ] || [ -L "$destination" ]; then
        [ -f "$destination" ] && [ ! -L "$destination" ] &&
            [ "$(stat -c %u -- "$destination")" -eq 0 ] &&
            cmp -s -- "$source_path" "$destination" ||
            fail "Existing installation differs at $destination. Use the upgrade procedure or remove it explicitly."
    fi
}

check_directory() {
    if [ -e "$1" ] || [ -L "$1" ]; then
        [ -d "$1" ] && [ ! -L "$1" ] && [ "$(stat -c %U -- "$1")" = "$2" ] ||
            fail "Unexpected directory or owner: $1"
    fi
}

check_payload bin/compute-agent "$bin_dir/compute-agent"
if [ -e bin/compute-cli ] || [ -L bin/compute-cli ]; then
    check_payload bin/compute-cli "$bin_dir/compute-cli"
fi
for unit in compute-pool-helper.service compute-pool-agent.service; do
    check_payload "deploy/$unit" "$unit_dir/$unit"
done
check_directory "$agent_state" "$service_user"
check_directory "$helper_state" root
check_directory "$settings" root

if getent passwd "$service_user" >/dev/null; then
    [ "$(id -u "$service_user")" -ne 0 ] && [ "$(id -Gn "$service_user")" = "$service_user" ] ||
        fail 'The compute-pool account must belong only to its dedicated unprivileged group.'
    [ "$(getent passwd "$service_user" | cut -d: -f6,7)" = "$agent_state:/usr/sbin/nologin" ] ||
        fail 'The compute-pool account must have the provider state home and a nologin shell.'
elif getent group "$service_user" >/dev/null; then
    fail 'An existing compute-pool group needs operator review before creating the service account.'
fi

if [ "$operation" = --check ]; then
    printf '%s\n' 'Native client installation files and destination checks passed.'
    exit 0
fi

if ! getent passwd "$service_user" >/dev/null; then
    useradd --system --user-group --home-dir "$agent_state" --no-create-home --shell /usr/sbin/nologin "$service_user"
fi
install -d -o "$service_user" -g "$service_user" -m 0700 -- "$agent_state"
install -d -o root -g root -m 0700 -- "$helper_state"
install -d -o root -g root -m 0755 -- "$settings"
install -C -o root -g root -m 0755 -- bin/compute-agent "$bin_dir/compute-agent"
if [ -f bin/compute-cli ]; then
    install -C -o root -g root -m 0755 -- bin/compute-cli "$bin_dir/compute-cli"
fi
for unit in compute-pool-helper.service compute-pool-agent.service; do
    install -C -o root -g root -m 0644 -- "deploy/$unit" "$unit_dir/$unit"
done
systemctl daemon-reload
printf '%s\n' 'Native client installed. Continue with host preflight and enrollment in provider.md.'
