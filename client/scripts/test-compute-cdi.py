"""Offline checks. The toolkit parser and encrypted launch need a Linux host."""

import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch
import uuid


spec = importlib.util.spec_from_file_location(
    "cdi", Path(__file__).with_name("compute-cdi.py")
)
cdi = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cdi)
DRIVER = "595.112.07"


def node(name, minor):
    return {"path": "/dev/" + name, "major": 195, "minor": minor}


class ComputeCDI(unittest.TestCase):
    def setUp(self):
        self.inventory = {f"GPU-{uuid.uuid4()}": (i, DRIVER) for i in range(2)}
        self.shared = {
            "env": ["UNREVIEWED=value"],
            "hooks": [{"path": "/unreviewed"}],
            "deviceNodes": [
                node("nvidiactl", 255),
                node("nvidia-uvm", 0),
                node("nvidia-modeset", 254),
            ],
            "mounts": [{"hostPath": "/unreviewed"}]
            + [
                {"hostPath": f"/usr/lib/x86_64-linux-gnu/lib{lib}.so.{DRIVER}"}
                for lib in (
                    "cuda",
                    "nvidia-ml",
                    "nvidia-ptxjitcompiler",
                    "nvidia-gpucomp",
                    "nvidia-nvvm",
                )
            ],
        }
        self.source = {
            "kind": "nvidia.com/gpu",
            "containerEdits": self.shared,
            "devices": [
                {
                    "name": name,
                    "containerEdits": {
                        "deviceNodes": [node(f"nvidia{i}", i), node("dri/card0", 0)],
                        "additionalGids": [44],
                        "hooks": [{"path": "/unreviewed"}],
                    },
                }
                for name, (i, _) in self.inventory.items()
            ],
        }
        nodes = self.shared["deviceNodes"] + [node(f"nvidia{i}", i) for i in range(2)]
        self.numbers = {n["path"]: (n["major"], n["minor"]) for n in nodes}

    def render(self):
        with (
            patch.object(cdi, "device", self.numbers.__getitem__),
            patch.object(cdi, "library"),
        ):
            return cdi.compute_spec(self.source, self.inventory)

    def test_no_graphics_hooks_groups_or_unapproved_mounts(self):
        result = self.render()
        common = result["containerEdits"]
        self.assertEqual(set(common), {"deviceNodes", "mounts"})
        self.assertEqual(
            [n["path"] for n in common["deviceNodes"]],
            ["/dev/nvidiactl", "/dev/nvidia-uvm"],
        )
        self.assertEqual(len(common["mounts"]), 5)
        for mount in common["mounts"]:
            self.assertTrue(
                mount["containerPath"].startswith("/usr/local/nvidia/lib64/")
            )
            self.assertIn("ro", mount["options"])
        for entry in result["devices"]:
            minor, _ = self.inventory[entry["name"]]
            self.assertEqual(
                entry["containerEdits"],
                {"deviceNodes": [{"path": f"/dev/nvidia{minor}", "permissions": "rw"}]},
            )

    def test_all_devices_alias_rejected(self):
        self.source["devices"].append({"name": "all"})
        with self.assertRaises(ValueError):
            self.render()

    def test_device_renumbered(self):
        self.numbers["/dev/nvidia0"] = (195, 1)
        with self.assertRaises(ValueError):
            self.render()

    def test_device_alias(self):
        self.inventory[next(iter(self.inventory))] = (1, DRIVER)
        with self.assertRaises(ValueError):
            self.render()

    def test_unexpected_driver(self):
        self.shared["mounts"][1]["hostPath"] = "/usr/lib/x86_64-linux-gnu/libcuda.so.0"
        with self.assertRaises(ValueError):
            self.render()


if __name__ == "__main__":
    unittest.main()
