#!/usr/bin/env python3
"""Assemble the Linux coordinator kit from a tested binary and its release notices."""
import argparse
import gzip
import io
import os
from pathlib import Path
import stat
import tarfile
import tempfile

from package_docs import operations
from sbom import SIGNIN_LICENSE

parser = argparse.ArgumentParser()
for name in ("binary", "sbom", "notices", "output"):
    parser.add_argument(name, type=Path)
args = parser.parse_args()
root = Path(__file__).resolve().parents[1]
files = {
    "bin/compute-server": args.binary,
    "server.cdx.json": args.sbom,
    "notices.zip": args.notices,
    "frontend-LICENSES.md": SIGNIN_LICENSE,
    "README.md": root / "STARTER.md",
    "docs/operations.md": operations(root),
    **{name: root / name for name in (
        "start.sh", "compose.yaml", "scripts/init-local.py", "scripts/lan_bind.py",
        "docs/console.md", "docs/billing.md", "CHANGELOG.md",
        "LICENSE", "SECURITY.md",
    )},
}
# Publish only after all inputs have been read and the compressed archive closed.
with tempfile.NamedTemporaryFile(dir=args.output.parent) as staged:
    with gzip.GzipFile(filename="", mode="wb", fileobj=staged, mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w|") as archive:
            for name, value in sorted(files.items()):
                info = tarfile.TarInfo("compute-pool-server/" + name)
                info.mode = 0o755 if name in ("bin/compute-server", "start.sh") else 0o644
                if isinstance(value, bytes):
                    info.size = len(value)
                    archive.addfile(info, io.BytesIO(value))
                    continue
                fd = os.open(value, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
                with os.fdopen(fd, "rb") as source:
                    meta = os.fstat(source.fileno())
                    if not stat.S_ISREG(meta.st_mode):
                        raise ValueError(f"regular file required for {name}")
                    info.size = meta.st_size
                    archive.addfile(info, source)
    staged.flush()
    os.fsync(staged.fileno())
    os.link(staged.name, args.output)
