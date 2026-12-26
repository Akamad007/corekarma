"""Offline tests of rejection paths and state. No Docker or GPU is used."""

import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "qualification", Path(__file__).with_name("qualify-nvidia.py")
)
q = importlib.util.module_from_spec(spec)
spec.loader.exec_module(q)

GPU = "GPU-00000000-0000-4000-8000-000000000001"
IMAGE = "registry.test:5000/pool/vector@sha256:" + "a" * 64
RECIPIENT = "age1" + "a" * 58
XML = f"""<nvidia_smi_log><driver_version>555.11.22</driver_version>
<gpu><uuid>{GPU}</uuid><product_name>NVIDIA L4</product_name>
<gpu_virtualization_mode><virtualization_mode>None</virtualization_mode></gpu_virtualization_mode>
<mig_mode><current_mig>N/A</current_mig><pending_mig>N/A</pending_mig></mig_mode>
<display_active>Disabled</display_active><display_mode>Disabled</display_mode>
<compute_mode>Exclusive_Process</compute_mode><temperature><gpu_temp>53 C</gpu_temp></temperature>
<utilization><gpu_util>0 %</gpu_util></utilization><processes></processes>
</gpu></nvidia_smi_log>"""


class Controls(unittest.TestCase):
    def setUp(self):
        self.enterContext(
            patch.object(
                q.subprocess, "run", side_effect=AssertionError("unexpected subprocess")
            )
        )
        self.enterContext(
            patch.object(
                q.subprocess, "Popen", side_effect=AssertionError("unexpected process")
            )
        )

    def test_no_choices_outside_signed_image(self):
        q.validate_reference(IMAGE)
        for value in (
            "local:latest",
            "--privileged",
            IMAGE + ":latest",
            "x@sha256:" + "A" * 64,
        ):
            with self.subTest(value=value), self.assertRaises(q.Rejected):
                q.validate_reference(value)
        config = {"Entrypoint": ["/work/vector-add"], "Env": ["PATH=/usr/bin"]}
        image = {"RepoDigests": [IMAGE], "Config": config}
        q.validate_image(q.VECTOR, IMAGE, image)
        for knob in (
            {"Env": ["NVIDIA_VISIBLE_DEVICES=all"]},
            {"Volumes": {"/data": {}}},
            {"Entrypoint": ["/work/embeddings"]},
            {"Cmd": ["x"]},
            {"Healthcheck": {"Test": ["x"]}},
        ):
            with self.subTest(knob=knob), self.assertRaises(q.Rejected):
                q.validate_image(q.VECTOR, IMAGE, {**image, "Config": config | knob})

    def test_runtime_and_device_pins(self):
        cpu_args = ["--platform=systrap", "--network=none"]
        runtimes = {
            "compute-pool-cpu": {"path": str(q.RUNSC), "runtimeArgs": cpu_args},
            q.RUNTIME: {"path": str(q.RUNSC), "runtimeArgs": [*cpu_args, "--nvproxy"]},
        }
        info = {
            "CgroupDriver": "cgroupfs",
            "CgroupVersion": "2",
            "CDISpecDirs": [str(q.CDI)],
            "SecurityOptions": ["name=apparmor", "name=seccomp,profile=builtin"],
            "Runtimes": runtimes,
        }
        daemon = {"runtimes": runtimes, "cdi-spec-dirs": [str(q.CDI)]}
        q.validate_engine(info, daemon)
        with self.assertRaises(q.Rejected):
            q.validate_engine(info | {"CDISpecDirs": [str(q.CDI), "/etc/cdi"]}, daemon)
        with self.assertRaises(q.Rejected):
            q.validate_engine(info | {"SecurityOptions": ["name=apparmor"]}, daemon)
        runtimes[q.RUNTIME]["runtimeArgs"].append("--extra")
        with self.assertRaises(q.Rejected):
            q.validate_engine(info, daemon)
        args = q.create_args(q.VECTOR, IMAGE, "group", GPU, RECIPIENT)
        for flag, value in (
            ("--runtime", q.RUNTIME),
            ("--network", "none"),
            ("--ipc", "none"),
            ("--device", f"nvidia.com/gpu={GPU}"),
            ("--user", "65532:65532"),
            ("--entrypoint", "/work/vector-add"),
        ):
            self.assertEqual(args[args.index(flag) + 1], value)
        self.assertIn(f"POOL_GPU_UUID={GPU}", args)
        self.assertIn("--read-only", args)
        self.assertEqual(args[-3:], [IMAGE, "1048576", "17"])
        self.assertNotIn("--privileged", args)

    def test_reject_unsafe_hardware_before_launch(self):
        with patch.object(q, "output", side_effect=[XML, b"8.9, 23040"]):
            self.assertEqual(q.inspect_device(GPU), "555.11.22")
        for old, new in (
            (GPU, "MIG-any"),
            ("L4", "other"),
            ("Disabled", "Enabled"),
            ("53 C", "78 C"),
            ("Exclusive_Process", "Prohibited"),
            ("0 %", "4 %"),
            ("N/A", "Enabled"),
            (
                "<processes>",
                "<processes><process_info><type>G</type><pid>1</pid></process_info>",
            ),
        ):
            with (
                self.subTest(old=old),
                patch.object(q, "output", return_value=XML.replace(old, new)),
                self.assertRaises(q.Rejected),
            ):
                q.inspect_device(GPU)

    def test_connector_status_on_new_drivers(self):
        old = "<display_mode>Disabled</display_mode>"
        deprecated = (
            "<display_mode>Requested functionality has been deprecated</display_mode>"
        )
        clear = "<display_attached>No</display_attached>"
        for fields in (clear, clear + deprecated, clear + old):
            with patch.object(
                q, "output", side_effect=[XML.replace(old, fields), b"8.9, 23040"]
            ):
                self.assertEqual(q.inspect_device(GPU), "555.11.22")
        for fields in (
            "",
            deprecated,
            clear + old.replace("Disabled", "Enabled"),
            old + "<display_attached>Yes</display_attached>",
            old + "<display_attached>N/A</display_attached>",
        ):
            with (
                self.subTest(fields=fields),
                patch.object(q, "output", return_value=XML.replace(old, fields)),
            ):
                with self.assertRaisesRegex(q.Rejected, "display"):
                    q.inspect_device(GPU)

    def test_rtx_requires_opt_in_matching_hardware_and_supported_compute_mode(self):
        for model, capability, mib in (
            ("GeForce RTX 4070 Ti", "8.9", 12288),
            ("GeForce RTX 5070 Ti", "12.0", 16384),
        ):
            xml = XML.replace("L4", model)
            fields = f"{capability}, {mib}".encode()
            for mode in ("Default", "Exclusive_Process"):
                probe_xml = xml.replace("Exclusive_Process", mode)
                with (
                    self.subTest(model=model, mode=mode),
                    patch.object(q, "output", side_effect=[probe_xml, fields]),
                ):
                    self.assertEqual(
                        q.inspect_device(GPU, experimental_rtx=True), "555.11.22"
                    )
            for device, values, opt_in in (
                (xml, fields, False),
                (xml, b"7.5, 16384", True),
                (xml, f"{capability}, 10240".encode(), True),
                (xml.replace("Exclusive_Process", "Prohibited"), fields, True),
                (xml.replace("Disabled", "Enabled"), fields, True),
                (xml.replace("0 %", "3 %"), fields, True),
                (xml.replace(model, model + " Laptop"), fields, True),
            ):
                with (
                    self.subTest(model=model, values=values, opt_in=opt_in),
                    patch.object(q, "output", side_effect=[device, values]),
                    self.assertRaises(q.Rejected),
                ):
                    q.inspect_device(GPU, experimental_rtx=opt_in)

    def test_shared_device_allows_desktop_and_compute_with_memory_headroom(self):
        shared = (
            XML.replace("Exclusive_Process", "Default")
            .replace("<display_active>Disabled", "<display_active>Enabled")
            .replace("<gpu_util>0 %", "<gpu_util>20 %")
            .replace(
                "<processes></processes>",
                "<fb_memory_usage><free>3687 MiB</free></fb_memory_usage>"
                "<processes><process_info><type>G</type><pid>1</pid></process_info>"
                "<process_info><type>C</type><pid>2</pid></process_info></processes>",
            )
        )
        with patch.object(q, "output", side_effect=[shared, b"8.9, 23040"]):
            self.assertEqual(q.inspect_device(GPU, shared=True), "555.11.22")
        no_room = shared.replace("3687 MiB", "3686 MiB")
        with patch.object(q, "output", return_value=no_room), self.assertRaisesRegex(
            q.Rejected, "free VRAM"
        ):
            q.inspect_device(GPU, shared=True)
        with patch.object(q, "output", side_effect=[no_room, b"8.9, 23040"]):
            self.assertEqual(q.inspect_device(GPU, idle=False, shared=True), "555.11.22")
        with patch.object(q, "output", return_value=shared), self.assertRaisesRegex(
            q.Rejected, "no attached or active display"
        ):
            q.inspect_device(GPU)
        with patch.object(q, "output", return_value=XML), self.assertRaisesRegex(
            q.Rejected, "requires NVIDIA Default"
        ):
            q.inspect_device(GPU, shared=True)

    def test_device_check_never_launches_or_grants_qualification(self):
        with (
            patch.object(q.sys, "argv", ["check", "--gpu", GPU, "--check-device-only"]),
            patch.object(q, "output", side_effect=[XML, b"8.9, 23040"]) as commands,
            patch.object(q, "qualify") as qualify,
            patch.object(q, "begin_qualification") as withdraw,
            patch.object(q, "write_record") as write,
            patch("builtins.print") as status,
        ):
            q.main()
            self.assertEqual(commands.call_count, 2)
            for call in commands.call_args_list:
                self.assertEqual(call.args[:3], ("/usr/bin/nvidia-smi", "-i", GPU))
            qualify.assert_not_called()
            withdraw.assert_not_called()
            write.assert_not_called()
            self.assertIn("unverified", status.call_args.args[0])

    def test_runtime_check_requires_an_exact_driver_entry_without_launch(self):
        with (
            patch.object(q.sys, "argv", ["check", "--gpu", GPU, "--check-runtime-only"]),
            patch.object(q, "inspect_device", return_value="595.112.07"),
            patch.object(q, "trusted", return_value=q.RUNSC) as trusted,
            patch.object(q, "output", side_effect=[b"595.112.070\n", b"595.112.07\n"]) as run,
            patch.object(q, "qualify") as qualify,
            patch.object(q, "write_record") as write,
            patch("builtins.print") as status,
        ):
            with self.assertRaisesRegex(SystemExit, "driver absent from nvproxy support list"):
                q.main()
            status.assert_not_called()
            q.main()
            self.assertEqual(run.call_count, 2)
            run.assert_called_with(str(q.RUNSC), "nvproxy", "list-supported-drivers")
            trusted.assert_called_with(q.RUNSC)
            qualify.assert_not_called()
            write.assert_not_called()
            self.assertIn("CUDA execution remain unverified", status.call_args.args[0])

    def test_two_cards_keep_separate_records_across_failed_requalification(self):
        other = "GPU-00000000-0000-4000-8000-000000000002"
        args = argparse.Namespace(
            gpu=GPU, vector=IMAGE, embeddings=None, embedding_sha256=None
        )
        with (
            tempfile.TemporaryDirectory() as temp,
            patch.object(q, "ROOT", Path(temp)),
            patch.object(q, "LOCKS", Path(temp) / "locks"),
            patch.object(q, "trusted", side_effect=lambda p: p),
            patch.object(q, "collect_evidence") as collect,
        ):
            directory = Path(temp) / "nvidia-qualification"
            first = directory / f"{GPU}.json"
            second = directory / f"{other}.json"
            for device in (GPU, other):
                args.gpu = device
                collect.return_value = {"uuid": device}
                q.qualify(args)
            self.assertEqual(directory.stat().st_mode & 0o777, 0o700)
            self.assertEqual(first.stat().st_mode & 0o777, 0o600)
            self.assertEqual(json.loads(first.read_bytes()), {"uuid": GPU})
            self.assertEqual(json.loads(second.read_bytes()), {"uuid": other})

            args.gpu = GPU
            with q.lock(GPU), self.assertRaises(BlockingIOError):
                q.qualify(args)
            self.assertTrue(first.exists())

            def fail_probe(*_):
                self.assertFalse(first.exists())
                with self.assertRaises(BlockingIOError), q.lock(GPU):
                    self.fail("probe ran without the device lock")
                raise q.Rejected("probe failed")

            collect.side_effect = fail_probe
            with self.assertRaisesRegex(q.Rejected, "probe failed"):
                q.qualify(args)
            self.assertEqual(list(directory.iterdir()), [second])
            self.assertEqual(json.loads(second.read_bytes()), {"uuid": other})

            collect.side_effect = None
            collect.return_value = {"uuid": GPU}
            with (
                patch.object(q.os, "replace", side_effect=OSError("write failed")),
                self.assertRaisesRegex(OSError, "write failed"),
            ):
                q.qualify(args)
            self.assertEqual(list(directory.iterdir()), [second])

    def test_qualification_rejects_unsafe_paths(self):
        with (
            tempfile.TemporaryDirectory() as temp,
            patch.object(q, "ROOT", Path(temp)),
            patch.object(q, "trusted", side_effect=lambda p: p),
        ):
            directory = Path(temp) / "nvidia-qualification"
            with self.assertRaises((ValueError, q.Rejected)):
                q.begin_qualification(f"../{GPU}")
            self.assertFalse(directory.exists())
            directory.symlink_to(Path(temp), target_is_directory=True)
            with self.assertRaises(q.Rejected):
                q.begin_qualification(GPU)
            directory.unlink()
            directory.mkdir()
            directory.chmod(0o755)
            with self.assertRaises(q.Rejected):
                q.begin_qualification(GPU)
            directory.chmod(0o700)
            link = directory / f"{GPU}.json"
            link.symlink_to(directory / "another-card.json")
            with self.assertRaises(q.Rejected):
                q.begin_qualification(GPU)
            self.assertTrue(link.is_symlink())

    def test_unowned_assignment_fails_before_lock(self):
        for value in (
            "all",
            "GPU-00000000-0000-0000-0000-000000000000",
            GPU.upper().replace("GPU", "MIG"),
        ):
            with self.assertRaises((q.Rejected, ValueError)):
                q.qualify(argparse.Namespace(gpu=value))

    def test_lock_and_unreconciled_restart(self):
        with (
            tempfile.TemporaryDirectory() as temp,
            patch.object(q, "trusted", lambda p: p),
        ):
            root = Path(temp)
            self.enterContext(patch.object(q, "LOCKS", root / "locks"))
            self.enterContext(patch.object(q, "GROUPS", root))
            with q.lock(GPU) as state:
                with self.assertRaises(BlockingIOError), q.lock(GPU):
                    self.fail("second simultaneous reservation")
                (root / "cp-old").mkdir()
                q.write_record(state, {"Running": "cp-old"})
                with (
                    patch.object(q, "uptime_ms", return_value=10000),
                    self.assertRaises(q.Rejected),
                ):
                    q.cooldown(state)
                (root / "cp-old").rmdir()
                with (
                    patch.object(q, "uptime_ms", side_effect=[10000, 15010]),
                    patch.object(q.time, "sleep") as wait,
                ):
                    q.cooldown(state)
                wait.assert_called_once_with(5.01)
                self.assertEqual(json.loads(state.read_bytes()), {"Finished": 10000})
                with (
                    patch.object(q, "uptime_ms", return_value=9999),
                    self.assertRaises(q.Rejected),
                ):
                    q.cooldown(state)

    def test_lost_cleanup_keeps_guard_record_and_targets_only_created_container(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            state = root / "state.json"
            identity = "f" * 64
            with (
                patch.object(q, "GROUPS", root),
                patch.object(q, "inspect_device"),
                patch.object(q, "cpu_usage", return_value=0),
                patch.object(
                    q, "docker", side_effect=[identity, q.Rejected("unconfirmed")]
                ) as docker,
                patch.object(
                    q, "execute", side_effect=q.Rejected("interrupted")
                ) as execute,
                self.assertRaisesRegex(q.Rejected, "unconfirmed"),
            ):
                q.probe(state, GPU, q.VECTOR, IMAGE, RECIPIENT, experimental_rtx=True)
            self.assertTrue(execute.call_args.kwargs["experimental_rtx"])
            self.assertEqual(
                docker.call_args.args, ("rm", "--force", "--volumes", identity)
            )
            self.assertTrue((root / json.loads(state.read_bytes())["Running"]).is_dir())

    def test_exact_result_verification(self):
        result = b'{"elements":1048576,"sum":1099526307840,"device":"cuda"}'
        q.verify(q.VECTOR, result, None)
        with self.assertRaises(q.Rejected):
            q.verify(q.VECTOR, result.replace(b"840", b"841"), None)
        with self.assertRaises(q.Rejected):
            q.verify(q.EMBEDDINGS, b"changed", hashlib.sha256(b"reviewed").hexdigest())


if __name__ == "__main__":
    unittest.main()
