# GPU qualification candidates

Build these candidates for a private, disposable Linux provider. The
native owner-only profile defaults to dedicated NVIDIA L4. RTX checks
are experimental. The vector diagnostic requires a CUDA GPU. A private
Ubuntu run verified the encrypted vector path on one RTX 4070 Ti in
Default mode with runsc release-20261123.2 and driver 595.112.07.
It verified coordinator dispatch, CUDA output and encrypted peer pickup.
The RTX 5070 Ti and embeddings await separate end-to-end verification.

Each runner checks the non-root user, read-only root, device nodes,
common runtime sockets and visible network interfaces before using CUDA.
It requires one visible CUDA device and checks its assigned UUID.
The supervisor verifies that the container stopped before signing a typed
CUDA out-of-memory failure. A host administrator can still alter the
workload.

Owner jobs cost zero. The default examples request no retries. Set
`retries` to 1 or 2 to allow a different GPU of the same memory size first,
then a larger GPU after a second overflow. If you have just one 12 GiB
card and one 16 GiB card, neither has a same-size spare. A memory retry
will expire unless another matching device becomes eligible before the
start deadline. Reduce the input or submit a new job after reviewing the
available cards.

- The vector diagnostic adds two integer vectors on the assigned CUDA
  device. Its Rust entrypoint checks the exact sum and encrypts the result.
  The input is a JSON array of two signed offsets. The image contains
  kernels for compute capabilities 8.9 and 12.0.
- The inference job uses a fixed BERT implementation, tokenizer and
  safetensors weights to compute normalized sentence embeddings. Review
  the files against revision `1110a243fdf4706b3f48f1d95db1a4f5529b4d41`
  and verify hashes, tensor names and shapes, tokenizer and outputs before
  catalog admission. The model is published under Apache-2.0.
  [Model card](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2)
- The inference base is pinned to
  `pytorch/pytorch@sha256:7b324d212a4450795b49edba9949b7cdc72429148a64e974334bfe5774d51385`
  (PyTorch 2.9.1 with CUDA 12.8).
- The Rust entrypoints read at most 32 KiB from stdin, invoke a fixed
  CUDA runner, validate the result and encrypt it for
  `POOL_RESULT_RECIPIENT`. Keep the Rust entrypoint so only ciphertext
  leaves the workload.
- Qualification requires an immutable reviewed workload image, runsc
  support for the installed driver, compute-only CDI for the assigned
  UUID, and verified outputs. Shared GPU qualification alone permits owner jobs and
  leaves activity unknown. Active-time billing requires separate busy,
  idle and missing-telemetry evidence.
  [gVisor GPU support](https://gvisor.dev/docs/user_guide/gpu/) ·
  [NVIDIA utilization semantics](https://docs.nvidia.com/deploy/nvml-api/latest/api/structnvmlUtilization__t.html)

## Verified result credits

After hardware qualification, a provider can opt in to `vector-add/1`
with `paid_gpu_results: true` in the local policy. Keep the explicit image,
UUID, tenant and pool allowlists. Include `contribution` in assets only if
you accept the fixed fee. Global and contribution CPU and GPU rate floors
must permit zero. The server needs the approved node and UUID in
`POOL_OWNER_GPUS`, `POOL_ENABLE_CONTRIBUTION_CREDITS=true` and
`POOL_ENABLE_GPU_RESULTS=true`. Both accounts need private pool membership.

Use the [two-task example](../../examples/gpu-credit.json) with the original
[vector 0](../../examples/vector-0.json) and [vector 1](../../examples/vector-1.json)
inputs. Change the pool to match your installation. One accepted result earns
0.5 credits, both earn one. Failed tasks earn nothing. Unknown GPU activity
remains unbilled. The client verifies the returned sum before acceptance.
A correct answer cannot prove which hardware produced it.

## Upgrade a managed Ubuntu client

This path is for an enrolled private machine with a **previously qualified**
shared NVIDIA device, an installed CUDA image and an owner-only CPU policy.
It does not install a driver, change compute mode or create qualification
evidence. Use the setup and qualification sections below for a new host.

1. Run `compute-agent gpu-inventory` or use `pool_machine_hardware`. Read
   `devices` for healthy cards and `unavailable_indices` for driver errors.
   Select a physical UUID. An index alone never grants access.
2. The operator authorizes the node and GPU pair with
   `compute-server serve --owner-gpu NODE_UUID=GPU_UUID` or the equivalent
   `POOL_OWNER_GPUS` setting. Publish the reviewed vector workload. A quote
   checks the server profile only. It cannot confirm local readiness.
3. Review the [machine-specific client upgrade](../../CONTRIBUTING.md#build-a-combined-ubuntu-package).
   Finish existing work and verify the package digest through a trusted channel.
   Install that package with Ubuntu's package manager.
4. Check **Running Here** or `pool_machine_status`. Verify the selected UUID,
   limits, owner, workload, hours and runtime. GPU activation pauses new work.
   Resume after review, then approve the new signed capacity report on the server.
5. From the requesting client, register `examples/vector-0.json`. Use one
   matching task from [the GPU example](../../examples/gpu-owner.json).
   Match the private pool, template timeout and budget to the signed profile.
   Submit through the client, collect the result and verify the trace.

If the package reports a failed activation, the package version alone does
not mean GPU sharing is ready. Check the old policy, current boot, pinned
image, driver, thermal state and CDI UUID. Leave an unavailable device out
of the offer. A changed boot needs a new qualification. This profile never
uses the paid GPU activity tariff.

## Install GPU prerequisites on Ubuntu

Use a dedicated Ubuntu x86-64 provider or a disposable Linux VM with a
physical GPU assigned to it. Install these packages as an administrator.
The NVIDIA host driver must already work. Leave the card in Default
compute mode.

Use the operator's verified package bundle for your Ubuntu version. The
following command matches the Ubuntu 26.04.1 rehearsal bundle. Set
`POOL_GPU_KIT` to its absolute path. The bundle contains `packages/`, the
reviewed gVisor archive as `gvisor.tar.bz2`, and a SHA-256 manifest for the
DEBs. Check the manifest against the operator's authenticated release
record before using it.

```sh
(
  set -eu
  cd "${POOL_GPU_KIT:?Set POOL_GPU_KIT to the verified bundle directory}"
  (cd packages && sha256sum -c SHA256SUMS)
  printf '%s  %s\n' \
    bd0c27a0ad9489d5df82bce740512311db01755e2bc5be66564bbdf8febddf8eec46881a1d02fc79f7b2d167b6a320dc7596259df4d20f2e8dcf36db2273e967 \
    gvisor.tar.bz2 | sha512sum -c -
  runtime=$(mktemp -d)
  python3 -m tarfile --filter=data -e gvisor.tar.bz2 "$runtime"
  sudo apt-get install \
    ./packages/containerd_2.2.2-0ubuntu1.2_amd64.deb \
    ./packages/runc_1.4.0-0ubuntu1_amd64.deb \
    ./packages/docker.io_29.1.3-0ubuntu4.1_amd64.deb \
    ./packages/libnvidia-container1_1.20.3-1_amd64.deb \
    ./packages/libnvidia-container-tools_1.20.3-1_amd64.deb \
    ./packages/nvidia-container-toolkit-base_1.20.3-1_amd64.deb \
    ./packages/nvidia-container-toolkit_1.20.3-1_amd64.deb \
    ./packages/age_1.2.1-1build1_amd64.deb
  sudo install -m 0755 "$runtime/runsc" /usr/local/bin/compute-pool-runsc
  sudo install -d -m 0755 /usr/local/bin/gvisor-bin
  sudo install -m 0755 "$runtime"/gvisor-bin/* /usr/local/bin/gvisor-bin/
)
```

Verify the installed tools and compare the driver version to the pinned
runtime's supported list.

```sh
docker --version
nvidia-ctk --version
/usr/local/bin/compute-pool-runsc --version
nvidia-smi --query-gpu=index,name,driver_version,compute_mode --format=csv
/usr/local/bin/compute-pool-runsc nvproxy list-supported-drivers
```

Package installation leaves GPU dispatch disabled. Keep the network agent
outside the Docker group. Have an administrator review the [runtime configuration
and sandbox checks](#qualify-the-encrypted-gpu-path) and restart only an idle,
dedicated engine after validating the configuration with
`sudo dockerd --validate --config-file /etc/docker/daemon.json`.

## Check a GPU before building

On the Linux provider, list physical UUIDs with `nvidia-smi -L` and set
`GPU_UUID` to one full `GPU-...` value. From the client checkout run

```sh
python3 -I -B scripts/qualify-nvidia.py --check-device-only \
  --gpu "$GPU_UUID" --experimental-rtx
```

Omit `--experimental-rtx` for the L4. Add `--shared` to check a GPU used
by a desktop or other local applications. This reads NVIDIA status without
starting work, writing an approval, or requiring a Docker socket. A
passing device check still requires encrypted workload qualification.

After installing the pinned runsc binary, use `--check-runtime-only` in place
of `--check-device-only` to check that runsc lists this host's exact NVIDIA
driver. Either check can run as the provider user without Docker access.

### Queue jobs on a shared GPU

Use `--shared` in both the device check and the workload qualification
command below. This is a local, per-GPU opt-in recorded in the
boot-specific qualification. NVIDIA must be in Default compute mode.

```sh
python3 -I -B scripts/qualify-nvidia.py --check-device-only \
  --gpu "$GPU_UUID" --shared --experimental-rtx
```

Set `gpu_vram_mib` on each GPU job. A 10 GiB job sets `gpu_vram_mib` to
10240 and can start at 9216 MiB free or above. Earlier jobs that omit the
field use a 4096 MiB requirement. The coordinator uses the provider's
reported free VRAM to choose an eligible GPU or waits until the job's start
deadline. The provider checks the 90% threshold again before launch. If free
memory drops below it, the supervisor confirms cleanup and the task returns
to the queue within its existing deadline with its retry allowance intact.
Upgrade the coordinator before supervisors so it can accept the signed
deferral report during a rolling upgrade.

Compute Pool holds the same physical GPU lock for qualification and jobs,
runs one attempt per GPU, and applies the existing cooldown after cleanup.
Other local applications can keep using the card. The free-memory check
cannot reserve VRAM against them. CUDA allocation failures follow the
existing job retry policy. Shared runs record allocation time and mark
GPU activity unknown. Only the provider owner's jobs are eligible.

## Build the CUDA images

Use Ubuntu 26.04 x86-64 with GCC 15, Rust's musl target, cached Cargo
dependencies and BuildKit. The runtime uses the pinned linux/amd64
Distroless Debian 13 image. Verify the publisher's signature on the pinned
base and stage the verified manifest and blobs before a disconnected build.
[Distroless image signature instructions](https://github.com/GoogleContainerTools/distroless#how-do-i-verify-distroless-images)

```sh
cosign verify \
  --certificate-oidc-issuer https://accounts.google.com \
  --certificate-identity keyless@distroless.iam.gserviceaccount.com \
  gcr.io/distroless/base-debian13@sha256:b3ad66008b92865440cee1e6b792346619808497651ae660567e41b99a59514e
```

Verify the CUDA 12.8.1 archives using the published manifest before
extracting them. Set `PTXAS` to the extracted compiler and `CUDA_INCLUDE`
to the directory containing the extracted `cuda.h`. The build tools
stay outside the runtime image.
[NVIDIA CUDA redistribution manifest](https://developer.download.nvidia.com/compute/cuda/redist/redistrib_12.8.1.json)

```sh
sha256sum -c <<'SHA256'
9961b3484b6b71314063709a4f9529654f96782ad39e72bf1e00f070db8210d3  cuda_nvcc-linux-x86_64-12.8.93-archive.tar.xz
8d566b5fe745c46842dc16945cf36686227536decd2302c372be86da37faca68  cuda_cudart-linux-x86_64-12.8.90-archive.tar.xz
SHA256
```

Build from the client checkout with a separate context for the reviewed inputs.

```sh
set -eu
cargo build --locked --offline --release -p compute-workloads \
  --target x86_64-unknown-linux-musl --bin vector-add
stage=$(mktemp -d)
cp workloads/gpu/Dockerfile "$stage/"
cp target/x86_64-unknown-linux-musl/release/vector-add "$stage/"
"${PTXAS:?Set PTXAS}" -Werror -arch=sm_89 \
  workloads/gpu/vector-add.ptx -o "$stage/vector-sm89.cubin"
"$PTXAS" -Werror -arch=sm_120 \
  workloads/gpu/vector-add.ptx -o "$stage/vector-sm120.cubin"
gcc -std=gnu17 -O2 -Wall -Wextra -Werror -Wformat=2 \
  -fstack-protector-strong -D_FORTIFY_SOURCE=3 -fPIE -pie -Wl,-z,relro,-z,now \
  -isystem "${CUDA_INCLUDE:?Set CUDA_INCLUDE}" workloads/gpu/vector-cuda.c \
  -o "$stage/vector-cuda" -ldl
docker build --network=none --pull=false --target vector-add \
  -t corekarma-vector:qualification "$stage"
```

For the reviewed build, use the same recorded `SOURCE_DATE_EPOCH` and
isolated private registry for both builds. Export with BuildKit's
`type=image,push=true,unpack=false,rewrite-timestamp=true` and compare the
resulting linux/amd64 manifest digests. Keep provenance and the SBOM as
separate attestations for that digest.

```sh
SOURCE_DATE_EPOCH="${VECTOR_BUILD_EPOCH:?Set the recorded build epoch}" \
  docker buildx build --builder default --no-cache --network=none \
  --pull=false --platform=linux/amd64 --provenance=false --sbom=false \
  --target vector-add --output=type=image,push=true,unpack=false,rewrite-timestamp=true \
  --tag "${VECTOR_TAG:?Set a tag in the private registry}" "$stage"
```

Generate an SPDX 2.3 SBOM and scan the final immutable digest before
catalog review. The `compute-cli review` command checks the image signature,
SBOM and provenance attestations, and rejects high or critical findings.
For private images, use the documented [private registry review](../../docs/development.md#review-a-workload-image)
with a separately trusted local Cosign public key.
Retain the signed provenance and encrypted hardware qualification
evidence for that digest. Keep any CycloneDX copy as additional audit
evidence.

```sh
trivy image --scanners vuln --severity HIGH,CRITICAL --exit-code 1 "$VECTOR_IMAGE"
trivy image --format spdx-json --output vector.spdx.json "$VECTOR_IMAGE"
```

For embeddings, the reviewer must supply `MODEL_DIR` with the three files
below from the fixed revision and `REVIEW_DIR` with the independently
checked `model.sha256`, pinned `requirements.txt` and `wheels/`. Use standard
`sha256sum` records for the three basenames. Include the reviewed binary
wheels and hashes for Transformers, Tokenizers, safetensors and required
dependencies. No model or package download occurs inside the build steps.

```sh
cargo build --locked --offline --release -p compute-workloads \
  --target x86_64-unknown-linux-musl --bin embeddings
cp workloads/gpu/program.py "$stage/"
cp target/x86_64-unknown-linux-musl/release/embeddings "$stage/"
mkdir "$stage/model" "$stage/review"
for file in config.json tokenizer.json model.safetensors; do
  cp "$MODEL_DIR/$file" "$stage/model/"
done
cp "$REVIEW_DIR/model.sha256" "$REVIEW_DIR/requirements.txt" "$stage/review/"
cp -R "$REVIEW_DIR/wheels" "$stage/review/"
docker build --network=none --pull=false --target embeddings \
  -t corekarma-embeddings:qualification "$stage"
```

Use the final reviewed repository digest for each target. The local tag and
the upstream PyTorch digest cannot stand in for that identity. The two
targets expose `/work/vector-add ELEMENTS SEED` and
`/work/embeddings MAX_TOKENS` respectively. Allow 16 KiB for the encrypted
384-coordinate JSON output. Hash checks alone cannot prove the model's
origin or the host's honesty.

## Prepare a compute-only CDI inventory

On Ubuntu x86-64 with NVIDIA Container Toolkit 1.20.3, run as a normal
user from the client checkout. Use one full UUID per selected device.
Repeat `--gpu` for a second card. Keep the candidate private.

```sh
set -eu
umask 077
review=$(mktemp -d)
python3 -IB scripts/compute-cdi.py --gpu "$GPU_UUID" > "$review/nvidia.yaml"
nvidia-ctk cdi list --spec-dir "$review"
sha256sum "$review/nvidia.yaml"
```

The toolkit can include graphics devices even for one selected UUID.
This generator uses its inventory and the driver XML to match the card
minor number. It writes a JSON document (valid YAML) with individual
cards, NVIDIA control and UVM nodes, and five read-only driver libraries
at the wrapper's fixed search path. It omits aliases, hooks, graphics
nodes, extra groups and environment overrides. The library names target
the 595.112.07 Ubuntu layout. Other layouts may fail the checks.

Inspect each source and destination and verify the selected UUIDs against
the physical machine. Keep the reviewed digest separate from the installed
file. Install only the approved document as root-owned mode 0644 at
`/etc/compute-pool/cdi/nvidia.yaml` on the disposable provider.
Parsing the inventory does not qualify a device. Recheck the exact
encrypted workload, including denied access to other devices, after any change.

## Activate Docker on a new GPU provider

Use the [reviewed daemon configuration](../../deploy/docker-gvisor-nvidia.json)
and the compute-only `nvidia.yaml` generated above. On an existing Docker
installation, have the administrator review and merge any site settings.
This procedure is for a provider with no existing daemon or CDI
configuration. Drain Docker workloads first. Restarting Docker can
interrupt its containers. GNOME can stay open when using `--shared`.

Set `PROVIDER_STAGE` to the directory containing reviewed copies of
`daemon.json`, `nvidia.yaml` and their `SHA256SUMS`.

```sh
set -eu
cd "${PROVIDER_STAGE:?Set PROVIDER_STAGE to the reviewed directory}"
sha256sum -c SHA256SUMS
/usr/bin/dockerd --validate --config-file "$PWD/daemon.json"
sudo sh -eu -c '
  test ! -e /etc/docker/daemon.json && test ! -L /etc/docker/daemon.json
  test ! -e /etc/compute-pool/cdi && test ! -L /etc/compute-pool/cdi
  running=$(/usr/bin/docker --host unix:///var/run/docker.sock ps -q)
  test -z "$running"
  install -d -m 0755 /etc/docker /etc/compute-pool /etc/compute-pool/cdi
  install -m 0644 "$1/nvidia.yaml" /etc/compute-pool/cdi/nvidia.yaml
  install -m 0644 "$1/daemon.json" /etc/docker/daemon.json
  systemctl restart docker
  /usr/bin/docker --host unix:///var/run/docker.sock info \
    --format "{{.CgroupDriver}} {{.CgroupVersion}} {{json .CDISpecDirs}}"
' sh "$PWD"
```

Expect `cgroupfs 2 ["/etc/compute-pool/cdi"]`. Then load the reviewed
CPU probe and GPU workload by immutable reference and qualify both on
the current boot.

## Qualify the encrypted GPU path

Run only on an operator-approved disposable Linux x86-64 host with no live
jobs. Drain sharing before testing. Complete [CPU qualification](../../scripts/qualify-cpu.sh)
on the current boot. Use the same runsc binary, the same sidecars, Docker
with cgroupfs v2, AppArmor, builtin seccomp, CDI support, Python 3.11 or
newer, age, age-keygen and nvidia-smi. The checker uses local tools from
`/usr/bin` and `unix:///var/run/docker.sock`.

Keep the CPU runtime entry. Add `compute-pool-nvidia` to Docker's
`runtimes` with path `/usr/local/bin/compute-pool-runsc` and
`runtimeArgs` exactly `["--platform=systrap","--network=none","--nvproxy"]`.
Set `cdi-spec-dirs` to `["/etc/compute-pool/cdi"]`. Keep only the
root-owned `nvidia.yaml` in that directory. Review the generated CDI
device mapping, libraries, mounts and hooks independently. Reject broad
device access, unreviewed hooks and unrelated paths. Supply the digest
from that review. Confirm the running engine loaded the reviewed settings.

Reserve an idle physical L4 in Default or Exclusive Process mode with display disabled
and the exact driver listed by `runsc nvproxy list-supported-drivers`. Set
`GPU_UUID`, `REVIEWED_CDI_SHA256` and `VECTOR_IMAGE` beforehand. The image
must already be loaded by full `repository@sha256:...` reference.

```sh
sudo env COMPUTE_POOL_DISPOSABLE=yes /usr/bin/python3 -I -B \
  scripts/qualify-nvidia.py --gpu "$GPU_UUID" \
  --cdi-sha256 "$REVIEWED_CDI_SHA256" --vector "$VECTOR_IMAGE"
```

For a private lab test of an RTX 4070 Ti or RTX 5070 Ti, append
`--experimental-rtx` to the qualification command. Both models are outside
the [gVisor support list](https://gvisor.dev/docs/user_guide/gpu/#compatibility).
The checker requires [CUDA capability](https://developer.nvidia.com/cuda-gpus)
8.9 and at least 11 GiB reported memory for the 4070 Ti, or 12.0 and at
least 15 GiB for the 5070 Ti. It checks the exact model and physical UUID.
Use `--shared` to keep using the desktop and other local GPU applications.
Without that flag, qualification requires a GPU free from display activity
and competing processes. The same gVisor, CDI, driver, UUID, and encrypted
output checks apply in both cases. The agent never changes NVIDIA compute
mode. GPU activity billing remains disabled.

To include inference, append `--embeddings "$EMBEDDINGS_IMAGE" --embedding-sha256 "$EXPECTED_SHA256"`.
The expected hash must come independently from the reviewed reference
JSON for UTF-8 `CoreKarma GPU qualification` without a newline, with a
64-token limit. A hash mismatch fails closed. Review numeric drift on a
different GPU software stack before changing any expected digest.

The checker runs the actual encrypted wrappers with no network, an
ephemeral recipient and a per-attempt cgroup. It verifies the decrypted
checksum for 1,048,576 elements, offsets `[-7,5]`, seed 17 and optional
embedding digest. It shares the supervisor's physical UUID lock and waits
at least five seconds after termination. An unconfirmed cleanup requires
reconciliation before another launch. Success writes
`/etc/compute-pool/nvidia-qualification/<GPU-UUID>.json` for this boot. This local
test leaves coordinator dispatch, telemetry validation and peer pickup
for the separate end-to-end run. It cannot enable GPU billing by itself.

### Use two GPUs on one Linux provider

1. Review a single CDI inventory containing both devices. Run qualification
   separately with each physical UUID. Requalification withdraws that
   device's approval before testing. A failed probe leaves it disabled.
   Older single-file approvals are ignored. Requalify both devices after
   a boot or a change to the shared CDI inventory or runtime.
2. In the root-owned provider policy, list both exact IDs under `gpu_uuids`,
   select `runsc-nvidia-v1` in `profiles`, and approve the same GPU workload
   versions and digests on both cards. To allow two simultaneous tasks, set
   `limits.gpus` and `concurrency` to 2. The sample vector pair needs aggregate
   limits of at least 2000 millicores, 8192 MiB RAM and 512 MiB scratch. Leave
   memory and disk headroom for the host and supervisor.
3. In **Resources**, select both devices and set **Concurrent GPU tasks**
   to 2. A limit of 1 keeps them as alternatives. CPU-only slots must be off.
   Submit a fresh signed capacity report and have the operator review both
   UUIDs and allowlist each against the same node.
4. Use the two inputs from `examples/gpu-owner.json` and change the job's
   `concurrency` to 2. Keep `resources.gpus` at 1. Each task reserves its own
   device. Neither task can use the other GPU's memory. A busy or cooling
   device is omitted from the offer until it is eligible again.

Use the server's two-device MCP check to compare both receipts. Hardware
compatibility, device isolation and concurrent CUDA execution still require
live evidence.

## Run the CUDA smoke test

On a Linux NVIDIA machine, use a locally reviewed CUDA-enabled PyTorch
environment and select one idle device by UUID. Coordinate with other jobs
using the machine's existing GPU lock or scheduler. From the client checkout:

```sh
nvidia-smi -L
/path/to/cuda-venv/bin/python -B scripts/check-gpu-cuda.py --gpu GPU-UUID
```

The test runs the fixed vector workload on the selected card, synchronizes
CUDA, checks three deterministic outputs, and rejects malformed input. It
fails if CUDA is unavailable or the selected device cannot be used. It runs
trusted fixture code locally. On an exclusive device with the display
disabled, add `--sample-activity` to compare real busy and idle device
utilization. The sample receipt preserves timestamps, intervals, and gaps.
Sandbox isolation, GPU attribution, and billing require separate qualification.

### Run a sustained hardware check

Use the source checkout on a Linux host you control. Choose a full UUID from
`nvidia-smi -L`. Reserve the device through the host's normal scheduler and
observe its cooldown before and after this test. The script does not acquire
your host's scheduler lock. Keep the GPU out of provider service during the run.
Use an existing CUDA-enabled PyTorch environment. No model download is needed.

From the client repository, set `CUDA_PYTHON` to the interpreter in that
environment and `GPU_UUID` to the selected device. Start with the short check.

```sh
umask 077
test -x "$CUDA_PYTHON" && test -n "$GPU_UUID" || exit 1
"$CUDA_PYTHON" -I -B scripts/check-gpu-cuda.py --gpu "$GPU_UUID" --sample-activity
```

After a successful check and the host's cooldown, reserve the same device for
the longer run. The report includes its UUID. Keep the original private.

```sh
umask 077
report=$(mktemp) || exit 1
"$CUDA_PYTHON" -I -B scripts/check-gpu-cuda.py --gpu "$GPU_UUID" --soak-seconds 300 >"$report" &&
  printf 'Hardware report saved to %s\n' "$report"
```

The duration accepts 1 to 900 seconds. The soak includes a short activity check
before the timed interval. Each iteration runs the reviewed vector program on
1,048,576 elements with a new seed and verifies the checksum. Progress goes to
stderr every 30 samples. A nonzero exit or incomplete report means the check
did not pass. Inspect the device before retrying.

The sustained check requires a disabled display, visibility of its own process
as the only compute process, and sampled temperatures below 78 °C. It stops on
a failed health query. Missing utilization values and intervals longer than two
seconds count as unknown during the soak. Divide `estimated_active_pct_us` by
100,000,000 to get estimated device-active seconds over covered samples.
Graphics work can contribute to these values. This diagnostic establishes
neither exclusive isolation nor per-job attribution. It creates no platform
reservation, billable usage, credit or payout.

### Measured on Ubuntu

The [Verification scope](../../evidence/README.md) covers PyTorch
2.7.1 with CUDA 12.8. Average sampled utilization was 0% at idle and 93% in the
short busy phase. The sustained vector phase verified 3,532,780 checksums in
300.0503 seconds. All 285 intervals had readings, with an estimated 254.48
device-active seconds and a peak sampled temperature of 53 °C. The working
set was small. This test does not cover VRAM overflow or model inference.

## First supported host

Select a device from the upstream gVisor support list for the first qualification. The listed Ada device is the L4. The project's development RTX 4070 Ti and RTX 5070 Ti do not appear in that list. Pin the exact runsc build and compare the installed driver against `runsc nvproxy list-supported-drivers`. Keep driver overrides disabled. [gVisor GPU compatibility](https://gvisor.dev/docs/user_guide/gpu/#compatibility)

Use a CDI-aware engine with the dedicated nvproxy runtime and a locally inspected CDI specification. Select the exact assigned NVIDIA UUID and check the applied device nodes, library mounts, and hooks. Qualify both positive access to that UUID and denied access to all other devices. Treat a driver or CDI refresh as a reason to recheck the qualification. [gVisor CDI integration](https://gvisor.dev/docs/user_guide/gpu/#cdi) · [NVIDIA CDI setup and refresh](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/cdi-support.html)

Use NVML kernel activity only on a verified exclusive GPU. NVML's memory utilization measures memory access activity. VRAM capacity and compute-unit count can contribute to the quoted board rate as separate hardware characteristics. Preserve missing intervals in the meter evidence as unknown. [NVIDIA NVML utilization fields](https://docs.nvidia.com/deploy/nvml-api/latest/api/structnvmlUtilization__t.html)
