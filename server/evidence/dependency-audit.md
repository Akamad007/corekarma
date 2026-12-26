# Dependency audit

## Native release inventory, December 12

The ARM64 test archive includes 260 Cargo packages from 309 metadata entries.
The [archive checks and hashes](native-inventory.json) also cover GNU
Linux x86-64. Use the [build and verification guide](../deploy/notices/README.md)
to check a new archive. The compiler inventory covers the selected binaries.
Keep auditing the full lockfile for other targets and optional dependencies.

## Linux dependency check, December 11

Lockfile SHA-256 is `9db5e81d644f9f411e82e565a08032870be5dc9ec290d095ab1c2f2bb0348cfe`.
Cargo Deny 0.22.2 passed the advisory, license, bans and source checks for
`x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` with the
default features. The local RustSec database was at
`9af89d8dc6de67777f9d58b78106c8add835ea2b`.
Warnings concerned unused license allowances. The policy now rejects
yanked versions on the checked targets.

A separate check against the public crates.io sparse index on December 12
at 03:46 to 03:48 UTC covered all 358 locked registry versions across
327 package names, including optional packages. Every checksum matched
and none were yanked. Registry status can change after verification.

The previous [Chrono advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)
cleared on both targets without a suppression. The shared protocol now uses
`time` for timestamps and civil dates, `jiff-cron` for recurrence and
the bundled Jiff timezone database for local clock changes.

The server lockfile no longer contains Chrono. SQLx maps the protocol clock
to PostgreSQL timestamps and dates through its `time` feature.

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

## December 11 cryptography update

Both Rust lockfiles resolve `curve25519-dalek` 5.1.0 exclusively.
Ed25519 and X25519 use Dalek 3.0.0. The desktop and approved workload
programs share age 0.13.0 with its X25519 compatibility feature for
existing recipient keys and encrypted results.

Cargo Deny 0.22.2 checked the locked Linux ARM64 and AMD64 musl graphs
against RustSec revision `9af89d8`. RUSTSEC-2026-0620 is absent from all
four reports. License, source, and bans checks passed. The advisory check
still flags Chrono as unmaintained (RUSTSEC-2026-0543). The offline scan
cannot check whether the registry has yanked versions.

The Linux ARM64 coordinator passed 58 enabled tests. The client and
workload workspace passed 141 tests, including the separately enabled
QUIC transfer test. The compatibility tests verify a signed envelope
produced by Ed25519 Dalek 2.2.0 and decrypt a result produced by age
0.11.5 through the current peer code. Clippy passed with warnings denied.
In the private Linux fixture, the previous signed desktop also collected
and decrypted two outputs from the rebuilt age 0.13.0 workload running
under gVisor. The coordinator accepted both results and settled each
attempt once after receipt replay.

[Curve25519 advisory](https://rustsec.org/advisories/RUSTSEC-2026-0620.html) · [age 0.13 release notes](https://docs.rs/crate/age/0.13.0/source/CHANGELOG.md)

## December 11 baseline before the cryptography update

Cargo Deny 0.22.2 scanned both locked ARM64 Linux musl dependency graphs using
RustSec revision `9af89d8`. Licenses and dependency sources passed. The
advisory check still reports Chrono's unmaintained status and the
curve25519-dalek AVX-512 arithmetic advisory. The offline scan could not check
registry yank status. The pinned ARM64 target has no x86 AVX-512 backend. The
x86-64 repository configuration selects the serial backend and still needs
native release qualification. Both frontend lockfiles returned zero advisory
matches in the npm registry check.

[PostgreSQL and release verification](postgres-index-validation.json)

## December 9 recheck

`cargo-deny` 0.22.2 scanned the current lockfile against RustSec advisory
database commit `35cac1c`. The scan passed the license and source checks.
It no longer reported RUSTSEC-2026-0649, RUSTSEC-2026-0650, or
RUSTSEC-2026-0659 after updating `serde_json` to 1.0.157. It also no longer
reported the yanked Serde family or `pin-project-lite` versions after updating
them to 1.0.230 and 0.2.19. The advisory gate remains open on
RUSTSEC-2026-0543 and RUSTSEC-2026-0620. The earlier audit appears below.
[Release readiness](../docs/release-readiness.md)

## December 1 baseline

The locked dependency graph was checked with cargo-deny 0.22.2 against RustSec on December 1, 2026 (development host date). The license policy and approved-source checks passed. The advisory check remains open.

| Advisory | Result |
|---|---|
| RUSTSEC-2026-0543 | Chrono is reported unmaintained. Replacing the scheduling and SQL timestamp dependencies requires DST and storage-compatibility testing. |
| RUSTSEC-2026-0555 | Chrono-tz is reported unmaintained. The scheduler still depends on this timezone database. |
| RUSTSEC-2026-0620 | The AVX-512 curve25519-dalek backend is affected. The supplied binaries target ARM64. Repository Cargo configuration selects the serial backend for x86_64. An independently built x86_64 release still requires qualification. The advisory remains visible in the lockfile audit. |

A follow-up on the pinned graphs found `curve25519-dalek 4.1.3` through `ed25519-dalek 2.2.0` in both workspaces. The client also has the 4.x dependency through `x25519-dalek 2.0.1` and a separate patched `curve25519-dalek 5.1.0`. RustSec lists a stable compiler or the serial backend as mitigations for 4.1.3. The tested Ubuntu build uses both. An upgrade of the server's signing dependency and the client's X25519 dependents still needs wire-compatibility and key-handling verification. [RustSec affected configurations](https://rustsec.org/advisories/RUSTSEC-2026-0620.html)

No advisory suppressions are configured. Use the current [release checks](#repeat-the-check) before distribution. Only the measured build, architecture and runtime are covered by the evidence. The FLAC/workload and Rust dependency SBOM excludes any future CUDA/model image. The release archive includes available third-party notices.

[Chrono advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) · [Chrono-tz advisory](https://rustsec.org/advisories/RUSTSEC-2026-0555.html) · [AVX-512 advisory and affected configurations](https://rustsec.org/advisories/RUSTSEC-2026-0620.html)

The recipient-validation change also brings `x25519-dalek 2.0.1` and `bech32 0.9.1` into the server protocol dependencies. The client already used these versions for age. The server's existing stable compiler and serial curve backend remain relevant to the advisory above.

The console password change adds `argon2 0.5.3`, `blake2 0.10.6`, and `password-hash 0.5.0`. Their published metadata declares MIT or Apache-2.0. The updated Linux starter includes all three in its SBOM with their notices. RustSec lists the historical BLAKE2 HMAC issue as fixed in 0.8.1. [Argon2 documentation](https://docs.rs/argon2/0.5.3/argon2/) · [RustSec BLAKE2 advisory](https://rustsec.org/advisories/RUSTSEC-2019-0019.html)
