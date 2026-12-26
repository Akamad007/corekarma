"""Check the installed bridge's credential handling with disposable values."""
import getpass
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import secrets
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location("bridge", Path(__file__).resolve().parents[1] / "desktop-mcp.py")
bridge = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bridge)


class Credentials(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name).resolve() / "monitor access.token"
        self.value = secrets.token_hex(32)
        env = patch.dict(os.environ, POOL_TOKEN_FILE=str(self.path))
        env.start()
        self.addCleanup(env.stop)

    def save(self, value, *, replace=False):
        with (
            patch.object(sys.stdin, "isatty", return_value=True),
            patch.object(getpass, "getpass", return_value=value),
            patch.object(sys, "stdout", io.StringIO()) as output,
            patch.object(bridge.subprocess, "Popen") as docker,
        ):
            bridge.save_token(self.path, replace=replace)
            self.assertNotIn(value, output.getvalue())
            docker.assert_not_called()

    def test_round_trip_no_overwrite(self):
        self.save(self.value)
        original = self.path.read_bytes()
        if os.name == "nt":
            self.assertNotIn(self.value.encode(), original)
        else:
            self.assertEqual(stat.S_IMODE(self.path.stat().st_mode), 0o600)
        self.assertEqual(bridge.read_token(), self.value.encode())
        with self.assertRaisesRegex(ValueError, "unchanged"):
            self.save(secrets.token_hex(32))
        self.assertEqual(self.path.read_bytes(), original)

    def test_replace_preserves_path_and_protection(self):
        self.save(self.value)
        new = secrets.token_hex(32)
        self.save(new, replace=True)
        self.assertEqual(bridge.read_token(), new.encode())
        self.assertEqual(list(self.path.parent.iterdir()), [self.path])
        if os.name == "nt":
            self.assertNotIn(new.encode(), self.path.read_bytes())
        else:
            self.assertEqual(stat.S_IMODE(self.path.stat().st_mode), 0o600)

    def test_replace_refuses_missing_invalid_reused_or_unrelated_target(self):
        with self.assertRaises(ValueError):
            self.save(self.value, replace=True)
        self.save(self.value)
        original = self.path.read_bytes()
        for invalid in ("invalid", self.value):
            with self.assertRaises(ValueError):
                self.save(invalid, replace=True)
        self.path = self.path.rename(self.path.with_suffix(".pem"))
        with self.assertRaisesRegex(ValueError, "non-shared"):
            self.save(secrets.token_hex(32), replace=True)
        self.assertEqual(self.path.read_bytes(), original)
        self.path = self.path.rename(self.path.with_suffix(".token"))
        self.path.write_bytes(b"other data")
        with self.assertRaises(ValueError):
            self.save(secrets.token_hex(32), replace=True)
        self.assertEqual(self.path.read_bytes(), b"other data")

    def test_interrupted_write_or_replace_cleans_only_own_stage(self):
        self.save(self.value)
        original = self.path.read_bytes()
        for operation in ("fsync", "replace"):
            with patch.object(os, operation, side_effect=OSError), self.assertRaises(OSError):
                self.save(secrets.token_hex(32), replace=True)
            self.assertEqual(list(self.path.parent.iterdir()), [self.path])
            self.assertEqual(self.path.read_bytes(), original)
        pending = self.path.with_name(f".{self.path.name}.pending")
        pending.write_bytes(b"concurrent")
        with self.assertRaisesRegex(ValueError, "pending"):
            self.save(secrets.token_hex(32), replace=True)
        self.assertEqual(pending.read_bytes(), b"concurrent")
        self.assertEqual(self.path.read_bytes(), original)

    def test_concurrent_change_during_entry_is_preserved(self):
        self.save(self.value)
        winner = secrets.token_hex(32)

        def race(_prompt):
            self.save(winner, replace=True)
            return secrets.token_hex(32)

        with (
            patch.object(sys.stdin, "isatty", return_value=True),
            patch.object(getpass, "getpass", side_effect=race),
            self.assertRaisesRegex(ValueError, "changed during entry"),
        ):
            bridge.save_token(self.path, replace=True)
        self.assertEqual(bridge.read_token(), winner.encode())
        self.assertEqual(list(self.path.parent.iterdir()), [self.path])

    def test_replace_rejects_hard_links(self):
        self.save(self.value)
        os.link(self.path, self.path.with_suffix(".copy"))
        with self.assertRaises(ValueError):
            self.save(secrets.token_hex(32), replace=True)

    def test_no_noninteractive_or_invalid_save(self):
        with patch.object(sys.stdin, "isatty", return_value=False), self.assertRaisesRegex(ValueError, "interactive"):
            bridge.save_token(self.path)
        with self.assertRaisesRegex(ValueError, "scoped"):
            self.save("not a token")
        self.assertFalse(self.path.exists())

    def test_fallback_echo_is_forbidden(self):
        with (
            patch.object(sys.stdin, "isatty", return_value=True),
            patch.object(getpass, "getpass", side_effect=getpass.GetPassWarning()),
            self.assertRaisesRegex(ValueError, "hidden"),
        ):
            bridge.save_token(self.path)
        self.assertFalse(self.path.exists())

    def test_docker_search_requires_absolute_paths_and_exact_executable(self):
        root = self.path.parent
        name = "docker.exe" if os.name == "nt" else "docker"
        with (
            patch.dict(os.environ, PATHEXT=".CMD;.BAT;.EXE"),
            patch.object(bridge, "output") as execute,
        ):
            (root / "docker.cmd").touch(mode=0o700)
            with self.assertRaisesRegex(ValueError, "absolute path"):
                bridge.local_docker({"PATH": str(root)})
            candidate = root / name
            candidate.touch(mode=0o700)
            for path in ("", ".", "./tools", str(root / ".." / root.name)):
                with self.subTest(path=path), self.assertRaisesRegex(ValueError, "absolute path"):
                    bridge.local_docker({"PATH": path})
            execute.assert_not_called()
            endpoint = "npipe:////./pipe/dockerDesktopLinuxEngine" if os.name == "nt" else "unix:///tmp/docker.sock"
            execute.return_value = endpoint
            env = {"PATH": os.pathsep.join([".", str(root)]), "DOCKER_CONTEXT": "example"}
            self.assertEqual(bridge.local_docker(env), [str(candidate), "--host", endpoint])
            self.assertEqual(execute.call_args.args[0][0], str(candidate))
            self.assertNotIn("DOCKER_CONTEXT", env)
            self.assertEqual(env["DOCKER_HOST"], endpoint)

    def test_credential_frame_and_large_request_through_real_stdio(self):
        self.save(self.value)
        ca = self.path.with_suffix(".pem")
        ca.write_bytes(b"test-ca")
        request = json.dumps({"request": "abc" * 50000}, separators=(",", ":")).encode() + b"\n"
        env = {**os.environ, "POOL_CA": str(ca), "POOL_URL": "https://coordinator.invalid",
               "COMPOSE_PROJECT_NAME": "desktop", "OPENAI_API_KEY": "unrelated"}
        for mode in ("monitor", "jobs"):
            with self.subTest(mode=mode):
                result = subprocess.run([sys.executable, "-B", __file__, "--pipe-fixture", mode],
                                        env=env, input=request, capture_output=True, timeout=20)
                self.assertNotIn(self.value.encode(), result.stdout + result.stderr)
                self.assertEqual(result.returncode, 0, "Desktop transport fixture failed")
                self.assertEqual(result.stdout, request)

    @unittest.skipIf(os.name == "nt", "POSIX file permissions")
    def test_read_rejects_public_file_and_symlink(self):
        self.save(self.value)
        self.path.chmod(0o644)
        with self.assertRaisesRegex(ValueError, "owner-only"):
            bridge.read_token()
        with self.assertRaisesRegex(ValueError, "owner-only"):
            self.save(secrets.token_hex(32), replace=True)
        self.path.chmod(0o600)
        self.path.parent.chmod(0o770)
        with self.assertRaisesRegex(ValueError, "non-shared"):
            self.save(secrets.token_hex(32), replace=True)
        self.path.parent.chmod(0o700)
        link = self.path.with_suffix(".link")
        link.symlink_to(self.path)
        with patch.dict(os.environ, POOL_TOKEN_FILE=str(link)), self.assertRaises(ValueError):
            bridge.read_token()

    @unittest.skipUnless(os.name == "nt", "requires native Windows DPAPI")
    def test_windows_refuses_plaintext_corruption_and_network_paths(self):
        self.save(self.value)
        protected = self.path.read_bytes()
        for invalid in (self.value.encode(), protected[:20], b"x" * (bridge.MAX_TOKEN_BLOB + 1)):
            self.path.write_bytes(invalid)
            with self.assertRaises(ValueError):
                bridge.read_token()
        for path in (r"\\example.invalid\share\token", r"C:\local\token:stream", r"\\.\pipe\token"):
            with patch.dict(os.environ, POOL_TOKEN_FILE=path), self.assertRaisesRegex(ValueError, "fixed local"):
                bridge.read_token()


def pipe_fixture(jobs):
    """Run the bridge with synthetic inspection results and a real child pipe."""
    endpoint = "npipe:////./pipe/dockerDesktopLinuxEngine" if os.name == "nt" else "unix:///tmp/docker.sock"
    engine = [sys.executable, "--host", endpoint]
    container = "a" * 64
    token = bridge.read_token()
    image = "sha256:" + "b" * 64
    popen = subprocess.Popen

    def child(command, *, env, cwd, stdin):
        if (command[:4] != [*engine, "exec"] or container not in command or ("--jobs" in command) != jobs
                or any(token in os.fsencode(arg) for arg in command) or set(env) - bridge.DOCKER_ENV - {"COMPOSE_DISABLE_ENV_FILE"}
                or env.get("COMPOSE_DISABLE_ENV_FILE") != "1" or cwd != bridge.KIT):
            raise RuntimeError("Unexpected child invocation")
        # Verify the first frame without echoing it. The reply only contains the request.
        code = """
import json, sys, hashlib
config = json.loads(sys.stdin.buffer.readline())
if (config.get("url") != "https://coordinator.invalid" or config.get("ca") != "test-ca"
        or hashlib.sha256(config["token"].encode()).hexdigest() != sys.argv[1]):
    sys.exit(3)
sys.stdout.buffer.write(sys.stdin.buffer.read())
"""
        return popen([sys.executable, "-I", "-c", code, hashlib.sha256(token).hexdigest()],
                     env=env, cwd=cwd, stdin=stdin)

    with (
        tempfile.TemporaryDirectory() as directory,
        patch.object(bridge, "KIT", Path(directory)),
        patch.object(bridge, "docker_executable", return_value=sys.executable),
        patch.object(bridge, "output", side_effect=[endpoint, container[:12], f"{container} {image}", "amd64"]),
        patch.object(subprocess, "Popen", side_effect=child),
        patch.dict(os.environ, COMPOSE_ENV_FILES=""),
    ):
        ids = bridge.KIT / "dist/docker/client-linux-amd64.ids"
        ids.parent.mkdir(parents=True)
        ids.write_text(image)
        return bridge.run(jobs)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--pipe-fixture"]:
        sys.exit(pipe_fixture(sys.argv[2] == "jobs"))
    unittest.main()
