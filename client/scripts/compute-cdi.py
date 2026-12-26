#!/usr/bin/python3
"""Produce a review candidate for the Ubuntu x86-64 CUDA profile. Never install it."""

import argparse
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import uuid
import xml.etree.ElementTree as ET


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def check_uuid(value):
    parsed = uuid.UUID(value.removeprefix("GPU-"))
    require(parsed.int and value == f"GPU-{parsed}", "expected a physical GPU UUID")


def device(path):
    info = Path(path).lstat()
    require(stat.S_ISCHR(info.st_mode) and info.st_uid == 0, "invalid device node")
    return os.major(info.st_rdev), os.minor(info.st_rdev)


def library(path):
    source = Path(path)
    for entry in (source, *source.parents):
        info = entry.lstat()
        require(
            info.st_uid == 0 and not info.st_mode & 0o022 and not entry.is_symlink(),
            "untrusted driver directory or file",
        )
    require(source.is_file(), "missing driver library")


def node(edits, path):
    (entry,) = [item for item in edits["deviceNodes"] if item["path"] == path]
    require(
        (entry["major"], entry.get("minor", 0)) == device(path),
        "device mapping changed",
    )
    return {"path": path, "permissions": "rw"}


def compute_spec(source, inventory):
    """Reconstruct from fixed paths. Never copy toolkit hooks, groups or environment."""
    require(source["kind"] == "nvidia.com/gpu", "unexpected CDI kind")
    require(inventory and len(set(inventory.values())) == len(inventory), "GPU alias")
    entries = source["devices"]
    require(
        len(entries) == len(inventory)
        and {item["name"] for item in entries} == inventory.keys(),
        "unexpected devices in NVIDIA inventory",
    )
    (driver,) = {version for _, version in inventory.values()}
    require(re.fullmatch(r"\d+\.\d+\.\d+", driver), "invalid driver version")
    devices = []
    for entry in sorted(entries, key=lambda item: item["name"]):
        name = entry["name"]
        check_uuid(name)
        minor, _ = inventory[name]
        require(type(minor) is int and 0 <= minor < 255, "invalid GPU minor")
        card = node(entry["containerEdits"], f"/dev/nvidia{minor}")
        devices.append({"name": name, "containerEdits": {"deviceNodes": [card]}})

    shared = source["containerEdits"]
    mounts = []
    for stem, abi in (
        ("cuda", "1"),
        ("nvidia-ml", "1"),
        ("nvidia-ptxjitcompiler", "1"),
        ("nvidia-gpucomp", driver),
        ("nvidia-nvvm", "4"),
    ):
        host = f"/usr/lib/x86_64-linux-gnu/lib{stem}.so.{driver}"
        require(
            sum(m["hostPath"] == host for m in shared["mounts"]) == 1,
            "driver library missing or duplicated",
        )
        library(host)
        mounts.append(
            {
                "hostPath": host,
                "containerPath": f"/usr/local/nvidia/lib64/lib{stem}.so.{abi}",
                "options": ["ro", "nosuid", "nodev", "bind", "rprivate"],
            }
        )
    return {
        "cdiVersion": "0.7.0",
        "kind": "nvidia.com/gpu",
        "devices": devices,
        "containerEdits": {
            "deviceNodes": [
                node(shared, p) for p in ("/dev/nvidiactl", "/dev/nvidia-uvm")
            ],
            "mounts": mounts,
        },
    }


def run(*args):
    return subprocess.check_output(
        args,
        timeout=20,
        stderr=subprocess.PIPE,
        text=True,
        env={"PATH": "/usr/bin:/bin"},
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpu", action="append", required=True, help="repeat per UUID")
    parser.add_argument("--toolkit", type=Path, default=Path("/usr/bin/nvidia-ctk"))
    args = parser.parse_args()
    if os.geteuid() == 0:
        parser.error("generate the review candidate as a non-root user")
    inventory = {}
    for name in args.gpu:
        check_uuid(name)
        require(name not in inventory, "duplicate GPU")
        report = ET.fromstring(run("/usr/bin/nvidia-smi", "-i", name, "-q", "-x"))
        (gpu,) = report.findall("gpu")
        require(gpu.findtext("uuid") == name, "NVIDIA UUID mismatch")
        inventory[name] = (
            int(gpu.findtext("minor_number")),
            report.findtext("driver_version"),
        )
    toolkit = args.toolkit.resolve(strict=True)
    source = run(
        str(toolkit),
        "cdi",
        "generate",
        "--format=json",
        "--no-all-device",
        "--device-name-strategy=uuid",
        "--device-id=" + ",".join(inventory),
        "--nvidia-cdi-hook-path=" + str(toolkit.with_name("nvidia-cdi-hook")),
    )
    print(json.dumps(compute_spec(json.loads(source), inventory), indent=2))


if __name__ == "__main__":
    try:
        main()
    except (
        KeyError,
        ValueError,
        TypeError,
        OSError,
        ET.ParseError,
        subprocess.SubprocessError,
    ):
        sys.exit(
            "CDI generation failed. Check NVIDIA tools, GPU mappings and driver libraries."
        )
