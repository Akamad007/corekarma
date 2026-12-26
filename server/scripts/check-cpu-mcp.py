#!/usr/bin/env python3
"""Submit CPU jobs and retrieve their outputs through the real stdio MCP API.

Use a disposable Linux pool with the approved line-stats template and a ready
runsc CPU provider. For a paired desktop, set POOL_URL, POOL_CA and the owner-only
POOL_TOKEN_FILE for the submitting account. Select its COMPOSE_PROJECT_NAME.
Pass --desktop-launcher, a second consumer_read credential for that same account
with --monitor-token-file, and a fresh --receipt path. Use --jobs 1 for a single
pickup or keep the ten-job default to exercise the batch path.
"""
import argparse
import base64
from collections import Counter
from contextlib import contextmanager
from datetime import datetime, timedelta
import hashlib
import json
import os
import re
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
import time
import uuid

MAX_REPLY_BYTES = 4 * 1024 * 1024
REPLY_TIMEOUT = 90


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read_replies(fd, output, stopped):
    """Windows selectors handle sockets only. Bound read-ahead on every OS."""
    while not stopped.is_set():
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            chunk = b""
        while not stopped.is_set():
            try:
                output.put(chunk, timeout=0.2)
                break
            except queue.Full:
                continue
        if not chunk:
            return


class Mcp:
    def __init__(self, process, output):
        self.process = process
        self.output = output
        self.next_id = 0
        self.buffer = bytearray()
        version = self.request(
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "compute-pool-cpu-test", "version": "1"},
            },
        )
        require(version["protocolVersion"] == "2025-11-25", "MCP version mismatch")
        self.send({"method": "notifications/initialized"})

    def send(self, message):
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}).encode() + b"\n")
        self.process.stdin.flush()

    def request(self, method, params=None, expected_error=None):
        self.next_id += 1
        message = {"id": self.next_id, "method": method}
        if params is not None:
            message["params"] = params
        self.send(message)
        deadline = time.monotonic() + REPLY_TIMEOUT
        offset = 0
        while self.buffer.find(b"\n", offset) < 0:
            remaining = deadline - time.monotonic()
            require(remaining > 0, f"{method} timed out")
            try:
                chunk = self.output.get(timeout=remaining)
            except queue.Empty:
                raise AssertionError(f"{method} timed out") from None
            require(chunk, f"MCP exited while handling {method}")
            offset = len(self.buffer)
            self.buffer.extend(chunk)
            require(len(self.buffer) <= MAX_REPLY_BYTES, "Oversized MCP response")
        line, _, self.buffer = self.buffer.partition(b"\n")
        reply = json.loads(line)
        require(isinstance(reply, dict) and reply.get("jsonrpc") == "2.0"
                and type(reply.get("id")) is int and reply["id"] == self.next_id,
                f"Unexpected reply id or version for {method}")
        if expected_error is not None:
            require(reply.get("error", {}).get("code") == expected_error,
                    f"Expected JSON-RPC error {expected_error} for {method}")
            return None
        require("result" in reply, f"MCP rejected {method}: {reply.get('error', {}).get('code')}")
        return reply["result"]

    def call(self, name, arguments=None, denied=False):
        result = self.request("tools/call", {"name": name, "arguments": arguments or {}})
        require(bool(result.get("isError")) == denied, f"Unexpected outcome for {name}")
        return None if denied else json.loads(result["content"][0]["text"])


@contextmanager
def session(command, *, env=None):
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env) as p:
        output = queue.Queue(maxsize=2)
        stopped = threading.Event()
        reader = threading.Thread(target=read_replies, args=(p.stdout.fileno(), output, stopped), daemon=True)
        reader.start()
        try:
            yield Mcp(p, output)
        except BaseException:
            if p.poll() is None:
                p.kill()
            raise
        finally:
            stopped.set()
            try:
                p.stdin.close()
            except BrokenPipeError:
                pass
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
            reader.join(timeout=1)


def batch_ids(batch, expected_count):
    records = batch["records"]
    require(batch["total"] == len(records) == expected_count, "Expected one receipt per request")
    require(batch["accepted"] == expected_count and all(row["status"] == "accepted" for row in records),
            "Batch admission failed. Check the test pool and spending limits.")
    return [row["result"]["job"] for row in records]


def verify_output(mcp, task, expected, *, include_inline, saved_job=None):
    attempt = task["attempt"]
    if saved_job is not None:
        output = mcp.call("pool_get_saved_output", {"job": saved_job, "task_number": 1})
        require(output["delivery_confirmed"] is True, "No confirmed local output for this job")
        include_inline = False
    else:
        data = {"attempt": attempt, "sha256": task["output_sha256"]}
        if include_inline:
            data["include_content"] = True
        output = mcp.call("pool_get_output", {"confirm": True, "data": data})
        require(output["delivery"]["accepted"] is True, "Coordinator did not accept verified delivery")
    require(output["attempt"] == attempt, "Output belongs to a different attempt")
    require(output["ciphertext_sha256"] == task["output_sha256"], "Ciphertext identity changed")
    chunk = mcp.call("pool_read_output_chunk", {"download": output["download"], "index": 0})
    require(chunk["output"]["encoding"] == "base64", "Unexpected chunk encoding")
    clear = base64.b64decode(chunk["output"]["data"], validate=True)
    if include_inline:
        inline = output["output"]
        require(inline["encoding"] == "utf8" and inline["data"].encode() == clear,
                "Explicit inline result differs from the verified chunk")
    else:
        require("output" not in output, "MCP included result contents without an explicit opt-in")
    require(chunk["index"] == 0 and chunk["offset"] == 0 and chunk["next_chunk"] is None,
            "Invalid chunk pagination for small fixture")
    require(chunk["bytes"] == output["bytes"] == len(clear), "Incorrect output length")
    require(chunk["sha256"] == output["plaintext_sha256"] == digest(clear),
            "Result digest differs from downloaded bytes")
    value = json.loads(clear)
    require(all(value[key] == count for key, count in expected.items()), "Wrong CPU output")
    return {"attempt": attempt, "sha256": digest(clear), "cpu_us": task["receipt"]["cpu_us"]}


def same_json(left, right):
    # Python equality alone treats true as 1 and false as 0.
    return json.dumps(left, sort_keys=True) == json.dumps(right, sort_keys=True)


def execution_elapsed_us(summary):
    """Coordinator start to result availability, independent of the CPU meter."""
    start = datetime.fromisoformat(summary["started"])
    ready = datetime.fromisoformat(summary["result_available_at"])
    require(start.tzinfo and ready.tzinfo and start <= ready, "Invalid execution timestamps")
    return (ready - start) // timedelta(microseconds=1)


def verify_cpu_dispatch(manifest, definition):
    """Check the actual assignment against this job's request, including its unique input."""
    expected = {key: definition[key] for key in (
        "resources", "pool", "isolation", "timeout_s", "max_output_bytes"
    )}
    expected.update(shard=definition["tasks"][0], gpu_uuids=[])
    for field, value in expected.items():
        require(same_json(manifest.get(field), value),
                f"Dispatch {field} differs from submitted CPU job")
    require(manifest["template"]["kind"] == definition["template"]
            and same_json(manifest["template"]["version"], definition["template_version"]),
            "Dispatched workload differs from submitted CPU job")
    require(manifest["output"] == f"attempts/{manifest['tenant']}/{manifest['attempt']}/result",
            "Unexpected attempt output destination")


def verify_settlement(trace, job, output, definition):
    """Reconcile one accepted attempt with the coordinator's durable trace values."""
    summary = trace["summary"]
    rows = trace["evidence"]
    kinds = Counter(row["kind"] for row in rows)
    cpu_us = output["cpu_us"]
    require(summary["status"] == "accepted" and summary["job"] == job
            and summary["attempt"] == output["attempt"], "Wrong accepted attempt in settlement trace")
    require(type(cpu_us) is int and cpu_us > 0 and same_json(summary["cpu_usage_us"], cpu_us)
            and kinds["execution"] == 1 and kinds["dispatch"] == 1, "Missing CPU usage or attempt evidence")
    dispatch = next(row["evidence"]["authorization"] for row in rows if row["kind"] == "dispatch")
    manifest = json.loads(dispatch["payload"])
    require(dispatch["purpose"] == "dispatch" and manifest["job"] == job
            and manifest["attempt"] == output["attempt"] and manifest["node"] == summary["node"]
            and manifest["task"] == summary["task"],
            "Dispatch and trace identify different executions")
    verify_cpu_dispatch(manifest, definition)
    require(same_json(summary["resources"], manifest["resources"]), "Trace allocation differs from dispatch")
    tariff = summary["tariff"]
    require(same_json(manifest["quote"], tariff) and same_json(tariff, definition["quote"]),
            "Frozen tariff differs from submission")
    asset, rate = tariff["asset"], tariff["cpu_rate"]
    consumer, provider = manifest["tenant"], summary["provider_account"]
    if asset == "owner":
        require(consumer == provider and rate == 0 and tariff["gpu_rate"] == 0,
                "Owner-funded job requires self-owned execution and zero rates")
        require(all(summary[k] is None for k in ("hold", "asset", "charge", "charge_base_units"))
                and kinds["cpu-settlement"] == 0, "Owner-funded attempt has a hold or settlement")
        charge = 0
    else:
        require(asset == "contribution" and tariff["meter"] == "cpu-v2" and consumer != provider,
                "Expected metered contribution-credit settlement between distinct accounts")
        require(summary["asset"] == asset and summary["hold"] == "settled"
                and kinds["cpu-settlement"] == 1, "Missing matching settled contribution hold")
        envelope = next(row["evidence"] for row in rows if row["kind"] == "cpu-settlement")
        receipt = json.loads(envelope["payload"])
        charge = receipt["charge"]
        require(envelope["purpose"] == "cpu-settlement-v2"
                and receipt["manifest_sha256"] == digest(dispatch["payload"].encode())
                and receipt["provider"] == provider and same_json(receipt["cpu_us"], cpu_us),
                "Settlement evidence differs from dispatch, payee or measured usage")
        require(type(charge) is int and 0 <= charge <= tariff["budget"]
                and type(summary["charge"]) is int and summary["charge"] == charge
                and summary["charge_base_units"] == str(charge), "Recorded hold charge differs from settlement")
        carry_in, carry_out = receipt["carry_in"], receipt["carry_out"]
        require(all(type(c) is int and 0 <= c < 1_000_000 for c in (carry_in, carry_out))
                and (charge, carry_out) == divmod(cpu_us * rate + carry_in, 1_000_000),
                "Incorrect measured CPU charge or rounding carry")
    return {"asset": asset, "meter": tariff["meter"], "cpu_rate": rate, "cpu_us": cpu_us,
            "cpu_millis": manifest["resources"]["cpu_millis"], "elapsed_us": execution_elapsed_us(summary),
            "consumer": consumer, "provider": provider, "hold": summary["hold"],
            "charge_base_units": charge}


def save_record(path, record):
    """Publish a complete owner-private file without replacing an earlier run."""
    with tempfile.TemporaryDirectory(dir=path.parent) as staging:
        source = Path(staging) / "record"
        with source.open("x", encoding="utf-8") as stream:
            source.chmod(0o600)
            json.dump(record, stream, indent=2)
            stream.write("\n")
            stream.flush()
            os.fsync(stream.fileno())
        os.link(source, path)
    if os.name == "posix":
        directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)


def fixture(definition, request_ids, start_deadline):
    requests, expected, inputs = [], [], []
    for count, request_id in enumerate(request_ids, 1):
        data = "alpha beta\n" + " ".join(["gamma"] * count) + "\n"
        sha = digest(data.encode())
        inputs.append((data, sha))
        expected.append({"lines": 2, "words": count + 2, "bytes": len(data)})
        job = {
            **definition,
            "max_start_delay_s": start_deadline,
            "tasks": [{"input_sha256": sha, "parameters": {"kind": "line-stats"}}],
        }
        requests.append({"request_id": request_id, "timing": {"kind": "immediate"}, "job": job})
    return {"version": 1, "requests": requests}, expected, inputs


def batch_record(batch):
    return {"version": 1, "request_ids": [r["request_id"] for r in batch["requests"]],
            "batch_sha256": digest(json.dumps(batch, sort_keys=True, separators=(",", ":")).encode())}


def recover_ids(mcp, batch):
    # A crash during submission might leave some requests unconfirmed. Never
    # authorize additional work, even if the user changed accounts or pools.
    ids = []
    for index, request in enumerate(batch["requests"], 1):
        status = mcp.call("pool_submission_status", {"request_id": request["request_id"]})
        require(status["state"] == "accepted" and status.get("job"),
                f"Request {index} has no accepted job. Inspect the original batch before retrying.")
        ids.append(status["job"])
    return ids


def checked_task(status, job_id, request):
    job = request["job"]
    definition = {"execution_assurance": "verified-result", "confidentiality": "recipient-encrypted",
                  **{key: value for key, value in job.items() if key != "tasks"}}
    require(status["job"] == job_id and status["detail"]["definition"] == definition
            and status["detail"]["task_count"] == len(status["tasks"]) == 1
            and status["tasks"][0]["input"] == job["tasks"][0],
            "The accepted job differs from the reviewed fixture. Pickup stopped.")
    return status["tasks"][0]


def replay_batch(mcp, batch, ids):
    # Idempotency is scoped to an account. The new process might have
    # connected with different credentials since the first submission.
    require(recover_ids(mcp, batch) == ids, "The reconnected session cannot confirm the original jobs. Replay stopped.")
    replay = mcp.call("pool_submit_batch", {"batch": batch, "confirm": True})
    require(batch_ids(replay, len(ids)) == ids, "Reconnecting and replaying created different job IDs")


def batch_progress(mcp, batch, ids, outputs):
    # One request in the common case. Resolve older submissions directly
    # rather than walking an unbounded history on every poll.
    recent = {row["job"]: row["task_states"] for row in mcp.call("pool_list_jobs")}
    for index, job_id in enumerate(ids):
        states = recent.get(job_id)
        task = None
        if states is None or (job_id not in outputs and (states.get("awaiting_delivery") or states.get("accepted"))):
            status = mcp.call("pool_job_status", {"job": job_id})
            task = checked_task(status, job_id, batch["requests"][index])
            states = {task["state"]: 1}
        yield index, job_id, states, task


def check(command, monitor_command, definition, timeout, job_count, *, journal, resume,
          monitor_env=None, other_env=None, other_command=None):
    require(os.environ.get("COMPUTE_POOL_DISPOSABLE") == "yes", "Use a disposable test pool")
    require(definition["template"] == "line-stats" and definition["isolation"] == "runsc-cpu-v1"
            and definition["resources"]["gpus"] == 0, "Expected the CPU-only line-stats fixture")
    require(definition["quote"]["asset"] in ("contribution", "owner"), "Use private test credits or owner mode")
    start_deadline = max(definition["max_start_delay_s"], min(540, timeout))
    if resume:
        saved = json.loads(journal.read_text(encoding="utf-8"))
        request_ids = saved["request_ids"]
        require(isinstance(request_ids, list) and len(request_ids) == job_count
                and all(isinstance(i, str) and str(uuid.UUID(i)) == i for i in request_ids)
                and len(set(request_ids)) == job_count, "Invalid or mismatched request IDs")
    else:
        request_ids = [str(uuid.uuid4()) for _ in range(job_count)]
    batch, expected, inputs = fixture(definition, request_ids, start_deadline)
    if resume:
        require(saved == batch_record(batch), "Use the original job definition, count and timeout")

    with session(monitor_command, env=monitor_env) as mcp:
        tools = {tool["name"] for tool in mcp.request("tools/list")["tools"]}
        require("pool_list_jobs" in tools and "pool_job_trace" in tools, "Read tools missing")
        require(not tools.intersection({"pool_submit_batch", "pool_get_output", "pool_register_text"}),
                "Read-only session advertises a write tool")
        mcp.call("pool_list_jobs")
        mcp.request("tools/call", {
            "name": "pool_register_text", "arguments": {"text": "read-only fixture"},
        }, expected_error=-32602)

        if resume:
            ids = recover_ids(mcp, batch)

    if not resume:
        with session(command) as mcp:
            for data, sha in inputs:
                registered = mcp.call("pool_register_text", {"text": data})
                require(registered["sha256"] == sha, "Input registration returned the wrong digest")
            mcp.call("pool_submit_batch", {"batch": batch, "confirm": False}, denied=True)
            save_record(journal, batch_record(batch))
            print("Request IDs saved. After interruption, repeat this command with --resume.", flush=True)
            ids = batch_ids(mcp.call("pool_submit_batch", {"batch": batch, "confirm": True}), job_count)
            print(f"Submitted {len(ids)} CPU job(s) through MCP.", flush=True)
    require(len(set(ids)) == job_count, "Distinct submissions must have distinct IDs")

    if not resume:
        with session(monitor_command, env=monitor_env) as monitor:
            require(recover_ids(monitor, batch) == ids, "Monitoring credential cannot confirm the submitted jobs")
    if other_env is not None or other_command is not None:
        with session(other_command or command, env=other_env) as other:
            require(not other.call("pool_list_jobs"), "Fresh account saw another account's jobs")
            other.call("pool_job_status", {"job": ids[0]}, denied=True)
            other.call("pool_cancel_job", {"confirm": True, "data": {"job": ids[0]}}, denied=True)
        print("Second account could neither read nor cancel the submitted job.", flush=True)

    # A new host process must be able to replay, inspect and collect the same jobs.
    outputs, progress = {}, []
    deadline = time.monotonic() + timeout
    with session(command) as mcp:
        if not resume:
            replay_batch(mcp, batch, ids)
        while time.monotonic() < deadline:
            counts = Counter()
            for index, job_id, states, task in batch_progress(mcp, batch, ids, outputs):
                counts.update(states)
                if job_id not in outputs and task and task["state"] in ("awaiting_delivery", "accepted"):
                    saved_job = job_id if task["state"] == "accepted" else None
                    outputs[job_id] = verify_output(mcp, task, expected[index], include_inline=index == 0,
                                                    saved_job=saved_job)
            if not progress or progress[-1] != counts:
                progress.append(dict(counts))
                print(json.dumps({"progress": counts}), flush=True)
            require(set(counts) <= {"queued", "leased", "awaiting_delivery", "accepted"},
                    f"Unexpected CPU task state: {counts}")
            if counts["accepted"] == job_count:
                break
            time.sleep(3)
        require(len(outputs) == job_count and progress and progress[-1].get("accepted") == job_count,
                f"CPU batch did not complete before the deadline: {progress[-1:]}")

        if other_env is not None or other_command is not None:
            with session(other_command or command, env=other_env) as other:
                other.call("pool_job_trace", {"attempt": outputs[ids[0]]["attempt"]}, denied=True)
                other.call("pool_get_saved_output", {"job": ids[0], "task_number": 1}, denied=True)
            print("Second account could neither read evidence nor open the accepted output.", flush=True)
        for job, request in zip(ids, batch["requests"], strict=True):
            output = outputs[job]
            trace = mcp.call("pool_job_trace", {"attempt": output["attempt"]})
            output["settlement"] = verify_settlement(trace, job, output, request["job"])
        require(len({out["attempt"] for out in outputs.values()}) == job_count, "Attempt IDs reused")
        return {
            "suite": "cpu-mcp-live",
            "admitted": len(ids),
            "replay_preserved_job_ids": None if resume else True,
            "recovered_by_request_id": resume,
            "verified_outputs": len(outputs),
            "read_only_write_denied": True,
            "max_start_delay_s": start_deadline,
            "progress": progress,
            "settlement_scope": "accepted attempts of the submitted CPU jobs",
            "funding_asset": definition["quote"]["asset"],
            "total_cpu_us": sum(out["settlement"]["cpu_us"] for out in outputs.values()),
            "total_charge_base_units": sum(out["settlement"]["charge_base_units"] for out in outputs.values()),
            "outputs": outputs,
        }


def container_command(name, engine):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}", name):
        raise ValueError("Use a local Docker container name or ID")
    return ["docker", "--host", engine, "exec", "-i", name, "compute-cli", "mcp"]


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    runner = parser.add_mutually_exclusive_group()
    runner.add_argument("--cli", default="compute-cli")
    runner.add_argument("--container", help="Run MCP inside a disposable consumer container")
    runner.add_argument("--desktop-launcher", type=Path, help="Path to the paired Docker client's desktop-mcp.py")
    parser.add_argument("--monitor-token-file", type=Path, help="Paired account's consumer_read token for Docker desktop checks")
    parser.add_argument("--other-project", help="Second separately paired Docker desktop Compose project for tenant isolation checks")
    parser.add_argument("--jobs", type=int, choices=range(1, 11), default=10, help="Number of CPU jobs (default 10)")
    parser.add_argument("--other-container", help="Disposable container configured for a separate account")
    parser.add_argument("--job", type=Path, default=Path("job.json"))
    parser.add_argument("--timeout", type=int, default=630)
    parser.add_argument("--other-token-file", type=Path,
                        help="Scoped consumer token for a fresh second account in the disposable pool")
    parser.add_argument("--receipt", type=Path, required=True)
    parser.add_argument("--resume", action="store_true", help="recover accepted requests without submitting again")
    parser.add_argument("--owner-only", action="store_true", help="require owner funding and a zero spending cap")
    args = parser.parse_args()
    if args.timeout <= 0 or args.receipt.exists():
        parser.error("Use a positive timeout and a new receipt path")
    journal = args.receipt.with_name(args.receipt.name + ".requests.json")
    if journal.is_symlink() or journal.exists() != args.resume:
        parser.error("Use --resume with the original receipt path only when its .requests.json file exists")
    command, other_command = [args.cli, "mcp"], None
    if args.other_container and not args.container:
        parser.error("--other-container requires --container")
    if args.container:
        if os.environ.get("COMPUTE_POOL_DISPOSABLE") != "yes":
            parser.error("Use a disposable pool")
        if args.other_token_file or args.other_container == args.container:
            parser.error("Use a distinct --other-container for the second account")
        engine = os.environ.get("DOCKER_HOST") or "unix:///var/run/docker.sock"
        if not re.fullmatch(r"unix:///(?!/)[^\x00-\x1f]+", engine):
            parser.error("Container checks require a local Unix Docker socket")
        try:
            command = container_command(args.container, engine)
            if args.other_container:
                other_command = container_command(args.other_container, engine)
        except ValueError as error:
            parser.error(str(error))
    monitor_env = other_env = None
    if args.desktop_launcher:
        write_token = os.environ.get("POOL_TOKEN_FILE")
        if not write_token or not args.monitor_token_file:
            parser.error("The paired desktop requires POOL_TOKEN_FILE (consumer) and --monitor-token-file (consumer_read)")
        # Never stat or resolve credentials here. In particular, a Windows
        # junction or UNC path must reach the bridge's local-only check intact.
        paths = [Path(write_token), args.monitor_token_file]
        if args.other_token_file:
            paths.append(args.other_token_file)
        if len(set(paths)) != len(paths) or not all(p.is_absolute() and ".." not in p.parts for p in paths):
            parser.error("Use distinct absolute paths to desktop credentials")
        if bool(args.other_project) != bool(args.other_token_file):
            parser.error("Pair --other-token-file with --other-project for the second desktop account")
        if args.other_project and args.other_project == os.environ.get("COMPOSE_PROJECT_NAME"):
            parser.error("Use a separately paired second desktop project")
        monitor_command = [sys.executable, str(args.desktop_launcher.resolve())]
        command = [*monitor_command, "--jobs"]
        monitor_env = {**os.environ, "POOL_TOKEN_FILE": str(args.monitor_token_file)}
        if args.other_project:
            other_env = {**os.environ, "COMPOSE_PROJECT_NAME": args.other_project,
                         "POOL_TOKEN_FILE": str(args.other_token_file)}
        transport = "paired-docker-desktop"
    else:
        if args.monitor_token_file or args.other_project:
            parser.error("--monitor-token-file and --other-project require --desktop-launcher")
        monitor_command = [*command, "--read-only"]
        if args.other_token_file:
            other_env = {**os.environ, "POOL_TOKEN_FILE": str(args.other_token_file.resolve()),
                         "POOL_PEER_DIR": str(args.receipt.resolve().with_suffix(".other-peer"))}
        transport = "container-cli" if args.container else "native-cli"
    definition = json.loads(args.job.read_text(encoding="utf-8"))
    if args.owner_only:
        quote = definition["quote"]
        if quote["asset"] != "owner" or any(quote[k] != 0 for k in ("cpu_rate", "gpu_rate", "budget")):
            parser.error("--owner-only requires owner funding, zero rates and a zero budget")
    report = check(command, monitor_command, definition, args.timeout, args.jobs,
                   journal=journal, resume=args.resume,
                   monitor_env=monitor_env, other_env=other_env, other_command=other_command)
    report["transport"] = transport
    save_record(args.receipt, report)
    print(f"PASS: {report['admitted']} CPU job(s), {report['verified_outputs']} verified output(s). Receipt: {args.receipt}")


if __name__ == "__main__":
    main()
