#!/usr/bin/env python3
"""Verify the actual Compute Pool MCP executables without a coordinator."""

import argparse
import base64
from contextlib import closing
from datetime import datetime
from hashlib import sha256
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
from select import select
import ssl
import subprocess
import sys
import tempfile
from threading import Thread
import time
from urllib.parse import parse_qs, urlsplit
from uuid import UUID, uuid4

from command_guide import documented_tools


def rpc(method, identifier=None, **params):
    message = {"jsonrpc": "2.0", "method": method}
    if identifier is not None:
        message["id"] = identifier
    if params:
        message["params"] = params
    return message


INITIALIZE = rpc(
    "initialize", "init",
    protocolVersion="2025-11-25",
    capabilities={},
    clientInfo={"name": "compute-pool-mcp-check", "version": "1"},
)
READY = rpc("notifications/initialized")
LIST = rpc("tools/list", "list")


def session(command, env, requests, tail=""):
    payload = "".join(json.dumps(message) + "\n" for message in requests) + tail
    result = subprocess.run(command, input=payload, text=True, capture_output=True,
                            env=env, timeout=15)
    replies = {message["id"]: message for message in map(json.loads, result.stdout.splitlines())}
    return result.returncode, replies


def check_desktop_batch(cli, env, directory, batch, mcp_report):
    peer_dir = Path(env["POOL_PEER_DIR"])
    peer_dir.mkdir()
    (peer_dir / "address.json").write_text("{}")
    log = directory / "dashboard-startup"
    with log.open("wb") as output:
        desktop = subprocess.Popen([cli, "dashboard", "--port", "0"], env=env,
                                   stdout=output, stderr=output)
        try:
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline and desktop.poll() is None:
                lines = log.read_text().splitlines()
                url = next((line.removeprefix("Client dashboard: ") for line in lines
                            if line.startswith("Client dashboard: ")), None)
                code = next((line.removeprefix("Client unlock code: ") for line in lines
                             if line.startswith("Client unlock code: ")), None)
                if url and code and len(code) == 64:
                    break
                time.sleep(0.05)
            else:
                raise AssertionError("the synthetic dashboard did not start")
            target = urlsplit(url)
            assert target.hostname == "127.0.0.1" and target.port
            headers = {
                "Origin": f"http://{target.netloc}", "Sec-Fetch-Site": "same-origin",
                "X-Pool-Session": "1", "Content-Type": "application/json",
            }

            def post(path, body, request_headers):
                with closing(HTTPConnection(target.hostname, target.port, timeout=5)) as http:
                    http.request("POST", path, body=body, headers=request_headers)
                    response = http.getresponse()
                    return response.status, response.headers, response.read()

            body = json.dumps(batch, indent=2).encode()
            result_path = "/result/" + "a" * 64 + "/ee9f04ff-a043-44c0-9ffe-77cafc30061b"
            for path in ("/review-batch", "/submit-batch", result_path):
                assert post(path, body, headers)[0] == 401
            status, response_headers, _ = post("/unlock-client", json.dumps({"code": code}), headers)
            assert status == 204
            headers["Cookie"] = response_headers["Set-Cookie"].split(";", 1)[0]
            assert post(result_path, b"{}", {**headers, "Origin": "http://untrusted.test"})[0] == 403
            status, _, failure = post(result_path.replace("a" * 64, "demo-reference"), b"{}", headers)
            assert status == 400 and json.loads(failure)["code"] == "result_invalid_reference"
            assert b"demo-reference" not in failure
            status, _, failure = post(result_path, b"{}", headers)
            assert status == 502 and json.loads(failure)["code"] == "result_coordinator_unavailable"
            assert b"127.0.0.1:1" not in failure
            duplicate = body.replace(b'"budget": 9223372036854775807',
                                     b'"budget": 0, "budg\\u0065t": 9223372036854775807', 1)
            assert duplicate != body
            for path in ("/review-batch", "/submit-batch"):
                assert post(path, body, {**headers, "Origin": "http://untrusted.test"})[0] == 403
                status, _, denied = post(path, duplicate, headers)
                assert status == 400 and "unique field names" in json.loads(denied)["error"]
                assert post(path, body, {**headers, "Content-Type": "text/plain"})[0] == 415

            status, response_headers, result = post("/review-batch", body, headers)
            assert status == 200 and response_headers["Cache-Control"] == "no-store"
            desktop_report = json.loads(result)
            mcp_report = dict(mcp_report)
            assert datetime.fromisoformat(desktop_report.pop("checked_at")).tzinfo
            assert datetime.fromisoformat(mcp_report.pop("checked_at")).tzinfo
            assert desktop_report == mcp_report
            bad_file = directory / "duplicate.json"
            bad_file.write_bytes(duplicate)
            result = subprocess.run([cli, "submit-batch", str(bad_file)], env=env,
                                    capture_output=True, text=True, timeout=5)
            assert result.returncode != 0 and "unique field names" in result.stderr
        finally:
            if desktop.poll() is None:
                desktop.terminate()
            try:
                desktop.wait(timeout=5)
            except subprocess.TimeoutExpired:
                desktop.kill()
                desktop.wait(timeout=5)


def check_task_filter(cli, env, directory):
    job = "ee9f04ff-a043-44c0-9ffe-77cafc30061b"
    cursor = "ccb3ff4b-a4d6-420c-af38-087264a51e55"
    expected_token = Path(env["POOL_TOKEN_FILE"]).read_text()
    received = []
    denied_job, request_id = str(uuid4()), str(uuid4())
    copy_requests = []
    copied_job = str(uuid4())
    job_overview = {"sections": {"recent": {"count": 105, "jobs": []},
                                 "attention": {"count": 1, "jobs": [{"job": job}]}}}
    key = directory / "server.key"
    csr = directory / "server.csr"
    cert = directory / "server.pem"
    extensions = directory / "tls.cnf"
    extensions.write_text("basicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n")
    subprocess.run(
        ["openssl", "req", "-new", "-newkey", "rsa:2048", "-nodes",
         "-subj", "/CN=localhost", "-keyout", str(key), "-out", str(csr)],
        capture_output=True, check=True, timeout=10,
    )
    subprocess.run(
        ["openssl", "x509", "-req", "-in", str(csr), "-CA", env["POOL_CA"],
         "-CAkey", str(directory / "key.pem"), "-CAcreateserial", "-days", "1",
         "-extfile", str(extensions), "-out", str(cert)],
        capture_output=True, check=True, timeout=10,
    )

    copy_status = {"detail": {"copy_source": {"job": job, "selection": "missed"}},
                   "tasks": [{"shard": 0, "source_shard": 1}]}
    exact_status = {"tasks": [{"shard": 8028, "state": "failed", "issue": {
        "code": "attempt.fenced", "attempt": str(uuid4()), "recorded_at": "2030-05-11T12:00:00Z",
    }}]}
    schedule_search = {"schedules": [{"id": str(uuid4()), "label": "Meter review", "paused": True}],
                       "next_after": None}
    upcoming_schedules = {"schedules": [{"id": str(uuid4()), "label": "Meter review", "template": "line-stats",
                                         "kind": "cron", "timezone": "America/Vancouver",
                                         "next_at": "2030-05-12T12:00:00Z"}],
                          "next_after": None, "due_count": 2, "checked_at": "2030-05-10T12:00:00Z"}
    machine = str(uuid4())
    owned_machines = {"machines": [{"id": machine, "label": "Render desk", "last_seen": None,
                                    "online": False, "draining": False, "revoked": False}],
                      "next_after": None, "can_rename": False}
    machine_writes = []

    usage_statement = {
        "usage": [{"attempt": cursor, "job": job, "role": "provider", "machine_id": machine}],
        "next_after": None, "machine": {"id": machine, "label": "Render desk"},
        "totals": {"entries": 1, "cpu_reported": 1, "cpu_us": "2000000", "settled_earnings": []},
    }

    usage_csv = f"job_id,job_name,attempt_id,account_role\r\n{job},Render %_,{cursor},consumer\r\n"

    class TaskStatus(BaseHTTPRequestHandler):
        tenant = str(uuid4())

        def log_message(self, *_args):
            pass

        def do_POST(self):
            url = urlsplit(self.path)
            self.rfile.read(int(self.headers.get("Content-Length", "0")))
            copy_requests.append((url.path, parse_qs(url.query),
                                  self.headers.get("Idempotency-Key"),
                                  self.headers.get("Authorization") == f"Bearer {expected_token}"))
            if url.path == f"/v1/jobs/{job}/copy-quote":
                content = {"selection": "missed", "tasks": 3}
            elif url.path == f"/v1/jobs/{job}/copy":
                content = {"job": copied_job}
            else:
                self.send_error(404)
                return
            encoded = json.dumps(content).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)

        def do_GET(self):
            url = urlsplit(self.path)
            if url.path == f"/v1/jobs/{denied_job}":
                body = json.dumps({
                    "code": "private_response_value",
                    "error": "sensitive message",
                    "request_id": request_id,
                }).encode()
                self.send_response(403)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            received.append((url.path, parse_qs(url.query), self.headers["Authorization"] == f"Bearer {expected_token}"))
            mime = "application/json"
            if url.path == "/v1/me":
                content = {"tenant": self.tenant}
            elif url.path == "/v1/jobs/overview":
                content = job_overview
            elif url.path == "/v1/schedules/search":
                content = schedule_search
            elif url.path == "/v1/schedules/upcoming":
                content = upcoming_schedules
            elif url.path == "/v1/usage/export":
                mime = "text/csv; charset=utf-8"
                content = usage_csv
            elif url.path == "/v1/usage/search":
                content = usage_statement
            elif url.path == "/v1/machines":
                content = owned_machines
            elif url.path == f"/v1/jobs/{copied_job}":
                content = copy_status
            elif url.path == f"/v1/jobs/{job}" and parse_qs(url.query).get("task_number") == ["8029"]:
                content = exact_status
            else:
                content = {"tasks": []}
            response = (json.dumps(content) if mime == "application/json" else content).encode()
            self.send_response(200)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(response)))
            self.end_headers()
            self.wfile.write(response)

        def do_PUT(self):
            payload = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))))
            machine_writes.append((self.path, payload, self.headers.get("Authorization") == f"Bearer {expected_token}"))
            if self.path != f"/v1/machines/{machine}/label":
                self.send_error(404)
                return
            encoded = json.dumps(payload).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)

    with HTTPServer(("127.0.0.1", 0), TaskStatus) as server:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(cert, key)
        server.socket = tls.wrap_socket(server.socket, server_side=True)
        listener = Thread(target=server.serve_forever, daemon=True)
        listener.start()
        connected = {**env, "POOL_URL": f"https://127.0.0.1:{server.server_port}"}
        try:
            # Exercise the actual CLI error reporter, including its full debug chain.
            denied = subprocess.run(
                [cli, "status", denied_job], env={**connected, "RUST_LOG": "trace"},
                capture_output=True, text=True, timeout=8,
            )
            assert denied.returncode != 0 and not denied.stdout
            assert "403" in denied.stderr and request_id in denied.stderr
            for private in (
                expected_token, denied_job, connected["POOL_URL"], "/v1/jobs/",
                "sensitive message", "private_response_value",
            ):
                assert private not in denied.stderr, "private coordinator data reached stderr"
            print("CLI rejection kept HTTP status and request ID without sensitive fields.")
            status_response = subprocess.run(
                [cli, "status", job, "--ready-only", "--after", cursor], env=connected,
                capture_output=True, text=True, timeout=8,
            )
            assert status_response.returncode == 0, status_response.stderr
            assert json.loads(status_response.stdout) == {"tasks": []}
            attention_response = subprocess.run(
                [cli, "status", job, "--needs-attention", "--after", cursor], env=connected,
                capture_output=True, text=True, timeout=8,
            )
            assert attention_response.returncode == 0, attention_response.stderr
            assert json.loads(attention_response.stdout) == {"tasks": []}
            lookup_response = subprocess.run(
                [cli, "status", job, "--task-number", "8029"],
                env=connected, text=True, capture_output=True, timeout=8,
            )
            assert lookup_response.returncode == 0, lookup_response.stderr
            assert json.loads(lookup_response.stdout) == exact_status
            task_status = rpc("tools/call", "ready", name="pool_job_status", arguments={
                "job": job, "after": cursor, "ready_only": True,
            })
            attention = rpc("tools/call", "attention", name="pool_job_status",
                            arguments={"job": job, "needs_attention": True, "after": cursor})
            lookup = rpc("tools/call", "lookup", name="pool_job_status",
                         arguments={"job": job, "task_number": 8029})
            overview = rpc("tools/call", "overview", name="pool_job_overview", arguments={})
            rerun_status = rpc("tools/call", "rerun-status", name="pool_job_status", arguments={"job": copied_job})
            find_schedule = rpc("tools/call", "find-schedule", name="pool_search_schedules",
                                arguments={"q": "Meter review", "status": "paused", "after": cursor})
            upcoming = rpc("tools/call", "upcoming", name="pool_upcoming_schedules",
                           arguments={"q": "Meter review", "limit": 4, "after_id": cursor,
                                      "after_time": "2030-05-11T12:00:00Z"})
            list_machines = rpc("tools/call", "list-machines", name="pool_list_machines",
                                arguments={"q": "Render %_", "after": cursor})
            usage_search = rpc("tools/call", "usage-search", name="pool_search_usage", arguments={
                "q": job[:8], "machine": machine, "role": "provider", "asset": "purchased-usd",
                "from": "2026-11-01", "through": "2026-11-30", "after": cursor,
            })
            export_usage = rpc("tools/call", "usage-export", name="pool_export_usage", arguments={
                "q": "Render %_", "machine": machine, "role": "consumer", "asset": "purchased-usd",
                "from": "2026-11-01", "through": "2026-11-30",
            })
            invalid_usage = rpc("tools/call", "invalid-usage", name="pool_search_usage",
                                arguments={"role": "operator"})
            rename = rpc("tools/call", "rename", name="pool_rename_machine",
                         arguments={"confirm": True, "data": {"machine": machine, "label": "GPU desk"}})
            no_rename = rpc("tools/call", "rename-unconfirmed", name="pool_rename_machine",
                            arguments={"confirm": False, "data": {"machine": machine, "label": "Unconfirmed"}})
            status, replies = session([cli, "mcp", "--read-only"], connected,
                                      [INITIALIZE, READY, task_status, overview, rerun_status, attention,
                                       lookup, find_schedule, upcoming, list_machines, usage_search, export_usage, invalid_usage, rename])
            payload = replies["ready"]["result"]
            assert status == 0 and not payload.get("isError"), payload
            assert json.loads(payload["content"][0]["text"]) == {"tasks": []}
            assert json.loads(replies["overview"]["result"]["content"][0]["text"]) == job_overview
            ready_request = (f"/v1/jobs/{job}", {"ready_only": ["true"], "after": [cursor]}, True)
            attention_request = (f"/v1/jobs/{job}", {"needs_attention": ["true"], "after": [cursor]}, True)
            lookup_request = (f"/v1/jobs/{job}", {"task_number": ["8029"]}, True)
            assert json.loads(replies["lookup"]["result"]["content"][0]["text"]) == exact_status
            assert received == [ready_request, attention_request, lookup_request, ready_request,
                                ("/v1/jobs/overview", {}, True), (f"/v1/jobs/{copied_job}", {}, True),
                        attention_request, lookup_request,
                                ("/v1/schedules/search", {"q": ["Meter review"], "status": ["paused"], "after": [cursor]}, True),
                                ("/v1/schedules/upcoming", {"q": ["Meter review"], "limit": ["4"], "after_id": [cursor],
                                                           "after_time": ["2030-05-11T12:00:00+00:00"]}, True),
                                ("/v1/machines", {"q": ["Render %_"], "after": [cursor]}, True),
                            ("/v1/usage/search", {"q": [job[:8]], "machine": [machine], "role": ["provider"], "asset": ["purchased-usd"],
                                                  "from": ["2026-11-01"], "through": ["2026-11-30"], "after": [cursor]}, True),
                            ("/v1/usage/export", {"q": ["Render %_"], "machine": [machine], "role": ["consumer"], "asset": ["purchased-usd"],
                                                  "from": ["2026-11-01"], "through": ["2026-11-30"]}, True)]
            assert json.loads(replies["rerun-status"]["result"]["content"][0]["text"]) == copy_status
            assert json.loads(replies["find-schedule"]["result"]["content"][0]["text"]) == schedule_search
            assert json.loads(replies["upcoming"]["result"]["content"][0]["text"]) == upcoming_schedules
            assert json.loads(replies["list-machines"]["result"]["content"][0]["text"]) == owned_machines
            assert json.loads(replies["usage-search"]["result"]["content"][0]["text"]) == usage_statement
            assert json.loads(replies["usage-export"]["result"]["content"][0]["text"]) == {
                "filename": "compute-pool-usage.csv", "content_type": "text/csv; charset=utf-8", "csv": usage_csv,
            }
            assert "error" in replies["invalid-usage"] or replies["invalid-usage"]["result"].get("isError")
            assert "error" in replies["rename"] or replies["rename"]["result"].get("isError")
            assert machine_writes == []
            assert json.loads(replies["attention"]["result"]["content"][0]["text"]) == {"tasks": []}
            options = {"job": job, "selection": "missed"}
            request_id = str(uuid4())
            review = rpc("tools/call", "copy-review", name="pool_copy_quote", arguments=options)
            submit = rpc("tools/call", "copy-submit", name="pool_copy_job",
                         arguments={"confirm": True, "data": {**options, "request_id": request_id}})
            unconfirmed = rpc("tools/call", "copy-unconfirmed", name="pool_copy_job",
                              arguments={"confirm": False, "data": {**options, "request_id": str(uuid4())}})
            status, replies = session([cli, "mcp", "--read-only"], connected, [INITIALIZE, READY, review, submit])
            assert status == 0
            assert json.loads(replies["copy-review"]["result"]["content"][0]["text"]) == {"selection": "missed", "tasks": 3}
            assert "error" in replies["copy-submit"] or replies["copy-submit"]["result"].get("isError")
            status, replies = session([cli, "mcp"], connected, [INITIALIZE, READY, unconfirmed, submit, no_rename, rename])
            assert status == 0 and replies["copy-unconfirmed"]["result"].get("isError")
            assert replies["rename-unconfirmed"]["result"].get("isError")
            assert json.loads(replies["rename"]["result"]["content"][0]["text"]) == {"label": "GPU desk"}
            assert machine_writes == [(f"/v1/machines/{machine}/label", {"label": "GPU desk"}, True)]
            assert not replies["copy-submit"]["result"].get("isError"), replies["copy-submit"]
            assert json.loads(replies["copy-submit"]["result"]["content"][0]["text"]) == {"job": copied_job}
            assert copy_requests == [(f"/v1/jobs/{job}/copy-quote", {"selection": ["missed"]}, None, True),
                                     (f"/v1/jobs/{job}/copy", {"selection": ["missed"]}, request_id, True)]
            received.clear()
            check_saved_pickup(cli, {**connected, "POOL_PEER_DIR": str(directory / "pickup-peer")}, TaskStatus)
            assert received and set((path, auth) for path, _, auth in received) == {("/v1/me", True)}
        finally:
            server.shutdown()
            listener.join(timeout=5)


def check_saved_pickup(cli, env, coordinator):
    peer = Path(env["POOL_PEER_DIR"])
    peer.mkdir(mode=0o700)
    authority = sha256((env["POOL_URL"] + "/").encode() + b"\0" + Path(env["POOL_CA"]).read_bytes()).hexdigest()
    namespace = sha256(authority.encode() + UUID(coordinator.tenant).bytes).hexdigest()
    receipt_dir = peer / f"batch-{namespace}"
    receipt_dir.mkdir(mode=0o700)
    pickup, receipt, first, second, unrelated = (str(uuid4()) for _ in range(5))
    known_jobs = [first, second]
    receipt_file = receipt_dir / "receipt.json"
    receipt_file.touch(mode=0o600)
    receipt_file.write_text(json.dumps({
        "version": 1, "namespace": namespace, "requests_sha256": None,
        "receipt": {"id": receipt, "revision": 1, "sending": False, "accepted": 2, "retryable": 0, "total": 2,
                    "records": [{"request_id": str(uuid4()), "status": "accepted", "result": {"job": job}}
                                for job in known_jobs]},
    }))

    def call(name, identifier, **arguments):
        return rpc("tools/call", identifier, name=name, arguments=arguments)

    def run(*requests, flags=()):
        code, replies = session([cli, "mcp", *flags], env, [INITIALIZE, READY, *requests])
        assert code == 0
        return replies

    def payload(replies, name):
        result = replies[name]["result"]
        assert not result.get("isError"), result
        return json.loads(result["content"][0]["text"])

    selected = {"id": pickup, "receipt": receipt, "jobs": known_jobs}
    begin = call("pool_begin_batch_pickup", "begin", confirm=True, data=selected)
    saved = call("pool_saved_pickup", "saved")
    denied = call("pool_begin_batch_pickup", "foreign", confirm=True, data={**selected, "jobs": [unrelated]})
    assert run(denied)["foreign"]["result"]["isError"]
    unconfirmed = call("pool_begin_batch_pickup", "unconfirmed", confirm=False, data=selected)
    assert run(unconfirmed)["unconfirmed"]["result"]["isError"]
    started = run(begin, saved)
    assert payload(started, "begin") == {"id": pickup}
    batch = payload(started, "saved")
    assert batch["receipt"] == receipt and sorted(batch["jobs"]) == sorted(known_jobs) and batch["files"] == []

    # Seed files that the signed peer path would have saved before a crash or restart.
    downloads = peer / "downloads"
    downloads.mkdir(mode=0o700)
    expected = {}
    for number, job in enumerate(known_jobs, start=1):
        data = f"verified output {number}".encode()
        checksum = sha256(data).hexdigest()
        ciphertext = sha256(f"sealed output {number}".encode()).hexdigest()
        attempt = str(uuid4())
        cache = downloads / ciphertext
        cache.touch(mode=0o600)
        cache.write_bytes(data)
        expected[attempt] = data
        batch["files"].append({"job": job, "task": str(uuid4()), "task_number": 1, "attempt": attempt,
                               "ciphertext_sha256": ciphertext, "sha256": checksum, "bytes": len(data),
                               "delivery_confirmed": number == 1})
    state = peer / f"pickup-{namespace}" / "batch-v1.json"
    state.write_text(json.dumps(batch))
    attempts = list(expected)
    opening = [call("pool_open_saved_output", f"open_{index}", pickup=pickup, attempt=attempt)
               for index, attempt in enumerate(attempts)]
    partial = call("pool_mark_pickup_exported", "partial", confirm=True,
                   data={"id": pickup, "snapshot": {"attempts": [attempts[0]]}})
    complete = call("pool_mark_pickup_exported", "complete", confirm=True,
                    data={"id": pickup, "snapshot": {"attempts": attempts}})
    discard = call("pool_discard_saved_pickup", "discard", confirm=True, data={"id": pickup})
    read_only = run(LIST, begin, saved, *opening, partial, discard, flags=("--read-only",))
    tool_names = {entry["name"] for entry in read_only["list"]["result"]["tools"]}
    assert not {"pool_begin_batch_pickup", "pool_saved_pickup", "pool_open_saved_output",
                "pool_mark_pickup_exported", "pool_discard_saved_pickup"} & tool_names
    assert all(read_only[req["id"]]["error"]["code"] == -32602 for req in [begin, saved, *opening, partial, discard])
    prior_tenant = coordinator.tenant
    coordinator.tenant = str(uuid4())
    cross = run(saved, opening[0])
    assert payload(cross, "saved") is None and cross["open_0"]["result"]["isError"]
    coordinator.tenant = prior_tenant
    replies = run(saved, *opening, partial)
    assert payload(replies, "saved") == batch
    assert not payload(replies, "partial")["exported"]
    for index, attempt in enumerate(attempts):
        handle = payload(replies, f"open_{index}")
        assert handle["delivery_confirmed"] == (index == 0)
        assert handle["plaintext_sha256"] == sha256(expected[attempt]).hexdigest()
        chunk = call("pool_read_output_chunk", "chunk", download=handle["download"], index=0)
        assert run(chunk)["chunk"]["result"]["isError"], "handles must be bound to the opening MCP session"
    with subprocess.Popen([cli, "mcp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:
        def exchange(message):
            proc.stdin.write(json.dumps(message) + "\n")
            proc.stdin.flush()
            if "id" not in message:
                return None
            assert select([proc.stdout], [], [], 5)[0], message["id"]
            return json.loads(proc.stdout.readline())

        try:
            exchange(INITIALIZE)
            exchange(READY)
            for index, request in enumerate(opening):
                response = exchange(request)
                handle = payload({request["id"]: response}, request["id"])
                response = exchange(call("pool_read_output_chunk", "chunk", download=handle["download"], index=0))
                chunk = payload({"chunk": response}, "chunk")
                assert base64.b64decode(chunk["output"]["data"]) == expected[attempts[index]]
                assert chunk["next_chunk"] is None
            proc.communicate(timeout=5)
            assert proc.returncode == 0
        finally:
            if proc.poll() is None:
                proc.kill()
    corrupted = downloads / batch["files"][1]["ciphertext_sha256"]
    corrupted.write_bytes(b"X" * len(expected[attempts[1]]))
    assert run(opening[1])["open_1"]["result"]["isError"]
    corrupted.write_bytes(expected[attempts[1]])
    assert payload(run(complete), "complete")["exported"]
    assert payload(run(discard), "discard")["discarded"]
    assert not state.exists() and len(list(downloads.iterdir())) == 2


def check_documented_tools(cli, agent, directory, env):
    """Compare the reference tables with tools/list, including opt-in tools."""
    groups = documented_tools()
    consumer = [cli, "mcp"]
    provider = [agent, "mcp", str(directory / "unused.sock")]
    jobs = groups["Monitor"] | groups["Jobs"]
    operators = groups["Inspect"] | groups["Operator"]
    sessions = [
        ("Monitor", [*consumer, "--read-only"], groups["Monitor"]),
        ("Jobs", consumer, jobs),
        ("Test payments", [*consumer, "--allow-payments"], jobs | groups["Test payments"]),
        ("Inspect", [*provider, "--read-only"], groups["Inspect"]),
        ("Operator", provider, operators - {"pool_machine_enroll"}),
        ("Enrollment", [*provider, "--enroll-dir", str(directory / "new")], operators),
    ]
    for label, command, expected in sessions:
        code, replies = session(command, env, [INITIALIZE, READY, LIST])
        tools = replies["list"]["result"]["tools"]
        names = {tool["name"] for tool in tools}
        if code or len(tools) != len(names) or names != expected:
            raise ValueError(
                f"{label} differs from docs/commands.md. "
                f"Missing {sorted(expected - names)}, unexpected {sorted(names - expected)}"
            )


def check_gpu_batch_review(cli, env):
    """Review checked-in GPU examples without a live provider or private skill."""
    examples = Path(__file__).resolve().parents[1] / "examples"
    for example, count in [("gpu-credit.json", 200), ("gpu-array.json", 1)]:
        job = json.loads((examples / example).read_text(encoding="utf-8"))
        assert job["resources"]["gpus"] > 0, example
        batch = {
            "version": 1,
            "requests": [
                {
                    "request_id": str(uuid4()),
                    "job": job,
                    "timing": {"kind": "immediate"},
                }
                for _ in range(count)
            ],
        }
        review = rpc("tools/call", "gpu", name="pool_review_batch", arguments=batch)
        code, replies = session([cli, "mcp", "--read-only"], env, [INITIALIZE, READY, review])
        assert code == 0 and not replies["gpu"]["result"].get("isError"), replies
        report = json.loads(replies["gpu"]["result"]["content"][0]["text"])
        assert report["total"] == count and report["immediate"] == count
        assert not report["invalid"], report["invalid"]
        funding, = report["funding"]
        assert funding["asset"] == job["quote"]["asset"]
        assert funding["immediate"] == str(count * job["quote"]["budget"])


def check(cli, agent, directory):
    ca = directory / "ca.pem"
    token = directory / "synthetic.token"
    token.write_text("d" * 64)
    token.chmod(0o600)
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
         "-subj", "/CN=disposable-mcp-check", "-addext", "basicConstraints=critical,CA:TRUE",
         "-keyout", str(directory / "key.pem"),
         "-out", str(ca)],
        capture_output=True, check=True, timeout=10,
    )
    env = {
        **os.environ,
        "POOL_CA": str(ca),
        "POOL_TOKEN_FILE": str(token),
        "POOL_URL": "https://127.0.0.1:1",
        "POOL_PEER_DIR": str(directory / "peer"),
    }
    check_documented_tools(cli, agent, directory, env)
    check_gpu_batch_review(cli, env)
    check_task_filter(cli, env, directory)
    start = [INITIALIZE, READY, LIST]
    submit = rpc("tools/call", "submit", name="pool_submit_job",
                 arguments={"confirm": True, "data": {}})
    read_chunk = rpc("tools/call", "chunk", name="pool_read_output_chunk", arguments={
        "download": "ccb3ff4b-a4d6-420c-af38-087264a51e55", "index": 0,
    })
    collect = rpc("tools/call", "collect", name="pool_get_output", arguments={
        "confirm": True,
        "data": {"attempt": "ee9f04ff-a043-44c0-9ffe-77cafc30061b", "sha256": "a" * 64},
    })
    preview = rpc("tools/call", "preview", name="pool_schedule_preview", arguments={
        "kind": "cron", "expression": "0 22 * * *", "timezone": "America/Vancouver",
    })
    batch = json.loads((Path(__file__).resolve().parents[1] / "examples/job-batch.json").read_text())
    quote = batch["requests"][0]["job"]["quote"]
    quote.update(asset="contribution", budget=9223372036854775807)
    review = rpc("tools/call", "review", name="pool_review_batch", arguments=batch)
    list_wrong_account = rpc("tools/call", "inputs-tenant", name="pool_list_inputs", arguments={
        "tenant": "ccb3ff4b-a4d6-420c-af38-087264a51e55",
    })
    list_bad_cursor = rpc("tools/call", "inputs-cursor", name="pool_list_inputs", arguments={
        "after": "invalid",
    })
    code, replies = session([cli, "mcp", "--read-only"], env, [
        *start, submit, preview, review, read_chunk, list_wrong_account, list_bad_cursor,
    ])
    assert code == 0 and replies["submit"]["error"]["code"] == -32602
    entries = replies["list"]["result"]["tools"]
    assert all(entry["annotations"]["readOnlyHint"] for entry in entries)
    assert any(entry["name"] == "pool_list_inputs" for entry in entries)
    wrong_account = replies["inputs-tenant"]["result"]
    assert wrong_account["isError"] and "expected schema" in wrong_account["content"][0]["text"]
    bad_cursor = replies["inputs-cursor"]["result"]
    assert bad_cursor["isError"] and "Invalid input cursor" in bad_cursor["content"][0]["text"]
    assert {"pool_get_output", "pool_read_output_chunk"}.isdisjoint(entry["name"] for entry in entries)
    assert replies["chunk"]["error"]["code"] == -32602
    assert len(json.loads(replies["preview"]["result"]["content"][0]["text"])) == 10
    report = json.loads(replies["review"]["result"]["content"][0]["text"])
    assert report["total"] == 2 and not report["invalid"]
    assert report["funding"][0]["immediate"] == str(quote["budget"])
    check_desktop_batch(cli, env, directory, batch, report)

    for flags, enabled in [([], False), (["--allow-payments"], True)]:
        code, replies = session([cli, "mcp", *flags], env, [*start, read_chunk, collect])
        assert code == 0
        names = {entry["name"] for entry in replies["list"]["result"]["tools"]}
        assert ("pool_payment_checkout" in names) == enabled
        assert "pool_get_output" in names
        assert "pool_read_output_chunk" in names
        denied = replies["chunk"]["result"]
        assert denied["isError"] and "handle is unavailable" in denied["content"][0]["text"]
        denied = replies["collect"]["result"]
        assert denied["isError"]
        detail = denied["content"][0]["text"]
        assert detail.startswith("result_coordinator_unavailable ") and "127.0.0.1:1" not in detail

    stop = rpc("tools/call", "stop", name="pool_machine_stop",
               arguments={"confirm": True, "data": {}})
    command = [agent, "mcp", str(directory / "unused.sock"), "--read-only"]
    code, replies = session(command, env, [*start, stop])
    assert code == 0 and replies["stop"]["error"]["code"] == -32602
    assert {entry["name"] for entry in replies["list"]["result"]["tools"]} == {
        "pool_machine_status", "pool_machine_hardware",
    }

    duplicate = ('{"jsonrpc":"2.0","id":2,"method":"tools/call",'
                 '"params":{"name":"pool_machine_stop",'
                 '"arguments":{"confirm":false,"confirm":true}}}')
    code, replies = session(command, env, [INITIALIZE, READY], duplicate + "\n")
    assert code == 0 and replies[None]["error"]["code"] == -32700
    code, replies = session(command, env, [INITIALIZE, READY], json.dumps(stop))
    assert code != 0 and "stop" not in replies


def main():
    if not __debug__:
        raise SystemExit("Run without Python optimization so all MCP checks are active.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", default="target/debug/compute-cli")
    parser.add_argument("--agent", default="target/debug/compute-agent")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="mcp-scope-check-") as directory:
        check(args.cli, args.agent, Path(directory))
    print("MCP scopes, pickup filters, desktop and CLI batch validation, and offline GPU batch review passed.")


if __name__ == "__main__":
    main()
