"""The offline Docker server kit has one fixed, flat set of regular files."""

import gzip
import json
import os
from pathlib import Path
import tarfile
import tempfile
import zlib

from offline_kit_limits import MAX_KIT_BYTES, MIB, check_kit_size


ROOT = "compute-pool-server"
SOURCE_FILES = ("start-container.py", "scripts/init-local.py", "scripts/lan_bind.py", "LICENSE", "SECURITY.md")
REQUIRED = frozenset(SOURCE_FILES) | {
    "compose.container.yaml", "release.json", "INSTALL.md", "docker-rollback.md", "images.tar",
    "evidence/server-sbom-receipt.json", "evidence/server-index.json", "evidence/server-image.json",
    "evidence/server-attestation.json", "evidence/server-spdx-statement.json",
    "evidence/server-provenance-statement.json", "evidence/postgres-index.json", "evidence/postgres-image.json",
}
# Earlier format 2 archives supported only the bundled database.
EXTERNAL_FILES = {"compose.external.yaml", "external-postgres.md"}
OPTIONAL = {"evidence/server-provenance-attestation.json"} | EXTERNAL_FILES
MAX_SUPPORT_BYTES = 16 * MIB


def file_info(name, size):
    info = tarfile.TarInfo(name)
    info.size, info.mode = size, 0o644
    return info


def check_support_files(sizes):
    if not sizes.keys() <= (REQUIRED | OPTIONAL) or any(size <= 0 for size in sizes.values()):
        raise ValueError("Unexpected or empty server kit file")
    if sum(sizes.values()) > MAX_SUPPORT_BYTES or sizes.get("release.json", 0) > 64 * 1024:
        raise ValueError("Server kit metadata exceeds its size limit")


def copy_member(stream, target, size):
    target.parent.mkdir(mode=0o700, exist_ok=True)
    with os.fdopen(os.open(target, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as out:
        remaining = size
        while remaining:
            chunk = stream.read(min(remaining, MIB))
            if not chunk:
                raise ValueError("Incomplete server kit file")
            out.write(chunk)
            remaining -= len(chunk)
    padding = -size % tarfile.BLOCKSIZE
    if stream.read(padding) != bytes(padding):
        raise ValueError("Invalid server kit file padding")


def unpack(stream, root):
    # Inspect one standard header before reading its payload. The packer
    # never emits PAX or GNU extensions, sparse files, links or directories.
    seen = set()
    support = {}
    while True:
        block = stream.read(tarfile.BLOCKSIZE)
        if block == bytes(tarfile.BLOCKSIZE):
            end = tarfile.BLOCKSIZE
            end += -(stream.tell() + end) % tarfile.RECORDSIZE
            if stream.read(end + 1) != bytes(end):
                raise ValueError("Invalid server kit end marker or trailing data")
            break
        member = tarfile.TarInfo.frombuf(block, "ascii", "strict")
        name = member.name.removeprefix(ROOT + "/")
        if name in seen:
            raise ValueError("Repeated server kit file")
        if name == "images.tar":
            check_kit_size(member.size)
        else:
            support[name] = member.size
            check_support_files(support)
        if block != file_info(f"{ROOT}/{name}", member.size).tobuf():
            raise ValueError("Unexpected server kit header")
        seen.add(name)
        copy_member(stream, root / name, member.size)
    if not REQUIRED <= seen:
        raise ValueError("Server kit is missing required files")
    if seen & EXTERNAL_FILES and not EXTERNAL_FILES <= seen:
        raise ValueError("Incomplete external PostgreSQL installation files")


def install(source, destination, stage):
    """Publish only a complete directory extracted from an authenticated snapshot."""
    if os.name != "posix":
        raise ValueError("Install the server on Linux")
    check_kit_size(source.lstat().st_size)
    destination.mkdir(mode=0o700)
    try:
        with tempfile.TemporaryDirectory(dir=destination) as temporary:
            work = Path(temporary)
            stage(work, MAX_KIT_BYTES)
            root = work / ROOT
            root.mkdir(mode=0o700)
            try:
                with gzip.open(work / source.name, "rb") as stream:
                    unpack(stream, root)
            except (EOFError, tarfile.TarError, zlib.error) as error:
                raise ValueError("Invalid or truncated server kit") from error
            release = json.loads((root / "release.json").read_bytes())
            if not isinstance(release, dict) or release.get("format") != 2:
                raise ValueError("Unsupported server kit format")
            platform = release.get("platform")
            version = release.get("version")
            if (not isinstance(version, str) or not version or platform not in ("linux/amd64", "linux/arm64")
                    or source.name != f"{ROOT}-{version}-{platform.replace('/', '-')}.tar.gz"):
                raise ValueError("Server kit name must match its version and Linux platform")
            root.rename(destination / ROOT)
    except BaseException:
        if not any(destination.iterdir()):
            destination.rmdir()
        raise
