# CoreKarma server guide for coding agents

This directory contains the Rust coordinator. Start with
[server features](FEATURES.md), [install steps](README.md#start-here) and
[verification limits](docs/verification.md). Check local changes before edits.
Keep unrelated work intact.

[Operator commands and scopes](docs/commands.md)

Update the command tables and feature list when actions or permissions change.
Run `python3 -B scripts/check_docs.py` before submitting a change.

`scripts/package_docs.py` selects the tables in [operator commands](docs/commands.md)
for each server kit. Keep the command, check and scope together. Run
`python3 -B scripts/test-package-notices.py`, `python3 -B scripts/test-package-starter.py`
and `python3 -B scripts/test-package-container.py` to check the extracted guides.
The engine import case requires a dedicated disposable Docker context.

## Signed Docker installation

Package `compose.external.yaml` and `external-postgres.md` together. Test
`--external-image-id` on cold and warm engines. Only the coordinator
probe may run in this mode. Keep stdout limited to the verified ID.
The extractor supports older kits without either file. Check new
candidates against both files and keep the grant instructions in
[operations](docs/operations.md#separate-runtime-login) current.

Keep `python3 start-container.py --check-images` and bundled startup on the
same non-root probes. Use verified image IDs only. Probe without pool
credentials, network or persistent storage before calling the initializer.
Run `python3 -B scripts/test-start-container.py`. The Linux release check
exercises the command before first startup and again against a running pool.

Keep the packer and verifier aligned through `scripts/server_kit.py`.
The trusted verifier uses `--install-server NEW_DIRECTORY` or builds a
[two-file installer](docs/container-bundle.md#prepare-the-two-file-installer)
with `--package-server install-server.pyz`. Both paths must extract only
the authenticated snapshot. Keep the installer checksum independent of
the files it authenticates. Run `scripts/test-package-container.py`
and `scripts/test-release-manifest.py` with Python 3.11+ and OpenSSL 3.
On macOS or Linux, run `sh scripts/check-container.sh --check-only PUBLIC_KEY DIRECTORY ARCHIVE_NAME`
for an offline comparison. Keep `scripts/check-server-candidate.py` on the
same image and installation file builders as `scripts/package-container.py`.
Only check files from the verifier's private extraction. Never execute a kit
launcher to decide whether that kit matches the checkout.
Repeat `sh scripts/check-container.sh --release PUBLIC_KEY DIRECTORY ARCHIVE_NAME`
on a disposable Linux engine with the matching build before release.

## Native provider integration

For service or enrollment changes, run the [paired systemd test](docs/release-readiness.md#test-a-native-provider-with-the-server).
It needs a disposable Linux VM, the verified server kits and the native
client kit. Keep workload execution tests separate.

The [disposable CPU demo](README.md#try-the-complete-demo) needs the
matching client checkout. Keep its Docker commands pinned with
`require_provider_engine` before setting up the local registry or database.
Run `python3 scripts/check-browser-ui.py --client ../client --automation`
for the desktop MCP templates. This renders synthetic data in Firefox.
It does not submit jobs or exercise Windows credential storage.

Run `python3 -B scripts/test-cpu-mcp.py` after changes to the MCP checker.
Compare each accepted dispatch with its original request in submission
order, even when results arrive out of order. Check the complete tariff,
input, resource limits and output destination before recording the receipt.
Keep elapsed time separate from chargeable CPU time.
Keep the checker and its tests self-contained. The client can include
both files in the combined offline ZIP. [Recovery](docs/compute-tests.md#recover-an-interrupted-check)
must query original request IDs without resubmitting. Test accepted and
outstanding results separately. Preserve the private request journal.
Pass desktop credential paths unchanged to the bridge. Do not resolve
or stat those paths before the bridge checks for Windows redirects.
Use real subprocess pipes on Windows, macOS and Linux. Keep the response
size and deadline bounded. Follow the [paired desktop test](docs/compute-tests.md#verify-the-installed-docker-mcp-connection)
for live evidence. Record the OS running the bridge separately from the
provider guest and the Linux coordinator.

## Native release checks

Use [the build guide](deploy/notices/README.md) and a clean Linux target.
Keep `scripts/cargo_inventory.py`, `scripts/native_archive.py`,
`scripts/build-native.sh` and `scripts/check-native.py` consistent across both Rust repositories. Run
`python3 -B scripts/test-package-notices.py` and verify the archive's
application digests against the shipped files. Record the target and
signed archive hash separately from the source fingerprint.

## Timestamp and dependency checks

The client owns `compute-protocol/src/clock.rs`. Preserve UTC JSON with
`Z`, explicit offsets in cursors and canonical fractional seconds for signed
records. Run `cargo test --locked -p compute-protocol --test clock_wire`.
Check PostgreSQL precision with the server's ignored
`timestamp_cursors_round_trip_through_postgres` test on a disposable database.
Run `sh scripts/check-dependencies.sh` with Cargo Deny 0.22.2 for both
Linux musl targets. Review [audit scope](evidence/dependency-audit.md).

## Find the code

All module paths below are relative to `crates/compute-server/src/`.

| Feature | Start here |
|---|---|
| Administrator sign-in, protected projections, audited configuration edits and role recovery | `console_password.rs`, `operator_access.rs`, `database_tables.rs`, `console_database.rs`, `console_admin.rs` |
| Account access, invitations, scoped sessions and quotas | `console.rs`, `console_password.rs`, `console_sessions.rs`, `console_admin.rs`, `consumer_tokens.rs`, `api.rs` |
| Workload approval and runtime eligibility | `catalog.rs`, `dispatch_profiles.rs`, `provider_capacity.rs` |
| Jobs, batches, schedules, leases, cancellation and recovery | `batches.rs`, `db.rs`, `scheduler.rs`, `job_status.sql` |
| Peer permits, delivery receipts and output retention | `peers.rs`, `db.rs` |
| Credit awards, reservations, measured usage and reconciliation | `registration.rs`, `billing.rs`, `credit_reconciliation.sql`, `usage_history.sql`, `control.rs` |
| Provider certificate issuance and renewal | `api.rs`, `pki.rs`, `qualification.rs`, `scripts/vm-demo.sh` |
| HTTPS, readiness, CLI and operations | `transport.rs`, `readiness.rs`, `control.rs`, `observability.rs` |

For [private AWS](deploy/aws/README.md), see `deploy/aws/launch.py` and
the systemd service. Use separate runtime and migration credentials. Keep
customer files on peers. S3 contains the pinned RDS CA and publisher public
key. `deploy/aws/plan.py` derives both role policies and host configurations.
Use the same validator for planning and staging. Preserve the live configuration
pin on operator access. Verify AWS code offline with `python3 -B -m unittest discover -s deploy/aws`.
Test installed paths and rotation with the [isolated launcher rehearsal](docs/release-readiness.md#test-the-installed-aws-launcher).
Use `--systemd` for service changes. The two scripts in `scripts/fixtures/`
boot a private service manager inside that test. Never run them directly.
Keep phase names fixed and test failures for secret leakage.
Do not use live credentials for tests. The native server archive includes
the files listed in `AWS_FILES` in `scripts/package_docs.py`. Keep that
list explicit. Run `python3 -B scripts/test-package-notices.py` to check
the release contents and links. Keep operator configuration out of releases.
For the [account recovery procedure](deploy/aws/README.md#suspend-and-recover-an-account),
keep the AWS operator argument checks in sync with `control.rs`. Rehearse
last-admin refusal, emergency suspension and reactivation with
`scripts/check-aws-runtime.sh`. Inspect the two access changes and the
lockout record in PostgreSQL.

For [external PostgreSQL](docs/external-postgres.md) inspect `postgres.rs`,
`migrations.rs` and `runtime_grants.sql`. The grant transaction and both runtime profiles
share `container_role.sql`. Keep the Docker database-name check and test
a different database name with verified TLS in external mode. Check all row locks and triggers
when changing grants. Keep external credentials independent of ambient PostgreSQL settings.
Preserve the passfile, TLS and failed-write redaction tests.
Run `cargo build --locked --bin compute-server` and
`bash scripts/check-external-postgres.sh` as a non-root Linux user with
PostgreSQL server tools including `pg_basebackup`. The script starts a
disposable primary and standby. Keep `migrate --check` usable on a read-only
session. For `serve` and health probes use `readiness::require_writer`.
Run `readiness_tracks_writer_loss_even_with_fresh_workers` against
disposable PostgreSQL after changing the readiness route.
For [private monitoring](docs/operations.md#private-monitoring), keep
`metrics.sql` and the metric names in `observability.rs` aligned. Count
allocations with the same states as `db.rs`. Keep tokens scoped and user
data out of labels. Run the ignored PostgreSQL test
`private_scrape_counts_arrays_and_recovers_from_contention` and check
the query plan with both completed history and queued arrays.

Keep [diagnostics](docs/logging.md) free of raw requests, driver errors,
credentials and user data. Test that request IDs correlate across retries
using the stable job and attempt IDs.

Local Docker installation starts at `start-container.py` and `compose.container.yaml` in
the repository root. The kit includes [the installation guide](docs/container-bundle.md)
as `INSTALL.md`. Keep the instructions usable offline.
Keep automatic orphan removal disabled for every Compose startup, including
the local PostgreSQL path in `start.sh`. Keep `--local-endpoint` read-only
and use the same socket validator for startup and maintenance. Older kits
expose that validator through Python for the rollback guide.
Keep CLI and Compose subprocess inputs explicit in `CLI_ENV` and
`COMPOSE_ENV`. Never pass a full copy of the operator environment. In
`start.sh`, keep the bundled owner login scoped to `container-migrate`.
Always require `pool_runtime` for bundled HTTPS. Preserve the Docker runtime
credential derivation when changing `scripts/init-local.py`. Run
`python3 scripts/test-init-local.py`, `python3 scripts/test-start-container.py`
and `python3 scripts/test-package-starter.py` after changing launchers.
Repeat the [starter recovery check](docs/release-readiness.md#test-the-linux-starter)
in a disposable Linux VM.

Review the [client authentication map](docs/authentication.md) before
changing a scope, expiry, token issuer, recovery or revocation path. Check
the CLI and browser issuers together. Run the operator token PostgreSQL
test and the disposable HTTPS fixture in `scripts/check-container.sh`.

For browser session changes, preserve account, role and tab binding. Run
`opposing_browser_signouts_commit_exactly_one_with_audit` on disposable
PostgreSQL and the `--browser-sessions` check in isolated Firefox. Never
send cookie digests to the browser or include them in audit details.
For account changes, keep account locks ahead of credential and attempt locks.
Ordinary suspension is reversible. `contain_account` also removes sessions,
customer tokens and pending codes in the transaction that writes the audit
event. Run the ignored PostgreSQL test
`containment_serializes_issuance_and_rolls_back_without_audit` and the HTTPS
fixture above. Use `scripts/check-browser-ui.py --containment` for the
synthetic administrator journey.

## Job history and progress

Keep the account filter inside the name search in `job_history.sql`. Use
`consumer_job_live_details` for live counts. The basic list returns raw
task states. If another state needs provider contact or attempt details,
review both branches of the view in a new migration. Run the
[200-job PostgreSQL check](docs/verification.md#job-history-and-batch-progress)
and the ignored Rust database tests after changing these queries.

For dispatch, keep the job lock in `db.rs` and select one eligible task in
`claim_task.sql`. Preserve retry deadlines, node exclusions, shard order
and `SKIP LOCKED`. Run the [large array check](docs/verification.md#claim-one-task-from-an-array)
after changing either file. Validate the index and original task count
before signing. Match the signed task ID and input to the stored shard.

## Preserve these rules

- Keep the deployment on loopback or a trusted private LAN. The server owns
  PostgreSQL records and signed receipts. Input and output files stay on peers.
  Keep secrets, local keys and private data out of logs, fixtures and Git.
- Preserve server authorization and independent provider restrictions.
  A signed request cannot expand local permissions. Never silently downgrade
  sandbox or metering requirements. Keep paid GPU and cash dispatch disabled.
  Test the default-off owner L4 path with the [GPU checks](docs/compute-tests.md#gpu-checks).
  An allowlist or passing fixture alone cannot establish runtime qualification.
- Keep account, job, task and attempt identifiers distinct. Recover using
  the original request ID. Fence stale leases and settle each receipt once.
- Credit-enabled pools award 10 credits once on the first eligible offer
  from a verified, approved host. Enforce account and host uniqueness and
  preserve prior funding. CPU-only and GPU-equipped hosts currently require
  a qualified CPU offer. No manual grants, signup awards or repeat awards.
  Subsequent earnings require another account's accepted
  credit-funded work. Use integer microcredits, freeze rates, preserve
  directional carry and release unused holds. [Rules and examples](docs/billing.md)
- Keep `migrate --check` read-only, including on empty databases. Share the
  prefix check in `src/migrations.rs` across startup and operator writes.
  Run `cargo test --locked -p compute-server --test migrations -- --ignored`
  on disposable PostgreSQL. [Operator guide](docs/operations.md#check-the-active-schema)
- Add migrations in `crates/compute-server/migrations/`. Preserve released
  SQL and test upgrades against a disposable PostgreSQL instance.
- Update protocol definitions in the client checkout, then run
  `sh scripts/sync-protocol.sh ../client` here. Update UI sources in
  `server-ui` and export them with its `scripts/sync-embedded.sh`.
  Review the resulting snapshots. Avoid hand-editing generated files.
- Use `db::offer_open` for check-in and first-offer credits. Keep the full
  dispatch check. Run the [registration test](docs/verification.md#repeat-the-checks)
  with a disposable PostgreSQL `DATABASE_URL`. Verify closed polls clear
  shared offers without changing queue order or erasing owned inventory.

For CLI account and machine writes, use `operator_access::record` in the
mutation transaction. Preserve existing trigger events. Project only reviewed
fields in `console_admin.rs` and test CLI rollback, retries and table filtering.
Use the shared name lock for signup, invitation, rename and operator creation.
See [CLI history](docs/console.md#identify-a-server-cli-change).

For database administration, keep credential revocation eligibility consistent in the SQL view and the conditional delete. Never log bearer material.
For schema changes, follow [add a migration](CONTRIBUTING.md#add-a-migration) and review new tables in `database_tables.rs`.
Keep unreviewed columns hidden and bind all values. Mutations require a
typed operation with atomic history. Test regular and elevated sessions,
stale rows, recovery and protected records using `scripts/check-container.sh`.
Run the dedicated Firefox fixture with `scripts/check-browser-ui.py --database`.

For a coordinated release, use the [four-component check](docs/release-readiness.md#verify-all-four-components).
Keep its revision receipt outside the source trees. Use OpenSSL 3 for
server signing, packaging and desktop installer tests. Keep the
client checkout comparison separate from the standalone ZIP tests.
Run `python3 -B scripts/test-release-set.py` after changing the joint checks.
A failure in any suite must leave standard output empty.

CPU receipt bounds use the client-owned `compute-protocol/src/cpu.rs`.
Sync it before running the `measured_usage_fits_elapsed_and_quota` test.
Check the [metering rules](docs/verification-and-tracing.md#cpu-and-gpu-prices)
and verify real transfers and statements after changing these limits.

## Verify the change

Run the affected tests first. Before release, run all applicable checks from
this checkout with the toolchain pinned in `rust-toolchain.toml`.

```sh
python3 scripts/check_docs.py
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
python3 scripts/check_migrations.py
python3 scripts/test-check-migrations.py
python3 scripts/test-release-set.py
python3 scripts/test-init-local.py
python3 scripts/test-start-container.py
python3 scripts/test-package-container.py
python3 scripts/test-release-manifest.py
```

For database work, set `DATABASE_URL` to a disposable PostgreSQL database
and run `cargo test --locked --workspace -- --ignored`. Include replay,
concurrency and negative authorization tests for affected behavior.

Check both snapshots from the component directories.

```sh
sh scripts/sync-protocol.sh --check ../client
sh ../server-ui/scripts/sync-embedded.sh --check .
```

Use [release checks](docs/release-readiness.md) for packaging, real Docker
startup, restoration and qualified workflows. Label fixtures and skipped
checks explicitly. Keep the [feature list](FEATURES.md), README and
corresponding guides in sync. Record the exact checks and their outcomes.
