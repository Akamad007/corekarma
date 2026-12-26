# Working with the installed client

- Start with [the installation guide](README.md#start-here) and
  [available programs](FEATURES.md). Run only the matching offline checks
  until authorized to connect. These checks do not establish sandbox,
  device or network readiness.
- Treat this as an installed release. Make code changes in a separate
  source checkout and reinstall from a verified build.
- Use the least privileged token for the request. Keep credentials, unlock
  codes, private keys and results out of shell arguments, logs and reports.
  Never broaden peer permissions or alter sharing limits without approval.
- Review destination, timing, task count, rates and cap before submitting.
  Reconcile unknown responses before retrying. Retrieving an output can
  acknowledge delivery. Preserve private state across restarts.
- When the CLI is included, use `export-results --help` for ordered job
  archives. Verify the size limit and settlement authorization before
  collecting. Reuse the same private directory after interruption. Keep
  the signed checkpoint so a verified receipt can be confirmed before
  the delivery deadline without another transfer.
- Follow [security reporting](SECURITY.md) for suspected compromise.

After verifying the archive signature, compare `sha256sum bin/*` with
the application hashes in `SBOM.cdx.json`. The crate list covers all
programs in this archive, including build dependencies. Check `notices/`
for Rust library licenses and the musl copyright on musl builds.
