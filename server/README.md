# CoreKarma Hub

*Give compute. Get compute.*

CoreKarma Hub is the Linux server for a private compute pool. It coordinates
approved jobs and uses PostgreSQL for accounts, schedules, usage and signed
transfer records. The coordinator stores bounded job inputs in PostgreSQL.
Peers transfer encrypted results directly. See the
[source security audit](docs/source-security-audit.md) for deployment limits.

[Network and workload protections](docs/architecture.md#protect-provider-machines-and-result-recipients)

## Why I’m building CoreKarma

I want to put spare CPU and GPU capacity to work without sending the files to
an outside service. A pool operator should be able to see who submitted a job,
where it ran, what resources it used, and whether the recipient verified the
result. Machine owners should decide what they share and when.

The goal is to connect the machines you already have, run approved work from
one place, and verify the results and any charges. The verified execution
path uses Linux gVisor for CPU jobs. Every production job requires a contribution-credit reservation. The [NVIDIA path](docs/compute-tests.md#gpu-checks)
is opt-in. A private Ubuntu test verified RTX 4070 Ti vector execution and
encrypted peer pickup. The [two-card test](docs/compute-tests.md#check-two-gpus-on-one-provider)
awaits live verification. GPU activity billing and cash dispatch stay disabled.

I want these rules to be inspectable and the pool to be practical to run on
your own network. If you try it, tell us where setup was confusing, which
workload you wanted to run, or what you could not verify from the job record.

## Start here

| I want to | Start with | Success looks like |
|---|---|---|
| Run privately on AWS | [EC2 and RDS setup](deploy/aws/README.md) | Verified TLS, restricted login, secrets and trust files staged at startup |
| Connect my PostgreSQL service | [Native Linux](deploy/native/README.md) or [server-only Docker](docs/external-postgres.md) | Use a private writer. The verified Docker kit includes the Compose file and database instructions. |
| Try a complete CPU run | [Disposable Linux demo](#try-the-complete-demo) | Collect a verified peer result |
| Host a private pool from an operator release | [Signed Docker kit](docs/container-bundle.md#install-a-verified-archive) | HTTPS and PostgreSQL pass readiness |
| Build this checkout | [Docker Compose on Linux](#docker-compose-on-linux) | Sign in and open **Customers** |
| Develop or automate a change | [Contributor guide](CONTRIBUTING.md) and [coding agent instructions](AGENTS.md) | The relevant tests pass against disposable data |

A fresh coordinator has no workloads or providers. After installation,
[connect a client and qualify a machine](#connect-the-first-machine).
Review [release status](#development-release) before deploying a new build.

[Operator commands and scopes](docs/commands.md) · [Features](#features) · [Feature checklist](FEATURES.md) · [Console guide](docs/console.md) · [Authentication and access limits](docs/authentication.md) · [Verification and limits](docs/verification.md)

**Installing offline on Linux?** Get `install-server.pyz` and the unopened
server archive. [Check the installer checksum and unpack the kit](docs/container-bundle.md#2-verify-and-extract)
before choosing a private address. A trusted checkout also supports
`verify-release.sh --install-server`. Release operators can
[prepare the two files](docs/container-bundle.md#prepare-the-two-file-installer)
after signing a tested build. Before an upgrade, run
[`python3 start-container.py --check-images`](docs/container-bundle.md#check-the-images-before-downtime)
from the new verified kit to test both images while the current pool stays online.

**Using an extracted kit?** Open **Operator commands** in `INSTALL.md`
for the offline Docker server or in `docs/operations.md` for the Linux
starter and native server. Check the token scope and lifetime before
issuing access.

## How contribution credits work

Every job requires contribution credits. To enable job execution, set
`POOL_ENABLE_CONTRIBUTION_CREDITS=true` on the coordinator, restart it and
[configure pool membership and local offers](docs/billing.md#enable-contribution-credits).
See the [measured two-job example and tour screenshots](docs/verification.md#registration-credits-and-onboarding).

A credit-enabled pool awards **10 contribution credits once per account**
on the first eligible offer from a verified, approved machine. The provider
must check in during sharing hours and allow another active pool member to
use an approved workload for credits. Both CPU-only and GPU-equipped hosts
can qualify through a supported CPU offer. GPU-only offers cannot qualify
for the registration award.

Signup, self-only offers, extra devices, re-enrollment and idle time earn
nothing. The same host cannot earn the award for a second account. Existing
operator-funded accounts keep their balances and receive no second award.
Platform administrators can issue [audited credit grants](docs/billing.md#administrator-grants).
Further provider earnings require verified
credit-funded work accepted by another account.

Before a paid CPU attempt, the coordinator reserves the maximum cost within
the wallet, job and UTC spending limits. Acceptance moves the measured charge
from payer to provider and releases the unused reservation. Self-owned work
costs zero and earns zero.

New CPU credit jobs use `cpu-v3`. A completed job has a one-credit minimum,
split among its tasks. Each accepted task pays the higher of its share and
measured CPU cost. A separate [fixed GPU offer](docs/billing.md#opt-in-to-verified-gpu-results)
charges one credit for a completed vector job. Each provider must opt in.
Failed and uncollected tasks pay nothing.

For historical `cpu-v2` jobs, multiply measured aggregate CPU microseconds by the frozen rate
in microcredits per CPU-second, add the carried fraction, then divide by
1,000,000. The whole units settle. The remainder carries to the next accepted
job for the same payer, provider, and asset. Users can inspect their statement
and operators can run `compute-server reconcile-credits` against PostgreSQL.
Open **Usage & billing → How your credit balance adds up** to compare
the starting balance and lifetime earnings with settled spending. Subtract
current reservations from the total to get available credits. One credit
equals 1,000,000 microcredits. Contribution credits have no cash withdrawal path.
[Charging and reconciliation](docs/billing.md)

## Who can contribute

- **Code, testing, and documentation.** Try the Linux setup, check a schedule
  edge case, or help make the fleet view clearer. You can start without a GPU
  or payment credentials. [Contributor guide](CONTRIBUTING.md)
- **Compute.** Machine owners or authorized operators can enroll with a token
  from the pool administrator. A qualified CPU-only Linux machine is enough.
  Each owner sets their local resource limits and sharing hours.

## Features

- **Pool monitoring.** A dedicated `metrics` token lets a private monitor
  track queue age, policy denials, pending stops, results awaiting pickup
  and payment review. [Metric definitions and setup](docs/operations.md#private-monitoring)
- **Database access.** Both the local Docker kit and the [Linux starter](STARTER.md)
  use a short-lived owner connection to prepare bundled PostgreSQL. HTTPS
  runs with restricted grants. The [external PostgreSQL setup](docs/external-postgres.md)
  also requires the restricted login for the serving container. Startup
  rejects a standby or a read-only database session.
- **AWS deployment.** Use a private RDS writer, Secrets Manager, two
  versioned S3 trust files and encrypted EBS for the pool identity.
  [Generate and check separate IAM policies offline](deploy/aws/README.md#prepare-both-roles-offline).
  [Suspend or recover an account](deploy/aws/README.md#suspend-and-recover-an-account) ·
  [Deployment and rotation](deploy/aws/README.md) · [Trace a request](docs/logging.md)

- **Console and access.** Customers track their own jobs, schedules, balances,
  outputs, and machines. In **Settings**, customers who sign in with a
  password can issue a job or read-only token, check when it expires and
  [revoke one client token](docs/authentication.md#revoke-one-client-token).
  After a password sign-in, open **Browser sessions** to
  [end a different sign-in](docs/authentication.md#close-another-browser-session).
  A client token keeps working until it expires or you revoke it.

  [Database administration](docs/console.md#database-administration) at
  `/admin` requires administrator password sign-in. Browse redacted PostgreSQL
  records, manage customer pool memberships and admission limits, revoke a
  specific browser session or client token, and review the reason for each change.
  [Table history](docs/console.md#identify-a-server-cli-change) also identifies
  server CLI changes by PostgreSQL login and marks repeated actions.
  Platform administrators open **Customers** first and
  use **Fleet** to distinguish registered, online, busy, restricted, and
  eligible capacity. Invitations, suspension, quotas, API credentials, and
  audit history use server-enforced account scopes. For suspected credential
  theft, [suspend and revoke customer access](docs/authentication.md#suspected-credential-loss)
  in one transaction. Run a separate private
  deployment for each organization that needs its own pool.
  [Console and account setup](docs/console.md) · [Use cases](docs/use-cases.md)
- **Job progress.** Search your jobs by label, workload or ID. Check up to
  200 job IDs in one progress request. Live history and batch progress show
  the same task stages, next start deadline and count of results ready for
  pickup. [PostgreSQL test results](docs/verification.md#job-history-and-batch-progress)
- **Approved workloads and scheduling.** The verified CPU catalog covers text
  statistics and WAV-to-FLAC. Submissions can run now, at a future instant, or
  on a recurring IANA-timezone schedule. A job definition supports up to
  10,000 task entries. A batch can submit up to 200 independent requests with
  stable IDs for replay. Account batch history shows accepted requests,
  coordinator rejections with their reasons, and requests still awaiting
  confirmation. Retry unconfirmed entries with the original IDs and definitions.
  Rejected, conflicting, and withdrawn entries need a fresh ID for new work.
  A scheduled time makes work eligible. Capacity and spending limits still
  apply at dispatch. Pausing a
  schedule stops future occurrences. Use job cancellation for an active run.
  [Schedules and interfaces](docs/interface-rollout.md) ·
  [Test ten jobs through MCP](docs/compute-tests.md#verify-the-installed-docker-mcp-connection) ·
  [Resume an interrupted check](docs/compute-tests.md#recover-an-interrupted-check)
- **Database upgrades.** Compare PostgreSQL history with the migrations in
  the installed binary. Check a candidate release before maintenance or
  apply pending versions without opening a listener.

  [Upgrade checks](#postgresql-migrations)

- **Dispatch and recovery.** PostgreSQL locks candidates transactionally,
  reserves capacity and budget, and issues signed, fenced attempts. Dispatch
  reads the selected task and shared job limits even when a job has a large
  array. Silent workers get a configurable 120–300 seconds to reconnect,
  bounded by the attempt deadline. A verified stop lets the next recovery pass
  requeue eligible work sooner.
  [Recovery](docs/recovery.md)
- **Peer delivery.** PostgreSQL stores hashes, signed receipts, and usage
  evidence. The peers hold the files. An available result starts with a
  24-hour pickup window. Authorized pickup requests can extend it to the
  three-day ceiling measured from the provider’s original encrypted storage
  time. Providers batch up to 32 retention checks per authenticated request.
  To collect from the web console, download a job reference and open it on the
  installed client with the correct account and recipient key.
  [Operations](docs/operations.md) · [Verification and tracing](docs/verification-and-tracing.md)
- **Contribution credits.** One verified sharing award of 10 credits per
  account. Subsequent earnings come from accepted credit-funded work for
  other accounts. The operator can reconcile holds, charges and balances
  against PostgreSQL. [Calculation and audit](#how-contribution-credits-work)
- **Usage and billing.** Measured aggregate CPU time is distinct from elapsed
  time. Receipt checks account for fractional CPU limits.
  GPU quotes distinguish CUDA compute, per-device VRAM, and the selected
  meter. Estimated GPU activity, allocated time, and telemetry coverage are
  separate measurements. Contribution credits, purchased compute, and cash
  payable have separate ledger balances. Contribution-credit jobs need no
  payment credentials. Stripe test-mode flows require explicit configuration.
  [Billing and metering](docs/billing.md)

The client is a separate repository. Keep both on compatible releases. The
current wire protocol is 4. Providers require an enrolled certificate and an
operator-pinned supervisor public key. Updated providers automatically renew
their seven-day certificates while running. Check [renewal and recovery](docs/authentication.md#provider-renewal)
when monitoring a machine. See [Architecture and trust boundaries](docs/architecture.md)
for the limits of software-based verification on a provider-controlled host.

## Find your workflow

- **Run and collect work.** Use **New job** in the server console or the
  installed client. For a batch, use **Job batches** and keep the request IDs.
  For scheduled work, open **Schedules** and preview the timezone before saving.
  The installed client's **Try ten CPU jobs** walkthrough covers upload,
  tracking, and pickup. [Customer use cases](docs/use-cases.md#customer)
- **Add or audit machines.** Issue a separate enrollment token for every
  physical provider. In **Administration → Fleet**, compare reported hardware,
  local offers, current eligibility, and the last contact. Resource selection,
  worker slots, and emergency stop stay with the local owner.
  [Provider capacity and approval](docs/provider-capacity.md)
- **Manage accounts.** Start in **Administration → Customers** for account
  access, quotas, history, and audit. Private deployments are account-scoped.
  [Customer sign-in and administrator setup](docs/console.md)
- **Automate from an agent.** Start the installed CLI's MCP server over local
  stdio with a monitoring credential and `--read-only`. Use a separate scoped
  credential for writes or acknowledging result delivery.
  See **Connect a local MCP host** in the client checkout’s `docs/mcp.md`.
  [MCP verification](docs/compute-tests.md)

## Try the complete demo

Clone matching revisions side by side as `server/` and `client/`. Use a
**fresh disposable systemd Linux VM** with Docker Engine, cgroup v2 using
the cgroupfs driver, AppArmor, seccomp, curl and Python 3.11 or newer.
Check the root user's Docker endpoint first. The build, database,
registry and CPU probes must use the supervisor's local engine at
`unix:///var/run/docker.sock` or an alias of that socket.

```sh
cd server
sudo docker context inspect --format '{{.Endpoints.docker.Host}}'
sudo env COMPUTE_POOL_DISPOSABLE=yes sh scripts/demo-linux.sh
```

The script installs a checksum-verified runsc bundle, builds both Rust workspaces, creates a loopback-only image registry and PostgreSQL instance, runs sandbox canaries, and enrolls an unprivileged agent. A temporary fixture administrator approves the machine's signed capacity through the normal console endpoint. The demo runs a line-count job, converts the bundled WAV to FLAC, and exercises a recurring Vancouver schedule. This disposable fixture uses a test-only tariff and retrieves results through
the peer channel. For normal installations, follow the
[contribution-credit walkthrough](docs/billing.md#enable-contribution-credits). The verified media result is `/var/lib/compute-pool-p2p-demo/tone.flac`. The same directory contains the media quote, signed trace and acceptance record. See [provider capacity](docs/provider-capacity.md) for the operator workflow. Destroy the disposable VM after use.

## Start the control plane separately

### External PostgreSQL

Use [the AWS guide](deploy/aws/README.md) for private EC2 and RDS.
Before upgrading an external installation, check the
[`pool_runtime` privileges](docs/operations.md#separate-runtime-login).
The native Linux server archive includes `deploy/aws` with the launcher,
systemd units, configuration examples and offline tests. Verify the archive,
extract it and open `deploy/aws/README.md` before installing. The
[offline systemd rehearsal](docs/release-readiness.md#test-the-installed-aws-launcher)
checks the packaged service, crash recovery and log permissions in a
disposable Linux VM.

For other installations, choose the [native binary](deploy/native/README.md)
or [server-only container](docs/external-postgres.md). Supply the database
URL, username, CA bundle and one password source. Set
`POOL_EXTERNAL_POSTGRES=true`. Apply migrations explicitly before starting
the server. No database superuser is required. For a direct launch,
remove `PGOPTIONS`, `PGSSLCERT` and `PGSSLKEY` from the service environment.
See [connection settings](docs/operations.md#external-postgresql).

### Docker Compose on Linux

For a source build with bundled PostgreSQL, follow the
[Linux setup guide](docs/source-install.md#docker-compose-on-linux).
It covers the local Docker context, private hostname, publisher key,
first startup and administrator sign-in. Keep the same project name on upgrades.
For offline installation use the [signed Docker kit](docs/container-bundle.md).

### Native coordinator with Docker PostgreSQL

For development, [run the native starter](docs/source-install.md#native-coordinator-with-docker-postgresql)
in a clean Linux checkout with Rust 1.95.0, Docker Compose and Python 3.11+.
The starter uses a local PostgreSQL container.

### PostgreSQL migrations

The coordinator embeds versioned SQL using **SQLx**. External deployments
apply changes explicitly. The local Docker kit runs a short-lived
`migrate` service. Its long-running server uses a separate restricted
login. The native starter runs the same migration and role checks for
bundled PostgreSQL before starting the HTTPS server.

With the target database configured, run `compute-server migrate --check`
from the candidate release. It reads migration history and exits successfully
only on an exact match. If versions are pending, drain work, stop the old
coordinators and back up PostgreSQL and the matching server state. Run
`compute-server migrate` to upgrade separately, then repeat the check.
Investigate any history error before proceeding.

[Docker and native commands](docs/operations.md#check-the-active-schema) ·
[Add a migration](CONTRIBUTING.md#add-a-migration)

## Connect the first machine

Run the client’s provider setup checks on Linux before issuing credentials.
For a Mac or Windows host, prepare a dedicated Linux guest first. Keep
experimental machines out of production until runtime and transfer checks pass.

1. From **Customers**, invite a customer and a separate provider account.
   Admit both to the same pool. In the installed client, use the printed
   HTTPS URL, verified public CA, and customer's scoped submission credential.
   [Account access](docs/console.md#passwords-and-signup)
2. Open the provider account in **Customers → Enroll a provider → Generate enrollment
   token**. The token is single-use and expires in ten minutes. Follow
   `PROVIDER-DOCKER.md` in the client checkout for each Linux machine.
   [Pin its supervisor key through Docker](docs/container-bundle.md#connect-a-provider)
   and review its signed report in **Administration → Fleet**. Owners choose
   local limits and sharing hours. [Capacity checks](docs/provider-capacity.md)
3. [Publish a reviewed CPU workload](docs/console.md#workload-catalog) and allow it in the provider policy.
   Configure `POOL_ALLOWED_PRIVATE_PEERS` and peer trust on the participating
   clients before transferring files. [Trust settings](docs/operations.md#upgrade-consumer-and-provider-trust-settings)
4. [Enable contribution credits](docs/billing.md#enable-contribution-credits).
   Fund the customer, confirm the other account's provider is eligible, and
   submit a credit-funded job. Open **Jobs**, collect the encrypted result
   in the installed client, and inspect the signed receipt.


## Operate the pool

- `GET /v1/capacity` includes totals for all reports visible to the current
  account. Pagination applies to provider rows. A machine can report health
  while [sharing hours](docs/provider-capacity.md#when-a-machine-can-take-work)
  prevent new assignments. The pool reports profile
  qualification through `GET /v1/dispatch-profiles`. An NVIDIA profile indicates
  operator permission. An actual assignment also needs a qualified device,
  a matching owner, local policy and fresh capacity approval.
- The customer overview counts jobs across the account. Select **Needs attention**,
  **Ready to collect**, or **Assigned or running** to open the matching job list.
  The read-scoped `GET /v1/jobs/overview` includes counts and at most six job
  previews per section. Use `GET /v1/jobs/history?status=attention` (or
  `status=ready` or `status=running`) for the paginated lists.
- `GET /v1/jobs/{job}` returns the first 100 tasks in shard order with attempt history and usage receipts. Continue with `?after=<next_after>` until `next_after` is null. A cursor from a different job receives `404`.
- `GET /v1/jobs` and `GET /v1/usage` return up to 100 records per page. Pass the last record's `job` or `attempt` UUID as `?after=<uuid>` on the corresponding endpoint. Only records visible to the current account can serve as cursors. Refresh the first page to check for newly recorded usage.
- `POOL_RECOVERY_SECONDS=180` sets the reconnect grace. Values from 120 to 300 are accepted. PostgreSQL fences an expired attempt and queues the same task for another eligible node. [Recovery semantics](docs/recovery.md)
- `POOL_ENABLE_CONTRIBUTION_CREDITS=true` enables credit-funded CPU dispatch in a trusted private pool. The default is `false`. [Credit setup and charging](docs/billing.md#enable-contribution-credits)
- `compute-server revoke-node NODE_UUID` disables the node. Catalog revocation blocks new launches, including launches from existing schedules.
- `compute-server map-oidc ACCOUNT ISSUER SUBJECT` explicitly maps an identity.
  Set `POOL_OIDC_ISSUER` and `POOL_OIDC_AUDIENCE` in the coordinator process
  to enable access-token exchange. The default Compose file does not forward
  these variables. Use RS256 access JWTs with the pool audience and scope
  `compute.consumer`. Unknown subjects receive no local privileges.
- [`GET /ready`](docs/operations.md#monitor-the-coordinator) checks PostgreSQL
  writer status and recent scheduler progress. The PostgreSQL `outbox` records
  durable operational events. Administer database access separately from user access.

## Change the software

Sign-in, account entry, administrator invitations, searchable Jobs history, and the job builder's workload inputs and spending limits use React with strict TypeScript. The spending controls show the payment asset, maximum rate per CPU-second and cap for all attempts in a run. Resource and pool selection, scheduling, review and submission still use JavaScript. Rust enforces authorization and spending limits. [Frontend architecture](docs/frontend-stack.md) · [Spending controls](evidence/README.md)

Vite builds one module that Rust embeds in the server binary. Native radio buttons provide keyboard navigation between sign-in methods.

The console source lives in `server-ui/`. Follow that repository's README to
build and export a snapshot. This checkout contains the files embedded by Rust
and the dependency lockfile for release verification.

| Change | Start here |
|---|---|
| API endpoint or permissions | `crates/compute-server/src/api.rs` |
| A claim, schedule, queue deadline or retry | `db.rs` and the migrations |
| A credit hold or settlement rule | `billing.rs` |
| Peer grants and consumer delivery receipts | `peers.rs` |
| Shared job or policy types | Edit the client protocol crate, then run `sh scripts/sync-protocol.sh ../client` |

The server builds independently with a vendored snapshot of the shared Rust protocol. One application owns scheduling, authorization, and settlement. [Architecture and threat model](docs/architecture.md) · [Operations](docs/operations.md)

## Test

See [CPU, GPU, and MCP tests](docs/compute-tests.md) for the live ten-job
workflow, the standalone NVIDIA hardware smoke test, and the metering checks.
The [verification log](docs/verification.md) records what ran against real
services and what used fixtures.

```sh
python3 scripts/check_migrations.py
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
DATABASE_URL='postgresql://USER:PASSWORD@127.0.0.1:5432/DISPOSABLE_DB' \
  cargo test --locked -p compute-server --lib --test migrations --test recovery -- --ignored
```

Use a disposable PostgreSQL instance for the last command. It tests the
coordinator, the migration CLI and recovery after a lost lease. The tests
create schemas and deliberately alter migration records in a test schema.
Never point them at a running pool.

The [small CPU test](docs/compute-tests.md#check-a-small-cpu-allocation)
checks each dispatch against the job you submitted. Its receipt separates
millicores requested, CPU time used and elapsed time.
[Linux VM measurements](docs/verification.md#small-cpu-jobs-and-result-recovery)

A ten-job batch run used real HTTPS, PostgreSQL and MCP stdio to verify committed receipt
replay and account isolation. Ten jobs ran in gVisor and returned verified QUIC
outputs. Headless Firefox checked the batch states in both interfaces with
synthetic fixtures. The real HTTPS payment webhook passed authentication and
replay checks against PostgreSQL with synthetic events. Physical GPU workloads
through CoreKarma and a complete Stripe test-account flow still need
verification. [Batch evidence](docs/verification.md#batch-rejection-and-replay)
· [Webhook evidence](docs/verification.md#stripe-webhook-over-https)

Apache-2.0. See [security reporting](SECURITY.md) and [contributing](CONTRIBUTING.md).

## Build releases

- [Build the native Linux archive](docs/source-install.md#build-a-native-linux-release).
- [Package and test the offline Docker kit](docs/source-install.md#package-an-offline-docker-release).
- [Review platform, security and recovery checks](docs/release-readiness.md).

## Development release

Current work is qualified for development on a private LAN. Complete the
[release gates](docs/release-readiness.md) before distributing a supported
build. Existing development archives may predate current source fixes.

To check a signed Docker kit against this checkout on macOS or Linux, run
`sh scripts/check-container.sh --check-only PUBLIC_KEY DIRECTORY ARCHIVE_NAME`.
Use the trusted release public key, the directory with the signed checksums
and the archive filename. This runs offline without Docker. For runtime
testing, use [the matching Linux VM](docs/release-readiness.md#check-a-signed-server-kit).

Verify and stage a packaged build using an independently trusted key and the
expected release filename. Extract the staged copy. Build from source for the
current checkout's changes. [Offline install instructions](docs/container-bundle.md#install-a-verified-archive)
[Release identification](evidence/README.md) · [Dependency audit](evidence/dependency-audit.md)

For both Linux release targets, run `sh scripts/check-dependencies.sh` from
the source checkout with Cargo Deny 0.22.2. On Linux x86_64, add
`--download-linux-x86_64` to fetch and verify the pinned tool.

For an interrupted test purchase, use `compute-cli payment-status order ORDER_UUID`. For a refund or provider transfer, use `compute-cli payment-status operation OPERATION_UUID`. The lookup is scoped to the account that submitted the request. [Payment recovery](docs/billing.md) · [PostgreSQL upgrade notes](docs/operations.md)

Operators can run `compute-server audit-payment-ledger` to check test USD
balances, reservations, and journal entries against their source records.
[Payment ledger audit](docs/billing.md#audit-the-test-payment-ledger)

Consumers must configure the peers allowed to receive plaintext inputs with `compute-cli peer-trust`. See the client quickstart before upgrading a consumer that used coordinator-selected providers.


After upgrading the server and Linux provider, review the machine's detected capacity in
**Administration → Fleet** before sharing. See [Provider capacity verification](docs/provider-capacity.md).
