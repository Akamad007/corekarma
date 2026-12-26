#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
cd "$root"
cargo build --locked --bin compute-cli
cli="${CARGO_TARGET_DIR:-target}/debug/compute-cli"
"$cli" schema
for name in cpu cpu-credit media gpu-array; do "$cli" validate "examples/$name.json" >&2; done
if "$cli" validate examples/rejected.json >/dev/null 2>&1; then echo "entrypoint override accepted" >&2; exit 1; fi
