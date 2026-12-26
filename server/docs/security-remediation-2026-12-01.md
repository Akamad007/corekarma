# Compute Pool security remediation

This document follows the [source audit](security-audit-2026-12-01.md). The audit describes the previous revision. The initial findings and qualification record below describe the protocol 3 worktrees. A further cancellation and lease audit introduced protocol 4. Reference binaries and historical release bundles from protocol 2 predate these changes.

| Finding | Change | Evidence and remaining scope |
| --- | --- | --- |
| H1 Wrong result acceptance | Reproduce both deterministic CPU outputs from the immutable original before issuing a separately signed customer acceptance. Unknown validators fail closed. | Real WAV encoding tests include a changed recording. PostgreSQL rejects a download peer posing as the consumer. |
| H2 Impossible CPU charges | Record server start time and check elapsed time against CPU quota and timeout. Require an execution record signed by the locally privileged supervisor whose public key the operator pinned. | PostgreSQL rejects a different supervisor and an impossible sample. A feasible claim from a compromised host can still be false. |
| H3 Restarted supervisor | Recover journaled containers, verify their cgroups are empty and persist termination before accepting cleanup. The independent guard uses the termination marker. | Real gVisor guest checks confirmed journal recovery, preservation of an unrelated sandbox and independent shutdown after a 120-second disconnect lease. |
| H4 Database backlog | Lock per-tenant admission headroom across jobs and occurrences. Bound outstanding tasks and saved schedules. Fetch one large candidate definition at a time. | Concurrent real PostgreSQL admission and schedule tests. Production high-fanout throughput remains unmeasured. |
| H5 Duplicate submissions | Persist the tenant, request key, canonical request digest and response in the creation transaction. Dashboard retries reuse the same key. | Concurrent duplicate submissions return one job. Changed content under the same key is rejected. |
| M1 False peer expiry | Peer advertisements, source-report delivery and lease renewals run on independent loops while work executes. A signed completion moves the attempt to its own pickup window. | A PostgreSQL test checks that two coordinators preserve the output and spending hold after ten minutes without a heartbeat. The same test verifies relocation after an execution lease expires. WAN churn and fleet-scale liveness remain unqualified. |
| M2 Cancellation during delivery | Cancel unaccepted delivery, fence its task and release its wallet hold atomically. Accepted shards remain retrievable. | PostgreSQL test cancels after a signed finish and checks zero charge and a released hold. |
| M3 Stalled financial queue | Claim due records durably before external calls. Back off and eventually flag operations for reconciliation. Benign retry failures do not trigger an exchange-wide monetary hold. | A simulated provider outage and real PostgreSQL show that unrelated payments advance. Ambiguous adverse Stripe events still require operator reconciliation. |
| M4 NAT request limits | Use TLS client certificate identity for per-node request limits and a separate renewal bucket. Keep outer connection limits. | Unit test exhausts one node's allowance while another node and renewal traffic remain eligible. Account requests without node certificates still share the outer IP allowance. |
| M5 Ciphertext and journal cleanup | Resume ciphertext deletion after an interrupted acknowledgement. Retire terminal journals after their launch window closes, persisting a replay cutoff before removal. | Historical protocol 2 journals without execution evidence cannot settle under protocol 3. Monitor retained state on exceptional filesystem errors. |
| M6 Lost rotation response | Save the key and CSR before rotation. After a lost response, return the previously issued certificate for the same rotation. | Real PostgreSQL test recovers the original certificate. The retired identity cannot initiate another rotation. |
| M7 Arbitrary inventory | Restrict the poll body size, architecture, resource ranges and profiles before inventory reaches PostgreSQL. | Current admission supports the two named CPU architectures and the qualified CPU profile. |
| M8 Installer substitution | Pin archive SHA-512 values in source and verify them before extraction. | Disposable x86-64 guest verified its gVisor archive and boot-specific runtime qualification. |
| M9 Retention race | Serialize cleanup with writes and supervise the peer-serving future. Local disk and byte budgets protect the machine during transfers. | Real QUIC tests verify delivery, deny replay and enforce a locally administered outbound ceiling. |

Other fixes include a read-only metrics scope, transfer expirations bounded by their leases, optional attempt IDs for repeated output hashes, and consistent finish responses on retry. A signed rejection can be recorded for a failed semantic check. An already accepted transfer cannot acquire a retroactive validation failure.

## Trust limits and outstanding qualification

- The customer and operator can independently verify the recorded signatures using pinned public keys. Signed records identify principals and bind data. They cannot establish physical execution by a hostile administrator. The optional consumer-side receiver allowlist reduces reliance on the coordinator for disclosure of private inputs.
- CPU and GPU tariffs have separate rates, resource classes and usage units. The software rejects fresh-attestation requirements and does not enable paid GPU dispatch. GPU exclusivity, active-time attribution and zero-access CPU isolation on an NVIDIA-equipped provider still require hardware qualification.
- The latest RustSec review flagged chrono, chrono-tz and an AVX-512 backend of curve25519-dalek. The tested Ubuntu builds select the serial curve backend. The dependency audit remains open, including replacement of unmaintained dependencies and transitive compatibility.
- Public-network peer routing, very large arrays, a real Stripe test account, production-scale abuse resistance and independent operator tamper-evident retention remain outside the verification evidence here.
- The live real-network peer checks use loopback QUIC. The PostgreSQL financial fixture uses synthetic execution telemetry. The sandbox and watchdog canaries run separately in a disposable Linux guest. A passing fixture does not qualify a general-purpose public exchange.

See the [trace and pricing guide](verification-and-tracing.md) and [Verification scope](../evidence/README.md).

The [Verification scope](../evidence/README.md) identifies the tested source files, runtime digests, separate database and sandbox runs, and GPU inventory scope. On Ubuntu, the complete client and server suites passed 19 and 13 tests respectively, including shared protocol cases in each count. The real PostgreSQL test holds an acknowledgement past grant expiry and settles the timely delivery once. The offline trace tests also reject changing a paid attempt to an unsettled state, changing the charge, removing any signature and substituting a late receipt timestamp.

The owner-only end-to-end demo ran twice in the disposable guest with an authenticated test publisher. The consumer verified two lines, three words and the input hash on both the immediate and scheduled jobs. Each attempt has a signed dispatch, supervisor execution record, input and output transfer confirmations and consumer validation. The exported qualification record contains their measured CPU microseconds and ciphertext hashes. The operator database contains metadata. The file itself traveled directly between peers. A cold-start submission expired during runtime qualification. The demo now checks provider readiness before submitting.

## Cancellation and lease audit, protocol 4

The earlier termination endpoint accepted the network agent's acknowledgement. It could not independently establish which local executor had stopped. The helper also accepted a bare attempt ID for cleanup. The current endpoint verifies the exact dispatch against a receipt from the pinned supervisor. Stop orders use a separate signing purpose. A prelaunch stop survives restart in the local journal.

Runtime cleanup now binds the container name to the node and attempt, checks a per-launch random owner label and verifies the local cgroup identity. The helper reloads local policy after Docker attaches the streams and immediately before requesting container start. The independent guard can terminate an owned cgroup while its Docker socket is unavailable.

The old lease file could lose a newer grant to a concurrent or reordered heartbeat. Lease writes now serialize and record the boot ID, signed expiry and monotonic deadline together. A duplicate cannot shorten the lease. A backwards wall-clock adjustment cannot extend it beyond the signed increment. See [recovery and upgrade instructions](recovery.md).

A cold restart exposed a consumer availability issue. A consumer peer that started before the coordinator exited after one connection refusal. The peer now retries temporary transport and service failures while waiting for an authenticated tenant and dispatch key. Invalid account credentials remain terminal. The provider also caps persisted dispatch metadata at 16 KiB, checks local disk headroom before recording an unstarted cancellation, and cleans interrupted staging directories after taking its exclusive supervisor lock.

The final Ubuntu suites passed 23 client tests and 14 server tests, counting shared protocol tests once per workspace. In the cold-start replay, one consumer service start produced two connection retries. The peer then served the input and verified the returned result. PostgreSQL recorded 546,320 CPU microseconds and both transfer confirmations for this owner-only job. In a separate failure injection the watchdog lost its Docker socket, the workload exited with code 137 at lease expiry and the guard continued waiting for engine cleanup. The private test records include the source and binary hashes and a signed termination trace. See the [verification scope](../evidence/README.md).

## Pool withdrawal, price ceilings and local peer permissions

A paid claim previously read pool membership without locking it. Removing a member could leave an attempt authorized to stage inputs, start or renew. The claim now locks the two membership keys in order. PostgreSQL records each membership change, requests a stop for every affected leased or started attempt, and records each withdrawal on the attempt timeline. A later grant cannot clear that stop. Schedule materialization checks consumer membership again at the occurrence. An owner-only job keeps its independent zero-price policy. [PostgreSQL row-level locks](https://www.postgresql.org/docs/current/explicit-locking.html#LOCKING-ROWS)

Grant issuance now commits the peer ticket and the authorization decision in the same transaction. Input tickets expire by the launch deadline and result tickets by the signed consumer read deadline. The database regression holds the ticket insert on one connection, observes the real waiter, and exercises removal on another. Existing capabilities and disconnected watchdogs retain the bounds described in [verification and tracing](verification-and-tracing.md).

The client, quote endpoint and coordinator use one calculation for the CPU and GPU spending ceilings. A correctly signed underfunded dispatch or self-owned exchange tariff is denied by provider policy. The peer's optional allowlist, bandwidth limit and spent-grant journal use no-follow opens. Missing, unreadable and malformed entries have separate handling. Only a missing entry selects the configured default. The supervisor and watchdog treat a dangling stop marker as active. The loopback QUIC regression exercises the sender under each broken policy file.

The final Ubuntu run passed 25 client-workspace tests and 15 server-workspace tests, including shared protocol tests in both. Both all-target Clippy runs passed. The CPU sandbox passed its isolation canaries. An actual job used 1.114471 CPU-seconds. Both the guest and the Ubuntu host verified the signed trace and both peer deliveries. [Verification scope](../evidence/README.md).

## Peer transport destinations

A signed ticket names an endpoint, but the pinned Iroh transport can learn additional paths after connection. Compute Pool formerly checked only the supplied addresses. It also inherited Iroh's default gateway probing and captive-portal checks. A locally configured relay map on its own did not impose a transmit allowlist on the relay sender.

The client now checks the concrete remote socket before the UDP write and the relay origin before a datagram enters a relay queue. The same local policy filters advertised addresses before Iroh shares NAT candidates. Private routes need an exact local exception. A local deny CIDR wins over an exception. The kernel's observed interface prefixes also exclude on-link destinations, including publicly numbered LAN addresses. Peers suppress automatic port mapping and captive-portal probes. Relay hostnames use exact local IP pins for both address families. Rebuilding the DNS resolver retains the pins. TLS checks the configured hostname and certificate chain.

Linux tests opened an authenticated QUIC connection, added a permitted candidate and observed its probe. They then added a denied candidate, observed the local drop counter advance and received zero packets at that listener. The original path carried application bytes afterward. A separate test observed real TCP connections to the configured relay port and none to the unapproved port. A disposable VM with only loopback in the test namespace exercised adding an on-link public-format subnet after endpoint startup, including the positive exact-IP exception.

An official Iroh 1.5.0 TLS relay also forwarded an encrypted result with every direct IP denied. The consumer decrypted and validated the result and both peers furnished signed transfer evidence. Removing the private relay CA prevented delivery. The private CA and temporary keys were local to this qualification. [Verification scope](../evidence/README.md)

These results cover the named transport paths and the tested host configuration. Interface changes propagate asynchronously. Custom NAT64 prefixes and publicly numbered networks routed through a gateway need explicit local deny rules or an exact-peer policy. Real public Internet NAT combinations still need two-site verification. GPU qualification and malicious-host confidentiality remain open.

## Account suspension and authorization races

A worker could pass its account check, then obtain a dispatch or heartbeat while an operator was disabling the worker's owner. Consumer authorization could also change between an API scope check and a database write. The coordinator now locks both execution participants before granting work. The trigger that requests termination runs in the same PostgreSQL transaction as the account change. Claims skip contended accounts and recheck eligibility on a subsequent poll. Start, input authorization and renewal check the current account state under lock. A disabled owner retains a narrowly scoped shutdown path for a nonrevoked enrolled node.

The PostgreSQL regression covers suspension of the consumer, the provider, and the single account on a self-owned job. It places independent database connections on either side of a claim, waits for a real lock conflict during heartbeat renewal, checks that re-enabling an account cannot restart an old attempt, and submits a duplicate supervisor receipt. It also revokes a token during job submission. The test inspects actual holds, charges, lease deadlines, signed stop orders and outbox counts. Execution telemetry in this database test is a fixture. See the [operator commands](operations.md#suspend-an-account).

## Validate result-encryption keys before dispatch

A tenant could register a string with the expected length and prefix even when the provider could never encrypt a result to it. Registration and provider policy now decode the native age recipient, check its Bech32 checksum and variant, require a 32-byte X25519 key, and reject keys that yield all zeroes in a public scalar multiplication. Live peer transfers and the provider encryption function use the same predicate. A publisher signature or a signed dispatch cannot override these checks. The primitive comes from the pinned X25519 library. [RFC 7748, section 6.1](https://www.rfc-editor.org/rfc/rfc7748#section-6.1)

For older installations, a job naming a malformed registered recipient cannot obtain a spending hold or dispatch. Registering the original input again with a valid recipient repairs its metadata. The authenticated tenant, input digest, byte count and existing source peer ID must match. A valid recipient binding is immutable. The database records the repair as `artifact.recipient_repaired`. Existing signed receipts keep their original contents.

Checking the recipient establishes that it can be used for encryption. Successful output validation and delivery also require the consumer to receive and decrypt the result. Host administrators still control the machine on which plaintext computation occurs.

The final Ubuntu run passed 18 server and 35 client tests, including shared protocol tests in both counts. The disposable guest accepted one CPU job and verified both direct peer transfers under the owner tariff. The result stayed with the peers. The trial used the existing approved workload image. Separate native workload binary tests exercised the additional in-image guard. [Verification scope](../evidence/README.md).

## Runtime cutoff, transfer deadlines and settlement

The supervisor previously armed its expiry timer before Docker finished creating the container. If setup crossed the deadline, the timer could finish before its target existed. The helper now creates a stopped container, starts both independent expiry mechanisms, and rechecks local policy and monotonic time before starting by container ID. Both recovery and runtime deadlines survive heartbeat renewal. Local launch also checks the input peer grant's byte count and lifetime.

The result acknowledgement could wait for a PostgreSQL row lock after its first deadline check. Acceptance now conditions the state transition on the database clock while it owns the locked attempt. A concurrency regression holds the job row across the delivery deadline. The acknowledgement fails, the task retains its hold with zero charged, and the attempted validation write rolls back. A timely transfer report can be replayed after grant expiry. A late first report retains both signatures with its original timestamp but cannot authorize acceptance.

The CPU settlement path and offline verifier now share the same CPU receipt and tariff check. PostgreSQL regressions cover a CPU receipt presented for a GPU tariff, a different payment asset or job, a stale fence, and owner pricing applied to a paid hold. None changes the held amount or moves value. The consumer fetches the original tenant-scoped signed dispatch before a result download. It checks the input, requested transformation, assignment and recipient against the ticket and uses signed parameters for local recomputation.

The recorded Linux checks include independent systemd expiry of a stopped container and a running gVisor workload with a still-valid recovery lease. To repeat that check inside a disposable CPU guest, install the verified agent and the qualification probe image from the client runbook, then run the following command with the local immutable probe reference.

```sh
sudo env COMPUTE_POOL_DISPOSABLE=yes sh scripts/check-runtime-cutoff.sh "$PROBE_IMAGE_DIGEST"
```

[Verification scope](../evidence/README.md)

## Credential expiry while waiting on PostgreSQL

A fingerprint lookup at the beginning of a request discarded the leaf certificate expiry. The coordinator could then wait for a lock and release an input grant after the rotation overlap ended. The enrollment and account-token paths also had a gap between authorizing a request and committing its writes.

The coordinator now retains the authenticated leaf fingerprint and expiry, locks the node and owner, and checks the database clock and credential again before committing. Node rotation checks the presenting leaf before issuing or recovering a certificate. Scoped account transactions retain the locked token's expiry through commit. The peer endpoints check the transfer permit deadline after a blocking insert and log issued tickets after commit.

The PostgreSQL suite exercises a TLS connection held open past actual certificate expiry, a retired fingerprint at input-ticket issuance, enrollment blocked on the node table and cancellation blocked on the outbox. The expiry cases check the durable state after denial. Rotation recovery, account suspension, disabled-owner shutdown and a current-credential grant are positive controls. [Verification scope](../evidence/README.md)

## Fractional CPU earnings and delivery expiry

The original CPU tariff rounds each accepted attempt down. A consumer could split a paid batch into short tasks and systematically reduce the provider's earnings. The separately negotiated `cpu-v2` tariff preserves each fraction for the same payer, provider and asset across attempts, jobs, nodes and rate changes. A provider that selects this meter rejects legacy paid dispatch even when the coordinator signs it. Migration preserves already issued contracts and settled history. The provider still needs operator-controlled membership in its private exchange pool.

The PostgreSQL regression runs concurrent settlements for two other jobs after a 5.5 CPU-second acceptance, with rates of 1 and 2 microcredits per CPU-second. It verifies the exact aggregate, checks unrelated accounts and currencies, rolls one transaction back, and replays an already settled attempt. A seeded test checks the conservation equation after each of 10,000 measurements at varying rates. Trace checks cover the provider account, incoming fraction, outgoing fraction, charge, receipt removal and pagination.

A separate regression blocks the payer's wallet after a result acknowledgement has acquired the job lock. If the delivery deadline passes, the coordinator rolls back the validation, carry update, receipt and transfer, and leaves the original hold in place. [Billing semantics](billing.md) · [PostgreSQL row locking](https://www.postgresql.org/docs/18/explicit-locking.html#LOCKING-ROWS)

## Payment retries, peer deadlines and concurrent dispatch

The payment audit found that Checkout could return a new session URL even when PostgreSQL declined to bind its ID. Connect onboarding could return a link for a candidate account after a concurrent request had persisted a different one. Both handlers now check the canonical mapping and reauthorize the presented credential after external calls. A known session is retrieved by ID. Unbound creations have a durable, bounded retry window. A pre-upgrade pending session of unknown age goes to reconciliation.

A refund or transfer retry used to consult current eligibility before recognizing the original business operation. The coordinator now serializes the operation UUID and checks its account, amount, kind and purchase order before considering a new hold. External submission rechecks the account, destination, refund reference and known risk events. An uncertain operation retains its hold for review. A partial reversal requires checking the reversed amount even when the provider's full-reversal flag is false. [Stripe Transfer object](https://docs.stripe.com/api/transfers/object)

Concurrent health reads could make two eligible agents both leave a task queued. The coordinator now reads account authorization under compatible shared locks and writes the per-tenant fairness clock separately. A PostgreSQL regression holds both participants' account rows for shared reads while two agents claim a job with funding for one attempt. The same suite checks suspension during dispatch and verifies reservation and settlement invariants.

The peer transport previously allowed cache contention or slow network I/O to outlast a signed grant. Its success-report queue could also fill after the source started sending bytes. The source now reserves audit capacity and writes a signed grant record before any payload write. Both peers enforce the transfer deadline. The source records a send separately from a receiver's signed acceptance. An unreadable or undeliverable report moves to the back of the retry order while remaining on disk.

The qualification uses real PostgreSQL and an in-process payment provider that controls response timing. The webhook checks use raw request bodies and HMAC. Separate loopback QUIC tests inspect the first chunk at the receiver while the source cache is locked across expiry and while its audit queue is full. A TLS smoke test exercises the compiled CLI using two scoped accounts. [Verification scope](../evidence/README.md)

## Spending periods, lease deadlines and private input recipients

An attempt waiting on the payer wallet could previously use the day and month when its database transaction started. The coordinator now captures the database clock after the wallet lock, compares exact sums against all three spending caps, and writes that same instant to the hold. A PostgreSQL regression observes the waiting backend and checks that the recorded authorization falls between lock release and hold persistence. Additional checks use UTC day and month boundaries in a Vancouver database session. [PostgreSQL clock functions](https://www.postgresql.org/docs/18/functions-datetime.html#FUNCTIONS-DATETIME-CURRENT)

An attempt could also pass its start or completion checks and then wait on an outbox write until its recovery window expired. Dispatch, launch, input grants and first completion now recheck their deadlines after writes and credential locking. Renewals also check the prior lease deadline after writing the proposed extension. The regressions hold a database lock across expiry and verify rollback of launch, renewal, receipt and audit state. An expired work authorization returns HTTP 409. An expired credential returns HTTP 403. Returning an already committed receipt remains idempotent.

Private input transfers now require a local decision on the consumer machine. A missing trusted-receiver file previously delegated provider selection to the coordinator. It now denies plaintext input reads. Consumers can pin provider keys or explicitly opt into coordinator selection. The source checks the policy after acquiring its quota lock. Removing trust while a transfer waits prevents its admission. Previously admitted transfers may still release data. A provider that receives a plaintext input can retain it.

The provider previously checked the runtime definition on disk and searched for substrings in Docker’s security options. A daemon started with different runtime arguments or a different seccomp profile could pass those checks. Inventory and pre-execution now verify the runtime reported by the running engine as well as the trusted files and qualification receipt. Tests cover missing runtimes, different paths and arguments, a non-builtin seccomp profile, and conflicting or misleading security option names.

[Verification scope](../evidence/README.md) · [Docker engine information](https://docs.docker.com/reference/cli/docker/system/info/)

## Peer admissions and cash authorization ordering

A source could disconnect after reserving a grant and before reporting a completed send. The coordinator would show only the grant. Upgraded peers persist a signed admission before releasing bytes and retry it across restarts. The coordinator binds the record to the stored grant, source key and authenticated tenant or worker. An admission can arrive after the receiver's receipt. It cannot authorize settlement or replace a missing receipt. The offline verifier checks the signature purpose, transfer ID and payload.

The coordinator previously checked connected-account eligibility and unresolved disputes before acquiring the spending-wallet lock. A later dispute could become visible while the claim waited. The cash claim now locks the wallet first, then checks connected-account eligibility and takes a shared PostgreSQL gate against newly blocking events. Staging, preflight and the last start authorization repeat that check for leased attempts. A later eligibility change preserves terms for work already authorized to start.

Providers can opt into per-asset floors for both CPU and GPU, in addition to their existing global minimum rates. Missing paid asset entries deny that asset when this feature is configured. Official signatures now require a fixed-length lowercase encoding, preventing byte-equivalent alternate envelope representations. [Verification scope](../evidence/README.md)

## Acknowledging peer evidence

A client used to delete a signed source report on any successful HTTP response containing JSON. The coordinator now confirms the transfer UUID, evidence purpose and source signature after committing the report. When a report already exists, the coordinator compares the submitted proof with the immutable PostgreSQL row before acknowledging the retry. New clients retain the local report on a missing or mismatched acknowledgment. Upgrade the server before the peers. Previous clients can read the extended response.

The uploader reads each report through one file descriptor with a 64 KiB cap. It checks the queue name, signed payloads and transfer UUID before submission. If another uploader removes the entry, or the entry is replaced while the request is in flight, the acknowledgment only applies to the original record. These acknowledgments cover coordinator custody of peer evidence. Receiver delivery and independent workload validation have separate proofs.
