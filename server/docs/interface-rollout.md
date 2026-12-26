# CoreKarma interface rollout

## Launch and inspection

Start the packaged server with `./start.sh /absolute/path/to/trusted-publisher.pub`.
Open `https://localhost:9443/` with the configured CA. A customer password
opens the consumer workspace. A platform administrator sees Customers, Fleet,
Workloads, Jobs, Peer transfers, Audit log, and Billing. The access scope is
verified by the existing Rust console session. Use the account settings to
issue a consumer-scoped client token if your password session permits it.

From a checkout containing sibling `server` and `client` repositories, run:

```sh
node server/scripts/ui-demo.mjs ./client 18956
```

The demo listens on loopback. It labels every page, stores fixtures in memory,
and does not call a real coordinator, schedule compute or process payments.
Open `/` for the consumer workspace, `/intro/` for sign-in, `/empty/` for a new
account, `/operator-demo/` for the administrator, `/client/` for the installed consumer
client, and `/machine` for local control. In the client checkout, see `DOCKER.md` for launch,
`docs/batches.md` for uploads and `docs/mcp.md` for automation.

With a dedicated Firefox test profile listening on BiDi port 18954, run the
included browser smoke suite against the labeled demo:

```sh
node server/scripts/ui-smoke.mjs http://127.0.0.1:18956 18954 /tmp/compute-pool-ui-smoke
```

To run the same suite directly from the server and client directories, start the
isolated headless runner. It creates a muted Firefox profile, starts the
synthetic API on a free loopback port, and closes both at the end.

```sh
python3 server/scripts/check-browser-ui.py --client ./client
```

The demo's `/admin/` entry requires a separate sign-in. Add `--database`
to the isolated runner command to test that entry and database controls
using synthetic credentials. Never enter a real administrator password
in the demo.

Set `--firefox` to the Firefox executable when it is outside `PATH`. Add
`--screenshots DIRECTORY` to keep screenshots and synthetic downloads.

The smoke suite exercises the sample upload, a 200-request synthetic batch, and
the downloadable receipt controls. For an MCP integration check, use a disposable
PostgreSQL coordinator with an approved CPU workload, a connected consumer peer,
and dispatch disabled for the whole test. From the fixture directory containing
its valid `job.json` and using its scoped consumer settings, run
`COMPUTE_POOL_DISPOSABLE=yes python3 /path/to/server/scripts/check-mcp-batch.py`.
The check asserts 200 distinct queued job IDs, then repeats the same request IDs
and asserts that the coordinator returns the original acknowledgments.
Pass `--monitoring-token-file /path/to/read-only.token` to check the
coordinator's read-only scope through the regular MCP host. Issue the
monitoring token for the same disposable account. The test reads that
account's job and checks that submission and cancellation return HTTP 403.

An isolated Linux run admitted all 200 requests through MCP and replayed the
same job IDs with dispatch disabled. An updated Docker client also paired with
the disposable coordinator, retained its local session through the setup
transition, rejected unauthorized and cross-origin requests, and ended the
session on sign-out.

A separate outbound-isolated Linux guest then passed the CPU run without
interrupting the LAN trial. The run used a CPU-only provider, gVisor
`runsc-cpu-v1`, a signed `line-stats` fixture, disposable PostgreSQL, and peer
storage. The isolation probe checked non-root execution, read-only root,
scratch, dropped capabilities, host and tenant canaries, runtime socket
visibility, device access, and disabled networking.

The paid CPU demo accepted two results. The HTTP harness exercised the
installed client's authenticated download handler against the actual peer and
checked the output bytes, conflicting destination handling, delivery settlement,
download limits, and session logout. The separate Firefox suite covered the
rendered workflows with labeled synthetic data.

The first two jobs recorded **951,141** and **382,538** aggregate CPU
microseconds. At 30 microcredits per measured CPU-second, the settlements
charged **28** and **12** microcredits with a final carried numerator of
**10,370 millionths of a microcredit**. The test verified matching debits and
credits and released both reservations. It then verified a real recurring job
in `America/Vancouver`, paused future runs, and compared the collected result
with the immediate job's output.

The independent guard kept a separate CPU sandbox running during its
120-second recovery window and stopped it at lease expiry with the Docker
socket inaccessible. Cleanup succeeded when supervisor access to the engine
returned. The fixture used the current repository's guard invocation.

Two isolated x86-64 Linux guests on one physical Ubuntu host also enrolled
with independent provider identities and ran distinct shards at the same
time. Both live sandboxes reported the qualified runsc runtime, one CPU of
quota, no workload network, and no GPU device assignments. Each guest passed
the CPU qualification canaries before advertising capacity. A six-second
interruption of one polling process recovered the original attempt. The
consumer verified and accepted both results over the encrypted peer channel.

For a longer interruption, the standby did not claim work before the configured
120-second reconnect deadline. It then took a fresh fenced attempt for the same
logical task. The first worker confirmed the old stop when it reconnected. The
consumer verified the replacement result and was charged 16 microcredits for
536,175 measured CPU microseconds at 30 microcredits per CPU-second. The old
attempt had zero charge and no reservation remained. Both workers were virtual
guests on one physical host. [Verification scope](../evidence/README.md)

The headless Firefox suite opens task details in both interfaces and checks the
current attempt's time, reconnect deadline, and preceding attempt state. It
also verifies that the expanded server task table does not clip its contents at
1440 pixels. The screenshots are `server-worker-recovery.png` and
`client-worker-recovery.png` in the browser smoke output directory.

## Before and after

The observed server customer view listed recent records and token setup, with
submission in the installed client. The customer workspace now gives jobs,
schedules, approved versions, eligible compute offers and usage distinct
destinations. The overview moves queued issues and current work above totals.
The first overview design put multi-column tables inside narrow cards. The
rendered pass replaces them with compact, actionable rows.

The installed job form originally hid arrays behind job-definition JSON.
Multiple input files now create tasks in one job. The batch page supports
independent job definitions and an explicit review. The new machine console
separates admission, local work and coordinator contact from consumer activity.

## Ten-job CPU trial

The installed client can register batch inputs, download a ten-job example with fresh request IDs, and submit the JSON to the coordinator. **Track jobs in My jobs** opens the progress table. It updates visible rows without moving keyboard focus. Keep the client running while providers fetch inputs and until you have collected your results.

The [Verification scope](../evidence/README.md) records ten distinct CPU jobs admitted through the installed-client endpoint. Replay returned the same ten IDs. Two separately enrolled Linux guests on one Ubuntu host served the jobs, and ten individual results were received and verified over peer connections. The browser walkthrough uses synthetic data.

## MCP and parallel workers

The consumer MCP client submits work, follows jobs and schedules, and retrieves verified outputs using the same peer and permissions as the desktop. The provider MCP process uses the local operator socket for machine settings and controls. A single Linux provider can configure multiple CPU worker slots under its administrator policy. The coordinator and supervisor separately enforce the slot count and the shared reservation.

The [Verification scope](../evidence/README.md) records three jobs submitted over MCP to one provider. Two ran concurrently in gVisor and the third waited for a slot. MCP returned all three verified outputs. The 60-slot layout was checked by the resource-validation tests. Runtime testing exercised two slots.

## MCP monitoring and credential checks

- Open **Automation** in the installed client for either read-only monitoring
  or job submission and verified output pickup. The provider console describes
  local MCP access under **Settings**.
- Pool **Settings** issues separate monitoring and job credentials. PostgreSQL
  integration checks confirm monitoring tokens can read their account, cannot
  see another account’s jobs, cannot open browser sessions, and lose access
  after a password reset. Direct API checks reject cancellation, schedule
  changes, input registration, result ticket issuance, and payment actions.
- The built CLI and agent were tested over stdio using synthetic credentials.
  Both deny unavailable tools and reject repeated JSON keys and frames cut off
  before their newline. See `docs/mcp.md` in the client checkout.
- The dedicated Firefox smoke test verifies the settings flow, read-only
  default, late credential response after sign-out, client configuration
  fallback, job state updates, and responsive layouts. Demo data is synthetic.

## Batch review

The installed client reviews the original JSON locally, shows exact caps by
funding asset and timing, and identifies entries that need changes. The browser
sends the same reviewed bytes for submission. CLI uploads and MCP use the same
duplicate-field checks, and the read-only MCP host can call `pool_review_batch`.
The Rust desktop and MCP executables returned identical review data in loopback
tests. The desktop rejected missing sessions, cross-origin requests, unsupported
content types, and duplicate fields on both batch routes.

## Verified output and evidence

In the installed client, a collected task shows the SHA-256 of the verified
file. **Save file again** writes the same bytes while the preview is open.
The attempt evidence export preserves the JSON body so integer evidence
fields keep their original precision.

An interrupted pickup shows a retry action on the affected task. A local
save without an explicit coordinator acknowledgement shows an unconfirmed
delivery, and the client keeps its transfer checkpoint. The browser and MCP
return safe error codes and messages for these cases. A verified preview or
MCP result handle requires positive confirmation.

MCP automation can collect a result and then read it in 64 KiB chunks using
`pool_read_output_chunk`. This works without shared filesystem access. The
collecting MCP session authorizes access to the local file. The Rust client
checks every chunk against the bytes it verified during collection. Reading a
chunk makes no transfer or billing request to the coordinator.

The client tests rebuilt a synthetic multi-chunk file via MCP dispatch and
rejected a changed file, a symlink, and a handle from a different session.
The Firefox demo checked the downloaded bytes, displayed digest, local
re-save, and exact evidence export at desktop and mobile widths using
synthetic data.

The reconnect regression uses two Iroh peers bound to
`POOL_PEER_BIND=127.0.0.1:0`, with `POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1`.
It closes a real QUIC connection during a chunk, opens a fresh consumer
endpoint, checks that transfer resumes from the last complete chunk, and
verifies that the reassembled result matches the original.

## Concurrent machine sharing edits

The Linux supervisor rejects stale sharing changes from the browser and
MCP. Each save includes the current selection revision and administrator
policy hash. If another editor saved first, the browser shows the conflict
and reloads the latest choices for review. MCP returns `sharing_changed`.
Existing saved selections remain readable after upgrade.

## Job cancellation and provider stop confirmation

Job details show whether cancellation can still be requested and whether a
provider has yet to confirm a stop. The counts include earlier attempts and
tasks outside the current page. The same fields are available to MCP through
`pool_job_status`. The installed client uses the job-wide task counts to
refresh the matching row when fresh job details arrive.

A repeated cancellation returns `already_requested` and leaves the original
audit entry intact. A finished job without a prior cancellation returns
`nothing_to_cancel` and keeps its existing status and verified outputs.

## Reusing registered inputs

The installed job builder can select inputs registered earlier on the same
account. Selections from multiple pages remain in the task-input review.
Registered inputs use their existing SHA-256 references when the job is
quoted or submitted.

`GET /v1/inputs` and the `pool_list_inputs` MCP tool return only digests and
byte counts, up to 25 per page. Continue with `after` set to `next_after`.
Both consumer token types can list their account's metadata. An input still
depends on its source peer for delivery. Update the coordinator before using
the installed client's input list.

## Local machine stop

The Linux machine console and MCP can close admission while the coordinator is
unreachable. Stop acknowledges the durable local request. The supervisor
reports termination separately for each attempt and blocks resume while any
stop is unconfirmed. Independent workload guards observe the stop marker.
The supervisor also reconciles stopped attempts whose active execution handler
is gone, including after a restart. While admission is stopped, status skips runtime
readiness probes so slow Docker checks cannot delay stop confirmation.

## Inspecting attempt evidence

The installed client shows assignment, execution, output availability, and
accepted transfer timestamps with the provider and input peer's last recorded
contact. Each transfer shows the latest recorded proof on the current page.
A receiver receipt records receipt of bytes. Result acceptance and settlement
have their own states. The original evidence page is available as JSON.

`GET /v1/attempts/{id}/evidence` and `pool_job_trace` return transfers in
issuance order with an attempt-scoped UUID cursor. A missing or different
attempt's cursor returns 404. Accepted delivery remains present on every page.
Use `summary.charge_base_units` for the exact settled integer amount.

## Capability inventory

- **Server customer.** Existing catalog, quote, job, schedule, balances,
  usage and capacity endpoints accept the existing consumer cookie on selected
  same-origin calls. The web builder submits jobs with peer input digests,
  previews eligible times, tracks attempts, and requests cancellation.
  New inputs and verified result downloads are handled by the installed peer.
- **Server operator.** Existing directory, access suspension, fleet, signed
  catalog and audit remain. The invitation ledger supports codes, reissue,
  expiry and revocation. Account detail exposes pools, session and token
  counts, scoped revocation and current wallet spending limits. Invitation
  codes are shared privately by the operator. Delivery and external account
  recovery remain with the identity provider.
- **Consumer client.** Peer input and result handling still use Rust. Batch
  submissions share one parser, coordinator validation and request UUID
  semantics with local MCP and the CLI. Standard example and schema are shipped.
- **Machine console.** A dedicated owner UID and Unix socket mediate local
  controls. Readiness, saved restrictions, windows, coordinator last contact
  and local attempt journal states come from the supervisor. NVML inventory
  identifies devices independently of dispatch qualification.
- **Limits.** GPU dispatch qualification is unchanged. Platform roles and pool
  memberships apply within one deployment. Teams can self-host separate pools.
  Identity-provider invitations require backend support.
  Enrollment and system service installation still use the administrator's
  Linux setup. The machine editor narrows configured windows and resources.
  The server has no raw workload log stream. Verified JSON, FLAC, WAV and
  raster image results can be previewed after collection in the client.
  Provider cash and balances remain in the account workspace.

## Interfaces

- `POST /v1/jobs/{id}/copy-quote` previews a duplicate for the owning consumer.
  `POST /v1/jobs/{id}/copy` resubmits the saved definition through normal
  approval, input, budget, and idempotency checks. The coordinator retains the
  exact integer amounts across both steps.
- `GET /console/workspace` lists the caller’s pool memberships and the first
  100 registered peer input records.
- `GET /console/attempts/{id}` shows scoped assignment, timing, usage and settlement details.
- `GET /v1/jobs/{id}` includes the current attempt start time, reconnect
  deadline, recovery requeue count, and previous attempt state for each task.
  Both job detail screens display these fields. The owner can open evidence
  for each attempt.
- `POST /console/schedule-preview` resolves eligible occurrences with the
  same timezone and scheduling code as the coordinator.
- `/console/admin/invitations` and `/console/invitation/accept` manage the
  password invitation lifecycle. Token digests stay in the database and do
  not appear in history or audit output.
- `POST /console/admin/accounts/{account}/manage` authorizes pool membership,
  session revocation, consumer-token revocation, and existing wallet caps.
- `POST /console/admin/accounts/{account}/provider-enrollment` issues a
  ten-minute, single-use token for an active customer. The account management
  endpoint can revoke unused tokens. The operator actions are audited and the
  database stores token digests.
- The peer client exposes authenticated `POST /submit-batch` and serves the v1
  schema and example under `/examples/`. Each receipt records per-request
  acceptance and the coordinator job or schedule ID.
- The native and Docker consumer dashboards use terminal unlock codes and
  HttpOnly local session cookies. The local machine dashboard uses its own
  loopback session and sends typed operator requests.

See the [use-case inventory](use-cases.md) for entry points and product gaps
across the three workspaces.
