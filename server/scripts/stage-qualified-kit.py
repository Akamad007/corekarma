#!/usr/bin/env python3
"""Retain the exact install-tested archive in private storage for offline signing."""

import argparse
import hashlib
import os
from pathlib import Path
import re
import stat
import tempfile

from offline_kit_limits import MIB, check_kit_size


def stage_kit(source, root, expected):
    if not re.fullmatch(r"[0-9a-f]{64}", expected):
        raise ValueError("Expected the SHA-256 from the verified test manifest")
    if not re.fullmatch(r"compute-pool-server-[0-9a-f]{40}-linux-(amd64|arm64)\.tar\.gz", source.name):
        raise ValueError("Expected a server archive named for its release commit and architecture")
    info = root.lstat()
    if (not root.is_absolute() or not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o700):
        raise ValueError("Use an absolute, runner-owned private staging directory (0700)")
    directory = root / expected
    if os.path.lexists(directory):
        raise FileExistsError(f"Release staging path already exists: {directory}")
    # Keep the candidate invisible at its final path until every copied byte matches.
    # A per-digest directory also allows two architectures or runs to share this root.
    with os.fdopen(os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode):
            raise ValueError("Expected a regular archive file")
        check_kit_size(info.st_size)
        remaining = info.st_size
        with tempfile.NamedTemporaryFile(dir=root) as staged:
            digest = hashlib.sha256()
            while remaining:
                block = stream.read(min(remaining, MIB))
                if not block:
                    raise ValueError("Archive changed during staging")
                staged.write(block)
                digest.update(block)
                remaining -= len(block)
            if stream.read(1):
                raise ValueError("Archive changed during staging")
            if digest.hexdigest() != expected:
                raise ValueError("Archive differs from the install-tested SHA-256")
            staged.flush()
            os.fsync(staged.fileno())
            directory.mkdir(mode=0o700)
            target = directory / source.name
            try:
                os.link(staged.name, target)
            except OSError:
                directory.rmdir()
                raise
    return target


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("stage", type=Path)
    parser.add_argument("tested_sha256")
    args = parser.parse_args()
    try:
        print(stage_kit(args.archive, args.stage, args.tested_sha256))
    except (OSError, ValueError) as exc:
        parser.exit(1, f"{exc}\n")
