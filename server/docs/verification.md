# Verification and release boundaries

## Offline kit with an existing PostgreSQL writer

On December 12, 2026, the current launcher imported portable images from
an earlier authenticated ARM64 test kit using Docker 29.2.1 in an isolated
Linux VM. On both classic and containerd image stores,
`--external-image-id` returned the same ID on a second run as on a cold
import. The two stores reported different valid IDs. Compose selected
only the coordinator, with the restricted login, read-only root filesystem
and a loopback port. No containers, volumes or pool state remained.

The Linux packaging suite passed 31 tests. The launcher suite passed 31
tests with a recording Docker CLI. The packaging tests use generated
fixtures. The image import checks used the current scripts alongside
older test images. Neither qualifies a new signed server build.
[Repeat on the release candidate](release-readiness.md#check-a-signed-server-kit)
and exercise the [external database steps](external-postgres.md) separately.

## PostgreSQL writer readiness

On December 12, 2026, the Linux ARM64 test VM ran PostgreSQL 16.16 with
a disposable primary and streaming standby. Both used verified TLS and
had all 76 migrations. The restricted login could inspect the schema on
both. The coordinator refused to serve on the standby or with a read-only
login on the primary. With both scheduler workers marked fresh, a test
changed a single pooled session from read-write to read-only and back.
The actual HTTP readiness route returned 200, 503 and 200 in order.

The [external Compose procedure](external-postgres.md) used a temporary
Docker engine and a separate PostgreSQL container. With the owner login,
the default service command refused startup. With the runtime login,
schema inspection, HTTPS readiness, account creation and credit
reconciliation passed. The HTTP request ID matched the server log and
the three test passwords were absent from that log.

The image used the current test-profile binary with GNU runtime libraries
and the server Dockerfile's runtime directives. A signed musl release,
managed RDS failover and live AWS access still need separate checks.
[Commands and fingerprints](../evidence/README.md)

## Small CPU jobs and result recovery

On December 12, 2026, a Linux ARM64 VM on an Apple silicon Mac ran
the coordinator, CLI and agent with PostgreSQL 16.16 and gVisor.
The test used two synthetic accounts on one isolated Docker network.
The desktop and provider used separate containers. The supervisor ran
in the Linux guest. The three Rust binaries were debug builds mounted
read-only over earlier test images. This run qualifies no release archive.

Two MCP submissions requested 1 millicore each for `line-stats/1`.
The checker compared each assignment with the original request and
verified both answers. A separate `compute-cli verify-trace` pass checked
the publisher, coordinator, supervisor and customer signatures.

| Job | Elapsed seconds | CPU-seconds | Reserved microcredits | Charged microcredits |
|---|---:|---:|---:|---:|
| First | 47.606084 | 0.049034 | 6,051 | 1,225 |
| Second | 46.769246 | 0.047999 | 6,051 | 1,200 |

The coordinator reserved each job's 240-second limit plus two seconds of
tolerance at 1/1,000 CPU and 25,001 microcredits per CPU-second, rounded
up. The measured total was 97,033 CPU microseconds. Multiplying by 25,001
and dividing by one million gave 2,425 whole microcredits and 0.922033
microcredit carried forward. Repeating both acknowledgements and restarting
the coordinator left the ledger balanced with no outstanding holds.
The desktop statement and CSV matched the database.

The same provider then ran two array tasks at 9 millicores each.
The live parent cgroups showed 1,000 µs per 1,000,000 µs for the MCP jobs
and 1,008 µs per 112,000 µs for the array tasks. The test forced the final
acceptance transaction to roll back after both transfers. With the provider
stopped and the transfer permits expired, the client confirmed the saved
result and exported the archive twice. Both archives matched byte for byte.
All four tasks settled once for a combined 4,906 microcredits. No new
transfer grants or charges appeared during recovery.

[Run measurements and binary hashes](../evidence/README.md) ·
[Run the small CPU check](compute-tests.md#check-a-small-cpu-allocation)

## Job history and batch progress

To check a source checkout, run this from the server directory against a
**disposable local test database**. The script prints SQL for `psql`.
It creates a fresh schema, seeds version 75, applies the remaining
migrations, checks the actual queries and rolls back the transaction.
CI runs the same check inside `scripts/check-external-postgres.sh`.

```bash
set -o pipefail
bash scripts/job-progress-fixture.sh | psql -X -v ON_ERROR_STOP=1 -d corekarma_test
```

The test selects 200 IDs. The response must contain 199 jobs owned by
the requesting account. It excludes a selected foreign job and an
unselected local job. It also checks retry deadlines, the current attempt,
label search, cancellation, pickup and raw versus live task states.

In a separate [Linux ARM64 test](../evidence/README.md) on
PostgreSQL 16.16, a 200-job batch with mixed task counts took a median
4.1 ms to query after the change, down from 8.1 ms. Searching for one
label in a 200-job account alongside 5,010 other jobs took 1.8 ms, down
from 21.6 ms. These are synthetic database measurements. The Rust HTTP
service, browser, network and job execution time are outside the test.
Rebuild and run release checks before qualifying a package with schema 76.

## Verify 200-job admission and recovery

The native `compute-cli mcp` and HTTPS coordinator passed the 200-job check
using disposable PostgreSQL. Replaying the requests returned the same 200
job IDs. A fresh MCP process reopened the saved receipt and read the queued
status of every job. The monitoring token could read status and was denied
submission and cancellation. The database held 200 unique jobs and no
reservations because the trial had no providers connected. Contribution
credit reconciliation passed.

Use `scripts/check-mcp-batch.py` with a fresh disposable pool, a valid
`job.json`, an initialized client peer directory, and dispatch stopped.
Set `COMPUTE_POOL_DISPOSABLE=yes`. To check read-only authorization, pass
`--monitoring-token-file` with a disposable monitoring token for the same
account. This check covers admission, replay, and progress. Check runtime
throughput separately with qualified providers and output collection enabled.

## Claim one task from an array

Use a disposable PostgreSQL database. From the server checkout, set
`DATABASE_URL` to that database and run

```sh
cargo test --locked -p compute-server --lib \
  qualification::large_array_claims_bind_only_the_selected_shards -- --ignored --exact
```

Look for **1 passed**. The test changes a stored input hash, then replaces
the array with an object. Neither may dispatch. After restoring the job, a
separate transaction locks task 9,999. The first provider must receive task
10,000. Once the lock is released, the second provider must receive task
9,999. The test checks both signed manifests against the original inputs.
These task numbers start at one. Stored shard indexes start at zero.

The [SQL fixture](#job-history-and-batch-progress) also checks that a retry
skips the original machine and can run past the initial job deadline until
its own deadline. A retry expires exactly at that deadline.

The coordinator now locks a task before expanding the job definition and
reads the full document once. It still validates the original array length,
the selected input and all shared job constraints before signing.

| Tasks in one job | Previous median | Current median | Previous / current shared buffer hits |
| --- | ---: | ---: | ---: |
| 1 | 0.038 ms | 0.065 ms | 4 / 4 |
| 200 distinct inputs | 0.193 ms | 0.119 ms | 16 / 7 |
| 10,000 distinct inputs | 5.401 ms | 2.142 ms | 364 / 94 |
| 10,000 tasks with one distinct final input | 1.752 ms | 1.208 ms | 20 / 8 |

The [Linux ARM64 measurements](../evidence/README.md) cover only the
PostgreSQL query for the last queued task. The extra step cost 27 microseconds
for a single task. The largest distinct array took about 60% less time.
These measurements exclude queue selection, policy evaluation, transfers
and execution. They do not measure concurrent worker capacity.

## Linux starter database access

The [Verification scope](../evidence/README.md) covers a fresh
Linux ARM64 installation, restart and schema 68 to 75 upgrade. PostgreSQL
reported only `pool_runtime` for the serving process. Changing the role to
inherit privileges stopped the next launch. After restoring the expected
role, the original consumer token and CA still worked. The HTTPS checks
covered administrator and customer access, credential revocation, table
redaction and the operator's database login in audit history.

The launcher and server share a Linux user. This role check limits database
permissions and leaves both credential files accessible to that user.
[Repeat the check](release-readiness.md#test-the-linux-starter) with the
actual candidate kit before releasing it.

## Docker startup and recovery

[Verification scope](../evidence/README.md)

On a private Linux engine, `python3 start-container.py --local-endpoint`
resolved a named context to its Unix socket. During a schema 68 to 75
upgrade, another service in the same Compose project survived startup
with `COMPOSE_REMOVE_ORPHANS=1` in the invoking shell. The backup and
restore rehearsal preserved the original CA and trusted supervisor key.
A separate TLS PostgreSQL test used the external Compose configuration.
Live AWS deployment remains unverified.

## Installed AWS launcher and credential rotation

[Verification scope](../evidence/README.md) ·
[Repeat on a disposable VM](release-readiness.md#test-the-installed-aws-launcher) ·
[Startup timings](logging.md#diagnose-ec2-startup)

The ARM64 Linux rehearsal used the installation command from the AWS guide
and a test-signed native kit. An earlier command failed on Python 3.12 when
`--stage` preceded the archive. The corrected example puts the filename
first. Both release verifiers now accept either order. All 10 server and
12 client verifier tests passed on each of Python 3.11 through 3.14.

The packaged launcher ran at its installed paths as a non-root user with
read-only keys and separate temporary directories. A maintenance login
applied migrations through 75. The runtime login served HTTPS, created an
admin and reconciled credits. Changing the configuration blocked operator
access. After changing the PostgreSQL password, a fresh operator connection
failed with the old credential. Restarting with the new one restored access.
The test also rejected a world-readable configuration before the first
AWS call and a secret naming a different database host.

The [account recovery rehearsal](../evidence/README.md)
refused ordinary suspension of the last administrator. Emergency suspension
survived the password reset, then explicit reactivation restored access.
The check matched the lockout and two access changes to the runtime login
in PostgreSQL. The subsequent provider enrollment used the new password.

All 29 packaged AWS tests passed. The installed launcher used a local
transport fixture. A separate test ran AWS CLI v2 against loopback HTTPS.

### Packaged systemd recovery on Ubuntu

[Verification scope](../evidence/README.md) ·
[Run the extended test](release-readiness.md#test-the-installed-aws-launcher)

The extended rehearsal loaded the packaged units in a separate systemd
255 instance on Ubuntu 24.04 ARM64. Enabling the serving instance left
the two migration units disabled. The running server used UID 10001,
zero effective capabilities, no new privileges and a read-only identity
mount. Systemd removed temporary credentials after both migration commands,
the test server crash and a clean stop.

The fixture killed the test coordinator, observed one automatic restart
and verified HTTPS with the original pool CA. The log drop-in wrote a
root-owned mode 0600 file. A mismatched database secret failed startup.
Correcting the synthetic response restored service on the next retry.
The journal and log file checks found none of the fixture passwords.

This uses minimal boot targets and a synthetic AWS transport. Verify real
EC2 boot ordering, EBS mounting, AWS permissions, private routing, managed
rotation, recovery and CloudWatch ingestion separately.

### Native provider enrollment and recovery

[Preflight and restart checks](../evidence/README.md) ·
[Earlier paired release](../evidence/README.md) ·
[Repeat with both kits](release-readiness.md#test-a-native-provider-with-the-server)

Before sign-in, the packaged agent identified the low disk reserve and
missing engine, skipped dependent checks and left its state directory
empty. The operator signed in and issued a single-use token through the console
API. The non-root provider enrolled once. A second enrollment with that
token failed. The operator trusted the supervisor key.

With a 1 GiB reserve on a 128 MiB temporary filesystem, both the installed
agent's preflight and the coordinator reported low disk space. With the
reserve back at its default, the coordinator reported a missing runtime.
PostgreSQL showed no offered assets in either case. The test killed each
provider service separately and confirmed one restart, a healthy socket and
a fresh blocked report after each crash. Stopping the helper stopped the
agent. Neither journal check found the synthetic credentials.

The nested provider intentionally had no Docker socket. This checks recovery
while admission is closed. It cannot establish sandbox readiness.

## External connection and operator error checks

[Verification scope](../evidence/README.md) ·
[External settings](operations.md#external-postgresql) ·
[Database troubleshooting](logging.md#diagnose-a-database-failure)

On December 11, the PostgreSQL 18.3 fixture reproduced inherited session
settings with the earlier Linux binary. The revised server rejected
`PGOPTIONS`, `PGSSLCERT` and `PGSSLKEY` on both startup and migration checks.
It skipped a blocking passfile, used the configured TLS login and set the
database session label to `compute-server`. A failed trigger and a duplicate
account produced useful errors without private database details. PostgreSQL
confirmed the failed insert left no account.

The ARM64 rehearsal upgraded schema 68 to 75, restored a backup and matched
a request ID across HTTPS and the server logs. Two gVisor CPU jobs submitted
through MCP delivered verified outputs directly to the consumer. At 25,001
microcredits per CPU-second, 32,131 aggregate CPU microseconds settled for
803 microcredits. The ledger carried 307,131 millionths with no open holds.

Both native archives used a temporary signing key. The 25 packaged AWS tests
and AWS CLI v2 check used local fixtures. Verify IAM, RDS, private endpoints,
secret rotation and CloudWatch delivery in the target AWS account before
rollout.

## Timestamp compatibility and Linux dependency checks

[Verification scope](../evidence/README.md) ·
[Repeat the dependency audit](../evidence/dependency-audit.md)

The December 11 ARM64 rehearsal used synthetic accounts and temporary
signing keys. Both native archives contained the exact executables run
inside the isolated Docker fixtures. Production signing and live AWS
authorization remain unverified.

- The protocol reproduced a signature from the previous version over UTC
  timestamps, a sharing window and a closed date range. The first end-to-end
  run caught a parser error in the trace verifier. With four or five digits
  after the decimal point, it counted a digit from the timezone offset.
  Regression tests now cover zero through nine digits and PostgreSQL JSON
  with explicit offsets. Both signed traces verified on the rerun.
- Two MCP jobs ran under gVisor. Both peer outputs verified. At 25,001
  microcredits per CPU-second, 29,402 aggregate CPU microseconds earned
  735 microcredits. The ledger carried 79,402 millionths of a microcredit.
  Replay preserved both jobs and charges. No holds remained.
- The Vancouver schedule preview matched all ten saved instants.
  PostgreSQL confirmed the first instant and the pause before dispatch.
  The separate migration rehearsal upgraded schema 68 to 75 and restored
  the database. A separate TLS database also passed the runtime login and
  request ID checks. Fixture passwords were absent from the inspected logs.
- Both Linux musl targets passed the cached dependency checks. The staged
  EC2 kit passed 24 offline tests. AWS CLI v2 exercised synthetic S3 and
  Secrets Manager responses on loopback HTTPS.

## AWS preparation and calendar verification

[Verification scope](../evidence/README.md) ·
[Prepare both roles](../deploy/aws/README.md#prepare-both-roles-offline) ·
[Dependency checks](../evidence/dependency-audit.md)

The updated ARM64 native archive passed 24 offline configuration, policy
and launcher tests. The planner generated both IAM policies and both host
configurations from synthetic inputs. Separate checks rejected an expanded
permission, a stale version, reused credentials by ARN, and an edited
database address with the running service's old configuration pin. The
installed AWS CLI v2 fetched a synthetic object version named `-2.A+B=` over loopback HTTPS with Python optimization enabled.
Live AWS permissions and delivery remain unverified.

The updated scheduler preserved named weekdays, weekday numbering, leap
days and Vancouver clock transitions in the Rust tests. In a private Linux
VM the CLI preview for `17 9 1 * Monday` in `America/Vancouver` matched all
ten timestamps returned when saving. PostgreSQL stored the same first
instant and confirmed the pause before dispatch. This rule requires both
Monday and the first of the month. The paused schedule ran no work.

Two separate MCP jobs ran under gVisor. Verified peer results settled once
after replay. Together they used 33,234 CPU microseconds at 25,001
microcredits per CPU-second. The ledger transferred 830 microcredits and
carried 883,234 millionths of a microcredit. Outstanding holds were zero.

## Native EC2 kit and database access checks

[Verification scope](../evidence/README.md) ·
[Installation](../deploy/aws/README.md) · [Database permissions](operations.md#separate-runtime-login)

The December 11 Linux ARM64 rehearsal used a temporary release key. Both
archives verified. The staged server contained the 11 reviewed EC2 files
and passed 18 offline tests. AWS CLI v2 used synthetic HTTPS services on
loopback. The operator test used fixture staging, a real PostgreSQL login
and the Rust CLI to pin a supervisor key twice, revoke the node and check
the refusal and audit records.

The PostgreSQL 18.3 test rejected excess role membership, temporary-table
access and outbox delete rights. Failed runtime grants rolled back. A
Docker upgrade from schema 68 to 75 and a restore preserved access history,
supervisor trust and the pool CA. The standalone TLS deployment matched
a request ID to server logs. A separate CLI trace test kept a 403 and its
request ID while excluding the token, URL, job ID and untrusted response.

Two MCP jobs ran under gVisor with the same executable hashes as the
verified archives. Both peer outputs verified. At 25,001 microcredits per
CPU-second, 33,383 CPU microseconds settled for 834 microcredits with
608,383 millionths carried forward. Reconciliation found no outstanding
holds after restart.

The fixtures did not contact AWS. Verify private routes, IAM permissions,
RDS connectivity, secret rotation, EBS recovery and CloudWatch delivery
on a separate deployment before serving customers.

## External PostgreSQL and AWS deployment checks

[Verification scope](../evidence/README.md) ·
[Setup](external-postgres.md) · [AWS runbook](../deploy/aws/README.md) ·
[Log correlation](logging.md)

- On Linux, `bash scripts/check-external-postgres.sh` started a disposable
  PostgreSQL 18.3 cluster. A non-superuser applied all 75 migrations twice
  with grants for a separate login. The runtime created an account,
  appended history and reconciled balances. The test rejected schema
  edits, protected history writes, wrong host and CA, insecure files,
  conflicting password sources and a database with TLS disabled.
- An isolated Linux ARM64 Docker rehearsal upgraded a local pool from
  version 68 to 75 and switched the running coordinator to `pool_runtime`.
  Restoring into a new cluster preserved the original CA and administrator
  audit history. A second launch used only the server container against
  an independent TLS database. Its HTTP response ID matched the debug log.
- The restricted role also handled two real gVisor CPU jobs submitted via
  MCP. Both encrypted peer results verified. At 25,001 microcredits per
  CPU-second, 35,189 CPU microseconds cost 879 microcredits with 760,189
  millionths of a microcredit carried forward. The server reconciled
  after restart with zero holds. Test-signed native archives contained
  the same executables.
- Sixteen AWS launcher tests used synthetic responses. The installed AWS
  CLI v2 also read synthetic S3 versions and a synthetic Secrets Manager
  password over loopback HTTPS. Linux unit verification checked systemd
  syntax. **No live AWS resources were used.** Real IAM, private endpoints,
  recovery on EC2, CloudWatch ingestion and secret rotation still require
  a private rehearsal.

## Migration 75 and server CLI history

[Verification scope](../evidence/README.md) ·
[Verification scope](../evidence/README.md) ·
[Operator guide](console.md#identify-a-server-cli-change)

PostgreSQL 18.3 tests covered a pending invitation, concurrent revocation,
an unknown node, secret redaction and rollback after an audit insert failed.
The Linux ARM64 upgrade from version 68 matched all 75 SQLx checksums.
The HTTPS test found CLI account and role events before and after restoring
the database. Replaying a pool grant produced one entry marked **No change**.
The original grant remained unique. No credits were issued by the replay.

The isolated Docker exercise restarted the supervisor, ran two gVisor CPU
jobs through MCP and verified both peer outputs. At 25,001 microcredits per
CPU-second, 41,009 aggregate CPU microseconds cost 1,025 microcredits.
The ledger carried 266,009 millionths of one microcredit forward and
released all holds. The test archives used a temporary signing key.

## Migration and provider restart checks

[Verification scope](../evidence/README.md) ·
[Database commands](operations.md#check-the-active-schema) ·
[Source release check](release-readiness.md#verify-all-four-components)

The Linux CLI test ran against a disposable PostgreSQL 18.3 schema. It
checked empty and current databases under read-only defaults and rejected
gaps, failed entries, changed checksums and missing history. In a separate
Docker exercise, `migrate --check` left version 68 unchanged. Applying
69 through 74 without an API listener preserved login and token expiry.
The backup restored the original CA, administrator history and revocations.

A Linux ARM64 supervisor restart interrupted the health check, then the
same running Docker poller reconnected. Two MCP jobs completed in gVisor.
The desktop verified both peer outputs. The ledger charged 866 microcredits
for 34,648 CPU microseconds at 25,001 microcredits per CPU-second, carrying
234,648 millionths of one microcredit forward.

The systemd directory check used temporary services. The live test restarted
the real supervisor process in an isolated mount and network namespace.
A full host reboot and restart of the installed production unit are separate
deployment checks. The source check used temporary commits made from the
working files. Real release revisions and production signatures remain open.

## Migration 74 and customer credential revocation

[Verification and hashes](../evidence/README.md) ·
[Confirmation screen](../evidence/README.md) ·
[Operator steps](console.md#revoke-one-credential)

The Linux ARM64 upgrade from schema 68 matched all 74 SQLx checksums.
After backup and restore, seven edits retained their operator, reason,
timestamp and values. HTTPS tests covered session revocation, both customer
token scopes, dependent browser sign-outs, stale rows and protected roles.
Headless Firefox used a separate synthetic fixture.

A Linux regression test reproduced a stale input registration when a child
held a duplicate handle. Explicit unlock fixed the test. In an isolated
gVisor run, the rebuilt desktop rejected a stale registration, reconnected
and verified both MCP job outputs. At 25,001 microcredits per CPU-second,
34,453 aggregate CPU microseconds cost 861 microcredits with 359,453
millionths of a microcredit carried forward. No holds remained.

The test-signed native archives contained the same three executables.
Production signing, GPU execution and cash payments remain unverified.

## Database administration

[Verification scope](../evidence/README.md) ·
[Operator instructions](console.md#database-administration) ·
[Sign-in](../evidence/README.md) ·
[Memberships](../evidence/README.md) ·
[Mobile deletion](../evidence/README.md) ·
[Table history](../evidence/README.md)

The screenshots use synthetic, loopback-only Firefox fixtures. Run
`python3 scripts/check-browser-ui.py --database --client ../client`
from the server checkout with headless Firefox available. The fixture
checks the dedicated sign-in, protected records, addition, cancellation,
confirmed removal and filtered history. It cannot prove backend authorization.

PostgreSQL tests cover simultaneous role removal and suspension, failed
audit writes, system account protection, reviewed column visibility, all
51 table projections and numeric audit pagination across 9,999 and 10,000.
The packaged HTTPS check also submits edits with an ordinary session,
a wrong origin, a stale row version and an invalid limit. Check restoration
of reasons and exact values before approving an upgrade.

On December 11, the isolated Linux ARM64 upgrade from schema 68 through
73 and the PostgreSQL restore passed. The restored history matched four
edits including their reasons and values. A first run exposed text ordering
of event numbers. The corrected SQL uses the numeric primary key.
The same executables processed two MCP CPU jobs, verified both outputs and
settled 956 microcredits from 38,262 measured CPU microseconds at 25,001
microcredits per CPU-second. The fractional carry was 588,262 millionths
of a microcredit. These checks used disposable signing keys and offline
container fixtures. Production image and platform qualification remain
separate.

## Browser sessions and client recovery

[Verification scope](../evidence/README.md) ·
[Customer desktop](../evidence/README.md) ·
[Customer mobile](../evidence/README.md) ·
[Admin desktop](../evidence/README.md) ·
[Admin mobile](../evidence/README.md)

On December 11, a disposable PostgreSQL upgrade from 68 through 70 preserved
an existing browser session and read-only token with their original
deadlines. The HTTPS tests verified selective sign-out, cross-account
isolation and audit history. Both revoked sessions stayed absent after
restore. Concurrent sign-outs produced one deletion and one audit event.
An audit failure rolled back the deletion.

To check the interface with synthetic accounts, run
`python3 scripts/check-browser-ui.py --client ../client --browser-sessions`
from the server checkout with Firefox available. Use **Browser sessions**
after password sign-in. Check the [revocation procedure](authentication.md#close-another-browser-session).
The mobile test now checks that the last action fits at 390 × 844.

On Linux a duplicated file descriptor reproduced a busy batch journal
after its original operation finished. The explicit unlock regression and
the interrupted-batch restart test passed. The client journal group passed
five successive runs. Two gVisor CPU jobs submitted over MCP returned
verified outputs. At 25,001 microcredits per CPU-second, 33,407 aggregate
CPU microseconds settled 835 microcredits and carried 0.208407 microcredits
forward. The test used disposable signing keys and earlier runtime images
with updated binaries mounted read-only.

## Docker enrollment and recovery

The [Verification scope](../evidence/README.md)
includes the binary hashes and limits of the December 11 rehearsal.
On an isolated Linux ARM64 host, a provider enrolled over HTTPS and
generated distinct peer and execution keys. The operator pinned the
execution key through [Docker stdin](container-bundle.md#connect-a-provider).
The coordinator rejected a second key. After a stopped-server backup,
the [source installation restore](docker-rollback.md) preserved the pin
and its audit event on fresh volumes. Revoked credentials stayed invalid.

Two real gVisor CPU jobs submitted through MCP returned verified outputs.
At 25,001 microcredits per CPU-second, 31,716 aggregate CPU microseconds
settled 792 microcredits, with 0.931716 microcredits carried forward.
The test used current binaries inside earlier test images. Qualify the
final Docker images independently before release.

## Customer account containment

[Verification scope](../evidence/README.md) ·
[Account controls](../evidence/README.md) ·
[Mobile confirmation](../evidence/README.md)

On 11 December 2026 a disposable PostgreSQL 18.3 database verified that
containment waits for an in-flight token issuer and removes the resulting
token. A forced failure writing the audit event rolled back the entire change.
A blocked browser login left the credential row lock available to the operator.

An isolated Linux ARM64 coordinator accepted the administrator action over
HTTPS. It removed two sessions, two API tokens and an unused enrollment code.
Restoring access allowed a fresh password login. Old credentials stayed denied.
The post-incident PostgreSQL and PKI backup restored the audit event without
the deleted credentials. The same HTTPS workflow passed again on the restore.

The browser test used synthetic responses and a dedicated headless Firefox
profile. To check confirmation, cancellation, focus and refreshed counts, run
`python3 scripts/check-browser-ui.py --client ../client --containment` from
the server checkout with Firefox and Node installed. The full suite also
passed, with two favicon requests blocked by content security policy.

Two small MCP jobs ran under gVisor with the updated coordinator. Both peer
outputs verified and credit settlement reconciled after restart. These checks
used the recorded binaries in existing test containers. Production signing and
qualification of new Docker kits remain separate release steps.

## Provider certificate renewal

[Verification scope](../evidence/README.md)

Three disposable Linux ARM64 deployments used the same coordinator, agent and
CLI on 11 December 2026. Each ran two gVisor CPU jobs through MCP, verified both
peer outputs and reconciled after a coordinator restart. Each test pool used
synthetic accounts and issued one registration award to the eligible provider.

| Case | Observation |
|---|---|
| Lost rotation response | After commit, the fixture discarded the response and expired the old key's overlap in PostgreSQL. The old certificate received HTTP 403 on lease lookup. Replaying the saved CSR recovered the issued certificate with one rotation event. |
| Short initial lifetime | A disposable CA issued a 24-hour initial certificate. With no pending request, the running provider renewed before starting work. The fixture confirmed the old certificate lost access after overlap. |
| Manual rotation | After recovering a lost response, the running provider reloaded an early manual rotation without a container restart. The coordinator logged two distinct rotation events in total. |

To exercise lost-response recovery in the VM demo, run the following from
the server checkout in a fresh, disposable Linux VM with a sibling client
checkout. The demo installs system services and runs containers.

```sh
sudo env COMPUTE_POOL_DISPOSABLE=yes POOL_DEMO_ROTATION=yes sh scripts/demo-linux.sh
```

The isolated run called the same client helper using prebuilt binaries.
The full systemd demo, a week-long soak and new Docker distribution images
remain separate checks. The two native test archives used disposable signing keys.

## Selective token revocation and migration 69

[Verification scope](../evidence/README.md) ·
[Desktop Settings](../evidence/README.md) ·
[Phone Settings](../evidence/README.md)

On 11 December 2026 an isolated installation upgraded from migration 68.
An existing monitoring token still worked and kept its original expiry.
HTTPS tests before and after database and PKI restore showed that revoking
one job token closed the browser session opened with it. A separate monitoring
token still worked. A second customer could neither list nor revoke the
first customer's token. Two simultaneous revocations freed exactly one slot
and recorded one audit event in the PostgreSQL test.

A separate CPU run used the same binaries in existing Linux ARM64 test
images. Two MCP jobs delivered two verified peer results under gVisor.
The measured 30,525 CPU microseconds at 25,001 microcredits per CPU-second
settled 763 microcredits with 155,525 millionths of a microcredit carried
forward. Reconciliation found no outstanding holds after restart.

To reproduce the Settings journey with synthetic data, run this from the
folder containing both Rust checkouts. Firefox must be on PATH, or pass
its executable with `--firefox`. Omit `--client-tokens` for the full suite.

```sh
python3 server/scripts/check-browser-ui.py --client ./client --client-tokens
```

The browser checks run on loopback with a muted, temporary profile. For
real access checks, run the [PostgreSQL tests](../AGENTS.md) and the
[isolated container checks](release-readiness.md#artifact-and-deployment-checks).
The test key and images do not qualify a production release.

## Client authentication and migration 68

[Access review](authentication.md) · [Verification scope](../evidence/README.md)

The Linux ARM64 run checked real HTTPS sessions on a fresh database and
again after restore. It checked monitoring access, suspension, revocation
before restoration and denial of stale sessions. Two authenticated MCP jobs
ran under gVisor, with two verified results and zero outstanding holds.
The tests used synthetic accounts. The separately packaged native archives
used temporary signing keys.

## Registration credits and onboarding

On 11 December 2026 a disposable Linux ARM64 pool upgraded PostgreSQL
from schema 66 to 67. The previous consumer grant survived exactly once.
The provider received **10 credits** once after offering approved capacity.
The run recorded one award, one audit event and two job settlements.

The consumer submitted two `line-stats` jobs via MCP and verified both
outputs over QUIC. Docker and runsc executed the jobs. At 25,001
microcredits per aggregate CPU-second, 35,673 CPU microseconds cost
891 microcredits with 0.860673 microcredits carried forward. Replaying
submission and acceptance and restarting the coordinator left 9.999109
credits for the consumer and 10.000891 for the provider. Reconciliation
found no outstanding holds or ledger discrepancies.

[Verification scope](../evidence/README.md)
· [Award rules](billing.md#one-time-registration-award)

The binaries ran from read-only mounts in an earlier test kit. A separate
clean Compose test verified CA export, restart, backup, restore, sign-in
and zero initial credits. These tests do not qualify a new installer,
GPU execution or cash payment.

### Repeat the checks

Use a disposable PostgreSQL database. Set `DATABASE_URL` in the test shell,
then run this from the server checkout to check the first 10 credits.

```sh
cargo test --locked -p compute-server --lib \
  qualification::registration_awards_only_once_across_real_approved_polls \
  -- --ignored --exact
```

Look for **1 passed**. A misspelled filter can exit successfully with zero
tests. The [Linux ARM64 VM run](../evidence/README.md) checked
that a provider outside sharing hours kept reporting its inventory, withdrew
its shared offer, left queue order alone and received no award. It also
covered concurrent offers, rollback and duplicate claims.

Run the [full database suite](../AGENTS.md) before packaging. Allow several
minutes on a small VM. Settlement tests wait for signed transfer permits to
expire. After an upgrade, run `compute-server reconcile-credits`. Follow
the [release checklist](release-readiness.md#migration-67-release-checklist)
for packaging and runtime checks.

The following Firefox screenshots use synthetic data from a separate UI test.

[Customer sign-up](../evidence/README.md) ·
[Mobile sign-up](../evidence/README.md) ·
[Administration](../evidence/README.md) ·
[Client unlock](../evidence/README.md) ·
[Setup checklist](../evidence/README.md) ·
[Machine controls](../evidence/README.md)

## Earlier CPU qualification runs

Historical grant tests below used the earlier operator command. Migration
67 retires that command. Use the registration workflow for new accounts.

The test-signed Linux ARM64 coordinator settled two contribution-credit jobs with PostgreSQL and a real gVisor CPU provider. The consumer verified both outputs over QUIC. The ledger recorded 32,083 CPU microseconds and charged 802 microcredits at 25,001 microcredits per CPU-second. Replayed submissions and signed acceptance receipts produced no extra jobs or charges. Cold offline installation and backup restore passed with both Docker image stores. [Verification scope](../evidence/README.md)

A full supervisor restart in a disposable Linux VM left an unreadable file and an owned, unstarted gVisor container in place. Recovery opened and reported a separate signed result while Docker inspection of the older container was unavailable. The PostgreSQL coordinator recorded `local_recovery` and held a new job without creating an attempt. After Docker recovered, the supervisor removed the owned container and confirmed termination. The test preserved the unreadable entry for inspection before reopening admission. Firefox verified the corresponding state in the Machine Console and the admin fleet.

A disposable Linux test held a Docker inspection for one attempt at a private Unix socket. While that inspection was still outstanding, the restarted agent reported a different gVisor attempt to the coordinator. PostgreSQL exposed its output for pickup before the test released the blocked inspection. Peer retrieval, signed acceptance, and cleanup used the normal provider and coordinator paths.

In an isolated Linux restart test, the worker completed an approved gVisor job while its network agent was suspended. An unexpected file in the attempt directory remained present through agent restart, signed result replay, peer pickup, and deletion of the completed job’s container, cgroup, and journal. The real local operator socket still reported the healthy attempt and the unreadable entry count. Firefox separately verified that machine diagnostics distinguish unreadable entries from acknowledged attempts waiting for cleanup.

In a disposable Linux quickstart, the installed dashboard, CLI, and MCP rejected the same malformed WAV before creating a peer file or PostgreSQL input record. MCP also registered the valid sample. The dashboard submitted the valid sample at codec profile 8, collected a 2,039-byte FLAC, and verified the signed execution and acceptance trace. The quickstart confirmed attempt cleanup. A separate Firefox demo test verified that the file remains selected after a rejection and the failed review sends neither a quote nor a submission.

## Observed execution

On December 8, 2026, a disposable arm64 Linux VM ran one owner-funded `line-stats` job through the current PostgreSQL coordinator, an enrolled provider approved through the admin console API, and pinned gVisor. The consumer verified both peer transfer receipts and the signed execution trace, then accepted the expected result of two lines, three words, and 17 bytes. The workload recorded 60,787 microseconds of aggregate CPU time. The supervisor removed the container and cgroup and retired the attempt journal after acknowledgement.

The quickstart's `scripts/vm-demo.sh` also passed in a disposable arm64 VM using a pre-provisioned pinned runtime, cached images, and isolated PostgreSQL. It approved the signed capacity report through the admin console API, revoked the temporary approval session, and accepted an immediate job and the first Vancouver cron occurrence after peer pickup. A conflicting local output was preserved and acceptance waited for a successful retry. The supervisor removed both containers and cgroups and retired their attempt journals after acknowledgement.

The quickstart media check built the existing Rust WAV-to-FLAC binary into a private digest-addressed OCI image and published it with the disposable fixture key. The enrolled gVisor worker converted the bundled 3,244-byte WAV into a 2,039-byte FLAC. The consumer reproduced the expected result, verified the peer transfers and signed execution trace, and accepted the output. The attempt measured 31,171 aggregate CPU microseconds. The check also rejects a compression level of 9 before submission. Separate codec tests decode the fixture's FLAC and compare all PCM samples. The three-job quickstart accepted the immediate, media and recurring results, then retired all three attempt journals and removed the containers and cgroups.

A separate disposable gVisor run paused only the network-facing agent for 12 seconds while its `line-stats` container continued. After the agent resumed, PostgreSQL and the supervisor both extended the same attempt's deadline by about 17 seconds. The task kept one attempt, delivered the expected result over QUIC, and retired the container, cgroup, and journal after pickup. The agent unit test separately holds an unfinished stop batch across two heartbeat cycles and verifies renewals proceed in both.

A disposable arm64 gVisor test placed a malformed execution proof ahead of a valid local journal. The valid job delivered its result over QUIC and cleaned up its container, cgroup, and journal. With two worker slots explicitly enabled through the local operator socket, a second job also ran, delivered its result, and cleaned up while the damaged journal stayed intact and unacknowledged.

A consumer submitted a 17-byte input to an enrolled CPU-only provider in a disposable Ubuntu arm64 VM. A real Docker/runsc container counted two lines and three words. The workload encrypted its stdout for the consumer. The consumer downloaded the 430-byte ciphertext over authenticated QUIC, decrypted it, verified the known answer and acknowledged receipt. PostgreSQL recorded acceptance. Its attempt cgroup reported 25,825 CPU microseconds. The object-store service from an earlier development experiment was stopped during the peer tests. The current source, Compose stack and demo have no object-store dependency. [Verification scope](../evidence/README.md)

A separate Selenium test in a fresh muted headless Firefox profile imported the input through the local consumer form, submitted a job, downloaded the result and verified all counts. The browser used a random local session credential. The saved screenshot excludes that credential. The two independent peer endpoints and unrelated third party were also exercised in a real UDP integration test.

The real CPU measurement probe ran an idle phase for 2.132 seconds of wall time and measured 0.032547 CPU-seconds. Four busy threads ran for 2.112 seconds of wall time and consumed 6.743872 aggregate CPU-seconds. The disposable VM shares its physical CPU with other processes.

The delivered optimized server, CLI, and agent also passed a restart test using an existing registered input. The consumer refreshed its new peer address under its original key. The new attempt fetched the input, returned encrypted output, and reached accepted status without re-uploading the input. [Verification scope](../evidence/README.md)

For the paired-worker test, two isolated Linux guests on one host enrolled as different providers. A disposable `failover-line-stats` fixture performs the regular deterministic transform after a fixed 30-second hold. Both qualified runsc containers were observed active at the same time with one CPU of quota and no GPU devices. After one worker was briefly interrupted, its original attempt recovered and both results were verified and settled. [Runtime and interface rollout](interface-rollout.md)

## Acceptance evidence

A disposable Linux test stalled the worker’s Docker socket while leaving the coordinator and peer network available. Fleet showed a recent check-in and a separate runtime failure. PostgreSQL preserved the prior inventory and its timestamp, removed the offer, rejected reports without a worker certificate, and created zero attempts for a new job during the outage. Restoring Docker reopened the qualified offer. The job then ran on gVisor, delivered its verified result over QUIC, and removed its attempt container, cgroup, and journal.

| Criteria | Evidence and boundary |
|---|---|
| 1, 4, 14, 15 | Real gVisor CPU job and fixed benign runtime probes on arm64. Probes exercised non-root identity, dropped capabilities, scratch, read-only root, host and other-tenant canaries, absence of runtime sockets and GPU devices, and network isolation. Doctor verifies the boot-specific qualification, runtime binary, sidecar set and limits. These canaries cover the observed configuration. |
| 2, 7, 8, 18, 19 | Real PostgreSQL concurrency and failover tests using independent coordinator transactions, separate registered node identities and a constrained wallet. Reservations stayed within the cap, a stale attempt could not recover its fence, and settlement conserved credits. A real array ran in two simultaneous gVisor containers on independently enrolled guests of one host. After lease expiry, the standby guest accepted and settled a replacement attempt for the same task. Running across two physical providers and restoring the entire stack after power loss remain unverified. [Verification scope](../evidence/README.md) |
| 3, 5, 6 | The Ubuntu LAN inventory found a 5070 Ti and 4070 Ti on driver 595.99.02. Utilization was 84% and 100% respectively at inspection. Docker, runsc and NVIDIA Toolkit executables were absent from the remote command path. No GPU job was launched. Busy, idle, fractional and missing intervals have arithmetic tests. Active-time attribution and GPU billing remain unqualified. |
| 9, 10 | Two PostgreSQL coordinators produced one occurrence for the same due instant. A real Vancouver recurring schedule fired and was paused. Timezone tests cover spring gaps and autumn folds. The scheduler defaults to skipping expired work and forbidding overlap. An additional PostgreSQL test exercises a stale run, bounded catch-up and an overlap skip. |
| 11, 12, 13, 16 | Typed parameters, independent local policy, signed start and dispatch envelopes, rejection of changed signed content, restrictive budgets, overnight windows, pause and attested-host denial. Catalog revocation is consulted on occurrence creation, dispatch, launch and renewal. Full isolation and catalog review have separate gates. |
| 17 | A separately launched Linux systemd guard kept a real sandbox alive during the reconnect grace and removed it after a 120-second lease. Database recovery tests cover expiry, fence changes, retry eligibility and late acknowledgements. CPU jobs replay from immutable inputs. |
| 20 | Raw-body webhook signature tests cover tampering, timestamp expiry and ambiguous timestamps. PostgreSQL persists business keys, financial holds and event IDs. A real Stripe test-account purchase, Connect onboarding, failed transfer/refund and dispute lifecycle have not been exercised here. |

## Scope of the delivered release

- The private CPU path is runnable. The media encoder's tests decode its FLAC and compare every input PCM sample. The image-admission workflow requires a reviewer's actual cosign keys, signed provenance/SBOM, Trivy and vulnerability DB. The disposable demo's ephemeral publisher is explicitly marked as a fixture.
- One honest supervisor owns a physical Linux host at a time. The scheduler currently admits one concurrent attempt per provider. The schema accepts 10,000 distinct array entries and rejects 10,001. No benchmark establishes 10,000 simultaneous jobs, distributed GPU throughput or public-internet NAT success.
- The coordinator has no plaintext result validator. Deterministic line-stats validation happens on the consumer. Proof of honest execution, attested host confidentiality and prevention of provider memory inspection are outside the implemented profiles.
- The local dashboard covers job submission, schedule preview, status, peer result retrieval, usage and balances. True GPU execution, optional Kubernetes, distributed checkpoint migration, an automated production update channel and OTel exporting await further implementation or qualification. The telemetry integration currently exposes tracing and Prometheus text metrics.
- The optional Stripe adapter is test-mode-only. Process failed financial operations and disputes through reconciliation before enabling marketplace withdrawals. No live purchase, transfer or payout was made.
- Dependency/license audit status is documented in each repository's `evidence/dependency-audit.md`. The development release signature authenticates this local handoff once its public key is trusted independently. Establish a maintainer-controlled release identity before distributing trusted automatic updates.

## Reproduce

Use the quickstart in the server README. The exact tools used for runtime qualification are `qualify-vm-setup.sh`, `qualify-cpu.sh`, `check-meter.py` and `check-watchdog.sh` in the client repository. The ordinary Cargo suite requires no GPU. Explicit integration tests use loopback UDP or a disposable PostgreSQL database as indicated by Cargo's ignored-test descriptions. The signed packages include dependency SBOMs and collected third-party notices.

## WAV-to-FLAC in the client workspace

Headless Firefox verified that the installed client presents WAV input requirements, starts with profile 5, loads the bundled sample, and sends the selected profile and exact sample digest when checking the quote. Changing the profile clears the old quote. Switching workloads clears the WAV sample. The controls fit a 390-pixel viewport. With synthetic job status and a previously verified FLAC payload, Firefox loaded the audio metadata and presented a `.flac` download with its SHA-256.

A separate test used the actual Rust dashboard endpoints, PostgreSQL and the enrolled gVisor CPU provider in a disposable VM. The authenticated dashboard registered the embedded sample, quoted and submitted profile 8, collected a 2,039-byte FLAC, and returned its matching plaintext checksum. The signed dispatch confirmed profile 8, and the signed execution and consumer acceptance both verified. The supervisor cleaned up the attempt's container, cgroup and journal.

## Cleanup with a damaged cache and an offline coordinator

Two owner-funded CPU jobs ran under pinned gVisor in a disposable arm64 Linux VM with PostgreSQL. Both results were verified and accepted over direct QUIC. During the first pickup, an unexpected local cache directory triggered a cleanup error. The provider continued serving the healthy result and left the directory in place. Both jobs' containers, cgroups and completed attempt journals were removed.

The verifier set the timestamps of test ciphertext beyond the three-day limit. The supervisor removed expired ciphertext under a malformed execution proof and preserved the proof for investigation. With the coordinator process suspended, the provider also removed an expired peer-cache copy and preserved a fresh result. The test used local timestamp changes to exercise the retention boundary immediately.

## Recovery after the agent exits during a workload

In a disposable Linux VM, the verifier suspended the network-facing agent during a real pinned gVisor CPU workload. The supervisor finished the original attempt and saved its signed result while the agent remained suspended. A restarted agent using the same enrolled identity reported the signed journal, and the consumer verified and accepted the result over QUIC. A second job ran and completed while a damaged journal remained available for investigation. Agent logs recorded successive retry delays of two, four, eight and sixteen seconds for the damaged journal. Separate regression tests cover the one-minute cap and starting a fresh upload while an earlier request is still pending.

## Peer audit replay with damaged local records

During a real gVisor CPU job in a disposable arm64 Linux VM, the verifier placed 20 malformed records in each provider transfer-report queue. For the real result download, the PostgreSQL-backed trace showed a separately signed admission, a completed-send report and the consumer's confirmation. Both acknowledged provider records left the local queues, and all 40 malformed records stayed available for inspection. Client regression tests also cover stalled uploads, rejected acknowledgments and replacement files.

## Paid CPU settlement across jobs

Two real gVisor CPU jobs at 30 contribution microcredits per aggregate CPU-second used 1.474636 CPU-seconds in total after a worker and coordinator restart. The two settled holds charged 44 microcredits and left 0.255600 microcredit in the payer-provider carry account. Four peer transfers had signed sender and receiver evidence. The consumer validated both results and both wallets matched the signed charges. The separate PostgreSQL concurrency regression uses controlled measurements. [Verification scope](../evidence/README.md)

## Payment recovery and peer expiry

The server workspace passed 26 tests on Ubuntu with PostgreSQL 18.6. The client workspace passed 44 tests there, including the real loopback QUIC cases. Both workspaces include tests of their protocol dependency. Both passed formatting and Clippy with warnings denied. The payment suite controls an in-process provider, suspends an account during link creation, changes upstream responses, reorders paid notifications and runs simultaneous refund retries. The migration test applies the historical schema before upgrading rows with known and unknown payment references. The receiver-side test withholds the response after a valid handshake until the signed deadline. The source-side test reads the raw QUIC stream to detect any released payload.

With both binaries, PostgreSQL client tools and Python on PATH, an operator can repeat the HTTPS lookup demonstration on a disposable Linux PostgreSQL instance. It creates a new database, issues scoped test credentials, seeds two example records, starts a loopback TLS coordinator and checks both owners' responses. It removes its temporary database and keys on exit.

```sh
PGHOST=/absolute/path/to/disposable/postgres/socket sh scripts/check-payment-status.sh
```

[Verification scope](../evidence/README.md)

## Wallet periods, private input recipients and live runtime checks

The PostgreSQL suite delays paid authorization on the payer wallet and checks the hold timestamp after lock release. It covers UTC day, month and cross-period job caps. It holds a write across lease expiry during launch, renewal and first completion and checks that no stale transition commits. The client suite exercises signed input grants through real loopback QUIC, including local provider selection, explicit delegation and removal of local trust. Configuration fixtures cover missing or changed runtime paths, runtime arguments and security options. The disposable guest demonstrates the matching live CPU engine and two accepted P2P jobs.

Read-only NVML inventory found a graphics process on each of the two Ubuntu GPUs during this pass. Docker, runsc and nvidia-ctk were unavailable on the GPU host command path. The CPU guest used a separate Docker engine. GPU execution and billing remain unqualified.

[Verification scope](../evidence/README.md)

## Coordinator crash and database restore

In a disposable Linux VM, an abrupt coordinator exit left a real gVisor CPU
attempt running. The coordinator restarted before the reconnect deadline, and
the consumer accepted the original attempt's verified peer-to-peer output.
After acceptance, a PostgreSQL custom-format backup restored into a separate
database preserved the submission ID, accepted attempt and execution evidence.
Replaying the request returned the same job, and the consumer reopened its
local copy with the original plaintext checksum. The restored coordinator
also admitted new owner-funded work. The test reused the original PKI and
kept the consumer's local result cache.

## Runtime admission through HTTPS and MCP

A before-and-after test ran both real server binaries against the same
disposable PostgreSQL database with scoped consumer credentials and an inert
signed GPU catalog entry. The earlier binary accepted an NVIDIA job and
schedule even though its quote reported the profile as unqualified. The
corrected binary returned the specific refusal through HTTPS and MCP, including
when editing or resuming a previously saved schedule. A due occurrence recorded
`profile_unavailable` with no job. The prior submission still replayed its
original job ID. A mixed MCP batch admitted only the CPU entry, even with
providers offline. No GPU workload ran.

With the corrected server, ten owner-funded CPU jobs ran in gVisor. The
consumer collected all ten outputs through MCP and verified their checksums.
A separate account could access neither the execution evidence nor the outputs.

Both dashboards displayed **Required runtime unavailable** in a synthetic
schedule history in headless Firefox. With a disposable `DATABASE_URL`, run
the focused database regression from the server repository.

```sh
cargo test -p compute-server unqualified_dispatch_profile_denies_work_but_preserves_quotes -- --ignored
```

## Batch rejection and replay

A disposable coordinator and its PostgreSQL database were run with both the
previous and corrected binaries. The previous MCP client put a known runtime
refusal in its retry list. With the corrected version, the test left a
committed rejection response unread and recovered the rejection through the
installed dashboard. It restarted the dashboard and read the same local
receipt. Retrying the mixed batch through MCP returned the original accepted
job and both original policy refusals. Reusing an ID for different request
content appeared as a conflict without the original rejection details.
A second account could read neither the batch nor its history.

Headless Firefox checked the rejected row and reason in both dashboards.
The desktop receipt kept rejected entries separate from file errors and
retired its retry control after the unconfirmed entries resolved.

Ten further CPU jobs went through the updated MCP batch path and ran under
gVisor. The consumer collected and checksum-verified every output. A separate
account was denied access to the jobs, outputs, and execution evidence.

## Stripe webhook over HTTPS

The disposable PostgreSQL payment suite also exercised a test purchase
through the payment-provider fixture, a pending refund, and its successful
settlement. The local ledger audit passed all three states, detected injected
balance, hold, and journal mismatches, and passed again after rollback.

The actual Stripe adapter and HTTPS route ran against a disposable PostgreSQL
database in an isolated Linux network namespace with only loopback. The fixture
used throwaway local keys and synthetic test events. Requests with a missing or
wrong signature, changed raw bytes, an out-of-window timestamp, duplicate
signature headers, or an ambiguous timestamp were rejected. The route rejected
an oversized body and a signed live-mode event. A signature header with one
valid candidate was accepted. Interleaved and concurrent deliveries of two
test events left two durable rows. A replay with the same event identity and
equivalent JSON preserved the first raw-body digest. Reusing the event ID for
a different event type was rejected. The database had no purchases, payment
operations, or wallet entries after the test. The namespace could not contact
Stripe. Checkout, Connect, and real test-account reconciliation remain
unverified by this run.

## Conflicting and withdrawn batch IDs

A before-and-after test used real HTTPS, PostgreSQL, and MCP stdio. The
previous client put a conflicting request ID and a withdrawn ID on its retry
list. The corrected client recorded separate final outcomes with zero
retryable entries. An exact replay returned the original job, and a withdrawal
after acceptance returned that same job. The coordinator created no second
job or schedule for either refused request. Account batch history agreed with
MCP and exposed neither the earlier request's details nor its job link through
the conflicting entry. A separate account was denied batch access. The desktop
kept the new statuses after a restart. A muted headless Firefox fixture
exercised both interfaces, including the mobile withdrawn filter and retry of
the genuinely unconfirmed entries in a mixed batch.

The updated client also submitted ten CPU jobs that ran under gVisor and
returned verified peer-to-peer outputs. A separate account could neither
read the evidence nor collect those outputs. The Linux Cargo runs passed 49
server tests, 123 client tests, and 45 additional PostgreSQL tests.

## MCP output after authorization changes

Ten owner-funded CPU jobs ran under gVisor and returned checksum-verified
outputs through MCP. The verifier opened handles in the previous and updated
clients, then suspended the fixture account through the HTTPS administrator
console. The updated client denied subsequent chunk reads. Reactivating the
account restored access with its still-valid credential. Revoking the account's
consumer tokens through the same console also stopped further reads. The
previous client continued returning cached bytes after both changes. A
monitoring credential could follow the jobs but could not open outputs. The
123-test client suite also checked a two-chunk output, an account mismatch, and
a simulated coordinator outage. Already exported files remain under local
filesystem controls.

## Desktop download authorization and React unlock

The installed client now rechecks account authorization before each 256 KiB
response chunk. It stops sending when the coordinator denies access or cannot
be reached, or when the local session ends. Bytes already delivered to the
browser remain subject to local controls. A stream regression interrupted a
multi-chunk response after its first chunk and checked that the transfer slot
was released. A real gVisor result matched its verified checksum when opened
through the desktop route. Suspending that account blocked reopening it.

The first React screen replaces the installed workspace unlock form. The
muted Firefox fixture verified a wrong code, input clearing, keyboard focus,
and unlocking the existing workspace at mobile width. The pinned frontend
passed TypeScript and reproduced the embedded bundle from the npm lockfile.
The npm advisory scan reported zero findings on December 9. The existing
Rust-managed cookie and session checks remain the authorization boundary.
The rebuilt dashboard served the exact embedded asset with a same-origin
script policy. With that build, ten CPU jobs ran under gVisor and returned
verified peer-to-peer outputs. The Docker build context, package notices,
and SBOM were checked for the files required by the new frontend.

## React server account entry

The server now serves a pinned React 19, TypeScript, and Vite bundle for
password sign-in, signup, invitation acceptance, and scoped token entry.
The signed-in workspace continues to use its existing renderer. The
account forms clear secret inputs on submission and leave session
cookies and authorization to Rust.

Dedicated Firefox exercised these forms with synthetic credentials under
the console content-security policy. It verified keyboard sign-in,
rejected credentials, a dropped signup connection, secret clearing,
and the handoff after another tab switches accounts. The live HTTPS
server with disposable PostgreSQL served the exact compiled bundle and
enforced the same-origin mutation check, role separation, invitation
single use, and cookie revocation on sign-out. Identity-provider
token entry was covered with a synthetic issuer response.

The frontend type check and byte-for-byte bundle check passed. The
Linux starter archive contains the bundled licenses, and the server
SBOM records the npm runtime components and compiled bundle hash.

## Local MCP Stop with an interrupted operator connection

The provider supervisor accepts bounded operator connections concurrently.
Its local admission lock still protects Stop and Resume revisions. The
regression test held a partial Resume request open, acknowledged Stop on
another connection, and rejected the stale Resume when it arrived. It also
checked request size enforcement and kept cleanup unconfirmed until the
journal showed termination.

On the rebuilt Linux agent with the coordinator offline, the configured
operator issued MCP Stop over stdio while another local request was
incomplete. Admission closure was acknowledged in 6 ms in that fixture.
An unrelated process survived. A read-only session could not change
admission. A mismatched operating-system identity and stale Resume reviews
were also denied. The test suite exercised both MCP executables for tool
scopes, pickup filters, and batch validation with disposable credentials.

A second run kept the coordinator online and stopped a real running
gVisor CPU attempt through MCP with an incomplete local request still
open. PostgreSQL recorded signed termination evidence, fenced the old
attempt, and put the task back in the queue 117.35 seconds before the
original lease-recovery deadline. The test found no remaining workload
container or cgroup. This run verified requeue on one provider.

## Late result after a real provider disconnect

The current Linux gVisor fixture stopped the enrolled network-facing
agent during a running CPU workload. The local supervisor finished the
workload and saved its signed result while the coordinator still held the
original lease. When the default three-minute reconnect window actually
elapsed, PostgreSQL fenced the attempt and requeued the task. Restarting
the same agent replayed its saved result. The old attempt stayed fenced
and its receipt and pickup window remained unset.

The PostgreSQL credit regression also replays a correctly signed result
from the previous provider before and after the replacement is accepted.
Both replays leave the attempts, accepted task, holds, ledger, and
recorded evidence unchanged.

## Lean Docker packaging

On December 10, 2026, an isolated arm64 Linux engine imported two
synthetic release images. After both local tags were swapped, Compose still
created the coordinator and PostgreSQL containers from their verified IDs.
The test inspected each container's actual image ID and removed the fixture.

On the same engine, the restore check used a cached coordinator and the
pinned PostgreSQL 16 image. It restored a database dump, coordinator keys
and launcher credentials into fresh volumes. The original CA and admin password
worked over HTTPS. Replaying a grant of 1,250,000 microcredits preserved the
recipient, journal ID, transfer count and balance. The full release workflow
runs this check on the packaged images. [Backup and recovery](operations.md)

The Linux arm64 coordinator, desktop and provider images measured 35,171,337, 38,564,386 and 38,839,160 bytes respectively in Docker. Each runs as a non-root user with its own application binary. Cargo, Node and repository source stay outside the runtime images.

The coordinator Compose check verified private PostgreSQL networking, served the checked-in sign-in bundle over HTTPS, authenticated a synthetic administrator and preserved the account and CA across restart. The desktop Compose check verified its initial lock and local unlock flow. Each repository supplies `sh scripts/check-container.sh` for these packaging checks.

Container smoke checks matched each embedded inventory to the installed package's executable and notice archive. A separate Docker engine in a network namespace scanned the three tested image filesystems with the digest-pinned BuildKit scanner. The verifier matched each Debian SPDX subject to its exported OCI platform manifest. The attested builds reuse the source images' filesystem layers, which were compared after loading each archive. No release was signed or published.

On one disposable Linux arm64 VM, a separate integration test started all three packaged applications, paired two consumer accounts with the coordinator, and verified that the desktop served the expected workspace bundle. The enrolled provider ran ten distinct owner-funded jobs under the qualified gVisor CPU supervisor. MCP replay returned the original ten job IDs. The consumer verified all ten peer-delivered outputs. PostgreSQL recorded exactly ten attempts, all accepted. The measured total was 199,504 aggregate CPU microseconds, with zero owner-mode charges. The other account was denied access to job status, cancellation, execution evidence and saved output. Both accounts, the provider and the database used an isolated private bridge. This run covers a single host and CPU profile. [Image IDs, timings and output hashes](../evidence/README.md) · [MCP test commands](compute-tests.md)

The browser regression suite separately ran against labeled development fixtures in a dedicated headless Firefox profile. It exercised server sign-in, client batch filters and keyboard navigation. Focused tests loaded both Radix controls under the production browser policy. The TypeScript checks and byte-for-byte Vite rebuilds passed for both repositories.

## Local launchers and direct LAN transfers

On Linux arm64, `start-container.py --image` started the preloaded coordinator with PostgreSQL. The readiness request passed TLS verification using the generated CA. Repeating the command reused the PostgreSQL credential and preserved readiness. Four launcher regression tests also exercised refusal of remote Docker engines and public or wildcard binds.

On macOS, `start.sh` selected the preloaded desktop image through a local Colima socket, started it without fetching or building an image, and exchanged an unlock code for a browser session over loopback. The test used an ephemeral host port to avoid the running desktop service. Native Docker Desktop on macOS and Windows still require separate qualification.

The Rust LAN fixture transferred a result split across two chunks over veth links joining two independent Linux NAT gateways. It verified the decrypted bytes, both peers' signatures, the inbound forwarding counter, and the source-address translation counter. The receiver kept its published UDP serving socket open throughout the transfer. The test used two explicit private peer IP pins. It exercised the production Rust peer transport in isolated Linux namespaces. The client repository includes the test launcher in `scripts/test-peer-lan-netns.sh`.

The arm64 offline build stage compiled a small Rust and C program with pinned musl and Rust inputs, verified that it had no dynamic loader or shared library dependencies, and ran it. The client workflow `client-offline-images.yml` in the root GitHub workflows builds and checks installers on amd64 and arm64. Current static application installers still need full builds and release signing.

## Offline installer qualification

The coordinator release build now fingerprints the files admitted by its
Docker context. On the isolated Linux arm64 engine, the production Dockerfile
accepted the current checkout digest and rejected a mismatched digest in the
source stage, before Rust compilation. Archive tests also rejected an older
coordinator after its source file changed and rejected an image without the
release label. The cached executable predates the current console assets.
Fresh amd64 and arm64 release images still need full installation checks.

The versioned Docker server kit includes the coordinator and pinned PostgreSQL
image. Its actual loader imported two synthetic images into an isolated
Linux arm64 Docker containerd store and verified each image ID, platform, and
ordered filesystem layers. A repeat load reused both images. Fixture tests also
covered layer deduplication, a changed PostgreSQL index, a changed coordinator
index, filesystem identity mismatch, and a mismatched engine architecture.
The official PostgreSQL pin resolved to exact OCI manifests for Linux amd64 and
arm64. No fresh production coordinator archive was assembled in this test.

Both repositories passed the signing suite with temporary Ed25519 keys on
macOS. The server suite also passed with Linux OpenSSL. The tests verified the
exact expected archive and rejected a substituted artifact, modified data,
untrusted key, or ambiguous signed filename. A separate test signed the
synthetic server archive, verified it with the exact basename before extraction,
and rejected a changed archive using the same signature. Existing historical
development signatures still verify by their exact filenames.

The current macOS launcher started a cached Linux arm64 client image through
the local Colima socket on a unique loopback port. The client's unlock endpoint
returned HTTP 204 with its session cookie. Cleanup removed the test project.
Launcher regression suites passed 9 checks on macOS and 11 on Linux. The
Windows-specific checks require the Windows runner. The private qualification
workflow now stages one desktop kit for native amd64 and arm64 Linux launch
checks. The desktop packager produced the same ZIP hash after fixture file
timestamps, modes, and timezone changed. Offline image tests rejected missing,
changed, duplicate, and symlinked project licenses. A full new release build
and actual Windows and macOS Docker Desktop
qualification are still due.

[Offline server installation](container-bundle.md) · [Release signing](release-readiness.md#sign-and-verify-an-offline-release)

## Source builds and competing tags

On December 10, 2026, the coordinator, desktop client and provider source
launchers each selected their original image after a second build replaced its
tag. All six checks ran on native Linux arm64 using Buildx 0.31.1 and Compose
5.0.2, once with the classic store and once with the containerd store. Compose
created a container by the recorded ID. Reading a file from that container
confirmed it contained the first build's contents. The tests used small
scratch images and kept Buildx's default provenance settings.

Run the same check on a local Linux Docker Engine from the server repository:

```sh
python3 scripts/check-source-build-images.py --client ../client
```

Omit `--client` to check only the coordinator. A full release build, the
signature on its archive, and workload execution have separate checks.

## Docker runtime size regression checks

The December 10, 2026 Linux arm64 check measured 113,389,488 bytes for the
cached coordinator, 121,632,167 for the cached desktop and 122,017,223 for
the cached provider. These are regular files in the unpacked Docker
filesystem, excluding volumes. The size check accepted all three at the
configured ceilings and rejected all three under a deliberately lower
64 MiB ceiling. The full desktop and provider smoke script also passed
against the cached images, including a local desktop unlock and the
provider CLI check. These images are from the prior audit build.
[Release size limits](release-readiness.md#source-and-security-checks)

## Native Docker build provenance

On December 10, 2026, the real BuildKit source stages for both repositories
accepted fingerprints from the current checkout and rejected a stale value
before starting Cargo. The client fingerprint now covers the provider's
final image recipe and the desktop image import script.

In a disposable Linux arm64 Docker engine, the pinned scanner and BuildKit
exported SPDX package evidence and SLSA v0.2 provenance for a cached
coordinator filesystem. The verifier matched both statements to the selected
platform manifest and confirmed the filesystem layers after Docker import.
This verifies the provenance parser and native exporter together. The
attestation covers that fixture build.
[Offline release evidence](container-bundle.md)

## Linux desktop upgrade

On December 10, 2026, the native Linux arm64 installer check upgraded a
historical desktop kit to a test kit containing a freshly compiled CLI and
the current launcher. Compose selected a different immutable image and
container. The upgrade kept the same project-owned peer volume and
preserved a random 32-byte test file. The replacement rejected the old
unlock code, opened a new loopback session, and invalidated its credentials
on restart. The newer test image was built with the pinned Debian base and
a stripped development binary. Static production kits and native macOS and
Windows upgrades have their own qualification runs.
For the desktop upgrade check, see **Assemble offline release kits** in the client repository’s `DOCKER.md`.

The installer check now verifies continuity for both the peer signing and
result-encryption identities. Fresh Linux ARM64 Docker daemons using the
containerd and classic image stores upgraded an earlier test kit to a stripped
native development build of the current desktop. The upgrade and a subsequent
restart preserved both public keys and rotated the local unlock credentials.
The check reads only public keys and reports only whether they match.

## Docker health and graceful shutdown

A fresh network-isolated Linux ARM64 Docker engine installed a test-signed
server kit containing the current optimized coordinator binary and the pinned
PostgreSQL image. The coordinator became healthy, rejected an incorrect TLS
name, became unready when PostgreSQL stopped, and recovered after PostgreSQL
restarted with the same coordinator container. Compose stop returned exit code
zero. Restart and database restore preserved the original CA, administrator
sign-in, and the idempotent ledger grant. The release footprint check accepted
the shell-free coordinator under its 64 MiB budget.

Focused native Rust tests also checked certificate identity over loopback,
rejected untrusted or incorrect readiness responses, and confirmed that an
active HTTPS response can finish during shutdown. An overlong request was
cancelled at the test deadline. The desktop HTTP probe passed its own test for
a successful response and rejection of redirects and a missing listener. A
separate Linux ARM64 Docker upgrade installed a fresh desktop development
build. The updated launcher verified the local HTTP response before revealing
the unlock code, and both peer identities survived upgrade and restart.

## Coordinator trust and desktop lifecycle

The Linux ARM64 server kit installed with an empty Docker image store.
The first successful launch recreated only the coordinator with the verified
CA pinned in its Docker configuration. Its immutable image rejected missing
and mismatched CA files without a database connection. Two focused Rust
tests passed, and the full Docker check restored the original PKI, PostgreSQL
account, administrator sign-in, and idempotent ledger grant.

The Linux ARM64 desktop development kit upgraded an earlier installer and
unlocked the local UI. With the extracted image archive temporarily unavailable,
the public launcher stopped the client and removed its container while keeping
the peer volume. Reinstalling preserved both public peer identities and
invalidated the earlier local session. The Windows regression is part of
the existing Windows CI job. Native macOS and Windows Docker Desktop
qualification remains pending.

## Signing the tested Docker kit

Both release signers require the recorded qualification checksum for each
artifact. Tests in each checkout rejected stale, missing, malformed,
duplicate, and unexpected checksums without publishing release metadata.
They also signed and verified a two-archive fixture.

A fresh Linux ARM64 server kit rejected a wrong checksum, passed the offline
Docker install and PostgreSQL restore checks, and retained checksum
`6da41128fa27b3dd3aa4c649a059088f4c401b59847e965ed7dbac37dfe1513d` in
the private handoff directory. The handoff was sealed and verified with a
second disposable test key.

The checked-copy install step passed nine release-manifest tests in each
checkout. The tests cover digest and signature failures, private destination
permissions, no overwrite, and a source file replaced after verification.
An empty Linux ARM64 Docker engine installed the staged server archive
(`b003658d3850b403ffda42602f365ee7296c10ebb939e6ceade83593776612b4`)
and restored PostgreSQL, HTTPS identity, and administrator access. A Linux
ARM64 desktop development kit installed from its staged ZIP after the original
was replaced. Upgrade and reinstall preserved the peer volume and both peer
identities. Both kits used disposable signing keys. Windows staging and the
production desktop static build still require native verification.

On Linux ARM64, both packagers produced byte-identical release archives from
the same coordinator and PostgreSQL images. The SHA-256
was `18e7245c970113782a32239fd84a5423855d30b53cc338bbb991040b3a07930`.
Streaming avoided a 347,463,680-byte `images.tar` scratch file. The test-signed
kit passed offline install, authenticated HTTPS, and PostgreSQL restore on
both empty Docker classic and containerd stores. The packager suite also
verified byte equality at tar padding boundaries, rejection of an input
changed after planning, and the final archive-size limit.

Keeping original compressed OCI blobs reduced the extracted `images.tar`
from 347,463,680 to 132,270,080 bytes for the same Linux ARM64 coordinator
and PostgreSQL inputs. The compressed distribution also fell from about 133
MB to 131 MB. The comparison verified matching image configs, filesystem
layer hashes, and original SBOM and provenance receipt. The packager test
checks that an oversized expanded image still fails the archive budget.
The compact format uses manifest-digest tags. The same test-signed kit
passed cold installation, PostgreSQL restore, and upgrade from the earlier
config-tag format on both native ARM64 Docker stores. Each upgrade preserved
the existing PostgreSQL account and TLS CA and kept both generations of
image tags available. The qualified test archive SHA-256 was
`772d632de5266e92213f8162fd44ef23dc60e96d31a3cf16a44443ffd843a520`.

The launcher now passes the saved CA as an explicit coordinator startup
argument and checks the CA fingerprint before probing the published endpoint.
Twenty launcher tests passed, including rejection of a different CA serving
valid HTTPS for the same hostname. Both fresh Linux ARM64 Docker stores
retained the argument in the running container configuration. The coordinator
rejected missing and mismatched CA files before PostgreSQL access. The
test-signed kit also passed restart and PostgreSQL restore. Its SHA-256 was
`2a61cae0f0121953b8626d111d9b2765f08b0fd72296434c7d47e5df70f695a3`.

The Linux ARM64 desktop development kit passed upgrade and reinstall after
the qualifier began discarding its private ZIP snapshots immediately after
extraction. Extraction tests verified that replacing the supplied ZIP after
checksum validation cannot change what is extracted from the snapshot.

Client offline builds now validate the image archive in the private build
directory. Universal ZIP assembly keeps incoming image snapshots one at a
time and publishes only after both images pass validation. In a synthetic
two-architecture package, each compressed image was about 8 MiB. The build
made no extra snapshot of its archive, and ZIP assembly held only one image
snapshot while writing the kit. Repeated assembly produced identical bytes.
Docker classic and containerd loaded the ARM64 fixture from the ZIP and
executed it by the verified image ID. An isolated Buildx export also exercised
the in-place validation and publication path on containerd. The fixture tests
archive handling. Native qualification of the production static client remains
open.

The desktop installer check now compares the host and local Docker engine
architectures before launch. Its cold-install mode requires both packaged
image IDs to be absent before testing. On native Linux ARM64, Docker classic
and containerd both refused the preloaded development image, then imported
the same verified ZIP after the image was removed. Unlock, upgrade, session
expiry, and peer identity preservation passed on both stores. The test-signed
GNU development ZIP had SHA-256
`1c308701ed1a8b7f3bd766b940392138e505612b00a9bad91c88aa3b1017b213`.
This development-kit trial left native Docker Desktop and the static build
untested. The Linux ARM64 static trial appears below.

The signed desktop installer extracted only the ARM64 files from a universal
development ZIP with both architecture images present. Its installation
directory used 42,350,304 bytes, compared with 101,966,830 bytes for the previous
staging and full extraction steps on the same ZIP. The test used a GNU Linux
ARM64 application image and a temporary release key. Its ZIP SHA-256 was
`ef579d2832eec60f81ca435031ae8701902ad1a10e517fdc1da7e2d0abf13d0c`.
Both the classic and containerd image stores cold-imported it and passed
loopback unlock, upgrade, session rotation, removal, and reinstall. Both
preserved the client volume and public peer identities. The Linux packaging,
signature, and launcher suites passed 75 tests, with two environment-specific
checks skipped.

The Linux ARM64 optimized desktop build with the provider feature disabled
had 379 normal and build-time Cargo packages, compared with 395 for the
combined feature set. The stripped desktop executable measured 23,943,704
bytes, compared with 24,271,384 bytes for the same source with provider
support compiled in. Both executable-bound SBOMs matched the packaged
binary hashes. Bollard and NVML appeared only in the provider inventory.
The test-signed desktop development ZIP cold-installed on the containerd
image store, upgraded a prior installation, and preserved identity through
uninstall and reinstall. The provider image exposed its local control and
worker-health commands. This experiment used native GNU Linux builds.
The final source passed five desktop-only MCP tests and seven MCP tests
with the provider feature enabled.

The client BuildKit context check now runs Cargo against the exported
workspace manifests. The provider's `check-stop` example has an explicit
source path so Cargo can parse the filtered context without that test file.
The native check verified 148 included inputs and 13 excluded fixtures.

A native Linux ARM64 build ran the production static desktop build and
packaging scripts with the pinned Rust 1.95.0 and Debian musl inputs. The ELF
had neither an interpreter segment nor shared-library dependencies. The
Scratch runtime exported 23,321,384 bytes of files, and the reproducible
single-architecture kit was 9,853,417 bytes. Its test-signed ZIP SHA-256 was
`29d5c3ee733660e2447e517eb0ffc9d7cd4ed4360e78c400c24ea635a56291c1`.
Both Docker image stores cold-imported this exact ZIP and passed loopback
unlock, upgrade, removal, and reinstall with the peer identity preserved.
The runtime export contained no shell, Cargo, or Docker CLI.
The installer and packaging regression suites passed 57 tests. This
qualifies the Linux ARM64 installer and Scratch image built with a test
signing key. The test exercised local unlock and peer state preservation.

The provider launcher tests verified that a repeat launch skips importing a
matching cached image and still rejects a changed archive. The Windows
launcher test covers a literal kit folder containing brackets. The
PowerShell test still requires a Windows runner.

The same test-signed ARM64 kit also passed a [complete CPU job through its bundled MCP launcher](#test-signed-scratch-desktop-on-linux-arm64).

## Provider helper health and client image limits

An earlier static AMD64 provider binary failed `gpu-inventory` before it
reached the driver. The hash-verified binary ran as a non-root process in a
bounded QEMU probe and reported that dynamic loading was unsupported. The
current static build excludes NVML. The locked Cargo graph confirms this for
both Linux musl architectures and retains NVML for both GNU architectures.
The provider release smoke now requires a clear CPU-only inventory diagnostic
from the packaged helper. The current static executable and physical GPUs
still need native qualification.

An isolated Linux ARM64 Docker daemon ran the shell-free provider image and
current native supervisor. The launcher's Compose preflight command passed. Pausing the
supervisor process made Docker report the provider unhealthy, and the
in-container probe exited on its two-second deadline. Resuming the supervisor
restored health on the same container. The local check stayed healthy during
a coordinator outage. The test shortened only Docker's probe interval and
retry count.

After the coordinator returned, the provider ran an approved CPU workload in
gVisor and the submitting account retrieved a hash-verified result through
MCP. A second account could neither read the trace nor open the result.

The client image check verifies and counts every uncompressed layer against
a 96 MiB cap. The ARM64 Distroless development images passed at 85,689,856 bytes
for the desktop and 88,303,616 bytes for the provider. The merged filesystem
checks and local desktop unlock passed on those images. Focused fixtures
exercised classic Docker archive layout, gzip OCI blobs, hidden bytes from
deleted files, and layer substitution rejection.

## Runtime logs and interrupted writes

Effective Compose configuration pinned compressed local logging for the
desktop, provider, native starter PostgreSQL, and both services in the
container coordinator kit. In a fresh Docker 29.2.1 daemon with `none` as
its default logging driver, a synthetic service ran with the native
PostgreSQL service's settings. A 16 MiB output stream produced a current log
and one compressed rotated log. `docker logs` returned the recent marker,
and the oldest marker had rotated out.

Ten native Linux ARM64 Rust tests passed, covering interrupted provider policy
staging, desktop download quota recovery, and the existing consumer tests.
The fixtures preserved the provider's committed policy and stop marker, an
active writer's staging file, previously verified downloads, and unrelated
file names. These checks required no production VM or GPU hardware.

## Cached ARM64 image tests

An isolated native Linux Docker daemon ran a cached desktop image with the
current launcher. The first launch imported the archive once. A second launch
kept the same container without another import. Changing the archive bytes
caused the launcher to reject it before contacting the running container.

The coordinator packager measured 116,432,384 uncompressed layer bytes in the
cached ARM64 coordinator image re-exported with BuildKit evidence. The normal
128 MiB limit accepted it. A test limit one byte below the measured size
rejected it. These cached images are test fixtures. Release qualification uses
the current source image and the exact archive that will be signed.

## Current Linux arm64 coordinator runtime

### Source-built client images

The ARM64 desktop and provider final stages passed the shell-free image check
with freshly compiled, stripped GNU debug executables. Both filesystem images
matched the signed upstream distroless base's 21 layer digests. The desktop
measured 84,191,787 regular-file bytes and the provider measured 86,805,067.
The equivalent earlier Debian slim fixtures measured 121,632,167 and
122,017,223 bytes. Neither new source image shipped a shell, build tools, or
the other role's executable. Each source image has a 96 MiB runtime budget.

The native Linux desktop passed the loopback unlock workflow. Starting it
with an interrupted first-run identity in its named volume recovered the stage
and preserved both public identities on restart. The two focused Rust tests
also passed, including concurrent initialization and preserving damaged active
identities for recovery. These runs used the source-built image path. Offline
Scratch kits and native macOS and Windows installs have separate checks.

The source-built provider ran one approved CPU line-count job through the gVisor
host helper on a private Docker bridge. The paired MCP client collected the
verified output. An unrelated account could neither read the execution evidence
nor fetch that output. The provider container ran read-only with capabilities
dropped. This run did not exercise GPU execution.

### Offline desktop archive format

The client assembler produced byte-identical archives from the same root
filesystem after its file timestamp changed. The existing release verifier
accepted AMD64 and ARM64 evidence fixtures and checked the executable, SBOM,
uncompressed layer hash, and image IDs against the archive.

Two distinct synthetic ARM64 images used the canonical desktop tag. Fresh,
network-isolated Docker engines loaded both images using the classic store and
the containerd store. In each engine, both images still ran by their recorded
immutable IDs after the second load. The fixture entry points returned 42 and
43, respectively. This checks Docker archive compatibility and image selection.
The fixture entry points are small static binaries. Full static desktop builds
and operator-signed kits remain separate release checks.

The provider now uses the same Scratch archive writer as the desktop. The pinned
Linux toolchain inspected two static AMD64 provider fixtures with GNU `readelf`,
packed them with the production root filesystem builder, and passed both
archives through the release evidence verifier. Fresh Docker 29.2.1 engines
using the classic and containerd stores loaded both under the canonical
provider tag. Each immutable ID still ran the correct fixture after the tag
changed. The fixtures checked effective UID 10001 and the argument count for the
provider invocation, and Docker readback confirmed the exact configured command.
These runs used AMD64 emulation on ARM64. The production AMD64 binary, native
provider installation, and physical GPU execution require separate qualification.

Direct gzip output produced the same decompressed archive bytes and OCI IDs as
raw assembly. The directly compressed ARM64 desktop and AMD64 provider fixtures
loaded and retained their immutable image IDs in isolated Docker. The provider
fixture ran under emulation. For the historical ARM64 image measured here, the
build avoided an intermediate 7,843,840-byte image tar and released the
18,831,360-byte exported root filesystem before verification. The on-disk image
payload is unchanged.

### Cold offline Linux ARM64 kit

The sealed ARM64 test bundle installed into an empty Docker engine in a network
namespace with no external access. Packaging verified the cached PostgreSQL
index against the Compose pin, then verified the native manifest, config, and
layer hashes. The bundle used the signed upstream distroless base and the tested
native coordinator binary. The smoke run passed initial setup, HTTPS admin
sign-in, restart, and PKI and PostgreSQL restore. Replaying the original
contribution grant after restore preserved one transfer and the existing balance.

The archive was 132,905,112 bytes. The test signer and private handoff both
verified SHA-256 `063ecf95ab722c711655c166c97bc8d500b7f1244f842cb5b4ec701811d5bd8b`.
The handoff retained only the archive with owner-only access. The signing key
was disposable and the fixture was removed after qualification. Production
signing still requires the trusted operator key.

### Shell-free runtime

A freshly compiled Linux ARM64 coordinator ran in the checked-in distroless final
stage. Its 21 base layer digests matched the platform image from the signed
upstream distroless index. The pinned BuildKit scanner produced valid Debian
package evidence and SLSA build provenance. The unpacked application image
measured 54,387,598 regular-file bytes, about 52 MiB. The previous Debian slim
fixture measured 113,323,952 bytes, about 108 MiB.

The smoke test checked the local startup command, standard-input administrator
setup, TLS sign-in, database restart, and PKI and PostgreSQL restore. The image
has a 64 MiB runtime and uncompressed layer budget. The native smoke run
qualified ARM64. Linux AMD64 requires its own build and runtime check.


The restore test now exports and imports the coordinator PKI with `docker cp
--archive`. In a disposable Linux ARM64 engine, the restored named volume
retained every PKI entry's contents, owner, and mode. The restored coordinator
authenticated the original console account over HTTPS using the original CA.
Replaying the test project's grant kept one transfer and the original balance.
The test used real PostgreSQL and a native coordinator executable. That run used the previous Debian slim runtime.

On December 10, 2026, a fresh optimized coordinator built offline with
Rust 1.95.0 from the current source and embedded UI. The tested executable
SHA-256 was `7b01853e9c7693b4f01b38252956b4578f44ed745592a3821390aa699459fa2f`.
The runtime measured 35,171,318 bytes, as reported by Docker image inspection.
It used the pinned Debian base and the final instructions from the
`Dockerfile`, with the fresh executable, CycloneDX inventory and dependency
notices staged from the warm native build. The external PostgreSQL image is
measured separately. This runtime test used a staged image. The full
multi-stage OCI export and signed offline release remain separate checks.

The coordinator smoke test verified the unprivileged, read-only runtime.
The image shipped the Rust executable and notices, with Cargo, Node, Python,
and source files absent. The service had no Docker socket. HTTPS served
the embedded frontend, and the restored instance used the original CA and
PostgreSQL account. Replaying a contribution credit grant preserved one
journal, one transfer and the original wallet balance.

A second fixture upgraded a running installation from the previously
built coordinator and reverted it using the exact prior image ID. Both
images had the same 64 applied migrations. The CA, PostgreSQL container,
account and settled credit grant survived the round trip. The upgraded
image served the checked-in frontend byte for byte. For rollback across
a schema change, restore the matching database snapshot.
[Container smoke test](../scripts/check-container.sh) ·
[PostgreSQL restore check](../scripts/check-container-restore.sh) ·
[Upgrade and rollback procedure](operations.md)

## Docker install relocation

On the disposable Linux arm64 engine, two release directories targeted the same
new Compose project. The first used preloaded coordinator and PostgreSQL
images. The concurrent launcher waited for the first and refused to create new
credentials once the named volumes existed. It left the second directory
without credential files. It also rejected a complete credential pair from a
different installation without replacing the running coordinator. After a clean
shutdown and an owner-only copy of the existing credentials, the second
directory started successfully. An HTTPS
readiness check accepted the original CA, the CA file matched byte for byte,
and PostgreSQL retained the synthetic account created before relocation.

Seven launcher regression tests cover the remote-engine and bind guards, complete
and partial state, Docker inventory failure, and a mismatched credential pair.
This relocation test used the
same previously built application image in both directories. Migration and
rollback across release versions still require separate validation.
[Docker operations](operations.md#move-a-docker-installation-to-a-new-release-directory)

In a separate disposable Docker project the launcher recorded a healthy first
installation and preserved the CA bytes on restart. After deliberately removing
both test volumes, the launcher returned a recovery error before creating any
containers or replacement volumes. This check used a cached coordinator image
and the current launcher. Automated coverage for the host record, missing
volumes and restored credentials lives in the
[launcher tests](../scripts/test-start-container.py).

## Desktop ZIP startup

A muted headless Firefox session loaded the desktop HTML and scripts with the
production content security policy against synthetic loopback responses. The
initial page load and reload made no request for the 32,665-byte ZIP library.
An injected failure on the first library request made no result-pickup request.
The next collection shared one library request across concurrent callers and
produced a ZIP whose manifest and output matched the fixture. A separate ZIP
rebuilt from saved files after reload also matched. The fixture exercised the
browser behavior with synthetic results.

## React and TypeScript workflows

The server invitation workspace and installed client pairing flow passed strict
TypeScript checks and isolated Firefox tests using synthetic accounts. The
browser checks covered issuing, replacing and revoking invitations, clearing a
revealed code on navigation, and recovering pairing after an interrupted request.
The [desktop](../evidence/README.md) and
[mobile](../evidence/README.md) images
show the invitation history after the code was cleared.

A separate test used HTTPS and PostgreSQL in a disposable Compose installation.
It verified invitation issue, code replacement, revocation and history through
the authenticated Rust API using the locally cached application image.
See [the contract test](../scripts/check-container-console.py) and the
[browser verification commands](interface-rollout.md).

The server React entry is now 246,297 bytes, down from 270,943, and the client
entry is 250,222 bytes, down from 274,170, before transport compression.
Replacing the sign-in selector with native radio buttons and the batch filters
with native toggle buttons cut both package inventories from 19 to three.
React, React DOM, and Scheduler are the three shipped npm packages. Both
TypeScript checks and byte-for-byte Vite rebuilds passed on Node 24.20.0
with the tightened 256 KiB limit. Isolated Firefox verified keyboard and
focus behavior with synthetic accounts and a ten-job batch. Some dashboard
workflows still use JavaScript modules.

A fresh test-signed Linux ARM64 server kit
(`30bcf0f1a879c84eb203a867836c6bdf40608830d57aa279f7f3acca9346132a`)
served the exact bundle over HTTPS and passed the new Docker SBOM check plus
PostgreSQL backup and restore. The Linux ARM64 desktop development kit
also passed signed staging, unlock, stop, removal, and reinstall with both
peer identities preserved.

Billing scripts now load on demand. Cold server sign-in and Jobs avoided two
requests and 27,017 uncompressed bytes after including loader changes. The
client workspace avoided two requests and 26,329 uncompressed bytes. Isolated
Firefox tests with synthetic data checked download retries, navigation during
the retry, usage filtering, and reuse on later visits.

Firefox exercised the server builder with different inputs and FLAC parameters for two tasks, a failed refresh, and a lost submission acknowledgement. In the installed client fixture a replacement file could not resume the original batch. Retrying with the original bytes and receipt ID recovered the two valid entries out of three. These browser journeys used synthetic pool data.

## Private LAN connections

The Linux ARM64 peer deadline suite passed 19 tests, including real QUIC
connections carrying synthetic artifacts in an isolated network. Expired
permits, permits issued to a different receiver, and permits signed by a
different key yielded zero application bytes and no admission evidence for
fresh or resumed reads. The same paths delivered the expected bytes with a
current permit. A separate test resumed persisted chunks after a disconnect
and reported the delivered range.

The Linux arm64 client library connected to a real loopback HTTPS endpoint using its supplied certificate. In an isolated network namespace the same production HTTP client refused a hostname with both loopback and TEST-NET addresses. The namespace had no external network route. Two private NAT gateways then carried an encrypted, chunked result through the production QUIC peer endpoints. Both receipt signatures were verified. This exercised the source-built client library and host-side transport. Native Docker Desktop forwarding and the operator's own router still need separate checks. In the client repository, run `scripts/test-peer-lan-netns.sh`.

The server served the exact checked-in builder and workspace JavaScript over HTTPS from a source-built Linux executable backed by PostgreSQL. A synthetic consumer signed up, read its job history, and received an admission denial for an unpublished template. The scoped identity HTTP test also passed for both consumer roles, suspension and revocation.

The installed Docker MCP launcher ran against a source-built Linux desktop and current PostgreSQL coordinator. A read-scoped credential listed jobs and could not cancel one. A separate job-scoped credential registered text with the paired peer, submitted one owner-funded CPU job and recovered its original ID on replay. The launcher rejected a changed origin, another account and both wrong-scope credential combinations. The full execution and pickup test appears below.

The Automation screen generated both Codex TOML and generic MCP JSON. The installed Codex command parsed both TOML entries copied from the browser. See `evidence/docker-automation.png` in the client repository. [Verification scope](../evidence/README.md)

The macOS source launcher also started a cached image by immutable ID while old release archives were present in the checkout. A real loopback session unlocked successfully through Colima. This check used Linux containers on macOS. Native Docker Desktop and Windows installation still require qualification.


## CPU execution and pickup through the installed Docker MCP launcher

On December 10, 2026, a paired Linux arm64 desktop and an enrolled Linux provider ran on an isolated Docker bridge in Colima. The coordinator, client and agent used the current source executables mounted read-only into cached runtime images. A real gVisor profile check ran before dispatch.

Restarting the desktop kept the account binding and peer identity. A fresh monitoring session could read jobs immediately. An attempt to register a new input returned `input_peer_unavailable` with instructions to reconnect. PostgreSQL’s artifact count stayed unchanged. Reconnecting the desktop enabled input registration again.

Through the installed launcher, the submitting account registered an input, replayed its batch, followed the job through delivery and retrieved the decrypted result in a chunk. The independent expected line and word counts and SHA-256 matched. The Rust trace verifier validated the publisher and dispatch signatures, supervisor execution record, both peer transfers, and consumer acceptance against trusted fixture keys. The recorded attempt used 16,947 aggregate CPU microseconds. PostgreSQL contained one job, one accepted attempt, zero holds and zero ledger transfers for this owner-funded run.

The ordinary nonroot Linux client suite passed 90 tests and skipped 13 environment-specific tests. Eight Python harness tests passed.

### Test-signed Scratch desktop on Linux ARM64

A second isolated run installed the exact 9,853,417-byte ARM64 ZIP documented above and used its bundled MCP launcher and static desktop executable. The coordinator and enrolled provider used fresh Linux ARM64 fixture builds. The gVisor probe passed host-file, runtime-socket, network, tenant-file, and CPU-only device isolation checks before dispatch.

The client replayed a batch submission and got the original job ID. After restart, the read-only session could see jobs and remained unable to submit. An input registration before reconnect returned `input_peer_unavailable` without creating an artifact row. After reconnecting, the desktop verified the expected output over the direct peer connection. The independent trace verifier confirmed the dispatch, publisher, supervisor, both peer transfers, and the consumer's acceptance.

The workload used 16,717 aggregate CPU microseconds. PostgreSQL contained one job and one accepted attempt, with zero holds, ledger transfers, or journals for this owner-funded run. Native AMD64 and NVIDIA execution, native Windows and macOS Docker Desktop, and production signing still require release evidence.

[Verification scope](../evidence/README.md)

### Test-signed Scratch provider on Linux ARM64

The static ARM64 CPU provider kit was reproducible and measured 10,127,395 bytes. Its Scratch runtime contained 23,718,279 bytes of regular files with a single agent executable, the project license, dependency notices, and the executable-bound SBOM. Both fresh Docker image stores imported the signed kit and staged the native helper. The staging check confirmed that repeating extraction preserved the existing helper and that the static kit reports GPU inventory as unavailable.

In the isolated job test, the same packaged agent ran as the host supervisor and as the unprivileged Docker provider. The packaged launcher reused an unchanged running provider and preserved its peer identity. With the previously qualified Scratch desktop and a disposable PostgreSQL coordinator, it completed one real gVisor CPU job and delivered the verified result directly to the client. The attempt measured 16,653 CPU microseconds. PostgreSQL recorded one accepted attempt and no payment or credit movement for the owner-funded run. The test used a disposable signing key and an isolated Compose network.

[Verification scope](../evidence/README.md)

### Static Scratch coordinator on Linux ARM64

The new coordinator runtime contains 15,815,667 bytes of files, down 70.9% from the previously measured 54,387,598-byte Distroless runtime. The 120,288,718-byte test-signed kit also carries the separate pinned PostgreSQL image. The coordinator packager enforces a 32 MiB ceiling and verifies the architecture, static executable, lockfile, SBOM, and notices. BuildKit exported the Scratch stage with its SPDX and provenance bound to the selected image manifest.

The final Dockerfile compiler commands ran in the pinned native builder against the checked source allowlist. The resulting executable and SBOM were byte-identical to the runtime used in the signed kit. Fresh, network-isolated classic and containerd Docker stores both passed installation, HTTPS admin sign-in, the invitation lifecycle, rejection of wrong or missing CA pins, graceful restart, and PostgreSQL and PKI recovery. Replaying the contribution grant after restore preserved one transfer and the original wallet balance.

[Verification scope](../evidence/README.md)

### Full coordinator Docker build on Linux ARM64

Docker Engine 29.2.1 with BuildKit 0.27.1 built the coordinator directly from the
complete Dockerfile. BuildKit generated SPDX and SLSA statements bound to the
selected Scratch manifest. The executable hash matched the earlier coordinator
build. The runtime holds 15,815,667 bytes of regular files, with a 32 MiB limit.

The 120,288,599-byte kit includes pinned PostgreSQL and used a disposable release
key. Fresh classic overlay2 and containerd overlayfs stores passed offline
installation, HTTPS sign-in, CA-pin rejection, restart, and PostgreSQL restore.
A replay after restore preserved a single contribution journal and transfer.

The exact coordinator kit also ran with the test-signed desktop and provider kits.
The desktop submitted one approved gVisor CPU job through MCP and retrieved the
verified output directly from the provider. The attempt used 15,215 aggregate CPU
microseconds. PostgreSQL recorded one job, one accepted attempt, and zero holds or
ledger entries for the owner-funded run. Submission replay reused the job ID.

[Verification scope](../evidence/README.md)

### Pinned release builder on Linux ARM64

The release workflow's pinned BuildKit 0.35.2 `docker-container` builder and Syft
scanner generated SPDX and SLSA v1 evidence tied to the selected manifest. The
tested kit used the exact cached PostgreSQL image pinned by Compose. Its
coordinator contained 15,815,667 bytes of regular files.

Classic overlay2 and containerd overlayfs both passed offline install, signed-kit
restart, and PostgreSQL restore. Both stores also ran the archive identity test,
which reloads the same digest and verifies Compose after retagging images.

The same signed build accepted one owner-funded gVisor CPU job through MCP. The
desktop retrieved one verified result directly from the provider, with 18,233
aggregate CPU microseconds and zero charges. Replaying the submission reused the
job ID.

[Pinned BuildKit verification](../evidence/README.md)

### Integrated Scratch CPU deployment on Linux ARM64

The test-signed coordinator, desktop and provider kits ran together in a
fresh Docker containerd image store inside an isolated Linux ARM64 VM.
The coordinator kit supplied the PostgreSQL image. The harness checked
all three running executable hashes against the qualified kits. The three
downloads total 140,269,530 bytes including PostgreSQL. The three application
filesystems contain 62,855,330 regular-file bytes combined.

The desktop MCP launcher submitted one owner-funded `line-stats` job. The
provider ran it with the qualified gVisor CPU profile. The desktop received
the result directly over the private peer connection and verified its hash.
The independent trace verifier confirmed the dispatch, publisher approval,
supervisor execution, peer transfer and consumer acceptance. PostgreSQL
recorded one accepted attempt with 16,800 measured CPU microseconds and no
charge, hold or ledger transfer. Replaying the submission kept the same job
ID. After a desktop restart, monitoring remained available and input
registration required reconnecting the peer. Relaunching the unchanged
provider preserved the running container and peer identity.

The harness used a private test topology for all three services. The
individual kit receipts cover cold installation through the standard launchers.
This run qualifies the owner-funded Linux ARM64 CPU workflow for the listed
artifact hashes using disposable signing keys.

[Verification scope](../evidence/README.md)

[Verification scope](../evidence/README.md) · [Run the installed desktop check](compute-tests.md#verify-the-installed-docker-mcp-connection)

## Contribution-credit reconciliation

These earlier results used the manual grant workflow before migration 67.

On native Linux x86-64 with Rust 1.95.0 and an isolated PostgreSQL 18.3
instance, 58 default coordinator tests and 48 PostgreSQL integration tests
passed. Coverage includes concurrent claims, budget enforcement, hold release
on failover, rejection and replay, and statements for both parties to a paid
CPU attempt. The credit tests also checked grants with a reused operation ID
and settlements in both directions between two accounts.

The operator CLI passed against a consistent ledger, reported a deliberately
incorrect hold, and passed again when the fixture corrected the hold. A Rust
property test checked that `cpu-v2` preserves fractional value across changing
rates and keeps each charge within its reservation. Formatting and Clippy
passed for the coordinator and the changed client tests.

The tests changed CPU time by one microsecond and separately changed the
saved carry by one millionth of a microcredit. Both checks detected the
error while every wallet still balanced. Concurrent retries of the same
grant produced one transfer.

A dedicated Firefox session checked web and desktop usage details with
labeled demo data. Both displayed grants, earnings, spending, measured CPU
time, frozen rate, final charge and exact carry fractions. The desktop
breakdown stayed open after refresh and fit a 390-pixel viewport.

### Two real CPU batches

Each run used a fresh private Docker network, PostgreSQL 16.16, a synthetic
10-credit grant and two line-count jobs submitted over desktop MCP. The
Linux ARM64 VM used gVisor and cgroup v2. Ubuntu built the current Rust
executables, which were mounted read-only in the control containers from
earlier test kits. Release archive packaging needs separate verification.

| CPU time (µs) | Rate (microcredits per CPU-second) | Settled (microcredits) | Carried (microcredits) |
| ---: | ---: | ---: | ---: |
| 33,674 | 25,001 | 841 | 0.883674 |
| 34,377 | 1 | 0 | 0.034377 |

All four outputs and signed traces verified. Replaying the acknowledgments
left two accepted attempts in each pool. The first pool recorded one grant
and two payments. The second recorded one grant and retained the fractional
value for future work. Both had zero outstanding reservations. Reconciliation
passed before dispatch, after replay and after a coordinator restart.

[Measured CPU time, charges and executable hashes](../evidence/README.md)

[Run reconciliation](billing.md#reconcile-contribution-credits)
