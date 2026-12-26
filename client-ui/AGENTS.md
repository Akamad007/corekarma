# CoreKarma client UI

Read [README](README.md) for installation, [FEATURES](FEATURES.md) for visible
workflows and [CONTRIBUTING](CONTRIBUTING.md) for review expectations.
This checkout owns the desktop, machine console and shared browser modules.
Rust in the sibling `client` checkout serves embedded snapshots.

## Keep the feature guide current

Document every navigation label in [FEATURES.md](FEATURES.md). For each
workflow, say who can act, what changes, how to verify it and how to
recover after a lost response. Run `python3 -B scripts/check_docs.py`
from the repository root when changing navigation or documentation.

## Locate a change

| Workflow | Source |
| --- | --- |
| Unlock, pairing, batches, automation | `frontend/src/`, entry `unlock.tsx` |
| Platform-specific MCP templates | `frontend/src/mcp-config.ts`, `frontend/tests/mcp-config.test.mjs` |
| Workspace tour and setup tasks | `frontend/src/workspace-guide.tsx`, `frontend/src/getting-started.ts` |
| Jobs, scheduling, transfer and account updates | `web/app.js` |
| Local provider controls and machine tour | `web/machine.js`, `web/machine.html` |
| Desktop shell, setup and light blue theme | `web/index.html`, `web/setup.html`, `web/app.css` |
| Shared usage statements, attempts, machines and scheduling | `shared/` |

## Guardrails

- Keep authentication, spending decisions, local provider policy and file
  verification in Rust. Screens use the existing client and coordinator APIs.
  A command sent to an agent does not confirm that work stopped.
- The first qualifying contribution earns 10 credits once per account.
  Prior grants count. Use returned base-unit strings, exact arithmetic and
  explicit unknown states. Never infer a grant from installed device count.
- Keep desktop access on authenticated loopback and transfers on the private
  network. Use synthetic jobs and an isolated headless browser for previews.
  Treat filenames, errors and peer content as text. Keep secrets out of
  URLs, browser storage, logs, screenshots and fixtures.
- Preserve approved job definitions and confirmations. A missing meter,
  runtime or permission must remain visible. Never add a bypass.

## Verify from this repository

Run `python3 scripts/check_docs.py` from this checkout to check local links,
setup headings and feature navigation. This needs Python 3.10+ and Git.

1. From this checkout, use [Develop](README.md#develop) for the Node version,
   lockfile install and CI checks. The export test uses a temporary backend
   fixture, so a standalone clone can run it.
2. After TypeScript changes run `npm --prefix frontend run build`. Review the
   generated JS, notices and module inventory together. The JS budget is 256 KiB.
3. Maintain [web assets](scripts/embedded-files.txt) and
   [shared assets](scripts/shared-files.txt) in byte order (`LC_ALL=C sort`).
   Do not hand-edit generated bundles or export symlinks. Repeat the CI checks.
   Update README and FEATURES when the workflow changes.

## Backend integration

1. When the Rust checkouts are available, review backend edits, asset routes
   and Docker build context. [Export to client](README.md#run-with-the-backend)
   before testing the changed UI. The client receives both the UI and the
   shared protocol web modules.
2. For shared changes, from **server** run `sh scripts/sync-protocol.sh ../client`
   and `sh scripts/sync-protocol.sh --check ../client`. The first command
   replaces the vendored protocol. Review the full diff. Test both consumers,
   including older responses.
3. Run the README browser checks. Check keyboard navigation, mobile width
   and disconnected states. Follow [release checks](README.md#release-checks)
   before distribution. Report standalone, synthetic and real API results
   separately. If a checkout is missing, identify the pending checks.
