"""Exercise an installed desktop's MCP launcher and real pool credentials."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import uuid

from command_guide import documented_tools

PROTOCOL = "2025-11-25"
SOURCE = "Compute Pool desktop MCP test\n"
DIGEST = hashlib.sha256(SOURCE.encode()).hexdigest()
OWNER_QUOTE = {"asset": "owner", "meter": "cpu-v1", "cpu_rate": 0, "gpu_rate": 0, "budget": 0}
JOB_TOOLS = {"pool_submit_job", "pool_submit_batch", "pool_cancel_job", "pool_register_text",
             "pool_get_output", "pool_read_output_chunk", "pool_get_saved_output",
             "pool_saved_pickup", "pool_open_saved_output"}
PAYMENT_WRITES = {"pool_payment_checkout", "pool_payment_onboard", "pool_payment_operation"}


class CheckFailed(Exception):
    """A safe, local diagnostic. Never print tool payloads or subprocess output."""


def require(condition, message):
    if not condition:
        raise CheckFailed(message)


def unique_fields(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "Duplicate JSON field")
    return result


def fixture(path):
    with path.open("rb") as stream:
        raw = stream.read(65537)
    require(len(raw) <= 65536, "Fixture exceeds 64 KiB")
    job = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_fields)
    require(isinstance(job, dict) and job.get("template") == "line-stats"
            and job.get("template_version") == 1 and job.get("isolation") == "runsc-cpu-v1"
            and job.get("retries") == 0 and job.get("concurrency") == 1,
            "Use the single-task CPU example with no retries")
    quote = job.get("quote")
    require(quote == OWNER_QUOTE and all(type(quote[k]) is int for k in ("cpu_rate", "gpu_rate", "budget")),
            "Only a zero-rate, zero-budget owner fixture is allowed")
    tasks = job.get("tasks")
    require(isinstance(tasks, list) and len(tasks) == 1 and isinstance(tasks[0], dict)
            and tasks[0].get("parameters") == {"kind": "line-stats"},
            "Use one line-stats task")
    job["tasks"] = [{"input_sha256": DIGEST, "parameters": {"kind": "line-stats"}}]
    return job


def rpc(method, ident=None, **params):
    body = {"jsonrpc": "2.0", "method": method, "params": params}
    if ident is not None:
        body["id"] = ident
    return body


def call(ident, tool, arguments):
    return rpc("tools/call", ident, name=tool, arguments=arguments)


def session(kit, frames, *, jobs=False, token=None, url=None, deny=None):
    command = [sys.executable, str(kit / "desktop-mcp.py")]
    if jobs:
        command.append("--jobs")
    init = [rpc("initialize", 1, protocolVersion=PROTOCOL, capabilities={},
                clientInfo={"name": "compute-pool-install-check", "version": "1"}),
            rpc("notifications/initialized"), rpc("tools/list", 2)]
    env = os.environ.copy()
    if token:
        env["POOL_TOKEN_FILE"] = str(token)
    if url:
        env["POOL_URL"] = url
    requests = init + frames
    wire = "".join(json.dumps(f, allow_nan=False) + "\n" for f in requests).encode("utf-8")
    result = subprocess.run(command, input=wire, capture_output=True, env=env, timeout=60)
    if deny is not None:
        expected = f"Error: MCP session failed ({deny})".encode("ascii")
        require(result.returncode == 1 and not result.stdout and result.stderr.splitlines()[-1:] == [expected],
                f"Expected {deny} before tool discovery. Check the kit version, engine, pairing and token scopes.")
        return None
    require(result.returncode == 0, "The MCP launcher failed. Check the desktop, pairing and credential scope.")
    expected_ids = {f["id"] for f in requests if "id" in f}
    replies = {}
    for line in result.stdout.splitlines():
        row = json.loads(line.decode("utf-8"), object_pairs_hook=unique_fields)
        require(isinstance(row, dict) and row.get("jsonrpc") == "2.0"
                and type(row.get("id")) is int and row["id"] in expected_ids
                and row["id"] not in replies and ("result" in row) != ("error" in row),
                "Unexpected or duplicate MCP response")
        replies[row["id"]] = row
    require(replies.keys() == expected_ids, "Incomplete MCP response")
    require(replies[1]["result"]["protocolVersion"] == PROTOCOL, "Unexpected MCP version")
    return replies


def payload(reply):
    result = reply["result"]
    require(not result.get("isError"), "Pool rejected a test operation. Review the desktop diagnostics.")
    return json.loads(result["content"][0]["text"], object_pairs_hook=unique_fields)


def permissions(replies, *, jobs):
    tools = replies[2]["result"]["tools"]
    names = {tool["name"] for tool in tools}
    require("pool_list_jobs" in names and len(names) == len(tools), "Invalid MCP tool list")
    require(not any(name.startswith("pool_machine_") for name in names) and not PAYMENT_WRITES & names,
            "Unexpected payment or provider permissions")
    if jobs:
        require(JOB_TOOLS <= names, "Missing job tools")
    else:
        require(not JOB_TOOLS & names and all(tool["annotations"]["readOnlyHint"] is True for tool in tools),
                "Unexpected monitor permissions")
    groups = documented_tools()
    expected = groups["Monitor"] | groups["Jobs"] if jobs else groups["Monitor"]
    require(names == expected, "MCP tool list differs from the command reference for this session")
    return len(names)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--kit", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--jobs-token-file", type=Path, help="synthetic submit credential for scope and input checks")
    parser.add_argument("--other-monitor-token", type=Path, help="monitor credential belonging to another synthetic account")
    parser.add_argument("--fixture-job", type=Path, help="one approved owner-funded line-stats definition for submission")
    args = parser.parse_args()
    if args.fixture_job and not args.jobs_token_file:
        parser.error("--fixture-job requires --jobs-token-file")
    if args.jobs_token_file and os.getenv("COMPUTE_POOL_DISPOSABLE") != "yes":
        parser.error("Use a disposable installation and set COMPUTE_POOL_DISPOSABLE=yes for write checks.")
    definition = fixture(args.fixture_job) if args.fixture_job else None
    replies = session(args.kit, [call(3, "pool_list_jobs", {}), call(4, "pool_cancel_job", {})])
    count = permissions(replies, jobs=False)
    require(isinstance(payload(replies[3]), list), "Expected a list of jobs")
    require(replies[4]["error"]["code"] == -32602, "Monitor failed to reject cancellation")
    print(f"PASS listed {count} monitoring tools, read account jobs and rejected cancellation")
    session(args.kit, [], url="https://pairing-test.invalid", deny="desktop_binding")
    print("PASS rejected alternate coordinator before tool discovery")
    if args.other_monitor_token:
        session(args.kit, [], token=args.other_monitor_token, deny="desktop_binding")
        print("PASS rejected foreign account before tool discovery")
    if not args.jobs_token_file:
        return
    session(args.kit, [], jobs=True, deny="desktop_scope")
    session(args.kit, [], token=args.jobs_token_file, deny="desktop_scope")

    def jobs_session(frames):
        replies = session(args.kit, frames, jobs=True, token=args.jobs_token_file)
        permissions(replies, jobs=True)
        return replies

    jobs_session([])
    replies = jobs_session([call(3, "pool_register_text", {"text": SOURCE}), call(4, "pool_list_inputs", {})])
    require(payload(replies[3])["sha256"] == DIGEST, "Wrong input hash")
    require(any(item["sha256"] == DIGEST for item in payload(replies[4])["inputs"]), "Registered input missing")
    print("PASS rejected mismatched token scopes and registered synthetic input with the paired peer")
    if definition:
        submission = {"confirm": True, "data": {"request_id": str(uuid.uuid4()), "job": definition,
                                                "timing": {"kind": "immediate"}}}
        replies = jobs_session([call(5, "pool_submit_job", submission), call(6, "pool_submit_job", submission)])
        job = payload(replies[5])["job"]
        require(uuid.UUID(job).int and payload(replies[6])["job"] == job, "Replay changed the job ID")
        replies = session(args.kit, [call(3, "pool_job_status", {"job": job})])
        require(len(payload(replies[3])["tasks"]) == 1, "Expected one visible task")
        print("PASS submitted one owner-funded job, replayed the request and monitored the original job")


if __name__ == "__main__":
    try:
        main()
    except CheckFailed as error:
        sys.exit(str(error))
    except (OSError, ValueError, KeyError, IndexError, TypeError, AttributeError, RecursionError, subprocess.SubprocessError):
        sys.exit("MCP check failed. Check fixture format, kit, credentials and service availability.")
