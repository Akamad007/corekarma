#!/usr/bin/env python3
"""Build one Ubuntu package from an authenticated combined native client archive."""

import argparse
import hashlib
import importlib.util
import json
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

import cpu_image
from release_manifest import authenticated_entries, stage_verified


ARCHITECTURES = {"x86_64": "amd64", "aarch64": "arm64"}
ARCHIVE_LIMIT = 256 * 1024 * 1024
APP_BIN = Path("usr/lib/corekarma/bin")
UNITS = ("compute-pool-agent.service", "compute-pool-helper.service")
PROGRAMS = ("compute-cli", "compute-agent")


def write(root, relative, text, mode=0o644):
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    path.chmod(mode)


def install_member(archive, name, dest, mode):
    dest.parent.mkdir(parents=True, exist_ok=True)
    with archive.extractfile(name) as source, dest.open("xb") as output:
        shutil.copyfileobj(source, output)
    dest.chmod(mode)


def runtime_dependencies(root, abi):
    if abi == "musl":
        return ""
    versions = []
    for name in PROGRAMS:
        needs = subprocess.check_output(
            ["readelf", "--version-info", root / APP_BIN / name],
            text=True,
            env={"LC_ALL": "C"},
        ).partition("Version needs section")[2]
        versions.extend(
            tuple(map(int, version.split(".")))
            for version in re.findall(r"Name: GLIBC_(\d+(?:\.\d+)+)\b", needs)
        )
    if not versions:
        raise ValueError("GNU client archive does not declare a glibc version")
    glibc = ".".join(map(str, max(versions)))
    return f", libc6 (>= {glibc}), libgcc-s1"


def managed_enrollment(root, owner):
    """One local owner can deliver the single-use code after package approval."""
    if not 1000 <= owner < 65534:
        raise ValueError("Expected a regular Ubuntu desktop user ID")
    units = "usr/lib/systemd/system"
    write(root, f"{units}/corekarma-enroll.socket", f"""[Unit]
Description=CoreKarma one-time local enrollment
ConditionPathExists=!/etc/compute-pool/agent.env

[Socket]
ListenStream=/run/corekarma-enroll.sock
SocketMode=0600
SocketUser={owner}
Accept=yes
MaxConnections=1
RemoveOnStop=yes
""")
    write(root, f"{units}/corekarma-enroll@.service", f"""[Unit]
Description=Enroll the local CoreKarma client with sharing paused
ConditionPathExists=!/etc/compute-pool/agent.env
After=docker.service
Requires=docker.service

[Service]
Type=oneshot
StandardInput=socket
StandardOutput=null
StandardError=journal
Environment=POOL_INSTALL_OWNER_UID={owner}
ExecStart=/{APP_BIN}/compute-agent setup-local
ExecStartPost=/usr/bin/systemctl --no-block stop corekarma-enroll.socket
UMask=0077
TimeoutStartSec=180
""")


def package_tree(snapshot, root, version, provider_profile=None, line_stats=None, owner=None, owner_gpu=None,
                 credit_opt_in=None):
    with tarfile.open(snapshot, "r:gz") as archive:
        total = 0
        for entry in archive:
            total += entry.size
            if total > ARCHIVE_LIMIT:
                raise ValueError("Unpacked client release exceeds its size limit")
    script = Path(__file__).with_name("check-native.py")
    spec = importlib.util.spec_from_file_location("check_native", script)
    checker = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(checker)
    # The native inspector validates archive names, modes, and the binary SBOM hashes.
    checker.inspect(snapshot)
    with tarfile.open(snapshot, "r:gz") as archive:
        archive_members = archive.getmembers()
        targets = json.load(archive.extractfile("SBOM.cdx.json"))["metadata"]["properties"]
        target = next(p["value"] for p in targets if p["name"] == "compute-pool:target-triple")
        cpu, _, abi = target.partition("-unknown-linux-")
        if cpu not in ARCHITECTURES or abi not in ("gnu", "musl"):
            raise ValueError("Ubuntu package requires a Linux amd64 or arm64 native release")
        for name in PROGRAMS:
            install_member(archive, f"bin/{name}", root / APP_BIN / name, 0o755)
        (root / "usr/bin").mkdir(parents=True)
        (root / "usr/bin/compute-cli").symlink_to("../lib/corekarma/bin/compute-cli")
        legacy_hashes = []
        for unit in UNITS:
            data = archive.extractfile(f"deploy/{unit}").read().decode("utf-8")
            if data.count("ExecStart=/usr/local/bin/compute-agent ") != 1:
                raise ValueError(f"Unexpected executable for {unit}")
            legacy_hashes.append(f"{hashlib.sha256(data.encode()).hexdigest()}  /etc/systemd/system/{unit}\n")
            body = data.replace("ExecStart=/usr/local/bin/compute-agent ", f"ExecStart=/{APP_BIN}/compute-agent ")
            if unit == "compute-pool-helper.service":
                body = body.replace("RuntimeDirectoryMode=0750\n", "RuntimeDirectoryMode=0751\n")
                body = body.replace("[Service]\n", "[Service]\nEnvironmentFile=-/etc/compute-pool/operator.env\n")
            elif unit == "compute-pool-agent.service" and owner is not None:
                body = body.replace(
                    "[Service]\n",
                    "[Service]\nEnvironmentFile=/etc/compute-pool/operator.env\n"
                    "Environment=POOL_SHARED_PICKUP=1\nRuntimeDirectory=corekarma-pickup\nRuntimeDirectoryMode=0711\n",
                )
            write(root, f"usr/lib/systemd/system/{unit}", body)
        for entry in archive_members:
            if entry.name in ("LICENSE", "README.md", "FEATURES.md", "provider.md", "consumer.md", "SBOM.cdx.json") or entry.name.startswith("notices/"):
                install_member(archive, entry.name, root / "usr/share/doc/corekarma-client" / entry.name, 0o644)
    write(root, "usr/lib/sysusers.d/corekarma-client.conf", 'u compute-pool - "CoreKarma worker" /var/lib/compute-pool-agent /usr/sbin/nologin\n')
    write(root, "usr/share/applications/corekarma-client.desktop", """[Desktop Entry]
Type=Application
Name=CoreKarma
Comment=Submit jobs and manage this computer's CoreKarma worker
Exec=/usr/bin/compute-cli native-app
Terminal=true
Categories=Utility;
""")
    write(root, "usr/lib/tmpfiles.d/corekarma-client.conf", "d /etc/compute-pool 0755 root root -\nd /var/lib/compute-pool 0700 root root -\nd /var/lib/compute-pool-agent 0700 compute-pool compute-pool -\n")
    if provider_profile:
        with provider_profile.open("rb") as source:
            profile = source.read(64 * 1024 + 1)
        if len(profile) > 64 * 1024 or not isinstance(json.loads(profile), dict):
            raise ValueError("Expected one provider site profile up to 64 KiB")
        write(root, "usr/share/corekarma/provider.json", profile.decode("utf-8"))
        cpu_image.bundle(root, json.loads(profile), line_stats, ARCHITECTURES[cpu])
    elif line_stats is not None:
        raise ValueError("A bundled workload requires --provider-profile")
    if owner is not None:
        if not provider_profile:
            raise ValueError("Managed enrollment requires a trusted site profile")
        managed_enrollment(root, owner)
    write(root, "usr/share/corekarma/legacy-units.sha256", "".join(legacy_hashes))
    deps = runtime_dependencies(root, abi)
    write(root, "DEBIAN/control", f"""Package: corekarma-client
Version: {version}
Architecture: {ARCHITECTURES[cpu]}
Maintainer: CoreKarma maintainers
Section: utils
Priority: optional
Depends: systemd, pkexec, docker.io | docker-ce{deps}
Description: CoreKarma consumer and qualified Linux compute worker
 Submit approved jobs, collect encrypted results, and control a local worker.
""")
    # Package-manager hooks run only on an explicit package installation. The
    # worker stays disabled until its owner configures and starts it.
    start_handoff = """
        if [ ! -e /etc/compute-pool/agent.env ]; then
            /usr/bin/systemctl start corekarma-enroll.socket
        elif [ -n "${2:-}" ] && [ -e /etc/compute-pool/operator.env ]; then
            /usr/bin/systemctl try-restart compute-pool-agent.service
        fi""" if owner is not None else ""
    if owner_gpu is not None:
        if owner is None:
            raise ValueError("GPU upgrade requires a managed owner")
        with owner_gpu.open("rb") as source:
            plan = source.read(64 * 1024 + 1)
        if len(plan) > 64 * 1024 or set(json.loads(plan)) != {"node", "uuid", "policy_sha256", "review"}:
            raise ValueError("Expected one node-bound GPU upgrade")
        write(root, "usr/share/corekarma/owner-gpu.json", plan.decode("utf-8"))
        start_handoff = """
        if [ -e /etc/compute-pool/operator.env ] && [ -e /etc/compute-pool/agent.env ]; then
            if /usr/lib/corekarma/bin/compute-agent apply-owner-gpu; then
                /usr/bin/systemctl try-restart compute-pool-helper.service compute-pool-agent.service
            else
                printf '%s\\n' "CoreKarma GPU activation failed. Check the qualification and workload image before retrying." >&2
            fi
        else
            printf '%s\\n' "CoreKarma GPU upgrade requires an enrolled managed client." >&2
        fi"""
    if credit_opt_in is not None:
        if owner is None or owner_gpu is not None:
            raise ValueError("Credit opt-in requires a managed upgrade without a GPU upgrade plan")
        with credit_opt_in.open("rb") as source:
            plan = source.read(64 * 1024 + 1)
        if len(plan) > 64 * 1024 or set(json.loads(plan)) != {"node", "policy_sha256", "consumer", "gpu"}:
            raise ValueError("Expected a node-bound credit opt-in")
        write(root, "usr/share/corekarma/credit-opt-in.json", plan.decode("utf-8"))
        start_handoff = """
    test -f /etc/compute-pool/operator.env
    test -f /etc/compute-pool/agent.env
    /usr/lib/corekarma/bin/compute-agent apply-credit-opt-in
    /usr/bin/systemctl try-restart compute-pool-helper.service compute-pool-agent.service"""
    stop_handoff = """
if [ -d /run/systemd/system ]; then
    /usr/bin/systemctl stop corekarma-enroll.socket
fi""" if owner is not None else ""
    write(root, "DEBIAN/postinst", """#!/bin/sh
set -eu
if [ "$1" = configure ]; then
  manifest=/usr/share/corekarma/legacy-units.sha256
  count=0
  while read -r expected path; do
    if [ ! -e "$path" ] && [ ! -L "$path" ]; then continue; fi
    unit=${path##*/}
    if [ -L "$path" ] || [ ! -f "$path" ] ||
       [ "$(stat -c '%u:%a' "$path")" != "0:644" ] ||
       [ "$(/usr/bin/systemctl show --property=ActiveState --value "$unit")" != inactive ] ||
       [ "$(/usr/bin/systemctl show --property=UnitFileState --value "$unit")" != disabled ] ||
       [ -n "$(/usr/bin/systemctl show --property=DropInPaths --value "$unit")" ] ||
       ! printf '%s  %s\\n' "$expected" "$path" | sha256sum --strict --check --status; then
      printf '%s\\n' "CoreKarma cannot adopt the changed or active legacy unit $unit." >&2
      exit 1
    fi
    count=$((count + 1))
  done < "$manifest"
  if [ "$count" -gt 0 ]; then
    backup=$(mktemp -d /var/lib/corekarma-legacy.XXXXXXXX)
    while read -r expected path; do
      if [ -f "$path" ]; then mv -- "$path" "$backup/"; fi
    done < "$manifest"
    printf 'Preserved inactive legacy CoreKarma units in %s\\n' "$backup"
  fi
    /usr/bin/systemd-sysusers corekarma-client.conf
    /usr/bin/systemd-tmpfiles --create corekarma-client.conf
    if [ -d /run/systemd/system ]; then
        /usr/bin/systemctl daemon-reload""" + start_handoff + """
    fi
fi
""", 0o755)
    write(root, "DEBIAN/prerm", """#!/bin/sh
set -eu""" + stop_handoff + """
if [ "$1" = remove ] && [ -d /run/systemd/system ]; then
    /usr/bin/systemctl stop compute-pool-agent.service compute-pool-helper.service
fi
""", 0o755)
    # The staging parent stays private. Installed directories must have
    # normal package permissions regardless of the maintainer's umask.
    for directory in (root, *root.rglob("*")):
        if directory.is_dir() and not directory.is_symlink():
            directory.chmod(0o755)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release_key", type=Path, help="independently trusted native release public key")
    parser.add_argument("archive", type=Path, help="native archive beside SHA256SUMS and SHA256SUMS.sig")
    parser.add_argument("version")
    parser.add_argument("output", type=Path)
    parser.add_argument("--provider-profile", type=Path, help="trusted private pool configuration to embed")
    parser.add_argument("--line-stats", type=Path, help="static binary matching the signed CPU review")
    parser.add_argument("--owner-gpu", type=Path, help="explicit upgrade for one enrolled machine and reviewed vector image")
    parser.add_argument("--credit-opt-in", type=Path, help="explicit credit upgrade for one enrolled machine")
    parser.add_argument("--install-owner-uid", type=int, help="opt in to local one-shot enrollment for this desktop UID")
    args = parser.parse_args()
    try:
        if not re.fullmatch(r"[0-9][0-9a-zA-Z.+~:-]{0,79}", args.version) or args.output.suffix != ".deb":
            raise ValueError("Choose a Debian version and a .deb destination")
        [(expected, _)] = authenticated_entries(args.release_key, args.archive.parent, [args.archive.name])
        with tempfile.TemporaryDirectory(dir=args.output.parent, prefix=".corekarma-package-") as temp:
            temp = Path(temp)
            staged = temp / "verified"
            stage_verified(args.archive, expected, staged, limit=ARCHIVE_LIMIT)
            snapshot = staged / args.archive.name
            root = temp / "package"
            package_tree(snapshot, root, args.version, args.provider_profile, args.line_stats,
                         args.install_owner_uid, args.owner_gpu, args.credit_opt_in)
            package = temp / "client.deb"
            subprocess.run(["dpkg-deb", "--root-owner-group", "--build", str(root), str(package)], check=True)
            package.chmod(0o644)
            # Publish without replacing an existing package or symlink.
            args.output.hardlink_to(package)
    except (OSError, subprocess.CalledProcessError, ValueError, KeyError, tarfile.TarError) as error:
        parser.exit(1, f"Could not package the Ubuntu client: {error}\n")


if __name__ == "__main__":
    main()
