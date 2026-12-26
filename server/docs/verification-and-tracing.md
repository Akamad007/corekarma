# Verification, prices and peer diagnostics

Before downloading a result, the consumer retrieves its recorded signed dispatch through the tenant-scoped `GET /v1/attempts/{id}/dispatch` endpoint. It checks the result ticket, task, job, fence, recipient key, input hash, workload identity, parameters and byte limit. It then recomputes the approved transformation from its original input using the signed parameters. Upgrade the coordinator before deploying this consumer. The coordinator's dispatch key remains a trust anchor for the assignment.

## What a receipt establishes

For line statistics and WAV-to-FLAC, the customer's client loads its original input by hash and recomputes the approved transformation locally. The FLAC validator compares the entire deterministic encoding at the requested compression level. Validation precedes file acceptance and billing. A provider that returns another recording or changes one output byte cannot pass this check with the ordinary consumer client. New templates require their own validator. A verified customer signature attests to the customer's acceptance. The coordinator cannot independently see the customer's plaintext.

The network agent authenticates with mTLS. A separate Ed25519 key, owned by the root supervisor, signs the dispatch digest, attempt, fence, ciphertext hash, byte count, boot ID, cgroup and CPU usage. Only an operator can associate this verification key with an enrolled node. A stolen network-agent token or TLS key alone cannot produce an execution signature. Protect the supervisor host and enroll the public key over a trusted administrative channel.

A host administrator can copy a supervisor key, manipulate its meter, or return a correct cached answer. Cooperative peers can sign a transfer they did not perform. A valid output establishes the transformation result. Current evidence provides attribution under these trust assumptions. Selecting `"execution_assurance":"fresh-attested-execution"` rejects the job on this release. It requires a future verified hardware profile. Public, adversarial paid computing has no qualified profile today.

## Register the supervisor key

On the provider, with the same absolute root-owned state directory used in the host configuration, run:

```sh
sudo compute-agent supervisor-key /var/lib/compute-pool > supervisor.pub
```

Check the enrolled node UUID and public key with the provider through an
independent channel. **Docker operators** should [send the public key over
stdin](container-bundle.md#connect-a-provider). The container cannot see
files on your host. For a **native coordinator** with its PostgreSQL
connection configured, run the following command.

```sh
compute-server trust-supervisor "$NODE_ID" supervisor.pub
```

The node must be enrolled first. The command permits repeat registration of the same key. Revoke and re-enroll a node after a supervisor key compromise. Disconnect or drain old agents before a protocol upgrade. Previously accepted charges remain historical. In-flight work lacking the new evidence cannot become newly accepted under the current protocol.

## Trace a job

```sh
compute-cli status "$JOB_ID"
compute-cli trace "$ATTEMPT_ID"
compute-cli trace "$ATTEMPT_ID" --after "$LAST_TRANSFER_CURSOR"
compute-cli usage
```

Job status lists attempts per task, including earlier fences. Use **Inspect attempt** in the dashboard for the recorded details. Trace access requires a scoped consumer credential for the owning account or the assigned provider's account. An administrator can issue a 30-minute read-only trace token with `compute-server token --account OPERATOR_UUID --scope audit --out audit.token`. This grants cross-account trace access by attempt ID. The coordinator logs operator reads. Each trace page uses a consistent PostgreSQL snapshot. Refresh to see later events. Provider machines can run `compute-agent status /path/to/worker.sock` and `compute-agent doctor /path/to/host.json`. Set `RUST_LOG=info` on the two peer services to include attempt and transfer IDs. Use the IDs to correlate local service logs with coordinator records. Issue a separate `metrics`-scoped token for Prometheus.

Each transfer has a UUID. The server persists a signed grant before returning it. The grant specifies the participating peer keys, content type, byte length, digest, tenant, fence and expiry. The sender signs the same grant and queues a local source report. The receiver verifies the data hash and signs the grant. For inputs, the provider supplies both signatures before launch. For outputs, the receiver reports the transfer before decrypting or validating. The registered consumer key also signs result acceptance after validation. Execution metadata and the ledger entry are recorded separately.

| Observation | Interpretation |
| --- | --- |
| Issued grant, no receipts | Transfer was authorized. Delivery is unknown. |
| Source report only | Sender reports handing bytes to its peer stream. Receiver confirmation is outstanding. |
| Both signatures | The authenticated receiver reports receiving the specified bytes and the sender signed the same scope. |
| Received output, no validation | Delivery is recorded. Decryption, semantic validation or final acknowledgement may still be pending. |
| Accepted result and settled hold | The coordinator accepted the current fence and applied the frozen tariff. |
| Old check-in | A peer has stopped reporting, or its coordinator path is impaired. An earlier check-in does not establish current end-to-end connectivity. |

Trace includes server observation times, latest peer check-ins, lease and reconnect deadlines, signed dispatch, publisher review, supervisor evidence, validation signature, pricing and settlement. Server observation times may be later than delivery during a disconnection. Source reports retry from a bounded disk spool. Protect database backups, since job and peer relationships are sensitive. PostgreSQL stores metadata and signed evidence. File contents, decrypted outputs, console output from the workload, secret keys and artifact storage credentials have no trace field. A privileged database administrator can remove records. Independent append-only backups or externally witnessed checkpoints are necessary for stronger operator accountability.

## CPU and GPU prices

CPU pricing uses aggregate workload cgroup microseconds, including sandbox overhead inside the group. A two-core workload that uses 7 CPU-seconds at 30 microcredits per CPU-second costs 210 microcredits. A fractional-core quota reduces the largest plausible bill. The server checks CPU usage against the recorded start time, signed
timeout and CPU limit. It allows two scheduling periods at the edges of
the measured interval. For 10 millicores and above each period is 100 ms.
At 1 to 9 millicores, the period is 1,000 divided by the millicore count,
rounded up to a whole millisecond. The quota stays proportional. For
example, a 9-millicore job receives 1,008 microseconds per 112 ms.
This tolerance affects receipt validation only. Charges use the signed
measurement and the original rate. Update the coordinator before offering
these small allocations. A feasible report can still be dishonest.

A GPU quote has a distinct GPU rate per estimated active second and a separate CPU rate. For example, 7 CPU-seconds at 30 plus 3.5 estimated GPU-active seconds at 400 totals 1,610 microcredits. Five allocated GPU-seconds with 70% compute utilization gives that 3.5 estimate only with full, exclusive, validated coverage. Allocated time is informational. RAM and scratch are included, and transfer has no fee. GPU dispatch and settlement remain disabled pending device isolation and meter qualification. Missing observations cannot create a bill.

Use `compute-cli quote job.json` to inspect the class, both rates, conservative per-attempt ceilings and profile status. A CPU request may specify `quote.hardware_class` as `cpu-any`, `cpu-aarch64` or `cpu-x86-64` as defined by the JSON schema. Each host enforces its own resource caps, minimum rates, profile, organizations, availability and exact image allowlist again at launch. The paid provider must belong to the approved pool. Local emergency stop and lease expiry apply independently of the customer's remaining credit.

## Submissions and retries

Job and schedule creation require a UUID in the HTTP `Idempotency-Key` header. The dashboard keeps its request ID in the tab until it receives a successful response. The CLI defaults to a stable key derived from the submitted definition. Resubmitting identical input reopens the original result. To intentionally run the same definition again, pass a fresh `--request-id` UUID to `compute-cli submit` or `compute-cli schedule`. Accounts default to 10,000 outstanding tasks and 128 saved schedules. The operator may adjust the per-account values in `admission_limits`. A cap permits admission. It does not provide hardware or reserve capacity.

## Verify the trace independently

The verifier lists timely receipts in `confirmed_transfers_on_page`. Both peer signatures can be valid even when their first report reaches the coordinator after grant expiry. Those IDs appear in `outside_grant_transfers_on_page`. PostgreSQL keeps the report and its original observation time, including after a retry. The coordinator checks the delivery deadline again when accepting a result, after waiting for any competing task locks. Until acceptance, a paid attempt can show a held or released reservation and a zero charge.

Save a trace or a page of it locally. Supply public keys whose fingerprints you obtained independently of the trace response.

```sh
compute-cli trace "$ATTEMPT_ID" > trace.json
compute-cli verify-trace trace.json --server dispatch.pub --publisher publisher.pub \
  --supervisor supervisor.pub --consumer peer.pub
```

The verifier checks the publisher approval, dispatch, supervisor record, sender and receiver signatures, signed validation decisions, and accepted CPU charges. The customer peer public key is the iroh/Ed25519 identity used to register the input. It differs from the age encryption public key. Existing peer directories expose the public ID in `address.json`. Read each page indicated by `next_after`. Per-page verification does not prove that a coordinator returned its entire history. Provider check-ins and database observation times are coordinator observations.

A consumer that can contact the coordinator also records a signed reason when decryption, original-input lookup or semantic comparison fails. The trace then shows that receipt and the attempt stays unpaid. Disconnection before that report reaches the coordinator leaves validation unknown.

The coordinator checks the reporting consumer's credential through the commit of the receipt. For an input receipt it rechecks the reporting node's certificate, revocation and owner status at commit. If authorization ends while the write is waiting, PostgreSQL rolls it back. An authorized reporter can still submit a late, signed receipt for audit. The original observation time determines whether it can authorize execution or settlement.

A validation rejection records the recipient's signed reason. An identical submission can be acknowledged again while the task is pending. A conflicting signed reason receives HTTP 422. The trace retains the first accepted rejection for that transfer.

The server timestamps receipt of the signed transfer confirmation in PostgreSQL. The confirmation must arrive during the transfer grant. The consumer can then finish local validation until the attempt's delivery deadline. An acknowledgement retry for an accepted attempt returns the existing decision. Each trace page includes the complete signed delivery proof for the winning attempt, including the database observation time. This keeps the accepted charge independently checkable even when the corresponding grant is on another page.

Protocol 4 records a supervisor signature for confirmed cancellation. The signed receipt binds the enrolled node, attempt, fence and hash of the original manifest. An operator can inspect this record in the attempt trace. A disconnected node can remain unconfirmed after the scheduler fences its work. An accepted execution record also establishes that its supervisor completed cleanup.

### Withdrawing pool access

Run `compute-server pool-member --remove ACCOUNT POOL` on the coordinator. The membership change and the affected attempts' `attempt.pool_withdrawn` events commit together. A stopped attempt appears as `cancel_requested` until a supervisor confirms termination or its lease expires. Membership changes leave previously accepted results intact.

Input ticket issuance holds the authorized attempt row until the signed grant is recorded. Only a leased attempt still inside its launch window can get a fresh input ticket. An encrypted result ticket also expires by the consumer's signed read deadline. Inspect the issue record and both peers' receipts to distinguish an issued ticket from a confirmed delivery.

A peer can use an already issued ticket until its signed expiry. A transfer already admitted can finish within its transport timeout. A provider that already received a launch grant may start during its short validity window before learning of withdrawal. A connected honest provider processes the stop request. A disconnected honest provider is bounded by its local watchdog. These limits matter when deciding which providers may receive sensitive inputs.

Peer processes log `denied_peer_datagrams` locally on the first drop and at powers of two. A retransmission or path probe can increment the counter. A confirmed file delivery still requires the signed transfer receipts. The coordinator sees approved transfer metadata. The peer's local route policy and private relay CA are configured on that machine. [Peer network qualification](security-remediation-2026-12-01.md#peer-transport-destinations)

## Inspecting fractional CPU charges

A paid `cpu-v2` trace contains a `cpu-settlement` record. Save the trace with `compute-cli trace "$attempt" > trace.json`. Verify the page against the four independently obtained public keys. Then inspect the fields covered by the coordinator signature.

```sh
compute-cli verify-trace trace.json --server server.pub --publisher publisher.pub \
  --supervisor supervisor.pub --consumer consumer.pub
jq '.evidence[] | select(.kind == "cpu-settlement") | .evidence.payload | fromjson' trace.json
```

The dispatch fixes the rate and asset. The execution receipt supplies `cpu_us`. The settlement receipt includes the provider account and both fractions in millionths of a micro-unit. Check that `charge × 1,000,000 + carry_out = cpu_us × cpu_rate + carry_in`. Two consecutive accepted settlements on the same consumer, provider and asset should have matching outgoing and incoming fractions. Concurrent jobs may settle in a different order from their start times. A pair of receipts alone cannot establish that a coordinator disclosed every intervening settlement.
