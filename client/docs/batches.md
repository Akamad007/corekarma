# Submit and recover a batch

[Start here](../README.md#start-here) · [All workflows](../README.md#find-your-workflow) · [Feature list](../FEATURES.md)

## Submit independent jobs as a batch

The installed client submits jobs to the coordinator. The coordinator checks
the account, workload, pool, spending cap and provider policy before assigning
tasks. Keep the peer service running where inputs were registered.

Choose multiple files in **New job** for a single parallel job. Each file
becomes one task, with the **Maximum parallel tasks** setting governing active
assignments. Choose **Job batches** to submit 1 to 200 independent requests.
The UI links to the [example batch](../examples/job-batch.json) and
[batch schema](../examples/job-batch.schema.json). Register inputs in the
client, or run `compute-cli put INPUT_FILE` while the peer service is active.
Use the returned digest in each task. The example uses the repository sample
input and the `demo` pool.

The batch review shows exact spending caps by funding asset for immediate jobs,
one-time schedules, and one occurrence of each recurring schedule. It lists
entries that fail local validation before sending any work. The client submits
the same reviewed bytes for the coordinator to check funds and admission.
Repeated JSON fields are rejected in the desktop, CLI file upload, and MCP.

Fixes are listed by entry number and field where the validator can locate it.
The account checks compare caps with the first-attempt maximum and look up the
current available balance and listed pool access. For immediate jobs whose
caps cover a first attempt, review compares one attempt per request against the
available balance and remaining UTC daily and monthly allowances for each asset.
The coordinator checks funds and makes reservations at dispatch, including for
scheduled runs. Review identifies any unavailable checks.
Recent provider reports are compared with the workload, resource limits,
payment method and current sharing policy for each valid definition. The
review shows which entries matched, had no recent reports or need changes.
For scheduled jobs, this is a snapshot taken at review time. The MCP tool
`pool_review_batch` returns the same diagnostics with original entry numbers.

Each request includes the job definition, timing and a unique non-nil
`request_id` UUID. Keep IDs and request bodies unchanged when retrying after
connection loss. Generate new IDs for an intentionally new run. Entries
are independently authorized, so partial success is possible. The desktop,
CLI, and MCP send up to four requests at a time. The receipt keeps file order
even when the coordinator admits requests in a different order. After an
interrupted CLI or MCP upload, open the saved receipt on the same client to
see which entries still need confirmation. Use
**Retry unconfirmed** in a saved receipt to replay only those requests
with their original IDs and spending caps. Requests the coordinator already
accepted return their existing job or schedule. An unreceived request may be
queued under its original limits. The coordinator records rejected requests with their reasons. A rejection is
final for its request ID. Correct the request and use a new ID to submit it
again. File validation failures and unconfirmed network requests appear
separately.

**Request ID conflict** means the same account used the ID for different
content. **Withdrawn** means that ID was closed before admission. Both are
final. Use a fresh ID if you intend to submit new work. Only **Unconfirmed**
entries stay on the original batch's retry list.

Open **Job batches → Batch history** to find receipts by batch name or by
batch, request, job, or schedule ID. You can filter for unconfirmed requests,
entries that need changes, or fully accepted batches. Open any receipt to
track its jobs, download it, or retry its unconfirmed entries. New uploads
keep earlier receipts and their pending requests.

If the upload response is interrupted, **Check receipt** looks up that
upload's reference. When the client has no receipt yet, select the original
file to resume the same upload in the current browser tab, including after a
reload.

History survives a browser reload or client restart with the same private
peer directory, pool address, pinned CA, and account. The client verifies
the account with the pool before reading history. It saves the receipt and
original request definitions locally before sending any work, then removes
the definitions once all requests are confirmed or need file changes. Keep
the original file and exported receipt if you plan to move to another client.

On supported coordinators, new submissions also appear in **Batch history**
in the pool web console. You can open the same account receipt from another
machine and follow the accepted job and schedule links. The pool records the
batch name, request IDs, and canonical request hashes. The client keeps the
original retry definitions and input files. The local receipt shows when
account history is unavailable and the receipt was saved locally.

From MCP in the same peer directory, use `pool_batch_history` to search,
`pool_batch_receipt` to open a receipt by ID, or `pool_latest_batch_receipt`
to read the latest receipt. Call `pool_retry_batch_receipt` with `confirm: true`
and `data` holding the receipt's `id` and `revision` to retry its unconfirmed
requests. To work from a downloaded receipt on another client, call
`pool_submit_batch` with the original `batch`,
`confirm: true`, and `only_request_ids` containing the unconfirmed IDs. It
returns a receipt for the selected requests. The sum of per-run caps does not
preauthorize recurring spending or reserve capacity. Use
`pool_account_batch_history` and `pool_account_batch_receipt` to read the
account-wide records over the pool connection. Use `pool_account_batch_progress`
to read the same receipt with task progress, dispatch findings, collection deadlines,
and IDs for jobs whose status is unavailable.

Account batch history includes a checked-at timestamp and per-batch execution
counts for jobs in progress, jobs needing attention, and jobs ready to collect.
The same job can contribute to several counts.

Add an optional `"label": "Compare baseline"` beside a request's `request_id`
in the batch file. Use 1 to 64 characters. Labels appear in the upload review,
desktop and pool receipts, and MCP responses. The pool stores this metadata so
you can search for it from another client. Labels do not affect dispatch or
retry identity.

Use **Search account jobs** in **My jobs** to find older jobs by name, ID,
or workload. Filters and sort apply to the entire account history. For
automation, `pool_search_jobs` takes optional `q`, `status`, `sort`, and
`after`. Pass the returned `next_after` with the same filters to continue.
This read tool also works with a monitoring credential. The coordinator
must support `/v1/jobs/history`.

**Review costs** shows the exact per-attempt maximum, run cap, and unit
rates before confirmation. The funding values reflect that check. The pool
checks funding again at dispatch.

If a submission loses its connection, open **Resolve submission**. The client
saves the request reference locally before sending it. A restarted dashboard
using the same peer directory restores it once the pool confirms your account.
A confirmed refusal shows its reason and reopens the current draft for changes.
**Check pool status** opens the job or schedule if it was accepted.
**Resend original request** is available while the reviewed draft is still open.
If the pool has not accepted the request, **Withdraw unconfirmed request**
blocks late delivery and lets you start a new submission. One dashboard request
can wait for recovery per account and pool. Batch receipts have their own history.

From MCP, use `pool_local_pending_submission` to find the saved dashboard
reference, then `pool_submission_status` to check it. The confirmed tool
`pool_withdraw_submission` prevents a still-unconfirmed request from creating
work. The confirmed tool `pool_acknowledge_local_submission` clears the local
recovery prompt after the pool confirms acceptance, rejection, or withdrawal.

Set the optional **Job name** in the job builder before submitting. For
automation, pass `data.label` to `pool_submit_job`. Names appear in job
history, and future runs inherit their schedule name. Named submissions
require a coordinator that supports them.

In **My jobs**, open a job and choose **Edit job name**. The client and pool
console use the same name. For automation, call `pool_rename_job` with the job
ID and label. An empty label restores the inherited batch or workload name.

```sh
compute-cli submit-batch ./my-batch.json
compute-cli schema --batch
```

## Track progress and recover tasks

For a second provider, issue a separate single-use enrollment token from **Administration → Customers** for the account that owns the machine. In each provider's machine console, set its CPU share (1,000 millicores is one logical CPU), concurrency, and any individually approved GPUs. **Fleet** shows both machine registrations and their reporting state. Qualified runtimes and local policy determine eligible capacity.

Queued jobs show the last recorded dispatch finding and the next start deadline
in My jobs and Job batches. The task details show each queued task's deadline.
Recovery can give a requeued task a new deadline.
From a dispatch finding, open balances or compute availability and use **Back to
job** to recheck the live status. In **Job batches**, the return action reopens
the same job inside its batch and keeps the batch filters.

Funding findings show the required reservation and the balance or spending
allowance available at that check.
Paid job review shows the balance and spending allowances against one
attempt’s reservation. Scheduled and queued jobs are checked again at dispatch.
The timestamp records when the finding changed. A provider-specific finding
describes the offer checked. A subsequent assignment clears the finding.

In **Usage and balances**, open **View usage** to compare the recorded charge or
earnings with the reserved and released amounts. The entry shows the CPU meter
and booked rate and links to the attempt evidence. Job owners can also open
their job from the entry.

The attempt timeline shows the coordinator’s recorded milestones, including
output verification, pickup expiry, and provider stop confirmation when present.
Elapsed intervals appear only when both timestamps were recorded. Measured CPU
time is listed separately.

For a finished job, **Run failed or missed tasks** builds a separate job from
failed tasks, expired starts, and uncollected outputs. Review the original task
numbers and spending cap before submitting. Verified outputs stay on the original
job. This action waits for any outstanding provider stop confirmations.

Open **View source job** on a new rerun to compare it with the earlier job. Each task shows its original number so you can match the input and result across runs.
