#!/bin/sh
# Linux smoke test. Expects built compute-cli and compute-server, PostgreSQL
# client tools, and PGHOST set to a disposable local Unix socket directory.
set -eu
umask 077
case "${PGHOST:-}" in /*) ;; *) echo "Set PGHOST to a disposable PostgreSQL socket directory" >&2; exit 2;; esac
unset POOL_STRIPE_TEST_KEY_FILE POOL_STRIPE_WEBHOOK_FILE POOL_STRIPE_RETURN_URL POOL_OIDC_ISSUER
work=$(mktemp -d)
db=pool_status_$(tr -d '-' </proc/sys/kernel/random/uuid)
owned_db=no
pid=
cleanup() {
    if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
    if [ "$owned_db" = yes ]; then dropdb --maintenance-db=postgres "$db"; fi
    rm -rf -- "$work"
}
trap cleanup EXIT
trap 'exit 1' INT TERM
createdb --maintenance-db=postgres "$db"
owned_db=yes
export PGDATABASE="$db"
DATABASE_URL=$(python3 -c 'import os,urllib.parse as u; print("postgresql:///"+os.environ["PGDATABASE"]+"?"+u.urlencode({"host":os.environ["PGHOST"],"port":os.getenv("PGPORT","5432")}))')
export DATABASE_URL
cd "$work"
compute-server init-pki --dir pki --host localhost
compute-cli publisher-keygen publisher.key publisher.pub >/dev/null
owner=$(compute-server account --name fixture-owner)
other=$(compute-server account --name fixture-other)
compute-server token --account "$owner" --scope consumer --out owner.token
compute-server token --account "$other" --scope consumer --out other.token
order=$(cat /proc/sys/kernel/random/uuid)
operation=$(cat /proc/sys/kernel/random/uuid)
psql -X -v ON_ERROR_STOP=1 -v owner="$owner" -v order="$order" -v operation="$operation" >/dev/null <<'SQL'
INSERT INTO purchases(id,customer,cents) VALUES(:'order',:'owner',200);
INSERT INTO payment_operations(id,account,cents,kind,related_id,state,review_reason)
VALUES(:'operation',:'owner',100,'transfer','acct_fixture','requires_reconciliation','fixture');
SQL
port=$(python3 -c 'import socket; s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])')
export POOL_CA="$work/pki/ca.pem" POOL_URL="https://localhost:$port" POOL_TOKEN_FILE="$work/owner.token"
compute-server serve --bind "127.0.0.1:$port" --pki pki --publisher publisher.pub >server.log 2>&1 &
pid=$!
ready=no
for unused in $(seq 1 50); do
    if compute-cli balances >/dev/null 2>&1; then ready=yes; break; fi
    kill -0 "$pid" || exit 1
    sleep 0.2
done
test "$ready" = yes
compute-cli payment-status order "$order" > order.json
compute-cli payment-status operation "$operation" > operation.json
python3 - <<'PY'
import json
from pathlib import Path
for name, cents in [('order', 200), ('operation', 100)]:
    row = json.loads(Path(name + '.json').read_text())
    assert row['state'] == 'requires_reconciliation' and row['cents'] == cents
    assert row['mode'] == 'test'
    assert 'url' not in row and 'related_id' not in row
    print(name, row['state'], row['cents'], 'test USD cents')
PY
export POOL_TOKEN_FILE="$work/other.token"
for id in "order $order" "operation $operation"; do
    set -- $id
    if compute-cli payment-status "$1" "$2" >other.out 2>other.err; then exit 1; fi
    grep -q '404' other.err
done
echo 'Cross-account lookups returned 404 for both records.'
