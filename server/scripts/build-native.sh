#!/bin/sh
# Run from the checkout root. Each Cargo invocation owns a separate message stream.
set -eu
umask 077
if [ "$#" -lt 3 ]; then
    echo "Usage: sh scripts/build-native.sh TARGET OUTPUT.tar.gz PROGRAM [PROGRAM ...]" >&2
    exit 2
fi
target=$1
output=$2
shift 2
case "$target" in
    aarch64-unknown-linux-musl|x86_64-unknown-linux-musl)
        copyright=${MUSL_COPYRIGHT:-/usr/share/doc/musl/copyright}
        test -s "$copyright" || { echo "Set MUSL_COPYRIGHT to the target musl notice" >&2; exit 1; } ;;
    aarch64-unknown-linux-gnu|x86_64-unknown-linux-gnu) copyright= ;;
    *) echo "Unsupported native Linux target" >&2; exit 2 ;;
esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT HUP TERM
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$work/target"}
stage="$work/bin"
mkdir "$stage"
cargo metadata --locked --filter-platform "$target" --format-version 1 > "$work/metadata.json"
for name do
    case "$name" in
        compute-server) package=compute-server ;;
        compute-agent|compute-cli) package=compute-client ;;
        line-stats|wav-flac) package=compute-workloads ;;
        *) echo "Unknown native program" >&2; exit 2 ;;
    esac
    test ! -e "$stage/$name" || { echo "Duplicate native program" >&2; exit 2; }
    cargo build --locked --release --target "$target" -p "$package" --bin "$name" \
        --message-format=json-render-diagnostics > "$stage/$name.jsonl"
    cp "$CARGO_TARGET_DIR/$target/release/$name" "$stage/$name"
    sha256sum "$stage/$name" | cut -d ' ' -f 1 > "$stage/$name.sha256"
done
set -- "$stage" "$work/metadata.json" "$output" --target "$target" \
    --rust-docs "$(rustc --print sysroot)/share/doc/rust"
if [ -n "$copyright" ]; then set -- "$@" --musl-copyright "$copyright"; fi
python3 -B scripts/package-release.py "$@"
