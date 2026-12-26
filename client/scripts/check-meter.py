#!/usr/bin/env python3
"""Measure a real sandbox's whole cgroup including its runtime overhead."""
import json
import os
import pathlib
import re
import subprocess
import sys
import time
import uuid

if os.geteuid() != 0 or os.environ.get("COMPUTE_POOL_DISPOSABLE") != "yes":
    raise SystemExit("Run this test as root inside a disposable Linux VM.")
if len(sys.argv) != 2 or not re.fullmatch(r".+@sha256:[0-9a-f]{64}", sys.argv[1]):
    raise SystemExit("Pass the digest-pinned CPU meter probe image.")
image = sys.argv[1]
guard = pathlib.Path(__file__).resolve().with_name("qualification-engine.sh")
engine = subprocess.check_output([
    "sh", "-ec", '. "$0"; require_probe_image "$1" cpu-meter-probe; printf %s "$pool_engine"',
    guard, image,
], text=True)
os.environ.pop("DOCKER_CONTEXT", None)
os.environ["DOCKER_HOST"] = engine
cpus = min(4, len(os.sched_getaffinity(0)))
if cpus < 2:
    raise SystemExit("The aggregate CPU meter test needs at least two available vCPUs.")
rows = []
for mode in ("idle", "busy"):
    group = pathlib.Path("/sys/fs/cgroup") / ("cp-meter-" + str(uuid.uuid4()))
    group.mkdir()
    try:
        (group / "cgroup.subtree_control").write_text("+cpu +memory +pids")
        def usage():
            return int(dict(line.split() for line in (group / "cpu.stat").read_text().splitlines())["usage_usec"])
        before = usage()
        start = time.monotonic_ns()
        subprocess.run([
            "docker", "--host", engine, "run", "--pull", "never", "--rm",
            "--runtime", "compute-pool-cpu", "--network", "none",
            "--ipc", "none", "--user", "65532:65532", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--security-opt", "apparmor=docker-default",
            "--read-only", "--cpus", str(cpus), "--memory", "256m", "--memory-swap", "256m",
            "--pids-limit", "128", "--cgroup-parent", "/" + group.name, image, mode,
        ], check=True)
        rows.append({"mode":mode,"wall_us":(time.monotonic_ns()-start)//1000,"cpu_us":usage()-before})
    finally:
        group.rmdir()
print(json.dumps(rows))
idle, busy = rows
if busy["cpu_us"] <= busy["wall_us"] or busy["cpu_us"] <= 2 * idle["cpu_us"]:
    raise SystemExit("Expected aggregate busy CPU time to exceed wall time and twice idle CPU time.")
