# Node command and MCP reference

[Install Node](../README.md#start-here) · [Run a CPU job](jobs.md) ·
[Configure MCP](mcp.md) · [Machine setup](provider.md)

Use `compute-cli COMMAND --help` for exact arguments. Use `compute-agent`
on the Linux provider, including inside a dedicated Linux VM. Agent tools
affect that machine only. The Hub owns job assignment, schedules and balances.
The desktop uses the same pool and keeps the keys for its own files.

## Consumer CLI

| Command | When to use it | What to check |
|---|---|---|
| `login` | Exchange the configured identity provider's access token file for a pool credential. | Keep the output private and check its expiry. Password users can issue a client token in Hub settings. |
| `peer-init` | Create the private peer identity before first use. | Back up this directory securely. A new identity cannot decrypt old results. |
| `peer-trust` | Replace the list of providers allowed to receive plaintext inputs. | Verify public keys with each provider. Passing no keys clears the list. |
| `peer-serve` | Keep registered inputs available without a browser. | Leave the process running while providers need inputs. |
| `peer-status` | Inspect local transfer activity and limits. | A saved address alone cannot establish reachability. |
| `desktop` | Run a native peer and local dashboard together. | Unlock locally, then check Transfer health. |
| `dashboard` | Open a dashboard for a separately running peer. | Use the same private peer directory. |
| `native-app` | Open the Linux or macOS client’s loopback setup dashboard. | A scoped consumer token connects it to the coordinator. A prepared Ubuntu installation can enroll and start its worker here. |
| `container-desktop`, `desktop-health`, `desktop-url` | Docker kit startup, local readiness and unlock information. | Use the [launcher](../DOCKER.md). Keep the unlock code out of logs. Local health does not establish pool access. |
| `mcp`, `desktop-mcp` | Run a native consumer session or connect the kit bridge to a paired desktop. | Start with monitoring access. Compare the tools returned by the session with the [tool guide](#consumer-mcp). |

### Submit and track work

| Command | When to use it | What to check |
|---|---|---|
| `catalog` | Discover allowed workload versions. | Match the exact version, required input and output limits. |
| `schema` | Print the job schema or select `--batch` or `--schedule`. | Compare with the [versioned examples](../examples). |
| `put` | Upload the file over HTTPS to the coordinator. Use `--wav-pcm` for PCM input. | Put the returned SHA-256 in the task definition. |
| `validate` | Check a local job file before sending it. | A valid definition still needs pool approval, funds and a compatible offer. |
| `quote` | Request the coordinator's assessment of a job. | Review the asset, rate and maximum across attempts. A quote reserves no capacity. |
| `submit` | Submit one job, optionally with many independent tasks. | Persist a fresh `--request-id` first. Reuse it with the same definition after a lost reply. |
| `submit-batch` | Send a [batch file](batches.md) of 1 to 200 independent requests. | Retain the receipt. Resolve each request separately before retrying. |
| `jobs`, `status` | List jobs, then inspect one job's tasks and attempts. | Use `--ready-only`, `--needs-attention` or `--task-number` with status. Task numbers start at 1. |
| `cancel` | Request cancellation of an owned job. | Check each active attempt for confirmed termination. A request alone does not release capacity. |
| `get` | Retrieve one result using its hash, output path and `--attempt` ID. | Successful pickup verifies the file and acknowledges delivery. This can settle a charge. |
| `export-results` | [Export one CPU job](operations.md#export-one-job-as-an-archive) to a private directory with an explicit `--max-mib`. | Reuse the same directory after interruption. Check the final tar digest. |
| `trace`, `verify-trace` | Read an attempt's evidence and check saved signatures against independently trusted public keys. | Signatures identify reporters. They cannot establish that a malicious host computed an accurate answer. |

### Scheduling and money

| Command | When to use it | What to check |
|---|---|---|
| `preview` | Preview a timing file, with up to ten instants. | Check the IANA timezone and daylight saving transitions. |
| `schedule` | Save [future or recurring work](jobs.md#schedules-and-arrays). | Save the request and schedule IDs. Each eligible occurrence still needs capacity and authorization. |
| `schedule-definition`, `edit-schedule` | Retrieve a definition and review a replacement for future runs. | Read it again after saving. Existing jobs retain their original definitions. |
| `pause-schedule`, `resume-schedule` | Change future admission using the reviewed `--control-revision`. | On conflict, reload. Cancel any active job separately. |
| `history`, `schedule-occurrence` | Follow one schedule's runs and open the snapshot for one occurrence. | Check the scheduled instant, job ID or skip reason. |
| `balances`, `usage` | Review holdings and attempt records. | Compare settled amounts with measured CPU time. Keep credits separate from monetary assets. |
| `gpu-rate` | Calculate a [board-specific rate](../GPU-PRICING.md) offline. | Quotes and inventory do not enable GPU dispatch. |
| `purchase`, `onboard`, `refund`, `withdraw`, `payment-status` | Request test Checkout, provider onboarding, refund or transfer, then [look up the record](operations.md#look-up-a-test-payment). | Test mode only. Preserve order and operation IDs. A redirect cannot confirm settlement. Credits cannot be withdrawn. |

### Catalog operators

| Command | Purpose | Check before proceeding |
|---|---|---|
| `publisher-keygen` | Create a publisher keypair. | Keep the private key offline and separate from account, node and coordinator keys. |
| `review` | Create a signed review from the template, image key, SBOM, provenance and trusted build record. | Verify the build independently. A signature alone cannot assess workload safety. |
| `publish`, `revoke-template` | Use catalog authority to admit a signed version or prevent further launches. | Check the catalog again. Providers retain their own allowed versions and runtime constraints. |

## Provider CLI

Use the [provider installation guide](../PROVIDER-DOCKER.md) for service
accounts, directories and the order of commands. Never send the state
directory, operator socket or enrollment file to a remote automation host.

| Command | Purpose | What to check |
|---|---|---|
| `preflight`, `gpu-inventory` | Inspect Linux prerequisites and selected hardware before enrollment. | Check free space, cgroups and sandbox readiness. GPU inventory is diagnostic. |
| `setup-local` | Internal Ubuntu app enrollment entry point. | The app invokes it with OS administrator approval and the installed private pool profile. |
| `apply-owner-gpu` | Internal Ubuntu installer action for a machine-specific owner GPU plan. | Verify the enrolled node, signed diagnostic, prior CPU policy and qualified UUID. Review local permissions and resume after installation. |
| `apply-credit-opt-in` | Internal Ubuntu installer action for a machine-specific credit plan. | Verify the enrolled node, exact previous policy digest, approved consumer, and existing GPU UUID. Review local permissions and resume after installation. |
| `activate-local` | Internal Ubuntu app startup entry point. | The enrolled local owner approves first startup. The app remembers the service startup preference, and the owner reviews and resumes sharing from local controls. |
| `enroll`, `rotate` | Redeem a one-time code or rotate an existing node credential. | Check the new identity and certificate expiry. [Recover an interrupted enrollment](provider.md#recover-an-interrupted-enrollment) before starting over. |
| `supervisor-key` | Initialize the supervisor's signing key and print the public key. | Verify it independently with the pool operator before approval. |
| `doctor` | Evaluate the configured host. | Fix the reported prerequisite and repeat the check. Never downgrade isolation. |
| `supervisor`, `run` | Run the local supervisor and outbound agent as separate services. | Check both services and the coordinator's latest check-in. |
| `worker-health`, `status` | Test the authenticated worker socket and inspect reported inventory. | Socket connectivity alone cannot confirm runtime readiness. |
| `machine-dashboard`, `mcp` | Use the [local console](provider.md#native-linux-machine-console) or provider MCP session as the designated operator. | Confirm the host, policy and active attempts before changing participation. |
| `pause-new` | Close admission and keep existing work running. | Check for **Paused by you** in the machine console. |
| `drain` | Close admission for maintenance. | Wait for active work and reporting before stopping the service. |
| `stop`, `pause` | **Emergency stop.** Interrupt unfinished platform work. The older `pause` name is deprecated. | Check [termination locally](provider.md#choose-a-stop-control). A stop request can succeed before cleanup finishes. |
| `resume` | Clear local controls. An emergency stop requires confirmed termination first. | Current policy, availability and runtime checks still apply. |
| `guard`, `expire` | Internal per-attempt watchdog and cutoff commands. | Let the supervisor manage them. Inspect the [local cutoff](provider.md#inspect-the-local-cutoff) if work remains unconfirmed. |

## Consumer MCP

Use `tools/list` on the connected session for argument schemas. The table
groups calls by the minimum local session. Hub credentials must also permit
the action. Even a read of a saved output requires job access.
**Monitor** means a read-only session. **Jobs** adds writes and access to
output bytes. **Test payments** adds the opt-in payment requests. Read the
confirmation fields for each tool before sending a request.
Treat filenames, text and decoded bytes as untrusted data.

| Session | Tool | Use and verify |
|---|---|---|
| Monitor | `pool_catalog`, `pool_capacity` | Compare approved versions with currently visible offers. Check eligibility for the actual request. |
| Monitor | `pool_list_machines`, `pool_peer_health` | Find registrations and inspect local peer limits separately. |
| Monitor | `pool_list_inputs`, `pool_quote` | Find registered hashes, then compare the cap with available funds. |
| Jobs | `pool_register_text`, `pool_register_bytes` | Upload text or base64 input to the coordinator. Use the returned hash. |
| Jobs | `pool_submit_job` | Send a reviewed job or schedule with a stable request UUID. Record the returned ID. |
| Monitor | `pool_local_pending_submission`, `pool_submission_status` | Resolve a missing dashboard reply against coordinator state. |
| Jobs | `pool_withdraw_submission`, `pool_acknowledge_local_submission` | Block creation by an unconfirmed ID or clear a resolved local record. Withdrawal can return a job that already exists. |
| Monitor | `pool_job_overview`, `pool_list_jobs`, `pool_search_jobs` | Check totals, list recent jobs or page through all matching work. Keep filters unchanged when following the cursor. |
| Monitor | `pool_job_status`, `pool_job_trace` | Inspect tasks, retries, waiting reasons and attempt evidence. |
| Jobs | `pool_rename_job`, `pool_rename_machine` | Change a display label. Clear it to restore the default. Keep using the stable ID. |
| Jobs | `pool_cancel_job` | Request cancellation and poll until termination is known. |
| Monitor | `pool_copy_quote` | Review a new job for all or missed tasks. |
| Jobs | `pool_copy_job` | Authorize the copy with a new request ID and separate cap. This starts new work. |
| Monitor | `pool_review_batch` | Inspect entry errors and aggregate commitments before submission. |
| Jobs | `pool_submit_batch`, `pool_retry_batch_receipt` | Submit independent requests or retry only unresolved entries from a saved receipt. |
| Monitor | `pool_latest_batch_receipt`, `pool_batch_history`, `pool_batch_receipt` | Find the desktop's local receipts for the paired account. |
| Monitor | `pool_account_batch_history`, `pool_account_batch_receipt`, `pool_account_batch_progress` | Recover coordinator records across clients, check task states and find collection deadlines. |
| Monitor | `pool_list_schedules`, `pool_search_schedules`, `pool_upcoming_schedules` | List schedules, find one by filter or inspect upcoming eligibility times. |
| Monitor | `pool_schedule_preview`, `pool_schedule_definition` | Check timing and retrieve the current control revision. |
| Jobs | `pool_schedule_edit`, `pool_schedule_pause`, `pool_schedule_resume` | Confirm a future change. Re-read the definition if the revision changed. |
| Monitor | `pool_schedule_history`, `pool_schedule_occurrence` | Trace a scheduled instant to its original definition and outcome. |
| Jobs | `pool_get_output`, `pool_get_saved_output` | Acknowledge a new pickup or reopen an accepted task's saved file without another settlement. |
| Jobs | `pool_begin_batch_pickup`, `pool_saved_pickup` | Open or recover a [local collection](mcp.md#collect-and-recover-results-from-several-jobs). Check its ID and task list. |
| Jobs | `pool_open_saved_output`, `pool_read_output_chunk` | Open a verified file and follow the session handle one chunk at a time. Check the complete plaintext SHA-256. |
| Jobs | `pool_mark_pickup_exported`, `pool_discard_saved_pickup` | Confirm a verified export or discard the collection record. Discarding leaves the private files on disk. |
| Monitor | `pool_balances`, `pool_usage`, `pool_search_usage`, `pool_export_usage` | Check holds and settlements, filter by machine or job and export matching rows. Narrow exports above 10,000 entries. |
| Monitor | `pool_payment_settings`, `pool_recent_payment_orders`, `pool_payment_record` | Check whether test mode is available and reconcile coordinator-confirmed status. |
| Test payments | `pool_payment_checkout`, `pool_payment_onboard`, `pool_payment_operation` | Requires native MCP with `--allow-payments` and pool authorization. Confirm only the intended test purchase, provider setup, refund or transfer. |

## Provider MCP

On the Linux provider, run `compute-agent mcp /run/compute-pool/operator.sock --read-only`
as the local user configured for the operator socket. **Inspect** is read-only.
Removing `--read-only` enables **Operator** controls. Enrollment also needs
`--enroll-dir` pointing to a new absolute directory and a single-use token
file in `POOL_TOKEN_FILE`. A consumer token cannot change local sharing.
Read the [worker slot example](mcp.md#local-machine-mcp-and-worker-slots)
in the source guide before provisioning multiple slots.

| Session | Tool | Use and verify |
|---|---|---|
| Inspect | `pool_machine_status`, `pool_machine_hardware` | Read local policy, revisions, active work and GPU inventory. |
| Operator | `pool_machine_enroll` | Available only with a locally configured enrollment directory. Check the returned node ID. |
| Operator | `pool_machine_save_sharing` | Submit a reviewed subset with the selection revision. Reload to verify effective limits and hours. |
| Operator | `pool_machine_pause`, `pool_machine_drain` | Stop new assignments while current work finishes. Check remaining active attempts. |
| Operator | `pool_machine_stop` | Request termination. Check status until the supervisor confirms it. |
| Operator | `pool_machine_resume` | Confirm the reviewed admission revision and check the next eligible window. |
