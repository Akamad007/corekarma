# Release notes

`compute-cli history` lists occurrence summaries and accepts `--after` for older pages. `compute-cli schedule-occurrence` reads one occurrence and its saved definition from an updated server.

## Unreleased

- Provider qualification rejects incomplete archives, modified helper
  scripts, incorrect image IDs and stale image inventories before launch.
- Desktop release workflows now check the native image inventory and all
  installed support files against the selected source before launch. Run
  `--match-checkout --verify-only` with a signed ZIP for an offline comparison.

- Verify the signed desktop ZIP and its native Linux image on a VM without
  Docker. Both desktop and provider packagers reuse the image IDs from the
  validated archive scan. The manual desktop runner now requires a trusted
  release public key and the expected ZIP digest.

- [Prepare a provider VM](PROVIDER-DOCKER.md#get-the-two-provider-files)
  from two files. Check the signed archive offline, then stage it in a
  private guest without a source checkout. Windows testing remains pending.

- Added [MCP token replacement](DOCKER.md#replace-an-expired-mcp-token).
  Use `--replace-token` for an existing scoped file and reconnect.
  Hard-linked desktop token files are now rejected. Save a fresh, private
  copy with `--save-token` if your setup previously relied on hard links.

- Added a [two-file desktop install](DOCKER.md#install-without-a-source-checkout)
  for users without a checkout. Operators distribute the signed desktop ZIP
  and a small installer with its own independently confirmed digest.

- Added [signed installation checks](docs/desktop-checks.md) to the offline
  test ZIP. Pass `--release-key` to verify the selected ZIP against the
  release manifest. Installation and testing now use the same extractor.

- Added `compute-agent pause-new` to leave running work alone and
  `compute-agent stop` to interrupt it. The deprecated `pause` keeps its
  emergency behavior. Native resume now rejects an unconfirmed stop.
  [Review the operator commands](docs/provider.md#choose-a-stop-control).

- Fixed encrypted transfers stalling after connection on virtual adapters
  that reject UDP segmentation. Added a Linux regression test with transmit
  offload disabled on a temporary link.

- Check an Ubuntu KVM host and [build an offline test disc](CONTRIBUTING.md#verify-a-windows-client)
  for a Windows guest. Both provider VM adapters now check cloud-init and
  guest mounts before uploading a kit.

- Desktop MCP reports separate pairing, credential and connectivity errors.
  The installation check rejects paid fixtures even under Python optimization
  and requires an explicit access denial. Older generic errors fail the check.

- Test the client on an isolated machine with the
  [offline desktop ZIP](CONTRIBUTING.md#run-the-offline-desktop-checks).
  The desktop MCP bridge now keeps the same absolute Docker executable
  and uses the launcher's Compose environment policy.

- The supervisor requests expiry timer cleanup after confirmed termination.
  The [Mac rehearsal](evidence/README.md) covers a ten-job
  batch on earlier packages and a separate test of the new timer helper.
  Full integration with the rebuilt agent is pending.

- Check the [desktop prerequisites](DOCKER.md#check-the-desktop-before-installing)
  before importing a kit. CPU qualification rejects unrelated Docker engines.
- **Windows MCP migration.** Revoke any previous plaintext tokens and
  [save new ones](DOCKER.md#connect-codex-to-the-installed-desktop) with
  `desktop-mcp.py --save-token`. Native Windows verification is pending.

- The VM helper reports capacity and checks the free space reserve before
  transferring a kit. The packager and helper share one list of permitted
  files and reject oversized expansion and altered image bytes.
- CPU limits of 1 to 9 millicores use longer scheduling periods so Linux
  can enforce the exact allocation. Upgrade the coordinator first. See
  [small CPU allocations](CONTRIBUTING.md#check-small-cpu-allocations).

- Run [provider preflight](PROVIDER-DOCKER.md#check-the-host-before-enrollment)
  before requesting a token. It checks capacity, free space and Linux
  prerequisites without enrolling or starting a job.
- Provider launchers now require the supervisor's Docker socket. Before
  starting a poller, stage all reviewed images in the policy, then run
  `doctor` to check their digests and the ownership of local trust files.
- The [Mac provider template](PROVIDER-DOCKER.md#mac-with-lima) boots
  a dedicated Ubuntu guest. The VM helper now checks Lima settings,
  rejects shared folders or service forwards and stages signed kits via SCP.
  Multipass remains the default when no backend is specified.
- The native CLI can [export a CPU job](docs/operations.md#export-one-job-as-an-archive)
  to a private tar archive. After a disconnect, repeat the command in the
  same directory. For the last verified member, new checkpoints can retry
  confirmation even if the provider has gone offline. The coordinator
  still checks the delivery deadline. Each accepted task settles separately.

- The Linux helper unit now preserves its socket directory across restarts.
  Follow the provider guide to check the installed unit and recover an
  older poller mount.

- Publishing a local input address now returns an `InputRegistration` guard.
  Dropping it releases the registration even when a child holds a duplicate
  descriptor. Rust callers should keep the guard alive while serving inputs.
- The local journal now releases its lock explicitly when an operation ends.
  A temporary duplicate file handle can no longer keep a completed batch
  busy during restart recovery. Original request IDs and receipts stay intact.
- The desktop offers a guided tour on unlock and pairing, with a live
  checklist for submitting a job and collecting a verified result.
  The machine tour covers local limits, allowed jobs and stopping.
- The credit breakdown separates the one-time registration award from
  earlier funding and accepted work. The coordinator enforces eligibility.

- Offline provider startup now checks the host, Docker engine and kit
  architectures together, just like helper staging. Both paths stop if
  reading or computing the archive checksum fails.

- The contribution wallet shows lifetime grants, earnings and spending when
  connected to a coordinator that supplies the breakdown.
- Usage details show the incoming and outgoing fractions for settled
  contribution-credit CPU jobs when the coordinator provides them.
- Updated Dalek and age across the client and workload programs. Existing peer identities, signed envelopes, and X25519-encrypted results keep their existing formats.
- Offline desktop and provider release packaging applies the same 32 MiB expanded layer limit as source Docker builds.
- Source Docker builds use the same static Scratch filesystems as the offline desktop and provider kits. The build checks cap each runtime at 32 MiB of uncompressed layers and verify its executable and SBOM.
- Offline CPU provider kits support native Linux AMD64 and ARM64. The launcher checks the kit architecture before Docker import and reuses the health check of an unchanged running provider.
- Offline launchers give platform-specific diagnostics and wait for the local
  dashboard across transient startup errors.
- The offline release workflow can assemble one desktop kit and check it on
  private amd64 and arm64 Linux runners. Release signatures can require the
  exact intended installer filename.
- Desktop ZIPs are reproducible from the same inputs, and static offline images
  must include the project license.

MCP output handles are bound to the authenticated account and check current
consumer authorization before every chunk. Suspension, credential revocation,
and coordinator outages block further reads through an already-open handle.

The provider can repair a damaged encrypted cache file from a valid completion journal. Repair keeps the earlier observed storage time and the sender checks retention on the same file it reads.

If a provider's signed completion survives the loss of its journal output, the agent checks the encrypted cache before reporting the loss. The coordinator preserves settled results and can retry unaccepted work within its relocation allowance.

Provider restart recovery reads the atomically published signed completion proof and can recover an older journal with a partial completion file. Acknowledged journal output is cleared even while the original dispatch is still within its launch window.

Providers can clear encrypted results after the coordinator confirms that the pickup window closed. A failed lookup is retried without blocking cleanup of other results on later sweeps.

Peer cache maintenance reclaims empty and expired download checkpoints while active transfers keep their data. A full checkpoint cache still allows new outputs to download and verify.

The desktop dashboard and CLI can page through older jobs and usage receipts. The balance stays visible while browsing usage.

The desktop dashboard navigates task pages and keeps the current page after a result download. `compute-cli status` accepts the coordinator's `next_after` cursor through `--after`.

The local dashboard requires one session and host header and checks any supplied origin. One dashboard upload or result download can run at a time. Closing the session cancels a pending upload. The result buffer keeps its transfer slot until the HTTP stack releases the last reference.

The desktop and provider launchers resolve the Docker context locally and require a local engine. Each startup uses the same explicit socket and Compose file throughout. Windows PowerShell restores its caller's environment after startup.

Consumer downloads now close their QUIC socket on success, error and cancelled requests. The desktop peer and provider poller also close their sockets on SIGTERM and SIGINT. A peer close ends the transport session. Delivery and settlement still require the signed application receipts.

Desktop and provider kit builders validate a private, size-bounded copy of each Docker image and use those same bytes for the checksum and installation archive. A failed build leaves the requested output path available for retry.

CLI and dashboard result downloads now publish verified files atomically. A failed write leaves the final filename available for retry. Dashboard downloads have a shared local storage limit and return the same verified bytes to the browser.

The desktop serializes job submissions and schedule saves. Retrying the same draft after losing a response reuses its request ID, including after reordering JSON fields in the same tab. The confirmation stays visible during a history outage. Preparing another submission allows an intentional repeat. Switching jobs clears the previous output preview and ignores late detail responses.

Desktop and provider launchers reject incomplete offline kits. The Linux provider launcher verifies the checksum record for the exact archive it passes to Docker.

Release packaging requires a single image tag and verifies that Docker and OCI metadata agree on the image configuration and ordered layers. Each referenced blob is checked against its SHA-256 digest before packaging.

Enrolled agents ignore bearer-token files when using their node certificate. The GPU price calculator and new paid job submissions require positive prices for both reference compute capacity and installed VRAM.

## Docker installation and GPU board pricing

The desktop kit supports a single startup command with prebuilt amd64 and arm64 Docker images. Qualified Linux providers can run their outbound poller in a separate unprivileged container. The local GPU rate calculator breaks the quoted active-second price into reference compute and installed VRAM components.

## Transfer evidence and provider prices

The peer durably queues a sender-signed admission before releasing payload bytes. Offline trace verification reports admission IDs separately from receiver-confirmed transfers. Local policies can set distinct minimum CPU and GPU rates per payment asset. Signed envelopes require the lowercase hexadecimal signature encoding emitted by the official signer.

## Unreleased, worker protocol 4

Consumer peers now require a local plaintext input recipient policy. Run `compute-cli peer-trust` with the independently obtained provider peer public keys before submitting work. Existing pin lists continue to work. Coordinator selection requires an explicit local opt-in. Provider inventory also checks the running Docker engine’s CPU runtime path, arguments, AppArmor and builtin seccomp configuration.

Peer transfer admission now reserves local audit space before sending bytes. The source journals interrupted sends, enforces the signed deadline across cache waits and network writes, and retries older outstanding source reports fairly. The receiver also stops waiting at the signed expiry. The CLI can look up an account's payment order or operation.


Paid CPU jobs can request `cpu-v2`. It carries fractional charges between accepted jobs for each consumer, provider and asset. Providers select a single paid CPU tariff in local policy. Existing policies retain the original per-attempt rounding. Update the coordinator before the agent, supervisor and CLI. Use the matching CLI to verify signed settlement receipts.

Result downloads now verify the original signed assignment before contacting the provider peer. Consumer validation uses the input identity and parameters from that assignment. Deploy the coordinator with the tenant-scoped dispatch lookup before upgrading the CLI.

The Linux supervisor now creates a stopped container, arms both expiry mechanisms, and checks the local deadline again before starting that exact container ID. Reconnect grants preserve the provider's original runtime cutoff. The helper also checks the input permit deadline and signed byte count. The trace verifier distinguishes timely transfer reports from delayed reports and checks unsettled charges.

Peer UDP and relay writes now enforce local destination policy, including newly learned network paths. Peers omit unauthorized private candidates from address exchange. Port mapping and captive-portal probes are disabled. Operators using a DNS relay hostname must configure its exact address list with `POOL_RELAY_IPS` when updating. Private relay CAs are supported with `POOL_RELAY_CA`. [Connectivity settings](docs/operations.md#connectivity)

Cancellation receipts now require the enrolled supervisor's signature. Local runtime cleanup checks container ownership, and lease updates preserve the newest authenticated expiry across concurrent heartbeats. The Linux guard enforces expiry through the owned cgroup even during Docker outages. Consumer peers retry temporary coordinator failures at startup. Drain protocol 3 workers before upgrading the coordinator and provider together.

## 0.1.0 development snapshot

Introduces the private CPU execution path, versioned protocol, independent provider policy, real cgroup accounting, PostgreSQL recovery and credit holds. The server coordinates direct artifact transfers. Results are encrypted for the consumer in the workload and accepted after a scoped delivery receipt. CPU arrays and timezone-aware schedules are supported. Linux runtime qualification is recorded separately from protocol and database tests.

GPU execution, attested confidentiality, live payments and marketplace-scale performance await qualification. This snapshot is intended for private evaluation.

Provider policy, live peer transfers and the workload wrapper validate native age X25519 recipients before use. The coordinator can repair a legacy malformed recipient when the source peer ID and input still match. Valid bindings remain immutable.
