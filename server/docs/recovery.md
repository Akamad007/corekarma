# Disconnection and recovery

When the coordinator verifies a signed supervisor receipt confirming that a task stopped, the task can be fenced and retried on the next recovery pass. An eligible replacement can start before the reconnect deadline. A silent worker still gets the configured reconnect grace, and a cancelled job stays cancelled.

On a new launch the Linux helper records two limits against time since boot, one for reconnect grace and one for the provider-approved task duration. Preparation after this point consumes that duration. Docker creates the container stopped. Before starting its immutable ID, the helper arms the systemd timer and guard, attaches the streams, reloads provider policy, and checks both deadlines. A crash during preparation can leave an unstarted container for restart reconciliation. Heartbeats can extend the reconnect deadline up to the original runtime cutoff. Drain the provider before replacing a running helper. Older journals remain readable.

PostgreSQL owns each task's current fencing counter, each attempt's hard deadline and reconnect deadline, and the immutable accepted result reference. A provider heartbeat is authenticated by its node certificate. The server grants renewals only for the current, authorized attempt. The default reconnect grace is 180 seconds. Set `POOL_RECOVERY_SECONDS` to an integer from 120 through 300 before starting the server. The hard runtime limit still applies during the grace period.

The job view shows **Waiting for provider** when an assigned machine has gone 30 seconds without checking in. Task details show the last recorded contact and the effective reconnect deadline. The machine may still be executing locally during that time. A fresh check-in clears the warning on the next refresh while the current attempt is still assigned.

The client uses a root-owned filesystem journal with exclusive per-attempt directories and atomic lease-file replacement. The network-facing process needs neither a database nor Docker access. A separately launched systemd guard observes a monotonic local deadline. A second transient timer enforces the hard limit. The supervisor survives loss of the network-facing process. A completed output and receipt are retained for retransmission after a disconnect.

The agent renews running leases independently of stop reconciliation. A slow stop confirmation can leave capacity reserved on that machine until the coordinator receives its signed receipt. Other running attempts continue to request renewals while cleanup retries.

The agent also replays saved results and termination receipts independently of dispatch polling. It only replays journals with confirmed local termination. Up to four saved reports can upload at once. The agent checks for new reports as slots become available, even while other requests are still running. Failed attempts back off independently from two seconds to a maximum of one minute between retry opportunities. An agent restart resets these timers and retries the durable journals. A damaged journal remains available for inspection, and unacknowledged journals still count toward the machine's local capacity limits. Update the agent and local supervisor together before resuming a drained provider.

If the grace expires, a PostgreSQL transaction fences the old attempt, records unconfirmed termination, and queues the same logical task with the original inputs for another eligible node. Capacity on the missing node remains occupied pending reconciliation. The first infrastructure relocation is allowed even with zero workload retries. Additional relocations are bounded by the retry allowance. A replacement gets one bounded start window. With no compatible second node it waits and eventually expires. Old results cannot replace the accepted output. Owner-only jobs have no financial postings. Expiry releases private credit holds in the same transaction.

Once the coordinator records a finished attempt, its encrypted output stays on the provider for the result pickup window. Missing provider heartbeats leave its fence and pickup deadline in place. The consumer can resume pickup if the provider comes back before the window closes. If the window elapses, the result expires as `completed_uncollected` and the coordinator releases any remaining hold at zero charge.

Restart means replay from immutable inputs for the supplied workloads. A provider restart during execution entails a new take if the original sandbox cannot continue. Process-memory migration and application checkpoints require a separate workload-specific contract.

The PostgreSQL integration test uses two concurrent reapers and advances a disposable row's deadline to test the grace boundary without sleeping. Full host-loss tests and database tests are recorded separately.

The consumer peer refreshes its private rendezvous address under its existing peer identity. Inputs registered before a consumer restart remain fetchable after its UDP port changes.

During result pickup, the consumer retries the same signed transfer report or final acknowledgement after a temporary control-plane failure or an interrupted HTTP response. It sends at most three requests per report. A retry preserves the transfer ID and original signed payload. The coordinator checks the original observation and delivery deadlines and settles at most once. If the consumer exits or the retry limit is exhausted, repeat the download command to resume pickup while its window remains open.

The coordinator checks up to 128 expired leases at a time. It orders them by the earlier of the hard runtime deadline and the reconnect deadline. A locked attempt is revisited on a later pass, when the coordinator checks its current deadline and fence again.

The start deadline still limits launches while the queue is being cleaned up. The coordinator records expiry in batches of up to 512 initial tasks and 512 retries per scheduler pass. When another transaction holds a task lock, expiry skips that task and revisits it on a later pass. During a backlog, a task can still appear queued until cleanup reaches it. A GPU overflow retry that misses its start deadline is recorded as failed with a retry-deadline reason.

## Signed cancellation and provider ownership

In protocol 4 the coordinator sends a signed stop order for the exact manifest. The network agent forwards it to the local supervisor. A launched attempt must have an owned journal. Before confirming termination, the supervisor removes its container and checks its recorded cgroup. The container carries the enrolled node ID, attempt ID and a random owner value generated locally before launch. The cgroup journal records its Linux boot ID, filesystem device and inode when the supervisor creates it. Lease expiry writes to that verified group's `cgroup.kill` control, then retries container cleanup until Docker confirms removal. A Docker outage can delay removal of the container record. The guard can still stop the owned process tree through the kernel. [Linux cgroup v2 documentation](https://docs.kernel.org/admin-guide/cgroup-v2.html)

If the stop arrives before local launch, the supervisor durably records the cancellation. A delayed dispatch for that attempt fails its journal check. Repeating the stop returns a receipt for the same manifest and fence. PostgreSQL verifies the receipt with the operator-pinned supervisor key and records the confirmation once. A server-requested cancellation and a fence issued during an outage remain visible independently of confirmed termination.

Launch-time sandbox inspection runs before the shared journal lock and has a three-second deadline. Signed cancellation and completed-attempt recovery can use the journal during that inspection. Before reserving resources, the supervisor checks the current local policy, the launch deadline, and any recorded cancellation for the attempt.

The lease journal binds the signed expiry to Linux boot ID and uptime. Each update is atomic. Reordered heartbeats leave the newest valid lease intact, and a wall-clock correction cannot add more uptime than the signed extension. The guard rejects evidence from a previous boot.

### Recovering completed attempts

If Docker or the qualified CPU runtime cannot be verified, the agent withdraws its offer using an authenticated admission report. Fleet can show **Recent check-in** alongside **Runtime unavailable**, with separate timestamps for the gate update and the last capacity report. Previously reported inventory remains visible for diagnosis. Machine Console shows the local readiness check that failed. A fresh qualified poll is required to offer capacity again. This report leaves existing lease and termination handling in place.

The continuously running agent submits signed hardware evidence in a separate loop, including during a sandbox outage. Operators can review that evidence while the machine is unavailable. The machine must complete a qualified poll before it can receive work.

Local sharing commands acknowledge the saved state before the Machine Console checks runtime readiness again. Stop remains available during that refresh. The stop acknowledgment means admission is closed. Follow the individual attempts for termination confirmation. MCP callers can use `pool_machine_status` to check runtime readiness after a control command.

Upgrade the coordinator before the worker to see this status during a runtime outage. On an older coordinator the last-known offer may remain visible until its normal freshness deadline. The worker will still stop requesting assignments until readiness is restored.

For owner-funded work, the quote and queued job details can show a recent runtime failure in the selected pool when no qualified owner offer is current. The message directs the owner to local Diagnostics and leaves each task’s start deadline visible. A previous capacity report identifies the pool. The coordinator still checks workload compatibility and available resources at dispatch.

After a supervisor restart, local recovery and the Machine Console can open while the worker reconciles old runtime resources. During that period the coordinator shows **Reconciling local attempts** and queues new work. The worker also checks this gate when a signed launch arrives. Admission reopens automatically when earlier attempts are confirmed terminated and their resource records are readable. Older coordinators show the worker as paused during recovery.

Container and cgroup cleanup holds ownership of one attempt while Docker responds. The supervisor can report and acknowledge other completed attempts during that wait. Cleanup still requires confirmation before the affected attempt releases capacity.

If an unexpected entry appears in the provider’s attempt directory, the supervisor preserves it and continues reporting recognized attempts. It refuses new launches while it cannot account for all local reservations. Machine Diagnostics distinguishes unreadable entries from acknowledged attempts that are still waiting for the replay window to close. Use supervisor logs to inspect individual recovery errors. Preserve the original records for reconciliation.

The provider's local cleanup runs independently of the coordinator. It removes cancellation markers after confirmed termination and purges result ciphertext from the journal and peer cache when it reaches its three-day hard limit. Damaged proofs are kept for investigation. An unexpected cache entry is left in place and can block new cache writes until resolved. Already stored, valid results remain available for authorized pickup.

The supervisor persists the encrypted output before it atomically publishes the signed completion proof. After restart it verifies the proof and binds it to the local manifest and fence. If an older journal has a complete proof and a partially written legacy completion file, the supervisor can still report the original signed receipt. If execution terminated before a proof was committed, the supervisor removes the incomplete output and sends signed termination evidence for retry handling.

After the coordinator acknowledges the receipt, the supervisor removes the journal copy of the ciphertext. The attempt remains recorded until its launch window closes, so an old dispatch cannot launch again. For a disposable restart check, run `sh scripts/check-provider-journal-recovery.sh` after the native paid CPU demo with the same instance, port and disposable environment. The check uses an already accepted result to reproduce the interrupted journal write and compares both wallet balances before and after replay.

When a valid completion proof survives but the encrypted result is missing or damaged, the provider first checks its tenant-scoped cache against the exact signed hash and length. A verified copy can still be served. If both copies are gone, the supervisor signs a result loss report and the coordinator records it in the attempt trace. Open, unaccepted attempts release their hold and can retry on another provider within the existing relocation allowance. If acceptance already committed, the pickup window closes and the original settlement is preserved. `compute-cli verify-trace` verifies the signed loss report. Definite file loss and digest mismatch trigger this path. Unreadable files or unexpected filesystem entries leave recovery pending for operator investigation.

With a matched coordinator and provider build, run `sh scripts/check-provider-output-loss.sh` in the disposable native paid CPU demo to check recovery with and without a surviving cache copy. Upgrade the coordinator first so it recognizes signed loss reports.

With a valid journal copy and a damaged peer-cache copy, the provider replaces the cache file atomically using the verified journal bytes. It keeps the earlier observed storage time and leaves an expired copy deleted. A replay of the exact signed completion can shorten pickup if the provider reports that earlier timestamp. Later retries preserve the shorter deadline. If the first completion report arrives with an already expired storage window while the lease is valid, the coordinator records the execution as uncollected and releases the hold without a delivery charge.

Run `sh scripts/check-provider-cache-repair.sh` in the disposable native paid CPU demo to verify that a consumer can download the repaired result and the original settlement stays intact. In a fresh copy of that demo, `sh scripts/check-result-retention-replay.sh` verifies the shortened window through the node's authenticated connection.

### Upgrading from protocol 3


Drain providers using the existing binaries. Confirm that their running attempts have terminated and their outputs and receipts have been delivered. Stop the old agents and helpers, apply the coordinator migrations and deploy both protocol 4 binaries before resuming. The previous release lacks the new local ownership and boot-bound lease records. A machine that was offline during the drain must reconcile using its previous helper before switching. Preserve its state directory and the registered supervisor key throughout.

## Credential expiry during recovery

A provider's TLS connection can survive past its certificate expiry. The coordinator reads the expiry from the certificate that authenticated the connection. At each grant it checks the node, its owner, the certificate fingerprint and the database clock after acquiring the relevant locks. A certificate replaced by rotation can authorize ordinary requests during its 15-minute overlap, bounded by its own expiry. A still-valid previous certificate can retrieve the public certificate for the same pending rotation and CSR. Starting a different rotation requires the current credential.

A refused heartbeat leaves the last accepted watchdog deadline in force. Reconnect with the current identity before that deadline. If an enrollment token expires while the coordinator is waiting to register the node, the transaction rolls back. Request a fresh enrollment token before retrying. For a consumer operation rejected at its deadline, refresh the scoped token and retry with the original submission or payment operation ID.

Successful grants already released to peers have their own signed deadlines. Operators should keep coordinator and PostgreSQL clocks synchronized. A host administrator can still alter their own machine. The authorization check uses the database wall clock and the leaf presented to rustls. [PostgreSQL clock functions](https://www.postgresql.org/docs/18/functions-datetime.html) · [rustls peer certificate API](https://docs.rs/rustls/latest/rustls/struct.CommonState.html)


Restore `cpu_tariff_carry`, `attempt_evidence`, holds, journals, transfers and wallets from the same PostgreSQL snapshot or recovery point. The first paid `cpu-v2` acceptance creates a carry for that consumer, provider and asset. Migration 0017 starts new carry accounts at zero. Previous `cpu-v1` charges retain their historical rounding. A partial restore of wallets without the carry and settled receipts would change the next charge.
