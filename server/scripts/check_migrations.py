#!/usr/bin/env python3
"""Check the forward-only SQLx migration list and optionally a PostgreSQL readback."""
import argparse
import hashlib
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
DIRECTORY = Path("crates/compute-server/migrations")
MANIFEST = Path("scripts/released-migrations.sha384")


def check(root: Path, applied: Path | None = None) -> int:
    directory = root / DIRECTORY
    sources = sorted(directory.iterdir())
    lines = (root / MANIFEST).read_text(encoding="ascii").splitlines()
    if not sources or directory.is_symlink() or len(sources) != len(lines):
        raise ValueError(f"Expected exactly one entry in {MANIFEST} per migration")
    expected = []
    for number, (source, line) in enumerate(zip(sources, lines, strict=True), start=1):
        if (source.is_symlink() or not source.is_file()
                or not re.fullmatch(rf"{number:04d}_[a-z][a-z0-9_]*\.sql", source.name)):
            raise ValueError(f"Expected {number:04d}_description.sql, found {source.name}")
        payload = source.read_bytes()
        if not payload.strip():
            raise ValueError(f"Empty migration {source.name}")
        digest = hashlib.sha384(payload).hexdigest()
        if line != f"{digest}  {source.relative_to(root).as_posix()}":
            raise ValueError(f"Migration {number} differs from {MANIFEST}. Review the release history.")
        expected.append(f"{number}|{digest}|t")
    if applied is not None and applied.read_text(encoding="ascii").splitlines() != expected:
        raise ValueError("Applied SQLx versions, checksums or success flags differ from this checkout")
    return len(sources)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--applied", type=Path, help="ordered psql -XqAt output of version, hex checksum and success")
    args = parser.parse_args()
    try:
        count = check(ROOT, args.applied)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    target = " and PostgreSQL" if args.applied else ""
    print(f"PASS {count} migrations match the release manifest{target}")
