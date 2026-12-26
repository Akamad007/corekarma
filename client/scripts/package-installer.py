#!/usr/bin/env python3
"""Make an offline installer for a signed desktop ZIP or CPU provider VM kit."""

import argparse
import hashlib
import io
from pathlib import Path
import subprocess
import zipfile

from desktop_kit import MAX_KIT_SIZE
from kit_budget import MAX_NATIVE_KIT_BYTES
from release_manifest import checksum, signed_metadata

SCRIPTS = Path(__file__).resolve().parent
COMMON = ("release_manifest", "offline_image", "release_evidence", "build_inputs", "sbom")


def package(archive, public_key, output, *, provider=False):
    if output.suffix != ".pyz":
        raise ValueError("Choose a new .pyz output path.")
    if provider:
        if not archive.match("compute-pool-provider-*.tar.gz"):
            raise ValueError("Select a signed compute-pool-provider-*.tar.gz archive.")
        modules = (*COMMON, "provider_vm", "provider_kit", "kit_budget")
        limit = MAX_NATIVE_KIT_BYTES
    else:
        if archive.suffix != ".zip":
            raise ValueError("Use a signed desktop .zip or pass --provider for a provider kit.")
        modules = (*COMMON, "desktop_kit")
        limit = MAX_KIT_SIZE
    expected, metadata = signed_metadata(archive, public_key)
    if not 0 < archive.lstat().st_size <= limit:
        raise ValueError("Archive outside the installer's size limit.")
    if checksum(archive) != expected:
        raise ValueError("Archive differs from the signed release.")
    files = {
        **{f"{name}.py": (SCRIPTS / f"{name}.py").read_bytes() for name in modules},
        "LICENSE": (SCRIPTS.parent / "LICENSE").read_bytes(),
        **metadata,
    }
    if provider:
        files["__main__.py"] = b"import provider_vm\nprovider_vm.main(bundled=True)\n"
        files["provider-mac.yaml"] = (SCRIPTS.parent / "deploy/provider-mac.yaml").read_bytes()
    else:
        files["__main__.py"] = (SCRIPTS / "install_desktop.py").read_bytes()
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as app:
        for name, contents in files.items():
            info = zipfile.ZipInfo(name)
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            app.writestr(info, contents)
    payload = buffer.getvalue()
    with output.open("xb") as destination:
        destination.write(payload)
    return hashlib.sha256(payload).hexdigest()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--provider", action="store_true", help="prepare a dedicated Linux provider VM")
    parser.add_argument("--release-key", type=Path, required=True, help="trusted Ed25519 public key")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    try:
        output = args.output or Path("prepare-provider.pyz" if args.provider else "install-corekarma.pyz")
        print(package(args.archive, args.release_key.resolve(strict=True), output, provider=args.provider))
    except subprocess.CalledProcessError:
        parser.exit(1, "Cannot authenticate the inventory with the supplied public key.\n")
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        parser.exit(1, f"Installer packaging failed: {error}\n")
