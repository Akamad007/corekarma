# Operations

For an existing private database, start with
[external PostgreSQL](#external-postgresql), then
[check and apply migrations](#check-and-apply-migrations).

## Monitor the coordinator

Check `GET /ready` over the pinned TLS connection. HTTP 200 requires both
scheduler workers to have made progress in the last 30 seconds. The
database probe must also reach a PostgreSQL primary with a read-write
session within two seconds. It reads the recovery state and transaction
mode without writing data. Verify application grants separately.

Keep traffic off instances returning HTTP 503. During startup allow time
for the first schedule and work expiry checks. If the failure persists,
check the configured writer endpoint, transaction defaults, connection
pool saturation and database locks. Recheck readiness after failover.
A background worker exiting unexpectedly terminates the coordinator.

### Private monitoring

Use a dedicated, enabled monitoring account. From a configured native
server installation, issue a 24-hour credential into a new private file.

```sh
umask 077
./bin/compute-server token --account "$MONITOR_ACCOUNT_UUID" --scope metrics --out ./monitor.token
```

Configure the collector to read this file for bearer authentication,
verify the pool CA and scrape `GET /metrics` over private HTTPS. Replace
the credential before expiry. Keep the value out of URLs, arguments and
logs. A consumer token or console cookie cannot read these pool-wide
aggregates. No per-user, job, device or reason labels are exported.

All names below start with `compute_pool_`. Counters end in `_total`.

| Signal | What to check |
|---|---|
| `queued_tasks`, `oldest_queued_job_seconds` | Count of waiting tasks and age since creation of the oldest job with a waiting task. Retries retain the original job age. Check eligible offers and start deadlines. |
| `scheduler_lag_seconds` | How long the oldest due, unpaused schedule has waited. Zero when none are due. |
| `policy_denials_total` | Recorded changes in dispatch refusal reasons, including funding constraints. Repeated identical refusals for one job do not each add an event. |
| `allocations` | Attempts retaining capacity. Includes leased, started, cancellation pending and unconfirmed termination. |
| `cancellation_requests_pending`, `terminations_unconfirmed` | Subsets of allocations. Check the provider connection and stop confirmation before reusing resources. |
| `recovering_attempts`, `fenced_attempts_total` | Confirmed stops waiting for recovery processing and cumulative fencing events. Check expiry worker progress. |
| `failed_tasks`, `results_awaiting_delivery` | Failed tasks and attempts waiting for pickup. Check the job history and the consumer's peer connection. |
| `active_holds` | Number of open holds. Use `reconcile-credits` to verify the amounts. |
| `payment_events_requiring_reconciliation`, `payment_operations_requiring_reconciliation` | Provider events and internal operations needing review. Investigate separately because both can refer to one payment. |

Two aggregate queries can run per coordinator. A busy collector slot or
a timed-out aggregate returns HTTP 503. Treat it as a missing sample.
The SQL statement has a two-second ceiling and honors a shorter
PostgreSQL statement timeout. Authentication and network time are extra.

Alert on increases in
`compute_pool_scheduler_failures_total` or `compute_pool_expiry_failures_total`.
These process counters reset on restart. Compare scheduler lag and the oldest
queued job age to the pool's start deadlines. A malformed schedule rolls back
independently and logs its ID. Inspect that schedule, repair or pause it, then
confirm the next sweep clears the backlog. Work expiry runs separately.

## Network and storage


The HTTPS listener accepts up to 64 simultaneous TLS handshakes, with at most eight from each socket source address. A handshake has five seconds to finish. The coordinator serves up to 64 established HTTPS connections. The public allowance covers up to 48, leaving 16 for providers whose node identity comes from a pool-issued certificate. Each node can use up to eight established connections across certificate rotations. The listener serves HTTP/1.1 and starts a ten-second header deadline as soon as it waits for an HTTP request. Established connections have a 90-second total lifetime limit. Connections beyond the limits close before an HTTP handler runs. Provider reconnects still share the listener and its global handshake capacity. After binding successfully, the listener retries failed accepts and backs off on resource errors. Failures to bind are reported at startup.

Each coordinator limits public requests to 600 per 60 seconds per socket source address. Provider requests use the node UUID from the pool-issued certificate, so the request quota follows the node across certificate rotation. Lease lookup, heartbeat and termination confirmation have a separate quota with the same node identity and rate. A trusted certificate without a node UUID uses its fingerprint for the request limits. The in-memory tables hold up to 65,536 public addresses and 16,384 identities in each provider table. A new identity gets HTTP 429 when its table is full of active windows.

Provider enrollment and certificate rotation accept up to 64 KiB of JSON, including streamed bodies. A decoded certificate signing request must be under 8 KiB. Rotation uses the PostgreSQL clock to check credential expiry after locking the node and before returning the certificate.

The coordinator checks for expired provider certificate grace records every 15 seconds. Each pass removes up to 256 expired records and skips rows another coordinator has locked. Authentication rejects expired certificates even before cleanup runs. The latest rotation response and the rotation audit event remain available for recovery and history.

The Linux starter provisions its bundled PostgreSQL service through a local Docker Unix socket. It checks the selected context and pins the socket before Compose starts. An operator-supplied `DATABASE_URL` uses the configured PostgreSQL instance directly.

For bundled PostgreSQL, the starter runs `container-migrate` as `pool` and
then starts HTTPS as `pool_runtime`. Back up the entire `.local` directory.
The migration command and server run as the same Linux user, so the database
role split does not isolate the operator's files from that user. Keep the
owner URL out of service settings. Use separate host identities or the
isolated container services when the listener must have no owner file access.

The container kit uses Docker's `local` logging driver for the coordinator, migration service and PostgreSQL. The native starter uses it for its bundled PostgreSQL container. Each container rotates its stdout and stderr at 5 MB per file and retains two files, with compression on rotation. Use `docker logs` to read recent output. PostgreSQL retains the application's audit and financial records independently.

**Docker database roles.** In the dedicated Compose installation, only
`db` and the short-lived `migrate` service receive the PostgreSQL owner
credential. The launcher uses the same pinned image for `migrate` and
`server`. The migration service checks the stored CA pin on established
installations, applies migrations as `pool` and installs the grants before
the coordinator starts. The HTTPS service and commands run inside
`server` connect as `pool_runtime`. This role can read migration history
and append to accounting and audit records. See the
[service permissions](container-bundle.md#which-service-can-change-the-database)
for the exact tables. Keep `POOL_REQUIRE_RUNTIME_ROLE` enabled.

**Backup.** Back up PostgreSQL with a consistent `pg_dump --format=custom` or a tested physical backup and WAL archive. Back up TLS trust material, the dispatch signing key and trusted publisher keys separately with limited access. The server has no customer object store to back up. Consumers own their input and age keys. Providers own their short-lived encrypted output cache and local attempt journal.

[Docker backup instructions](docker-rollback.md#save-a-pre-upgrade-backup)

**Recovery.** Restore into an isolated database first, run migrations, and reconcile open attempts and holds before allowing fresh dispatch. A restored snapshot can predate a completion or revocation. Keep workers drained until the operator has reconciled newer revocations, receipts and payment events. Never rerun cash operations solely because an older backup omitted an external ID. Reconcile with Stripe by the original business operation.

For the [Docker restore rehearsal](docker-rollback.md#rehearse-a-docker-rollback),
use a fresh project and preserve the entire `.local/container` directory.
Only the stock, dedicated deployment should use `pg_restore --no-acl`.
The migration service rebuilds its runtime grants. Restore PKI through the
stopped `server` container before starting `migrate`, which mounts `/state`
read-only. Custom role policies need their own recovery procedure.

**Policy and keys.** Local policy, runtime pinning and the supervisor configuration must be root-owned. The network agent runs under a separate UID without Docker-group membership. Revoking a node disables its mTLS identity in the database. Template revocation blocks new work from old job definitions. Rotation of a worker certificate has a short overlap. Dispatch and publisher key changes require an operator maintenance window, re-pinning trusted public keys and handling outstanding leases. Keep release, publisher, dispatch and enrollment authorities separate.

**Protocol upgrades.** The protocol crate is owned by the client repository. Commit its new version and synchronize the server's vendor snapshot before rollout. Drain incompatible nodes, deploy migrations, then roll compatible clients. Enrollment and dispatch carry an explicit wire version. Pre-peer artifact rows have no peer identity or recipient and cannot be dispatched.

**Retention.** An available result starts with a 24-hour pickup window. A fresh signed pickup request extends the deadline to the earlier of 24 hours from the request and 72 hours from the provider's original encrypted-output storage time. Keep provider and coordinator clocks synchronized. For older providers that omit the storage time, the coordinator measures the 72 hours from when the result first became available. Retrying the same signed request returns its existing unexpired permit and leaves the deadline in place. A finished attempt keeps its pickup deadline through provider disconnects. An elapsed window cannot reopen. An uncollected result becomes `completed_uncollected`. The coordinator preserves execution evidence, releases its pending hold and records no delivery charge. Pickup expiry alone does not retry execution. Providers may remove expired ciphertext once the coordinator confirms its window is closed. The agent also applies a local three-day hard limit from when it saved the ciphertext. Keep the agent running for physical cleanup. An offline or untrusted provider can retain ciphertext beyond the deadline. Preserve replay tombstones, accepted result metadata and ledger history.

On an online provider, cache cleanup checks aged ciphertext over the node's authenticated connection. Workers check up to 32 cached results per request and use per-result checks with older coordinators. It keeps the file when the coordinator cannot confirm the pickup window has closed and retries on later sweeps. The local three-day limit still applies when the coordinator is unreachable. If a provider reconnects after an uncollected result expires, the coordinator acknowledges a replay of the stored completion receipt so the provider can clear its execution journal. The pickup window stays closed and the result remains unbilled.

In the disposable native-provider demo, run `sh scripts/check-provider-retention.sh INIT_DIR/db.url` after `vm-demo.sh` with the same instance, port and disposable environment to verify an expired file is removed and another file with an open pickup window is preserved.

**Logging.** `RUST_LOG=info` enables structured tracing. Keep private keys, tokens, payment URLs, and local dashboard session links out of log aggregation.

**Signing a release.** Review the source revisions, build and qualify
each archive, and include the matching SBOM and notices. Sign the artifact
manifest with the maintainer's Ed25519 key. Stage the exact intended archive
with the trusted public key and extract the verified local copy. Keep release keys separate
from enrollment and workload publisher keys. Job dispatch has no software update
channel. [Offline release signing](release-readiness.md#sign-and-verify-an-offline-release)

## Move a Docker installation to a new release directory

Use the same Unix operator, local Docker engine, Compose project name,
certificate hostname, and private bind address. Back up the database and
coordinator state before an upgrade. Drain the pool and stop the old services with
`docker compose --env-file /dev/null -f compose.container.yaml down`. This keeps
the PostgreSQL and coordinator volumes. Preserve the old release directory
until the new installation is healthy.

Verify and extract the new archive into a separate directory. Copy the old
`.local/container` directory into the new release's owner-only `.local`
directory, preserving its ownership and permissions. Start with the same
trusted workload publisher key and explicit shell settings you used before.
The launcher requires the original credentials when the project's named
volumes exist. It refuses partial restores that provide only one of the two
volumes. Newly initialized volumes carry an installation ID derived from the
credential pair. Use the matching backup when moving a labeled installation.
For older volumes without this ID, verify your backup belongs to that instance
before startup.

After a healthy Docker launch, the launcher records the installation ID in
`.local/container/established`. Include that file in credential backups. If
both named volumes later disappear, startup stops before creating an empty
database or replacing the pool's CA. Check the Docker context and
`COMPOSE_PROJECT_NAME` first, then restore both volumes if they were lost.
An installation that predates this record gains the check on its next healthy
launch with the original volumes. Use a separate release directory and Compose
project name when creating an independent pool.

The Docker launcher gives Compose five minutes to confirm PostgreSQL and
coordinator readiness. For a slow database recovery, add `--wait-timeout 900`
to the same startup command for a 15-minute readiness wait. Image builds and
pulls happen before this wait. On failure, the launcher prints a command to
inspect service logs on the selected engine and Compose project. Check
the exit status of `migrate` before diagnosing a missing `server`.
Correct the reported issue and rerun startup using the same
credentials and volumes.

### Dashboard readiness and certificate renewal

After Compose reports healthy services, the launcher opens the published
private address and checks `GET /ready` over HTTPS. It verifies the leaf
against the pool CA and the name in `POOL_TLS_HOST` before printing the
dashboard URL. Peers still need to resolve that name to the private address
and trust the pool CA.

The first successful HTTPS check saves the CA certificate's SHA-256 fingerprint
in `.local/container/ca.sha256`. Older installations create this file at their
next successful check. Compare the first fingerprint with a previously trusted
copy when recovering an older installation. Keep the file in the launcher
backup. The launcher binds the verified fingerprint to the coordinator's
Docker configuration. On later launches and Docker restarts, a missing or
different CA prevents coordinator startup before it connects to PostgreSQL.
Keep providers drained and restore the matching PKI and launcher backup.
Renewing the server leaf under the original CA preserves the fingerprint.

The server certificate lasts 90 days. Changing `POOL_TLS_HOST` on an
existing installation does not reissue it. If the certificate expired or
the hostname changed, export the intended `POOL_TLS_HOST` and run these
commands from the installation directory with the original Docker context
and Compose project. They renew the server certificate under the existing
CA and restart the coordinator to load it.

```sh
compose() { docker compose --env-file /dev/null -f compose.container.yaml "$@"; }
compose exec -T server compute-server renew-server-cert --dir /state/pki --host "${POOL_TLS_HOST:-localhost}"
compose restart server
```

Repeat your original launcher command, including any `--image` or `--bundle`
option, to verify the renewed certificate and get the dashboard URL.

Verify readiness through HTTPS with the existing CA. Run the
[Docker migration and credit checks](container-bundle.md#check-the-running-database)
and check an existing account before resuming providers. Use the
[Docker rollback procedure](docker-rollback.md#rehearse-a-docker-rollback)
if the previous release must resume after a schema change.

## Compare migration history with a source checkout

Use the [embedded migration check](#check-the-active-schema) to compare
the database with a native binary. From a matching server source checkout
you can also compare a PostgreSQL report against the SQL files using
Python 3.11+ and PostgreSQL client tools. Configure libpq separately with
`PGDATABASE` or `PGSERVICE` for a read-only connection to the same database.
Do not put credentials on the command line.

```sh
(
  set -eu
  umask 077
  report=$(mktemp)
  trap 'rm -f "$report"' EXIT
  psql -XqAt -v ON_ERROR_STOP=1 \
    -c "SELECT version, encode(checksum, 'hex'), success FROM _sqlx_migrations ORDER BY version" > "$report"
  python3 scripts/check_migrations.py --applied "$report"
)
```

## PostgreSQL index maintenance

The scheduler claims due schedules by `(next_at, id)` using a partial index
over unpaused schedules with a due time. Upcoming schedules have a matching
account-first pagination index. The pickup expiry worker uses a partial
`(result_until, id)` index over attempts awaiting delivery. Queue deadlines,
lease expiry, job history, and spending-period lookups have their own indexes.
The account-filtered ledger can look up the debit and credit sides separately.

Migration `0077` adds five partial indexes for monitoring. Estimate the
scan time on tasks, attempts, the outbox and both payment tables first.
Migrations `0065`, `0066` and `0077` build indexes under SQLx's migration transactions. Schedule a
maintenance window and drain coordinators before applying them to a busy pool.
Review `EXPLAIN (ANALYZE, BUFFERS)` on a disposable restore with representative
data when evaluating an index change. `ANALYZE` in that command executes the
statement, including row locks and writes when present.

Migration `0076` replaces the live job detail view. It preserves grants
and requires no table rewrite or backfill. Drain traffic first. A long
running reader can delay the exclusive view lock, which lasts until the
migration commits. If the transaction times out, finish draining readers,
check migration status and retry. After a committed upgrade, correct the
view through a new migration. Keep a tested pre-upgrade backup.

Add schema changes in a new numbered migration. The release checksum list
covers the migrations verified against PostgreSQL during release qualification.
CI checks their original SQL bytes, and the Docker smoke test compares the
installed migration history with the release checkout.

## Check the active schema

### External PostgreSQL

Use a dedicated database on a private PostgreSQL writer endpoint. On
managed PostgreSQL, such as Amazon RDS, obtain the endpoint's DNS name
and trusted CA bundle from the provider. Allow only the coordinator and
authorized maintenance hosts to connect. Keep the database CA separate
from the pool's HTTPS CA. Replace the example database, DNS name, login
and absolute paths before running commands.

```sh
export POOL_EXTERNAL_POSTGRES=true
export DATABASE_URL='postgresql://private-host:5432/pool'
export POOL_DATABASE_USER=pool_owner
export POOL_DATABASE_CA_FILE=/etc/corekarma/postgres-ca.pem
export POOL_DATABASE_PASSWORD_FILE=/run/secrets/postgres-owner
```

- External mode requires TLS with `verify-full`. The provider CA PEM must
  be a readable file up to 2 MiB. Keep the URL free of credentials, query
  parameters, fragments and escapes. On certificate errors, check the
  provider's hostname and trust bundle.
- Start with a clean service environment. External mode rejects
  `PGOPTIONS`, `PGSSLCERT` and `PGSSLKEY`, even when empty. SQLx would
  otherwise inherit session settings or TLS client credentials. Remove
  those variables from this service only. The AWS launcher already does so.
- External mode skips `.pgpass` and `PGPASSFILE`. The explicit endpoint,
  login, password and verified TLS settings override driver defaults.
  Look for `compute-server` in PostgreSQL's `application_name` field.
- Supply exactly one password source. Use an owner-only regular file
  containing one UTF-8 line up to 1,024 bytes with optional final LF.
  Symlinks and CRLF are rejected. Alternatively, omit
  `POOL_DATABASE_PASSWORD_FILE` and inject `POOL_DATABASE_PASSWORD`
  from the service's secret manager.
- The operator supplies the logins. The migration login must own the
  application schema objects and be able to create them in `public`.
  Use a non-superuser. Prefer a [separate runtime login](#separate-runtime-login).
  The external Compose service requires it. For a native installation set
  `POOL_REQUIRE_RUNTIME_ROLE=true` only for the serving process to prevent
  accidental startup with owner credentials.
- The coordinator and account commands require the current schema
  in external mode. Run the migration explicitly before first startup
  and on upgrades. Use `migrate --grant-runtime` for the external database.
  Reserve `container-migrate` for the bundled database.

For a PostgreSQL instance on the same host's loopback interface, the
legacy local configuration still works. In a fresh environment, use
`DATABASE_URL=postgresql://pool@127.0.0.1:5432/pool` with the matching
`POOL_DATABASE_PASSWORD_FILE`. Local startup and some local administrative
commands can apply pending versions automatically. Always check an
upgrade before resuming writes.

### Check and apply migrations

**Read-only check.** Run the binary from the release you want to compare
against PostgreSQL. It carries the numbered SQL files and checksums. Use
the connection settings for the selected installation. Confirm the host,
database and schema before proceeding. From the extracted
native installation directory, run

```sh
./bin/compute-server migrate --check
```

| Result | Operator action |
|---|---|
| `PostgreSQL migration history is current through version …`, exit zero | Every embedded version was applied successfully in order with the expected checksum. Continue to readiness and credit reconciliation. |
| Pending versions, nonzero exit | Review the reported versions. A fresh empty schema reports all versions pending. The check creates no tables. |
| Incompatible history, nonzero exit | Stop. Investigate a gap, failed migration, unknown version or changed checksum. If history and the accounts table disagree, verify the database and PostgreSQL search path. Preserve the history and checksums. |
| Connection or permissions error | Verify the database settings, password file and role access. The check could not establish compatibility. |

A matching history cannot detect manual schema edits. In **Database** at
`/admin`, the `_sqlx_migrations` table shows versions and success flags.
The browser hides checksums.

**Apply pending versions.** For an existing installation, pause submissions,
drain providers, stop every coordinator and other writer, and back up
PostgreSQL and matching private state. Rehearse on an isolated restore.
Apply pending versions only after ruling out history errors. As the owner,
choose one procedure. For a single login run

```sh
./bin/compute-server migrate &&
  ./bin/compute-server migrate --check
```

The command applies the [SQLx migrations](https://docs.rs/sqlx/0.8.6/sqlx/macro.migrate.html),
checks the resulting history and exits. Use the same login for `serve`.
For either procedure, keep writers stopped on failure. To roll back,
restore the paired backup with the old release. Never start an older
binary against an upgraded schema.

### Separate runtime login

For an external database, ask the database administrator to supply an
existing, dedicated `pool_runtime` login. It needs `CONNECT` on the
database, `USAGE` on schema `public` and standard function execution
privileges. It must lack `CREATE` on `public`, even via inherited grants.
Superuser, role creation, database creation, replication and row-security
bypass privileges are rejected. Keep object ownership and administrative
memberships out of this login. Review inherited and public permissions.
On a **dedicated** database, remove default temporary-table rights before
running the grant command. These example statements assume the database
is named `pool`. Run them as its administrator, connected to that database.
Review other logins first because changing `PUBLIC` affects them too.

```sql
REVOKE TEMPORARY ON DATABASE pool FROM PUBLIC;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
GRANT CONNECT ON DATABASE pool TO pool_runtime;
GRANT USAGE ON SCHEMA public TO pool_runtime;
```

Ensure the schema owner still has `CREATE` on `public`. Give `pool_runtime`
no role memberships, database `CREATE` or direct temporary-table grants.
The grant transaction checks effective rights before commit. Startup and
operator commands repeat the check whenever the external login is
`pool_runtime`. This includes protections against rewriting the migration
history, outbox, journals, transfers and registration credits. Run
`migrate --check` as the runtime login after permission changes. An
already-running process does not continuously recheck permissions.
Native installations without `--require-runtime-role` also support other
external logins. External Compose always requires `pool_runtime` for serving.

The grant command only adds application access. It does not create roles,
set passwords or remove existing privileges.

### Grant access with the native server

After the preflight above, run this as the owner on first installation
and on each upgrade. It applies pending migrations and grants the
required application data access, including read access to migration
history. An already current database can also receive the grants. If
granting fails after migration, correct the role and rerun the same
command before starting the service.

```sh
./bin/compute-server migrate --grant-runtime
```

On success, use a separate service environment with the same endpoint,
external mode and CA. Switch **both** the login and secret before checking
the schema or running `serve`. For file-based secrets, use

```sh
export POOL_DATABASE_USER=pool_runtime
export POOL_DATABASE_PASSWORD_FILE=/run/secrets/postgres-runtime
./bin/compute-server migrate --check
```

With injected secrets, replace `POOL_DATABASE_PASSWORD` instead of setting
the file variable. Keep owner credentials accessible only to the migration
process. After startup, run `./bin/compute-server reconcile-credits` with
the service login and verify HTTPS readiness before resuming work.

## Suspend an account

Keep a second working administrator. See [emergency suspension and recovery](console.md#recover-administrator-access) before changing an administrator account.


With the operator's PostgreSQL connection configured, use the account UUID from enrollment or the job record.

```sh
compute-server account-access "$ACCOUNT_ID" disabled
compute-server account-access "$ACCOUNT_ID" enabled
```

Suspension blocks new execution grants for both roles an account can hold, consumer and provider. It also requests termination of that account's leased and running attempts, including private owner work. A connected provider can still fetch its signed stop orders and submit its supervisor's termination receipts. A disconnected provider falls under the existing local lease deadline. A stop request alone leaves an exchange reservation held. A confirmed unsuccessful termination or a fenced expiry releases the reservation at zero charge. The termination state distinguishes a signed confirmation from an expiry without confirmation.

Re-enabling restores eligibility for future dispatch using credentials that are still valid. A previously stopped attempt stays stopped. A completed output already waiting for delivery follows its existing delivery deadline and validation rules. Already issued peer permits expire at their signed deadlines. Suspension does not delete peer-held files or revoke an identity key. Use node revocation separately for a compromised machine.

For suspected theft, use **Customers → Access, sessions and spending limits →
Suspend and revoke access**. Check the [incident response steps](console.md#suspected-account-compromise).
The CLI commands above change account access only. They leave existing client
tokens and pending enrollment codes in place.

PostgreSQL records account state changes with the database role. Each affected
attempt receives an `attempt.account_disabled` event. A shared database login
identifies only that role. The console also records `console.account_contained`
with the acting administrator, customer, previous suspension state and counts
of credential rows removed. An audit write failure rolls back the operation.
Repeating it records a fresh operator action.

## Upgrading payment and scheduling records

Stop older coordinators before applying migrations 0018 and 0019. Back up PostgreSQL first. The payment migration binds previous refunds using their unique stored payment intent and customer. It retains holds on unmatched active refunds and marks them for review. The unique index on external operation IDs stops the migration if duplicate historical mappings exist. Investigate those upstream objects before continuing. An older pending Checkout with an unknown creation time and no session needs reconciliation. If the installation previously enabled Stripe, reconcile any connected accounts created before the upgrade that have no local mapping, using the account's `pool_owner` metadata. The older schema recorded no creation timestamp for those calls.

The scheduling migration copies the prior per-tenant dispatch timestamp. A successful lease now advances a separate fairness row alongside its reservation. Provider and consumer authorization rows remain locked against suspension through commit. Normal peer health and authenticated account reads can proceed concurrently. Use a coordinator with both migrations before deploying the updated CLI.

Each worker poll locks jobs one at a time in dispatch order. PostgreSQL skips jobs already locked by a concurrent transaction. A poll considers up to 64 unlocked candidates and can lease one task. The selected job stays locked through authorization, concurrency checks, and reservation.

Submission validates every task in the array. During dispatch, PostgreSQL returns the selected task, the original array length, and the shared job settings. The coordinator revalidates those fields and checks the current workload approval, account access, provider policy, and spending limits before signing the attempt.

## Upgrade consumer and provider trust settings

Before starting the upgraded consumer peer, use the account that owns its peer directory to run `compute-cli peer-trust /path/to/provider-a/peer.pub /path/to/provider-b/peer.pub`. Confirm each public key through the provider operator. This replaces the list. Inspect the active mode with `compute-cli peer-status`. A missing list denies new plaintext input reads. Consumers choosing coordinator-managed provider selection must explicitly run `compute-cli peer-trust --delegate-to-coordinator`. Existing lists of pinned provider keys carry forward.

For the CPU profile, compare the running engine’s `docker info` security options and `compute-pool-cpu` runtime with the configured profile when `compute-agent doctor` rejects a host. The runtime must report the pinned executable and the exact qualified arguments. AppArmor and Docker’s builtin seccomp profile must be active. Complete the disposable qualification procedure after changing the runtime.

## Diagnosing an interrupted peer transfer

Job status offers pickup only while the window is open and the assigned provider has a registered peer identity that has not been revoked. This status does not measure whether the provider is reachable. If recovery discovers an older copy and shortens pickup, the coordinator refuses to replay a ticket whose signed expiry exceeds the updated deadline. A fresh request can obtain a shorter ticket while pickup remains open. A ticket already received by a peer can still be used within its original signed lifetime, subject to the provider's local limits. The coordinator applies its current deadline at settlement.

Open the attempt with `compute-cli trace ATTEMPT_UUID` and match its transfer UUID with the sender's report. A grant alone records the coordinator's authorization. A signed `source_admission` records local admission. A signed `source_report` records a completed local send. The `confirmation` field carries two peer signatures. Settlement has a separate consumer validation and accounting record. These records can arrive in different orders. Each `observed_at` is the database receipt time. Admission alone gives no byte count or proof of delivery. For a completed result transfer with range evidence, the confirmation records the verified ciphertext prefix, the offset, and the digest of the suffix sent under the permit. Open Transfers under Pool records to see the cached and newly transferred byte counts. Legacy confirmations and interrupted sends without a completed receipt have no recorded range. These peer signatures attest to the submitted range. `compute-cli verify-trace` lists verified admission IDs on the current page.

For a multi-coordinator deployment, drain old coordinator processes before restarting with migrations 0020 and 0021. Older coordinators use the previous cash checks. Upgrade peers after the coordinator. Keep the sender's private state directory across restarts so its uploader can retry. Admission reporting starts with upgraded peers. History predating the change can still be verified. If the sending machine and its state are both lost, the coordinator can show only reports it already received. The coordinator stores proof metadata while input and result bytes travel between peers.

## Upgrading cash authorization

Stop all older coordinators and back up PostgreSQL before applying migrations 0023 and 0024. Restart with the upgraded binary. Previous workers could accept cash while a Connect refresh or dispute was in progress.

Migration 0023 clears cached transfer eligibility. For accounts with a previously processed Connect notification, it queues one current-status lookup and records the original event ID in the outbox as `connect.refresh_requested`. Existing pending updates retain their retry state. An account with no recorded notification needs a valid account update from the configured Stripe test endpoint before eligibility can return. A refresh that exhausts its retries needs operator review. Contribution-funded jobs can continue during the upgrade's cash eligibility checks once the coordinator is running.

Migration 0024 moves previously observed refund or dispute risk events to `requires_reconciliation`. They can suspend new cash commitments across the pool. Compare the affected upstream objects with recorded orders, operations and journals before resolving those events. Previously reconciled events retain their resolution. Inspect outstanding work with the following read-only query.

```sql
SELECT id,kind,object_id,state,tries,next_check,review_reason
FROM payment_events
WHERE (kind='account.updated' AND state IN ('received','requires_reconciliation'))
   OR blocks_cash(kind,state)
ORDER BY received,id;
```
