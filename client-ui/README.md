# CoreKarma Node UI

*Give compute. Get compute.*

Use the CoreKarma Node desktop to submit jobs and collect verified results.
The machine console lets you decide when to share capacity. The local Rust
client serves both interfaces, handles credentials and transfers files
directly between trusted peers.

This repository contains the **UI source** for the consumer desktop and
Linux provider console. You can [develop and test here](#develop) with
Node and standard shell utilities. Running the UI requires the matching
Rust **client** release. This development build targets private networks.

## Open the desktop

1. Obtain the desktop ZIP for your architecture, signed checksums and
   release public key. Independently verify the key. Follow **Install a
   signed desktop kit** in `client/DOCKER.md` to verify and extract the ZIP.
   Ask the pool operator for the private HTTPS address and public CA
   certificate. Verify the CA independently.
2. Start a local Docker engine with Compose v2 and Linux containers. For a
   provider on another machine, configure **Transfer files directly on your
   LAN** in `client/DOCKER.md` before launching. Verify the provider's public
   peer key and pin both private addresses. Keep the dashboard on loopback.
3. From the extracted kit, run `./start.sh` on Linux or macOS. The Windows
   launcher is **Start Compute Pool.cmd**. Check `client/DOCKER.md` for
   current platform test coverage. The kit needs neither Node nor Rust.
4. Open the printed local address and enter the terminal’s unlock code.
   On the pool website, sign in with your customer password. In **Settings**,
   select **Submit and manage jobs** and choose **Generate client token**.
   If you cannot issue one, ask the operator for a job token. The default
   **Monitor jobs and usage** token cannot pair a desktop.
5. Return to the local setup page. Enter the pool URL, choose the public CA
   file and paste the job token. The URL must be reachable from the
   container. Its `localhost` points inside the container. Choose **Connect to pool**. The Hub stages inputs and authorizes the assigned provider to retrieve them.
6. Follow **Overview → Getting started → Checklist**. Choose **New job**, try Text
   statistics with a small text file, review the quote and submit. Open
   **My jobs** to watch progress and collect the verified output. A matching
   provider from another account must be eligible. The customer needs enough
   contribution credits for the reservation.
   Leave the client running through pickup.

## Connect your first provider

Open **Share compute** for the local worker state. A configured native Linux
worker can be started here and Ubuntu may prompt for administrator approval.
Check **My machines** for the worker’s coordinator connection and capacity.
The container dashboard cannot control the host worker. First-time enrollment
and runtime qualification still require operator setup.

## Features

[Follow one job and recover an interrupted transfer](FEATURES.md#follow-a-job-from-this-computer)

- **Workspace tour** explains the controls. **Getting started** shows
  progress based on account and client evidence.
- **New job**, **Job batches** and **Schedules** prepare individual,
  parallel and recurring work. Try the ten-job example before submitting
  up to 200 independent requests per batch.
- **My jobs** and **Transfer health** show attempts, waiting reasons,
  receipts and direct result transfers.
- **Find compute** and **My machines** show offers and registered resources.
  **Share compute** checks and starts a configured local worker. The separate Linux provider
  console controls admission, resource limits and availability. Open
  **Diagnostics** to see which prerequisite blocked sharing and how
  to restore a missing workload image.
- **Usage & balances** explains holds and measured charges. **Automation**
  generates Codex or JSON settings for the chosen platform and scope.
  Enter the token only in the installed client's hidden terminal prompt.
  Choose **Replace an existing token** to reuse a Docker bridge file path,
  then reconnect MCP to verify access.

[Full feature list](FEATURES.md) · [Contributor guide](CONTRIBUTING.md) · [Coding agent instructions](AGENTS.md)

## Check a charge

In a credit-enabled pool, share an approved CPU with another active pool
member. Keep it online during sharing hours and available for contribution
jobs. The first qualifying offer earns **10 credits once per
account**. The same host cannot earn it for another account.
An earlier operator grant counts as funding. Signing up or
adding more machines earns no extra credits. Further earnings require
accepted credit-funded work for others. Running jobs on your own machines is free.

In **Usage & balances → How your credit balance adds up**, compare one-time
funding plus earnings minus settled spending. Subtract reservations to see
what you can spend now. Open a paid attempt to check its CPU time and rate.
One credit equals 1,000,000 microcredits. New contribution CPU jobs use
`cpu-v3`. Each run splits its one-credit minimum across tasks. An accepted
task costs the greater of its share and its metered CPU charge. Earlier
`cpu-v2` jobs retain their measured rates without a minimum. Check the
server quote and raise the cap if it cannot cover all tasks.

On an enabled pool, choose **GPU vector addition** and **Contribution credits**
to pay a fixed 1 credit per run split across verified results. Set retries
to zero. The `gpu-result-v1` price includes CPU and GPU time. Only accepted
tasks earn their share. GPU-active billing and cash dispatch are unavailable.
In the machine console, **Allowed jobs** shows the local CPU meter and
fixed GPU pricing permission. A machine administrator must opt in locally.

On a qualified host, open **Resources**, select two **GPU devices** and set
**Concurrent GPU tasks** to **2** to run independent tasks together. The
machine administrator must allow at least two devices and two task slots.
Each task uses a separate GPU. Both tasks share the host CPU, memory and
disk limits. Save and confirm the limit on **This machine**. Set it back
to **1** for sequential GPU work or clear both devices for CPU only.

## Develop

Use Node **24.20.0** with npm on Linux or macOS, Python 3.10+, Git, a POSIX
shell and `shasum`. From `client-ui/`, run the checks below.
These checks require only this UI directory and the tools above.

```sh
python3 scripts/check_docs.py
npm --prefix frontend ci --ignore-scripts --no-audit --no-fund
npm --prefix frontend run check
npm --prefix frontend run check:bundle
for file in web/*.js shared/*.js; do node --check "$file" || exit 1; done
```

`check` type-checks TypeScript and runs [Node tests](frontend/tests/),
including setup progress, credit fractions, batch review and a temporary
export fixture. `check:bundle` builds in `frontend/dist/` and compares the
JS, licenses and module inventory with `web/generated/`. It also checks
the 256 KiB JS limit.

Edit React and TypeScript in `frontend/src/`, HTML, CSS and browser scripts in
`web/`, and modules used by both consoles in `shared/`. After React changes,
run `npm --prefix frontend run build`, repeat both checks and review the
generated files in `web/generated/`. Vite builds a module for Rust to serve.
There is no standalone `npm run dev` app or static-file unlock.

## Run with the backend

Use a compatible checkout of **client** at `../client`. Review local
backend edits before exporting. Both the demo and the Rust app read
backend snapshots. Run the first command only to update the embedded files,
lockfile and hashes. The second checks for drift without writing either repo.

```sh
sh scripts/sync-embedded.sh ../client
sh scripts/sync-embedded.sh --check ../client
```

The exporter checks all managed directories before copying. If it finds
an unexpected file, directory or symbolic link, review that path and the
backend's Git status. Preserve local edits and move any retired asset
outside the snapshot before retrying. The script never prunes extra files.

For a quick preview, also place the Rust **server** at `../server`.
The demo reads shared modules from the server's vendored protocol. For
`shared/` edits, first [sync both snapshots](AGENTS.md#backend-integration).
From **client-ui**, run `node ../server/scripts/ui-demo.mjs ../client 18956`.
Open [Desktop](http://127.0.0.1:18956/client/) or
[Machine console](http://127.0.0.1:18956/machine). The loopback demo uses
synthetic data and performs no real work. Stop it with Ctrl+C. For automated
tests, use Python 3 and Firefox on your PATH. The runner starts its own
loopback demo with a temporary, muted headless profile.

```sh
python3 ../server/scripts/check-browser-ui.py --client ../client
```

For an actual desktop test with a disposable Linux engine, rebuild explicitly
so a cached source image cannot hide your edits.

```sh
cd ../client
docker build --target desktop -t compute-pool-client:ui-test .
POOL_CLIENT_IMAGE=compute-pool-client:ui-test ./start.sh
```

Use `./start.sh stop` to stop the desktop. Provider tests require a qualified
Linux host and `client/PROVIDER-DOCKER.md`.

## Release checks

1. Run the [standalone checks](#develop) and review `npm --prefix frontend audit`
   against your approved registry. Use clean checkouts for release tests so
   untracked files cannot mask missing source. Record the tested revisions of
   `server-ui`, `client-ui`, `server` and `client` together.
2. Confirm `sh scripts/sync-embedded.sh --check ../client` passes. From
   **client** on Linux, run `sha256sum --strict --check frontend/embedded.sha256`
   and `python3 scripts/test-frontend-sbom.py`.
3. Test the affected workflow with the rebuilt client. Follow
   `client/DOCKER.md` for offline desktop packaging and installer qualification,
   `client/PROVIDER-DOCKER.md` for provider builds and
   `server/docs/release-readiness.md` for release gates. Existing kits keep
   their original UI until rebuilt.
