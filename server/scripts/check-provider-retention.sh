#!/bin/sh
# Run after vm-demo.sh while the native provider and coordinator are still up.
# Ages two fixture files and closes one pickup window in the disposable database.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
test "$(id -u)" = 0
instance=${POOL_DEMO_INSTANCE:?disposable instance required}
case "$instance" in ''|*[!a-z0-9-]*) exit 2;; esac
database=$(cat "$1")
port=${POOL_DEMO_PORT:-59443}
cd "/var/lib/$instance"
identity="/var/lib/$instance-peer/identity"
cert="$identity/node.pem"
key="$identity/node.key"
if [ -f "$identity/identity.pem" ]; then
  cert="$identity/identity.pem"
  key="$cert"
fi
tenant=$(cat payer)
expired=$(python3 -c 'import json; print(json.load(open("first-accepted.json"))["tasks"][0]["output_sha256"])')
open=$(python3 -c 'import json; print(json.load(open("accepted.json"))["tasks"][0]["output_sha256"])')
attempt=$(python3 -c 'import json; print(json.load(open("first-accepted.json"))["tasks"][0]["attempt"])')
api="https://localhost:$port/v1/node/results"
ca="/etc/$instance/ca.pem"
expired_file="$identity/peer/blobs/result-$tenant-$expired"
open_file="$identity/peer/blobs/result-$tenant-$open"
test "$expired" != "$open"
test -f "$expired_file"
test -f "$open_file"

retention() {
  curl --max-time 5 --fail --silent --show-error --cacert "$ca" \
    --cert "$cert" --key "$key" \
    --get --data-urlencode "tenant=$2" "$api/$1/retention"
}

test "$(retention "$expired" "$tenant")" = '{"removable":false}'
test "$(retention "$open" "$tenant")" = '{"removable":false}'
touch -d '25 hours ago' "$expired_file" "$open_file"
updated=$(psql --dbname="$database" -XAtq -v ON_ERROR_STOP=1 -v attempt="$attempt" -v tenant="$tenant" <<'SQL'
UPDATE attempts AS a SET result_until = clock_timestamp() - interval '1 second'
FROM tasks t JOIN jobs j ON j.id = t.job
WHERE a.id = :'attempt'::uuid AND a.task = t.id AND j.tenant = :'tenant'::uuid
  AND a.state = 'accepted' AND t.accepted = a.id
RETURNING a.id;
SQL
)
test "$updated" = "$attempt"
test "$(retention "$expired" "$tenant")" = '{"removable":true}'
test "$(retention "$expired" 00000000-0000-0000-0000-000000000001)" = '{"removable":false}'
test "$(curl --max-time 5 --silent --show-error --cacert "$ca" --output /dev/null \
  --write-out '%{http_code}' --get --data-urlencode "tenant=$tenant" "$api/$expired/retention")" = 401

for second in $(seq 1 135); do
  test -f "$open_file"
  if [ ! -e "$expired_file" ]; then
    test "$(retention "$open" "$tenant")" = '{"removable":false}'
    printf '%s\n' 'mTLS retention verified. Provider removed expired ciphertext and kept the open result.'
    exit 0
  fi
  sleep 1
done
echo 'Provider did not remove expired ciphertext' >&2
exit 1
