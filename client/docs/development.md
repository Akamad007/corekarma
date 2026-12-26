# Build, test and release

[Start here](../README.md#start-here) · [All workflows](../README.md#find-your-workflow) · [Feature list](../FEATURES.md)

## Make changes

The Docker build context includes Rust sources, named UI assets and the inputs
listed in `.dockerignore`. Add new embedded assets there when adding a screen.
Run `python3 scripts/check-build-context.py` on a machine with Docker Buildx to
check what reaches the image builder and verify the offline release fingerprint.

The installed client uses React, strict TypeScript and Vite for pairing, workspace unlock, the tour and checklist, batch input registration, batch upload and spending review, interrupted batch recovery, saved batch history, batch progress filters, and Docker or native MCP configuration. The batch filters are native toggle buttons with keyboard navigation. Other dashboard screens still use HTML and JavaScript. The Rust client serves the compiled assets from its own origin.

The desktop UI source lives in `client-ui/`. Use its README to build and export
a new snapshot. Rust serves the embedded files and validates all actions.

The unlock code stays in the password field and the in-flight unlock request.
The client clears the field when submitted. Rust continues to issue and check
the loopback session cookie.

- Job definitions, local policy, and wire messages live in `crates/compute-protocol`. The server vendors this crate for independent builds.
- The sandbox and independent watchdog live in `crates/compute-client/src/runtime.rs`. The network-facing process talks to its supervisor over a UID-checked Unix socket.
- The peer channel is in `peer.rs`. The CLI and dashboard reuse `consumer.rs` for upload registration, validation, and delivery.
- Approved CPU programs live in `crates/compute-workloads`. `line-stats` handles UTF-8 input. `wav-flac` handles canonical mono/stereo 16-bit PCM WAV, with a bounded duration and a fixed Rust FLAC encoder. The workload wrapper encrypts both outputs. Publish each new image through the catalog review process.

```sh
    cargo test --locked --workspace
sh scripts/test-loopback.sh
compute-cli schema
```

The offline cleanup integration test uses an already-cached PostgreSQL image pinned in the test. Run it as root inside a disposable Linux VM with Docker and cgroup v2.

```sh
COMPUTE_POOL_DISPOSABLE=yes cargo test --offline --locked -p compute-client --lib \
  offline_cleanup_reclaims_owned_docker_container -- --ignored --test-threads=1
COMPUTE_POOL_DISPOSABLE=yes cargo test --offline --locked -p compute-client --lib \
  abandoned_cgroup_setup_reclaims_only_an_empty_private_group -- --ignored --test-threads=1
COMPUTE_POOL_DISPOSABLE=yes cargo test --offline --locked -p compute-client --lib \
  retirement_only_stops_the_completed_attempt_timer -- --ignored --test-threads=1
```

Apache-2.0. [Security reporting](../SECURITY.md) · [Contributing](../CONTRIBUTING.md)

## Native release builds

[Build and inspect the Linux archive](../deploy/notices/README.md). Choose
the CLI, the provider or both. Each program has its own SHA-256 entry in
the dependency inventory. Only selected programs and their guides ship.

## Development release

Existing development archives may predate current source fixes. Use the
server repository's **Release readiness** guide to verify the source, target
platform, dependency audit, and signature before distributing a build.

The historical Linux arm64 package, SHA-256 manifest, signature and development
public key are in `dist/`. Stage a verified copy of the intended package using
an independently trusted key. [Desktop install instructions](../DOCKER.md) ·
[Provider install instructions](../PROVIDER-DOCKER.md). See [release identification](../evidence/README.md)
and [dependency audit](../evidence/dependency-audit.md).

For both Linux release targets, run `sh scripts/check-dependencies.sh` from
the source checkout with Cargo Deny 0.22.2. On Linux x86_64, add
`--download-linux-x86_64` to fetch and verify the pinned tool.

## Review a workload image

Catalog review requires an independently rebuilt OCI digest. Pass
`compute-cli review` a local `--trusted-build` JSON document with `image`,
`builder_id`, `source_uri`, and `git_commit` from the reviewed rebuild. The
command checks the pinned build, Cosign image signature, signed SLSA v1 and
SPDX 2.3 predicates, and the vulnerability threshold. Review the source
independently and protect the catalog signing key.

For an operator-controlled private registry, use the explicit `--private-registry`
option with a locally trusted Cosign public key file. Obtain the key through
an independent channel and keep it separate from the catalog signing key.
Cosign 2.6.2 supports the private verification mode. It keeps verification
off public transparency services, so retain the signed image, attestations,
and review evidence in your private audit store. The default review requires
Cosign's regular transparency verification.

```sh
cosign sign --key image.key --tlog-upload=false "$IMAGE"
cosign attest --key image.key --tlog-upload=false \
  --type https://slsa.dev/provenance/v1 --predicate provenance.json "$IMAGE"
cosign attest --key image.key --tlog-upload=false \
  --type spdxjson --predicate sbom.spdx.json "$IMAGE"
compute-cli review template.json --private-registry --image-key image.pub \
  --key catalog.key --sbom sbom.spdx.json --provenance provenance.json \
  --trusted-build independent-build.json --out reviewed-template.json
```
