#!/usr/bin/env python3
"""Validate the offline Docker images and assemble a desktop kit."""
import argparse
from pathlib import Path
import shutil
import tempfile
import zipfile

from desktop_kit import ARCHITECTURES, EXECUTABLES, PREFIX
from kit_guides import installer_files
from kit_budget import MAX_NATIVE_KIT_BYTES, MAX_UNIVERSAL_DESKTOP_KIT_BYTES, new_release_kit
from offline_image import verified_image


def kit_member(name):
    # ZipInfo defaults to 1980-01-01, the earliest portable ZIP timestamp.
    info = zipfile.ZipInfo(PREFIX + name)
    info.create_system = 3
    executable = name in EXECUTABLES
    info.external_attr = (0o100755 if executable else 0o100644) << 16
    info.compress_type = zipfile.ZIP_STORED if name.endswith(".gz") else zipfile.ZIP_DEFLATED
    return info


def write_member(archive, name, source):
    with source.open("rb") as src, archive.open(kit_member(name), "w") as dest:
        shutil.copyfileobj(src, dest, length=1024 * 1024)


root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument("output", type=Path)
parser.add_argument("--images", type=Path, default=root / "dist/docker", help="directory containing the native desktop image archives")
parser.add_argument("--arch", choices=ARCHITECTURES, help="include only this Docker engine architecture (default: both)")
args = parser.parse_args()
output = args.output
images = args.images
sums = []
image_records = {}
max_bytes = MAX_NATIVE_KIT_BYTES if args.arch else MAX_UNIVERSAL_DESKTOP_KIT_BYTES
with new_release_kit(output, max_bytes) as target, zipfile.ZipFile(target, "w") as archive:
    for name, payload in installer_files(root, provider=False):
        archive.writestr(kit_member(name), payload)
    for arch in ((args.arch,) if args.arch else ARCHITECTURES):
        path = images / f"client-linux-{arch}.tar.gz"
        with verified_image(
            path, f"compute-pool-client:offline-{arch}", release=("consumer", arch),
        ) as (snapshot, details, digest):
            write_member(archive, "dist/docker/" + path.name, snapshot)
            sums.append(f"{digest}  {path.name}\n")
            image_records[f"client-linux-{arch}.ids"] = ("\n".join(details.ids) + "\n").encode("ascii")
    image_records["SHA256SUMS"] = "".join(sums).encode("ascii")
    for name, contents in image_records.items():
        archive.writestr(kit_member("dist/docker/" + name), contents)

# Only universal builds publish the complete companion set for image-only distribution.
if not args.arch:
    for name, contents in image_records.items():
        with tempfile.NamedTemporaryFile(dir=images, delete=False) as companion:
            try:
                companion.write(contents)
                companion.flush()
                Path(companion.name).replace(images / name)
            finally:
                Path(companion.name).unlink(missing_ok=True)
