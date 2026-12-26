"""Exercise publication of a starter archive. Fixture binaries are inert bytes."""
import os
import shutil
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest

from check_bundled_docs import check_bundled_docs, check_file_links
from package_docs import operations
from sbom import SIGNIN_LICENSE

PACK = Path(__file__).with_name("package-starter.py")
PREFIX = "compute-pool-server/"


class Starter(unittest.TestCase):
    def test_database_credentials_are_scoped_to_their_phase(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            (home / "scripts").mkdir()
            for path in ("start.sh", "scripts/init-local.py", "scripts/lan_bind.py"):
                shutil.copy(PACK.parents[1] / path, home / path)
            (home / "publisher.pub").write_text("a" * 64)

            # Check both the first utility and the source build fallback.
            guard = """#!/bin/sh
set -eu
test -z "${DATABASE_URL+x}${POOL_DATABASE_PASSWORD+x}${POOL_DATABASE_PASSWORD_FILE+x}"
test -z "${db_url+x}${db_password+x}${db_file+x}"
"""
            tools = {
                "uname": guard + "echo Linux\n",
                "docker": guard + 'if [ "$1" = context ]; then echo unix:///tmp/test.sock; fi\n',
                "cargo": guard + "mkdir -p target/release\ncp mock-server target/release/compute-server\n",
                "mock-server": """#!/bin/sh
set -eu
if [ "$1" = init-pki ]; then
    test -z "${DATABASE_URL+x}${POOL_DATABASE_PASSWORD+x}${POOL_DATABASE_PASSWORD_FILE+x}"
    mkdir "$3"
    echo fixture > "$3/server.pem"
    exit
fi
if [ "$1" = container-migrate ]; then
    test "$TEST_LOGIN" = bundled
    test "$DATABASE_URL" = postgresql://pool@127.0.0.1:55438/pool
    test "$POOL_DATABASE_PASSWORD_FILE" = .local/postgres-password
    test "$POOL_REQUIRE_RUNTIME_ROLE" = false
    test -z "${POOL_DATABASE_PASSWORD+x}"
    if [ "${FAIL_MIGRATION:-}" = yes ]; then exit 31; fi
    touch migrated
    exit
fi
test "$1" = serve
touch started
case "$TEST_LOGIN" in
    password) test "$POOL_DATABASE_PASSWORD" = 'synthetic $value%&' && test -z "${POOL_DATABASE_PASSWORD_FILE+x}" || exit 1 ;;
    file) test "$POOL_DATABASE_PASSWORD_FILE" = 'synthetic file' && test -z "${POOL_DATABASE_PASSWORD+x}" || exit 1 ;;
    bundled)
        test -f migrated
        test "$DATABASE_URL" = postgresql://pool_runtime@127.0.0.1:55438/pool
        test "$POOL_REQUIRE_RUNTIME_ROLE" = true
        test "$POOL_DATABASE_PASSWORD_FILE" = .local/starter/runtime-password
        test -z "${POOL_DATABASE_PASSWORD+x}"
        test -s "$POOL_DATABASE_PASSWORD_FILE"
        exit ;;
esac
test "$DATABASE_URL" = synthetic-url
""",
            }
            if sys.platform == "darwin":
                tools["mv"] = guard + 'test "$1" = -Tn\nexec /bin/mv -n "$2" "$3"\n'
            for name, script in tools.items():
                (home / name).write_text(script)
                (home / name).chmod(0o700)
            settings = {
                "password": {"DATABASE_URL": "synthetic-url", "POOL_DATABASE_PASSWORD": "synthetic $value%&"},
                "file": {"DATABASE_URL": "synthetic-url", "POOL_DATABASE_PASSWORD_FILE": "synthetic file"},
                "bundled": {"DATABASE_URL": ""},
            }
            for mode, login in settings.items():
                with self.subTest(mode=mode):
                    env = {"PATH": str(home) + os.pathsep + os.environ["PATH"], "TEST_LOGIN": mode,
                           "db_url": "old", "db_password": "old", "db_file": "old", **login}
                    result = subprocess.run(["sh", "-ax", "start.sh", "publisher.pub"], cwd=home,
                                            env=env, capture_output=True, text=True, timeout=10)
                    self.assertNotIn("synthetic", result.stdout + result.stderr)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertTrue((home / "started").is_file())
                    (home / "started").unlink()
            for key, value, status in [
                ("FAIL_MIGRATION", "yes", 31),
                ("DATABASE_URL", "postgresql://pool:synthetic@127.0.0.1:55438/pool", 2),
            ]:
                result = subprocess.run(["sh", "-ax", "start.sh", "publisher.pub"], cwd=home,
                                        env={**env, key: value}, capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertNotIn("synthetic", result.stdout + result.stderr)
                self.assertFalse((home / "started").exists())

    def test_rejects_missing_docs_and_anchors_outside_the_package(self):
        files = {
            "README.md": "[start](docs/install.md#install-now)",
            "docs/install.md": "## Install now\n[Home](../README.md)",
        }
        check_file_links(files)
        for href in ("docs/install.md#unknown", "../README.md", "docs/billing.md", "#install-now"):
            with self.subTest(href=href), self.assertRaisesRegex(ValueError, "README.md ->"):
                check_file_links({**files, "README.md": f"[missing]({href})"})
        with self.assertRaisesRegex(ValueError, "install-now"):
            check_file_links({**files, "docs/install.md": "```sh\n## Install now\n```"})

    def test_native_operations_require_known_headings_and_a_regular_file(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            guide = root / "docs/operations.md"
            guide.parent.mkdir()
            guide.write_text("## New structure\n")
            with self.assertRaisesRegex(ValueError, "heading"):
                operations(root)
            guide.unlink()
            guide.symlink_to(PACK.parents[1] / "docs/operations.md")
            with self.assertRaises(OSError):
                operations(root)

    def test_failed_build_retry_and_concurrent_publication(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            binary, sbom, notices, kit = [base / name for name in ("binary", "sbom", "notices", "kit.tar.gz")]
            binary.write_bytes(b"fixture binary")
            sbom.write_bytes(b"fixture sbom")
            cmd = [sys.executable, PACK, binary, sbom, notices, kit]
            self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
            self.assertFalse(kit.exists())
            notices.symlink_to(binary)
            self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
            self.assertFalse(kit.exists())
            notices.unlink()
            notices.write_bytes(b"fixture notices")
            processes = [subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) for _ in range(3)]
            codes = [process.wait(timeout=10) for process in processes]
            self.assertEqual(codes.count(0), 1, codes)
            with tarfile.open(kit, "r:gz") as archive:
                self.assertCountEqual(archive.getnames(), [PREFIX + name for name in (
                    "bin/compute-server", "server.cdx.json", "notices.zip", "frontend-LICENSES.md",
                    "start.sh", "compose.yaml", "scripts/init-local.py", "scripts/lan_bind.py",
                    "README.md", "docs/console.md", "docs/operations.md", "docs/billing.md",
                    "CHANGELOG.md", "LICENSE", "SECURITY.md",
                )])
                check_bundled_docs(archive, PREFIX)
                guide = archive.extractfile(PREFIX + "README.md").read()
                self.assertEqual(guide, (PACK.parents[1] / "STARTER.md").read_bytes())
                for topic in (b"## Features", b"./start.sh /path/to/publisher.pub",
                              b"./bin/compute-server reconcile-credits", b"## Stop, back up and upgrade",
                              b"## Troubleshooting"):
                    self.assertIn(topic, guide)
                self.assertNotIn(b"start-container.py", guide)
                self.assertNotIn(b"compose.container.yaml", guide)
                operations_guide = archive.extractfile(PREFIX + "docs/operations.md").read()
                self.assertIn(b"## Monitor", operations_guide)
                self.assertIn(b"## Operator commands", operations_guide)
                self.assertIn(b"`consumer-read`", operations_guide)
                self.assertIn(b"`account-access`", operations_guide)
                self.assertIn(b"## PostgreSQL index maintenance", operations_guide)
                self.assertNotIn(b"compose.container.yaml", operations_guide)
                self.assertEqual(archive.extractfile("compute-pool-server/bin/compute-server").read(), binary.read_bytes())
                self.assertEqual(archive.extractfile("compute-pool-server/notices.zip").read(), notices.read_bytes())
                self.assertEqual(archive.extractfile("compute-pool-server/frontend-LICENSES.md").read(), SIGNIN_LICENSE.read_bytes())
                self.assertEqual(archive.extractfile("compute-pool-server/compose.yaml").read(),
                                 (PACK.parents[1] / "compose.yaml").read_bytes())


    def test_packaged_launcher_enforces_lan_boundary_before_setup(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            stub = base / "stub"
            stub.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
            kit = base / "kit.tar.gz"
            subprocess.run([sys.executable, PACK, stub, stub, stub, kit], check=True)
            with tarfile.open(kit) as archive:
                archive.extractall(base, filter="data")
            root = base / "compute-pool-server"
            publisher = root / "publisher.pub"
            publisher.write_text("a" * 64)
            # Exercise the shipped shell entry point on developer hosts as well as Linux CI.
            tools = base / "tools"
            tools.mkdir()
            for tool, script in (("uname", "echo Linux"), ("docker", "touch docker-called; exit 1")):
                (tools / tool).write_text("#!/bin/sh\n" + script + "\n")
                (tools / tool).chmod(0o700)
            env = {"PATH": str(tools) + os.pathsep + os.environ["PATH"]}

            def launch(settings):
                return subprocess.run(["sh", "start.sh", publisher], cwd=root, env={**env, **settings},
                                      capture_output=True, text=True, timeout=5)

            for value in ("0.0.0.0:9443", "[::]:9443", "8.8.8.8:9443", "[2001:db8::1]:9443",
                          "[::ffff:8.8.8.8]:9443", "169.254.169.254:9443", "[fd12::1%eth0]:9443",
                          "pool.lan:9443", "10.0.0.1:0", "10.0.0.1:65536", "fd12::1:9443",
                          "[127.0.0.1]:9443"):
                with self.subTest(value=value):
                    result = launch({"POOL_BIND": value})
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("Invalid POOL_BIND", result.stderr)
                    self.assertFalse((root / ".local").exists())
                    self.assertFalse((root / "docker-called").exists())

            result = launch({"POOL_EXTERNAL_POSTGRES": "true"})
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Set DATABASE_URL", result.stderr)
            self.assertFalse((root / "docker-called").exists())
            pki = root / ".local/pki"
            pki.parent.mkdir(mode=0o700)
            pki.mkdir(mode=0o700)
            (pki / "server.pem").write_text("fixture")
            for value in (None, "127.1.2.3:443", "10.1.2.3:9443", "172.31.0.1:9443",
                          "192.168.1.20:65535", "[::1]:9443", "[fd12::20]:9443"):
                with self.subTest(value=value):
                    settings = {"DATABASE_URL": "fixture"}
                    if value is not None:
                        settings["POOL_BIND"] = value
                    result = launch(settings)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout.splitlines()[-2:], ["--bind", value or "127.0.0.1:9443"])

            # The local PostgreSQL path must preserve services managed by other files.
            (tools / "docker").write_text(
                '#!/bin/sh\n'
                '[ -z "${DATABASE_URL:-}" ] || exit 23\n'
                'if [ "$1" = context ]; then echo unix:///tmp/fixture.sock; exit 0; fi\n'
                '[ "$COMPOSE_REMOVE_ORPHANS" = 0 ] || exit 24\n'
                'echo "$*" > docker-called\n'
            )
            result = launch({"COMPOSE_REMOVE_ORPHANS": "1", "DATABASE_URL": ""})
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / "docker-called").read_text().strip(),
                             "--host unix:///tmp/fixture.sock compose -f compose.yaml up -d --wait db")


if __name__ == "__main__":
    unittest.main()
