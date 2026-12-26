#!/usr/bin/env python3
"""Compare every vendored file to the pinned registry archive and reviewed diff."""
import difflib
import hashlib
import sys
import tarfile
from pathlib import Path

root = Path(__file__).resolve().parents[1]
package = "iroh-1.5.0"
upstream = "40ac5d8330439176254581b6db4bc6f1d947d7cc741fda4e04b96d758addf1db"
archive_path = Path(sys.argv[1])
if hashlib.sha256(archive_path.read_bytes()).hexdigest() != upstream:
    sys.exit("Iroh registry archive checksum differs")

directory = root / "vendor" / package
paths = list(directory.rglob("*"))
if any(path.is_symlink() for path in paths):
    sys.exit("unexpected symlink in vendored source")
files = {path.relative_to(directory).as_posix() for path in paths if path.is_file()}
changed = {"src/endpoint.rs", "src/socket.rs", "src/socket/transports.rs"}
patch = []
with tarfile.open(archive_path, "r:gz") as archive:
    originals = {member.name.removeprefix(package + "/"): member
                 for member in archive if member.isfile()}
    if originals.keys() != files:
        sys.exit(f"vendored file set differs: {sorted(files ^ originals.keys())}")
    for name in sorted(files):
        before = archive.extractfile(originals[name]).read()
        after = (directory / name).read_bytes()
        if name in changed:
            patch.extend(difflib.diff_bytes(
                difflib.unified_diff, before.splitlines(keepends=True),
                after.splitlines(keepends=True), f"a/{name}".encode(), f"b/{name}".encode()
            ))
        elif before != after:
            sys.exit(f"unreviewed vendor change in {name}")
actual = b"".join(patch)
if actual != (root / "vendor/iroh-peer-egress.patch").read_bytes():
    sys.exit("vendored source differs from the reviewed transport patch")
print(f"Verified {len(files)} upstream files and patch SHA-256 {hashlib.sha256(actual).hexdigest()}")
