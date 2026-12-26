# Release notes

## Unreleased

- Updated the OIDC JWT verifier to jsonwebtoken 12.0.0. The coordinator
  continues to require RS256, the configured issuer and audience, and an
  issuer key authorized for verification.
- Attempt details and usage now show GPU allocation, estimated activity and
  measured or unknown intervals from the same recorded receipt as MCP.

- Migration 75 adds CLI changes to table history. Account creation honors
  pending invitations. A missing node fails revocation. Repeated revocations
  are distinguishable from the original change.
- `compute-server migrate --check` verifies migration history without writes.
  Run `compute-server migrate` to apply pending SQL without starting the API.
  Startup and operator writes reject gaps in the installed history.
- Migration 74 allows an administrator to revoke a specific customer session
  or client token from the table browser. The server checks eligibility and
  records the approved change in one transaction.
- Cargo detects added migrations. CI checks every version against the release
  manifest, including missing or unlisted files.
- The administrator password entry at `/admin` adds scoped table browsing,
  protected fields and audited membership and quota edits. Migrations 71
  through 73 protect the credit issuer, gate sessions and index history.
- Administrator password resets now require `--admin`. Use `--demote`
  explicitly to change roles. Normal suspension and demotion preserve at
  least one enabled administrator. [Emergency steps](docs/console.md#recover-administrator-access)

- **Browser sessions** lets customers and administrators review their own
  sign-ins and end another session. Use a password to open the list.
  Migration 70 assigns active sessions public IDs and preserves expiry.
  Revoking a browser session leaves the original token active.
- A credit-enabled private pool can issue one 10-credit award for an
  approved, available CPU offer. Migration 67 preserves previously funded
  accounts. The manual grant command has been removed.
- Fresh sign-ins open a role-specific tour. The customer checklist shows
  enrollment, peer input registration, funding and job progress.
- Due schedules advance in bounded pages, independently from work expiry.
  Readiness requires progress on both workers.
- The launcher can export the verified public CA with `--export-ca FILE`.

- Contribution-credit settlements lock both wallets in a consistent order.
  `compute-server reconcile-credits` checks journal transfers, wallet balances,
  reservations, CPU charges and carried fractions in one PostgreSQL snapshot.
  Account balances include grants, earnings and spending. Usage details show
  the credit fractions brought into and carried forward from each settlement.
- Docker startup explains known PostgreSQL and coordinator entrypoint
  permission errors and points operators to the project logs and engine settings.
- Updated Ed25519 and X25519 to Dalek 3.0.0 and Curve25519 to 5.1.0. Stored keys and signed envelopes keep their existing formats.
- Private pools can opt in to contribution-credit billing on approved gVisor CPU providers. New paid CPU drafts use the fractional-carry meter. Owner-only stays the default.
- The coordinator Docker image uses a static Linux executable in Scratch. Release packaging verifies the target architecture, the executable-bound SBOM and notices, and a 32 MiB expanded layer limit.
- The offline Linux Docker kit packages the coordinator and pinned PostgreSQL
  with verified image identities and the coordinator's SPDX evidence.
- Release signing uses a detached Ed25519 signature over the exact named
  artifacts. Installers can require the intended archive by basename.
- Docker upgrades reuse the existing PostgreSQL and coordinator state. Startup
  refuses a partial volume restore or missing bootstrap credentials.

Result transfers can record jointly signed ciphertext ranges for completed resumed sends. Admin transfer records show the cached and newly transferred byte counts where supported.

Result pickup now uses the provider's original encrypted-output storage time for the 72-hour cap. The attempt trace records the storage time when the provider supplies it.

Resetting a console password or changing its role revokes desktop tokens issued under the previous password and browser sessions created with those tokens.

The console supports password sign-in and optional regular-account signup. Operators can assign administrator access from the CLI. Administrators can page through pool records and regular password sessions can issue short-lived desktop tokens.

The coordinator assigns TLS handshakes and established HTTPS connections separate capacity. It reserves part of the established capacity for providers with pool-issued certificates and applies an open-connection limit per node across certificate rotations.

Public requests, authenticated provider requests and authenticated lease control have independent rate-limit capacity. Expiry cleanup is bounded per request. Lease lookup, heartbeat and termination confirmation use the lease-control quota. Both provider quotas follow the enrolled node across certificate rotation.

Provider authentication uses indexed certificate fingerprint lookups for current certificates and certificates in the rotation grace period. PostgreSQL checks the matching node and account state before authorizing the request.

Concurrent retries for an identical provider certificate rotation return the same issued certificate and record one rotation event. The coordinator locks the enrolled node before checking which certificate is authorized to rotate it.

The coordinator prunes expired provider certificate grace records in bounded batches. The latest rotation response and the audit trail remain available.

Provider enrollment and certificate rotation enforce a 64 KiB JSON body limit before decoding the request. Rotation rechecks certificate expiry against PostgreSQL after locking the node and before releasing a result.

The HTTPS listener uses HTTP/1.1 with a ten-second header deadline. A TLS connection that stalls while sending its request headers releases its slot when the deadline expires.

The coordinator retries TCP accept errors with Axum's TCP listener. Temporary socket errors no longer stop the coordinator.

Authorized result downloads extend the pickup window by 24 hours, up to three days from first availability. Pickup expiry records completed execution with an uncollected output, releases any unsettled hold and allows the provider to remove the ciphertext. Missing provider heartbeats leave finished attempts eligible for pickup through their recorded deadline. Execution interrupted before completion still follows lease recovery. Retrying an identical signed pickup request returns the original unexpired permit without creating a second grant or extending retention again.

Job history and usage statements support account-scoped continuation cursors. The API keeps its JSON array format and orders records with equal timestamps by UUID.

Job status returns up to 100 tasks with their usage receipts and attempt histories per page. Continuation cursors are valid only within the same authorized job.

Schedule history lists up to 100 metadata records per page with their job IDs. Retrieve a full immutable job definition from its individual occurrence endpoint.

Schedule creation, edits and resumption use the PostgreSQL clock. If the first occurrence passes during a write, the coordinator rolls back the change and its audit records. Retrying a successful creation returns the original preview. Resuming an already active schedule preserves its pending occurrence. One-time schedules use PostgreSQL's microsecond precision.

The scheduler rechecks the occurrence deadline after PostgreSQL finishes its admission writes. An elapsed deadline leaves an expired occurrence without a queued job. Backlog rejections do not consume overlap slots, and cron instants reached during a write remain due for the next scheduler tick.

Recording peer transfer evidence now requires a current consumer or node credential through the database write. An authorized late report remains in the audit history. Starting work and settling charges still require a timely transfer.

The recipient can retry an identical signed validation rejection. A different signed reason for the same transfer now receives an explicit error, and the original proof stays in the trace.

The web console rejects ambiguous request markers and repeated origin or host fields. It recognizes equivalent HTTPS host casing and the default port when checking the browser origin.

The coordinator checks file type, ownership, permissions and size on the open
descriptor when loading payment secrets and private signing keys. Stripe API
responses now have a streaming size limit. The server checks each returned
resource type, mode where supplied, and the identifier of each retrieved object.

The starter checks the local Docker endpoint before provisioning bundled PostgreSQL. A remote Docker context stops startup before Compose can access the database credentials. Operator-configured PostgreSQL connections continue to use DATABASE_URL.

Cash operation holds and submissions now serialize against incoming payment risk. Connect updates suspend transfer eligibility until the current account status has been checked. Migrations 0023 and 0024 refresh older account decisions and flag previously observed refund and dispute risk for review. See [upgrade instructions](docs/operations.md#upgrading-cash-authorization).

The coordinator rejects repeated Authorization and Idempotency-Key header fields when authorizing a submission. Concurrent retries of a recurring schedule return the same schedule ID and create one audit event.

The Linux starter publishes complete PostgreSQL credentials atomically, restores a missing settings file from the existing password, and validates file ownership, permissions and consistency before starting the database.

OIDC verification checks the issuer's published key purpose and algorithm, rejects ambiguous key IDs, enforces token validity times, and limits issuer document sizes and refresh frequency. New paid GPU submissions must price both reference compute capacity and installed VRAM.

## Docker installation and GPU board pricing

The Linux amd64 kit starts the coordinator and PostgreSQL without a Rust installation. The HTTPS console uses scoped, revocable sessions. Paid GPU job definitions now require a versioned board-specific price. CPU settlement and historical statements retain their original units.

## Transfer evidence and provider prices

PostgreSQL records sender-signed transfer admissions and rechecks provider cash eligibility before dispatch and launch. Coordinator migrations 0020 and 0021 apply on startup. The provider policy supports independent CPU and GPU minimum rates for each accepted asset.

## Unreleased, worker protocol 4

Wallet holds now use the post-lock UTC authorization time for daily and monthly spending caps. Dispatch, launch and first completion recheck their deadlines after audit writes and credential checks. Renewal also requires the previous lease to remain valid through the final check. These changes apply on coordinator restart without a database migration.

Payment retries preserve their original checkout, refund or transfer identity. Operators can review unresolved external operations and users can query their own orders with `compute-cli payment-status`. Concurrent health checks no longer suppress an otherwise eligible dispatch. Apply migrations 0018 and 0019 with older coordinators stopped. [Upgrade instructions](docs/operations.md)

Paid CPU jobs can request `cpu-v2`. It carries fractional charges between accepted jobs for each consumer, provider and asset. Providers select a single paid CPU tariff in local policy. Existing policies retain the original per-attempt rounding. Update the coordinator before the agent, supervisor and CLI. Use the matching CLI to verify signed settlement receipts.

The coordinator checks the presenting provider certificate and rotation overlap again before committing work, leases and peer grants. Enrollment, job changes and other scoped account transactions also check credential expiry after database lock waits. Updating the coordinator applies this change to protocol 4 agents.

Consumers can retrieve the original signed dispatch for their own attempt when validating the returned transformation.

Result acceptance checks the PostgreSQL clock after taking the task locks. A delayed first transfer report remains available in the audit trail. Only a timely first report can authorize execution or settlement. The CPU settlement path checks the receipt fence, resource tariff and reservation before moving value.

Cancellation receipts now require the enrolled supervisor's signature. Local runtime cleanup checks container ownership, and lease updates preserve the newest authenticated expiry across concurrent heartbeats. The Linux guard enforces expiry through the owned cgroup even during Docker outages. Consumer peers retry temporary coordinator failures at startup. Drain protocol 3 workers before upgrading the coordinator and provider together.

Operators can suspend either execution participant with `compute-server account-access`. Active attempts receive signed stop orders, and re-enabling an account preserves the old fence. Input registration and worker policy now require a valid native age recipient. Older malformed recipient bindings can be repaired by the tenant. Apply migration 0016 and upgrade both repositories to enforce these checks on both sides.

## 0.1.0 development snapshot

Introduces the private CPU execution path, versioned protocol, independent provider policy, real cgroup accounting, PostgreSQL recovery and credit holds. The server coordinates direct artifact transfers. Results are encrypted for the consumer in the workload and accepted after a scoped delivery receipt. CPU arrays and timezone-aware schedules are supported. Linux runtime qualification is recorded separately from protocol and database tests.

GPU execution, attested confidentiality, live payments and marketplace-scale performance await qualification. This snapshot is intended for private evaluation.
