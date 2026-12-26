#!/bin/sh
# Run only inside an isolated Linux network namespace in a disposable VM.
# Arguments are absolute paths to the official iroh-relay and the compiled
# peer_transfer integration test binary.
set -eu
test "${COMPUTE_POOL_DISPOSABLE:-}" = yes
test "$(uname -s)" = Linux
test "$(readlink /proc/self/ns/net)" != "$(readlink /proc/1/ns/net)"
test "$(ls /sys/class/net)" = lo
test "$#" = 2 && test -x "$1" && test -x "$2"
relay=$1
peer_test=$2
umask 077
work=$(mktemp -d)
cd "$work"
pid=
cleanup() {
    if test -n "$pid"; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
    cd /
    rm -f "$work"/ca.key "$work"/default.key "$work"/ca.crt "$work"/ca.srl "$work"/server.csr \
        "$work"/tls.ext "$work"/default.crt "$work"/relay.toml "$work"/relay.log "$work"/negative.log
    rmdir "$work"
}
trap cleanup EXIT
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 1 -subj /CN=compute-pool-relay-test-ca \
    -addext basicConstraints=critical,CA:TRUE -keyout ca.key -out ca.crt >/dev/null 2>&1
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj /CN=pool-relay.invalid \
    -keyout default.key -out server.csr >/dev/null 2>&1
cat >tls.ext <<'EOF'
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=serverAuth
subjectAltName=DNS:pool-relay.invalid
EOF
openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 1 \
    -extfile tls.ext -out default.crt >/dev/null 2>&1
cat >relay.toml <<'EOF'
enable_relay = true
enable_quic_addr_discovery = false
enable_metrics = false
http_bind_addr = "127.0.0.1:19181"
[tls]
https_bind_addr = "127.0.0.1:19182"
cert_mode = "Manual"
cert_dir = "."
EOF
"$relay" -c relay.toml >relay.log 2>&1 &
pid=$!
export POOL_NETWORK_SCOPE=operator-routes POOL_RELAY_URL=https://pool-relay.invalid:19182 POOL_RELAY_IPS=127.0.0.1
export POOL_PEER_BIND=127.0.0.1:0 POOL_PUBLIC_PEERS=deny POOL_ALLOWED_PRIVATE_PEERS=''
unset POOL_DENIED_PEER_NETWORKS POOL_RELAY_CA
for i in $(seq 1 60); do
    if timeout 3 openssl s_client -verify_return_error -verify_hostname pool-relay.invalid -CAfile ca.crt \
        -connect 127.0.0.1:19182 -servername pool-relay.invalid </dev/null >/dev/null 2>&1; then break; fi
    kill -0 "$pid"
    sleep 0.5
done
# Ensure a listening, hostname-verified relay before testing the peer clients.
openssl s_client -verify_return_error -verify_hostname pool-relay.invalid -CAfile ca.crt \
    -connect 127.0.0.1:19182 -servername pool-relay.invalid </dev/null >/dev/null 2>&1
if "$peer_test" --exact encrypted_delivery_requires_grant_and_recipient_key --ignored >negative.log 2>&1; then
    echo 'unexpected delivery through an untrusted relay certificate' >&2
    exit 1
fi
grep -q '1 failed' negative.log
export POOL_RELAY_CA="$work/ca.crt"
"$peer_test" --exact encrypted_delivery_requires_grant_and_recipient_key --ignored
echo 'Verified encrypted artifact delivery over the hostname-pinned TLS relay with every direct IP denied'
