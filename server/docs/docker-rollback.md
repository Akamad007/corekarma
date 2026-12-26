# Docker backup and rollback

## Save a pre-upgrade backup

Use this procedure only for the stock Docker kit or matching source
installation with its own dedicated PostgreSQL service. The restore skips
database access grants with `pg_restore --no-acl`. The `migrate` service
creates the `pool_runtime` login and installs the release's grants before
the coordinator starts. A database dump does not create PostgreSQL roles.
For custom roles, grants, a shared database or a native installation, use a
separate recovery plan that preserves your access policy. Keep the original
public CA certificate and fingerprint separately.

**Before an upgrade**, keep the previous signed kit or an exact, reviewed
copy of the source tree, including its Compose file and launcher. For a
source installation the procedure below assumes both original images
remain available on the same local engine. Keep verified copies off-host
for disaster recovery. A database dump contains neither image.

For a Docker installation, take the backup on encrypted operator storage. Run these
commands from the installation directory with the same local Docker context and
Compose project name as the running server. Drain providers, pause
submissions and stop any other writers, including replicas and administrative
commands. Wait for any migration to finish. The next steps stop the
coordinator and leave PostgreSQL running.
Keep the coordinator stopped until the upgrade or a deliberate restart.

```sh
set -eu
umask 077
: "${BACKUP_PARENT:?Set BACKUP_PARENT to an existing encrypted backup directory}"
DOCKER_HOST=$(python3 - <<'PY'
import os, runpy
print(runpy.run_path("start-container.py")["local_endpoint"](os.environ))
PY
)
unset DOCKER_CONTEXT
export DOCKER_HOST COMPOSE_REMOVE_ORPHANS=0
backup=$(mktemp -d "$BACKUP_PARENT/compute-pool.XXXXXXXX")
compose() { docker compose --env-file /dev/null -f compose.container.yaml "$@"; }
compose stop server
server=$(compose ps --all -q server)
test -n "$server"
test "$(docker inspect --format '{{.State.Status}}' "$server")" = exited
docker inspect --format '{{.Image}}' "$server" > "$backup/server.id"
docker inspect --format '{{.Image}}' "$(compose ps -q db)" > "$backup/postgres.id"
compose exec -T db pg_dump -U pool -d pool --format=custom > "$backup/pool.dump"
docker cp --archive "$server:/state/pki" - > "$backup/pki.tar"
tar -C .local -cf "$backup/launcher.tar" container
(cd "$backup" && sha256sum server.id postgres.id pool.dump pki.tar launcher.tar > SHA256SUMS)
printf 'Backup directory: %s\n' "$backup"
```

Keep the matching verified release and original startup settings with the
backup. The PKI archive contains private keys. The launcher archive contains
the owner password, derived runtime credential and identity records.
Protect both archives as secrets. To roll back to a release without a
`migrate` service, follow that release's recovery guide with its own backup.

## Rehearse a Docker rollback

Use a fresh Bash terminal so settings from the active deployment do not
carry over. In particular, keep the rehearsal on a separate local port.

Keep providers drained. Preserve the failed deployment's volumes and
records for reconciliation. Restore to new volumes in a separate Compose
project on loopback.

- **Signed kit**. Verify and extract the previous signed kit into a fresh
  private directory. Enter its `compute-pool-server` directory.
- **Source or preloaded image**. Enter a fresh, private copy of the previous
  source without `.local`. Use the engine holding the original images.
  Do not rebuild from a newer tree.

Use the original Unix operator and intended local Docker engine. Set `BACKUP`
to the absolute path of the trusted pre-upgrade backup, `PUBLISHER_KEY` to the
absolute path of the trusted workload publisher public key, and
`ROLLBACK_PROJECT` to a new Compose project name. Preserve the certificate
hostname in `POOL_TLS_HOST`. Choose a free loopback port in `POOL_PORT` if
`9444` is in use. Run the following in Bash.

Only PostgreSQL starts before the restore. Compose creates the dependent
containers without starting them. The script checks their pinned image
IDs and mount permissions before loading the snapshot. It restores the
keys through the stopped `server` container's writable `/state` volume.
The `migrate` service sees the same volume read-only so it can check the
saved CA pin before changing the database. Let the launcher start both.

```bash
set -euo pipefail
umask 077
: "${BACKUP:?Set the trusted pre-upgrade backup path}"
: "${PUBLISHER_KEY:?Set the trusted workload publisher public key path}"
: "${ROLLBACK_PROJECT:?Choose a fresh Compose project name}"
export COMPOSE_PROJECT_NAME="$ROLLBACK_PROJECT"
export POOL_BIND_ADDRESS=127.0.0.1 POOL_PORT="${POOL_PORT:-9444}"
export POOL_TLS_HOST="${POOL_TLS_HOST:-localhost}"

(cd "$BACKUP" && sha256sum --strict --check SHA256SUMS)
mkdir -m 700 .local
tar -C .local -xpf "$BACKUP/launcher.tar"
export POOL_CONTAINER_SECRETS_DIR="$PWD/.local/container"
POOL_INSTALLATION_ID=$(python3 scripts/init-local.py --container-publisher "$PUBLISHER_KEY" \
  --require-existing --print-installation-id)
POOL_EXPECTED_CA_SHA256=$(cat "$POOL_CONTAINER_SECRETS_DIR/ca.sha256")
export POOL_INSTALLATION_ID POOL_EXPECTED_CA_SHA256

DOCKER_HOST=$(python3 - <<'PY'
import os, runpy
print(runpy.run_path("start-container.py")["local_endpoint"](os.environ))
PY
)
export DOCKER_HOST COMPOSE_REMOVE_ORPHANS=0
unset DOCKER_CONTEXT
docker_local() { docker --host "$DOCKER_HOST" "$@"; }
compose() { docker_local compose --env-file /dev/null -f compose.container.yaml "$@"; }

volume_names=$(docker_local volume ls --format '{{.Name}}')
if printf '%s\n' "$volume_names" | grep -Fqx -e "${ROLLBACK_PROJECT}_database" -e "${ROLLBACK_PROJECT}_coordinator"; then
  echo 'Choose a restore project with no database or coordinator volumes.' >&2
  exit 1
fi
containers=$(compose ps --all --quiet)
test -z "$containers"

if [[ -f release.json ]]; then
  launch=(--bundle)
  refs=$(python3 - <<'PY' | tail -n 1
import os, runpy
launch = runpy.run_path("start-container.py")
images = launch["load_bundle"](["docker", "--host", os.environ["DOCKER_HOST"]], dict(os.environ))
print(images["server"], images["postgres"])
PY
)
  read -r POOL_RELEASE_SERVER_ID POOL_RELEASE_POSTGRES_ID <<<"$refs"
  [[ "$POOL_RELEASE_SERVER_ID" =~ ^sha256:[0-9a-f]{64}$ && "$POOL_RELEASE_POSTGRES_ID" =~ ^sha256:[0-9a-f]{64}$ ]]
  export POOL_RELEASE_SERVER_ID POOL_RELEASE_POSTGRES_ID
  expected_server=$POOL_RELEASE_SERVER_ID
else
  # A source checkout pins PostgreSQL in its original Compose file.
  POOL_SERVER_IMAGE=$(cat "$BACKUP/server.id")
  postgres_id=$(cat "$BACKUP/postgres.id")
  [[ "$POOL_SERVER_IMAGE" =~ ^sha256:[0-9a-f]{64}$ ]]
  [[ "$postgres_id" =~ ^sha256:[0-9a-f]{64}$ ]]
  export POOL_SERVER_IMAGE
  postgres_ref=$(compose config --format json | python3 -c 'import json,sys; print(json.load(sys.stdin)["services"]["db"]["image"])')
  test "$(docker_local image inspect --format '{{.Id}}' "$postgres_ref")" = "$postgres_id"
  test "$(docker_local image inspect --format '{{.Id}}' "$POOL_SERVER_IMAGE")" = "$POOL_SERVER_IMAGE"
  launch=(--image "$POOL_SERVER_IMAGE")
  expected_server=$POOL_SERVER_IMAGE
fi

compose up -d --no-build --pull never --wait db
compose create --no-recreate --no-build --pull never migrate server
server=$(compose ps --all --quiet server)
migrate=$(compose ps --all --quiet migrate)
for container in "$server" "$migrate"; do
  test -n "$container"
  test "$(docker_local inspect --format '{{.State.Status}}' "$container")" = created
  test "$(docker_local inspect --format '{{.Image}}' "$container")" = "$expected_server"
done
state='{{range .Mounts}}{{if eq .Destination "/state"}}{{.Name}}:{{.RW}}{{end}}{{end}}'
test "$(docker_local inspect --format "$state" "$server")" = "${ROLLBACK_PROJECT}_coordinator:true"
test "$(docker_local inspect --format "$state" "$migrate")" = "${ROLLBACK_PROJECT}_coordinator:false"
if docker_local cp "$server:/state/pki" - >/dev/null 2>&1; then
  echo 'Expected an empty coordinator volume for rollback.' >&2
  exit 1
fi
compose exec -T db pg_restore -U pool -d pool --no-acl --single-transaction --exit-on-error < "$BACKUP/pool.dump"
docker_local cp --archive - "$server:/state" < "$BACKUP/pki.tar"
python3 start-container.py "${launch[@]}" "$PUBLISHER_KEY"
```

## Check the restored pool

In the same Bash terminal, set `ORIGINAL_CA` to the absolute path of
the saved public CA. The following check sends the HTTPS request to the
loopback rehearsal while verifying the original DNS name or IPv4 address.
For an IPv6 TLS host enclose the address in square brackets in the URL.

```bash
curl --noproxy '*' -fsS --cacert "${ORIGINAL_CA:?Set the original public CA path}" \
  --connect-to "::$POOL_BIND_ADDRESS:$POOL_PORT" "https://$POOL_TLS_HOST:$POOL_PORT/ready"
compose exec -T server compute-server migrate --check
compose exec -T server compute-server reconcile-credits
```

Expect `ready`, current migration history and no credit discrepancies.
If migration failed, inspect `compose logs --tail 50 migrate` locally.
Do not start the coordinator with the owner credential.
For a private LAN hostname,
ensure your isolated browser resolves it to the rehearsal address before
signing in. Sign in to an existing account and verify
known ledger totals. The restored database contains the pre-upgrade snapshot.
Reconcile subsequent attempts, settlements, and account changes against the
retained deployment before resuming providers or redirecting clients. Keep
the rehearsal on loopback until those checks pass.

