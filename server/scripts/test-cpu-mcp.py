#!/usr/bin/env python3
"""Verify CPU acceptance-harness command and credential selection without launching a job."""
from contextlib import ExitStack, redirect_stderr, redirect_stdout
import importlib.util
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

spec = importlib.util.spec_from_file_location("cpu_check", Path(__file__).with_name("check-cpu-mcp.py"))
cpu_check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cpu_check)


class PipeTransportTest(unittest.TestCase):
    """Launch an actual subprocess without Docker, credentials, or a pool."""

    def peer(self, code):
        return cpu_check.session([sys.executable, "-I", "-u", "-c",
                                  "import json, sys, time\nsys.stdin.buffer.readline()\n" + code])

    def test_split_frame_and_large_reply(self):
        with self.peer(r"""
out = sys.stdout.buffer
out.write(b'{"jsonrpc":"2.0","id":1,"result":')
time.sleep(0.03)
out.write(b'{"protocolVersion":"2025-11-25"}}\r\n')
assert json.loads(sys.stdin.buffer.readline())["method"] == "notifications/initialized"
message = json.loads(sys.stdin.buffer.readline())
assert message["method"] == "tools/list"
out.write(json.dumps({"jsonrpc": "2.0", "id": message["id"],
                      "result": "x" * 150000}).encode() + b"\n")
""") as mcp:
            self.assertEqual(mcp.request("tools/list"), "x" * 150000)
        self.assertEqual(mcp.process.returncode, 0)

    def test_invalid_reply_stops_session_without_printing_contents(self):
        cases = (
            ('sys.stdout.write("private")', "exited"),
            ('print("private" * 100)', "Oversized"),
            ('print(json.dumps({"jsonrpc":"2.0","id":True,"result":"private"}))', "reply id"),
            ('print(json.dumps({"jsonrpc":"1.0","id":1,"result":"private"}))', "version"),
        )
        for code, reason in cases:
            with self.subTest(reason=reason), patch.object(cpu_check, "MAX_REPLY_BYTES", 128):
                with self.assertRaisesRegex(AssertionError, reason) as exc, self.peer(code):
                    self.fail("Invalid handshake was accepted")
                self.assertNotIn("private", str(exc.exception))

    def test_incomplete_frame_has_a_deadline(self):
        with patch.object(cpu_check, "REPLY_TIMEOUT", 0.5):
            with self.assertRaisesRegex(AssertionError, "initialize timed out"), self.peer(
                'sys.stdout.write("{"); time.sleep(15)'
            ):
                self.fail("Partial handshake was accepted")


class CpuMcpHarnessTest(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.job = self.root / "job.json"
        self.job.write_text("{}")
        self.receipt = self.root / "receipt.json"
        self.monitor = self.root / "monitor"
        self.submit = self.root / "submit"
        self.monitor.touch(mode=0o600)
        self.submit.touch(mode=0o600)
        self.launcher = self.root / "desktop-mcp.py"
        self.desktop = ["--desktop-launcher", str(self.launcher),
                        "--monitor-token-file", str(self.monitor)]
        self.env = {"POOL_TOKEN_FILE": str(self.submit), "COMPOSE_PROJECT_NAME": "first",
                    "COMPUTE_POOL_DISPOSABLE": "yes"}

    def run_harness(self, *args):
        argv = ["check-cpu-mcp.py", "--job", str(self.job), "--receipt", str(self.receipt), *args]
        with ExitStack() as stack:
            stack.enter_context(patch.object(sys, "argv", argv))
            stack.enter_context(patch.dict(os.environ, self.env, clear=True))
            check = stack.enter_context(patch.object(cpu_check, "check", return_value={"admitted": 1, "verified_outputs": 1}))
            stack.enter_context(redirect_stdout(io.StringIO()))
            stack.enter_context(redirect_stderr(io.StringIO()))
            cpu_check.main()
        return check.call_args

    def test_installed_commands_match_scopes_and_pairings(self):
        other = self.root / "other"
        other.touch(mode=0o600)
        call = self.run_harness(*self.desktop, "--jobs", "1", "--other-project", "second",
                                "--other-token-file", str(other))
        jobs, monitor, _, _, count = call.args
        self.assertEqual(monitor, [sys.executable, str(self.launcher.resolve())])
        self.assertEqual(jobs, [*monitor, "--jobs"])
        self.assertEqual(count, 1)
        self.assertEqual(call.kwargs["monitor_env"]["POOL_TOKEN_FILE"], str(self.monitor))
        self.assertEqual(call.kwargs["monitor_env"]["COMPOSE_PROJECT_NAME"], "first")
        self.assertEqual(call.kwargs["other_env"]["POOL_TOKEN_FILE"], str(other))
        self.assertEqual(call.kwargs["other_env"]["COMPOSE_PROJECT_NAME"], "second")
        self.assertEqual(json.loads(self.receipt.read_text())["transport"], "paired-docker-desktop")

    def test_desktop_credential_checks_belong_to_the_local_bridge(self):
        # No network access or link traversal in the runner. The bridge must
        # see the original path before enforcing its own platform-specific rules.
        paths = [self.root / "unopened"]
        if os.name == "nt":
            paths.append(Path(r"\\example.invalid\share\token"))
        else:
            link = self.root / "link"
            link.symlink_to(self.monitor)
            paths.append(link)
        original_stat = Path.stat

        def guarded_stat(path, *args, **kwargs):
            self.assertNotIn(path, paths)
            return original_stat(path, *args, **kwargs)

        with patch.object(Path, "stat", guarded_stat):
            for path in paths:
                call = self.run_harness(*self.desktop[:-1], str(path))
                self.assertEqual(call.kwargs["monitor_env"]["POOL_TOKEN_FILE"], str(path))
                self.receipt.unlink()

    def test_native_defaults(self):
        call = self.run_harness()
        self.assertEqual(call.args[:2], (["compute-cli", "mcp"], ["compute-cli", "mcp", "--read-only"]))
        self.assertEqual(call.args[-1], 10)
        self.assertIsNone(call.kwargs["monitor_env"])

    def test_direct_container_support_is_preserved(self):
        call = self.run_harness("--container", "consumer", "--other-container", "observer")
        primary, monitor = call.args[:2]
        self.assertEqual(primary[-3:], ["consumer", "compute-cli", "mcp"])
        self.assertEqual(monitor, [*primary, "--read-only"])
        self.assertEqual(call.kwargs["other_command"][-3:], ["observer", "compute-cli", "mcp"])

    def test_reject_incomplete_credentials_and_excessive_job_count(self):
        for options in (
            ["--desktop-launcher", str(self.launcher)],
            [*self.desktop, "--monitor-token-file", str(self.submit)],
            [*self.desktop, "--monitor-token-file", "monitor"],
            [*self.desktop, "--monitor-token-file", str(self.root / ".." / "monitor")],
            [*self.desktop, "--other-project", "second", "--other-token-file", str(self.monitor)],
            [*self.desktop, "--other-token-file", str(self.submit)],
            [*self.desktop, "--other-project", "second"],
            [*self.desktop, "--other-project", "first", "--other-token-file", str(self.submit)],
            ["--monitor-token-file", str(self.monitor)],
            ["--jobs", "11"],
        ):
            with self.subTest(options=options), self.assertRaises(SystemExit):
                self.run_harness(*options)
            self.assertFalse(self.receipt.exists())

    def test_batch_receipt_must_cover_each_submission(self):
        response = {"total": 1, "accepted": 1, "records": [{"status": "accepted", "result": {"job": "id"}}]}
        self.assertEqual(cpu_check.batch_ids(response, 1), ["id"])
        with self.assertRaisesRegex(AssertionError, "one receipt"):
            cpu_check.batch_ids(response, 10)
        with self.assertRaisesRegex(AssertionError, "admission failed"):
            cpu_check.batch_ids({**response, "accepted": 0}, 1)

    def test_journal_is_private_exclusive_and_required_for_resume(self):
        journal = self.root / "receipt.json.requests.json"
        with self.assertRaises(SystemExit):
            self.run_harness("--resume")
        cpu_check.save_record(journal, {"original": True})
        with self.assertRaises(FileExistsError):
            cpu_check.save_record(journal, {"original": False})
        self.assertEqual(json.loads(journal.read_text()), {"original": True})
        if os.name == "posix":
            self.assertEqual(journal.stat().st_mode & 0o777, 0o600)
        with self.assertRaises(SystemExit):
            self.run_harness()
        call = self.run_harness("--resume")
        self.assertTrue(call.kwargs["resume"])
        self.assertEqual(call.kwargs["journal"], journal)

    def test_owner_only_fails_before_creating_a_session(self):
        quote = {"asset": "owner", "cpu_rate": 0, "gpu_rate": 0, "budget": 0}
        for key, value in (("asset", "contribution"), ("cpu_rate", 1), ("gpu_rate", 1), ("budget", 1)):
            self.job.write_text(json.dumps({"quote": {**quote, key: value}}))
            with self.subTest(key=key), self.assertRaises(SystemExit):
                self.run_harness("--owner-only")
        self.job.write_text(json.dumps({"quote": quote}))
        self.run_harness("--owner-only")

    def test_recovery_refuses_changed_definition_before_connecting(self):
        definition = {"template": "line-stats", "isolation": "runsc-cpu-v1", "resources": {"gpus": 0},
                      "max_start_delay_s": 120, "quote": {"asset": "owner"}}
        batch, _, _ = cpu_check.fixture(definition, ["80500214-ed7a-4aca-97a3-20c51d847b1c"], 180)
        journal = self.root / "requests"
        cpu_check.save_record(journal, cpu_check.batch_record(batch))
        with patch.dict(os.environ, self.env), patch.object(cpu_check, "session") as session:
            with self.assertRaisesRegex(AssertionError, "original job"):
                cpu_check.check([], [], {**definition, "pool": "other"}, 180, 1, journal=journal, resume=True)
            session.assert_not_called()

    def test_incomplete_batch_recovery_only_queries_original_requests(self):
        batch, _, _ = cpu_check.fixture({}, ["first", "second"], 180)
        client = Mock()
        for state in ("unconfirmed", "rejected", "withdrawn"):
            client.call.side_effect = [{"state": "accepted", "job": "one"}, {"state": state}]
            with self.subTest(state=state), self.assertRaisesRegex(AssertionError, "Request 2"):
                cpu_check.recover_ids(client, batch)
            self.assertEqual([call.args for call in client.call.call_args_list],
                             [("pool_submission_status", {"request_id": i}) for i in ("first", "second")])
            client.reset_mock()

    def test_replay_requires_original_account_and_all_job_ids_before_write(self):
        batch, _, _ = cpu_check.fixture({}, ["first", "second"], 180)
        for response in ({"state": "unconfirmed"}, {"state": "accepted", "job": "another"}):
            client = Mock()
            client.call.side_effect = [{"state": "accepted", "job": "one"}, response]
            with self.subTest(response=response), self.assertRaises(AssertionError):
                cpu_check.replay_batch(client, batch, ["one", "two"])
            self.assertEqual([call.args[0] for call in client.call.call_args_list], ["pool_submission_status"] * 2)

    def test_older_job_outside_first_page_uses_checked_detail_without_scanning_history(self):
        batch, _, _ = cpu_check.fixture({}, ["first", "second"], 180)
        client = Mock()
        recent = [{"job": "unrelated", "task_states": {"failed": 1}}, {"job": "two", "task_states": {"leased": 1}}]
        task = {"input": batch["requests"][0]["job"]["tasks"][0], "state": "accepted"}
        definition = {"execution_assurance": "verified-result", "confidentiality": "recipient-encrypted",
                      "max_start_delay_s": 180}
        detail = {"job": "one", "detail": {"definition": definition, "task_count": 1}, "tasks": [task]}
        client.call.side_effect = [recent, detail]
        self.assertEqual(list(cpu_check.batch_progress(client, batch, ["one", "two"], {})),
                         [(0, "one", {"accepted": 1}, task), (1, "two", {"leased": 1}, None)])
        self.assertEqual([call.args for call in client.call.call_args_list],
                         [("pool_list_jobs",), ("pool_job_status", {"job": "one"})])
        client.call.side_effect = [recent, dict(detail, job="unrelated")]
        with self.assertRaisesRegex(AssertionError, "differs"):
            list(cpu_check.batch_progress(client, batch, ["one", "two"], {}))

    def test_accepted_task_must_match_input_and_quote_before_pickup(self):
        batch, _, _ = cpu_check.fixture({"quote": {"budget": 0}}, ["first"], 180)
        request = batch["requests"][0]
        definition = {"quote": {"budget": 0}, "execution_assurance": "verified-result",
                      "confidentiality": "recipient-encrypted", "max_start_delay_s": 180}
        task = {"input": request["job"]["tasks"][0].copy()}
        status = {"job": "one", "detail": {"definition": definition, "task_count": 1}, "tasks": [task]}
        self.assertEqual(cpu_check.checked_task(status, "one", request), task)
        definition["quote"]["budget"] = 1
        with self.assertRaisesRegex(AssertionError, "differs"):
            cpu_check.checked_task(status, "one", request)
        definition["quote"]["budget"] = 0
        task["input"]["input_sha256"] = "a" * 64
        with self.assertRaisesRegex(AssertionError, "differs"):
            cpu_check.checked_task(status, "one", request)


class SettlementReadbackTest(unittest.TestCase):
    def sample(self, paid=False):
        asset = "contribution" if paid else "owner"
        tariff = {"asset": asset, "meter": "cpu-v2" if paid else "cpu-v1", "cpu_rate": 3 if paid else 0,
                  "gpu_rate": 0, "budget": 90}
        limits = {"cpu_millis": 1, "ram_mib": 256, "scratch_mib": 8, "gpus": 0}
        fields = {"resources": limits, "pool": "demo", "isolation": "runsc-cpu-v1",
                  "timeout_s": 240, "max_output_bytes": 1024, "quote": tariff}
        batch, _, _ = cpu_check.fixture({**fields, "template": "line-stats", "template_version": 1},
                                        ["request"], 180)
        definition = batch["requests"][0]["job"]
        manifest = {**fields, "job": "job", "attempt": "attempt", "tenant": "owner", "node": "node",
                    "task": "task", "template": {"kind": "line-stats", "version": 1},
                    "shard": definition["tasks"][0], "gpu_uuids": [], "output": "attempts/owner/attempt/result"}
        payload = json.dumps(manifest)
        summary = {"job": "job", "task": "task", "attempt": "attempt", "node": "node", "status": "accepted",
                   "resources": limits.copy(), "started": "2026-12-01T21:00:00.999999-08:00",
                   "result_available_at": "2026-12-02T05:00:53.000001+00:00",
                   "tariff": tariff.copy(), "cpu_usage_us": 500001, "provider_account": "provider" if paid else "owner",
                   "asset": asset if paid else None, "hold": "settled" if paid else None,
                   "charge": 2 if paid else None, "charge_base_units": "2" if paid else None}
        rows = [{"kind": "dispatch", "evidence": {"authorization": {"purpose": "dispatch", "payload": payload}}},
                {"kind": "execution", "evidence": {}}]
        if paid:
            receipt = {"manifest_sha256": cpu_check.digest(payload.encode()), "provider": "provider",
                       "cpu_us": 500001, "carry_in": 500000, "carry_out": 3, "charge": 2}
            rows.append({"kind": "cpu-settlement", "evidence":
                         {"purpose": "cpu-settlement-v2", "payload": json.dumps(receipt)}})
        return {"summary": summary, "evidence": rows}, "job", {"attempt": "attempt", "cpu_us": 500001}, definition

    def test_assignment_must_match_request_even_with_matching_job_and_charge(self):
        data = self.sample()
        self.assertEqual(cpu_check.verify_settlement(*data)["cpu_millis"], 1)
        dispatch = data[0]["evidence"][0]["evidence"]["authorization"]
        original = json.loads(dispatch["payload"])
        for field, value in (
                ("resources", {**original["resources"], "cpu_millis": 9}),
                ("resources", {**original["resources"], "cpu_millis": True}),
                ("task", "other"), ("shard", {**original["shard"], "input_sha256": "1" * 64}),
                ("template", {"kind": "line-stats", "version": 2}), ("pool", "other"),
                ("isolation", "other"), ("gpu_uuids", ["unexpected"]), ("timeout_s", 241),
                ("max_output_bytes", 1025), ("output", "attempts/owner/other/result")):
            with self.subTest(field=field, value=value):
                dispatch["payload"] = json.dumps({**original, field: value})
                with self.assertRaises(AssertionError):
                    cpu_check.verify_settlement(*data)

    def test_dispatched_hardware_class_must_match_request(self):
        data = self.sample()
        data[-1]["quote"]["hardware_class"] = "cpu-aarch64"
        with self.assertRaisesRegex(AssertionError, "Frozen tariff"):
            cpu_check.verify_settlement(*data)

    def test_trace_separates_cpu_and_elapsed_time_and_matches_allocation(self):
        data = self.sample(paid=True)
        settlement = cpu_check.verify_settlement(*data)
        self.assertEqual((settlement["cpu_us"], settlement["elapsed_us"]), (500001, 52000002))
        for key, value in (("started", "2026-12-01T20:00:00"),
                           ("result_available_at", "2026-12-02T05:00:00+00:00"),
                           ("resources", {**data[-1]["resources"], "cpu_millis": 1000})):
            with self.subTest(key=key):
                changed = self.sample(paid=True)
                changed[0]["summary"][key] = value
                with self.assertRaises(AssertionError):
                    cpu_check.verify_settlement(*changed)

    def test_owner_absence_is_checked_against_trace(self):
        data = self.sample()
        settlement = cpu_check.verify_settlement(*data)
        self.assertEqual((settlement["consumer"], settlement["provider"], settlement["charge_base_units"]),
                         ("owner", "owner", 0))
        for key, value in (("charge", 0), ("charge_base_units", "0"), ("hold", "settled"),
                           ("asset", "contribution"), ("provider_account", "different"), ("cpu_usage_us", 0)):
            with self.subTest(key=key):
                data = self.sample()
                data[0]["summary"][key] = value
                with self.assertRaises(AssertionError):
                    cpu_check.verify_settlement(*data)
        data = self.sample()
        data[0]["evidence"].append({"kind": "cpu-settlement"})
        with self.assertRaisesRegex(AssertionError, "hold or settlement"):
            cpu_check.verify_settlement(*data)

    def test_credit_charge_matches_cpu_usage_carry_and_hold(self):
        data = self.sample(paid=True)
        settlement = cpu_check.verify_settlement(*data)
        self.assertEqual((settlement["cpu_us"], settlement["charge_base_units"], settlement["hold"]),
                         (500001, 2, "settled"))
        for key, value in (("hold", "held"), ("asset", "purchased-usd"), ("charge", 1),
                           ("charge_base_units", "1"), ("status", "awaiting_delivery")):
            with self.subTest(key=key):
                data = self.sample(paid=True)
                data[0]["summary"][key] = value
                with self.assertRaises(AssertionError):
                    cpu_check.verify_settlement(*data)

    def test_dispatch_and_settlement_bind_to_same_terms(self):
        for key, value in (("manifest_sha256", "0" * 64), ("provider", "other"), ("cpu_us", 1),
                           ("carry_out", 4), ("carry_in", -1), ("charge", 0)):
            with self.subTest(key=key):
                data = self.sample(paid=True)
                envelope = data[0]["evidence"][-1]["evidence"]
                envelope["payload"] = json.dumps({**json.loads(envelope["payload"]), key: value})
                with self.assertRaises(AssertionError):
                    cpu_check.verify_settlement(*data)
        data = self.sample(paid=True)
        data[0]["summary"]["tariff"]["cpu_rate"] = 10
        with self.assertRaisesRegex(AssertionError, "Frozen tariff"):
            cpu_check.verify_settlement(*data)


if __name__ == "__main__":
    unittest.main()
