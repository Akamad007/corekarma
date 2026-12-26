# Hub operator commands

[Choose an installation](../README.md#start-here) · [Account access](authentication.md) ·
[Admin console](console.md) · [Recovery](recovery.md)

Use `compute-server COMMAND --help` on the Linux coordinator host for
arguments. Run maintenance commands with that installation's PostgreSQL
connection and role. Never put a password, bearer token or private key on
the command line. On [EC2](../deploy/aws/README.md), use the service's
approved credential loader. Keep the database on the private network.

## Start and maintain the pool

| Command | When to use it | How to verify |
|---|---|---|
| `init-pki` | Create the pool's initial trust material for the chosen TLS hostname. | Protect the keys and distribute the public CA through a trusted channel. Restore the original PKI when recovering a pool. |
| `renew-server-cert` | Issue a replacement server certificate with the existing CA and server key. | Check the hostname and validity, reload the service using the deployment procedure and test trusted HTTPS. |
| `migrate` | Inspect with `--check` before a release. Apply pending SQLx migrations with the maintenance login. External installations can use `--grant-runtime` for an existing runtime role. | Re-run [the read-only check](operations.md#check-the-active-schema). Resolve checksum differences before serving traffic. |
| `container-migrate` | Dedicated Docker setup step for the bundled database. Let the signed kit run it with its PKI. | Check the setup exit status before starting HTTPS. Use the external installation guide for an existing database. |
| `serve` | Start the coordinator with the intended PKI, trusted publisher and private bind address. | Use a PostgreSQL writer. Put `--require-runtime-role` before `serve` to require the restricted login. The default bind is loopback. Credit-funded CPU work requires operator opt-in. |
| `health-check` | Check the listener and PostgreSQL writer. Supply the CA and TLS hostname for HTTPS readiness on loopback. | HTTPS also checks scheduler progress. Run a bounded job and collect its output to verify the full peer path. |
| `reconcile-credits` | Compare wallets, holds, journals and rounding remainders without changing them. | Investigate mismatches by attempt using [billing reconciliation](billing.md#reconcile-contribution-credits). Never edit wallet totals. |
| `audit-payment-ledger` | Compare test USD wallets, reservations, and journals against purchases, refunds, transfers, and execution holds. | Investigate the local record IDs it reports. Use [the payment ledger audit](billing.md#audit-the-test-payment-ledger) before reconciling with Stripe. |

Before upgrades, rehearse [backup and restore](docker-rollback.md). Stop on
unexplained migration, trust or balance differences. The database contains
job and transfer records. Back up peer files and decryption keys separately.

## Accounts and scoped access

| Command | When to use it | How to verify |
|---|---|---|
| `account` | Create an account with an unused name. | Keep the returned UUID. Creating an account awards no credits. |
| `console-password` | Set a local password from an owner-only file or redirected stdin. Use `--admin` explicitly to grant or retain administration. Use `--demote` deliberately. | Check the intended role with a fresh sign-in. Prior password sessions expire. Client tokens and node identities have separate controls. |
| `account-access` | Disable or restore an account. Review jobs, schedules and owned machines first. | Check account state, active attempts and [remaining credentials](authentication.md#suspected-credential-loss). Reserve `--allow-adminless` for emergency recovery of the last administrator. |
| `pool-member` | Grant access to a named trust pool. With `--remove`, withdraw membership and request termination of affected exchange attempts. | Review membership, upcoming work and provider stop confirmations. Membership cannot expand local sharing policy. |
| `token` | Issue a scoped credential to a private output file. Choose the least privilege below. | Check the target account, scope and expiry. Use a fresh file per credential. Never paste it into a URL or ticket. |
| `map-oidc`, `unmap-oidc` | Bind a verified issuer and subject to an account or remove the mapping. | Check the exact identity pair. Removal revokes credentials and sessions tied to that mapping. Review other sign-in methods separately. |

### Token scopes

| CLI value | Lifetime at issuance | Use |
|---|---|---|
| `consumer-read` | 60 minutes | Monitor account jobs, schedules, capacity and usage. Cannot authorize pickup or submit work. |
| `consumer` | 60 minutes | Submit, manage and collect the account's jobs. Delivery may settle a charge. |
| `enroll` | 10 minutes, single use | Register one provider. Later requests use the machine certificate. |
| `catalog` | 30 minutes | Publish reviewed templates or revoke versions. The publisher's signing key stays separate. |
| `audit` | 30 minutes | Read the supported audit views. No administrator changes. |
| `metrics` | 24 hours | Scrape the protected metrics endpoint. Keep it in the monitoring service. |

For customer-issued tokens use [Client access](console.md#manage-client-access).
For the database browser use a password administrator session at `/admin`.
The browser exposes redacted records and specific audited actions.
Arbitrary inserts, deletes, password viewing and wallet editing are unavailable.

## Provider trust

| Command | When to use it | How to verify |
|---|---|---|
| `trust-supervisor` | Pin the independently verified supervisor public key for the enrolled node. | Compare the node ID and key with the operator at the provider. Check [capacity and approval](provider-capacity.md) before dispatch. |
| `revoke-node` | Retire a registration or contain a compromised machine identity. | Check Fleet, outstanding leases and delivery records. Revocation cannot prove that a remote process stopped or erase files on the host. |

## Follow a change through the system

1. For identity, membership or trust changes, open **Database → Table history**
   for the affected table. Match the entity, time and PostgreSQL login with
   the intended action. A shared login alone cannot identify an individual.
2. For a job, record the job, task and attempt IDs. Follow **Jobs → Peer
   transfers** to inspect the permit, receipt or outstanding pickup. Check
   the [evidence limits](verification-and-tracing.md) before relying on it.
3. For a charge, match the accepted attempt to the usage row and ledger
   entries. Check the asset and remaining hold. If a request failed, use
   the [request ID](logging.md) across client and server logs.

See the [role-by-role workflow list](use-cases.md) for browser actions,
local provider controls and features still awaiting qualification.
