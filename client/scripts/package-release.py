#!/usr/bin/env python3
"""Package native binaries from this workspace, its inventory, and dependency notices."""

import os
from pathlib import Path

from command_guide import reference
from native_archive import inventory, main, publish
from sbom import FFLATE_LICENSE, IROH, UNLOCK_LICENSE, build as build_sbom

ROOT = Path(__file__).resolve().parents[1]
NATIVE = ROOT / "deploy/native"
BINARIES = {
    "compute-cli": ("consumer", "Validate and submit jobs, schedule runs, inspect usage, collect results and resume job archives."),
    "compute-agent": ("provider", "Share qualified Linux CPU capacity, control admission locally and renew the machine certificate automatically."),
    "line-stats": ("workloads", "Compute deterministic text statistics inside the approved workload image."),
    "wav-flac": ("workloads", "Convert approved PCM WAV input to FLAC inside the approved workload image."),
}
CONSUMER_EXAMPLES = (
    "cpu.json", "cpu-credit.json", "gpu-credit.json", "vector-0.json", "vector-1.json", "input.txt", "media.json", "tone.wav", "vancouver.json",
    "job.schema.json", "job-batch.json", "job-batch.schema.json", "schedule.schema.json",
)


def native_files(binaries):
    """Include only guides, examples and service files for the shipped binaries."""
    members = {f"bin/{name}": binaries / name for name in BINARIES if os.path.lexists(binaries / name)}
    if not members:
        raise ValueError("No release binaries for this workspace")
    members.update({"LICENSE": ROOT / "LICENSE", "SECURITY.md": ROOT / "SECURITY.md",
                    "README.md": NATIVE / "README.md", "AGENTS.md": NATIVE / "AGENTS.md"})
    features = ["# Included features", ""]
    for name, (guide, description) in BINARIES.items():
        if f"bin/{name}" in members:
            members[f"{guide}.md"] = NATIVE / f"{guide}.md"
            features.append(f"- [`bin/{name}`]({guide}.md) · {description}")
    commands = reference(ROOT, consumer="bin/compute-cli" in members, provider="bin/compute-agent" in members)
    if commands:
        features.extend(("", commands))
    members["FEATURES.md"] = ("\n".join(features) + "\n").encode()
    if "bin/compute-cli" in members:
        members["GPU-PRICING.md"] = ROOT / "GPU-PRICING.md"
        for name in CONSUMER_EXAMPLES:
            members[f"examples/{name}"] = ROOT / "examples" / name
    if "bin/compute-agent" in members:
        members["install-provider.sh"] = NATIVE / "install-provider.sh"
        for path in ("examples/overnight-provider.json", "deploy/compute-pool-agent.service",
                     "deploy/compute-pool-helper.service"):
            members[path] = ROOT / path
    return members


def package(args, metadata):
    binaries = args.binaries
    members = native_files(binaries)
    metadata, programs = inventory(members, args, metadata)
    transport = any(Path(p["manifest_path"]).parent.resolve() == IROH and p["source"] is None
               for p in metadata["packages"])
    if ("bin/compute-cli" in members or "bin/compute-agent" in members) and not transport:
        raise ValueError("Client build metadata must include the reviewed Iroh transport")
    if transport:
        members["notices/iroh-1.5.0/compute-pool.patch"] = ROOT / "vendor/iroh-peer-egress.patch"
    has_ui = "bin/compute-cli" in members
    if has_ui:
        members["notices/fflate-0.8.2/LICENSE"] = FFLATE_LICENSE
        members["notices/frontend/LICENSES.md"] = UNLOCK_LICENSE
    bom = build_sbom(metadata, include_frontend=has_ui)
    return publish(args, members, metadata, programs, bom)


if __name__ == "__main__":
    main(package)
