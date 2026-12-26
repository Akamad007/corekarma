"""Identify the client source and recipes admitted to the Docker build context."""

import argparse
import hashlib
from pathlib import Path
import re
import stat


SOURCE_PROPERTY = "compute-pool:docker-build-inputs-sha256"


def build_inputs_sha256(root, *, check_context=False):
    root = root.resolve()
    rules = [line.strip() for line in (root / ".dockerignore").read_text().splitlines()
             if line.strip() and not line.lstrip().startswith("#")]
    if not rules or rules[0] != "**":
        raise ValueError("Client Docker context must start with a deny-all rule")
    files = set()
    for rule in rules[1:]:
        # Keep Python's release fingerprint and BuildKit's allowlist in sync.
        # Allow exact files, immediate file extensions and nested Rust sources.
        if not re.fullmatch(r"![\w.-]+(?:/[\w.-]+)*(?:/\*\*/\*\.rs|/\*\.[\w.-]+)?", rule):
            raise ValueError(f"Unsupported client Docker context rule: {rule}")
        pattern = rule[1:]
        if ".." in Path(pattern).parts:
            raise ValueError("Client Docker context path escapes checkout")
        paths = root.glob(pattern) if "*" in pattern else (root / pattern,)
        for path in paths:
            mode = path.lstat().st_mode
            if path.resolve() != path or not (stat.S_ISDIR(mode) or stat.S_ISREG(mode)):
                raise ValueError(f"Unsupported client Docker input: {path.relative_to(root)}")
            if stat.S_ISREG(mode):
                files.add(path.relative_to(root).as_posix())
    if check_context:
        actual = {p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_symlink() or not p.is_dir()}
        if actual != files:
            different = sorted(actual ^ files)
            raise ValueError(f"Copied client build inputs differ from allowlist ({len(different)}): {different[:8]}")
    digest = hashlib.sha256(b"compute-pool-client-build-inputs-v1\x00")
    for name in sorted(files):
        with (root / name).open("rb") as source:
            digest.update(name.encode("utf-8") + b"\x00" + hashlib.file_digest(source, "sha256").digest())
    return digest.hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--expect", help="require the copied checkout to have this release digest")
    parser.add_argument("--check-context", action="store_true")
    args = parser.parse_args()
    actual = build_inputs_sha256(Path(__file__).resolve().parents[1], check_context=args.check_context)
    if args.expect and args.expect != actual:
        parser.exit(1, "Copied client build inputs differ from the requested release digest.\n")
    print(actual)
