"""Install one authenticated Linux server kit offline without starting Docker."""

import argparse
import hashlib
import io
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import zipfile


PUBLIC_KEY = "release.pub.pem"
ARTIFACT = "artifact.name"
ARCHITECTURES = {"x86_64": "amd64", "aarch64": "arm64"}


def build(output, name, public, inventory, signature):
    """Use only trusted checkout sources and the exact verified public metadata."""
    if output.suffix != ".pyz":
        raise ValueError("Choose a new .pyz file for the server installer")
    scripts = Path(__file__).resolve().parent
    files = {
        "__main__.py": Path(__file__).read_bytes(),
        "release_manifest.py": (scripts / "release-manifest.py").read_bytes(),
        "server_kit.py": (scripts / "server_kit.py").read_bytes(),
        "offline_kit_limits.py": (scripts / "offline_kit_limits.py").read_bytes(),
        "LICENSE": (scripts.parent / "LICENSE").read_bytes(),
        ARTIFACT: name.encode("ascii"),
        PUBLIC_KEY: public,
        "SHA256SUMS": inventory,
        "SHA256SUMS.sig": signature,
    }
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as app:
        for filename, contents in files.items():
            entry = zipfile.ZipInfo(filename)
            entry.create_system = 3
            entry.external_attr = 0o100644 << 16
            app.writestr(entry, contents)
    payload = buffer.getvalue()
    with output.open("xb") as destination:
        destination.write(payload)
    return hashlib.sha256(payload).hexdigest()


def install(installer, destination):
    from release_manifest import MANIFEST, SIGNATURE, validate_names, verify

    with tempfile.TemporaryDirectory(prefix="corekarma-") as temporary:
        work = Path(temporary)
        with zipfile.ZipFile(installer) as app:
            name = app.read(ARTIFACT).decode("ascii")
            validate_names([name])
            for filename in (PUBLIC_KEY, MANIFEST, SIGNATURE):
                (work / filename).write_bytes(app.read(filename))

        if destination is not None:
            arch = ARCHITECTURES.get(platform.machine())
            if sys.platform != "linux" or not arch:
                raise ValueError("Install on 64-bit x86 or ARM Linux. Use --verify-only to inspect elsewhere.")
            if not name.endswith(f"-linux-{arch}.tar.gz"):
                raise ValueError(f"This Linux host requires an {arch} installer and matching archive.")
        # Both modes validate the complete layout from the same private snapshot.
        verify(work / PUBLIC_KEY, installer.parent, [name], metadata=work,
               install_server=destination if destination is not None else work / "inspection")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--destination", type=Path, help="new directory (default: ./compute-pool-install)")
    mode.add_argument("--verify-only", action="store_true", help="check the kit in temporary storage")
    args = parser.parse_args()
    if not sys.flags.isolated or sys.version_info < (3, 11):
        parser.exit(1, "Use Python 3.11+ and run python3 -I install-server.pyz\n")
    destination = None if args.verify_only else args.destination or Path("compute-pool-install")
    try:
        install(Path(sys.argv[0]).resolve(strict=True), destination)
    except subprocess.CalledProcessError:
        parser.exit(1, "Release key or signature verification failed. Check the installer checksum.\n")
    except (OSError, ValueError, KeyError, zipfile.BadZipFile) as error:
        parser.exit(1, f"Server kit rejected: {error}\n")
    if destination is not None:
        print(f"Installed. Open {destination / 'compute-pool-server/INSTALL.md'} to start the server.")
    else:
        print("Verification complete. No installation retained.")


if __name__ == "__main__":
    main()
