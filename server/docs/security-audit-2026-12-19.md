# CPU and GPU security audit, 19 December 2026

Scope includes the private TLS coordinator and PostgreSQL, the provider's
local supervisor and gVisor sandbox, and encrypted result delivery over the
peer connection. All live workloads used synthetic inputs in a disposable
Ubuntu x86-64 KVM guest. Guest network forwarding was disabled. The tests
used the existing CPU-only disposable catalog fixture and ephemeral keys.

## CPU evidence

| Boundary | Observed |
| --- | --- |
| Coordinator, provider and sandbox | Migrations and readiness passed. An enrolled provider with an approved capacity report ran the fixed Rust workload under the qualified gVisor CPU profile. |
| Isolation | The live canaries passed for non-root identity, read-only root filesystem, scratch, capabilities, host files, runtime sockets, CPU-only devices, tenant files and workload networking. |
| Delivery | Ten MCP submissions returned ten verified outputs. Replaying the original request IDs recovered the same jobs. A read-only MCP session could read job status and could not submit. The CLI and dashboard pickup checks also exercised conflicting local output handling. |
| Scheduling | A recurring job showed ten upcoming instants. Its first occurrence ran and returned the expected result. Pausing future occurrences preserved the active run. |
| Trace and accounting | Twelve accepted attempts had independently verified signed traces on the updated coordinator. The ten MCP attempts recorded 214,754 aggregate CPU microseconds and zero owner charges. PostgreSQL credit reconciliation passed. |
| CPU measurement | The live idle probe recorded 46,151 CPU microseconds over 2,193,893 wall microseconds. The busy probe recorded 5,670,063 CPU microseconds over 2,173,794 wall microseconds. The cgroup boundary includes gVisor runtime overhead. |
| Local control and restart | Pause and drain preserved running work. Local stop interrupted only the owned probe. Resume waited for reconciliation. A restarted supervisor reconciled its recorded container and left the independent sandbox running. |

The updated coordinator passed 42 library tests, 59 PostgreSQL integration
tests and one migration test on PostgreSQL 18.6. Coverage includes account suspension, provider capacity,
enqueue and claim concurrency, transfer expiry and replay, retry fencing,
schedule concurrency, and settlement. Signed GPU records in that suite are
fixtures. They verify control-plane behavior only.

The Linux Rust client workspace passed 203 tests with 24 opt-in cases ignored
in the standard suite. Those opt-in cases are separate from the live CPU and
recovery checks above. Clippy passed for the client and coordinator. The
coordinator also built as a static x86-64 Linux binary and passed the executable
dependency check. Both UI test suites and embedded asset checks passed.

For a job you can access, use `compute-cli status "$JOB_ID"` to find its
attempt IDs. Use `compute-cli trace "$ATTEMPT_ID"` or MCP
`pool_job_trace` to inspect one attempt. The trace includes the frozen
dispatch, lease and resource terms, recorded usage, peer transfer evidence
and delivery or settlement records when available. Use
`compute-cli verify-trace` with independently trusted keys to verify the
record rather than relying on the dashboard display.

## Findings and release gates

| Finding | Disposition |
| --- | --- |
| OIDC verifier dependency | The scan flagged jsonwebtoken 9.3.1. The workspace pins 12.0.0 and retains the explicit RS256, issuer, audience, lifetime and published-key checks. Targeted OIDC tests passed. A rescan cleared the JWT advisory. [Advisory](https://github.com/advisories/GHSA-h395-gr6q-cpjc) |
| Older RSA lockfile entry | Both lockfiles report the advisory on RSA 0.9.10. The server and client build and runtime dependency graphs for Linux x86-64 GNU and musl do not select that version. Track the lockfile finding separately from shipped dependency evidence. [RustSec advisory](https://rustsec.org/advisories/RUSTSEC-2023-0071.html) |
| GPU usage visibility | Attempt detail and usage screens use the same recorded GPU data as MCP. They show allocation duration and distinguish zero recorded activity from an unknown interval. Frontend regression tests cover partial coverage, full coverage and missing measurements. |
| GPU workload image | Trivy 0.77.0 rejected the pinned vector image in the isolated guest, with 1,866 high and 129 critical findings. Keep this digest out of the approved catalog. A replacement needs a fresh scan, reviewed SBOM and provenance, and the normal signing and admission process. |
| GPU provider | The Ubuntu host has Docker, NVIDIA Container Toolkit and the pinned gVisor installation. The RTX 5070 Ti returned NVIDIA Xid 79 and 154. The RTX 4070 Ti remained attached to a GNOME graphics process. Both must pass hardware readiness before qualification. [Install and qualify the NVIDIA provider](compute-tests.md#gpu-checks) · [NVIDIA Xid catalog](https://docs.nvidia.com/deploy/xid-errors/analyzing-xid-catalog.html) |

At this stage of the audit, end-to-end GPU dispatch, hardware GPU recovery
and live GPU usage were open gates. Paid GPU dispatch stays disabled.
Shared Default mode is owner-only, with allocation time and unknown GPU
activity. See the physical run below.

## GPU follow-up

Both GPUs responded to NVIDIA inventory after the previous host fault.
Both were in Default compute mode with displays disabled. The live
qualification check for each UUID still returned `GPU competing processes`.
NVIDIA reported GNOME graphics contexts on both cards. The installed runsc
listed driver 595.112.07 as supported. Leave the cards in Default mode
and use an idle, display-free device for the CUDA qualification.

The client now builds a separate vector diagnostic image from a pinned
Distroless Debian 13 base, a fixed native CUDA runner and two compiled kernels.
The workload retains its bounded JSON input, exact result check, Rust
encryption wrapper and fixed entrypoint. Cosign verified the base's
published signing identity against the pinned digest.
[Distroless signature policy](https://github.com/GoogleContainerTools/distroless#how-do-i-verify-distroless-images)

The final diagnostic candidate weighed 10,139,737 bytes. An offline VM
scan with Trivy 0.77.0 returned zero high or critical findings and a
CycloneDX SBOM with 11 components. The exact candidate digest was
`sha256:c36a9a0041b0c2c2a12c8765c9b742bb3664cb23e696e3444e8c0c554fff1fb4`.
With no GPU present, gVisor NVIDIA rejected container creation and the
gVisor CPU profile ran the program to a clean rejection. Both attempts
produced zero result bytes. These checks cover rejection without a GPU.

The previous PyTorch image remains rejected. The diagnostic still needs
final publisher review and physical CUDA qualification, followed by the
owner-only dispatch and encrypted pickup test. Inference qualification
and paid GPU eligibility are still pending.

### Shared GPU dispatch follow-up

The provider supports an explicit local shared-mode qualification in NVIDIA
Default mode. Both Ubuntu cards passed the read-only shared-mode check
while GNOME was running. GPUs remain in the same local UUID queue and
retain the existing cooldown and sandbox. The queue selects a device with
at least 90% of the signed job's VRAM requirement free and checks again
before launch. Shared usage records allocation time with unknown activity.

The corrected pinned Distroless diagnostic removed inherited executable
metadata and passed the real GPU image admission validator. Two offline
builds produced the same digest,
`sha256:8626f277ff09c18e2315ad5306ca4e8299fd150a4699e998d89e250779c0647f`.
Its SPDX 2.3 SBOM lists 12 packages and the scan found zero high or critical
findings. Both gVisor profiles returned zero output bytes without a GPU.
The PostgreSQL dispatch regression kept a 10 GiB job queued at 8 GiB free
and issued its signed lease at 12 GiB free. Physical execution still
requires the administrator-configured provider and live qualification.

### Private catalog review

Ran the Linux `compute-cli review --private-registry` against the actual
vector image above in a loopback-only registry with Cosign 2.6.2 and Trivy
0.77.0. The test used its actual SPDX document, a disposable image key and
synthetic provenance. Review passed, then rejected an unrelated key and an
altered provenance predicate with a matching local hash. It did not publish
a template.

Rebuilt the diagnostic from a recorded private source snapshot. Two offline,
no-cache builds matched at
`sha256:0eb4af6df916864da7f7144a26c8a1c43c0450378297cac08338017b5d84b69f`.
The final image passed the qualification metadata check, an SPDX 2.3 scan
listed 12 packages, and Trivy reported zero high or critical findings.
Both gVisor profiles rejected the no-device run with zero output bytes.
The private image signer attested the source snapshot, native build inputs,
and SBOM. The CLI verified those attestations and issued a catalog review
signed by a separate key. The signed review is staged for the hardware test.
Reissued the staged review with the resource limits required by the hardware
smoke job. The real coordinator accepted the corrected signed review over
loopback HTTPS with disposable PostgreSQL. A consumer registered the synthetic
input and received a zero-cost owner quote for a 10 GiB GPU job. A real
submission and its replay returned the same job. PostgreSQL showed one queued
task and zero attempts while the enrolled provider lacked qualification. The
offline regression test rejects a review with insufficient memory, time, or
output limits. The operator preflight verified the native binaries and pinned
CPU probe, CPU test image and signed CUDA image on unprivileged loopback
registries. The hardware runner submits a job with a 10 GiB VRAM requirement
and uses its single-job receipt to verify the signed result trace.
### Physical Ubuntu GPU run

The operator installed the reviewed Docker and NVIDIA CDI configuration and
completed boot-specific qualification on one RTX 4070 Ti in Default mode
with runsc release-20261123.2 and NVIDIA driver 595.112.07. The coordinator
dispatched a signed 10 GiB `vector-add/1` job to `runsc-nvidia-v1` through
MCP. The consumer decrypted the peer result, verified the CUDA checksum
and accepted delivery. Independent trace verification confirmed the
publisher, coordinator, supervisor and consumer signatures and confirmed
the input and result transfers. The receipt recorded 311,631 aggregate
CPU microseconds, 335,978 GPU allocation microseconds, unknown GPU
activity for the full interval and zero owner charge. The CPU control also
completed. The RTX 5070 Ti, concurrent two-card execution, GPU recovery
under a live connection loss and paid GPU dispatch remain unverified.

## Security limits

The consumer verifies the supported output contract. A provider receipt
identifies the provider and the recorded execution. An administrator who
controls a provider can inspect inputs and memory or tamper with execution.
Use approved providers for sensitive jobs. Coordinator or peer outages can
delay traces and delivery until reconnection. The local expiry guard limits
work during a disconnect.

Raw receipts, logs and ephemeral test state stay in the private Ubuntu audit
workspace. Before release, repeat the relevant checks against the exact
signed package, host, runtime and image you intend to deploy.
