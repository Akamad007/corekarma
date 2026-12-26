# CoreKarma Node

*Give compute. Get compute.*

Submit a job from your computer, let a machine in your private pool run it,
and collect the verified result directly from that machine. CoreKarma Hub
runs on Linux and records the job, usage and settlement. The Hub stages bounded job inputs
in PostgreSQL. Peers transfer encrypted results directly.

I built Node to use spare CPU capacity across machines without handing a
remote operator a shell or uploading private results to a shared file server.
A machine owner controls what can run, who can use it and when sharing stops.

| Platform | Submit and collect | Offer CPU |
| --- | --- | --- |
| Linux | Docker Engine with Compose | Qualified Linux systemd host and gVisor |
| Apple silicon Mac | [Ten jobs submitted and collected from macOS with Colima using earlier test kits](evidence/README.md) | [Dedicated Lima guest](PROVIDER-DOCKER.md#mac-with-lima). Ten CPU jobs verified inside one guest. Cross-host delivery pending |
| Windows | Linux containers on Docker Desktop. Native validation pending | Dedicated Linux guest, experimental and unverified |

**Release limits.** The [experimental NVIDIA path](workloads/gpu/README.md#qualify-the-encrypted-gpu-path)
requires a native Linux supervisor and explicit approval. The RTX 4070 Ti
vector test passed with encrypted peer pickup in a private Ubuntu pool.
GPU activity billing and cash-funded dispatch are disabled.
Docker Desktop on macOS and Windows still needs qualification.
A host administrator can inspect or alter workloads. Choose trusted providers
for sensitive data. [Platform details](DOCKER.md#can-this-computer-run-the-client)

## Start here

**Installing the desktop?** Ask the pool operator for `install-corekarma.pyz`,
the matching desktop ZIP and the installer's SHA-256 through a trusted
channel. [Verify and install the two files](DOCKER.md#install-without-a-source-checkout),
then [pair this computer](DOCKER.md#launch-and-pair). No Git or Rust required.
[Verification scope](evidence/README.md).

If you have the client source, you can [check Docker before downloading](DOCKER.md#check-the-desktop-before-installing)
and [verify a release with its public key](DOCKER.md#verify-and-extract-the-desktop-files).

[Verification scope](evidence/README.md) ·
[Verification scope](evidence/README.md) ·
[Mac setup](evidence/README.md) ·
[Ten-job run and disconnect test](evidence/README.md)

| I want to | Start with | What you need |
| --- | --- | --- |
| Submit jobs from this computer | [Install the signed desktop kit](DOCKER.md#install-a-signed-desktop-kit) | Local Linux-container Docker engine, Compose v2, verified kit, coordinator URL, public CA and submission token |
| Offer CPU on this machine | [Install the Linux provider](PROVIDER-DOCKER.md) | Qualified Linux host, reviewed runtime and images, single-use enrollment token |
| Automate a paired desktop | [Set up Codex over MCP](DOCKER.md#connect-codex-to-the-installed-desktop) | A separate monitoring or submission token, Python and local Docker CLI |
| Build locally | [Build the images](DOCKER.md#build-images-from-source) | Linux, Docker Buildx and Python 3 |

On a qualified Ubuntu machine, a site-specific `.deb` can include the signed
CPU workload and local sharing policy. Install it with Ubuntu Software or
`sudo apt install ./corekarma-client.deb` using the actual filename. A managed
install lets the designated local account enroll once and starts the client
paused. Confirm the approved resources and pool before resuming. The package
does not grant Docker access to the desktop user or change firewall rules.

Release maintainers can also [build a combined Ubuntu client package](CONTRIBUTING.md#build-a-combined-ubuntu-package).
On a qualified Ubuntu host with a pool-specific package, **Share compute** accepts a
one-time enrollment code and starts the worker after Ubuntu approves the action.
The native macOS dashboard can submit work and collect results. Sharing Mac CPU
capacity uses the qualified Linux guest.
The native dashboard’s **Share compute** view can start a configured local worker.

For a qualified NVIDIA machine, see [owner GPU setup](workloads/gpu/README.md#upgrade-a-managed-ubuntu-client).
A failed GPU appears separately in hardware diagnostics.

On managed Ubuntu installations, a blocked temporary download port can trigger a
[retry through the running client](docs/operations.md#shared-ubuntu-listener).

For your first job, [configure private transfers](DOCKER.md#transfer-files-directly-on-your-lan)
**before starting** the desktop and provider. Check the provider's peer public key
with the operator. Open the printed local URL, use the terminal's unlock code
and pair the desktop. A healthy dashboard confirms the local service responds.
Check **Transfer health** and collect a sample result to verify the peer path.

Choose an approved workload, review the quote and submit. Open **My jobs**,
inspect the attempt and download the verified output. Keep the desktop running
while the provider needs your inputs. Keep the same Docker volume on upgrades
so you retain the keys needed to recover encrypted results. Give the desktop
and provider separate Compose projects. Their launchers disable automatic
removal of other services on startup.

After pairing or unlocking, the **Workspace tour** explains each screen.
Use **Overview → Checklist** to see what you have completed. Your first
submission and verified pickup come from pool records. Sharing is optional.
After unlocking the local provider console, open **Machine tour** for local
permissions and stop controls.

[CLI and MCP reference](docs/commands.md) · [Features](#features) · [Feature reference](FEATURES.md) ·
[Try ten CPU jobs](#try-ten-cpu-jobs) · [Guide for coding agents](AGENTS.md)

**Using an extracted kit?** Open `DOCKER.md` for desktop pairing and MCP
permissions, `PROVIDER-DOCKER.md` for local machine controls or `FEATURES.md`
for the commands included in a native client release.

## Features

- Run approved CPU transformations and WAV-to-FLAC conversions immediately,
  later or on a recurring schedule. Track individual tasks and retries.
- Submit up to 200 independent jobs per batch. A job can contain up to
  10,000 tasks, subject to capacity and account limits.
- Resume encrypted peer transfers in 64 KiB chunks. Either peer can initiate a
  private LAN download with coordinator authorization. The 8 MiB result limit
  includes encryption overhead. Collect results within 24 hours. Authorized
  pickup can extend the window up to three days from storage.
  [Provider cleanup](docs/operations.md#when-providers-remove-results) runs
  automatically. Keep a verified local copy of results you need.
  [See the interrupted transfer tests](evidence/README.md)
- [Plan local storage](docs/operations.md#recover-from-a-storage-limit).
  The peer cache and saved downloads each hold up to 256 MiB or 4,096 files.
  Keep 64 MiB free on the client volume after each write.
- Register multiple machines, assign CPU worker slots, set availability
  and pause, drain or stop work locally.
  Set [CPU limits](docs/provider.md#fractional-cpu-limits) in millicores.
  For half a logical CPU, use 500. Smaller limits also slow sandbox startup.
  A machine can stay online while [sharing hours](docs/provider.md#edit-weekly-sharing-hours)
  keep it out of the shared pool.
- See measured CPU time, credit reservations, charges and earnings by
  attempt. Inspect NVIDIA hardware and compare GPU quotes where available.
- Use separate local MCP sessions for consumer jobs and machine controls.
  [Diagnose connection and token errors](DOCKER.md#connect-codex-to-the-installed-desktop)
  from the desktop's startup code. [Replace an expired MCP token](DOCKER.md#replace-an-expired-mcp-token)
  and reconnect without editing the configuration or resubmitting work.
- Check signed package extraction, local credentials and MCP pipes offline.
  [Test a signed install or upgrade](docs/desktop-checks.md#3-test-a-signed-installation)
  on a disposable Docker engine using the release public key.
  [Verification scope](evidence/README.md).
- Release maintainers can [compare a signed ZIP with the reviewed source](DOCKER.md#qualify-an-installer-before-distribution)
  before starting Docker. This checks the native image inventory, installed
  guides, launchers, Compose files and MCP bridge.
  [Provider checks](PROVIDER-DOCKER.md#assemble-an-offline-provider-release)
  verify the native image, service unit and scripts before staging the agent.

[Feature reference](FEATURES.md) · [GPU pricing](GPU-PRICING.md) ·
[Hardware test](evidence/README.md) · [Installer checks](evidence/README.md)

## Test a qualified NVIDIA job

Use the [Ubuntu installation guide](workloads/gpu/README.md#install-gpu-prerequisites-on-ubuntu)
and the [GPU credit setup](workloads/gpu/README.md#verified-result-credits).
An operator and the machine owner must opt in for the specific GPU, image,
and runtime.

Use **New job**, choose **GPU vector addition**, and select **Contribution
credits** in a pool with an eligible provider. For two tasks, register
[vector-0.json](examples/vector-0.json) and [vector-1.json](examples/vector-1.json)
unchanged and load the [credit-funded vector job](examples/gpu-credit.json).
Set the pool name before submitting. Collect the results from **Jobs** and
review allocation time and the fixed charge in **Usage**.

Use a workload quote to check whether a shared GPU can run the job. The
account capacity view counts GPU devices owned by the signed-in account.

Use the [batch format](docs/batches.md) to prepare jobs offline. A separately
installed global `$compute-pool` Codex skill can help generate those files.

## Try ten CPU jobs

1. Start an enrolled CPU provider with a qualified `runsc-cpu-v1` runtime and the approved `line-stats` workload. Join a pool with an eligible offer for your funding asset.
2. In **Job batches**, open **Register input files** and select [input.txt](examples/input.txt). Copy the returned hash or choose **Download input hashes**. Keep the desktop running during execution and retrieval.
3. Choose **Download 10-job example**. It creates ten fresh request IDs. Set the pool, quote, and input hash to match your trial. You can reuse the same small text input or register separate files.
4. Upload the JSON, check the request count and funding caps, and submit. Save the receipt. **Track jobs in My jobs** shows task counts such as queued, assigned, awaiting download, and verified. Open a row for the provider attempts and results.
5. If submission loses its connection, retry with the same file and request IDs. Generate new IDs when you want to launch another ten.

Desktop, CLI, and MCP uploads save local receipts. After an interruption, open
the receipt on the same client and retry only unconfirmed entries.

[Batch verification](evidence/README.md) · [Recovery and progress](docs/batches.md)

## Find your workflow

[Network ports and transfer paths](docs/operations.md#which-ports-need-to-be-reachable)

| Goal | Guide |
| --- | --- |
| Run one job and collect a result | [CLI and dashboard](docs/jobs.md) |
| Schedule work or run an array | [Schedules and arrays](docs/jobs.md#schedules-and-arrays) |
| Submit independent jobs or recover a receipt | [Job batches](docs/batches.md) |
| Check a connection or recover a large download | [Transfers, logs and archives](docs/operations.md) |
| Connect Codex or manage local worker slots | [MCP commands and scopes](docs/mcp.md) |
| Add a provider or change sharing hours | [Machine controls and credentials](docs/provider.md) |
| Build or test a release | [Development guide](docs/development.md) |

## Test with virtual machines

The [Verification scope](evidence/README.md) covers 203 tests,
including an interrupted 32 MiB transfer across private network namespaces,
Docker cleanup and systemd timer recovery. Three 1 GiB tests were left out
of this run. The transfer used multiple encrypted results inside one VM.

| Test host | What you can verify |
| --- | --- |
| Apple silicon Mac with Linux VM | Run the Linux coordinator, PostgreSQL and CPU provider. Test the [desktop launchers](docs/desktop-checks.md#3-test-a-signed-installation) separately from the [provider sandbox](PROVIDER-DOCKER.md#mac-with-lima). |
| Mac with a Windows 11 Arm VM | Run the offline Windows checks below. Use a separate Windows host with a supported Linux container engine for Docker tests. |
| Ubuntu with a Windows VM | [Check KVM readiness](CONTRIBUTING.md#verify-a-windows-client) with `python3 -B scripts/check-windows-vm.py` before installing the guest. |

Inside Windows, use the
[offline test disc or ZIP](CONTRIBUTING.md#run-the-offline-desktop-checks)
to check PowerShell, credential storage and MCP without a network or Docker.
After verifying and extracting `CKHOST.ZIP`, run
`py -3 -E -s -B scripts/check-desktop-host.py --bundle`. This checks the
files, runs all included offline suites and reports one JSON summary.
See the [Mac and Linux VM reports](evidence/README.md).
With a real signed desktop ZIP, [verify its native Linux image](docs/desktop-checks.md#check-a-signed-release-without-docker)
on the same VM. Include the ZIP on the test disc with
`--with-desktop` and `--release-key`. [Verification scope](evidence/README.md)
cover earlier signed ARM64 packages. Windows still needs a native test.
With Docker CLI and Compose installed, add `--docker-cli` to the extracted
host check to verify local engine selection and port bindings offline.
[Run the ten-job qualification fixture](docs/desktop-checks.md#5-run-ten-cpu-jobs-and-recover-results)
from the combined checks ZIP once the desktop is paired with a test pool.

## Install a provider

[Choose a stop control](docs/provider.md#choose-a-stop-control) before
starting work. On Linux, use `pause-new` to keep current jobs running or
`stop` to interrupt them. The older `pause` command still interrupts work.

Keep a separate identity for every machine. On a new Linux provider,
follow the [Docker poller guide](PROVIDER-DOCKER.md) or
[native systemd guide](deploy/native/provider.md).

For CPU qualification, use the Docker engine on the provider itself.
Check `docker context inspect --format '{{.Endpoints.docker.Host}}'` in
the same shell that will run the probes. Select `unix:///var/run/docker.sock`
or an alias of that socket. On a Mac or Windows host, do this inside
the dedicated Linux guest.

**Mac and Windows providers.** Ask the pool operator for
`prepare-provider.pyz`, the matching signed CPU archive and a separate
installer checksum. [Verify the two files and prepare a VM](PROVIDER-DOCKER.md#get-the-two-provider-files)
without cloning this repository. The installer leaves sharing off.
Operators can [build the handoff](PROVIDER-DOCKER.md#operator-handoff-for-a-provider-vm).

The VM helper reports guest CPUs, available RAM and free disk before
copying the signed kit. It checks a 30 GiB reserve by default. Choose the
same reserve for guest preparation, preflight and the local policy.

After installing the agent and creating the supervisor state directory,
check the host **before requesting an enrollment token**. Replace 30 with
your planned free space reserve in GiB.

```sh
sudo /usr/local/bin/compute-agent preflight --minimum-free-disk-gib 30
```

Resolve each failed check. After enrollment, run `doctor` with your host
configuration to verify the policy, local workload images and CPU runtime.
Qualify the host again after reboot. The supervisor checks every approved
image before offering capacity. If one disappears, open **Diagnostics**
and follow [the recovery steps](docs/provider.md#diagnose-provider-readiness).
[Setup checks](PROVIDER-DOCKER.md#check-the-host-before-enrollment) ·
[Installation tests](evidence/README.md) ·
[Image loss and recovery](evidence/README.md)

## Client authentication

1. Confirm the pool HTTPS address and public CA certificate with the operator.
   For Docker, use the address reachable from the container. Keep the dashboard
   port published on loopback only.
2. On the coordinator website, sign in with a customer password. In
   **Settings**, select **Submit and manage jobs**, then **Generate client
   token**. Paste the token into the unlocked desktop. If you cannot issue
   one, ask the operator for a submission token. The default **Monitor jobs
   and usage** scope is for read-only automation. It cannot pair the desktop,
   submit jobs or collect files.
3. Store CLI tokens as owner-only regular files, one token per file. Set
   `POOL_TOKEN_FILE` to the path. The native CLI checks the owner, permissions,
   file type and size. Do not paste tokens into shell arguments or URLs.
   For Docker automation, open **Automation** and choose your platform.
   [Save a scoped token](DOCKER.md#connect-codex-to-the-installed-desktop)
   at the terminal's hidden prompt. The Windows bridge requires a file
   protected by your Windows account.
4. Desktop setup and the dashboard share one hour from launch. The pool
   credential can expire earlier. Restart the client with the same data volume
   and a fresh token. Reconnect to the same account to recover pending results.

**For providers**, use the ten-minute enrollment token only to create the
node identity. The agent uses a seven-day client certificate after enrollment.
A continuously running provider renews it automatically during the final 48 hours. The local machine console runs independently.
[Provider setup](#install-a-provider) · [Connect MCP](DOCKER.md#connect-codex-to-the-installed-desktop)

## What a CPU job costs

Account creation and idle time earn nothing. The coordinator awards **10 credits
once per account** for its first eligible CPU offer. Ask the operator
to enable contribution credits and approve your membership and capacity. Your
machine must be online and available to another active pool member for
credit-funded jobs. The same host fingerprint cannot earn twice, even across
accounts. Earlier grants exclude a new bonus.
After that, earn credits by completing accepted credit-funded work for others.
Choose **Contribution credits** for a job on another member’s machine.
[CPU example](examples/cpu-credit.json) uses `cpu-v3`. The minimum is one
credit per completed job, split among its tasks. Each accepted task costs
the greater of its share and measured CPU time at the agreed rate. Set
`paid_cpu_meter` to `cpu-v3` locally to offer CPU capacity on these terms.

[GPU example](examples/gpu-credit.json) uses `gpu-result-v1`. Two accepted
vector results cost half a credit each. This explicit offer includes CPU
time and charges nothing for GPU activity. It requires a qualified GPU,
both coordinator flags, a separate provider account and local opt-in.
[Provider configuration](workloads/gpu/README.md#verified-result-credits)
lists the requirements. Unaccepted tasks cost zero.

Under **Usage & balances**, open **How your credit balance adds up**.
Add your one-time registration credit, any historical grants and earnings,
then subtract settled spending. That gives
your total balance. Subtract open reservations to see what you can use now.
One credit equals 1,000,000 microcredits. Open
the job usage details or export its statement to see the attempt and amount.
The provider earns credits after acceptance. Self-owned work earns zero, and
contribution credits cannot be withdrawn as cash.

## Who can contribute

- **Code, testing, and documentation.** Try the sample batch, improve an
  interrupted transfer message, or test the desktop using only the keyboard.
  [Contributor guide](CONTRIBUTING.md)
- **Compute.** If you own or administer a qualified Linux machine and have
  an enrollment token from your pool, [install the provider](PROVIDER-DOCKER.md).
  Start with CPU, set CPU, RAM, disk, and sharing limits, then enable it.

[Contribute](CONTRIBUTING.md) · [Coding agent instructions](AGENTS.md) ·
[Security reporting](SECURITY.md) · [License](LICENSE)
