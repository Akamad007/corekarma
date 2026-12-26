# Run the Linux coordinator from source

[Choose an installation](../README.md#start-here) ·
[Use an existing database](external-postgres.md) ·
[Check a release](release-readiness.md)

Use the **server checkout** for all commands. For an existing pool, first
confirm the Compose project, data volumes and backup location. To try a
native Rust binary in development, see [the native starter](#native-coordinator-with-docker-postgresql).

## Docker Compose on Linux

Run these commands in the **server checkout** on a Linux host with a local
Docker Engine, Compose v2, Buildx, Python 3.11+, OpenSSL 3 and curl.
Source builds need access to pinned build dependencies. The [signed kit](container-bundle.md#install-a-verified-archive)
includes both images for offline installation.

Keep a unique Compose project name for each pool. The server launchers
disable automatic removal of other services in the project. Reuse the
original project name when restarting or upgrading an existing pool.

**1. Check the host and choose the address before first startup.**

Use a fresh shell in the server checkout. Pin the local Docker socket
for this shell before contacting the engine.

```sh
set -eu
DOCKER_HOST=$(python3 start-container.py --local-endpoint)
unset DOCKER_CONTEXT
export DOCKER_HOST COMPOSE_REMOVE_ORPHANS=0
compose() { docker compose --env-file /dev/null -f compose.container.yaml "$@"; }
docker version --format '{{.Server.Os}}/{{.Server.Arch}}'
docker compose version
docker buildx version
python3 --version
openssl version
```

Use a local Unix socket and a matching Linux target. Keep the default
`https://localhost:9443` for a single-host check and skip the exports below.
To connect other machines, export these settings in the same shell. Replace
the example address with the server's actual private interface. Restrict access to trusted LAN
peers in the host and network firewall. Keep public forwarding disabled.

```sh
export POOL_BIND_ADDRESS=192.168.1.20
export POOL_TLS_HOST=192.168.1.20
export POOL_PORT=9443
```

A private DNS name such as `pool.lan` also works for `POOL_TLS_HOST` if every
client resolves it to that interface. The certificate uses this value on
first startup. Keep these settings for restarts. The launcher ignores the
checkout's `.env`. [Certificate renewal](operations.md#dashboard-readiness-and-certificate-renewal)

**2. Supply a trusted workload publisher public key and start the pool.**

The workload reviewer can create a key pair on a separate trusted machine
with `compute-cli publisher-keygen publisher.key publisher.pub`. Transfer
only `publisher.pub` through an authenticated channel. Keep `publisher.key`
with the reviewer. Both files look like 64 hexadecimal characters.

```sh
python3 start-container.py --export-ca .local/container-ca.pem /path/to/publisher.pub
```

Expect **Dashboard ready** and the HTTPS URL. The launcher builds a static
Scratch coordinator with the console embedded, pulls the pinned PostgreSQL
image if needed, and verifies HTTPS against the pool CA. PostgreSQL stays
on an internal network. To use locally verified preloaded images, add
`--image compute-pool-server:verified` and preload the pinned PostgreSQL
image too. This mode disables pulls and builds.

**3. [Verify readiness and sign in as the first administrator](container-bundle.md#verify-the-installation-and-sign-in).**
Use the same Docker context and project for follow-up commands. Keep
`.local/container` with backups of both Docker volumes. For an ordinary restart
of the same containers, run `compose start db` and then `compose start server`
using the helper in the sign-in guide. Verify readiness again. Running the
source launcher without `--image` rebuilds from the current tree and can apply
database migrations. Before an upgrade, retain the exact source and both
images and [rehearse recovery](docker-rollback.md).

After sign-in, [connect a client and a provider](../README.md#connect-the-first-machine).
Check [database migrations](../README.md#postgresql-migrations) before upgrading.

## Build a native Linux release

[Build and inspect the coordinator archive](../deploy/notices/README.md).
It includes the AWS launcher, per-program SHA-256, compiled dependencies
and runtime notices. Verify its signature before deploying to EC2.

## Package an offline Docker release

Build the coordinator OCI archive from the checkout you will use for
packaging. The release build passes
`--build-arg "POOL_SOURCE_SHA256=$(python3 scripts/build_inputs.py)"`
to Buildx. The packager checks the image against those inputs, including
the embedded dashboard. Everyday Compose source builds need no extra
arguments. [Build and verify the release OCI archive](release-readiness.md#artifact-and-deployment-checks)

Use the coordinator OCI archive and trusted index digest from the
release build. On a connected packaging host, Skopeo fetches the selected
official PostgreSQL platform. The assembler authenticates its index against
the pin in `compose.container.yaml` before selecting the platform manifest.

```sh
set -eu
arch=arm64                       # or amd64
version=$(git rev-parse HEAD)    # use the revision or version of the release build
mkdir -p signed-release
index_digest=$(python3 -c 'import json; print(json.load(open("release/server-build.json"))["containerimage.digest"])')
python3 scripts/package-container.py --platform "linux/$arch" --version "$version" \
  --server-oci release/server.oci.tar --expect-server-index "$index_digest" \
  --fetch-postgres --output-dir signed-release
```

To package entirely offline, replace `--fetch-postgres` with
`--postgres-oci release/postgres.oci.tar --postgres-index release/postgres-index.json`.
Supply the original registry index bytes and its matching platform image.

The assembler expects uncompressed OCI tar archives with gzip or uncompressed
image layers. It checks the coordinator's SPDX and BuildKit SLSA provenance
statements against the selected OCI platform manifest and preserves the
original statements in the kit. It verifies each filesystem against the
OCI config and stores each unique layer once.
Keep only the resulting versioned kit in the signing directory, then sign
its exact filename with the release key. [Release checks and signing](release-readiness.md)

The manual **Verify offline server kit** workflow builds and checks a single
architecture on a native Linux runner. It signs a disposable kit with a test
key, starts the packaged coordinator and PostgreSQL, signs into the dashboard,
then restarts from the kit and checks the account and local CA persisted.
The runner discards its test keys and artifacts. To run the same install
check on a matching disposable Linux Docker engine, use the trusted source
checkout for that release and run:

```sh
archive="compute-pool-server-$version-linux-$arch.tar.gz"
sh scripts/check-container.sh --release /trusted/release-public.pem signed-release "$archive"
```

The image includes a CycloneDX inventory tied to the executable and compressed license notices. The release workflow verifies BuildKit SPDX and SLSA attestations against the Scratch image manifest. [Docker release checks](release-readiness.md#artifact-and-deployment-checks)

## Native coordinator with Docker PostgreSQL

Use this development path to run a native Rust coordinator against PostgreSQL.
For a supported container runtime, start with [Docker Compose on Linux](#docker-compose-on-linux).

Install Rust 1.95.0, Docker Compose and Python 3.11+ first. In a clean Linux
terminal with no database settings, run the following from the server
checkout. The starter builds the release binary on first use, starts the
bundled database and serves HTTPS on loopback. Keep it running.

```sh
./start.sh /path/to/trusted-publisher.pub
```

In a second terminal in the same checkout, verify readiness and create
the first operator credentials once. Keep these settings in that terminal.
For browser access, follow [administrator sign-in](../STARTER.md#sign-in-and-verify),
using `target/release/compute-server` for a source build.

```sh
set -eu
umask 077
curl --noproxy '*' --cacert .local/pki/ca.pem -fsS https://localhost:9443/ready
export DATABASE_URL=postgresql://pool_runtime@127.0.0.1:55438/pool
export POOL_DATABASE_PASSWORD_FILE=.local/starter/runtime-password
export POOL_REQUIRE_RUNTIME_ROLE=true
s=target/release/compute-server
"$s" migrate --check
"$s" reconcile-credits
owner=$("$s" account --name owner)
"$s" token --account "$owner" --scope consumer --out .local/consumer.token
"$s" token --account "$owner" --scope enroll --out .local/first-node.token
"$s" token --account "$owner" --scope catalog --out .local/catalog.token
```

Generate the publisher key on the reviewer's machine with `compute-cli publisher-keygen publisher.key publisher.pub`. Copy only the public key to the coordinator and provider. User and node requests use HTTPS. Choose the real server hostname at PKI initialization and bind a reachable private address for multiple machines. Distribute the CA certificate, scoped token, and intended pool policy through authenticated channels. Keep the CA, dispatch signing key, and database credential under operator control. Enrollment tokens expire after ten minutes and can be consumed once.

To add a second machine, issue another enrollment token for its provider account and run the client installation on that machine. Each node has a distinct identity and local resource contribution. A pool administrator must approve its signed report in **Administration → Fleet** before it can take owner-funded jobs. [Review and approve reported capacity](provider-capacity.md)
