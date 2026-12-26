#!/bin/sh
# Local CLI check using two disposable identities. Requires no coordinator.
set -eu
umask 077
cli=${COMPUTE_CLI:-compute-cli}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
peer() { "$cli" --peer-dir "$work/consumer" "$@"; }
check_mode() {
    peer peer-status | python3 -c 'import json,sys
status=json.load(sys.stdin)["input_receivers"]
assert status["mode"]==sys.argv[1], status
if len(sys.argv)>2: assert status["providers"]==int(sys.argv[2]), status' "$@"
}
peer peer-init >/dev/null
"$cli" --peer-dir "$work/provider" peer-init >/dev/null
check_mode deny
peer peer-trust "$work/provider/peer.pub" >/dev/null
check_mode pinned 1
printf '%s\n' invalid > "$work/invalid.pub"
if peer peer-trust "$work/invalid.pub" >/dev/null 2>&1; then exit 1; fi
check_mode pinned 1
if peer peer-trust --delegate-to-coordinator "$work/provider/peer.pub" >/dev/null 2>&1; then exit 1; fi
check_mode pinned 1
peer peer-trust --delegate-to-coordinator >/dev/null
check_mode delegate-to-coordinator
peer peer-trust >/dev/null
check_mode pinned 0
printf '%s\n' 'PASS default denial, pin replacement, invalid key, conflicting flags, explicit delegation and withdrawal'
