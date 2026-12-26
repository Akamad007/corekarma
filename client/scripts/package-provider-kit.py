#!/usr/bin/env python3
"""Package one native Linux provider image and its installation files."""
import argparse
import gzip
import hashlib
import io
from pathlib import Path
import tarfile
from kit_budget import MAX_NATIVE_KIT_BYTES, new_release_kit
from kit_guides import installer_files
from provider_kit import IMAGE, check_layout, header
from offline_image import verified_image

parser = argparse.ArgumentParser()
parser.add_argument("--arch", choices=("amd64", "arm64"), default="amd64")
for name in ("image", "output"):
    parser.add_argument(name, type=Path)
args = parser.parse_args()
root = Path(__file__).resolve().parents[1]
with verified_image(args.image, f"compute-pool-provider:offline-{args.arch}", release=("provider", args.arch)) as (
    snapshot, details, checksum,
):
    image_ids = "\n".join(details.ids)
    with new_release_kit(args.output, MAX_NATIVE_KIT_BYTES) as out:
        with (gzip.GzipFile(filename="", mode="wb", fileobj=out, mtime=0) as compressed,
              tarfile.open(fileobj=compressed, mode="w|") as archive):
            with snapshot.open("rb") as source:
                archive.addfile(header(IMAGE, snapshot.stat().st_size), source)
            records = {
                **dict(installer_files(root, provider=True)),
                "provider-image.arch": f"{args.arch}\n".encode("ascii"),
                "provider-image.sha256": f"{checksum}  provider-image.tar.gz\n".encode("ascii"),
                "provider-image.ids": f"{image_ids}\n".encode("ascii"),
            }
            for name, data in records.items():
                archive.addfile(header(name, len(data)), io.BytesIO(data))
        out.seek(0)
        check_layout(out, args.arch)
        out.seek(0)
        kit_sha256 = hashlib.file_digest(out, "sha256").hexdigest()
print(kit_sha256)
