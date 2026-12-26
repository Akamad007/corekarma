#!/usr/bin/env python3
"""Test private CI handoff and native-kit smoke gates with local fixtures."""

import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile

from desktop_kit import EXECUTABLES, IMAGES, INSTALL_FILES, PREFIX


SCRIPTS = Path(__file__).resolve().parent
CLIENT = SCRIPTS.parent


class PrivateQualification(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.env = dict(os.environ, POOL_OFFLINE_RELEASE_ROOT=str(self.root),
                        COMPUTE_POOL_DISPOSABLE="yes", POOL_EXPECTED_BUILD_ARCH="amd64",
                        POOL_PEER_LAN_IP="", TMPDIR=temp.name)
        self.stage_id = "504-1-" + "ab" * 20

    def call(self, *argv):
        return subprocess.run(argv, env=self.env, capture_output=True, text=True,
                              timeout=10, check=False)

    def stage(self, operation, stage_id=None):
        return self.call(sys.executable, SCRIPTS / "offline-stage.py", operation,
                         stage_id or self.stage_id)

    def test_new_stage_is_unique_and_available_to_subsequent_native_jobs(self):
        self.assertNotEqual(self.stage("path").returncode, 0)
        reserved = self.stage("create")
        self.assertEqual(reserved.returncode, 0, reserved.stderr)
        path = Path(reserved.stdout.strip())
        self.assertEqual(path, self.root / self.stage_id)
        self.assertEqual(path.stat().st_mode & 0o777, 0o700)
        self.assertEqual(self.stage("path").stdout, reserved.stdout)
        self.assertNotEqual(self.stage("create").returncode, 0)
        self.assertNotEqual(self.stage("path", self.stage_id.replace("-1-", "-2-")).returncode, 0)

    def test_refuses_insecure_or_swapped_staging_directory(self):
        self.assertNotEqual(self.stage("create", "../escape").returncode, 0)
        (self.root / self.stage_id).symlink_to(self.root, target_is_directory=True)
        self.assertNotEqual(self.stage("path").returncode, 0)
        self.root.chmod(0o755)
        self.assertNotEqual(self.stage("create", "505-1-" + "ab" * 20).returncode, 0)

    def fake_tool(self, name, body):
        path = self.root / name
        path.write_text("#!/bin/sh\nset -eu\n" + body)
        path.chmod(0o700)

    def test_build_checks_runner_label_before_compiling(self):
        self.env.update(PATH=str(self.root) + os.pathsep + self.env["PATH"],
                        CALLS=str(self.root / "calls"))
        self.fake_tool("docker", """
echo "$*" >> "$CALLS"
if [ "$1" = context ]; then echo unix:///tmp/fixture.sock; exit; fi
if [ "$3" = info ]; then echo linux/aarch64; exit; fi
exit 9
""")
        result = self.call("sh", SCRIPTS / "build-offline-image.sh", "desktop", self.root / "images")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("requires amd64", result.stderr)
        self.assertNotIn("buildx", (self.root / "calls").read_text())

    def test_desktop_kit_checks_digest_before_launch(self):
        path = self.root / "kit.zip"
        image = f"{IMAGES}client-linux-amd64"
        files = (*INSTALL_FILES, f"{IMAGES}SHA256SUMS", f"{image}.tar.gz", f"{image}.ids")
        with zipfile.ZipFile(path, "w") as kit:
            for name in files:
                info = zipfile.ZipInfo(PREFIX + name)
                executable = name in EXECUTABLES
                info.external_attr = (0o100755 if executable else 0o100644) << 16
                kit.writestr(info, "#!/bin/sh\nexit 88\n" if executable else "test file\n")
        wrong = self.call("sh", SCRIPTS / "check-desktop-kit.sh", path, "a" * 64)
        self.assertNotEqual(wrong.returncode, 0)
        self.assertIn("checksum mismatch", wrong.stderr.lower())
        unpacked = self.root / "extracted"
        unpacked.mkdir()
        fixture = self.desktop_probe().extract_kit(
            path, unpacked, hashlib.sha256(path.read_bytes()).hexdigest(), arch="amd64",
        )
        self.assertTrue(os.access(fixture / "Start Compute Pool.command", os.X_OK))
        self.assertTrue(os.access(fixture / "start.sh", os.X_OK))

    def test_provider_probe_checks_packager_digest_before_running_kit(self):
        source = self.root / "stage-provider-agent.sh"
        source.write_text("#!/bin/sh\ntouch \"$PROBE_MARKER\"\nexit 23\n")
        source.chmod(0o700)
        kit = self.root / "candidate.tar.gz"
        marker = self.root / "stage-invoked"
        self.env["PROBE_MARKER"] = str(marker)
        with tarfile.open(kit, "w:gz") as archive:
            archive.add(source, arcname="compute-pool-provider/stage-provider-agent.sh")
        check = ["sh", SCRIPTS / "check-provider-kit.sh", kit]
        self.env.pop("POOL_EXPECTED_BUILD_ARCH", None)
        if sys.platform != "linux":
            check = [sys.executable, SCRIPTS / "check-provider-kit.py", kit]
        mismatch = self.call(*check, "0" * 64)
        self.assertNotEqual(mismatch.returncode, 0)
        self.assertIn("checksum mismatch", mismatch.stderr)
        self.assertFalse(marker.exists())
        verified = self.call(*check, hashlib.sha256(kit.read_bytes()).hexdigest())
        self.assertNotEqual(verified.returncode, 0)
        self.assertIn("provider kit header", verified.stderr)
        self.assertFalse(marker.exists())

    @staticmethod
    def desktop_probe():
        spec = importlib.util.spec_from_file_location("desktop_kit", SCRIPTS / "check-desktop-kit.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        return module

    def test_desktop_probe_gates_running_platform_and_cleans_its_project(self):
        probe = self.desktop_probe()
        first, second = "0" * 64, "1" * 64
        packaged_id = "sha256:" + "b" * 64
        kit = self.root / "Compute Pool"
        images = kit / "dist/docker"
        images.mkdir(parents=True)
        (images / "client-linux-amd64.ids").write_text(packaged_id + "\n")
        archive = images / "client-linux-amd64.tar.gz"
        archive.write_bytes(b"synthetic disk image")

        for reported, succeeds in [("linux/amd64", True), ("linux/arm64", False)]:
            with self.subTest(platform=reported):
                # Synthetic commands verify orchestration only. Private native runners exercise Docker.
                codes = iter((first, second))
                env = {}

                def respond(cmd, env, cwd, label, **kwargs):
                    if label == "Reading the local Docker engine platform":
                        return "linux/amd64"
                    project = env["COMPOSE_PROJECT_NAME"]
                    if label == "Native kit launcher":
                        self.assertEqual(archive.read_bytes(), b"synthetic disk image")
                        return f"Client dashboard: {probe.ORIGIN}/\nClient unlock code: {next(codes)}"
                    return {
                        "Locating the launched client": "a" * 64,
                        "Reading image ID": packaged_id,
                        "Reading packaged image platform": reported,
                        "Checking installed paired MCP entry point": "--jobs",
                        "Checking the published port": "127.0.0.1:8787",
                        "Reading desktop mounts": json.dumps([{"Destination": "/state", "Type": "volume",
                                                                "RW": True, "Name": project + "_peer"}]),
                        "Checking peer volume ownership": json.dumps({"com.docker.compose.project": project,
                                                                     "com.docker.compose.volume": "peer"}),
                        "Stopping the client via the kit launcher": "",
                        "Checking the stopped client": "",
                        "Inspecting the stopped client": "exited",
                        "Removing the client via the kit launcher": "",
                        "Checking the removed client": "",
                        "Checking the retained peer volume": "",
                        "Creating the other service": "c" * 64,
                        "Checking the other service": "c" * 64,
                        "Removing the fixture container": "",
                        "Cleaning the isolated test project": "",
                    }[label]

                with (mock.patch("builtins.print"),
                      mock.patch.object(probe, "native_architecture", return_value="amd64"),
                      mock.patch.object(probe.socket, "socket"),
                      mock.patch.object(probe, "local_engine", return_value=["docker", "--host", "unix:///tmp/fixture.sock"]),
                      mock.patch.object(probe, "run", side_effect=respond) as run,
                      mock.patch.object(probe, "peer_fingerprints", return_value={}) as fingerprints,
                      mock.patch.object(probe, "request", return_value=(None, b'id="setup-title"')) as request,
                      mock.patch.object(probe, "check_session", return_value="fixture-cookie") as check_session):
                    if succeeds:
                        probe.qualify(env, kit, "amd64")
                        self.assertEqual(fingerprints.call_count, 2)
                        self.assertEqual(check_session.call_args_list, [mock.call(first), mock.call(second)])
                        request.assert_any_call("/session-ready", 401, cookie="fixture-cookie")
                        request.assert_any_call("/unlock-client", 401, code=first)
                    else:
                        with self.assertRaisesRegex(ValueError, "uses linux/arm64"):
                            probe.qualify(env, kit, "amd64")
                self.assertRegex(env["COMPOSE_PROJECT_NAME"], r"^pool-desktop-check-[0-9a-f]{16}$")
                self.assertEqual(run.call_args.args[0], ["docker", "--host", "unix:///tmp/fixture.sock",
                                                       "compose", "-f", "compose.yaml", "down", "--volumes"])


    def test_upgrade_keeps_project_volume_and_rotates_credentials(self):
        probe = self.desktop_probe()
        previous = self.root / "previous release" / "Compute Pool"
        current = self.root / "current release" / "Compute Pool"
        for kit in (previous, current):
            (kit / "dist/docker").mkdir(parents=True)
            (kit / "dist/docker/client-linux-amd64.tar.gz").write_bytes(b"synthetic disk image")
        old_image = "sha256:" + "1" * 64
        new_image = "sha256:" + "2" * 64
        for scenario, error in [(None, None), ("same image", "same image"), ("foreign", "belong"),
                                ("changed volume", "changed the peer volume"), ("lost data", "lost the saved"),
                                ("replace peer", "Upgrade changed the peer"),
                                ("replace recipient", "Upgrade changed the peer"),
                                ("restart replaces recipient", "Restart changed the peer"),
                                ("still running", "still running after Stop"),
                                ("stop removed container", "Stop did not retain"),
                                ("not removed", "still exists after Remove"),
                                ("pruned sibling", "removed another service")]:
            with self.subTest(scenario=scenario):
                env, stored, cleaned, launched = {}, {}, [], []
                current_image = old_image if scenario == "same image" else new_image
                for kit, image in ((previous, old_image), (current, current_image)):
                    (kit / "dist/docker/client-linux-amd64.ids").write_text(image + "\n")

                def run(cmd, env, cwd, label, **kwargs):
                    if label == "Reading the local Docker engine platform":
                        return "linux/amd64"
                    project = env["COMPOSE_PROJECT_NAME"]
                    source = cwd == previous
                    volume = project + ("_empty" if not source and scenario == "changed volume" else "_peer")
                    archive = cwd / "dist/docker/client-linux-amd64.tar.gz"
                    if label == "Native kit launcher":
                        self.assertEqual(archive.read_bytes(), b"synthetic disk image")
                        launched.append(cwd)
                        self.assertEqual(env.get("COMPOSE_REMOVE_ORPHANS"), "1" if len(launched) == 3 else None)
                        code = str(len(launched)) * 64
                        return f"Client dashboard: {probe.ORIGIN}/\nClient unlock code: {code}"
                    if label == "Locating the launched client":
                        return ("a" if source else "b") * 64
                    if label == "Reading image ID":
                        return old_image if source else current_image
                    if label == "Reading packaged image platform":
                        return "linux/amd64"
                    if label == "Reading desktop mounts":
                        return json.dumps([{"Destination": "/state", "Type": "volume", "RW": True, "Name": volume}])
                    if label == "Checking peer volume ownership":
                        owner = "unrelated" if scenario == "foreign" else project
                        return json.dumps({"com.docker.compose.project": owner, "com.docker.compose.volume": "peer"})
                    if label in ("Reading public peer.pub", "Reading public recipient.pub"):
                        name = label.split()[-1]
                        self.assertEqual(cmd[-3:-1], ["cp", f"client:/state/peer/{name}"])
                        peer = b"2" if not source and scenario == "replace peer" else b"1"
                        changed = (not source and scenario == "replace recipient"
                                   or len(launched) == 3 and scenario == "restart replaces recipient")
                        recipient = b"p" if changed else b"q"
                        data = peer * 64 if name == "peer.pub" else b"age1" + recipient * 58
                        Path(cmd[-1]).write_bytes(data)
                        return ""
                    if label == "Writing synthetic peer-volume marker":
                        stored[cmd[-1].split(":", 1)[1]] = Path(cmd[-2]).read_bytes()
                    elif label == "Reading peer-volume marker after upgrade":
                        marker = stored[cmd[-2].split(":", 1)[1]]
                        Path(cmd[-1]).write_bytes(b"x" if scenario == "lost data" else marker)
                    elif label == "Checking installed paired MCP entry point":
                        return "--jobs"
                    elif label == "Checking the published port":
                        return "127.0.0.1:8787"
                    elif label in ("Stopping the client via the kit launcher", "Removing the client via the kit launcher"):
                        self.assertEqual(cmd[-1], "stop" if label.startswith("Stopping") else "remove")
                        self.assertFalse(archive.exists(), "Lifecycle commands must work with the offline image absent")
                    elif label == "Checking the stopped client":
                        return "b" * 64 if scenario == "still running" else ""
                    elif label == "Inspecting the stopped client":
                        return "" if scenario == "stop removed container" else "exited"
                    elif label == "Checking the removed client":
                        return "b" * 64 if scenario == "not removed" else ""
                    elif label == "Checking the retained peer volume":
                        self.assertEqual(cmd[-3:], ["volume", "inspect", volume])
                    elif label == "Creating the other service":
                        self.assertIn(f"com.docker.compose.project={project}", cmd)
                        self.assertEqual(cmd[-1], current_image)
                        return "c" * 64
                    elif label == "Checking the other service":
                        self.assertEqual(cmd[-1], "id=" + "c" * 64)
                        return "" if scenario == "pruned sibling" else "c" * 64
                    elif label == "Removing the fixture container":
                        self.assertNotEqual(scenario, "pruned sibling")
                        self.assertEqual(cmd[-2:], ["rm", "c" * 64])
                    elif label == "Finding volumes created by the upgrade test":
                        self.assertIn("label=com.docker.compose.project=" + project, cmd)
                        return project + "_peer"
                    elif label == "Removing the isolated upgrade volumes":
                        cleaned.extend(cmd[cmd.index("rm")+1:])
                    return ""

                with (mock.patch("builtins.print"), mock.patch.object(probe, "native_architecture", return_value="amd64"),
                      mock.patch.object(probe.socket, "socket"), mock.patch.object(probe, "local_engine", return_value=["docker"]),
                      mock.patch.object(probe, "run", side_effect=run),
                      mock.patch.object(probe, "request", return_value=(None, b'id="setup-title"')) as request,
                      mock.patch.object(probe, "check_session", side_effect=lambda code: "cookie-" + code)):
                    if error:
                        with self.assertRaisesRegex(ValueError, error):
                            probe.qualify(env, current, "amd64", previous)
                    else:
                        probe.qualify(env, current, "amd64", previous)
                        self.assertEqual(launched, [previous, current, current])
                        request.assert_any_call("/session-ready", 401, cookie="cookie-" + "1"*64)
                        request.assert_any_call("/unlock-client", 401, code="1"*64)
                if scenario == "same image":
                    self.assertEqual(launched, [])
                    self.assertEqual(cleaned, [])
                else:
                    self.assertEqual(cleaned, [env["COMPOSE_PROJECT_NAME"] + "_peer"])
                self.assertEqual((current / "dist/docker/client-linux-amd64.tar.gz").read_bytes(),
                                 b"synthetic disk image")
                if scenario == "foreign":
                    self.assertFalse(stored)

    def test_upgrade_requires_two_trusted_digests(self):
        command = [sys.executable, SCRIPTS / "check-desktop-kit.py", "current.zip", "b"*64]
        for arguments in [("--previous-kit", "old.zip"), ("--previous-sha256", "a"*64),
                          ("--previous-kit", "old.zip", "--previous-sha256", "invalid")]:
            result = self.call(*command, *arguments)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("both trusted SHA-256 digests", result.stderr)

    def test_fresh_install_requires_trusted_digest_before_reading_archive(self):
        command = [sys.executable, SCRIPTS / "check-desktop-kit.py", "nonexistent.zip"]
        for arguments, message in [((), "expected_sha256"), (("bad",), "trusted lowercase SHA-256")]:
            with self.subTest(arguments=arguments):
                result = self.call(*command, *arguments)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
                self.assertNotIn("No such file", result.stderr)


if __name__ == "__main__":
    unittest.main()
