# CoreKarma Linux starter

Run the coordinator and its HTTPS console as your own Linux user. This kit
contains a prebuilt `bin/compute-server`, a launcher and a PostgreSQL Compose
configuration. It requires a local PostgreSQL image or access to an existing
PostgreSQL server. For a self-contained installation with both Docker images,
use the separate offline Docker kit.

## Features

- With bundled PostgreSQL, the starter applies migrations before opening
  HTTPS. It serves requests through the restricted `pool_runtime` login.
- Invite customers, review machines and manage access in the [console](docs/console.md).
- Monitor approved CPU jobs, parallel tasks, recurring schedules, retries
  and peer transfer receipts. Install the client separately for provider
  enrollment, input staging and result collection. The Hub stores inputs. Peers transfer encrypted results.
- Set up [contribution credits](docs/billing.md#enable-contribution-credits)
  before accepting jobs. New accounts start at zero. The first eligible
  shared CPU offer earns 10 credits once per qualifying account and host.
  See the [GPU preview limits](docs/billing.md#opt-in-to-verified-gpu-results).

## Install

1. Use a verified starter archive built for your Linux architecture. Check
   the expected release filename, signature and digest using a trusted
   verifier and independently authenticated release public key **before
   extracting**. Never run an unverified launcher. Extract the verified
   archive into a new owner-only directory and enter `compute-pool-server`.
2. Use Bash, GNU coreutils, Python 3.11+, curl and OpenSSL 3. Obtain a
   trusted Ed25519 workload publisher public key from the reviewer. Keep all
   private signing keys off this host. Use an account with a private working
   directory. Check that the expected executables are present.

```sh
umask 077
test -x ./start.sh && test -x ./bin/compute-server
./bin/compute-server --help
```

3. **Use external PostgreSQL.** In both terminals supply a dedicated
   database endpoint, login, provider CA bundle and owner-only password
   file. Replace the examples with your private service settings. Keep
   credentials out of the URL. The database must accept verified TLS.

```sh
export POOL_EXTERNAL_POSTGRES=true
export DATABASE_URL=postgresql://private-host:5432/pool
export POOL_DATABASE_USER=pool_owner
export POOL_DATABASE_PASSWORD_FILE=/secure/postgres-password
export POOL_DATABASE_CA_FILE=/secure/postgres-ca.pem
```

   On a new database, run `./bin/compute-server migrate` as the schema
   owner before startup. Verify with `./bin/compute-server migrate --check`.
   For separate logins, see [runtime access](docs/operations.md#separate-runtime-login).
   Always back up an existing installation before upgrades.

   **Local alternative.** In a clean environment without database settings,
   use a local Docker Engine with Compose v2 and a free port
   `127.0.0.1:55438`. Preload the pinned image from `compose.yaml` offline,
   or run `docker compose -f compose.yaml pull db` online. The starter
   provisions this database when no connection settings are supplied.
   Keep the launch terminal free of database settings on every restart.
   The file `.local/database.env` holds owner credentials for maintenance.
   Never source it in the launch terminal.

4. Launch in the foreground. Supply the public key's absolute path. The
   default address is `https://localhost:9443`. To allow a trusted private
   LAN, set `POOL_BIND=192.168.1.20:9443` and `POOL_TLS_HOST=192.168.1.20`
   in the environment **before first launch**, replacing the example IP
   with this host's private address. Restrict access at the firewall.
   Keep PostgreSQL private and public forwarding disabled.

```sh
unset COMPUTE_SERVER_BIN POOL_ALLOW_SIGNUP
./start.sh /path/to/publisher.pub
```

External connection settings go directly to the server. For bundled PostgreSQL,
only the migration command connects as `pool`. The launcher then switches to
`pool_runtime` and checks the grants before binding HTTPS. If either step fails,
fix the database or restore its matching backup before retrying. The local
launcher and server share a Linux account that can read both password files.
Use separate operating system identities and a managed database for stronger
separation. Keep unrelated cloud credentials out of the launch shell.

## Sign in and verify

Keep the foreground process running. Open a second Bash terminal in the
same directory. Use the actual TLS name and port in the URL. Expect
`ready`.

```bash
set -euo pipefail
set +x
umask 077
openssl x509 -in .local/pki/ca.pem -noout -sha256 -fingerprint
curl --noproxy '*' -fsS --cacert .local/pki/ca.pem https://localhost:9443/ready
```

**Local Compose database only.** Use the restricted login in this second
terminal. For external PostgreSQL skip this block and load the server's
connection settings, including its login, CA and password file.

```bash
export DATABASE_URL=postgresql://pool_runtime@127.0.0.1:55438/pool
export POOL_DATABASE_PASSWORD_FILE=.local/starter/runtime-password
export POOL_REQUIRE_RUNTIME_ROLE=true
./bin/compute-server migrate --check
```

For either database, verify that reconciliation reports no discrepancies
before enabling work.

```bash
: "${DATABASE_URL:?Load the running coordinator database connection}"
./bin/compute-server reconcile-credits
```

Create the administrator **once**. Save the printed UUID. Supply a unique
password of at least 15 characters, at most 1,024 UTF-8 bytes, without
control characters. If setting the password fails, retry the subshell with
the original account UUID in `admin`.

```bash
admin=$(./bin/compute-server account --name pool-admin)
printf 'Administrator account ID: %s\n' "$admin"
(
  set +x
  set +a
  set -euo pipefail
  unset password
  IFS= read -r -s -p 'New administrator password: ' password
  printf '\n'
  printf '%s\n' "$password" | ./bin/compute-server console-password \
    --account "$admin" --password-stdin --admin
)
```

Trust only the verified public `.local/pki/ca.pem` in the intended browser
profile. Visit the HTTPS address, select **Password**, sign in as
`pool-admin` and check **Customers**. Use **Invitations** to add a regular
customer. To inspect redacted database tables, open `/admin` on the same
host and complete the dedicated administrator sign-in.
Distribute the public CA and HTTPS URL over a trusted channel.
Keep the rest of `.local` private.

For [operator commands](docs/operations.md) and
[billing checks](docs/billing.md#reconcile-contribution-credits), use
`./bin/compute-server` with the same database environment. Commands named
`compute-cli` or `compute-agent` run on separate client machines.

## Stop, back up and upgrade

1. Stop new submissions, drain providers and stop the coordinator with
   Ctrl+C. For local PostgreSQL, keep the database running for the dump.
   Set `BACKUP_PARENT` to an existing private directory on encrypted storage.
   Run in Bash from the installation directory for **local Compose**.
   For an external database, instead pair the operator's consistent database
   backup with a protected archive of the entire `.local` directory.

```bash
set -euo pipefail
umask 077
backup=$(mktemp -d "${BACKUP_PARENT:?Set the encrypted backup directory}/pool.XXXXXXXX")
docker compose -f compose.yaml exec -T db pg_dump -U pool -d pool -Fc > "$backup/pool.dump"
tar -cf "$backup/local.tar" .local
(cd "$backup" && sha256sum pool.dump local.tar > SHA256SUMS)
printf 'Backup directory: %s\n' "$backup"
```

2. Keep the matching signed starter, original settings, workload publisher
   key and database snapshot. Verify recovery on an isolated host first.
   For local PostgreSQL, `docker compose -f compose.yaml down` stops the
   service and retains its named database volume. Never pass `--volumes`.
3. Extract the verified replacement in a new, private directory. Preserve
   the same Linux user, Docker context, Compose project (default
   `compute-pool`), TLS host, bind and database. Confirm the original
   database volume still exists before launching. Copy the entire previous
   `.local` directory with `cp -a` into the new installation, preserving
   ownership and permissions. Keep the old installation for recovery.
4. Repeat the launch, HTTPS and reconciliation checks. Compare the CA
   fingerprint with the original, sign in using an existing account and
   check known job history before resuming providers. If migration fails,
   restore the previous snapshot and matching `.local` in isolation. Reconcile
   changes made after the snapshot before resuming. Never point the old
   binary at an upgraded schema.

## Troubleshooting

| Symptom | Next action |
|---|---|
| Database cannot start | Check `docker compose -f compose.yaml ps`, then `docker compose -f compose.yaml logs --tail 50 db`. Check the local context, pinned image and port 55438. |
| Password file or settings mismatch | Restore the original `.local/postgres-password` and database together. Startup recreates missing `.local/database.env` and `.local/starter/runtime-password` from the owner password. Keep `.local/starter` at mode 0700 so only the operator can reach its read-only mount file. |
| Missing or incorrect server identity | Stop and recover the matching `.local/pki`. Never replace the CA to bypass verification. |
| TLS name or expiry error | Confirm the clock and TLS host. Renew the leaf with `./bin/compute-server renew-server-cert --dir .local/pki --host localhost`, substituting the actual host, and restart. |
| The process stopped after closing a terminal | The starter runs in the foreground. Restart with the same settings. Use an operator-managed service for unattended use. |
| Jobs wait for a provider | Check peer connectivity, approvals, local availability, policy and credits. Review [operations](docs/operations.md#diagnosing-an-interrupted-peer-transfer). |

See [release notes](CHANGELOG.md) and [security reporting](SECURITY.md).
