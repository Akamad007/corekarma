"""Shared layout for the signed Linux CPU provider kit."""

import gzip
import hashlib
import tarfile
import tempfile

from kit_budget import MAX_NATIVE_KIT_BYTES
from release_evidence import copy_bounded, file_sha256

ROOT = "compute-pool-provider/"
LAUNCHERS = {"start-provider.sh", "stage-provider-agent.sh"}
INSTALL_FILES = LAUNCHERS | {
    "compose.provider.yaml",
    "compose.provider.lan.yaml",
    "docker-local.sh",
    "provider-image.sh",
    "LICENSE",
    "SECURITY.md",
    "deploy/compute-pool-helper.service",
    "examples/overnight-provider.json",
}
IMAGE = "provider-image.tar.gz"
MEMBERS = INSTALL_FILES | {
    IMAGE,
    "provider-image.arch",
    "provider-image.sha256",
    "provider-image.ids",
    "README.md",
    "DOCKER.md",
    "PROVIDER-DOCKER.md",
}
# The image is already compressed. Allow 2 MiB for guides, scripts and tar headers.
MAX_EXPANDED = MAX_NATIVE_KIT_BYTES + 2 * 1024 * 1024


class LayoutError(ValueError):
    """Only fixed installer diagnostics may reach the terminal."""


def header(name, size):
    if name not in MEMBERS:
        raise LayoutError("Unexpected provider kit file")
    info = tarfile.TarInfo(ROOT + name)
    info.mode = 0o755 if name in LAUNCHERS else 0o644
    info.size = size
    return info


def check_layout(source, arch, *, extract_to=None):
    """Validate the full layout before optional extraction in a private scratch directory."""
    with tempfile.TemporaryFile() as raw, gzip.open(source, "rb") as compressed:
        size = copy_bounded(compressed, raw, MAX_EXPANDED)
        raw.seek(0)
        remaining = MEMBERS.copy()
        end = 0
        with tarfile.open(fileobj=raw, mode="r:") as kit:
            for member in kit:
                name = member.name.removeprefix(ROOT)
                if name not in remaining or member.size <= 0:
                    raise LayoutError("Invalid or repeated provider kit member")
                # Only accept the packager's regular files. Reject path aliases,
                # links, sparse data and extended headers before guest extraction.
                raw.seek(end)
                if raw.read(tarfile.BLOCKSIZE) != header(name, member.size).tobuf():
                    raise LayoutError("Unexpected provider kit header")
                remaining.remove(name)
                end = kit.offset
            raw.seek(end)
            if remaining or size - end < 2 * tarfile.BLOCKSIZE or any(raw.read()):
                raise LayoutError("Incomplete kit or trailing provider data")
            if (
                kit.extractfile(ROOT + "provider-image.arch").read(16)
                != f"{arch}\n".encode()
            ):
                raise LayoutError(f"Choose the {arch} provider kit for this guest.")
            if extract_to is None:
                digest = file_sha256(kit.extractfile(ROOT + IMAGE), MAX_EXPANDED)
            else:
                extract_to.mkdir(mode=0o700)
                checksum = hashlib.sha256()
                for name in sorted(MEMBERS):
                    path = extract_to / name
                    path.parent.mkdir(mode=0o700, exist_ok=True)
                    with kit.extractfile(ROOT + name) as src, path.open("xb") as dst:
                        copy_bounded(src, dst, MAX_NATIVE_KIT_BYTES, checksum if name == IMAGE else None)
                    path.chmod(0o700 if name in LAUNCHERS else 0o600)
                digest = checksum.hexdigest()
            if kit.extractfile(ROOT + "provider-image.sha256").read(128) != (
                f"{digest}  {IMAGE}\n".encode()
            ):
                raise LayoutError("Provider image checksum mismatch")
