"""Verify and install the signed desktop ZIP beside this offline installer."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import zipfile

from desktop_kit import native_architecture
from release_manifest import bundled_entry, check_installer_runtime, extract_verified_desktop


def install(bundle, destination):
    archive, digest = bundled_entry(bundle)
    arch = native_architecture()
    extract_verified_desktop(archive, digest, destination, arch=arch)
    print(f"Verified {archive.name} for {arch} (SHA-256 {digest}).")
    print(f"Installed in {destination}. No services started.")
    launcher = {"win32": "Start Compute Pool.cmd", "darwin": "Start Compute Pool.command"}.get(sys.platform, "start.sh")
    print(f"Review DOCKER.md for LAN settings, then run {launcher} in that folder.")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    folder = "CoreKarma" if os.name == "nt" else "compute-pool-desktop"
    parser.add_argument("--destination", type=Path, default=Path.home() / folder,
                        help=f"new private installation folder (default: {folder} in your home directory)")
    args = parser.parse_args()
    check_installer_runtime(parser)
    try:
        install(Path(sys.argv[0]).resolve(strict=True), args.destination.absolute())
    except subprocess.CalledProcessError:
        parser.exit(1, "Cannot verify the release signature. Check the installer with your operator.\n")
    except (OSError, ValueError, zipfile.BadZipFile, subprocess.TimeoutExpired) as error:
        parser.exit(1, f"Installation failed: {error}\n")


if __name__ == "__main__":
    main()
