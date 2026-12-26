"""Exercise the release validation of both metadata formats in a Docker export."""
from configparser import ConfigParser
from contextlib import contextmanager
from hashlib import sha256
import gzip
from io import BytesIO
import json
import os
from pathlib import Path
import runpy
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest
import zipfile

from unittest.mock import patch
from release_evidence import elf_sha256
from release_manifest import read_file
from kit_guides import installer_files
from provider_kit import ROOT as PROVIDER_ROOT, header as provider_header
from build_inputs import SOURCE_PROPERTY, build_inputs_sha256
from command_guide import documented_tools, tool_groups
from check_bundled_docs import check_bundled_docs, check_file_links
from desktop_kit import ARCHITECTURES, INSTALL_FILES, extract_native
from sbom import build as build_sbom
from image_fixture import ImageFixture
from offline_image import check_runtime, image_config, new_kit, verified_image


DOC = "usr/share/doc/compute-pool/"
SBOM = DOC + "SBOM.cdx.json"
NOTICES = DOC + "notices.tar.gz"


def tar_bytes(entries):
    """Build fixture tar entries in order, retaining duplicate names and links for tests."""
    buffer = BytesIO()
    with tarfile.open(fileobj=buffer, mode="w") as tar:
        for name, data in entries:
            member = tarfile.TarInfo(name)
            if data is None or isinstance(data, tuple):
                member.type = tarfile.DIRTYPE
                member.uid, member.gid, member.mode = data or (0, 0, 0o755)
                tar.addfile(member)
            elif isinstance(data, str):
                member.type = tarfile.SYMTYPE
                member.linkname = data
                tar.addfile(member)
            else:
                member.size = len(data)
                member.mode = 0o755 if name.startswith("usr/local/bin/") else 0o644
                tar.addfile(member, BytesIO(data))
    return buffer.getvalue()


PRIVATE_DIR = (10001, 10001, 0o700)
DESKTOP_DIRS = [("state", PRIVATE_DIR), ("run", None), ("run/compute-client", PRIVATE_DIR)]


def desktop_layer(entries):
    return tar_bytes([*DESKTOP_DIRS, *entries])


def fixture_elf(machine=62, dynamic=(), interpreter=False):
    """A small ELF fixture with a mapped entry point. No fixture code is executed."""
    text = b"\xc3" if machine == 62 else bytes.fromhex("c0035fd6")
    tags = b"".join(struct.pack("<qQ", tag, 0) for tag in dynamic)
    count = 1 + bool(tags) + interpreter
    entry_offset = 64 + 56 * count
    address = 0x400000
    size = entry_offset + len(text) + len(tags)
    header = struct.pack("<16sHHIQQQIHHHHHH", b"\x7fELF\x02\x01\x01", 3 if tags else 2,
                         machine, 1, address + entry_offset, 64, 0, 0, 64, 56, count, 0, 0, 0)
    load = struct.pack("<IIQQQQQQ", 1, 5, 0, address, address, size, size, 4096)
    headers = [load]
    if tags:
        off = entry_offset + len(text)
        headers.append(struct.pack("<IIQQQQQQ", 2, 4, off, address + off, 0, len(tags), len(tags), 1))
    if interpreter:
        headers.append(struct.pack("<IIQQQQQQ", 3, 4, 0, 0, 0, 0, 0, 1))
    return header + b"".join(headers) + text + tags


def release_entries(binary="compute-cli", machine=62, target="x86_64-unknown-linux-musl"):
    root = Path(__file__).resolve().parents[1]
    elf = fixture_elf(machine)
    notices = gzip.compress(tar_bytes([("fixture/LICENSE", b"Fixture notice")]), mtime=0)
    scope = 'Application build inventory: packages emitted by this Cargo build, including build scripts and proc macros; dependency edges from locked metadata for the native build target. Excludes base-image OS packages, Rust toolchain internals and system libraries.'
    if binary == "compute-cli":
        scope += " Includes embedded browser bundle dependencies."
    binary_ref = "compute-pool:executable:" + binary
    component = "pkg:cargo/compute-client@1.0.0"
    sbom = {"bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
            "metadata": {
                "component": {"type": "application", "name": binary, "bom-ref": binary_ref, "version": "1.0.0",
                              "hashes": [{"alg": "SHA-256", "content": sha256(elf).hexdigest()}]},
                "properties": [
                    {"name": "compute-pool:target-triple", "value": target},
                    {"name": "compute-pool:notices-sha256", "value": sha256(notices).hexdigest()},
                    {"name": "compute-pool:inventory-scope", "value": scope},
            {"name": "compute-pool:cargo-lock-sha256", "value": sha256((root / "Cargo.lock").read_bytes()).hexdigest()},
            {"name": SOURCE_PROPERTY, "value": build_inputs_sha256(root)},
                ],
            }, "components": [{"name": "compute-client", "version": "1.0.0",
                               "type": "library", "bom-ref": component, "purl": component}],
            "dependencies": [{"ref": binary_ref, "dependsOn": [component]},
                             {"ref": component, "dependsOn": []}]}
    if binary == "compute-cli":
        assets = build_sbom({"packages": [], "resolve": {"nodes": []}})
        sbom["components"].extend(assets["components"])
        sbom["dependencies"].extend(assets["dependencies"])
    project_license = (root / "LICENSE").read_bytes()
    return [(DOC + "LICENSE", project_license), ("usr/local/bin/" + binary, elf),
            (NOTICES, notices), (SBOM, json.dumps(sbom).encode())]


class Export(ImageFixture, unittest.TestCase):
    tag = "compute-pool-client:offline-amd64"

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.archive = Path(temp.name) / "client.tar.gz"
        self.make_export(b"release validation fixture")

    def assert_signed_install(self, kit, *, provider):
        """Exercise the trusted checkout verifier. Never run fixture ELFs or Markdown."""
        scripts = Path(__file__).resolve().parent
        with tempfile.TemporaryDirectory(prefix="kit install ") as tmp:
            home = Path(tmp)
            sealed = home / "sealed-release"
            sealed.mkdir()
            name = "compute-pool-provider-0.1.0-linux-amd64.tar.gz" if provider else "compute-pool-desktop-0.1.0.zip"
            shutil.copyfile(kit, sealed / name)
            private, public = home / "key.pem", home / "compute-pool-release.pub.pem"

            def run(*args):
                result = subprocess.run(args, cwd=home, capture_output=True, timeout=20)
                self.assertEqual(result.returncode, 0, result.stderr.decode())
                return result.stdout

            run("openssl", "genpkey", "-algorithm", "ED25519", "-out", private)
            run("openssl", "pkey", "-in", private, "-pubout", "-out", public)
            run(sys.executable, scripts / "release-manifest.py", "sign", private, sealed, name,
                "--expect", name, sha256(kit.read_bytes()).hexdigest())
            verify = ("sh", scripts / "verify-release.sh", public, "./sealed-release", name)
            if provider:
                stage = home / "compute-pool-provider-install"
                stage.mkdir(mode=0o700)
                run(*verify, "--stage", stage)
                run("tar", "-xzf", stage / name, "-C", stage)
                installed = stage / "compute-pool-provider"
                guide = "PROVIDER-DOCKER.md"
                launchers = ("stage-provider-agent.sh", "start-provider.sh")
                expected = ("README.md", "provider-image.tar.gz", "compose.provider.yaml",
                            "examples/overnight-provider.json", "deploy/compute-pool-helper.service")
            else:
                receipt = run(sys.executable, scripts / "check-desktop-kit.py", sealed / name,
                              "--release-key", public, "--match-checkout", "--verify-only")
                self.assertEqual(json.loads(receipt)["checkout_match"], "native image and installer files")
                installed = home / "compute-pool-desktop"
                run(*verify, "--extract-desktop", installed)
                guide = "DOCKER.md"
                launchers = ("start.sh", "Start Compute Pool.command")
                expected = INSTALL_FILES
            files = {
                p.relative_to(installed).as_posix(): p.read_text(encoding="utf-8") if p.suffix == ".md" else ""
                for p in installed.rglob("*") if p.is_file()
            }
            check_file_links(files)
            self.assertFalse(set(expected) - files.keys())
            groups = documented_tools()
            sessions = ("Inspect", "Operator") if provider else ("Monitor", "Jobs")
            self.assertEqual(tool_groups(files[guide]), {label: groups[label] for label in sessions})
            self.assertEqual("pause-new" in files[guide], provider)
            self.assertNotIn("pool_payment_checkout", files[guide])
            for launcher in launchers:
                self.assertTrue(os.access(installed / launcher, os.X_OK))
                self.assertIn(launcher, files[guide])
            for text in files.values():
                self.assertNotIn("scripts/", text)
                self.assertNotIn("<!-- checkout only -->", text)
            self.assertIn("## Features", files["README.md" if provider else guide])
            self.assertIn("POOL_PEER_LAN_IP", files[guide])
            for stale in ("absent.md", "#removed-heading", "../README.md"):
                with self.subTest(link=stale), self.assertRaisesRegex(ValueError, "Broken bundled"):
                    check_file_links({**files, guide: files[guide] + f"\n[obsolete]({stale})\n"})

    def test_runtime_fields_are_exact(self):
        cfg = self.verify()
        check_runtime(cfg, "consumer", "amd64")
        for field, value in [("Volumes", {}), ("Healthcheck", {}), ("Env", ["HOME=/tmp"]),
                             ("WorkingDir", "/"), ("User", "0")]:
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "runtime configuration"):
                check_runtime(dict(cfg, config=dict(cfg["config"], **{field: value})), "consumer", "amd64")

    def test_rejects_mismatched_uncompressed_layer_identity(self):
        # All compressed blob descriptors remain valid in this fixture.
        self.config["rootfs"]["diff_ids"] = ["sha256:" + "0" * 64]
        old = self.docker["Config"]
        config, self.docker["Config"] = self.blob(json.dumps(self.config).encode(), "config.v1+json")
        del self.files[old]
        old = "blobs/" + self.index["manifests"][0]["digest"].replace(":", "/")
        manifest = json.loads(self.files.pop(old))
        manifest["config"] = config
        new, _ = self.blob(json.dumps(manifest).encode(), "manifest.v1+json")
        new["annotations"] = self.index["manifests"][0]["annotations"]
        self.index["manifests"] = [new]
        with self.assertRaisesRegex(ValueError, "uncompressed layer digest"):
            self.verify()

    def test_package_uses_validated_snapshot_through_source_changes(self):
        self.verify()
        original = self.archive.read_bytes()
        with verified_image(self.archive, self.tag) as (snapshot, details, digest):
            self.archive.write_bytes(b"replacement")
            self.assertEqual(details.config, self.config)
            self.assertEqual(snapshot.read_bytes(), original)
            self.assertEqual(digest, sha256(original).hexdigest())
        self.assertFalse(snapshot.exists())

    def test_rejects_compressed_and_expanded_archive_limits(self):
        self.verify()
        for limit in ("MAX_COMPRESSED", "MAX_EXPANDED"):
            with self.subTest(limit=limit), patch("offline_image." + limit, 48):
                with self.assertRaises(ValueError), verified_image(self.archive, self.tag):
                    self.fail("published oversized image")
                with self.assertRaises(ValueError):
                    image_config(self.archive, self.tag)

    def test_kit_is_published_only_once_and_only_after_success(self):
        output = self.archive.with_name("kit")
        with self.assertRaises(OSError), new_kit(output) as target:
            target.write(b"partial")
            raise OSError("fixture failure")
        self.assertFalse(output.exists())
        with new_kit(output) as target:
            target.write(b"complete")
            self.assertFalse(output.exists())
        with self.assertRaises(FileExistsError), new_kit(output) as target:
            target.write(b"other")
        self.assertEqual(output.read_bytes(), b"complete")

    def assert_oversize_kit_is_not_published(self, argv, budget, output):
        with (
            patch("kit_budget." + budget, 1),
            patch("sys.argv", [str(arg) for arg in (*argv, output)]),
            self.assertRaisesRegex(ValueError, "Release kit must contain between 1 and 1 bytes"),
        ):
            runpy.run_path(str(argv[0]), run_name="__main__")
        self.assertFalse(output.exists())

    def test_agreeing_metadata(self):
        self.assertEqual(self.verify(), self.config)

    def test_provider_docker_schema2_manifest(self):
        docker_media = "application/vnd.docker.distribution.manifest.v2+json"
        docker_config = "application/vnd.docker.container.image.v1+json"
        oci_media = "application/vnd.oci.image.manifest.v1+json"
        oci_config = "application/vnd.oci.image.config.v1+json"
        layer = tar_bytes(release_entries("compute-agent"))
        for descriptor_media, document_media, config_media, accepted in [
            (docker_media, docker_media, docker_config, True),
            (docker_media, oci_media, docker_config, False),
            (docker_media, docker_media, oci_config, False),
            (oci_media, oci_media, docker_config, False),
        ]:
            with self.subTest(descriptor=descriptor_media, manifest=document_media, config=config_media):
                self.make_export(layer, provider=True)
                descriptor = self.index["manifests"][0]
                manifest = json.loads(self.files.pop("blobs/sha256/" + descriptor["digest"][7:]))
                manifest["mediaType"] = document_media
                manifest["config"]["mediaType"] = config_media
                manifest["layers"][0]["mediaType"] = "application/vnd.docker.image.rootfs.diff.tar.gzip"
                replacement, _ = self.blob(json.dumps(manifest).encode(), "manifest.v1+json")
                descriptor.update(replacement, mediaType=descriptor_media)
                if accepted:
                    self.assertEqual(self.verify(), self.config)
                    with verified_image(self.archive, self.tag, release=("provider", "amd64")) as (_, details, _):
                        self.assertEqual(details.config, self.config)
                else:
                    with self.assertRaisesRegex(ValueError, "unsupported (manifest|descriptor)"):
                        self.verify()

    def check_release(self, entries):
        self.make_export(desktop_layer(entries))
        # First prove the outer OCI and Docker records still agree about every modified byte.
        self.assertEqual(self.verify(), self.config)
        with verified_image(self.archive, self.tag, release=("consumer", "amd64")) as (_, details, digest):
            self.assertEqual(details.config, self.config)
            self.assertEqual(digest, sha256(self.archive.read_bytes()).hexdigest())

    def test_static_elf_contract(self):
        pie = fixture_elf(dynamic=(7, 9, 0))
        self.assertEqual(elf_sha256(BytesIO(pie), "amd64", 4096), sha256(pie).hexdigest())
        original = fixture_elf()
        wrong_entry = bytearray(original)
        struct.pack_into("<Q", wrong_entry, 24, 0)
        wrong_offset = bytearray(original)
        struct.pack_into("<Q", wrong_offset, 32, 8192)
        bad_range = bytearray(original)
        struct.pack_into("<Q", bad_range, 64 + 32, 16384)
        for case, data in [("truncated header", original[:20]), ("no segments", original[:64]),
                           ("unmapped entry", wrong_entry), ("table outside file", wrong_offset),
                           ("load beyond EOF", bad_range), ("runtime loader", fixture_elf(interpreter=True)),
                           ("required library", fixture_elf(dynamic=(1, 0))),
                           ("unterminated dynamic table", fixture_elf(dynamic=(7,)))]:
            with self.subTest(case=case), self.assertRaises(ValueError):
                elf_sha256(BytesIO(data), "amd64", 4096)

    def test_release_layer_budget_counts_all_layers_and_tar_padding(self):
        entries = release_entries()
        first = desktop_layer(entries[:2])
        second = tar_bytes(entries[2:])
        combinations = [
            ("multiple layers", [first, second]),
            ("padding after the tar footer", [desktop_layer(entries) + bytes(1024)]),
        ]
        release = ("consumer", "amd64")
        for label, layers in combinations:
            with self.subTest(label=label):
                self.make_export(layers)
                self.assertEqual(self.verify(), self.config)
                expanded = sum(map(len, layers))
                with patch("offline_image.MAX_RUNTIME_BYTES", expanded):
                    self.assertEqual(image_config(self.archive, self.tag, release=release), self.config)
                with patch("offline_image.MAX_RUNTIME_BYTES", expanded - 1):
                    self.assertEqual(self.verify(), self.config)
                    with self.assertRaisesRegex(ValueError, "runtime layers exceed"):
                        image_config(self.archive, self.tag, release=release)

    def test_release_archive_budget_bounds_packed_and_expanded_envelopes(self):
        self.make_export(desktop_layer(release_entries()))
        self.assertEqual(self.verify(), self.config)
        packed_size = self.archive.stat().st_size
        release = ("consumer", "amd64")
        with patch("offline_image.MAX_RELEASE_ARCHIVE_BYTES", packed_size - 1):
            with self.assertRaisesRegex(ValueError, "invalid archive file"):
                with verified_image(self.archive, self.tag, release=release):
                    self.fail("snapshotted oversized release")
        with patch("offline_image.MAX_RELEASE_ARCHIVE_BYTES", packed_size):
            with self.assertRaisesRegex(ValueError, "archive exceeds byte limit"):
                image_config(self.archive, self.tag, release=release)

    def test_release_accepts_matching_contents(self):
        self.check_release(release_entries())

    def test_release_requires_private_desktop_directories_in_every_layer(self):
        files = release_entries()
        layers = [desktop_layer(files)]
        for name in ("state", "run/compute-client"):
            with self.subTest(name=name, fault="missing"):
                self.make_export(tar_bytes([*files, *(d for d in DESKTOP_DIRS if d[0] != name)]))
                self.verify()
                with self.assertRaisesRegex(ValueError, "missing desktop private directory"):
                    image_config(self.archive, self.tag, release=("consumer", "amd64"))
            for metadata in [(0, 10001, 0o700), (10001, 0, 0o700), (10001, 10001, 0o500),
                             (10001, 10001, 0o770), (10001, 10001, 0o2700)]:
                with self.subTest(name=name, metadata=metadata):
                    self.make_export([*layers, tar_bytes([(name, metadata)])])
                    self.verify()
                    with self.assertRaisesRegex(ValueError, "private directory ownership or permissions"):
                        image_config(self.archive, self.tag, release=("consumer", "amd64"))
        self.make_export([*layers, tar_bytes([("run", (0, 0, 0o700))])])
        self.verify()
        with self.assertRaisesRegex(ValueError, "run directory ownership or permissions"):
            image_config(self.archive, self.tag, release=("consumer", "amd64"))

    def test_provider_still_accepts_root_owned_state_at_bind_mount(self):
        self.make_export([tar_bytes([("state", None)]), tar_bytes(release_entries("compute-agent"))],
                         provider=True)
        self.verify()
        self.assertEqual(image_config(self.archive, self.tag, release=("provider", "amd64")), self.config)

    def test_release_checks_platform_advertised_by_manifest_descriptor(self):
        for role, arch, machine, triple in [
            ("consumer", "amd64", 62, "x86_64-unknown-linux-musl"),
            ("consumer", "arm64", 183, "aarch64-unknown-linux-musl"),
            ("provider", "amd64", 62, "x86_64-unknown-linux-musl"),
        ]:
            program = "compute-agent" if role == "provider" else "compute-cli"
            build_layer = tar_bytes if role == "provider" else desktop_layer
            self.make_export(build_layer(release_entries(program, machine, triple)),
                             provider=role == "provider", arch=arch)
            descriptor = self.index["manifests"][0]
            for platform, valid in [
                ({"os": "linux", "architecture": arch}, True),
                ({"os": "linux", "architecture": arch, "variant": "v8" if arch == "arm64" else "v1"}, True),
                ({"os": "windows", "architecture": arch}, False),
                ({"os": "linux", "architecture": "amd64" if arch == "arm64" else "arm64"}, False),
                ({"os": "linux", "architecture": arch, "variant": "v9"}, False),
                ({"os": "linux", "architecture": arch, "os.features": ["extra"]}, False),
                ({"os": "linux"}, False),
                (None, False),
            ]:
                with self.subTest(role=role, arch=arch, platform=platform):
                    descriptor["platform"] = platform
                    if valid:
                        self.verify()
                        self.assertEqual(image_config(self.archive, self.tag, release=(role, arch)),
                                         self.config)
                    else:
                        with self.assertRaisesRegex(ValueError, "platform"):
                            self.verify()
                        with self.assertRaisesRegex(ValueError, "platform"):
                            image_config(self.archive, self.tag, release=(role, arch))

    def test_source_fingerprint_covers_peer_paths_content_and_excludes_local_files(self):
        root = self.archive.parent / "source"
        src = root / "crates/compute-client/src"
        src.mkdir(parents=True)
        (root / ".dockerignore").write_text("**\n!.dockerignore\n!crates/compute-client/src/**/*.rs\n")
        peer = src / "peer.rs"
        peer.write_text("fn main() {}\n")
        before = build_inputs_sha256(root, check_context=True)
        local = root / "local.log"
        local.write_text("outside build context")
        self.assertEqual(build_inputs_sha256(root), before)
        with self.assertRaisesRegex(ValueError, "differ from allowlist"):
            build_inputs_sha256(root, check_context=True)
        local.unlink()
        peer.rename(src / "peer_routes.rs")
        renamed = build_inputs_sha256(root, check_context=True)
        self.assertNotEqual(renamed, before)
        (src / "peer_routes.rs").write_text("fn changed() {}\n")
        self.assertNotEqual(build_inputs_sha256(root), renamed)

    def test_source_fingerprint_tracks_final_offline_image_recipes(self):
        root = self.archive.parent / "checkout"
        root.mkdir()
        rules = (Path(__file__).resolve().parents[1] / ".dockerignore").read_text()
        # Exercise the real allowlist in an isolated checkout with tiny inputs.
        for rule in rules.splitlines():
            if rule.startswith("!") and "*" not in rule:
                path = root / rule[1:]
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
        (root / ".dockerignore").write_text(rules)
        for recipe in ("scripts/build-offline-image.sh", "scripts/package-desktop-rootfs.py",
                       "scripts/save-desktop-image.sh", "scripts/save-desktop-image.py"):
            with self.subTest(recipe=recipe):
                before = build_inputs_sha256(root)
                (root / recipe).write_text("changed image recipe\n")
                self.assertNotEqual(build_inputs_sha256(root), before)

    def test_release_rejects_stale_source_lock_and_frontend(self):
        *files, (name, data) = release_entries()
        for field, error in [(SOURCE_PROPERTY, "Docker build inputs"), ("compute-pool:cargo-lock-sha256", "Cargo.lock")]:
            with self.subTest(field=field):
                sbom = json.loads(data)
                next(p for p in sbom["metadata"]["properties"] if p["name"] == field)["value"] = "9" * 64
                with self.assertRaisesRegex(ValueError, error):
                    self.check_release([*files, (name, json.dumps(sbom).encode())])
        sbom = json.loads(data)
        bundle = next(c for c in sbom["components"] if c["type"] == "file")
        bundle["hashes"][0]["content"] = "9" * 64
        with self.assertRaisesRegex(ValueError, "browser assets"):
            self.check_release([*files, (name, json.dumps(sbom).encode())])
        *files, (name, data) = release_entries(binary="compute-agent")
        sbom = json.loads(data)
        sbom["components"].append(bundle)
        self.make_export(tar_bytes([*files, (name, json.dumps(sbom).encode())]), provider=True)
        self.verify()
        with self.assertRaisesRegex(ValueError, "browser assets"), verified_image(
                self.archive, self.tag, release=("provider", "amd64")):
            self.fail("Provider kit accepted browser inventory")

    def test_provider_kit_refuses_stale_or_absent_checkout_binding(self):
        *files, (name, data) = release_entries(binary="compute-agent")
        for stale in (True, False):
            with self.subTest(stale=stale):
                sbom = json.loads(data)
                props = sbom["metadata"]["properties"]
                prop = next(p for p in props if p["name"] == SOURCE_PROPERTY)
                if stale:
                    prop["value"] = "0" * 64
                else:
                    props.remove(prop)
                self.make_export(tar_bytes([*files, (name, json.dumps(sbom).encode())]), provider=True)
                self.verify()
                with self.assertRaisesRegex(ValueError, "Docker build inputs"), verified_image(
                        self.archive, self.tag, release=("provider", "amd64")):
                    self.fail("Provider kit accepted a different checkout")

    def test_release_allows_repeated_directories_but_rejects_replaced_files_across_layers(self):
        license_entry, binary, notices, sbom = release_entries(binary="compute-agent")
        directory = ("usr", None)
        layers = [tar_bytes([directory, binary]), tar_bytes([directory, license_entry, notices, sbom])]
        self.make_export(layers, provider=True)
        self.verify()
        with verified_image(self.archive, self.tag, release=("provider", "amd64")) as (_, details, _):
            self.assertEqual(details.config, self.config)
        self.make_export([*layers, tar_bytes([directory, binary])], provider=True)
        self.verify()
        with self.assertRaises(ValueError), verified_image(self.archive, self.tag, release=("provider", "amd64")):
            self.fail("published a release with a repeated executable")

    def test_release_rejects_missing_duplicate_and_nonregular_payloads(self):
        entries = release_entries()
        for index, (name, _) in enumerate(entries):
            for change, members in [
                ("missing", entries[:index] + entries[index + 1:]),
                ("duplicate", [*entries, entries[index]]),
                ("symlink", [*entries[:index], (name, "elsewhere"), *entries[index + 1:]]),
            ]:
                with self.subTest(member=name, change=change), self.assertRaises(ValueError):
                    self.check_release(members)

    def test_release_rejects_modified_elf_notices_and_sbom(self):
        license_entry, binary, notices, (sbom_path, original) = release_entries()
        variants = {
            "changed project license": [(license_entry[0], b"different license"), binary, notices,
                                        (sbom_path, original)],
            "changed ELF": [license_entry, (binary[0], binary[1] + b"other build"), notices, (sbom_path, original)],
            "swapped notices": [license_entry, binary, (NOTICES, gzip.compress(tar_bytes([("other/LICENSE", b"other")]))),
                                (sbom_path, original)],
            "different ELF architecture with matching SHA-256": release_entries(machine=183),
        }
        for field in ("component", "target", "duplicate digest"):
            sbom = json.loads(original)
            meta = sbom["metadata"]
            if field == "component":
                meta["component"]["name"] = "compute-agent"
            elif field == "target":
                meta["properties"][0]["value"] = "aarch64-unknown-linux-musl"
            else:
                meta["properties"].append(dict(meta["properties"][1]))
            variants[field] = [license_entry, binary, notices, (sbom_path, json.dumps(sbom).encode())]
        for change, entries in variants.items():
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.check_release(entries)

    def test_offline_build_wrapper_verifies_export_before_publication(self):
        # Exercise the real shell, compressor and archive verifier with a fixture
        # engine. Native compilation and execution belong to the Linux workflow.
        temp = self.archive.parent
        docker = temp / "docker"
        docker.write_text("""#!/bin/sh
set -eu
if [ "$1" = --host ]; then shift 2; fi
case "$1 $2" in
    'context inspect') echo unix:///fixture/docker.sock ;;
    'info --format') echo "linux/$ARCH" ;;
  'buildx build')
    [ "$7" = --target ] && [ "$8" = "$ROLE-artifacts" ] || exit 1
    for arg do
      case "$arg" in type=local,dest=*)
        dest=${arg#type=local,dest=}
        mkdir -p "$dest"
        cp "$ROOTFS_TAR" "$dest/rootfs.tar"
      ;; esac
    done ;;
  'image load')
    [ "$3" = --input ]
    stage=${4%/*}
    [ ! -e "$stage/export/rootfs.tar" ]
    [ ! -e "$stage/image.tar" ]
    printf '%s\n' "$4" >> "$LOAD_LOG"
    ;;
'image inspect')
    if [ "$4" = '{{.Id}}' ]; then echo "$5"; else echo "$ARCH"; fi ;;
      'run --rm') exit "$RUN_STATUS" ;;
    *) echo "Unexpected fixture engine command: $*" >&2; exit 1 ;;
esac
""")
        docker.chmod(0o755)
        script = Path(__file__).resolve().with_name("build-offline-image.sh")
        rootfs = temp / "rootfs.tar"
        output = temp / "result"
        load_log = temp / "load.log"
        env = {**os.environ, "PATH": str(temp) + os.pathsep + os.environ["PATH"],
               "ROOTFS_TAR": str(rootfs), "RUN_STATUS": "0", "LOAD_LOG": str(load_log)}
        for role, arch, binary, machine, name in [
            ("desktop", "arm64", "compute-cli", 183, "client-linux-arm64.tar.gz"),
            ("provider", "amd64", "compute-agent", 62, "provider-linux-amd64.tar.gz"),
            ("provider", "arm64", "compute-agent", 183, "provider-linux-arm64.tar.gz"),
        ]:
            with self.subTest(role=role, arch=arch):
                target = ("aarch64" if arch == "arm64" else "x86_64") + "-unknown-linux-musl"
                entries = release_entries(binary, machine, target)
                test_env = {**env, "ARCH": arch, "ROLE": role}
                args = ["sh", script, role, output]
                for notice_present, native_status in [(False, "0"), (True, "9"), (True, "0")]:
                    load_log.unlink(missing_ok=True)
                    build_layer = desktop_layer if role == "desktop" else tar_bytes
                    rootfs.write_bytes(build_layer(entries if notice_present else entries[:-1]))
                    result = subprocess.run(args, env={**test_env, "RUN_STATUS": native_status},
                                            capture_output=True)
                    self.assertEqual(result.returncode == 0, notice_present and native_status == "0",
                                     result.stderr.decode())
                    self.assertEqual((output / name).exists(), result.returncode == 0)
                    self.assertEqual(load_log.exists(), notice_present)
                    self.assertFalse(list(output.glob(".static-build.*")))
                expected = temp / f"{role}-{arch}-save.tar"
                subprocess.run(["sh", script.with_name("save-desktop-image.sh"), "--role", role,
                                arch, rootfs, expected], env=test_env, check=True)
                self.assertEqual(gzip.decompress((output / name).read_bytes()), expected.read_bytes())
                self.assertNotEqual(subprocess.run(args, env=test_env, capture_output=True).returncode, 0)

    def test_provider_kit_uses_only_verified_image_metadata(self):
        packager = Path(__file__).with_name("package-provider-kit.py")
        kit = self.archive.with_name("provider-kit.tar.gz")
        entries = release_entries(binary="compute-agent")
        command = [sys.executable, packager, self.archive, kit]
        self.make_export(tar_bytes(entries[:-1]), provider=True)
        self.verify()
        rejected = subprocess.run(command, capture_output=True)
        self.assertNotEqual(rejected.returncode, 0)
        self.assertFalse(kit.exists())
        self.make_export(tar_bytes(entries), provider=True)
        self.verify()
        result = subprocess.run(command, check=True, capture_output=True, text=True)
        self.assertEqual(result.stdout.strip(), sha256(kit.read_bytes()).hexdigest())
        self.assert_signed_install(kit, provider=True)
        self.assert_oversize_kit_is_not_published(
            command[1:-1], "MAX_NATIVE_KIT_BYTES", kit.with_name("oversize-provider.tar.gz"),
        )
        with tarfile.open(kit) as tar:
            prefix = "compute-pool-provider/"
            check_bundled_docs(tar, prefix)
            self.assertIn(prefix + "compose.provider.lan.yaml", tar.getnames())
            unit = ConfigParser(interpolation=None)
            unit.read_string(tar.extractfile(prefix + "deploy/compute-pool-helper.service").read().decode())
            service = unit["Service"]
            # The running poller holds a read-only bind mount on this directory.
            # Keep its inode across both restart and separate stop/start commands.
            self.assertEqual(service["RuntimeDirectory"], "compute-pool")
            self.assertEqual(service["RuntimeDirectoryPreserve"], "yes")
            self.assertEqual((service["User"], service["Group"]), ("root", "compute-pool"))
            self.assertEqual((service["RuntimeDirectoryMode"], service["UMask"]), ("0750", "0077"))
            self.assertIn(" /run/compute-pool/worker.sock", service["ExecStart"])
            compose = tar.extractfile(prefix + "compose.provider.yaml").read().decode()
            self.assertIn(
                "target: /run/compute-pool read_only: true bind: {create_host_path: false}",
                " ".join(compose.split()),
            )
            self.assertIn(prefix + "examples/overnight-provider.json", tar.getnames())
            self.assertTrue(tar.getmember(prefix + "stage-provider-agent.sh").mode & 0o100)
            self.assertNotIn(prefix + "compute-agent", tar.getnames())
            self.assertNotIn(prefix + "workspace.cdx.json", tar.getnames())
            self.assertNotIn(prefix + "notices.zip", tar.getnames())
            image = tar.extractfile(prefix + "provider-image.tar.gz").read()
            self.assertEqual(image, self.archive.read_bytes())
            with tarfile.open(fileobj=BytesIO(image), mode="r:gz") as saved:
                manifest, = json.load(saved.extractfile("manifest.json"))
                config = saved.extractfile(manifest["Config"]).read()
                descriptor, = json.load(saved.extractfile("index.json"))["manifests"]
                raw_manifest = saved.extractfile("blobs/sha256/" + descriptor["digest"][7:]).read()
            self.assertEqual(tar.extractfile(prefix + "provider-image.ids").read().decode().splitlines(),
                             ["sha256:" + sha256(blob).hexdigest() for blob in (config, raw_manifest)])
            self.assertEqual(tar.extractfile(prefix + "provider-image.sha256").read().decode(),
                             f"{sha256(image).hexdigest()}  provider-image.tar.gz\n")

    def test_arm64_provider_kit_rejects_the_wrong_architecture(self):
        script = Path(__file__).with_name("package-provider-kit.py")
        kit = self.archive.with_name("provider-kit.tar.gz")
        entries = release_entries(binary="compute-agent", machine=183, target="aarch64-unknown-linux-musl")
        self.make_export(tar_bytes(entries), provider=True, arch="arm64")
        self.verify()
        command = [sys.executable, script, self.archive, kit]
        result = subprocess.run(command, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(kit.exists())
        result = subprocess.run([*command, "--arch", "arm64"], capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr.decode())
        with tarfile.open(kit) as archive:
            with archive.extractfile("compute-pool-provider/provider-image.arch") as architecture:
                self.assertEqual(architecture.read(), b"arm64\n")
        verify = runpy.run_path(str(script.with_name("check-provider-kit.py")))["check_candidate"]
        digest = sha256(kit.read_bytes()).hexdigest()
        verify(kit, digest, "arm64")
        with self.assertRaisesRegex(ValueError, "Choose the amd64"):
            verify(kit, digest, "amd64")

    def test_provider_checkout_match_before_staging(self):
        scripts = Path(__file__).resolve().parent
        verify = runpy.run_path(str(scripts / "check-provider-kit.py"))["check_candidate"]
        candidate = self.archive.with_name("provider.tar.gz")
        target = self.archive.parent / "staged"
        self.make_export(tar_bytes(release_entries("compute-agent")), provider=True)
        self.verify()
        outcome = subprocess.run([sys.executable, scripts / "package-provider-kit.py", self.archive, candidate],
                                 check=True, capture_output=True, text=True)
        digest = outcome.stdout.strip()
        with tarfile.open(candidate) as kit:
            files = {entry.name.removeprefix(PROVIDER_ROOT): kit.extractfile(entry).read() for entry in kit}
        altered = self.archive.with_name("changed.tar.gz")
        for name, reason in [
            ("stage-provider-agent.sh", "differs from the release checkout"),
            ("deploy/compute-pool-helper.service", "differs from the release checkout"),
            ("PROVIDER-DOCKER.md", "differs from the release checkout"),
            ("provider-image.ids", "image IDs differ"),
            ("provider-image.tar.gz", "image checksum mismatch"),
        ]:
            with self.subTest(name=name):
                with tarfile.open(altered, "w:gz") as kit:
                    for member, data in files.items():
                        payload = data + b"\n" if member == name else data
                        kit.addfile(provider_header(member, len(payload)), BytesIO(payload))
                with self.assertRaisesRegex(ValueError, reason):
                    verify(altered, sha256(altered.read_bytes()).hexdigest(), "amd64", target)
                self.assertFalse(target.exists())
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            verify(candidate, "0" * 64, "amd64", target)
        verify(candidate, digest, "amd64", target)
        for name, data in files.items():
            self.assertEqual((target / name).read_bytes(), data)
        with self.assertRaisesRegex(ValueError, "new provider staging"):
            verify(candidate, digest, "amd64", target)

    def test_bounded_read_rejects_a_write_with_restored_mtime(self):
        path = self.archive
        path.write_bytes(b"original")
        if os.name == "nt":
            def attempt_write(stream):
                with self.assertRaises(PermissionError):
                    path.write_bytes(b"modified")
                return stream.read()

            self.assertEqual(read_file(path, attempt_write), b"original")
            self.assertEqual(path.read_bytes(), b"original")
            return

        before = path.stat()

        def read_and_change(stream):
            payload = stream.read()
            time.sleep(0.05)
            path.write_bytes(b"modified")
            os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))
            return payload

        with self.assertRaisesRegex(ValueError, "changed while reading"):
            read_file(path, read_and_change)

    def test_desktop_checkout_match(self):
        """Run on each host without Docker, shell utilities or a live workload."""
        checker = runpy.run_path(str(Path(__file__).with_name("check-desktop-kit.py")))
        root = self.archive.parent / "extracted"
        images = root / "dist/docker"
        images.mkdir(parents=True)
        for name, data in installer_files(Path(__file__).resolve().parents[1], provider=False):
            (root / name).write_bytes(data)
        *files, (name, data) = release_entries()
        sbom = json.loads(data)
        prop = next(p for p in sbom["metadata"]["properties"] if p["name"] == SOURCE_PROPERTY)
        self.archive = images / "client-linux-amd64.tar.gz"
        verify = checker["verify_native_image"]

        def prepare():
            self.make_export(desktop_layer([*files, (name, json.dumps(sbom).encode())]))
            self.verify()
            digest = sha256(self.archive.read_bytes()).hexdigest()
            (images / "SHA256SUMS").write_bytes(f"{digest}  {self.archive.name}\n".encode())
            (images / "client-linux-amd64.ids").write_bytes(
                f"sha256:{Path(self.docker['Config']).name}\n{self.index['manifests'][0]['digest']}\n".encode()
            )
            self.assertEqual(verify(root, "amd64")["image_sha256"], digest)

        prepare()
        verify(root, "amd64", match_checkout=True)
        prop["value"] = "0" * 64
        prepare()  # Recalculate both image IDs and the archive checksum for the stale SBOM.
        with self.assertRaisesRegex(ValueError, "Docker build inputs differ"):
            verify(root, "amd64", match_checkout=True)

    def test_desktop_kit_checks_every_arch_and_ignores_detached_metadata(self):
        root = self.archive.parent / "desktop"
        scripts = root / "scripts"
        scripts.mkdir(parents=True)
        project_scripts = Path(__file__).resolve().parent
        packager = scripts / "package-desktop-kit.py"
        shutil.copyfile(project_scripts / packager.name, packager)
        (root / "docs").mkdir()
        shutil.copyfile(project_scripts.parent / "docs/commands.md", root / "docs/commands.md")
        for name in INSTALL_FILES:
            shutil.copyfile(project_scripts.parent / name, root / name)
        images = root.parent / "incoming"
        images.mkdir(parents=True)
        detached = ["x86_64.cdx.json", "aarch64.cdx.json", "notices-complete.zip"]
        for name in detached:
            (images / name).write_bytes(b"stale external contents")
        digests = []
        image_ids = {}
        for arch, machine, target in [("amd64", 62, "x86_64-unknown-linux-musl"),
                                      ("arm64", 183, "aarch64-unknown-linux-musl")]:
            self.archive = images / f"client-linux-{arch}.tar.gz"
            entries = release_entries(machine=machine, target=target)
            self.make_export(desktop_layer(entries), arch=arch)
            self.verify()
            digests.append(f"{sha256(self.archive.read_bytes()).hexdigest()}  {self.archive.name}\n")
            image_ids[f"client-linux-{arch}.ids"] = (
                "sha256:" + Path(self.docker["Config"]).name + "\n" + self.index["manifests"][0]["digest"] + "\n"
            ).encode("ascii")

        kit = root / "desktop.zip"
        command = [sys.executable, packager, kit, "--images", images]
        env = {**os.environ, "PYTHONPATH": str(project_scripts)}
        valid_arm = self.archive.read_bytes()
        self.make_export(desktop_layer(release_entries()), arch="arm64")
        self.verify()
        before = set(root.iterdir())
        failure = subprocess.run(command, capture_output=True, env=env)
        self.assertNotEqual(failure.returncode, 0)
        self.assertFalse(kit.exists())
        self.assertEqual(set(root.iterdir()), before)
        self.assertFalse((images / "SHA256SUMS").exists())
        self.archive.write_bytes(valid_arm)
        snapshots = []

        @contextmanager
        def track_snapshot(*args, **kwargs):
            self.assertFalse(any(path.exists() for path in snapshots))
            with verified_image(*args, **kwargs) as checked:
                snapshots.append(checked[0])
                yield checked

        with (patch("sys.argv", list(map(str, command[1:]))),
              patch("offline_image.verified_image", track_snapshot)):
            runpy.run_path(str(packager), run_name="__main__")
        self.assertEqual(len(snapshots), 2)
        self.assert_oversize_kit_is_not_published(
            [packager, "--images", images], "MAX_UNIVERSAL_DESKTOP_KIT_BYTES",
            kit.with_name("oversize-universal.zip"),
        )
        self.assertFalse(any(path.exists() for path in snapshots))
        self.assert_signed_install(kit, provider=False)
        checker = runpy.run_path(str(project_scripts / "check-desktop-kit.py"))
        with zipfile.ZipFile(kit) as archive:
            prefix = "Compute Pool/dist/docker/"
            self.assertIn("Compute Pool/compose.lan.yaml", archive.namelist())
            self.assertIn("Compute Pool/desktop-mcp.py", archive.namelist())
            for name in detached:
                self.assertNotIn(prefix + name, archive.namelist())
            self.assertEqual(archive.read(prefix + "SHA256SUMS").decode(), "".join(digests))
            for name, ids in image_ids.items():
                self.assertEqual(archive.read(prefix + name), ids)
                self.assertEqual((images / name).read_bytes(), ids)
            for path in images.glob("*.tar.gz"):
                self.assertEqual(archive.read(prefix + path.name), path.read_bytes())

        for arch in ARCHITECTURES:
            image = f"client-linux-{arch}.tar.gz"
            with kit.open("rb") as stream:
                extracted = extract_native(stream, root.parent / f"installed-{arch}", arch)
            checker["verify_native_image"](extracted, arch, match_checkout=True)
            for name in INSTALL_FILES:
                with self.subTest(arch=arch, name=name):
                    path = extracted / name
                    original = path.read_bytes()
                    path.write_bytes(original + b"\n")
                    with self.assertRaisesRegex(ValueError, "differs from the release checkout") as mismatch:
                        checker["match_installer_files"](extracted)
                    self.assertIn(name, str(mismatch.exception))
                    path.write_bytes(original)
            for name in ("desktop-mcp.py", "start.ps1"):
                (extracted / name).write_bytes(b"stale")
            with self.assertRaisesRegex(ValueError, "start.ps1, desktop-mcp.py"):
                checker["match_installer_files"](extracted)
            self.assertEqual({p.name for p in (extracted / "dist/docker").iterdir()},
                             {"SHA256SUMS", f"client-linux-{arch}.ids", image})
            self.assertEqual((extracted / "dist/docker" / image).read_bytes(), (images / image).read_bytes())
        # Reassembly on another host must preserve the release hash even if the
        # checkout lacks POSIX modes or ZIP's local timezone differs.
        second = root / "repeat.zip"
        launcher = root / "start.sh"
        os.utime(launcher, (981158400, 981158400))
        launcher.chmod(0o600)
        subprocess.run([sys.executable, packager, second, "--images", images],
                       check=True, capture_output=True, env={**env, "TZ": "Etc/GMT+8"})
        self.assertEqual(sha256(kit.read_bytes()).digest(), sha256(second.read_bytes()).digest())
        with zipfile.ZipFile(second) as archive:
            for info in archive.infolist():
                name = info.filename.removeprefix("Compute Pool/")
                self.assertEqual(info.date_time, (1980, 1, 1, 0, 0, 0))
                self.assertEqual(info.create_system, 3)
                expected_mode = 0o755 if name in {"start.sh", "Start Compute Pool.command"} else 0o644
                self.assertEqual(info.external_attr >> 16, 0o100000 | expected_mode)

    def test_single_arch_desktop_kit_needs_only_its_image_and_preserves_existing_companions(self):
        packager = Path(__file__).with_name("package-desktop-kit.py")
        for arch, machine, target in [("amd64", 62, "x86_64"), ("arm64", 183, "aarch64")]:
            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as directory:
                images = Path(directory)
                self.archive = images / f"client-linux-{arch}.tar.gz"
                self.make_export(desktop_layer(release_entries(machine=machine, target=target + "-unknown-linux-musl")), arch=arch)
                self.verify()
                sums = images / "SHA256SUMS"
                sums.write_bytes(b"existing image-only distribution")
                kit = images / "native.zip"
                subprocess.run([sys.executable, packager, "--images", images, "--arch", arch, kit],
                               check=True, capture_output=True)
                self.assert_oversize_kit_is_not_published(
                    [packager, "--images", images, "--arch", arch], "MAX_NATIVE_KIT_BYTES",
                    kit.with_name("oversize-native.zip"),
                )
                self.assertEqual(sums.read_bytes(), b"existing image-only distribution")
                prefix = "Compute Pool/dist/docker/"
                with zipfile.ZipFile(kit) as archive:
                    self.assertEqual({name.removeprefix(prefix) for name in archive.namelist() if name.startswith(prefix)},
                                     {self.archive.name, f"client-linux-{arch}.ids", "SHA256SUMS"})
                    self.assertEqual(archive.read(prefix + self.archive.name), self.archive.read_bytes())
                    digest = sha256(self.archive.read_bytes()).hexdigest()
                    self.assertEqual(archive.read(prefix + "SHA256SUMS").decode().split(), [digest, self.archive.name])
                    self.assertIn("Compute Pool/start.ps1", archive.namelist())
                    self.assertIn("Compute Pool/start.sh", archive.namelist())

    def test_rejects_second_docker_tag(self):
        self.docker["RepoTags"].append("another-project:latest")
        with self.assertRaisesRegex(ValueError, "Docker tag"):
            self.verify()

    def test_rejects_different_oci_tag(self):
        self.index["manifests"][0]["annotations"]["org.opencontainers.image.ref.name"] = "earlier"
        with self.assertRaisesRegex(ValueError, "OCI tag"):
            self.verify()

    def test_requires_matching_layer_lists(self):
        self.docker["Layers"] = []
        with self.assertRaisesRegex(ValueError, "contents differ"):
            self.verify()

    def test_rechecks_actual_layer_bytes(self):
        self.files[self.layer_path] = bytes(len(self.files[self.layer_path]))
        with self.assertRaisesRegex(ValueError, "blob digest mismatch"):
            self.verify()


if __name__ == "__main__":
    unittest.main()
