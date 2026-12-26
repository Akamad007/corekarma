#!/bin/sh
# Run from the source checkout. CI uses a checksum-pinned Linux binary.
set -eu
cd "$(dirname "$0")/.."
version=0.22.2
archive="cargo-deny-$version-x86_64-unknown-linux-musl"
digest=9f831cfb5d03a5093c0810091a7bd3b5e4724a1288cbe5718d8ce8cef2590adf
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
trap 'exit 1' HUP INT TERM

case "$#:${1:-}" in
    0:) tool=cargo-deny ;;
    1:--download-linux-x86_64)
        url="https://github.com/EmbarkStudios/cargo-deny/releases/download/$version"
        curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
            --max-time 120 --retry 2 "$url/$archive.tar.gz" -o "$work/tool.tar.gz"
        printf '%s  %s\n' "$digest" "$work/tool.tar.gz" | sha256sum --check -
        tar -xzf "$work/tool.tar.gz" -C "$work" "$archive/cargo-deny"
        tool="$work/$archive/cargo-deny" ;;
    *) echo "Usage: $0 [--download-linux-x86_64]" >&2; exit 2 ;;
esac
if [ "$("$tool" --version)" != "cargo-deny $version" ]; then
    echo "Install cargo-deny $version or use the pinned Linux download." >&2
    exit 1
fi

failed=0
for target in x86_64-unknown-linux-musl aarch64-unknown-linux-musl; do
    echo "Checking $target"
    "$tool" --locked --target "$target" check advisories bans licenses sources \
        >"$work/result" 2>&1 || failed=1
    cat "$work/result"
    # Some registry errors can be logged even when all selected checks pass.
    if grep -Eq '\[ERROR\]|^error(\[|:)' "$work/result"; then
        failed=1
    fi
done
exit "$failed"
