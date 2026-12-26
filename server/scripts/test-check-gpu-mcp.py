"""Offline tests of the GPU MCP receipt checker, with no compute or networking."""

import copy
from contextlib import nullcontext
import json
import os
from pathlib import Path
import runpy
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch, Mock
import uuid

checker = runpy.run_path(str(Path(__file__).with_name("check-gpu-mcp.py")))
digest = checker["digest"]


class GpuEvidence(unittest.TestCase):
    def test_single_gpu_receipt_passes_one_attempt_to_trace_verifier(self):
        job, attempt = str(uuid.uuid4()), str(uuid.uuid4())
        receipt = {"job": job, "attempt": attempt}
        mcp = Mock()

        def call(name, params):
            if name == "pool_register_text":
                return {"sha256": digest(params["text"].encode())}
            if name == "pool_submission_status":
                return {"state": "accepted", "job": job}
            self.assertEqual(name, "pool_submit_batch")
            self.assertEqual(params["batch"]["requests"][0]["job"]["gpu_vram_mib"], 10240)
            return {
                "accepted": 1,
                "total": 1,
                "records": [{"status": "accepted", "result": {"job": job}}],
            }

        mcp.call.side_effect = call
        with (
            tempfile.TemporaryDirectory() as directory,
            patch.dict(
                os.environ,
                COMPUTE_POOL_DISPOSABLE="yes",
                POOL_NETWORK_SCOPE="private-lan",
                POOL_PUBLIC_PEERS="deny",
            ),
            patch.dict(checker["helpers"], session=lambda command: nullcontext(mcp)),
            patch.dict(checker["run"].__globals__, collect=lambda *args: receipt),
        ):
            args = SimpleNamespace(
                gpu="GPU-" + str(uuid.uuid4()),
                second_gpu=None,
                pool="demo",
                receipt=Path(directory) / "receipt.json",
                cli="compute-cli",
                resume=False,
                vram_mib=10240,
                jobs=None,
            )
            checker["run"](args)
            self.assertEqual(json.loads(args.receipt.read_bytes())["attempt"], attempt)

    def test_staged_review_covers_the_real_smoke_job(self):
        validate = checker["require_review_limits"]
        job = checker["example"]("demo", str(uuid.uuid4()))[0]["requests"][0]["job"]
        image = "127.0.0.1:5001/pool/vector@sha256:" + "a" * 64
        template = {
            "kind": job["template"],
            "version": job["template_version"],
            "image": image,
            "timeout_s": job["timeout_s"],
            "output_bytes": job["max_output_bytes"],
            "max": job["resources"],
        }

        def envelope(data):
            return {"purpose": "catalog", "payload": json.dumps(data)}

        validate(envelope(template), image)
        for changes in (
            {"image": image[:-1] + "b"},
            {"version": template["version"] + 1},
            {"timeout_s": template["timeout_s"] - 1},
            {"output_bytes": template["output_bytes"] - 1},
            {"max": template["max"] | {"ram_mib": 256}},
        ):
            with self.subTest(changes=changes), self.assertRaises(AssertionError):
                validate(envelope(template | changes), image)

    def test_parallel_allocations_require_two_distinct_cards_on_same_node(self):
        first, second = ["GPU-" + str(uuid.uuid4()) for _ in range(2)]
        rows = [
            dict(
                node_sha256="same",
                gpu_sha256=digest(device.encode()),
                started_ms=start,
                allocated_us=2000000,
                attempt=f"a{start}",
                job=f"j{start}",
                charge=0,
            )
            for device, start in ((second, 10000), (first, 11000))
        ]
        verify = checker["parallel_receipt"]
        self.assertEqual(
            verify(rows, [first, second])["reported_overlap_min_us"], 999000
        )
        for field in ("job", "attempt", "gpu_sha256"):
            with self.subTest(field=field), self.assertRaises(AssertionError):
                verify([rows[0], rows[1] | {field: rows[0][field]}], [first, second])
        for change in (
            dict(node_sha256="elsewhere"),
            dict(started_ms=12000),
            dict(started_ms=11999),
        ):
            with self.subTest(change=change), self.assertRaises(AssertionError):
                verify([rows[0], rows[1] | change], [first, second])

    def test_serial_receipts_require_a_measured_gap_on_the_selected_card(self):
        rows = [
            dict(node_sha256="same", gpu_sha256=digest(self.device.encode()),
                 started_ms=start, allocated_us=1_000_000, attempt=str(start),
                 job=str(start), charge=0)
            for start in (20_000, 10_000, 30_000)
        ]
        verify = checker["serial_receipt"]
        self.assertEqual(verify(rows, self.device)["reported_cooldown_min_us"], 8_999_000)
        rows[0]["started_ms"] = 15_999
        with self.assertRaisesRegex(AssertionError, "Five-second gap"):
            verify(rows, self.device)

    def test_two_requests_reconnect_without_submitting_again(self):
        # Transport orchestration only. Interrupt before any output or hardware claim.
        calls = []
        requests = {}

        def call(name, data):
            calls.append(name)
            if name == "pool_register_text":
                return {"sha256": digest(data["text"].encode())}
            if name == "pool_submit_batch":
                batch = data["batch"]["requests"]
                self.assertEqual(
                    len({r["job"]["tasks"][0]["input_sha256"] for r in batch}), 2
                )
                self.assertEqual(
                    len({r["job"]["tasks"][0]["parameters"]["seed"] for r in batch}), 2
                )
                requests.update((r["request_id"], str(uuid.uuid4())) for r in batch)
                return {
                    "total": 2,
                    "accepted": 2,
                    "records": [
                        {"status": "accepted", "result": {"job": job}}
                        for job in requests.values()
                    ],
                }
            if name == "pool_submission_status":
                return {"state": "accepted", "job": requests[data["request_id"]]}
            self.assertEqual(name, "pool_job_status")
            raise ConnectionError("test interruption")

        mcp = Mock()
        mcp.call.side_effect = call
        with (
            tempfile.TemporaryDirectory() as directory,
            patch.dict(
                os.environ,
                COMPUTE_POOL_DISPOSABLE="yes",
                POOL_NETWORK_SCOPE="private-lan",
                POOL_PUBLIC_PEERS="deny",
            ),
            patch.dict(checker["helpers"], session=lambda command: nullcontext(mcp)),
        ):
            args = SimpleNamespace(
                gpu="GPU-" + str(uuid.uuid4()),
                second_gpu="GPU-" + str(uuid.uuid4()),
                pool="demo",
                receipt=Path(directory) / "receipt.json",
                cli="compute-cli",
                resume=False,
                vram_mib=10240,
                jobs=None,
            )
            for resume in (False, True):
                args.resume = resume
                with self.assertRaises(ConnectionError):
                    checker["run"](args)
                self.assertFalse(args.receipt.exists())
            args.vram_mib = 4096
            with self.assertRaises(AssertionError):
                checker["run"](args)
            args.vram_mib = 10240
            args.second_gpu = "GPU-" + str(uuid.uuid4())
            with self.assertRaises(AssertionError):
                checker["run"](args)
        self.assertEqual(calls.count("pool_submit_batch"), 1)
        self.assertEqual(calls.count("pool_register_text"), 2)
        self.assertEqual(calls.count("pool_job_status"), 2)

    def setUp(self):
        self.device = "GPU-" + str(uuid.uuid4())
        batch, text, expected = checker["example"]("demo", str(uuid.uuid4()))
        self.job = batch["requests"][0]["job"]
        self.assertEqual(digest(text.encode()), self.job["tasks"][0]["input_sha256"])
        self.assertEqual(expected["sum"], 1048576 * 1048590)
        self.gpu = {
            "uuid": self.device,
            "allocated_us": 3000000,
            "covered_us": 1000000,
            "active_pct_us": 31000000,
            "intervals": [{"us": 1000000, "pct": 31}, {"us": 2000000, "pct": None}],
        }

    def test_gap_and_wrong_device(self):
        verify = checker["verify_meter"]
        self.assertEqual(verify(self.gpu, self.device)["unknown_us"], 2000000)
        with self.assertRaises(AssertionError):
            verify(self.gpu, "GPU-other")
        self.gpu["intervals"][1]["pct"] = 0
        with self.assertRaises(AssertionError):
            verify(self.gpu, self.device)

    def test_accepted_output_waits_for_both_peer_reports(self):
        complete = {"confirmation": {"id": 1}, "source_admission": {"id": 2}, "source_report": {"id": 3}}
        input_row = complete | {"kind": "input"}
        output_row = complete | {"kind": "encrypted_result"}
        ready = checker["peer_evidence_recorded"]
        self.assertFalse(ready({"transfers": [input_row]}))
        self.assertFalse(ready({"transfers": [input_row, output_row | {"source_report": None}]}))
        self.assertTrue(ready({"transfers": [input_row, output_row]}))

    def test_trace_must_identify_the_same_free_attempt(self):
        m = dict(
            self.job,
            template={"kind": "vector-add", "version": 1},
            shard=self.job["tasks"][0],
            gpu_uuids=[self.device],
            job="job",
            attempt="attempt",
            tenant="owner",
            node="node",
            task="task",
            fence=1,
        )
        dispatch = {"purpose": "dispatch", "payload": json.dumps(m)}
        receipt = {
            "attempt": "attempt",
            "fence": 1,
            "gpu": self.gpu,
            "cpu_us": 80,
            "output_sha256": "hash",
        }
        task = {
            "task": "task",
            "attempt": "attempt",
            "receipt": receipt,
            "output_sha256": "hash",
        }
        execution = {
            "purpose": "supervisor-execution-v1",
            "payload": json.dumps(
                {
                    "manifest_sha256": digest(dispatch["payload"].encode()),
                    "finish": receipt,
                }
            ),
        }
        trace = {
            "summary": {
                "job": "job",
                "attempt": "attempt",
                "node": "node",
                "status": "accepted",
                "cpu_usage_us": 80,
                "tariff": self.job["quote"],
                "hold": None,
                "charge": None,
                "provider_account": "owner",
                "asset": None,
                "charge_base_units": None,
            },
            "evidence": [
                {"kind": "dispatch", "evidence": {"authorization": dispatch}},
                {"kind": "execution", "evidence": execution},
            ],
        }

        def verify(data):
            return checker["verify_trace"](data, task, "job", self.job, self.device)

        self.assertEqual(verify(trace)["estimated_active_pct_us"], 31000000)
        for field, value in (
            ("charge", 1),
            ("node", "wrong"),
            ("status", "leased"),
            ("provider_account", "other"),
        ):
            altered = copy.deepcopy(trace)
            altered["summary"][field] = value
            with self.assertRaises(AssertionError):
                verify(altered)
        receipt["gpu"]["allocated_us"] += 1
        with self.assertRaises(AssertionError):
            verify(trace)


if __name__ == "__main__":
    unittest.main()
