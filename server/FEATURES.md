# CoreKarma Hub features

[Operator commands and scopes](docs/commands.md)

Use this list to find a workflow, its limits and the checks to run after a
change. The [README](README.md#features) covers installation and first use.

## Deploy and operate

| Workflow | Available in this checkout | Guide |
|---|---|---|
| Pre-upgrade image check | Test both non-root entrypoints on the chosen Docker engine while the previous pool stays online. Bundled startup repeats this check before credential setup and migrations. | [Check images](docs/container-bundle.md#check-the-images-before-downtime) |
| Docker release checks | Compare signed Linux server kits with the checkout on macOS or Linux, including the build fingerprint, PostgreSQL pin, image metadata, launchers and guides. | [Offline and runtime tests](docs/release-readiness.md#check-a-signed-server-kit) |
| Offline operator reference | Open `INSTALL.md` for Docker or `docs/operations.md` for the native and starter kits. Check the verification column after each change. | [Commands and token scopes](docs/commands.md) |
| Native Linux releases | Compiler records, per-program SHA-256, embedded UI check, Rust and musl notices | [Build and verify](deploy/notices/README.md) |
| Linux starter | Bundled PostgreSQL migrations run before HTTPS. The server and routine operator commands use restricted database access. | [Install and recover](STARTER.md#install) |
| Private AWS deployment | Native archive includes the EC2 service, external RDS writer, Secrets Manager, pinned S3 trust files, offline IAM policy checks, audited account recovery, startup timings and optional CloudWatch forwarding | [AWS runbook](deploy/aws/README.md) |
| Existing PostgreSQL | Verified TLS, separate credentials, explicit migrations and writer checks. Use `--external-image-id` in a verified Docker kit. External Compose requires the restricted runtime login. | [Server-only Docker](docs/external-postgres.md) · [Native](deploy/native/README.md) |
| Database upgrades | Check embedded migration versions and checksums without writes. Apply pending versions during maintenance or at startup. | [Check the active schema](docs/operations.md#check-the-active-schema) |
| Offline installation | Use an independently verified two-file installer or a trusted checkout to unpack one signed Docker kit into a new private directory. Reject unexpected files, links, oversize data and mismatched release names before launch. | [Verify and extract](docs/container-bundle.md#2-verify-and-extract) |
| Operations | Start without pruning other Compose services, check readiness, create the first administrator and rehearse PostgreSQL and PKI recovery. | [Install](docs/container-bundle.md#install-a-verified-archive) · [Restore](docs/docker-rollback.md) |
| Troubleshooting | Generated request IDs, lifecycle events and bounded debug fields across the server and client | [Trace a request](docs/logging.md) |
| Private monitoring | Prometheus text with separate recovery, unconfirmed stop, delivery, dispatch denial and reconciliation signals. The coordinator limits parallel queries and reports unavailable samples. | [Monitoring](docs/operations.md#private-monitoring) |

## Manage access and trust

| Workflow | Available in this checkout | Guide |
|---|---|---|
| Accounts | Customer and administrator sign-in, invitations, scoped credentials, customer token inventory and selective revocation, temporary suspension, [incident response](docs/authentication.md#suspected-credential-loss) and audit history | [Access](docs/console.md) · [Authentication](docs/authentication.md) |
| Browser sessions | Password-authenticated customers and administrators can inspect their own sign-ins and close another session by public ID. | [Session controls](docs/authentication.md#close-another-browser-session) |
| Database administration | Dedicated administrator login, 51 redacted tables, audited customer pool and quota changes, selective credential revocation and last-administrator protection | [Tables](docs/console.md#database-administration) · [Revoke one credential](docs/console.md#revoke-one-credential) |
| Operator history | CLI account, password, pool, token, OIDC and machine changes share the transaction with their audit record. Table history shows the database login and distinguishes retries. | [Review history](docs/console.md#identify-a-server-cli-change) |
| Machine credentials | Issue seven-day mutual TLS certificates and recover interrupted rotations. Updated continuous providers renew automatically. | [Provider renewal](docs/authentication.md#provider-renewal) |
| Fleet | Enroll or revoke machines, approve signed reports and inspect online, busy and eligible capacity. Local owner permissions still apply. | [Capacity](docs/provider-capacity.md) |

## Run jobs and verify delivery

The coordinator [checks sharing hours](docs/provider-capacity.md#when-a-machine-can-take-work)
before scanning the queue. A closed provider still reports inventory and
health without rotating waiting jobs or receiving a first-offer award.
[Protocol tests and PostgreSQL checks](evidence/README.md)

| Workflow | Available in this checkout | Guide |
|---|---|---|
| Workload catalog | Verify the publisher signature and immutable version before publication. Revoke versions to block new launches. | [Catalog](docs/console.md#workload-catalog) |
| Jobs | Submit up to 200 independent requests in a batch or specify up to 10,000 tasks in a job. Recover unconfirmed submissions by request ID. | [Customer workflow](docs/use-cases.md#customer) |
| Task assignment | Skip locked tasks and respect retry deadlines and machine exclusions. The coordinator validates the selected task and the job limits before signing. | [Large array checks](docs/verification.md#claim-one-task-from-an-array) |
| Progress | Search job labels in your account. Poll 1 to 200 job IDs for live task stages, start deadlines and results ready to collect. | [Test and timings](docs/verification.md#job-history-and-batch-progress) |
| MCP verification | Check one to ten CPU jobs against their dispatches, verify peer results and reconcile charges. Compare allocated CPU, elapsed time and measured usage. Resume pickup with the original request journal. Native Windows testing is pending. | [Test a paired desktop](docs/compute-tests.md#verify-the-installed-docker-mcp-connection) |
| Schedules | Run now, at a future instant or on an IANA-timezone schedule. Pause future runs independently of active jobs. | [Scheduling](docs/console.md#customer-schedules) |
| Execution | Qualified Linux gVisor CPU jobs. Transactional capacity reservations, signed leases, fencing and bounded recovery protect retries. | [Recovery](docs/recovery.md) |
| Results | Peers retain files and transfer directly. The coordinator authorizes either LAN connection direction. PostgreSQL records hashes, transfer receipts, delivery and pickup expiry. | [Tracing](docs/verification-and-tracing.md) |
| Usage | Validate CPU receipts against the signed quota and scheduling period. Show aggregate CPU time separately from elapsed time. Export scoped statements and inspect settlement evidence. | [Statements](docs/billing.md#usage-statement-exports) |

Operators can [pin a supervisor key from the Docker host](docs/container-bundle.md#connect-a-provider)
and [restore the coordinator](docs/docker-rollback.md) using the previous
signed kit or retained source images.

## Payment and GPU limits

- **Test purchases and provider onboarding.** [Stripe test mode](docs/billing.md#stripe-test-mode)
  records orders and operations. Reconcile a lost reply with the saved
  order or operation ID. Never use a browser redirect as evidence of payment.
- **Payment ledger audit.** `compute-server audit-payment-ledger` checks test USD balances, open reservations, and posted movements without contacting Stripe. [Audit guide](docs/billing.md#audit-the-test-payment-ledger)
- **GPU estimates.** [Board-specific offers](docs/billing.md#board-specific-gpu-offers)
  account for compute units and memory. Review each device separately.
  Inventory, quotes and hardware checks do not enable GPU execution.

## Contribution credits

- **Required to run.** The Hub requires a positive credit reservation before
  staging, launching, or renewing work. Previously queued owner jobs cannot start.

- **Initial award.** A credit-enabled pool awards 10 credits once per account
  when a verified, approved machine first offers eligible work to another
  active pool member during sharing hours. CPU-only and GPU-equipped hosts
  need an approved CPU offer for this award. An
  already rewarded host cannot earn another account a bonus. Previously
  operator-funded accounts keep their balance and receive no additional
  award. Signup, extra devices, idle time and re-enrollment earn nothing.
- **Administrator grants.** A platform administrator can grant whole compute
  credits to an enabled customer with a reason recorded in the audit log.
- **Earnings.** After that award, earn credits only for verified credit-funded
  work accepted by another account. Self-owned work costs and earns zero.
  Credits have no cash withdrawal path.
- **Reservation.** The coordinator checks wallet, job and UTC period limits
  and reserves the maximum cost before each funded attempt.
- **Job minimum.** New `cpu-v3` jobs split one credit across tasks.
  Each accepted task pays at least its share. [Verified GPU results](docs/billing.md#opt-in-to-verified-gpu-results)
  use a separate opt-in tariff of one credit split across the job.
- **Settlement.** One credit equals 1,000,000 microcredits. For `cpu-v2`,
  divide `(measured_cpu_us × rate_microcredits_per_cpu_second + carry_in)`
  by 1,000,000. The whole quotient moves from payer to provider on
  acceptance. The remainder carries separately per payer, provider and
  asset. Release the unused reservation. Failed or uncollected attempts
  settle no compute charge.
- **Audit.** Open **Usage & billing** for the balance breakdown. Run
  `compute-server reconcile-credits` to cross-check the journal, wallets,
  holds, measured charges and saved fractions. [Billing and reconciliation](docs/billing.md)

Contribution credits are required for production dispatch. [NVIDIA jobs](docs/compute-tests.md#gpu-checks)
require an explicit node and GPU pair. The scheduler reserves individual UUIDs
and shared host resources for concurrent independent jobs. The single-card
RTX 4070 Ti vector test passed. Concurrent two-card verification is pending.
GPU activity billing and cash-funded dispatch remain disabled. A GPU inventory report or an initial sharing award does
not qualify a GPU for dispatch. [Verification limits](docs/verification.md)

Update this list, the README and relevant tests when a workflow changes.
