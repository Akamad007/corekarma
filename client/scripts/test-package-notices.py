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

import cpu_image
from cargo_notices import cargo_notices
from command_guide import documented_tools, tool_groups
from check_bundled_docs import check_bundled_docs
from native_ui import assets
from release_manifest import checked_openssl, sign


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
        packages.append({"id": "iroh", "name": "iroh", "version": "1.5.0", "source": None,
                         "license": "MIT OR Apache-2.0",
                         "manifest_path": str(SCRIPTS.parent / "vendor/iroh-1.5.0/Cargo.toml")})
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
            if program.name not in {"compute-cli", "compute-agent", "line-stats", "wav-flac"} or program.is_symlink():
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
        binary = self.root / "compute-agent"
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

    def test_site_image_has_a_fixed_entrypoint_and_binds_the_exact_binary(self):
        binary = self.root / "line-stats"
        header = bytearray(120)
        header[:6] = b"\x7fELF\x02\x01"
        header[18], header[32], header[54], header[56], header[64] = 62, 64, 56, 1, 1
        binary.write_bytes(header)
        reference, files = cpu_image.image(binary, "amd64")
        self.assertEqual(cpu_image.image(binary, "amd64"), (reference, files))
        with tarfile.open(fileobj=io.BytesIO(files["layer.tar"])) as archive:
            self.assertEqual(archive.getnames(), ["work", "tmp", "work/line-stats"])
            self.assertEqual(archive.extractfile("work/line-stats").read(), header)
        self.assertEqual(json.loads(files["config.json"])["config"]["Entrypoint"], ["/work/line-stats"])
        profile = {
            "policy": {"templates": ["line-stats/2"], "images": [reference]},
            "bundled_cpu": {"purpose": "catalog", "payload": json.dumps({
                "image": reference, "kind": "line-stats", "version": 2,
            })},
        }
        with self.assertRaisesRegex(ValueError, "architecture"):
            cpu_image.bundle(self.root, profile, binary, "arm64")
        binary.write_bytes(header + b"changed")
        with self.assertRaisesRegex(ValueError, "reviewed template"):
            cpu_image.bundle(self.root, profile, binary, "amd64")
        header[64] = 3
        binary.write_bytes(header)
        with self.assertRaisesRegex(ValueError, "statically linked"):
            cpu_image.image(binary, "amd64")

    @unittest.skipUnless(shutil.which("dpkg-deb"), "requires dpkg-deb")
    def test_combined_ubuntu_package_requires_signed_input_and_keeps_worker_disabled(self):
        self.staged_binary()
        for name in ("compute-cli", "compute-agent"):
            binary = self.root / name
            binary.write_bytes(fixture_binary(name))
            binary.chmod(0o755)
        signed = self.root / "sealed"
        signed.mkdir()
        native = signed / "native.tar.gz"
        fixture = self.pack(self.root, native)
        self.assertEqual(fixture.returncode, 0, fixture.stderr)
        private = self.root / "release.pem"
        public = self.root / "release.pub.pem"
        checked_openssl("genpkey", "-algorithm", "ed25519", "-out", private)
        checked_openssl("pkey", "-in", private, "-pubout", "-out", public)
        sign(private, signed, [native.name], [(native.name, sha256(native.read_bytes()).hexdigest())])
        package = self.root / "client.deb"
        profile = self.root / "provider.json"
        profile.write_text('{"coordinator": "https://pool.home.arpa"}\n')
        command = [sys.executable, SCRIPTS / "package-ubuntu-client.py",
                   "--provider-profile", profile, public, native, "1.0.0", package]
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        unpacked = self.root / "unpacked"
        subprocess.run(["dpkg-deb", "--raw-extract", package, unpacked], check=True)
        for name in ("compute-cli", "compute-agent"):
            self.assertEqual((unpacked / "usr/lib/corekarma/bin" / name).read_bytes(), fixture_binary(name))
        agent_unit = unpacked / "usr/lib/systemd/system/compute-pool-agent.service"
        self.assertIn("ExecStart=/usr/lib/corekarma/bin/compute-agent run", agent_unit.read_text())
        launcher = unpacked / "usr/share/applications/corekarma-client.desktop"
        self.assertIn("Exec=/usr/bin/compute-cli native-app", launcher.read_text())
        postinst = (unpacked / "DEBIAN/postinst").read_text()
        self.assertNotRegex(postinst, r"systemctl (?:enable|start|restart)")
        self.assertEqual((unpacked / "usr/share/corekarma/provider.json").read_bytes(), profile.read_bytes())
        self.assertIn("sha256sum --strict --check --status", postinst)
        self.assertIn("systemctl show --property=ActiveState", postinst)
        managed = self.root / "managed.deb"
        subprocess.run([*command[:-1], managed, "--install-owner-uid", "1000"], check=True, capture_output=True)
        site = self.root / "site"
        subprocess.run(["dpkg-deb", "--raw-extract", managed, site], check=True)
        units = site / "usr/lib/systemd/system"
        managed_agent = (units / "compute-pool-agent.service").read_text()
        self.assertIn("Environment=POOL_SHARED_PICKUP=1", managed_agent)
        self.assertIn("RuntimeDirectory=corekarma-pickup", managed_agent)
        self.assertIn("EnvironmentFile=/etc/compute-pool/operator.env", managed_agent)
        self.assertIn("try-restart compute-pool-agent.service", (site / "DEBIAN/postinst").read_text())
        self.assertIn("systemctl start corekarma-enroll.socket", (site / "DEBIAN/postinst").read_text())
        self.assertIn("SocketMode=0600\nSocketUser=1000", (units / "corekarma-enroll.socket").read_text())
        service = (units / "corekarma-enroll@.service").read_text()
        self.assertIn("POOL_INSTALL_OWNER_UID=1000", service)
        self.assertIn("ConditionPathExists=!/etc/compute-pool/agent.env", service)
        self.assertIn("compute-agent setup-local", service)
        self.assertIn("stop corekarma-enroll.socket", service)
        self.assertNotIn("apply-owner-gpu", (site / "DEBIAN/postinst").read_text())
        plan = self.root / "gpu.json"
        plan.write_text('{"node":"test","uuid":"test","review":{},"policy_sha256":"test"}')
        upgrade = self.root / "gpu.deb"
        args = [*command[:-1], upgrade, "--owner-gpu", plan]
        self.assertNotEqual(subprocess.run(args, capture_output=True).returncode, 0)
        subprocess.run([*args, "--install-owner-uid", "1000"], check=True, capture_output=True)
        gpu = self.root / "gpu"
        subprocess.run(["dpkg-deb", "--raw-extract", upgrade, gpu], check=True)
        self.assertIn("compute-agent apply-owner-gpu", (gpu / "DEBIAN/postinst").read_text())
        self.assertEqual((gpu / "usr/share/corekarma/owner-gpu.json").read_bytes(), plan.read_bytes())
        credit_plan = self.root / "credit.json"
        credit_plan.write_text('{"node":"test","policy_sha256":"test","consumer":"test","gpu":"test"}')
        credit = self.root / "credit.deb"
        args = [*command[:-1], credit, "--credit-opt-in", credit_plan]
        self.assertNotEqual(subprocess.run(args, capture_output=True).returncode, 0)
        subprocess.run([*args, "--install-owner-uid", "1000"], check=True, capture_output=True)
        credited = self.root / "credited"
        subprocess.run(["dpkg-deb", "--raw-extract", credit, credited], check=True)
        self.assertIn("compute-agent apply-credit-opt-in", (credited / "DEBIAN/postinst").read_text())
        self.assertEqual((credited / "usr/share/corekarma/credit-opt-in.json").read_bytes(),
                         credit_plan.read_bytes())
        self.assertNotIn("apply-credit-opt-in", postinst)
        invalid = subprocess.run([*command[:-1], self.root / "root.deb", "--install-owner-uid", "0"],
                                 capture_output=True, text=True)
        self.assertNotEqual(invalid.returncode, 0)
        self.assertIn("desktop user ID", invalid.stderr)
        native.write_bytes(native.read_bytes() + b"changed")
        rejected = subprocess.run([*command[:-1], self.root / "changed.deb"], capture_output=True, text=True)
        self.assertNotEqual(rejected.returncode, 0)
        self.assertIn("Checksum mismatch", rejected.stderr)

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
                ("cookie-factory", "0.3.3", "MIT", b"Geoffroy Couprie"),):
            package = {**self.package, "name": name, "version": version, "license_file": None, "license": license_id}
            [(_, notice)] = list(cargo_notices(package))
            self.assertIn(expected, notice.read_bytes())

    def assert_rejected(self):
        output = self.root / "rejected.tar.gz"
        self.assertNotEqual(self.pack(self.root, output, prepare=False).returncode, 0)
        self.assertFalse(output.exists())

    def test_packages_only_workspace_binaries_and_never_replaces_an_archive(self):
        (self.crate / "legal").mkdir()
        (self.crate / "legal/terms.txt").write_text("terms")
        binaries = self.root / "bin"
        binaries.mkdir()
        (binaries / "compute-server").write_bytes(b"other workspace")
        first = self.root / "first.tar.gz"
        self.assertNotEqual(self.pack(binaries, first).returncode, 0)
        self.assertFalse(first.exists())
        program = binaries / "compute-agent"
        program.write_bytes(fixture_binary(program.name))
        result = self.pack(binaries, first)
        self.assertEqual(result.returncode, 0, result.stderr)
        with tarfile.open(first) as release:
            check_bundled_docs(release)
            files = [m for m in release.getmembers() if m.name.startswith("bin/")]
            self.assertEqual([m.name for m in files], ["bin/compute-agent"])
            for document in ("AGENTS.md", "README.md", "FEATURES.md", "SECURITY.md"):
                self.assertEqual(release.getmember(document).mode, 0o644)
            for document in ("AGENTS.md", "README.md", "provider.md"):
                self.assertEqual(release.extractfile(document).read(),
                                 (SCRIPTS.parent / "deploy/native" / document).read_bytes())
            self.assertEqual(files[0].mode, 0o755)
            self.assertEqual(release.extractfile(files[0]).read(), program.read_bytes())
        second = self.root / "second.tar.gz"
        self.assertEqual(self.pack(binaries, second).returncode, 0)
        self.assertEqual(first.read_bytes(), second.read_bytes())
        program.write_bytes(fixture_binary(program.name) + b"replacement")
        self.assertNotEqual(self.pack(binaries, first).returncode, 0)
        self.assertEqual(first.read_bytes(), second.read_bytes())
        with tarfile.open(first) as release:
            names = set(release.getnames())
            self.assertNotIn("notices/frontend/LICENSES.md", names)
            self.assertNotIn("notices/fflate-0.8.2/LICENSE", names)
            sbom = json.load(release.extractfile("SBOM.cdx.json"))
            self.assertFalse(any(c["bom-ref"].startswith("pkg:npm/") for c in sbom["components"]))
        (binaries / "compute-cli").write_bytes(fixture_binary("compute-cli"))
        desktop = self.root / "desktop.tar.gz"
        self.assertEqual(self.pack(binaries, desktop).returncode, 0)
        with tarfile.open(desktop) as release:
            self.assertIn("notices/frontend/LICENSES.md", release.getnames())
            self.assertIn("notices/fflate-0.8.2/LICENSE", release.getnames())
            sbom = json.load(release.extractfile("SBOM.cdx.json"))
            self.assertTrue(any(c["bom-ref"].startswith("pkg:npm/") for c in sbom["components"]))

    def test_installed_guides_and_examples_match_selected_programs(self):
        (self.crate / "legal").mkdir()
        (self.crate / "legal/terms.txt").write_text("terms")
        cli, agent = "compute-cli", "compute-agent"
        common = {"LICENSE", "SECURITY.md", "AGENTS.md", "README.md", "FEATURES.md", "SBOM.cdx.json"}
        consumer = {"consumer.md", "GPU-PRICING.md"} | {
            f"examples/{name}" for name in (
                "cpu.json", "cpu-credit.json", "gpu-credit.json", "vector-0.json", "vector-1.json", "input.txt", "media.json", "tone.wav", "vancouver.json",
                "job.schema.json", "job-batch.json", "job-batch.schema.json", "schedule.schema.json",
            )
        }
        provider = {"provider.md", "deploy/compute-pool-agent.service", "deploy/compute-pool-helper.service",
                    "examples/overnight-provider.json", "install-provider.sh"}
        for index, selected in enumerate(((cli,), (agent,), ("line-stats",), ("wav-flac",),
                                          (cli, agent, "line-stats", "wav-flac"))):
            with self.subTest(selected=selected):
                stage = self.root / str(index)
                stage.mkdir()
                for name in (*selected, ".env", "accidental.secret", "compute-server"):
                    (stage / name).write_bytes(fixture_binary(name))
                archive = stage / "release.tar.gz"
                result = self.pack(stage, archive)
                self.assertEqual(result.returncode, 0, result.stderr)
                with tarfile.open(archive) as release:
                    check_bundled_docs(release)
                    features = release.extractfile("FEATURES.md").read().decode()
                    self.assertEqual("## Consumer CLI" in features, cli in selected)
                    self.assertEqual("## Provider CLI" in features, agent in selected)
                    self.assertEqual("`pause-new`" in features, agent in selected)
                    scopes = set()
                    if cli in selected:
                        scopes.update(("Monitor", "Jobs", "Test payments"))
                    if agent in selected:
                        scopes.update(("Inspect", "Operator"))
                    groups = documented_tools()
                    self.assertEqual(tool_groups(features), {label: groups[label] for label in scopes})
                    shipped = {f"bin/{name}" for name in selected}
                    expected = common | shipped
                    if cli in selected:
                        expected.update(consumer)
                    if agent in selected:
                        expected.update(provider)
                    if "line-stats" in selected or "wav-flac" in selected:
                        expected.add("workloads.md")
                    self.assertEqual({n for n in release.getnames() if not n.startswith("notices/")}, expected)
                    self.assertTrue(all(m.isfile() for m in release.getmembers()))
                    listed = re.findall(r"`(bin/[a-z-]+)`", release.extractfile("FEATURES.md").read().decode())
                    self.assertCountEqual(listed, shipped)
                    for path in expected:
                        if path.endswith(".md"):
                            body = release.extractfile(path).read().decode()
                            self.assertNotIn("scripts/", body)
                            # The operator installs gVisor separately. References to
                            # ./bin or any other program must still match the kit.
                            if path == "provider.md":
                                for external in ("compute-pool-runsc", "gvisor-bin"):
                                    body = body.replace(f"`/usr/local/bin/{external}`", "")
                            self.assertFalse(set(re.findall(r"\bbin/[a-z-]+", body)) - shipped)
                    if cli in selected:
                        for job, source in (("cpu", "input.txt"), ("cpu-credit", "input.txt"), ("media", "tone.wav")):
                            task = json.load(release.extractfile(f"examples/{job}.json"))["tasks"][0]
                            digest = sha256(release.extractfile(f"examples/{source}").read()).hexdigest()
                            self.assertEqual(task["input_sha256"], digest)

    def test_refuses_unexpected_notice_subdirectories_from_metadata(self):
        (self.crate / "legal").mkdir()
        (self.crate / "legal/terms.txt").write_text("terms")
        binaries = self.root / "bin"
        binaries.mkdir()
        (binaries / "compute-agent").write_bytes(fixture_binary("compute-agent"))
        archive = self.root / "bad.tar.gz"
        original = self.meta.read_text()
        for key, value in (("name", "extra/path"), ("version", "1.0.0/downloads")):
            with self.subTest(key=key):
                metadata = json.loads(original)
                metadata["packages"][0][key] = value
                self.meta.write_text(json.dumps(metadata))
                result = self.pack(binaries, archive)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("notice directory", result.stderr)
                self.assertFalse(archive.exists())

    def test_rejects_binary_from_before_ui_export(self):
        (self.crate / "legal").mkdir()
        (self.crate / "legal/terms.txt").write_text("terms")
        program = "compute-cli"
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
        (binaries / "compute-agent").symlink_to(self.meta)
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
        (fake_bin / "compute-agent").write_bytes(fixture_binary("compute-agent"))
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
