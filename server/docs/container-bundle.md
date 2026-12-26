# Install the CoreKarma server offline

This kit runs a private HTTPS coordinator and console on Linux.
Choose bundled PostgreSQL or connect to an existing private writer.
Workloads run on separately enrolled providers. The coordinator stores job
records and receipts. Peers transfer files directly.

## Features and limits

- Manage customers, invitations, scoped access and machine approvals in the
  browser. Providers still choose their local limits and allowed workloads.
- Track approved CPU jobs, task arrays, recurring schedules, retries, usage
  and delivery receipts. Use a separate client to submit files and retrieve
  results. Keep peers reachable on the private network.
- Set `POOL_ENABLE_CONTRIBUTION_CREDITS=true` in the launcher shell before
  starting the server to enable credit-funded work. New accounts start at zero.
  The first approved CPU offer that qualifies for sharing with another pool
  member earns the one-time registration credit.

- The kit supplies both Docker images. It does not include a provider,
  customer client, signing keys or a trusted release verifier.

Start with [installation](#install-a-verified-archive), [sign-in](#verify-the-installation-and-sign-in),
[upgrades](#upgrade-an-existing-pool) or [troubleshooting](#troubleshoot-startup).

## Install a verified archive

Start in a clean shell. Complete steps 1 and 2 for either database.
For an existing database, switch to [external PostgreSQL](external-postgres.md)
immediately after extraction. The normal startup command creates a local
database and refuses external settings to avoid starting the wrong pool.

**Upgrading?** Use [the upgrade sequence](#upgrade-an-existing-pool).
The following steps describe a fresh installation.

### 1. Check the host and keys

Use a local Linux Docker Engine with a Unix socket, Compose v2, Python 3.11+,
OpenSSL 3, Bash, GNU coreutils, tar and curl. Check versions on the server host.

```sh
docker version --format '{{.Server.Os}}/{{.Server.Arch}}'
docker compose version
python3 --version
openssl version
```

Match the archive to `linux/amd64` or `linux/arm64`. Choose one way to
authenticate the release before taking the host offline.

| If you have | Bring to the server | Obtain independently |
|---|---|---|
| A two-file installer | `install-server.pyz` and its original unopened `.tar.gz` in the same folder | Installer SHA-256 for this release and architecture |
| A trusted server checkout | Original archive, `SHA256SUMS` and `SHA256SUMS.sig` in the release directory | Release public key and exact archive name |

Both paths also need the **workload publisher public key** (`publisher.pub`)
to start the coordinator. A reviewer can run
`compute-cli publisher-keygen publisher.key publisher.pub` on a separate
trusted machine. This key authorizes workload definitions. Keep both
private keys off the server.

### 2. Verify and extract

Use a directory you control. Allow 300 MiB free for verification and
extraction, plus space for Docker and the database. Use **one** of the
following paths. Run from the parent of a new installation folder.

**Two files.** The installer is executable code. Confirm its checksum
through a separate trusted channel before running it. Set
`INSTALLER_SHA256` to the operator's 64 lowercase hex digits. Keep the
original archive name. No source checkout or network connection is needed.

```sh
set -eu
: "${INSTALLER_SHA256:?Set the independently trusted installer digest}"
test "$(sha256sum install-server.pyz | cut -d ' ' -f1)" = "$INSTALLER_SHA256"
python3 -I install-server.pyz
cd compute-pool-install/compute-pool-server
```

Use `--destination NEW_DIRECTORY` to choose a different folder. To inspect
the archive without keeping an installation, use `--verify-only` after
the same checksum check. This needs 300 MiB of temporary space and can
also run on macOS. It checks the archive without testing Docker or booting
the server.

**Trusted checkout.** Replace the example name and paths. Keep
`verify-release.sh`, `release-manifest.py`, `server_kit.py` and
`offline_kit_limits.py` together in the trusted checkout's `scripts/`.
Never use verification code from inside an unverified archive.

```sh
set -eu
archive=compute-pool-server-VERSION-linux-arm64.tar.gz
sh /trusted/compute-pool-server/scripts/verify-release.sh /trusted/release-public.pem /media/release \
  "$archive" --install-server compute-pool-install
cd compute-pool-install/compute-pool-server
```

The verifier checks the Ed25519 signature and hashes a private copy before
unpacking it. It accepts only the expected files within size limits, checks
the version and platform against the requested filename and removes the
temporary archive. It leaves existing installations untouched. A successful
run gives you `INSTALL.md` and `start-container.py`. Docker starts in step 3.

If verification fails, stop. Check the release filename, trusted key and
signed inventory with the operator. Keep the original signed files for
recovery. Never extract a rejected archive by hand.

**Using your own PostgreSQL writer?** Continue with
[external PostgreSQL](external-postgres.md) in the verified directory.
The remaining startup and upgrade steps here apply to bundled PostgreSQL.

#### Select the local engine

Continue in the verified directory containing `start-container.py`.
For first startup and in each new maintenance shell run the
following block first. It checks the Docker context locally, pins its
Unix socket and disables automatic removal of other services.

```sh
set -eu
DOCKER_HOST=$(python3 start-container.py --local-endpoint)
unset DOCKER_CONTEXT
export DOCKER_HOST COMPOSE_REMOVE_ORPHANS=0
compose() { docker compose --env-file /dev/null -f compose.container.yaml "$@"; }
```

### Check the images before downtime

This optional check runs automatically during bundled startup. To test an
upgrade while the previous pool is still serving requests, run it from the
new verified kit on the same Linux engine and Compose project.

```sh
python3 start-container.py --check-images
```

The check imports missing release images into Docker and keeps them there.
It runs PostgreSQL's version command and the coordinator's help command as
non-root users in temporary containers with read-only roots, no network and
no pool data or credentials. Each command has a 30-second timeout. The check
does not run migrations, create pool volumes, publish ports or restart the
running pool. A pass confirms entrypoint access. You still need a matching
backup and an HTTPS readiness check after launch.

If either check fails, keep the current service running. For access errors,
[check image permissions](#diagnose-entrypoint-permission-errors) before
retrying. Never switch to root or turn off Docker protections to force a pass.

### 3. Choose a private address and launch

The default URL is `https://localhost:9443`. For this single-host check,
skip the exports. For LAN access, replace the example address with the
server's actual private interface **before first startup**. `POOL_TLS_HOST`
can also be a private DNS name resolving to that address. Permit only trusted
peers at the firewall. Keep public forwarding off.

```sh
export POOL_BIND_ADDRESS=192.168.1.20
export POOL_TLS_HOST=192.168.1.20
export POOL_PORT=9443
```

Set options in the shell. The launcher ignores checkout `.env` files.
Keep these settings, Compose project name and Docker context for restarts.
The launcher forwards a limited set of CLI paths and pool settings. Use
`DOCKER_CONFIG` for the local CLI configuration. It ignores ambient AWS
credentials, `DOCKER_AUTH_CONFIG`, `COMPOSE_ENV_FILES` and proxy variables
when running Docker. If the engine cannot pull images directly, use the
verified offline kit.
The default Compose project is `compute-pool-container`. Set a unique
`COMPOSE_PROJECT_NAME` for each independent pool sharing an engine.
The launcher disables automatic removal of services from other Compose
files, even if your shell sets `COMPOSE_REMOVE_ORPHANS=1`. A project name
still identifies one set of server and database services.
Supply the reviewer's public key path below.

```sh
python3 start-container.py --bundle --export-ca .local/container-ca.pem /path/to/publisher.pub
```

Wait for `Dashboard ready`. The launcher checks both image identities,
starts PostgreSQL, runs migrations, starts the coordinator, verifies
HTTPS and exports the **public pool CA** used for that check.
Keep the extracted kit, `.local/container` and both
Docker volumes. After interruption, rerun the same command. An export
conflict leaves the coordinator running and preserves the existing file.
Check the pool identity before choosing a new export path.

## Verify the installation and sign in

These steps work for the signed kit and the Compose source build. Use Bash
from the directory where you launched the coordinator. In a new shell,
[pin the engine and define the compose command](#select-the-local-engine) first.

**1. Check readiness.** Replace the example URL with the printed address
for a LAN deployment. Expect `db` and `server` to be healthy and curl to
print `ready`. The one-time `migrate` service should show `Exited (0)`.
Compare the SHA-256 fingerprint with the launcher's printed value after
removing the colons and ignoring case.

```sh
compose ps --all
openssl x509 -in .local/container-ca.pem -noout -sha256 -fingerprint
curl --noproxy '*' --fail --silent --show-error --cacert .local/container-ca.pem https://localhost:9443/ready
```

If readiness fails, confirm the hostname resolves to the private interface,
check the port and inspect `compose logs --tail 50 db migrate server` locally. Keep
TLS verification on. See [permission errors](#diagnose-entrypoint-permission-errors)
for a Docker entrypoint failure.

**2. Create the administrator once.** Keep the printed account UUID for
recovery. If the account already exists, use its known UUID and skip creation.

```sh
admin=$(compose exec -T server compute-server account --name pool-admin)
printf 'Administrator account ID: %s\n' "$admin"
```

Set a unique password of at least 15 characters, at most 1,024 UTF-8 bytes,
without control characters. This interactive Bash block sends it over
stdin and keeps it out of command history. If the password command fails,
retry this block with the same UUID in `admin`.

```bash
(
  set +x
  set +a
  set -euo pipefail
  : "${admin:?Set admin to the administrator account UUID}"
  unset password
  IFS= read -r -s -p 'New administrator password: ' password
  printf '\n'
  printf '%s\n' "$password" | compose exec -T server compute-server console-password \
    --account "$admin" --password-stdin --admin
)
```

**3. Sign in.** Trust the verified public CA for this pool in the intended
client or dedicated browser profile. Open the printed HTTPS URL, choose
**Password**, and sign in as `pool-admin`. Expect **Customers**. Use
**Invitations** to invite a regular customer. Self-service signup is off
by default. Give clients the public CA and HTTPS URL over an authenticated
channel. Never distribute database passwords, private keys or administrator
credentials to clients.

For table administration, append `/admin` to the same HTTPS address and
sign in with the administrator password. Open **Database** for redacted
rows. **Table history** shows changes. Only customer pool memberships and
admission limits support direct adds and deletes. Create and test a second
administrator before rotating access. Keep `--admin` on password resets.

**4. Check and preserve state.** Run the [database checks](#check-the-running-database)
before enabling sharing. Use `compose stop` for maintenance and the original
launcher command to start again. Preserve the volumes during a restart.
Rehearse [backup and recovery](docker-rollback.md) before accepting real work.

## Check the running database

From the installation directory, use the same local Docker context and
Compose project as the launcher. These commands use the running server's
restricted `pool_runtime` login through its configured `DATABASE_URL` and
mounted password file. No host database tools or published PostgreSQL port
are needed.

```sh
compose exec -T server compute-server migrate --check &&
  compose exec -T server compute-server reconcile-credits
```

Both checks are read-only. Expect `PostgreSQL migration history is current
through version …` followed by `Contribution credit reconciliation passed`.
The first compares PostgreSQL migration history with the **running image**
and exits zero only on an exact match. The second checks credit records.
Investigate discrepancies before allowing new work. A matching history
cannot detect manual schema edits.

`compose exec` cannot check a stopped service or a newly extracted release.
Rehearse an upgrade on an isolated restore before switching the live pool.
Use the [new release's launcher for upgrades](#upgrade-an-existing-pool).
Never grant schema ownership to the running server or run a standalone
migration inside it.

### Which service can change the database?

| Service | PostgreSQL access |
|---|---|
| `db` | Initializes the dedicated database with the bootstrap owner `pool`. PostgreSQL reads the runtime password from a separate mounted file when creating the runtime login. |
| `migrate` | Runs `compute-server container-migrate` as `pool` using the same pinned image as `server`. It checks the saved CA on established installations through a read-only `/state` mount, applies SQLx migrations, configures the runtime login and grants, then exits without opening a listener. |
| `server` | Starts after successful migration. The HTTPS coordinator and every `compose exec -T server compute-server` command use `pool_runtime`. It can read migration history and append to `journals`, `transfers`, `registration_credits` and `outbox`. It cannot rewrite or delete those records. |

The launcher calls `scripts/init-local.py` to derive `runtime-password`
from `postgres-password` using HMAC. Both files stay under the operator's
private `.local/container/` directory. Of these two credentials, the
server container receives only the runtime password. Preserve this
directory as a unit. Never edit either file to reset a login. These
restrictions apply to the application role. Host and database
administrators retain privileged access.

## Connect a provider

1. In **Customers**, open the customer's account and generate a single-use
   enrollment token for the Linux provider. The owner has ten minutes to
   enroll using the provider kit's `PROVIDER-DOCKER.md`.
2. Obtain the enrolled node UUID and `supervisor.pub` from the owner.
   Confirm both over an independent trusted channel. This key verifies
   execution records. The desktop needs the separate **peer** public key
   to authorize input transfers. Never exchange private keys.
3. In the coordinator directory, use the same local Docker context and
   Compose project. Set `NODE_ID` to the enrolled node UUID. Run this with
   the verified public key file on the **host**.

```bash
compose exec -T server compute-server trust-supervisor "${NODE_ID:?Set the enrolled node UUID}" \
  --public-key-stdin < supervisor.pub
```

Success exits silently. Repeating the command with the same key is safe.
The coordinator rejects a changed key or a revoked node. Check the UUID and
key source if that happens. Revoke and re-enroll a compromised machine.

4. Review the signed capacity report in **Administration → Fleet**. Publish
   a reviewed workload in the catalog and have the owner allow its exact
   image and pool locally. For the first job, use a funded customer and
   a separate eligible provider. Configure private result transfer addresses
   on both peers. In the desktop, retrieve the verified output before
   relying on the setup.


## Upgrade an existing pool

1. Drain providers and pause submissions. Keep the previous signed kit,
   administrator account ID, operator settings and trusted publisher key.
   Make a [backup](docker-rollback.md#save-a-pre-upgrade-backup) and
   [rehearse restoration](docker-rollback.md#rehearse-a-docker-rollback).
2. [Verify and extract](#2-verify-and-extract) the new kit in a fresh
   directory. **Do not launch it yet.** Use the same Unix operator, local
   Docker engine, Compose project, bind address, TLS name and port. Reapply
   any signup and credit settings explicitly.
3. Set `OLD_KIT` and `NEW_KIT` to the absolute paths of the two extracted
   `compute-pool-server` directories. Set `PUBLISHER_KEY` to the original
   public key's absolute path. Run the following in Bash. It preserves both
   named volumes and copies the launcher credentials with their permissions.

```bash
set -euo pipefail
cd "${OLD_KIT:?Set the old installation directory}"
test -s .local/container/ca.sha256
test -f .local/container/established
test -f "${PUBLISHER_KEY:?Set the publisher public key}"
test -f "${NEW_KIT:?Set the extracted new kit directory}/release.json"
DOCKER_HOST=$(python3 "$NEW_KIT/start-container.py" --local-endpoint)
unset DOCKER_CONTEXT
export DOCKER_HOST COMPOSE_REMOVE_ORPHANS=0
mkdir -m 700 "$NEW_KIT/.local"
cp -a .local/container "$NEW_KIT/.local/"
docker compose --env-file /dev/null -f compose.container.yaml down
cd "$NEW_KIT"
python3 start-container.py --bundle --export-ca .local/container-ca.pem "$PUBLISHER_KEY"
```

4. Repeat [readiness and sign-in](#verify-the-installation-and-sign-in)
   with the original CA fingerprint and existing account. Run the
   [database checks](#check-the-running-database) in the new directory before
   resuming providers. Keep the old directory and backup.

If the old kit predates either `ca.sha256` or `established`, stop before
switching releases. Verify the original CA and both volumes against a
trusted backup and rehearse migration in isolation first. Never create
empty marker files. If an upgrade fails after database migration, use
[the rollback procedure](docker-rollback.md#rehearse-a-docker-rollback).
Starting an older binary against a newer schema can damage the deployment.

## Troubleshoot startup

| Symptom | Next step |
|---|---|
| Signature or image check fails | Stop. Recheck the architecture, expected filename, signed manifest and independent key. Stage the correct release into a new directory. |
| Compose timeout | Run the launcher's printed log command. If PostgreSQL is recovering normally, retry the original launcher with `--wait-timeout 900` for a 15-minute readiness wait. |
| Missing volume or installation mismatch | Check the local Docker context and Compose project name. Restore the matching database, PKI and credentials together. Never delete a surviving volume to bypass the check. |
| `migrate` exits nonzero or the runtime login fails | Inspect `compose logs --tail 50 migrate server`. Confirm the original CA pin and matching `.local/container` backup. Rerun the launcher after correcting the cause. Keep the owner password out of `server`. |
| Unexpected `pool_runtime` role or privileges | Stop the upgrade. Confirm that this is the dedicated installation. Inspect role ownership, memberships and grants. Never promote the runtime login or disable the role check. |
| `migrate --check` reports pending versions | The check exits nonzero and applies nothing. An empty schema reports all versions pending. On a running pool, confirm the selected project, volumes and release before proceeding. |
| Failed, missing or unknown migration or changed checksum | Keep writers stopped. Inspect the release and PostgreSQL history. Never edit checksums or delete migration records. Recover the matching backup if necessary. |
| Dashboard fails TLS verification | Check DNS, the clock, `POOL_TLS_HOST` and the pool CA fingerprint. Renew an expiring leaf as described below. A changed CA requires investigation. |
| Docker cannot execute the entrypoint | See [entrypoint permissions](#diagnose-entrypoint-permission-errors). |

The server certificate lasts 90 days. Before it expires, use the original
host settings and project in the installation directory. Renew the leaf
under the existing CA, restart the coordinator and run the original
launcher command to verify the dashboard again.

```sh
compose exec -T server compute-server renew-server-cert --dir /state/pki --host "${POOL_TLS_HOST:-localhost}"
compose restart server
```

## What the launcher checks

Both images ship in `images.tar`. The launcher checks the engine architecture and verifies both image IDs and their filesystem layers. It passes those immutable IDs to Compose, so retagging a local image cannot change which coordinator or database starts. Startup uses the local Unix socket and disables image pulls and builds. Repeat the same command after an interruption. Preserve the extracted directory, its generated `.local/container` secrets and the Docker volumes together for upgrades and recovery.

New kits tag each image by its portable manifest digest. Images imported from
earlier kits under config-digest tags can remain available for rollback.

During assembly, the packager verifies the original OCI blob and expanded
filesystem hashes for each layer. It embeds the original layer bytes, including
gzip-compressed blobs, so the extracted `images.tar` uses less disk space. The
packager streams it into the kit and enforces limits on both stored and
expanded data. Keep the source OCI archives available until assembly finishes.

The coordinator's Docker health check authenticates the loopback TLS service
using the pool CA and `POOL_TLS_HOST`. It requires `/ready` to return `200` and
confirm the coordinator's PostgreSQL connection. On SIGTERM or SIGINT, the
coordinator stops accepting requests and gives active HTTPS requests up to five
seconds to finish before closing their connections.

The first successful launch records the CA fingerprint in `.local/container/ca.sha256`
and recreates just the coordinator container with that pin. Preserve this
record with the credential and volume backups. The launcher passes the pin as
a required startup argument on subsequent starts. The coordinator checks it
before connecting to PostgreSQL or opening its listener.
If it reports a missing or different CA, restore the matching PKI and launcher
state from backup.

The `evidence/` directory contains the coordinator's original SPDX and BuildKit SLSA provenance statements. Both identify the exact OCI platform manifest. The receipt records their SHA-256 digests and the digest of each enclosing attestation manifest. The kit includes a separate provenance manifest when the builder publishes one. It also preserves the official PostgreSQL index and selected platform manifest. The release signature authenticates the archived evidence. Keep the signed kit available for offline restoration.

New coordinator images use a static Rust executable in a Scratch runtime. The image contains the coordinator, license, SBOM, notices, and an unprivileged `/state` directory. The kit verifies the executable, its pinned target and SBOM, and the original BuildKit SPDX and provenance. PostgreSQL ships as its separately pinned image.

The coordinator image includes root-owned mount directories with mode `0755`
for Docker init at `/sbin` and Compose secrets at `/run/secrets`. The installer
sets the secret file permissions separately. On Linux ARM64 with Docker Engine
29.2.1, offline installation and recovery passed on the classic image store
with containerd umasks `0022` and `0077`, and on the containerd image store with
`0022`. A fresh containerd image store under `0077` failed to start both the
pinned PostgreSQL image and the coordinator. See the
startup verification record in the source checkout at
`evidence/coordinator-docker-init.json`.

### Diagnose entrypoint permission errors

If an image check reports a permission error or Docker could not execute `docker-entrypoint.sh` or
`docker-init`, review the project log command printed by the launcher. A Docker
Engine using the containerd image store can hit this error when its containerd
service has a restrictive umask. On a systemd host, inspect the engine and any
separate containerd unit:

```sh
docker info --format '{{json .DriverStatus}}'
systemctl show -p UMask docker.service containerd.service
```

Use the verified `0022` setting for a fresh containerd image store. For an
existing pool, preserve the matching database, PKI, and launcher credentials
with the [backup and restore procedure](docker-rollback.md) before changing
engine settings. Docker separates classic and containerd image stores.
Changing stores can hide existing containers and requires coordination with
other workloads on the host. [Docker image store documentation](https://docs.docker.com/engine/storage/containerd/)

Restarting the affected containerd store with `0022` left the existing image
snapshots unusable in the recovery test. Reimporting the two verified release
images after their old snapshots were removed restored HTTPS startup while
keeping both project volumes and the generated database credentials. On a
dedicated pool host, schedule downtime, stop the pool without removing its
volumes, and have the operator replace only the affected images. If the images
are shared with other projects, plan recovery with the engine administrator.

## Retain an install-tested archive for signing

**Release maintainers only.** This section requires the separate server
source checkout. Operators installing an existing kit can skip it.

New coordinator kits include their pinned PostgreSQL image and fit within 128
MiB. The release workflow checks this budget again during the signing handoff.

In **Verify offline server kit**, select `private-lan` and the target architecture. Run the default branch on a dedicated native Linux runner labeled `compute-pool-offline-release` with local Docker, Compose, Buildx, skopeo, Python 3.11+, and OpenSSL 3 installed. Set the repository variable `POOL_SERVER_RELEASE_ROOT` to an absolute, existing 0700 directory owned by the runner. The builder needs access to the pinned build dependencies. A successful native install test leaves one unsigned archive at `$POOL_SERVER_RELEASE_ROOT/<tested-sha256>/<archive>`. The workflow summary records the commit, platform, BuildKit index, and tested SHA-256. The hosted smoke mode discards its temporary files.

Transfer the archive privately to a fresh, owner-only `release` directory in
the trusted checkout on the signing machine. Match its name and digest to
the successful workflow summary. The test signing key is ephemeral. Use
your separate offline release key for distribution. Run from that checkout.

```sh
set -eu
: "${TRUSTED_SOURCE:?Set the trusted server checkout directory}"
archive=compute-pool-server-COMMIT-linux-amd64.tar.gz
digest=${TESTED_KIT_SHA256:?Set the digest from the successful private qualification}
python3 "$TRUSTED_SOURCE/scripts/release-manifest.py" sign "$RELEASE_PRIVATE_PEM" ./release "$archive" \
  --expect "$archive" "$digest"
sh "$TRUSTED_SOURCE/scripts/verify-release.sh" "$TRUSTED_RELEASE_PUBLIC_PEM" ./release "$archive"
```

### Prepare the two-file installer

Use the trusted server checkout and the sealed release from the previous
step. The builder verifies the signature, archive and file layout in
temporary storage. Use a new output path outside the sealed directory.

```sh
set -eu
mkdir -m 700 server-handoff
sh "$TRUSTED_SOURCE/scripts/verify-release.sh" "$TRUSTED_RELEASE_PUBLIC_PEM" \
  ./release "$archive" --package-server server-handoff/install-server.pyz
cp "./release/$archive" server-handoff/
python3 -I server-handoff/install-server.pyz --verify-only
```

Send the two files together. Deliver the printed **installer SHA-256**
through an independently authenticated channel with the release version
and platform. Anyone able to replace both the installer and its trusted
checksum could replace the embedded public key and verification code.
Generate a fresh installer for each signed release and architecture.
The installer embeds the public key, signed inventory and exact filename.
Keep the signed originals for rollback and audit.
