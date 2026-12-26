#!/usr/bin/env python3
"""Check all Git refs for credentials and files that belong outside Git."""

import os
from pathlib import PurePosixPath
import shutil
import subprocess
import sys


PRIVATE_DIRECTORIES = {".agents", ".aws", ".codex", ".local", ".ssh"}
PRIVATE_FILENAMES = {
    ".netrc", ".pypirc", "id_dsa", "id_ecdsa", "id_ed25519", "id_rsa",
}
PRIVATE_SUFFIXES = {
    ".db", ".dump", ".key", ".p12", ".pem", ".pfx", ".pgdump", ".sqlite", ".sqlite3",
}


def private_path(path):
    file = PurePosixPath(path.lower())
    if PRIVATE_DIRECTORIES.intersection(file.parts[:-1]):
        return True
    if file.name in PRIVATE_FILENAMES:
        return True
    if file.name == ".env" or file.name.startswith(".env."):
        return file.name != ".env.example"
    return file.suffix in PRIVATE_SUFFIXES


def main():
    history = subprocess.check_output(
        ["git", "log", "--all", "--full-history", "-m", "--format=",
         "--name-only", "-z", "--"]
    )
    paths = {os.fsdecode(path.lstrip(b"\n")) for path in history.split(b"\0") if path}
    private = sorted(path for path in paths if private_path(path))
    if private:
        for path in private:
            print(f"Private file in Git history: {path!r}", file=sys.stderr)
        return 1

    scanner = shutil.which("gitleaks")
    if scanner is None:
        print("Install Gitleaks before running the publication check.", file=sys.stderr)
        return 2
    return subprocess.run(
        [scanner, "git", "--log-opts=--all --full-history -m",
         "--redact=100", "--no-banner", "."],
        check=False,
    ).returncode


if __name__ == "__main__":
    raise SystemExit(main())
