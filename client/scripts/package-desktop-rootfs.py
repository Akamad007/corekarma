#!/usr/bin/env python3
"""Create the fixed filesystem for an offline client image from a static Linux build."""
import argparse
import io
from pathlib import Path
import subprocess
import tarfile

from release_evidence import (
    DOC_DIR, MAX_NOTICES_BYTES, MAX_RUNTIME_BYTES, MAX_RUNTIME_MIB, MAX_SBOM_BYTES, NOTICES, SBOM,
    elf_sha256, file_sha256, verify_evidence,
)

p = argparse.ArgumentParser()
p.add_argument("--role", choices=["desktop", "provider"], default="desktop")
p.add_argument("binary", type=Path)
p.add_argument("output", type=Path)
p.add_argument("--arch", required=True, choices=["amd64", "arm64"])
p.add_argument("--evidence", type=Path, required=True, help="Directory produced by image-evidence.py")
args = p.parse_args()
binary_name = "compute-agent" if args.role == "provider" else "compute-cli"
program = subprocess.check_output(["readelf", "-lW", str(args.binary)], text=True)
dynamic = subprocess.check_output(["readelf", "-dW", str(args.binary)], text=True)
if "INTERP" in program or "(NEEDED)" in dynamic:
    p.error("expected a statically linked Linux executable")
with args.binary.open("rb") as binary, (args.evidence / NOTICES).open("rb") as notices, (
    args.evidence / SBOM
).open("rb") as sbom:
    try:
        verify_evidence(
            sbom.read(MAX_SBOM_BYTES + 1), file_sha256(notices, MAX_NOTICES_BYTES),
            elf_sha256(binary, args.arch, MAX_RUNTIME_BYTES), binary_name, args.arch,
        )
    except ValueError as exc:
        p.error(str(exc))

root = Path(__file__).resolve().parents[1]
directories = [
    ("usr", 0o755, 0), ("usr/local", 0o755, 0), ("usr/local/bin", 0o755, 0),
    ("usr/share", 0o755, 0), ("usr/share/doc", 0o755, 0), (DOC_DIR, 0o755, 0),
    ("state", 0o700, 10001),
]
files = [(f"{DOC_DIR}/LICENSE", (root / "LICENSE").read_bytes())]
if args.role == "desktop":
    directories.extend([("etc", 0o755, 0), ("run", 0o755, 0),
                        ("run/compute-client", 0o700, 10001), ("tmp", 0o1777, 0)])
    files.extend([("etc/passwd", b"client:x:10001:10001:Compute Pool:/state:/nonexistent\n"),
                  ("etc/group", b"client:x:10001:\n")])
with tarfile.open(args.output, "x") as out:
    for name, mode, owner in directories:
        item = tarfile.TarInfo(name)
        item.type, item.mode, item.uid, item.gid = tarfile.DIRTYPE, mode, owner, owner
        out.addfile(item)
    for name, data in files:
        item = tarfile.TarInfo(name)
        item.mode, item.size = 0o444, len(data)
        out.addfile(item, io.BytesIO(data))
    for name, mode, path in [
        ("usr/local/bin/" + binary_name, 0o555, args.binary),
        (f"{DOC_DIR}/{SBOM}", 0o444, args.evidence / SBOM),
        (f"{DOC_DIR}/{NOTICES}", 0o444, args.evidence / NOTICES),
    ]:
        item = tarfile.TarInfo(name)
        item.mode, item.size = mode, path.stat().st_size
        with path.open("rb") as source:
            out.addfile(item, source)

if args.output.stat().st_size > MAX_RUNTIME_BYTES:
    args.output.unlink()
    p.error(f"root filesystem exceeds {MAX_RUNTIME_MIB} MiB")
