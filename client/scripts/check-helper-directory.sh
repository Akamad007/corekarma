#!/bin/sh
# Disposable Linux VM only. No installed Compute Pool service is touched.
set -eu
if [ "$(id -u)" != 0 ] || [ ! -d /run/systemd/system ] ||
   [ "$(readlink /proc/1/ns/mnt)" = "$(readlink /proc/self/ns/mnt)" ]; then
    echo "Run in a disposable systemd VM with sudo unshare --mount --propagation private sh $0" >&2
    exit 2
fi
unit=$(dirname "$0")/../deploy/compute-pool-helper.service
mode=$(sed -n 's/^RuntimeDirectoryMode=//p' "$unit")
keep=$(sed -n 's/^RuntimeDirectoryPreserve=//p' "$unit")
test "$mode" = 0750 && test "$keep" = yes || exit 1
# The fixture substitutes a unique name and the root group. It tests the
# lifetime of the bind mount without enrolling a node or touching Docker.
stage=$(mktemp -d /run/helper-check.XXXXXXXX)
name=$(basename "$stage")-service
runtime=/run/$name
test ! -e "$runtime"
cleanup() {
    if mountpoint -q "$stage"; then umount "$stage" || return 1; fi
    rmdir "$stage"
    if [ -d "$runtime" ]; then
        rm -f -- "$runtime/worker.sock"
        rmdir "$runtime"
    fi
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
probe() {
    systemd-run --quiet --wait --collect --property="RuntimeDirectory=$name" \
        --property="RuntimeDirectoryMode=$mode" --property="RuntimeDirectoryPreserve=$keep" \
        --property=PrivateNetwork=yes --property=NoNewPrivileges=yes --property=UMask=0077 \
        /usr/bin/python3 -c '
import os, socket, sys
path = sys.argv[1]
if os.path.exists(path):
    os.unlink(path)
with socket.socket(socket.AF_UNIX) as sock:
    sock.bind(path)
' "$runtime/worker.sock"
}
probe
test "$(stat -c %a "$runtime")" = 750
mount --bind "$runtime" "$stage"
mount -o remount,bind,ro "$stage"
test -S "$stage/worker.sock"
before=$(stat -c '%d:%i' "$stage")
probe
test "$before" = "$(stat -c '%d:%i' "$runtime")"
test -S "$stage/worker.sock"
test "$(stat -c '%d:%i' "$runtime/worker.sock")" = "$(stat -c '%d:%i' "$stage/worker.sock")"
echo 'PASS systemd preserved the runtime directory across two units and the read-only bind saw the Unix socket.'
