# Dependency audit

## Native release inventory, December 12

The ARM64 test archive includes 409 Cargo packages from 438 metadata entries for the CLI and agent.
The [archive checks and hashes](native-inventory.json) also cover GNU
Linux x86-64. Use the [build and verification guide](../deploy/notices/README.md)
to check a new archive. The compiler inventory covers the selected binaries.
Keep auditing the full lockfile for other targets and optional dependencies.

## Linux dependency check, December 11

Lockfile SHA-256 is `d2155cc26de3d55243201890fd452fbe024b842065e8c06665187ebe615ae3bd`.
Cargo Deny 0.22.2 passed the advisory, license, bans and source checks for
`x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` with the
default features. The local RustSec database was at
`9af89d8dc6de67777f9d58b78106c8add835ea2b`.
Warnings concerned unused license allowances. The policy now rejects
yanked versions on the checked targets.

A separate check against the public crates.io sparse index on December 12
at 03:46 to 03:48 UTC covered all 609 locked registry versions across
538 package names, including optional packages. Every checksum matched
and none were yanked. Registry status can change after verification.

The previous [Chrono advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)
cleared on both targets without a suppression. The shared protocol now uses
`time` for timestamps and civil dates, `jiff-cron` for recurrence and
the bundled Jiff timezone database for local clock changes.

Cargo metadata lists Chrono through the optional integration in
`serde_with`. Older native inventories included that entry. The
[compiler-based packager](../deploy/notices/README.md) filters the list
using each program's build records. The Linux client enables only `alloc` and `std` on `serde_with`.
The default client dependency tree contains neither Chrono nor SQLx on the
two tested Linux targets. Audit Windows and macOS separately.

## Repeat the check

Run from this source checkout with fresh registry and advisory data.
On Linux x86_64, the CI command downloads the pinned tool into a temporary
directory and verifies its SHA-256 before extraction.

```sh
sh scripts/check-dependencies.sh --download-linux-x86_64
```

With Cargo Deny 0.22.2 already on PATH, run
`sh scripts/check-dependencies.sh`. Investigate failed fetches, incomplete
registry metadata or missing local manifests before packaging a release.

The following records describe earlier builds.

## December 9 recheck

`cargo-deny` 0.22.2 scanned the current lockfile against RustSec advisory
database commit `35cac1c`. The scan passed the license and source checks.
It no longer reported RUSTSEC-2026-0649, RUSTSEC-2026-0650, or
RUSTSEC-2026-0659 after updating `serde_json` to 1.0.157. It also no longer
reported the yanked Serde family or `pin-project-lite` versions after updating
them to 1.0.230 and 0.2.19. The advisory gate remains open on
RUSTSEC-2026-0543 and RUSTSEC-2026-0620. The earlier audit appears below.

## December 1 baseline

The locked dependency graph was checked with cargo-deny 0.22.2 against RustSec on December 1, 2026 (development host date). The license policy and approved-source checks passed. The advisory check remains open.

| Advisory | Result |
|---|---|
| RUSTSEC-2026-0543 | Chrono is reported unmaintained. Replacing the scheduling and SQL timestamp dependencies requires DST and storage-compatibility testing. |
| RUSTSEC-2026-0555 | Chrono-tz is reported unmaintained. The scheduler still depends on this timezone database. |
| RUSTSEC-2026-0620 | The AVX-512 curve25519-dalek backend is affected. The supplied binaries target ARM64. Repository Cargo configuration selects the serial backend for x86_64. An independently built x86_64 release still requires qualification. The advisory remains visible in the lockfile audit. |

No advisory suppressions are configured. Use the current [release checks](#repeat-the-check) before distribution. Only the measured build, architecture and runtime are covered by the evidence. The FLAC/workload and Rust dependency SBOM excludes any future CUDA/model image. The release archive includes available third-party notices.

[Chrono advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) · [Chrono-tz advisory](https://rustsec.org/advisories/RUSTSEC-2026-0555.html) · [AVX-512 advisory and affected configurations](https://rustsec.org/advisories/RUSTSEC-2026-0620.html)

The current client uses a local patch on the BSD-3-Clause Iroh 1.5.0 registry release. Include that upstream version in future advisory checks even when a scanner skips path dependencies. The release packager includes the upstream notice, reviewed patch and patch hash in its CycloneDX SBOM. [Registry checksum and vendor comparison](../vendor/README.md)
