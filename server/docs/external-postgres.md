# Run the server container with external PostgreSQL

Use this path for one Linux Docker host with a separately managed
PostgreSQL writer. For [private EC2 with RDS, Secrets Manager and S3](../deploy/aws/README.md),
use the native service instead. For [a local pool with bundled PostgreSQL](container-bundle.md),
use the local installer. Keep each deployment's database and PKI together.

## Prepare

Use a dedicated database, a non-superuser schema owner and an existing
`pool_runtime` login. Follow [the role requirements](operations.md#separate-runtime-login)
before the first install or upgrade. Default `PUBLIC` temporary-table
rights must be removed on the dedicated database.
The owner applies SQLx changes. The server checks the schema on startup.
External mode never provisions logins. Allow 12 server connections plus
headroom for maintenance and operator commands.

Use Docker Engine on Linux with a local Unix socket, Compose v2 and
Python 3.11+. For an offline release, verify and extract the archive
using steps 1 and 2 of the [installation guide](container-bundle.md).
Open a fresh Bash shell in the verified directory containing
`compose.external.yaml` and `start-container.py`, or in a trusted server
checkout. Pin the local engine before loading an image.

```bash
set +x
set -euo pipefail
umask 077
DOCKER_HOST=$(python3 start-container.py --local-endpoint)
unset DOCKER_CONTEXT
export DOCKER_HOST COMPOSE_REMOVE_ORPHANS=0
pool() { docker compose --env-file /dev/null -f compose.external.yaml "$@"; }
```

## Choose one image source

**Verified release kit.** Run this before setting database credentials.
The command can load both images from the offline archive. It checks
their local identities and runs only the coordinator help command in a
network-disabled container. It prints the immutable local image ID. It
never launches PostgreSQL, creates pool volumes or runs migrations.

```bash
POOL_SERVER_IMAGE=$(python3 start-container.py --external-image-id)
export POOL_SERVER_IMAGE
```

**Source checkout only.** Build in a trusted environment. Record the
resulting ID and compare it with your deployment record before reuse.

```bash
docker build --tag corekarma:local .
POOL_SERVER_IMAGE=$(docker image inspect corekarma:local --format '{{.Id}}')
export POOL_SERVER_IMAGE
```

## Configure the connection

Use the hostname on the PostgreSQL certificate. Put no username, password
or query parameters in the URL. Use an independently verified provider CA
bundle in PEM format and a trusted publisher public key. The publisher key
is 64 lowercase hexadecimal characters. Keep its private key off the host.

```bash
export DATABASE_URL=postgresql://private-host:5432/pool
export POOL_DATABASE_USER=pool_owner
export POOL_STATE=/srv/corekarma/state
export POOL_PUBLISHER_FILE=/srv/corekarma/publisher.pub
export POOL_DATABASE_CA_FILE=/srv/corekarma/rds-ca.pem
export POOL_DATABASE_PASSWORD_FILE=/run/corekarma/owner-password
export POOL_TLS_HOST=localhost
export POOL_PORT=9443
pool config --services
```

Expect only `server`. The container uses UID and GID 10001. Have the host
secret manager create **separate** owner and runtime files readable only
by that UID, mode 0400 or 0600, inside a private directory. Each file contains
one password line, at most 1,024 UTF-8 bytes. Use regular files. Check
ownership as seen inside the container if using user namespace remapping.
Both public files must be readable by the service. Restrict the host and
container network to your private deployment.

## Start a new pool

Mount encrypted persistent storage at the state directory first. Give UID
10001 ownership and mode 0700. Run the following **once** for a fresh
database. On a restored installation preserve the original identity and pin.

```bash
pool run --rm --no-deps -T server init-pki --dir /state/pki --host "$POOL_TLS_HOST"
sudo openssl x509 -in "$POOL_STATE/pki/ca.pem" -outform DER | sha256sum
```

Save the fingerprint independently and copy the public CA to a trusted
location for dashboard checks. Review `pool run --rm --no-deps -T server migrate --check`
before changes. A new schema reports pending versions with a nonzero exit.
Stop on connection errors, permission errors, unknown versions or checksum
mismatches. Proceed only after checking the endpoint and migration history.

Switch **both** credential settings after the owner finishes. The Compose
service starts with `--require-runtime-role`. A leftover owner login
prevents startup. The runtime check below validates the login, grants and
schema before starting HTTPS.

```bash
export POOL_EXPECTED_CA_SHA256=replace_with_the_verified_64_digit_fingerprint
pool run --rm --no-deps -T server migrate --grant-runtime
export POOL_DATABASE_USER=pool_runtime
export POOL_DATABASE_PASSWORD_FILE=/run/corekarma/runtime-password
pool run --rm --no-deps -T server --require-runtime-role migrate --check
pool up -d --wait --wait-timeout 120
pool exec -T server compute-server reconcile-credits
curl --noproxy '*' -fsS --cacert /path/to/verified/ca.pem "https://localhost:$POOL_PORT/ready"
```

Expect `ready`. A standby can pass the migration check. If startup reports
`PostgreSQL is read-only`, confirm the private writer endpoint and ask the
database administrator to check transaction defaults for `pool_runtime`.
Keep the restricted login and TLS settings in place.
[Readiness troubleshooting](operations.md#monitor-the-coordinator)

Remove access to the owner secret after the maintenance
step. The runtime only mounts its own password file. The container
publishes HTTPS on host loopback. The PostgreSQL TLS identity and the
dashboard identity are separate. Never supply a database password on
the command line or put a secret in the repository.

Create the first administrator once. Save the account UUID in case the
password step needs to be retried.

```bash
admin=$(pool exec -T server compute-server account --name pool-admin)
printf 'Administrator ID %s\n' "$admin"
(
  set +a
  unset password
  IFS= read -r -s -p 'Administrator password (15 or more characters): ' password
  printf '\n'
  printf '%s\n' "$password" | pool exec -T server compute-server console-password \
    --account "$admin" --password-stdin --admin
)
```

Open `https://localhost:9443/admin` with the verified pool CA. For access
from other machines, use the private network and TLS setup in the AWS
guide. Never forward the port publicly.

## Restart, rotate or upgrade

In a new shell, [pin the engine and define the pool command](#prepare) again.
Retain the exact image ID, state path, fingerprint, database endpoint,
runtime credential source, CA, publisher key and Compose project. Restore
the **runtime** settings before subsequent starts. Run `pool up -d --wait`.
To pick up replaced secret files, drain work and use
`pool up -d --force-recreate --wait`. Verify readiness and reconciliation.
For upgrades, stop writes, back up the database and matching PKI, rehearse
the restore, check the candidate, then reapply the migration and grant
step with the owner. Switch back to the runtime settings before serving.
If a check fails, leave the service stopped. Keep the original image
and matched database and PKI backup together for rollback. Review
`pool logs --tail=100 server` privately. See the source repository for
[schema checks](operations.md#check-the-active-schema) and [request diagnostics](logging.md).
