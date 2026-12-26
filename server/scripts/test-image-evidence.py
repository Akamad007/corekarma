#!/usr/bin/env python3
"""Exercise image evidence packaging with synthetic Cargo outputs, without building Rust."""
import hashlib
import json
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("image-evidence.py")


class ImageEvidence(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        packages = []
        for name in ("compute-server", "compiled", "build-helper", "dev-only"):
            crate = self.root / name
            (crate / "LICENSES").mkdir(parents=True)
            (crate / "LICENSES/MIT.txt").write_text(name)
            packages.append({"id": name, "name": name, "version": "1", "license": "MIT",
                             "manifest_path": str(crate / "Cargo.toml")})
        deps = [{"pkg": name, "dep_kinds": [{"kind": kind}]} for name, kind in
                (("compiled", None), ("build-helper", "build"), ("dev-only", "dev"))]
        nodes = [{"id": p["id"], "deps": deps if p["id"] == "compute-server" else []} for p in packages]
        metadata = {"packages": packages, "resolve": {"nodes": nodes}, "workspace_root": str(self.root)}
        (self.root / "metadata.json").write_text(json.dumps(metadata))
        (self.root / "Cargo.lock").write_text("fixture lock")
        self.binary = self.root / "out/compute-server"
        self.binary.parent.mkdir()
        self.binary.write_bytes(b"\x7fELFfixture content")
        artifact = self.root / "built"
        artifact.write_bytes(self.binary.read_bytes())
        self.events = [{"reason": "compiler-artifact", "target": {"name": name, "kind": [kind]},
                        "package_id": name, "executable": executable} for name, kind, executable in
                       (("compiled", "lib", None), ("build-helper", "lib", None),
                        ("compute-server", "bin", str(artifact)))]
        self.events.append({"reason": "build-finished", "success": True})
        (self.root / "additional-license.txt").write_text("additional fixture notice")
        (self.root / "rust/licenses").mkdir(parents=True)
        (self.root / "rust/licenses/MIT.txt").write_text("toolchain license")
        (self.root / "rust/COPYRIGHT-library.html").write_text("runtime attribution")

    def pack(self):
        (self.root / "messages.jsonl").write_text("\n".join(map(json.dumps, self.events)))
        return subprocess.run([sys.executable, SCRIPT, "--binary", self.binary, "--target", "aarch64-unknown-linux-gnu",
                               "--metadata", "metadata.json", "--messages", "messages.jsonl", "--out", "docs",
                               "--rust-docs", "rust", "--notice", "extra.txt=additional-license.txt"],
                              cwd=self.root, capture_output=True, text=True)

    def test_inventory_matches_bytes_and_actual_build_messages(self):
        first = self.pack()
        self.assertEqual(first.returncode, 0, first.stderr)
        docs = self.root / "docs"
        bom = json.loads((docs / "SBOM.cdx.json").read_text())
        subject = bom["metadata"]["component"]
        self.assertEqual(subject["hashes"][0]["content"], hashlib.sha256(self.binary.read_bytes()).hexdigest())
        names = {c["name"] for c in bom["components"]}
        self.assertTrue({"compiled", "build-helper", "server-signin.js"} <= names)
        self.assertNotIn("dev-only", names)
        dependencies = {d["ref"]: set(d["dependsOn"]) for d in bom["dependencies"]}
        self.assertLessEqual({"pkg:cargo/compiled@1", "pkg:cargo/build-helper@1"}, dependencies["pkg:cargo/compute-server@1"])
        archive = docs / "notices.tar.gz"
        original = archive.read_bytes()
        properties = {p["name"]: p["value"] for p in bom["metadata"]["properties"]}
        self.assertEqual(properties["compute-pool:notices-sha256"], hashlib.sha256(original).hexdigest())
        with tarfile.open(archive) as notices:
            self.assertEqual(notices.extractfile("cargo/compiled-1/LICENSES/MIT.txt").read(), b"compiled")
            self.assertEqual(notices.extractfile("extra.txt").read(), b"additional fixture notice")
            self.assertIn("rust/COPYRIGHT-library.html", notices.getnames())
            self.assertFalse(any("dev-only" in name for name in notices.getnames()))
        second = self.pack()
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(original, archive.read_bytes())

    def test_rejects_substituted_elf(self):
        self.binary.write_bytes(b"\x7fELFdifferent artifact")
        result = self.pack()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("differs from the Cargo artifact", result.stderr)

    def test_rejects_interrupted_build(self):
        self.events.pop()
        result = self.pack()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("successful Cargo build", result.stderr)


if __name__ == "__main__":
    unittest.main()
