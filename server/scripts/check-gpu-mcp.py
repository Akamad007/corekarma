#!/usr/bin/env python3
"""Exercise the owner-only vector path with a disposable private pool and real MCP."""

import argparse
import json
import os
from pathlib import Path
import runpy
import time
import uuid

# Reuse the transport, idempotent recovery, private journal and peer pickup checks.
helpers = runpy.run_path(str(Path(__file__).with_name("check-cpu-mcp.py")))
require = helpers["require"]
digest = helpers["digest"]
CASES = [(-7, 5, 17), (10, -4, 41), (3, 9, 23)]
COOLDOWN_US = 5_000_000


def example(pool, request_id, index=0, vram_mib=4096):
    first, second, seed = CASES[index]
    text = f"[{first},{second}]\n"
    n = 1_048_576
    task = {
        "input_sha256": digest(text.encode()),
        "parameters": {"kind": "vector-add", "elements": n, "seed": seed},
    }
    job = {
        "version": 1,
        "template": "vector-add",
        "template_version": 1,
        "confidentiality": "recipient-encrypted",
        "tasks": [task],
        "concurrency": 1,
        "timeout_s": 180,
        "retries": 0,
        "max_start_delay_s": 120,
        "gpu_vram_mib": vram_mib,
        "resources": {
            "cpu_millis": 1000,
            "ram_mib": 4096,
            "scratch_mib": 256,
            "gpus": 1,
        },
        "pool": pool,
        "isolation": "runsc-nvidia-v1",
        "max_output_bytes": 2048,
        "quote": {
            "asset": "owner",
            "meter": "cpu+gpu-active-v1",
            "cpu_rate": 0,
            "gpu_rate": 0,
            "budget": 0,
        },
    }
    request = {"request_id": request_id, "timing": {"kind": "immediate"}, "job": job}
    expected = {
        "device": "cuda",
        "elements": n,
        "sum": n * (n - 1 + first + second + seed),
    }
    return {"version": 1, "requests": [request]}, text, expected


def require_review_limits(envelope, image):
    """Check that a staged catalog review can fit the diagnostic job."""
    job = example("demo", str(uuid.UUID(int=1)))[0]["requests"][0]["job"]
    try:
        template = json.loads(envelope["payload"])
        matches = (
            envelope["purpose"] == "catalog"
            and template["image"] == image
            and template["kind"] == job["template"]
            and template["version"] == job["template_version"]
            and template["timeout_s"] >= job["timeout_s"]
            and template["output_bytes"] >= job["max_output_bytes"]
            and all(template["max"][resource] >= amount for resource, amount in job["resources"].items())
        )
    except (KeyError, TypeError, ValueError):
        raise AssertionError("Invalid staged GPU catalog review") from None
    require(matches, "GPU catalog review does not cover the diagnostic image, version or limits")


def verify_meter(gpu, device):
    require(
        gpu["uuid"] == device and 1 <= len(gpu["intervals"]) <= 240,
        "Wrong GPU or sample count",
    )
    allocated = covered = activity = 0
    for interval in gpu["intervals"]:
        us, pct = interval["us"], interval["pct"]
        require(type(us) is int and us > 0, "Invalid sample duration")
        allocated += us
        if pct is not None:
            require(
                type(pct) is int and 0 <= pct <= 100 and us <= 2_000_000,
                "Invalid GPU reading",
            )
            covered += us
            activity += us * pct
    require(
        allocated <= 180_000_000
        and gpu["allocated_us"] == allocated
        and gpu["covered_us"] == covered
        and gpu["active_pct_us"] == activity,
        "GPU samples disagree with receipt",
    )
    return {
        "allocated_us": allocated,
        "covered_us": covered,
        "unknown_us": allocated - covered,
        "estimated_active_pct_us": activity if covered else None,
    }


def verify_trace(trace, task, job_id, job, device):
    summary = trace["summary"]
    (dispatch,) = [
        r["evidence"]["authorization"]
        for r in trace["evidence"]
        if r["kind"] == "dispatch"
    ]
    (execution,) = [
        r["evidence"] for r in trace["evidence"] if r["kind"] == "execution"
    ]
    m = json.loads(dispatch["payload"])
    record = json.loads(execution["payload"])
    require(
        execution["purpose"] == "supervisor-execution-v1"
        and dispatch["purpose"] == "dispatch"
        and record["manifest_sha256"] == digest(dispatch["payload"].encode())
        and helpers["same_json"](record["finish"], task["receipt"]),
        "Receipt binding failed",
    )
    require(
        m["job"] == summary["job"] == job_id
        and m["task"] == task["task"]
        and m["attempt"]
        == summary["attempt"]
        == task["attempt"]
        == task["receipt"]["attempt"]
        and m["fence"] == task["receipt"]["fence"]
        and m["node"] == summary["node"]
        and task["receipt"]["output_sha256"] == task["output_sha256"]
        and m["tenant"] == summary["provider_account"]
        and m["gpu_uuids"] == [device]
        and m["template"]["kind"] == job["template"]
        and m["template"]["version"] == 1
        and m["shard"] == job["tasks"][0]
        and summary["status"] == "accepted",
        "Unexpected GPU assignment or acceptance",
    )
    for key in (
        "resources",
        "gpu_vram_mib",
        "pool",
        "isolation",
        "timeout_s",
        "max_output_bytes",
        "quote",
    ):
        require(
            helpers["same_json"](m[key], job[key]), "Unexpected assignment field " + key
        )
    require(
        summary["tariff"] == job["quote"]
        and all(
            summary[k] is None for k in ("hold", "asset", "charge", "charge_base_units")
        ),
        "Unexpected owner charge",
    )
    require(
        summary["cpu_usage_us"] == task["receipt"]["cpu_us"] > 0, "Missing CPU usage"
    )
    return verify_meter(task["receipt"]["gpu"], device)


def parallel_receipt(rows, devices):
    """Compare allocations on one provider clock, never infer kernel overlap."""
    require(len(rows) == len(devices) == 2, "Expected two device receipts")
    first, second = rows
    require(first["node_sha256"] == second["node_sha256"], "Different provider nodes")
    for key in ("attempt", "job"):
        require(first[key] != second[key], "Duplicate execution or job")
    require(
        {row["gpu_sha256"] for row in rows}
        == {digest(device.encode()) for device in devices},
        "The approved pair did not both execute",
    )
    starts = [row["started_ms"] * 1000 for row in rows]
    ends = [
        start + row["allocated_us"] for start, row in zip(starts, rows, strict=True)
    ]
    # The signed start is rounded to milliseconds, durations to microseconds.
    overlap = min(ends) - max(starts) - 1000
    require(
        overlap > 0, "Both results collected, but overlapping allocations unverified"
    )
    return {"jobs": rows, "reported_overlap_min_us": overlap, "charge": 0}


def serial_receipt(rows, device):
    require(
        all(row["gpu_sha256"] == digest(device.encode()) for row in rows)
        and len({row["node_sha256"] for row in rows}) == 1,
        "Expected every allocation on one selected card",
    )
    for key in ("attempt", "job"):
        require(len({row[key] for row in rows}) == len(rows), "Duplicate execution or job")
    by_start = sorted(rows, key=lambda row: row["started_ms"])
    # Reserve one millisecond for the precision of the signed start times.
    gaps = [
        (right["started_ms"] - left["started_ms"]) * 1000 - left["allocated_us"] - 1000
        for left, right in zip(by_start, by_start[1:])
    ]
    require(gaps and min(gaps) >= COOLDOWN_US, "Five-second gap not verified")
    return {"jobs": rows, "reported_cooldown_min_us": min(gaps), "charge": 0}


def peer_evidence_recorded(trace):
    confirmed = [transfer for transfer in trace["transfers"] if transfer["confirmation"]]
    return {transfer["kind"] for transfer in confirmed} == {"input", "encrypted_result"} and all(
        transfer["source_admission"] and transfer["source_report"] for transfer in confirmed
    )


def collect(mcp, job_id, request, expected, devices, deadline):
    output = None
    last = None
    while time.monotonic() < deadline:
        status = mcp.call("pool_job_status", {"job": job_id})
        task = helpers["checked_task"](status, job_id, request)
        state = task["state"]
        require(
            state in ("queued", "leased", "awaiting_delivery", "accepted"),
            "GPU job failed. Inspect job history.",
        )
        if last != state:
            print(state, flush=True)
            last = state
        if output is None and state in ("awaiting_delivery", "accepted"):
            output = helpers["verify_output"](
                mcp,
                task,
                expected,
                include_inline=False,
                saved_job=job_id if state == "accepted" else None,
            )
        if state == "accepted":
            trace = mcp.call("pool_job_trace", {"attempt": task["attempt"]})
            # Input and result senders can report their proof after acceptance.
            if not peer_evidence_recorded(trace):
                time.sleep(3)
                continue
            gpu = task["receipt"]["gpu"]
            device = gpu["uuid"]
            require(device in devices, "Unexpected GPU assignment")
            measured = verify_trace(trace, task, job_id, request["job"], device)
            require(
                output["attempt"] == task["attempt"], "Attempt changed during pickup"
            )
            require(
                type(gpu["started_ms"]) is int and gpu["started_ms"] > 0,
                "Invalid allocation start",
            )
            return {
                "job": job_id,
                **output,
                **measured,
                "charge": 0,
                "started_ms": gpu["started_ms"],
                "gpu_sha256": digest(device.encode()),
                "node_sha256": digest(trace["summary"]["node"].encode()),
            }
        time.sleep(3)
    if last == "accepted":
        raise TimeoutError("Peer evidence is still pending. Use --resume with the same receipt path.")
    raise TimeoutError("Inspect job history. Use --resume with the same receipt path.")


def run(args):
    require(
        os.environ.get("COMPUTE_POOL_DISPOSABLE") == "yes",
        "Use a disposable private pool",
    )
    require(
        os.environ.get("POOL_NETWORK_SCOPE") == "private-lan"
        and os.environ.get("POOL_PUBLIC_PEERS") == "deny",
        "Require private LAN scope",
    )
    require(1 <= args.vram_mib <= 1024 * 1024, "Set a valid VRAM requirement in MiB")
    devices = [args.gpu]
    if args.second_gpu:
        require(args.second_gpu != args.gpu, "Select distinct devices")
        devices.append(args.second_gpu)
    count = args.jobs or len(devices)
    for device in devices:
        key = uuid.UUID(device.removeprefix("GPU-"))
        require(key.int and device == f"GPU-{key}", "Choose a physical GPU")
    require(not args.receipt.exists(), "Use a fresh receipt path")
    journal = args.receipt.with_name(args.receipt.name + ".requests.json")
    require(
        not journal.is_symlink() and journal.exists() == args.resume,
        "Check journal or use --resume",
    )
    previous = json.loads(journal.read_bytes()) if args.resume else None
    request_ids = (
        previous["request_ids"] if previous else [str(uuid.uuid4()) for _ in range(count)]
    )
    require(
        len(request_ids) == len(set(request_ids)) == count, "Wrong journal size"
    )
    batch = {"version": 1, "requests": []}
    inputs, expected = [], []
    for index, rid in enumerate(request_ids):
        single, text, result = example(args.pool, rid, index, args.vram_mib)
        batch["requests"].extend(single["requests"])
        inputs.append(text)
        expected.append(result)
    record = {
        **helpers["batch_record"](batch),
        "gpu_sha256": digest(",".join(devices).encode()),
    }
    command = [args.cli, "mcp"]
    with helpers["session"](command) as mcp:
        if args.resume:
            require(record == previous, "Changed request or device")
            ids = helpers["recover_ids"](mcp, batch)
        else:
            for text in inputs:
                registered = mcp.call("pool_register_text", {"text": text})
                require(registered["sha256"] == digest(text.encode()), "Input mismatch")
            helpers["save_record"](journal, record)
            ids = helpers["batch_ids"](
                mcp.call("pool_submit_batch", {"batch": batch, "confirm": True}),
                count,
            )
    with helpers["session"](command) as mcp:
        require(helpers["recover_ids"](mcp, batch) == ids, "Request recovery mismatch")
        require(len(set(ids)) == count, "Duplicate job IDs")
        deadline = time.monotonic() + 420
        rows = [
            collect(mcp, job_id, request, result, devices, deadline)
            for job_id, request, result in zip(
                ids, batch["requests"], expected, strict=True
            )
        ]
        if count == 1:
            receipt = rows[0]
        elif args.second_gpu:
            receipt = parallel_receipt(rows, devices)
        else:
            receipt = serial_receipt(rows, devices[0])
        helpers["save_record"](args.receipt, receipt)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", default="compute-cli")
    parser.add_argument("--pool", required=True)
    parser.add_argument("--gpu", required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--second-gpu",
        help="Require overlapping allocations on two distinct devices of the same node",
    )
    mode.add_argument("--jobs", type=int, choices=range(1, len(CASES) + 1),
                      help="Submit independent jobs to one GPU and verify its cooldown")
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--vram-mib", type=int, default=4096)
    run(parser.parse_args())
