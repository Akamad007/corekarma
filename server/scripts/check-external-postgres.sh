#!/usr/bin/env bash
# A private disposable PostgreSQL cluster. Never use the caller's database.
set +x
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
server=${1:-target/debug/compute-server}
bin=${PG_BIN_DIR:-$(pg_config --bindir)}
test -x "$server" && test -x "$bin/initdb" && test -x "$bin/pg_basebackup" || {
    echo 'Build compute-server and install PostgreSQL server tools including pg_basebackup.' >&2
    exit 1
}
unset PGHOST PGHOSTADDR PGPORT PGDATABASE PGUSER PGPASSWORD PGSERVICE PGAPPNAME PGPASSFILE PGOPTIONS PGSSLMODE PGSSLROOTCERT PGSSLCERT PGSSLKEY
unset POOL_REQUIRE_RUNTIME_ROLE POOL_DATABASE_PASSWORD POOL_DATABASE_PASSWORD_FILE POOL_EXPECTED_CA_SHA256
work=$(mktemp -d /tmp/corekarma-pg.XXXXXXXX)
data=$work/db
standby=$work/standby
pg() { local command=$1; shift; LD_LIBRARY_PATH="${PG_LIB_DIR:-${LD_LIBRARY_PATH:-}}" "$bin/$command" "$@"; }
cleanup() {
    trap - EXIT
    if test -f "$standby/postmaster.pid"; then pg pg_ctl -D "$standby" -m immediate -w stop >/dev/null; fi
    if test -f "$data/postmaster.pid"; then pg pg_ctl -D "$data" -m immediate -w stop >/dev/null; fi
    case "$work" in /tmp/corekarma-pg.*) rm -rf -- "$work";; esac
}
trap cleanup EXIT
port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
pg initdb -D "$data" -U fixture --auth-local=trust --auth-host=scram-sha-256 --no-locale -E UTF8 >/dev/null
cert() { openssl "$@" 2>"$work/openssl.log"; }
cert req -x509 -newkey rsa:2048 -nodes -keyout "$work/ca.key" -out "$work/ca.pem" -subj /CN=Fixture -days 1
cert req -newkey rsa:2048 -nodes -keyout "$data/server.key" -out "$work/server.csr" -subj /CN=localhost
printf '%s\n' 'subjectAltName=DNS:localhost' 'extendedKeyUsage=serverAuth' > "$work/ext"
cert x509 -req -in "$work/server.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" -CAcreateserial -days 1 \
    -extfile "$work/ext" -out "$data/server.crt"
cat >> "$data/postgresql.conf" <<CONFIG
port=$port
listen_addresses='127.0.0.1'
unix_socket_directories='$work'
shared_buffers='16MB'
ssl=on
password_encryption='scram-sha-256'
CONFIG
pg pg_ctl -D "$data" -l "$work/postgres.log" -w start
local_sql() { pg psql -h "$work" -p "$port" -XqAt -v ON_ERROR_STOP=1 "$@"; }
for user in pool_owner pool_runtime; do
    printf 'x@/:#%s\n' "$(openssl rand -hex 24)" >"$work/$user"
    printf "CREATE ROLE %s LOGIN PASSWORD '%s';\n" "$user" "$(<"$work/$user")" |
        local_sql -U fixture -d postgres
done
local_sql -U fixture -d postgres -c 'CREATE DATABASE managed OWNER pool_owner'
local_sql -U fixture -d managed -c 'REVOKE TEMPORARY ON DATABASE managed FROM PUBLIC; REVOKE CREATE ON SCHEMA public FROM PUBLIC; GRANT USAGE, CREATE ON SCHEMA public TO pool_owner'
export DATABASE_URL="postgresql://localhost:$port/managed" POOL_EXTERNAL_POSTGRES=true
export POOL_DATABASE_CA_FILE="$work/ca.pem" POOL_DATABASE_USER=pool_owner POOL_DATABASE_PASSWORD_FILE="$work/pool_owner"
trap 'echo "External PostgreSQL check failed on line $LINENO" >&2' ERR
refuse() {
    if "$server" "$@" >"$work/refusal" 2>&1; then echo 'Expected refusal' >&2; exit 1; fi
    if grep -qF -f "$work/pool_owner" -f "$work/pool_runtime" "$work/refusal"; then echo 'Secret appeared in diagnostics' >&2; exit 1; fi
}
chmod 0644 "$work/pool_owner"
refuse migrate --check
grep -q 'owner-only' "$work/refusal"
chmod 0600 "$work/pool_owner"
refuse --require-runtime-role serve --pki "$work/uninitialized" --publisher "$work/missing"
grep -q 'Expected restricted pool_runtime login' "$work/refusal"
refuse account --name premature
grep -q 'Pending PostgreSQL migrations' "$work/refusal"
test "$(local_sql -U fixture -d managed -c "SELECT to_regclass('_sqlx_migrations') IS NULL")" = t
refuse container-migrate --pki "$work"
grep -q 'external PostgreSQL' "$work/refusal"
# Migrations commit separately. Unsafe existing rights must roll back every
# new grant made in the grant transaction.
local_sql -U fixture -d managed -c 'GRANT CREATE ON SCHEMA public TO pool_runtime'
refuse migrate --grant-runtime
grep -q 'restricted pool_runtime' "$work/refusal"
test "$(local_sql -U fixture -d managed -c "SELECT has_table_privilege('pool_runtime','outbox','INSERT')")" = f
local_sql -U fixture -d managed -c 'REVOKE CREATE ON SCHEMA public FROM pool_runtime'
"$server" migrate --grant-runtime
"$server" migrate --grant-runtime
export POOL_DATABASE_USER=pool_runtime POOL_DATABASE_PASSWORD_FILE="$work/pool_runtime"
"$server" --require-runtime-role migrate --check
local_sql -U fixture -d managed -c 'ALTER ROLE pool_runtime SET default_transaction_read_only = on'
"$server" migrate --check
refuse --require-runtime-role serve --pki "$work/uninitialized" --publisher "$work/missing"
grep -q 'PostgreSQL is read-only' "$work/refusal"
local_sql -U fixture -d managed -c 'ALTER ROLE pool_runtime RESET default_transaction_read_only'
echo 'PASS external service refuses owner and read-only logins while allowing read-only migration checks'
# Copy only this disposable cluster. A real standby has current schema and
# valid TLS, so neither connectivity nor a migration check proves writability.
replica_port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
pg pg_basebackup -h "$work" -p "$port" -U fixture -D "$standby" -R -c fast -X stream
pg pg_ctl -D "$standby" -o "-p $replica_port" -l "$work/standby.log" -w start
test "$(pg psql -h "$work" -p "$replica_port" -U fixture -d managed -XqAt -c 'SELECT pg_is_in_recovery()')" = t
(
    export DATABASE_URL="postgresql://localhost:$replica_port/managed"
    "$server" --require-runtime-role migrate --check
    refuse --require-runtime-role serve --pki "$work/uninitialized" --publisher "$work/missing"
    grep -q 'PostgreSQL is read-only' "$work/refusal"
)
pg pg_ctl -D "$standby" -m fast -w stop
echo 'PASS verified TLS standby allows schema inspection and refuses coordinator startup'
"$server" migrate --check
local_sql -U pool_runtime -d managed < scripts/check-container-role.sql
bash scripts/job-progress-fixture.sh | local_sql -U fixture -d postgres
# Each setting is valid shell input. Only its name belongs in diagnostics.
for key in PGOPTIONS PGSSLCERT PGSSLKEY; do
  (
    export "$key=-c application_name=private-fixture-marker"
    check_conflict() {
      refuse "$@"
      grep -qF "Unset $key" "$work/refusal"
      if grep -qF private-fixture-marker "$work/refusal"; then exit 1; fi
    }
    check_conflict migrate --check
    check_conflict serve --pki "$work/uninitialized" --publisher "$work/missing"
  )
done
# Explicit connection fields take precedence over driver defaults. Reading
# a password file here would block on the pipe until the timeout.
mkfifo "$work/passfile"
env -u PGPASSWORD PGPASSFILE="$work/passfile" PGAPPNAME=wrong PGUSER=wrong PGDATABASE=wrong \
  PGSSLMODE=disable PGHOST=localhost PGPORT="$port" PGSSLROOTCERT="$work/missing" \
  timeout 15 "$server" migrate --check
echo 'PASS explicit external settings, no passfile access, inherited session and certificate conflicts redacted'
# A later grant must not silently turn a runtime process into a history editor.
runtime_sql() { local_sql -U fixture -d managed -c "$1"; }
runtime_sql 'GRANT TEMPORARY ON DATABASE managed TO PUBLIC'
refuse migrate --check
grep -q 'restricted pool_runtime' "$work/refusal"
runtime_sql 'REVOKE TEMPORARY ON DATABASE managed FROM PUBLIC'
runtime_sql 'GRANT DELETE ON outbox TO pool_runtime'
refuse account --name should-never-exist
grep -q 'restricted pool_runtime' "$work/refusal"
runtime_sql 'REVOKE DELETE ON outbox FROM pool_runtime'
runtime_sql 'CREATE ROLE fixture_extra; GRANT fixture_extra TO pool_runtime'
refuse reconcile-credits
grep -q 'restricted pool_runtime' "$work/refusal"
runtime_sql 'REVOKE fixture_extra FROM pool_runtime'
test "$(runtime_sql "SELECT count(*) FROM accounts WHERE name='should-never-exist'")" = 0
echo 'PASS runtime rejected PUBLIC temp access, history edits and unexpected membership'

# A synthetic trigger checks the actual session and then returns a private
# database error. The CLI must discard the entire message and the row.
local_sql -U fixture -d managed <<'SQL'
CREATE FUNCTION fixture_account_check() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF current_setting('application_name') <> 'compute-server' THEN
    RAISE EXCEPTION 'wrong session label';
  END IF;
  IF NEW.name = 'private-fixture-account' THEN
    RAISE EXCEPTION 'private-fixture-message %', NEW.name;
  END IF;
  RETURN NEW;
END;
$$;
CREATE TRIGGER fixture_account BEFORE INSERT ON accounts
  FOR EACH ROW EXECUTE FUNCTION fixture_account_check();
SQL
PGAPPNAME=wrong "$server" account --name runtime-user >/dev/null
refuse account --name private-fixture-account
grep -qF 'PostgreSQL operation failed' "$work/refusal"
if grep -qF private-fixture "$work/refusal"; then exit 1; fi
runtime_sql "DROP TRIGGER fixture_account ON accounts; DROP FUNCTION fixture_account_check()"
test "$(runtime_sql "SELECT count(*) FROM accounts WHERE name='private-fixture-account'")" = 0
echo 'PASS fixed connection label and redacted trigger failure with no account write'
refuse account --name runtime-user
grep -qF 'already exists' "$work/refusal"
if grep -qF 'runtime-user' "$work/refusal"; then exit 1; fi
echo 'PASS duplicate account reports a conflict without the database row or login name'
"$server" reconcile-credits
test "$(local_sql -U fixture -d managed -c "SELECT count(*) FROM outbox WHERE data->>'database_login'='pool_runtime'")" = 1
# Exercise the packaged operator boundary with the real restricted database
# login. Only EC2 configuration and staging are replaced by local fixtures.
mkdir -m 700 "$work/inputs"
install -m 600 "$work/ca.pem" "$work/inputs/rds-ca.pem"
install -m 600 "$work/pool_runtime" "$work/inputs/password"
operator() {
  python3 -I -B -c '
import hashlib, os, sys
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path("deploy/aws").resolve(strict=True)))
import launch

server, runtime, *args = sys.argv[1:]
root = Path(runtime)
assert os.environ["DATABASE_URL"].startswith("postgresql://localhost:")
cfg = {
    "database_url": os.environ["DATABASE_URL"],
    "database_user": "pool_runtime",
    launch.CA: {"sha256": hashlib.sha256((root / "ca.pem").read_bytes()).hexdigest()},
}
if not (root / "inputs" / launch.CONFIG_PIN).exists():
    launch.pin_config(cfg, root / "inputs")
with patch.object(launch, "SERVER", str(Path(server).resolve())), patch.object(launch, "AWS", "/nonexistent"), \
     patch.object(launch, "prepare", return_value=(cfg, root, [])):
    launch.operator(args)
' "$server" "$work" "$@"
}
operator migrate --check
admin=$(operator account --name fixture-admin)
openssl rand -hex 24 | operator console-password --account "$admin" --password-stdin --admin
node=$(local_sql -U fixture -d managed -c "SELECT gen_random_uuid()")
local_sql -U fixture -d managed -c "INSERT INTO nodes(id,owner_id,fingerprint) VALUES('$node','$admin','$node')"
"$server" init-pki --dir "$work/operator" --host localhost
trust() { operator trust-supervisor "$node" --public-key-stdin < "$work/operator/dispatch.pub"; }
trust
trust
operator revoke-node "$node"
if trust >"$work/refusal" 2>&1; then echo 'Re-pinned a revoked node' >&2; exit 1; fi
grep -q 'unknown or revoked node' "$work/refusal"
test "$(local_sql -U fixture -d managed -c "SELECT count(*) FROM nodes WHERE id='$node' AND revoked AND execution_key IS NOT NULL")" = 1
test "$(local_sql -U fixture -d managed -c "SELECT count(*) FROM outbox WHERE entity='$node'
  AND data->>'database_login'='pool_runtime' AND data->>'source'='operator_cli'
  AND kind IN ('supervisor.trusted','node.revoked')")" = 3
operator reconcile-credits
echo 'PASS EC2 operator login, supervisor pin replay, revocation, re-pin refusal and CLI history (fixture staging)'
refuse migrate --grant-runtime
DATABASE_URL="postgresql://127.0.0.1:$port/managed" refuse migrate --check
grep -qi 'certificate' "$work/refusal"
"$server" init-pki --dir "$work/wrong" --host localhost
POOL_DATABASE_CA_FILE="$work/wrong/ca.pem" refuse migrate --check
grep -qi 'certificate' "$work/refusal"
POOL_DATABASE_PASSWORD="$(<"$work/pool_runtime")" refuse migrate --check
grep -q 'exactly one' "$work/refusal"
unset POOL_DATABASE_PASSWORD_FILE
export POOL_DATABASE_PASSWORD="$(<"$work/pool_runtime")"
"$server" migrate --check
printf '\nssl=off\n' >> "$data/postgresql.conf"
pg pg_ctl -D "$data" -l "$work/postgres.log" -w restart
refuse migrate --check
grep -q 'does not support TLS' "$work/refusal"
echo 'PASS private PostgreSQL TLS, non-superuser migrations, grants, runtime CLI, credential sources and downgrade rejection'

# Rehearse the local Docker login on a separate database in this disposable
# cluster. Use an existing marked role so this never reads a host secret mount.
unset POOL_EXTERNAL_POSTGRES POOL_DATABASE_CA_FILE POOL_DATABASE_PASSWORD POOL_DATABASE_USER POOL_EXPECTED_CA_SHA256
openssl rand -hex 32 > "$work/pool"
printf "CREATE ROLE pool LOGIN SUPERUSER PASSWORD '%s';\n" "$(<"$work/pool")" |
    local_sql -U fixture -d postgres
local_sql -U fixture -d postgres -c 'CREATE DATABASE pool OWNER pool'
local_sql -U fixture -d pool -c "ALTER ROLE pool_runtime NOINHERIT; COMMENT ON ROLE pool_runtime IS 'compute-pool:runtime:v1'"
export DATABASE_URL="postgresql://pool@127.0.0.1:$port/pool" POOL_DATABASE_PASSWORD_FILE="$work/pool"
"$server" container-migrate --pki "$work/operator"
export DATABASE_URL="postgresql://pool_runtime@127.0.0.1:$port/pool" POOL_DATABASE_PASSWORD_FILE="$work/pool_runtime"
export POOL_REQUIRE_RUNTIME_ROLE=true
"$server" migrate --check
DATABASE_URL="postgresql://pool_runtime@127.0.0.1:$port/managed" refuse migrate --check
grep -q 'restricted pool_runtime' "$work/refusal"
echo 'PASS Docker migration grant transaction and dedicated database guard'
