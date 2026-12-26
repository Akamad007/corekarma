#!/usr/bin/env python3
"""Check a real MCP batch against a disposable coordinator with dispatch stopped."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import uuid


def run_mcp(requests, env=None):
    messages = [
        {"id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "disposable-compute-pool-check", "version": "1"},
        }},
        {"method": "notifications/initialized"},
        *requests,
    ]
    lines = "".join(json.dumps({"jsonrpc": "2.0", **message}) + "\n" for message in messages)
    proc = subprocess.run(["compute-cli", "mcp"], input=lines, capture_output=True,
                          text=True, timeout=150, check=True, env=env)
    replies = {reply["id"]: reply["result"] for reply in map(json.loads, proc.stdout.splitlines())}
    assert replies[1]["protocolVersion"] == "2025-11-25"
    return replies


def check_monitoring_token(token_file, accepted_job, job):
    # The default MCP host exposes write tools. The coordinator must still deny them.
    env = {**os.environ, "POOL_TOKEN_FILE": str(token_file.resolve())}
    replies = run_mcp([
        {"id": 2, "method": "tools/list"},
        {"id": 3, "method": "tools/call", "params": {
            "name": "pool_job_status", "arguments": {"job": accepted_job},
        }},
        {"id": 4, "method": "tools/call", "params": {
            "name": "pool_submit_job", "arguments": {"confirm": True, "data": {
                "request_id": str(uuid.uuid4()), "timing": {"kind": "immediate"}, "job": job,
            }},
        }},
        {"id": 5, "method": "tools/call", "params": {
            "name": "pool_cancel_job", "arguments": {
                "confirm": True, "data": {"job": accepted_job},
            },
        }},
    ], env)
    assert {"pool_submit_job", "pool_cancel_job"} <= {tool["name"] for tool in replies[2]["tools"]}
    assert not replies[3].get("isError"), "Monitoring token could not read its own job"
    for index in (4, 5):
        assert replies[index].get("isError"), "Monitoring token was allowed to change a job"
        assert replies[index]["content"][0]["text"].startswith("server returned 403"), (
            "Expected a coordinator authorization denial"
        )
    print("PASS: The coordinator denied submission and cancellation through MCP with a monitoring token.")


def check(monitoring_token_file):
    assert os.environ.get("COMPUTE_POOL_DISPOSABLE") == "yes"
    job = json.loads(Path("job.json").read_text())
    requests = [
        {"request_id": str(uuid.uuid4()), "timing": {"kind": "immediate"}, "job": job}
        for _ in range(200)
    ]
    arguments = {"batch": {"version": 1, "requests": requests}, "confirm": True}
    submission = {"name": "pool_submit_batch", "arguments": arguments}
    replies = run_mcp([
        {"id": 2, "method": "tools/list"},
        {"id": 3, "method": "tools/call", "params": submission},
        {"id": 4, "method": "tools/call", "params": submission},
        {"id": 5, "method": "tools/call", "params": {"name": "pool_list_jobs", "arguments": {}}},
        {"id": 6, "method": "tools/call", "params": {"name": "pool_list_schedules", "arguments": {}}},
    ])
    assert "pool_submit_batch" in {tool["name"] for tool in replies[2]["tools"]}
    accepted = []
    receipt_ids = []
    for index in (3, 4):
        assert not replies[index].get("isError"), "MCP submission returned a tool error"
        batch = json.loads(replies[index]["content"][0]["text"])
        if batch["accepted"] != 200:
            reasons = sorted({row.get("message", "") for row in batch["records"] if row["status"] != "accepted"})
            raise AssertionError(f"Accepted {batch['accepted']} / 200: {reasons[:5]}")
        assert batch["total"] == 200
        assert batch["pool_registered"] is True
        receipt_ids.append(batch["id"])
        assert [record["request_id"] for record in batch["records"]] == [
            request["request_id"] for request in requests
        ]
        accepted.append([record["result"]["job"] for record in batch["records"]])
    assert len(set(accepted[0])) == 200
    assert accepted[0] == accepted[1]
    for index in (5, 6):
        assert not replies[index].get("isError"), "MCP tracking returned a tool error"
    listed_jobs = json.loads(replies[5]["content"][0]["text"])
    assert listed_jobs and {record["job"] for record in listed_jobs} & set(accepted[0])
    assert isinstance(json.loads(replies[6]["content"][0]["text"]), list)
    reopened = run_mcp([
        {"id": 2, "method": "tools/call", "params": {
            "name": "pool_batch_receipt", "arguments": {"id": receipt_ids[0]},
        }},
        {"id": 3, "method": "tools/call", "params": {
            "name": "pool_account_batch_progress", "arguments": {"id": receipt_ids[0]},
        }},
    ])
    assert all(not reopened[index].get("isError") for index in (2, 3))
    saved = json.loads(reopened[2]["content"][0]["text"])
    assert saved["id"] == receipt_ids[0] and saved["retryable"] == 0
    assert [row["result"]["job"] for row in saved["records"]] == accepted[0]
    progress = json.loads(reopened[3]["content"][0]["text"])
    assert not progress["unavailable_job_ids"]
    assert len(progress["jobs"]) == 200
    assert {row["job"] for row in progress["jobs"]} == set(accepted[0])
    assert all(row["task_states"] == {"queued": 1} for row in progress["jobs"])
    for job_id in (accepted[0][0], accepted[0][-1]):
        status = json.loads(subprocess.check_output(["compute-cli", "status", job_id], timeout=20))
        assert status["tasks"][0]["state"] == "queued"
    print("PASS: 200 distinct coordinator jobs admitted through MCP, with the same IDs on replay.")
    if monitoring_token_file is not None:
        check_monitoring_token(monitoring_token_file, accepted[0][0], job)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--monitoring-token-file", type=Path,
                        help="Read-only token for the same disposable account as POOL_TOKEN_FILE")
    check(parser.parse_args().monitoring_token_file)
