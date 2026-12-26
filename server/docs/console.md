# Server console

## First sign-in

After each new sign-in or signup, **Workspace tour** explains the actions
available to your role. Choose **Next**, open a destination, or skip the tour.
Reopen it from the header. Refreshing the page keeps the current session.

**Overview → Getting started** tracks account setup from coordinator records.
Pair the desktop, register an input, and check an eligible machine. Enroll
and share an approved machine to [earn ten credits once](billing.md#one-time-registration-award).
A registered peer shows prior setup. It does not prove a current connection.
After changing settings on another machine, choose **Refresh data**. Then
review a job, submit it and collect a verified result from the provider.


The server console uses Royal Blue (`#4169E1`). The desktop customer client
uses its light blue theme (`#CFEAFF` header).

The server introduces CoreKarma on the sign-in page. Administrators land on
**Customers** after signing in. The customer totals cover the pool and exclude
administrators and the system issuer. The regular customer view shows the
signed-in customer's balance and can issue a client token from an eligible
password session.

## Browser sessions

After signing in with a password, open **Browser sessions** in the header.
The current session appears first. To close another sign-in, match its ID
and time, select **Revoke**, then check the updated list. Use **Sign out**
for this session. If you lose a client token, revoke the token too. Closing
a browser session alone leaves the token usable.

## Operator workflows

**Customers** is the administrator's starting page. Search by username or full
account ID, and filter by role or access status. Open a customer to see usage and
follow links to their jobs, schedules, spending holds and audit events.

**Pool capacity** shows registered and online inventories. A reservation stays visible
while stop confirmation is outstanding. Unreserved capacity counts online
providers with a recent offer and no coordinator reservation. Admission still
depends on the requested workload, provider policy and spending limits.

**Jobs** links scheduled runs, tasks and attempts. Open an attempt to see its
fence, lease and reconnect deadlines, recorded evidence types and related
transfers. **Peer transfers** lists permit issuance, signed receipt timestamps and
confirmed encrypted result bytes. **Audit log** searches by event sequence or
affected record ID. **Billing** shows holds, ledger entries, test purchases and
payment operations that may need reconciliation.

## Customer access

Select a username on **Customers** to open that account's current contributed
CPU, GPU, RAM, and scratch capacity and its usage history. Usage covers work
the customer submitted or hosted. It shows the resources reserved for each
attempt, the measured CPU time, and the settlement asset and amount. The
coordinator records which administrator opened the account activity.

On **Customers**, **Suspend** blocks the customer's access and requests
termination of their running work. **Restore access** permits future dispatch
and sign-in again. Suspended browser sessions require a fresh sign-in.
The audit records include the administrator who changed access. Manage
administrator access from the coordinator host.

### Suspected account compromise

Open the customer's **Access, sessions and spending limits**. **Suspend and
revoke access** suspends the customer and revokes browser sessions, customer
API tokens and pending enrollment codes together. Use it even if the customer
is already suspended. Check **Audit log** and the refreshed customer detail
before any retry. Counts at confirmation are a snapshot. Audit totals count
rows removed, including expired session and customer token rows still present.
Review attempts, enrolled providers, operator tokens, identity mappings and
passwords separately before restoring access.

The admin console posts `{"action":"contain_account"}` to
`/console/admin/accounts/{account}/manage`. It requires an administrator
session, the current `X-Compute-Session-View`, the console request header
and a matching HTTPS origin. Administrator accounts and the system issuer
cannot be targeted. No new database migration is needed.

## Customer job monitoring

Open a job to see its task counts, dispatch finding, and the last successful
status check. Active jobs and jobs waiting for stop confirmation refresh every
15 seconds while the tab is visible.
If a check fails, the page marks the displayed status as last known and
retries with a longer delay. **Refresh tasks** requests an immediate check.
When a task is ready to collect, open the job in the installed client.

A funding-related dispatch finding shows the reservation needed for the next
attempt and the available balance or cap allowance when those values were
observed. Existing holds and settled spend count against the applicable cap.
In **Usage & billing**, **Spending allowances** shows the remaining daily
and monthly amount by payment method and when each UTC period resets.
The balance for the payment method still applies at dispatch.
Paid job reviews show the current balance and allowances against one
attempt’s required reservation. You can save a schedule before funds or
allowance are available. Each run is checked again at dispatch.

## Customer batch history

The history list shows when the pool checked job execution and how many jobs are
in progress, need attention, or have outputs ready to collect. Select a count to
open the receipt with that filter applied. A job can appear in more than one
category. Refresh history for a new snapshot. If a refresh fails, the list labels
previously loaded execution states with their last check time.

Open a receipt to track the confirmed jobs together. Filter by work in progress,
requests that need attention, or outputs ready to collect. Each job shows task
states, the latest dispatch finding when applicable, and the earliest peer
collection deadline. Use the job link for task details and retrieval. A confirmed
schedule links to its own runs. The receipt refreshes while confirmed jobs are
active or requests are still unconfirmed, and labels stale or unavailable status.

Batch files can give each request an optional `label` of up to 64 characters.
Search for that label in history or inside a receipt. Requests without labels use
their original position in the batch, and the request ID is still visible for
support. Labels are account-visible receipt metadata.

In **Jobs**, search the account's full history by a job name, workload name,
template identifier, or job ID. Search terms also match part of a name or ID.
Sort the full history newest or oldest first, or narrow it to scheduled runs,
immediate runs, or a job state. Search, filters, sort and the current page are
reflected in the console URL.

Monitoring credentials can use `GET /v1/jobs/history` with optional `q`,
`status`, `sort`, and `after`. It returns up to 100 `jobs` with a
`next_after` cursor when another page exists. Keep the same search, filter
and sort when requesting another page. The existing `GET /v1/jobs` continues
returning a list.

The submission review groups the exact maximum per attempt, run cap, and unit
rate before the final action. The available balance and period allowances are
the values observed at the check. The pool checks funding again at dispatch.

If the connection drops while submitting, open **Resolve submission**.
The pool saves a single request reference for the account before it creates
a job or schedule. Sign in on another tab or device with that account to
continue. **Check pool status** opens the original job or schedule when it
exists. **Resend original request** is available while the reviewed form is
still open. **Withdraw unconfirmed request** prevents late delivery from
creating new work and lets you start over. Browser recovery stores the
request ID and a fingerprint of the reviewed form before admission.

A confirmed refusal shows the reason and reopens the form for changes. The
browser keeps the current draft and requires a fresh review before submission.
`GET /v1/submissions/{id}` returns `accepted`, `unconfirmed`, `withdrawn`,
or `rejected`. A rejected receipt includes a stable reason and a public message.
An unconfirmed result means there is no committed result at
the time of the check. `POST /v1/submissions/{id}/withdraw` is a write
operation and resolves the race with submission under the account's
admission lock.

Set **Job name** in the job builder to identify a job from the moment it
enters the queue. One-time and recurring schedules pass their name to each
run. Leave the field empty to use the workload name. Named API submissions
use `{"definition": <standard request body>, "label": "Name"}` with the
same `Idempotency-Key` header. Retrying a request uses the same name and key.

Open a job and choose **Edit job name** to name a standalone job or override
its batch request name on job screens. Leave the field blank to restore the
batch name or workload. The same name appears in the overview and Jobs list.
Names are display metadata for the job and do not change its execution or cap.

In the **Batch history** workspace, customers can search for batches submitted
from any of their clients. Search by name, batch, request, job, or schedule ID.
Open a receipt to see pool-confirmed jobs and schedules, requests awaiting
confirmation, skipped entries, or request ID conflicts.

The pool derives acceptance from its submission records and checks that the
canonical request hash matches. Batch metadata contains the name, request
IDs, and hashes. The original client retains retry definitions, and peer
storage continues to handle input and output files.

The account-wide API accepts monitoring credentials for reads and a consumer
write credential for registration. Each account can record up to 2,000 batch
receipts. Clients retain a local receipt when account history reaches that
limit or the coordinator has no batch-history route.

Account batch history separates `conflict` and `withdrawn` from `unconfirmed`.
A submission with the same ID and different content receives HTTP 409 with
`submission_id_conflict`. An ID withdrawn before admission receives HTTP 409
with `submission_id_withdrawn`. Both are final for that ID. Retrying an
accepted request with its original content returns the original job or
schedule. A late withdrawal of an accepted request returns that same record.

## Customer schedules

In the desktop client, choose **Schedules** to see one-time and recurring runs,
their next eligible time in UTC, and each schedule's revision. Use **View run**
for the occurrence snapshot or **Open job** to track a materialized job and get
its results. **Pause schedule** stops future occurrences. Open the job itself
to request cancellation of active work.

**Edit schedule** previews the next ten eligible times before saving changes to
the timing, workload definition, or catch-up limits. Existing runs retain their
original snapshots. If another session saves an edit first, reopen the schedule
to get its latest revision. Scheduled times confer eligibility to start when
matching capacity is available.

## Workload catalog

Open **Workloads** in the admin console to inspect published and revoked versions.
**Verify signature** accepts a publisher-signed JSON envelope up to 16 KiB and
shows its pinned image, provenance and SBOM digests, license, and resource limits.
**Publish this version** submits the same file for verification again before the
coordinator adds it to the customer workload list.

The coordinator uses its configured publisher public key. The publisher
signing key stays with the reviewer. The reviewer must inspect upstream
provenance, scan results, licenses, and the workload policy before signing.
The console displays signed evidence digests and verifies the envelope. It
does not retrieve the evidence or scan images.

**Revoke** removes that immutable version from new submissions and dispatch.
Scheduled work is rechecked before dispatch. Review verification, publication,
and revocation identify the operator in the admin audit records.

## Customer capacity and credits

The desktop client opens on **Overview** with a first-job guide, recent jobs and
available balances. Open **Find compute** to check provider offers. **New job** opens
the submission form. **Usage & balances** shows the wallet breakdown
and the same account-specific usage statement as the customer activity audit.

The capacity table groups offers by provider owner. It includes the signed-in
account's registered nodes and recent shared offers when the provider policy
includes the customer and both accounts belong to a matching pool.
For shared owners, only the matching nodes are counted. Capacity reports
stay current for 30 seconds. A connected peer can remain online after its
offer ages out. Actual dispatch also checks local availability windows,
workload rules, live reservations, and spending authorization. Other
customers' wallet balances are private.

In the job builder, **Pay with** determines the pool choices. No-charge jobs use pools
reported by your own machines. Paid jobs show pool memberships on your account. A membership
can remain visible while its providers are offline. Clients can refresh the list in place.

Enter paid rates and per-run caps directly in credits or USD. For example, a limit
of 2.50 credits with a maximum of 0.0025 credits per CPU-second authorizes up to 2.50
credits across all attempts in that run. Use a decimal point and up to six fractional
digits. Changing payment assets clears the prior rate and cap. The job JSON and API still
use fixed-point integer millionths, so the amounts are submitted exactly.

For a one-time run, choose the date, time and a named time zone. The
coordinator resolves the instant and asks you to choose if the clock repeats
that time. If a clock change skips it, choose another time. Fixed UTC offsets
and explicit timestamps are available under **Enter start time as**. The saved
one-time run is a fixed instant. For recurrence, choose a daily, weekday or
weekly preset and a named time zone, or enter custom cron. The preview shows
the chosen local time alongside UTC. Capacity is checked when the run is ready to dispatch.

The coordinator uses its bundled IANA rules for recurrence so its decisions
are consistent across hosts. The first confirmed instant of an existing
schedule is already stored in UTC. After a coordinator upgrade that changes a
zone’s rules, pause and resume an affected schedule to recalculate that next
instant from its saved rule.

Open **Schedules**, choose **View schedule**, and select **Edit schedule
timing** to preview and save new times. The timing edit leaves the workload,
spending cap and pause state in place. If another session changes the schedule,
review its saved revision and preview your draft again before saving.

In the installed client, **Review costs** opens the confirmation for a paid
job. For a paid schedule, **Review schedule & costs** previews eligible start
times and the cap for each run. Confirm within two minutes of the quote using
the same inputs, resources, prices, and timing. A cap below the quoted
maximum for the first attempt must be raised before confirmation. The review
flags a low balance. Funds and capacity are checked again at dispatch.

The CPU quote checks up to 128 recent authenticated provider reports for the selected pool,
workload version, runtime, limits, current sharing window, meter, and rate. The result is
a snapshot at the displayed time. Actual resource occupancy and payment eligibility are
checked at dispatch, and a future or recurring run can see different capacity. The quote
does not reserve a slot. The coordinator keeps only the latest report per provider and
returns the aggregate check status without provider identities or private policy details.
After upgrading, previously enrolled providers appear in this check after their next claim poll.

## Passwords and signup

Open the coordinator's HTTPS address and select **Password** to sign in with a username and password. Enable self-service signup when starting a pool with `POOL_ALLOW_SIGNUP=1`. **Create account** appears in the sign-in screen while this setting is active. Signup creates a regular account with its own jobs, provider records and balances. It starts without compute credits or private pool membership. A regular password session can generate a one-hour consumer token for the desktop app.

The coordinator stores a salted Argon2id verifier. Use a password of at least 15 characters. Browser credential requests have a 12-per-minute limit per connection source address. PostgreSQL also limits password attempts on each existing account across coordinators. Signup is closed by default.

## Administrator setup

The native examples use the packaged binary in `./bin`. In a source
checkout, use the release binary built by Cargo. For a Docker coordinator,
use your Docker installation guide and run operator commands inside the
server container.

Create an account from the coordinator host and explicitly assign its administrator password. Set the same `DATABASE_URL` used by the coordinator. Supply the password in a private file owned by the operator. This Bash example reads it without echoing it.

```sh
umask 077
SERVER=./bin/compute-server
ACCOUNT=$("$SERVER" account --name pool-admin)
ADMIN_PASSWORD_FILE=$(mktemp)
read -r -s COMPUTE_POOL_ADMIN_PASSWORD
printf '%s\n' "$COMPUTE_POOL_ADMIN_PASSWORD" > "$ADMIN_PASSWORD_FILE"
unset COMPUTE_POOL_ADMIN_PASSWORD
"$SERVER" console-password --account "$ACCOUNT" --password-file "$ADMIN_PASSWORD_FILE" --admin
rm -f "$ADMIN_PASSWORD_FILE"
```

Sign in as `pool-admin`. **Records** shows jobs, schedules, occurrences, tasks,
attempts, peer transfers, spending holds, ledger entries, and audit events.
The server enforces administrator access and records each pool-wide read.
Customer outputs remain on peers.

Use `console-password` for operator-assisted password resets. Administrator resets require `--admin`. Use [administrator recovery](#recover-administrator-access) for role changes. Changing credentials closes the account's password sessions, revokes desktop tokens issued from those sessions, and invalidates any browser sessions opened with those desktop tokens. Account suspension also closes its sessions. Independently issued API and audit tokens follow their own revocation controls.

Desktop tokens issued before migration 0030 already have a one-hour expiry and do not carry password provenance. After upgrading all coordinators, allow one hour for those tokens to expire. Suspend an affected account if all of its access must be cut off immediately.

## Database administration

1. Use your pool's private HTTPS address with `/admin` appended. Enter your
   administrator username and password. To go straight to the table list,
   use `/admin#database`. A regular administrator session can follow
   **Database sign-in** to reauthenticate. This replaces the browser cookie
   for all tabs on the same host.
2. Open **Database**. Choose a PostgreSQL table and use **Next** or
   **Previous**. Each page shows up to 25 rows in key order. An operator
   can browse 10,000 pages per table. The list can shift while rows change.
   Use **Refresh data** before acting on old information.
3. Inspect the column names, types and redaction notice. The server includes
   50 application tables and SQLx migration metadata. It omits credentials,
   private payloads and unreviewed columns from row values. An oversized
   value above 512 bytes also appears as null. Use the dedicated workflow
   for jobs, accounts, ledger entries, catalog reviews and machine access.
4. On a supported table, choose **Add row**, **Delete** or **Revoke**. Confirm the
   customer UUID in **Customers** first. Enter a one-line reason of 8 to
   240 characters. Never include credentials or customer data in a reason.

| Table | Add | Delete |
|---|---|---|
| `pool_members` | Enter the customer UUID and a pool name of 1 to 128 lowercase letters, digits, dots, hyphens or underscores. Local provider restrictions still apply. | Removes membership and requests termination of active exchange attempts in that pool. |
| `admission_limits` | Enter the customer UUID, 1 to 1,000,000 outstanding tasks and 1 to 10,000 schedules. Use **Customers** to change an existing limit. | Restores the defaults of 10,000 outstanding tasks and 128 schedules. Future admission can recreate the default row. |

These edits apply only to regular customer accounts. A duplicate insert or
stale delete returns a conflict. Review the latest row and **Table history**
before retrying, especially after a lost response. A delete must match the
original row's values and PostgreSQL version.

### Revoke one credential

1. Ask the customer for the public ID shown in **Browser sessions** or the
   client token list in **Settings**. Never ask them to send a token or cookie.
2. Open **Database** and select `console_sessions` or `tokens`. Match the
   customer account, `management_id`, scope and expiry. **Revoke** appears
   only for eligible, active customer access.
3. Review the impact, enter a reason and choose **Confirm revocation**.
   A session revocation signs out every tab sharing that cookie. The client
   token remains usable. A token revocation disables the selected job or
   read-only token and closes sessions that depend on it. Other tokens,
   running jobs and enrolled machines continue. Use account containment
   for a broader incident.
4. Verify the event in **Table history**. A conflict means the row changed
   or no longer qualifies. Refresh and check the history before acting again.

### Review administrator history

**Table history** filters **Audit log** to the selected table's database
browser events and recorded server CLI operations. Select an event number for its timestamp, operator, target, reason
and previous and new values where applicable. Clear the filter for other
events, including changes made through **Customers**, **Fleet** and
**Workloads**. Search by affected account UUID or event number.

The server records successful table reads, the inventory opening and edits.
A committed row edit and its audit event share one transaction. Rejected
edits that reach the authenticated editor record the attempted action
without copying rejected payloads. Authentication errors, malformed
requests rejected before the handler and direct DBA work are outside this
history. The outbox blocks application updates and deletes. Protect backups
and audit database-owner access separately.

### Identify a server CLI change

1. Sign in at `/admin` and choose **Database**. For a change made with
   `compute-server pool-member`, open **pool_members** and select **Table history**.
2. Find the affected account. **CLI** identifies the PostgreSQL login.
   **By** identifies a browser administrator. Open the event number for the
   full target ID and recorded details. **No change** means the requested
   state already held.
3. When a team shares the same database login, correlate the time and target
   with protected host access logs. Shared credentials cannot identify a person.

| Server command | Table history | Recorded information |
|---|---|---|
| `account`, `account-access` | `accounts` | Account ID, creation or access decision and emergency lockout |
| `console-password` | `console_passwords` | New scope and previous scope when available |
| `pool-member` | `pool_members` | Pool, grant or withdrawal and whether it changed |
| `token` | `tokens` | Public management ID, scope and lifetime in minutes |
| `map-oidc`, `unmap-oidc` | `oidc_identities` | Account and operation. The external subject stays private. |
| `trust-supervisor`, `revoke-node` | `nodes` | Machine ID and whether the trust or revocation state changed |

Each successful command above writes history in the transaction that changes
the record. An unknown machine ID fails. Repeating a successful revocation
records `node.already_revoked`. Earlier entries may lack an actor or table.
The CLI does not backfill them. Failed commands, local key file operations,
health checks and database migrations are outside this view. Keep host logs
and SQLx migration history for those operations.

### Recover administrator access

Create a second named administrator on the coordinator and test sign-in
before removing the first. For an existing administrator, reset the
password with `--admin`. An unqualified reset fails. To change an
administrator to a customer, set a new password with `--demote`. Supply
only one role flag.

```sh
"$SERVER" console-password --account "$ACCOUNT" --password-file "$ADMIN_PASSWORD_FILE" --admin
```

Normal suspension and demotion cannot remove the final enabled administrator.
If that account is compromised, the host operator can deliberately close
administrative access with the following audited emergency command.

```sh
"$SERVER" account-access "$ACCOUNT" disabled --allow-adminless
```

Keep coordinator shell access. Create a replacement administrator or reset
the suspended account's password using `--admin` and then run
`"$SERVER" account-access "$ACCOUNT" enabled` after reviewing its other
credentials. A disabled account stays disabled across a password reset.
CLI events identify the operator interface or database role. Use individual
host logins to establish who invoked a command.

## Manage client access

Sign in with your customer password. In **Settings → Active client tokens**, refresh the list, match the public ID and choose **Revoke**. Confirm the change, then check the remaining entries. Every app using that token loses access on its next request. Browser sessions opened with that token close too. Other tokens, running jobs, schedules and provider certificates keep their own lifecycle.

The public token ID is safe to record in an inventory. Only the issuance response includes the bearer secret.

| Console request | Result |
| --- | --- |
| `POST /console/client-token?access=read_only` or `access=work` | Newly generated credential, public UUID, scope and expiry |
| `GET /console/client-tokens` | Active credentials for the signed-in account and shared quota. Order is newest first. Issue time can be unknown after upgrade. |
| `POST /console/client-tokens/{id}/revoke` | HTTP 204 on success, repeat or unknown ID. One audit event per actual revocation. |

Inventory and revocation require the browser session cookie from customer password sign-in, `X-Compute-Console: 1` and the current `X-Compute-Session-View` from the overview. Writes require the matching HTTPS origin. An API bearer cannot grant this access. Enrollment, audit, catalog and metrics credentials are outside this list.

## API and OIDC tokens

The console, CLI and OIDC exchange share eight active consumer tokens per
account. New consumer and monitoring tokens last at most one hour. An OIDC
token can expire sooner. The API returns HTTP 429 at the limit and the CLI
exits without creating a file. Expired, consumed and password-invalidated
tokens do not count. A failed file write rolls back issuance.

For automation, choose `compute-server token --account "$ACCOUNT" --scope consumer-read --out monitor.token`.
Store the token in a private regular file owned by the account running the
client. Use a separate job credential for submissions. A pool can have
many registered providers. It allows five unused, unexpired enrollment
codes at a time per account. Each lasts ten minutes.

After upgrading, old CLI consumer tokens keep their original expiry of up
to 24 hours. Revoke them in **Customers** to force immediate replacement.
Temporary suspension closes browser sessions and blocks credential use.
For suspected theft, use the [incident response action](#suspected-account-compromise).

In **Settings**, **Monitor jobs and usage** issues a one-hour `consumer_read`
credential for account-scoped job and schedule inspection, quotes, usage,
balances, and attempt evidence. Use it with `compute-cli mcp --read-only`.
The coordinator rejects browser sign-in, job or schedule changes, input
registration, result collection, and payment changes from this credential.
**Submit and manage jobs** issues the existing consumer credential. Both
types count toward the same quota and are revoked by the customer access action.
Upgrade all coordinators and apply migration 0036 before issuing monitoring
credentials.

To remove an account's identity mapping, run `compute-server unmap-oidc ACCOUNT ISSUER SUBJECT` with the operator's database connection. The command removes the exact mapping and revokes the API tokens and browser sessions issued from it. Independently issued tokens and credentials from other mappings stay valid. Mapping and unmapping each write an audit event.

Stop older coordinators before applying migration 0032. Tokens issued before the upgrade carry no mapping reference. Allow up to one hour after the last old coordinator stops for those tokens and their linked sessions to expire.

Serve the coordinator on Linux with PostgreSQL and its configured TLS certificate. Open its HTTPS origin in a browser and select **Access token** to sign in with a consumer or audit token. An operator issues a scoped token using the same account records as the API.

```sh
umask 077
# Use your installation guide to load the coordinator's database environment first.
: "${DATABASE_URL:?Set the operator database connection}"
SERVER=./bin/compute-server
ACCOUNT=$("$SERVER" account --name my-account)
"$SERVER" token --account "$ACCOUNT" --scope consumer --out consumer.token
```

Use the contents of that protected file in the sign-in form. An operator who needs pool-wide job and provider visibility can issue a 30-minute `audit` token. An enrollment, catalog or metrics token cannot sign in. Consumer sessions see their own jobs, nodes and balances. Auditors see recent jobs and nodes across the pool. Balances on the console always belong to the signed-in account. Each pool-wide console read writes an audit event. The console returns at most 50 recent jobs and 50 providers.

A pool with `POOL_OIDC_ISSUER`, `POOL_OIDC_AUDIENCE` and an operator-mapped account can select **Identity provider access token**. Supply the issuer's audience-restricted access JWT with the `compute.consumer` scope. The coordinator validates the issuer, audience, expiration and signature against its issuer's keys. This release accepts a token issued by the identity provider. Interactive redirect login, passkey enrollment and MFA administration inside CoreKarma are pending. Configure the organization's authentication requirements at its identity provider.

A self-hosted issuer may publish several keys. Each RS256 token must name one unique RSA key. When the issuer declares a key's algorithm, intended use or permitted operations, those fields must allow RS256 signature verification. Keep issuer and coordinator clocks synchronized. Future validity dates take effect at the declared instant. Discovery and key-set responses have limits of 64 KiB and 256 KiB respectively. The coordinator caches usable keys for five minutes and spaces unsuccessful refresh attempts at least 15 seconds apart, measured from the start of each attempt.

Sign-in creates a new 256-bit random browser session. PostgreSQL stores its digest and binds the grant to the original account, scope, credential and expiration. It expires within 15 minutes or earlier if the credential expires. Each read checks account suspension and token revocation. Disabling an account or consuming or changing its token invalidates existing sessions. Sign-out deletes the session server-side. One credential can hold up to eight live console sessions. The session cookie is HTTPS-only, HttpOnly and SameSite=Strict. Browser mutations require a same-origin request and the console header. The cookie authorizes console actions within the current role and credential scope. For example, a customer password session can issue and revoke client tokens. Agent connections and CLI calls use separate credentials. Responses forbid caching and framing.

Each web-console tab binds its requests to the session that opened it. If another
tab replaces the sign-in, the older tab clears its unsaved draft and asks the user
whether to open the current session. A stale tab cannot submit a job, administer
an account, or sign out the replacement session. This check uses a one-way session
view identifier held only in memory. The HttpOnly cookie remains the credential.

**Result collection** on the web job page shows the count ready for pickup across
the full job, the earliest current pickup deadline, and tasks whose pickup window
has closed. Copy the job ID and open it under **My jobs → Open job by ID** in the
installed client. The installed client retrieves and verifies the file through
the existing peer connection.

The client UI is separate. Use it to stage inputs, schedule work and retrieve outputs on the consumer machine. The server console reads PostgreSQL metadata.

New server TLS certificates last 90 days. Renew the leaf before expiry, or when upgrading an older installation for strict X.509 clients. Run the command below with the existing PKI directory and the DNS name clients actually use, then restart the coordinator. The operation preserves the CA, server private key, dispatch key and enrolled node identities.

```sh
./bin/compute-server renew-server-cert --dir .local/pki --host pool.lan
```
## Schedule control revisions

Apply migration 0058 and upgrade every coordinator before using guarded schedule controls. The schedule definition response exposes `control_revision` as a decimal string. The dashboards send that value as `if_control_revision` on pause and resume. A stale value returns HTTP 409 with code `schedule_control_conflict`. A guarded request consumes the current control revision even if the schedule was already in the requested state. Legacy API requests without the parameter still apply to the current state.

For automation, copy the observed `control_revision` from `compute-cli schedule-definition SCHEDULE` or `pool_schedule_definition`. Use `--control-revision` with the CLI, or include `control_revision` in the MCP tool's confirmed `data` object. Reuse that exact value after an interrupted control request and read the current state before deciding to proceed. A CLI or MCP call that omits the revision reads a fresh snapshot before sending its control.

