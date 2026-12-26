# CoreKarma native client

Run approved CPU jobs and exchange results on a private network. The
coordinator keeps job and billing records. The peers hold the files.
The provider's administrator can inspect data during execution.

## Start here

1. Use a release built for this host's operating system and architecture.
   Verify the signed archive against the independently trusted release key
   before extracting it into an empty, private directory. If someone else
   supplied this folder, confirm the archive and signature before running it.
2. From the extracted directory, inspect `ls -l bin` and open
   [Included features and command tables](FEATURES.md). Follow the guide for the program you
   want to use. Its first check works offline.
3. For online use, obtain the private coordinator address, CA certificate
   and scoped access from the pool operator. Keep inbound access restricted
   to the trusted LAN. Leave router port forwarding off.

## Upgrade or remove

Extract upgrades into a fresh directory. Keep keys, credentials, peer
files and provider journals outside the release. Stop services using the
old binaries before replacing them. Preserve pending results and private
state through the upgrade. Remove the old release directory only after
checking the replacement.

See [Security reporting](SECURITY.md), [automation rules](AGENTS.md),
[license](LICENSE) and [dependency inventory](SBOM.cdx.json). Dependency
notices are under `notices/`.

After verifying the archive signature, compare `sha256sum bin/*` with
the application hashes in `SBOM.cdx.json`. The crate list covers all
programs in this archive, including build dependencies. Check `notices/`
for Rust library licenses and the musl copyright on musl builds.
