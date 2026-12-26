"""Regression checks for first start, recovery, and refusal before Docker startup."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INIT = [sys.executable, str(ROOT / "scripts/init-local.py")]


class Credentials(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.password = self.home / ".local/postgres-password"
        self.settings = self.home / ".local/database.env"

    def test_container_mounts_are_separate_private_and_stable(self):
        publisher = self.home / "publisher.pub"
        publisher.write_text("a" * 64)
        command = [*INIT, "--container-publisher", str(publisher)]
        result = subprocess.run(command, cwd=self.home, capture_output=True, timeout=5, check=True)
        self.assertEqual(result.stdout + result.stderr, b"")
        directory = self.home / ".local/container"
        password = directory / "postgres-password"
        key = directory / "publisher.pub"
        original = password.read_bytes()
        self.assertRegex(original, rb"^[0-9a-f]{64}\n$")
        self.assertEqual(directory.stat().st_mode & 0o777, 0o700)
        runtime = directory / "runtime-password"
        derived = runtime.read_bytes()
        self.assertRegex(derived, rb"^[0-9a-f]{64}\n$")
        self.assertNotEqual(original, derived)
        for file in (password, key, runtime):
            self.assertEqual(file.stat().st_mode & 0o777, 0o444)
        self.assertFalse(self.password.exists())
        self.assertFalse(self.settings.exists())
        subprocess.run(command, cwd=self.home, capture_output=True, timeout=5, check=True)
        self.assertEqual(password.read_bytes(), original)

        runtime.unlink()  # Older backups only have the owner password.
        subprocess.run(command, cwd=self.home, check=True, timeout=5)
        self.assertEqual(runtime.read_bytes(), derived)
        runtime.unlink()
        runtime.write_bytes(original)
        runtime.chmod(0o444)
        refused = subprocess.run(command, cwd=self.home, capture_output=True, timeout=5)
        self.assertNotEqual(refused.returncode, 0)
        self.assertNotIn(original.strip(), refused.stdout + refused.stderr)
        runtime.unlink()
        publisher.write_text("b" * 64)
        refused = subprocess.run(command, cwd=self.home, capture_output=True, timeout=5)
        self.assertNotEqual(refused.returncode, 0)
        self.assertEqual(key.read_bytes(), b"a" * 64 + b"\n")
        self.assertNotIn(original.strip(), refused.stdout + refused.stderr)

        publisher.write_text("a" * 64)
        directory.chmod(0o755)
        refused = subprocess.run(command, cwd=self.home, capture_output=True, timeout=5)
        self.assertNotEqual(refused.returncode, 0)
        self.assertEqual(password.read_bytes(), original)
        directory.chmod(0o700)
        password.unlink()
        refused = subprocess.run(command, cwd=self.home, capture_output=True, timeout=5)
        self.assertNotEqual(refused.returncode, 0)
        self.assertFalse(password.exists())

    def run_init(self, *args):
        return subprocess.run([*INIT, *args], cwd=self.home, capture_output=True, timeout=5)

    def test_starter_runtime_survives_recovery_and_rejects_substitution(self):
        self.run_init().check_returncode()
        directory = self.home / ".local/starter"
        runtime = directory / "runtime-password"
        original = runtime.read_bytes()
        self.assertRegex(original, rb"^[0-9a-f]{64}\n$")
        self.assertNotEqual(original.strip(), self.password.read_bytes())
        self.assertEqual(directory.stat().st_mode & 0o777, 0o700)
        self.assertEqual(runtime.stat().st_mode & 0o777, 0o444)
        runtime.unlink()
        directory.rmdir()
        self.password.write_bytes(self.password.read_bytes() + b"\n")
        self.run_init().check_returncode()
        self.assertEqual(runtime.read_bytes(), original)
        directory.chmod(0o755)
        self.assertNotEqual(self.run_init().returncode, 0)
        directory.chmod(0o700)
        runtime.unlink()
        runtime.symlink_to(self.password)
        self.assertNotEqual(self.run_init().returncode, 0)
        runtime.unlink()
        runtime.write_bytes(self.password.read_bytes())
        runtime.chmod(0o444)
        refusal = self.run_init()
        self.assertNotEqual(refusal.returncode, 0)
        for value in (original, self.password.read_bytes()):
            self.assertNotIn(value.strip(), refusal.stderr + refusal.stdout)
        self.password.unlink()
        self.settings.unlink()
        self.assertNotEqual(self.run_init().returncode, 0)
        self.assertFalse(self.password.exists())

    def test_concurrent_starts_share_one_credential(self):
        procs = [subprocess.Popen([*INIT, "--database-url"], cwd=self.home,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) for _ in range(8)]
        urls = set()
        for proc in procs:
            stdout, stderr = proc.communicate(timeout=10)
            self.assertEqual(proc.returncode, 0, stderr)
            urls.add(stdout)
        self.assertEqual(len(urls), 1)
        self.assertEqual(self.settings.read_bytes(), b"export DATABASE_URL=" + urls.pop())
        self.assertEqual(self.password.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.settings.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.run_init().stdout, b"")

    def test_restart_restores_derived_file_and_preserves_password(self):
        self.run_init().check_returncode()
        original = self.settings.read_bytes()
        self.settings.unlink()
        password = self.password.read_bytes() + b"\n"
        self.password.write_bytes(password)
        self.run_init().check_returncode()
        self.assertEqual(self.password.read_bytes(), password)
        self.assertEqual(self.settings.read_bytes(), original)
        self.password.unlink()
        self.assertNotEqual(self.run_init().returncode, 0)
        self.assertFalse(self.password.exists())

    def test_rejects_links_special_files_and_unsafe_permissions(self):
        self.run_init().check_returncode()
        self.settings.unlink()
        self.settings.symlink_to("missing")
        self.assertNotEqual(self.run_init().returncode, 0)
        self.assertFalse((self.settings.parent / "missing").exists())
        self.settings.unlink()
        os.mkfifo(self.settings, 0o600)
        self.assertNotEqual(self.run_init().returncode, 0)
        self.settings.unlink()
        self.password.chmod(0o644)
        self.assertNotEqual(self.run_init().returncode, 0)
        self.password.chmod(0o600)
        self.password.parent.chmod(0o777)
        self.assertNotEqual(self.run_init().returncode, 0)

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux coordinator entry point")
    def test_starter_validates_before_docker(self):
        self.run_init().check_returncode()
        self.settings.write_text("inconsistent settings\n")
        (self.home / "scripts").mkdir()
        shutil.copy2(INIT[1], self.home / "scripts/init-local.py")
        shutil.copy2(ROOT / "scripts/lan_bind.py", self.home / "scripts")
        shutil.copy2(ROOT / "start.sh", self.home / "start.sh")
        (self.home / "publisher.pub").write_text("a" * 64)
        docker = self.home / "docker"
        docker.write_text("#!/bin/sh\ntouch docker-invoked\nexit 1\n")
        docker.chmod(0o700)
        env = dict(os.environ, DATABASE_URL="", PATH=str(self.home) + ":" + os.environ["PATH"])
        result = subprocess.run(["sh", "start.sh", "publisher.pub"], cwd=self.home, env=env,
                                capture_output=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"disagree", result.stderr)
        self.assertNotIn(self.password.read_bytes(), result.stderr + result.stdout)
        self.assertFalse((self.home / "docker-invoked").exists())


    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux starter")
    def test_bundled_database_is_never_sent_to_a_remote_context(self):
        (self.home / "scripts").mkdir()
        shutil.copy2(INIT[1], self.home / "scripts/init-local.py")
        shutil.copy2(ROOT / "scripts/lan_bind.py", self.home / "scripts")
        shutil.copy2(ROOT / "start.sh", self.home / "start.sh")
        (self.home / "publisher.pub").write_text("a" * 64)
        docker = self.home / "docker"
        docker.write_text("#!/bin/sh\necho \"$*\" >> calls\n"
                          "[ \"$1\" = context ] || exit 23\necho ssh://remote.example.invalid\n")
        docker.chmod(0o700)
        result = subprocess.run(["sh", "start.sh", "publisher.pub"], cwd=self.home, timeout=5,
                                env=dict(os.environ, DATABASE_URL="", PATH=str(self.home) + ":" + os.environ["PATH"]),
                                capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"local Docker context", result.stderr)
        calls = (self.home / "calls").read_text().splitlines()
        self.assertEqual(len(calls), 1)
        self.assertTrue(calls[0].startswith("context inspect "))
        self.assertNotIn(self.password.read_bytes(), result.stderr + result.stdout)


if __name__ == "__main__":
    unittest.main()
