#!/bin/sh
# Invoked by check-container.sh after its synthetic admin and credentials exist.
set -eu
umask 077
[ "$#" = 3 ] || { echo "Expected smoke-test project, Compose file and fixture directory." >&2; exit 2; }
fixture=$1
compose_file=$2
fixture_dir=$3
repo=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
printf '%s\n' "$fixture" | grep -Eq '^pool-check-[0-9a-f]{32}$' || exit 2
case "${DOCKER_HOST:-}" in unix:///?*) ;; *) echo "Expected local smoke-test Docker socket." >&2; exit 2 ;; esac
unset DOCKER_CONTEXT
test -s "$fixture_dir/admin-password" && test -s "$fixture_dir/ca.pem"
original_secrets=${POOL_CONTAINER_SECRETS_DIR:?Expected smoke-test credentials}
fixture_compose() {
    docker compose --project-name "$fixture" --env-file /dev/null -f "$compose_file" "$@"
}
fixture_image() {
    container=$(fixture_compose ps -q "$1")
    test -n "$container" || return 1
    docker inspect --format '{{.Image}}' "$container"
}
db_image=$(fixture_image db)
server_image=$(fixture_image server)
for image in "$db_image" "$server_image"; do
    printf '%s\n' "$image" | grep -Eq '^sha256:[0-9a-f]{64}$' || exit 1
done
account_sql="SELECT id FROM accounts WHERE name='image-check'"
account=$(fixture_compose exec -T db psql -U pool -d pool -XqAt -c "$account_sql")
test -n "$account"
membership_record() {
    "$1" exec -T db psql -U pool -d pool -XqAt -v ON_ERROR_STOP=1 -v account="$account" <<'SQL'
SELECT o.id, p.account, p.pool,
       (SELECT count(*) FROM journals WHERE asset = 'contribution'),
       COALESCE(w.balance, 0), COALESCE(w.held, 0)
FROM pool_members p
JOIN outbox o ON o.entity = p.account AND o.kind = 'pool.member_added' AND o.data->>'pool' = p.pool
JOIN outbox cli ON cli.entity = p.account AND cli.kind = 'console.membership_changed'
 AND cli.data @> jsonb_build_object('source','operator_cli','table','pool_members',
    'database_login','pool_runtime','pool',p.pool,'granted',true,'changed',true)
LEFT JOIN wallets w ON w.account = p.account AND w.asset = 'contribution'
WHERE p.account = :'account' AND p.pool = 'restore-check';
SQL
}
# The invitation fixture contained a customer, restored sign-in and cleaned up
# its replacement client token and browser session. No secrets enter this diff.
containment_record() {
    "$1" exec -T db psql -U pool -d pool -XqAt -v ON_ERROR_STOP=1 -v operator="$account" <<'SQL'
SELECT o.id, o.entity, o.data
FROM outbox o JOIN accounts a ON a.id=o.entity
WHERE o.kind='console.account_contained' AND o.data->>'operator'=:'operator'
  AND NOT a.disabled
  AND NOT EXISTS (SELECT FROM console_sessions s WHERE s.account=a.id)
  AND NOT EXISTS (SELECT FROM tokens t WHERE t.account=a.id
                  AND t.scope IN ('consumer','consumer_read','enroll'))
ORDER BY o.id;
SQL
}
contained=$(containment_record fixture_compose)
test -n "$contained"
browser_revocations() {
    "$1" exec -T db psql -U pool -d pool -XqAt -v ON_ERROR_STOP=1 <<'SQL'
SELECT o.id, o.entity, o.data FROM outbox o
WHERE o.kind='console.browser_session_revoked'
  AND NOT EXISTS (SELECT FROM console_sessions s WHERE s.management_id=(o.data->>'session_id')::uuid)
ORDER BY o.id;
SQL
}
revoked=$(browser_revocations fixture_compose)
test "$(printf '%s\n' "$revoked" | grep -c .)" = 2
table_edits() {
  "$1" exec -T db psql -U pool -d pool -XqAt -v ON_ERROR_STOP=1 -v operator="$account" <<'SQL'
SELECT id,entity,kind,created,data FROM outbox
WHERE kind IN ('console.database_row_added','console.database_row_deleted','console.database_row_revoked')
  AND data->>'operator'=:'operator' AND data->>'table' IN ('pool_members','admission_limits','tokens','console_sessions')
  AND length(data->>'reason') >= 8
ORDER BY id;
SQL
}
edits=$(table_edits fixture_compose)
test "$(printf '%s\n' "$edits" | grep -c .)" = 7
original=$(membership_record fixture_compose)
event=${original%%|*}
test -n "$event"
test "$original" = "$event|$account|restore-check|0|0|0"

# Exercise the host-to-container key handoff using a synthetic enrolled
# machine and RFC 8032 test vector 2. The VM demo covers real enrollment.
node=$(fixture_compose exec -T db psql -U pool -d pool -XqAt -v ON_ERROR_STOP=1 -v account="$account" <<'SQL'
INSERT INTO nodes(id,owner_id,fingerprint) VALUES(gen_random_uuid(), :'account', 'restore-fixture') RETURNING id;
SQL
)
public=3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c
pin() {
    fixture_compose exec -T server compute-server trust-supervisor "$node" --public-key-stdin
}
supervisor_record() {
    "$1" exec -T db psql -U pool -d pool -XqAt -v ON_ERROR_STOP=1 -v node="$node" <<'SQL'
SELECT n.execution_key FROM nodes n JOIN outbox o ON o.entity=n.id
WHERE n.id=:'node' AND o.kind='supervisor.trusted' AND o.data->>'execution_public'=n.execution_key
  AND o.data @> jsonb_build_object('source','operator_cli','table','nodes','database_login','pool_runtime','changed',true);
SQL
}
if printf '%s\n%s\n' "$public" "$public" | pin >/dev/null 2>&1; then exit 1; fi
printf '%s\n' "$public" | pin
if pin <"$fixture_dir/publisher.pub" >/dev/null 2>&1; then exit 1; fi
test "$(supervisor_record fixture_compose)" = "$public"
printf '%s\n' 'PASS single supervisor pin via redirected stdin, malformed input and replacement denied'

scratch=$(mktemp -d "$fixture_dir/restore.XXXXXXXX")
project="pool-restore-$(python3 -c 'import uuid; print(uuid.uuid4().hex)')"
overlay="$scratch/restore.yaml"
restore_compose() {
    docker compose --project-name "$project" --env-file /dev/null -f "$compose_file" -f "$overlay" "$@"
}
cleanup() {
    rc=$?
    trap - EXIT
    if [ -f "$overlay" ]; then
        restore_compose down --volumes --timeout 5 >/dev/null || rc=1
    fi
    rm -rf -- "$scratch"
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Freeze coordinator writes before the upgrade snapshot. Leave PostgreSQL up.
fixture_compose stop server
fixture_server=$(fixture_compose ps --all -q server)
test -n "$fixture_server"
test "$(docker inspect --format '{{.State.Status}}' "$fixture_server")" = exited
fixture_compose exec -T db pg_dump -Fc -U pool -d pool >"$scratch/database.dump"
docker cp --archive "$fixture_server:/state/pki" - >"$scratch/pki.tar"
mkdir -p "$scratch/.local"
cp -Rp "$original_secrets" "$scratch/.local/container"
export POOL_CONTAINER_SECRETS_DIR="$scratch/.local/container"
POOL_INSTALLATION_ID=$(cd "$scratch" && python3 "$repo/scripts/init-local.py" \
    --container-publisher "$fixture_dir/publisher.pub" --require-existing --print-installation-id)
export POOL_INSTALLATION_ID
if [ -f "$POOL_CONTAINER_SECRETS_DIR/ca.sha256" ]; then
    POOL_EXPECTED_CA_SHA256=$(cat "$POOL_CONTAINER_SECRETS_DIR/ca.sha256")
    export POOL_EXPECTED_CA_SHA256
fi
export POOL_BIND_ADDRESS=127.0.0.1 POOL_PORT=0 POOL_TLS_HOST=localhost
printf 'services:\n  db:\n    image: "%s"\n  server:\n    image: "%s"\n  migrate:\n    image: "%s"\n' "$db_image" "$server_image" "$server_image" >"$overlay"
restore_compose up -d --no-build --pull never --wait --wait-timeout 90 db
restore_compose exec -T db pg_restore -U pool -d pool --no-acl --single-transaction --exit-on-error <"$scratch/database.dump"
restore_compose create --no-build --pull never server
restore_server=$(restore_compose ps --all --quiet server)
test -n "$restore_server"
if docker cp "$restore_server:/state/pki" - >/dev/null 2>&1; then
  echo 'Expected an empty coordinator state volume for the restore test.' >&2
  exit 1
fi
docker cp --archive - "$restore_server:/state" <"$scratch/pki.tar"
docker cp --archive "$restore_server:/state/pki" - >"$scratch/restored-pki.tar"
python3 - "$scratch/pki.tar" "$scratch/restored-pki.tar" <<'PY'
import hashlib
import sys
import tarfile

def inventory(path):
    result = {}
    with tarfile.open(path, "r:") as archive:
        for entry in archive:
            assert entry.name not in result, "Duplicate PKI archive entry"
            if entry.isfile():
                with archive.extractfile(entry) as stream:
                    digest = hashlib.file_digest(stream, "sha256").hexdigest()
            else:
                assert entry.isdir(), "Unexpected PKI archive entry type"
                digest = None
            result[entry.name] = (entry.uid, entry.gid, entry.mode, digest)
    return result

original = inventory(sys.argv[1])
assert original and original == inventory(sys.argv[2]), "Restored PKI archive differs"
PY
restore_compose up -d --no-build --pull never --wait --wait-timeout 90 server
test "$(restore_compose exec -T db psql -U pool -d pool -XqAt -c "$account_sql")" = "$account"
test "$(membership_record restore_compose)" = "$original"
restore_compose exec -T server compute-server pool-member "$account" restore-check
test "$(membership_record restore_compose)" = "$original"
replayed=$(restore_compose exec -T db psql -U pool -d pool -XqAt -v ON_ERROR_STOP=1 -v account="$account" <<'SQL'
SELECT count(*) FROM outbox
 WHERE kind='console.membership_changed' AND entity=:'account'
   AND data @> jsonb_build_object('source','operator_cli','table','pool_members',
     'database_login','pool_runtime','pool','restore-check','granted',true,'changed',false);
SQL
)
test "$replayed" = 1
test "$(table_edits restore_compose)" = "$edits"
echo "PASS restored database edit history, including operators, reasons and row values"
test "$(containment_record restore_compose)" = "$contained"
test "$(browser_revocations restore_compose)" = "$revoked"
printf '%s\n' 'PASS restored browser revocation events and absence of both revoked sessions'
test "$(supervisor_record restore_compose)" = "$public"
printf '%s\n' 'PASS restored supervisor key and audit record from stopped coordinator'
printf 'PASS restored containment history and absence of revoked customer credentials\n'
restore_compose exec -T server compute-server reconcile-credits
printf '%s\n' 'PASS restored membership replay recorded one no-op, one grant and no credits'
address=$(restore_compose port server 9443)
case "$address" in 127.0.0.1:*) ;; *) exit 1 ;; esac
port=${address##*:}
curl --fail --silent --show-error --retry 10 --retry-connrefused --retry-delay 1 \
    --max-time 2 --cacert "$fixture_dir/ca.pem" "https://localhost:$port/ready" >"$scratch/ready"
test "$(cat "$scratch/ready")" = ready
python3 "$repo/scripts/check-container-console.py" "$fixture_dir" "$port"
printf '%s\n' 'PASS restored PostgreSQL account and admin sign-in over HTTPS using the original CA, PKI and launcher credentials'
