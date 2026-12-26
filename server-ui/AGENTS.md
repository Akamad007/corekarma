# CoreKarma server UI

Read [README](README.md) for installation, [FEATURES](FEATURES.md) for visible
workflows and [CONTRIBUTING](CONTRIBUTING.md) for review expectations.
This checkout owns the web console. Rust in the sibling `server` checkout
serves a snapshot and enforces authorization, budgets and scheduling.

## Keep the feature guide current

Document every navigation label in [FEATURES.md](FEATURES.md). For each
workflow, say who can act, what changes, how to verify it and how to
recover after a lost response. Run `python3 -B scripts/check_docs.py`
from the repository root when changing navigation or documentation.

## Locate a change

| Workflow | Source |
| --- | --- |
| Sign-in, invitations, job history, inputs, spending limits | `frontend/src/`, entry `signin.tsx` |
| Role tour and evidence-based checklist | `frontend/src/guide.ts`, `frontend/src/tour.tsx`, `frontend/tests/guide.test.mjs` |
| Session binding, administrator pages, audit views | `web/app.js` |
| Dedicated administrator sign-in and database | `web/app.js`, `frontend/src/{signin,database}.tsx`, `frontend/src/database-policy.ts`, `frontend/tests/database.test.mjs` |
| Own browser sessions | `setBrowserSessions` in `web/app.js`, `frontend/tests/client-tokens.test.mjs` |
| Administrator incident response | `containCustomerButton` in `web/app.js`, `frontend/tests/customer-access.test.mjs` |
| Customer token inventory, issue and revoke | `setClientTokenPanel` in `web/app.js`, navigation in `web/workspace.js`, `frontend/tests/client-tokens.test.mjs` |
| Customer overview, scheduling, jobs and charges | `web/workspace.js` |
| Markup and royal blue theme | `web/index.html`, `web/app.css` |
| Shared browser tools | Edit in `client-ui/shared/`, then export client and sync protocol |

## Guardrails

- Require both the `/admin` entry and a confirmed `admin_database` grant
  for the database browser. Route password submissions from this entry
  to `/console/admin/password-session` only. Keep database reads and
  mutations on the session-bound `request` path. Never render redacted
  values. Require server action metadata, an explicit editable table,
  an audit reason and the original version for deletes. Reconcile lost
  responses through the audit log. Never retry a mutation automatically.

- For database revocation, require the server's `revoke` action, an eligible
  customer scope and `revocable: true`. Bind the version and public management
  ID to the confirmation. Never post secrets or delete credentials generically.
- Limit **Browser sessions** to admins and password-authenticated customers.
  Use bound `request` calls for `GET /console/browser-sessions` and
  `POST /console/browser-sessions/{id}/revoke`. Confirm other-session
  revocation and refresh the list. Use **Sign out** for the current session.
  Clear closed dialogs and discard stale replies. Keep token revocation separate.

- Preserve server session checks and separate customer, admin and read-only
  auditor scope. Clear account-specific data on sign-out or session change.
- Keep [incident containment](README.md#contain-a-compromised-customer-account)
  distinct from ordinary suspension. Confirm the target and impact before
  sending one `contain_account` management action. Reconcile the directory
  and activity after ambiguous responses. Never replay the mutation
  automatically or infer confirmed termination from account suspension.
- Keep **Settings** token controls scoped to password-authenticated
  customers with `can_issue_client_token`. Use the bound `request` helper
  for `GET /console/client-tokens`, issuance and single-token revocation.
  Never persist or list token values. Clear revealed values on navigation
  and ignore late replies. Reconcile mutations against the active list.
- Show the tour on successful authentication. Keep ordinary refresh quiet.
  Use evidence for checklist progress. Missing data stays unknown.
- The first qualifying contribution earns 10 credits once per account.
  Prior grants count. Render server totals using exact base units. Never
  assign credits, infer an award from device count or calculate settlement in UI code.
- Treat all peer strings and job content as text. Keep credentials out of
  logs, browser storage, URLs, fixtures and screenshots. Preview on loopback
  with synthetic records and an isolated headless profile.

## Verify from this repository

Run `python3 scripts/check_docs.py` from this checkout to check local links,
setup headings and feature navigation. This needs Python 3.10+ and Git.

1. From this checkout, use [Develop](README.md#develop) for the Node version,
   lockfile install and CI checks. The export test uses a temporary backend
   fixture, so a standalone clone can run it.
2. For TypeScript changes, run `npm --prefix frontend run build`. Keep the
   generated JS, licenses and module inventory together. The JS budget is 256 KiB.
3. Maintain [web assets](scripts/embedded-files.txt) in byte order
   (`LC_ALL=C sort`). Do not hand-edit generated bundles or export symlinks.
   Repeat CI checks. Update README and FEATURES when the workflow changes.

## Backend integration

1. When the Rust checkouts are available, review backend edits, asset routes
   and Docker context. [Export to server](README.md#run-with-the-backend)
   before testing the changed UI. Keep frontend source and backend snapshot
   diffs reviewable in their separate repositories.
2. Run the README browser checks. For a targeted check, the Node runner in
   `server/scripts/ui-smoke.mjs` accepts `--server-tour` against a labeled
   demo and a dedicated headless Firefox session. See
   `server/docs/interface-rollout.md` for its arguments.
3. Rebuild the server for real API checks. Follow the
   [release checks](README.md#release-checks) before distribution. Report
   standalone, synthetic and real API results separately. If a checkout is
   missing, identify the pending checks.
