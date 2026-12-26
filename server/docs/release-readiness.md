# Release readiness

See the [December 19 CPU and GPU security audit](security-audit-2026-12-19.md)
for live CPU evidence and the open GPU release gates.

Use reviewed server and client revisions with their corresponding UI
snapshots. Qualify the actual packages for each advertised target. Private
LAN verification covers owner-funded Linux gVisor CPU execution and
[opt-in contribution-credit billing](../evidence/README.md).
GPU execution and cash-funded dispatch remain release gates.

For an external database using `pool_runtime`, review
[effective privileges](operations.md#separate-runtime-login) before
upgrading. An inherited `TEMPORARY` grant or an unexpected role membership
now blocks the runtime login. Rehearse both the grant and read-only
preflight with the target credentials before switching traffic.

[Build the native archive](../deploy/notices/README.md) in a clean checkout.
Check the exact Cargo build inventory and executable hashes before signing.
Recheck the release Docker contexts whenever the inventory helpers change.

Verify the native archive signature, extract into a fresh private directory
and enter `deploy/aws`. Run `python3 -B -m unittest -v test_launch test_plan` and
`python3 -B check_cli.py` with AWS CLI v2 available. Both checks use
synthetic responses. Keep this directory paired with its signed executable.

Before an AWS rollout, follow the [private deployment guide](../deploy/aws/README.md)
and repeat [database and logging checks](verification.md#external-postgresql-and-aws-deployment-checks).
Verify a private RDS writer, separate IAM roles, denial of unpinned S3
versions, password rotation, CloudWatch delivery and recovery of a
matched database and EBS snapshot. The local fixtures do not exercise
AWS authorization. Keep public access disabled throughout.

The integrated Linux ARM64 test used the signed coordinator kit with its
pinned PostgreSQL image, plus the signed desktop and provider kits. The
receipt records the exact archive hashes for the owner-funded CPU workflow.
The artifacts used disposable signing keys in an isolated Linux VM.
[Integrated verification](verification.md#integrated-scratch-cpu-deployment-on-linux-arm64)

The earlier ARM64 desktop and CPU provider kits were tested with the signed
coordinator. The desktop's authenticated quote, usage history, and CSV
export matched PostgreSQL after two verified contribution-credit jobs.
Cold install and upgrade also passed on Linux and on Apple silicon with
Colima. See `evidence/paired-credit-release.json` in the client repository.

A complete native Linux ARM64 BuildKit run produced the coordinator Scratch image
and its attestations directly from the Dockerfile. The fresh test-signed kit passed
offline install, restart, and PostgreSQL restore on classic and containerd Docker
image stores. [Verification scope](../evidence/README.md)

## Check a signed server kit

Use the trusted checkout for the release, Python 3.11+ and OpenSSL 3.
Replace `PUBLIC_KEY` with the independently trusted Ed25519 public key path.
`DIRECTORY` contains the archive, `SHA256SUMS` and `SHA256SUMS.sig`.
`ARCHIVE_NAME` is the exact expected filename without a directory.

1. On macOS or Linux, check either architecture offline. This command needs
   no Docker access. It cleans up its private extraction on exit.

   ```sh
   sh scripts/check-container.sh --check-only PUBLIC_KEY DIRECTORY ARCHIVE_NAME
   ```

2. On a disposable Linux Docker host matching the archive architecture, test
   the two-file installer, HTTPS startup, database permissions, restart and restore.

   ```sh
   sh scripts/check-container.sh --release PUBLIC_KEY DIRECTORY ARCHIVE_NAME
   ```

Both commands authenticate the archive and compare the coordinator build
fingerprint, evidence digests, pinned PostgreSQL image, Docker metadata,
launcher, both Compose files and guides before contacting Docker. A mismatch
means the kit cannot qualify this checkout. Select the matching revision
or build and sign a fresh kit. Keep the old archive intact for rollback.
Matching the fingerprint checks the build's recorded inputs. It does not
independently prove how the binary was compiled.

The Linux release check also runs `--external-image-id` twice, validates
the external Compose configuration and compares the result with the image
running in the bundled installation. Use an empty engine to cover cold
import. Before deploying with an existing database, rehearse the
[external installation](external-postgres.md) against a private test
writer with the same TLS and role rules. The configuration check alone
does not exercise the database.

The [checkout comparison](../evidence/README.md) rejected an older
signed ARM64 kit on macOS and inside a Linux VM. The [Verification scope](../evidence/README.md) exercised the earlier kit separately.

The [Mac-hosted Linux VM check](../evidence/README.md) exercised
`--install-server` with an earlier test-signed ARM64 release. Both Docker
image stores started empty. Loopback HTTPS passed before and after restart.
The account, CA pin, database credential and volumes survived. That archive
predates `--export-ca`. Repeat the full release check with the exact new
archive before deployment.

BuildKit 0.35.2 and the Syft image pinned in release CI also produced the ARM64
coordinator kit. Offline install and restore passed on both image stores. The
archive identity test ran on both stores and checked Compose after retagging the
images. [Pinned BuildKit verification](../evidence/README.md)

The explicit mount directories fixed coordinator startup on the classic Docker
image store under containerd umask `0077`. Fresh startup under `0077` remains
unqualified on the containerd image store. Both stores passed cold install and
recovery under `0022`.
[Verification scope](../evidence/README.md)

The [non-root image checks](../evidence/README.md) stopped
both the standalone check and regular bundled startup before credential
setup on the affected engine. On the other three configurations the new
launcher checked both entrypoints without changing running services or
pool data. These tests used the previous ARM64 binaries. Repeat the signed
release test with the new images to cover database migrations and recovery.

The launcher diagnoses the known entrypoint permission failures. On the
containerd store, the exact test-signed ARM64 kit restored HTTPS startup when
its affected images were reimported after correcting the engine umask.
[Offline installation and recovery](container-bundle.md#diagnose-entrypoint-permission-errors)

The offline server kit includes a backup and rollback runbook. Its commands
were exercised on native Linux ARM64 with both Docker image stores. The
rehearsal switched between distinct image artifacts of the same coordinator
binary and simulated a newer schema to test rejection before restoring the
pre-upgrade database, PKI, and credentials.
[Verification scope](../evidence/README.md)

The test-signed Linux ARM64 kit with PostgreSQL migration 66 passed cold
installation, restart, and database restore on both image stores. The full
offline archive is 114.7 MiB including PostgreSQL. The coordinator runtime
contains 15.1 MiB of files, including its license notices and SBOM.

[Migration 66 and artifact verification](../evidence/README.md)

## Test the Linux starter

Use a disposable Linux VM with a local Docker Engine, Compose v2, Python 3.11+,
curl and a preloaded PostgreSQL image matching the starter. Reserve loopback
ports 55438 and 49445. Extract a verified starter in a new private directory.
From the extracted `compute-pool-server` directory, run the test script from
the matching source checkout with a test publisher's public key.

```sh
sh /path/to/server/scripts/check-starter-recovery.sh /path/to/test-publisher.pub
```

The fixture checks active PostgreSQL sessions, rejects a changed runtime
role, restores missing derived credentials, verifies HTTPS and reuses a
consumer token after restart. It calls `check-container-console.py` for
administrator and customer access checks against the restricted database
login. It removes its own temporary Compose database
volume on exit. Keep real credentials and volumes off this VM.

To check an upgrade, repeat in another clean extraction with a verified
schema 29 or 68 server executable as the second argument. That run uses the
older binary only to initialize the database and credentials. Verify the
reported old and current SQLx versions and the preserved account.

## Test the installed AWS launcher

Use a clean, disposable Ubuntu VM with Docker Engine, containerd, GNU
coreutils, util-linux, iproute2, curl, OpenSSL and Python 3.11+. Leave the
VM disconnected from production networks and credentials. Verify and extract
both server kits for the VM architecture into trusted directories first.
The native kit supplies the executable and AWS tools. The container kit
supplies the PostgreSQL image. The test executes trusted kit code as root.

From the server checkout, set `NATIVE` to the folder containing
`bin/compute-server` and `CONTAINER` to the folder containing
`start-container.py` and `images.tar`. Run the following in the VM.

```bash
sudo unshare --net --mount --propagation private \
  bash scripts/check-aws-runtime.sh "${NATIVE:?}" "${CONTAINER:?}"
```

The check starts temporary Docker and containerd processes with private
storage. It publishes no ports. It runs the launcher as a non-root user
with a read-only installation and per-service tmpfs. It tests pending
migrations, grants, HTTPS, operator actions, stale configuration, password
rotation and redaction. The account recovery check must refuse ordinary
suspension of the last administrator, preserve the emergency lockout
through a password reset and verify all three operator events in PostgreSQL.
AWS responses are synthetic.

For changes to the service or logging configuration, use the extended
check below instead. It requires a systemd VM with cgroup v2 delegation
and PID, IPC, UTS, cgroup and mount namespace support. Tested on Ubuntu
24.04 ARM64 with systemd 255.

```bash
sudo unshare --net --mount --propagation private \
  bash scripts/check-aws-runtime.sh "${NATIVE:?}" "${CONTAINER:?}" --systemd
```

The VM runs one transient scope. A second systemd instance inside that
scope loads the packaged units and its own journal. The check deliberately
kills its test coordinator, waits for recovery, then tests a mismatched
secret and the optional log file. Allow two 15-second restart delays.
The test leaves the VM's normal service configuration alone. Discard the
VM afterward. Repeat the installation on private EC2 to verify IAM, RDS,
EBS, boot ordering, secret rotation and CloudWatch delivery.

### Test a native provider with the server

Set `CLIENT` to the verified, extracted Linux native client kit matching
the VM. Run this variant to include both provider units in the same test.

```bash
sudo unshare --net --mount --propagation private \
  bash scripts/check-aws-runtime.sh "${NATIVE:?}" "${CONTAINER:?}" --systemd "${CLIENT:?}"
```

Before issuing credentials, the test runs the packaged agent's
`preflight` command. It checks the disk reserve, confirms that engine
checks are skipped when Docker is absent and verifies that the supervisor
state directory stays empty.

The test issues an enrollment token through the admin console API, enrolls
a synthetic provider, pins its supervisor key and checks fresh reports in
PostgreSQL. A 128 MiB temporary filesystem tests the 1 GiB disk reserve.
The nested manager has an inert Docker dependency and no engine socket.
After the disk test, admission must stay closed for the missing runtime,
including after each service crashes. This test does not execute workloads.

## Installation checks

Run `python3 scripts/check_docs.py` in each fresh checkout. Include the
launchers, embedded UI files, feature lists, agent guides and support
scripts in the release revision. A local check includes new non-ignored
files, so it cannot establish what a clone of the revision contains.
Compare the source digests from `python3 scripts/build_inputs.py` in the
two Rust checkouts against the exact inputs used to build the images.

Repeat [enrollment and recovery](verification.md#docker-enrollment-and-recovery)
using the candidate archives. Verify the original CA, supervisor key,
revocations and credit reconciliation after restoring into empty volumes.

## Provider renewal gate

Check [the agent renewal results](verification.md#provider-certificate-renewal)
against the exact release hashes. No schema change is needed. On a disposable
pool, test the lost response, manual reload and automatic renewal before
upgrading providers. Check that the old key loses lease access after overlap.
Confirm jobs and peer pickup work with the new key. Before rolling out, record
which pollers still need manual rotation and monitor their expiry.

## Migration 77 monitoring indexes

Drain writes and [rehearse the index builds](operations.md#postgresql-index-maintenance)
on a disposable restore. Run the PostgreSQL test
`private_scrape_counts_arrays_and_recovers_from_contention` with `--ignored`.
The container release check scrapes HTTPS using a dedicated metrics token.
Verify the [monitoring signals](operations.md#private-monitoring) before
restoring traffic. Treat a missing sample as unknown.

## Migration 75 operator history

- Schedule a maintenance window for the outbox index rebuild. Budget space
  for both indexes until commit. Run the [migration checks](operations.md#check-the-active-schema)
  before accepting writes. Upgrade the server CLI with the coordinator.
- Run the ignored PostgreSQL test `cli_history_is_atomic_and_distinguishes_retries`.
  Check rollback on audit failure, name reservations and concurrent revocations.
- In the disposable container check, verify CLI account and password events
  through HTTPS and confirm pool and supervisor records survive restoration.
  Run the [table history check](console.md#identify-a-server-cli-change) for the
  actual installation. Verify that host logs distinguish individual operators.

## Migrations 71 to 74 and administrator access

Upgrade every coordinator and operator CLI during one maintenance window.
Drain and back up the database first. The system credit issuer must remain
disabled. Test the [administrator recovery procedure](console.md#recover-administrator-access)
on the disposable restore before rollout.

- Allow time for migration 74 to rebuild the table history index. Verify the
  [active schema](operations.md#check-the-active-schema) and test that revoking
  one browser leaves the client token active. Revoking that token should end
  its dependent sessions. Confirm the events survive restore.
- Run the PostgreSQL tests for competing operator changes and database
  projections. Review visible fields when adding a table or column.
- Run `python3 scripts/check-browser-ui.py --database` with an isolated
  Firefox profile and the sibling client checkout. This uses demo data.
- Run the packaged HTTPS checks and restore in `scripts/check-container.sh`.
  Verify regular sessions cannot browse database rows, membership and
  admission changes require reasons, and event order remains numeric across
  pagination. Retain evidence for the target package and database version.

## Migration 70 browser sessions

Back up PostgreSQL and the matching coordinator state before the upgrade.
Deploy the console and coordinator together. Migration 70 gives active
sessions public IDs while preserving original deadlines. Sign in twice
with a disposable account in separate browser profiles. Revoke the other
session. Check that only the selected session fails on its next request
and that a single audit event survives backup and restore.
[Browser controls](console.md#browser-sessions)

## Customer credential containment

Deploy the matching server UI and Rust coordinator together. Containment requires
schema 69 or later. Before enabling operator access, run the [PostgreSQL concurrency
test](../AGENTS.md) and [HTTPS checks](../scripts/check-container-console.py)
on a disposable installation. Verify that the [restore test](../scripts/check-container-restore.sh)
finds the containment event and no revoked customer credentials in a backup
taken **after** the incident. An older backup can restore a compromised token.
Keep the pool isolated until you reconcile all newer access changes.

## Migration 69 and client token inventory

Back up the database and matching signing state. Schedule an upgrade window
for the table changes and partial index build. Migration 69 gives active
customer tokens separate UUIDs and preserves their expiry. Older issue times
stay unknown. Fresh issuance records a timestamp. Deploy the matching web
assets and coordinator together.

On a disposable copy, check a valid monitoring token before and after
upgrade. Sign in with a customer password and check **Settings → Active
client tokens**. Run the [HTTPS fixture](../scripts/check-container-console.py)
through the container checks. Confirm another account cannot revoke the token,
a repeated revocation leaves one audit entry and unrelated tokens still work.
Restore the database and keys in isolation before declaring the upgrade safe.

## Migration 68 and client access

Read the [authentication guide](authentication.md) before upgrading. Revoke
old CLI tokens if their original 24-hour lifetime is unacceptable. The new
one-hour maximum applies at issuance. Five pending enrollment codes limit
unused access, with no new limit on already enrolled machines.

Migration 68 adds the partial index `tokens_pending_enrollment` on
`tokens(account, expires)`. Plan time for index creation on a large token
table. Check the [Verification scope](../evidence/README.md)
and repeat the HTTPS, revocation and restore tests with the intended package.
The native packager rejects stale embedded UI assets. Use a clean Cargo
target when restoring a checkout with preserved modification times.

## Migration 67 release checklist

[Schema upgrade, automatic award and CPU settlement results](verification.md#registration-credits-and-onboarding)
cover the recorded migration 67 binaries on Linux ARM64. Repeat these checks with the
exact installer intended for distribution.

1. Use matching server, client and UI snapshots. The verification records
   above predate migration 67 and the automatic registration award.
   An old archive cannot deliver these changes.
2. Back up the database and PKI. Stop prior binaries before upgrading.
   Verify the existing ledger and preserve the original backup for rollback.
   Earlier operator grants count as prior funding. Never reset a spent wallet
   to reissue the award.
3. On an isolated copy, verify one eligible registration and repeat the poll.
   Check for one award and one audit event. Check that signup and pool
   membership alone earn nothing. Run `compute-server reconcile-credits`.
4. Check `/ready` and the scheduler counters under [Operations](operations.md).
   Test sign-in, the checklist, an approved CPU job and direct result pickup.
   Reconcile again after restarting and restoring the database.
5. Sign the final tested packages with a trusted release key. Verify the exact
   archives on the platforms you advertise. A disposable test key is suitable
   only for rehearsal. Keep GPU execution and cash-funded dispatch disabled.

## Verify all four components

Use one CoreKarma checkout containing `server`, `client`, `server-ui` and
`client-ui`. Install Git, Python 3.11+, OpenSSL 3, Node 24.20.x, npm, diff and shasum.
The check runs each project's code. Use a clean build environment with no
deployment credentials. From the server checkout, run

```sh
sh scripts/check-release-set.sh > /tmp/corekarma-release-set.txt
```

On success, keep the Git revision and two build input hashes with
your release evidence. For an offline rerun, set `npm_config_offline=true`
and supply a populated npm cache. An empty receipt or a nonzero exit means
the check failed. Use the same revisions for packaging and compare both
hashes with the packaged source identities.

The check rejects changes in the working tree. It makes a temporary local
clone, checks installation and feature links, compares the protocol and
both embedded UIs, verifies the migration manifest and runs the TypeScript
tests and bundle checks. The server manifest and packaging suites exercise
both installation paths with temporary signing keys and synthetic archives.
The client tests compare synthetic AMD64 and ARM64 desktop and provider
kits with the checkout. They reject stale build inputs and modified
installer files. This check disables Docker import. Qualify the actual images separately.
It also builds the combined desktop checks ZIP, compares the installer,
checker, CPU example and server license with the selected checkouts,
and runs both the desktop and MCP suites from the extracted ZIP. The
desktop tests sign synthetic releases using temporary keys, exercise
the two-file installer and reject tampered packages. A clean clone catches missing
files that an existing build directory can hide.

Continue with the Rust and deployment tests below before signing.
Before release, run the
[live pickup test](compute-tests.md#verify-the-installed-docker-mcp-connection)
on the exact signed kit and repeat with interrupted delivery.

## Source and security checks

Before packaging the server and client, check that the
coordinator's vendored protocol matches the selected client checkout. From
the server checkout, run:

```sh
sh scripts/sync-protocol.sh --check ../client
```

The check exits on differences without writing to either checkout. For an
intentional protocol update, review the canonical client changes first. Run
the same command without `--check` to refresh the vendor copy. Review the
vendor diff and qualify the rebuilt kits together.

From each repository, use its pinned Rust toolchain and run:

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
sh scripts/check-dependencies.sh
```

Run the frontend checks in `server-ui` and `client-ui`. From each UI repository,
review `npm audit` output in `frontend/` and use
`sh scripts/sync-embedded.sh --check ../server` or `../client` to confirm the
snapshot against its backend. Backend CI checks the embedded hashes and runs
`scripts/test-frontend-sbom.py` for the bundled third-party modules.

In the client checkout, run `sh scripts/check-container.sh` to build both runtime targets, inspect their contents, and unlock a temporary instance of the desktop Compose service.

In the server checkout, run `sh scripts/check-container.sh` to verify the coordinator image, the
internal database network, HTTPS readiness, and restart persistence.
The static coordinator has a 32 MiB runtime filesystem budget. The desktop and provider source images have a 32 MiB budget each.
They stream regular files from Docker's filesystem export and count each
hard-linked file once. This measures the unpacked application container
without its volumes. Docker's reported image size, PostgreSQL, BuildKit
cache, and the static offline kit are separate measurements.

New server kits have a 128 MiB budget for both the distributable archive and
its embedded `images.tar`, including PostgreSQL. CI signing handoff checks the
same limit before copying, rejects a source whose length changes during the
copy, and publishes the candidate only after its tested SHA-256 matches.
[Coordinator kit size verification](../evidence/README.md)

The coordinator packager checks that the static image contains one architecture-matched executable and its release evidence, and caps its uncompressed layers at 32 MiB. Legacy coordinator kits retain their 64 MiB limit. Client CI enforces a 32 MiB uncompressed layer cap per
source-built desktop and provider image. These checks count layer contents hidden
by later layers and repeated layers even when the archive stores one copy. The
desktop and provider image checks also inspect their executable-bound SBOMs.
The desktop excludes Bollard and NVML. The static provider includes Bollard
for the CPU supervisor. NVIDIA inventory uses NVML in the native GNU/Linux
supervisor. The pinned PostgreSQL image has a separate packaging path.
Run the server's ignored PostgreSQL tests with `DATABASE_URL` pointing to a
disposable instance. Run the qualified CPU, MCP, and peer pickup tests with
the built binaries in a disposable Linux VM. Exercise the exact installer
and signed binaries on each advertised platform. Check desktop unlock,
job submission, result pickup, upgrade with preserved state, and uninstall.
[CPU and MCP tests](compute-tests.md) · [Verification record](verification.md)

## Dependency audit status

The December 11 offline check passed advisories, bans, licenses and
sources for both Linux musl targets in both repositories. Cargo Deny
0.22.2 used RustSec revision `9af89d8`. Chrono and the affected Dalek
version are absent from these target graphs. Verify current registry yank
status and advisories before each release. On a Linux AMD64 build host,
`sh scripts/check-dependencies.sh --download-linux-x86_64` verifies and
runs the same tool version as CI.

[Repository dependency audit](../evidence/dependency-audit.md)

## Artifact and deployment checks

Each current application image is a static Scratch build. It carries
`LICENSE`, `notices.tar.gz`, and `SBOM.cdx.json` under
`/usr/share/doc/compute-pool/`. The CycloneDX inventory binds the executable,
Cargo lockfile, and notices to the build. It includes embedded JavaScript
dependencies where they ship. Legacy Debian images have separate OS package
evidence.

The client offline image workflow checks its embedded evidence and archive
size before packaging. For the coordinator, save a BuildKit OCI export with
SPDX and SLSA attestations for the exact image manifest. The verifier expects
the static runtime label and rejects Debian package entries for that runtime.

```sh
mkdir -p release
scanner=docker.io/docker/buildkit-syft-scanner:1.13.0@sha256:a190379321cf51fba8c284a1834555b55e7bf58d577d574db23370461defc430
docker buildx build --platform linux/arm64 --tag compute-pool-server:release \
  --build-arg "POOL_SOURCE_SHA256=$(python3 scripts/build_inputs.py)" \
  --attest="type=sbom,generator=$scanner" --provenance=mode=min \
  --metadata-file release/server-build.json \
  --output type=oci,dest=release/server.oci.tar .
index_digest=$(python3 -c 'import json; print(json.load(open("release/server-build.json"))["containerimage.digest"])')
python3 scripts/check-oci-sbom.py release/server.oci.tar --platform linux/arm64 \
  --expect-index "$index_digest" --require-provenance > release/server-sbom-verification.json
```

Build and package the offline server kit from the same reviewed checkout.
`scripts/build_inputs.py` hashes the coordinator's Docker build inputs,
including the embedded UI. The packager recomputes that fingerprint and
rejects a coordinator image with a missing or different value. Ordinary
source builds through `start-container.py` require no build argument.

For a multi-platform coordinator export, pass `--platform` once per platform
to the verifier. Keep the OCI archive and sign the release checksums.
Buildx records the index digest. The verifier records the manifest and SPDX
statement digests for each platform. Docker's classic image store can drop
attestations during `--load`.
[Docker SBOM attestations](https://docs.docker.com/build/metadata/attestations/sbom/) · [OCI exporter](https://docs.docker.com/build/exporters/oci-docker/)

Offline server packaging requires one BuildKit SLSA provenance statement per selected platform. The verifier accepts BuildKit’s v1 and v0.2 schemas, checks the build type and matches every subject to the platform manifest digest. The kit preserves the original statement bytes and the manifest that contained them. A standalone SPDX inventory check can omit `--require-provenance`. Trust in the builder and the release signing key remains an operator decision. [Pinned BuildKit provenance format](https://github.com/moby/buildkit/blob/v0.35.2/docs/attestations/slsa-provenance.md)

New offline kits accept static executables with matching embedded evidence. The distributions in the local `dist/` directory predate this format and need rebuilding from current source before release.
The static provider kit serves CPU workloads. NVIDIA inventory uses the native
GNU/Linux build and still requires compatible hardware. GPU dispatch and
billing remain subject to separate qualification.


- Build from the reviewed source revisions and regenerate checksums, SBOMs,
  and third-party notices for those exact binaries and container images.
- [Sign and verify](#sign-and-verify-an-offline-release) the exact archives.
- Verify native macOS and Windows Docker Desktop installation before claiming
  native support. Run the approved NVIDIA workload through the actual agent
  and verify device isolation and attribution before enabling GPU dispatch.
- Verify Checkout, Connect, refunds, and reconciliation with a dedicated
  Stripe test account before offering that flow. Keep live payments disabled
  until independently qualified for the intended deployment.
- Test upgrade and rollback against a disposable copy of PostgreSQL with the
  current peer state preserved. [Operations guide](operations.md)

## Sign and verify an offline release

From a trusted checkout of either repository, use Python 3.11 or later and
OpenSSL 3 on `PATH`. After qualifying the final archive, stage it in a fresh
directory. Use a filename unique to this release so installers can require the
intended version during verification. The following commands use
`compute-pool-desktop-0.1.0.zip` as the staged filename.

```sh
name=compute-pool-desktop-0.1.0.zip
digest=${QUALIFIED_DESKTOP_SHA256:?Set the digest from the successful native qualification}
python3 scripts/release-manifest.py sign "$RELEASE_PRIVATE_PEM" ./sealed-release "$name" \
  --expect "$name" "$digest"
sh scripts/verify-release.sh "$TRUSTED_RELEASE_PUBLIC_PEM" ./sealed-release "$name"
```

The signer requires an explicit Ed25519 private PEM outside the staging
directory. It writes `SHA256SUMS` and `SHA256SUMS.sig` next to the archive.
List all filenames first when signing a release with multiple artifacts. Pass
one `--expect NAME SHA256` per file using its recorded qualification or
verification digest. The staging directory must contain exactly those files
before signing. Keep build workspaces and signing keys elsewhere.

For a server host without source code,
[prepare the installer](container-bundle.md#prepare-the-two-file-installer)
and distribute its SHA-256 independently of the two files.

For checkout-based verification, give installers the archive and both manifest files. Establish the expected
filename and trusted public key through an independent channel. From a trusted
client checkout, use `--extract-desktop` with one exact desktop ZIP filename
and a fresh directory under a parent you control. It installs only the native
image from the authenticated copy and removes the temporary ZIP. For the
offline Docker server kit, use the trusted server checkout and pass
`--install-server NEW_DIRECTORY` with one exact filename. Follow the
[server install instructions](container-bundle.md#2-verify-and-extract).
The installer verifies the snapshot before extracting the bounded file set.
The `--stage PRIVATE_INSTALL_DIRECTORY` option copies one verified archive
without extracting it. Without a destination option, the verifier checks
the selected artifacts in place.

Historical development signatures use a development key. Maintain separate
keys for release signing, workload publishing, and provider enrollment. During
a release-key rotation, distribute the successor public key through the same
independent trust channel before issuing installers under it.
