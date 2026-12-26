# Run a Linux provider agent in Docker

Select the local Docker Engine used by the Linux supervisor. Check the
endpoint before staging the provider.

```sh
docker context inspect --format '{{.Endpoints.docker.Host}}'
docker compose version
```

Use `unix:///var/run/docker.sock` or another path to that same socket.
The launchers reject a different engine before importing images or
starting services. A Docker Desktop or rootless engine on a separate
socket cannot supervise this provider.

Use a dedicated Compose project for each poller. The default is
`compute-pool-provider`. The launcher disables automatic removal of other
services. Reusing the same project name for two pollers can still replace
the existing provider service.

Use the desktop kit on machines that submit jobs. Follow this guide on a Linux machine whose owner also wants to contribute compute.

If you have extracted the verified provider kit, check the host requirements,
then [install the supervisor](#install-the-supervisor). For upgrades, keep the
existing identity and state. Skip account creation and enrollment.

### Prepare a new provider host

Use a Linux amd64 or arm64 systemd host with Docker Engine and Compose v2. The offline kit contains the network poller image, its matching native supervisor, the helper service unit, and an example local policy. The host needs a separately installed, qualified workload runtime and the pool operator’s CA, publisher key and reviewed workload digests. Keep the service account outside the Docker group.

The offline kit includes a static CPU-only supervisor. Keep GPU allowance
at zero and the GPU UUID list empty. Use a qualified gVisor host with
Docker cgroupfs v2. GPU execution remains disabled.

<!-- checkout only -->

The source checkout builds the same small container for the network poller. GPU
inventory comes from the native host supervisor, so a GPU host needs a
GNU/Linux supervisor built from the same source revision. On a host with
the NVIDIA driver installed, build it with
`cargo build --locked --release --bin compute-agent` and run
`gpu-inventory` using that native binary. GPU execution and billing
require separate hardware qualification. For the qualified NVIDIA preview
on a dedicated Ubuntu provider, follow the [GPU installation and qualification guide](workloads/gpu/README.md#install-gpu-prerequisites-on-ubuntu).

### Prepare a CPU provider on Windows or Mac

**Experimental.** One Linux coordinator serves clients on Windows, macOS and
Linux. The same client source supplies the desktop, the Docker poller and the
Linux supervisor. On Windows and Mac the design uses a dedicated Linux guest
for CPU contribution. The guest owns the provider identity and runs the
supervisor, Docker and gVisor. Never mount the host home directory or Docker
socket into it. Do not clone enrolled guests.

Choose **one** guest. On Apple silicon, start with [Lima](#mac-with-lima).
On Windows use [Multipass](#windows-or-mac-with-multipass). Keep the VM
private. Install OpenSSL 3 and Python 3.11+ on Mac or 3.13+ on Windows.
Use absolute PATH entries for OpenSSL and your VM tool.

#### Get the two provider files

Ask the operator for **prepare-provider.pyz** and the unopened
**compute-pool-provider-…tar.gz** for your guest. Put both in a new
private folder and keep the original names. Open a terminal there.
No source checkout is needed. The installer is executable code. Obtain its
SHA-256 independently from the operator before running it.

On Apple silicon, run this in Bash or Zsh. On an Intel Mac replace
`arm64` with `amd64`.

```sh
(
  set -eu
  printf 'Trusted provider installer SHA-256? '
  IFS= read -r expected
  actual=$(shasum -a 256 prepare-provider.pyz | cut -d ' ' -f1)
  [ "$actual" = "$expected" ] || { echo 'Installer checksum mismatch.' >&2; exit 1; }
  python3 -I prepare-provider.pyz --verify-only arm64
)
```

On Windows x64, use PowerShell.

```powershell
$expected = Read-Host 'Trusted provider installer SHA-256'
$actual = (Get-FileHash -Algorithm SHA256 -LiteralPath .\prepare-provider.pyz).Hash
if ($expected -notmatch '^[a-f0-9]{64}$' -or $actual -ne $expected) { throw 'Installer checksum mismatch.' }
py -3 -I .\prepare-provider.pyz --verify-only amd64
if ($LASTEXITCODE) { throw 'Provider kit verification failed.' }
```

Continue only after **Verified**. The installer checks the signed inventory,
archive, guest architecture and image checksum offline. Verify the installer
digest again if you replace either file. Allow 30 GiB free in the VM plus
35 MiB for staging. See [reserve settings](#finish-inside-the-guest).

#### Mac with Lima

The [Mac test](evidence/README.md) covered signed staging, the Linux
agent's preflight, gVisor probes, reboot and CPU metering on Apple silicon.
A [separate rehearsal](evidence/README.md) verified ten CPU
jobs, peer pickup and settlement using earlier packages inside one guest.
For a provider serving a different machine, verify the private peer route
before offering work. The template disables automatic port forwarding.
The rehearsal did not test reaching a peer across the VM boundary.

1. Install Lima 2.1.1 or later. Choose an unused guest name. The dedicated
   [template](deploy/provider-mac.yaml) uses two vCPUs, 4 GiB RAM and a
   50 GiB virtual disk. Check the Mac has enough free disk for actual writes.
   The first launch obtains the Ubuntu Docker image from the URL pinned in
   the template. For offline use, set its location to a trusted local copy
   and keep the matching SHA-512 digest.

```sh
python3 -I prepare-provider.pyz --write-lima-template
limactl validate provider-mac.yaml
limactl create --tty=false --name=corekarma-cpu provider-mac.yaml
limactl start --tty=false corekarma-cpu
```

2. Confirm the guest started. The template selects
   Docker's cgroupfs driver on a fresh guest. It disables shared folders,
   agent forwarding and automatic forwarding of guest services. Use the
   system SSH client. Resolve any boot errors with
   `limactl shell --workdir=/ corekarma-cpu cloud-init status --long`.
   Lima 2.1.1 can report deprecated user keys. The helper reports those
   notices and rejects other boot warnings.
3. Check the VM and stage the provider via SCP. Wait for **Verified and
   extracted** before opening the guest shell.

```sh
python3 -I prepare-provider.pyz --backend lima corekarma-cpu
limactl shell --workdir=/ corekarma-cpu
```

4. Continue with [guest installation](#finish-inside-the-guest). For Docker
   operations in this guest, use the trusted VM administrator and `sudo`.
   For example, run `sudo ./stage-provider-agent.sh` instead of the first
   staging command below. Keep the service account outside the Docker group.

#### Windows or Mac with Multipass

The Multipass transport and native Windows client still need live testing.

1. Install [Multipass](https://documentation.ubuntu.com/multipass/latest/how-to-guides/install-multipass/)
   on the host. The commands below use Windows PowerShell. On Mac use
   `python3` in place of `py -3`.

2. Check `multipass get client.primary-name`. Pick an unused `corekarma-...`
   name different from the primary to avoid automatic home sharing. Choose
   limits that leave the host enough resources. This example creates a new VM
   with two virtual CPUs, 4 GB RAM and a 50 GB virtual disk. Skip launch for
   an existing dedicated guest.

```powershell
multipass launch 24.04 --name corekarma-cpu --cpus 2 --memory 4G --disk 50G
```

The helper checks cloud-init and inspects mounts inside the guest as well
as the host tool's settings. Use a fresh guest. If a check fails, run
`cloud-init status --long` and `findmnt` inside it. Remove guest shares
before staging. Keep `/var/lib` and `/var/tmp` on local ext4, XFS or Btrfs.

The check reports the guest's logical CPUs, available RAM and free space.
It requires the CPU, memory and PIDs controllers. It checks for 30 GiB free in
`/var/lib` by default and allows 35 MiB in `/var/tmp` for the archive and
extracted files. If both paths share a filesystem, the guest needs both
amounts at once. Allow additional space for Docker and workload images.

3. Check and stage the archive. Wait for **Verified and extracted** before
   opening the guest shell.

```powershell
py -3 -I prepare-provider.pyz corekarma-cpu
multipass shell corekarma-cpu
```

#### Finish inside the guest

1. Change to the private directory printed by the helper. It checks the
   signature, exact file list, modes, expansion limit, architecture and
   image checksum before upload and compares the guest digest before
   extraction. Keep the signed kit outside temporary storage for recovery.
2. Check the [Linux requirements](#prepare-a-new-provider-host) and
   [install the supervisor](#install-the-supervisor). The transfer does
   not install gVisor, set policy, enroll or start sharing. Get the reviewed
   runtime, sidecars, image digests and qualification probe from the pool
   operator. Keep the provider identity in persistent Linux storage.
3. Limit sharing to guest capacity after accounting for the OS, runtime,
   scratch space and disk reserve. Run preflight with the same reserve
   you used with the helper. The default is 30 GiB. To change it, add
   `--minimum-free-disk-gib 8` to the staging command, replacing 8 with
   your chosen GiB. Carry this value into preflight and `host.json`.
4. Test isolation, metering and local stop. Use a private test job to prove
   result pickup before accepting customer work. A guest may reach the
   coordinator while NAT blocks peer UDP. Keep public routes disabled.

To stop, drain jobs and follow [Inspect or stop](#inspect-or-stop) inside the
guest. On the host use `limactl stop corekarma-cpu` or
`multipass stop corekarma-cpu`. Replace `stop` with `start` to restart.
Qualify each new boot before accepting jobs. Preserve the VM and its keys
while results are pending.

#### Operator handoff for a provider VM

From a trusted client checkout choose the approved provider archive for
the guest architecture. Keep it next to its signed `SHA256SUMS` and
`SHA256SUMS.sig`. Replace the example filename and key path.

```sh
set -eu
kit=./sealed-release/compute-pool-provider-0.1.0-linux-arm64.tar.gz
mkdir -m 700 provider-handoff
python3 -B scripts/package-installer.py --provider "$kit" \
  --release-key ./trusted-release.pub.pem --output provider-handoff/prepare-provider.pyz
cp "$kit" provider-handoff/
python3 -I provider-handoff/prepare-provider.pyz --verify-only arm64
```

Send the two files in `provider-handoff` privately. Give the owner the
**installer digest** printed by the packaging command over a separate trusted
channel. The verification command prints the **archive digest**. The installer
embeds the public key, signed inventory and reviewed VM template. Never
send a signing key. Test the [exact handoff](CONTRIBUTING.md#verify-the-mac-provider-guest)
on the target platform before distribution.

For a read-only guest check from a trusted checkout use
`python3 -B scripts/provider_vm.py --backend lima corekarma-cpu` on Mac
or `py -3 -B scripts/provider_vm.py corekarma-cpu` on Windows.
To stage from that checkout instead, append
`--kit PATH_TO_ARCHIVE --public-key PATH_TO_TRUSTED_PEM`.

### Verify and extract the Linux provider kit

In a trusted client checkout, put the provider archive, `SHA256SUMS` and
`SHA256SUMS.sig` in `./sealed-release/`. Replace the example public key
path, version and architecture below. Check `uname -m` and the selected
local Docker engine with `docker info --format '{{.OSType}}/{{.Architecture}}'`.
Use `amd64` for x86_64 or `arm64` for aarch64. Both must match.

Obtain the intended release filename and public key independently. From a
trusted checkout, use Python 3.11 or later and OpenSSL 3 to create a verified
copy, then extract that copy on the provider host.

```sh
set -eu
TRUSTED_RELEASE_PUBLIC_PEM="$HOME/compute-pool-release.pub.pem"
arch=amd64  # Use arm64 for a native ARM64 build or installation.
name=compute-pool-provider-0.1.0-linux-$arch.tar.gz
stage="$HOME/compute-pool-provider-install"
mkdir -m 700 "$stage"
sh scripts/verify-release.sh "$TRUSTED_RELEASE_PUBLIC_PEM" ./sealed-release \
  "$name" --stage "$stage"
tar -xzf "$stage/$name" -C "$stage"
cd "$stage/compute-pool-provider"
```

<!-- checkout only -->

### Install the supervisor

From the extracted directory, as a trusted local Docker operator, run:

```sh
./stage-provider-agent.sh
sudo install -o root -g root -m 0755 compute-agent /usr/local/bin/compute-agent
sudo install -o root -g root -m 0644 deploy/compute-pool-helper.service /etc/systemd/system/
```

Staging copies the exact executable from the packaged image using a stopped container identified by its immutable image ID. It leaves an existing staged binary intact. For an upgrade, drain active work and stop the poller and helper before replacing the installed executable.

During an upgrade, keep the same Compose project, identity directory, helper socket directory and peer restrictions. If startup reports different stored Compose settings, export the previous `COMPOSE_PROJECT_NAME` and required `POOL_*` values before retrying. The launcher compares the old and explicit effective settings before selecting the provider.

Create a system service account named `compute-pool` on a new host. The network identity and supervisor state have different owners:

```sh
sudo useradd --system --user-group --home-dir /var/lib/compute-pool-agent --no-create-home --shell /usr/sbin/nologin compute-pool
sudo install -d -o compute-pool -g compute-pool -m 0700 /var/lib/compute-pool-agent
sudo install -d -o root -g root -m 0700 /var/lib/compute-pool
sudo install -d -o root -g root -m 0755 /etc/compute-pool
```

### Check the host before enrollment

Run this read-only check on the Linux provider after creating its state
directory. On Windows or Mac, run it **inside the dedicated Linux guest**.
Replace 30 with your planned free space reserve in GiB. For a different
state directory, add `--state /absolute/path`.

```sh
sudo /usr/local/bin/compute-agent preflight --minimum-free-disk-gib 30
```

This needs no account, token or coordinator. It reads local Docker and
host settings without starting a container or changing sharing. Each
failed check includes a remedy. A null result means a dependency failed.
Fix the cause and repeat until the command exits successfully.

- **Docker** needs cgroup v2 with the `cgroupfs` driver, AppArmor and
  built-in seccomp. Enable the CPU, memory and PIDs controllers.
- **Runtime** needs the reviewed `compute-pool-cpu` profile in the running
  engine and `/etc/docker/daemon.json`. Use `/usr/local/bin/compute-pool-runsc`
  with `--platform=systrap` and `--network=none` in that order. Install
  the matching sidecars under `/usr/local/bin/gvisor-bin`.
- **Disk and capacity** reflect this process and filesystem now. Allow
  extra space for job outputs. Set sharing limits below the guest's limits.

Before the final `doctor` check, stage every reviewed workload image in
the supervisor's Docker Engine by its exact registry digest from your
local policy. The agent never pulls a missing image. Use the operator's
trusted release hashes for runsc and all sidecars. Complete the independent
isolation and metering checks for this boot before enabling sharing.

### Enroll the machine

Skip account creation if the dedicated account exists. Install the coordinator
CA at `/etc/compute-pool/ca.pem` and the independently trusted publisher key at
`/etc/compute-pool/publisher.pub`. Put a short-lived enrollment token in a private
regular file owned by the service account with mode 0600. Avoid symlinks.
Replace the example coordinator address and token path before enrolling.

```sh
export POOL_URL=https://pool.home.arpa:9443
POOL_TOKEN_FILE=/var/lib/compute-pool-agent/enrollment.token
sudo -u compute-pool env POOL_URL="$POOL_URL" POOL_CA=/etc/compute-pool/ca.pem POOL_TOKEN_FILE="$POOL_TOKEN_FILE" \
    /usr/local/bin/compute-agent enroll /var/lib/compute-pool-agent/identity
unset POOL_TOKEN_FILE
sudo install -o root -g root -m 0644 /var/lib/compute-pool-agent/identity/dispatch.pub /etc/compute-pool/dispatch.pub
sudo /usr/local/bin/compute-agent supervisor-key /var/lib/compute-pool > supervisor.pub
```

Retire the token file after successful enrollment. Record the printed node
UUID. Two different public keys are required.

| Key | Recipient | Purpose |
| --- | --- | --- |
| `supervisor.pub` and node UUID | Coordinator operator | Verify signed execution records |
| `peer.pub` | Desktop owner | Allow this provider to read the job's inputs |

Export the peer public key after enrollment.

```sh
sudo -u compute-pool cat /var/lib/compute-pool-agent/identity/peer/peer.pub > peer.pub
```

Confirm each public key with its recipient through a separate trusted
channel. Never send the identity directory or a private key. On the Docker
coordinator, follow **Connect a provider** in `INSTALL.md`. A native
coordinator operator runs `compute-server trust-supervisor NODE_UUID supervisor.pub`.

Edit a copy of [the overnight policy](examples/overnight-provider.json).
Set `owner` to the provider's account UUID and `organizations` to the
account UUIDs allowed to submit jobs to that provider. Include a separate
funded customer for the dispatch check. The node UUID belongs in the host
configuration below. Set the approved pools, image digests, devices, limits,
and availability. Install the policy as root-owned `/etc/compute-pool/policy.json`.

For production dispatch, set `assets` to include `contribution` and set
`paid_cpu_meter` to `cpu-v3`. Set `min_cpu_rate` in microcredits per CPU-second.
The operator must enable contribution credits and approve the pool
memberships and machine capacity. Check the provider's sharing window and
eligibility before submitting the job.

Create root-owned `/etc/compute-pool/host.json`. Replace the example UUID,
the UID with the output of `id -u compute-pool`, and the digest placeholders
with hashes from the reviewed runtime release. Include every approved file in
`/usr/local/bin/gvisor-bin` under `sidecar_hashes`. Choose the required free
space in GiB.

```json
{
  "node": "00000000-0000-4000-8000-000000000001",
  "network_uid": 999,
  "runtime_sha256": "REPLACE_WITH_RUNTIME_SHA256",
  "sidecar_hashes": {"gvisor_sentry": "REPLACE_WITH_SENTRY_SHA256"},
  "state": "/var/lib/compute-pool",
  "policy": "/etc/compute-pool/policy.json",
  "dispatch_public": "/etc/compute-pool/dispatch.pub",
  "publisher_public": "/etc/compute-pool/publisher.pub",
  "minimum_free_disk_gib": 30
}
```

Qualify that exact host and workload profile using the deployment’s reviewed
runtime procedure. Run the readiness check before enabling the helper. If
the check fails, resolve it before starting the poller.

```sh
sudo /usr/local/bin/compute-agent doctor /etc/compute-pool/host.json &&
sudo systemctl daemon-reload &&
sudo systemctl enable --now compute-pool-helper.service
```

If **Diagnostics** reports **Workload image unavailable**, run `doctor`
again. The image number refers to the sorted, unique image list in the
local policy, starting at 1. Stage the exact reviewed digest on the same
Docker Engine. The supervisor checks the full list on each offer. You
can leave both services running while restoring the image.

Check the loaded unit with
`systemctl show -p RuntimeDirectoryPreserve compute-pool-helper.service`.
Expect `RuntimeDirectoryPreserve=yes`. If the property is missing or disabled,
check that systemd supports it and the installed unit matches the kit before
starting the poller. The helper keeps its root-owned directory at mode 0750
across restarts. Docker mounts that directory read-only and sees the new socket.

The CPU qualification record lives at `/etc/compute-pool/cpu-qualification.json`
and binds the engine version, runtime files and current boot. A reboot or
runtime change requires fresh qualification. A reboot also clears `/run`.
If Docker starts before the helper, rerun `./start-provider.sh` with the
original environment after qualification and helper startup.

<!-- checkout only -->

The matching source release contains `scripts/qualify-cpu.sh` for a disposable
provider VM with the reviewed, digest-pinned probe image.
For a separate [low CPU allocation check](CONTRIBUTING.md#check-small-cpu-allocations),
run it with `--check-bandwidth`. That check never writes qualification.

<!-- checkout only -->

The Docker poller replaces the native agent service. Leave only the helper service enabled for this installation.

### Start

Use a local Linux Docker Engine with Compose and the enrolled service account's numeric UID and GID visible to the host. Drain any existing native poller, wait for its running attempts to finish, then stop and disable `compute-pool-agent.service`. Leave the helper running.

For direct peer transfers, export the two additional [LAN settings](#serve-inputs-and-results-on-a-private-lan)
before the first start. From the extracted provider kit or the client source
checkout, run the following with your coordinator address.

```sh
export POOL_URL=https://pool.home.arpa:9443
export POOL_CA=/etc/compute-pool/ca.pem
./start-provider.sh
```

The offline provider kit must match the Linux host and its Docker engine. The installer rejects an architecture mismatch before loading the image. The kit checks its included archive on every launch. The launcher
reuses an exact immutable image ID already in the engine and loads the archive
only when that image is missing. In a source checkout, the launcher ignores
leftover kit archives. It uses the local image selected by
`POOL_PROVIDER_IMAGE`, or builds the default image if missing. The launcher
checks the helper socket using the service account before starting the poller.
If the engine remaps the UID or the socket group does not match, correct the
mapping before starting. Each identity allows one running poller.

The default identity directory is `/var/lib/compute-pool-agent/identity`. The container can write its private identity and peer cache. It can read the public CA and connect to `/run/compute-pool/worker.sock`. The socket directory is mounted read-only so supervisor restarts can replace the socket. The container has no Docker socket, GPU devices, host networking or Linux capabilities. The default configuration publishes no ports. An authenticated request to the helper still requires an approved dispatch before execution. The supported execution profile uses gVisor for CPU jobs.

For a service account or paths with other names, set `POOL_AGENT_UID`, `POOL_AGENT_GID`, `POOL_AGENT_IDENTITY` and `POOL_HELPER_DIR`. Keep the helper directory dedicated to this service. Use exact private peer IP pins. The agent checks coordinator addresses at connect time and authenticates the server certificate against your CA. The coordinator and peers must be reachable from the container network.

<!-- peer settings -->

### Serve inputs and results on a private LAN

The Hub stages inputs. The peer connection carries encrypted results.

After enrollment and host qualification, configure the [consumer](DOCKER.md#transfer-files-directly-on-your-lan) and provider with their actual private IPv4 addresses. For a consumer at `192.168.7.8` and provider at `192.168.7.9`, add these variables to the provider's shell alongside `POOL_URL` and `POOL_CA` before launching:

```sh
export POOL_PEER_LAN_IP=192.168.7.9
export POOL_ALLOWED_PRIVATE_PEERS=192.168.7.8,192.168.7.9
./start-provider.sh
```

The launcher adds `compose.provider.lan.yaml`, which forwards UDP 49152 on the chosen host IP to the provider peer. Set `POOL_PEER_LAN_PORT` to change that port. Each peer checks its local pin and deny lists before advertising a mapped address. LAN mode requires public peers denied and the relay unset. Allow the other machine's IP through the provider host firewall for this UDP port. The supervisor stays on its local Unix socket.

<!-- peer settings -->

### Inspect or stop

Run these commands in the provider kit directory with the same pool settings:

```sh
export POOL_AGENT_UID=$(id -u compute-pool) POOL_AGENT_GID=$(id -g compute-pool)
. ./docker-local.sh
local_compose compose.provider.yaml logs --tail 50 provider
local_compose compose.provider.yaml ps provider
local_compose compose.provider.yaml exec -T provider /usr/local/bin/compute-agent status /run/compute-pool/worker.sock
```

The startup check and Docker health check confirm the poller can reach the
local supervisor. A paused provider or disconnected coordinator can still
show healthy in Docker. Check the inventory above and the coordinator's
**My machines** page. If the local check fails, inspect the helper service
and socket ownership. Use the image, helper and launcher from one release.

The optional machine dashboard needs a separate local operator account.
The bundled service leaves its socket disabled. A host administrator can
enable it with the supervisor's `--operator-uid LOCAL_UID` option and allow
that account to traverse the socket directory. Use a non-root UID distinct
from the poller's. From that account, run
`/usr/local/bin/compute-agent machine-dashboard /run/compute-pool/operator.sock`.
Closing the browser leaves the provider running.

On the Linux host or inside the provider VM, choose **one** local control.
These commands work without a coordinator connection.

| Goal | Command | What happens |
|---|---|---|
| Pause new jobs | `sudo /usr/local/bin/compute-agent pause-new /var/lib/compute-pool` | Current attempts can finish. |
| Emergency stop | `sudo /usr/local/bin/compute-agent stop /var/lib/compute-pool` | Closes admission and requests interruption of this provider's unfinished work. |

**The legacy command `pause` means emergency stop.** Use `pause-new` to
keep current work running. After a stop, check the machine console or
`pool_machine_status` for unconfirmed attempts. Keep the supervisor running
to complete cleanup. If resume is refused, inspect the helper journal with
`sudo journalctl -u compute-pool-helper.service -n 30 --no-pager`.
Keep the state directory intact. Resume still requires the sharing window,
policy and runtime checks to pass.

For planned shutdown, run
`sudo /usr/local/bin/compute-agent drain /var/lib/compute-pool` and confirm
active work has finished. In the same shell as the inspection commands, run
`local_compose compose.provider.yaml down`. The enrolled identity and encrypted
deliveries remain on the host. To share again, start the poller, then run
`sudo /usr/local/bin/compute-agent resume /var/lib/compute-pool`.

To decommission, drain and stop the poller, revoke the node at the
coordinator, then run `sudo systemctl disable --now compute-pool-helper.service`.
Remove only the unit and executable installed for this provider. Run
`sudo systemctl daemon-reload`. Check for outstanding deliveries before
retiring the identity, peer data and supervisor state.

### Recover the helper connection

If Docker reports an unhealthy poller after a helper restart, check the host
socket using the enrolled service account. These commands use the defaults.

```sh
systemctl is-active compute-pool-helper.service
sudo -u compute-pool /usr/local/bin/compute-agent worker-health /run/compute-pool/worker.sock
```

If the host check fails, inspect the helper logs, service account and socket
ownership. Keep the directory and socket permissions restricted.

An older unit could replace the entire socket directory. If the host check
succeeds but the running container still cannot reach the helper, drain the
provider with `sudo /usr/local/bin/compute-agent drain /var/lib/compute-pool`.
Wait for active work to finish. From the [inspection shell](#inspect-or-stop)
with the original project and LAN settings, recreate only the poller.

```sh
local_compose compose.provider.yaml rm --stop --force provider &&
./start-provider.sh &&
local_compose compose.provider.yaml exec -T provider /usr/local/bin/compute-agent worker-health /run/compute-pool/worker.sock
```

The bind-mounted identity and pending results stay on the host. Confirm
a fresh connection on **My machines** before you run
`sudo /usr/local/bin/compute-agent resume /var/lib/compute-pool`.

### Keep the provider connected

The running provider uses a seven-day client certificate for mutual TLS.
Remove `POOL_TOKEN_FILE` before polling. The enrollment token is never needed
for a renewal.

The agent checks every minute. With 48 hours left, it requests a new certificate,
verifies the issuer, machine ID and key, then switches connections automatically.
In the provider log, look for `provider certificate renewal enabled` at startup
and `loaded provider TLS certificate` after renewal. Both include expiry times.
The Docker health check covers only the local supervisor. Check **Fleet** on
the coordinator for recent contact.

To rotate early with a valid identity, use the same Compose settings as startup.

```sh
export POOL_AGENT_UID=$(id -u compute-pool) POOL_AGENT_GID=$(id -g compute-pool)
. ./docker-local.sh
local_compose compose.provider.yaml exec -T provider /usr/local/bin/compute-agent rotate /state
```

The running agent picks up manual changes at the next check. Older pollers
require a restart. The coordinator gives the previous certificate up to
15 minutes of overlap, limited by its own expiry.

If refresh fails, check clock synchronization, connectivity, disk space and
permissions on the identity directory. Keep `rotation.pending` private and
in place so a retry can recover a lost response. Restore connectivity before
expiry. If the certificate expires, preserve pending peer files, revoke the
old registration and use a fresh identity directory for enrollment. Repeat
supervisor trust and capacity approval. Revoke suspected stolen keys immediately.

<!-- checkout only -->

### Assemble an offline provider release

Run the helper staging check on a disposable Linux machine matching the intended kit architecture. The private qualification workflow records the tested archive's SHA-256 and reviewed commit in the successful native runner summary.

Use a native Linux amd64 or arm64 builder with the Docker, Buildx and Python requirements in [Docker client packaging](DOCKER.md#assemble-offline-release-kits). From the reviewed client checkout, run:

```sh
arch=amd64  # Use arm64 for a native ARM64 build or installation.
POOL_EXPECTED_BUILD_ARCH="$arch" sh scripts/build-offline-image.sh provider ./release/images
mkdir -m 700 ./sealed-release
name=compute-pool-provider-0.1.0-linux-$arch.tar.gz
digest=$(python3 scripts/package-provider-kit.py --arch "$arch" "./release/images/provider-linux-$arch.tar.gz" "./sealed-release/$name")
COMPUTE_POOL_DISPOSABLE=yes sh scripts/check-provider-kit.sh "./sealed-release/$name" "$digest" &&
    printf 'Qualified provider kit SHA-256: %s\n' "$digest"
```

New provider releases have a 16 MiB download limit for the complete native
archive, including the image, installer, and documentation. The packager
checks the finished archive before publishing it.

The staging check first hashes a private snapshot. It checks the complete
file list, architecture, installer files, helper service, image IDs and
software inventory against the reviewed checkout. Only then can the shell
check run the packaged staging script. To repeat just the comparison on
the matching architecture without Docker or executing kit code, run

```sh
python3 -B scripts/check-provider-kit.py "./sealed-release/$name" "$digest"
```

Use the digest from the trusted build record. A digest calculated from
an untrusted download cannot authenticate it. This pre-signing check
neither enrolls a provider nor qualifies its runtime for workloads.

Copy the qualified archive into a fresh private release directory on the signing
machine. Set `QUALIFIED_PROVIDER_SHA256` from the successful qualification record.

```sh
arch=amd64  # Use arm64 for a native ARM64 build or installation.
name=compute-pool-provider-0.1.0-linux-$arch.tar.gz
digest=${QUALIFIED_PROVIDER_SHA256:?Set the checksum from the successful native staging check}
python3 scripts/release-manifest.py sign "$RELEASE_PRIVATE_PEM" ./sealed-release "$name" \
    --expect "$name" "$digest"
```

The build captures the Cargo records for the actual agent executable, embeds its inventory and notices, and runs the agent's help command in the scratch image with networking disabled. It uses the local Docker tag `compute-pool-provider:offline-amd64` or `compute-pool-provider:offline-arm64`. The packager verifies that image again and includes the provider launcher and LAN configuration. Use fresh output paths and sign the final kit checksum before distribution. Workload execution requires separate host supervisor and sandbox qualification.

<!-- checkout only -->
