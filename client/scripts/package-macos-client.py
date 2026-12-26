#!/usr/bin/env python3
"""Build a CoreKarma macOS app from a verified native client executable."""

import argparse
import hashlib
import ipaddress
import plistlib
import shutil
import subprocess
import tempfile
from pathlib import Path


def private_address(value):
    address = ipaddress.ip_address(value)
    ranges = ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fc00::/7")
    if not address.is_loopback and not any(address in ipaddress.ip_network(net) for net in ranges):
        raise argparse.ArgumentTypeError("expected an exact private LAN address")
    if address in ipaddress.ip_network("fd00:ec2::/32"):
        raise argparse.ArgumentTypeError("cloud metadata addresses are excluded")
    return str(address)


def package(args):
    if args.output.suffix != ".app" or args.output.exists():
        raise ValueError("the destination must be a new .app directory")
    source = Path(__file__).resolve().parents[1] / "deploy/native/mac/CoreKarma.swift"
    with tempfile.TemporaryDirectory(prefix=".corekarma-build-", dir=args.output.parent) as staged:
        app = Path(staged) / "CoreKarma.app"
        programs = app / "Contents/MacOS"
        programs.mkdir(parents=True)
        cli = programs / "compute-cli"
        shutil.copyfile(args.client, cli)
        with cli.open("rb") as copied:
            if hashlib.file_digest(copied, "sha256").hexdigest() != args.sha256:
                raise ValueError("native client differs from the independently verified digest")
        cli.chmod(0o755)
        architectures = subprocess.check_output(
            ["/usr/bin/lipo", "-archs", str(cli)], text=True,
        ).split()
        if "arm64" not in architectures:
            raise ValueError("this Mac client package requires the Apple silicon binary")
        help_text = subprocess.check_output([str(cli), "--help"], text=True, timeout=10)
        if not any(line.split()[:1] == ["native-app"] for line in help_text.splitlines()):
            raise ValueError("the native client does not include the app entry point")
        details = {
            "CFBundleDevelopmentRegion": "en",
            "CFBundleDisplayName": "CoreKarma",
            "CFBundleExecutable": "CoreKarma",
            "CFBundleIdentifier": "app.corekarma.client",
            "CFBundleName": "CoreKarma",
            "CFBundlePackageType": "APPL",
            "CFBundleShortVersionString": args.version,
            "CFBundleVersion": args.version,
            "LSMinimumSystemVersion": "14.0",
            "NSLocalNetworkUsageDescription": "Connect to your private CoreKarma pool and collect job results.",
            "CoreKarmaPrivatePeers": ",".join(args.peer),
        }
        with (app / "Contents/Info.plist").open("wb") as manifest:
            plistlib.dump(details, manifest)
        subprocess.run(
            ["/usr/bin/xcrun", "swiftc", "-parse-as-library", "-target", "arm64-apple-macosx14.0",
             str(source), "-o", str(programs / "CoreKarma")],
            check=True,
        )
        for item in (cli, app):
            command = ["/usr/bin/codesign", "--force", "--sign", args.identity]
            if args.identity != "-":
                command.extend(["--options", "runtime", "--timestamp"])
            subprocess.run([*command, str(item)], check=True)
        subprocess.run(
            ["/usr/bin/codesign", "--verify", "--deep", "--strict", str(app)], check=True,
        )
        app.rename(args.output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("sha256", help="independently verified digest of the native client binary")
    parser.add_argument("output", type=Path)
    parser.add_argument("--identity", default="-", help="codesign identity, or - for local testing")
    parser.add_argument("--version", default="0.1.0")
    parser.add_argument("--peer", action="append", type=private_address, default=[])
    args = parser.parse_args()
    try:
        package(args)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Could not package CoreKarma: {error}\n")


if __name__ == "__main__":
    main()
