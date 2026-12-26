# CoreKarma

*Give compute. Get compute.*

Put spare CPU capacity to work on your private network. Submit an approved
job from your desktop, follow it across machines and collect the result
directly from the provider. Each machine owner chooses what to share and when.

**[Start here](START-HERE.md)** · [Use cases](server/docs/use-cases.md) · [Verified platforms](server/docs/verification.md)

[Publication checklist](PUBLISHING.md)

Host the coordinator on [private AWS infrastructure](server/deploy/aws/README.md),
[connect an existing PostgreSQL server](server/docs/external-postgres.md)
or [install a local pool](server/docs/container-bundle.md).
The coordinator stores bounded job inputs in PostgreSQL. Peers transfer
encrypted results directly.

## Find a feature

| Task | Guide |
|---|---|
| Run a job, schedule work or recover a batch | [Customer workflows](server/docs/use-cases.md#customer) · [Desktop screens](client-ui/FEATURES.md) |
| Control sharing and see earnings | [Provider workflows](server/docs/use-cases.md#provider) · [Pause, drain or stop](client/docs/provider.md#choose-a-stop-control) |
| Automate jobs and machines | [CLI commands](client/docs/commands.md) · [MCP tools and permissions](client/docs/commands.md#consumer-mcp) |
| Manage users, fleet, audit and balances | [Administration](server/docs/use-cases.md#administrator) · [Console screens](server-ui/FEATURES.md) |
| Deploy or recover the coordinator | [Operator commands](server/docs/commands.md) · [Restore procedure](server/docs/docker-rollback.md) |

## Choose a component

All four components live in this repository. Clone once and use the component
guides for installation or development.

[Contributing](CONTRIBUTING.md) · [Security reporting](SECURITY.md)

| Component | What it does |
| --- | --- |
| [CoreKarma Hub](server/README.md) | Coordinates jobs, schedules, accounts and usage on Linux with PostgreSQL. |
| [CoreKarma Node](client/README.md) | Submits jobs, retrieves results and lets qualified Linux providers share compute. |
| [Hub UI](server-ui/README.md) | Provides the customer and administrator web console. |
| [Node UI](client-ui/README.md) | Provides the desktop workspace and local machine controls. |

## How Karma works

Every job requires contribution credits, including in a private pool. The
first qualifying CPU offer earns **10 Karma credits once per account**.
Further credits come from accepted work for other people.
[See eligibility and settlement rules](server/docs/billing.md).

The verified CPU path uses Linux and gVisor. NVIDIA vector-add is a preview
for qualified hosts and uses fixed result pricing. See the
[release checks](server/docs/release-readiness.md) for GPU qualification,
payment availability, and platform limits.
