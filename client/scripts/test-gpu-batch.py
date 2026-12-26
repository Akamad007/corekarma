"""Exercise the installed skill's offline batch builder with synthetic data."""

from hashlib import sha256
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from uuid import UUID

TOOL = (
    Path(__file__).resolve().parents[1]
    / ".agents/skills/compute-pool/scripts/gpu-batch.py"
)
tool = runpy.run_path(str(TOOL))


class BatchTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.out = self.root / "batch.json"

    def build(self, *args, success=True):
        result = subprocess.run(
            [
                sys.executable,
                "-IB",
                str(TOOL),
                "--pool",
                "test",
                "--output",
                str(self.out),
                *args,
            ],
            capture_output=True,
            timeout=10,
            env={k: v for k, v in os.environ.items() if not k.startswith("POOL_")},
        )
        self.assertEqual(result.returncode == 0, success, result.stderr)
        if success:
            self.assertFalse(json.loads(result.stdout)["submitted"])
            return json.loads(self.out.read_bytes())["requests"]

    def test_batch_is_bounded_and_never_replaces_existing_ids(self):
        for n in ["0", "-1", "201"]:
            self.build("--demo", n, success=False)
            self.assertFalse(self.out.exists())
        jobs = self.build("--demo", "200")
        self.assertEqual(len(set(UUID(j["request_id"]) for j in jobs)), 200)
        self.assertEqual(
            len(set(j["job"]["tasks"][0]["input_sha256"] for j in jobs)), 200
        )
        if os.name == "posix":
            self.assertEqual(self.out.stat().st_mode & 0o777, 0o600)
        before = self.out.read_bytes()
        self.build("--demo", "10", success=False)
        self.assertEqual(self.out.read_bytes(), before)

    def test_private_text_and_names_stay_out_of_manifest(self):
        path = self.root / "private-name"
        data = b"private-input\n"
        path.write_bytes(data)
        job = self.build("--embeddings", path)[0]["job"]
        self.assertEqual(job["tasks"][0]["input_sha256"], sha256(data).hexdigest())
        self.assertNotIn(b"private-", self.out.read_bytes())
        self.assertEqual(job["quote"]["asset"], "owner")
        self.assertEqual(job["quote"]["budget"], 0)
        self.assertEqual(job["isolation"], "runsc-nvidia-v1")

    def test_rejects_invalid_inputs_and_absent_lan_config(self):
        path = self.root / "bad"
        for value in (b"[true,1]", b"[65536,1]", b"[0,0,0]", b"[]", b"[1,0.0]"):
            path.write_bytes(value)
            self.build("--vector", path, success=False)
        for value in (b"", b"x" * 32769, b"\xff"):
            path.write_bytes(value)
            self.build("--embeddings", path, success=False)
        self.build("--register", "--demo", "1", success=False)
        self.assertFalse(self.out.exists())

    def test_registration_only_calls_put_and_checks_receipt(self):
        token = self.root / "token"
        token.write_bytes(b"test")
        token.chmod(0o600)
        env = dict(
            POOL_URL="https://127.0.0.1:9443",
            POOL_ALLOWED_PRIVATE_PEERS="127.0.0.1",
            POOL_CA=str(token),
            POOL_TOKEN_FILE=str(token),
            POOL_PEER_DIR=str(self.root),
            POOL_COMPUTE_CLI=sys.executable,
        )
        data = b"test\n"

        def put(args, **kwargs):
            self.assertEqual(args[:2], [sys.executable, "put"])
            self.assertEqual(Path(args[2]).read_bytes(), data)
            self.assertEqual(kwargs["env"]["POOL_PUBLIC_PEERS"], "deny")
            return subprocess.CompletedProcess(
                args, 0, json.dumps({"sha256": sha256(data).hexdigest()})
            )

        with (
            patch.dict(os.environ, env, clear=True),
            patch.object(subprocess, "run", side_effect=put),
        ):
            tool["register"]([data])
        with (
            patch.dict(os.environ, env, clear=True),
            patch.object(
                subprocess,
                "run",
                return_value=subprocess.CompletedProcess([], 0, b"{}"),
            ),
        ):
            with self.assertRaisesRegex(ValueError, "receipt"):
                tool["register"]([data])


if __name__ == "__main__":
    unittest.main()
