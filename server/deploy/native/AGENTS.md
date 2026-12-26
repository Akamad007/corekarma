# Operating the native CoreKarma release

This directory contains a Linux executable, operator documentation, SBOM
and notices. For source edits, use the matching server source repository
and its development instructions. Never modify an installed release in place.

## Start with the operator's request

- For [private EC2](../../deploy/aws/README.md), use the bundled `deploy/aws`
  files from this verified archive. Use the [operator recovery procedure](../../deploy/aws/README.md#suspend-and-recover-an-account)
  for account suspension or reactivation. Confirm the recorded database login.
  Run `plan.py build` and `plan.py check` on the trusted preparation host before installation.
  Keep maintenance credentials off the serving host. Never stage customer
  files in S3. Use [request IDs](../../docs/logging.md) for diagnostics.

- Start with [external PostgreSQL](README.md#external-postgresql). Use
  `POOL_EXTERNAL_POSTGRES=true`, a credential-free `DATABASE_URL` with
  no parameters, `POOL_DATABASE_USER`, the provider's `POOL_DATABASE_CA_FILE`
  and one of `POOL_DATABASE_PASSWORD_FILE` or injected `POOL_DATABASE_PASSWORD`.
  Preserve certificate and hostname verification. Reserve the
  [local configuration](README.md#alternative-for-local-postgresql) for loopback.
- Use `./bin/compute-server migrate --check` before an upgrade. A nonzero
  result needs review. [Migration guide](../../docs/operations.md#check-the-active-schema)
- Review [features](FEATURES.md), [setup](README.md#install) and
  [verification](README.md#verify-and-sign-in). Use the currently selected
  pool, workload publisher, private address, trusted CA and state directory.
  Confirm identity before changing anything. Do not initialize a new identity
  or empty database to resolve an error.
- Prefer scoped client credentials for job inspection. Use the installed
  client on the authorized peer to submit inputs and receive outputs.
  Never copy customer data or private keys into the release directory.
- Use `./bin/compute-server --help` for available commands. Protect
  database access. External mode requires a current schema. Run migrations
  explicitly with the supplied non-superuser owner. For an existing
  [separate runtime login](../../docs/operations.md#separate-runtime-login),
  only the owner runs `migrate --grant-runtime`. Return to `pool_runtime`
  for service operations. Local commands may apply pending migrations.
  Use the [read-only reconciliation check](../../docs/billing.md#reconcile-contribution-credits)
  against an initialized database for credit diagnostics.

Use public management IDs to [revoke one credential](../../docs/console.md#revoke-one-credential). Never request a customer token.

Use [operator history](../../docs/console.md#identify-a-server-cli-change)
to verify a CLI change before retrying it. A shared login identifies the service.

Use [database administration](../../docs/console.md#database-administration)
for redacted inspection. Never write database rows to bypass a protected
workflow. Preserve the last administrator. The operator must explicitly
specify `--admin` to reset an administrator password.

## Credentials and safety

Issue credentials only for an authorized account and purpose. For monitoring
use `token --scope consumer-read`. The `consumer` scope permits job changes.
Both last one hour. CLI, console and OIDC issuance share eight active
consumer tokens per account. Customers can revoke individual tokens in
**Settings → Active client tokens**. The administrator action revokes all
consumer tokens on the account. Check the scope before proceeding. Use [Browser sessions](../../docs/console.md#browser-sessions) for
selective browser sign-out. Keep the original credential separate.

Keep secrets out of logs, screenshots and chat.

Keep the listener private. Respect local provider restrictions, approved
runtime profiles, capacity limits, leases and receipt checks. A signed
report identifies the signer and does not establish hardware integrity.
Never issue manual credits or edit ledger balances. Stop on reconciliation
errors and preserve records for review.

Before upgrades follow [backup and recovery](README.md#upgrade-and-recover).
Report the commands checked, outcomes and any missing runtime verification.
Follow [security reporting](../../SECURITY.md) for suspected incidents.

After verifying the archive signature, compare `sha256sum bin/*` with
the application hashes in `SBOM.cdx.json`. The crate list covers all
programs in this archive, including build dependencies. Check `notices/`
for Rust library licenses and the musl copyright on musl builds.
