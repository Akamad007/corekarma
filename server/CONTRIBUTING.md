# Contribute to CoreKarma Hub

Help make private compute easier to run and easier to audit. You can start by
testing an install guide, improving an error message, or adding a small Rust
regression test. You can make a first contribution without a GPU or paid account.

## Pick a first change

- Follow the [Linux install guide](docs/container-bundle.md) on a test host.
  Flag a step where the command, expected result, or recovery instructions
  were unclear. Show the edit alongside the step you followed.
- Choose a scheduling or retry case from the [use cases](docs/use-cases.md).
  Add a small regression for a behavior the existing tests leave uncovered.
  The [test guide](README.md#test) shows how to run against disposable PostgreSQL.
- Improve the account or fleet screens in `server-ui`. Keep the related API and
  authorization changes here. Follow that repository's guide to export the UI
  snapshot back into the server.

## Work locally

Use the Rust toolchain in `rust-toolchain.toml`. From the server checkout run:

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
```

For the full PostgreSQL suite, point `DATABASE_URL` at a disposable database
and run `RUST_MIN_STACK=8388608 cargo test --locked --workspace -- --include-ignored --test-threads=1`.
This gives the large schedule-history fixture enough test-thread stack space.

Use the [disposable database instructions](README.md#test) when your change
touches PostgreSQL. Keep released migrations intact and add a new migration
for a schema change. For work on job, policy, or message types, edit the
protocol crate in the client repository first. From the server checkout, run
`sh scripts/sync-protocol.sh ../client` with that checkout next to this one.
Preserve compatibility with supported clients, or update the negotiated
version and document the upgrade steps. Review new workloads before they
enter the default catalog.

## Add a migration

The server uses [SQLx](https://docs.rs/sqlx/0.8.6/sqlx/macro.migrate.html)
with explicit PostgreSQL queries. SQLx runs our SQL in version order and
records the result in `_sqlx_migrations`. We write the SQL, including constraints
and indexes. There is no model diff step.

1. Run `python3 scripts/check_migrations.py` on the clean starting tree.
   Look at the last entry in `scripts/released-migrations.sha384`. Choose the
   next consecutive four-digit number and a short lowercase description.
2. Create one forward migration under `crates/compute-server/migrations/`.
   Keep prior files byte-for-byte intact. Document lock duration and recovery
   for large tables. Review the database browser projection for new tables.
3. Append just the new checksum from the server checkout. This example uses
   version 75. Substitute the actual filename before running it once.

```sh
file=crates/compute-server/migrations/0075_example.sql
shasum -a 384 "$file" >> scripts/released-migrations.sha384
python3 scripts/check_migrations.py
python3 scripts/test-check-migrations.py
```

On Linux with GNU coreutils use `sha384sum "$file"` for the hash. Include
the SQL and the new manifest line in the same change. Cargo watches the
directory through `crates/compute-server/build.rs`. Rebuild before testing.

4. Run the [database suite](README.md#test) against a fresh disposable database.
   Repeat the upgrade with synthetic records from the previous release and
   [check the active schema](docs/operations.md#check-the-active-schema).
   Test another startup, access controls, stale requests and backup restore.
   Use a new migration for corrections to an applied version.

## Preview both interfaces with sample data

With the `server` and `client` checkouts next to each other, run this from
`server` using Node 24.20.0:

```sh
node scripts/ui-demo.mjs ../client 18956
```

Open `http://127.0.0.1:18956/` for the server workspace or
`http://127.0.0.1:18956/client/` for the desktop. Both show a demo banner and
use synthetic jobs, balances, and machines. The demo runs on loopback and
requires no pool account. Press Ctrl+C to stop it.

## Share your change

In a pull request, explain the problem, the expected behavior, and the checks
you ran. A useful bug report includes the version, platform, steps, and the
message you saw. A screenshot with sample data helps when the issue is visual.
For a change to isolation or metering, record the actual hardware, image and
runtime identities, and measured outcome. Label fixture and simulator results.
For visible changes, update [FEATURES.md](FEATURES.md) and the affected guide.

Use synthetic inputs and redact credentials, customer files, and private network
details. Report security findings through the private path in [SECURITY.md](SECURITY.md).
The repository is licensed under [Apache-2.0](LICENSE).
