# Verification scope

Use the [desktop checks](../docs/desktop-checks.md) to qualify the exact
installer, runtime, and target platform you plan to distribute. Raw receipts
from private lab deployments are held outside this repository.

- The Linux client has executed the approved CPU transformation under gVisor
  and the NVIDIA vector-add workload on an RTX 4070 Ti.
- A Mac-hosted Linux client has submitted both workloads and verified and
  collected the encrypted outputs. This covers that client setup. Native
  Windows installation and other platforms need their own release checks.
- NVIDIA reporting in that run covered allocation time and fixed
  verified-result pricing. See [GPU pricing](../GPU-PRICING.md) for meter
  eligibility.

[Dependency audit](dependency-audit.md) · [Cargo SBOM](cargo.cdx.json)
