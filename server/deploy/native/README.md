# CoreKarma server for Linux

Run the HTTPS coordinator and web console on Linux with **external
PostgreSQL**, such as a private Amazon RDS for PostgreSQL instance.
The executable includes migrations and web assets. Install clients separately.
No Docker service, build tools or source checkout are required.

[Features](FEATURES.md) · [First sign-in](#verify-and-sign-in) ·
[Upgrade](#upgrade-and-recover) · [Troubleshooting](#troubleshooting) ·
[Automation](AGENTS.md)

**Deploying on private EC2?** Follow the [AWS installation guide](../../deploy/aws/README.md)
from this package. It uses separate maintenance and runtime logins, Secrets
Manager, pinned S3 trust files and systemd. For other hosts, continue below.

[Trace server requests](../../docs/logging.md) using the response ID.

## Before you start

Use a dedicated unprivileged Linux account, Bash, OpenSSL 3, GNU coreutils,
tar and curl.

1. Authenticate the expected archive name and signature with your trusted
   release verifier and independently obtained release public key. Verify
   the digest against the signed manifest. Extract only the verified copy
   into an empty, owner-only directory. Enter the directory containing
   `bin/compute-server` and keep it separate from persistent state.
2. Obtain the trusted reviewer's **workload publisher public key**. It is
   a 64-character lowercase hexadecimal Ed25519 public key. Keep release
   and workload signing private keys off the server.
3. For an existing pool, go directly to [upgrade and recovery](#upgrade-and-recover).
   Never initialize a new identity for an existing database.
4. Ask your database administrator for a private PostgreSQL writer endpoint,
   a dedicated empty database, a non-superuser login that owns the `public`
   schema or can create objects in it, and the provider's trusted
   CA bundle in PEM format. Limit database access to the coordinator and
   maintenance hosts. CoreKarma does not provision the database or logins.

## Install

**1. Set the operator environment.** In the extracted directory, run
the common settings and choose **one** database configuration. The
example uses one non-superuser owner login. For tighter control, use the
[separate runtime login](../../docs/operations.md#separate-runtime-login)
procedure in step 2. Both service terminals should then use `pool_runtime`.

For a private LAN, replace the loopback address with the exact private
interface address and `localhost` with the name clients will use. Do this
before generating certificates. Restrict connections to trusted peers at
the firewall. Never bind the native executable to a wildcard or public IP.

```bash
set +x
set -uo pipefail
umask 077
export STATE="$HOME/.local/state/compute-pool"
export POOL_TLS_HOST=localhost
export BIND=127.0.0.1:9443
./bin/compute-server --help
```

### External PostgreSQL

Replace `private-host` with the DNS name on the database certificate.
Adjust the port, database, login and file paths. Put **only the endpoint
and database** in `DATABASE_URL`. Omit usernames, passwords and query
parameters. External mode verifies both the certificate chain and hostname
(`verify-full`). The provider's CA file is mandatory and separate from
the HTTPS CA you will give clients.

```bash
# Only in the shell used to start this service
unset PGOPTIONS PGSSLCERT PGSSLKEY
export POOL_EXTERNAL_POSTGRES=true
export DATABASE_URL='postgresql://private-host:5432/pool'
export POOL_DATABASE_USER=pool_owner
export POOL_DATABASE_CA_FILE="$HOME/.config/corekarma/postgres-ca.pem"
export POOL_DATABASE_PASSWORD_FILE="$HOME/.config/corekarma/postgres-password"
```

External mode rejects inherited PostgreSQL session options and client
certificate settings. It skips the PostgreSQL password file lookup.
Supply **one** password source. Have your secret manager place the login
password in the regular, owner-only file above (mode 600, one line). Or
omit `POOL_DATABASE_PASSWORD_FILE` and inject `POOL_DATABASE_PASSWORD`
directly into each process. Keep secrets out of shell history and logs.
Continue to [step 2](#prepare-the-database).

### Alternative for local PostgreSQL

Only for PostgreSQL listening on this host's loopback interface, start
with the common settings in a fresh shell and use this block instead of
the external configuration. Adjust the existing local role and database.
Supply its password in the owner-only file.

```bash
export DATABASE_URL='postgresql://pool@127.0.0.1:5432/pool'
export POOL_DATABASE_PASSWORD_FILE="$HOME/.config/corekarma/postgres-password"
```

### Prepare the database

**2. Check the target in terminal one.** The read-only check intentionally
returns a nonzero status and reports all versions as pending on a fresh
database.

```bash
./bin/compute-server migrate --check
```

Proceed only after confirming the intended empty database and that all
versions are pending. Stop on any other result and
[review the check](../../docs/operations.md#check-the-active-schema).
As the schema owner, apply the migrations once. For separate logins,
use [the split procedure](../../docs/operations.md#separate-runtime-login)
instead of this block.

```bash
set -e
./bin/compute-server migrate
./bin/compute-server migrate --check
```

**3. Create the identity once in terminal one.** Set `PUBLISHER_KEY` to
the absolute path to the trusted workload public key. These commands stop
if the state directory already exists.

```bash
set -e
: "${PUBLISHER_KEY:?Set the workload publisher public key path}"
mkdir -p "$(dirname "$STATE")"
mkdir -m 700 "$STATE"
install -m 600 "$PUBLISHER_KEY" "$STATE/publisher.pub"
./bin/compute-server init-pki --dir "$STATE/pki" --host "$POOL_TLS_HOST"
openssl x509 -in "$STATE/pki/ca.pem" -outform DER | sha256sum | cut -d ' ' -f1 > "$STATE/ca.sha256"
cat "$STATE/ca.sha256"
```

Save the printed public CA fingerprint independently with your deployment
record. Keep the private state directory on protected storage.

**4. Start the server in terminal one.** Use these commands on subsequent
starts with the original settings and CA fingerprint. External mode
requires an up-to-date schema. The server stays in the foreground.

```bash
./bin/compute-server migrate --check &&
  ./bin/compute-server serve --pki "$STATE/pki" --publisher "$STATE/publisher.pub" \
    --bind "$BIND" --expected-ca-sha256 "$(cat "$STATE/ca.sha256")"
```

## Verify and sign in

In terminal two, use the [same service environment](#install), including
the runtime login if roles are split. Repeat step 1 in this terminal.
Adjust the port if you changed it. Expect `ready` and a successful credit
reconciliation.

```bash
set -e
curl --noproxy '*' -fsS --cacert "$STATE/pki/ca.pem" "https://$POOL_TLS_HOST:9443/ready"
./bin/compute-server reconcile-credits
```

For a **new pool only**, create the administrator. Save the printed account
UUID. Choose a unique password of at least 15 characters and at most 1,024
UTF-8 bytes without control characters. If the password command fails,
retry the subshell with the saved UUID in `admin`.

```bash
admin=$(./bin/compute-server account --name pool-admin)
printf 'Administrator account ID: %s\n' "$admin"
(
  set +a
  unset password
  IFS= read -r -s -p 'New administrator password: ' password
  printf '\n'
  printf '%s\n' "$password" | ./bin/compute-server console-password \
    --account "$admin" --password-stdin --admin
)
```

Trust only the verified public `$STATE/pki/ca.pem` in your dedicated
browser profile. Open the private HTTPS address, select **Password**, sign
in as `pool-admin` and check **Customers**. Use **Invitations** to invite
a regular account. Give clients the public CA and HTTPS address over an
authenticated channel. Never send the rest of the state directory.

For upgrades, [check the active schema](../../docs/operations.md#check-the-active-schema).
Use [selective revocation](../../docs/console.md#revoke-one-credential) to end
one customer session or token.

For [database administration](../../docs/console.md#database-administration),
open `/admin` on the same HTTPS origin. Sign in with the administrator
password. Keep `--admin` on administrator password resets.

[Check table history](../../docs/console.md#identify-a-server-cli-change)
after changing accounts, machines or credentials from the CLI.

Review [machine approval](../../docs/provider-capacity.md) and
[credit pool settings](../../docs/billing.md#enable-contribution-credits)
before accepting work. The [console guide](../../docs/console.md) covers
account access and job monitoring. In its native examples use `$STATE/pki`
for the PKI directory. Run `compute-server` as `./bin/compute-server` from
the installation directory. Client commands run on the relevant peers.

After a password sign-in, use [Browser sessions](../../docs/console.md#browser-sessions)
to close another sign-in. Revoke a lost client token separately.

## Upgrade and recover

1. Stop new admissions, drain providers and stop all coordinators. Use
   Ctrl+C for a foreground server. Back up PostgreSQL consistently and
   protect a matching copy of `$STATE`, deployment settings and previous
   signed archive on encrypted operator storage. Backups contain private
   keys. Rehearse recovery in isolation before upgrading.
2. Extract the newly verified archive into a separate private directory.
   Keep the existing database, environment and state. Confirm the stored
   fingerprint against your independent record. Run `./bin/compute-server migrate --check`
   to compare the installed history with the new binary. Continue only if it
   matches or the [only difference is pending versions](../../docs/operations.md#check-the-active-schema).
   Apply pending migrations explicitly as the owner with `./bin/compute-server migrate`.
   If you use [separate logins](../../docs/operations.md#separate-runtime-login),
   run `./bin/compute-server migrate --grant-runtime` instead. Repeat the
   check as the service login, then restart from the new directory using
   step 4 above. Never run initialization again.
3. Repeat [verification](#verify-and-sign-in) with the original account.
   Check known jobs, pending holds and ledger balances before resuming.
   If the schema changed, recover the matching backup in isolation with
   the old release. Reconcile later receipts, settlements and revocations
   against retained records before reconnecting peers.

## Troubleshooting

| Symptom | Next action |
|---|---|
| Connection refused | Check the terminal running the server, the private bind address, DNS, firewall and PostgreSQL connectivity. |
| PostgreSQL TLS or login failure | Verify the private writer hostname, provider CA file, database, login and single password source. Keep certificate checks enabled. |
| Pending database versions | Check the selected database. Use the [upgrade procedure](#upgrade-and-recover) before starting the server or running administrative commands. |
| CA pin mismatch | Stop. Verify the independent fingerprint and recover the matching state and database. Never discard the pin to bypass the check. |
| Expiring server certificate | Before the 90-day leaf expires, run `./bin/compute-server renew-server-cert --dir "$STATE/pki" --host "$POOL_TLS_HOST"`, then restart and recheck HTTPS. |
| Token quota reached | In **Settings → Active client tokens**, match the ID of an unused token and revoke it or wait for expiry. CLI, console and OIDC share eight slots. |
| Job waits for a machine | Check policy, signed capacity approval, sharing hours and the selected tariff. Consult [operations](../../docs/operations.md). |
| Stops when the terminal closes | The process runs in the foreground. Configure a service manager with the same unprivileged account, paths, settings and pinned startup command. |

The archive includes `LICENSE`, the CycloneDX inventory `SBOM.cdx.json`
and dependency notices in `notices/`. Read the
[release notes](../../CHANGELOG.md) and [security policy](../../SECURITY.md).

After verifying the archive signature, compare `sha256sum bin/*` with
the application hashes in `SBOM.cdx.json`. The crate list covers all
programs in this archive, including build dependencies. Check `notices/`
for Rust library licenses and the musl copyright on musl builds.
