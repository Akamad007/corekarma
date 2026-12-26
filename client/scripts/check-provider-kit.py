#!/usr/bin/env python3
"""Compare a pre-signing CPU provider candidate with its reviewed client checkout."""

import argparse
import os
from pathlib import Path
import re
import sys
import tarfile
import tempfile
import zlib

from desktop_kit import native_architecture
from kit_budget import MAX_NATIVE_KIT_BYTES
from kit_guides import match_installer_files
from offline_image import inspect_image
from provider_kit import IMAGE, check_layout
from release_manifest import copy_and_hash, read_file


def check_candidate(source, expected, arch, destination=None):
    if not re.fullmatch(r"[0-9a-f]{64}", expected):
        raise ValueError("Supply the trusted lowercase SHA-256 of the provider kit.")
    if destination is not None and os.path.lexists(destination):
        raise ValueError("Choose a new provider staging directory.")
    parent = destination.parent if destination is not None else None
    with tempfile.TemporaryDirectory(dir=parent) as work:
        root = Path(work) / "candidate"
        with tempfile.TemporaryFile(dir=work) as snapshot:
            digest = read_file(source, lambda stream: copy_and_hash(stream, snapshot, MAX_NATIVE_KIT_BYTES))
            if digest != expected:
                raise ValueError("Assembled provider kit checksum mismatch.")
            snapshot.seek(0)
            check_layout(snapshot, arch, extract_to=root)
        match_installer_files(root, provider=True)
        image = inspect_image(root / IMAGE, f"compute-pool-provider:offline-{arch}", release=("provider", arch))
        if (root / "provider-image.ids").read_bytes() != ("\n".join(image.ids) + "\n").encode("ascii"):
            raise ValueError("Provider image IDs differ from the Docker config or OCI manifest.")
        if destination is not None:
            root.rename(destination)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("archive", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("--stage", type=Path, help="publish inside the disposable Linux check's private workspace")
    args = parser.parse_args()
    if args.stage and (sys.platform != "linux" or os.environ.get("COMPUTE_POOL_DISPOSABLE") != "yes"):
        parser.error("Staging requires a disposable native Linux host.")
    arch = native_architecture()
    if not arch or os.environ.get("POOL_EXPECTED_BUILD_ARCH", arch) != arch:
        parser.error("Check the provider kit on its native AMD64 or ARM64 host.")
    try:
        check_candidate(args.archive, args.sha256, arch, args.stage)
    except (OSError, ValueError, EOFError, tarfile.TarError, zlib.error) as error:
        parser.exit(1, f"Provider kit rejected: {error}\n")
    print(f"Provider checkout comparison passed for linux/{arch}. No workload started.")


if __name__ == "__main__":
    main()
