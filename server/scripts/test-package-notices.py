#!/usr/bin/env python3
"""Exercise the native release packager using a tiny synthetic dependency."""

from hashlib import sha256
import io
import json
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

from cargo_notices import cargo_notices
from check_bundled_docs import check_bundled_docs
from native_ui import assets
from package_docs import AWS_FILES, aws_kit, native_guides


SCRIPTS = Path(__file__).resolve().parent


def fixture_binary(name):
    header = b"\x7fELF\x02\x01" + bytes(12) + (183).to_bytes(2, "little")
    return header + b"fixture\0" + b"\0".join(p.read_bytes() for p in assets(name))


class PackageNoticesTest(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.crate = self.root / "example"
        self.crate.mkdir()
        self.package = {
            "id": "fixture", "name": "fixture", "version": "1.0.0",
            "source": "registry+fixture", "license": None,
            "manifest_path": str(self.crate / "Cargo.toml"),
            "license_file": "legal/terms.txt",
        }

        packages = [self.package]
        packages.append({**self.package, "id": "unused", "name": "metadata-only"})
        self.meta = self.root / "metadata.json"
        nodes = [{"id": p["id"], "deps": []} for p in packages]
        self.meta.write_text(json.dumps({"packages": packages, "resolve": {"nodes": nodes}}))
        self.target = "aarch64-unknown-linux-musl"
        self.release = self.root / self.target / "release"
        self.release.mkdir(parents=True)
        (self.root / "licenses").mkdir()
        for notice in ("licenses/MIT.txt", "COPYRIGHT-library.html", "musl-COPYRIGHT"):
            (self.root / notice).write_text("fixture notice")

    def prepare(self, binaries):
        for program in binaries.iterdir():
            if program.name not in {"compute-server"} or program.is_symlink():
                continue
            exe = self.release / program.name
            exe.write_bytes(program.read_bytes())
            events = [{"reason": "compiler-artifact", "package_id": "fixture",
                       "target": {"name": program.name, "kind": ["bin"]}, "executable": str(exe)}]
            if program.name in ("compute-agent", "compute-cli"):
                events.insert(0, {"reason": "compiler-artifact", "package_id": "iroh",
                                  "target": {"name": "iroh", "kind": ["lib"]}, "executable": None})
            events.append({"reason": "build-finished", "success": True})
            program.with_suffix(".jsonl").write_text("\n".join(map(json.dumps, events)))
            program.with_suffix(".sha256").write_text(sha256(exe.read_bytes()).hexdigest())

    def pack(self, binaries, output, *, prepare=True):
        if prepare:
            self.prepare(binaries)
        return subprocess.run([sys.executable, SCRIPTS / "package-release.py", binaries, self.meta, output,
                               "--target", self.target, "--rust-docs", self.root,
                               "--musl-copyright", self.root / "musl-COPYRIGHT"],
                              capture_output=True, text=True)

    def staged_binary(self):
        (self.crate / "legal").mkdir()
        (self.crate / "legal/terms.txt").write_text("terms")
        binary = self.root / "compute-server"
        binary.write_bytes(fixture_binary(binary.name))
        self.prepare(self.root)
        return binary

    def test_inventory_covers_compiled_packages_and_exact_binary(self):
        binary = self.staged_binary()
        output = self.root / "native.tar.gz"
        result = self.pack(self.root, output, prepare=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        with tarfile.open(output) as archive:
            bom = json.load(archive.extractfile("SBOM.cdx.json"))
            self.assertNotIn("metadata-only", {c["name"] for c in bom["components"]})
            app = next(c for c in bom["components"] if c["type"] == "application")
            self.assertEqual(app["hashes"][0]["content"], sha256(binary.read_bytes()).hexdigest())
            self.assertIn("notices/musl-COPYRIGHT", archive.getnames())
            self.assertIn("notices/rust/COPYRIGHT-library.html", archive.getnames())

    def test_independent_archive_inspection_detects_changes(self):
        binary = self.staged_binary()
        output = self.root / "native.tar.gz"
        self.assertEqual(self.pack(self.root, output, prepare=False).returncode, 0)

        def inspect(path):
            return subprocess.run([sys.executable, "-B", SCRIPTS / "check-native.py", path],
                                  capture_output=True, text=True)

        original = inspect(output)
        self.assertEqual(original.returncode, 0, original.stderr)
        for target, error in (("bin/" + binary.name, "Application inventory"),
                              ("notices/musl-COPYRIGHT", "Missing musl"),
                              ("notices/fixture-1.0.0/legal/terms.txt", "Missing Cargo notice")):
            with self.subTest(target=target):
                changed = self.root / "changed.tar.gz"
                with tarfile.open(output) as source, tarfile.open(changed, "w:gz") as archive:
                    for entry in source:
                        if entry.name == target:
                            if target.startswith("bin/"):
                                archive.addfile(entry, io.BytesIO(bytes(entry.size)))
                        else:
                            archive.addfile(entry, source.extractfile(entry))
                result = inspect(changed)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(error, result.stderr)

    def test_refuses_stale_incomplete_or_mixed_builds(self):
        binary = self.staged_binary()
        log = binary.with_suffix(".jsonl")
        records = [json.loads(line) for line in log.read_text().splitlines()]
        executable = self.release / binary.name
        wrong_target = {**records[-2], "executable": str(self.root / binary.name)}
        for events in ([], records[:-1], records + records, records[:-1] + [{"reason": "build-finished", "success": False}],
                       [wrong_target, records[-1]], [{**records[-2], "package_id": "absent"}, records[-1]]):
            with self.subTest(events=events):
                log.write_text("\n".join(map(json.dumps, events)))
                self.assert_rejected()
        self.prepare(self.root)
        binary.write_bytes(binary.read_bytes() + b"replaced")
        self.assert_rejected()
        executable.write_bytes(binary.read_bytes())
        self.assert_rejected()
        binary.write_bytes(b"not an executable")
        self.prepare(self.root)
        self.assert_rejected()

    def test_requires_runtime_and_dependency_notices(self):
        self.staged_binary()
        (self.root / "musl-COPYRIGHT").unlink()
        self.assert_rejected()
        (self.root / "musl-COPYRIGHT").write_text("restored")
        (self.root / "licenses/MIT.txt").unlink()
        self.assert_rejected()
        with self.assertRaisesRegex(ValueError, "Review missing"):
            list(cargo_notices({**self.package, "license_file": None}))
        for name, version, license_id, expected in (
                ("bech32", "0.9.1", "MIT", b"Clark Moody"),
                ("yasna", "0.5.2", "MIT OR Apache-2.0", b"Apache License"),
                ):
            package = {**self.package, "name": name, "version": version, "license_file": None, "license": license_id}
            [(_, notice)] = list(cargo_notices(package))
            self.assertIn(expected, notice.read_bytes())

    def assert_rejected(self):
        output = self.root / "rejected.tar.gz"
        self.assertNotEqual(self.pack(self.root, output, prepare=False).returncode, 0)
        self.assertFalse(output.exists())

    def test_native_guides_only_use_named_regular_files(self):
        guides = self.root / "deploy/native"
        guides.mkdir(parents=True)
        for name in ("README.md", "FEATURES.md", "AGENTS.md", "unpublished.md"):
            (guides / name).write_text("[access](../../docs/console.md#customer-access)")
        self.assertEqual(native_guides(self.root), {
            name: b"[access](docs/console.md#customer-access)"
            for name in ("README.md", "FEATURES.md", "AGENTS.md")
        })
        (guides / "README.md").unlink()
        (guides / "README.md").symlink_to(self.meta)
        with self.assertRaises(OSError):
            native_guides(self.root)

    def test_ec2_kit_excludes_local_data_and_rejects_links(self):
        kit = self.root / "deploy/aws"
        kit.mkdir(parents=True)
        for name in (*AWS_FILES, "ec2.json", "password", ".env", "extra.py"):
            (kit / name).write_text(name)
        self.assertEqual(aws_kit(self.root), {
            f"deploy/aws/{name}": name.encode() for name in AWS_FILES
        })
        launch = kit / "launch.py"
        launch.unlink()
        with self.assertRaises(FileNotFoundError):
            aws_kit(self.root)
        launch.symlink_to("password")
        with self.assertRaises(OSError):
            aws_kit(self.root)
        launch.unlink()
        launch.write_text("launch.py")
        kit.rename(kit.parent / "other")
        kit.symlink_to("other", target_is_directory=True)
        with self.assertRaises(OSError):
            aws_kit(self.root)

    @unittest.skipUnless(shutil.which("bash"), "Bash is required to parse operator examples")
    def test_native_install_commands_parse(self):
        readme = native_guides(SCRIPTS.parent)["README.md"].decode()
        readme += "\n" + (SCRIPTS.parent / "deploy/aws/README.md").read_text()
        commands = re.findall(r"^[ ]*```bash\n(.*?)^[ ]*```", readme, re.MULTILINE | re.DOTALL)
        self.assertTrue(commands)
        for block in commands:
            subprocess.run(["bash", "--noprofile", "--norc", "-n"], input=block, text=True, check=True)

    def test_packages_only_workspace_binaries_and_never_replaces_an_archive(self):
        (self.crate / "legal").mkdir()
        (self.crate / "legal/terms.txt").write_text("terms")
        binaries = self.root / "bin"
        binaries.mkdir()
        (binaries / "compute-agent").write_bytes(b"other workspace")
        first = self.root / "first.tar.gz"
        self.assertNotEqual(self.pack(binaries, first).returncode, 0)
        self.assertFalse(first.exists())
        program = binaries / "compute-server"
        program.write_bytes(fixture_binary(program.name))
        result = self.pack(binaries, first)
        self.assertEqual(result.returncode, 0, result.stderr)
        with tarfile.open(first) as release:
            files = [m for m in release.getmembers() if m.name.startswith("bin/")]
            self.assertEqual([m.name for m in files], ["bin/compute-server"])
            self.assertCountEqual(release.getnames(), (
                "bin/compute-server", "AGENTS.md", "README.md", "FEATURES.md", "SECURITY.md",
                "LICENSE", "CHANGELOG.md", "SBOM.cdx.json", "docs/billing.md", "docs/console.md",
                "docs/provider-capacity.md", "docs/operations.md", "notices/frontend-LICENSES.md",
                "notices/fixture-1.0.0/legal/terms.txt", "docs/logging.md",
                "notices/musl-COPYRIGHT", "notices/rust/COPYRIGHT-library.html", "notices/rust/licenses/MIT.txt",
                *(f"deploy/aws/{name}" for name in AWS_FILES),
            ))
            for entry in release:
                self.assertTrue(entry.isfile())
                self.assertEqual(entry.mode, 0o755 if entry.name.startswith("bin/") else 0o644)
            check_bundled_docs(release)
            commands = release.extractfile("docs/operations.md").read()
            self.assertIn(b"./bin/compute-server COMMAND --help", commands)
            self.assertIn(b"`account-access`", commands)
            self.assertIn(b"`consumer-read`", commands)
            for name in AWS_FILES:
                member = "deploy/aws/" + name
                self.assertEqual(release.extractfile(member).read(), (SCRIPTS.parent / member).read_bytes())
            self.assertIn(b"deploy/aws/README.md", release.extractfile("README.md").read())
            for document, expected in native_guides(SCRIPTS.parent).items():
                data = release.extractfile(document).read()
                self.assertEqual(data, expected)
                for missing in (b"start.sh", b"scripts/", b"compose.yaml", b"start-container.py"):
                    self.assertNotIn(missing, data)
            readme = release.extractfile("README.md").read()
            for instruction in (b"./bin/compute-server init-pki", b"./bin/compute-server serve",
                                b"--expected-ca-sha256", b"./bin/compute-server reconcile-credits",
                                b"--password-stdin", b"## Upgrade and recover", b"## Troubleshooting"):
                self.assertIn(instruction, readme)
            self.assertIn(b"consumer-read", release.extractfile("AGENTS.md").read())
            self.assertEqual(release.extractfile("SECURITY.md").read(), (SCRIPTS.parent / "SECURITY.md").read_bytes())
            self.assertEqual(release.extractfile(files[0]).read(), program.read_bytes())
        second = self.root / "second.tar.gz"
        self.assertEqual(self.pack(binaries, second).returncode, 0)
        self.assertEqual(first.read_bytes(), second.read_bytes())
        program.write_bytes(fixture_binary(program.name) + b"replacement")
        self.assertNotEqual(self.pack(binaries, first).returncode, 0)
        self.assertEqual(first.read_bytes(), second.read_bytes())

    def test_rejects_binary_from_before_ui_export(self):
        (self.crate / "legal").mkdir()
        (self.crate / "legal/terms.txt").write_text("terms")
        program = "compute-server"
        binary = self.root / program
        scripts = [p for p in assets(program) if p.name == "app.js"]
        binary.write_bytes(fixture_binary(program).replace(scripts[0].read_bytes(), b"earlier version"))
        output = self.root / "stale.tar.gz"
        result = self.pack(self.root, output)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Missing current app.js", result.stderr)
        self.assertFalse(output.exists())

    def test_refuses_linked_binary_without_leaving_a_partial_archive(self):
        (self.crate / "legal").mkdir()
        (self.crate / "legal/terms.txt").write_text("terms")
        binaries = self.root / "bin"
        binaries.mkdir()
        (binaries / "compute-server").symlink_to(self.meta)
        target = self.root / "incomplete.tar.gz"
        result = self.pack(binaries, target)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("regular file", result.stderr)
        self.assertFalse(target.exists())

    def test_tar_contains_exact_supplied_notices_and_preserves_paths(self):
        notices = ["LICENSE", "Copyright.md", "legal/terms.txt",
                   "licenses/MIT.txt", "licenses/component/MIT.txt"]
        for name in [*notices, "src/lib.rs", "legal/irrelevant.txt"]:
            path = self.crate / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(name)
        fake_bin = self.root / "bin"
        fake_bin.mkdir()
        (fake_bin / "compute-server").write_bytes(fixture_binary("compute-server"))
        output = self.root / "release.tar.gz"
        result = self.pack(fake_bin, output)
        self.assertEqual(result.returncode, 0, result.stderr)
        with tarfile.open(output) as release:
            prefix = "notices/fixture-1.0.0/"
            members = [m for m in release.getmembers() if m.name.startswith(prefix)]
            self.assertEqual([m.name for m in members], sorted(prefix + n for n in notices))
            for member in members:
                self.assertEqual(release.extractfile(member).read().decode(), member.name[len(prefix):])

    def test_declared_notice_must_exist_and_stay_inside_crate(self):
        with self.assertRaisesRegex(ValueError, "missing declared"):
            list(cargo_notices(self.package))
        outside = self.root / "outside.txt"
        outside.write_text("private fixture")
        (self.crate / "NOTICE").symlink_to(outside)
        self.package["license_file"] = None
        with self.assertRaisesRegex(ValueError, "outside package"):
            list(cargo_notices(self.package))


if __name__ == "__main__":
    unittest.main()
