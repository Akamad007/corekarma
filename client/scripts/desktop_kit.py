"""Extract the native files from an already authenticated desktop ZIP."""

import platform
import shutil
import stat
import subprocess
import sys
import zipfile

from offline_image import MAX_COMPRESSED

INSTALL_FILES = (
    "DOCKER.md", "GPU-PRICING.md", "PROVIDER-DOCKER.md", "LICENSE", "compose.yaml", "compose.lan.yaml",
    "docker-local.sh", "start.sh", "start.ps1", "desktop-mcp.py", "Start Compute Pool.command", "Start Compute Pool.cmd",
)
EXECUTABLES = {"start.sh", "Start Compute Pool.command"}
PREFIX = "Compute Pool/"
IMAGES = "dist/docker/"
ARCHITECTURES = ("amd64", "arm64")
MAX_KIT_SIZE = 2 * MAX_COMPRESSED + 4 * 1024 * 1024
MAX_INSTALL_FILE = 256 * 1024
LEGACY_LAUNCH_FILES = {"compose.yaml", "LICENSE", "start.ps1", "Start Compute Pool.cmd", *EXECUTABLES}
LEGACY_EVIDENCE_LIMITS = {
    f"{IMAGES}aarch64.cdx.json": 256 * 1024,
    f"{IMAGES}x86_64.cdx.json": 256 * 1024,
    f"{IMAGES}notices-complete.zip": 4 * 1024 * 1024,
}


def windows_native_architecture():
    import ctypes
    from ctypes import wintypes

    kernel = ctypes.WinDLL("kernel32.dll", use_last_error=True)
    try:
        detect = kernel.IsWow64Process2
    except AttributeError as error:
        raise ValueError("This version of Windows cannot report its native CPU architecture.") from error
    current_process = kernel.GetCurrentProcess
    current_process.argtypes = ()
    current_process.restype = wintypes.HANDLE
    detect.argtypes = (wintypes.HANDLE, ctypes.POINTER(wintypes.USHORT), ctypes.POINTER(wintypes.USHORT))
    detect.restype = wintypes.BOOL
    process_machine, native_machine = wintypes.USHORT(), wintypes.USHORT()
    if not detect(current_process(), ctypes.byref(process_machine), ctypes.byref(native_machine)):
        raise ctypes.WinError(ctypes.get_last_error())
    return {0x8664: "amd64", 0xAA64: "arm64"}.get(native_machine.value)


def native_architecture():
    if sys.platform == "win32":
        return windows_native_architecture()
    machine = platform.machine().lower()
    if sys.platform == "darwin" and machine == "x86_64":
        # Rosetta translates uname. Older Intel macOS has no translation flag.
        probe = subprocess.run(
            ["/usr/sbin/sysctl", "-in", "sysctl.proc_translated"], capture_output=True, text=True, timeout=5
        )
        if probe.returncode != 0 or probe.stdout.strip() not in ("", "0", "1"):
            raise ValueError("Cannot check macOS translation status. Run with native Python.")
        if probe.stdout.strip() == "1":
            return "arm64"
    return {"x86_64": "amd64", "amd64": "amd64", "aarch64": "arm64", "arm64": "arm64"}.get(machine)


def extract_native(stream, destination, arch, *, legacy=False):
    if arch not in ARCHITECTURES:
        raise ValueError("The desktop kit requires an AMD64 or ARM64 host.")
    image = f"{IMAGES}client-linux-{arch}.tar.gz"
    sums = f"{IMAGES}SHA256SUMS"
    identity = f"{IMAGES}client-linux-{arch}.ids"
    archive_paths = {f"{IMAGES}client-linux-{other}.tar.gz" for other in ARCHITECTURES}
    staged = {*INSTALL_FILES, sums, image, identity}
    required = LEGACY_LAUNCH_FILES | {sums, image} if legacy else staged
    allowed = staged | archive_paths | {f"{IMAGES}client-linux-{other}.ids" for other in ARCHITECTURES}
    if legacy:
        allowed.update(LEGACY_EVIDENCE_LIMITS)
    with zipfile.ZipFile(stream) as kit:
        members = {}
        for entry in kit.infolist():
            name = entry.filename.removeprefix(PREFIX)
            mode = entry.external_attr >> 16
            limit = MAX_COMPRESSED if name in archive_paths else LEGACY_EVIDENCE_LIMITS.get(name, MAX_INSTALL_FILE)
            # Some older Python ZIP writers omitted the type bits of this generated file.
            file_type = stat.S_IFMT(mode)
            regular = file_type == stat.S_IFREG or (legacy and name == sums and file_type == 0)
            if (entry.orig_filename != PREFIX + name or name not in allowed or name in members
                    or not regular or entry.flag_bits & 1
                    or entry.compress_type not in {zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED}
                    or not 0 < entry.file_size <= limit):
                raise ValueError(f"Invalid desktop ZIP member {entry.orig_filename!r}.")
            members[name] = entry
        missing = required - members.keys()
        if missing:
            raise ValueError(f"Desktop ZIP is missing files for {arch}: {', '.join(sorted(missing))}.")
        if any(not members[name].external_attr >> 16 & stat.S_IXUSR for name in EXECUTABLES):
            raise ValueError("Desktop ZIP launchers lack their executable bit.")

        destination.mkdir(mode=0o700)
        try:
            (destination / IMAGES).mkdir(parents=True)
            for name in sorted(staged & members.keys()):
                path = destination / name
                with kit.open(members[name]) as source, path.open("xb") as target:
                    shutil.copyfileobj(source, target, length=1024 * 1024)
                if name in EXECUTABLES and sys.platform != "win32":
                    path.chmod(0o700)
        except BaseException:
            shutil.rmtree(destination)
            raise
    return destination
