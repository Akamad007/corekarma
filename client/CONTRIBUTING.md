# Contribute to CoreKarma Node

Help people submit work, collect results, or share a machine with confidence.
A clear example, a better recovery message, or a reproducible bug report is a
useful contribution. Start with the CPU workflow on a test pool if you have
access to one. The unit tests and UI checks can run without a registered host.

## Pick a first change

- Follow the [ten-job walkthrough](README.md#try-ten-cpu-jobs) with the sample
  inputs. Look for an unclear upload, progress state, or pickup step. Improve
  the guide or include a screenshot of the problem using sample data.
- Try a [sample job definition](examples/) or an empty client installation.
  Improve an error message or add a test to show what happens when an input is
  invalid or a transfer is interrupted.
- For desktop accessibility, contribution settings, or batch UI, start in
  `client-ui`. Export the tested snapshot to this repository using its guide.

## Work locally

Use the Rust toolchain in `rust-toolchain.toml`. From the client checkout run:

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace -- --test-threads=1
```

On Linux, point `TMPDIR` at a private writable directory with room for the
fixtures plus the client's 64 MiB reserve. A small container tmpfs can cause
`local disk headroom exhausted` even when the build volume has space.

Make shared job, policy, and message changes in `crates/compute-protocol`.
Export the tested protocol to the server using `sh scripts/sync-protocol.sh ../client`
from the server checkout. Preserve compatibility with supported releases, or
update the negotiated version and document the upgrade. Keep new workloads
outside the default catalog until their image, model, entrypoint, and limits
have passed review.

## Share your change

In a pull request, describe the workflow affected and how you tested it. For
provider, isolation, or metering changes, report the hardware, image and runtime
identities, and outcome. Label fixture and simulator results. Update
[FEATURES.md](FEATURES.md) and the affected guide for visible changes.

Use synthetic inputs and redact credentials, customer files, and peer addresses.
Report security findings through the private path in [SECURITY.md](SECURITY.md).
The repository is licensed under [Apache-2.0](LICENSE).

## GPU checks

Run `python3 -B scripts/test-gpu-cuda.py` on any development machine. It tests
the guard conditions, checksum failures and sample accounting with fixtures.
The [CUDA hardware check](workloads/gpu/README.md#run-a-sustained-hardware-check)
needs an idle, reserved NVIDIA GPU. Keep the raw report private and share a
summary with the test duration, completed checks, sample coverage, maximum
temperature, driver and workload digest. This is a host diagnostic only.

## Provider certificate tests

Run `cargo test --locked -p compute-client --lib net::rotation` on Linux.
For a disposable Linux VM with both checkouts, set `POOL_DEMO_ROTATION=yes`
when running the server's `scripts/demo-linux.sh` with `COMPUTE_POOL_DISPOSABLE=yes`.
The fixture drops a rotation response before the poller starts. It checks that
the poller recovers the pending key and that the coordinator accepts the
replacement certificate. Use only a new test pool. The demo installs services
and starts Docker workloads.

## Peer networking tests

Run the loopback suites after the default workspace tests.

```sh
sh scripts/test-loopback.sh
```

Deadline and transfer checks use private LAN policy. One relay routing test
uses two loopback listeners and a process-local policy override. No external
relay is needed. Run the [Docker and cgroup cleanup tests](docs/development.md#make-changes)
only in a disposable Linux VM.

Run the separate LAN fixture on a disposable Linux host with iproute2, iptables and util-linux. Cargo prints the path to the library test executable. Pass that path to the launcher.

```sh
cargo test --locked -p compute-client --lib --no-run
sudo sh scripts/test-peer-lan-netns.sh /absolute/path/to/target/debug/deps/compute_client-HASH
```

The launcher creates a provider and a desktop behind separate private gateways. It checks the published UDP port, concurrent pickup sockets, encrypted chunks, decryption, signed receipts and NAT counters. All network interfaces and firewall rules are confined to the test namespaces. This fixture covers native Linux forwarding. Docker Desktop for macOS and Windows has a separate networking implementation.

### Run a 1 GiB peer transfer test

On a disposable Linux host with a private temporary directory, run this from the
client checkout. Allow space for a release build and about 1 GiB of writes per
peer over the run. The test frees consumed files along the way.

```sh
sh scripts/test-peer-soak.sh
```

The provider and consumer run in separate processes on loopback. The fixture
generates 1 GiB of random plaintext across 129 independent encrypted results
and raises the outbound limit only in the temporary provider directory. A test
key issues the permits. The consumer exits abruptly after saving at least 1 MiB
of the first result. A new process requests the remainder with a fresh permit.
The provider checks the signed offset and both segment hashes. The test checks
every decrypted result, the ordered stream digest and all 129 signed receipts.

Look for `resumed_bytes` greater than zero and `verified_plaintext=1073741824`.
The elapsed time includes encryption, local file operations, restart and
verification. This exercises the Rust transfer library. The coordinator,
scheduler, settlement, physical network and desktop download cache are outside
this test. A single encrypted result still has an 8 MiB limit.

See the [Verification scope](evidence/README.md) for the measured restart
offset, elapsed time and counts of admissions, reports and signed receipts.

### Test large job archives

Run this CPU and disk test on a disposable Linux system with Python 3.11+
and at least 3 GiB free on the temporary filesystem, plus build space.

```sh
sh scripts/test-result-archive.sh
```

The release test creates 32 synthetic stereo WAV inputs. Each runs through
eight compression levels of the Rust FLAC encoder. Eight local provider
endpoints offer 256 independently encrypted results over loopback QUIC.
The test coordinator signs dispatches and permits, then interrupts delivery
confirmation at task 128. On retry, the exporter follows the task cursors
and skips already accepted entries. The final task loses its confirmation
before acceptance. All providers stop. A damaged checkpoint must fail.
With the original checkpoint restored, the client must submit the identical
signed confirmation without another ticket. The test checks acceptance
counts and independently reads every archived file with Python's tar reader.
It also exercises a raw 1 GiB archive with a mid-write reopen, tampering,
size limits, competing writers, symlinks and conflicting destinations.

The [Verification scope](evidence/README.md) lists the exact bytes and checks.
The large run uses a test coordinator and no physical LAN. A separate
small job exercised the packaged client with PostgreSQL, gVisor and credit
settlement. Repeating that export left the charge unchanged.

The ten-task case in `sh scripts/test-loopback.sh` seeds saved files for
pending tasks and still requires all ten peer deliveries. It then stops
the provider, marks accepted results unavailable for pickup and rebuilds
the same archive from the local copies. A modified result with a matching
modified checksum must fail before publication. The restored copies must
produce the original archive digest without additional tickets or ACKs.
Use [the CLI guide](docs/operations.md#export-one-job-as-an-archive)
for a real job. Keep test output and plaintext outside source control.

### Check archive settlement after a disconnect

Use an isolated test pool with synthetic accounts, disposable PostgreSQL
and a qualified CPU provider. Never inject failures into a shared database.

1. Submit a two-task CPU array with different inputs. Wait for both tasks
   to reach `awaiting_delivery`. Record the existing settled charges.
2. In the disposable database, temporarily reject the transition to
   `accepted` for the second task of this job only. Run `export-results`.
   Expect a failure, two result receipts, one accepted task, one new
   settlement and no published `results.tar`.
3. Remove the test restriction. Stop the provider. Wait until both transfer
   permits expire, leaving the job's delivery window open.
4. Rerun the same command from the same peer and directory. Compare both
   final delivery receipts with the original permits and receiver proofs.
   Confirm that no new transfer grants appeared.
5. Verify the archive digest, both outputs and their order. Repeat the
   export. Check for exactly two new settlements across all three commands,
   no outstanding holds and a clean `compute-server reconcile-credits`.

### Test a private peer pair

Use two disposable Linux environments. The test sends 32 MiB across five
synthetic results. The first receiver exits after saving at least 1 MiB.
Its replacement uses the original decryption key and a new permit. Success
requires five signed receipts, a matching stream digest and a nonzero
resume offset. No account, server, customer data or payment is involved.

Build from the client root with Rust and jq. For a local rehearsal, use
a disposable Linux VM with Python 3.11+, iproute2, util-linux, ethtool and
GNU coreutils.

```sh
binary=$(cargo test --locked --release -p compute-client --test peer_soak --no-run --message-format=json-render-diagnostics |
  jq -ser 'map(select(.target.name == "peer_soak" and .profile.test and .executable)) | if length == 1 then first.executable else error("expected one peer_soak test") end')
test -x "$binary" && sudo sh scripts/test-peer-pair-netns.sh "$binary"
sudo sh scripts/test-peer-pair-netns.sh --no-tx-offload "$binary"
```

The script needs root to create two temporary network namespaces. Both
test clients run without privileges. The link has no gateway. The script
checks byte counters at both ends. It cannot establish physical LAN access.

The second run disables transmit checksum offload on the temporary link.
We reproduced a failure on two Lima guests where small UDP packets and
the QUIC handshake succeeded, but Linux rejected segmented writes with
`EIO`. The client sends individual datagrams in both directions. This can
cost more CPU on adapters with working offload. No host interface changes,
public route or relay are required. Test both directions with the release
binaries before claiming support for a specific pair of hosts.

#### Check the real LAN

Build the same revision on each machine. Install each test binary privately
on its own host with `install -Dm700 "$binary" "$HOME/pool-test/peer_soak"`.
Use a sender with an unused UDP 49152 port reachable only from the trusted
receiver. Keep public routes, port forwarding on the router and relays
disabled. Use a synchronized clock on each host.

On the machine running the test driver, prepare two trusted executable
wrappers. This example uses two preconfigured private SSH aliases with
verified host keys. Use `pool-sender` in `send.sh` and replace it with
`pool-receiver` in `receive.sh`. Both wrappers must preserve stdin and
stdout. Never save the control frames or enable session recording for this
test. The wrappers receive only generated timeout and environment settings.

```sh
#!/bin/sh
exec ssh -T -o BatchMode=yes -o StrictHostKeyChecking=yes pool-sender "$@" \
  ./pool-test/peer_soak --ignored --exact lan_results --nocapture
```

Run the driver with the sender address, receiver address visible to the
sender and receiver's local bind address. Replace these example addresses.

```sh
chmod 700 send.sh receive.sh
python3 scripts/test-peer-pair.py --sender ./send.sh --receiver ./receive.sh \
  --source 192.168.10.20 --return-ip 192.168.10.21 --bind 192.168.10.21
```

The driver only accepts private IPv4 addresses. SSH exchanges bounded test
records. Encrypted result bytes go over QUIC. The test times out after
about three minutes. If the first pickup fails, verify the sender owns
the specified address, UDP 49152 is available, the receiver can reach it
and both peers see the expected addresses. Check guest NAT, host firewall
rules and Wi-Fi client isolation. Keep the firewall enabled.

See [Verification scope](evidence/README.md) for separate VM and LAN outcomes.

#### Test a private relay separately

Use `--mib 1024` for 129 results totaling 1 GiB, with a 15-minute deadline.
The default is 32 MiB in five results with a three-minute deadline. Both modes
require a fresh signed receipt for each result. The 8 MiB encrypted limit still
applies to each artifact. No single 1 GiB object is accepted.

The optional `--loopback-relay` mode exercises the existing operator relay
transport in the test processes only. It cannot be combined with direct IP
arguments. The production private LAN profile continues to forbid relays.

1. Prepare the same two private Linux test hosts and wrappers as above. Use
   the [TLS fixture settings](scripts/check-peer-relay.sh) with iroh-relay
   1.5.0 on the sender. Bind HTTP and HTTPS only to loopback, disable metrics
   and QUIC address discovery, and use a fresh TLS certificate for
   `pool-relay.invalid`. The original script itself is for an isolated namespace.
2. Pin the test CA certificate on each test host. Keep private keys on the
   issuer. On the receiver use an authenticated private link to the sender's
   loopback relay. For a trusted SSH alias with a pinned host key, keep this
   command running for the test.

```sh
ssh -N -o BatchMode=yes -o StrictHostKeyChecking=yes -o ExitOnForwardFailure=yes -L 127.0.0.1:19182:127.0.0.1:19182 pool-sender
```

3. In both wrappers, put `env POOL_RELAY_CA=/absolute/test/ca.crt` after
   `"$@"` and before the binary path. Use each host's actual private test
   certificate path. Run the small test before the large one.

```sh
python3 scripts/test-peer-pair.py --sender ./send.sh --receiver ./receive.sh --loopback-relay
python3 scripts/test-peer-pair.py --sender ./send.sh --receiver ./receive.sh --loopback-relay --mib 1024
```

4. Close the tunnel and test relay, then retire the temporary test keys. Report
   the relay and direct UDP outcomes separately. The [two-machine run](evidence/README.md)
   used an Ubuntu sender and a Linux guest on a separate Mac. The relay test
   passed after a receiver restart. The physical direct UDP attempt failed.

### Check small CPU allocations

On a disposable Linux provider with the pinned probe image already loaded,
run the following as root from the client checkout. Set `PROBE` to the
operator-reviewed image reference including its SHA-256 digest.
Check `docker context inspect --format '{{.Endpoints.docker.Host}}'` as
the user running the probes. The CPU, watchdog, recovery and meter checks
require the supervisor's local socket, cgroupfs v2 and a volume-free
image already present by digest. Keep `scripts/qualification-engine.sh`
and `docker-local.sh` in their checkout locations. A remote Docker context
would test a different machine from the one that holds the host canaries.

```sh
COMPUTE_POOL_DISPOSABLE=yes sh scripts/qualify-cpu.sh "$PROBE" --check-bandwidth
```

This runs gVisor twice, at 1 and 9 millicores. Check for two canary passes
and positive aggregate CPU time. The script checks the parent cgroup and
Docker limits. The 1-millicore case can take over a minute of wall time.
The check leaves the normal qualification record untouched. Run the usual
one-core qualification separately. Before releasing, submit a real
`line-stats` job at each limit, allow sufficient time for startup, verify
the output and compare accepted CPU usage to the receipt and charge.

### Verify local controls and recovery

Run the fast checks from the Linux client checkout.

```sh
cargo test --locked -p compute-client --bin compute-agent parse_local_controls
cargo test --locked -p compute-client --lib native_controls_keep_stop
python3 -B scripts/test-offline-launch.py -k qualification
```

For the live check, use an empty disposable Linux systemd VM with the
reviewed gVisor profile, local Docker Engine and current boot qualification.
Keep it disconnected from real accounts. Use the **meter** image with
`/work/cpu-meter-probe` for this test. The **profile** image exits after
checking the sandbox and cannot hold a running attempt open.

Build as the unprivileged checkout owner. Install these test binaries only
inside the guest.

```sh
cargo build --locked -p compute-client --bins --example check-stop
sudo install -d -m755 /usr/local/lib/compute-pool-test
sudo install -m755 target/debug/compute-agent target/debug/compute-cli \
  target/debug/examples/check-stop /usr/local/lib/compute-pool-test/
```

Set `METER_PROBE` to the locally loaded image reference including its
`@sha256:` digest. Set `FIXTURE` to a trusted synthetic test directory
containing `publisher.pub` and `trace.json`. Save the latter with
`compute-cli trace "$TEST_ATTEMPT" > "$FIXTURE/trace.json"` in the test
pool and check that the page contains a dispatch. Copy only the public
key and synthetic trace to the guest.

```sh
sudo env COMPUTE_POOL_DISPOSABLE=yes sh scripts/qualify-recovery.sh \
  "$METER_PROBE" examples/overnight-provider.json "$FIXTURE"
```

Check both PASS lines. The helper must reconcile interrupted work and
preserve a separate live sandbox. With the helper stopped, pause and drain
must preserve the owned probe. Emergency stop must remove it. Resume must
fail until the restarted supervisor confirms cleanup. Check that no test
containers remain, then discard the VM and its temporary keys.

[Recorded Mac guest checks and their limits](evidence/README.md)

### Verify the Mac provider guest

Use a fresh [Lima VM](PROVIDER-DOCKER.md#mac-with-lima) with no mounts
and a test-signed provider archive. Record the host, Lima version, image
digest, disk size, CPU count and archive hash. Keep unrelated VMs running.

1. Run `python3 -B scripts/test-provider-vm.py` and
   `limactl validate deploy/provider-mac.yaml`. Verify both SHA-512 pins
   against [Colima v0.10.1](https://github.com/abiosoft/colima/blob/v0.10.1/embedded/images/images.txt)
   when changing the base.
   [Package a provider installer](PROVIDER-DOCKER.md#operator-handoff-for-a-provider-vm)
   and record both digests. Test from a private directory with only these
   two files. Check `--verify-only arm64` and rejection of the wrong guest
   architecture. Compare the exported template to `deploy/provider-mac.yaml`.
2. Check rejection of a stopped guest and a reserve larger than free
   space. Then stage the signed archive with a reserve that fits. Verify
   the digest inside the guest, private directory mode and staged agent.
3. Install the reviewed gVisor runtime and CPU probes in the guest.
   Run the [CPU checks](#check-small-cpu-allocations) and normal boot
   qualification. Check `compute-agent preflight` at both disk limits.
4. Restart the disposable VM. Confirm the previous record carries a stale
   boot ID. Requalify and check the new boot ID. On at least two vCPUs
   run `sudo env COMPUTE_POOL_DISPOSABLE=yes python3 scripts/check-meter.py "$METER_PROBE"`
   with the locally loaded, reviewed digest. Record CPU and wall time
   separately and check that all test containers and canaries are gone.
5. On the disposable guest, set `POOL_TEST_AGENT` to the absolute path
   of the root-owned agent and `METER_PROBE` to the reviewed meter digest.
   Run as root from the client checkout. The second check takes just over
   two minutes and makes the Docker socket inaccessible to the test guard.

   ```sh
   export POOL_TEST_AGENT COMPUTE_POOL_DISPOSABLE=yes
   sh scripts/check-runtime-cutoff.sh "$METER_PROBE"
   sh scripts/check-watchdog.sh "$METER_PROBE"
   ```

6. Follow the server checkout's `docs/compute-tests.md` to exercise ten jobs
   over MCP. Compare accepted IDs, peer outputs, aggregate CPU time and
   settlement. Check `systemctl list-timers --all 'compute-pool-expire-*'`
   immediately after confirmed cleanup. Match timers by node and attempt.
   Verify cross-host pickup separately before relying on the guest for LAN work.
   [Setup checks](evidence/README.md) ·
   [Private CPU and recovery tests](evidence/README.md)

### Verify a Windows client

Use a disposable Windows 11 machine with an approved test image. Keep it
on a private network without a shared home directory or public forwards.

A Windows guest on Ubuntu KVM is useful for testing PowerShell, file protection
and packaging. [Docker's virtual desktop support table](https://docs.docker.com/desktop/setup/vm-vdi/)
excludes KVM. Treat any Docker Desktop results there as experimental.
On an Apple silicon Mac, use a separately licensed
[Windows 11 Arm guest](https://www.microsoft.com/en-us/software-download/windows11arm64)
for the offline checks below. The test disc contains no operating system.
Keep the guest offline with shared folders and clipboard disabled. Attach
the disc read-only and use a test account. Verify Windows credentials with
that account's DPAPI, even when PowerShell checks pass on macOS.

[Parallels on Apple silicon](https://kb.parallels.com/en/129497) lacks
nested virtualization for Windows. The [Windows Arm Docker backend](https://docs.docker.com/desktop/setup/install/windows-install/)
uses WSL 2. Use a supported physical Windows machine for the live engine
and pickup checks. Never forward a host Docker socket or use a cloud engine
to make a guest appear eligible.

For direct QEMU on Ubuntu x86_64, run the following from the client checkout
as the account that will run the VM.

```sh
python3 -B scripts/check-windows-vm.py
```

The command queries the [KVM API](https://docs.kernel.org/virt/kvm/api.html)
and checks for QEMU, software TPM tools and a matching Ubuntu OVMF firmware
pair. It never boots a VM or changes permissions. Exit code 1 lists missing
prerequisites. Have the host operator resolve those before a direct QEMU
test. Keep device permissions restricted. A managed VM service can use a
different account and firmware location.

Use approved Windows installation media, a private copy of the firmware
variables and a separate TPM state directory per VM. Check Secure Boot
and TPM 2.0 inside Windows. The offline tests work without a network adapter.
The `nested_virtualization` field matters when Windows itself needs to run
a VM, such as WSL 2. An enabled host flag alone cannot verify guest support.
See [KVM nesting](https://docs.kernel.org/virt/kvm/x86/running-nested-guests.html).

#### Run the offline desktop checks

Use Python 3.13 or later on Windows, Python 3.11 or later elsewhere and
OpenSSL 3 on the guest. Run this from a trusted client checkout, even if
Docker Desktop cannot start.

```powershell
py -3 -B scripts/check-desktop-host.py
```

For a guest without a checkout, build a **data disc** on a trusted Mac or
on Linux with `xorriso`. From the client repository, run one command.

```sh
python3 -B scripts/check-desktop-host.py --iso client-checks.iso
```

To test a real desktop ZIP without networking, take the release for the
guest architecture and use an independently verified public key. The
following example builds a disc from a single signed desktop package.

```sh
printf 'Exact signed desktop ZIP filename? '
IFS= read -r name
python3 -B scripts/check-desktop-host.py --iso client-release-checks.iso \
  --with-desktop "./sealed-release/$name" \
  --release-key "$HOME/compute-pool-release.pub.pem"
```

The packer requires the original `compute-pool-desktop-*.zip` name.
It verifies the signature and stages the exact ZIP by digest. The disc
includes the signed checksum list, its signature, that one ZIP, the name
and the re-encoded public key. The signed list can name other artifacts.
Never include credentials in release filenames. The same options work with
`--pack`. Authenticate the outer ZIP before trusting any of these files.

To include the optional live CPU test, add `--with-server ../server`
to either packaging command from a trusted client checkout. Use a
reviewed sibling server checkout. This adds the two MCP checker files,
the server license and the client CPU example. The host checks still run
offline. The optional live test requires a separate, paired installation.

Attach the ISO as a read-only second DVD in the VM. Open PowerShell on the
DVD drive, for example `Set-Location D:/`. No file share is needed. For a
regular file transfer, use `python3 -B scripts/check-desktop-host.py --pack CKHOST.ZIP`
instead and open PowerShell in the folder containing the copy.

Both commands print the SHA-256 of **CKHOST.ZIP**. Keep that value on the
trusted machine and enter it in Windows before extraction.

```powershell
$expected = Read-Host 'SHA-256 from the trusted machine'
if ($expected -notmatch '^[a-f0-9]{64}$' -or (Get-FileHash -LiteralPath .\CKHOST.ZIP).Hash -ne $expected) {
    throw 'Unexpected test ZIP. Check the transfer.'
}
$checks = Join-Path $env:LOCALAPPDATA ('ClientChecks-' + [guid]::NewGuid())
Expand-Archive -LiteralPath .\CKHOST.ZIP -DestinationPath $checks
Set-Location -LiteralPath $checks
py -3 -E -s -B scripts/check-desktop-host.py --bundle
if ($LASTEXITCODE) { throw 'Review the failed check before proceeding.' }
```

Open the extracted `README.md` for the [step-by-step checks](docs/desktop-checks.md).
Save the final JSON summary and ZIP digest. The summary includes the CPU
MCP fixture count and verified desktop image details when you packed them.
The outer ZIP digest authenticates the checker and its file index. Always
check it first. Add `--docker-cli` for Compose
and local context tests. This needs the CLI and plugin only.

#### Run the same disc in a Linux VM

Attach the ISO read-only. Open a terminal in the mounted disc directory
as a regular user. The guest needs Python 3.11+ and OpenSSL 3. The
tests can run with only loopback networking. Linux may display the ZIP
name in lowercase.

```sh
(
  set -eu
  umask 077
  archive=CKHOST.ZIP
  if [ ! -f "$archive" ]; then archive=ckhost.zip; fi
  printf 'SHA-256 of the ZIP from the trusted machine? '
  IFS= read -r expected
  actual=$(sha256sum < "$archive")
  if [ "${actual%% *}" != "$expected" ]; then
    echo 'Unexpected test ZIP. Check the transfer.' >&2
    exit 1
  fi
  work=$(mktemp -d)
  printf 'Extracting to %s\n' "$work"
  python3 -I -B -m zipfile -e "$archive" "$work"
  cd "$work"
  python3 -E -s -B scripts/check-desktop-host.py --bundle
)
```

See the [Verification scope](evidence/README.md). Use Windows
to verify DPAPI, PowerShell and the Windows launcher.

#### Check the Windows engine and submit a job

Use the [signed installer and pairing test](docs/desktop-checks.md#3-test-a-signed-installation)
on a disposable local engine. It reads the original ZIP and signed inventory,
exercises stop and reinstall, then removes its test project. The next step
installs the desktop in `$HOME\CoreKarma` and tests the two MCP scopes.

For the live job test, [run the combined ZIP's owner-only batch](docs/desktop-checks.md#5-run-ten-cpu-jobs-and-recover-results).
Keep the coordinator and approved CPU provider on Linux. Use the installed
desktop bridge and the two Windows-protected credentials. Preserve the
original request journal and peer volume if pickup is interrupted.

Record the Windows build, Linux engine architecture, kit digest and result.
The offline PowerShell test uses a Docker fixture. The installer check covers
the desktop. To test contribution separately, follow the [guest guide](PROVIDER-DOCKER.md#prepare-a-cpu-provider-on-windows-or-mac)
and verify a CPU job, usage, result retrieval and recovery after restart.
Repeat on physical Windows before claiming native host support.

### Check the desktop submission form

Run the desktop submission regression with Python, Selenium, Firefox and geckodriver installed:

```sh
python3 scripts/check-submission-ui.py --firefox /path/to/firefox --driver /path/to/geckodriver
```

It uses a temporary headless Firefox profile and a loopback HTTP fixture. The server repository's PostgreSQL qualification covers concurrent saves and the durable request ID. The full CPU dashboard demo exercises actual execution and peer delivery.

## Qualify the native desktop installer

Use a disposable macOS, Windows or Linux machine with OpenSSL 3,
Python 3.11+ (3.13+ on Windows), a native
amd64 or arm64 Linux container engine, Docker Compose v2 and an unused loopback
port 8787. The check loads the kit's fixed offline image tag. Use an engine
reserved for testing. Follow the [signed release test](docs/desktop-checks.md#3-test-a-signed-installation)
for Windows, macOS or Linux. For pre-signing builds, use the trusted
[build digests](DOCKER.md#qualify-an-installer-before-distribution).

Run release qualification from the exact client revision with
`--match-checkout`. Include this flag in the signed installation and
upgrade commands when using a full checkout. Run
`python3 -B scripts/test-offline-image.py Export.test_desktop_checkout_match`
to exercise the match and stale inventory cases without a Docker engine.
Keep the portable host test disc separate. It lacks the source files for
this check.

On macOS, if PowerShell stalls while entering a test directory under a
large temporary folder, use a fresh scratch directory for the fixture.

```sh
scratch=$(mktemp -d /private/tmp/pool-test.XXXXXXXX) || exit 1
TMPDIR="$scratch" pwsh -NoProfile -NonInteractive -File scripts/test-local-engine.ps1 && rmdir "$scratch"
```

The check verifies the archive digest, invokes the packaged `.command`, `.cmd`
or Linux launcher and matches the running image to the kit's recorded image ID.
It opens a session over loopback HTTP, restarts the client, checks that the old
cookie and unlock code are rejected, and signs in with the new code. It then
removes the temporary Compose project and its volume. A passing result covers
the native command entrypoint and HTTP session. Finder and Explorer interactions,
download quarantine prompts and the hardware provider each need their own tests.

The manual **Native desktop installer qualification** workflow runs these steps
on a private runner with the `compute-pool-desktop-install` label. Restrict its
runner group to this trusted default-branch workflow. Stage the signed
inventory beside `POOL_DESKTOP_KIT` and set `POOL_DESKTOP_RELEASE_KEY` to an
independently trusted public key file. Supply the expected SHA-256 when
dispatching. For upgrades also set `POOL_PREVIOUS_DESKTOP_KIT` and supply
its digest. Set `POOL_PREVIOUS_DESKTOP_RELEASE_KEY` after a signing key
rotation. Choose each host separately to record platform-specific results.

## Build a combined Ubuntu package

Build from an independently authenticated Linux native archive containing both
programs. The package carries the app, worker, systemd units and notices. Use
the GNU build for NVIDIA support. That build requires `readelf` on the
packaging machine to record the minimum glibc dependency.

```sh
python3 scripts/package-ubuntu-client.py release.pub.pem sealed/native.tar.gz \
  0.1.0 corekarma-client.deb --provider-profile private-pool.json
```

The optional site profile is public configuration specific to a private pool.
It has these fields.

| Field | Value |
| --- | --- |
| `coordinator` | HTTPS origin of the private CoreKarma Hub |
| `ca_pem` | Coordinator CA certificate in PEM form |
| `dispatch_public`, `publisher_public` | Independently verified public keys as hex strings |
| `runtime_sha256`, `sidecar_hashes` | Approved gVisor hashes matching the host prerequisites |
| `minimum_free_disk_gib` | Minimum disk space the host must retain |
| `private_peers` | Array of allowed private peer IP addresses |
| `policy` | Reviewed local policy object, such as [this example](examples/overnight-provider.json) |

The optional `provider_bind` pins the provider's UDP address and port. Use an
address listed in `private_peers` and a port from 1024 to 65535. Check routing
and local firewall policy before deployment. No rule is added by the package.

### Include a CPU workload

Use `python3 scripts/cpu_image.py PATH_TO_STATIC_LINE_STATS amd64` to obtain
the deterministic OCI reference. Use `arm64` for an ARM host. Complete catalog
review for that exact digest and version. Set `bundled_cpu` in the public
profile to the signed catalog envelope. Include the same version and digest
in the policy and pass `--line-stats PATH_TO_STATIC_LINE_STATS` to the packager.
The reference builder only assembles bytes. It does not certify the executable
or replace review. Use the fixture signer only for disposable test pools.

During enrollment, the client checks the signature, policy and image
architecture. If the exact image is missing, it temporarily serves its
manifest, config and single layer on 127.0.0.1 port 5000 to the local Docker
daemon. An occupied port blocks import. The client checks the resulting
Docker digest and runtime before consuming the code. Keep the existing
Docker, gVisor and current-boot qualification prerequisites.

### Optional managed installation

For a credit opt-in on an enrolled, qualified provider, package
`--credit-opt-in PLAN.json` with the managed site profile. Bind the
plan to `node`, the exact existing `policy_sha256`, the permitted
`consumer` account UUID, and the already configured `gpu` UUID.
Installing the package opts in to `cpu-v3` and fixed-price GPU results
for the existing hardware and workload limits. Drain outstanding work
before installing. The installer saves the previous policy and pauses
admission for review in the app.

For a specific, pre-authorized Ubuntu computer, add `--install-owner-uid UID`
to the package command. Verify the local user ID before building. Use this
only for a trusted account on that machine. On installation, systemd opens a
local Unix socket at `/run/corekarma-enroll.sock` with mode 0600 for that UID.
The operator delivers a fresh single-use enrollment code as exactly 64 hex
bytes and closes the write side. The agent checks the socket peer UID.
No TCP listener or background enrollment process is needed. After enrollment
the installed client starts paused and closes the socket. The socket is not
enabled across reboots. If interrupted before enrollment, use the normal
local enrollment screen. A registered machine still needs operator approval
and local admission before dispatch. Omit this option for ordinary releases.

For a [previously qualified owner GPU](workloads/gpu/README.md#upgrade-a-managed-ubuntu-client),
add `--owner-gpu PLAN.json` to a managed upgrade only. Keep the same base
profile. The plan contains four fields, `node` (registered UUID), `uuid`
(full NVIDIA UUID), `policy_sha256` (digest of the original installed
policy bytes) and `review` (publisher-signed catalog envelope for vector-add).
Distribute this individualized package privately. Verify the final package
hash separately, since the signed native archive excludes the plan.

The installer checks the signed review, current local policy, available
capacity and current-boot qualification. It permits one owner-only GPU and
one task at a time. The resource ceiling increases to cover the signed
workload, up to 1 CPU, 4096 MiB RAM and 256 MiB scratch for the diagnostic.
An existing owner selection or pending attempt blocks the change. Success
saves the previous policy and leaves admission paused. It does not enable
other GPUs or edit firewall or Docker settings.

A managed package enables [shared result pickup](docs/operations.md#shared-ubuntu-listener)
for the operator in `/etc/compute-pool/operator.env`. Drain the client and check
for active transfers before upgrading. An upgrade restarts only an already
running agent. The existing enrollment, sharing policy and keys stay in place.

Keep enrollment codes and private keys out of the site profile. Sign and
qualify the final package separately before distribution. The package can
adopt unchanged, inactive legacy CoreKarma units and keeps a copy of them.
Custom, active, or enabled units need a reviewed migration.

On a qualified Ubuntu host, open **Share compute → Enroll this computer**
with an operator-issued code and approve Ubuntu’s administrator prompt.
Send the machine’s public approval details to the administrator. Choose
**Start worker**, open **Manage local sharing**, review the limits, and
choose **Resume accepting jobs**. The same controls can pause, drain, or
stop this worker while the coordinator is unavailable. After first startup,
systemd can restart the installed services. The supervisor reads the saved
admission state and re-checks the sandbox before offering capacity.

The worker verifies Docker, the current boot's sandbox qualification, the
installed images and the local policy before enrollment. The package
currently requires those host prerequisites to be prepared.

## Build the Apple silicon app

Build from a verified Apple silicon `compute-cli` that includes `native-app`.
The app opens the consumer dashboard in an embedded WebKit window and runs
the client as its child process. Provide the independently verified binary
digest and any private peer addresses at packaging time.

```sh
python3 scripts/package-macos-client.py compute-cli "$VERIFIED_SHA256" \
  CoreKarma.app --peer 192.168.50.10
```

Ad hoc signing is for local testing. Use a release signing identity and
qualify the built app before distribution. Mac CPU contribution still
requires the qualified Linux guest in [the provider guide](PROVIDER-DOCKER.md).
