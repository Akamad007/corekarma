#!/usr/bin/env python3
"""Inspect a dedicated Multipass or macOS Lima guest or stage one signed CPU provider kit."""

import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import zipfile

from kit_budget import MAX_NATIVE_KIT_BYTES
from provider_kit import MAX_EXPANDED, LayoutError, check_layout
from release_manifest import (
    authenticated_entries,
    bundled_entry,
    check_installer_runtime,
    path_executable,
    stage_verified,
)

MIB = 1 << 20
GIB = 1 << 30
DEFAULT_RESERVE_GIB = 30
# Keep in sync with compute-client/src/net.rs.
MIN_RESERVE = 64 * MIB
STAGING_SPACE = MAX_NATIVE_KIT_BYTES + MAX_EXPANDED + MIB

ARCHES = {"Linux x86_64": "amd64", "Linux aarch64": "arm64"}
INSTANCE = re.compile(r"corekarma-[a-z0-9](?:[a-z0-9-]{0,44}[a-z0-9])?")
DESTINATION = "/var/tmp/corekarma.XXXXXXXXXX"


class SetupError(ValueError):
    """A safe, actionable setup diagnostic."""


def invoke(command, label, *, allowed_codes=(0,)):
    try:
        tool = path_executable(command[0], os.environ)
        result = subprocess.run(
            [tool, *command[1:]],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=120,
        )
        if result.returncode not in allowed_codes:
            raise subprocess.CalledProcessError(result.returncode, command)
        return result.stdout.decode("utf-8").strip()
    except FileNotFoundError:
        raise SetupError(
            f"Install {command[0]} and add its absolute directory to PATH."
        ) from None
    except (OSError, UnicodeError, subprocess.SubprocessError):
        raise SetupError(
            f"{label} failed. Check the local tools and guest state."
        ) from None


@dataclass(frozen=True)
class Guest:
    name: str
    backend: str = "multipass"

    def __post_init__(self):
        if not INSTANCE.fullmatch(self.name):
            raise SetupError("Use a dedicated corekarma-NAME guest.")
        if self.backend not in ("multipass", "lima"):
            raise SetupError("Choose Multipass or Lima.")

    @property
    def shell(self):
        if self.backend == "lima":
            return ["limactl", "shell", "--workdir=/", "--", self.name]
        return ["multipass", "shell", self.name]

    def run(self, *args, allowed_codes=(0,)):
        prefix = (
            self.shell
            if self.backend == "lima"
            else ["multipass", "exec", "--no-map-working-directory", self.name, "--"]
        )
        return invoke([*prefix, *args], "Guest " + args[0], allowed_codes=allowed_codes)

    def upload(self, source, target):
        # Named sources preserve binary payloads on Windows. No rsync dependency.
        prefix = (
            ["limactl", "copy", "--backend=scp", "--"]
            if self.backend == "lima"
            else ["multipass", "transfer"]
        )
        invoke([*prefix, str(source), f"{self.name}:{target}"], "Kit upload")


def check_multipass(name):
    if os.environ.get("MULTIPASS_SERVER_ADDRESS"):
        raise SetupError("Use the local Multipass daemon without a server override.")
    primary = invoke(
        ["multipass", "get", "--raw", "client.primary-name"], "Read primary"
    )
    if primary and not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9-]*", primary):
        raise SetupError("Could not verify the primary instance name.")
    if name.casefold() == primary.casefold():
        raise SetupError("Never use the primary instance as a provider.")
    report = json.loads(
        invoke(["multipass", "info", "--format", "json", name], "Guest inspection")
    )
    info = report.get("info") if isinstance(report, dict) else None
    vm = info.get(name) if isinstance(info, dict) else None
    if not isinstance(vm, dict) or vm.get("state") != "Running":
        raise SetupError("Start the dedicated guest and wait for initialization.")
    if report.get("errors", []) != [] or vm.get("mounts") != {}:
        raise SetupError("Use a guest with no host folder mounts.")


def check_lima(name):
    if (
        sys.platform != "darwin"
        or os.environ.get("SSH", "/usr/bin/ssh") != "/usr/bin/ssh"
    ):
        raise SetupError("Use macOS Lima with the system SSH client. Unset SSH.")
    data = json.loads(
        invoke(["limactl", "list", "--format=json", name], "Lima inspection")
    )
    if (
        not isinstance(data, dict)
        or data.get("name") != name
        or data.get("status") != "Running"
        or data.get("errors")
        or data.get("HostOS") != "darwin"
        or data.get("vmType") != "vz"
        or data.get("arch") not in ("aarch64", "x86_64")
        or data["arch"] != data.get("HostArch")
        or data.get("sshAddress") != "127.0.0.1"
    ):
        raise SetupError("Start the dedicated, native macOS Lima guest.")
    config = data.get("config")
    if not isinstance(config, dict):
        raise SetupError("Update Lima to report its effective configuration.")
    # Lima omits empty lists. Inspect the effective settings, including overrides.
    ssh = config.get("ssh")
    if (
        any(
            config.get(k, []) != []
            for k in ("mounts", "additionalDisks", "networks", "copyToHost")
        )
        or config.get("propagateProxyEnv") is not False
        or not isinstance(ssh, dict)
        or any(
            ssh.get(k) is not False
            for k in (
                "loadDotSSHPubKeys",
                "forwardAgent",
                "forwardX11",
                "forwardX11Trusted",
            )
        )
    ):
        raise SetupError(
            "Remove Lima host sharing and SSH forwarding. Use deploy/provider-mac.yaml."
        )
    rules = config.get("portForwards")
    if (
        not isinstance(rules, list)
        or len(rules) != 1
        or not isinstance(rules[0], dict)
        or rules[0].get("guestIP") != "0.0.0.0"
        or rules[0].get("guestIPMustBeZero") is not False
        or rules[0].get("proto") != "any"
        or rules[0].get("ignore") is not True
        or rules[0].get("guestPortRange") != [1, 65535]
        or rules[0].get("guestSocket")
        or rules[0].get("hostSocket")
        or rules[0].get("reverse")
    ):
        raise SetupError(
            "Disable all Lima port and socket forwarding. Use deploy/provider-mac.yaml."
        )


# Qualified filesystem types for a fresh Ubuntu guest. Unsupported mounts
# (including FUSE, CIFS, 9p, virtiofs and VirtualBox shares) fail closed.
LOCAL_STORAGE = {"ext4", "xfs", "btrfs"}
GUEST_FILESYSTEMS = LOCAL_STORAGE | set(
    "autofs binfmt_misc bpf cgroup2 configfs debugfs devpts devtmpfs efivarfs "
    "fusectl hugetlbfs iso9660 mqueue proc pstore securityfs squashfs sysfs "
    "tmpfs tracefs vfat ramfs overlay nsfs".split()
)


def check_boot(vm):
    # Lima 2.1.1 uses deprecated user keys. Only allow cloud-init's
    # recoverable exit code there, and only for deprecation warnings.
    lima = vm.backend == "lima"
    status = json.loads(
        vm.run(
            "cloud-init",
            "status",
            "--format=json",
            allowed_codes=(0, 2) if lima else (0,),
        )
    )
    if (
        not isinstance(status, dict)
        or status.get("status") != "done"
        or status.get("errors") != []
        or not isinstance(status.get("recoverable_errors"), dict)
        or status["recoverable_errors"].keys() - ({"DEPRECATED"} if lima else set())
    ):
        raise SetupError(
            "Check cloud-init status --long and resolve guest setup failures."
        )
    if status["recoverable_errors"]:
        print(
            "Cloud-init reported deprecated settings. Review cloud-init status --long."
        )


def check_storage(vm):
    filesystems = set(vm.run("findmnt", "-rn", "-o", "FSTYPE").split())
    if "cgroup2" not in filesystems or not filesystems <= GUEST_FILESYSTEMS:
        raise SetupError(
            "Use a fresh guest without shared or unrecognized filesystems. "
            "Inspect mounts with findmnt inside the guest."
        )
    for path in ("/var/tmp", "/var/lib"):
        if vm.run("findmnt", "-rn", "-o", "FSTYPE", "-T", path) not in LOCAL_STORAGE:
            raise SetupError(f"Use local ext4, XFS or Btrfs storage for {path}.")


def inspect_guest(vm):
    if vm.backend == "lima":
        check_lima(vm.name)
    else:
        check_multipass(vm.name)
    check_boot(vm)
    check_storage(vm)
    if "microsoft" in vm.run("uname", "-r").lower():
        raise SetupError("Use a dedicated Ubuntu guest outside WSL.")
    arch = ARCHES.get(vm.run("uname", "-sm"))
    if not arch:
        raise SetupError("Use a native amd64 or arm64 Linux guest.")
    if vm.run("cat", "/proc/1/comm") != "systemd":
        raise SetupError("The provider requires systemd in the guest.")
    if vm.run("stat", "-fc", "%T", "/sys/fs/cgroup") != "cgroup2fs":
        raise SetupError("The provider requires cgroup v2 in the guest.")
    return arch


def disk_space(vm):
    # stat reports blocks available to an unprivileged user and block size.
    # Check the default state and staging parents, which may share a disk.
    rows = vm.run("stat", "-fc", "%i:%a:%S", "/var/lib", "/var/tmp").splitlines()
    if len(rows) != 2 or any(
        not re.fullmatch(r"[0-9a-f]{1,32}:[0-9]{1,20}:[1-9][0-9]{0,9}", row)
        for row in rows
    ):
        raise SetupError(
            "Could not read guest disk space. Check /var/lib and /var/tmp."
        )
    state, stage = (row.split(":") for row in rows)
    state_free = int(state[1]) * int(state[2])
    stage_free = int(stage[1]) * int(stage[2])
    return state_free, stage_free, state[0] == stage[0]


def check_capacity(vm, minimum_gib):
    controllers = set(vm.run("cat", "/sys/fs/cgroup/cgroup.controllers").split())
    if not {"cpu", "memory", "pids"} <= controllers:
        raise SetupError("Enable the guest CPU, memory and PIDs cgroup controllers.")
    cpus = vm.run("nproc")
    memory = vm.run("grep", "^Mem", "/proc/meminfo")
    available = re.search(r"^MemAvailable:\s+([0-9]{1,20}) kB$", memory, re.MULTILINE)
    if not re.fullmatch("[1-9][0-9]{0,8}", cpus) or not available:
        raise SetupError("Could not read guest CPU and available RAM.")
    state, stage, shared = disk_space(vm)
    reserve = max(MIN_RESERVE, minimum_gib * GIB)
    print(
        f"Guest snapshot: {cpus} logical CPU{'s' if cpus != '1' else ''}, "
        f"{int(available[1]) // 1024} MiB available RAM, "
        f"{state // MIB} MiB free in /var/lib, {stage // MIB} MiB free in /var/tmp."
    )
    if stage < STAGING_SPACE:
        raise SetupError(
            f"Free at least {STAGING_SPACE // MIB} MiB in /var/tmp for staging."
        )
    if state < reserve or (shared and min(state, stage) < reserve + STAGING_SPACE):
        raise SetupError(
            f"Increase guest disk space. Keep {reserve // MIB} MiB free in /var/lib "
            f"plus {STAGING_SPACE // MIB} MiB for staging on a shared filesystem."
        )


def snapshot(archive, digest, stage):
    if not re.fullmatch(
        r"compute-pool-provider-[A-Za-z0-9._-]+\.tar\.gz", archive.name
    ):
        raise SetupError("Select a provider release archive.")
    stage_verified(archive, digest, stage, limit=MAX_NATIVE_KIT_BYTES)
    return stage / archive.name


def verify_kit(archive, public_key, stage, arch):
    try:
        [(digest, _)] = authenticated_entries(public_key.resolve(strict=True), archive.parent, [archive.name])
        verified = snapshot(archive, digest, stage)
    except (ValueError, OSError, subprocess.SubprocessError):
        raise SetupError("Release verification failed. Check the archive and trusted key.") from None
    return checked_layout(verified, arch)


def checked_layout(verified, arch):
    try:
        check_layout(verified, arch)
    except LayoutError as error:
        raise SetupError(str(error)) from None
    except (OSError, EOFError, tarfile.TarError, ValueError):
        raise SetupError(
            "Invalid provider archive. Check the signed release."
        ) from None
    return verified


def transfer_kit(vm, verified):
    # No user-controlled guest paths. Leave the kit unprivileged and uninstalled.
    source = verified.resolve(strict=True)
    with source.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    directory = vm.run("mktemp", "-d", DESTINATION)
    if not re.fullmatch(r"/var/tmp/corekarma\.[a-zA-Z0-9]{10}", directory):
        raise SetupError("Invalid guest staging directory.")
    target = directory + "/provider.tar.gz"
    try:
        vm.upload(source, target)
        if vm.run("sha256sum", target) != f"{digest}  {target}":
            raise SetupError("Guest archive checksum mismatch. Do not install it.")
        vm.run("tar", "--no-same-owner", "-xzf", target, "-C", directory)
    except SetupError as error:
        raise SetupError(
            f"{error} Check the incomplete guest directory {directory}."
        ) from None
    return directory + "/compute-pool-provider"


def prepare(vm, minimum_gib):
    arch = inspect_guest(vm)
    print(f"Linux {arch} with systemd and cgroup v2. Guest mount checks passed.")
    check_capacity(vm, minimum_gib)
    return arch


def upload(vm, verified):
    path = transfer_kit(vm, verified)
    print("Verified and extracted. Run", *vm.shell)
    print(f"Inside the guest run cd {path} and follow PROVIDER-DOCKER.md.")


def run_bundle(args):
    bundle = Path(sys.argv[0]).resolve(strict=True)
    if args.write_lima_template:
        template = Path("provider-mac.yaml")
        with zipfile.ZipFile(bundle) as app:
            data = app.read(template.name)
        with template.open("xb") as output:
            output.write(data)
        print(f"Wrote {template}. Review it before creating a new guest. No VM started.")
        return
    archive, digest = bundled_entry(bundle)
    with tempfile.TemporaryDirectory() as work:
        verified = snapshot(archive, digest, Path(work) / "verified")
        if args.verify_only:
            checked_layout(verified, args.verify_only)
            print(f"Verified {archive.name} for {args.verify_only} (SHA-256 {digest}). No VM contacted.")
            return
        vm = Guest(args.instance, args.backend)
        arch = prepare(vm, args.minimum_free_disk_gib)
        upload(vm, checked_layout(verified, arch))


def main(*, bundled=False):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument(
        "--backend",
        choices=("multipass", "lima"),
        default="multipass",
        help="Multipass (default), or Lima for a dedicated macOS guest",
    )
    if bundled:
        check_installer_runtime(parser)
        action = parser.add_mutually_exclusive_group(required=True)
        action.add_argument("instance", nargs="?", help="dedicated running guest for kit staging")
        action.add_argument("--write-lima-template", action="store_true", help="write provider-mac.yaml only")
        action.add_argument("--verify-only", choices=ARCHES.values(), help="check the kit without contacting a VM")
    else:
        parser.add_argument("instance", help="dedicated, running corekarma-NAME guest")
        parser.add_argument("--kit", type=Path, help="provider archive next to signed checksums")
        parser.add_argument("--public-key", type=Path, help="independently trusted release public PEM")
    parser.add_argument(
        "--minimum-free-disk-gib",
        type=int,
        default=DEFAULT_RESERVE_GIB,
        help="planned free disk reserve in GiB (default 30, minimum 64 MiB)",
    )
    args = parser.parse_args()
    if not 0 <= args.minimum_free_disk_gib < 2**32:
        parser.error("Supply a nonnegative 32-bit free disk reserve.")
    if not bundled:
        if bool(args.kit) != bool(args.public_key):
            parser.error("Pass both --kit and --public-key to stage the provider.")
        if args.kit and os.name == "nt" and sys.version_info < (3, 13):
            parser.error("Use Python 3.13 or later for private Windows staging.")
    try:
        if bundled:
            run_bundle(args)
        else:
            vm = Guest(args.instance, args.backend)
            arch = prepare(vm, args.minimum_free_disk_gib)
            if args.kit:
                with tempfile.TemporaryDirectory() as work:
                    kit = verify_kit(args.kit, args.public_key, Path(work) / "verified", arch)
                    upload(vm, kit)
        print(
            "No enrollment or sharing change. Docker, sandbox and peer checks are separate."
        )
    except (SetupError, FileExistsError) as error:
        parser.exit(1, f"{error}\n")
    except subprocess.SubprocessError:
        parser.exit(1, "Cannot verify the release signature. Check the installer with your operator.\n")
    except ValueError as error:
        if bundled and not isinstance(error, (json.JSONDecodeError, UnicodeError)):
            parser.exit(1, f"VM setup failed: {error}\n")
        parser.exit(1, "VM setup failed. Check the guest settings.\n")
    except (OSError, KeyError, tarfile.TarError, zipfile.BadZipFile):
        parser.exit(
            1, "VM setup failed. Check the guest, archive and trusted release key.\n"
        )


if __name__ == "__main__":
    main()
