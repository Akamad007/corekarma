#!/usr/bin/env python3
"""Offline tests for the diagnostic's safety checks. These do not exercise CUDA."""
from contextlib import nullcontext
import importlib.util
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import Mock, patch

SCRIPT = Path(__file__).with_name("check-gpu-cuda.py")
spec = importlib.util.spec_from_file_location("cuda_check", SCRIPT)
cuda = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cuda)


class Diagnostics(unittest.TestCase):
    def test_rejects_out_of_bounds_before_hardware_query(self):
        for duration in ("-1", "0", "901", "1.5"):
            with self.subTest(duration=duration), patch.object(sys, "stderr"), patch.object(
                sys, "argv", [str(SCRIPT), "--gpu", "GPU-12345678-1234-1234-1234-123456789012",
                              "--soak-seconds", duration]
            ), patch.object(subprocess, "check_output") as query:
                with self.assertRaises(SystemExit) as raised:
                    cuda.main()
                self.assertEqual(raised.exception.code, 2)
                query.assert_not_called()

    def test_requires_exactly_one_matching_compute_process(self):
        for pids in ("", "43", "42\n43", "[Unknown]"):
            with self.subTest(pids=pids), patch.object(cuda, "query", return_value=pids):
                with self.assertRaises(RuntimeError):
                    cuda.check_device("selected", 42)

    def test_heat_display_and_missing_health_stop_run(self):
        for state in ("Enabled,25,50", "Disabled,78,12", "Disabled,N/A,33", "Disabled,-1,99"):
            with self.subTest(state=state), patch.object(cuda, "query", side_effect=["42", state]):
                with self.assertRaises((ValueError, RuntimeError)):
                    cuda.check_device("selected", 42)

    def test_device_query_failure_is_terminal(self):
        with patch.object(cuda, "query", side_effect=subprocess.TimeoutExpired("fixture", 2)):
            with self.assertRaises(subprocess.TimeoutExpired):
                cuda.check_device("selected", 42)

    def test_missing_utilization_stays_unknown(self):
        for invalid in ("N/A", "101", "-1", ""):
            with self.subTest(value=invalid), patch.object(
                cuda, "query", side_effect=["42", "Disabled,40," + invalid]
            ):
                self.assertEqual(cuda.check_device("selected", 42), (40, None))

    def test_weighted_totals_count_only_observed_intervals(self):
        rows = [{"offset_us": 100, "interval_us": 100, "gpu_percent": None},
                {"offset_us": 400, "interval_us": 300, "gpu_percent": 0},
                {"offset_us": 507, "interval_us": 107, "gpu_percent": 33}]
        missing = cuda.summarize("test", 0, rows[:1])
        self.assertIsNone(missing["estimated_active_pct_us"])
        self.assertEqual(cuda.summarize("test", 0, rows[:2])["estimated_active_pct_us"], 0)
        summary = cuda.summarize("test", 0, rows)
        self.assertEqual(summary["estimated_active_pct_us"], 3531)
        self.assertEqual(summary["covered_us"], 407)
        self.assertEqual(summary["unknown_us"], 100)

    def run_step(self, result):
        fixture = Mock()
        fixture.inference_mode.return_value = nullcontext()
        with patch.object(cuda, "check_device", return_value=(35, 99)), patch.object(
            cuda.time, "monotonic_ns", side_effect=[0, 10, 1_100_000_000, 2_500_000_000]
        ):
            return cuda.soak("selected", 1, Mock(return_value=result), fixture)

    def test_stale_snapshot_cannot_fill_stalled_interval(self):
        n = cuda.ELEMENTS
        summary = self.run_step({"device": "cuda", "elements": n, "sum": n*(n-3)})
        self.assertEqual(summary["checks"], 1)
        self.assertEqual(summary["unknown_us"], 2_500_000)
        self.assertIsNone(summary["estimated_active_pct_us"])

    def test_bad_result_aborts(self):
        with self.assertRaises(AssertionError):
            self.run_step({"device": "cuda", "elements": cuda.ELEMENTS, "sum": 1})


if __name__ == "__main__":
    unittest.main()
