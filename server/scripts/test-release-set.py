"""Local Git fixtures for the release-set guard. No npm downloads or Rust builds."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class ReleaseSet(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="release check ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        self.env["PATH"] = str(self.root) + os.pathsep + self.env["PATH"]
        npm = self.root / "npm"
        npm.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$LOG"\n')
        npm.chmod(0o700)
        self.log = self.root / "calls"
        self.env["LOG"] = str(self.log)
        self.repos = ["server", "client", "server-ui", "client-ui"]
        for name in self.repos:
            repo = self.root / name
            scripts = repo / "scripts"
            scripts.mkdir(parents=True)
            self.git(repo, "init", "-q")
            (scripts / "check_docs.py").write_text("pass")
            if name.endswith("-ui"):
                (repo / "frontend").mkdir()
                (repo / "frontend/package.json").write_text("{}")
                (scripts / "sync-embedded.sh").write_text('test "$1" = --check && test -d "$2/scripts"')
            else:
                (scripts / "build_inputs.py").write_text("print('a'*64)")
            if name == "server":
                shutil.copyfile(Path(__file__).with_name("check-release-set.sh"), scripts / "check-release-set.sh")
                (scripts / "check_migrations.py").write_text("pass")
                (scripts / "test-release-manifest.py").write_text("pass")
                (scripts / "test-package-container.py").write_text(
                    "import os,sys\nif os.getenv('COMPUTE_POOL_BUNDLE_TEST_CONTEXT'): sys.exit('unexpected engine')"
                )
                (scripts / "sync-protocol.sh").write_text('test "$1" = --check && test -d "$2/scripts"')
                (scripts / "check-cpu-mcp.py").write_text("pass")
                (scripts / "test-cpu-mcp.py").write_text("pass")
                (repo / "LICENSE").write_text("fixture")
            if name == "client":
                (scripts / "test-offline-image.py").write_text("pass")
                (repo / "examples").mkdir()
                (repo / "examples/cpu.json").write_text("{}")
                for module in ("package-installer", "install_desktop", "release_manifest", "desktop_kit"):
                    (scripts / f"{module}.py").write_text("pass")
                (scripts / "check-desktop-host.py").write_text("""
import pathlib, sys, zipfile
if sys.argv[1:] == ["--bundle"]:
    if pathlib.Path("scripts/install_desktop.py").read_text() != "pass":
        sys.exit("broken desktop installer")
    import subprocess
    sys.exit(subprocess.call([sys.executable, "-I", "scripts/test-cpu-mcp.py"]))
assert sys.argv[1:4] == ["--with-server", ".", "--pack"]
with zipfile.ZipFile(sys.argv[4], "x") as z:
    for script in pathlib.Path("../client/scripts").glob("*.py"):
        z.write(script, "scripts/" + script.name)
    z.write("LICENSE", "SERVER-LICENSE")
    z.write("scripts/test-cpu-mcp.py")
    z.write("scripts/check-cpu-mcp.py")
    z.write("../client/examples/cpu.json", "examples/cpu.json")
""")
            self.git(repo, "add", ".")
            self.git(repo, "commit", "-qm", "test fixture")

    def git(self, repo, *args):
        return subprocess.check_output(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", *args],
            cwd=repo, env=self.env, text=True,
        ).strip()

    def check(self):
        return subprocess.run(
            ["sh", "scripts/check-release-set.sh"], cwd=self.root / "server", env=self.env,
            text=True, capture_output=True, timeout=30,
        )

    def test_single_checkout_repeats_commit_and_rejects_root_changes(self):
        for component in self.repos:
            shutil.rmtree(self.root / component / ".git")
        self.git(self.root, "init", "-q")
        (self.root / ".gitignore").write_text("/npm\n/calls\n")
        self.git(self.root, "add", ".")
        self.git(self.root, "commit", "-qm", "single checkout fixture")
        commit = self.git(self.root, "rev-parse", "HEAD")

        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)
        expected = [f"{name} {commit}" for name in self.repos]
        expected += [f"{side}-build-inputs-sha256 " + "a" * 64 for side in self.repos[:2]]
        self.assertEqual(result.stdout.splitlines(), expected)

        (self.root / "untracked.txt").touch()
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn("CoreKarma has staged, modified or untracked files", result.stderr)

    def test_clean_revisions_and_digests(self):
        self.env["COMPUTE_POOL_BUNDLE_TEST_CONTEXT"] = "forbidden"
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)
        expected = [name + " " + self.git(self.root / name, "rev-parse", "HEAD") for name in self.repos]
        expected += [side + "-build-inputs-sha256 " + "a" * 64 for side in self.repos[:2]]
        self.assertEqual(result.stdout.splitlines(), expected)
        self.assertEqual(self.log.read_text().splitlines(), [
            "ci --ignore-scripts --no-audit --no-fund", "run check", "run check:bundle"
        ] * 2)

    def test_dirty_or_untracked_checkout_cannot_issue_receipt(self):
        for name in self.repos:
            with self.subTest(repo=name):
                path = self.root / name / "pending"
                path.touch()
                result = self.check()
                path.unlink()
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertIn(name + " has staged", result.stderr)
        self.assertFalse(self.log.exists())

    def test_installer_or_signature_failure_blocks_receipt(self):
        for component, script in (("server", "test-package-container.py"),
                                  ("server", "test-release-manifest.py"),
                                  ("client", "test-offline-image.py")):
            repo = self.root / component
            with self.subTest(script=script):
                path = repo / "scripts" / script
                original = path.read_text()
                path.write_text("raise SystemExit('broken release kit')")
                self.git(repo, "commit", "-qam", "broken release check")
                result = self.check()
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertIn("broken release kit", result.stderr)
                self.assertFalse(self.log.exists())
                path.write_text(original)
                self.git(repo, "commit", "-qam", "restore fixture")

    def test_broken_extracted_runner_tests_block_receipt(self):
        repo = self.root / "server"
        (repo / "scripts/test-cpu-mcp.py").write_text("raise SystemExit('broken pickup check')")
        self.git(repo, "commit", "-qam", "break offline test")
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn("broken pickup check", result.stderr)

    def test_ignored_file_cannot_complete_checkout(self):
        repo = self.root / "client-ui"
        (repo / ".gitignore").write_text("missing\n")
        (repo / "missing").touch()
        (repo / "scripts/sync-embedded.sh").write_text("test -f missing")
        self.git(repo, "add", ".")
        self.git(repo, "commit", "-qm", "simulate ignored dependency")
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")

    def test_broken_extracted_desktop_installer_blocks_receipt(self):
        repo = self.root / "client"
        (repo / "scripts/install_desktop.py").write_text("incompatible fixture")
        self.git(repo, "commit", "-qam", "break installer")
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn("broken desktop installer", result.stderr)
        self.assertFalse(self.log.exists())


if __name__ == "__main__":
    unittest.main()
