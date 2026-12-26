#!/bin/sh
# Exercise the freshly built kit on a disposable native Linux engine.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
test "$#" -eq 2 || { echo "Usage: $0 PROVIDER_KIT EXPECTED_SHA256" >&2; exit 2; }
umask 077
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
python3 -E -s -B "$(dirname "$0")/check-provider-kit.py" "$1" "$2" --stage "$work/compute-pool-provider"
cd "$work/compute-pool-provider"
./stage-provider-agent.sh
./compute-agent --help > "$work/help"
for command in preflight doctor enroll supervisor supervisor-key worker-health; do
    grep -Eq "^[[:space:]]+$command([[:space:]]|$)" "$work/help"
done
# A fresh machine must be diagnosable before any credentials exist.
if ./compute-agent preflight --state "$work/no-state" >"$work/preflight.json" 2>"$work/preflight.log"; then
  echo 'Preflight accepted a missing state directory.' >&2
  exit 1
fi
test ! -e "$work/no-state"
python3 - "$work/preflight.json" <<'CHECK'
import json
from pathlib import Path
import sys

data = json.loads(Path(sys.argv[1]).read_text())
checks = {entry["name"]: entry for entry in data["checks"]}
if checks["state_directory"]["passed"] is not False or not checks["state_directory"]["remedy"]:
    sys.exit("Missing or ambiguous supervisor state diagnosis")
for name in ("inventory", "disk_reserve"):
    if checks[name]["passed"] is not None:
        sys.exit("Preflight reported a result for an unavailable filesystem")
if data["usable_now"] is not None or data["available_disk_mib"] is not None:
    sys.exit("Preflight invented capacity")
CHECK
echo 'PASS: no-identity preflight rejected missing state without creating it.'
if ./compute-agent gpu-inventory >"$work/gpu-inventory" 2>&1; then
    echo 'Expected the static CPU-only provider kit to report GPU inventory is unavailable.' >&2
    exit 1
fi
grep -Fq 'GPU inventory is unavailable in the static CPU-only kit.' "$work/gpu-inventory"
if ./compute-agent worker-health "$work/missing-worker.sock" >"$work/health" 2>&1; then
    echo 'Expected worker-health to fail with no supervisor socket.' >&2
    exit 1
fi
if ./stage-provider-agent.sh >"$work/repeat" 2>&1; then exit 1; fi
grep -q 'already exists' "$work/repeat"
printf 'PASS: packaged CPU-only supervisor runs on native Linux %s. Repeated staging preserved it.\n' "$(uname -m)"
