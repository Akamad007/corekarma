#!/usr/bin/env python3
"""Report Ubuntu prerequisites for a direct QEMU/KVM Windows 11 test VM."""

import json
import os
from pathlib import Path
import platform
import shutil
import stat
import sys

# Linux x86_64 uapi/linux/kvm.h. Query the API without creating a VM.
KVM_GET_API_VERSION = 0xAE00
KVM_API_VERSION = 12
TOOLS = ("qemu-system-x86_64", "qemu-img", "swtpm", "swtpm_setup")


def kvm_status():
    import fcntl

    try:
        fd = os.open("/dev/kvm", os.O_RDWR | os.O_CLOEXEC | os.O_NOFOLLOW)
        try:
            if not stat.S_ISCHR(os.fstat(fd).st_mode):
                return "unexpected device type"
            version = fcntl.ioctl(fd, KVM_GET_API_VERSION)
            return "available" if version == KVM_API_VERSION else "unsupported API"
        finally:
            os.close(fd)
    except PermissionError:
        return "permission denied for this account"
    except FileNotFoundError:
        return "device missing"
    except OSError:
        return "device or API unavailable"


def nested_status(modules):
    for name in ("kvm_intel", "kvm_amd"):
        try:
            value = (modules / name / "parameters/nested").read_text().strip().upper()
        except (OSError, UnicodeError):
            continue
        if value in ("Y", "1"):
            return "enabled"
        if value in ("N", "0"):
            return "disabled"
    return "unknown"


def inspect_host(modules=Path("/sys/module"), firmware=Path("/usr/share/OVMF")):
    if sys.platform != "linux" or platform.machine() != "x86_64":
        return {"passed": False, "reason": "Run on the x86_64 Ubuntu QEMU host."}
    missing = [tool for tool in TOOLS if not shutil.which(tool)]
    # Check the Ubuntu Microsoft-key firmware pair, never modify the template.
    ovmf = any(
        all(
            (path := firmware / f"OVMF_{part}{size}.ms.fd").is_file()
            and os.access(path, os.R_OK)
            for part in ("CODE", "VARS")
        )
        for size in ("_4M", "")
    )
    kvm = kvm_status()
    return {
        "passed": kvm == "available" and not missing and ovmf,
        "kvm": kvm,
        "missing_tools": missing,
        "ubuntu_ovmf_ms_pair": ovmf,
        "nested_virtualization": nested_status(modules),
        "scope": "Host prerequisites only. Windows, guest security settings and Docker untested.",
    }


if __name__ == "__main__":
    result = inspect_host()
    print(json.dumps(result, indent=2))
    sys.exit(0 if result["passed"] else 1)
