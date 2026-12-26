"""Exercise both Scratch images through the production rootfs and archive writers."""
import gzip
import hashlib
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

from offline_image import verified_image
from release_evidence import MAX_RUNTIME_BYTES, MAX_RUNTIME_MIB


SCRIPTS = Path(__file__).resolve().parent
fixtures = runpy.run_path(str(SCRIPTS / "test-offline-image.py"))


class DesktopImage(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.rootfs = self.work / "rootfs.tar"
        # A working Docker daemon or command is unnecessary for assembly.
        docker = self.work / "docker"
        docker.write_text("#!/bin/sh\nexit 1\n")
        docker.chmod(0o755)
        self.env = {**os.environ, "PATH": str(self.work) + os.pathsep + os.environ["PATH"]}

    def save(self, arch, output, check=True, role="desktop", compress=False):
        options = [] if role == "desktop" else ["--role", role]
        if compress:
            options.append("--gzip")
        return subprocess.run(
            ["sh", SCRIPTS / "save-desktop-image.sh", *options, arch, self.rootfs, output],
            check=check, capture_output=True, env=self.env,
        )

    def test_role_specific_rootfs_and_repeatable_archive(self):
        if shutil.which("readelf") is None:
            # Hosts without binutils still exercise the packager's independent ELF checks.
            readelf = self.work / "readelf"
            readelf.write_text("#!/bin/sh\ncase $1 in -lW|-dW) exit 0;; *) exit 1;; esac\n")
            readelf.chmod(0o755)
        for role, arch, machine, target in [
            ("desktop", "amd64", 62, "x86_64-unknown-linux-musl"),
            ("desktop", "arm64", 183, "aarch64-unknown-linux-musl"),
            ("provider", "amd64", 62, "x86_64-unknown-linux-musl"),
            ("provider", "arm64", 183, "aarch64-unknown-linux-musl"),
        ]:
            with self.subTest(role=role, arch=arch):
                binary = "compute-cli" if role == "desktop" else "compute-agent"
                entries = fixtures["release_entries"](binary=binary, machine=machine, target=target)
                for path, data in entries:
                    (self.work / Path(path).name).write_bytes(data)
                self.rootfs.unlink(missing_ok=True)
                subprocess.run([sys.executable, SCRIPTS / "package-desktop-rootfs.py", self.work / binary,
                                self.rootfs, "--arch", arch, "--role", role, "--evidence", self.work],
                               check=True, env=self.env)
                with tarfile.open(self.rootfs) as tree:
                    private_dirs = ["state"]
                    if role == "desktop":
                        private_dirs.append("run/compute-client")
                        self.assertEqual(tree.getmember("tmp").mode, 0o1777)
                    else:
                        self.assertNotIn("run/compute-client", tree.getnames())
                        self.assertNotIn("etc/passwd", tree.getnames())
                    for dirname in private_dirs:
                        member = tree.getmember(dirname)
                        self.assertTrue(member.isdir())
                        self.assertEqual((member.uid, member.gid, member.mode), (10001, 10001, 0o700))
                first, second = (self.work / f"{role}-{arch}-{n}.tar" for n in (1, 2))
                os.utime(self.rootfs, (1, 1))
                self.save(arch, first, role=role)
                os.utime(self.rootfs, (1_000_000, 1_000_000))
                self.save(arch, second, role=role)
                self.assertEqual(first.read_bytes(), second.read_bytes())
                compressed, repeated = (path.with_suffix(".tar.gz") for path in (first, second))
                self.save(arch, compressed, role=role, compress=True)
                self.save(arch, repeated, role=role, compress=True)
                self.assertEqual(compressed.read_bytes(), repeated.read_bytes())
                self.assertEqual(gzip.decompress(compressed.read_bytes()), first.read_bytes())
                tag = f"compute-pool-{'client' if role == 'desktop' else role}:offline-{arch}"
                release = ("consumer" if role == "desktop" else role, arch)
                with verified_image(compressed, tag, release=release) as (_, details, _digest):
                    expected = hashlib.sha256(self.rootfs.read_bytes()).hexdigest()
                    self.assertEqual(details.config["rootfs"]["diff_ids"], ["sha256:" + expected])
                    config_id, manifest_id = details.ids
                    self.assertNotEqual(config_id, manifest_id)

    def test_rootfs_over_the_runtime_budget_is_not_published(self):
        with self.rootfs.open("wb") as rootfs:
            rootfs.truncate(MAX_RUNTIME_BYTES + 1)
        output = self.work / "oversize.tar.gz"
        result = self.save("arm64", output, check=False, compress=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"at most {MAX_RUNTIME_MIB} MiB".encode(), result.stderr)
        self.assertFalse(output.exists())

    def test_preserves_previous_archive_and_rejects_invalid_inputs(self):
        output = self.work / "image.tar"
        output.write_bytes(b"prior release")
        self.rootfs.write_bytes(fixtures["tar_bytes"]([]))
        self.assertNotEqual(self.save("arm64", output, check=False).returncode, 0)
        self.assertEqual(output.read_bytes(), b"prior release")
        fresh = self.work / "new.tar"
        self.assertNotEqual(self.save("armv7", fresh, check=False).returncode, 0)
        self.assertNotEqual(self.save("386", fresh, role="provider", check=False).returncode, 0)
        self.rootfs.unlink()
        self.rootfs.symlink_to(output)
        self.assertNotEqual(self.save("arm64", fresh, check=False).returncode, 0)
        self.assertFalse(fresh.exists())


if __name__ == "__main__":
    unittest.main()
