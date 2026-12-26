"""Check the host-side VM adapter without a daemon, real identity or workloads."""

from contextlib import contextmanager
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import provider_kit as kit_format
import provider_vm as vm

NAME = "corekarma-trial"
GUEST = vm.Guest(NAME)
DIRECTORY = "/var/tmp/corekarma.1234567890"


def write_kit(path, *, alter=None):
    image = b"fixture"
    data = {
        kit_format.IMAGE: image,
        "provider-image.arch": b"amd64\n",
        "provider-image.sha256": (
            hashlib.sha256(image).hexdigest() + "  provider-image.tar.gz\n"
        ).encode(),
    }
    with tarfile.open(path, "w:gz") as bundle:
        for name in sorted(kit_format.MEMBERS):
            content = data.get(name, b"test")
            info = kit_format.header(name, len(content))
            if name == "README.md" and alter:
                alter(bundle, info, content)
            else:
                bundle.addfile(info, io.BytesIO(content))


class LimaTests(unittest.TestCase):
    def setUp(self):
        self.vm = vm.Guest(NAME, "lima")
        self.rule = dict(
            guestIP="0.0.0.0",
            guestIPMustBeZero=False,
            proto="any",
            guestPortRange=[1, 65535],
            ignore=True,
        )
        self.ssh = dict(
            loadDotSSHPubKeys=False,
            forwardAgent=False,
            forwardX11=False,
            forwardX11Trusted=False,
        )
        self.config = dict(
            ssh=self.ssh, propagateProxyEnv=False, portForwards=[self.rule]
        )
        self.info = dict(
            name=NAME,
            status="Running",
            HostOS="darwin",
            vmType="vz",
            arch="aarch64",
            HostArch="aarch64",
            sshAddress="127.0.0.1",
            config=self.config,
        )
        self.cloud = dict(status="done", errors=[], recoverable_errors={})
        self.filesystems = "ext4\ncgroup2"
        for context in (
            patch.object(sys, "platform", "darwin"),
            patch.dict(os.environ, SSH="/usr/bin/ssh"),
        ):
            context.start()
            self.addCleanup(context.stop)

    def inspect(self):
        with patch.object(
            vm,
            "invoke",
            side_effect=[
                json.dumps(self.info),
                json.dumps(self.cloud),
                self.filesystems,
                "ext4",
                "ext4",
                "6.8",
                "Linux aarch64",
                "systemd",
                "cgroup2fs",
            ],
        ) as run:
            arch = vm.inspect_guest(self.vm)
            self.assertEqual(
                run.call_args_list[0].args[0],
                ["limactl", "list", "--format=json", NAME],
            )
            for item in run.call_args_list[1:]:
                self.assertEqual(
                    item.args[0][:5], ["limactl", "shell", "--workdir=/", "--", NAME]
                )
            return arch

    def test_lima_offline_transfer(self):
        self.assertEqual(self.inspect(), "arm64")
        self.cloud["recoverable_errors"] = {"DEPRECATED": ["legacy user keys"]}
        with patch("builtins.print") as notice:
            self.assertEqual(self.inspect(), "arm64")
            notice.assert_called_once()
        with patch.object(vm, "invoke") as run:
            self.vm.upload("/path with spaces/archive", DIRECTORY)
            self.assertEqual(
                run.call_args.args[0],
                [
                    "limactl",
                    "copy",
                    "--backend=scp",
                    "--",
                    "/path with spaces/archive",
                    NAME + ":" + DIRECTORY,
                ],
            )

    def test_lima_no_remote_or_shared_resources(self):
        for target, changes in (
            (os.environ, {"SSH": "other"}),
            (
                self.info,
                {
                    "name": "other",
                    "status": "Stopped",
                    "sshAddress": "192.0.2.1",
                    "HostArch": "x86_64",
                    "vmType": "qemu",
                    "errors": ["failed"],
                },
            ),
            (
                self.config,
                {
                    **{
                        key: [{}]
                        for key in (
                            "mounts",
                            "networks",
                            "additionalDisks",
                            "copyToHost",
                        )
                    },
                    "propagateProxyEnv": True,
                    "ssh": {},
                    "portForwards": [],
                },
            ),
            (self.ssh, {key: True for key in self.ssh}),
            (
                self.rule,
                {
                    "guestIPMustBeZero": True,
                    "proto": "tcp",
                    "ignore": False,
                    "guestIP": "127.0.0.1",
                    "guestPortRange": [1, 22],
                    "reverse": True,
                    "guestSocket": "/var/run/docker.sock",
                },
            ),
            (
                self.cloud,
                {
                    "status": "running",
                    "errors": ["boot failed"],
                    "recoverable_errors": {"WARNING": ["missing"]},
                },
            ),
        ):
            for key, value in changes.items():
                with (
                    self.subTest(key=key),
                    patch.dict(target, {key: value}),
                    self.assertRaises(vm.SetupError),
                ):
                    self.inspect()
        for rules in ([self.rule, {}], None, [None]):
            with (
                patch.dict(self.config, portForwards=rules),
                self.assertRaises(vm.SetupError),
            ):
                self.inspect()
        for kind in ("virtiofs", "9p", "fuse.sshfs", "nfs", "cifs"):
            self.filesystems = "cgroup2\n" + kind
            with self.assertRaises(vm.SetupError):
                self.inspect()

    def test_no_command_after_failed_inspection(self):
        with (
            patch.object(vm, "invoke", return_value="{}") as run,
            self.assertRaises(vm.SetupError),
        ):
            vm.inspect_guest(self.vm)
        run.assert_called_once()

    def test_only_cloud_init_tolerates_deprecated_settings(self):
        result = subprocess.CompletedProcess(["tool"], 2, stdout=b"{}")
        with patch.object(vm, "path_executable", return_value="/usr/bin/tool"), patch.object(
            subprocess, "run", return_value=result
        ):
            with self.assertRaises(vm.SetupError):
                vm.invoke(["tool"], "check")
            self.assertEqual(vm.invoke(["tool"], "boot", allowed_codes=(0, 2)), "{}")

    def test_vm_commands_never_search_relative_directories(self):
        with patch.dict(os.environ, PATH="."), patch.object(subprocess, "run") as run:
            with self.assertRaisesRegex(vm.SetupError, "absolute directory"):
                vm.invoke(["limactl", "list"], "check")
            run.assert_not_called()


class GuestTests(unittest.TestCase):
    def setUp(self):
        env = patch.dict(os.environ, {"MULTIPASS_SERVER_ADDRESS": ""})
        env.start()
        self.addCleanup(env.stop)
        self.details = {"state": "Running", "mounts": {}}
        self.cloud = dict(status="done", errors=[], recoverable_errors={})
        self.mounts = {
            "findmnt -rn -o FSTYPE": "ext4\ncgroup2\nfusectl\nsquashfs\nproc",
            "findmnt -rn -o FSTYPE -T /var/tmp": "ext4",
            "findmnt -rn -o FSTYPE -T /var/lib": "ext4",
        }
        self.commands = {
            "uname -r": "6.8.0",
            "uname -sm": "Linux x86_64",
            "cat /proc/1/comm": "systemd",
            "stat -fc %T /sys/fs/cgroup": "cgroup2fs",
        }

    def inspect(self, primary="primary"):
        def call(cmd, label, *, allowed_codes=(0,)):
            self.assertEqual(allowed_codes, (0,))
            if cmd[1] == "get":
                return primary
            if cmd[1] == "info":
                return json.dumps({"info": {NAME: self.details}})
            self.assertEqual(
                cmd[:5], ["multipass", "exec", "--no-map-working-directory", NAME, "--"]
            )
            command = " ".join(cmd[5:])
            if command == "cloud-init status --format=json":
                return json.dumps(self.cloud)
            if command.startswith("findmnt "):
                return self.mounts[command]
            return self.commands[command]

        with patch.object(vm, "invoke", side_effect=call):
            return vm.inspect_guest(GUEST)

    def test_supported_guest_architectures(self):
        self.assertEqual(self.inspect(), "amd64")
        self.commands["uname -sm"] = "Linux aarch64"
        self.assertEqual(self.inspect(), "arm64")

    def test_rejects_invalid_daemons_and_names_before_execution(self):
        with patch.object(vm, "invoke") as run:
            for bad in (
                "primary",
                "corekarma-name:remote",
                "--help",
                "corekarma-one\n",
                "../x",
            ):
                with self.assertRaises(vm.SetupError):
                    vm.inspect_guest(vm.Guest(bad))
            with patch.dict(os.environ, {"MULTIPASS_SERVER_ADDRESS": "other"}):
                with self.assertRaises(vm.SetupError):
                    vm.inspect_guest(GUEST)
            run.assert_not_called()

    def test_refuses_primary_stopped_and_mounted_instances(self):
        with self.assertRaises(vm.SetupError):
            self.inspect(NAME)
        with self.assertRaises(vm.SetupError):
            self.inspect(NAME.upper())
        with self.assertRaises(vm.SetupError):
            self.inspect("notice\n" + NAME)
        for bad in (
            {"state": "Stopped", "mounts": {}},
            {"state": "Running"},
            {"state": "Running", "mounts": None},
            {"state": "Running", "mounts": []},
            {"state": "Running", "mounts": {"Home": "/private"}},
        ):
            self.details = bad
            with self.assertRaises(vm.SetupError):
                self.inspect()

    def test_multipass_requires_clean_boot(self):
        for bad in (
            {"status": "running"},
            {"errors": ["failed"]},
            {"recoverable_errors": {"DEPRECATED": ["user key"]}},
            {"recoverable_errors": None},
        ):
            with (
                self.subTest(bad=bad),
                patch.dict(self.cloud, bad),
                self.assertRaisesRegex(vm.SetupError, "cloud-init"),
            ):
                self.inspect()

    def test_undeclared_mounts_fail_even_if_daemon_reports_none(self):
        for kind in (
            "virtiofs",
            "9p",
            "fuse.sshfs",
            "nfs4",
            "cifs",
            "vboxsf",
            "unknown",
        ):
            with (
                self.subTest(kind=kind),
                patch.dict(
                    self.mounts, {"findmnt -rn -o FSTYPE": f"ext4\ncgroup2\n{kind}"}
                ),
                self.assertRaisesRegex(vm.SetupError, "shared"),
            ):
                self.inspect()
        for path in ("/var/lib", "/var/tmp"):
            for kind in ("tmpfs", "overlay", "", "ext4\next4"):
                with (
                    self.subTest(path=path, kind=kind),
                    patch.dict(self.mounts, {f"findmnt -rn -o FSTYPE -T {path}": kind}),
                    self.assertRaisesRegex(vm.SetupError, path),
                ):
                    self.inspect()

    def test_rejects_wsl_wrong_cpu_and_missing_controls(self):
        for key, value in zip(
            self.commands,
            ("microsoft-standard-WSL2", "Linux i386", "sh", "tmpfs"),
            strict=True,
        ):
            with (
                patch.dict(self.commands, {key: value}),
                self.assertRaises(vm.SetupError),
            ):
                self.inspect()

    def test_disk_boundary_and_shared_staging(self):
        def check(state, stage, shared=True, reserve=30):
            rows = f"ab:{state}:1\n{'ab' if shared else 'cd'}:{stage}:1"
            with (
                patch.object(
                    vm.Guest,
                    "run",
                    side_effect=[
                        "cpu io memory pids",
                        "2",
                        "MemAvailable:  2048 kB",
                        rows,
                    ],
                ),
                patch("builtins.print"),
            ):
                vm.check_capacity(GUEST, reserve)

        floor = 30 * vm.GIB
        peak = floor + vm.STAGING_SPACE
        check(peak, peak)
        check(floor, vm.STAGING_SPACE, shared=False)
        check(vm.MIN_RESERVE, vm.STAGING_SPACE, shared=False, reserve=0)
        for state, stage, shared, reserve in (
            (peak - 1, peak, True, 30),
            (peak, peak - 1, True, 30),
            (floor - 1, peak, False, 30),
            (peak, vm.STAGING_SPACE - 1, False, 30),
            (vm.MIN_RESERVE - 1, peak, False, 0),
        ):
            with self.assertRaises(vm.SetupError):
                check(state, stage, shared, reserve)

    def test_unknown_capacity_stops_before_staging(self):
        for results in (
            ["cpu memory"],
            ["cpu memory pids", "0", "MemAvailable: 1024 kB"],
            ["cpu memory pids", "2", "MemTotal: 1024 kB"],
            ["cpu memory pids", "2", "MemAvailable: 1024 kB", "broken"],
        ):
            with (
                patch.object(
                    sys,
                    "argv",
                    ["provider_vm.py", NAME, "--kit", "example", "--public-key", "key"],
                ),
                patch.object(vm, "inspect_guest", return_value="amd64"),
                patch.object(vm.Guest, "run", side_effect=results),
                patch.object(vm, "verify_kit") as verify,
                patch.object(vm, "transfer_kit") as upload,
                patch("sys.stderr", io.StringIO()),
                patch("builtins.print"),
                self.assertRaises(SystemExit) as exit_status,
            ):
                vm.main()
            self.assertEqual(exit_status.exception.code, 1)
            verify.assert_not_called()
            upload.assert_not_called()

    def test_rejects_unexpected_archive_layout(self):
        def change(bundle, info, content):
            if case == "missing":
                return
            if case == "duplicate":
                bundle.addfile(info, io.BytesIO(content))
            if case == "path":
                info.name = "outside"
            if case == "link":
                info.type = tarfile.SYMTYPE
                info.size = 0
                info.linkname = "other"
            if case == "mode":
                info.mode = 0o777
            bundle.addfile(info, io.BytesIO(content))

        with tempfile.TemporaryDirectory() as work:
            kit = Path(work) / "provider.tar.gz"
            for case in ("missing", "duplicate", "path", "link", "mode"):
                with self.subTest(case=case), self.assertRaises(kit_format.LayoutError):
                    write_kit(kit, alter=change)
                    kit_format.check_layout(kit, "amd64")
            write_kit(kit)
            with (
                patch.object(kit_format, "MAX_EXPANDED", 1024),
                self.assertRaises(ValueError),
            ):
                kit_format.check_layout(kit, "amd64")
            raw = gzip.decompress(kit.read_bytes())
            for bad in (raw + b"extra", raw.replace(b"fixture", b"changed")):
                kit.write_bytes(gzip.compress(bad))
                with self.assertRaises(kit_format.LayoutError):
                    kit_format.check_layout(kit, "amd64")

    def test_transfer_only_extracts_matching_bytes(self):
        with tempfile.TemporaryDirectory() as work:
            kit = Path(work) / "verified.tar.gz"
            kit.write_bytes(b"a signed copy\x00\x1a\r\n\xff")
            digest = hashlib.sha256(kit.read_bytes()).hexdigest()
            target = DIRECTORY + "/provider.tar.gz"
            for returned in ("0" * 64, digest):
                with patch.object(
                    vm,
                    "invoke",
                    side_effect=[DIRECTORY, "", f"{returned}  {target}", ""],
                ) as run:
                    if returned != digest:
                        with self.assertRaises(vm.SetupError):
                            vm.transfer_kit(GUEST, kit)
                        self.assertEqual(run.call_count, 3)
                    else:
                        self.assertEqual(
                            vm.transfer_kit(GUEST, kit),
                            DIRECTORY + "/compute-pool-provider",
                        )
                        self.assertIn("tar", run.call_args.args[0])
                    self.assertEqual(
                        run.call_args_list[1].args[0],
                        [
                            "multipass",
                            "transfer",
                            str(kit.resolve()),
                            f"{NAME}:{target}",
                        ],
                    )

    def test_rejects_untrusted_guest_path(self):
        with patch.object(vm, "invoke", return_value=DIRECTORY + "/../other") as run:
            with self.assertRaises(vm.SetupError):
                vm.transfer_kit(GUEST, Path(__file__))
            run.assert_called_once()

    @unittest.skipIf(
        os.name == "nt" and sys.version_info < (3, 13),
        "Private Windows staging requires Python 3.13",
    )
    def test_real_signature_architecture_and_tamper(self):
        with self.signed_kit() as (root, kit, pub):
            staged = vm.verify_kit(kit, pub, root / "valid", "amd64")
            self.assertEqual(kit.read_bytes(), staged.read_bytes())
            with self.assertRaisesRegex(vm.SetupError, "arm64"):
                vm.verify_kit(kit, pub, root / "wrong", "arm64")
            kit.write_bytes(kit.read_bytes() + b"changed")
            with self.assertRaisesRegex(vm.SetupError, "verification"):
                vm.verify_kit(kit, pub, root / "altered", "amd64")
            self.assertFalse((root / "altered").exists())

    def test_signed_vm_installer_without_checkout_or_guest(self):
        with self.signed_kit() as (root, kit, pub):
            folder = root / "Provider [offline]"
            folder.mkdir()
            app = folder / "prepare-provider.pyz"
            pack = [sys.executable, "-B", Path(vm.__file__).with_name("package-installer.py"),
                    "--provider", kit, "--release-key", pub, "--output"]
            digest = subprocess.check_output([*pack, app], text=True).strip()
            self.assertEqual(digest, hashlib.sha256(app.read_bytes()).hexdigest())
            self.assertEqual(digest, subprocess.check_output([*pack, root / "second.pyz"], text=True).strip())

            def check(*args, reject=None):
                result = subprocess.run(
                    [sys.executable, "-I", app, *args], cwd=folder, text=True, capture_output=True,
                    env=dict(os.environ, MULTIPASS_SERVER_ADDRESS="invalid")
                )
                if reject:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(reject, result.stderr)
                else:
                    self.assertEqual(result.returncode, 0, result.stderr)
                return result.stdout

            check("--write-lima-template")
            template = folder / "provider-mac.yaml"
            self.assertEqual(template.read_bytes(), (Path(vm.__file__).parents[1] / "deploy" / template.name).read_bytes())
            template.write_bytes(b"custom")
            check("--write-lima-template", reject=template.name)
            self.assertEqual(template.read_bytes(), b"custom")
            check("--verify-only", "amd64", reject="next to the installer")
            archive = kit.rename(folder / kit.name)
            self.assertIn("No VM contacted", check("--verify-only", "amd64"))
            check("--verify-only", "arm64", reject="arm64")
            check(NAME, reject="server override")
            archive.write_bytes(archive.read_bytes() + b"changed")
            check(NAME, reject="Checksum mismatch")

    @staticmethod
    @contextmanager
    def signed_kit():
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            release = root / "release"
            release.mkdir()
            kit = release / "compute-pool-provider-0.1.0-linux-amd64.tar.gz"
            write_kit(kit)
            key = root / "test.key"
            pub = root / "test.pub"
            subprocess.run(
                ["openssl", "genpkey", "-algorithm", "Ed25519", "-out", key], check=True
            )
            subprocess.run(
                ["openssl", "pkey", "-in", key, "-pubout", "-out", pub], check=True
            )
            digest = hashlib.sha256(kit.read_bytes()).hexdigest()
            subprocess.run(
                [
                    sys.executable,
                    Path(vm.__file__).with_name("release-manifest.py"),
                    "sign",
                    key,
                    release,
                    kit.name,
                    "--expect",
                    kit.name,
                    digest,
                ],
                check=True,
                stdout=subprocess.DEVNULL,
            )
            yield root, kit, pub


if __name__ == "__main__":
    unittest.main()
