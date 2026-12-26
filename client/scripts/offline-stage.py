#!/usr/bin/env python3
"""Allocate or reopen a private shared directory for one native release run."""

import argparse
import os
from pathlib import Path
import re
import stat


def owned_directory(path):
    info = path.lstat()
    if not (stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
            and stat.S_IMODE(info.st_mode) == 0o700):
        raise ValueError(f"Use a 0700 directory owned by the dedicated release runner: {path}")


def stage_path(root, stage_id, create=False):
    if not root.is_absolute():
        raise ValueError("Set POOL_OFFLINE_RELEASE_ROOT to the absolute path of the shared release directory")
    if not re.fullmatch(r"[1-9][0-9]*-[1-9][0-9]*-[0-9a-f]{40}", stage_id):
        raise ValueError("Expected a workflow run ID, attempt number and full Git commit")
    owned_directory(root)
    path = root / stage_id
    if create:
        path.mkdir(mode=0o700)
    owned_directory(path)
    return path


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("create", "path"))
    parser.add_argument("stage_id")
    args = parser.parse_args()
    try:
        print(stage_path(Path(os.environ.get("POOL_OFFLINE_RELEASE_ROOT", "")),
                         args.stage_id, create=args.operation == "create"))
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
