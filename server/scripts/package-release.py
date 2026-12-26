#!/usr/bin/env python3
"""Package native binaries from this workspace, its inventory, and dependency notices."""

import os
from pathlib import Path

from native_archive import inventory, main, publish
from package_docs import aws_kit, native_guides, operations
from sbom import SIGNIN_LICENSE, build as build_sbom

ROOT = Path(__file__).resolve().parents[1]
BINARIES = ("compute-server",)


def package(args, metadata):
    binaries = args.binaries
    # Look up this workspace's known executables, ignoring unrelated build artifacts.
    members = {"bin/" + name: binaries / name for name in BINARIES if os.path.lexists(binaries / name)}
    if not members:
        raise ValueError("No release binaries for this workspace")
    # Keep native instructions independent of checkout-only launchers and Docker kits.
    members.update(native_guides(ROOT))
    members.update(aws_kit(ROOT))
    members["docs/operations.md"] = operations(ROOT)
    for document in (
        "LICENSE", "SECURITY.md", "CHANGELOG.md",
        "docs/billing.md", "docs/console.md", "docs/logging.md", "docs/provider-capacity.md",
    ):
        members[document] = ROOT / document
    members["notices/frontend-LICENSES.md"] = SIGNIN_LICENSE
    metadata, programs = inventory(members, args, metadata)
    bom = build_sbom(metadata)
    return publish(args, members, metadata, programs, bom)


if __name__ == "__main__":
    main(package)
