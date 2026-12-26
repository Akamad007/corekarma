#!/usr/bin/env python3
"""Invalidate only mutable path dependencies before using a shared release target cache."""

import argparse
import json
from pathlib import Path
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("metadata", type=Path)
    parser.add_argument("--target")
    args = parser.parse_args()
    packages = json.loads(args.metadata.read_text())["packages"]
    local = sorted(p["id"] for p in packages if p["source"] is None)
    if not local:
        parser.error("Cargo metadata contains no workspace or local path packages")
    command = ["cargo", "clean", "--locked", "--release"]
    for package in local:
        command.extend(["--package", package])
    # Cross-compilation uses host directories for build scripts and proc macros.
    subprocess.run(command, check=True)
    if args.target:
        subprocess.run([*command, "--target", args.target], check=True)


if __name__ == "__main__":
    main()
