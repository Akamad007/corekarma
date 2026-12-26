#!/usr/bin/env python3
"""Check the fixed GPU vector workload on one explicitly selected NVIDIA device."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from threading import Event
import time

MAX_SOAK_SECONDS = 900
MAX_TEMPERATURE_C = 78
ELEMENTS = 1 << 20
MAX_SAMPLE_US = 2_000_000


def query(uuid, fields):
    return subprocess.check_output(
        ["nvidia-smi", "-i", uuid, "--query-" + fields, "--format=csv,noheader,nounits"],
        text=True, timeout=2, stderr=subprocess.DEVNULL,
    ).strip()


def check_device(uuid, own_pid):
    """Abort on lost visibility, foreign compute, display use or unsafe temperature."""
    processes = query(uuid, "compute-apps=pid").splitlines()
    if processes != [str(own_pid)]:
        raise RuntimeError("Expected the diagnostic to be the only compute process")
    display, temp, utilization = (
        value.strip() for value in query(uuid, "gpu=display_active,temperature.gpu,utilization.gpu").split(",")
    )
    if display != "Disabled" or not 0 <= int(temp) < MAX_TEMPERATURE_C:
        raise RuntimeError("Device display or temperature check failed")
    return int(temp), int(utilization) if utilization.isdecimal() and int(utilization) <= 100 else None


def summarize(phase, started_unix_us, rows):
    covered = [row for row in rows if row["gpu_percent"] is not None]
    window = rows[-1]["offset_us"]
    measured = sum(row["interval_us"] for row in covered)
    return {
        "phase": phase,
        "started_unix_us": started_unix_us,
        "sample_window_us": window,
        "covered_us": measured,
        "unknown_us": window - measured,
        "estimated_active_pct_us": sum(row["interval_us"] * row["gpu_percent"]
                                       for row in covered) if measured else None,
        "samples": rows,
    }


def soak(uuid, seconds, vector_add, torch):
    """Repeat the actual fixed workload, validating a different seed each time."""
    check_device(uuid, os.getpid())
    torch.cuda.reset_peak_memory_stats()
    started = time.time_ns() // 1000
    origin = previous = time.monotonic_ns() // 1000
    end = origin + seconds * 1_000_000
    runs = 0
    rows = []
    with torch.inference_mode():
        while previous < end:
            deadline = min(end, previous + 1_000_000)
            while time.monotonic_ns() // 1000 < deadline:
                result = vector_add(b"[-7,5]", ELEMENTS, runs)
                expected = ELEMENTS * (ELEMENTS - 3 + runs)
                if result != {"elements": ELEMENTS, "sum": expected, "device": "cuda"}:
                    raise AssertionError("CUDA workload checksum mismatch")
                runs += 1
            torch.cuda.synchronize(0)
            temp, percent = check_device(uuid, os.getpid())
            now = time.monotonic_ns() // 1000
            interval = now - previous
            rows.append({"offset_us": now - origin, "interval_us": interval,
                         "gpu_percent": percent if interval <= MAX_SAMPLE_US else None,
                         "temperature_c": temp, "checks_passed": runs})
            previous = now
            if len(rows) % 30 == 0:
                print(f"CUDA soak elapsed_s={(now-origin)//1_000_000} checks={runs} temp_c={temp}",
                      file=sys.stderr, flush=True)
    return {**summarize("vector-soak", started, rows), "checks": runs, "elements": ELEMENTS,
            "requested_seconds": seconds, "peak_allocated_bytes": torch.cuda.max_memory_allocated()}


def observe_activity(uuid, torch):
    """Observe device-level busy and idle samples in a dedicated diagnostic run."""
    display = subprocess.check_output(
        ["nvidia-smi", "-i", uuid, "--query-gpu=display_active",
         "--format=csv,noheader,nounits"], text=True, timeout=5
    ).strip()
    if display != "Disabled":
        raise RuntimeError("Activity comparison requires a device with its display disabled")
    operands = torch.ones(1 << 20, dtype=torch.int32, device="cuda:0")
    target = torch.empty_like(operands)
    torch.cuda.synchronize(0)
    stop = Event()

    def load():
        while not stop.is_set():
            for _ in range(16):
                torch.add(operands, operands, out=target)
            torch.cuda.synchronize(0)

    def sample(phase):
        # Leave time for the driver's utilization window to reflect this phase.
        time.sleep(1.25)
        started_unix_us = time.time_ns() // 1000
        origin = previous = time.monotonic_ns() // 1000
        rows = []
        for _ in range(6):
            time.sleep(0.25)
            try:
                raw = subprocess.check_output(
                    ["nvidia-smi", "-i", uuid, "--query-gpu=utilization.gpu",
                     "--format=csv,noheader,nounits"],
                    text=True, timeout=1, stderr=subprocess.DEVNULL
                ).strip()
                percent = int(raw)
                if not 0 <= percent <= 100:
                    percent = None
            except (subprocess.SubprocessError, ValueError):
                percent = None
            now = time.monotonic_ns() // 1000
            rows.append({"offset_us": now - origin, "interval_us": now - previous,
                         "gpu_percent": percent})
            previous = now
        return summarize(phase, started_unix_us, rows)

    idle = sample("idle")
    with ThreadPoolExecutor(max_workers=1) as executor:
        work = executor.submit(load)
        try:
            busy = sample("busy")
        finally:
            stop.set()
        work.result(timeout=5)
    if not torch.all(target == 2).item():
        raise RuntimeError("Device activity fixture did not complete")
    if min(idle["covered_us"], busy["covered_us"]) <= 0:
        raise RuntimeError("Device telemetry unavailable during activity comparison")
    idle_pct = idle["estimated_active_pct_us"] / idle["covered_us"]
    busy_pct = busy["estimated_active_pct_us"] / busy["covered_us"]
    if busy_pct < idle_pct + 10:
        raise AssertionError(
            f"Expected more activity under load, observed idle {idle_pct:.1f}%, busy {busy_pct:.1f}%"
        )
    return {"source": "nvidia-smi utilization.gpu", "phases": [idle, busy]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpu", required=True, help="Exact GPU UUID selected by the operator")
    parser.add_argument("--sample-activity", action="store_true",
                        help="Compare real device activity during short idle and busy phases")
    parser.add_argument("--soak-seconds", type=int,
                        help=f"Repeat checked vector work for 1 to {MAX_SOAK_SECONDS} seconds")
    args = parser.parse_args()
    if args.soak_seconds is not None and not 1 <= args.soak_seconds <= MAX_SOAK_SECONDS:
        parser.error(f"--soak-seconds requires 1 to {MAX_SOAK_SECONDS}")
    if not re.fullmatch(r"GPU-[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}", args.gpu):
        parser.error("Use a full GPU UUID from nvidia-smi -L")
    # Resolve exactly one physical device. Never attempt a different GPU or CPU.
    inventory = subprocess.check_output(
        ["nvidia-smi", "-i", args.gpu, "--query-gpu=uuid,name,driver_version",
         "--format=csv,noheader,nounits"], text=True, timeout=10
    ).strip().splitlines()
    if len(inventory) != 1:
        raise RuntimeError("Expected exactly one NVIDIA device")
    uuid, model, driver = [field.strip() for field in inventory[0].split(",")]
    if uuid.casefold() != args.gpu.casefold():
        raise RuntimeError("The driver resolved a different physical GPU")
    if args.soak_seconds or args.sample_activity:
        if query(uuid, "compute-apps=pid") or query(uuid, "gpu=display_active") != "Disabled":
            raise RuntimeError("Choose an idle GPU with its display disabled")
    os.environ["CUDA_VISIBLE_DEVICES"] = uuid
    os.environ["OMP_NUM_THREADS"] = "1"

    import torch

    if not torch.cuda.is_available() or torch.cuda.device_count() != 1:
        raise RuntimeError("Exactly one real CUDA device must be visible")
    properties = torch.cuda.get_device_properties(0)
    driver_uuid = getattr(properties, "uuid", None)
    if driver_uuid is not None:
        observed = str(driver_uuid).removeprefix("GPU-")
        if observed.casefold() != uuid[4:].casefold():
            raise RuntimeError("CUDA device UUID differs from the requested device")

    root = Path(__file__).resolve().parents[1]
    source = root / "workloads/gpu/program.py"
    # Import the reviewed local candidate, never a customer-supplied module.
    sys.path.insert(0, str(source.parent))
    from program import vector_add

    cases = [(3, -1, 1, 0), (-7, 5, 4096, 17), (1, -2, 65536, 2**32 - 1)]
    results = []
    with torch.inference_mode():
        for left, right, elements, seed in cases:
            result = vector_add(json.dumps([left, right]).encode(), elements, seed)
            torch.cuda.synchronize(0)
            expected = elements * (elements - 1 + left + right + seed)
            if result != {"elements": elements, "sum": expected, "device": "cuda"}:
                raise AssertionError(f"Unexpected CUDA result: {result}")
            results.append({"offsets": [left, right], "seed": seed, **result})
        for data in (b"[true,1]", b"[1]", b"[65536,0]"):
            try:
                vector_add(data, 16, 1)
            except ValueError:
                continue
            raise AssertionError("Invalid vector parameters were accepted")
    activity = observe_activity(uuid, torch) if args.sample_activity or args.soak_seconds else None
    if args.soak_seconds:
        activity["phases"].append(soak(uuid, args.soak_seconds, vector_add, torch))
    print(json.dumps({
        "suite": "cuda-workload-hardware-smoke",
        "gpu_uuid": uuid,
        "model": model,
        "driver": driver,
        "torch": torch.__version__,
        "torch_cuda": torch.version.cuda,
        "workload_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
        "cases": results,
        "invalid_cases_rejected": 3,
        "device_activity": activity,
        "qualification": "local device diagnostics",
    }, indent=2))


if __name__ == "__main__":
    main()
