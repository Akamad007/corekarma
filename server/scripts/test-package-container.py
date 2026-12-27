#!/usr/bin/env python3
import gzip
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
import uuid
import zipfile
from unittest.mock import Mock, patch

from check_bundled_docs import check_bundled_docs
from server_kit import unpack


def module(filename):
    spec = importlib.util.spec_from_file_location("fixture_" + filename, Path(__file__).parent / filename)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


kit = module("package-container.py")
candidate = module("check-server-candidate.py")
fixtures = module("test-oci-sbom.py")
launcher = module("../start-container.py")
signing = module("test-release-manifest.py")


class ContainerScript(unittest.TestCase):
    def test_embedded_python_compiles(self):
        # sh -n does not parse Python in here-documents.
        script = Path(__file__).with_name("check-container.sh").read_text()
        blocks = script.split("<<'PY'\n")[1:]
        self.assertTrue(blocks)
        for index, block in enumerate(blocks):
            source, end, _ = block.partition("\nPY\n")
            self.assertTrue(end)
            compile(source, f"check-container.sh block {index}", "exec")


class ContainerState(unittest.TestCase):
    def setUp(self):
        self.verify = module("check-container-state.py").verify
        self.server = {
            "Image": "test-image",
            "State": {"Health": {"Status": "healthy"}},
            "Config": {"User": "10001:10001"},
            "HostConfig": {"ReadonlyRootfs": True, "Init": True},
            "Mounts": [
                {"Destination": "/state", "Type": "volume"},
                {"Destination": "/run/secrets/workload_publisher", "RW": False},
                {"Destination": "/run/secrets/runtime_password", "RW": False},
            ],
        }
        self.db = {"NetworkSettings": {"Ports": {"5432/tcp": None}}}
        self.migrate = {"Image": "test-image", "State": {"Status": "exited", "ExitCode": 0}}

    def test_unpublished_port_and_optional_tmpfs(self):
        self.verify(self.server, self.db, self.migrate, True)
        self.server["Mounts"].append({"Destination": "/tmp", "Type": "tmpfs"})
        self.verify(self.server, self.db, self.migrate, True)

    def test_healthy_server_still_requires_isolation_and_successful_migration(self):
        for target, key, value, reason in [
            (self.db["NetworkSettings"]["Ports"], "5432/tcp", [{"HostPort": "5432"}], "published"),
            (self.server["HostConfig"], "Init", False, "init"),
            (self.server["HostConfig"], "ReadonlyRootfs", False, "writable"),
            (self.server["Config"], "User", "0", "UID"),
            (self.server["Mounts"][1], "RW", True, "secret"),
            (self.migrate["State"], "ExitCode", 1, "migration failed"),
            (self.migrate, "Image", "other", "images differ"),
        ]:
            with self.subTest(key=key), patch.dict(target, {key: value}), self.assertRaisesRegex(SystemExit, reason):
                self.verify(self.server, self.db, self.migrate, True)
        with self.assertRaisesRegex(SystemExit, "internal"):
            self.verify(self.server, self.db, self.migrate, False)


@unittest.skipUnless(os.name == "posix", "requires a POSIX shell")
class DatabaseRecovery(unittest.TestCase):
    def test_outage_requires_same_process_and_live_readiness(self):
        script = Path(__file__).with_name("check-container.sh").read_text()
        start = script.index("stage='stopping PostgreSQL'")
        end = script.index("stage='checking sign-in bundle after recovery'")
        # Run only the outage block. No Docker engine, real requests or credentials.
        shell = """
set -eu
server=coordinator database=postgres scratch=. port=9443
compose() { [ "$*" = "stop db" ]; }
container_id() { echo coordinator; }
docker() {
  case "$1" in
    inspect)
      case "$3" in
        *StartedAt*) echo "${started_at:-initial}" ;;
        *Health*) printf '%s\\n' healthy healthy ;;
        *) exit 2 ;;
      esac ;;
    exec) return 1 ;;
    start) [ "$2" = postgres ] || exit 2; started_at=$restart ;;
    *) exit 2 ;;
  esac
}
curl() {
  case "$*" in
    *http_code*) echo "$outage" ;;
    *) [ -n "${started_at:-}" ] && echo ready ;;
  esac
}
sleep() { exit 2; }
"""
        for outage, restart, expected in [
            ("503", "initial", "PASS PostgreSQL outage"),
            ("200", "initial", "Expected HTTP 503"),
            ("503", "changed", "replaced or restarted"),
        ]:
            with self.subTest(outage=outage, restart=restart):
                result = subprocess.run(
                    ["sh", "-c", shell + script[start:end]],
                    env={"PATH": os.defpath, "outage": outage, "restart": restart},
                    capture_output=True, text=True, timeout=5,
                )
                self.assertEqual(result.returncode, int(not expected.startswith("PASS")), result.stderr)
                self.assertIn(expected, result.stdout + result.stderr)


class BundleTests(unittest.TestCase):
    def test_rejects_image_archive_over_full_kit_budget_before_writing(self):
        args = self.inputs()
        with (patch("offline_kit_limits.MAX_KIT_BYTES", 4096),
              patch.object(kit, "add_images") as write_images,
              self.assertRaisesRegex(ValueError, "Expected a server kit")):
            kit.pack(*args)
        write_images.assert_not_called()
        self.assertEqual(list(self.tmp.glob("compute-pool-server-*.tar.gz")), [])

    def test_static_coordinator_requires_exact_runtime_files_and_mount_directories(self):
        lock = self.tmp / "Cargo.lock"
        lock.write_text("release fixture")
        binary_path = "usr/local/bin/compute-server"
        docs = "usr/share/doc/compute-pool/"
        elf = bytearray(64 + 2 * 56)
        elf[:7] = b"\x7fELF\x02\x01\x01"
        struct.pack_into("<HH", elf, 16, 2, 183)
        struct.pack_into("<Q", elf, 32, 64)
        struct.pack_into("<HH", elf, 54, 56, 2)
        struct.pack_into("<I", elf, 64, 1)
        notices = b"notices fixture"
        conf = {"User": "10001:10001", "WorkingDir": "/state"}
        for architecture, dynamic, extra, mount_override, error in (
            ("arm64", False, False, {}, None),
            ("amd64", False, False, {}, "executable architecture mismatch"),
            ("arm64", True, False, {}, "must be statically linked"),
            ("arm64", False, True, {}, "unexpected static coordinator entry"),
            ("arm64", False, False, {"sbin": 0o700}, "invalid static coordinator directory: sbin"),
            ("arm64", False, False, {"run/secrets": None}, "incomplete static coordinator filesystem"),
        ):
            with self.subTest(architecture=architecture, dynamic=dynamic, extra=extra, mount_override=mount_override):
                struct.pack_into("<I", elf, 120, 3 if dynamic else 0)
                inventory = {"metadata": {"component": {"name": "compute-server", "hashes": [
                    {"alg": "SHA-256", "content": hashlib.sha256(elf).hexdigest()}]}, "properties": [
                    {"name": "compute-pool:target-triple", "value": "aarch64-unknown-linux-musl"},
                    {"name": "compute-pool:notices-sha256", "value": hashlib.sha256(notices).hexdigest()},
                    {"name": "compute-pool:cargo-lock-sha256", "value": hashlib.sha256(lock.read_bytes()).hexdigest()},
                ]}}
                layer_bytes = io.BytesIO()
                with tarfile.open(fileobj=layer_bytes, mode="w") as tar:
                    state = tarfile.TarInfo("state")
                    state.type, state.uid, state.gid, state.mode = tarfile.DIRTYPE, 10001, 10001, 0o700
                    tar.addfile(state)
                    mounts = {"run": 0o755, "run/secrets": 0o755, "sbin": 0o755} | mount_override
                    for path, mode in mounts.items():
                        if mode is not None:
                            directory = tarfile.TarInfo(path)
                            directory.type, directory.mode = tarfile.DIRTYPE, mode
                            tar.addfile(directory)
                    for path, data in ((binary_path, bytes(elf)), (docs + "LICENSE", b"license"),
                                       (docs + "SBOM.cdx.json", json.dumps(inventory).encode()),
                                       (docs + "notices.tar.gz", notices)):
                        kit.add_bytes(tar, path, data)
                    if extra:
                        kit.add_bytes(tar, "usr/bin/shell", b"unwanted fixture")
                wrapper = io.BytesIO()
                with tarfile.open(fileobj=wrapper, mode="w") as tar:
                    kit.add_bytes(tar, "layer.tar", layer_bytes.getvalue())
                wrapper.seek(0)
                with tarfile.open(fileobj=wrapper) as tar:
                    layer = kit.Layer(tar, tar.getmember("layer.tar"), "application/vnd.oci.image.layer.v1.tar",
                                      "", "", len(layer_bytes.getvalue()))
                    if error:
                        with self.assertRaisesRegex(ValueError, error):
                            kit.check_static_layer(layer, conf, architecture, lock)
                    else:
                        kit.check_static_layer(layer, conf, architecture, lock)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.root = self.tmp / "root"
        payload = io.BytesIO()
        with tarfile.open(fileobj=payload, mode="w") as layer:
            kit.add_bytes(layer, "fixture.txt", b"release packaging fixture")
        self.layer = payload.getvalue()
        self.fixture_id = uuid.uuid4().hex
        self.arch = "amd64"
        for name in ("LICENSE", "SECURITY.md", "compose.container.yaml", "docs/container-bundle.md", "docs/docker-rollback.md",
                     "docs/commands.md", "docs/operations.md", "compose.external.yaml", "docs/external-postgres.md",
                     "scripts/init-local.py", "scripts/lan_bind.py", "start-container.py"):
            dest = self.root / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(kit.ROOT / name, dest)
        (self.root / ".dockerignore").write_text("**\n!.dockerignore\n!coordinator.rs\n")
        (self.root / "coordinator.rs").write_text("// coordinator fixture\n")

    def source(self, name, bad_layer=False, labeled=True, **evidence):
        directory = Path(tempfile.mkdtemp(prefix=f"{name}-", dir=self.tmp))
        img = fixtures.Fixture()
        diff_id = kit.oci.digest(b"invalid" if bad_layer else self.layer)
        labels = {"org.compute-pool.disposable-test": self.fixture_id}
        if name == "server" and labeled:
            labels[kit.SOURCE_LABEL] = kit.build_inputs_sha256(self.root)
        img.image(arch=self.arch, layer=self.layer, **evidence, config={"config": {
            "Labels": labels,
                      "Entrypoint": ["/usr/local/bin/compute-server" if name == "server" else "postgres"]},
            "rootfs": {"type": "layers", "diff_ids": [diff_id] * evidence.get("layer_count", 1)}})
        path, digest = img.write(directory, nested=False)
        index = directory / "index.json"
        index.write_bytes(img.files["index.json"])
        return path, digest, index

    def inputs(self, bad_layer=False, labeled=True, provenance=(kit.oci.SLSA_V1,), separate_provenance=False,
               server_layers=1, postgres_layers=1):
        server, server_index, _ = self.source("server", bad_layer=bad_layer, labeled=labeled,
                                                    provenance=provenance, separate_provenance=separate_provenance,
                                                    layer_count=server_layers)
        pg, pg_digest, pg_index = self.source("postgres", layer_count=postgres_layers)
        compose = self.root / "compose.container.yaml"
        compose.write_text(kit.re.sub(r"postgres@sha256:[0-9a-f]{64}", "postgres@" + pg_digest, compose.read_text()))
        return [server, server_index, pg_index, pg, "linux/" + self.arch, self.tmp, "v0.1.0", self.root]

    def test_verified_images_deduplicate_layers_and_pin_both_services(self):
        args = self.inputs()
        artifact = kit.pack(*args)
        with tarfile.open(artifact) as archive:
            def read(name):
                return archive.extractfile("compute-pool-server/" + name).read()
            release = json.loads(read("release.json"))
            prefix = "compute-pool-server/"
            self.assertCountEqual(archive.getnames(), [prefix + name for name in (
                "start-container.py", "scripts/init-local.py", "scripts/lan_bind.py", "LICENSE",
                "SECURITY.md", "compose.container.yaml", "release.json", "INSTALL.md",
                "compose.external.yaml", "external-postgres.md",
                "docker-rollback.md", "images.tar", "evidence/server-sbom-receipt.json",
                "evidence/server-index.json", "evidence/server-image.json",
                "evidence/server-attestation.json", "evidence/server-spdx-statement.json",
                "evidence/server-provenance-statement.json", "evidence/postgres-index.json",
                "evidence/postgres-image.json",
            )])
            check_bundled_docs(archive, prefix)
            self.assertEqual(read("compose.external.yaml"), (self.root / "compose.external.yaml").read_bytes())
            guide = read("external-postgres.md")
            for part in (b"--external-image-id", b"REVOKE TEMPORARY", b"GRANT USAGE",
                         b"migrate --grant-runtime", b"--require-runtime-role migrate --check"):
                self.assertIn(part, guide)
            self.assertNotIn(b"./bin/compute-server", guide)
            for topic in (b"## Features", b"python3 start-container.py --bundle --export-ca",
                          b"compute-server reconcile-credits", b"## Upgrade an existing pool",
                          b"## Troubleshoot startup"):
                self.assertIn(topic, read("INSTALL.md"))
            self.assertEqual(release["format"], 2)
            guide = read("INSTALL.md")
            for part in (self.root / "docs/container-bundle.md").read_bytes().split(b"\n\n", 1):
                self.assertIn(part.strip(), guide)
            self.assertIn(b"compose exec -T server compute-server COMMAND --help", guide)
            self.assertIn(b"`consumer-read`", guide)
            self.assertIn(b"`account-access`", guide)
            self.assertEqual(read("start-container.py"), (self.root / "start-container.py").read_bytes())
            self.assertEqual(read("docker-rollback.md"), (self.root / "docs/docker-rollback.md").read_bytes())
            compose = read("compose.container.yaml").decode()
            self.assertNotIn("build: .", compose)
            self.assertNotIn("POOL_SERVER_IMAGE", compose)
            self.assertEqual(compose.count("image: ${POOL_RELEASE_SERVER_ID:-" + release["images"]["server"]["config"] + "}"), 2)
            self.assertEqual(kit.oci.digest(read("evidence/server-index.json")), args[1])
            record = json.loads(read("evidence/server-sbom-receipt.json"))["platforms"][args[4]]
            self.assertEqual(kit.oci.digest(read("evidence/server-provenance-statement.json")),
                             record["provenance"]["statement_digest"])
            self.assertEqual(kit.oci.digest(read("evidence/server-attestation.json")),
                             record["provenance"]["attestation_manifest_digest"])
            self.assertNotIn("compute-pool-server/evidence/server-provenance-attestation.json", archive.getnames())
            images = self.tmp / "images.tar"
            images.write_bytes(read("images.tar"))
        with tarfile.open(images) as docker:
            manifest = json.load(docker.extractfile("manifest.json"))
            self.assertEqual(len(manifest), 2)
            self.assertEqual(manifest[0]["Layers"], manifest[1]["Layers"])
            self.assertEqual(docker.getnames().count(manifest[0]["Layers"][0]), 1)
            portable_index = json.load(docker.extractfile("index.json"))
            for service, item in zip(("server", "postgres"), manifest):
                config = docker.extractfile(item["Config"]).read()
                identity = release["images"][service]
                self.assertEqual(item["RepoTags"], [f"localhost/compute-pool-release/{service}:{identity['manifest'][7:]}"])
                self.assertEqual(kit.oci.digest(config), identity["config"])
                portable = docker.extractfile(kit.blob_name(identity["manifest"])).read()
                self.assertEqual(kit.oci.digest(portable), identity["manifest"])
                self.assertIn(identity["manifest"], [d["digest"] for d in portable_index["manifests"]])
                selector = "${POOL_RELEASE_" + service.upper() + "_ID:-" + identity["config"] + "}"
                self.assertIn("    image: " + selector + "\n", compose)
                layer_name, = item["Layers"]
                layer = docker.extractfile(layer_name).read()
                with tarfile.open(args[0] if service == "server" else args[3]) as original:
                    self.assertEqual(layer, original.extractfile(layer_name).read())
                descriptor, = json.loads(portable)["layers"]
                self.assertEqual(descriptor, {"mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
                                              "size": len(layer), "digest": kit.oci.digest(layer)})
                self.assertEqual(kit.oci.digest(gzip.decompress(layer)), json.loads(config)["rootfs"]["diff_ids"][0])
        with (patch.object(kit, "image_source") as read_image,
              patch.object(kit, "fetch_postgres") as fetch):
            args[2:4] = [None, None]
            for dangling in (False, True):
                with self.subTest(dangling=dangling):
                    if dangling:
                        artifact.unlink()
                        artifact.symlink_to(self.tmp / "missing")
                    with self.assertRaises(FileExistsError):
                        kit.pack(*args)
                    self.assertEqual(artifact.is_symlink(), dangling)
                    read_image.assert_not_called()
                    fetch.assert_not_called()

    def test_streamed_nested_tar_matches_buffered_tar_at_padding_boundaries(self):
        files = [(f"fixture-{size}", b"x" * size) for size in (0, 1, 511, 512, 513, 10239, 10240)]
        expected = io.BytesIO()
        with tarfile.open(fileobj=expected, mode="w") as buffered:
            for name, data in files:
                kit.add_bytes(buffered, name, data)
        entries, size = kit.image_entries(files)
        self.assertEqual(size, len(expected.getvalue()))
        outer = io.BytesIO()
        with tarfile.open(fileobj=outer, mode="w") as bundle:
            kit.add_images(bundle, "images.tar", entries, size)
        outer.seek(0)
        with tarfile.open(fileobj=outer) as bundle:
            self.assertEqual(bundle.extractfile("images.tar").read(), expected.getvalue())

    def test_layer_changed_after_planning_is_never_published(self):
        args = self.inputs()
        stream = kit.add_images

        def change_input(archive, name, entries, size):
            layer = next(data for _, data in entries if isinstance(data, kit.Layer))
            with args[0].open("r+b", buffering=0) as source:
                source.seek(layer.entry.offset_data)
                source.write(b"!")
            return stream(archive, name, entries, size)

        with patch.object(kit, "add_images", side_effect=change_input):
            with self.assertRaisesRegex(ValueError, "layer digest mismatch|OCI input changed"):
                kit.pack(*args)
        self.assertFalse(list(self.tmp.glob("*.tar.gz")))

    def test_complete_nested_tar_must_fit_budget(self):
        with patch.object(kit, "IMAGE_ARCHIVE_BUDGET", tarfile.RECORDSIZE - 1):
            with self.assertRaisesRegex(ValueError, "image archive exceeds"):
                kit.pack(*self.inputs())
        self.assertFalse(list(self.tmp.glob("*.tar.gz")))

    def test_compressed_layers_still_count_toward_the_expanded_archive_budget(self):
        self.layer += bytes(4 * tarfile.RECORDSIZE)
        with patch.object(kit, "IMAGE_ARCHIVE_BUDGET", 3 * tarfile.RECORDSIZE):
            with self.assertRaisesRegex(ValueError, "expanded image archive exceeds"):
                kit.pack(*self.inputs())
        self.assertFalse(list(self.tmp.glob("*.tar.gz")))

    def test_concurrent_publication_keeps_first_archive(self):
        args = self.inputs()
        link = os.link

        def concurrent_link(source, target):
            target.write_bytes(b"first publisher")
            return link(source, target)

        with patch.object(kit.os, "link", side_effect=concurrent_link), self.assertRaises(FileExistsError):
            kit.pack(*args)
        output, = self.tmp.glob("*.tar.gz")
        self.assertEqual(output.read_bytes(), b"first publisher")

    def test_preserves_separate_provenance_manifest_and_exact_statement_bytes(self):
        args = self.inputs(separate_provenance=True)
        with tarfile.open(kit.pack(*args)) as kit_archive, tarfile.open(args[0]) as original:
            prefix = "compute-pool-server/evidence/"
            record = json.load(kit_archive.extractfile(prefix + "server-sbom-receipt.json"))["platforms"][args[4]]
            for name, key in (("server-provenance-attestation.json", "attestation_manifest_digest"),
                              ("server-provenance-statement.json", "statement_digest")):
                self.assertEqual(kit_archive.extractfile(prefix + name).read(),
                                 original.extractfile(kit.blob_name(record["provenance"][key])).read())

    def test_missing_provenance_stops_before_postgres_or_output(self):
        args = self.inputs(provenance=[])
        args[2:4] = [None, None]
        with patch.object(kit, "fetch_postgres") as fetch:
            with self.assertRaisesRegex(ValueError, "exactly one BuildKit provenance"):
                kit.pack(*args)
            fetch.assert_not_called()
        self.assertFalse(list(self.tmp.glob("*.tar.gz")))

    def test_release_rejects_attested_image_from_stale_checkout(self):
        args = self.inputs()
        args[2:4] = [None, None]  # Connected packaging would normally fetch PostgreSQL.
        (self.root / "coordinator.rs").write_text("// changed after image build\n")
        with patch.object(kit, "fetch_postgres") as fetch:
            with self.assertRaisesRegex(ValueError, "build inputs differ"):
                kit.pack(*args)
            fetch.assert_not_called()
        self.assertFalse(list(self.tmp.glob("*.tar.gz")))

    def test_rejects_oversize_coordinator_even_if_archive_deduplicates_layers(self):
        args = self.inputs(server_layers=2)
        args[2:4] = [None, None]
        with (patch.object(kit, "COORDINATOR_LAYER_BUDGET", len(self.layer)),
              patch.object(kit, "fetch_postgres") as fetch):
            with self.assertRaisesRegex(ValueError, "coordinator image layers exceed"):
                kit.pack(*args)
            fetch.assert_not_called()
        self.assertFalse(list(self.tmp.glob("*.tar.gz")))

    def test_coordinator_budget_does_not_apply_to_postgres(self):
        args = self.inputs(postgres_layers=2)
        with patch.object(kit, "COORDINATOR_LAYER_BUDGET", len(self.layer)):
            self.assertTrue(kit.pack(*args).is_file())

    def test_release_rejects_image_without_release_build_label(self):
        args = self.inputs(labeled=False)
        with self.assertRaisesRegex(ValueError, "POOL_SOURCE_SHA256"):
            kit.pack(*args)

    def test_release_rejects_changed_postgres_index_server_index_and_diff_ids(self):
        args = self.inputs(bad_layer=True)
        with self.assertRaisesRegex(ValueError, "layer digest"):
            kit.pack(*args)
        args[1] = "sha256:" + "0" * 64
        with self.assertRaisesRegex(ValueError, "index digest"):
            kit.pack(*args)
        args[0:2] = self.source("server", provenance=(kit.oci.SLSA_V1,))[:2]
        args[2].write_bytes(b"{}")
        with self.assertRaisesRegex(ValueError, "Compose pin"):
            kit.pack(*args)
        self.assertFalse(list(self.tmp.glob("*.tar.gz")))

    def test_fetch_authenticates_official_index_before_requesting_platform_layers(self):
        args = self.inputs()
        pg_index = args[2].read_bytes()
        origin = "docker://docker.io/library/postgres@"
        platform_manifest = json.loads(pg_index)["manifests"][0]["digest"]
        with patch.object(kit.subprocess, "check_output", return_value=pg_index) as inspect, \
             patch.object(kit.subprocess, "run") as copy:
            index, archive = kit.fetch_postgres(self.tmp, args[4], self.root)
            self.assertEqual(index.read_bytes(), pg_index)
            inspect.assert_called_once_with(["skopeo", "inspect", "--raw", origin + kit.oci.digest(pg_index)])
            copy.assert_called_once_with(["skopeo", "copy", "--preserve-digests", origin + platform_manifest,
                                          "oci-archive:" + str(archive)], check=True)
            inspect.return_value = b'{}'
            with self.assertRaisesRegex(ValueError, "Compose pin"):
                kit.fetch_postgres(self.tmp, args[4], self.root)
            self.assertEqual(copy.call_count, 1)

    def signed_server(self):
        release = self.tmp / "release"
        release.mkdir()
        private, public = signing.generate_key(self.tmp / "operator.pem")
        archive = kit.pack(*self.inputs(separate_provenance=True))
        archive = archive.rename(release / archive.name)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        subprocess.run([sys.executable, signing.SCRIPT, "sign", private, release,
                        archive.name, "--expect", archive.name, digest], check=True, capture_output=True)
        return archive, ["sh", kit.ROOT / "scripts/verify-release.sh", public, release, archive.name]

    def test_private_install_of_signed_server_kit(self):
        archive, verify = self.signed_server()
        install = self.tmp / "new server"
        command = [*verify, "--install-server", install]
        subprocess.run(command, check=True, capture_output=True)
        root = install / "compute-pool-server"
        self.assertEqual(list(install.iterdir()), [root])
        self.assertEqual(stat.S_IMODE(install.stat().st_mode), 0o700)
        candidate.check_candidate(root, self.root)
        with tarfile.open(archive) as packed:
            for item in packed:
                path = install / item.name
                self.assertEqual(path.read_bytes(), packed.extractfile(item).read())
                self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
        marker = root / "start-container.py"
        marker.write_bytes(b"existing installation")
        self.assertNotEqual(subprocess.run(command, capture_output=True).returncode, 0)
        self.assertEqual(marker.read_bytes(), b"existing installation")
        archive.write_bytes(b"damaged after signing")
        other = self.tmp / "clean"
        result = subprocess.run([*command[:-1], other], capture_output=True)
        self.assertIn(b"Checksum mismatch", result.stderr)
        self.assertFalse(other.exists())

    def server_handoff(self):
        archive, verify = self.signed_server()
        folder = self.tmp / "offline kit"
        folder.mkdir()
        installer = folder / "install-server.pyz"
        package = [*verify, "--package-server", installer]
        result = subprocess.run(package, capture_output=True, check=True)
        digest = hashlib.sha256(installer.read_bytes()).hexdigest().encode()
        self.assertIn(digest, result.stdout)
        copy = shutil.copyfile(archive, folder / archive.name)
        return installer, copy, package

    def test_server_installer_is_reproducible_and_only_bundles_public_metadata(self):
        installer, archive, package = self.server_handoff()
        key = package[2]
        public = key.read_bytes()
        key.write_bytes(public + b"\nNever include appended material\n")
        other = self.tmp / "second.pyz"
        subprocess.run([*package[:-1], other], check=True, capture_output=True)
        self.assertEqual(installer.read_bytes(), other.read_bytes())
        with zipfile.ZipFile(installer) as app:
            self.assertCountEqual(app.namelist(), [
                "__main__.py", "release_manifest.py", "server_kit.py", "offline_kit_limits.py",
                "LICENSE", "artifact.name", "release.pub.pem", "SHA256SUMS", "SHA256SUMS.sig",
            ])
            self.assertEqual(app.read("artifact.name"), archive.name.encode())
            self.assertEqual(app.read("release.pub.pem"), public)
        self.assertNotEqual(subprocess.run(package, capture_output=True).returncode, 0)
        self.assertEqual(installer.read_bytes(), other.read_bytes())
        for path in (package[3] / "wrong.pyz", self.tmp / "wrong.zip"):
            with self.subTest(path=path):
                self.assertNotEqual(subprocess.run([*package[:-1], path], capture_output=True).returncode, 0)
                self.assertFalse(path.exists())

    def test_two_file_installer_verifies_before_publishing(self):
        host = {"x86_64": "amd64", "aarch64": "arm64"}.get(platform.machine())
        self.arch = host or "arm64"
        installer, archive, package = self.server_handoff()
        package[3].rename(self.tmp / "media removed")
        target = self.tmp / "compute-pool-install"
        command = [sys.executable, "-I", installer]

        def run(*options):
            return subprocess.run([*command, *options], capture_output=True, cwd=self.tmp)

        result = run("--verify-only")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(target.exists())
        self.assertNotEqual(run("--verify-only", "--destination", target).returncode, 0)
        result = run()
        if sys.platform == "linux" and host:
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue((target / "compute-pool-server/images.tar").is_file())
            self.assertNotEqual(run().returncode, 0)
        else:
            self.assertIn(b"Linux", result.stderr)
            self.assertFalse(target.exists())
        original = archive.rename(self.tmp / "original.tar.gz")
        self.assertNotEqual(run("--verify-only").returncode, 0)
        archive.symlink_to(original)
        self.assertIn(b"regular file", run("--verify-only").stderr)
        archive.unlink()
        archive.write_bytes(b"damaged kit")
        self.assertIn(b"Checksum mismatch", run("--verify-only").stderr)
        other = self.tmp / "different"
        self.assertNotEqual(run("--destination", other).returncode, 0)
        self.assertFalse(other.exists())

    def test_server_installer_rechecks_signature_and_requires_isolation(self):
        installer, _, _ = self.server_handoff()
        result = subprocess.run([sys.executable, installer, "--verify-only"], capture_output=True)
        self.assertIn(b"python3 -I", result.stderr)
        changed = installer.with_name("changed.pyz")
        with zipfile.ZipFile(installer) as app, zipfile.ZipFile(changed, "w") as modified:
            for name in app.namelist():
                modified.writestr(name, bytes(64) if name == "SHA256SUMS.sig" else app.read(name))
        result = subprocess.run([sys.executable, "-I", changed, "--verify-only"], capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"signature verification failed", result.stderr)

    @unittest.skipUnless(sys.platform == "linux", "Linux server installer")
    def test_server_installer_rejects_foreign_architecture(self):
        self.arch = "amd64" if platform.machine() == "aarch64" else "arm64"
        installer, _, _ = self.server_handoff()
        result = subprocess.run([sys.executable, "-I", installer], cwd=self.tmp, capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"Linux host requires", result.stderr)
        self.assertFalse((self.tmp / "compute-pool-install").exists())

    def test_server_unpack_rejects_noncanonical_archives(self):
        archive = kit.pack(*self.inputs())
        raw = gzip.decompress(archive.read_bytes())
        first = tarfile.TarInfo.frombuf(raw[:512], "ascii", "strict")
        duplicate = raw[:512 + (first.size + 511) // 512 * 512] + raw
        link = kit.file_info(first.name, first.size)
        link.type = tarfile.SYMTYPE
        link.linkname = "other"
        invalid = {
            "link": link.tobuf(),
            "traversal": kit.file_info("compute-pool-server/../outside", 1).tobuf(),
            "path extension": kit.file_info("X" * 220, 1).tobuf(),
            "oversize": kit.file_info("compute-pool-server/images.tar", 512 * 1024**2).tobuf(),
            "oversize metadata": kit.file_info(first.name, 64 * 1024**2).tobuf(),
            "duplicate": duplicate,
            "missing": bytes(tarfile.RECORDSIZE),
            "trailing": raw + b"extra",
            "short": raw[:-1],
        }
        for case, data in invalid.items():
            with self.subTest(case=case):
                target = self.tmp / case
                target.mkdir()
                with self.assertRaises(ValueError):
                    unpack(io.BytesIO(data), target)
                self.assertFalse((self.tmp / "outside").exists())

    def test_legacy_kit_extracts_but_partial_external_installation_is_rejected(self):
        artifact = kit.pack(*self.inputs())
        for count in range(3):
            skip = {"compose.external.yaml", "external-postgres.md"}
            if count:
                skip.remove(("compose.external.yaml", "external-postgres.md")[count - 1])
            raw = io.BytesIO()
            with tarfile.open(artifact) as source, tarfile.open(fileobj=raw, mode="w") as dest:
                for member in source:
                    if member.name.split("/")[-1] not in skip:
                        dest.addfile(member, source.extractfile(member))
            root = self.tmp / f"case-{count}"
            root.mkdir()
            raw.seek(0)
            if count:
                with self.assertRaisesRegex(ValueError, "Incomplete external"):
                    unpack(raw, root)
            else:
                unpack(raw, root)
                self.assertTrue((root / "release.json").exists())

    def test_candidate_matches_checkout_and_embedded_evidence(self):
        artifact = kit.pack(*self.inputs())
        target = self.tmp / "installed"
        target.mkdir()
        with gzip.open(artifact, "rb") as stream:
            unpack(stream, target)
        candidate.check_candidate(target, self.root)
        for name in (*kit.SOURCE_FILES, "compose.container.yaml", "INSTALL.md", "docker-rollback.md",
                     "compose.external.yaml", "external-postgres.md", "release.json",
                     "evidence/server-spdx-statement.json", "evidence/postgres-image.json"):
            with self.subTest(name=name):
                path = target / name
                original = path.read_bytes()
                path.write_bytes(original + b" ")
                with self.assertRaisesRegex(ValueError, "differs"):
                    candidate.check_candidate(target, self.root)
                path.write_bytes(original)
        (self.root / "coordinator.rs").write_text("// newer source")
        with self.assertRaisesRegex(ValueError, "build inputs differ"):
            candidate.check_candidate(target, self.root)

    def test_candidate_rejects_stale_image_data_in_both_store_layouts(self):
        artifact = kit.pack(*self.inputs())
        target = self.tmp / "installed"
        target.mkdir()
        with gzip.open(artifact, "rb") as stream:
            unpack(stream, target)
        path = target / "images.tar"
        original = path.read_bytes()
        with tarfile.open(path) as archive:
            layer = json.load(archive.extractfile("manifest.json"))[0]["Layers"][0]
            for name in ("manifest.json", "index.json", layer):
                with self.subTest(name=name):
                    offset = archive.getmember(name).offset_data
                    path.write_bytes(original[:offset] + b"!" + original[offset + 1:])
                    with self.assertRaisesRegex(ValueError, "mismatch"):
                        candidate.check_candidate(target, self.root)

    def check_without_docker(self, *args, root=kit.ROOT, mode="--release"):
        fake_docker = self.tmp / "docker"
        fake_docker.write_text("#!/bin/sh\ntouch \"$CALLED_DOCKER\"\nexit 1\n")
        fake_docker.chmod(0o700)
        marker = self.tmp / "called"
        scratch = Path(tempfile.mkdtemp(dir=self.tmp))
        result = subprocess.run(["sh", root / "scripts/check-container.sh", mode, *args],
                                capture_output=True, text=True,
                                env={**os.environ, "PATH": str(self.tmp) + os.pathsep + os.environ["PATH"],
                                     "CALLED_DOCKER": str(marker), "TMPDIR": str(scratch),
                                     "DOCKER_CONTEXT": "release-preflight-test", "PYTHONOPTIMIZE": "2"})
        self.assertFalse(marker.exists())
        self.assertEqual(list(scratch.iterdir()), [])
        return result

    def test_offline_candidate_comparison_with_signed_fixture(self):
        _, verify = self.signed_server()
        for name in ("verify-release.sh", "check-container.sh", "release-manifest.py",
                     "server_kit.py", "check-server-candidate.py", "package-container.py",
                     "build_inputs.py", "offline_kit_limits.py", "package_docs.py", "check-oci-sbom.py"):
            shutil.copyfile(kit.ROOT / "scripts" / name, self.root / "scripts" / name)

        def check():
            return self.check_without_docker(*verify[2:], root=self.root, mode="--check-only")

        result = check()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("match checkout", result.stdout)
        (self.root / "start-container.py").write_text("# changed launcher")
        result = check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("start-container.py differs", result.stderr)

    def test_release_install_check_rejects_unsigned_kit_before_accessing_docker(self):
        result = self.check_without_docker(self.tmp / "missing.pub", self.tmp, "missing.tar.gz")
        self.assertNotEqual(result.returncode, 0)

    @unittest.skipUnless(sys.platform == "linux", "Linux server installer")
    def test_signed_other_checkout_rejected_before_accessing_docker(self):
        self.arch = "arm64" if platform.machine() == "aarch64" else "amd64"
        _, verify = self.signed_server()
        result = self.check_without_docker(*verify[2:])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("build inputs differ", result.stderr)

    def test_offline_loader_checks_both_loaded_ids_and_rejects_wrong_engine(self):
        ids = {k: {"config": "sha256:" + a * 64, "manifest": "sha256:" + b * 64, "layers": ["sha256:" + "e" * 64]}
               for k, a, b in (("server", "1", "3"), ("postgres", "2", "4"))}
        (self.tmp / "release.json").write_text(json.dumps({"format": 1, "platform": "linux/amd64", "images": ids}))
        db = {}
        loaded = []
        def run(command, **kwargs):
            if "inspect" in command:
                return Mock(returncode=int(command[-1] not in db), stdout=json.dumps([db.get(command[-1])]))
            self.assertIn("load", command)
            loaded.append(command)
            for name, identity in ids.items():
                db["localhost/compute-pool-release/" + name + ":" + identity["config"][7:]] = {
                    "Os": "linux", "Architecture": "amd64", "RootFS": {"Layers": identity["layers"]},
                    "Id": identity["config" if name == "postgres" else "manifest"],
                }
            return Mock(returncode=0)
        with patch.object(launcher, "ROOT", self.tmp), patch.object(launcher.subprocess, "run", side_effect=run), \
             patch.object(launcher.subprocess, "check_output", return_value="linux/amd64\n") as engine:
            for _ in range(2):
                installed = launcher.load_bundle(["docker"], {})
                self.assertEqual(installed, {"server": ids["server"]["manifest"], "postgres": ids["postgres"]["config"]})
            self.assertEqual(len(loaded), 1)
            tag = "localhost/compute-pool-release/server:" + ids["server"]["config"][7:]
            db[tag]["RootFS"]["Layers"] = []
            with self.assertRaisesRegex(ValueError, "conflicts"):
                launcher.load_bundle(["docker"], {})
            db[tag]["RootFS"]["Layers"] = ids["server"]["layers"]
            db[tag]["Id"] = "sha256:" + "0" * 64
            with self.assertRaisesRegex(ValueError, "conflicts"):
                launcher.load_bundle(["docker"], {})
            engine.return_value = "linux/arm64\n"
            with self.assertRaisesRegex(ValueError, "platform"):
                launcher.load_bundle(["docker"], {})

    def test_new_bundle_loads_alongside_legacy_config_tags(self):
        ids = {name: {"config": "sha256:" + config * 64, "manifest": "sha256:" + manifest * 64,
                      "layers": ["sha256:" + "a" * 64]}
               for name, config, manifest in (("server", "1", "3"), ("postgres", "2", "4"))}
        (self.tmp / "release.json").write_text(json.dumps({"format": 2, "platform": "linux/amd64", "images": ids}))
        legacy = {f"localhost/compute-pool-release/{name}:{identity['config'][7:]}" for name, identity in ids.items()}
        images = {}
        load = []

        def docker(command, **kwargs):
            if "load" in command:
                for name, identity in ids.items():
                    images[f"localhost/compute-pool-release/{name}:{identity['manifest'][7:]}"] = {
                        "Id": identity["manifest"], "Os": "linux", "Architecture": "amd64",
                        "RootFS": {"Layers": identity["layers"]},
                    }
                load.append(command)
                return Mock(returncode=0)
            self.assertNotIn(command[-1], legacy)
            image = images.get(command[-1])
            return Mock(returncode=int(image is None), stdout=json.dumps([image]))

        with (patch.object(launcher, "ROOT", self.tmp),
              patch.object(launcher.subprocess, "run", side_effect=docker),
              patch.object(launcher.subprocess, "check_output", return_value="linux/amd64\n")):
            self.assertEqual(launcher.load_bundle(["docker"], {}), {k: v["manifest"] for k, v in ids.items()})
            launcher.load_bundle(["docker"], {})
        self.assertEqual(len(load), 1)

    @unittest.skipUnless(os.environ.get("COMPUTE_POOL_BUNDLE_TEST_CONTEXT"), "needs a dedicated Docker context")
    def test_real_engine_import(self):
        docker = ["docker", "--context", os.environ["COMPUTE_POOL_BUNDLE_TEST_CONTEXT"]]
        self.arch = subprocess.check_output([*docker, "version", "--format", "{{.Server.Arch}}"], text=True).strip()
        artifact = kit.pack(*self.inputs())
        with tarfile.open(artifact) as archive:
            images = self.tmp / "images.tar"
            images.write_bytes(archive.extractfile("compute-pool-server/images.tar").read())
            release = archive.extractfile("compute-pool-server/release.json").read()
            (self.tmp / "release.json").write_bytes(release)
            compose_file = self.tmp / "compose.container.yaml"
            compose_file.write_bytes(archive.extractfile("compute-pool-server/compose.container.yaml").read())
            ids = json.loads(release)["images"]
        tags = {f"localhost/compute-pool-release/{k}:{v['manifest'][7:]}": v for k, v in ids.items()}
        try:
            with patch.object(launcher, "ROOT", self.tmp):
                installed = launcher.load_bundle(docker, os.environ)
                self.assertEqual(launcher.load_bundle(docker, os.environ), installed)
            for tag, identity in tags.items():
                image = json.loads(subprocess.check_output([*docker, "image", "inspect", tag]))[0]
                self.assertIn(image["Id"], (identity["config"], identity["manifest"]))
                self.assertEqual(image["RootFS"]["Layers"], identity["layers"])
                self.assertEqual(image["Architecture"], self.arch)
                self.assertEqual(image["Config"]["Labels"]["org.compute-pool.disposable-test"], self.fixture_id)
            self.check_compose_after_retag(docker, compose_file, installed, ids)
        finally:
            for tag, identity in tags.items():
                result = subprocess.run([*docker, "image", "inspect", "--format", "{{.Id}}", tag],
                                        capture_output=True, text=True)
                if result.returncode == 0 and result.stdout.strip() in (identity["config"], identity["manifest"]):
                    subprocess.run([*docker, "image", "rm", tag], check=True, stdout=subprocess.DEVNULL)


    def check_compose_after_retag(self, docker, compose_file, installed, records):
        # Own both temporary image names and hold their contents during the tag swap.
        tags = {k: "localhost/compute-pool-release/" + k + ":" + v["manifest"][7:] for k, v in records.items()}
        holds = {}
        project = "pool-identity-" + self.fixture_id
        compose = [*docker, "compose", "-p", project, "--env-file", os.devnull, "-f", str(compose_file)]
        subprocess.run([*docker, "compose", "version"], check=True, stdout=subprocess.DEVNULL)
        env = dict(os.environ, POOL_RELEASE_SERVER_ID=installed["server"],
                   POOL_RELEASE_POSTGRES_ID=installed["postgres"], POOL_CONTAINER_SECRETS_DIR=str(self.tmp))
        for secret in ("publisher.pub", "postgres-password", "runtime-password"):
            (self.tmp / secret).write_text("fixture")
        try:
            for name, image in installed.items():
                hold = project + ":" + name
                subprocess.run([*docker, "tag", image, hold], check=True)
                holds[name] = hold
            for name, other in (("server", "postgres"), ("postgres", "server")):
                subprocess.run([*docker, "tag", installed[other], tags[name]], check=True)
            subprocess.run([*compose, "create", "--no-build", "--pull", "never"], env=env, check=True)
            for name, service in (("server", "server"), ("server", "migrate"), ("postgres", "db")):
                cid = subprocess.check_output([*compose, "ps", "-aq", service], env=env, text=True).strip()
                selected = subprocess.check_output([*docker, "inspect", "-f", "{{.Image}}", cid], text=True)
                self.assertEqual(selected.strip(), installed[name])
                log_config = subprocess.check_output(
                    [*docker, "inspect", "-f", "{{json .HostConfig.LogConfig}}", cid], text=True
                )
                actual = json.loads(log_config)
                self.assertEqual(actual["Type"], "local")
                for option, value in {"max-size": "5m", "max-file": "2", "compress": "true"}.items():
                    self.assertEqual(actual["Config"][option], value)
        finally:
            try:
                subprocess.run([*compose, "down", "--volumes"], env=env, check=True)
            finally:
                for name, hold in holds.items():
                    subprocess.run([*docker, "tag", hold, tags[name]], check=True)
                    subprocess.run([*docker, "image", "rm", hold], check=True, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    unittest.main()
