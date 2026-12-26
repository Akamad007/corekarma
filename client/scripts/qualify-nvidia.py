#!/usr/bin/python3 -I
"""Run reviewed recipient-encrypting CUDA images on a disposable Linux NVIDIA host."""

import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import signal
import stat
import subprocess
import sys
import tempfile
import time
import uuid
import xml.etree.ElementTree as ET
from contextlib import contextmanager

ROOT = Path("/etc/compute-pool")
CDI = ROOT / "cdi"
RUNSC = Path("/usr/local/bin/compute-pool-runsc")
SIDECARS = RUNSC.parent / "gvisor-bin"
LOCKS = Path("/run/compute-pool-gpu")
GROUPS = Path("/sys/fs/cgroup")
ENGINE = ["/usr/bin/docker", "--host", "unix:///var/run/docker.sock"]
RUNTIME = "compute-pool-nvidia"
ENV = {"PATH": "/usr/bin:/bin", "HOME": "/nonexistent", "LC_ALL": "C"}
GAP_MS = 5010
MEMORY = 4096 << 20
QUALIFICATION_VRAM_MIB = 4096
VECTOR = "vector-add"
EMBEDDINGS = "embeddings"
CASES = {
    VECTOR: (["1048576", "17"], b"[-7,5]"),
    EMBEDDINGS: (["64"], b"CoreKarma GPU qualification"),
}


class Rejected(Exception):
    pass


def require(ok, reason):
    if not ok:
        raise Rejected(reason)


def trusted(path):
    for part in (path, *path.parents):
        s = part.lstat()
        require(
            s.st_uid == 0 and not s.st_mode & 0o022 and not stat.S_ISLNK(s.st_mode),
            "unsafe ownership, permissions or symbolic link",
        )
    return path


def digest(path):
    with trusted(path).open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def write_record(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as handle:
        try:
            handle.write(json.dumps(data, separators=(",", ":")).encode())
            handle.flush()
            os.fsync(handle.fileno())
            os.replace(handle.name, path)
        finally:
            Path(handle.name).unlink(missing_ok=True)


def output(*command, data=None, timeout=15):
    return subprocess.run(
        command,
        input=data or b"",
        capture_output=True,
        env=ENV,
        timeout=timeout,
        check=True,
    ).stdout


def docker(*args):
    return output(*ENGINE, *args).decode().strip()


def validate_reference(reference):
    require(
        re.fullmatch(
            r"[a-z0-9][a-z0-9._/-]*(?::[0-9]+/[a-z0-9._/-]+)?@sha256:[0-9a-f]{64}",
            reference,
        )
        and ".." not in reference
        and "//" not in reference,
        "use a digest-pinned image",
    )


def validate_image(kind, reference, image):
    config = image["Config"]
    require(
        reference in image["RepoDigests"]
        and config["Entrypoint"] == ["/work/" + kind]
        and not any(
            config.get(key) for key in ("Volumes", "Cmd", "OnBuild", "Healthcheck")
        )
        and all(item.startswith("PATH=") for item in config.get("Env") or []),
        "unexpected image metadata or digest",
    )


def validate_engine(info, daemon):
    security = info["SecurityOptions"]
    require(
        info["CgroupDriver"] == "cgroupfs"
        and str(info["CgroupVersion"]) == "2"
        and "name=apparmor" in security
        and [s for s in security if s.startswith("name=seccomp")]
        == ["name=seccomp,profile=builtin"],
        "require cgroupfs v2, AppArmor and builtin seccomp",
    )
    require(
        daemon["cdi-spec-dirs"] == [str(CDI)] and info["CDISpecDirs"] == [str(CDI)],
        "use only the reviewed CDI directory and restart Docker",
    )
    for name in ("compute-pool-cpu", RUNTIME):
        args = ["--platform=systrap", "--network=none"]
        if name == RUNTIME:
            args.append("--nvproxy")
        for runtime in (daemon["runtimes"][name], info["Runtimes"][name]):
            require(
                runtime["path"] == str(RUNSC) and runtime["runtimeArgs"] == args,
                "unexpected runtime or arguments",
            )


def check_nvproxy_driver(driver):
    supported = output(
        str(trusted(RUNSC)), "nvproxy", "list-supported-drivers"
    ).decode()
    require(driver in supported.split(), "driver absent from nvproxy support list")


def snapshot(args, images):
    info = json.loads(docker("info", "--format", "{{json .}}"))
    validate_engine(
        info, json.loads(trusted(Path("/etc/docker/daemon.json")).read_bytes())
    )
    cpu = json.loads(trusted(ROOT / "cpu-qualification.json").read_bytes())
    boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    runtime = digest(RUNSC)
    sidecars = {path.name: digest(path) for path in trusted(SIDECARS).iterdir()}
    require(
        cpu["profile"] == "runsc-cpu-v1"
        and cpu["runtime"] == runtime
        and cpu["engine"] == info["ServerVersion"]
        and cpu["boot"] == boot
        and "gvisor_sentry" in sidecars
        and cpu["sidecars"] == sidecars
        and cpu["cgroup_cpu_usage_usec"] > 0,
        "run qualify-cpu.sh first",
    )
    require(
        list(trusted(CDI).iterdir()) == [CDI / "nvidia.yaml"]
        and digest(CDI / "nvidia.yaml") == args.cdi_sha256,
        "CDI inventory differs from review",
    )
    driver = inspect_device(
        args.gpu, experimental_rtx=args.experimental_rtx, shared=args.shared
    )
    check_nvproxy_driver(driver)
    for kind, reference in images.items():
        (image,) = json.loads(docker("image", "inspect", "--", reference))
        validate_image(kind, reference, image)
    return dict(
        profile="runsc-nvidia-v1",
        runtime=runtime,
        engine=cpu["engine"],
        boot=boot,
        uuid=args.gpu,
        driver=driver,
        cdi_sha256=args.cdi_sha256,
        shared=args.shared,
        images=images,
    )


# Match compute_protocol::capacity::owner_gpu_capability. The CLI flag only
# permits the hardware probe, never a driver or isolation override.
CANDIDATES = {
    "NVIDIA L4": ("8.9", 20 * 1024),
    "NVIDIA GeForce RTX 4070 Ti": ("8.9", 11 * 1024),
    "NVIDIA GeForce RTX 5070 Ti": ("12.0", 15 * 1024),
}


def inspect_device(device, running_group=None, idle=True, *, experimental_rtx=False, shared=False):
    smi = ["/usr/bin/nvidia-smi", "-i", device]
    xml = ET.fromstring(output(*smi, "-q", "-x", timeout=3))
    (gpu,) = xml.findall("gpu")
    model = gpu.findtext("product_name")
    require(model in CANDIDATES, "GPU model outside qualification matrix")
    require(
        model == "NVIDIA L4" or experimental_rtx,
        "RTX lab probes require --experimental-rtx",
    )
    expected_capability, minimum_mib = CANDIDATES[model]
    require(
        gpu.findtext("uuid") == device
        and gpu.findtext("gpu_virtualization_mode/virtualization_mode")
        in {"None", "Pass Through"}
        and gpu.findtext("mig_mode/current_mig") in {"Disabled", "N/A"}
        and gpu.findtext("mig_mode/pending_mig") in {"Disabled", "N/A"},
        "requires the selected unpartitioned NVIDIA GPU",
    )
    compute_mode = gpu.findtext("compute_mode")
    require(
        compute_mode in {"Default", "Exclusive_Process", "Exclusive Process"},
        "GPU compute mode is unavailable",
    )
    require(
        int(gpu.findtext("temperature/gpu_temp").removesuffix(" C")) < 78,
        "GPU must cool below 78 C before qualification",
    )
    if shared:
        require(compute_mode == "Default", "shared GPU requires NVIDIA Default mode")
        if idle:
            free = re.fullmatch(r"(\d+) MiB", gpu.findtext("fb_memory_usage/free", ""))
            require(
                free and int(free[1]) >= QUALIFICATION_VRAM_MIB - QUALIFICATION_VRAM_MIB // 10,
                "shared GPU waiting for free VRAM",
            )
    else:
        check_exclusive_use(gpu, running_group, idle)
    fields = output(
        *smi,
        "--query-gpu=compute_cap,memory.total",
        "--format=csv,noheader,nounits",
    )
    capability, memory = fields.decode().strip().split(",")
    require(
        capability == expected_capability and int(memory) >= minimum_mib,
        "incompatible GPU capacity",
    )
    driver = xml.findtext("driver_version")
    require(driver and re.fullmatch(r"\d+\.\d+\.\d+", driver), "unknown driver")
    return driver


def check_exclusive_use(gpu, running_group, idle):
    # Driver 595 reports the connector separately and deprecates display_mode.
    # Require explicit negative evidence and reject conflicting fields.
    attached = gpu.findtext("display_attached")
    mode = gpu.findtext("display_mode")
    disconnected = (
        mode == "Disabled"
        if attached is None
        else attached == "No"
        and mode in (None, "Disabled", "Requested functionality has been deprecated")
    )
    require(
        gpu.findtext("display_active") == "Disabled" and disconnected,
        "choose a GPU with no attached or active display",
    )
    processes = gpu.find("processes")
    require(
        processes is not None and not (processes.text or "").strip(),
        "unknown GPU processes",
    )
    for process in processes:
        pid = process.findtext("pid")
        require(
            running_group
            and process.findtext("type") == "C"
            and pid
            and pid.isdecimal(),
            "GPU has competing processes",
        )
        membership = Path("/proc", pid, "cgroup").read_text().strip()
        require(
            (membership + "/").startswith(f"0::/{running_group}/"),
            "foreign GPU process",
        )
    if idle:
        require(
            gpu.findtext("utilization/gpu_util") == "0 %",
            "GPU is busy or usage is unknown",
        )
    
def uptime_ms():
    seconds, fraction = Path("/proc/uptime").read_text().split()[0].split(".")
    require(len(fraction) == 2, "unexpected uptime resolution")
    return int(seconds) * 1000 + int(fraction) * 10


@contextmanager
def lock(device):
    LOCKS.mkdir(mode=0o700, exist_ok=True)
    require(
        trusted(LOCKS).stat().st_mode & 0o777 == 0o700, "unsafe GPU guard directory"
    )
    path = LOCKS / f"{device}.lock"
    with os.fdopen(
        os.open(path, os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600), "r+b"
    ) as handle:
        mode = trusted(path).stat().st_mode
        require(stat.S_ISREG(mode) and mode & 0o777 == 0o600, "unsafe GPU lock")
        fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield LOCKS / f"{device}.json"


def cooldown(state):
    if not state.exists():
        return
    require(trusted(state).stat().st_size <= 512, "unexpected GPU state record")
    record = json.loads(state.read_bytes())
    now = uptime_ms()
    if set(record) == {"Running"}:
        group = record["Running"]
        require(
            re.fullmatch("[A-Za-z0-9-]+", group) and not (GROUPS / group).exists(),
            "pending attempt needs reconciliation",
        )
        record = {"Finished": now}
        write_record(state, record)
    require(
        set(record) == {"Finished"}
        and type(record["Finished"]) is int
        and 0 <= record["Finished"] <= now,
        "invalid GPU clock",
    )
    remaining = GAP_MS - (now - record["Finished"])
    if remaining > 0:
        time.sleep(remaining / 1000)
    require(uptime_ms() - record["Finished"] >= GAP_MS, "GPU cooldown incomplete")


def create_args(kind, reference, group, device, recipient):
    return [
        "create",
        "--pull=never",
        "--runtime",
        RUNTIME,
        "--cgroup-parent",
        "/" + group,
        "--device",
        f"nvidia.com/gpu={device}",
        "--user",
        "65532:65532",
        "--workdir",
        "/tmp",
        "--network",
        "none",
        "--ipc",
        "none",
        "--read-only",
        "--log-driver",
        "none",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges:true",
        "--security-opt",
        "apparmor=docker-default",
        "--no-healthcheck",
        "--tmpfs",
        "/tmp:rw,noexec,nosuid,nodev,size=256m,nr_inodes=256",
        "--cpu-period",
        "100000",
        "--cpu-quota",
        "100000",
        "--pids-limit",
        "128",
        "--memory",
        str(MEMORY),
        "--memory-swap",
        str(MEMORY),
        "--ulimit",
        "nofile=64:64",
        "--ulimit",
        f"fsize={MEMORY}:{MEMORY}",
        "-i",
        "--env",
        f"POOL_GPU_UUID={device}",
        "--env",
        f"POOL_RESULT_RECIPIENT={recipient}",
        "--entrypoint",
        f"/work/{kind}",
        reference,
        *CASES[kind][0],
    ]


def execute(container, data, device, group, *, experimental_rtx=False, shared=False):
    deadline = time.monotonic() + 120
    ciphertext = bytearray()
    with subprocess.Popen(
        [*ENGINE, "start", "--attach", "--interactive", container],
        env=ENV,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    ) as client:
        try:
            # Both fixtures fit in one pipe write. Bound the response while
            # reading it, including noisy or failed probes.
            with client.stdin:
                client.stdin.write(data)
            with selectors.DefaultSelector() as ready:
                ready.register(client.stdout, selectors.EVENT_READ)
                while True:
                    require(time.monotonic() < deadline, "CUDA qualification timed out")
                    if not ready.select(timeout=1):
                        inspect_device(
                            device, group, idle=False, experimental_rtx=experimental_rtx, shared=shared
                        )
                        continue
                    fragment = os.read(client.stdout.fileno(), 8192)
                    if not fragment:
                        break
                    ciphertext.extend(fragment)
                    require(len(ciphertext) <= 32768, "oversized encrypted result")
            client.wait(timeout=max(0, deadline - time.monotonic()))
            require(
                client.returncode == 0
                and ciphertext
                and docker("inspect", "--format", "{{.State.ExitCode}}", container)
                == "0",
                "CUDA workload failed",
            )
            return bytes(ciphertext)
        finally:
            if client.poll() is None:
                client.kill()


def cpu_usage(group):
    rows = dict(line.split() for line in (group / "cpu.stat").read_text().splitlines())
    return int(rows["usage_usec"])


def probe(state, device, kind, reference, recipient, *, experimental_rtx=False, shared=False):
    inspect_device(device, experimental_rtx=experimental_rtx, shared=shared)
    cooldown(state)
    group = GROUPS / ("cp-qual-" + uuid.uuid4().hex)
    group.mkdir()
    container = None
    started = False
    try:
        for name, value in {
            "cpu.max": "100000 100000",
            "cpu.weight": "10",
            "memory.max": str(MEMORY),
            "memory.swap.max": "0",
            "pids.max": "128",
            "cgroup.subtree_control": "+cpu +memory +pids",
        }.items():
            (group / name).write_text(value)
        before = cpu_usage(group)
        created = docker(*create_args(kind, reference, group.name, device, recipient))
        require(
            re.fullmatch("[0-9a-f]{64}", created), "missing created container identity"
        )
        container = created
        inspect_device(device, experimental_rtx=experimental_rtx, shared=shared)
        write_record(state, {"Running": group.name})
        started = True
        ciphertext = execute(
            container,
            CASES[kind][1],
            device,
            group.name,
            experimental_rtx=experimental_rtx,
            shared=shared,
        )
    finally:
        if container:
            docker("rm", "--force", "--volumes", container)
        require(
            "populated 0" in (group / "cgroup.events").read_text().splitlines(),
            "unconfirmed GPU termination",
        )
        used = cpu_usage(group)
        group.rmdir()
        if started:
            inspect_device(device, idle=False, experimental_rtx=experimental_rtx, shared=shared)
            write_record(state, {"Finished": uptime_ms()})
    require(used > before, "no CPU execution measured in workload cgroup")
    return ciphertext


def verify(kind, plaintext, embedding_sha256):
    if kind == VECTOR:
        expected = 1048576 * (1048576 - 1 - 7 + 5 + 17)
        require(
            plaintext
            == json.dumps(
                dict(elements=1048576, sum=expected, device="cuda"),
                separators=(",", ":"),
            ).encode(),
            "bad CUDA checksum",
        )
    else:
        require(
            hashlib.sha256(plaintext).hexdigest() == embedding_sha256,
            "unexpected embedding",
        )


def validate_device(device):
    parsed = uuid.UUID(device.removeprefix("GPU-"))
    require(
        parsed.int and device == f"GPU-{parsed}", "use a canonical physical GPU UUID"
    )


def begin_qualification(device):
    """Withdraw only this locked card's evidence before any probe can fail."""
    validate_device(device)
    directory = trusted(ROOT) / "nvidia-qualification"
    directory.mkdir(mode=0o700, exist_ok=True)
    mode = trusted(directory).lstat().st_mode
    require(
        stat.S_ISDIR(mode) and stat.S_IMODE(mode) == 0o700,
        "unsafe GPU qualification directory",
    )
    record = directory / f"{device}.json"
    try:
        previous = record.lstat()
    except FileNotFoundError:
        return record
    require(stat.S_ISREG(previous.st_mode), "unsafe GPU qualification record")
    trusted(record).unlink()
    return record


def qualify(args):
    validate_device(args.gpu)
    images = {VECTOR: args.vector}
    if args.embeddings:
        images[EMBEDDINGS] = args.embeddings
    require(
        bool(args.embeddings) == bool(args.embedding_sha256)
        and (
            not args.embeddings or re.fullmatch("[0-9a-f]{64}", args.embedding_sha256)
        ),
        "provide both the embedding image and reviewed expected result hash",
    )
    for reference in images.values():
        validate_reference(reference)
    with lock(args.gpu) as state:
        record = begin_qualification(args.gpu)
        evidence = collect_evidence(args, images, state)
        write_record(record, evidence)


def collect_evidence(args, images, state):
    with tempfile.TemporaryDirectory(dir="/run") as temp:
        evidence = snapshot(args, images)
        key = str(Path(temp) / "key")
        output("/usr/bin/age-keygen", "-o", key)
        recipient = output("/usr/bin/age-keygen", "-y", key).decode().strip()
        require(re.fullmatch("age1[a-z0-9]{58}", recipient), "unexpected age recipient")
        for kind, reference in images.items():
            ciphertext = probe(
                state,
                args.gpu,
                kind,
                reference,
                recipient,
                experimental_rtx=args.experimental_rtx,
                shared=args.shared,
            )
            verify(
                kind,
                output("/usr/bin/age", "-d", "-i", key, data=ciphertext),
                args.embedding_sha256,
            )
            cooldown(state)
        require(snapshot(args, images) == evidence, "qualification environment changed")
        return evidence


def interrupted(_signal, _frame):
    raise Rejected("qualification interrupted")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpu", required=True)
    parser.add_argument(
        "--experimental-rtx",
        action="store_true",
        help="Allow RTX 4070 Ti or 5070 Ti lab qualification with all isolation checks enabled",
    )
    checks = parser.add_mutually_exclusive_group()
    checks.add_argument(
        "--check-device-only",
        action="store_true",
        help="Read NVIDIA device status without starting a workload or granting qualification",
    )
    parser.add_argument(
        "--shared", action="store_true",
        help="Qualify a shared Default-mode GPU for owner-only jobs with unmeasured activity",
    )
    checks.add_argument(
        "--check-runtime-only",
        action="store_true",
        help="Check NVIDIA device and trusted runsc driver support without Docker",
    )
    parser.add_argument("--cdi-sha256")
    parser.add_argument("--vector")
    parser.add_argument("--embeddings")
    parser.add_argument("--embedding-sha256")
    args = parser.parse_args()
    if args.check_device_only or args.check_runtime_only:
        if any((args.vector, args.cdi_sha256, args.embeddings, args.embedding_sha256)):
            parser.error("readiness checks cannot be combined with image or CDI options")
        try:
            validate_device(args.gpu)
            driver = inspect_device(
                args.gpu, experimental_rtx=args.experimental_rtx, shared=args.shared
            )
            if args.check_runtime_only:
                check_nvproxy_driver(driver)
        except Rejected as exc:
            sys.exit(str(exc))
        except Exception as exc:
            sys.exit(
                f"Readiness check failed ({type(exc).__name__}). "
                "Check nvidia-smi, the GPU UUID, and the installed tools."
            )
        if args.check_runtime_only:
            print(
                f"Device prerequisites passed. runsc lists NVIDIA driver {driver}. "
                "Docker isolation and CUDA execution remain unverified."
            )
            return
        print(
            "Device prerequisites passed. Sandbox, driver support and CUDA execution remain unverified."
        )
        return
    if not args.vector or not args.cdi_sha256:
        parser.error("qualification requires --vector and --cdi-sha256")
    if (
        sys.platform != "linux"
        or os.uname().machine != "x86_64"
        or os.geteuid() != 0
        or os.environ.get("COMPUTE_POOL_DISPOSABLE") != "yes"
        or not sys.flags.isolated
    ):
        parser.error(
            "requires isolated Python (-I) on an approved disposable Linux x86_64 host as root"
        )
    os.umask(0o077)
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try:
        qualify(args)
    except Rejected as exc:
        sys.exit(str(exc))
    except Exception as exc:
        sys.exit(
            f"GPU verification failed ({type(exc).__name__}). Check prerequisites and reconcile before retrying."
        )
    print(
        "Encrypted CUDA results verified. Wrote the boot-specific NVIDIA qualification."
    )


if __name__ == "__main__":
    main()
