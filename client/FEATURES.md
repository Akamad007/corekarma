# CoreKarma Node features

[CLI and MCP reference](docs/commands.md)

[Connect this computer](#connect-this-computer) · [Submit and recover jobs](#submit-and-recover-jobs) · [Collect and verify results](#collect-and-verify-results) · [Automate with MCP](#automate-with-mcp) · [Offer compute](#offer-compute) · [Understand balances and charges](#understand-balances-and-charges) · [Diagnose and qualify a machine](#diagnose-and-qualify-a-machine)

## Connect this computer

- **Offline installer.** [Install without a source checkout](DOCKER.md#install-without-a-source-checkout).
  Check the operator's installer digest, verify the signed ZIP offline and
  extract the native desktop into a new private folder. No automatic startup.
- **Desktop prerequisites.** [Check this computer](DOCKER.md#check-the-desktop-before-installing)
  before installing. Verify the local Docker engine, Linux architecture,
  Compose, OpenSSL and dashboard port without starting a service.
- **Installation.** Use signed Docker kits. Desktop and provider launchers pin the local engine and disable automatic removal of other Compose services. Linux ARM64 and the Apple silicon Colima launcher have release evidence.
- **Desktop.** Pair with a private HTTPS coordinator, browse approved jobs, review quotes, and track submissions.
- **Ubuntu worker setup.** Enroll a prepared machine in **Share compute** using a one-time code and local administrator approval. Starting contribution is a separate action.
- **Guided setup.** Open the workspace tour and progress checklist on Overview. On a provider, the machine tour explains sharing limits and stop controls.
- **Authentication.** Use owner-only scoped token files, one-hour desktop sessions, read-only monitoring or job access and a separate mTLS provider identity. [Credential setup](README.md#client-authentication)

## Submit and recover jobs

- **Input registration.** A stopped input peer cannot keep advertising a stale address through an inherited file handle. Reconnect the desktop to resume input registration.
- **Jobs.** Register inputs, send individual jobs or batches, set schedules, and recover a receipt with the original request IDs.
- **Batch recovery.** Desktop, CLI, and MCP uploads save the original IDs and payloads for unconfirmed entries in the same account-scoped journal. [Recovery steps](docs/batches.md#submit-independent-jobs-as-a-batch)
- **Task arrays and batches.** Use a single job with up to 10,000 tasks
  for one shared spending cap. Use [a batch](docs/batches.md) for up to
  200 separate jobs or schedules with independent IDs and budgets.
- **Schedules.** [Preview recurring runs](docs/jobs.md#schedules-and-arrays)
  in the chosen timezone. Pause future runs separately from cancelling a job.
- **Reruns.** Once an original job closes and required stops are confirmed,
  choose **Run failed or missed tasks**. Review the new quote and cap.
  A rerun creates a linked job. Replaying the same request ID recovers the original.

## Collect and verify results

- **[Automatic provider cleanup](docs/operations.md#when-providers-remove-results).**
  Providers check up to 32 encrypted results at a time. The local three-day
  limit still applies if the coordinator is unreachable.

- **Storage recovery.** The dashboard and MCP distinguish a full input cache
  from low disk space. Pickup explains which download limit was reached.
  [Recover without deleting peer keys](docs/operations.md#recover-from-a-storage-limit).
  [Linux storage and transfer checks](evidence/README.md)

- **Results.** Download and verify encrypted peer outputs up to 8 MiB each, including encryption overhead. Either peer can initiate private LAN pickup. Resume interrupted pickups in 64 KiB chunks. [Test a 1 GiB batch](CONTRIBUTING.md#run-a-1-gib-peer-transfer-test)
- **Job archives.** [Export a completed CPU array](docs/operations.md#export-one-job-as-an-archive) with the native CLI. Set a local size cap, resume from signed progress, retry a saved confirmation with its provider offline, recover verified local copies of accepted tasks and check the final tar digest.
- **Peer diagnostics.** [Exercise interrupted downloads](CONTRIBUTING.md#test-a-private-peer-pair) between two private Linux clients and check the signed resume offset, hashes and receipts.
- **Virtual network adapters.** Peers send individual QUIC datagrams so result
  delivery works on adapters without UDP segmentation offload.
  [Two-VM test and limits](evidence/README.md)

## Automate with MCP

- **Prepare GPU batches.** Use the [batch format](docs/batches.md) to prepare
  up to 200 requests. A separately installed global `$compute-pool` Codex
  skill can help produce job files. Submission is a separate action.

- **Find tools offline.** Open **Consumer MCP** in the installed desktop's
  `DOCKER.md` or **Provider MCP** in the Linux kit's `PROVIDER-DOCKER.md`.
  A native release lists only the programs it contains in `FEATURES.md`.
  Compare the [session permissions](docs/commands.md#consumer-mcp) with
  `tools/list` before enabling writes.
- **Automation.** Use scoped MCP over local stdio to submit, monitor, and collect results. The installed bridge checks the running container and packaged image before passing credentials through stdin. Local provider controls have their own scope.
- **MCP token setup.** [Save a new credential](DOCKER.md#connect-codex-to-the-installed-desktop)
  without typing it into a command. The bridge requires owner-only files
  on macOS and Linux and Windows account protection on Windows. Native
  Windows verification is pending. [Replace an expired token](DOCKER.md#replace-an-expired-mcp-token)
  at its existing path and reconnect to verify access.
  [Expiry and reconnect tests](evidence/README.md)
- **Desktop connection checks.** [Identify a pairing or token error](DOCKER.md#connect-codex-to-the-installed-desktop).
  The installer test requires a specific refusal for an alternate coordinator
  or mismatched scope. A Docker outage fails the check.

## Offer compute

- **Owner GPU upgrade.** [Select one qualified NVIDIA device](workloads/gpu/README.md#upgrade-a-managed-ubuntu-client)
  for vector diagnostics on an enrolled Ubuntu machine. Inventory reports
  unavailable indices separately so healthy devices remain visible.
- **Ubuntu site installer.** A [combined package](CONTRIBUTING.md#build-a-combined-ubuntu-package)
  can carry a signed, architecture-specific line-stats workload, pin a private
  provider address and allow one local owner to enroll. Admission starts paused.

  The local operator can [retry result downloads over the existing private UDP socket](docs/operations.md#shared-ubuntu-listener).
- **Provider setup.** [Check resources and sandbox requirements before enrollment](PROVIDER-DOCKER.md#check-the-host-before-enrollment) with `compute-agent preflight`. Run `doctor` after configuration to verify approved images, local trust paths, effective limits and qualification for this boot.
- **Linux provider.** Enroll a machine, set CPU, RAM, disk limits and sharing hours, and pause or drain contribution.
- **Fractional CPU limits.** [See how small allocations work](docs/provider.md#fractional-cpu-limits)
  and [what passed in the Mac test guest](evidence/README.md).
  The standalone probes covered 1, 9 and 1,000 millicores. In a separate
  [Linux VM run](evidence/README.md), two MCP jobs at 1 millicore
  and two array tasks at 9 millicores returned verified results. The client
  recovered an interrupted confirmation after the provider went offline.
- **Live image checks.** A missing or incompatible policy image stops new offers. [Restore the approved digest](docs/provider.md#diagnose-provider-readiness) without restarting the provider.
- **Provider credentials.** The running agent renews its certificate in the last 48 hours, recovers interrupted requests and reloads manual rotations. [Renewal and recovery](docs/provider.md#provider-certificate-renewal)
- **Helper restarts.** The systemd helper keeps its socket directory across
  stops so a running poller can reconnect. After reboot, qualify the host
  again before enabling work. [Provider setup](PROVIDER-DOCKER.md)
- **Availability.** Set [weekly hours](docs/provider.md#edit-weekly-sharing-hours)
  and [dates off](docs/provider.md#schedule-dates-off). Check overnight
  coverage in the machine's timezone. Local choices can narrow host policy.
  The next successful poll withdraws the shared offer when hours close.
- **Offline controls.** [Pause new jobs, drain or stop](docs/provider.md#choose-a-stop-control)
  from the machine console, operator MCP or Linux host. After an emergency
  stop, resume requires the supervisor to confirm termination.

## Understand balances and charges

- **Registration bonus.** A first approved, ready CPU offer earns
  10 credits once per account and host fingerprint. Earlier grants exclude a new award. The machine must accept credit-funded jobs for another active member.
  Further earnings require accepted work for other accounts.
- **Required funding.** Every new job needs contribution credits.
- **Credit job pricing.** [CPU](examples/cpu-credit.json) charges the
  greater of measured usage and the task share of a one-credit minimum.
  [GPU](examples/gpu-credit.json) has a separate one-credit fixed price
  split across verified vector results. Both require provider opt-in.
- **Contribution credits.** Review the maximum reservation and rate before submitting. On `cpu-v2`, the coordinator multiplies measured CPU seconds by the frozen rate, adds the fraction carried for the payer and provider, and settles whole microcredits on acceptance. See final charges and earnings in the statement. Own-machine work earns zero. Providers choose whether to accept credit-funded jobs.
- **Balance breakdown.** View registration credit, any historical grants and earnings minus settled spending. Subtract active reservations for available credits. Use the desktop, `compute-cli balances` or MCP `pool_balances`.
- **Statements.** [Filter usage](docs/mcp.md#inspect-usage) by job or machine
  and export matching rows. Compare CPU-seconds with the booked rate.
- **Test payments.** [Check a payment record](docs/operations.md#look-up-a-test-payment)
  by its stable ID after an interrupted request. Live purchases, cash-funded
  work and credit withdrawals are unavailable.

## Diagnose and qualify a machine

- **Release checks.** [Match a candidate to the source checkout](DOCKER.md#qualify-an-installer-before-distribution)
  on each native architecture. Detect an outdated build fingerprint or a
  different launcher, MCP bridge, Compose configuration or installation guide.
  The [provider release check](PROVIDER-DOCKER.md#assemble-an-offline-provider-release)
  also verifies the service unit, installation scripts, image IDs and build
  inventory before running the staging script.
  [Verification scope](evidence/README.md)

- **Diagnostics.** Check local runtime readiness, peer connectivity, transfer history, running work, and usage. [Follow attempt and transfer IDs](docs/operations.md#inspect-client-logs) across the worker, supervisor and consumer. CLI and MCP diagnostics use stderr. Coordinator rejections include the HTTP status and a request ID when available, with only recognized problem codes.
- **Windows and Mac provider preparation (experimental).** [Check a dedicated Linux guest and stage a signed CPU kit](PROVIDER-DOCKER.md#prepare-a-cpu-provider-on-windows-or-mac). Apple silicon [Lima checks](evidence/README.md) cover signed transfer, preflight, gVisor and metering across two boots.
  [Private CPU runs](evidence/README.md) verified enrollment,
  MCP batches, peer delivery, recovery and settlement inside one Lima guest
  with earlier packages. Cross-host Lima and native Windows checks remain open.
  The [two-file installer](PROVIDER-DOCKER.md#get-the-two-provider-files)
  checks the signed kit offline and exports the Mac template. Before upload
  it checks boot, mounts, controllers, RAM, disk and the guest architecture.
  [Verification scope](evidence/README.md) covers
  the installer with an earlier signed CPU kit.
- **CPU qualification.** [Run local probes](CONTRIBUTING.md#check-small-cpu-allocations)
  against the supervisor's Docker engine. Checks reject a remote context,
  an unpinned or missing probe and image-declared volumes.
- **NVIDIA jobs, experimental.** [Qualify the NVIDIA runtime](workloads/gpu/README.md#qualify-the-encrypted-gpu-path)
  before testing vector addition or embeddings. [Prepare a restricted CDI inventory](workloads/gpu/README.md#prepare-a-compute-only-cdi-inventory)
  for review without graphics nodes or toolkit hooks. The native Linux supervisor
  locks a separate UUID per task, checks processes against the attempt cgroup and records
  unknown intervals separately. Default mode records allocation time and leaves
  GPU activity unknown. [Shared GPU queues](workloads/gpu/README.md#queue-jobs-on-a-shared-gpu)
  let owners opt in locally, keep their desktop running and wait for
  free VRAM. A private Ubuntu test verified live RTX 4070 Ti vector dispatch
  and encrypted peer pickup. Concurrent two-card execution remains unverified.
- **GPU hardware checks.** [Run the CUDA diagnostic](workloads/gpu/README.md#run-a-sustained-hardware-check)
  on a reserved GPU. Compare idle and busy samples, check repeated vector
  results and inspect telemetry coverage. [Five-minute RTX 4070 Ti run](evidence/README.md)
- **Offline client tests.** [Prepare a private test ZIP or data disc](CONTRIBUTING.md#run-the-offline-desktop-checks)
  for a machine without Docker or a source checkout. Test signed extraction,
  local credential storage, MCP pipes and guest staging with disposable data.
  With Docker CLI and Compose installed, `--docker-cli` also checks remote
  context rejection and private port bindings without a running engine.
  [Check a signed kit offline](docs/desktop-checks.md#check-a-signed-release-without-docker)
  to verify the native image, layer hashes, startup command and runtime user
  before launch. Keep its JSON receipt separate from engine test results.
  [Host tests](evidence/README.md) and [Verification scope](evidence/README.md)
- **Ten-job pickup test.** [Run from the combined checks ZIP](docs/desktop-checks.md#5-run-ten-cpu-jobs-and-recover-results).
  Run the ten-job CPU qualification fixture, verify each answer and inspect measured
  CPU time. After interruption use the request journal to resume collection
  without creating more jobs.
- **Offline VM checks.** [Verify a test disc](CONTRIBUTING.md#run-the-offline-desktop-checks)
  and run `--bundle` in the extracted folder. One report covers the host,
  included CPU MCP tests and any signed desktop ZIP on the disc.
- **Signed desktop checks.** [Test installation and upgrades](docs/desktop-checks.md)
  with a trusted release key. The checker authenticates each signed inventory,
  verifies the exact ZIP and tests the native launcher. It accepts a separate
  public key for the previous release after key rotation. On macOS and
  Linux, `--powershell` also tests the packaged PowerShell script with
  real Docker. Windows account protection and named pipes require Windows.
- **Native Linux releases.** [Package selected programs](deploy/notices/README.md) with executable hashes, compiled dependencies, Rust and musl notices.

GPU inventory and pricing are visible where supported. Sandboxed NVIDIA
dispatch and native Windows and Docker Desktop installs still need release
qualification. [Installation and verification](DOCKER.md)

Update this list when a change affects desktop or provider workflows.
