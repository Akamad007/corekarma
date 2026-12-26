# CoreKarma Hub UI features

The [server console](README.md#open-the-console) uses individual accounts.
The authenticated session determines which screens and actions are available.

Customers and administrators signed in with a password can open
[Browser sessions](README.md#review-your-browser-sessions) to inspect
their own sign-ins and revoke another session. **Sign out** ends the
current session. Client tokens have separate controls.

## Customer workspace

| Screen | What you can do |
| --- | --- |
| Overview | Follow the setup checklist, inspect blocked work and find results before pickup expires. Progress comes from server records. An earlier peer registration cannot confirm current connectivity. |
| Settings | With a password session, [manage client tokens](README.md#manage-a-client-token). Issue read-only or job access, inspect active IDs, source and expiry, and revoke one token. |
| Compute & pools, My machines | Compare provider offers and check your registered machines. Capacity depends on provider availability, approval and local limits. |
| Workload catalog, New job | Choose an approved version, select registered inputs, set task count and timing, and review the rate and cap before submitting. |
| Jobs | Search history, inspect tasks and attempts, request cancellation or review a copy of missed work. Collect and verify files in the installed client. |
| Batch history | Check receipts and distinguish accepted, rejected and unconfirmed requests after a batch upload in the installed client. |
| Schedules | Preview future or recurring runs in the selected timezone. Edit timing or pause upcoming runs. Cancel an active job separately. A scheduled time makes work eligible for dispatch. |
| Usage & billing | Compare available and reserved balances, measured CPU time, rates and settlements. GPU receipts show allocation time, estimated activity and unknown intervals. Check test purchases when enabled. |

The workspace tour opens after successful authentication, including account
creation or invitation acceptance. Reopen it from the header. A refresh of an
existing session leaves the tour closed.

## Administration

- **Database**. [Sign in at `/admin`](README.md#inspect-database-records)
  with an administrator password. Inspect redacted records by table,
  add or delete pool memberships and admission limits with a reason,
  and review changes in the audit log. Standard sign-in, customer and
  auditor sessions cannot open the database browser.

- **Operator history**. Open **Table history** for CLI account, pool,
  credential and machine changes. See the PostgreSQL login and whether
  a request changed the record.
- **Selective revocation**. Close one active customer session or revoke a
  customer client token and its dependent sign-ins. Check the reason in
  **Table history**. Other tokens and jobs continue.

- **Customers and Invitations**. Search accounts and inspect usage, balances
  and owned machines. Invite customers, check expiry and revoke unused
  invitations. Review the impact before confirming suspension or restoration.
  Customers must sign in again after restoration. Revoke compromised API
  tokens and provider credentials separately before restoring access.
  Administrators can issue one-time provider enrollment tokens and grant
  whole compute credits with a reason recorded in the audit log.
- **Incident response**. [Suspend and revoke access](README.md#contain-a-compromised-customer-account)
  for an active or suspended non-admin customer. Review the impact, revoke
  sessions, customer API tokens and unused provider enrollment codes, and
  check the refreshed customer and directory records.
- **Fleet**. Compare registered and online capacity. Inspect provider reports
  and review eligible capacity for approval. Only the machine owner can
  change local permissions.
- **Workloads**. Verify a signed workload review and check allowed versions.
- **Jobs and Peer transfers**. Inspect attempts, transfer records, byte counts
  and verification status. Output files stay on the peers.
- **Billing and Audit log**. Investigate ledger entries and trace account and
  policy changes.

A separate **auditor** session can read recent jobs, machine check-ins
and account balances. It has no administrator actions.

## Trace a customer job

1. In **Workload catalog**, choose an approved version. In **Compute & pools**,
   check the offer against the pool, workload, resources and price. Register
   new file inputs in the installed desktop first.
2. Review the tasks, timing, asset and spending cap in **New job**.
   Use **Schedules** for future eligibility. A paused schedule leaves existing
   jobs intact. Use **Jobs** to request cancellation of a particular run.
3. In **Jobs**, check the job ID, task number and latest attempt. **Edit job
   name** changes the display label. Inspect earlier attempts before starting
   a separately funded copy. Recover a missing batch ID from **Batch history**.
4. Use the installed desktop that holds the decryption key to collect results.
   Check **Usage & billing** for recorded settlement. Keep the job and
   attempt IDs when [checking a charge](README.md#check-a-credit-balance).

## Investigate as an administrator

| Start here | Follow the evidence | Decision |
|---|---|---|
| **Customers** and **Invitations** | Check identity, access, pending code expiry and recent usage. | Revoke an unused invitation or [contain a compromised account](README.md#contain-a-compromised-customer-account). Check active work and machine credentials separately. |
| **Fleet** | Compare registered capacity, last contact, an active offer and remaining resources. Inspect restrictions and pending work. | Ask the owner to address local limits or readiness. Approval alone cannot open an owner's sharing window. |
| **Workloads** | Compare the exact version, publisher and review evidence. | Review the effect of revocation on future dispatch. Check active attempts separately. |
| **Jobs** and **Peer transfers** | Follow the task to its attempt and inspect transfer records, receipt and last contact. | Distinguish a blocked launch, a lost provider and an output awaiting pickup. The Hub has no copy of the customer's file. |
| **Billing** | Match the asset, attempt, measured usage, rate and settlement. | Investigate an open hold separately from a settled debit. Never overwrite a balance to resolve a mismatch. |
| **Audit log** and **Database** | Match actor, time, target and outcome. For CLI changes identify the database login under **Table history**. | Use the [dedicated database sign-in](README.md#inspect-database-records) for supported changes. Check the recorded reason afterwards. |

## Availability and credits

Owner jobs are free. In a credit-enabled pool, the first qualifying shared
CPU offer earns [10 credits once](README.md#check-a-credit-balance). Later
earnings require accepted credit-funded work for other accounts. GPU-only
offers do not qualify for the award. Credit CPU jobs have a one-credit
minimum per run split across tasks. The catalog directs GPU submissions to
the installed client. Enabled pools offer fixed-price GPU vector results.
Cash-funded dispatch and credit withdrawals are unavailable.

Update this list when a visible workflow changes.
