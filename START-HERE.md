# Install CoreKarma

*Give compute. Get compute.*

Run approved jobs on machines in your private pool. **CoreKarma Hub** tracks
jobs and signed result receipts in PostgreSQL. Use **CoreKarma Node** to submit
jobs and collect results. Peers transfer encrypted results directly, and machine owners
choose what to share.

## Host the private pool

[Check HTTPS and peer-transfer ports](client/docs/operations.md#which-ports-need-to-be-reachable)

Choose one installation path. Keep the coordinator and database on a
private network. Providers and customers need a route to the coordinator
and a permitted direct path for result transfers.

| Where will the database run? | Follow this guide | Before connecting a machine |
| --- | --- | --- |
| Amazon RDS | [Private EC2 installation](server/deploy/aws/README.md) | Prepare the maintenance and serving roles, run migrations, check readiness and [pin the provider key](server/deploy/aws/README.md#connect-the-first-provider). |
| Existing PostgreSQL service | [Server-only Docker](server/docs/external-postgres.md) or [native Linux](server/deploy/native/README.md#external-postgresql) | Supply the writer URL, login, password source and CA bundle. Apply migrations with the owner login. Start the service with the runtime login. |
| Same Linux host as the coordinator | [Docker with bundled PostgreSQL](#install-the-bundled-docker-pool) | Set the private hostname before creating certificates. |

AWS uses Secrets Manager for database logins and versioned S3 objects for
the database CA and workload publisher key. Keep customer files on the peers.
For connection failures, [check the database settings](server/docs/logging.md#diagnose-a-database-failure)
and [match requests across the server and client](server/docs/logging.md).

### Install the bundled Docker pool

1. **Choose the network before first launch.** Use loopback for a single-host
   test. For multiple machines, [set a private address and TLS hostname](server/docs/container-bundle.md#3-choose-a-private-address-and-launch).
   Changing the hostname later requires [certificate renewal](server/docs/operations.md#dashboard-readiness-and-certificate-renewal).
2. On Linux, [verify and unpack the signed coordinator kit](server/docs/container-bundle.md#install-a-verified-archive)
   with the two-file installer or a trusted checkout. You can also [build from source](server/README.md#docker-compose-on-linux).
   [Create the Docker administrator](server/docs/container-bundle.md#verify-the-installation-and-sign-in)
   and invite a customer and a separate provider to the same pool.
3. Enroll a [qualified Linux provider](client/PROVIDER-DOCKER.md), set CPU,
   RAM, disk, and sharing hours. [Pin the supervisor key](server/docs/container-bundle.md#connect-a-provider)
   and review the machine in **Administration → Fleet**. Send the separate
   `peer.pub` to the customer for desktop setup.

Before submitting a job, [enable contribution credits](server/docs/billing.md#enable-contribution-credits)
and configure the provider and funded customer in the same pool.

## Open the administrator panel

Append `/admin` to the coordinator’s private HTTPS address. Sign in with
the named administrator password. Choose **Customers** for routine account
work or [Database](server/docs/console.md#database-administration) for
redacted PostgreSQL rows. **Table history** shows who made each table edit
and why. Keep a second tested administrator for recovery.

[Revoke a single customer sign-in or token](server/docs/console.md#revoke-one-credential) by its public ID. [Check the schema](server/docs/operations.md#check-the-active-schema) after an upgrade.

## Choose the right access

Use a customer account for jobs, a monitoring token for read-only automation
and a separate enrollment token for each new provider. Review the
[credential lifetimes and recovery steps](server/docs/authentication.md)
before inviting users or restoring access.

Use one token per application. Record its public ID with the device name.
To disconnect just that application, sign in with your customer password
and [revoke its token in Settings](server/docs/authentication.md#revoke-one-client-token).
A provider uses a separate machine certificate.

### Check a desktop before installation

From a trusted `client/` checkout, run
`python3 -B scripts/check-desktop-kit.py --preflight` on macOS or Linux,
or `py -3 -B scripts/check-desktop-kit.py --preflight` in Windows PowerShell.
Check the [requirements and troubleshooting steps](client/DOCKER.md#check-the-desktop-before-installing)
before importing a kit. For Codex, [save a separate token](client/DOCKER.md#connect-codex-to-the-installed-desktop)
and choose **Automation** in the desktop. Keep the value out of the MCP
configuration. Windows account protection still needs a native test.

### Test on a Mac before installing

Use a Linux VM for the coordinator, PostgreSQL and CPU provider. Use a
Windows 11 Arm VM for offline checks of PowerShell, Windows credential
storage and MCP. These checks run without Docker. Test Docker Desktop
separately on a supported Windows host. The
[VM test guide](client/README.md#test-with-virtual-machines) explains which
checks each guest can run and how to prepare the offline test disc.

## First sign-in and credits

Follow **Workspace tour** after signing in. Reopen it from the header or
check **Overview → Getting started**. Each account starts with zero credits.
Every job needs a credit reservation.

The first eligible CPU offer earns **10 credits** once per eligible account
and host. Additional credits come from completed work accepted by other
members, or from an audited administrator grant. See the
[credit rules](server/docs/billing.md).

## Connect a provider

For a qualified NVIDIA preview provider, see the [Ubuntu GPU installation and qualification guide](client/workloads/gpu/README.md#install-gpu-prerequisites-on-ubuntu).
The signed Docker provider kit below supports CPU workloads.

Skip this step if the pool already has a provider that can run your job.
The desktop submits and collects work. The Linux provider runs it.

1. On Ubuntu, follow the [Linux provider installation](client/PROVIDER-DOCKER.md).
   On Windows or Mac, get the [two provider files](client/PROVIDER-DOCKER.md#get-the-two-provider-files)
   and the installer digest from the operator. Guest support is experimental.
   The [Apple silicon path](client/PROVIDER-DOCKER.md#mac-with-lima) uses a
   separate Ubuntu VM. [Ten CPU jobs](client/evidence/README.md)
   passed inside one Mac guest. Cross-machine pickup from Lima and native
   Windows still need live tests.
2. After installing the supervisor, [check the machine](client/PROVIDER-DOCKER.md#check-the-host-before-enrollment).
   Resolve any failures before asking for a ten-minute enrollment token.
3. [Connect the first machine](server/README.md#connect-the-first-machine).
   Choose limits and sharing hours locally. Verify the reviewed workload,
   peer keys, sandbox and meter. Run `doctor` before enabling the poller.
4. For another machine, repeat with its own identity and token. Check both
   reports in **Administration → Fleet**. Only eligible machines can take jobs.

## Submit a job

1. [Verify and extract the desktop kit](client/DOCKER.md#install-a-signed-desktop-kit).
   [Configure private result transfers](client/DOCKER.md#transfer-files-directly-on-your-lan)
   for both peers.
2. Start the desktop and open its printed local address. Unlock it, then
   connect with the coordinator's HTTPS URL, public CA, and job submission token.
3. Choose **Text statistics**, add a small synthetic text input, and review
   the contribution-credit quote. Submit with enough credits for the
   reservation. The Hub stores the input in PostgreSQL and authorizes the
   assigned provider to fetch it.
4. Open **My jobs**, collect the verified result, and check **Usage &
   billing**. You can run the same workflow from
   [MCP in Codex](client/DOCKER.md#connect-codex-to-the-installed-desktop).

## Contribute

If you've ever lost track of a job, struggled to recover a result, or wanted
more control over a shared machine, that experience can help shape CoreKarma.
Try a walkthrough, describe where you got stuck, or pick a small fix in the
repository closest to that workflow.

- [Server](server/CONTRIBUTING.md) for scheduling, account access, PostgreSQL, and deployment.
- [Client](client/CONTRIBUTING.md) for job definitions, peer transfers, providers, and MCP.
- [Server UI](server-ui/CONTRIBUTING.md) for customer workflows, fleet visibility, and administration.
- [Client UI](client-ui/CONTRIBUTING.md) for setup, submissions, pickup, and machine controls.

You can start with documentation or sample data. To contribute compute, enroll
a machine using a token from your pool operator.

## Find help without a source checkout

After verifying and extracting your release, use the guides inside that
directory. They describe the version you installed. Older archives may
have shorter guides.

| What you installed | Open | Look for |
|---|---|---|
| Docker desktop | `DOCKER.md` | Pair the desktop, connect Codex, compare Monitor and Jobs permissions |
| Linux Docker provider, including a Linux guest | `PROVIDER-DOCKER.md` | Enroll, check readiness, pause new jobs or stop work, inspect local MCP controls |
| Native client | `FEATURES.md` | Commands and MCP permissions for the programs in `bin/` |
| Offline Docker server | `INSTALL.md` | Operator commands, token lifetimes and the restricted database login |
| Linux starter or native server | `docs/operations.md` | Operator commands, token scopes and database maintenance |

For a source checkout, browse [all workflows](server/docs/use-cases.md),
[server commands](server/docs/commands.md) or [client commands and MCP tools](client/docs/commands.md).

## Working with a coding agent

See the [workspace guide](AGENTS.md) for the sync order. Start in the component you want to change. Each guide maps the feature
list to its implementation and tests.

[Coordinator](server/AGENTS.md) · [Desktop and provider](client/AGENTS.md) ·
[Server UI](server-ui/AGENTS.md) · [Client UI](client-ui/AGENTS.md)

## Repositories and releases

The CoreKarma repository has four component directories.

- [`server/`](server/README.md) runs the coordinator. [Server features](server/FEATURES.md)
- [`client/`](client/README.md) runs the desktop and provider. [Client features](client/FEATURES.md)
- [`server-ui/`](server-ui/README.md) contains the account and administration console.
  [Server UI features](server-ui/FEATURES.md)
- [`client-ui/`](client-ui/README.md) contains the desktop and machine controls.
  [Client UI features](client-ui/FEATURES.md)

The Docker builds use the UI snapshots in the backend directories. UI authors
build and export those snapshots from the corresponding UI directory.

Get the release's filename and trusted public key from the operator. The
[release guide](server/docs/release-readiness.md) covers pairing, signing,
and qualification. Keep credentials and private fixtures out of Git.

[Verified platforms and workflows](server/docs/verification.md) ·
[Verification scope](client/evidence/README.md) ·
[Earlier ARM64 kit and upgrade verification](client/evidence/README.md)
[Paired ARM64 release verification](client/evidence/README.md)
[Use cases](server/docs/use-cases.md)
