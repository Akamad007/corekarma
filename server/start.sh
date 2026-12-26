#!/bin/sh
# Start the self-hosted Linux coordinator and PostgreSQL with existing operator trust.
set +ax
set -eu
umask 077
# Keep database credentials out of setup, compilation and PKI subprocesses.
# Clear any inherited export flags on the temporary shell variables first.
unset db_url db_password db_file
db_url=${DATABASE_URL:-}
if [ "${POOL_DATABASE_PASSWORD+x}" ]; then db_password=$POOL_DATABASE_PASSWORD; fi
if [ "${POOL_DATABASE_PASSWORD_FILE+x}" ]; then db_file=$POOL_DATABASE_PASSWORD_FILE; fi
unset DATABASE_URL POOL_DATABASE_PASSWORD POOL_DATABASE_PASSWORD_FILE
local_db=127.0.0.1:55438/pool
case "$db_url" in
    postgresql://pool:*@"$local_db"|postgresql://pool@"$local_db")
        echo 'Unset the bundled owner DATABASE_URL before starting the server.' >&2
        exit 2 ;;
esac

[ "$(uname -s)" = Linux ] || { echo 'Run the coordinator on Linux.' >&2; exit 1; }
[ "$#" -eq 1 ] || { echo 'Usage: ./start.sh /path/to/trusted-publisher.pub' >&2; exit 2; }
publisher=$(realpath "$1")
cd "$(dirname "$0")"
host=${POOL_TLS_HOST:-localhost}
bind=${POOL_BIND:-127.0.0.1:9443}
python3 scripts/lan_bind.py "$bind"
python3 - "$publisher" <<'PY'
import pathlib,re,sys
if not re.fullmatch(rb"[0-9a-f]{64}",pathlib.Path(sys.argv[1]).read_bytes().strip()):
    sys.exit("Supply a trusted Ed25519 workload publisher public key.")
PY
if [ -z "$db_url" ] && [ -n "${POOL_EXTERNAL_POSTGRES:-}${POOL_DATABASE_USER:-}${POOL_DATABASE_CA_FILE:-}${db_file+x}${db_password+x}" ]; then
    echo 'Set DATABASE_URL for the configured PostgreSQL service. No local database was started.' >&2
    exit 2
fi
mkdir -p .local
if [ -z "$db_url" ]; then
    python3 scripts/init-local.py
    engine=$(docker context inspect --format '{{.Endpoints.docker.Host}}') || {
        echo 'Cannot resolve the selected Docker context.' >&2; exit 1
    }
    case "$engine" in
        unix:////*) echo 'Select a local Docker context for the bundled PostgreSQL service.' >&2; exit 1 ;;
        unix:///?*) ;;
        *) echo 'Select a local Docker context for the bundled PostgreSQL service.' >&2; exit 1 ;;
    esac
    unset DOCKER_CONTEXT
    export DOCKER_HOST="$engine"
    COMPOSE_REMOVE_ORPHANS=0 docker --host "$engine" compose -f compose.yaml up -d --wait db
fi
if [ -n "${COMPUTE_SERVER_BIN:-}" ]; then
  bin=$COMPUTE_SERVER_BIN
elif [ -x bin/compute-server ]; then
  bin=./bin/compute-server
else
  cargo build --release --locked --bin compute-server
  bin=target/release/compute-server
fi
if [ ! -d .local/pki ]; then
    stage=$(mktemp -d .local/server-identity.XXXXXXXX)
    "$bin" init-pki --dir "$stage/pki" --host "$host"
    # A concurrent startup can only publish one complete identity.
    mv -Tn "$stage/pki" .local/pki
    if [ -d "$stage/pki" ]; then echo 'Another startup initialized the server. Retry.' >&2; exit 1; fi
    rmdir "$stage"
fi
test -s .local/pki/server.pem
if [ -z "$db_url" ]; then
    # Only this short-lived process can apply migrations and repair grants.
    DATABASE_URL="postgresql://pool@$local_db" \
        POOL_DATABASE_PASSWORD_FILE=.local/postgres-password \
        POOL_REQUIRE_RUNTIME_ROLE=false \
        "$bin" container-migrate --pki .local/pki
    db_url="postgresql://pool_runtime@$local_db"
    db_file=.local/starter/runtime-password
    export POOL_REQUIRE_RUNTIME_ROLE=true
fi
printf 'Serving the Linux coordinator on %s. Client CA: .local/pki/ca.pem\n' "$bind"
export DATABASE_URL="$db_url"
if [ "${db_password+x}" ]; then export POOL_DATABASE_PASSWORD="$db_password"; fi
if [ "${db_file+x}" ]; then export POOL_DATABASE_PASSWORD_FILE="$db_file"; fi
exec "$bin" serve --pki .local/pki --publisher "$publisher" --bind "$bind"
