#!/bin/sh
# Exercise an extracted Linux kit in a disposable Docker VM, from a fresh directory.
set -eu
umask 077
test "$#" -ge 1 && test "$#" -le 2 || {
    echo 'Supply the workload publisher public key and optionally a schema 29 or 68 coordinator binary.' >&2
    exit 2
}
publisher=$(realpath "$1")
scripts=$(dirname "$(realpath "$0")")
test -f "$scripts/check-container-console.py"
initial_binary=./bin/compute-server
if [ "$#" -eq 2 ]; then
    initial_binary=$(realpath "$2")
    test -x "$initial_binary"
fi
test -x ./bin/compute-server && test -x ./start.sh && test ! -e .local
unset DATABASE_URL COMPUTE_SERVER_BIN POOL_ALLOW_SIGNUP POOL_EXTERNAL_POSTGRES POOL_DATABASE_USER
unset POOL_DATABASE_PASSWORD_FILE POOL_DATABASE_PASSWORD POOL_DATABASE_CA_FILE POOL_REQUIRE_RUNTIME_ROLE
export POOL_TLS_HOST=localhost POOL_BIND=127.0.0.1:49445
COMPOSE_PROJECT_NAME=$(python3 -c 'import secrets; print("pool-start-check-"+secrets.token_hex(8))')
export COMPOSE_PROJECT_NAME
db() { docker compose -f compose.yaml "$@"; }
runtime_cli() {
    DATABASE_URL=postgresql://pool_runtime@127.0.0.1:55438/pool \
        POOL_DATABASE_PASSWORD_FILE=.local/starter/runtime-password \
        POOL_REQUIRE_RUNTIME_ROLE=true ./bin/compute-server "$@"
}
pid=
stop_server() {
    if [ -n "$pid" ]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
        pid=
    fi
}
cleanup() { stop_server; db down --volumes >/dev/null; }
trap cleanup EXIT
start_server() {
    COMPUTE_SERVER_BIN="$1" ./start.sh "$publisher" >startup.log 2>&1 &
    pid=$!
    for i in $(seq 1 90); do
        kill -0 "$pid" 2>/dev/null || return 1
        if curl --noproxy '*' --max-time 2 --cacert .local/pki/ca.pem -fsS \
                https://localhost:49445/ready >/dev/null 2>&1; then return 0; fi
        sleep 1
    done
    return 1
}
check_runtime() {
    # Inspect actual TCP connections, excluding this local psql session.
    test "$(db exec -T db psql -XAt -U pool -d pool -c "
        SELECT count(*)>0 AND bool_and(usename='pool_runtime') FROM pg_stat_activity
        WHERE datname='pool' AND backend_type='client backend' AND client_addr IS NOT NULL")" = t
    test "$(db exec -T db psql -XAt -U pool -d pool -c "
        SELECT NOT (rolsuper OR rolcreaterole OR rolcreatedb OR rolbypassrls
            OR has_database_privilege(oid,'pool','CREATE,TEMPORARY')
            OR has_table_privilege(oid,'_sqlx_migrations','INSERT,UPDATE,DELETE')
            OR has_table_privilege(oid,'journals','UPDATE,DELETE,TRUNCATE'))
        FROM pg_roles WHERE rolname='pool_runtime'")" = t
    echo 'PASS: HTTPS uses only restricted PostgreSQL sessions.'
    runtime_cli migrate --check
    runtime_cli reconcile-credits
}
if [ "$#" -eq 2 ]; then
    # Seed the old schema and keys without exposing a legacy listener.
    python3 scripts/init-local.py
    db up -d --wait db
    "$initial_binary" init-pki --dir .local/pki --host localhost
    DATABASE_URL=$(python3 scripts/init-local.py --database-url)
    account=$(DATABASE_URL="$DATABASE_URL" "$initial_binary" account --name installer-check)
    DATABASE_URL="$DATABASE_URL" "$initial_binary" token --account "$account" --scope consumer --out .local/before-upgrade.token >/dev/null
    unset DATABASE_URL
    previous=$(db exec -T db psql -XAt -U pool -d pool -c "SELECT max(version) FROM _sqlx_migrations WHERE success")
    case "$previous" in 29|68) ;; *) echo 'Unexpected legacy migration version.' >&2; exit 1 ;; esac
else
    start_server "$initial_binary"
    check_runtime
    account=$(runtime_cli account --name installer-check)
    runtime_cli token --account "$account" --scope consumer --out .local/before-upgrade.token >/dev/null
fi
stop_server
if [ "$#" -eq 1 ]; then
    # A changed role must block startup, even with a healthy database.
    db exec -T db psql -Xq -v ON_ERROR_STOP=1 -U pool -d pool -c 'ALTER ROLE pool_runtime INHERIT'
    if start_server ./bin/compute-server; then
        echo 'Unexpected runtime role was accepted.' >&2
        exit 1
    fi
    if kill -0 "$pid" 2>/dev/null || wait "$pid"; then
        echo 'Expected a nonzero process exit before binding HTTPS.' >&2
        exit 1
    fi
    pid=
    if grep -q -F -f .local/postgres-password -f .local/starter/runtime-password startup.log; then
        echo 'Startup disclosed a database credential.' >&2
        exit 1
    fi
    db exec -T db psql -Xq -v ON_ERROR_STOP=1 -U pool -d pool -c 'ALTER ROLE pool_runtime NOINHERIT'
    echo 'PASS: invalid PostgreSQL role prevented startup.'
fi
db exec -T db psql -Xq -v ON_ERROR_STOP=1 -v owner="$account" -U pool -d pool <<'SQL'
INSERT INTO nodes(id,owner_id,fingerprint) VALUES (:'owner', :'owner', 'cleanup-current');
INSERT INTO node_previous_certs(fingerprint,node,expires) VALUES
 ('cleanup-expired', :'owner', statement_timestamp()-interval '1 hour'),
 ('cleanup-active', :'owner', statement_timestamp()+interval '1 hour');
SQL
password_sum=$(sha256sum < .local/postgres-password)
runtime_sum=$(sha256sum < .local/starter/runtime-password)
ca_sum=$(sha256sum < .local/pki/ca.pem)
settings_sum=$(sha256sum < .local/database.env)
rm .local/database.env .local/starter/runtime-password
start_server ./bin/compute-server
check_runtime
test "$password_sum" = "$(sha256sum < .local/postgres-password)"
test "$runtime_sum" = "$(sha256sum < .local/starter/runtime-password)"
test "$settings_sum" = "$(sha256sum < .local/database.env)"
test "$ca_sum" = "$(sha256sum < .local/pki/ca.pem)"
runtime_cli token --account "$account" \
    --scope consumer --out .local/recovery-check.token >/dev/null
test -s .local/recovery-check.token
test "$(db exec -T db psql -XAt -U pool -d pool -c "SELECT count(*) FROM _sqlx_migrations WHERE success AND version BETWEEN 23 AND 31")" = 9
printf 'Authorization: Bearer %s\n' "$(cat .local/before-upgrade.token)" >.local/upgrade-check.headers
curl --noproxy '*' --max-time 5 --cacert .local/pki/ca.pem -fsS \
    -H @.local/upgrade-check.headers https://localhost:49445/v1/me >.local/upgrade-check.identity
python3 -c 'import json, sys; assert json.load(sys.stdin)["tenant"] == sys.argv[1]' "$account" <.local/upgrade-check.identity
if [ "$#" -eq 2 ]; then
    echo "PASS: upgraded schema $previous and preserved the existing consumer credential."
fi
test "$(curl --noproxy '*' --max-time 5 --cacert .local/pki/ca.pem -fsS https://localhost:49445/console/settings)" = '{"signup":false}'
test "$(db exec -T db psql -XAt -U pool -d pool -c "SELECT blocks_cash('refund.failed','received')")" = t
test "$(db exec -T db psql -XAt -U pool -d pool -c "SELECT count(*) FROM pg_indexes WHERE schemaname='public' AND indexname IN ('jobs_by_tenant_history','nodes_by_owner')")" = 2
echo 'PASS: packaged coordinator applied Connect, payment risk, statement history, result pickup and password migrations. Signup is closed by default.'
echo 'PASS: TLS readiness before and after restart, matching credentials and CA, existing PostgreSQL account usable.'
console=$(mktemp -d .local/console.XXXXXXXX)
cp .local/pki/ca.pem "$console/ca.pem"
admin=$(runtime_cli account --name image-check)
python3 -c 'import secrets; print(secrets.token_urlsafe(32))' >"$console/admin-password"
runtime_cli console-password --account "$admin" --password-stdin --admin <"$console/admin-password"
python3 -B "$scripts/check-container-console.py" "$console" 49445
rm "$console/admin-password"
check_runtime
for i in $(seq 1 20); do
    remaining=$(db exec -T db psql -XAt -U pool -d pool -c "SELECT fingerprint FROM node_previous_certs ORDER BY fingerprint")
    if [ "$remaining" = cleanup-active ]; then
        echo 'PASS: restarted coordinator pruned the expired provider credential and retained the active one.'
        exit 0
    fi
    sleep 1
done
echo 'Provider credential cleanup did not complete.' >&2
exit 1
