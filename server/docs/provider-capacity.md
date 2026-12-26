# Provider capacity verification

Upgrade the coordinator and Linux supervisor/agent together. Open the installed
client's **Resources** page and review **Local capacity check**. After the worker
contacts the coordinator, open **Administration → Fleet**, select the machine,
and review the offered and detected values under **Capacity verification**.
Choose **Approve reported capacity** to enable owner-funded work up to that
ceiling. Reopen Fleet after the next worker check-in to view its admission state.

- **Offered** is the local owner’s selection, including the sum of all CPU worker
  slots. The operator cannot increase it from the web console.
- **Detected** is the result of fixed Linux probes. CPU capacity is limited by
  effective affinity and the tightest ancestor cgroup quota. RAM is limited by
  visible physical memory and the tightest ancestor memory controller, with
  128 MiB of reserved headroom. Disk checks use the supervisor's state
  filesystem with 64 MiB reserved. Container scratch uses bounded tmpfs and
  counts against the container's RAM limit, so scratch also has a RAM ceiling.
- **Approved** is the operator's scheduling ceiling. Capacity increases require
  review. The coordinator reserves CPU, RAM and disk transactionally under one
  enrolled machine identity. Worker slots do not receive independent host
  budgets. The supervisor rechecks local availability before execution.
- **Usable now** reflects current memory and filesystem headroom. A drop in
  headroom can delay or reject new work. Confirmed local pre-launch rejection
  uses the existing bounded retry rules, preserves the original cap, and
  cannot record billable usage.

The agent sends a new report about every two minutes while connected. A report
must use a one-time coordinator challenge within two minutes. The coordinator
validates it against the enrolled supervisor's key and stops new assignments
after 15 minutes without a fresh report. Existing running work uses normal
lease and cancellation rules. Driver or OS changes that affect the reported
device or capacity can require review.

Copying an installation or registering the same OS twice cannot create two
approved identities with the same pool-scoped machine fingerprint. An operator
must physically confirm new hosts and VM placement. A GPU UUID may be approved
under only one machine identity. NVML lists selected devices with model, UUID,
VRAM and whole/partitioned/virtual/unknown status. A partition or unknown device
cannot be approved as a whole GPU. GPU readings are inventory evidence. NVIDIA
dispatch still requires a separately qualified runtime. The installed app can act as a submitter on macOS and Windows. The provider
probe runs on Linux.

## When a machine can take work

A recent check-in tells you the provider is online. At each successful poll,
the coordinator also checks the machine's local hours, overnight windows
and dates off. A closed provider keeps reporting health and inventory.
The coordinator clears its shared offers and skips the queue scan. It can
offer work again on a later poll when the owner permits it.

If the owner requires jobs to finish before closing, the shortest job needs
21 seconds left in an active window. That includes the 20-second launch
allowance and a one-second timeout. The first-offer credit check uses
the same threshold. Each assignment must fit its own timeout and pass
the full policy check again on the coordinator and provider. An open
window alone does not guarantee a job or earnings.

The default LAN configuration admits owner-funded jobs on the machine
owner's nodes. For a trusted private pool, an operator can enable
[credit-funded CPU dispatch](billing.md#enable-contribution-credits).
For automation, the installed client's
`pool_machine_status` returns `capacity_check` with offered, detected and
usable values. `pool_machine_hardware` reports NVIDIA device information.
Keeping inventory with the supervisor avoids a fleet management service or a
remote command channel.

These are OS and driver measurements signed by that machine. An administrator
who controls the provider OS can falsify readings or change a machine
identifier. Use a separate hardware-backed trust tier before relying on
untrusted provider claims. The coordinator stores the latest signed report
and records operator approvals in the audit history.
