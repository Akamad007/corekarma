# Peer transfers, usage and recovery

[Start here](../README.md#start-here) · [All workflows](../README.md#find-your-workflow) · [Feature list](../FEATURES.md)

## Connectivity

### Which ports need to be reachable?

| Path | Firewall and bandwidth requirements |
| --- | --- |
| Coordinator HTTPS | Each client connects outbound to the coordinator's configured TCP port, commonly `9443`. The server must accept those connections from the approved network. |
| Direct results on the LAN | An authorized peer must be able to reach the other peer's QUIC UDP socket. The Docker LAN configuration publishes UDP `49152` by default on the selected private interface. If a host firewall blocks that socket, allow only the other trusted peer's IP on the configured UDP port. Either peer can initiate the connection. Result bytes use the clients' links. |
| Direct results with a remote coordinator | Both clients still need a permitted UDP path to each other. A remote coordinator can authorize that transfer, including one between peers on the same LAN. The default client keeps public peer routes disabled. |
| Separately configured HTTPS relay | Both peers initiate outbound HTTPS to the same operator-managed relay, so the relay path requires no inbound client ports. The relay receives and forwards the encrypted result bytes. Allow only the relay's configured HTTPS port on the approved network. |

Keep router port forwarding off. The standard private installation uses direct
peer transfers. The optional relay is a separate service, tested in isolation.
The CoreKarma coordinator has no built-in HTTPS relay. Without a configured
relay, if both direct directions fail, the client reports the failure and the
provider retains the result until its pickup deadline.

### Configure private routes

On the private LAN, the requester shares its temporary UDP addresses with the
coordinator when requesting a result. The coordinator gives the worker a signed
invitation for that exact transfer. Either peer can initiate the authenticated
QUIC connection, and the first usable connection carries the resumable download.
The client leaves router port mapping disabled and keeps existing firewall
rules. Both peers still apply their local IP allowlists. If neither direction
works, the download reports that a direct connection is unavailable and the
result stays on the worker until its retention deadline.

The default network scope, `private-lan`, allows a coordinator on loopback, RFC 1918 IPv4, or IPv6 unique-local addresses. The client checks every DNS answer for each new connection. Mixed private/public answers and cloud service addresses are rejected. Configure the exact permitted peer IPs in `POOL_ALLOWED_PRIVATE_PEERS` on both machines. Docker Compose fixes this scope and uses direct peer connections. Bind the coordinator to its private interface and restrict inbound traffic with your host firewall. Keep port forwarding disabled on the router.

For a separately managed native installation that previously enabled external routes, the operator must now set `POOL_NETWORK_SCOPE=operator-routes` explicitly before using public IP exceptions, public route discovery, or an operator relay. Existing peer pins, deny lists, transfer permits, and TLS authentication still apply in that profile.

Both the agent and consumer use authenticated QUIC. Direct connections reveal the peer address to the other participant. Each machine checks outgoing peer datagrams, including retries and paths learned after a handshake. It also filters addresses advertised to the other peer. Automatic router port mapping and captive-portal requests are disabled.

| Local setting | Effect |
| --- | --- |
| `POOL_ALLOWED_PRIVATE_PEERS` | Comma-separated exact IP exceptions. List the authorized peer IP for a LAN transfer. An exception covers UDP ports at that IP. Special-use destinations such as link-local metadata remain prohibited. |
| `POOL_DENIED_PEER_NETWORKS` | Comma-separated canonical IPv4 and IPv6 CIDRs. Denials take precedence over IP exceptions. Include custom NAT64 prefixes, internally routed public address space, and control-plane networks where applicable. |
| `POOL_PUBLIC_PEERS` | Defaults to `deny`. Direct transfers require explicitly listed peer IPs. An operator can opt into public routes with `allow` under `operator-routes`. The client also excludes observed on-link networks, including publicly numbered subnets, unless the administrator pins an exact IP. |
| `POOL_PEER_BIND` | Optional socket address. The same-machine demo uses `127.0.0.1:0` and an exact `127.0.0.1` peer exception on both ends. |
| `POOL_RELAY_URL` | Optional locally managed HTTPS relay origin. Both participants configure the same relay when direct NAT traversal is unavailable. The relay forwards encrypted packets in transit. |
| `POOL_RELAY_CA` | Optional path to a PEM CA bundle for a private relay. When set, the relay must chain to that bundle and present a certificate valid for the configured hostname or IP. |
| `POOL_RELAY_IPS` | Required for a relay URL with a hostname. List the exact locally approved IP addresses. The client retains the hostname for TLS and uses these addresses for relay connections and probes. An IP literal in the URL already pins its address. |

Restart the peer after changing local settings or rotating relay addresses. Invalid settings fail at startup. A relay hostname configured by an earlier installation needs its IP pins on upgrade. Drops appear in the local log as `denied_peer_datagrams`. This counts packets, including retries. Interface topology changes reach the client asynchronously through the operating system. A provider that requires an invariant across route changes can use `POOL_PUBLIC_PEERS=deny` with exact IP exceptions and an independent host firewall. Public Internet NAT behavior still needs a two-site qualification. [Transport provenance and verification](../vendor/README.md)

## Peer settings

Each peer applies its own outbound traffic budget before sending any artifact bytes. A ticket can be spent once. A failed transfer consumes its reservation, and a retry needs a fresh ticket. By default a peer can serve 256 MiB and 512 tickets per UTC hour. To change the limits, place a private `peer-limits.json` in that peer's state directory, for example `{"bytes_per_hour":67108864,"grants_per_hour":128}`. Use `compute-cli --peer-dir PATH peer-status` for the current reservations and count of unsent source reports. These limits apply to CPU and GPU input/output transfers independently of compute prices. A consumer serving thousands of input shards must size its local budget accordingly.

Consumers choose which providers can receive plaintext inputs. Obtain each provider’s peer public key through an independently trusted channel. On an enrolled node this is `peer/peer.pub` under the agent identity directory. Supply the files together to `compute-cli peer-trust`. The command atomically replaces the local list and takes effect for subsequent transfer admissions while the peer is running. An empty list or missing file denies input reads. Run `compute-cli peer-trust` without arguments to withdraw all input trust. Already admitted transfers may finish. Input grants also bind the consumer’s age recipient. The supervisor checks the signed input evidence against the dispatch attempt, tenant, fence, input digest and result recipient.

**Upgrade existing consumer peers before submitting work.** Existing JSON arrays of trusted provider IDs remain valid. Consumers who previously relied on a missing file must select providers. A consumer who wants the coordinator to choose any authenticated provider can opt in with `compute-cli peer-trust --delegate-to-coordinator`. This gives that coordinator the ability to direct registered plaintext inputs to a peer it selects. Use `compute-cli peer-status` to inspect the effective local mode and pin count. To exercise the trust commands with temporary local keys, run `sh scripts/check-peer-trust.sh` with the built CLI on your path.

When `compute-cli peer-serve` starts, it authenticates to the coordinator before serving grants. It retries transient connection failures and temporary HTTP responses with delays from one to thirty seconds. An invalid API credential requires operator action. After startup the peer refreshes its address and sends transfer confirmations independently.


## Local transfer and price controls

Upgrading the Ubuntu package preserves the administrator’s local sharing
policy. **Credit sharing disabled** under **This machine** means the
policy does not allow contribution credits. To opt in, the machine
administrator can edit `/etc/compute-pool/policy.json` with `sudoedit`
and add `contribution` to `assets`. Set `paid_cpu_meter` to `cpu-v3`
for CPU contribution. For a qualified NVIDIA provider, review the
[separate fixed GPU result opt-in](../workloads/gpu/README.md#verified-result-credits).
Keep the existing pool, account, workload, resource, and sharing-hour
limits. Review **Allowed jobs** in the client before resuming.

The supervisor independently rejects a signed exchange attempt if its CPU and GPU ceilings exceed the signed budget or the provider would earn on its own job. The CPU and GPU rates apply to separate meters. GPU execution still requires qualification.

A missing `trusted-input-receivers.json` denies plaintext input transfers. An unreadable, malformed or symlinked policy, bandwidth limit or usage record denies the transfer. Replace local policy files atomically to avoid a gap during updates. A `STOP` or `PAUSE` directory entry, including a dangling link, prevents new work. The watchdog also observes `STOP` during execution.


For new CPU contribution jobs, select `cpu-v3` in both the local `paid_cpu_meter` field and the job quote. The minimum is one credit per fully accepted job, divided across tasks. Each task pays the higher of its share and measured usage. Fractions above the floor carry forward between the same payer and provider. Legacy signed work keeps its original terms.

[The paid CPU job example](../examples/cpu-credit.json) requests 30 microcredits per aggregate CPU-second with a one-credit cap. In a trusted private pool with [credit dispatch enabled](../README.md#what-a-cpu-job-costs), choose **Contribution credits** in the job builder. The provider's local policy must allow the consumer, pool, asset, and `cpu-v3` meter. Cash-funded execution remains disabled.

Providers who accept both contribution credits and purchased USD can set different minimum CPU and GPU rates for each asset in their local policy. For example, this field quotes microcredits or millionths of one USD per measured resource-second.

```json
{
  "asset_rate_floors": {
    "contribution": {"cpu": 30, "gpu": 400},
    "purchased-usd": {"cpu": 12, "gpu": 250}
  }
}
```

The provider must also list each accepted asset in `assets`. When `asset_rate_floors` is present, omitting a paid asset denies it. Global floors still apply. A CPU job checks the CPU floor alone. A GPU quote must meet both floors. These GPU controls are admission policy. GPU activity billing requires a qualified device and attribution profile. [Fixed vector results](../workloads/gpu/README.md#verified-result-credits) require separate opt-in and both time rate floors at zero. Policies without the field keep their existing nonnegative global floors. Upgrade the coordinator before sending a policy with the new field.

## Inspect client logs

Both binaries send structured events to stderr. Leave stdout separate for CLI
results and MCP frames. The default level is `info`. For one native command,
set `RUST_LOG=debug` to include retry delays, coordinator rejection IDs and
authorized MCP tool names with elapsed milliseconds. For example, run
`RUST_LOG=debug compute-cli validate examples/cpu.json` from this checkout.
Set `RUST_LOG=warn` to reduce output. The client filters out third-party log
targets even at `trace`.

| Where | Read recent events |
| --- | --- |
| Desktop kit on macOS or Linux | Run `. ./docker-local.sh` then `local_compose compose.yaml logs --tail 50 client` in the kit directory |
| Docker provider | Use the [provider kit log command](../PROVIDER-DOCKER.md#inspect-or-stop) with the original pool settings |
| Native Linux provider and supervisor | `journalctl -u compute-pool-agent.service -u compute-pool-helper.service -n 50` |

Start with `reported worker admission`. A block such as `low_disk` or
`local_pause` prevents new work. Match `attempt` across the worker and
supervisor. A dispatch can pass policy before the runtime starts. Look for
`workload started`, then `execution proof saved`. A local termination event
confirms cleanup and can follow either success or failure.

Use `transfer` to match the peers. A completed send can still be waiting for
consumer verification. Check for `coordinator confirmed result delivery` on
the consumer and use the coordinator statement for settlement. Repeated
background failures such as `prepare_work` log at counts 1, 2, 4, 8 and so on,
then once on recovery. These counts do not change the retry limits.

For a rejected request, give the operator the HTTP status and request ID if
shown. The client recognizes a fixed set of coordinator error codes. It
omits the request URL and server message from these errors. A response
schema error means the client could not interpret the reply. Check the job
or saved submission before retrying a change.

Keep logs private. Operational events omit credentials, paths, peer keys,
payloads and free-form errors. Command output and terminal error reports can
contain private values. Never post a full terminal transcript.

## Debug an interrupted peer transfer

Run `compute-cli --peer-dir PATH peer-status` on the sender. Use these counts when a download stalls.

| Local field | Meaning |
| --- | --- |
| `admission_reports_pending` | Signed admissions awaiting coordinator acknowledgment |
| `source_transfers_unconfirmed` | Admitted grants with no finalized local send report |
| `source_reports_pending` | Completed local send reports awaiting coordinator acknowledgment |

Before sending the first payload byte, the source saves the grant, reserves its local budget and persists a separately signed admission. A crash can occur before the admission is durable. No bytes can have been sent by this implementation at that point. The restartable uploader keeps unacknowledged admissions until the coordinator accepts them. Its queue holds 2,048 records. The combined starts and completed-report queue also holds 2,048. Either full queue blocks new transfers. Cache maintenance prunes interrupted local starts after 24 hours. Both endpoints enforce the earlier of the signed expiry and the local 20-second limit.

The uploader keeps a signed report until the authenticated coordinator returns the same transfer UUID, evidence purpose and source signature. A lost response, an older coordinator that returns only the UUID, or an acknowledgment for a different report leaves the local record pending. Upgrade the coordinator first when rolling out this change. Restarting a peer retries pending records. PostgreSQL deduplicates a retry even if the original acknowledgment was lost. A transfer with both a local admission and a completed send needs two acknowledgments.

Admission and completed-send reports are retried independently. Each queue takes up to 32 records per sweep and sends up to two at a time, with a 10-second acknowledgment deadline per request. Other records can still upload if a report is damaged, rejected or slow. A connection failure or a coordinator rate-limit response leaves the remaining records for a later sweep.

Run `compute-cli trace ATTEMPT_UUID` for the coordinator's view. `source_admission` means the source admitted the read. A sender can fail immediately afterward. `source_report` means it handed the complete payload to its transport. `confirmation` includes the receiver's separate signed receipt. A missing report can mean the source is offline. Old transfers can have a valid delivery receipt and no admission record. The coordinator stores each report's observation time and the signed grant scope. File contents stay with the peers.

## When providers remove results

Collect outputs within 24 hours. A new authorized pickup can extend the
window for another day, up to 72 hours from storage. Use the job's delivery
deadline. A file still on the provider after that deadline cannot be fetched
with an expired permit.

While the agent runs, it checks up to 32 eligible results per minute with
the coordinator. After the first day it removes a result only when the
coordinator confirms that all matching pickup windows have closed. A
repaired file gets checked again before removal. Backlogs and outages can
delay cleanup.

At 72 hours the peer stops serving the result and removes it on the next
successful local sweep, even if the coordinator is offline. A powered-off
machine resumes cleanup when its peer service restarts. These rules apply
to provider ciphertext. They leave your registered inputs and saved
downloads alone.

## Recover from a storage limit

A volume can have free space even when a cache is full. The dashboard
returns HTTP 507 for these failures. MCP reports the same codes.

| Code | What to check | How to retry |
| --- | --- | --- |
| `input_storage_full` | Disk space or user quota on the client volume | Make room for the input plus 64 MiB, then register the same input again. |
| `input_cache_full` | Peer files in `blobs/`, up to 256 MiB or 4,096 files | Reuse a matching registered input or archive inputs you no longer need. |
| `result_storage_full` | The message names the downloads limit or the disk problem | Free space or archive older downloads. Resume the original pickup before it expires. |

The `downloads/` folder has its own 256 MiB and 4,096-file limits. Existing
matching files can be reused at the limit. The hourly transfer budget is
separate. Waiting for that budget to reset cannot free storage.

Before moving files, export and verify copies, then stop the client. Only
archive `blobs/input-<account>-<digest>` files once all dependent schedules,
jobs and result checks are finished. The submitting peer needs the original
input to verify a result. Moving a saved download removes local access to
that copy. Preserve keys, receipts, result blobs and partial transfers.
Restart the same client with its original volume.

## Resumable result downloads

Current peers negotiate a result transfer that uses 64 KiB chunks over authenticated QUIC. The receiving client saves complete digest-checked ciphertext chunks in its private state directory. A disconnect triggers up to two fresh-permit retries. Running the same download again can resume after a process restart. The source checks the saved prefix before sending its suffix, and the receiving client verifies the complete artifact against the coordinator's signed hash. Decryption, workload-specific validation and delivery confirmation still happen before settlement. Both peers log how many bytes were resumed and transferred. With updated peers and coordinator, both sides also sign the resumed offset and the ciphertext prefix and suffix digests. The coordinator keeps those receipts without the ciphertext. `compute-cli trace` and its verifier expose the recorded ranges. An older peer can still complete delivery using a legacy receipt without these fields. Upgrade all coordinator replicas before rolling out the peers. The range describes the completed transfer under that permit. Earlier partial sends can appear as admissions without a completed receipt.

The per-artifact limit remains 8 MiB, including encryption overhead. Older peers can use the original whole-artifact transfer during an upgrade. Upgrade both peers to use resume. Each retry uses a fresh single-use permit and the provider conservatively reserves the whole artifact size against its local egress budget. The consumer keeps up to 32 partial results. Cache maintenance removes empty checkpoints after a transfer stops and removes idle checkpoints after 24 hours without progress. If all slots are occupied, a new download can still finish using verified chunks in memory. An interruption on that download requires restarting it from the beginning.

A large batch can contain many independent results. Each must fit the limit
above. For example, the [1 GiB transfer test](../CONTRIBUTING.md#run-a-1-gib-peer-transfer-test)
uses 129 separate results. The client cannot collect a single 1 GiB output
or automatically split and reassemble one. For large batches, plan for the
provider’s hourly transfer budget and the desktop’s local download limit.

Before relying on two machines, [test a private peer pair](../CONTRIBUTING.md#test-a-private-peer-pair).
An HTTPS login only proves access to the coordinator. Result pickup also
needs a direct UDP route to the provider. Our [latest pair test](../evidence/README.md)
passed on isolated Linux networks. The physical Mac and Ubuntu run timed out.

## Export one job as an archive

Use the native Linux CLI on the machine that still has the submitting peer's
keys and original inputs. Keep its peer directory and submission credential
configured as in [the first CPU job](jobs.md#submit-a-cpu-job-and-see-the-result).
One job can have thousands of tasks. Supply its job ID, even if you submitted
the job as part of a larger batch.

Check that every task has a result. Collect pending deliveries before
their pickup windows close. Use
a new private directory on a local filesystem that supports hard links.
Replace the example job ID. This example allows an archive up to 2 GiB.

```sh
job=JOB_UUID
compute-cli status "$job"
mkdir -m 700 "export-$job"
compute-cli export-results "$job" "export-$job" --max-mib 2048
tar -tf "export-$job/results.tar" | head
sha256sum "export-$job/results.tar"
```

**This command confirms new deliveries.** Each verified task can settle
its charge under the original authorization even if a later task fails.
`--max-mib` limits local archive bytes including headers and padding. It
does not change the spending cap. Keep room for a 64 MiB free-space floor
and the peer's temporary encrypted chunks.

The client checks all tasks before requesting transfers. For a pending
delivery, it downloads the result, recomputes the expected CPU output and
syncs the file and checkpoint to disk before acknowledging delivery.

**Provider offline or pickup expired?** For an accepted task, the CLI first
looks for a copy collected by the dashboard or MCP on this same peer.
It checks the account, signed dispatch and recipient, then recomputes
the output from the original input. A matching copy needs no new transfer
or acknowledgment. You still need access to the coordinator. A file copied
into the downloads directory by hand lacks the required local record.
If verification fails, the client can request a fresh delivery only while
the provider copy is available.

The final `results.tar` contains `index.json` with job, task and attempt IDs
and **ciphertext** hashes, followed by numbered JSON or FLAC files. Compare
the last command's digest with the CLI's **archive** SHA-256. Protect this
directory because both partial and finished archives contain plaintext.

If interrupted, rerun only the `export-results` command in the same
environment. Keep the hidden staging file and signed `export.json`.
The client verifies the saved prefix and skips confirmed entries. If the
last verified result was saved but confirmation failed, the client can
resend the original signed receipt even with that provider offline. Retry
before the delivery deadline. You still need the coordinator and any peers
holding results you haven't collected. Older checkpoints without a receipt
may need a fresh transfer.

If the size limit was too small, raise it on retry. A different account,
changed task list, damaged checkpoint or conflicting output stops the
export. Keep the old directory for recovery.

The archive is built locally from independent outputs. The encrypted
8 MiB limit still applies **per task**. The browser and MCP retain their
existing pickup flows. They cannot choose filesystem destinations through
this command. See [archive test coverage](../CONTRIBUTING.md#test-large-job-archives).

## Look up a test payment

Use `compute-cli payment-status order ORDER_UUID` for a purchase and `compute-cli payment-status operation OPERATION_UUID` for a refund or withdrawal. These commands read the account's saved amount and state. They work while the Stripe adapter is offline.

## Shared Ubuntu listener

When Ubuntu both shares compute and requests work, its provider may already
own the only UDP port reachable from a second machine. A managed Ubuntu
client first tries a direct download. If that route is unavailable, the
requesting app can ask the running agent to receive the encrypted result.
Keep the agent running and retry **Download** on the original job.

The local handoff uses `/run/corekarma-pickup/receiver.sock`. The agent checks
the caller's kernel UID against the configured operator. The app checks the
agent UID and the configured coordinator key. It requests a fresh ticket for
the listener and signs the request with the original owner's key. Only the
expected remote peer and transfer ID can supply bytes. The agent cannot be
instructed to connect to a host, open a file or execute a command through
this interface. The requesting app checks the signed receipt and ciphertext,
decrypts and validates the result locally, then confirms delivery to the
server. Partial downloads on different listeners have separate checkpoints.

This requires a reachable private provider address and matching server keys.
The client leaves firewall rules unchanged. If both routes fail, preserve
the original input and recipient keys and retry while the output is retained.
