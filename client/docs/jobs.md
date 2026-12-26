# Run and collect jobs

[Start here](../README.md#start-here) · [All workflows](../README.md#find-your-workflow) · [Feature list](../FEATURES.md)

## Submit a CPU job and see the result

Build the tools and configure a consumer credential from your pool operator:

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
export POOL_URL=https://localhost:9443
export POOL_CA=/path/to/ca.pem
export POOL_TOKEN_FILE=/path/to/consumer.token
export POOL_PEER_DIR="$PWD/.pool-peer"
compute-cli peer-init
# Obtain each enrolled provider's identity/peer/peer.pub from its operator.
compute-cli peer-trust /path/to/provider-a/peer.pub /path/to/provider-b/peer.pub
compute-cli peer-serve
```

Leave the peer service running. In a second terminal with the same environment:

```sh
compute-cli catalog
compute-cli put examples/input.txt
compute-cli validate examples/cpu.json
compute-cli quote examples/cpu.json
compute-cli submit examples/cpu.json
compute-cli status JOB_UUID
compute-cli status JOB_UUID --after TASK_UUID
compute-cli get CIPHERTEXT_SHA256 ./result.json
compute-cli jobs
compute-cli jobs --after JOB_UUID
compute-cli usage
compute-cli usage --after ATTEMPT_UUID
```

`status` lists up to 100 tasks in shard order. If `next_after` is present and non-null, pass it to `--after`. The dashboard offers Previous tasks and Next tasks for large arrays.

`jobs` and `usage` list up to 100 records at a time. Pass the final `job` or `attempt` UUID to the corresponding `--after` option for older records. The dashboard provides the same navigation and refreshes to the newest records.

The example uses the exact hash of the included input and the `demo` pool. The provider fetches it over an authenticated QUIC connection. The workload encrypts the result for the consumer before writing stdout. The consumer downloads it, verifies the encrypted hash, decrypts it, checks the deterministic CPU result against its input, and sends a signed receipt. The coordinator stores metadata. The `get` command writes the verified plaintext destination on the consumer machine.

## Work in the dashboard

For a browser interface, run `compute-cli dashboard` alongside `peer-serve`. Open the printed local URL in an isolated browser session. Choose the workload, select an input, review the budget and parameters, and submit it. Select a recent job to see its tasks and download the result. The dashboard binds to loopback and protects requests with a per-session secret. Its file import and result download terminate on your machine.

The **Home** job counts cover the whole account. Select a count to see every
matching job, or use **Refresh job overview** to refresh. A temporary connection
failure keeps the last successful check visible. **Awaiting collection**
includes unavailable pickups as well as ready results.

**Find compute** shows total capacity from recent reports visible to your
account and the pool’s dispatch qualification. The job builder disables GPU
workloads until the pool reports a qualified profile. The machine’s **GPU
devices** view reports local NVIDIA inventory, including dedicated VRAM and
CUDA cores where available.

## Collect results

In the installed client, **Home → Ready to collect** lists jobs by the earliest pickup
deadline. Choose **Collect outputs** to open the matching tasks directly. To collect a
group of tasks, choose **Batch pickup → Collect ready outputs**, then **Save verified
ZIP**. Each ZIP contains up to 25 verified files and a manifest with per-file
checksums and any collection issues. Collection stops before the next file could
exceed the 32 MiB archive target. **Pause after this file** lets the current transfer
finish. After reloading or restarting the client, **Home → Saved pickup** opens the
latest unexported batch on that machine. The client checks account access and
rebuilds the ZIP from the private local downloads folder without another provider
transfer. Keep that folder and the client's state directory to retain recovery.
For an uploaded batch, open **Job batches → Track batch → Collect batch outputs**.
The client starts with the ready jobs nearest their pickup deadlines. The ZIP
includes each result’s job ID and task number, so results with the same task
number can share an archive.

Exporting the ZIP has no effect on billing. Verified pickup may settle usage, and
the recovered manifest marks any local output whose delivery confirmation is
unknown. Unfinished peer transfers still use resumable chunks.

To collect a job you tracked in the web console, choose **Result collection →
Download job reference**. On the installed client, choose **Open job reference**
on Home or My jobs and select the file. The client opens the ready tasks after
checking that you are signed in to the same pool and account. Choose **Download
result** or **Batch pickup**. You can also use **Copy job ID** in the web console
and paste it into **My jobs → Open job by ID**.

A `.compute-pool-job` file contains two UTF-8 lines, `Compute Pool job reference v1`
and the job UUID. It grants no access and contains no credentials or output.
Opening it checks job status. To collect an output, use the client that holds
the original input and recipient identity.

Active jobs update in place while the inspector is visible. You can keep attempt
evidence open or continue collecting a result during a refresh. The inspector
shows the last successful check if the pool connection is interrupted and checks
again when you return to the tab.

After the pool confirms delivery, reopen the job on the same client to save
its verified local copy. **Download result** checks the local file first.
If provider pickup has closed, use **Check for saved copy**. The client checks
job access with the pool and verifies the file’s digest before offering it.
Local reuse sends no peer transfer or billing event. Copies collected with
older client versions may still need to be opened from the local downloads folder.

The client acknowledges a result after it has synced the verified plaintext file and its directory. For `compute-cli get SHA256 PATH`, choose a directory you control. An interrupted write can be retried at the same path. A matching file is reused, and a conflicting file or symlink causes retrieval to stop. If the process was killed during the write, a private temporary file named `.compute-pool-staging-*` may remain beside the destination.

## Build a job in the desktop

The Light Blue workspace opens on **Home** with a first-job guide, recent jobs,
and account balances. **Find compute** shows online and registered resources by
provider owner. For the Text statistics workload, **Use a sample text file**
fills in a built-in input you can use for a first job. **New job** has controls for pool,
funding, CPU price ceiling, budget and scheduling. Expand the advanced section
for arrays, retries, resource limits and raw job JSON. **My jobs** shows task
statuses, attempt evidence and peer pickup deadlines. If a result transfer
disconnects, select its download again to resume from verified chunks.
Choose a date, local time and named time zone for a one-time run. The
coordinator resolves it to an exact instant, and asks you to choose when the
clock shows the same time twice. Fixed offsets and explicit timestamps remain
available. For recurrence, choose a daily, weekday or weekly repeat, or enter
custom cron. Review the coordinator’s eligible times before saving. Schedules can be edited from **Schedules**.

**Usage & balances** lists measured CPU seconds and settlement amounts. **Transfer
health** shows the local trust policy and transfer report backlog. **Share compute**
guides Linux provider setup and points to local controls. If test payments are
configured, **Payments** opens Stripe test checkout or onboarding and shows
purchase, refund and provider transfer status.

The dashboard accepts one file transfer at a time. A second upload or download receives HTTP 429 and can be retried when the first finishes. You can continue inspecting jobs or sign out during a transfer. Signing out or reaching the session deadline cancels a request still waiting for upload bytes.

The dashboard keeps a local plaintext copy in the consumer peer's `downloads/` directory, named by the ciphertext digest. This directory has a separate 256 MiB and 4,096-file limit. Concurrent downloads share the limit. If it fills, back up outputs you need and remove your unwanted local copies while the client is stopped. An existing matching output can still be retrieved at the limit. The directory must be owned by the client user and allow write access only to that user.

## Recover a submission

If a submission loses its response, open **Resolve submission** and choose
**Check pool status**. If the pool accepted it, the client opens the original
job or schedule. Use **Resend original request** while the draft is still
open. If you need to change the draft, first withdraw the unconfirmed request.
Choose **Prepare another submission** to intentionally run accepted work
again.

A consumer must be reachable to serve new private inputs. A consumer can reconnect to collect a result during the pickup window. The initial window is 24 hours. Authorized pickup requests can extend it up to three days from original encrypted-output storage. Reconnecting or restaging a result preserves its original storage time. Keep provider and coordinator clocks synchronized, and restart the agent and its supervisor together when upgrading. Back up the consumer's private age identity securely. Losing that key loses access to the ciphertext.

During execution, the supervisor can accept a signed renewal with up to one second of clock skew. Its monotonic watchdog deadline stays within the signed recovery window, normally three minutes and configurable from two to five. Replaying the same grant cannot extend that deadline. Larger clock errors prevent renewal. Keep the coordinator, PostgreSQL host, and providers synchronized.

## Schedules and arrays

```sh
compute-cli preview examples/vancouver.json
compute-cli schedule examples/cpu.json examples/vancouver.json
compute-cli history SCHEDULE_UUID
compute-cli history SCHEDULE_UUID --after LAST_OCCURRENCE_UUID
compute-cli schedule-occurrence SCHEDULE_UUID OCCURRENCE_UUID
compute-cli pause-schedule SCHEDULE_UUID
compute-cli cancel JOB_UUID
```

History returns up to 100 metadata entries, newest first. Use the last entry's `id` to fetch older entries. An empty page ends the list. `schedule-occurrence` retrieves the saved job definition for one occurrence. The `job` field contains the job ID when the occurrence created a job.

Cron uses five fields and an explicit IANA time zone. A future one-shot includes a UTC offset. Use `--options FILE` on schedule creation to set `max_active_runs` (1 through 32), `catch_up_count` (0 through 32), and `catch_up_age_s` (at most 86,400 seconds and always clamped to the job start window). Use `edit-schedule` for future definitions and `resume-schedule` after a pause. Existing occurrences retain their snapshot. A due time opens a dispatch window. Actual capacity and authorization determine start time. Spring gaps skip the absent time. Autumn folds select the earlier instant once. Runs default to skipped missed work and no overlap. Pausing a schedule stops future runs. Cancelling a job addresses its existing tasks.

The schema accepts up to 10,000 independent array entries. Each entry has its own input digest and structured parameters. `concurrency` caps simultaneous tasks and cannot exceed array length. The current runtime is qualified for CPU work. The GPU array example shows the job format for quotes and future qualified execution. Current coordinators refuse submission for this runtime. A 10,000-entry schema limit is not a throughput measurement.

## Try WAV-to-FLAC conversion

The job builder checks newly uploaded WAV files before registering their hashes. Export 16-bit PCM RIFF WAV without metadata or extra chunks, with one or two channels at 8–48 kHz. Each file can be at most 8 MiB and two minutes. Previously registered inputs keep their existing hashes. The worker checks them when it reads them. MCP callers can set `wav_pcm: true` in `pool_register_bytes` to check new inputs locally.

The [media job example](../examples/media.json) references the bundled [WAV fixture](../examples/tone.wav). In the client workspace, open **New job**, select **WAV to FLAC conversion**, and choose **Use sample WAV** or select your own 16-bit PCM WAV files. Set the **FLAC codec profile** for the tasks and review the quote before submitting. The collected result downloads as FLAC with an audio preview.

From the CLI, use the reviewed `wav-flac/1` template and an eligible owner-funded provider in the `demo` pool to register the input and submit the example.

```sh
compute-cli put --wav-pcm examples/tone.wav
compute-cli quote examples/media.json
compute-cli submit examples/media.json
```

Keep the consumer peer serving while the provider retrieves the input. Poll the returned job ID with `compute-cli status JOB_ID`. Once the result is ready, use `compute-cli get OUTPUT_SHA256 tone.flac --attempt ATTEMPT_ID`. The consumer checks the expected FLAC bytes before it acknowledges delivery.
