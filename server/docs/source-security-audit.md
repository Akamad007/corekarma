# Source security audit

This review covers the four components prepared for publication and the
configuration and code paths below. The deployment target is a private LAN
or private VPC with approved providers and workloads.

| Area | Verified controls and release limits |
| --- | --- |
| Source and history | The public source has a fresh Git history and excludes raw lab receipts and workstation setup. The history check uses a pinned Gitleaks release and rejects common credential, database, and local configuration paths. Automated scanning can miss secrets in unsupported formats or arbitrary data. |
| Sessions and access | The Hub uses secure, HTTP-only, same-site cookies, origin checks for browser mutations, scoped expiring API credentials, and a separate provider mTLS identity. Password sign-in limits hash concurrency and per-account attempts. Keep the Hub behind a private network boundary. |
| Administrative access | Privileged console flows use a separate password session. The database console exposes an allowlisted projection and records supported mutations. Its artifact view exposes metadata and excludes input bytes. |
| Jobs and host access | The supervisor verifies signed dispatches and checks local policy. The qualified Linux container path applies a dedicated runtime, disabled workload networking, dropped capabilities, limits, and a read-only root. Verify the selected runtime on each advertised host. Providers control their own machines and can inspect jobs running there. |
| Results and inputs | Results are encrypted for the recipient and move directly between peers. The Hub retains receipts and stores bounded uploaded inputs in PostgreSQL. The input byte quota limits size. This review found no automatic age-based expiry for stored input bytes. Protect database access and backups and set a retention policy before accepting other people's data. |
| Release dependencies | The Rust release checks cover advisories, licenses, package sources, and banned dependencies for Linux x86-64 and ARM64. The two UI lockfiles have separate npm advisory checks. Recheck current advisories before each release. |

The client has one documented scanner exception. It is a public test identity
used to decrypt a fixed compatibility fixture. Deployment credentials are
generated separately.

See the [deployment verification guide](verification.md), the
[security reporting policy](../SECURITY.md), and the
[release qualification checklist](release-readiness.md).
