"""Offline rejection tests. These never execute a CUDA operation."""

import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch
from types import SimpleNamespace
import stat
import uuid

spec = importlib.util.spec_from_file_location(
    "program", Path(__file__).with_name("program.py")
)
program = importlib.util.module_from_spec(spec)
spec.loader.exec_module(program)


class Admission(unittest.TestCase):
    def test_checked_torch_uuid_formats(self):
        device = uuid.UUID("00000000-0000-4000-8000-000000000001")
        assignment = f"GPU-{device}"
        for value in (device, str(device), assignment, device.bytes):
            program.require_device(assignment, value)

    def test_no_implicit_or_wrong_device(self):
        device = "00000000-0000-4000-8000-000000000001"
        other = "00000000-0000-4000-8000-000000000002"
        for assignment in (
            None,
            "",
            "0",
            "all",
            device,
            f"MIG-{device}",
            f"GPU-{uuid.UUID(int=0)}",
        ):
            with self.subTest(assignment=assignment), self.assertRaises(ValueError):
                program.require_device(assignment, device)
        for value in (None, "", f"MIG-{device}", other):
            with self.subTest(observed=value), self.assertRaises(RuntimeError):
                program.require_device(f"GPU-{device}", value)

    def test_only_typed_allocation_failure_uses_reserved_exit(self):
        def fail():
            raise MemoryError("CUDA out of memory. Tried to allocate")

        with self.assertRaises(SystemExit) as raised:
            program.checked_run(fail, MemoryError)
        self.assertEqual(raised.exception.code, 86)
        with self.assertRaises(MemoryError):
            program.checked_run(fail, RuntimeError)

        def host_failure():
            raise MemoryError("CPU allocator failed")

        with self.assertRaises(MemoryError):
            program.checked_run(host_failure, MemoryError)

    def test_sandbox_metadata_checks(self):
        card = SimpleNamespace(
            name="nvidia1", lstat=lambda: SimpleNamespace(st_mode=stat.S_IFCHR)
        )
        with (
            patch.object(program, "os") as env,
            patch.object(Path, "iterdir", return_value=[card]) as devices,
            patch.object(
                Path, "read_text", return_value="header\nheader\nlo: 0"
            ) as net,
        ):
            env.geteuid.return_value = env.getegid.return_value = 65532
            env.statvfs.return_value.f_flag = env.ST_RDONLY = 1
            env.path.lexists.return_value = False
            program.require_sandbox()
            for cards in ([], [card, card], [Path("/dev/nvidiactl")]):
                devices.return_value = cards
                with self.assertRaisesRegex(RuntimeError, "single NVIDIA"):
                    program.require_sandbox()
            devices.return_value = [card]
            for links in ("", "header\nheader\neth0: 0"):
                net.return_value = links
                with self.assertRaisesRegex(RuntimeError, "network"):
                    program.require_sandbox()
            env.path.lexists.side_effect = lambda path: path == "/run/docker.sock"
            with self.assertRaisesRegex(RuntimeError, "host interface"):
                program.require_sandbox()
            env.statvfs.return_value.f_flag = 0
            with self.assertRaisesRegex(RuntimeError, "writable"):
                program.require_sandbox()
            env.geteuid.return_value = 0
            with self.assertRaisesRegex(RuntimeError, "identity"):
                program.require_sandbox()

    def test_invalid_inputs_rejected_before_cuda(self):
        for data in (b"", b"[true,1]", b"[-65536,0]", b"[0,0,0]", b'[0,"hello"]'):
            with self.subTest(data=data), self.assertRaises(ValueError):
                program.vector_add(data, 1, 0)
        for count, seed in ((0, 1), (1048577, 1), (1, -1), (1, 2**32)):
            with self.subTest(count=count, seed=seed), self.assertRaises(ValueError):
                program.vector_add(b"[0,0]", count, seed)


if __name__ == "__main__":
    unittest.main()
