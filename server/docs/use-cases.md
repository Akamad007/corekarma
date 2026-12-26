# CoreKarma use cases

This inventory describes CoreKarma from three perspectives. A **customer** submits work and owns the inputs and results. A **provider** contributes compute and controls a machine. An **administrator** manages access, workload approval, and pool operations. The same account may buy and contribute compute. Permissions depend on the role and action.

Teams can deploy their own private CoreKarma instance. Access is managed through individual accounts and pool memberships.

- [Customer](#customer)
- [Provider](#provider)
- [Administrator](#administrator)
- [Journeys across roles](#journeys-across-roles)
- [Permissions and failure states](#permissions-and-failure-states)
- [Verification and launch](#verification-and-launch)

**Availability labels**

- **UI** means the stated action is available in a screen. The three surfaces are the server web app, the installed consumer client, and the local Linux machine console.
- **Mixed** means the journey uses both a screen and a command or service procedure.
- **CLI** means it uses command-line tools, local MCP, or an operational runbook.
- **Open** means the stated outcome needs implementation or further verification. Payment test mode and synthetic demos are identified where applicable.

A **job** contains tasks, an **attempt** is one assignment of a task, a **schedule** defines future eligibility, and an **occurrence** records one scheduled instant. A **settlement** records the financial outcome of an accepted attempt. The coordinator records state, usage, and evidence. Peers hold the workload inputs and results.

[Server commands and token scopes](commands.md) · [Deployment and hardware limits](verification.md)

## Customer

The customer wants to know what can run, what it will cost, what is blocking progress, and where to collect results. Start in the server **Overview** for account activity. Use the installed client to register local inputs, submit batch files, and collect peer results.

### Get access and connect the client

A customer needs their account and, for the installed client, the coordinator address, trusted public CA, and a scoped consumer credential.

- **AC-01 · UI · Create a customer account.** Open server sign-in and select **Create an account** if the operator enables signup.
- **AC-02 · UI · Accept an invitation.** Enter the invited username, one-time code, and a new password on the server. Codes expire and may be revoked before use.
- **AC-03 · UI · Sign in or sign out.** Use a pool password or a supported scoped token. The operator workspace requires authorized administration access. A configured OIDC issuer can authenticate individual accounts.
- **AC-04 · UI · Connect the installed consumer.** Start the native or Docker client, open the printed loopback address, and enter its terminal unlock code. Docker setup asks for the coordinator address, public CA certificate, and consumer token. A private volume is pinned to its original account and coordinator. The Docker client distinguishes pool verification from peer registration. If registration fails, retry from the same authenticated setup screen.
- **AC-05 · UI · Manage client credentials.** In **Settings**, a password-authenticated customer can issue a read-only or job token, refresh the active list and revoke one token by public ID. [Revocation and recovery](authentication.md#revoke-one-client-token)
- **AC-07 · Open · Account recovery.** Identity-provider recovery, email delivery and browser-managed MFA still need integration.
- **AC-08 · UI · End another sign-in.** Customers and administrators who sign in with a password can use [Browser sessions](authentication.md#close-another-browser-session) to review their own sign-ins and revoke one by ID. The current session and client tokens remain active.
- **CU-01 · Mixed · Recover access after a session ends.** Reopen the printed loopback address and unlock with the terminal code. Renew an expired coordinator credential using the account's supported sign-in route. Determine whether the problem is the local session, coordinator authentication, or peer reachability before retrying.

### Choose compute and submit

The job review should tell the customer what approved version runs, what each task uses, who may run it, when it is eligible, and how much they are authorizing.

- **JB-01 · UI · Browse approved workloads.** Open **Workload Catalog** for available versions, approval state, workload requirements, and supported execution profiles.
- **JB-02 · UI · Compare CPU and GPU offers.** Open **Compute & Pools** on the server or **Find compute** in the installed client. Inspect eligible pools and rate units. The provider console lists individual detected GPUs and VRAM. Registration or inventory alone does not establish GPU dispatch eligibility.
- **JB-20 · UI · Choose an eligible compute pool.** Select the payment method, choose from your account’s pools, and review the quote. Check whether a recent provider report matches the draft and when the coordinator checked it. Change the pool, limits, or tariff when needed. A matching report does not reserve a slot.
- **JB-03 · UI · Register an input.** Choose a local file from the installed client. The client stores bytes locally and registers an immutable digest with the coordinator. The server builder references registered input digests.
- **JB-09 · UI · Review a quote and spending limit.** Inspect the selected asset, billing basis, maximum price, and budget. A time or performance prediction is shown only when supported by the workload. In the builders, enter the rate and cap directly in credits or USD. Review the exact amount before submitting.
- **JB-04 · UI · Submit one job now.** Choose an approved workload, input, pool, resources, and spending cap. The server coordinator authorizes the request and assigns eligible peers as capacity becomes available.
- **JB-05 · UI · Run a bounded task array.** Select multiple files in the installed builder to create one independent task per file. Review the task count, resource request, and maximum parallel tasks.
- **JB-06 · UI · Submit 1–200 independent jobs or schedules.** Open **Job batches** in the installed client. Download the versioned JSON example and schema. Select a file, review the per-run caps, and confirm the submission. Each entry receives its own admission decision.
- **JB-07 · UI · Reconcile a batch.** Search or filter the submission receipt, open accepted jobs and schedules, and download all records as JSON. Resubmitting the same file with unchanged request IDs reconciles uncertain responses.
- **JB-19 · UI · Track a submitted batch.** Open its receipt from Job batches or Batch history. Filter immediate jobs by queue, execution, attention, or output readiness. Open scheduled entries from the receipt. In the installed client, an interrupted refresh preserves the last known states and pauses new batch pickup until progress can be checked again. If access is denied, refresh after restoring account access.
- **JB-21 · UI · Collect results from several batch jobs.** Choose **Collect batch outputs** in the installed client. The client starts with the jobs nearest their pickup deadlines, then packages verified files with job and task IDs in a ZIP. Following a reload, **Home → Saved pickup** reopens the latest unexported collection. Incomplete transfers can be retried separately.
- **JB-08 · UI + CLI + MCP · Automate submissions and tracking.** Run `compute-cli submit-batch FILE` or connect a local MCP host to `compute-cli mcp`. MCP can list workload versions, register text inputs, submit confirmed batches, list jobs or schedules, and read job status or schedule history. From the installed Docker client, open **Automation** and copy the configuration for the monitoring or job session. The paired desktop uses the original peer volume for inputs and outputs. In the client repository, follow **Connect Codex to the installed desktop** in `DOCKER.md`.
- **JB-15 · Open · Qualified GPU execution.** GPU inventory and the pricing model exist. Real GPU dispatch, isolation, and attribution for active-time billing require a qualified runtime on actual hardware.
- **CU-02 · UI · Choose between an array and a batch.** Use an array when tasks share one job and spending cap. Use a batch when each job or schedule needs its own request ID and authorization. Keep the original batch until every entry has a confirmed outcome.
- **CU-03 · UI · Respond to an admission problem.** Check the requested workload, runtime, pool, resources, funding asset, and cap. For an accepted job awaiting capacity, inspect the queue reason and start deadline. Open balances or compute from the finding, then use **Back to job** to recheck dispatch status. A quote does not reserve resources.
- **CU-04 · Open · Run workloads outside the qualified catalog.** The standard flow requires approved workload versions. Custom code needs an explicit policy tier and an independently qualified execution path. Customers and providers should be able to see the requirements before using that tier.

### Schedule, monitor, and stop work

Schedule changes govern future occurrences. Use the job controls for work that already exists.

- **SC-01 · UI · Run once in the future.** Select **Run later** and supply an explicit date, time, and offset or timezone as requested by the builder. The date controls dispatch eligibility.
- **SC-02 · UI · Run on a recurring schedule.** Supply a cron expression and IANA timezone. Preview the upcoming executions before submitting, including the selected local timezone.
- **SC-03 · UI · Inspect schedule history.** Open **Schedules** to review the next eligible time, occurrence records, skipped runs where recorded, and linked jobs. Both overviews show the earliest future eligibility times across the account. The web timeline pages through upcoming times in chronological order and counts due times awaiting coordinator processing separately. Use `pool_upcoming_schedules` for the same query in MCP. Use **View source schedule** on a scheduled job to return to its schedule. History retains the recorded revision, UTC instant, and original recurring time-zone offset for new runs. Earlier runs show UTC when the original rule was unavailable. MCP exposes the same metadata through `pool_job_status` and `pool_schedule_occurrence`. Search schedules by name, workload or ID and filter by status across the account. Web search filters persist in the URL. MCP exposes the same query through `pool_search_schedules`.
- **SC-04 · UI · Edit, pause, or resume a schedule.** Update the supported definition and timing settings for future occurrences. Pause stops future eligibility. Cancel an active occurrence's job separately. The schedule stays open after a confirmed pause or resume. **Back to schedules** returns to the list and restores focus where possible.
  If the response is interrupted, the dashboard reads the current schedule. When that check is unavailable, it labels the last known state and offers **Refresh schedule status**, which only reads the schedule. Run history can be retried separately.
  The coordinator checks the control revision from the opened schedule before applying pause or resume. A stale control receives a conflict and the dashboard reloads the current state for review. Definition edits also advance the control revision. Occurrence history continues to use the schedule definition revision.
- **SC-05 · UI · Review schedule spending and backlog settings.** Set the supported per-run cap, start delay, overlap and catch-up limits. Wallet and account constraints still apply at admission.
- **JB-10 · UI · Monitor and inspect a job.** Open **Jobs** or **My jobs**, select its record, and inspect tasks, attempts, assignments, observed state, and charges. A queued job can wait for matching capacity. For queued work, **Start by** is the earliest deadline among queued tasks. Task rows show their own deadlines, which can change after a recovery requeue. The web overview lists queued jobs by earliest deadline.
  Within each refresh, job counts, provider stop status, and the displayed task page come from the same database snapshot.
- **JB-10a · UI and MCP · Find a numbered task.** Open the job, enter the displayed task number, and choose **Find task**. Both interfaces search the full job. The web address includes the task number so an authorized user can reopen it. Use `task_number` with `pool_job_status`, or `compute-cli status JOB --task-number 8029`. Choose **All tasks** to return to the full list.
- **JB-11 · UI · Request cancellation.** Cancel an owned job. The interface separates the request from confirmed termination and preserves the attempt history.
  If the reply is missing, the dashboard checks the job and temporarily disables cancellation until its status can be verified. Use **Refresh tasks** to retry that check. A read-only credential can view cancellation and stop status for its jobs.
- **JB-11a · UI and MCP · Run failed or missed tasks again.** After the original job is closed and applicable provider stops are confirmed, open **Run failed or missed tasks**. Review the original task numbers and confirm a separate job with its own cap. Verified and cancelled tasks are excluded. MCP callers use `selection: "missed"` in `pool_copy_quote` and in the `data` of the confirmed `pool_copy_job` call. The new job links to the source and shows each original task number. MCP callers can read `detail.copy_source` and `tasks[].source_shard` (zero-based) with `pool_job_status`. The original job shows its five most recent reruns and duplicates, with status and links. MCP exposes the same records in `detail.recent_copies` and flags additional records with `detail.more_copies`. Use **Needs attention** in the task list to find failed, expired, or uncollected tasks across the job. MCP and CLI expose the same view as `pool_job_status` with `needs_attention: true` and `compute-cli status JOB --needs-attention`.
- **JB-16 · UI · Duplicate a job.** Open an owned job in either workspace, choose **Duplicate job**, and review the current quote. Submitting creates a new immediate job using the saved definition and input digests. The coordinator checks current approvals, policy, and budget.
- **JB-22 · UI and MCP · Rename a job.** Choose **Edit job name** in an owned job or confirm `pool_rename_job`. Clear the label to restore the default. Use the stable ID for support and exports.
- **JB-17 · Open · Advanced job controls.** Manual retry, searchable live workload logs and a collector stage for arrays need additional product support. Scheduler-driven retries follow the configured budget and attempt limits.
- **JB-18 · UI · Recover from a partially accepted batch.** Read the submission receipt and open the jobs that were accepted. Correct a rejected entry using a new request ID. Keep the original request ID and payload when the admission response is unknown.
- **CU-05 · UI · Interpret a delayed or interrupted attempt.** In either workspace, check the current attempt’s start time and reconnect deadline. Relocated tasks show the recovery requeue count and the latest previous attempt state. An unconfirmed stop is unresolved. Open attempt history to inspect the signed evidence for each attempt. Both task views show an expired provider assignment, a provider-reported output loss, or a closed pickup window when supported by the record. A lost provider copy still leaves a previously verified result available to the person who saved it. `pool_job_status` exposes the recorded event code, attempt ID, and time in `tasks[].issue` when available. Choose a numbered attempt to see its ID and timeline. In the web app, **Close attempt details** returns focus to the selected attempt. In the installed client, use the attempt history to inspect peer transfers and download evidence pages.
- **CU-05a · UI and MCP · Trace a peer transfer.** Open **View peer transfers** on a web attempt from job details or usage. Expand an entry to see its ID, recorded steps, and any measured segment length and resume offset. A receipt records the transfer, and **Output verified** marks the transfer used for the accepted result. Download the current page as a metadata report. Use the installed client or `pool_job_trace` to retrieve the signed evidence.
- **CU-06 · UI · Check the effect of a schedule change.** Reopen the schedule and check its state and next eligible time. Inspect occurrence history and compare revisions where available. A linked job remains separately inspectable and cancellable. Check recorded reasons for an expired start or overlap skip.

### Collect, retain, and verify results

Use the installed client for result pickup. The customer retains the downloaded copy.

- **JB-12 · UI · Collect and verify a result.** Open the job in the installed client and download its available output. The consumer peer verifies delivery and supported workload evidence before acceptance. JSON, supported raster images, WAV, and FLAC have bounded previews.
- **JB-13 · UI · Recover a partial transfer.** Retry a download from job detail. The receiving peer can resume verified chunks and reconstruct the result locally. Provider retention starts at 24 hours and authorized pickup activity can extend it, up to three days after availability.
- **JB-13a · UI + MCP · Recover from low local storage.** Free space on the receiving client and retry while pickup is open to reuse saved chunks. Batch pickup stops requesting more files and keeps the verified files in the current ZIP. `pool_get_output` returns `result_storage_full` for the same local condition.
- **JB-14 · Mixed · Inspect peer-transfer evidence.** Use **Transfer health** or the attempt details to view available telemetry, peer status, and receipts. Operators can inspect fleet-level transfer records. The installed client can review and download signed evidence pages. The CLI can independently verify those pages with the appropriate public keys.
- **CU-07 · UI · Respond to a missing or rejected result.** Check whether the provider is reachable, the pickup window is still open, and the client recorded a delivery or verification failure. Copy the job and attempt IDs for support. An expired output may require an explicitly reviewed new job.
- **CU-08 · Mixed · Handle a local destination conflict.** If the installed client reports a local conflict, preserve the existing file. Use an available destination when retrying through the supported client or CLI workflow. A file conflict is distinct from an accepted delivery.

### Fund jobs and reconcile charges

Review the financial asset and charge state in **Usage & Billing**, **Usage & balances**, or **Payments**.

- **BI-01 · UI · Read separate balances.** Open **Usage & Billing** or **Usage & balances** to inspect available and reserved values by asset.
- **BI-02 · UI · Explain an accepted charge.** Open **View usage** in the statement to see measured CPU-seconds, the booked rate, the reservation, and any amount released. The statement labels customer charges and provider earnings separately. A USD earning adds to provider payable. Open the attempt from the statement to inspect its evidence.
- **BI-02a · UI MCP · Find a usage or settlement entry.** Open **View job usage** from a job, or search **Usage and settlements** by a job name or ID. Narrow the results by account role, funding type, or inclusive UTC assignment dates. Names are available to job owners. Providers can search their usage by ID. In MCP, use `q` in `pool_search_usage` for name or ID text, and pass `next_after` as `after` to continue.
- **BI-02b · UI MCP · Export a usage statement.** Choose **Export all matches (CSV)** after applying the filters. The coordinator prepares every matching usage entry in a single read, up to 10,000 entries. Narrow the filters if the export reaches the limit. The read-only MCP tool `pool_export_usage` uses the same filters, with no page cursor.
- **BI-04 · UI · Initiate a test purchase and check payment state.** Use an operator-configured Stripe test checkout. The coordinator confirms the resulting state through its payment integration.
- **CU-09 · UI · Explain a held or released reservation.** Follow the usage entry into the job and attempt. Check the booked tariff, measured CPU time, hold, and settlement state. A pending termination can leave a reservation held until reconciliation.
- **CU-10 · Mixed · Resolve an uncertain purchase or refund.** Check the coordinator payment record rather than relying on the checkout return page. Share the operation reference with the operator. A supported test refund depends on authorization and the remaining eligible purchased balance.
- **CU-11 · Open · Buy compute with live funds.** Current payment support is test mode. Production checkout, country-specific payment availability, and real refund and dispute operations need live qualification.

## Provider

The provider wants to know what this machine is sharing, which jobs are permitted, when sharing changes, and how to stop. Use **Share compute** for setup guidance and the local **machine console** on a qualified Linux host for control.

### Enroll, qualify, and maintain a machine

Pool enrollment establishes identity. The machine owner or host administrator still controls runtime qualification and the local sharing baseline.

- **PR-01 · Mixed · Enroll a machine.** In the server, the operator opens **Customers**, selects the customer, expands **Access, sessions and spending limits**, and generates a short-lived, single-use enrollment token. The operator provides the token and public CA privately to the machine owner. Follow **Share compute**, install the Linux provider, and run `compute-agent enroll` on the machine with its protected identity directory.
- **PR-02 · Mixed · Pin and qualify a provider.** The operator registers the supervisor's public key. The machine owner administers the trusted local policy and runtime pins, then runs the doctor check before offering capacity.
- **PR-03 · UI · Inspect resources and readiness.** In the machine console, **Resources** shows detected CPU and GPUs, selected devices, configured CPU/RAM/disk limits, and supported readiness observations. **Diagnostics** distinguishes the UI connection, supervisor, and last known coordinator contact.
- **PR-09 · Mixed · Revoke, rotate, or uninstall.** Operators can revoke a node in **Fleet**. Certificate rotation and uninstall are local administration workflows with documented commands.
- **PR-10 · UI and MCP · Name and find registered machines.** Open **My machines** in either app to search across the account by display name or ID. Owners with write access can save a name or clear it to restore the ID-based display. Read-only credentials can list and search. Revoked machines retain their last saved name. MCP exposes these operations through `pool_list_machines` and `pool_rename_machine`.
- **PR-12 · Open · Guided provider setup across operating systems.** The desktop targets Linux containers. Mac tests have used Colima and Lima. Windows and Docker Desktop qualification remain pending. The machine provider currently requires the qualified Linux profile. Fully guided browser enrollment and native macOS/Windows provider execution remain incomplete.
- **PV-01 · Mixed · Add or replace a machine.** Obtain a separate single-use enrollment token for each installation. Verify each machine's local readiness and each coordinator fleet record. Drain and revoke a retired identity as appropriate.
- **PV-15 · CLI + MCP · Recover enrollment.** A retry with the same pending request can retrieve the original identity until its token expires. The coordinator checks the current account, node, and certificate. The installed client explains the recovery steps in **Share compute** and links to the machine directory.
- **PV-14 · UI + MCP · Check a machine’s first contact.** Choose **Check connection** in **My machines** to follow one registration while the panel is open. The coordinator reports recent contact, stale contact, or revocation. For runtime readiness, open **Diagnostics** on the provider. MCP supports an exact owned-machine lookup by ID.
- **PV-02 · Mixed · Diagnose a failed prerequisite.** Use local diagnostics and the doctor command to distinguish an unavailable local supervisor, stale coordinator contact, missing sandbox controls, and an incompatible runtime or meter. A machine should offer work only when the affected profile is ready. The machine console reports the failed CPU prerequisite and a next step. A failed refresh makes runtime readiness and pool contact unconfirmed until the supervisor responds.
- **PV-03 · Mixed · Maintain the service and identity.** Drain before planned upgrades, trusted runtime changes, or host maintenance. Rotate the node credential through its local workflow. Verify readiness and effective policy before resuming.

### Set the sharing policy

The provider owns the resource selections and local limits. The coordinator matches work against those controls.

- **PR-04 · UI · Limit sharing.** Set capacity, permitted pools and workload versions, and applicable availability within the trusted machine baseline. Changes cannot broaden the administrator's configured permissions.
- **PR-05 · UI + MCP · Share within weekly windows.** In **Availability**, review the timezone, overnight hours, and next transition. Choose days and shorten approved windows locally without changing existing work. MCP clients use the same revision-checked `pool_machine_save_sharing` action. The administrator configures the timezone, outer windows, and finish-before-close rule.
- **PV-04 · UI · Offer CPU-only capacity.** Review CPU, memory, and scratch limits and confirm permitted workloads, pools, and sharing hours. Distinguish detected hardware from selected contribution resources.
- **PV-05 · Mixed · Inspect individual GPUs and permitted prices.** Review device UUID, model, VRAM, and observed contention where reported. Configure supported assets and price floors in trusted local policy. GPU discovery and board-level pricing are available separately from qualified execution and measured earnings.
- **PV-06 · Mixed · Change who can use this machine.** Narrow approved pool and workload choices in the machine console. Use the trusted baseline workflow for changes that require a host administrator. Review the effective selection and when it takes effect.
- **PV-07 · UI + MCP · Plan a vacation or maintenance closure.** In **Availability → Dates off**, pause new work for one or more local days. The schedule covers overnight spillover. Operators can remove their own dates. Administrator dates stay in effect. MCP uses the same revision-checked sharing action.
- **PV-16 · Open · Manage richer local rules.** GUI authoring for pricing, trust, duration, and isolation controls remains incomplete.

### Observe work and control participation

Local controls and runtime state remain useful even when the coordinator is unavailable.

- **PR-06 · UI · See local work.** Open **Running Here** to inspect assigned work and its local supervisor state. Provider machine events and account earnings are available in their respective consoles.
- **PR-11 · UI · Check readiness for new jobs.** The machine overview shows the current blocker and a relevant next step. It displays local work, occupied worker slots, sharing hours and recent coordinator contact separately. If the supervisor stops responding, the console labels the last snapshot as stale and keeps local emergency stop available.
- **PR-07 · UI · Pause admission or resume.** **Pause new jobs** leaves authorized work running. Resume remains subject to readiness, policy, and sharing hours.
- **PR-08 · UI · Drain or stop locally.** Drain finishes current work and stops admission while the agent can continue reporting. Emergency stop operates through the local supervisor and distinguishes confirmed and unconfirmed termination. Fully disconnecting the background service is an administrator operation.
- **SC-06 · Mixed · Recover an interrupted provider.** Runtime leases and fencing control reconnect, expiry, and eligible retries. The interfaces display recorded attempt outcomes. Operators can inspect the reconnect deadline and peer logs. The isolated CPU test verified expiry enforcement by the local guard with the engine socket inaccessible.
- **PV-08 · UI · Choose the right stop control.** Pause to stop new admission. Drain for planned maintenance and check active work before shutting down. Use emergency stop when platform tasks need to terminate immediately. Review the confirmation status.
- **PV-09 · Mixed · Handle a lost coordinator connection.** Inspect local attempts and last successful contact. Reconnect is 180 seconds by default, configurable from 120 to 300 seconds and bounded by the hard runtime deadline. When the lease expires, the local guard enforces the deadline and the coordinator fences the attempt.
- **PV-10 · Mixed · Serve outputs and manage retention.** Keep the provider reachable for encrypted result pickup. Use the attempt and transfer records to investigate an interrupted or unconfirmed delivery. Apply the configured artifact-retention procedure when the collection window closes.

- **PV-START · UI · Earn ten credits once.** Open the workspace tour and the Overview checklist. Enable an eligible CPU offer to another active member of the same credit-enabled private pool. See the one-time registration award in Usage & billing. Further earnings require other members to accept paid results. See [eligibility](billing.md#one-time-registration-award).

### Review earnings and payment eligibility

Account statements show provider activity. The machine console focuses on local operations.

- **BI-03 · UI · Inspect provider credits and payable.** Review the provider account's recorded settlements and wallet balances. Online registration and idle time have no contribution payout.
- **BI-05 · UI · Start provider test onboarding.** Use the installed client's **Payments** controls where test Connect is configured. Test transfers are distinct from bank payouts.
- **PV-11 · UI · Explain why an attempt earned nothing.** Compare the accepted-delivery state with provider settlements and the selected tariff. Idle registration and owner-only work create no marketplace earnings. Failed or unaccepted deliveries follow the pool's billing rules.
- **PV-12 · Mixed · Track a provider payment.** In configured Stripe test mode, distinguish onboarding eligibility, payable USD, a transfer to the connected Stripe account, and a bank payout. Preserve the operation reference if an operator needs to reconcile it.
- **PV-13 · UI MCP · Review usage and earnings by machine.** Open **My machines → View usage** for an owned machine, including a revoked machine. Inspect measured CPU time, usage coverage, and settled earnings by asset across the selected filters. Export the statement or pass `machine` to `pool_search_usage` and `pool_export_usage`. Production payouts and attributable GPU-active earnings still require qualification.

## Administrator

The platform administrator starts in **Customers**. Related records live in **Fleet**, **Jobs**, **Workloads**, **Peer transfers**, **Audit log**, and **Billing**. Host-level policy, privileged setup, and machine shutdown belong to the provider's local administration workflow.

### Manage accounts, permissions, and quotas

The administrator needs to see effective customer access and the impact of changes on live work and credentials.

- **AD-10 · UI · End a specific sign-in or token.** [Match the public ID](console.md#revoke-one-credential), confirm the impact and verify the audit record. Only the chosen token and its dependent sessions lose access when you revoke a token.
- **AD-09 · UI · Inspect PostgreSQL and review changes.** Sign in at `/admin`, open [Database](console.md#database-administration), choose a table and review the redaction notice. Add or delete a customer pool membership or admission limit with a reason. Select **Table history** and open the event number to check who changed what.
- **AD-01 · UI · Find a customer and inspect activity.** The authorized operator lands on **Customers**, then selects a customer to inspect identity, jobs, schedules, owned providers, access, and supported audit history. **Usage and settlements** includes credit and USD holds before a measurement arrives. Open a row to see reserved, released or settled amounts and trace the attempt or spending hold.
- **AD-02 · UI · Invite, reissue, or revoke.** Open **Invitations** to create a pending invitation, reissue its credential, or revoke it. Share the code through an approved private channel.
- **AD-03 · UI · Manage access and quotas.** Use customer detail for supported username changes, pool membership, outstanding task and schedule limits, wallet spend limits, provider enrollment issuance and revocation, and session or API-token revocation.
- **AD-04 · UI · Suspend or reactivate a customer.** Review the impact shown by the console, then confirm the access change. Historical job and financial records remain available to authorized operators.
- **AC-06 · Mixed · Inspect and revoke access.** Operators can review account session and active token counts, then revoke sessions and consumer tokens from customer detail. Scoped bearer issuance and identity-provider configuration also have CLI workflows.
- **OP-01 · UI · Review and revoke unused enrollment access.** Inspect the customer's pending enrollment count, issue a short-lived token for a new machine, or revoke unused tokens. Share issued codes privately. Use Fleet for an already enrolled device.
- **OP-02 · UI · Contain a compromised account.** Select **Suspend and revoke access** in customer detail to close sessions and revoke customer API tokens and unused enrollment codes. Check the audit event and [review remaining credentials](authentication.md#suspected-credential-loss) before restoring access. Review affected attempts and distinguish a stop order from confirmed termination. Keep execution and financial history available to authorized operators.
- **OP-03 · Mixed · Investigate an account limit.** Review pool membership, task and schedule limits, per-asset spending limits, and account activity. Confirm how the change affects new and already admitted work. Document the action with the appropriate audit event.

### Operate the fleet, queues, and transfers

The administrator needs to trace the same events from the job, account, and machine views while respecting scope.

- **AD-05 · UI · Inspect fleet capacity.** Open **Fleet** to see recent check-ins, pool sharing, registered resources, and outstanding reservations. Search by machine name, ID, or customer, and filter by availability across every page in the selected scope. Open a machine to see the latest report times, why sharing is unavailable, and the attempts that still hold reservations. **View machines** in customer activity limits Fleet to that customer. **Back to customer** restores their activity panel. Revoked machines remain in audit history.
- **AD-07 · UI · Inspect jobs, transfers, and audit.** Open the corresponding operator section for queued or failed work, transfer evidence, and audited changes. Financial totals remain in financial views.
- **SC-07 · Open · Deployment-specific recovery.** After the reconnect deadline, a real CPU task was reassigned to another independently enrolled Linux guest and settled once. Both guests ran on one host. Failover between two physical providers remains to be verified. [Verification scope](../evidence/README.md)
- **OP-04 · UI · Explain effective capacity.** Compare registered machines, online machines, fresh offers, reservations, and eligibility for the particular workload. Read individual GPU memory values. A recently seen provider may still lack a matching offer.
- **OP-05 · UI · Triage a blocked job.** Follow job, task, and attempt records. Inspect the queue reason, assignment, fence, deadlines, delivery status, and applicable spending authorization.
- **OP-15 · UI · Investigate a customer’s failed or blocked job.** Open customer activity and choose a recent job needing attention. Review the queue reason or select an execution attempt to see its provider’s latest contact, recorded usage and settlement. Open the linked machine, transfer or spending record for more detail. Investigation reads are recorded in the audit log.
- **OP-06 · Mixed · Triage a disconnected provider.** Check the grace deadline, old attempt fence, local termination evidence, and replacement eligibility. Keep unresolved capacity and financial holds visible until their recorded transitions. In an attempt timeline, check when the assignment was invalidated and whether a provider stop was confirmed. The timeline separates assignment-to-start, start-to-output, and output-to-verification wall time from measured CPU time.
- **OP-07 · UI · Revoke a compromised machine.** Revoke its selected node identity in Fleet. Verify the audited change and review existing attempts and result availability separately.
- **OP-08 · Mixed · Trace a failed peer transfer.** Correlate the attempt with permit, source and receiver reports, byte counts and timestamps. Add provider or consumer peer diagnostics where needed. The coordinator stores evidence metadata, while peers hold the output bytes.

- **OP-17 · UI · Diagnose a local admission block.** Filter **Fleet** to restricted machines. A current poll can report low disk space, an owner pause or stop, or a full local worker limit. The machine can still be online while it declines new jobs. When a low-disk block is shown, the owner can review the measured space and minimum under **Machine Console → Resources**. Fleet shows the report time and withdraws the offer on receipt of the blocked poll. A fresh ready poll can restore the offer after the cause clears and normal eligibility checks pass.

### Govern workloads and review the audit trail

Review any executable change under the workload admission policy before it becomes available to customers.

- **AD-06 · UI · Review, publish, or revoke a workload.** Inspect the signed review and admission information in **Workloads**. Use authorized actions to publish or revoke the exact version.
- **OP-09 · Mixed · Review evidence and publish an exact version.** The reviewer checks image digest, publisher, SBOM, provenance, licenses, network needs, and workload restrictions. An authorized operator verifies and publishes the signed review through **Workloads**.
- **OP-10 · UI · Revoke an unsafe or obsolete version.** Revoke the exact version and review the resulting audit event. Inspect schedules and queued work referencing it. Review already running attempts independently and use the relevant stop control when appropriate.
- **OP-11 · UI · Review an administrative change.** Locate records by entity or event sequence and inspect the recorded actor, action, timestamps, and outcome where available. Keep sensitive values out of support material and exports.
- **OP-12 · Open · Expand policy, logs, and audit access.** Richer policy denial and telemetry incident displays and scoped log streams and exports need further support.

### Reconcile finances and maintain the pool

Operators handle payment operations and deployment recovery using dedicated authorized procedures.

- **BI-06 · UI · Inspect financial operations.** Operators use **Billing** to view payment and reconciliation records and perform the supported test operations with the required authorization.
- **BI-07 · Mixed · Use a private pool without payments.** The operator configures owner-mode workloads and scoped access. Customers submit owner-mode jobs through the same job builder.
- **BI-08 · Open · Live financial qualification.** Live payments, country-specific payout eligibility, and real GPU activity tariff qualification require the relevant operational credentials and verified hardware. Unknown telemetry is presented as unavailable when attributable usage cannot be determined.
- **AD-08 · CLI · Provision, back up, and operate the pool.** Linux deployment uses PostgreSQL, coordinator TLS and signing keys, constrained provider services, and operator procedures for recovery, metrics and rollback.
- **OP-13 · Mixed · Reconcile an uncertain financial operation.** Compare the test-mode Checkout, refund, dispute, or transfer reference with the coordinator state and ledger. Use documented recovery for uncertain or reordered external events.
- **OP-14 · Mixed · Verify resource accounting.** Follow the authorized tariff, measured usage, accepted delivery, and settlement. Distinguish aggregate CPU execution time, estimated GPU activity, allocated time, and unknown telemetry. Use the matching meter and asset.
- **OP-18 · CLI · Restore or upgrade the coordinator.** Back up PostgreSQL and protect deployment credentials. Restore an isolated copy first and reconcile attempts, leases, holds, and deadlines before allowing new dispatch. Peer-held files remain subject to peer retention and availability.
- **OP-16 · CLI · Investigate a pool outage.** Check readiness, PostgreSQL health, queue delay, scheduler lag, stale offers, lease expiry, and payment reconciliation using supported operational tools and evidence. Establish the last known state before modifying permissions or recovery settings.

### Deployment and maintenance

- **OP-19 · CLI · Use a managed PostgreSQL service.** Configure the writer, CA and separate maintenance and runtime credentials. Test TLS and [check the schema](operations.md#check-the-active-schema) before starting the restricted service. See [external PostgreSQL](external-postgres.md).
- **OP-20 · CLI · Run a private Hub on AWS.** Use the [EC2 runbook](../deploy/aws/README.md) for RDS, Secrets Manager, versioned S3 trust files and optional CloudWatch forwarding. Inputs and outputs remain with peers. Test IAM and network access on your own deployment before opening admission.
- **OP-21 · CLI · Maintain the database.** Compare SQLx checksums with the reviewed source, rehearse a restore, apply upgrades as the maintenance role and verify the runtime login. Follow [index maintenance](operations.md#postgresql-index-maintenance) before changing query plans.
- **OP-22 · CLI · Connect a client failure to a server request.** Match the request ID, UTC time and action in [bounded logs](logging.md). Record the job, attempt or transfer ID separately. Do not copy credentials, request bodies or result bytes into a support report.
- **OP-23 · CLI · Qualify a release.** Match all [four components](release-readiness.md#verify-all-four-components), then verify the exact packages, signatures, restore behavior and target hardware. Check older evidence against the current build inputs.

## Journeys across roles

### A first job reaches the customer

1. The administrator publishes an approved workload and grants access to a compatible pool. The provider enrolls, qualifies the machine, and chooses its sharing limits.
2. The customer can choose **Open text sample** in the installed client, review the pool and spending cap, and submit. For web submission, register a file under **Job batches → Register input files** in the installed client. In the web job builder, choose **Refresh inputs** and select a registered input for each task. Keep the client running for peer-to-peer staging. The coordinator selects an eligible provider.
3. The provider runs the attempt within local policy. The customer downloads and verifies the output. The coordinator records acceptance and settles applicable usage once.
4. Check the **Jobs**, **Running here**, **Peer transfers**, and usage views for the corresponding states. Use JB-04, JB-12, PR-06, OP-05, and OP-14.

### A provider disconnects mid-job

1. The provider checks local work and last contact. The customer and operator track the current attempt and its reconnect deadline.
2. After expiry, the local watchdog stops owned work and the coordinator fences the attempt. The operator reviews termination and potential reassignment. Eligible work may be attempted by another machine.
3. The customer continues following the same logical job. A stale attempt cannot replace accepted output. An isolated test verified the watchdog. A second test verified reassignment and settlement across two enrolled Linux guests on one host. Failover across two physical providers remains open. Use SC-06, SC-07, PV-09, and OP-06.

### A schedule pauses or loses workload approval

1. The customer reviews the upcoming times, timezone, and per-run cap.
2. A pause stops future eligibility. An edit updates future occurrences. A workload revocation separately prevents new authorized launches under that version.
3. The customer reviews skipped or expired occurrences where recorded. The operator traces the version and decision. Review or cancel an existing job separately. Use SC-02 through SC-05 and OP-10.

### A large batch loses its connection

1. The customer submits a valid batch with distinct request IDs and keeps the original file.
2. The customer filters the receipt and replays unchanged uncertain requests. The operator can correlate submitted IDs with the authorized records available.
3. Acknowledged requests resolve to their original jobs or schedules. A real PostgreSQL test exercised 200 MCP admissions and returned the same IDs on replay with dispatch disabled. Use JB-06 through JB-08.

### A paid job settles or a payment stalls

1. The customer confirms the asset, meter, and cap. The provider reviews the accepted attempt and checks its earnings after settlement.
2. The operator reconciles the hold, charge, released remainder, and peer delivery evidence. Check external payment operations separately through the configured test integration.
3. Confirm a single ledger outcome for accepted usage and preserve unknown or unresolved states for investigation. Use BI-01 through BI-06, CU-09, and OP-14.

## Permissions and failure states

Use these scenarios when reviewing new UI designs or writing acceptance tests.

- **PS-01 · Customer scope.** A customer can inspect their own jobs, schedules, balances, and results. Switching the identifier to another account's record must still enforce authorization in the API. A provider may see the attempt data required for its assignment. The administrator uses a separately authorized workspace.
- **PS-02 · Provider control.** A signed dispatch still has to satisfy local CPU, memory, disk, GPU, pool, workload, and time constraints. A missing required runtime or meter must surface as unavailable or blocked. Resume and retry must stay within the same local constraints.
- **PS-03 · Output privacy and trust.** Show who holds the result, its pickup deadline, and what verification was observed. Track receipt evidence without placing result files on the coordinator. A signed receipt identifies its reporter. It cannot guarantee that the provider host was honest or unable to inspect its workload.
- **PS-04 · Empty, stale, and failed views.** Offer a next action for a new account or empty catalog. Show when displayed capacity or the last machine contact was observed. Distinguish a valid zero from missing telemetry, filtered-out data, and permission denial.
- **PS-05 · Actions with delayed outcomes.** Show cancellation requested separately from confirmed or unconfirmed termination. Preserve input when validation fails. Reflect payment and settlement only after the coordinator confirms them. A lost response should offer a safe recheck or retry.
- **PS-06 · Shipping a workflow.** Check keyboard access, focus after updates, readable error and empty states, narrow layout, and operation on real scoped data. A synthetic demo can validate interaction. Provider controls, payment state, GPU metering, and cross-machine recovery also need evidence from their real environments.

## Verification and launch

Use the [interface rollout](interface-rollout.md) for launch commands and observed browser, PostgreSQL, and isolated CPU results. See the [platform verification notes](verification.md) for execution boundaries, [console guide](console.md) for role and UI entry points, [recovery guide](recovery.md) for leases and retries, [billing guide](billing.md) for tariffs and settlement, and [operations guide](operations.md) for maintenance. The client repository’s `README.md` includes installation, the Linux machine console, and batch and local MCP examples.
