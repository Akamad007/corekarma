# CoreKarma development

CoreKarma is one Git repository. The server, client, and their web interfaces
keep their own build directories and dependency locks.

| Component | Instructions |
| --- | --- |
| Rust coordinator and PostgreSQL | [server/AGENTS.md](server/AGENTS.md) |
| Rust client, provider and MCP | [client/AGENTS.md](client/AGENTS.md) |
| Hub web console | [server-ui/AGENTS.md](server-ui/AGENTS.md) |
| Client web interface | [client-ui/AGENTS.md](client-ui/AGENTS.md) |

Build the UIs in their source directories. When changing the client UI or shared
modules, sync the embedded client snapshot before syncing the Rust protocol to
the server. Run these checks from the repository root.

```sh
sh client-ui/scripts/sync-embedded.sh --check client
sh server/scripts/sync-protocol.sh --check client
sh server-ui/scripts/sync-embedded.sh --check server
```

Use the [installation guide](START-HERE.md) and [release checks](server/docs/release-readiness.md).
Keep keys, local deployment details, databases, customer files, and private
test evidence outside tracked source. Use disposable test environments and
synthetic data for integration tests.
