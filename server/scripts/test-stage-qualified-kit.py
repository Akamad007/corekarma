#!/usr/bin/env python3
import hashlib
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from offline_kit_limits import MAX_KIT_BYTES


stage_kit = runpy.run_path(str(Path(__file__).with_name("stage-qualified-kit.py")))["stage_kit"]


class QualifiedKit(unittest.TestCase):
    def test_rejects_oversized_source_before_creating_staging_copy(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            stage = root / "stage"
            stage.mkdir(mode=0o700)
            source = root / ("compute-pool-server-" + "a" * 40 + "-linux-amd64.tar.gz")
            with source.open("wb") as stream:
                stream.truncate(MAX_KIT_BYTES + 1)
            with (patch.object(tempfile, "NamedTemporaryFile") as temporary,
                  self.assertRaisesRegex(ValueError, "128 MiB")):
                stage_kit(source, stage, "0" * 64)
            temporary.assert_not_called()
            self.assertEqual(list(stage.iterdir()), [])

    def test_rejects_source_length_change_during_staging(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            stage = root / "stage"
            stage.mkdir(mode=0o700)
            source = root / ("compute-pool-server-" + "a" * 40 + "-linux-arm64.tar.gz")
            previous = b"tested archive"
            expected = hashlib.sha256(previous).hexdigest()
            create = tempfile.NamedTemporaryFile
            for changed in (previous + b"extra bytes", previous[:-1]):
                with self.subTest(size=len(changed)):
                    source.write_bytes(previous)

                    def change_source(*args, **kwargs):
                        source.write_bytes(changed)
                        return create(*args, **kwargs)

                    with (patch.object(tempfile, "NamedTemporaryFile", side_effect=change_source),
                          self.assertRaisesRegex(ValueError, "Archive changed during staging")):
                        stage_kit(source, stage, expected)
                    self.assertEqual(list(stage.iterdir()), [])

    def test_occupied_digest_paths_skip_staging_io(self):
        with tempfile.TemporaryDirectory() as work:
            base = Path(work)
            stage = base / "stage"
            stage.mkdir(mode=0o700)
            source = base / ("compute-pool-server-" + "a" * 40 + "-linux-amd64.tar.gz")
            for index, kind in enumerate(("directory", "file", "dangling")):
                with self.subTest(kind=kind):
                    expected = f"{index:064x}"
                    occupied = stage / expected
                    if kind == "directory":
                        occupied.mkdir()
                    elif kind == "file":
                        occupied.write_bytes(b"prior release")
                    else:
                        occupied.symlink_to(base / "absent")
                    with (patch.object(tempfile, "NamedTemporaryFile") as temporary,
                          self.assertRaises(FileExistsError)):
                        stage_kit(source, stage, expected)
                    temporary.assert_not_called()
                    self.assertTrue(os.path.lexists(occupied))

    def test_stage_only_the_tested_bytes_without_overwriting(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            stage = root / "stage"
            stage.mkdir(mode=0o700)
            archive = root / ("compute-pool-server-" + "a" * 40 + "-linux-arm64.tar.gz")
            archive.write_bytes(b"tested archive")
            expected = hashlib.sha256(archive.read_bytes()).hexdigest()
            command = [sys.executable, Path(__file__).with_name("stage-qualified-kit.py"), archive, stage]
            mismatch = subprocess.run([*command, "0" * 64], capture_output=True)
            self.assertNotEqual(mismatch.returncode, 0)
            self.assertIn(b"differs from the install-tested", mismatch.stderr)
            self.assertEqual(list(stage.iterdir()), [])
            for unsafe in ("shared", "symlink"):
                with self.subTest(unsafe=unsafe):
                    if unsafe == "shared":
                        stage.chmod(0o755)
                        destination = stage
                    else:
                        destination = root / "link"
                        destination.symlink_to(stage, target_is_directory=True)
                    self.assertNotEqual(subprocess.run([*command[:-1], destination, expected],
                                                       capture_output=True).returncode, 0)
                    stage.chmod(0o700)
            result = subprocess.run([*command, expected], check=True, text=True, capture_output=True)
            retained = Path(result.stdout.strip())
            self.assertEqual(retained, stage / expected / archive.name)
            self.assertEqual(os.stat(retained).st_mode & 0o777, 0o600)
            self.assertNotEqual(subprocess.run([*command, expected], capture_output=True).returncode, 0)
            archive.write_bytes(b"new source bytes")
            self.assertEqual(retained.read_bytes(), b"tested archive")


if __name__ == "__main__":
    unittest.main()
