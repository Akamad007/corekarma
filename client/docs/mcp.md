# Automate the client over MCP

[Start here](../README.md#start-here) · [All workflows](../README.md#find-your-workflow) · [Feature list](../FEATURES.md)

[All consumer and machine tools by access level](commands.md#consumer-mcp)

## Connect a local MCP host

The installed Docker desktop includes `desktop-mcp.py` for Codex monitoring,
submissions and result collection. It uses the running desktop's paired
identity. The bridge checks the container and packaged image before sending
a scoped token over standard input. [Docker setup and scoped tokens](../DOCKER.md#connect-codex-to-the-installed-desktop)

Give your MCP host a trusted `PATH` with an absolute directory for Docker.
The bridge uses the same executable throughout the session. On Windows
it looks for `docker.exe` on a fixed local drive. Relative entries and
command wrappers such as `docker.cmd` are ignored. Keep the CA and both
token files outside synced folders, junctions and network drives.

Select **Docker on Windows** for PowerShell paths or **Docker on macOS or
Linux** for POSIX paths. Save each token with the command on its own card.
The Windows desktop bridge requires a current-user DPAPI file. The native
CLI configuration below uses a separate owner-only token file.

When an installed bridge token expires, [replace the scoped file](../DOCKER.md#replace-an-expired-mcp-token)
and reconnect. Keep the same peer volume. Look up pending requests with
`pool_submission_status` before retrying. Reopen results by job and task
with `pool_get_saved_output`.

In Codex, use the global `$compute-pool` skill if you have installed it.
The MCP connection below works independently of the skill.

Configure your host to launch `compute-cli mcp --read-only` over stdio for
monitoring. The client’s **Automation** screen provides examples for monitoring
and job automation. Use the same
operator-provided CA and scoped credential as the desktop client. Supply
absolute paths in the host configuration.

```json
{
  "mcpServers": {
    "compute-pool": {
      "command": "/absolute/path/to/compute-cli",
      "args": ["mcp", "--read-only"],
      "env": {
        "POOL_URL": "https://pool.example.org:9443",
        "POOL_CA": "/absolute/path/to/ca.pem",
        "POOL_TOKEN_FILE": "/absolute/path/to/private-consumer.token",
        "POOL_PEER_DIR": "/absolute/path/to/client-peer"
      }
    }
  }
}
```

Remove `--read-only` in a trusted MCP host when it needs to register inputs,
submit or change work, or acknowledge delivery of a result. The flag limits the
tools this process advertises and accepts. In pool **Settings**, generate a
**Monitor jobs and usage** credential for server-side read-only enforcement.
Generate a **Submit and manage jobs** credential for job automation. Keep each
file private and limit who can access its account and output data.

Keep the input peer running while registering files. If the desktop reports
that the peer is unavailable, reconnect it to the pool before registering
again. A saved address alone cannot prove the peer is still serving.
The desktop releases its registration lock when it stops, even if a child
process still holds a duplicate file handle.

The consumer MCP server uses the same account permissions, input peer, and job
contracts as the installed client.

Open **My machines** in either app to search registered machines by name or ID.
The MCP tool `pool_list_machines` supports the same search and returns
`next_after` for additional pages. Use `pool_rename_machine` with
`confirm: true`, the machine UUID, and a display label to change the name.
An empty label restores the ID-based display. Renaming requires a write
credential and ownership of a machine with active enrollment.

Use **Check connection** in **My machines** to follow one machine’s check-in while that panel is open. A recent check-in confirms contact with the coordinator. Check **Diagnostics** on the machine for runtime readiness. The panel shows when the pool cannot confirm status and retries while you stay on the page. An MCP client can pass `{"id":"<machine UUID>"}` to `pool_list_machines` for the same exact lookup. Send `id` without search text or a pagination cursor.

Read `budget_base_units`, `maximum_per_attempt_base_units`, and
`available_wallet_base_units` from `pool_quote` as decimal strings. A null
available balance means the coordinator has no wallet record for that asset.
Keep the job definition's cap as an exact JSON integer when submitting it.
The installed job and schedule editors require browser support for numeric
JSON source text and use raw JSON serialization for large integers. Batch
upload passes the original JSON bytes to Rust.

`pool_cancel_job` requires confirmation. Its `outcome` is `requested`,
`already_requested`, or `nothing_to_cancel`. Use
`pool_job_status.detail.cancellation` in the returned data to check how many
attempts are awaiting provider stop confirmation or have an unconfirmed stop.
These counts cover the whole job irrespective of the task page.

`pool_list_inputs` is available to both job and monitoring sessions. It returns
SHA-256 digests and sizes for this account, up to 25 entries per page. Pass
`next_after` as `after` to continue. Registration metadata does not establish
that the source peer is online or has retained the file.

`pool_job_trace` reports attempt timing, last-seen peer timestamps, measured
CPU time, settlement, and signed execution and transfer evidence. Use
`summary.charge_base_units` for the exact settled amount. Peer transfers are
ordered by grant issuance. Pass `next_after` back as `after` for the same
attempt. In the installed client, open **Attempt history** to read the summary
or download the original JSON page.

## Register inputs

Register an input with `pool_register_text` or `pool_register_bytes`.
Then call `pool_quote` and
`pool_submit_job` or `pool_submit_batch`. Use `pool_review_batch` with the batch
document to see caps and validation issues without submitting work. Submission takes
`{"confirm":true,"batch":{...}}` and uses the standard upload file format.
Other confirmed actions take `{"confirm":true,"data":{...}}`. Keep request IDs
on retries. Use `pool_job_overview` for account totals and short job lists, then
`pool_search_jobs` with `attention`, `ready`, or `running` to see every match.
Use `pool_list_jobs`, `pool_job_status`, and `pool_job_trace` for
progress, the job definition and budget, task inputs, attempts, and evidence.
The peer must be running for input registration and delivery.

## Inspect usage

In **Usage and settlements**, search by job name or ID and filter by account
role, funding type, or inclusive UTC assignment dates. **View job usage** opens the same search
from a job. The read-only `pool_search_usage` MCP tool accepts optional
`q` (name or ID text), `job` (exact ID), `machine` (owned machine ID),
`role`, `asset`, `from`, `through`,
and `after`. Continue with
`next_after` while keeping the other filters the same.

Usage details show **CPU quota used (estimate)** alongside measured CPU time.
For example, 2.5 measured CPU-seconds on a two-core allocation over 2.5 seconds
from recorded start to output availability is 50% of quota. The observation
window can include setup, output preparation, and reporting delays. Missing or
inconsistent records make the ratio unavailable. Billing uses measured CPU time.

Choose **Export all matches (CSV)** to save the full statement behind the applied
filters. The coordinator returns up to 10,000 entries per export. Narrow the
filters to export a larger history across several files. In MCP,
`pool_export_usage` accepts the same filters without `after` and returns
`filename`, `content_type`, and the CSV text.

Use **View usage** in **My machines** to see each machine's measured CPU time
and settled earnings by asset. Totals cover all entries matching the filters.
The same machine ID scopes searches and exports in MCP.

## Collect a result

To collect a result, call `pool_job_status` with `ready_only: true` to find
pending pickups across the whole job. Use the same filter with `next_after`
to continue. The CLI equivalent is `compute-cli status <job UUID> --ready-only`.
For `pool_schedule_pause` and `pool_schedule_resume`, read
`pool_schedule_definition` and include its `control_revision` with the schedule
ID in the confirmed request. When retrying after an interrupted call, reuse the
reviewed revision. If the pool reports a revision conflict, read the current
state before deciding whether to make another change.

Read the task's `attempt` and `output_sha256`, then call `pool_get_output` with
`{"confirm":true,"data":{"attempt":"<attempt UUID>","sha256":"<output_sha256>"}}`.
The client verifies and acknowledges the result before returning a private
local cache path, the coordinator's delivery receipt, and the file's SHA-256.
Results stay in the local cache by default. When the MCP session may receive
the result bytes, set `include_content` to true to return up to 64 KiB inline
as UTF-8 or base64. To retrieve a larger result without access to the
client filesystem, call `pool_read_output_chunk` with the returned `download`
handle and `index: 0`. Decode the base64 bytes in order, follow `next_chunk`
until null, and compare the assembled file with `plaintext_sha256`. Reads can
be repeated without another peer transfer or settlement request. Handles work
in the collecting MCP process for the latest 256 collections.

Every chunk read asks the coordinator to confirm that the consumer credential
is active and still belongs to the account that opened the handle. Suspension,
token revocation, and a coordinator outage stop MCP output reads. When the
coordinator becomes reachable again, a still-authorized session can resume at
the same chunk. Files already exported to your filesystem remain under your
operating system's access controls.

Result collection can settle the associated charge, just as it does in the
installed client.
Collection errors start with a stable `result_…` code in MCP tool errors.
`result_transfer_interrupted` can be retried to reuse saved chunks.
`result_confirmation_unverified` means the verified file was saved locally
and delivery still needs confirmation. Check the task status before retrying.
For an accepted task, call `pool_get_saved_output` with the job ID and
one-based task number, then read its handle with `pool_read_output_chunk`.
This uses the verified copy from the same client, including after provider pickup closes.

MCP also exposes schedule preview, inspection and editing, job copy and
cancellation, capacity, usage, and balances. Test payment actions that change
state require an explicit `--allow-payments` flag and pool authorization. MCP
tool confirmations are request parameters. Configure human approval separately
in the host for actions that spend credits, transfer data, or interrupt work.

### Verify the advertised tools

From the client checkout on Linux, use an isolated test environment
with loopback networking. No live pool credentials are required.

```sh
cargo build --locked -p compute-client --bins
python3 -B scripts/check-mcp-scopes.py
```

The check compares `tools/list` with the [access tables](commands.md#consumer-mcp)
for monitoring, job management, opt-in test payments, local inspection,
local control and enrollment. It also checks refusal of unauthorized
requests and exercises batch review with synthetic data. If the reference
differs from the binary, review the permission change before updating
the table. Verify the installed Docker bridge separately.

### Collect and recover results from several jobs

Use the full jobs session, share the installed client's peer directory, and
use the same pool account. Find ready jobs for the receipt with
`pool_account_batch_progress`, then confirm `pool_begin_batch_pickup` with
`data: {id, receipt, jobs}`. Use a new UUID for `id` and reuse it with the same
job set after an interrupted start.

Read each job with `pool_job_status` and `ready_only: true`. Confirm
`pool_get_output` for each result. Include
`data.pickup: {id, job, task_number}` alongside the attempt and digest, where
`task_number` is the reported zero-based shard plus one. Collect one result at
a time. A collection holds up to 25 verified files or 32 MiB.

Call `pool_saved_pickup` to find the current collection after a browser or
MCP restart. Use `pool_open_saved_output` with its `pickup` and `attempt` IDs,
then read and verify the bytes using the returned chunk handle and checksum.
These reads leave delivery confirmation and billing as recorded. If a
collection has unconfirmed delivery, check the job's current status.

After saving every listed file, confirm `pool_mark_pickup_exported` with
`data: {id, snapshot: {attempts}}`. Pass the IDs you actually saved.
`exported: false` leaves the pickup available so you can check for missing or
new files. You can also finish in **Home → Saved pickup** in the installed
client. To abandon the collection record, confirm `pool_discard_saved_pickup`
with `data: {id}`. Verified files stay in the local downloads folder.

## Local machine MCP and worker slots

On the Linux provider, run `compute-agent mcp /run/compute-pool/operator.sock --read-only`
as the operating-system user configured for the supervisor's operator socket.
The read-only session can inspect this machine and its GPUs. Remove
`--read-only` to update sharing, pause, drain, resume, or stop. Launch the
control session with `--enroll-dir /absolute/new/identity`
and a private single-use enrollment token file in `POOL_TOKEN_FILE` to also
enable `pool_machine_enroll`. The operator sets the destination before launch.
Normal machine controls use the local socket.
For `pool_machine_resume`, include the `admission_revision` from the
`pool_machine_status` you reviewed. A newer change to local admission
invalidates that revision. Refresh status and review before trying again.
Emergency Stop remains available without a revision.

A successful `pool_machine_stop` returns `admission_closed: true` after the
supervisor saves the local stop request. Watch `pool_machine_status` for
attempts in `termination_unconfirmed`. Resuming stays blocked until local
cleanup is confirmed. The local supervisor and attempt guards enforce this
while the coordinator is unreachable. While admission is stopped, status skips runtime
readiness probes so slow Docker checks cannot delay stop confirmation.
The supervisor handles up to eight operator connections concurrently, with
a 256 KiB request limit and a three-second read deadline. One incomplete
local request no longer blocks another connection from requesting Stop.

Open **Resources** in the machine console and set **Minimum free disk before starting (GiB)**. For example, enter `30` to retain 30 GiB on the filesystem that holds CoreKarma's supervisor state. The supervisor checks the reserve during admission and again before starting the container, with space for its output. Each job has its own separate temporary disk limit. A zero setting uses the existing 64 MiB safety reserve. Linux administrators can set a floor in the root-owned supervisor configuration with `"minimum_free_disk_gib": 30`. A local operator can raise the floor. MCP clients use the same `minimum_free_disk_gib` field in the sharing selection.

The supervisor removes owned containers and scratch space after a workload stops. Local cleanup continues while the coordinator is offline. It removes abandoned staging files, incomplete output and cancellation markers once termination is confirmed. Encrypted results stay available for their pickup window and are removed locally at the three-day hard limit, even when a damaged execution proof needs investigation. The supervisor keeps evidence needed to prevent replay and reconcile results. Peer cache cleanup retries after filesystem errors while peers can still download healthy results.

New attempts use a private cgroup path recorded before creation. Recovery can remove an empty group left by interrupted setup. It requires a matching boot, device, and inode before signaling workload processes. The signed usage record continues to carry the logical attempt cgroup identifier. The disposable CPU qualification script runs the pinned gVisor probe through this cgroup layout, records measured aggregate CPU time, and checks that the cgroup is empty and removed before writing the qualification receipt.

In the machine console's sharing editor, enable **CPU worker slots** and set
count, CPU, RAM, and temporary space per worker. For MCP, read
`pool_machine_status`, then use `pool_machine_save_sharing` with
`{"confirm":true,"data":{"expected_revision":"<selection_revision>","selection":{...}}}`.
Build `selection` from the current choices or administrator ceiling. Supply
`policy_sha256`, aggregate `limits`, selected pools, templates, GPU UUIDs
and windows, plus an optional `cpu_workers` object such as
`{"count":60,"cpu_millis":500,"ram_mib":1024,"scratch_mib":8}`.
The slot configuration requires an empty GPU selection. On
`sharing_changed`, read the current status and review the changes before
confirming another save. Install the dashboard, MCP, and supervisor from
the same release so they use the same save request format.

Sixty slots at half a logical CPU and 1 GiB each require 30 logical CPU
equivalents, 60 GiB RAM, and 480 MiB temporary space with that example. The
administrator policy must permit the whole allocation and at least 60
concurrent tasks. The coordinator and supervisor also check the machine's
available capacity. A host keeps one provider identity, and each slot runs one
isolated task. Individual job and account limits still apply. Update both
coordinator and provider before enabling parallel slots.
