# CoreKarma Node UI features

The [consumer desktop](README.md#open-the-desktop) runs on your computer.
A separate console controls a provider on a qualified Linux host. Unlocking
the desktop does not enable sharing.

## Consumer desktop

| Screen | What you can do |
| --- | --- |
| Setup and Overview | Unlock, pair with a private coordinator and follow the workspace tour. Reopen the tour and checklist to check submission, verified pickup and optional registration credit status. |
| Find compute, My machines | Compare offers and check each registration, CPU, RAM, disk, GPU inventory and readiness. |
| New job | Choose an approved workload such as Text statistics or WAV to FLAC conversion. Register input files, set task limits and review the pool, quote and cap before submitting. |
| Job batches | Download a ten-job example or import up to 200 independent requests. Review the file and total commitments, then monitor receipts and progress. Reuse original request IDs for unconfirmed entries. |
| Schedules | Preview times in an explicit timezone, edit timing or pause future runs. A scheduled time makes work eligible for dispatch. Cancel an active job separately. |
| My jobs | Inspect task attempts and waiting reasons, request cancellation and collect verified results before pickup expires. |
| Transfer health | Inspect peer trust and transfer reports. Check private peer addresses and keys when work waits for an input or result. |
| Usage & balances | Compare available and held credits, measured CPU time, rates and settlements. GPU receipts show allocation time, estimated activity and unknown intervals. Export usage statements. |
| Payments | When test payments are enabled, check purchases, refund or transfer status and available provider onboarding actions. |
| Share compute | Enroll a qualified Ubuntu installation, view the public machine approval details, and start its worker through Ubuntu’s normal administrator controls. |
| Automation | Choose Windows Docker, Mac or Linux Docker, or native CLI. Copy Codex TOML or MCP JSON for monitoring or job management. Docker users can choose the create or replace command for each token file. Reconnect MCP to verify access. |

## Provider machine console

- **Overview and Running here**. Reopen the machine tour, check readiness and
  inspect current work. Pause admission, drain, resume or request a stop.
  Check termination status before assuming resources are free.
- **Resources**. Check detected hardware and set CPU, RAM, disk and worker
  limits. Check the free-space threshold before offering new jobs. Choose
  individual **GPU devices** and set **Concurrent GPU tasks** separately.
  Selecting more cards keeps the previous limit. Check **This machine** after
  saving or refreshing to confirm the active policy.
- **Availability**. Set a timezone, weekly sharing hours and dates off.
- **Allowed jobs**. Review trusted accounts, pools, workloads and prices.
- **Diagnostics and Settings**. Check the supervisor, runtime and coordinator
  separately. Review local automation access. Identify missing workload
  images and see how to restore the reviewed digest.

## Follow a job from this computer

1. **Find compute** shows offers. Choose a pool, workload and funding option
   you can use. Compare per-device limits. A machine can be online and busy.
2. In **New job**, register a small text input and choose **Text statistics**.
   Review each task, timing, rate and maximum spend. The Hub assigns the work.
   Keep the desktop and its private peer volume available.
3. For ten independent requests, use **Job batches → Download 10-job example**
   instead. Match the input hashes and pool to your account. Keep the receipt.
   Reuse original IDs and payloads after a lost reply. A new ID can authorize
   another charge.
4. In **My jobs**, open the job and inspect the task and attempt. **Edit job
   name** changes the display label. Use **Needs attention** to isolate
   failures. A duplicate or rerun gets its own spending cap.
5. **Download result** verifies and acknowledges delivery. For a collection,
   save each ZIP before continuing. One collection holds at most 25 files
   and 32 MiB. Check partial exports against the receipt.
6. In **Usage & balances**, match the accepted attempt to its measured
   CPU time, rate and settled amount. [Check the calculation](README.md#check-a-charge).

## When something stops

| Symptom | Next action | Evidence to look for |
|---|---|---|
| Dashboard opens but work is blocked | Check pairing, token scope, **Transfer health** and the task's waiting reason. | A successful pool request and a current peer address for the registered files. |
| Lost submission response | Reopen the original request or batch receipt. Reconcile before resending. | A returned job or schedule ID, a final rejection or a confirmed withdrawal. |
| Download interrupted | Use **Resume download** on the same peer. If already accepted, use **Check for saved copy**. | A verified file and recorded delivery. The Hub cannot restore missing peer files. |
| Machine is online but idle | Open **Diagnostics**, then **Resources**, **Availability** and **Allowed jobs**. | An eligible offer within the local window and enough free space. Being online earns nothing. |
| Need to stop sharing | Use **Pause new jobs** for a break, drain for maintenance or **Stop all work** to interrupt. | Check **Running here** for each termination. Closing the tab leaves the agent running. |
| An automation call is missing | Check **Automation** for the correct bridge and scope. Agent controls run on the provider itself. | The intended tool appears in that session's tool list. Avoid granting write access to monitoring clients. |

## Availability and credits

Owner jobs are free. In a credit-enabled pool, the first qualifying shared
CPU offer earns [10 credits once](README.md#check-a-charge). Later earnings
require accepted credit-funded work for other accounts. GPU-only offers do
not qualify for the award. New credit CPU jobs have a one-credit minimum
split across tasks. Enabled pools can offer GPU vector addition for a fixed
1 credit per job split across verified results. Check **Allowed jobs** for
the machine's opt-in status. Cash dispatch and credit withdrawals are unavailable.

Update this list when a visible workflow changes.
