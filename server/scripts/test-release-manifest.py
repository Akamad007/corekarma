#!/usr/bin/env python3
"""Exercise release signing with temporary Ed25519 keys and synthetic packages."""

import hashlib
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("release-manifest.py")
ARCHIVE = "compute-pool.tar.gz"


def generate_key(path, algorithm="ed25519"):
    public = path.with_suffix(".pub")
    openssl("genpkey", "-algorithm", algorithm, "-out", path)
    openssl("pkey", "-in", path, "-pubout", "-out", public)
    return path, public


def openssl(*args):
    subprocess.run(["openssl", *args], check=True, capture_output=True)


class ReleaseManifestTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        work = tempfile.TemporaryDirectory()
        cls.addClassCleanup(work.cleanup)
        root = Path(work.name)
        cls.private, cls.public = generate_key(root / "release.pem")
        _, cls.other_public = generate_key(root / "other.pem")
        cls.unsupported, _ = generate_key(root / "unsupported.pem", "x25519")

    def setUp(self):
        self.directory = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.archive = self.directory / ARCHIVE
        self.archive.write_bytes(b"test release package")
        self.sums = self.directory / "SHA256SUMS"
        self.signature = self.directory / "SHA256SUMS.sig"

    def run_cli(self, command, key, *names, rejects=None):
        result = subprocess.run(
            [sys.executable, SCRIPT, command, key, self.directory, *names],
            capture_output=True, text=True,
        )
        if rejects is None:
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn(rejects, result.stderr)
            self.assertNotIn(": verified", result.stdout)
        return result

    def sign_manifest(self, contents):
        self.sums.write_bytes(contents)
        openssl("pkeyutl", "-sign", "-rawin", "-inkey", self.private, "-in", self.sums, "-out", self.signature)

    def sign_fixtures(self, key, *names, rejects=None):
        constraints = []
        for name in names:
            digest = hashlib.sha256((self.directory / name).read_bytes()).hexdigest()
            constraints.extend(("--expect", name, digest))
        return self.run_cli("sign", key, *names, *constraints, rejects=rejects)

    def test_signs_exact_qualified_desktop_and_provider_archives(self):
        desktop = self.directory / "compute-pool-desktop.zip"
        desktop.write_bytes(b"native install-tested desktop")
        provider_hash = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        desktop_hash = hashlib.sha256(desktop.read_bytes()).hexdigest()
        self.run_cli("sign", self.private, ARCHIVE, desktop.name,
                     "--expect", desktop.name, desktop_hash, "--expect", ARCHIVE, provider_hash)
        self.run_cli("verify", self.public, ARCHIVE, desktop.name)
        self.assertCountEqual(
            [line.split() for line in self.sums.read_text("ascii").splitlines()],
            [[provider_hash, ARCHIVE], [desktop_hash, desktop.name]],
        )
        self.run_cli("verify", self.public, ARCHIVE, desktop.name,
                     "--expect", ARCHIVE, provider_hash, rejects="--expect")

    def test_rejects_stale_incomplete_and_ambiguous_qualification_before_signing(self):
        desktop = self.directory / "compute-pool-desktop.zip"
        desktop.write_bytes(b"desktop before rebuild")
        tested_hash = hashlib.sha256(desktop.read_bytes()).hexdigest()
        desktop.write_bytes(b"desktop after rebuild")
        desktop_hash = hashlib.sha256(desktop.read_bytes()).hexdigest()
        provider_hash = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        provider = ["--expect", ARCHIVE, provider_hash]
        current = ["--expect", desktop.name, desktop_hash]
        for case, constraints in (
            ("no qualification", []),
            ("stale ZIP", [*provider, "--expect", desktop.name, tested_hash]),
            ("omitted provider", current),
            ("extra filename", [*provider, *current, "--expect", "other.zip", desktop_hash]),
            ("malformed digest", [*provider, "--expect", desktop.name, "g" * 64]),
            ("short digest", [*provider, "--expect", desktop.name, desktop_hash[:-1]]),
            ("repeated constraint", [*provider, *current, *current]),
        ):
            with self.subTest(case=case):
                self.run_cli("sign", self.private, ARCHIVE, desktop.name, *constraints, rejects="qualification")
                self.assertEqual({p.name for p in self.directory.iterdir()}, {ARCHIVE, desktop.name})

    def test_sign_and_verify_with_exact_artifact_requirement(self):
        extras = self.directory / "SBOM.json"
        extras.write_bytes(b"test inventory")
        self.sign_fixtures(self.private, ARCHIVE, extras.name)
        self.assertEqual(self.signature.stat().st_size, 64)
        result = self.run_cli("verify", self.public, ARCHIVE, extras.name)
        self.assertIn(f"{ARCHIVE}: verified", result.stdout)
        self.sign_fixtures(self.private, ARCHIVE, extras.name, rejects="fresh release directory")
        self.run_cli("verify", self.public, ARCHIVE, extras.name)
        unsigned = "extra.zip"
        (self.directory / unsigned).write_bytes(b"test unlisted file")
        self.run_cli("verify", self.public, rejects="contains unsigned entries")
        self.run_cli("verify", self.public, unsigned, rejects="absent from the signed release")
        extras.unlink()
        self.run_cli("verify", self.public, ARCHIVE)
        self.run_cli("verify", self.public, rejects=extras.name)

    def test_rejects_replaced_package_wrong_key_and_changed_signature(self):
        self.sign_fixtures(self.private, ARCHIVE)
        self.run_cli("verify", self.other_public, ARCHIVE, rejects="OpenSSL failed")
        self.archive.write_bytes(b"different package")
        self.run_cli("verify", self.public, ARCHIVE, rejects="Checksum mismatch")
        signed = self.signature.read_bytes()
        self.signature.write_bytes(bytes([signed[0] ^ 1]) + signed[1:])
        self.run_cli("verify", self.public, ARCHIVE, rejects="OpenSSL failed")

    @unittest.skipUnless(os.name == "posix", "Linux installation syntax")
    def test_stage_option_can_precede_the_exact_archive(self):
        self.sign_fixtures(self.private, ARCHIVE)
        stage = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.run_cli("verify", self.public, "--stage", stage, ARCHIVE)
        self.assertEqual((stage / ARCHIVE).read_bytes(), self.archive.read_bytes())

    def test_stages_checked_bytes_for_installation_without_clobbering(self):
        stage = Path(self.enterContext(tempfile.TemporaryDirectory())) / "install"
        original = self.archive.read_bytes()
        self.sign_fixtures(self.private, ARCHIVE)
        if os.name == "nt" and sys.version_info < (3, 13):
            self.run_cli("verify", self.public, ARCHIVE, "--stage", stage, rejects="Python 3.13")
            self.assertFalse(stage.exists())
            return
        self.run_cli("verify", self.public, ARCHIVE, "--stage", stage)
        staged = stage / ARCHIVE
        if os.name == "posix":
            self.assertEqual(stat.S_IMODE(stage.stat().st_mode), 0o700)
            self.assertEqual(stat.S_IMODE(staged.stat().st_mode), 0o600)
        self.assertEqual([staged], list(stage.iterdir()))
        self.assertFalse(os.path.samefile(self.archive, staged))
        if os.name == "posix":
            existing = stage.with_name("existing")
            existing.mkdir(mode=0o700)
            self.run_cli("verify", self.public, ARCHIVE, "--stage", existing)
            self.assertEqual((existing / ARCHIVE).read_bytes(), original)
        self.run_cli("verify", self.public, ARCHIVE, "--stage", stage,
                     rejects="fresh directory" if os.name == "nt" else "already exists")
        # The operator can now install from the private copy after removing the
        # source media or replacing the externally distributed archive.
        self.archive.unlink()
        self.archive.write_bytes(b"replacement on source media")
        self.assertEqual(staged.read_bytes(), original)

    @unittest.skipUnless(os.name == "posix", "Linux server installer")
    def test_only_one_authenticated_server_kit_can_be_installed(self):
        install = Path(self.enterContext(tempfile.TemporaryDirectory())) / "install"
        option = ["--install-server", install]
        self.sign_fixtures(self.private, ARCHIVE)
        self.run_cli("verify", self.public, *option, rejects="exactly one")
        self.run_cli("verify", self.public, ARCHIVE, *option, "--stage", install, rejects="not allowed")
        self.run_cli("sign", self.private, ARCHIVE, *option, rejects="only to verification")
        self.run_cli("verify", self.other_public, ARCHIVE, *option, rejects="OpenSSL failed")
        # Authentic bytes alone do not make this fixture a server kit.
        self.run_cli("verify", self.public, ARCHIVE, *option, rejects="gzip")
        self.assertFalse(install.exists())

    def test_failed_staging_never_publishes_unverified_data(self):
        stage = Path(self.enterContext(tempfile.TemporaryDirectory())) / "install"
        self.sign_fixtures(self.private, ARCHIVE)
        self.run_cli("verify", self.public, "--stage", stage, rejects="exactly one")
        self.run_cli("verify", self.public, ARCHIVE, "other.zip", "--stage", stage, rejects="exactly one")
        self.run_cli("sign", self.private, ARCHIVE, "--stage", stage, rejects="only to verification")
        self.run_cli("verify", self.other_public, ARCHIVE, "--stage", stage, rejects="OpenSSL failed")
        self.assertFalse(stage.exists())
        self.archive.write_bytes(b"corrupt source")
        error = "Python 3.13" if os.name == "nt" and sys.version_info < (3, 13) else "Checksum mismatch"
        self.run_cli("verify", self.public, ARCHIVE, "--stage", stage, rejects=error)
        self.assertFalse(stage.exists())
        if os.name == "posix":
            stage.mkdir(mode=0o700)
            self.run_cli("verify", self.public, ARCHIVE, "--stage", stage, rejects="Checksum mismatch")
            self.assertEqual([], list(stage.iterdir()))
            stage.chmod(0o755)
            self.run_cli("verify", self.public, ARCHIVE, "--stage", stage, rejects="owner-only")
            stage.chmod(0o700)
            link = stage.with_name("linked")
            link.symlink_to(stage, target_is_directory=True)
            self.run_cli("verify", self.public, ARCHIVE, "--stage", link, rejects="owner-only")
            self.assertEqual([], list(stage.iterdir()))

    def test_rejects_even_validly_signed_ambiguous_or_outside_names(self):
        digest = hashlib.sha256(self.archive.read_bytes()).hexdigest().encode("ascii")
        names = (b"../outside", b"/tmp/outside", b"SHA256SUMS", b"line\rbreak")
        for name in names:
            with self.subTest(name=name):
                self.sign_manifest(digest + b"  " + name + b"\n")
                self.run_cli("verify", self.public, rejects="Release verify failed")
        lower = digest + b"  " + ARCHIVE.encode() + b"\n"
        upper = digest + b"  " + ARCHIVE.upper().encode() + b"\n"
        self.sign_manifest(lower + upper)
        self.run_cli("verify", self.public, rejects="repeated release filename")

    def test_rejects_symlink_and_never_seals_key_or_unlisted_files(self):
        other = self.archive.with_name("actual.tar.gz")
        self.archive.rename(other)
        self.archive.symlink_to(other)
        self.sign_fixtures(self.private, ARCHIVE, other.name, rejects="regular file")
        self.archive.unlink()
        other.rename(self.archive)
        copied = self.directory / "keys.pem"
        os.link(self.private, copied)
        self.sign_fixtures(self.private, ARCHIVE, copied.name, rejects="private key appears")
        copied.unlink()
        copied.write_bytes(self.private.read_bytes())
        self.sign_fixtures(self.private, ARCHIVE, copied.name, rejects="private key appears")
        self.sign_fixtures(copied, ARCHIVE, copied.name, rejects="outside the release directory")
        self.sign_fixtures(self.private, ARCHIVE, rejects="only the named artifacts")
        self.assertFalse(self.sums.exists())
        self.assertFalse(self.signature.exists())
        copied.unlink()
        self.sign_fixtures(self.private, ARCHIVE)
        self.archive.rename(other)
        self.archive.symlink_to(other)
        self.run_cli("verify", self.public, ARCHIVE, rejects="regular file")

    def test_rejects_unsupported_key_and_bounds_manifest_and_signature(self):
        self.sign_fixtures(self.unsupported, ARCHIVE, rejects="Ed25519 release key")
        self.sums.write_bytes(b"x" * (64 * 1024 + 1))
        self.run_cli("verify", self.public, rejects="exceeds")
        self.sums.write_bytes(b"irrelevant")
        self.run_cli("verify", self.public, rejects="SHA256SUMS.sig")
        self.signature.write_bytes(b"x" * 65)
        self.run_cli("verify", self.public, rejects="exceeds")
        self.signature.write_bytes(b"x" * 63)
        self.run_cli("verify", self.public, rejects="Invalid Ed25519 signature size")


if __name__ == "__main__":
    unittest.main()
