# Install the Docker client

## Features

- Submit approved jobs, batches and schedules from a local dashboard.
- Monitor jobs and usage in the browser or through a scoped Codex MCP connection.
- Collect verified results directly from a provider on your private LAN.
- Compare GPU prices. Execution currently requires a qualified CPU provider.

If you already extracted the verified desktop kit, review the requirements
below and [launch and pair](#launch-and-pair). The provider uses a separate kit.

## Can this computer run the client?

Choose a kit by what this machine will do. A desktop can submit jobs and collect
results without sharing any CPU or GPU. Offering compute needs a separate Linux
provider installation.

| Host | Desktop for submitting and collecting jobs | Provider for running jobs |
| --- | --- | --- |
| Ubuntu Linux | Docker Engine with the Compose plugin. Launch with `./start.sh`. | CPU only on a qualified Linux host with systemd, the native supervisor, cgroup v2 and gVisor. |
| Windows | Docker Desktop in Linux container mode. Open **Start Compute Pool.cmd**. Native Windows installation still needs testing. | Experimental dedicated Linux VM only. Native Windows, WSL2 and Docker Desktop cannot supervise jobs. |
| macOS | The Apple silicon launcher was tested with Colima. Docker Desktop still needs testing. Open **Start Compute Pool.command**. | Experimental Linux VM only. Apple silicon Lima passed CPU dispatch inside one guest. Cross-host delivery remains unverified. |

Both kits target 64-bit `amd64` and `arm64` Linux containers. The desktop kit
cannot execute jobs on the host. GPU execution is disabled on every platform
pending runtime and metering qualification.

- **Ubuntu.** Follow [Docker Engine for Ubuntu](https://docs.docker.com/engine/install/ubuntu/).
  Include the Compose plugin. Check that your account can access the local engine.
- **Windows.** Check [Docker Desktop requirements](https://docs.docker.com/desktop/setup/install/windows-install/).
  For the WSL 2 backend, enable hardware virtualization and check `wsl --version`
  in PowerShell. Start Docker Desktop and select Linux containers. Run the
  launcher in Windows, from the extracted kit.
- **macOS.** Start a local Linux container engine and install its Compose plugin.

<!-- checkout only -->
### Check the desktop before installing

Use a trusted client checkout, OpenSSL 3 and Python 3.11 or later
(3.13 or later on Windows). Run one command from the checkout.

| Host | Command |
| --- | --- |
| Windows PowerShell | `py -3 -B scripts/check-desktop-kit.py --preflight` |
| macOS or Linux | `python3 -B scripts/check-desktop-kit.py --preflight` |

This checks the Docker endpoint, native Linux engine architecture,
Compose plugin, OpenSSL version and whether the desktop can bind
`127.0.0.1:8787`. It never opens a kit, imports images, starts services or
contacts the coordinator. If the port is occupied, check whether your
desktop is already running before starting another copy. Leave unrelated
services alone. Use a separate test machine if necessary.

A pass means you can proceed to signature verification. It does not
qualify the computer to run jobs.
<!-- checkout only -->

The launcher pins the selected local engine for the entire startup. Windows
requires a local Docker Desktop named pipe. Linux and macOS require a Unix socket.
If startup reports a remote context, inspect `DOCKER_HOST` and `DOCKER_CONTEXT`
and select a trusted local engine with `docker context use NAME`.

The browser, input files and downloads stay on your computer. The container
keeps its identity and cached artifacts in a named Docker volume. The coordinator
runs separately with PostgreSQL. Before relying on a second machine, complete a
sample job and collect its output. A working dashboard proves only local access.

## Start

### Install a signed desktop kit

Before you install, ask your pool operator for these items.

- The private coordinator HTTPS address and public CA certificate.
- A **Submit and manage jobs** token. Generate one in the coordinator's
  **Settings** if permitted, or request one from the operator. Consumer and
  monitoring tokens expire one hour after issue. Keep tokens out of command lines.
- To exchange files, both private IPv4 addresses and the provider's verified
  64-character peer public key. Confirm the provider accepts your account,
  pool and workload.

Use a local Docker engine with Compose v2. Check the engine and architecture
[before selecting the kit](#can-this-computer-run-the-client).

Choose the ZIP matching both host and engine. Use `arm64` for Linux
`aarch64` or `arm64`, and `amd64` for Linux `x86_64` or `amd64`.
The universal ZIP contains both. Native Windows and Docker Desktop
qualification remains pending. Linux ARM64 and Apple silicon with Colima
have installer test records.

<!-- checkout only -->

#### Install without a source checkout

Use Python 3.11+ on macOS or Linux, Python 3.13+ on Windows and OpenSSL 3
on PATH. Put **install-corekarma.pyz** and the **unopened desktop ZIP**
in a new private folder. Keep their original names. Open a terminal there.

The installer is executable code. Get its 64-character SHA-256 separately
from a trusted operator, for example in person. A checksum supplied only
alongside the download cannot establish trust. If it differs, stop.

**macOS and Linux** (run in Bash or Zsh)

```sh
(
  set -eu
  printf 'Trusted installer SHA-256? '
  IFS= read -r expected
  actual=$(python3 -I -c 'import hashlib, pathlib; print(hashlib.sha256(pathlib.Path("install-corekarma.pyz").read_bytes()).hexdigest())')
  [ "$expected" = "$actual" ] || { echo 'Installer checksum mismatch.' >&2; exit 1; }
  python3 -I install-corekarma.pyz
)
```

**Windows PowerShell**

```powershell
$expected = Read-Host 'Trusted installer SHA-256'
$actual = (Get-FileHash -Algorithm SHA256 -LiteralPath .\install-corekarma.pyz).Hash
if ($expected -notmatch '^[a-f0-9]{64}$' -or $actual -ne $expected) { throw 'Installer checksum mismatch.' }
py -3 -I .\install-corekarma.pyz
if ($LASTEXITCODE) { throw 'Installation failed. Review the message above.' }
```

Wait for **Verified** and **Installed**. The installer checks the embedded
Ed25519 signature and the exact ZIP, then extracts only the native desktop.
It starts no services. Open `~/compute-pool-desktop` on macOS or Linux,
or `$HOME\CoreKarma` on Windows. Continue with [Launch and pair](#launch-and-pair).
An existing installation is never overwritten. For an upgrade, add
`--destination` and a new private folder to the installer command, then
[follow the upgrade steps](#upgrade-or-recover-the-desktop).

Operators can [prepare the two files](#prepare-an-offline-installer).

#### Verify and extract the desktop files

Ask for the desktop ZIP, `SHA256SUMS` and `SHA256SUMS.sig` from the same
release. Put those three files in `./sealed-release/` in a trusted client
checkout. Confirm the exact filename and Ed25519 public key independently.

Run the verification command from the trusted client checkout. Set
`TRUSTED_RELEASE_PUBLIC_PEM` to the path of the public key file and
replace the example ZIP name with the exact release filename. Continue
only after the verifier prints the filename followed by `verified`.

Use the verifier from a trusted checkout with Python 3.11 or later and OpenSSL 3.
The installer verifies a temporary private copy of the signed ZIP, then extracts
the launchers and image for this machine into a fresh private directory. A
universal ZIP installs only the native image. The installer removes its temporary
ZIP when it finishes.

```sh
set -eu
TRUSTED_RELEASE_PUBLIC_PEM="$HOME/compute-pool-release.pub.pem"
name=compute-pool-desktop-0.1.0.zip
sh scripts/verify-release.sh "$TRUSTED_RELEASE_PUBLIC_PEM" ./sealed-release \
  "$name" --extract-desktop "$HOME/compute-pool-desktop"
cd "$HOME/compute-pool-desktop"
```

On Windows, use Python 3.13 or later for private extraction. Choose a fresh
destination in your user profile and provide the trusted public key path.
The first install uses the same folder as the Windows automation example.
If the folder already exists, choose a new path and update the example.
Image selection uses the Windows host architecture even when Python runs under
x86 or x64 emulation. [Windows architecture detection](https://learn.microsoft.com/en-us/windows/win32/api/wow64apiset/nf-wow64apiset-iswow64process2)

```powershell
$env:TRUSTED_RELEASE_PUBLIC_PEM = Join-Path $HOME 'compute-pool-release.pub.pem'
$archive = 'compute-pool-desktop-0.1.0.zip'
$stage = Join-Path $HOME 'CoreKarma'
py -3 scripts/release-manifest.py verify $env:TRUSTED_RELEASE_PUBLIC_PEM .\sealed-release $archive --extract-desktop $stage
if ($LASTEXITCODE -ne 0) { throw 'Release verification failed.' }
Set-Location -LiteralPath $stage
```

For older signed kits that predate the current ZIP layout, use `--stage` to
verify a copy in a private directory, then extract that copy.

For upgrades, choose a fresh directory and follow the existing project's
[upgrade instructions](#upgrade-or-recover-the-desktop). Never overwrite an
installation that is in use.

<!-- checkout only -->

### Launch and pair

For transfers between machines, [set the LAN addresses and launch](#transfer-files-directly-on-your-lan)
from the extracted directory. Repeat those settings on each start. For a
local dashboard without publishing a peer UDP port, launch directly instead.

| Host | Start the client |
| --- | --- |
| macOS | Double-click **Start Compute Pool.command**, or run `./start.sh` in Terminal |
| Windows | Double-click **Start Compute Pool.cmd**, or run `.\start.ps1` in PowerShell |
| Linux | Run `./start.sh` |

Start Docker before opening the launcher. If it reports a missing Compose plugin, install Compose v2 for that engine. If an image or its checksum is missing, extract the verified kit again. After Docker starts the container, the launcher retries once per second while it waits for the local dashboard address and unlock code.

<!-- checkout only -->

The kit uses prebuilt images and needs Docker with Compose. On Linux, the source launcher builds a missing default image using the selected local engine's default Buildx builder. It starts the immutable image ID from that build. Source builds require the Docker Buildx plugin and Python 3 to read the build's image digests. On macOS and Windows, use the kit or load a prebuilt image. Set `POOL_CLIENT_IMAGE` in a source checkout to select one already loaded in the local engine. Source checkouts ignore old release archives in `dist/docker`. An extracted kit uses its verified bundled image.

<!-- checkout only -->

Open the printed dashboard address in your browser and enter the unlock code from the terminal. To display both again on macOS or Linux, run these commands in the kit directory:

```sh
. ./docker-local.sh
local_compose compose.yaml exec -T client /usr/local/bin/compute-cli desktop-url
```

If a managed Windows computer blocks downloaded scripts, ask its administrator to approve the verified kit. Use PowerShell to check Docker Desktop's local Linux engine and Compose plugin.

```powershell
$pipe = 'npipe:////./pipe/dockerDesktopLinuxEngine'
docker --host $pipe info --format '{{.OSType}}/{{.Architecture}}'
docker --host $pipe compose version
```

After approval, run `.\start.ps1` from the extracted kit. It checks the archive checksum and selects the exact packaged image by its immutable ID before starting the client.

Open the printed local address and enter the unlock code. Use the pool's
HTTPS address and verified public CA. The address must be reachable from
inside Docker. Container localhost points to the client container.

On the pool website, sign in with your customer password. Under **Settings**,
select **Submit and manage jobs** and choose **Generate client token**.
Paste it into the unlocked desktop. The default monitoring token cannot
pair a desktop. If you cannot issue one, ask the operator for a submission token.

The Hub stages bounded inputs. A provider can fetch an input only with a
matching authorization for its assigned attempt. Configure
[private transfers](#transfer-files-directly-on-your-lan) for peer result
collection.


The first connection pins the coordinator, CA, dispatch key and account in the volume. Restarting with another account or coordinator requires a separate peer volume. The token stays in process memory. Every launch generates a fresh unlock code. The browser receives a local session cookie after unlock.

Setup reports pool verification and peer registration separately. If a field is rejected, correct it and re-enter the consumer token. If the peer cannot register, the same local setup page stays available for retry. Reloading restores the setup status and requires fresh form input. The browser does not save the token.

Setup and the dashboard share a one-hour deadline starting at service launch.
Pairing or reloading leaves the original deadline in place. When the service
exits, relaunch with the same project and volume, unlock again and reconnect
with a current token. A token issued earlier can expire before the dashboard.

Docker reports the client as healthy when its local dashboard answers HTTP. You can check it before pairing or while the coordinator is offline with `docker compose exec -T client /usr/local/bin/compute-cli desktop-health`. Success exits silently. The launcher waits for this check before displaying the unlock code. If it reports an incompatible image, use the image and launcher from the same release.

After pairing, use **Overview → Checklist** to see whether you have submitted
a job and collected a verified result. The **Workspace tour** opens after
pairing and each new unlock. Skip it or replay it from Overview.

### Upgrade or recover the desktop

The default desktop project is `compute-pool-client`. Give each independent
desktop a distinct project name. The launchers disable automatic removal of
other services even if your shell sets `COMPOSE_REMOVE_ORPHANS=1`. Two desktops
using the same project still share the same service name and peer volume.

Keep the same Docker engine and Compose project name to reuse the volume holding this peer's identity, keys and saved results. If startup reports that stored Compose settings differ, find your previous project's name with `docker compose ls -a`. Set `COMPOSE_PROJECT_NAME` to that name in the launcher's environment and in your MCP configuration. Restore any previously configured `POOL_*` settings, including LAN peer restrictions, then retry. The launcher checks whether the effective configuration matches before starting. An unrelated setting in a nearby `.env` can remain there.

If the very first launch is interrupted while writing the local keys, rerun the launcher. It finishes setup in the same volume. If startup reports an incomplete or invalid **stored** peer identity, stop the client and restore its original peer directory from your backup of that volume. Its private keys are needed for pending encrypted results.

### Connect Codex to the installed desktop

Start and pair the desktop. In the pool website's **Settings**, generate
a separate **Monitor jobs and usage** token. From the installed kit folder,
run one command and enter the token only at the hidden prompt.

| Host | Save a new monitoring token |
| --- | --- |
| Windows PowerShell, Python 3.13+ | `py -3 .\desktop-mcp.py --save-token "$HOME\monitor.token"` |
| macOS or Linux | `python3 ./desktop-mcp.py --save-token "$HOME/monitor.token"` |

`--save-token` refuses to overwrite files. On macOS and Linux it creates an
owner-only file (0600). Windows requires a local fixed drive and a file
protected by the current user's [Windows Data Protection API](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata).
Keep both the trusted CA and token outside linked and synced folders.
Use the same Windows account to save the token and run Codex. Other
processes under that account can also access it. Native Windows testing
is pending.

If you used a plaintext Windows token with an older bridge, revoke it in
**Settings**. Save a fresh token under a new filename and update the configured
path. Keep separate files for monitoring and job management.

In **Automation**, select your installation and copy the configuration.
Replace example paths with absolute paths. For Windows, choose **Docker on
Windows** and replace `C:/Users/you` and the kit folder. If the Python
launcher is unavailable, use the full Python executable path and remove
the `-3` argument. On macOS or Linux you can also register it directly.

```sh
codex mcp add compute-pool-monitor \
  --env POOL_URL=https://192.168.50.10:9443 \
  --env POOL_CA=/absolute/path/to/ca.pem \
  --env POOL_TOKEN_FILE=/absolute/path/to/monitor.token \
  -- python3 "$HOME/compute-pool-desktop/desktop-mcp.py"
```

Replace the script path if you chose a different installation directory.
Use the same private HTTPS origin and CA you paired with the desktop.
Specify
`--env COMPOSE_PROJECT_NAME=your-project` if you changed the default project
name. In a new Codex session, ask for your jobs or machines. The launcher uses
the running desktop and sends the credential through its private standard input.

For an installed kit, the bridge checks the full running container ID and
the kit's image list before reading your token. It passes only selected
system, Docker and peer settings to Docker. The account token, token path,
CA path and coordinator URL stay out of the Docker CLI environment. Docker
administrators still control the engine. Use a trusted local engine.

If the container changed during startup, wait for the client to become
healthy and reconnect. For an image mismatch, restart with the verified
kit that matches the running image. For a credential error, check the
absolute file path, file permissions, account and expiry.

The coordinator must report credential scopes from `GET /v1/me`. Install matching server and client versions if the launcher asks for a coordinator upgrade.

If the bridge stops before it lists tools, check the last line of its error log.
The desktop reports a short code without echoing connection settings.

| Code | Next step |
| --- | --- |
| `desktop_unpaired` | Open the desktop and complete pairing once. |
| `desktop_binding` | Restore the original server, CA and account. Confirm any key rotation with the operator. |
| `desktop_scope` | Use a monitoring token without `--jobs` or a submission token with `--jobs`. |
| `desktop_token` | Check expiry and revocation. Save a fresh scoped token if necessary. |
| `desktop_url` or `desktop_ca` | Use the private HTTPS origin and a single CA certificate in PEM format. |
| `desktop_unreachable` | Check private DNS and the connection from Docker to the pool. |
| `desktop_upgrade_required` | Install a coordinator that returns the token scope. |
| `desktop_local` | Check the desktop volume and permissions before retrying. |

For submissions and result collection, create a **Submit and manage jobs**
token for the same account. Register a second MCP entry with a different name,
that token’s file, and `--jobs` after the script path. This enables the Rust
job tools, including confirmed batch submissions, cancellation and collection
of accepted outputs. Collection can acknowledge delivery. Request
`pool_get_output` then `pool_read_output_chunk` to read verified bytes. Keep
the desktop peer running and its provider IPs and public keys configured for
input and result transfer. Payment mutations and provider-control tools remain unavailable
in both sessions. [Codex MCP configuration](https://developers.openai.com/codex/mcp/)

#### Replace an expired MCP token

Tokens from **Settings** last up to one hour. Replacement keeps the same
`POOL_TOKEN_FILE` path. It does not refresh a browser session or restart jobs.

1. Generate a new token for the **same account and scope**. In the desktop,
   select **Automation → Token file → Replace an existing token**.
2. In the installed kit folder, run the matching command. These examples
   replace the monitoring token. For job access use your existing `jobs.token`
   path instead. Enter the token only at the hidden prompt.

   | Host | Replace a saved token |
   | --- | --- |
   | Windows PowerShell | `py -3 .\desktop-mcp.py --replace-token "$HOME\monitor.token"` |
   | macOS or Linux | `python3 ./desktop-mcp.py --replace-token "$HOME/monitor.token"` |

3. Reconnect the MCP host and list your jobs. Only this new connection checks
   the account, scope and expiry with the coordinator. Revoke the previous
   token in **Settings** if still active. Resume with the original job IDs.
   Check uncertain submissions with `pool_submission_status` by request ID first.

Use an existing regular `.token` file in a directory only you can write.
The helper checks the saved credential format locally and stages the replacement
beside it before switching files. If the helper reports a pending replacement,
wait for the other writer. After a crash, treat any leftover `.pending` file
as sensitive. Revoke the affected credentials, save a fresh token under a
new name with `--save-token` and update the configured path.

<!-- checkout only -->

To check a paired installation, set `POOL_URL`, `POOL_CA` and `POOL_TOKEN_FILE`
for monitoring. From the client checkout run
`python3 -B scripts/check-docker-mcp.py --kit "/path/to/Compute Pool"`.
Use `py -3 -B` on Windows. This reads your jobs, checks that cancellation
is unavailable and verifies that a changed origin produces `desktop_binding`.
Older kits that report only `other` cannot pass the denial check.

<!-- checkout only -->

### Resume after a desktop restart

Start the same Compose project with its original peer volume. MCP verifies
its scoped token against the saved account, coordinator, CA and dispatch key
each time it connects. Monitoring can resume immediately. The jobs connection
can also collect an existing result if the original input and decryption key
are still in that volume and the provider remains reachable on its pinned
private address within the pickup window. Reopen an accepted task's saved
file with `pool_get_saved_output`. A new MCP session needs a new download handle.

To upload inputs again, unlock the installed client and reconnect using a
**Submit and manage jobs** token. The client uploads inputs over HTTPS to the
coordinator. If MCP reports `input_coordinator_unavailable`, check the
coordinator connection and retry. The desktop keeps the browser setup
credential in process memory.

If MCP reports `input_cache_full`, reuse a registered input or archive unused
inputs. The peer cache holds up to 256 MiB or 4,096 files. Preserve original
inputs until all dependent schedules, jobs and result checks are finished.
For `input_storage_full`, check the Docker volume's free space and disk quota.
Leave at least 64 MiB free after saving the input.

<!-- peer settings -->

### Transfer files directly on your LAN

Give each machine a stable private IPv4 address. The example uses `192.168.7.8` for the consumer and `192.168.7.9` for the provider. Replace both with addresses reachable between your hosts. Use an image built with LAN advertisement support.

On the consumer Mac or Linux machine, set these variables in your shell before launching:

```sh
export POOL_PEER_LAN_IP=192.168.7.8
export POOL_ALLOWED_PRIVATE_PEERS=192.168.7.8,192.168.7.9
./start.sh
```

On a Windows consumer, use PowerShell:

```powershell
$env:POOL_PEER_LAN_IP = "192.168.7.8"
$env:POOL_ALLOWED_PRIVATE_PEERS = "192.168.7.8,192.168.7.9"
.\start.ps1
```

Configure the [provider](PROVIDER-DOCKER.md) with its own LAN IP and the same two pins. Setting `POOL_PEER_LAN_IP` in the launcher's process environment selects the LAN overlay. It publishes one QUIC port, UDP 49152, on that specific interface. To use another port, set `POOL_PEER_LAN_PORT` before launch. The browser stays on loopback. Leave the relay unset, keep `POOL_PUBLIC_PEERS=deny`, and restrict inbound UDP on the host firewall to the other trusted machine. Leave router port forwarding disabled. The receiver must still authenticate and present a valid transfer permit.

To inspect the effective port bindings on macOS or Linux, run `. ./docker-local.sh` and then `local_docker compose -f compose.yaml -f compose.lan.yaml config` with the settings above. If a job waits for input or output, confirm the trusted peer keys, both IP pins, the private address and UDP port on each host, and the host firewalls. Coordinator connectivity and a working browser session alone do not verify the peer path.

If one machine runs both clients, give each peer its own UDP port. For example, set `POOL_PEER_LAN_PORT=49153` when starting the provider and leave the desktop on 49152. Permit both UDP ports from the other trusted machines.

The desktop and provider Compose installations use direct private routes. The client checks the coordinator's IP literal or every address returned by DNS before connecting, and authenticates it using your supplied CA. A hostname that returns any public or link-local address fails, even if it also returns a private address. Use loopback, RFC 1918 IPv4, or IPv6 unique-local addresses. The client excludes the cloud service range `fd00:ec2::/32`. Host firewalls and router settings still determine who can reach a published port.

<!-- peer settings -->

<!-- checkout only -->

Offline kits already in the local `dist/` directory are earlier development builds. Assemble a fresh kit with the release checks below before distributing a production installer.

### Build images from source

Use `docker build --target desktop -t compute-pool-client:local .` for
the local interface and `docker build --target provider -t
compute-pool-provider:local .` for the Linux provider. The targets
share a build cache. Each final image includes one application binary
and its notices. The provider needs the separate Linux supervisor and
qualified runtime described in [Provider Docker setup](PROVIDER-DOCKER.md).

To check a source build on a local Linux Docker engine, run `sh scripts/check-container.sh`. It builds the desktop and provider targets and tests the desktop unlock flow on a temporary loopback port. To test existing images, set `POOL_DESKTOP_SMOKE_IMAGE` and `POOL_PROVIDER_SMOKE_IMAGE` to their local tags.

### Inspect a source-built image

The desktop target ships `compute-cli` and its consumer workspace. The source
image and offline desktop kit disable the Rust `provider` feature, which
keeps the container execution and NVIDIA inventory dependencies out of the
desktop build. The provider target enables that feature and ships
`compute-agent` and its local machine console. NVML is available in the
native GNU provider build. Cargo's release profile strips executable symbols.

Each image includes `LICENSE`, `SBOM.cdx.json` and `notices.tar.gz` under `/usr/share/doc/compute-pool/`. The CycloneDX inventory records the executable SHA-256, target triple, Cargo.lock hash and notice archive hash. It lists packages Cargo compiled for this binary, including build dependencies and procedural macros. For the desktop it also lists the JavaScript packages bundled into the workspace. Debian packages, Rust internals and linked system libraries are outside this application inventory. The archive includes supplied crate notices, Rust library notices, the Iroh patch and, on the desktop, browser dependency notices.

To inspect a locally built image without starting its services, run:

```sh
set -eu
work=$(mktemp -d)
container=
trap 'if [ -n "$container" ]; then docker rm "$container" >/dev/null || :; fi; rm -rf -- "$work"' EXIT
container=$(docker create --pull=never --network=none --read-only compute-pool-client:local)
docker cp "$container:/usr/share/doc/compute-pool/." "$work"
cat "$work/SBOM.cdx.json"
tar -tzf "$work/notices.tar.gz"
```

The desktop and provider Dockerfile targets and offline kits use the same
statically linked Scratch filesystem for each role. Each contains one Rust
executable and its license, notices, and SBOM. The desktop also includes
its unprivileged state and runtime directories. Use Docker logs and the
documented CLI commands to diagnose the images.

CI verifies the ELF target and links the SBOM to the executable. It
checks both the merged filesystem and uncompressed layers against 32 MiB
per source-built image. The layer total includes files removed or replaced
by later layers.

The Linux ARM64 runtime checks measured 23.3 MB for the desktop and 23.7 MB
for the provider. Both filesystems matched the offline payload for their
role, including the file contents, ownership, and modes.
[Linux ARM64 verification](evidence/README.md)

Offline release packaging enforces the same 32 MiB limit across all
uncompressed image layers. The budget includes tar padding and layers
hidden by later changes. Each Docker image archive has a separate 36 MiB
limit for its packed and expanded envelope. The older kit verification path
keeps its existing limits for upgrades.
[Offline packaging verification](evidence/README.md)

The complete ARM64 Docker build produced test-signed desktop and provider
kits. Both passed cold installs on classic and containerd Docker stores.
The desktop upgrade preserved its peer identity. The two exact kits then
ran an approved gVisor CPU job through the signed server kit and collected
the verified output over a direct peer connection.
[Full build, install, and CPU workflow verification](evidence/README.md)

Desktop and provider containers use Docker's compressed `local` log driver.
Each service keeps two log files and rotates at 4 MB per file. Use
`docker compose logs --tail 50` to inspect recent output.

The desktop clears interrupted writes from its reserved download staging file.
It leaves old `.compute-pool-staging-*` files alone because a separate CLI
download may still be writing them.

The current test-signed Linux ARM64 desktop and provider kits are 9.4 MiB
and 9.7 MiB. Both passed cold installation and upgrade checks. A real CPU
job submitted through MCP measured CPU time and delivered a verified result
directly to the desktop.

[ARM64 installer and CPU verification](evidence/README.md)

### Assemble offline release kits

Use the same reviewed client revision on native Linux amd64 and arm64
builders. Each needs local Docker Engine, Buildx, Python 3.11 or later, and
access to the pinned Rust, Cargo and Debian build inputs. The builder uses
the engine's existing classic or containerd image store.

For UI changes, verify the reviewed `client-ui` revision and its exported
snapshot before building the image. From the sibling `client-ui/` checkout,
run with the pinned Node version:

```sh
npm --prefix frontend ci --ignore-scripts
npm --prefix frontend run check:bundle
sh scripts/sync-embedded.sh --check ../client
```

The backend release workflow verifies the embedded file checksums and
dependency inventory. The Docker build uses that snapshot. From the
`client/` checkout on each builder, run:

```sh
sh scripts/build-offline-image.sh desktop ./release/images
```

Both desktop and Linux provider architectures use the same image packer.
Buildx exports the selected binary and its license evidence as a Scratch root
filesystem. Reassembling identical root filesystem bytes for the same role and
architecture with the same packer and compression implementation produces
the same archive bytes. The Linux builder verifies the archive, loads it into
the local engine and runs its entry point by immutable image ID. See the
[provider release instructions](PROVIDER-DOCKER.md#assemble-an-offline-provider-release)
for its separate installer and host requirements.

The builder writes the gzip archive directly, releases the exported root
filesystem, and validates the archive in its private build directory before
Docker loads it. Assembly from incoming images copies each image into a
private snapshot, verifies and writes it, then frees that snapshot before
opening the next image. The completed ZIP is published atomically.

The builder compiles the CLI with Rust 1.95.0, the locked dependencies and checksum-pinned musl packages. It checks that the executable runs in the scratch image, verifies the executable and notice hashes against the embedded inventory, and writes the image archive only after those checks pass. It uses the local Docker tag `compute-pool-client:offline-amd64` or `compute-pool-client:offline-arm64`.

Collect `client-linux-amd64.tar.gz` and `client-linux-arm64.tar.gz` in one fresh `release/images` directory. From the same client checkout on the assembly host, run:

```sh
python3 scripts/package-desktop-kit.py --images ./release/images ./release/compute-pool-desktop-0.1.0.zip
```

New desktop releases have a complete download limit of 16 MiB for a single
architecture and 32 MiB for the universal ZIP. The limit includes launchers,
documentation, image archives, and checksums. Assembly checks the finished ZIP
before publishing it. Image layer limits still apply separately.

For a smaller, single-architecture download, assemble a ZIP on its native builder. For example, `python3 scripts/package-desktop-kit.py --arch arm64 --images ./release/images ./release/compute-pool-desktop-arm64-0.1.0.zip` needs only the arm64 image archive. Use `--arch amd64` and an amd64 filename for the Intel/AMD kit. The private offline-images workflow assembles both smaller ZIPs and the
universal ZIP. Each native runner checks the corresponding smaller ZIP and the
universal ZIP and records their exact SHA-256 digests.

Copy or rename the tested ZIP into a fresh owner-only signing directory.
Set the digest from the successful verification for that exact ZIP. The
signer verifies the archive in one pass before writing the manifest.

```sh
name=compute-pool-desktop-0.1.0.zip
digest=${QUALIFIED_DESKTOP_SHA256:?Set the digest from the successful native qualification}
python3 scripts/release-manifest.py sign "$RELEASE_PRIVATE_PEM" ./sealed-release "$name" \
  --expect "$name" "$digest"
```

When signing several ZIPs, list all filenames first and supply one
`--expect NAME SHA256` per archive.

### Prepare an offline installer

From the reviewed client checkout, choose a qualified desktop ZIP beside
its signed inventory. Use only the trusted **public** release key.

```sh
set -eu
umask 077
name=compute-pool-desktop-0.1.0.zip
mkdir desktop-handoff
python3 -B scripts/package-installer.py "./sealed-release/$name" \
  --release-key "$HOME/compute-pool-release.pub.pem" \
  --output desktop-handoff/install-corekarma.pyz
cp "./sealed-release/$name" desktop-handoff/
```

Deliver the two files in `desktop-handoff` privately. Give the user the
printed **installer SHA-256** over an independent trusted channel. It
changes with the installer code, release key, inventory or selected ZIP.
The installer contains the public key and **all filenames and checksums**
in that signed inventory. Use a desktop-only inventory if necessary.
Create a fresh handoff for each release. Test it on each supported host
using [the user instructions](#install-without-a-source-checkout).

### Qualify an installer before distribution

The packager verifies each included native image archive and includes its checksum,
the launcher, and LAN configuration. Each image carries its application
inventory and notices. The packaged build-input digest, Cargo lockfile hash,
and desktop browser bundle must agree with the assembly checkout.

**Compare the signed candidate with the reviewed source.** From a clean
client checkout at the release revision, run this before starting Docker.
Replace the example paths. Use `py -3` instead of `python3` on Windows.

```sh
python3 -B scripts/check-desktop-kit.py ./sealed-release/desktop.zip \
  --release-key /trusted/release.pub.pem --match-checkout --verify-only
```

Keep the original ZIP filename and both signed checksum files together.
The JSON result must report `checkout_match` as `native image and installer files`.
For a universal ZIP, repeat on AMD64 and ARM64. The check validates the
native image layout, executable and notice hashes, build fingerprint,
lockfile and browser assets recorded in its software bill of materials.
It also compares the launcher scripts, MCP bridge, Compose files, license
and generated guides byte for byte. A mismatch means the candidate needs
the right source revision or a new build and qualification. Keep LF line
endings as specified in `.gitattributes`.

Both qualification workflows require this comparison on the current ZIP.
During an upgrade, authenticate the earlier ZIP separately using its own
signature and digest. Its files are expected to differ. The standalone
test disc can verify the signed payload offline and reports the checkout
comparison as `not checked`. A matching inventory still requires a trusted
build process and native runtime testing.

The manual **Offline image qualification** workflow builds, assembles, and
launches the desktop kits on native amd64 and arm64 Linux runners. In
`hosted-smoke-only` mode, each disposable hosted runner removes its freshly
built desktop image, checks that neither packaged image ID is loaded, and
starts the single-architecture ZIP. It verifies local unlock, restart, and
session expiry and records the ZIP's SHA-256 in the workflow summary. In
`private-lan` mode on the trusted default branch, register disposable
self-hosted runners with the `compute-pool-offline-release` label and restrict
the runner group to this workflow. Each runner needs a local Docker engine
with Buildx and Compose and free loopback port 8787. Point `POOL_OFFLINE_RELEASE_ROOT` at the
same private filesystem path on both runners. It must support hard links, be
owned by the same numeric runner UID, and have mode 0700. The workflow stages
unsigned kits there and sends ordinary workflow logs to GitHub Actions. Copy the
qualified kit into a separate staging directory under the intended versioned
filename before signing. Use the manual native build commands above if you want
qualification entirely on your own infrastructure.

The **Native desktop installer qualification** workflow uses a disposable Windows, macOS or Linux host with the `compute-pool-desktop-install` runner label, a local Linux-container engine, OpenSSL 3, Python 3.11 or later (3.13 or later on Windows) and free loopback port 8787. It runs the desktop prerequisite check before importing the kit. Set `POOL_DESKTOP_KIT` to the ZIP path with signed checksums alongside. Set `POOL_DESKTOP_RELEASE_KEY` to the independently trusted Ed25519 public key file. Enter the expected ZIP SHA-256 when dispatching. The engine architecture must match the host, and the current image must be absent from the disposable engine. The workflow imports the packaged image, unlocks the client, restarts it and checks that the old credentials expire.

For an upgrade check, also stage a verified earlier kit at `POOL_PREVIOUS_DESKTOP_KIT` and enter its trusted SHA-256. Keep its signed inventory beside that ZIP. If the signing key changed, set `POOL_PREVIOUS_DESKTOP_RELEASE_KEY` to the earlier trusted public key file. Use two releases with different images for that host architecture. The check starts the earlier kit, writes a synthetic file to its private test volume and launches the replacement from a separate directory. It verifies image replacement, volume ownership, file contents and session expiry, then removes the test project and its volumes. On a disposable host, set `COMPUTE_POOL_DISPOSABLE=yes` before running the following command.

Qualification verifies a private copy of each ZIP and stages only the native
image and expected launch files. This applies to earlier universal ZIPs in the
upgrade check. The supplied archives stay intact.

The restart and upgrade checks compare the public peer signing key and the
public result-encryption recipient in the active service. Both must survive
so the pool can still recognize this peer and address its results.

For a signed release, use the [signed installation check](docs/desktop-checks.md#3-test-a-signed-installation).
Pass `--release-key` and the independently trusted public PEM. Keep each ZIP
with its own signed manifest. For a previous signing key, also provide
`--previous-release-key`. You may also pin both signed ZIP digests.
Use the digest-only form below for pre-signing checks on a trusted build.

For a legacy kit that printed its unlock code in the loopback URL fragment,
the check requires the replacement to reject that old code. For a kit with
local session cookies, the check also requires rejection of the old cookie.

```sh
python3 scripts/check-desktop-kit.py CURRENT.zip CURRENT_SHA256 --match-checkout --require-cold-image \
  --previous-kit EARLIER.zip --previous-sha256 EARLIER_SHA256
```

Use `py -3` in place of `python3` on Windows. A pass covers those two archives on the host where the check ran.

An earlier test-signed ARM64 kit passed cold install, upgrade, unlock, stop,
removal, and reinstall with a fresh Colima Linux Docker engine. The upgrade
preserved both public peer keys. Docker Desktop qualification is tracked
separately. [Verification scope](evidence/README.md)

<!-- checkout only -->

## Run and inspect a job

Choose an approved workload, select your input, inspect its parameters and budget, then submit. For a recurring job, choose an IANA timezone and preview the next ten times. Open a recent job to see task status, signed transfer evidence, usage and available results. Use **Peer health** to inspect local trust and report queues. Downloaded outputs go to your browser.

The dashboard also saves the verified plaintext in the consumer peer's `downloads/` directory in the local Docker volume before acknowledging delivery. This directory can hold up to 256 MiB and 4,096 files. At the limit, existing matching results can still be retrieved. To free space, stop the client, back up the files you want to keep and remove unwanted files from that directory. Preserve the rest of the volume, including the peer identity and decryption key.

**End session** stops the local UI and its peer. Start the client again to reconnect.
Use the same Docker context and project settings as installation when stopping or removing the container.

- On macOS and Linux, run `./start.sh stop` or `./start.sh remove`.
- On Windows, run `.\start.ps1 -Action stop` or `.\start.ps1 -Action remove` from PowerShell.

**Stop** retains the container. **Remove** removes the container and its project
network. Both work without the downloaded image archive and preserve the image
and peer volume. The volume contains private keys, inputs and cached results.
Running the normal launcher again reuses that identity and its data.

For large arrays, open the job and use **Next tasks** and **Previous tasks** to move through pages of 100. You can inspect attempts and download verified results from any page.

Use **Older jobs** and **Older usage** to find earlier submissions and usage receipts. **Refresh** returns both lists to the newest records.

## Compare GPU prices

With the client running, inspect a reference offer locally:

```sh
docker compose exec -T client /usr/local/bin/compute-cli gpu-rate rtx-5070-ti-16gb --compute-unit-rate 2 --vram-gib-rate 2
```

The example returns 88 microcredits for compute and 32 for installed VRAM per estimated GPU-active second. Use the rates in the actual offer. [Board-specific pricing, activity and telemetry gaps](GPU-PRICING.md)

## Provider machines

The desktop submits credit-funded jobs to qualified providers on the
private pool. The supported CPU path uses Linux and gVisor. The qualified
NVIDIA preview uses fixed result pricing. See the
[workload and meter requirements](GPU-PRICING.md). The desktop container has no Docker socket, host
device mounts, elevated capabilities or workload executor. A contributing
provider uses the authenticated network agent and a qualified Linux
supervisor. Docker Desktop's Linux VM and WSL2 remain unqualified as
provider isolation profiles.

The Linux provider has its own installer. Follow the guide in that kit
before configuring [provider LAN settings](PROVIDER-DOCKER.md#serve-inputs-and-results-on-a-private-lan).
