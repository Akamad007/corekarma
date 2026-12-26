#!/usr/bin/env python3
"""Negative controls for the SQLx release check."""
from hashlib import sha384
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from check_migrations import DIRECTORY, MANIFEST, check


class MigrationCheck(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.sql = self.root / DIRECTORY / "0001_init.sql"
        self.sql.parent.mkdir(parents=True)
        self.sql.write_bytes(b"SELECT 1;\n")
        self.manifest = self.root / MANIFEST
        self.manifest.parent.mkdir()
        self.digest = sha384(self.sql.read_bytes()).hexdigest()
        self.freeze(self.sql)

    def freeze(self, *paths):
        self.manifest.write_text("".join(f"{self.digest}  {p.relative_to(self.root).as_posix()}\n" for p in paths))

    def test_database_must_match_entire_release(self):
        applied = self.root / "applied"
        valid = f"1|{self.digest}|t\n"
        applied.write_text(valid)
        self.assertEqual(check(self.root, applied), 1)
        for rows in ["", valid * 2, valid[:-2] + "f\n", "2" + valid[1:], "1|wrong|t\n"]:
            applied.write_text(rows)
            with self.assertRaises(ValueError):
                check(self.root, applied)

    def test_unlisted_and_duplicate_and_skipped(self):
        for name in ["0001_duplicate.sql", "0002_valid.sql", "0003_skipped.sql", "0002_undo.down.sql"]:
            path = self.sql.with_name(name)
            path.write_bytes(self.sql.read_bytes())
            self.freeze(self.sql)
            with self.assertRaises(ValueError):
                check(self.root)
            self.freeze(self.sql, path)
            if name == "0002_valid.sql":
                self.assertEqual(check(self.root), 2)
            else:
                with self.assertRaises(ValueError):
                    check(self.root)
            path.unlink()

    def test_changed_missing_and_symlinked(self):
        self.sql.write_bytes(b"SELECT 2;")
        with self.assertRaises(ValueError):
            check(self.root)
        self.sql.unlink()
        with self.assertRaises(ValueError):
            check(self.root)
        other = self.root / "elsewhere"
        other.write_bytes(b"SELECT 1;\n")
        self.sql.symlink_to(other)
        with self.assertRaises(ValueError):
            check(self.root)


if __name__ == "__main__":
    unittest.main()
