# Native server features

The Linux server coordinates a private pool. The server stores metadata,
authorization, proof and accounting records in PostgreSQL. Participating
machines hold customer files.

| Area | Available in this package | Guide |
|---|---|---|
| Private EC2 | Systemd units, RDS logins from Secrets Manager, versioned S3 trust files, offline IAM policy checks, audited account recovery, optional CloudWatch forwarding and offline tests | [AWS setup](../../deploy/aws/README.md) |
| Diagnostics | Trace HTTP requests, attempts and peer receipts by ID | [Logs](../../docs/logging.md) |
| PostgreSQL | Existing private database, verified TLS hostname and CA, file or injected password, explicit owner migrations and optional separate runtime login | [External setup](README.md#external-postgresql) |
| Operator history | Identify CLI changes by PostgreSQL login and distinguish repeated requests. | [Review history](../../docs/console.md#identify-a-server-cli-change) |
| Access | HTTPS console, invitations, password login, scoped API tokens, customer inventory and selective revocation, OIDC token exchange, suspensions and audit records | [Console](../../docs/console.md#passwords-and-signup) |
| Fleet | Enrollment authorization, machine reports, administrator capacity review and eligibility checks | [Provider verification](../../docs/provider-capacity.md) |
| Administration | [Selective customer credential revocation](../../docs/console.md#revoke-one-credential), administrator-only sign-in, protected table views, audited customer pool membership and quota changes | [Database](../../docs/console.md#database-administration) |
| Browser sessions | Review your password and token sign-ins and close another active session by ID. Password sign-in required. | [Sessions](../../docs/console.md#browser-sessions) |
| Jobs | Approved CPU workloads, task arrays, batches, immediate and scheduled work, progress and per-attempt history | [Job monitoring](../../docs/console.md#customer-job-monitoring) |
| Schedules | Recurrence, occurrence history and guarded pause or resume actions | [Schedules](../../docs/console.md#customer-schedules) |
| Delivery | Signed transfer permissions, peer receipts, pickup deadlines and interruption diagnosis | [Peer transfers](../../docs/operations.md#diagnosing-an-interrupted-peer-transfer) |
| Accounting | Owner-only execution by default, opt-in contribution credits, reservation limits, measured CPU usage and reconciliation | [Credit billing](../../docs/billing.md#enable-contribution-credits) |
| Migrations | Verify embedded SQLx history without writes and apply pending migrations separately | [Upgrade checks](../../docs/operations.md#check-the-active-schema) |
| Operations | TLS readiness, metrics, account controls and certificate renewal | [Maintenance](README.md#upgrade-and-recover) |

## What requires another machine or service

- Bring a dedicated PostgreSQL database, the provider's CA and a trusted
  workload publisher public key. [Install the coordinator](README.md#install)
  with private managed PostgreSQL or use the
  [loopback alternative](README.md#alternative-for-local-postgresql).
- Install the client separately to host a provider, transfer inputs,
  collect results or connect MCP tools. The coordinator cannot recover
  files after all peers discard them. A host administrator can inspect or
  change work running on that host.
- Use an approved Linux CPU runtime. GPU inventory and pricing information
  do not enable GPU execution or billing. Cash dispatch remains disabled.
- In a credit-enabled pool, each account starts at zero. Offering verified,
  approved CPU capacity eligible to serve another member earns **10 credits
  once** per account and approved host. Signup, re-enrollment, self-owned
  jobs and idle time earn nothing. Further earnings require accepted
  credit-funded work for other accounts. Credits cannot be redeemed for cash.
