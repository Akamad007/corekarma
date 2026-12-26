#!/usr/bin/env python3
"""Run the offline desktop tests, or prepare a small copy for an isolated host."""

import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
import zipfile

from desktop_kit import MAX_KIT_SIZE, native_architecture
from release_manifest import (
    checked_openssl, checksum, path_executable, read_small, signed_metadata, stage_verified, validate_names,
)


ROOT = Path(__file__).resolve().parents[1]
SERVER_TESTS = ("scripts/check-cpu-mcp.py", "scripts/test-cpu-mcp.py")
BUNDLE_INDEX = "checks.json"
# A standard Windows user may not have permission to create symlinks. Run
# the desktop ZIP tests here and keep the full signer suite on Linux.
SUITES = {
    "test-desktop-kit.py": (),
    "test-desktop-credentials.py": (),
    "test-docker-mcp.py": (),
    "test-provider-vm.py": (),
    "test-release-manifest.py": (
        "ReleaseManifestTests.test_extracts_only_native_files_from_signed_desktop",
        "ReleaseManifestTests.test_signed_desktop_failure_leaves_no_installation",
        "ReleaseManifestTests.test_qualification_authenticates_both_kits_before_docker",
        "ReleaseManifestTests.test_signed_offline_image_check",
        "ReleaseManifestTests.test_checkout_free_installer_is_pinned_and_reproducible",
        "ReleaseManifestTests.test_checkout_free_installer_rejects_bad_inputs",
    ),
}
SCRIPTS = (
    "check-desktop-host.py", "test-local-engine.ps1", "check-desktop-kit.py", "check-docker-mcp.py",
    "command_guide.py", "desktop_kit.py", "provider_vm.py", "provider_kit.py", "kit_budget.py",
    "offline_image.py", "image_fixture.py", "release-manifest.py", "release_manifest.py", "release_evidence.py",
    "package-installer.py", "install_desktop.py",
    "sbom.py", "build_inputs.py", "test-offline-launch.py", *SUITES,
)
# NativeDockerCli exercises the launchers against an inert local listener
# and renders these Compose files without connecting to a daemon.
FILES = (
    "LICENSE", "docs/desktop-checks.md", "docs/commands.md", "desktop-mcp.py", "start.ps1", "start.sh",
    "docker-local.sh", "start-provider.sh", "Start Compute Pool.cmd", "Start Compute Pool.command",
    "compose.yaml", "compose.lan.yaml", "deploy/provider-mac.yaml", *("scripts/" + name for name in SCRIPTS),
)


def zip_entry(name):
    entry = zipfile.ZipInfo(name)
    entry.create_system = 3
    entry.external_attr = (stat.S_IFREG | 0o600) << 16
    return entry


def pack(target, server=None, *, desktop=None, release_key=None):
    # Never glob a checkout containing credentials or build products.
    entries = {}
    sources = {name: ROOT / name for name in FILES}
    if server is not None:
        server = server.resolve(strict=True)
        sources["examples/cpu.json"] = ROOT / "examples/cpu.json"
        sources["SERVER-LICENSE"] = server / "LICENSE"
        for name in SERVER_TESTS:
            sources[name] = server / name
    for name, path in sources.items():
        if not stat.S_ISREG(path.lstat().st_mode) or path.resolve() != path:
            raise ValueError(f"Expected a regular checkout file for {name}")
        destination = "README.md" if name == "docs/desktop-checks.md" else name
        entries[destination] = path.read_bytes()
    with tempfile.TemporaryDirectory() as work:
        if desktop is not None:
            if not desktop.match("compute-pool-desktop-*.zip"):
                raise ValueError("Select a signed compute-pool-desktop-*.zip.")
            expected, metadata = signed_metadata(desktop, release_key)
            folder = Path(work) / "sealed-release"
            stage_verified(desktop, expected, folder, limit=MAX_KIT_SIZE)
            entries.update({f"sealed-release/{name}": data for name, data in metadata.items()})
        # The guest authenticates CKHOST.ZIP before extraction. Record the expected
        # test inputs so a partial extraction cannot silently skip an optional check.
        entries[BUNDLE_INDEX] = json.dumps({
            name: hashlib.sha256(data).hexdigest() for name, data in entries.items()
        }, sort_keys=True).encode("ascii")
        with target.open("xb") as output, zipfile.ZipFile(output, "w") as archive:
            for name, data in entries.items():
                archive.writestr(zip_entry(name), data, compress_type=zipfile.ZIP_DEFLATED)
            if desktop is not None:
                entry = zip_entry(f"sealed-release/{desktop.name}")
                with (folder / desktop.name).open("rb") as source, archive.open(entry, "w") as destination:
                    shutil.copyfileobj(source, destination, length=1024 * 1024)
    with target.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def pack_iso(target, server=None, *, desktop=None, release_key=None):
    """Data disc for a guest without network access or shared folders."""
    if target.suffix.lower() != ".iso":
        raise ValueError("Use a new .iso filename.")
    with tempfile.TemporaryDirectory() as work:
        source = Path(work) / "disc"
        source.mkdir()
        archive = source / "CKHOST.ZIP"
        digest = pack(archive, server, desktop=desktop, release_key=release_key)
        # ISO readers can honor the build user's Unix modes. The outer
        # temporary directory stays private even with a restrictive umask.
        source.chmod(0o755)
        archive.chmod(0o644)
        image = Path(work) / "checks.iso"
        if sys.platform == "darwin":
            command = [
                "/usr/bin/hdiutil", "makehybrid", "-quiet", "-iso", "-joliet",
                "-default-volume-name", "CKCHECKS", "-o", image, source,
            ]
        elif sys.platform == "linux" and shutil.which("xorriso"):
            command = [
                "xorriso", "-no_rc", "-as", "mkisofs", "-quiet", "-J",
                "-V", "CKCHECKS", "-o", image, source,
            ]
        else:
            raise ValueError("Build the disc on macOS or Linux with xorriso, or use --pack.")
        subprocess.run(command, check=True, stdout=sys.stderr, timeout=60)
        with image.open("rb") as data, target.open("xb") as output:
            shutil.copyfileobj(data, output)
        # Verify this digest inside Windows before extracting the ZIP.
        return digest


def load_suite(root, scripts):
    loader = unittest.TestLoader()
    suite = unittest.TestSuite()
    for script, cases in scripts.items():
        spec = importlib.util.spec_from_file_location(Path(script).stem, root / "scripts" / script)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        suite.addTests(loader.loadTestsFromNames(cases, module) if cases else loader.loadTestsFromModule(module))
    if not suite.countTestCases():
        raise ValueError("The offline test suite is empty.")
    return suite


def fixture_suite(*, docker_cli):
    suites = SUITES.copy()
    if docker_cli:
        suites["test-offline-launch.py"] = ("NativeDockerCli",)
    return load_suite(ROOT, suites)


def bundled_checks(root):
    index = json.loads(read_small(root / BUNDLE_INDEX, 16 * 1024))
    if not isinstance(index, dict):
        raise ValueError("Expected a desktop checks file index.")
    names = {"README.md" if name == "docs/desktop-checks.md" else name for name in FILES}
    server = (root / "SERVER-LICENSE").exists() or "SERVER-LICENSE" in index
    if server:
        names.update((*SERVER_TESTS, "examples/cpu.json", "SERVER-LICENSE"))
    sealed = (root / "sealed-release").exists() or "sealed-release/artifact.name" in index
    if sealed:
        names.update("sealed-release/" + name for name in (
            "release.pub.pem", "artifact.name", "SHA256SUMS", "SHA256SUMS.sig"))
    if names != index.keys():
        raise ValueError("Unexpected desktop checks file list.")
    for name in sorted(names):
        path = root / name
        if path.resolve() != path or checksum(path) != index[name]:
            raise ValueError(f"Extracted file differs from the test bundle: {name}")
    results = {"cpu_mcp_fixtures": "not included", "signed_desktop": "not included"}
    if sealed:
        release = root / "sealed-release"
        name = read_small(release / "artifact.name", 128).decode("ascii")
        validate_names([name])
        output = subprocess.check_output([
            sys.executable, "-E", "-s", "-B", root / "scripts/check-desktop-kit.py",
            release / name, "--release-key", release / "release.pub.pem", "--verify-only",
        ], timeout=180)
        results["signed_desktop"] = json.loads(output)
    if server:
        suite = load_suite(root, {"test-cpu-mcp.py": ()})
        result = unittest.TextTestRunner(verbosity=2).run(suite)
        if not result.wasSuccessful() or result.skipped:
            raise ValueError("Offline CPU MCP tests failed or skipped.")
        results["cpu_mcp_fixtures"] = {"passed": result.testsRun}
    return results


def check(*, docker_cli, bundle=False):
    windows = sys.platform == "win32"
    if sys.version_info < ((3, 13) if windows else (3, 11)):
        raise ValueError("Use Python 3.13+ on Windows or 3.11+ on macOS and Linux.")
    arch = native_architecture()
    if arch not in ("amd64", "arm64"):
        raise ValueError("The desktop requires AMD64 or ARM64.")
    version = checked_openssl("version").split()
    if len(version) < 2 or version[0] != b"OpenSSL" or not version[1].startswith(b"3."):
        raise ValueError("Install OpenSSL 3 before checking signed archives.")
    if docker_cli:
        path_executable("docker", os.environ)
    extra = bundled_checks(ROOT) if bundle else {}
    result = unittest.TextTestRunner(verbosity=2).run(fixture_suite(docker_cli=docker_cli))
    excluded = {"test_read_rejects_public_file_and_symlink"} if windows else {
        "test_windows_refuses_plaintext_corruption_and_network_paths"
    }
    if not result.wasSuccessful() or {case.id().split(".")[-1] for case, _ in result.skipped} != excluded:
        raise ValueError("Offline desktop checks failed or the platform test selection changed.")
    if windows:
        powershell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        subprocess.run([powershell, "-NoProfile", "-NonInteractive", "-File", ROOT / "scripts/test-local-engine.ps1"],
                       stdout=sys.stderr, check=True, timeout=90)
    version_os = platform.mac_ver()[0] if sys.platform == "darwin" else (
        platform.version() if windows else platform.release()
    )
    print(json.dumps({
        "suite": "desktop-host-offline", "system": platform.system(), "version": version_os,
        "arch": arch, "python": platform.python_version(), "openssl": version[1].decode("ascii"),
        "python_tests_passed": result.testsRun - len(result.skipped),
        "credential_test": "current-user DPAPI" if windows else "POSIX file permissions",
        "windows_powershell_fixture": "passed" if windows else "not run",
        "docker_cli": "context and Compose checks passed" if docker_cli else "not tested",
        "docker_engine": "not tested", "job_execution": "not tested",
        **extra,
    }))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    output = parser.add_mutually_exclusive_group()
    output.add_argument("--docker-cli", action="store_true",
                        help="also test local Docker CLI context rejection and Compose ports without an engine")
    output.add_argument("--pack", type=Path, metavar="NEW_ZIP", help="only create the offline test ZIP and print its SHA-256")
    output.add_argument("--iso", type=Path, metavar="NEW_ISO", help="create a data disc and print the SHA-256 of CKHOST.ZIP inside")
    parser.add_argument("--bundle", action="store_true",
                        help="run all offline checks in an authenticated, extracted CKHOST.ZIP")
    parser.add_argument("--with-server", type=Path, metavar="SERVER_CHECKOUT",
                        help="include the optional CPU pickup check from a reviewed server checkout")
    parser.add_argument("--with-desktop", type=Path, metavar="SIGNED_ZIP",
                        help="include a signed desktop ZIP for offline verification on the guest")
    parser.add_argument("--release-key", type=Path, metavar="PUBLIC_PEM",
                        help="independently trusted release public key for --with-desktop")
    args = parser.parse_args()
    if args.bundle and (args.pack or args.iso):
        parser.error("--bundle runs inside the extracted test folder")
    if bool(args.with_desktop) != bool(args.release_key) or args.with_desktop and not (args.pack or args.iso):
        parser.error("Use --with-desktop and --release-key together with --pack or --iso.")
    if args.with_server and not (args.pack or args.iso):
        parser.error("--with-server requires --pack or --iso")
    try:
        if args.pack or args.iso:
            build = pack_iso if args.iso else pack
            print(build(args.pack or args.iso, args.with_server,
                        desktop=args.with_desktop, release_key=args.release_key))
        else:
            check(docker_cli=args.docker_cli, bundle=args.bundle)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"Desktop host check failed. {error}")
