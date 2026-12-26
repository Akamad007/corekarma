# CoreKarma client

Start with the [feature list](FEATURES.md), [workflow guide](README.md#find-your-workflow)
and [contribution guide](CONTRIBUTING.md). This repository contains the Rust
desktop, CLI, network agent, supervisor, shared protocol and Docker launchers.

[CLI and MCP reference](docs/commands.md)

Update the command tables and feature list when actions or permissions change.
Run `python3 -B scripts/check_docs.py` before submitting a change.

The [command tables](docs/commands.md) feed `scripts/command_guide.py`,
the native and Docker installers and the MCP scope checks. Document each
tool once under its least privileged session. Run `test-package-notices.py`,
`test-offline-image.py` and `test-docker-mcp.py` from `scripts/` after changes.
Also run the live scope checks with the matching build. Never grant a
permission to match the documentation.

## Desktop installation

The [two-file handoff](DOCKER.md#prepare-an-offline-installer) uses
`scripts/package-installer.py` and `scripts/install_desktop.py`.
Reuse the signature and extraction functions in `release_manifest.py`.
Test the generated app with `python3 -I` in an empty folder beside only
the signed ZIP. Keep the issuer's private key outside the release.
Run `python3 -B scripts/test-release-manifest.py` and the extracted
host suite below. Verify the installer digest independently before launch.

The [desktop test guide](docs/desktop-checks.md) ships as `README.md` in
`CKHOST.ZIP`. Keep its Windows example paths aligned with Automation and
the server's `docs/compute-tests.md`. Both qualification and the installer
use `scripts/release_manifest.py` through the stable CLI or a direct import.
Verify the private snapshot before extracting it. Exercise key rotation
with `--previous-release-key` and two independently trusted test releases.

Use [offline release verification](docs/desktop-checks.md#check-a-signed-release-without-docker)
for a VM without a container engine. Build with `--with-desktop` and
`--release-key` to carry the signed release. Verify the outer ZIP hash
from a trusted source before using the included public key.
Keep the image ID checks tied to
the validated Docker and OCI metadata in `scripts/offline_image.py`.
Rerun the release manifest, offline image and saved image tests when changing
the parser. Rebuild both images after a Docker input change. A signed ZIP
can pass offline validation without matching the latest checkout.
For releases, run [the checkout comparison](DOCKER.md#qualify-an-installer-before-distribution)
with `--match-checkout` from the reviewed client revision on each architecture.
Keep this option on every desktop launch in both qualification workflows.
Use `kit_guides.installer_files` for packaging and comparing installer files.
The standalone test disc has no source checkout and cannot make this comparison.

For Linux provider releases, keep `check-provider-kit.sh` behind
`check-provider-kit.py`. Only run the helper from its verified private
staging directory. Run `test-offline-stage.py`, `test-offline-image.py`
and `test-provider-vm.py` after changing the shared archive checks.

Run `python3 -B scripts/check-desktop-kit.py --preflight` from this checkout
or use `py -3` in Windows PowerShell. Run `scripts/test-desktop-kit.py` and
`scripts/test-offline-stage.py` for fixture coverage. Record the host, engine
and exact ZIP digest for the [native installation test](CONTRIBUTING.md#qualify-the-native-desktop-installer).
A mocked pipe, a passing prerequisite check or a Linux guest cannot verify
the Windows launcher.

Use `python3 -B scripts/check-desktop-host.py` for the
[offline suite](CONTRIBUTING.md#run-the-offline-desktop-checks).
If its imports change, update the allowlist and test from a freshly
extracted ZIP without a checkout. Keep the Windows DPAPI and PowerShell
results separate from the native engine test.
Use `--with-server ../server` only when packaging from reviewed siblings.
After verifying the ZIP digest, extract it into a fresh directory and run
`python3 -E -s -B scripts/check-desktop-host.py --bundle` there. Confirm
`cpu_mcp_fixtures` reports passing tests. A disc with a desktop release
must also report the expected ZIP digest under `signed_desktop`. Keep
the live [ten-job commands](docs/desktop-checks.md#5-run-ten-cpu-jobs-and-recover-results)
aligned with the server checker. A resumed run cannot certify the replay
test that a normal run performs.

Run `python3 -B scripts/check-desktop-host.py --docker-cli` from the
extracted folder to check launcher context handling and Compose configuration.
This option needs the CLI and plugin only. Report engine and job tests separately.

For [Ubuntu KVM testing](CONTRIBUTING.md#verify-a-windows-client), run
`python3 -B scripts/check-windows-vm.py` as the VM operator. Build media
with `python3 -B scripts/check-desktop-host.py --iso checks.iso`. Verify
the printed ZIP digest inside the guest before extraction. After changes
to the VM helpers run `scripts/test-windows-vm.py` on Linux and
`scripts/test-provider-vm.py` on each supported host.

## Native release checks

Use [the build guide](deploy/notices/README.md) and a clean Linux target.
Keep `scripts/cargo_inventory.py`, `scripts/native_archive.py`,
`scripts/build-native.sh` and `scripts/check-native.py` consistent across both Rust repositories. Run
`python3 -B scripts/test-package-notices.py` and verify the archive's
application digests against the shipped files. Record the target and
signed archive hash separately from the source fingerprint.

## Timestamp and dependency checks

The client owns `compute-protocol/src/clock.rs`. Preserve UTC JSON with
`Z`, explicit offsets in cursors and canonical fractional seconds for signed
records. Run `cargo test --locked -p compute-protocol --test clock_wire`.
Check PostgreSQL precision with the server's ignored
`timestamp_cursors_round_trip_through_postgres` test on a disposable database.
Run `sh scripts/check-dependencies.sh` with Cargo Deny 0.22.2 for both
Linux musl targets. Review [audit scope](evidence/dependency-audit.md).

## Calendar changes

Keep `Policy::can_offer_at`, signed dispatch evaluation and the machine's
availability preview consistent. Preserve overnight anchors, dates off and
the finish deadline of a currently open window. Run
`cargo test --locked -p compute-protocol --test policy` and check both
clock changes before syncing the coordinator snapshot.

Edit `crates/compute-protocol/src/schedule.rs` here first. Use the cron parser
only for synthetic UTC wall times. Apply the bundled timezone rules once,
skip gaps and take the earlier occurrence during a fold. Preserve Sunday as
weekday 1, full weekday names and the intersection of day and weekday.
Run `cargo test --locked -p compute-protocol --test semantics` and sync
the coordinator snapshot before testing saved schedules.

## Provider preflight and restart checks

Keep image checks in `Host::inspect_offer` tied to the policy snapshot
sent to the coordinator. Check the assigned digest separately at launch.
Run `cargo test --locked -p compute-client --lib offer_requires_every_image`.
On a disposable qualified provider, verify that a missing policy image
withdraws the offer, leaves the supervisor reachable and prevents the
first registration grant. Check recovery with the exact approved digest.

Use `runtime/preflight.rs` for read-only checks before enrollment.
Reuse the supervisor's engine checks. Keep skipped dependencies distinct
from failed checks. Test `cargo test --locked -p compute-client --lib runtime::preflight`
and both offline provider launchers in `scripts/test-offline-launch.py`.
Check the actual signed agent on a disposable Linux host. Verify rejection
with a missing workload digest and an impossible disk reserve before
running a qualified job. Preflight never authorizes work.

Keep `Host::doctor` aligned with the effective sharing selection and
`net::required_free_disk`. Preserve the independent admission and launch
checks. Verify the [native install](deploy/native/provider.md) with the
server checkout's `scripts/check-aws-runtime.sh` in a disposable systemd VM.
Pass the extracted native client directory after `--systemd`. The test checks
enrollment, closed admission, both service restarts and journal redaction.


Keep the helper directory root-owned, mode 0750 and read-only in Docker.
On a disposable Linux systemd VM, run
`sudo unshare --mount --propagation private sh scripts/check-helper-directory.sh`.
It exercises transient units and a Unix socket across a bind mount. Separately
verify the installed poller can reconnect and pass `worker-health` after
a drained supervisor restart. Requalify the runtime after reboot.

## Feature map

| Feature | Source under `crates/` | Check |
| --- | --- | --- |
| Desktop unlock, peer identity, local API | `compute-client/src/{container_ui,desktop_identity,ui}.rs` | Desktop kit and launcher tests below |
| Jobs, arrays, schedules, recovery, MCP | `compute-client/src/{submission,submission_recovery,batch_journal,net,mcp}.rs` | [Ten-job example](README.md#try-ten-cpu-jobs), MCP scope tests |
| Result pickup, chunk resume, receipts | `compute-client/src/{peer,pickup,result_chunks,saved_result,evidence}.rs` | [Peer tests](CONTRIBUTING.md#peer-networking-tests) |
| Provider enrollment, readiness and controls | `compute-client/src/{enrollment,net/rotation,capacity,supervisor,runtime,machine}.rs` | [Provider install](PROVIDER-DOCKER.md) and disposable Linux qualification |
| Policy, signed contracts, metering and tariffs | `compute-protocol/src/` | `compute-client/tests/meter_properties.rs` |
| Structured stderr events and log filters | `compute-client/src/diagnostics.rs` | `cargo test --locked -p compute-client --test diagnostics` |

- Pin the Docker executable from an absolute PATH entry before context
  lookup. Keep `desktop-mcp.py` subprocess settings in `DOCKER_ENV`. Never pass the
  MCP host's full environment to Docker. Verify the container ID and
  packaged image before reading the token. Run `python3 -B scripts/test-offline-launch.py`
  and use `scripts/check-docker-mcp.py` against a disposable installation.
  Run `python3 -O -B scripts/test-docker-mcp.py` and
  `cargo test --locked -p compute-client --test diagnostics`.
  Keep desktop pairing codes consistent across `container_ui.rs`,
  `diagnostics.rs`, the checker and [setup help](DOCKER.md#connect-codex-to-the-installed-desktop).
  Only accept the expected denial with empty stdout. Never infer permission
  checks from a generic process failure.
  Test `--save-token` and `--replace-token` with `python3 -B scripts/test-desktop-credentials.py`.
  Keep both interactive and local. Verify replacement by reconnecting with
  the same file path and checking the exact tool set for that scope.
  The Windows account protection test requires a native Windows runner.
  Never fall back to plaintext if Windows decryption fails.
  Use `release_manifest.path_executable` for Docker and OpenSSL in the
  desktop test kit. Test missing, relative and wrapper-only paths offline.
- Keep stdout for CLI results and MCP frames. Only log bounded operational
  fields, validated IDs and constant labels. Use `diagnostics::failure` for
  untrusted errors and `RetryLog` for long-running retries. Never trace
  arguments, payloads, credentials, paths, URLs, hashes or transport internals.
  Decode remote payloads with `net::decode_response` or `net::response_value`
  so a malformed field cannot reach stderr through the error chain. Keep
  `HttpFailure` codes allowlisted. Check the real CLI with
  `python3 -B scripts/check-mcp-scopes.py` after building both binaries.
- Keep the `local_journal::OperationLock` guard alive through the entire
  operation. Preserve nonblocking exclusion and explicit unlock on drop.
  Run `cargo test --locked -p compute-client --lib journal` to exercise
  restart recovery and duplicate file handles.
- Hold `consumer::InputRegistration` for the lifetime of the published address.
  Check replacement and shutdown with `cargo test --locked -p compute-client --lib input_registration_requires_the_current_serving_process`.
- Edit desktop UI sources in the sibling `client-ui` checkout. Export there with
  `sh scripts/sync-embedded.sh ../client`. Keep generated assets in sync.
- This checkout owns the protocol. After any reviewed changes, run
  `sh scripts/sync-protocol.sh ../client` from the server checkout.
- PostgreSQL on the server owns account eligibility, the one-time registration
  credit, spending holds, settlement and audit. Display its exact amounts.
  Never grant credits locally or treat an unlock as permission to spend.
- Keep local control authenticated on loopback. Preserve the private peer
  allowlist, scoped credentials, image identity and sandbox checks. GPU
  inspection and estimates do not qualify GPU execution.

For [client authentication](README.md#client-authentication), keep enrollment,
pool tokens, OIDC exchange and local unlock separate. Use private temporary
files in tests. Run `python3 scripts/check-mcp-scopes.py` after building both
debug binaries and include `python3 scripts/test-package-notices.py` when
changing native packaging or embedded browser assets.

## GPU diagnostics

Run `python3 -B scripts/test-gpu-cuda.py` for offline guard and gap tests.
For a real device use the [bounded CUDA procedure](workloads/gpu/README.md#run-a-sustained-hardware-check).
Keep physical UUIDs and raw receipts private. Report the host test separately
from signed dispatch, sandbox device access and billing. A passing hardware
test cannot enable any of those capabilities.

## Cross-platform contribution

Use one Rust provider. Keep the Linux supervisor and workload controls inside
the dedicated guest on Mac and Windows. Follow the [VM setup](PROVIDER-DOCKER.md#prepare-a-cpu-provider-on-windows-or-mac).
Run `python3 -B scripts/test-provider-vm.py` for offline adapter checks.
The [provider installer](PROVIDER-DOCKER.md#operator-handoff-for-a-provider-vm)
uses `scripts/package-installer.py --provider` with `provider_vm.py`.
Keep the archive verifier shared with the checkout. Include the exact
`deploy/provider-mac.yaml` in the installer and offline test ZIP.
Test `--verify-only` without a VM and check the two-file install in
a fresh guest. Staging must never enroll or start a poller.
For a real Mac test follow the [Lima rehearsal](CONTRIBUTING.md#verify-the-mac-provider-guest).
Check the effective VM settings before upload. Preserve the no-mount rule,
loopback SSH, disabled forwarding and the shared archive verifier.
Keep guest staging, native host installation and completed job evidence separate.
Never count a Docker Desktop launch or a VM check as provider qualification.

For disconnect handling, run the [guest watchdog checks](CONTRIBUTING.md#verify-the-mac-provider-guest).
Retire only the matching expiry timer after reconciliation and a durable
termination marker. Keep the fallback armed if cleanup fails. Repeat the
[ten-job rehearsal](evidence/README.md) with the new package
and check for waiting timers before the original deadlines.

Keep the [native controls](docs/provider.md#choose-a-stop-control) consistent
with the machine console and operator MCP. Preserve the deprecated emergency
`pause` behavior for older automation. Use `pause-new` for admission only.
Hold the same local lock through the final policy check and journal commit.
Never hold it while waiting for Docker or network I/O. Before clearing STOP,
verify termination for all pending attempts. Run the
[offline recovery tests](CONTRIBUTING.md#verify-local-controls-and-recovery)
after changes to admission, journals, ownership checks or cleanup.

The packager and VM helper share `scripts/provider_kit.py`. Run
`python3 -B scripts/test-offline-image.py` with the VM tests. Keep the disk
floor aligned with `net::required_free_disk`. A staging check cannot approve
a machine or earn credits.

For CPU changes keep the Docker and parent cgroup limits identical. Use
`compute-protocol/src/cpu.rs` for limits and receipt bounds. Run
`cargo test --locked -p compute-protocol cpu::tests`, sync the coordinator
and run the [fractional CPU probes](CONTRIBUTING.md#check-small-cpu-allocations).
For end-to-end changes, use the server checkout's `docs/compute-tests.md`
to test small allocations. Compare live `cpu.max` with the signed limits
and report elapsed time separately from aggregate CPU time.
Keep the disposable VM checks on the supervisor socket. Source
`scripts/qualification-engine.sh` before touching host fixtures. Use
`require_probe_image` before creating any cgroup or starting a probe.
Run `python3 -B scripts/test-offline-launch.py OfflineKit` for the
context and image rejection cases.

## Peer transfer verification

After changes to transfer permits, checkpoints or receipts, run
`sh scripts/test-loopback.sh`. On disposable Linux, also run
[`sh scripts/test-peer-soak.sh`](CONTRIBUTING.md#run-a-1-gib-peer-transfer-test).
Keep test credentials and limits in the fixture. Report aggregate traffic,
per-result size, restart offset and network topology separately.

Run the [private pair test](CONTRIBUTING.md#test-a-private-peer-pair) after
changing sender, receiver or network settings. Keep both endpoints private.
Only the harness may carry control frames. Never log their contents. Record
namespace, VM and physical LAN outcomes separately in the [Verification scope](evidence/README.md).
Run both default and `--no-tx-offload` cases. Keep segmentation offload
disabled in `Peer::bind` unless both cases pass with the proposed transport.
An adapter can accept a handshake and fail on the first bulk write.

The native CLI's [job archive](docs/operations.md#export-one-job-as-an-archive) uses
`result_archive.rs` for paginated authorization and
`result_archive/archive.rs` for durable tar writes. Keep the save callback
inside `consumer::receive_result` before the signed ACK. Never accept an
archive filename from a peer. Avoid filesystem path tools in MCP.
Reuse a saved result only for an accepted task. Verify its signed dispatch,
recipient and original input with the same replay code as a fresh transfer.
A failed acknowledgment can leave a saved file for a pending task.
Only retry the original signed receipt for the last verified archive member
after checking the signed checkpoint, prefix hash, account, recipient and
current task selection. The coordinator must still accept the delivery.
Keep completed checkpoints free of transfer proofs.
Run [the opt-in archive test](CONTRIBUTING.md#test-large-job-archives) after
changing its framing, account binding or resume logic.

## Docker launcher checks

Keep automatic orphan removal disabled in both desktop launchers and
the provider. Preserve the caller's environment in PowerShell. Run
`pwsh -NoProfile -File scripts/test-local-engine.ps1` for the Docker stub.
On a disposable macOS or Linux engine, add `--powershell` to the
[signed kit test](docs/desktop-checks.md#3-test-a-signed-installation)
to run the packaged script with real Docker. Record this separately from
the native Windows run.
The [native installer check](DOCKER.md#qualify-an-installer-before-distribution)
uses a disposable engine and verifies that a second service survives
reinstall with `COMPOSE_REMOVE_ORPHANS=1` in the caller's environment.

## Peer storage

For result retention changes run `cargo test --locked -p compute-client --lib retention`
and the loopback suite. Keep candidate selection bounded by
`RESULT_RETENTION_BATCH`. Release the cache lock before contacting the
coordinator. Recheck file identity and age under the lock before removal.
Preserve [local expiry during outages](docs/operations.md#when-providers-remove-results).

Keep the [storage limits and recovery steps](docs/operations.md#recover-from-a-storage-limit)
in sync with `peer.rs` and `net.rs`. Keep admission under the cache lock.
Propagate typed limits to the UI and MCP without exposing local paths.
Run the client library tests for `capacity`, `quota` and `local_storage`
with a private `TMPDIR` above the free-space floor.

## Before handoff

Run from this checkout, selecting tests that cover your changes.

```sh
python3 scripts/check_docs.py
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
sh scripts/test-loopback.sh
python3 scripts/test-offline-launch.py
python3 scripts/test-desktop-kit.py
python3 scripts/test-release-manifest.py
```

Report simulated fixtures separately from actual Docker, gVisor and hardware
runs. Use disposable hosts for installation and execution tests. Preserve real
peer volumes, keys, pending results and private tokens. Update the README and
feature list together when behavior changes.
