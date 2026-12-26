# Operate a CPU provider

[Start here](../README.md#start-here) · [All workflows](../README.md#find-your-workflow) · [Feature list](../FEATURES.md)

## Install a provider

Follow the [native systemd guide](../deploy/native/provider.md) for enrollment,
public keys, host configuration and connection checks. For a containerized
poller, use the [Docker provider guide](../PROVIDER-DOCKER.md) instead.
Run one poller per identity. [Check the host before enrollment](../PROVIDER-DOCKER.md#check-the-host-before-enrollment)
with `sudo /usr/local/bin/compute-agent preflight --minimum-free-disk-gib 30`.
Use your planned reserve in GiB. Resolve the listed issues before requesting a token.
After enrollment, `doctor` verifies trusted configuration paths, reviews local
images against the policy and checks the effective
free disk reserve before inspecting the CPU sandbox. A `low_disk` error
gives available and required MiB. Free space on the supervisor state
filesystem and retry. See the [Verification scope](../evidence/README.md)
for service recovery, peer delivery and CPU charges.

Use a Linux systemd host with a qualified gVisor CPU profile, cgroup v2, Docker with cgroupfs, AppArmor and seccomp. The runnable disposable demonstration and control-plane startup live in the server repository.

1. Install `compute-agent` in a root-owned executable directory. Create the unprivileged `compute-pool` service account. Keep it outside the Docker group.
2. As that account, set `POOL_CA`, `POOL_URL`, and the short-lived `POOL_TOKEN_FILE`, then run `compute-agent enroll /var/lib/compute-pool-agent/identity`. Unset the enrollment token after enrollment.
3. Install a root-owned host configuration and provider policy. Start from [the overnight policy](../examples/overnight-provider.json). Replace the sample owner UUID, permitted submitter account IDs (the protocol field is named `organizations`), image digest, pool, and machine limits with your own. The fixture setup in the server's `scripts/vm-demo.sh` shows the exact host configuration and permissions.

   **Availability** shows whether sharing hours were open at the last supervisor check and the next change within seven days. The agent and coordinator use the same bundled time-zone database. Overnight windows belong to the day they open. If a daylight-saving change skips either boundary, that window is skipped. A repeated opening uses the later instant and a repeated closing uses the earlier one. With finish-before-close enabled, a new job must fit within a window that is open now, so its finish deadline can be earlier than the end of a continuous period of overlapping windows.
4. Pin the dispatch public key from the authenticated enrollment and the publisher public key from the reviewer. Run the CPU qualification and `compute-agent doctor /etc/compute-pool/host.json`. Install the two [systemd units](../deploy) and set `POOL_CA`, `POOL_URL`, and peer networking in the agent environment file.
5. Run `systemctl enable --now compute-pool-helper compute-pool-agent`. Use `compute-agent status /run/compute-pool/worker.sock` as the configured agent user. The helper independently checks a signed attempt, signed start grant, local policy and immutable image before using Docker.
6. [Choose a local control](#choose-a-stop-control) before maintenance. See [certificate renewal](#provider-certificate-renewal) for monitoring and manual rotation.

To uninstall, drain, confirm that owned attempts have terminated, revoke the node on the server, then disable and stop both systemd units. Remove only the installed unit files and binaries. Review outstanding encrypted deliveries before deleting the local journal or peer directory.

### Fractional CPU limits

Use 500 millicores for half a logical CPU. Jobs with at least 10 millicores
use a 100 ms CPU period. Smaller jobs use longer periods to keep Linux's
minimum 1 ms quota without increasing the requested share. For example,
1 millicore gets 1 ms every second. The sandbox shares that allowance.
Very small allocations may time out during startup. Raise the requested
CPU limit or allow a longer duration when the approved template permits it,
then review the revised quote. The job deadline, lease and local stop
controls still apply while Docker starts.

For example, two 1-millicore text jobs in a Linux VM took about 47 seconds
each from start to result availability. Each used less than 0.05 CPU-seconds.
These timings include the sandbox and depend on the machine. In the
[MCP test receipt](desktop-checks.md#read-the-result-or-recover-from-interruption),
compare `cpu_millis` (requested share), `cpu_us` (aggregate CPU time)
and `elapsed_us` (wall time). The last two values use microseconds.

### Inspect the local cutoff

The supervisor starts a lease guard and an independent deadline timer
before requesting container startup. A disconnect leaves both in place.
After confirming cleanup and persisting termination, the supervisor asks
systemd to retire that attempt's timer. If the request fails, the timer
can remain until the original deadline. Inspect pending timers with
`systemctl list-timers --all 'compute-pool-expire-*'`. Match the node
and attempt IDs with the supervisor log. Leave active protections in place.

### Provider certificate renewal

Keep `compute-agent run` running with the same identity directory and pinned
pool CA. The agent checks once a minute and requests a new seven-day certificate
when 48 hours or less remain. It switches all new requests to the new key.
The previous key has at most 15 minutes of overlap, bounded by its own expiry.
A one-shot run with `--once` does not run the renewal loop.

To rotate early, run the following as the agent user with `POOL_URL` and
`POOL_CA` set to the original HTTPS pool and CA file.

```sh
compute-agent rotate /var/lib/compute-pool-agent/identity
```

Current pollers reload the new identity at their next check. Restart older
agents after manual rotation. Run `journalctl -u compute-pool-agent.service -n 50` to check expiry and
refresh failures. For a direct launch, set
`RUST_LOG=compute_client=info,compute_agent=info`. A failed request leaves `rotation.pending` in the private
identity directory. Keep it in place. The agent retries the same request after
60 seconds or on startup. Check the clock, network, CA pin and write access if
errors persist. Do not copy this file into support logs. It contains a private key.

An expired or revoked identity cannot renew. Drain the machine, preserve pending
deliveries, and ask the operator to revoke the old registration. Enroll in a
fresh directory and repeat supervisor trust and capacity approval. Treat a
suspected key leak as an incident and revoke immediately.

### Recover an interrupted enrollment

The dedicated provider account must own the parent of the identity directory. Keep it protected from group and other users' writes. **Share compute** in the installed client shows the enrollment and runtime commands. **My machines** lists registrations for your account.

After a connection failure, retry `compute-agent enroll` with the same identity path, pool HTTPS address, CA certificate, and still-valid token. The pending directory beside your chosen identity holds the private request and local keys. The token stays in your designated token file. Leave the pending directory in place so a retry uses the original request. After a rejected token, correct the enrollment access and retry at the same identity path.

If the token expired after a connection failure, check **My machines** with your pool administrator before enrolling with a fresh token. They can revoke an unrecoverable registration. Successful enrollment installs the identity at the original path. Unset `POOL_TOKEN_FILE` before starting the outbound worker.

### Diagnose provider readiness

**Workload image unavailable** (`workload_image` in MCP) means the
supervisor could not verify every image in the local policy. This blocks
the entire offer, even when only one workload is affected.

1. On the Linux host, run `sudo /usr/local/bin/compute-agent doctor /etc/compute-pool/host.json`.
2. If the policy has no images, ask the host administrator to configure an approved digest. Otherwise, match the reported number to the sorted list of unique image references, starting at 1.
3. Restore the reviewed image on the supervisor's local Docker Engine and repeat `doctor`. The agent never downloads a substitute.
4. Check **Diagnostics** and **My machines** after the next poll. The offer can reopen when the other requirements, including capacity approval and sharing hours, are met.

Already running work keeps its limits. A new launch still requires its
assigned image to match the current local policy and Docker digest.

Open **Diagnostics** in the machine console. It shows the local supervisor, pool contact, and CPU sandbox separately. A failed CPU check identifies the prerequisite to review, such as Docker, the pinned runtime files, or current CPU qualification. A failed supervisor request marks contact and readiness as unconfirmed. The console labels the last reported contact with its historical timestamp.

**Machine details and local command** shows the host-side `compute-agent doctor` example. In MCP, `pool_machine_status` reports the same bounded reason as `runtime_issue` when `runtime` is unavailable. A stopped machine reports that the check was skipped. Raw errors and local paths stay with the host-side diagnostics.

### Edit weekly sharing hours

**Online** means the machine is checking in. On the next successful poll
outside sharing hours the coordinator removes its shared offer. You can
still inspect your machine. Existing attempts retain their original limits.
When hours reopen, the next poll can offer capacity again if the other
checks pass.

With **finish before close**, allow 20 seconds for launch plus the full
job timeout. A 60-second job needs at least 80 seconds left in a window
that is already open. A later window cannot extend that deadline until
it opens. With overrun permitted, a job can finish after closing time.

In the local machine console, use **Availability → Edit weekly hours** to choose days and set shorter hours inside each window approved by the machine administrator. Clear every day to disable that window. Times marked **Next day** follow the selected window day. The local supervisor validates and saves the change even without a coordinator connection. Existing attempts keep their original limits. The administrator configures the timezone, outer windows, and finish-before-close rule.

Local MCP clients use `pool_machine_status` to read the policy and selection revision, then `pool_machine_save_sharing` with confirmation. An optional `window_overrides` array narrows selected windows. Each item contains the approved window's zero-based `index`, selected ISO `weekdays`, and a `clip` with `opens_after_seconds` and `closes_before_seconds` measured from the original local-time boundaries. Indices must be unique and present in `windows`. A window stays closed whenever its original boundary was skipped by a daylight-saving change.

### Schedule dates off

In **Availability → Dates off**, add a single vacation or maintenance day or an inclusive date range in the machine's timezone. New jobs are blocked for the entire local date, including any overnight sharing from the prior evening. Existing attempts keep their original limits. When finish-before-close is enabled, new attempts must also fit before the closure. A skipped or repeated midnight is resolved conservatively toward longer closure.

Use the same `pool_machine_save_sharing` action to save `date_exceptions` as an array of inclusive ISO date pairs such as `{"from":"2026-12-24","through":"2026-12-26"}`. This replaces the operator's dates off. Preserve that array when editing other sharing settings. The machine administrator can set separate dates off in the trusted policy file. The dates add to the operator's list and the operator cannot remove them. The operator can save up to 24 ranges of up to 366 dates each.

## Choose a stop control

Use the controls on the **provider machine**. On a Mac or Windows provider,
run the Linux commands inside the dedicated provider VM. Closing the
browser leaves the services running.

| Goal | Machine console | Operator MCP | Linux command | What happens |
|---|---|---|---|---|
| Take a break | Pause new jobs | `pool_machine_pause` | `pause-new` | Stops new assignments. Admitted work continues. |
| Prepare for maintenance | Drain current work | `pool_machine_drain` | `drain` | Closes admission and shows draining. Wait for work and reporting to finish before shutting down. |
| Interrupt platform work | Stop all work | `pool_machine_stop` | `stop` | Closes admission and requests termination. Check each attempt. |
| Return to service | Resume accepting jobs | `pool_machine_resume` | `resume` | Clears local controls after any emergency termination is confirmed. Policy, capacity, readiness and hours still apply. |

For example, take a break on a standard Linux installation with

```sh
sudo /usr/local/bin/compute-agent pause-new /var/lib/compute-pool
```

Replace `pause-new` with **one** command from the table. Use the supervisor's
`state` directory from `host.json` if you installed elsewhere. Keep the
peer online for outstanding pickups. Neither pause nor drain shuts it down.

**Upgrading older installations.** Check `compute-agent --help` on the host.
If `pause-new` is missing, use `drain` for a break. The deprecated Linux
`pause` command still interrupts work, just like `stop`.

**If a stop remains unconfirmed**, leave the machine stopped. Check
`systemctl status compute-pool-helper` and the [local cutoff](#inspect-the-local-cutoff).
Restore the helper and runtime so the supervisor can reconcile its journal.
Do not delete stop markers or attempt records. Once **Running here** shows
no unconfirmed terminations, review sharing hours and limits, resume and
check for a fresh coordinator contact. While disconnected, local controls
still apply. The server view can lag behind the machine.

## Native Linux machine console

The machine console uses the root supervisor with an opt-in operator socket
and an unprivileged browser bridge. Choose a local operating-system account
whose UID differs from the outbound network agent UID. The socket directory
must allow that account to traverse it. Preserve the existing supervisor
settings for Worker group ownership and runtime paths.

For a fresh provider, enroll and qualify the machine using the existing
[provider instructions](../PROVIDER-DOCKER.md) and examples. Start the native
supervisor service with the additional `--operator-uid LOCAL_UID` argument.
For a manually supervised development host, the command is:

```sh
sudo compute-agent supervisor /etc/compute-pool/host.json /run/compute-pool/worker.sock --operator-uid "$(id -u)"
```

Run the bridge from the designated operator account:

```sh
compute-agent machine-dashboard /run/compute-pool/operator.sock
```

Open the printed loopback address and enter the terminal unlock code. **Resources**
can restrict the administrator’s allowed resources, pools, workload versions,
and sharing windows. Save choices and resume admission explicitly. Changing
the administrator policy invalidates the saved subset until reviewed again.
Pausing or draining keeps active tasks and result reporting alive. **Stop all
work** blocks admission immediately and waits for local termination evidence.
Closing the browser has no effect on the background agent. To go fully offline,
drain and then stop the outbound agent service. GPU inventory alone does not
qualify a device for GPU dispatch.
