# Test the CoreKarma desktop

This is a test kit. Leave the launchers in this folder alone. They are test
inputs. Docker, Python and OpenSSL come separately. An operator can
include a signed desktop ZIP under `sealed-release`.

Before extraction, compare the SHA-256 of `CKHOST.ZIP` with the value from
the trusted machine that built it. Stop on any difference. Extract into
a new folder, then run from that folder. Use a disposable machine, an ordinary
user account and synthetic data. Keep the machine on a private network.
The first two checks also work offline.

| Check | What a pass establishes |
| --- | --- |
| Host | Signed ZIP validation, credential storage and MCP process communication |
| Signed ZIP | The host can authenticate the selected release and verify its native image offline |
| Docker CLI | Rejection of remote Docker contexts and private port configuration |
| Installer | The exact signed desktop starts on this engine, unlocks locally and keeps its identity after reinstall |
| Paired desktop | The installed bridge enforces the selected token permissions against a live test pool |
| Optional ten-job check | An owner can submit CPU work, reconnect, verify results and reconcile zero charges |

## 1. Test the host

Use Python 3.13+ on Windows and 3.11+ elsewhere, with OpenSSL 3 on PATH.
In Windows PowerShell run

```powershell
py -3 -E -s -B scripts/check-desktop-host.py --bundle
if ($LASTEXITCODE) { throw 'Review the failed host check.' }
```

On macOS or Linux run the same Python commands with `python3` instead of
`py -3`. Save the final JSON line and the checks ZIP digest. Windows tests
current-user credential protection and PowerShell with a Docker fixture.
Keep the normal execution policy. If it blocks the script, use a verified
copy approved for that machine.

Use `--bundle` only in a fresh extraction of the authenticated test ZIP.
The checker compares extracted files with `checks.json` and runs each
included offline suite. In the final JSON, `cpu_mcp_fixtures` counts the
CPU submission and pickup tests. `signed_desktop` identifies the verified
desktop ZIP and native image. Either field can read `not included` if you
left that option out when packing the disc. No live jobs run.

The host suite also packages a synthetic provider archive and checks
offline verification, template export and rejection of altered bytes.
This step needs neither Multipass nor a VM. It cannot establish that
Windows can host a provider or that the Linux sandbox works.

### Check a signed release without Docker

Use this on a VM without nested virtualization. Skip this section for
fixture-only tests. If `--bundle` already verified the signed ZIP, the
offline check is complete. Before testing a Windows installation in
step 3, run the appropriate PowerShell block below to set the release
paths and recheck the package.

In the portable test folder, the JSON field `checkout_match` reads
`not checked`. The disc has no source tree. The check verifies the signed
archive and native image identities. Before approving a release, maintainers
must repeat it with `--match-checkout` from the reviewed client checkout
on each architecture. See **Qualify an installer before distribution**
in that checkout's `DOCKER.md`.

**Disc with a release.** Before extraction, compare the SHA-256 of
`CKHOST.ZIP` against the value from the trusted machine that built the
disc. Only that independent check authenticates the public key on the
disc. On Windows use the following commands from the extracted folder.

```powershell
$checks = (Get-Location).Path
$key = '.\sealed-release\release.pub.pem'
$name = Get-Content -Raw -LiteralPath '.\sealed-release\artifact.name'
$kit = Join-Path '.\sealed-release' $name
py -3 -B scripts/check-desktop-kit.py $kit --release-key $key --verify-only
if ($LASTEXITCODE) { throw 'Check the signed package and host architecture.' }
```

On macOS or Linux, run

```sh
name=$(cat sealed-release/artifact.name)
python3 -B scripts/check-desktop-kit.py "./sealed-release/$name" \
  --release-key ./sealed-release/release.pub.pem --verify-only
```

Keep the JSON receipt. Proceed to step 2 if Docker CLI is available.

**Separate release.** Get the correct desktop ZIP for the host CPU, `SHA256SUMS` and
`SHA256SUMS.sig` from one release. Place them in a separate folder
`sealed-release` inside this checks folder. Preserve the original filenames.
Confirm the intended version, filename and Ed25519 public key independently
with the operator. Save that public key at `$HOME\compute-pool-release.pub.pem`.
Never use a key supplied solely by the download.

```powershell
$checks = (Get-Location).Path
$key = Join-Path $HOME 'compute-pool-release.pub.pem'
$name = Read-Host 'Exact signed desktop ZIP filename'
$kit = Join-Path '.\sealed-release' $name
py -3 -B scripts/check-desktop-kit.py $kit --release-key $key --verify-only
if ($LASTEXITCODE) { throw 'Check the host architecture, release files and trusted key.' }
```

On macOS or Linux, use the same folder layout.

```sh
printf 'Exact signed desktop ZIP filename? '
IFS= read -r name
python3 -B scripts/check-desktop-kit.py "./sealed-release/$name" \
  --release-key "$HOME/compute-pool-release.pub.pem" --verify-only
```

To pin a particular build, put its independently trusted lowercase SHA-256
immediately after the ZIP path. A different signed build will fail the pin.
Keep the JSON receipt with the host test result. It identifies the ZIP,
native image, Docker configuration and OCI manifest. The check validates
the platform, image tag, layers, fixed command and user in temporary storage.
It never starts the launcher, runs the workload or needs a Docker socket.
A universal ZIP needs a separate check on each supported architecture.

## 2. Check Docker without running containers

Install the Docker CLI and Compose plugin. The engine may stay off.
This also repeats the host tests and uses an inert local listener.

```powershell
py -3 -B scripts/check-desktop-host.py --docker-cli
if ($LASTEXITCODE) { throw 'Check Docker CLI, Compose and the failed host test.' }
```

## 3. Test a signed installation

Use a fresh, disposable local Linux-container engine. For Windows with
WSL 2, check `wsl --status` and `wsl --version` before starting Docker
Desktop. Keep port 8787 free. Do not stop an unrelated service to free it.

```powershell
py -3 -B scripts/check-desktop-kit.py --preflight
if ($LASTEXITCODE) { throw 'Resolve the engine or port check before continuing.' }
```

In the same Windows PowerShell session, reuse the verified release from step 1.

```powershell
try {
  $env:COMPUTE_POOL_DISPOSABLE = 'yes'
  py -3 -B scripts/check-desktop-kit.py $kit --release-key $key --require-cold-image
  if ($LASTEXITCODE) { throw 'Review the desktop installation failure.' }
} finally {
  Remove-Item Env:COMPUTE_POOL_DISPOSABLE
}
```

The checker authenticates the manifest and extracts the verified bytes
before contacting Docker. It creates a temporary project, checks that
old credentials expire and removes its test volumes. The image stays
in Docker. Save the printed desktop ZIP digest with the OS and engine
versions. An image already present prevents a cold import test. Use a
fresh test engine for the next cold run.

On macOS or Linux, from the checks folder with the same files, run

```sh
set -eu
python3 -B scripts/check-desktop-kit.py --preflight
key="$HOME/compute-pool-release.pub.pem"
# For a trusted disc with a release, use key=./sealed-release/release.pub.pem
printf 'Exact signed desktop ZIP filename? '
IFS= read -r name
COMPUTE_POOL_DISPOSABLE=yes python3 -B scripts/check-desktop-kit.py \
  "./sealed-release/$name" --release-key "$key" \
  --require-cold-image
```

To test an upgrade, add `--previous-kit` with the path to a different
signed ZIP in its own release folder. Both releases use the same public
key by default. After rotation, add `--previous-release-key` with the
independently verified earlier public key. Only use releases you still trust.

To exercise the packaged `start.ps1` with real Docker on macOS or Linux,
install PowerShell 7 (`pwsh`) and repeat the signed check on a fresh
test engine with `--powershell`. This covers the script's start, stop,
remove and reinstall actions over a Unix socket. Windows still needs its
own run to check the `.cmd` launcher, named pipe and account protection.

## 4. Pair the installed desktop on Windows

The installer test removed its temporary desktop. Continue in the same
PowerShell window. Use a fresh private folder on a local drive. If you
already have an installation, use a separate test machine.

```powershell
$stage = Join-Path $HOME 'CoreKarma'
py -3 -B scripts/release-manifest.py verify $key .\sealed-release $name --extract-desktop $stage
if ($LASTEXITCODE) { throw 'Release verification failed.' }
Set-Location -LiteralPath $stage
```

Open the installed `DOCKER.md` and follow **Transfer files directly on
your LAN** before launch. Set the private peer addresses in this shell
and restrict the peer UDP port to the test provider. Use **Launch and pair**
to unlock the loopback dashboard, pin the test pool and authorize the
provider's verified peer key. Keep the desktop running.

In the test pool's **Settings**, generate separate **Monitor jobs and usage**
and **Submit and manage jobs** tokens. Enter each only at its hidden prompt.
Use a fixed local drive outside synced folders. Save the verified public
pool CA at `$HOME\ca.pem`. Keep the same user, Docker context and peer
settings throughout.

```powershell
py -3 -B .\desktop-mcp.py --save-token "$HOME\monitor.token"
if ($LASTEXITCODE) { throw 'Monitor token was not saved.' }
py -3 -B .\desktop-mcp.py --save-token "$HOME\jobs.token"
if ($LASTEXITCODE) { throw 'Jobs token was not saved.' }
Set-Location -LiteralPath $checks
$env:POOL_URL = Read-Host 'Paired private HTTPS origin'
$env:POOL_CA = "$HOME\ca.pem"
$env:POOL_TOKEN_FILE = "$HOME\monitor.token"
try {
  $env:COMPUTE_POOL_DISPOSABLE = 'yes'
  py -3 -B scripts/check-docker-mcp.py --kit $stage `
    --jobs-token-file "$HOME\jobs.token"
  if ($LASTEXITCODE) { throw 'Check the pairing, kit version and token scopes.' }
} finally {
  Remove-Item Env:COMPUTE_POOL_DISPOSABLE
}
```

This registers a synthetic input and checks access. It submits no job.
Keep both test credentials for step 5 or revoke them now if stopping here.

## 5. Run ten CPU jobs and recover results

This optional check requires the **combined** checks ZIP. The packager
adds `--with-server ../server` to the ZIP or ISO build command. Look for
`scripts/check-cpu-mcp.py` and `examples/cpu.json` in the extracted folder.
You do not need a source checkout on the test machine.

Use a private local checks folder on a drive with hard link support
such as NTFS, APFS or ext4. Keep it outside cloud-synced folders.
Use a disposable private Linux pool. The paired user must own an approved
provider in pool `demo` that accepts owner-funded `line-stats/1` with
`runsc-cpu-v1`. Allow one CPU, 256 MiB RAM, 8 MiB scratch, 180 seconds
and 2,048 output bytes per job. Check that the desktop and provider can
reach each other's private peer addresses. Keep both running.

The checker registers ten tiny, different texts. It sends ten independent
jobs with zero rates and a zero cap. Capacity determines how many can run
at once. Each job can wait up to 540 seconds for a start. A single provider
can complete them sequentially. Use a fresh receipt name for **new** work.

### Windows PowerShell

Continue in the checks folder after step 4. The first command tests
the checker offline. The second block starts real work.

```powershell
py -3 -B scripts/test-cpu-mcp.py
if ($LASTEXITCODE) { throw 'Review the CPU checker failure.' }
```

```powershell
$params = @('scripts/check-cpu-mcp.py', '--owner-only',
    '--desktop-launcher', (Join-Path $stage 'desktop-mcp.py'),
    '--monitor-token-file', "$HOME\monitor.token",
    '--job', 'examples/cpu.json', '--jobs', '10', '--receipt', 'pickup.json')
$env:POOL_TOKEN_FILE = "$HOME\jobs.token"
$env:COMPUTE_POOL_DISPOSABLE = 'yes'
try {
    py -3 -B @params
    if ($LASTEXITCODE) { throw 'Inspect the original requests before retrying.' }
} finally {
    Remove-Item Env:COMPUTE_POOL_DISPOSABLE
    $env:POOL_TOKEN_FILE = "$HOME\monitor.token"
}
```

### macOS or Linux

Start and pair the signed desktop following its installed `DOCKER.md`.
Use the same shell, private peer settings and Compose project. Set
`POOL_URL` to the paired HTTPS origin, `POOL_CA` to the absolute CA path
and `DESKTOP` to the installed folder. Save separate Jobs and Monitor
tokens in owner-only files at the paths below. From the checks folder run

```sh
python3 -B scripts/test-cpu-mcp.py &&
COMPUTE_POOL_DISPOSABLE=yes POOL_TOKEN_FILE="$HOME/jobs.token" \
  python3 -B scripts/check-cpu-mcp.py --owner-only \
  --desktop-launcher "${DESKTOP:?Set DESKTOP}/desktop-mcp.py" \
  --monitor-token-file "$HOME/monitor.token" \
  --job examples/cpu.json --jobs 10 --receipt pickup.json
```

### Read the result or recover from interruption

Watch **Jobs** and the terminal counts. Check `pickup.json` for
`admitted` and `verified_outputs` both equal to 10, `total_cpu_us` above
zero and `total_charge_base_units` equal to zero. The receipt contains
attempt IDs, hashes and usage. Output bytes remain on the desktop.
For each job, look under `outputs` and then `settlement`. The example
requests `cpu_millis` of 1,000 (one logical CPU). Divide `cpu_us` by
1,000,000 for aggregate CPU-seconds. Divide `elapsed_us` by 1,000,000
for seconds between the coordinator recording the start and the result
becoming available. This excludes queue time and download time.

Open **Jobs**, select a completed task and inspect the saved result.
Each text has two lines. The first has three words and the last has twelve.

If a token expires during the check, generate another for the same account
and scope. From the installed kit folder use the original save command with
`--replace-token` in place of `--save-token`. Reconnect and check access.

If only `pickup.json.requests.json` exists, keep it and the original peer
volume. Rerun the same block with `py -3 -B @params --resume` on Windows
or append `--resume` to the Python pickup command on macOS or Linux.
This looks up the original request IDs without submitting jobs. It reopens
accepted results locally and collects outstanding results. If any request
is unconfirmed, rejected or withdrawn, check it in **Jobs** or with
`pool_submission_status` before deciding what to do. The checker does
not replace missing requests. A fresh receipt name starts a new batch.
Keep receipts private and revoke both test tokens when finished.
