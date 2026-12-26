"""Offline tests of the installed-client checker. No real tokens or Docker."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).with_name("check-docker-mcp.py")
spec = importlib.util.spec_from_file_location("checker", SCRIPT)
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)


class DesktopCheck(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.job = self.root / "job.json"
        self.owner = {
            "template": "line-stats", "template_version": 1, "isolation": "runsc-cpu-v1",
            "concurrency": 1, "retries": 0, "quote": dict(checker.OWNER_QUOTE),
            "tasks": [{"parameters": {"kind": "line-stats"}, "input_sha256": "0" * 64}],
        }

    def test_optimized_interpreter_refuses_paid_job_before_starting_launcher(self):
        (self.root / "desktop-mcp.py").write_text(
            "from pathlib import Path\nPath(__file__).with_name('called').touch()\n", encoding="ascii")
        self.owner["quote"].update(asset="contribution", budget=10)
        self.job.write_text(json.dumps(self.owner), encoding="ascii")
        result = subprocess.run([
            sys.executable, "-O", "-B", SCRIPT, "--kit", self.root, "--fixture-job", self.job,
            "--jobs-token-file", self.root / "missing.token",
        ], env=dict(os.environ, COMPUTE_POOL_DISPOSABLE="yes"), capture_output=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"zero-budget", result.stderr)
        self.assertFalse((self.root / "called").exists())
        self.assertEqual(result.stdout, b"")

    def test_fixture_substitutes_only_the_synthetic_input(self):
        self.job.write_bytes(json.dumps(self.owner).encode())
        self.assertEqual(checker.fixture(self.job)["tasks"][0]["input_sha256"], checker.DIGEST)
        for change in (dict(retries=1), dict(tasks=self.owner["tasks"] * 2),
                       dict(quote=dict(checker.OWNER_QUOTE, budget=False)),
                       dict(quote=dict(checker.OWNER_QUOTE, cpu_rate=1))):
            self.job.write_bytes(json.dumps({**self.owner, **change}).encode())
            with self.assertRaises(checker.CheckFailed):
                checker.fixture(self.job)
        self.job.write_bytes(b'{"quote":{},' + json.dumps(self.owner).encode()[1:])
        with self.assertRaisesRegex(checker.CheckFailed, "Duplicate"):
            checker.fixture(self.job)

    def launch(self, code=0, stdout=b"", stderr=b"", **options):
        result = subprocess.CompletedProcess([], code, stdout, stderr)
        with patch.object(subprocess, "run", return_value=result):
            return checker.session(self.root, [], **options)

    def test_denial_needs_exact_failure_no_output_and_correct_exit(self):
        refused = b"Error: MCP session failed (desktop_scope)\r\n"
        self.launch(1, stderr=refused, deny="desktop_scope")
        for code, out, err in [(1, b"", b"Docker offline"), (1, b"", b""),
                               (0, b"", refused), (1, b"{}", refused), (125, b"", refused),
                               (1, b"", refused.replace(b"scope", b"unreachable"))]:
            with self.assertRaises(checker.CheckFailed):
                self.launch(code, out, err, deny="desktop_scope")
        with self.assertRaises(checker.CheckFailed):
            self.launch(1, stderr=refused, deny="desktop_binding")

    def test_utf8_and_exact_json_rpc_responses(self):
        init = json.dumps({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": checker.PROTOCOL}}).encode()
        second = '{"jsonrpc":"2.0","id":2,"result":{"name":"処理\u2028件"}}'.encode()
        valid = init + b"\n" + second
        self.assertEqual(self.launch(stdout=valid)[2]["result"]["name"], "処理\u2028件")
        for bad in (init, valid + b"\n" + second, valid.replace(b'"id":2', b'"id":2,"id":2'),
                    valid.replace(b'"id": 1', b'"id":true'), valid.replace(b'"id":2', b'"id":3')):
            with self.assertRaises(checker.CheckFailed):
                self.launch(stdout=bad)

    def test_private_messages_stay_out_of_diagnostics(self):
        with self.assertRaises(checker.CheckFailed) as failed:
            self.launch(1, stderr=b"sensitive diagnostic")
        self.assertNotIn("sensitive", str(failed.exception))
        with self.assertRaises(checker.CheckFailed) as rejected:
            checker.payload({"result": {"isError": True, "content": [{"text": "sensitive job"}]}})
        self.assertNotIn("sensitive", str(rejected.exception))

    def test_read_only_annotation_does_not_authorize_output_access_or_payments(self):
        groups = checker.documented_tools()
        monitor = groups["Monitor"]
        jobs = monitor | groups["Jobs"]

        def tools(names, *extra):
            entries = [{"name": name, "annotations": {"readOnlyHint": True}}
                       for name in (*names, *extra)]
            return {2: {"result": {"tools": entries}}}

        self.assertEqual(checker.permissions(tools(monitor), jobs=False), len(monitor))
        checker.permissions(tools(jobs), jobs=True)
        for tool in ("pool_machine_status", "pool_payment_onboard", "pool_get_saved_output",
                     "pool_read_output_chunk", "pool_list_jobs", "pool_schedule_edit", "pool_new_tool"):
            with self.subTest(tool=tool), self.assertRaises(checker.CheckFailed):
                checker.permissions(tools(monitor, tool), jobs=False)
        for reply in (tools(jobs, "pool_payment_operation"), tools(jobs, "pool_extra"),
                      tools(jobs - {"pool_copy_job"})):
            with self.assertRaises(checker.CheckFailed):
                checker.permissions(reply, jobs=True)
        with self.assertRaises(checker.CheckFailed):
            checker.permissions(tools(monitor - {"pool_quote"}), jobs=False)
        unsafe = tools(monitor)
        unsafe[2]["result"]["tools"][0]["annotations"]["readOnlyHint"] = False
        with self.assertRaises(checker.CheckFailed):
            checker.permissions(unsafe, jobs=False)

    def test_documentation_must_resolve_each_tool_to_one_session(self):
        from command_guide import tool_groups

        row = "| Monitor | `pool_quote` | Review cap |"
        for extra in (row, row.replace("Monitor", "Jobs"), row.replace("Monitor", "Unknown")):
            with self.assertRaises(ValueError):
                tool_groups(row + "\n" + extra)


if __name__ == "__main__":
    unittest.main()
