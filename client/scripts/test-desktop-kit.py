"""Exercise the native desktop installer qualification helpers."""
import ctypes
import hashlib
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock
import zipfile

import desktop_kit

spec = importlib.util.spec_from_file_location(
    "desktop_kit", Path(__file__).with_name("check-desktop-kit.py")
)
desktop = importlib.util.module_from_spec(spec)
spec.loader.exec_module(desktop)


class KitExtraction(unittest.TestCase):
    def archive(self, path, *, legacy=False, extra=None):
        archive_prefix = desktop_kit.IMAGES
        launchers = desktop_kit.LEGACY_LAUNCH_FILES if legacy else desktop_kit.INSTALL_FILES
        with zipfile.ZipFile(path, "w") as kit:
            def member(name, data, mode=0o100644):
                entry = zipfile.ZipInfo(desktop_kit.PREFIX + name)
                entry.external_attr = mode << 16
                kit.writestr(entry, data)

            for name in launchers:
                mode = 0o100755 if name in desktop_kit.EXECUTABLES else 0o100644
                member(name, b"original launcher", mode)
            for arch in desktop_kit.ARCHITECTURES:
                member(f"{archive_prefix}client-linux-{arch}.tar.gz", arch.encode("ascii"))
                if not legacy:
                    member(f"{archive_prefix}client-linux-{arch}.ids", b"image identity")
            member(f"{archive_prefix}SHA256SUMS", b"image checksum", 0o600 if legacy else 0o100644)
            if legacy:
                member(f"{archive_prefix}notices-complete.zip", b"legacy build evidence")
            if extra:
                member(extra, b"unexpected member")
        return hashlib.sha256(path.read_bytes()).hexdigest()

    def test_extracts_verified_snapshot_and_releases_it(self):
        with tempfile.TemporaryDirectory() as work:
            source = Path(work) / "release.zip"
            destination = Path(work) / "qualification"
            destination.mkdir()
            expected = self.archive(source)
            extract = desktop_kit.extract_native

            def replace_source_after_checksum(*args, **kwargs):
                source.write_bytes(b"changed after verification")
                return extract(*args, **kwargs)

            with mock.patch.object(desktop_kit, "extract_native", replace_source_after_checksum):
                root = desktop.extract_kit(source, destination, expected, arch="arm64")
            self.assertEqual(source.read_bytes(), b"changed after verification")
            self.assertEqual((root / "start.sh").read_bytes(), b"original launcher")
            self.assertEqual(list(destination.iterdir()), [root])

    def test_releases_snapshot_on_failed_verification_or_extraction(self):
        with tempfile.TemporaryDirectory() as work:
            source = Path(work) / "release.zip"
            source.write_bytes(b"incomplete ZIP")
            destination = Path(work) / "qualification"
            destination.mkdir()
            for expected, error in (("0" * 64, ValueError),
                                    (hashlib.sha256(source.read_bytes()).hexdigest(), zipfile.BadZipFile)):
                with self.subTest(error=error), self.assertRaises(error):
                        desktop.extract_kit(source, destination, expected, arch="arm64")
                self.assertEqual(list(destination.iterdir()), [])


    def test_legacy_upgrade_stages_only_native_image_and_known_launch_files(self):
        with tempfile.TemporaryDirectory() as work:
            source = Path(work) / "previous.zip"
            expected = self.archive(source, legacy=True)
            root = desktop.extract_kit(source, Path(work), expected, arch="arm64", legacy=True)
            self.assertEqual((root / "start.sh").read_bytes(), b"original launcher")
            images = root / desktop_kit.IMAGES
            self.assertEqual((images / "client-linux-arm64.tar.gz").read_bytes(), b"arm64")
            self.assertEqual({item.name for item in images.iterdir()}, {"client-linux-arm64.tar.gz", "SHA256SUMS"})

    def test_verified_legacy_kit_still_rejects_unexpected_paths(self):
        with tempfile.TemporaryDirectory() as work:
            source = Path(work) / "previous.zip"
            expected = self.archive(source, legacy=True, extra="dist/docker/../start.ps1")
            with self.assertRaisesRegex(ValueError, "Invalid desktop ZIP member"):
                desktop.extract_kit(source, Path(work), expected, arch="arm64", legacy=True)
            self.assertEqual(list(Path(work).iterdir()), [source])


class NativeArchitecture(unittest.TestCase):
    def test_darwin_x86_interpreter_uses_translation_status(self):
        with (mock.patch.object(desktop.sys, "platform", "darwin"),
              mock.patch.object(desktop_kit.platform, "machine", return_value="x86_64"),
              mock.patch.object(desktop.subprocess, "run") as probe):
            probe.return_value.returncode = 0
            for value, expected in [("1\n", "arm64"), ("0\n", "amd64"), ("", "amd64")]:
                probe.return_value.stdout = value
                self.assertEqual(desktop.native_architecture(), expected)
            probe.return_value.returncode = 1
            with self.assertRaisesRegex(ValueError, "native Python"):
                desktop.native_architecture()

    def test_native_processes_use_platform_architecture(self):
        for system, machine, expected in [("darwin", "arm64", "arm64"), ("linux", "aarch64", "arm64"),
                                          ("linux", "x86_64", "amd64")]:
            with (mock.patch.object(desktop.sys, "platform", system),
                      mock.patch.object(desktop_kit.platform, "machine", return_value=machine),
                  mock.patch.object(desktop.subprocess, "run") as probe):
                self.assertEqual(desktop.native_architecture(), expected)
                probe.assert_not_called()


    def test_windows_uses_native_machine_regardless_of_process_architecture(self):
        for process, native, expected in [(0x8664, 0xAA64, "arm64"), (0x014C, 0x8664, "amd64"),
                                          (0, 0xAA64, "arm64"), (0, 0x014C, None)]:
            with (self.subTest(process=process, native=native),
                  mock.patch.object(desktop_kit.sys, "platform", "win32"),
                  mock.patch.object(ctypes, "WinDLL", create=True) as load_kernel,
                  mock.patch.object(desktop_kit.platform, "machine") as process_name):
                kernel = load_kernel.return_value
                handle = kernel.GetCurrentProcess.return_value

                def detect(actual_handle, process_out, native_out):
                    self.assertIs(actual_handle, handle)
                    ctypes.cast(process_out, ctypes.POINTER(ctypes.c_ushort))[0] = process
                    ctypes.cast(native_out, ctypes.POINTER(ctypes.c_ushort))[0] = native
                    return 1

                kernel.IsWow64Process2.side_effect = detect
                self.assertEqual(desktop_kit.native_architecture(), expected)
                process_name.assert_not_called()
                load_kernel.assert_called_once_with("kernel32.dll", use_last_error=True)

    def test_failed_windows_probe_stops_architecture_selection(self):
        with (mock.patch.object(desktop_kit.sys, "platform", "win32"),
              mock.patch.object(ctypes, "WinDLL", create=True) as load_kernel,
              mock.patch.object(ctypes, "get_last_error", return_value=5, create=True),
              mock.patch.object(ctypes, "WinError", return_value=OSError("Access denied"), create=True) as error,
              mock.patch.object(desktop_kit.platform, "machine") as process_name):
            load_kernel.return_value.IsWow64Process2.return_value = 0
            with self.assertRaisesRegex(OSError, "Access denied"):
                desktop_kit.native_architecture()
            error.assert_called_once_with(5)
            process_name.assert_not_called()


class LauncherCredentials(unittest.TestCase):
    def test_previous_release_fragment_stays_loopback(self):
        code = "a" * 64
        self.assertEqual(desktop.legacy_unlock_code(f"{desktop.ORIGIN}/#{code}"), code)
        for value in (
            f"http://192.0.2.1:8787/#{code}",
            f"{desktop.ORIGIN}/#{code}\n{desktop.ORIGIN}/#{code}",
            f"{desktop.ORIGIN}/?code={code}",
        ):
            with self.subTest(value=value):
                self.assertIsNone(desktop.legacy_unlock_code(value))

    def test_current_launcher_requires_separate_unlock_code(self):
        code = "b" * 64
        self.assertEqual(
            desktop.unlock_code(f"Client dashboard: {desktop.ORIGIN}/\nClient unlock code: {code}"),
            code,
        )
        with self.assertRaisesRegex(ValueError, "exactly one unlock code"):
            desktop.unlock_code(f"{desktop.ORIGIN}/#{code}")


class DesktopPreflight(unittest.TestCase):
    def test_incomplete_trust_or_incompatible_offline_options_stop_before_io(self):
        signed = ["kit.zip", "--release-key", "release.pub"]
        previous = ["--previous-release-key", "old.pub"]
        for arguments in (
            ["kit.zip", "a" * 64, "--verify-only"],
            [*signed, "--verify-only", "--powershell"],
            [*signed, "--verify-only", "--require-cold-image"],
            [*signed, "--verify-only", "--previous-kit", "old.zip"],
            [*signed, "--previous-sha256", "a" * 64],
            ["kit.zip", "a" * 64, "--release-key", "release.pub", "--previous-kit", "old.zip"],
            [*signed, "--previous-kit", "old.zip", "--previous-sha256", "b" * 64],
            [*signed, *previous],
            ["kit.zip", "a" * 64, "--previous-kit", "old.zip", *previous],
        ):
            with (self.subTest(arguments=arguments),
                  mock.patch.object(desktop.sys, "argv", ["check-desktop-kit.py", *arguments]),
                  mock.patch.object(desktop, "signed_digest") as verify,
                  mock.patch.object(desktop, "extract_kit") as extract,
                  mock.patch.object(desktop.sys, "stderr"),
                  self.assertRaises(SystemExit) as error):
                desktop.main()
            self.assertEqual(error.exception.code, 2)
            verify.assert_not_called()
            extract.assert_not_called()

    def test_preflight_requires_absolute_tool_directories_and_exact_names(self):
        with tempfile.TemporaryDirectory() as name:
            folder = Path(name).resolve()
            for suffix in (".cmd", ".bat"):
                (folder / ("docker" + suffix)).touch(mode=0o700)
            with self.assertRaises(FileNotFoundError):
                desktop.path_executable("docker", {"PATH": str(folder)})
            tool = folder / ("docker.exe" if desktop.os.name == "nt" else "docker")
            tool.touch(mode=0o700)
            for entry in ("", ".", "bin", str(folder / ".." / folder.name)):
                with self.subTest(entry=entry), self.assertRaises(FileNotFoundError):
                    desktop.path_executable("docker", {"PATH": entry})
            env = {"PATH": desktop.os.pathsep.join([".", str(folder)])}
            self.assertEqual(desktop.path_executable("docker", env), str(tool))

    def test_windows_pipe_pinned_without_installation_or_remote_connection(self):
        endpoint = "npipe:////./pipe/dockerDesktopLinuxEngine"
        env = {"DOCKER_CONTEXT": "old", "DOCKER_HOST": "tcp://old.invalid"}
        with (
            mock.patch.object(desktop.os, "name", "nt"),
            mock.patch.object(desktop, "path_executable", side_effect=["C:/bin/docker.exe", "C:/bin/openssl.exe"]),
            mock.patch.object(desktop, "run", side_effect=[
                endpoint, "linux/amd64", "v2.32.0-desktop.1", "OpenSSL 3.6.4",
            ]) as run,
            mock.patch.object(desktop.socket, "socket") as sock,
            mock.patch("builtins.print") as output,
        ):
            desktop.preflight(env, "amd64")
        docker = ["C:/bin/docker.exe", "--host", endpoint]
        self.assertEqual([call.args[0] for call in run.call_args_list], [
            ["C:/bin/docker.exe", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"],
            docker + ["version", "--format", "{{.Server.Os}}/{{.Server.Arch}}"],
            docker + ["compose", "version", "--short"],
            ["C:/bin/openssl.exe", "version"],
        ])
        self.assertEqual(env, {"DOCKER_HOST": endpoint})
        sock.return_value.__enter__.return_value.bind.assert_called_once_with(("127.0.0.1", 8787))
        self.assertNotIn(endpoint, str(output.call_args_list))

    def test_windows_remote_context_stops_before_engine_query(self):
        for endpoint in ("npipe:////server/pipe/docker", "unix:///var/run/docker.sock", "ssh://host.invalid"):
            with (
                mock.patch.object(desktop.os, "name", "nt"),
                mock.patch.object(desktop, "path_executable", return_value="C:/bin/docker.exe"),
                mock.patch.object(desktop, "run", return_value=endpoint) as run,
                self.assertRaisesRegex(ValueError, "local Docker engine"),
            ):
                desktop.preflight({}, "amd64")
            run.assert_called_once()

    def test_missing_prerequisites_have_distinct_diagnostics(self):
        for result, message in [
            (["windows/amd64"], "native Linux containers"),
            (["linux/amd64", "1.23.0"], "Compose plugin"),
            (["linux/amd64", "5.1.3", FileNotFoundError()], "OpenSSL 3"),
            (["linux/amd64", "5.1.3", "OpenSSL 3.6.4"], "Cannot bind"),
        ]:
            with (
                self.subTest(message=message),
                mock.patch.object(desktop, "path_executable", return_value="/bin/openssl"),
                mock.patch.object(desktop, "local_engine", return_value=["docker"]),
                mock.patch.object(desktop, "run", side_effect=result),
                mock.patch.object(desktop.socket, "socket") as sock,
                mock.patch("builtins.print"),
                self.assertRaisesRegex(ValueError, message),
            ):
                sock.return_value.__enter__.return_value.bind.side_effect = OSError()
                desktop.preflight({}, "amd64")

    def test_preflight_cannot_be_combined_with_install_options(self):
        for extra in (["kit.zip", "b" * 64], ["--require-cold-image"], ["--previous-kit", "old.zip"], ["--powershell"]):
            with (
                mock.patch.object(desktop.sys, "argv", ["check-desktop-kit.py", "--preflight", *extra]),
                mock.patch.object(desktop, "preflight") as check,
                mock.patch.object(desktop, "extract_kit") as extract,
                mock.patch.object(desktop.sys, "stderr"),
                self.assertRaises(SystemExit) as error,
            ):
                desktop.main()
            self.assertEqual(error.exception.code, 2)
            check.assert_not_called()
            extract.assert_not_called()


class OfflineImport(unittest.TestCase):
    def test_cold_import_requires_explicit_absence_for_each_packaged_id(self):
        first, second = ("sha256:" + char * 64 for char in ("a", "b"))

        def missing(image):
            return subprocess.CompletedProcess([], 1, "", f"Error response from daemon: No such image: {image}\n")

        docker = ["docker", "--host", "unix:///unused"]
        for final, error in [
            (missing(second), None),
            (subprocess.CompletedProcess([], 0, second + "\n", ""), "already cached"),
            (subprocess.CompletedProcess([], 1, "", "Docker daemon unavailable"), "could not confirm"),
        ]:
            with self.subTest(error=error), mock.patch.object(desktop.subprocess, "run",
                                                             side_effect=[missing(first), final]) as inspect:
                if error is None:
                    desktop.require_cold_image(docker, {}, None, [first, second])
                else:
                    with self.assertRaisesRegex(ValueError, error):
                        desktop.require_cold_image(docker, {}, None, [first, second])
                self.assertEqual([call.args[0] for call in inspect.call_args_list],
                                 [docker + ["image", "inspect", "-f", "{{.Id}}", value] for value in (first, second)])

    def test_powershell_regression_uses_one_shell_for_all_actions(self):
        shell = str(Path(__file__).resolve().parent / "PowerShell 7" / "pwsh")
        with (mock.patch.object(desktop.os, "name", "posix"),
              mock.patch.object(desktop.shutil, "which", return_value=shell)):
            launch, manage = desktop.launcher_commands({}, True)
            self.assertEqual(launch, [shell, "-NoLogo", "-NoProfile", "-NonInteractive", "-File", "./start.ps1"])
            self.assertEqual(manage, launch + ["-Action"])
            with mock.patch.object(desktop.sys, "platform", "darwin"):
                self.assertEqual(desktop.launcher_commands({}, False), (["./Start Compute Pool.command"], ["./start.sh"]))

    def test_powershell_never_substitutes_for_windows_or_falls_back(self):
        with mock.patch.object(desktop.os, "name", "nt"), self.assertRaisesRegex(ValueError, "native .cmd"):
            desktop.launcher_commands({}, True)
        for shell in (None, "./pwsh"):
            with (mock.patch.object(desktop.os, "name", "posix"),
                  mock.patch.object(desktop.shutil, "which", return_value=shell),
                  self.assertRaisesRegex(ValueError, "PowerShell 7")):
                desktop.launcher_commands({}, True)

    def test_emulated_engine_is_rejected_before_a_launcher_or_compose_action(self):
        with (mock.patch.object(desktop, "native_architecture", return_value="arm64"),
              mock.patch.object(desktop, "packaged_ids", return_value=["sha256:" + "a" * 64]),
              mock.patch.object(desktop, "local_engine", return_value=["docker"]),
              mock.patch.object(desktop, "run", return_value="linux/amd64") as command):
            with self.assertRaisesRegex(ValueError, "Expected linux/arm64"):
                desktop.qualify({}, None, "arm64", require_cold=True)
            command.assert_called_once()
            self.assertEqual(command.call_args.args[0][1], "version")


if __name__ == "__main__":
    unittest.main()
