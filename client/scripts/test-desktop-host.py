"""Check optional server files in the desktop verification ZIP without a sibling repository."""

import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
import zipfile

spec = importlib.util.spec_from_file_location("host", Path(__file__).with_name("check-desktop-host.py"))
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)


class DesktopHostArchive(unittest.TestCase):
    def setUp(self):
        private = tempfile.TemporaryDirectory()
        self.addCleanup(private.cleanup)
        root = Path(private.name).resolve()
        self.server = root / "Server [test]"
        self.scripts = self.server / "scripts"
        self.scripts.mkdir(parents=True)
        self.bundle = root / "combined.zip"
        (self.server / "LICENSE").write_bytes(b"server license")
        (self.scripts / "check-cpu-mcp.py").write_bytes(b"checker")
        (self.scripts / "test-cpu-mcp.py").write_bytes(b"tests")

    def test_only_explicit_files_cross_the_package_boundary(self):
        standalone = self.bundle.with_name("standalone.zip")
        host.pack(standalone)
        first = host.pack(self.bundle, self.server)
        (self.server / ".env").write_bytes(b"private")
        (self.scripts / "notes.txt").write_bytes(b"private")
        self.assertEqual(first, host.pack(self.bundle.with_name("second.zip"), self.server))
        with zipfile.ZipFile(standalone) as base, zipfile.ZipFile(self.bundle) as combined:
            extra = {"scripts/check-cpu-mcp.py": b"checker", "scripts/test-cpu-mcp.py": b"tests",
                     "examples/cpu.json": (host.ROOT / "examples/cpu.json").read_bytes(),
                     "SERVER-LICENSE": b"server license"}
            self.assertEqual(set(combined.namelist()) - set(base.namelist()), set(extra))
            for name, data in extra.items():
                self.assertEqual(combined.read(name), data)
            for name in set(base.namelist()) - {host.BUNDLE_INDEX}:
                self.assertEqual(combined.read(name), base.read(name))
        with self.assertRaises(FileExistsError):
            host.pack(self.bundle, self.server)

    def test_bundle_checks_reject_incomplete_or_changed_extractions(self):
        host.pack(self.bundle)
        root = self.bundle.parent / "Guest [checks]"
        with zipfile.ZipFile(self.bundle) as archive:
            archive.extractall(root)
        self.assertEqual(host.bundled_checks(root), {
            "cpu_mcp_fixtures": "not included", "signed_desktop": "not included",
        })
        index = root / host.BUNDLE_INDEX
        original = json.loads(index.read_bytes())
        index.write_text(json.dumps({**original, "../secret": "0" * 64}))
        with self.assertRaisesRegex(ValueError, "file list"):
            host.bundled_checks(root)
        index.write_text(json.dumps(original))
        (root / "desktop-mcp.py").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "desktop-mcp.py"):
            host.bundled_checks(root)

    def test_missing_mcp_checker_cannot_silently_reduce_scope(self):
        host.pack(self.bundle, self.server)
        root = self.bundle.parent / "Guest"
        with zipfile.ZipFile(self.bundle) as archive:
            archive.extractall(root)
        (root / "scripts/test-cpu-mcp.py").unlink()
        with self.assertRaises(FileNotFoundError):
            host.bundled_checks(root)

    def test_missing_or_redirected_checker_cannot_create_partial_archive(self):
        path = self.scripts / "check-cpu-mcp.py"
        path.unlink()
        with self.assertRaises(FileNotFoundError):
            host.pack(self.bundle, self.server)
        self.assertFalse(self.bundle.exists())
        try:
            path.symlink_to(self.server / "LICENSE")
        except OSError:
            self.skipTest("Creating test symlinks is unavailable on this host")
        with self.assertRaises(ValueError):
            host.pack(self.bundle, self.server)
        self.assertFalse(self.bundle.exists())


if __name__ == "__main__":
    unittest.main()
