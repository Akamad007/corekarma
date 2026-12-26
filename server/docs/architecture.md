# Architecture and trust boundaries

The consumer and provider connect outbound to the coordinator over TLS. The provider authenticates with a client certificate and polls for work. A scoped consumer credential authorizes job submission and result receipt. The coordinator sends no artifact bytes. PostgreSQL is the durable source of truth.

```mermaid
flowchart LR
  C[Consumer peer and CLI] -->|Definition and input hashes| S[Rust coordinator]
  P[Unprivileged provider peer] -->|mTLS poll and usage| S
  S --> DB[(PostgreSQL)]
  C <-->|Authenticated QUIC artifact streams| P
  P -->|Bounded Unix socket requests| H[Local Rust supervisor]
  H -->|Fixed Docker configuration| R[gVisor sandbox]
  W[Independent systemd guard] -->|Expire owned attempt| R
```

## Execution

The consumer uploads bounded job inputs over HTTPS to the coordinator. The coordinator keeps the input by account and digest in PostgreSQL. At launch, the assigned provider reads the input over its authenticated server connection and checks the signed dispatch digest. A schedule occurrence snapshots a job definition. A task identifies one array shard. An attempt identifies one execution under a monotonically increasing fence. A database transaction locks the node and candidate job, evaluates template and resource policy, reserves funds when applicable, records the attempt and appends its outbox event. Bounded candidate batches rotate past previously considered jobs. A provider node runs one attempt at a time in this release. It reserves CPU, RAM and scratch together.

The scheduler reads due rows in deadline and ID order, using PostgreSQL
`FOR UPDATE SKIP LOCKED`. It handles up to 32 schedules per page, yielding
after a second between transactions or at the page limit. The upper bound
stays fixed for the sweep. This lets a later sweep revisit busy rows even
when new work keeps arriving. Each schedule commits separately. Coordinators
pause 25 ms between full pages and one second after exhausting a sweep.

The scheduler locks each due schedule while recording its occurrence. It checks the database clock after the admission writes. If the start deadline or the configured catch-up age has elapsed, it rolls back the job, tasks and creation event and records the occurrence as expired. Only a created job counts toward the schedule's active-run limit. An instant reached while processing a batch is evaluated on the next tick. Eligibility puts work in the queue, subject to the start deadline and provider capacity.

Schedule creation, edits and resumption use the database clock to generate the saved preview. One-time schedules use microsecond precision in the preview, stored schedule and audit event. If the first occurrence elapses while the server writes those records, the request returns HTTP 409 and the transaction rolls back. An identical retry of an earlier successful creation returns its original schedule and preview. Resuming an active schedule returns its pending occurrence as stored, including one already due.

Schedule history returns up to 100 occurrence summaries and their job IDs, newest first. Pass the last occurrence ID as `after` to retrieve an older page. Retrieve one full record at `GET /v1/schedules/{id}/occurrences/{occurrence}`. Its `snapshot` contains the saved job definition. Both reads use a consumer credential for the schedule owner.

After the consumer peer authorizes the signed read grant and verifies the receiver's QUIC identity, it supplies the exact bounded bytes. The local supervisor independently verifies the publisher's review, the server's dispatch and one-use start grant, its node identity, local policy, window, price and immutable image. It retains an attempt journal, launches an independent deadline guard and runs the fixed workload in a dedicated cgroup. Ordinary job traffic has no access to Docker arguments, filesystem paths, external fetch URLs or shell commands.

The workload encrypts output for the consumer using age X25519. The provider records the ciphertext digest, length, attempt ID, cgroup name, boot ID and aggregate CPU microseconds. The coordinator records availability. A scoped ticket permits the specified consumer receiver to fetch the ciphertext directly. The consumer decrypts, validates supported output and acknowledges delivery. A fenced transaction publishes the accepted result and settles any hold.

The coordinator signs a separate Ed25519 permit for each artifact transfer.
It expires after at most 60 seconds, or sooner if the job or pickup deadline
comes first. The permit binds the sender and receiver keys, account, attempt,
fence, artifact digest and byte limit. Both peers verify it and authenticate the
other peer's endpoint over QUIC. The sender records local admission before
sending bytes and rejects reuse of a consumed permit. Interrupted result pickup
requests a fresh permit, then resumes from the last verified ciphertext chunk.
The coordinator retains authorization and receipt records while the peers
transfer artifact bytes directly.
The server can deny new permits after revocation. A peer that already holds a
permit can use it until its signed deadline, subject to the sender's checks.

Private LAN pickups can use either connection direction. The requester includes
temporary private UDP addresses in its signed request. The coordinator gives a
short-lived, transfer-specific invitation only to the assigned worker, subject
to normal certificate and attempt checks. The peers use the same local address
allowlists, result permit and signed delivery receipts in either direction.
The coordinator removes expired invitations during its maintenance sweep.

## Data and privacy

- **Coordinator.** Holds identities, structured task parameters, input and encrypted output hashes, sizes, peer connection metadata, schedules, usage and payment records. The coordinator can read uploaded inputs. It stores up to 256 MiB of staged inputs per account, with an 8 MiB limit per input. It stores authorization and signed transfer evidence for outputs. Parameters and timing are visible to the operator.
- **Consumer.** Retains input and the age private key locally. Downloaded plaintext stays in the consumer's private directory. Direct transport reveals peer IP addresses to participants.
- **Provider.** Stages input for execution and caches encrypted output. The initial pickup window is 24 hours. Authorized pickup requests can extend it up to three days from the provider's original encrypted-output storage time. Reads enforce expiry. The peer service removes expired cache files while running. Disconnected or powered-off disks can keep ciphertext until the service runs again. Ordinary file deletion cannot guarantee physical erasure on SSDs.
- **Host administrator.** Can inspect input, memory and intermediate plaintext, modify code or withhold results. Encryption protects the retained output from a party possessing only the ciphertext. The `attested-host` requirement fails admission. Hardware-attested key release needs a separate qualified design.
- **Control-plane trust.** The operator controls authorization and rendezvous. A signed telemetry report identifies the reporting node. Result validation covers specific workload contracts. A client withholding acknowledgement, a malicious host, and a compromised coordinator remain explicit trust risks.

## Catalog and compatibility

| Profile | Status |
|---|---|
| Linux arm64, Docker cgroupfs v2, runsc systrap CPU | Tested in a dedicated Ubuntu VM. Each provider must pass local canaries and configuration checks. |
| Healthy CPU-only host with no GPU | Supported for qualified CPU workloads. |
| NVIDIA hardware inventory | Read-only NVML inventory is implemented. GPU dispatch and paid GPU-active metering are unqualified. |
| Hardened ordinary OCI, Kata/VFIO, Wasmtime, Kubernetes | Outside the implemented execution profiles. |
| Custom executable code and workload egress | Outside the approved catalog. |

A version contains a fixed category, version, publisher, executable image digest, limits, license and evidence digests. The official review CLI verifies the image signature, matches the provenance and SPDX predicates to signed attestations, and rejects High or Critical vulnerability findings from Trivy. A trusted reviewer must also check the actual entrypoint, image source, libraries, license and model-loading behavior. Private demo fixture keys have a separate trust domain.

Workload programs read bounded stdin and emit recipient-encrypted stdout. A new program needs corresponding parameters, a validator, image provenance, runtime qualification and tests before publication. CPU frames, elapsed time and allocated GPUs are distinct units. The GPU estimate math is tested separately from physical GPU attribution.

## Changes and future work

First qualify exclusive NVIDIA devices with a supported nvproxy/driver pair, CDI device restriction, busy/idle and contention checks. Then add attested VM key release for sensitive workloads, other vendor-specific meters, a constrained managed Kubernetes adapter, same-host multi-GPU contracts and finally distributed application contracts. The Rust coordinator will remain the scheduling and accounting authority. Independent tasks scale out across providers. Arbitrary processes and GPU memory cannot be transparently combined or migrated.


## Protect provider machines and result recipients

- **Authorize execution locally.** Submit structured parameters to a reviewed,
  digest-pinned workload. The provider verifies the signed dispatch and its own
  policy before launch. Restricted templates use fixed entrypoints and cannot
  accept shell commands, Docker arguments, host mounts, or executable overrides.
- **Keep workloads away from the host.** The qualified Linux path uses a
  restricted gVisor profile, a non-root identity, a read-only root filesystem,
  dropped capabilities, and disabled workload networking. The supervisor
  checks required runtime controls and rejects unsupported profiles. Only the
  selected devices are available to qualifying GPU jobs.
- **Authorize each transfer.** Enrollment alone does not authorize a file
  transfer. Peers check a short-lived signed permit for the specific sender,
  receiver, attempt, and artifact. The recipient checks the ciphertext hash,
  decrypts with its local key, and independently validates the result for the
  supported workload before confirming delivery. The Hub records the signed
  transfer evidence. It stages bounded inputs separately.
- **Treat authorized files as untrusted data.** A valid peer can still send
  hostile input or a malicious result within its authorization. Keep file
  handling limited to supported formats and bounded parsers. Save results as
  data and keep them out of executable paths. Isolation and validation reduce
  risk, while bugs in a parser, runtime, or GPU driver remain possible. Review
  and patch the runtime, revoke compromised peers or workloads, and keep
  untrusted compute off hosts holding sensitive material.

## Peer network boundary

The Hub receives outbound HTTPS connections from clients on its configured
TCP port. Direct result transfers use QUIC over UDP between clients. Each
peer applies its own address policy, including when the Hub runs remotely.
Keep Hub ingress on an approved private network and keep router port
forwarding disabled. If direct UDP fails in both directions, a separately
configured operator relay can forward encrypted traffic over client-initiated
HTTPS. The relay uses bandwidth in both directions. Its qualification used a
standalone service. The Hub does not currently provide that relay.

All participants select their direct and relay policy locally. The peer applies it when it advertises addresses, accepts an application-supplied route, and sends a QUIC datagram or queues one to a relay. Separate relay DNS pins and TLS verification govern connections to local infrastructure. The coordinator authorizes identity-bound file transfers. It neither chooses a relay origin nor receives peer file bytes. Providers can limit all direct traffic to exact IP exceptions.

Network tests exercise address changes on an established connection, a newly added on-link subnet and the official TLS relay with direct traffic disabled. Real public NAT combinations, administrator routing changes between monitor updates, and hardware-backed protection from the host remain separate qualification items. [Peer transport audit](security-remediation-2026-12-01.md#peer-transport-destinations)
