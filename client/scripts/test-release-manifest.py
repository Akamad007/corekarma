#!/usr/bin/env python3
"""Exercise release signing with temporary Ed25519 keys and synthetic packages."""

import hashlib
import importlib.util
import json
import os
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
import zipfile
from pathlib import Path

from desktop_kit import ARCHITECTURES, EXECUTABLES, IMAGES, INSTALL_FILES, PREFIX, native_architecture
from image_fixture import ImageFixture
from release_manifest import checked_openssl


SCRIPT = Path(__file__).with_name("release-manifest.py")
ARCHIVE = "compute-pool.tar.gz"


def generate_key(path, algorithm="ed25519"):
    public = path.with_suffix(".pub")
    openssl("genpkey", "-algorithm", algorithm, "-out", path)
    openssl("pkey", "-in", path, "-pubout", "-out", public)
    return path, public


def openssl(*args):
    checked_openssl(*args)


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

    def installer_fixture(self):
        self.archive.unlink()
        desktop = self.desktop_fixture("desktop.zip")
        self.sign_fixtures(self.private, desktop.name)
        folder = Path(self.enterContext(tempfile.TemporaryDirectory())) / "Client [offline]"
        folder.mkdir()
        app = folder / "install-corekarma.pyz"
        pack = [sys.executable, "-B", SCRIPT.with_name("package-installer.py"), desktop, "--release-key"]
        install = [sys.executable, "-I", app, "--destination", folder / "CoreKarma"]
        return desktop, app, pack, install

    def test_checkout_free_installer_is_pinned_and_reproducible(self):
        desktop, app, pack, install = self.installer_fixture()
        extra = app.parent / "key.pub"
        extra.write_bytes(self.public.read_bytes() + b"private operator note\n")
        for key, output in ((self.public, app), (extra, app.with_name("second.pyz"))):
            digest = subprocess.check_output([*pack, key, "--output", output], text=True).strip()
            self.assertEqual(digest, hashlib.sha256(output.read_bytes()).hexdigest())
            self.assertEqual(app.read_bytes(), output.read_bytes())
        with zipfile.ZipFile(app) as files:
            self.assertEqual(files.read("release.pub.pem"), self.public.read_bytes())
            self.assertEqual(files.read("SHA256SUMS.sig"), self.signature.read_bytes())
        desktop.rename(app.parent / desktop.name)
        result = subprocess.run(install, cwd=app.parent, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("No services started", result.stdout)
        arch = native_architecture()
        self.assertEqual({p.name for p in (install[-1] / IMAGES).iterdir()},
                         {"SHA256SUMS", f"client-linux-{arch}.ids", f"client-linux-{arch}.tar.gz"})
        again = subprocess.run(install, capture_output=True, text=True)
        self.assertNotEqual(again.returncode, 0)
        self.assertIn("already exists", again.stderr)

    def test_checkout_free_installer_rejects_bad_inputs(self):
        desktop, app, pack, install = self.installer_fixture()

        def reject(cmd, reason, **options):
            result = subprocess.run(cmd, capture_output=True, text=True, **options)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(reason, result.stderr)
            self.assertFalse(install[-1].exists())

        reject([*pack, self.other_public, "--output", app], "Cannot authenticate")
        self.assertFalse(app.exists())
        subprocess.check_output([*pack, self.public, "--output", app])
        reject(install, "next to the installer")
        reject(install, "absolute bin directory", env=dict(os.environ, PATH="."))
        bad = desktop.read_bytes() + b"changed"
        (app.parent / desktop.name).write_bytes(bad)
        reject(install, "Checksum mismatch")
        desktop.write_bytes(bad)
        reject([*pack, self.public, "--output", app.with_name("bad.pyz")], "differs from the signed")
        (app.parent / desktop.name).write_bytes(bad[:-7])
        broken = app.with_name("broken.pyz")
        with zipfile.ZipFile(app) as src, zipfile.ZipFile(broken, "w") as dst:
            for item in src.infolist():
                dst.writestr(item, bytes(64) if item.filename == "SHA256SUMS.sig" else src.read(item))
        reject([*install[:2], broken, *install[3:]], "Cannot verify the release signature")

    def test_qualification_authenticates_both_kits_before_docker(self):
        spec = importlib.util.spec_from_file_location("check_kit", SCRIPT.with_name("check-desktop-kit.py"))
        checker = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(checker)
        self.archive.unlink()
        current = self.desktop_fixture("current.zip", payload=self.image_payload())
        earlier = self.desktop_fixture("earlier.zip")
        self.sign_fixtures(self.private, current.name, earlier.name)
        previous = earlier.read_bytes()
        argv = [str(spec.origin), str(current), "--release-key", str(self.public),
                "--previous-kit", str(earlier), "--require-cold-image"]
        with (mock.patch.dict(os.environ, COMPUTE_POOL_DISPOSABLE="yes"),
              mock.patch.object(sys, "argv", argv),
              mock.patch.object(checker, "qualify") as launch,
              mock.patch.object(checker, "run", side_effect=AssertionError("Unexpected Docker call")),
              mock.patch("builtins.print") as output):
            checker.main()
            launch.assert_called_once()
            self.assertTrue(launch.call_args.kwargs["require_cold"])
            self.assertIsNotNone(launch.call_args.args[3])
            self.assertIn(hashlib.sha256(previous).hexdigest(), str(output.call_args_list))
            current_pin = hashlib.sha256(current.read_bytes()).hexdigest()
            previous_pin = hashlib.sha256(previous).hexdigest()
            pins = [*argv[:2], current_pin, *argv[2:], "--previous-sha256", previous_pin]
            with mock.patch.object(sys, "argv", pins):
                checker.main()
                self.assertEqual(launch.call_count, 2)
            launch.reset_mock()
            output.reset_mock()
            # This authenticated fixture has a deliberately different launcher.
            # A standalone host kit also lacks the release source checkout.
            with (mock.patch.object(sys, "argv", [*pins, "--match-checkout"]),
                  self.assertRaisesRegex(ValueError, "differs from the release checkout|full trusted client checkout")):
                checker.main()
            launch.assert_not_called()
            for pos in (2, -1):
                bad = pins.copy()
                bad[pos] = "a" * 64
                with mock.patch.object(sys, "argv", bad), self.assertRaisesRegex(ValueError, "requested SHA-256"):
                    checker.main()
            with mock.patch.object(sys, "argv", [*argv, "--previous-release-key", str(self.other_public)]):
                with self.assertRaisesRegex(ValueError, "signature check failed"):
                    checker.main()
            earlier.write_bytes(b"modified after signing")
            with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
                checker.main()
            earlier.write_bytes(previous)
            argv[5] = str(earlier.with_name("unsigned.zip"))
            with self.assertRaisesRegex(ValueError, "absent from the signed release"):
                checker.main()
            argv[5] = str(earlier)
            self.sums.write_bytes(self.sums.read_bytes() + b"\n")
            with self.assertRaisesRegex(ValueError, "signature check failed"):
                checker.main()
            launch.assert_not_called()
            output.assert_not_called()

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

    def image_payload(self, defect=None):
        arch = native_architecture()
        fixture = ImageFixture()
        fixture.make_export(b"synthetic image data", arch=arch)
        if defect == "layer":
            fixture.files[fixture.layer_path] = bytes(len(fixture.files[fixture.layer_path]))
        if defect == "platform":
            fixture.index["manifests"][0]["platform"] = {"os": "windows", "architecture": arch}
        with tempfile.TemporaryDirectory() as folder:
            fixture.archive = Path(folder) / "image.tar.gz"
            fixture.write_archive()
            data = fixture.archive.read_bytes()
        checksum = hashlib.sha256(data).hexdigest() if defect != "checksum" else "a" * 64
        identities = ("sha256:" + fixture.docker["Config"].split("/")[-1], fixture.index["manifests"][0]["digest"])
        if defect == "ids":
            identities = identities[::-1]
        return {
            IMAGES + "SHA256SUMS": f"{checksum}  client-linux-{arch}.tar.gz\n".encode(),
            f"{IMAGES}client-linux-{arch}.tar.gz": data,
            f"{IMAGES}client-linux-{arch}.ids": ("\n".join(identities) + "\n").encode(),
        }

    def test_checks_bundle_contains_only_verified_public_release_files(self):
        self.archive.unlink()
        kit = self.desktop_fixture("compute-pool-desktop-fixture.zip", payload=self.image_payload())
        self.sign_fixtures(self.private, kit.name)
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        noisy_public = folder / "public.pem"
        noisy_public.write_bytes(self.public.read_bytes() + b"unrelated private metadata")
        (self.directory / "private.token").write_bytes(b"never copy")
        target = folder / "checks.zip"
        command = [sys.executable, "-B", SCRIPT.with_name("check-desktop-host.py"),
                   "--pack", target, "--with-desktop", kit, "--release-key"]
        result = subprocess.run([*command, noisy_public], text=True, capture_output=True, timeout=20)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), hashlib.sha256(target.read_bytes()).hexdigest())
        with zipfile.ZipFile(target) as bundle:
            included = {entry.removeprefix("sealed-release/"): bundle.read(entry)
                        for entry in bundle.namelist() if entry.startswith("sealed-release/")}
            self.assertEqual(included, {
                "release.pub.pem": self.public.read_bytes(), "artifact.name": kit.name.encode(),
                self.sums.name: self.sums.read_bytes(), self.signature.name: self.signature.read_bytes(),
                kit.name: kit.read_bytes(),
            })
            guest = folder.resolve() / "Offline [guest]"
            bundle.extractall(guest)
        spec = importlib.util.spec_from_file_location("host_check", SCRIPT.with_name("check-desktop-host.py"))
        host = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(host)
        summary = host.bundled_checks(guest)
        self.assertEqual(summary["signed_desktop"]["zip_sha256"], hashlib.sha256(kit.read_bytes()).hexdigest())
        self.assertEqual(summary["signed_desktop"]["launcher"], "not run")
        (guest / "sealed-release" / kit.name).unlink()
        with self.assertRaises(subprocess.CalledProcessError):
            host.bundled_checks(guest)
        target.unlink()
        for key in (self.other_public, noisy_public):
            if key == noisy_public:
                kit.write_bytes(kit.read_bytes() + b"changed")
            result = subprocess.run([*command, key], capture_output=True, timeout=20)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(target.exists())
            self.assertFalse(result.stdout)

    def test_signed_offline_image_check(self):
        self.archive.unlink()
        cases = {None: None, "ids": "image IDs", "checksum": "image checksum",
                 "layer": "blob digest", "platform": "unexpected platform"}
        kits = {k: self.desktop_fixture(f"test-{k}.zip", payload=self.image_payload(k)) for k in cases}
        self.sign_fixtures(self.private, *(p.name for p in kits.values()))
        env = os.environ.copy()
        env.pop("COMPUTE_POOL_DISPOSABLE", None)
        for case, kit in kits.items():
            with self.subTest(case=case):
                pin = hashlib.sha256(kit.read_bytes()).hexdigest()
                run = subprocess.run([sys.executable, "-B", SCRIPT.with_name("check-desktop-kit.py"),
                                      kit, pin, "--release-key", self.public, "--verify-only"],
                                     capture_output=True, text=True, env=env, timeout=20)
                if case:
                    self.assertNotEqual(run.returncode, 0)
                    self.assertIn(cases[case], run.stderr)
                    self.assertFalse(run.stdout)
                else:
                    self.assertEqual(run.returncode, 0, run.stderr)
                    receipt = json.loads(run.stdout)
                    self.assertEqual(receipt["zip_sha256"], pin)
                    self.assertEqual(receipt["checkout_match"], "not checked")
                    self.assertEqual(receipt["launcher"], "not run")
                    self.assertEqual(receipt["docker_engine"], "not tested")

    def desktop_fixture(self, name, *, invalid_member=False, architectures=ARCHITECTURES, payload=None):
        path = self.directory / name
        files = {item: item.encode() for item in INSTALL_FILES}
        files[IMAGES + "SHA256SUMS"] = b"fixture checksums"
        for arch in architectures:
            files[f"{IMAGES}client-linux-{arch}.tar.gz"] = f"{arch} image".encode()
            files[f"{IMAGES}client-linux-{arch}.ids"] = f"{arch} image IDs".encode()
        if payload:
            files.update(payload)
        if invalid_member:
            files["unexpected.txt"] = b"unknown file"
        with zipfile.ZipFile(path, "w") as kit:
            for item, data in files.items():
                member = zipfile.ZipInfo(PREFIX + item)
                member.create_system = 3
                member.external_attr = (0o100755 if item in EXECUTABLES else 0o100644) << 16
                kit.writestr(member, data)
        return path

    @unittest.skipIf(os.name == "nt" and sys.version_info < (3, 13), "Requires private Windows directories")
    def test_extracts_only_native_files_from_signed_desktop(self):
        self.archive.unlink()
        desktop = self.desktop_fixture("desktop.zip")
        self.sign_fixtures(self.private, desktop.name)
        parent = Path(self.enterContext(tempfile.TemporaryDirectory()))
        destination = parent / "Compute Pool"
        self.run_cli("verify", self.public, desktop.name, "--extract-desktop", destination)
        arch = native_architecture()
        self.assertEqual({p.name for p in (destination / IMAGES).iterdir()},
                         {"SHA256SUMS", f"client-linux-{arch}.ids", f"client-linux-{arch}.tar.gz"})
        self.assertEqual((destination / IMAGES / f"client-linux-{arch}.tar.gz").read_bytes(), f"{arch} image".encode())
        self.assertEqual(set(parent.iterdir()), {destination})
        if os.name == "posix":
            self.assertEqual(stat.S_IMODE(destination.stat().st_mode), 0o700)
            self.assertEqual(stat.S_IMODE((destination / "start.sh").stat().st_mode), 0o700)
        self.run_cli("verify", self.public, desktop.name, "--extract-desktop", destination, rejects="already exists")

    @unittest.skipIf(os.name == "nt" and sys.version_info < (3, 13), "Requires private Windows directories")
    def test_signed_desktop_failure_leaves_no_installation(self):
        self.archive.unlink()
        invalid = self.desktop_fixture("unknown-files.zip", invalid_member=True)
        native = native_architecture()
        incompatible = self.desktop_fixture("other-architecture.zip", architectures=set(ARCHITECTURES) - {native})
        damaged = self.desktop_fixture("damaged.zip")
        data = damaged.read_bytes()
        # Damage one stored payload while leaving the ZIP headers and signature valid.
        checksum = b"fixture checksums"
        self.assertEqual(data.count(checksum), 1)
        damaged.write_bytes(data.replace(checksum, b"damaged checksums"))
        good = self.desktop_fixture("desktop.zip")
        self.sign_fixtures(self.private, invalid.name, incompatible.name, damaged.name, good.name)
        parent = Path(self.enterContext(tempfile.TemporaryDirectory()))
        destination = parent / "Compute Pool"
        self.run_cli("verify", self.other_public, good.name, "--extract-desktop", destination, rejects="OpenSSL failed")
        self.run_cli("verify", self.public, invalid.name, "--extract-desktop", destination, rejects="Invalid desktop ZIP member")
        self.run_cli("verify", self.public, incompatible.name, "--extract-desktop", destination, rejects="is missing files")
        self.run_cli("verify", self.public, damaged.name, "--extract-desktop", destination, rejects="Bad CRC")
        good.write_bytes(b"changed after signing")
        self.run_cli("verify", self.public, good.name, "--extract-desktop", destination, rejects="Checksum mismatch")
        self.assertEqual(list(parent.iterdir()), [])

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
