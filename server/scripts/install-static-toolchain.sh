#!/bin/sh
# Runs only inside the pinned Debian Rust builder. Packages never enter the runtime image.
set -eu
arch=$(dpkg --print-architecture)
case "$arch" in
    amd64) target=x86_64-unknown-linux-musl ;;
    arm64) target=aarch64-unknown-linux-musl ;;
    *) echo "Unsupported native build architecture: $arch" >&2; exit 1 ;;
esac
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
grep "_$arch\.deb$" /src/deploy/musl-packages.sha256 > "$work/SHA256SUMS"
test "$(wc -l < "$work/SHA256SUMS")" -eq 3
cd "$work"
while read -r digest package; do
    curl --proto '=https' --fail --silent --show-error --retry 2 --output "$package" \
        "https://deb.debian.org/debian/pool/main/m/musl/$package"
done < SHA256SUMS
sha256sum --check SHA256SUMS
dpkg -i ./*.deb
rustup target add "$target"
test -s /usr/share/doc/musl/copyright
test -s "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html"
printf '%s\n' 'int answer(void) { return 42; }' > probe.c
musl-gcc -c probe.c -o probe.o
ar rcs libprobe.a probe.o
printf '%s\n' 'extern "C" { fn answer() -> i32; } fn main() { assert_eq!(unsafe { answer() }, 42); }' > probe.rs
# Use Rust's bundled musl startup objects and suppress musl-gcc's interpreter.
rustc --target "$target" -C linker=musl-gcc -C link-self-contained=yes \
    -C link-arg=-Wl,--no-dynamic-linker -L native=. -l static=probe probe.rs
readelf -lW probe > program.txt
readelf -dW probe > dynamic.txt
if grep -q 'INTERP' program.txt || grep -q '(NEEDED)' dynamic.txt; then
    echo "The native toolchain produced an executable that requires a dynamic runtime." >&2
    exit 1
fi
./probe
