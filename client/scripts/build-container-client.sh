#!/bin/sh
set -eu
# Build one executable and record the Cargo artifacts from that exact invocation.
binary=${1:?expected compute-cli or compute-agent}
case "$binary" in
    compute-agent) role_features=--features=compute-client/provider ;;
    compute-cli) role_features=--no-default-features ;;
    *) echo "unsupported client binary: $binary" >&2; exit 2 ;;
esac
arch=$(dpkg --print-architecture)
case "$arch" in
  amd64) target=x86_64-unknown-linux-musl ;;
  arm64) target=aarch64-unknown-linux-musl ;;
  *) echo "unsupported native architecture: $arch" >&2; exit 2 ;;
esac
cc_target=$(printf '%s' "$target" | tr - _)
link_target=$(printf '%s' "$cc_target" | tr '[:lower:]' '[:upper:]')
cargo metadata --locked "$role_features" --format-version 1 --filter-platform "$target" > /tmp/client-metadata.json
# Rebuild local crates when a restored checkout is older than cached artifacts.
python3 scripts/clean-cargo-paths.py /tmp/client-metadata.json --target "$target"
env "CC_$cc_target=musl-gcc" "AR_$cc_target=ar" "CARGO_TARGET_${link_target}_LINKER=musl-gcc" \
  cargo rustc --locked --release "$role_features" -p compute-client --bin "$binary" --target "$target" \
  --message-format=json-render-diagnostics -- -C link-self-contained=no -L native=/opt/compute-pool-rust-unwind > /tmp/client-build.jsonl
artifact="target/$target/release/$binary"
set -- --notice musl-COPYRIGHT=/usr/share/doc/musl/copyright
install -D -m 0755 "$artifact" "/out/$binary"
case "$binary" in
    compute-cli) role=desktop; set -- "$@" --notice frontend-LICENSES.md=crates/compute-client/src/ui/generated/client-unlock.license.md \
                         --notice fflate-LICENSE.txt=crates/compute-client/src/ui/vendor/fflate-LICENSE.txt ;;
    compute-agent) role=provider; set -- "$@" --without-frontend ;;
esac
python3 scripts/image-evidence.py --binary "/out/$binary" --target "$target" \
    --metadata /tmp/client-metadata.json --messages /tmp/client-build.jsonl --out /out/docs \
    --rust-docs "$(rustc --print sysroot)/share/doc/rust" \
    --notice iroh-peer-egress.patch=vendor/iroh-peer-egress.patch "$@"
mkdir -p /export
python3 scripts/package-desktop-rootfs.py "/out/$binary" /export/rootfs.tar --role "$role" --arch "$arch" --evidence /out/docs
