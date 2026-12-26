# CPU, GPU, and MCP tests

Run the CPU suite in a disposable Linux VM with at least two vCPUs. It uses a private PostgreSQL
database, fixture accounts, and the existing pinned gVisor CPU runtime. From
the server checkout, with the client checkout next to it, run:

```sh
sudo env COMPUTE_POOL_DISPOSABLE=yes \
  POOL_DEMO_CPU_MCP=yes sh scripts/demo-linux.sh
```

The demo verifies the CPU isolation profile, then measures real idle and
parallel CPU activity using cgroup v2. The live MCP suite registers ten
different inputs, submits ten independent jobs, reconnects and replays the
request IDs, tracks task progress, and checks the peer-delivered output bytes
and the signed execution records. This demo uses owner-funded jobs and writes
`cpu-mcp-receipt.json` in the demo working directory. The historical paid CPU
fixture covers charges and rounding carry. [Paid CPU evidence](verification.md#paid-cpu-settlement-across-jobs)

From an already running **disposable** demo, keep `compute-cli peer-serve`
running and use the demo's consumer environment and job definition:

```sh
COMPUTE_POOL_DISPOSABLE=yes python3 /path/to/server/scripts/check-cpu-mcp.py \
  --job job.json --receipt cpu-mcp-receipt.json
```

A new run uses fresh submission IDs and a new receipt path.
It exercises MCP stdio against the real coordinator and peers.
It checks metadata-only pickup by default and verifies the bytes returned
when inline content is explicitly enabled. Supply `--other-token-file` with
a consumer credential from a fresh account in the disposable pool to verify
that account cannot read or cancel the original jobs, see their attempt
evidence, or open their accepted outputs.
For the lightweight permission and framing checks, build the client and run
`python3 scripts/check-mcp-scopes.py` from the client checkout.

### Check a small CPU allocation

In the running disposable demo, use the same consumer environment and
working directory as above. Keep the peer running. For each limit, this
creates one owner-funded job and refuses to overwrite the test definition.

```sh
(
  set -eu
  umask 077
  for limit in 1 9; do
    python3 - "$limit" <<'PY'
import json, pathlib, sys
limit = int(sys.argv[1])
job = json.loads(pathlib.Path("job.json").read_text())
job["resources"]["cpu_millis"] = limit
job["timeout_s"] = 240
with open(f"cpu-{limit}m.json", "x") as stream:
    json.dump(job, stream)
PY
    COMPUTE_POOL_DISPOSABLE=yes python3 /path/to/server/scripts/check-cpu-mcp.py \
      --owner-only --jobs 1 --timeout 450 --job "cpu-${limit}m.json" \
      --receipt "pickup-${limit}m.json"
  done
)
```

Open each receipt under `outputs` → the job ID → `settlement`. Check
`cpu_millis` against the request. The checker compares the dispatch with
the submitted input, workload version, limits, pool, isolation and tariff.
It checks the destination against the attempt and compares the trace
allocation with the dispatch. This checks consistency. Use the
[signed trace procedure](verification-and-tracing.md) to check signatures.

Divide `cpu_us` by one million for aggregate CPU-seconds. The separate
`elapsed_us` field measures time from the coordinator recording execution
start until the result becomes available. A 1-millicore sandbox gets
1 millisecond of CPU time each second. Even a tiny job can take a minute.
Allow time for sandbox startup. If interrupted, use the matching job file,
timeout, receipt and `--resume` as described below.

### Recover an interrupted check

The checker matches every request ID to the original job before testing
replay on a new connection. If the account or pool changed, it stops
before replay. If newer jobs push a test job off the first page, the
checker reads that job directly and verifies the input and quote.

Choose a private local folder that supports hard links for receipts.
Before the first confirmed submission, the checker writes an exclusive
`<receipt>.requests.json` journal. It contains original request IDs and a
hash of their batch. Keep the journal until you have checked the final
receipt. Use the same machine, peer volume, pool, account, definition,
job count, timeout and receipt path after an interruption.

- **Journal only.** Repeat the original command with `--resume`. The monitor
  queries each ID with `pool_submission_status`. If every request was
  accepted, the jobs credential checks each job definition and input,
  reopens delivered files locally and collects remaining peer outputs.
  Collection can settle an existing charge. Recovery never submits jobs.
- **Missing or incomplete admission.** Inspect the original requests in
  the account's batch history and the jobs list. Resolve any unconfirmed
  requests before authorizing more work. A new receipt name starts a new
  batch, even when the inputs match.
- **Final receipt present.** Compare `admitted` with `verified_outputs`.
  Check `total_cpu_us` and `total_charge_base_units` against usage. On a
  recovered run, `recovered_by_request_id` is true and
  `replay_preserved_job_ids` is null. Run a separate uninterrupted test
  for replay evidence.

### Verify the installed Docker MCP connection

To test on a machine without either checkout, package the combined
checks ZIP from the reviewed server and client source. From the server root run

```sh
python3 -B ../client/scripts/check-desktop-host.py --pack CKHOST.ZIP --with-server .
```

Verify the printed SHA-256 through a trusted channel before extracting.
Use step 5 of the included `README.md` on the test machine. It contains
Windows, macOS and Linux commands. Packaging and offline tests submit
nothing. The signed desktop installer and Linux provider come separately.

On a disposable Linux test pool, pair the running desktop with a consumer account. Enroll a CPU provider owned by that account, approve its capacity and the `line-stats/1` workload, and configure the direct peer addresses. The example uses the `demo` pool, the `runsc-cpu-v1` profile, and owner funding with a zero spending cap.

In the server console under **Connect a client or MCP host**, generate one **Submit and manage jobs** token and a separate **Monitor jobs and usage** token for the same account. Save each to a separate owner-only file. From the server checkout, set `POOL_URL` to the paired coordinator’s HTTPS address and use the CA and token paths on the machine running the check. For a custom Compose project, export the same `COMPOSE_PROJECT_NAME` used at startup.

```sh
export POOL_CA=/absolute/path/to/ca.pem
export POOL_TOKEN_FILE=/absolute/path/to/jobs.token
COMPUTE_POOL_DISPOSABLE=yes python3 scripts/check-cpu-mcp.py \
  --desktop-launcher ../client/desktop-mcp.py \
  --monitor-token-file /absolute/path/to/monitor.token \
  --job ../client/examples/cpu.json --owner-only --jobs 1 --receipt pickup.json
```

For an extracted kit, point `--desktop-launcher` at its own `desktop-mcp.py`. The checker registers a fresh input per job, reconnects and replays submission, follows the actual attempts, retrieves the peer-delivered bytes, checks the answer, and verifies the CPU usage and acceptance records. It writes a receipt only after the checks pass. Use a fresh receipt filename for each run. Set `--jobs 10` to exercise the batch.

#### Windows PowerShell

Run these steps on the Windows desktop using Python 3.13 or later. Use
the same account and Compose settings you used to pair it. The coordinator
and CPU provider stay on Linux. Keep the two checkouts side by side and
start in the server checkout. Run the subprocess tests before connecting.

```powershell
py -3 -B scripts/test-cpu-mcp.py -v
```

These tests use a local test process. They can run without Docker.
For the live test, choose a disposable pool, verify the signed desktop
kit and start it in Linux container mode. Put its public pool CA in
`$HOME\ca.pem`. Point `$bridge` at the installed script. Use the same
PowerShell window so the private peer settings stay in effect.
Choose distinct absolute paths on a fixed
local drive, outside cloud folders and junctions. The checker passes
credential paths directly to the installed bridge for validation.

```powershell
$bridge = "$HOME\CoreKarma\desktop-mcp.py"
$env:POOL_URL = Read-Host 'Paired private HTTPS origin'
$env:POOL_CA = "$HOME\ca.pem"
$env:POOL_TOKEN_FILE = "$HOME\jobs.token"
$monitor = "$HOME\monitor.token"
```

If you saved both tokens during the client pairing test, skip this block.
Otherwise enter each new token at its hidden prompt.

```powershell
py -3 -B $bridge --save-token $env:POOL_TOKEN_FILE
if ($LASTEXITCODE) { throw 'Job token was not saved' }
py -3 -B $bridge --save-token $monitor
if ($LASTEXITCODE) { throw 'Monitor token was not saved' }
```

The next block submits ten jobs. Confirm the test pool and spending
limits before running it.

```powershell
$env:COMPUTE_POOL_DISPOSABLE = 'yes'
try {
    py -3 -B scripts/check-cpu-mcp.py --desktop-launcher $bridge `
      --monitor-token-file $monitor --job ..\client\examples\cpu.json `
      --owner-only --jobs 10 --receipt pickup-windows.json
    if ($LASTEXITCODE) { throw 'Check the job list before retrying' }
} finally {
    Remove-Item Env:COMPUTE_POOL_DISPOSABLE
}
```

Check that the receipt reports ten admitted jobs, ten verified outputs,
stable IDs after replay and denied writes for the monitor. For an interruption,
[recover the original requests](#recover-an-interrupted-check). Revoke both test tokens in the console after
the test. Windows installation and live peer pickup still need verification.

### Exercise the packaged desktop client

On a disposable Linux Docker engine, run the same batch through a consumer container with its own peer directory, mounted CA and scoped test token. Its `POOL_URL`, `POOL_CA`, `POOL_PEER_DIR` and `POOL_TOKEN_FILE` must be available to `compute-cli` inside the container. Keep `compute-cli peer-serve` running for the participating consumer and trust the enrolled test provider's peer key. The provider and consumer need exact, reachable addresses on the private network. The browser's interactive sign-in keeps its token in memory and does not supply a token to separately launched MCP processes.

```sh
COMPUTE_POOL_DISPOSABLE=yes python3 scripts/check-cpu-mcp.py \
  --container fixture-desktop --other-container fixture-observer \
  --job job.json --receipt packaged-cpu-receipt.json
```

Use a separate disposable account, token and state directory for the observer. The check opens stdio sessions through the local Docker socket. It verifies result access after reconnecting and checks that the observer cannot access the first account's work. Set `DOCKER_HOST` to the local engine's Unix socket if it differs from `/var/run/docker.sock`.

## GPU checks

Run the GPU arithmetic smoke test described in
the client repository’s `workloads/gpu/README.md`. It reports
the exact GPU UUID, CUDA and driver versions, and checked outputs from real
CUDA kernels. Separately, from the client checkout run:

```sh
cargo test --locked -p compute-client --test meter_properties
```

The metering test feeds known busy, idle, and missing intervals into billing
arithmetic. Missing intervals stay uncovered and unbilled. Allocated time is
recorded separately.

The coordinator's PostgreSQL regression checks that a node advertising an
unqualified NVIDIA profile cannot claim work or create an attempt. The same
enrolled node can claim CPU work when it reports the qualified CPU profile:

```sh
cargo test --locked -p compute-server --lib \
  qualification::unqualified_gpu_inventory_cannot_claim_even_a_cpu_job -- --exact --ignored
```

Set `DATABASE_URL` to a disposable PostgreSQL database for this regression.

### Run the private owner-only GPU test

The code is experimental. The PostgreSQL test below uses synthetic evidence.
It checks competing claims, disabled profiles, approval, wrong receipts,
replay, and zero-cost owner settlement. It also signs synthetic CUDA
memory failures, checks that a forged or conflicting report is rejected,
then exercises different same-size and larger cards in order. The third
failure must end the task with zero charge.

The synthetic test does not demonstrate CUDA execution or memory pressure.
A live overflow test needs a separately reviewed, bounded workload on a
disposable host. Do not fill GPU memory on a shared machine or change the
production template to force an error.

```sh
cargo test --locked -p compute-server --lib \
  qualification::unqualified_dispatch_profile_denies_work_but_preserves_quotes -- --exact --ignored
```

The PostgreSQL test supplies synthetic free-memory reports at 8 GiB and
12 GiB for a 10 GiB request. It also verifies that a forged deferral is
rejected, repeating a signed deferral is idempotent, and a prelaunch
deferral leaves all three authorized CUDA attempts available. The live
hardware procedure below verifies actual GPU execution and result delivery.

For the live test, use a disposable private pool with the native
GNU/Linux x86-64 supervisor. To keep the desktop running, qualify the
selected GPU locally with `--shared` in NVIDIA Default mode. Compute Pool
runs one of its own attempts per physical GPU and waits for at least 90%
of the job's requested VRAM to be free. For a 10 GiB job the threshold is
9 GiB. If free memory drops below the threshold after dispatch, the supervisor
records a signed deferral after confirming cleanup. The task keeps its
existing start deadline and retry allowance, and the server releases any
spend reservation for that attempt. Activity remains unknown and jobs are
owner-only. Default qualification targets the L4.
The client also accepts an explicit `--experimental-rtx` qualification attempt
for an RTX 4070 Ti or 5070 Ti. The single-card RTX 4070 Ti vector test
passed in NVIDIA Default mode on Ubuntu with runsc release-20261123.2 and
driver 595.112.07. It verified signed dispatch and encrypted peer pickup
for an owner-funded 10 GiB request. The RTX 5070 Ti and concurrent two-card
execution await live verification. Keep the coordinator
allowlist empty if any prerequisite fails. Complete the client repository's
`workloads/gpu/README.md` qualification first. Keep the default CPU control
checks. Publish the reviewed final image as `vector-add/1`, with 1000
millicores, 4096 MiB RAM, 256 MiB scratch, one GPU, 180 seconds and at least
2048 output bytes. The local policy must allow this template, the same
digest, `runsc-nvidia-v1`, the selected GPU UUID, owner account, pool and
zero owner rates. Approve the enrolled node and its fresh capacity report.

Add `--owner-gpu "$NODE_UUID=$GPU_UUID"` to the coordinator's existing
`serve` command, or set `POOL_OWNER_GPUS` to the same pair. Omit both to
disable GPU dispatch. Each UUID can belong to one node. Each GPU can run one
task at a time. Only the owner's jobs qualify. Use version 1 of
`cpu+gpu-active-v1`, zero rates and at most two retries.

Start the consumer peer and trust the provider key as in the private CPU
test. Use the same customer for both machines. Set `POOL_URL`, `POOL_CA`,
`POOL_TOKEN_FILE`, `POOL_PEER_DIR` and `POOL_ALLOWED_PRIVATE_PEERS`. Limit
the test pool to the device under review. From the server checkout run

```sh
umask 077
export POOL_NETWORK_SCOPE=private-lan POOL_PUBLIC_PEERS=deny
COMPUTE_POOL_DISPOSABLE=yes python3 -I -B scripts/check-gpu-mcp.py \
  --pool demo --gpu "$GPU_UUID" --vram-mib 10240 \
  --receipt "$PRIVATE_DIR/vector-receipt.json"
```

The checker registers offsets, submits once, reconnects, downloads the result
and compares the sum and attempt evidence. It reads coordinator records and
does not independently authenticate signatures. Use the CLI trace verifier
with trusted public keys for that check. After a lost response, repeat with
`--resume` and the same receipt path. It only recovers confirmed jobs.
Divide estimated activity in percent-microseconds by 100,000,000 for
estimated active seconds. Uncovered time stays unknown. For a card in NVIDIA
Default mode, expect a positive allocation duration, zero coverage, and an
unknown activity estimate. No GPU charge or earning is created. Keep receipts
private.

### Run the GPU check inside the disposable demo

For an existing disposable native demo preparation directory, add
`vector-image.log` containing the reviewed image reference with digest
and `vector-review.json` containing its signed catalog review. Complete the
boot-specific CUDA qualification for that digest before running the demo.
Use the existing private PostgreSQL database, CPU test image and publisher
key for this disposable pool.

```sh
sudo env COMPUTE_POOL_DISPOSABLE=yes POOL_DEMO_GPU_UUID="$GPU_UUID" \
  POOL_DEMO_GPU_VRAM_MIB=10240 \
  sh scripts/vm-demo.sh "$INIT_DIR"
```

The demo enrolls the provider, adds only that node and GPU UUID to the
owner-only allowlist, and submits, retrieves and checks the vector job with
the built-in MCP client. The Rust CLI independently verifies the signed
trace. Look for `vector-receipt.json`, `vector-trace.json` and
`vector-verification.json` in the private demo state. A run without
`POOL_DEMO_GPU_UUID` uses the CPU-only path.

Set `POOL_DEMO_GPU_JOBS=3` to submit a batch of three distinct vector jobs
to the same device. The checker verifies three accepted results and at
least five seconds between recorded allocations, accounting for timestamp
precision. The demo verifies each signed trace and writes numbered trace
and verification files. Add `POOL_DEMO_CPU_MCP=yes` for the ten-job CPU
batch and `POOL_DEMO_SCHEDULE=yes` for the Vancouver recurrence check.

The optimized native bundle passed the extended CPU run in a disposable
Ubuntu guest. The ten MCP jobs returned ten verified results and recorded
4,307,493 aggregate CPU microseconds with zero owner charge. Submission
replay preserved job IDs, a read-only token could not submit, and the
Vancouver schedule was paused after creating an occurrence whose result
was independently collected and accepted.

A separate Ubuntu guest run verified a 4,500,000-byte synthetic input
through the encrypted peer result and signed acceptance. The line-statistics
result reported 500,000 lines and 1,000,000 words with 6,172,581 measured
CPU microseconds. The fresh second account could not read or cancel the
first account's jobs or read their traces or output. The Linux client also
passed the separate QUIC integration test for resuming saved result chunks
after a disconnect.

The test waits for both peers' transfer evidence before independently
verifying signatures. For a shared GPU, the signed receipt must show positive
allocation time and zero coverage for attributable activity.

Before enrolling the provider or starting the coordinator, the demo compares
the staged review against the exact GPU smoke job. It checks the workload
version, image, resource limits, timeout, and output limit. The coordinator
verifies the review's signature during publication.

### Check two GPUs on one provider

For two cards, complete the client's per-device qualification for both
UUIDs. Use the same reviewed vector image on both. Set the provider's
GPU limit and concurrency to 2 with at least 2000 millicores, 8192 MiB
of RAM and 512 MiB of scratch. Approve both devices and start the
coordinator with the following environment in place of the single pair.

```sh
export POOL_OWNER_GPUS="$NODE_UUID=$GPU_UUID,$NODE_UUID=$SECOND_GPU_UUID"
```

To use the app directly inside the disposable native fixture, set
`POOL_DEMO_GPU_UUID`, `POOL_DEMO_SECOND_GPU_UUID`, and
`POOL_DEMO_APP_ONLY=yes` when starting `vm-demo.sh`. This starts the
coordinator and provider without submitting jobs. Pair a regular consumer
peer, register inputs with `compute-cli put`, and submit through
`compute-cli submit-batch` or the client's batch screen. Include distinct
input hashes for two GPU jobs and an optional CPU control. The coordinator
assigns the devices. Use each job's attempt trace to verify placement.

The app-only setup was verified with a real CPU job in an Ubuntu guest.
The consumer registered the input, submitted a batch through the standard
CLI, fetched the encrypted output from the provider, and confirmed acceptance.

In a test pool containing just that provider and the two cards, reuse the
private consumer setup above and run

```sh
umask 077
COMPUTE_POOL_DISPOSABLE=yes python3 -I -B scripts/check-gpu-mcp.py \
  --pool demo --gpu "$GPU_UUID" --second-gpu "$SECOND_GPU_UUID" \
  --receipt "$PRIVATE_DIR/two-gpus.json"
```

The checker submits two different vector jobs in one batch, reconnects,
verifies both decrypted sums, checks for zero charges and compares the
device and node identities. The UUID arguments are expectations. They
cannot override scheduler placement. A successful pair requires distinct
attempts on the same node and overlapping reported allocation intervals,
allowing for millisecond start timestamps. This measures reservation
overlap only. It cannot prove simultaneous kernel activity or host honesty.
If the jobs ran sequentially the checker reports unverified overlap.
Use `--resume` with the same arguments to inspect an interrupted run
without submitting more work.
