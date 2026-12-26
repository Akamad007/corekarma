# Verification scope

Use the [release checks](../docs/release-readiness.md) to qualify the exact
revision and package you intend to deploy. Earlier tests used private lab
accounts and machines. Their raw receipts are held outside this repository.

- Linux gVisor CPU execution has been exercised with encrypted peer delivery,
  PostgreSQL credit reservation, settlement, and delivery replay.
- The encrypted NVIDIA vector-add workload has been exercised on an RTX
  4070 Ti. It used fixed result pricing and reported allocation time.
  Utilization-based GPU billing and other GPUs require separate qualification.
- Coverage for Windows, AWS, and payment flows varies by release. See the
  [verification guide](../docs/verification.md) for how to reproduce checks and
  what they establish.

[Dependency audit](dependency-audit.md) · [Cargo SBOM](cargo.cdx.json)
