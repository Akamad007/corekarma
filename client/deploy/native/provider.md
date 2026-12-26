# Offer CPU on Linux

## Check the agent offline

```sh
./bin/compute-agent --help
./bin/compute-agent enroll --help
./bin/compute-agent supervisor --help
```

Use a qualified Linux systemd host with Docker Engine, cgroup v2,
the approved gVisor runtime and a reviewed CPU qualification for this
boot. The operator supplies runtime files, qualification evidence,
approved workload images and the trusted publisher key separately.
Keep GPU allowance zero. GPU dispatch is disabled.

## Install once

Review the [supervisor unit](deploy/compute-pool-helper.service) and
[network agent unit](deploy/compute-pool-agent.service). Use a dedicated
unprivileged `compute-pool` user and group outside the Docker group.
Verify the release signature and extract the archive into a private directory.
Choose a release containing both the CLI and agent to submit and receive pooled work from the same machine.
Then run these from the extracted archive.

```sh
sh install-provider.sh --check
sudo sh install-provider.sh --install
```

The installer creates the service account and state directories, installs the
shipped client programs and systemd units, and reloads systemd. Continue with
the runtime and enrollment checks below before starting either service.
Node enrollment uses a separate provider identity. For job submission, sign
in to your account and follow the consumer guide in the combined client
archive to pair this machine and issue a jobs-scoped credential.

For upgrades, drain and stop the services, then replace the installed
binaries and units with files from the verified release. Keep the same
identity and state directories and reload systemd before restarting.

## Check the host before enrollment

Run this read-only check on the Linux provider after creating its state
directory. On Windows or Mac, run it **inside the dedicated Linux guest**.
Replace 30 with your planned free space reserve in GiB. For a different
state directory, add `--state /absolute/path`.

```sh
sudo /usr/local/bin/compute-agent preflight --minimum-free-disk-gib 30
```

This needs no account, token or coordinator. It reads local Docker and
host settings without starting a container or changing sharing. Each
failed check includes a remedy. A null result means a dependency failed.
Fix the cause and repeat until the command exits successfully.

- **Docker** needs cgroup v2 with the `cgroupfs` driver, AppArmor and
  built-in seccomp. Enable the CPU, memory and PIDs controllers.
- **Runtime** needs the reviewed `compute-pool-cpu` profile in the running
  engine and `/etc/docker/daemon.json`. Use `/usr/local/bin/compute-pool-runsc`
  with `--platform=systrap` and `--network=none` in that order. Install
  the matching sidecars under `/usr/local/bin/gvisor-bin`.
- **Disk and capacity** reflect this process and filesystem now. Allow
  extra space for job outputs. Set sharing limits below the guest's limits.

Before the final `doctor` check, stage every reviewed workload image in
the supervisor's Docker Engine by its exact registry digest from your
local policy. The agent never pulls a missing image. Use the operator's
trusted release hashes for runsc and all sidecars. Complete the independent
isolation and metering checks for this boot before enabling sharing.

## Enroll the machine

On first enrollment, install the public coordinator CA under
`/etc/compute-pool/ca.pem`. Place the single-use enrollment token in a
regular file owned by `compute-pool` with mode 0600. Use the actual private
coordinator address below. Keep the printed node UUID and give the operator
the generated supervisor public key for approval.

```sh
sudo -u compute-pool env POOL_URL=https://pool.home.arpa:9443 POOL_CA=/etc/compute-pool/ca.pem \
  POOL_TOKEN_FILE=/var/lib/compute-pool-agent/enrollment.token \
  /usr/local/bin/compute-agent enroll /var/lib/compute-pool-agent/identity
sudo install -o root -g root -m 0644 /var/lib/compute-pool-agent/identity/dispatch.pub /etc/compute-pool/dispatch.pub
sudo /usr/local/bin/compute-agent supervisor-key /var/lib/compute-pool > supervisor.pub
```

Retire the token file after enrollment. Reuse the existing identity and
state on upgrades. Send the node UUID and `supervisor.pub` to the coordinator
operator. For private input transfers, give each authorized consumer the
separate peer public key. Confirm each public key independently with its recipient.

```sh
sudo -u compute-pool cat /var/lib/compute-pool-agent/identity/peer/peer.pub > peer.pub
```

Never send the identity directory, private keys or enrollment token.

The long-running provider checks its seven-day certificate every minute.
It renews when 48 hours remain and loads the new key without a restart.
If renewal fails, check connectivity, the local clock and write access to the
identity directory. Keep the private `rotation.pending` file for recovery.
If the certificate expires, revoke the old registration, preserve outstanding
deliveries and repeat enrollment and approval in a fresh directory.

## Set limits and check readiness

Install a reviewed, root-owned `/etc/compute-pool/policy.json` based on
[the overnight policy](examples/overnight-provider.json). Replace the owner,
allowed accounts, pool, approved digests, sharing hours and resource limits.
The example is owner-only. On credit-enabled pools, an approved and online
CPU offer available to another active pool member can qualify for a one-time
10-credit award. The account and host fingerprint must both be eligible.
Further earnings require accepted paid work for others.

Install the reviewer's public key at `/etc/compute-pool/publisher.pub`.
Create root-owned `/etc/compute-pool/host.json` using this example.
Replace the node UUID, service UID (run `id -u compute-pool`) and hashes.
Include every approved sidecar from the reviewed runtime. Choose how much
space the supervisor must leave free on its state filesystem.

```json
{
  "node": "00000000-0000-4000-8000-000000000001",
  "network_uid": 999,
  "runtime_sha256": "REPLACE_WITH_RUNTIME_SHA256",
  "sidecar_hashes": {"gvisor_sentry": "REPLACE_WITH_SENTRY_SHA256"},
  "minimum_free_disk_gib": 30,
  "state": "/var/lib/compute-pool",
  "policy": "/etc/compute-pool/policy.json",
  "dispatch_public": "/etc/compute-pool/dispatch.pub",
  "publisher_public": "/etc/compute-pool/publisher.pub"
}
```

Set these values in root-owned `/etc/compute-pool/agent.env`. Replace
the example address and IPs. Restrict inbound transfers by host firewall.

```text
POOL_URL=https://pool.home.arpa:9443
POOL_CA=/etc/compute-pool/ca.pem
POOL_NETWORK_SCOPE=private-lan
POOL_PUBLIC_PEERS=deny
POOL_ALLOWED_PRIVATE_PEERS=192.168.7.8,192.168.7.9
```

Confirm local permissions before enabling admission. Resolve any failed
prerequisites first. Run one poller per identity.

```sh
sudo /usr/local/bin/compute-agent doctor /etc/compute-pool/host.json &&
sudo systemctl daemon-reload &&
sudo systemctl enable --now compute-pool-helper.service compute-pool-agent.service
```

If `doctor` reports `low_disk`, free space on the state filesystem and retry.
The local owner can raise the administrator's reserve. A zero setting still
requires 64 MiB. Launch also requires room for the job's output.

## Verify the connection

Every offer requires all images in the local policy. If an image goes
missing, the supervisor stops offering new jobs. Run `doctor` to find
the image by its position in the sorted policy list. Restore the exact
reviewed digest. The next successful check clears this blocker without
a restart. Existing work keeps its original limits.

```sh
systemctl is-active compute-pool-helper.service compute-pool-agent.service
sudo -u compute-pool /usr/local/bin/compute-agent worker-health /run/compute-pool/worker.sock
sudo journalctl -u compute-pool-helper.service -u compute-pool-agent.service -n 30 --no-pager
```

Expect two `active` lines. A successful `worker-health` exits silently and
confirms only local communication. Check the latest contact and eligibility in
**My machines**. If the agent reports `runtime_unavailable`, run `doctor` again
and check the runtime qualification for this boot. A service can run while
admission is closed.

## Stop or remove

On the Linux host or inside the provider VM, choose **one** local control.
These commands work without a coordinator connection.

| Goal | Command | What happens |
|---|---|---|
| Pause new jobs | `sudo /usr/local/bin/compute-agent pause-new /var/lib/compute-pool` | Current attempts can finish. |
| Emergency stop | `sudo /usr/local/bin/compute-agent stop /var/lib/compute-pool` | Closes admission and requests interruption of this provider's unfinished work. |

**The legacy command `pause` means emergency stop.** Use `pause-new` to
keep current work running. After a stop, check the machine console or
`pool_machine_status` for unconfirmed attempts. Keep the supervisor running
to complete cleanup. If resume is refused, inspect the helper journal with
`sudo journalctl -u compute-pool-helper.service -n 30 --no-pager`.
Keep the state directory intact. Resume still requires the sharing window,
policy and runtime checks to pass.

Before shutdown run
`sudo /usr/local/bin/compute-agent drain /var/lib/compute-pool`, wait for
current work to finish, then stop the agent and helper. Resume with
`sudo /usr/local/bin/compute-agent resume /var/lib/compute-pool` when ready.
For removal, revoke the node and disable both units. Keep pending
deliveries and the journal until reconciled.
