# CoreKarma Hub UI

*Give compute. Get compute.*

The CoreKarma Hub web console lets customers submit jobs to a private pool
and check what they cost. Operators can trace a delayed job from the account
to the provider, transfer and settlement. The Rust server enforces access.

This is the **source for the web console**. It ships inside the Linux
coordinator. You can [develop and test here](#develop) with Node and
standard shell utilities. A running console requires the matching **server**
release. This development build targets private networks.

## Open the console

1. Ask the operator for the pool’s HTTPS address and verified public CA
   certificate. The operator installs the signed Linux coordinator kit using
   `docs/container-bundle.md` in the **server** repository. The kit includes
   this console and PostgreSQL. Users need only a browser.
2. Trust the verified CA and visit the HTTPS address on your private network.
   The default address on the server itself is `https://localhost:9443`.
   A certificate error means you should check the hostname and CA with the operator.
3. Sign in or accept an invitation. Self-service signup is off by default.
   For the first administrator, follow **Verify the installation and sign in**
   in `server/docs/container-bundle.md`.
   **Workspace tour** explains each area available to your role.
4. As a customer, open **Overview → Getting started**. Generate a client
   token in **Settings** if permitted, or request one from the operator.
   Register a small UTF-8 file in the installed client. In the console,
   choose **New job → Text statistics** and review the pool, rate and cap
   before submitting. Keep your client online for the peer transfer.

## Features

[Investigate a customer job, transfer or charge](FEATURES.md#investigate-as-an-administrator)

- **Customers** can compare compute offers, check approved workloads, review
  a capped quote and submit immediate, future or recurring jobs. Dispatch requires contribution credits and an
  eligible provider from another account.
- **Jobs** shows attempts, waiting reasons and results ready for pickup.
  Use the installed client to transfer files directly with providers.
- **Usage & billing** shows credits, reservations, usage and settlements.
- **Browser sessions** lets customers and administrators who signed in
  with a password review and revoke their other web sessions.
- **Settings** lets password-authenticated customers issue scoped client
  tokens and revoke one token without interrupting unrelated clients.
- **Administrators** can invite customers, manage access, inspect machines,
  review workloads, and trace jobs, transfers and ledger activity.
- **Database** offers a redacted view of PostgreSQL tables and audited
  membership and admission limit changes after a separate administrator login.
- **Auditors** get a read-only view of recent jobs, machine reports and
  balances. Administrators and auditors use separate views.

[Full feature list](FEATURES.md) · [Contributor guide](CONTRIBUTING.md) · [Coding agent instructions](AGENTS.md)

## Inspect database records

1. Open `/admin` on the pool’s HTTPS origin. From the standard administrator
   workspace, **Database sign-in** opens `/admin#database`. Use your
   administrator password here even if you signed in at `/`. Save any
   drafts first. The new sign-in replaces the session in other tabs.
2. Choose **Database** under **Records**. Select a table and use
   **Previous** and **Next** to inspect up to 25 rows per page. Column
   headings show database types. Expand the redaction summary to check
   which values the server withheld. Empty text and `NULL` are distinct.
3. Use **Customers**, **Fleet**, **Workloads**, **Jobs** or **Billing** for
   their dedicated workflows. Most tables allow inspection only. The
   database browser has no SQL editor.
4. If permitted, choose **Add row**, **Delete** or **Revoke** on one of these tables.
   Use a regular customer account. Review the impact and give a reason of
   8 to 240 characters on one line. Keep
   credentials and private workload contents out of the audit log.

| Table | Change and impact |
| --- | --- |
| `pool_members` | Add an account UUID to a pool. Removing a membership stops active exchange attempts in that pool. |
| `admission_limits` | Supply the account UUID, 1 to 1,000,000 outstanding tasks and 1 to 10,000 schedules. Deleting the override restores defaults of 10,000 tasks and 128 schedules. |
| `console_sessions` | Revoke one customer browser session. All tabs sharing its cookie lose access. Client tokens keep working. |
| `tokens` | Revoke one customer job or read-only token. Its dependent sessions also lose access. Other credentials, jobs and providers continue. |

Match the public `management_id` to the ID in the customer's browser session or
client token list. Verify account, scope and expiry. Never ask for the secret.
Only eligible rows offer **Revoke**. Review the effect, enter a reason and
choose **Confirm revocation**.

Open **Table history** and inspect the event number to see the operator,
table, reason and before and after values for confirmed changes. Look
for `console.database_row_added`, `console.database_row_deleted` or `console.database_row_revoked`.
If the response was lost, check the log and refresh before retrying.
A conflict means you need to review the current row before acting.

The CLI label shows the PostgreSQL login used by the server command.
For example, check **pool_members → Table history** for a change made with
`compute-server pool-member`. **No change** marks a repeated request.
A shared login identifies the service. Use host logs to identify the person.

## Review your browser sessions

Sign in with a customer or administrator password and choose **Browser
sessions** in the header. The first row marks this session. Compare each
session’s public ID, sign-in method, issue time and expiry. A session
can cover several tabs or copies of one cookie. The list cannot tell
you which physical devices have that cookie.

Choose **Revoke** beside another session and confirm its ID. All copies
lose access on their next request. If the response is uncertain, choose
**Refresh sessions** before retrying. To end this session, press Escape
or **Close**, then choose **Sign out**.

Revoking a browser session leaves its source credential active. If a
client token is compromised, [revoke it separately](#manage-a-client-token)
or ask the pool operator for help. Token and OIDC sign-ins cannot manage
browser sessions.

## Manage a client token

Sign in as a customer with your password and open **Settings**. Choose
**Monitor jobs and usage** for a read-only assistant or **Submit and manage
jobs** for a client that will run work. Generate the token, save it privately
and note its ID. **Hide token** or leaving Settings clears the one-time copy.

Under **Active client tokens**, compare each ID, access level, source,
issue time and expiry. **Refresh tokens** updates this list. Click **Revoke**
beside the correct ID and confirm. Tools using that token must authenticate
again on their next request. Other tokens and existing jobs are unaffected.
If a request times out, refresh before retrying.

## Contain a compromised customer account

As an administrator, open **Customers**, choose a non-admin account and
expand **Access, sessions and spending limits**. Choose **Suspend and revoke
access** even if the customer is already suspended. Check the username,
account ID and active counts before confirming.

This blocks sign-in and dispatch, requests termination of running work,
and revokes browser sessions, read-only and job API tokens, and pending
enrollment codes. Jobs and billing history remain available. Ordinary
**Suspend** ends browser sessions but leaves tokens and codes in place.

Check attempt status and **Customer audit events**. If the response is
uncertain, refresh the directory and review the audit log before retrying.
Before restoring access, review provider certificates, passwords, upstream
OIDC access, operator credentials and outstanding short-lived peer permits.
The action leaves these untouched. After restoration the customer must
sign in again and replace revoked credentials.

## Check a credit balance

In a credit-enabled pool, share an approved CPU with another active pool
member. Keep it online during sharing hours and available for contribution
jobs. The first qualifying offer earns **10 credits once per
account**. The same host cannot earn it for another account. Signup,
another machine and idle time earn nothing. An earlier operator grant
already counts as funding. Further earnings require accepted credit-funded
work for other customers. Owner work is free.
Use the installed client for GPU jobs. On enabled pools, **GPU vector
addition** offers a fixed one-credit price per job split across accepted
results. GPU-active billing and cash-funded jobs are unavailable.

Open **Usage & billing → How your credit balance adds up**. One-time funding
plus earnings minus settled spending equals the total. Subtract reservations
to get available credits. New contribution jobs use `cpu-v3`. Each run
splits a one-credit minimum across its tasks. An accepted task costs the
greater of its share and its metered CPU charge. Older `cpu-v2` jobs keep
their original measured terms. One credit equals 1,000,000 microcredits.

## Develop

Use Node **24.20.0** with npm on Linux or macOS, Python 3.10+, Git, a POSIX
shell and `shasum`. From `server-ui/`, run the checks below.
These checks require only this UI directory and the tools above.

```sh
python3 scripts/check_docs.py
npm --prefix frontend ci --ignore-scripts --no-audit --no-fund
npm --prefix frontend run check
npm --prefix frontend run check:bundle
for file in web/*.js; do node --check "$file" || exit 1; done
```

`check` type-checks TypeScript and runs [Node tests](frontend/tests/),
including the role tour, checklist, token controls and a temporary export fixture.
`check:bundle` builds in `frontend/dist/` and compares the JS, licenses
and module inventory with `web/generated/`. It also checks the 256 KiB JS limit.

Edit React and TypeScript in `frontend/src/` and the HTML, CSS and browser
scripts in `web/`. Run `npm --prefix frontend run build` after a React change,
then repeat both checks. Review the bundle, notices and module inventory in
`web/generated/` with the source. Vite builds a module for Rust to serve.
There is no standalone `npm run dev` app or static-file login.

## Run with the backend

Use a compatible checkout of **server** at `../server`. Review local
backend edits before exporting. Both the demo and the real server read the
backend snapshot. Run the first command only to update the snapshot, lockfile
and hashes. The second command checks for drift without writing either repo.

```sh
sh scripts/sync-embedded.sh ../server
sh scripts/sync-embedded.sh --check ../server
```

The exporter checks all managed directories before copying. If it finds
an unexpected file, directory or symbolic link, review that path and the
backend's Git status. Preserve local edits and move any retired asset
outside the snapshot before retrying. The script never prunes extra files.

For a quick preview, also place the Rust **client** at `../client`.
From **server-ui**, run `node ../server/scripts/ui-demo.mjs ../client 18956`.
Open [Customer](http://127.0.0.1:18956/), [Empty account](http://127.0.0.1:18956/empty/)
or [Admin](http://127.0.0.1:18956/operator-demo/). This loopback demo uses
synthetic data and performs no real work. Stop it with Ctrl+C. To exercise both
interfaces automatically, use Python 3 and Firefox on your PATH. The runner
starts its own loopback demo with a temporary, muted headless profile.

```sh
python3 ../server/scripts/check-browser-ui.py --client ../client
```

For the dedicated administrator sign-in at `/admin/` and database controls,
add `--database` to the runner command. It supplies synthetic credentials.
Never enter a real administrator password in the demo.

To test real authentication and scheduling, rebuild in **server** using
the Docker Compose instructions in its README. Use a disposable private pool.
Shared browser modules originate in `client-ui/shared/` and reach the server
through its protocol sync.

## Release checks

1. Run the [standalone checks](#develop) and review `npm --prefix frontend audit`
   against your approved registry. Use clean checkouts for release tests so
   untracked files cannot mask missing source. Record the tested revisions of
   `server-ui`, `client-ui`, `server` and `client` together.
2. Confirm `sh scripts/sync-embedded.sh --check ../server` passes. From
   **server** on Linux, run `sha256sum --strict --check frontend/embedded.sha256`
   and `python3 scripts/test-frontend-sbom.py`.
3. Test the affected role with the rebuilt server. Follow
   `server/docs/release-readiness.md` for integration, packaging and signing.
   Distribute the verified coordinator kit. Existing archives keep their
   original UI until rebuilt.
