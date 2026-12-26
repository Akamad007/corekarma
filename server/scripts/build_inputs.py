"""Fingerprint the coordinator inputs included in an offline image build."""

import argparse
import hashlib
from pathlib import Path
import re
import stat


SOURCE_LABEL = "io.compute-pool.build-inputs-sha256"


def build_inputs_sha256(root, *, check_context=False):
    root = root.resolve()
    rules = [line.strip() for line in (root / ".dockerignore").read_text().splitlines()
             if line.strip() and not line.lstrip().startswith("#")]
    if not rules or rules[0] != "**":
        raise ValueError("The Docker context must start with a deny-all rule")
    files = set()
    for rule in rules[1:]:
        if not re.fullmatch(r"![\w.-]+(?:/[\w.-]+)*(?:/\*\*/\*\.rs|/\*\.[\w.-]+)?", rule):
            raise ValueError(f"Unsupported Docker context rule: {rule}")
        pattern = rule[1:]
        if ".." in Path(pattern).parts:
            raise ValueError("Docker build input outside the checkout")
        paths = root.glob(pattern) if "*" in pattern else [root / pattern]
        for path in paths:
            if path.resolve() != path or not stat.S_ISREG(path.lstat().st_mode):
                raise ValueError(f"Expected a regular build input: {path.relative_to(root)}")
            files.add(path.relative_to(root).as_posix())
    if check_context:
        actual = {p.relative_to(root).as_posix() for p in root.rglob("*")
                  if p.is_symlink() or not p.is_dir()}
        if actual != files:
            raise ValueError(f"Copied files differ from the release allowlist: {sorted(actual ^ files)[:8]}")
    digest = hashlib.sha256(b"compute-pool-server-build-inputs-v1\x00")
    for name in sorted(files):
        with (root / name).open("rb") as source:
            digest.update(name.encode("utf-8") + b"\x00" + hashlib.file_digest(source, "sha256").digest())
    return digest.hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--expect", help="required source digest for an offline release build")
    parser.add_argument("--check-context", action="store_true")
    args = parser.parse_args()
    try:
        actual = build_inputs_sha256(Path(__file__).resolve().parents[1], check_context=args.check_context)
        if args.expect and args.expect != actual:
            raise ValueError("Copied coordinator build inputs differ from the requested release digest")
        print(actual)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
