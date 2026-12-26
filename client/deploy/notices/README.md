# Build a native Linux archive

Use the [native installation guide](../native/README.md) to choose a desktop or provider workflow.
The following commands are for maintainers creating a new client archive.

From a clean checkout on Linux, install the pinned Rust toolchain, a C
compiler, Python 3.11 or newer, GNU coreutils and tar. Use a private build
directory with no live credentials or shared writers. For the host's
x86-64 or ARM64 GNU target, run

```sh
set -eu
umask 077
rustc --version
target=$(rustc -vV | sed -n 's/^host: //p')
out=$(mktemp -d)
unset CARGO_TARGET_DIR
sh scripts/build-native.sh "$target" "$out/client.tar.gz" compute-cli compute-agent
python3 -B scripts/check-native.py "$out/client.tar.gz"
printf 'Unsigned archive in %s\n' "$out"
```

Choose only `compute-cli` for a consumer or `compute-agent` for a provider.
The optional programs `line-stats` and `wav-flac` belong in reviewed
workload images. Packaging them does not admit a workload to the catalog.

The script builds each requested program once with the lockfile, stages it
with a SHA-256 digest and its Cargo records, checks the embedded UI and
writes one new archive. It uses a fresh target by default. Leave
`CARGO_TARGET_DIR` unset for release builds. For an offline build, first
populate the Cargo cache, then set `CARGO_NET_OFFLINE=true`.

The independent archive check reads the compressed file once. It compares
the executable hashes, checks graph references and bundled links, and
looks for third-party notices. Use it only on your own build or after
signature verification. It cannot authenticate the producer.

A musl target also requires that target's compiler, linker, Rust standard
library and matching copyright file. Set `MUSL_COPYRIGHT` if the file lives
outside `/usr/share/doc/musl/copyright`. Check runtime dependencies on
the intended host. A GNU build may require shared libraries.

## Verify before signing

1. Inspect `SBOM.cdx.json` and `notices/`. The inventory lists the union of
   compiled crates, including build scripts and macros. Dependency edges
   use Cargo metadata filtered to that union. The graph does not identify
   the individual functions linked into each program.
2. Compare each application SHA-256 with the corresponding extracted
   executable. Verify the target on a disposable Linux host and run the
   installed workflow. Check Rust and system-library notices separately.
3. Record the archive hash. Sign only after release review. Verify the
   signature with an independently trusted public key before installation.
   The build script never signs, publishes or starts a service.

A missing record, changed binary, mismatched target, stale UI or unknown
registry crate without a license file stops packaging. Rebuild in a fresh
directory. Review a new crate's sources and notices before adding a
version-specific rule. Run `python3 -B scripts/test-package-notices.py`.

## Supplemental notices

The packager preserves license, copyright and notice files in each crate.
A few locked crates declare Apache-2.0 as an option and supply no license
file. The exact versions in [cargo_notices.py](../../scripts/cargo_notices.py)
receive a copy of the [Apache license](../../LICENSE). Check upstream
attribution and redistribution terms again before changing a version.

- [bech32 0.9.1](bech32-0.9.1.txt) contains the MIT text from lines 1 to
  19 of its [source header](https://github.com/rust-bitcoin/rust-bech32/blob/d12513f1e3768a7f2a2e1b4d650139eb92a4ae9b/src/lib.rs#L1-L19).
  Only the Rust comment markers and leading spaces were removed.
- [cookie-factory 0.3.3](cookie-factory-0.3.3.txt) is a byte-for-byte copy
  of the [upstream MIT file](https://github.com/rust-bakery/cookie-factory/blob/d36b805dbd7dd65f2df947235c5bcc573afe2c76/LICENSES/MIT.txt).
