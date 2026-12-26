"""Exercise the Ubuntu lab check without a hypervisor or a Windows image."""

import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "lab", Path(__file__).with_name("check-windows-vm.py")
)
lab = importlib.util.module_from_spec(spec)
spec.loader.exec_module(lab)


class WindowsLabTests(unittest.TestCase):
    def test_host_scope(self):
        with (
            patch.object(lab.platform, "machine", return_value="arm64"),
            patch.object(lab, "kvm_status") as kvm,
        ):
            self.assertFalse(lab.inspect_host()["passed"])
            kvm.assert_not_called()

    def test_distinguishes_missing_and_inaccessible_devices(self):
        for error, expected in (
            (PermissionError(), "permission denied"),
            (FileNotFoundError(), "device missing"),
            (OSError(), "API unavailable"),
        ):
            with patch.object(os, "open", side_effect=error):
                self.assertIn(expected, lab.kvm_status())

    def test_closes_device_on_success_and_error(self):
        import fcntl

        for value, expected in (
            (12, "available"),
            (11, "unsupported"),
            (OSError(), "API unavailable"),
        ):
            with (
                patch.object(os, "open", return_value=42),
                patch.object(os, "fstat", return_value=os.stat("/dev/null")),
                patch.object(fcntl, "ioctl", side_effect=[value]) as query,
                patch.object(os, "close") as close,
            ):
                self.assertIn(expected, lab.kvm_status())
                query.assert_called_once_with(42, lab.KVM_GET_API_VERSION)
                close.assert_called_once_with(42)

    def test_direct_vm_checks_do_not_require_nested_virtualization(self):
        with (
            tempfile.TemporaryDirectory() as work,
            patch.object(lab.sys, "platform", "linux"),
            patch.object(lab.platform, "machine", return_value="x86_64"),
            patch.object(lab.shutil, "which", side_effect=lambda name: name),
            patch.object(lab, "kvm_status", return_value="available") as kvm,
        ):
            root = Path(work)
            flag = root / "kvm_amd/parameters/nested"
            flag.parent.mkdir(parents=True)
            (root / "OVMF_CODE_4M.ms.fd").touch()
            (root / "OVMF_VARS.ms.fd").touch()
            self.assertFalse(lab.inspect_host(root, root)["passed"])
            (root / "OVMF_VARS_4M.ms.fd").touch()
            for value, expected in (
                ("0", "disabled"),
                ("Y", "enabled"),
                ("?", "unknown"),
            ):
                flag.write_text(value)
                result = lab.inspect_host(root, root)
                self.assertTrue(result["passed"])
                self.assertEqual(result["nested_virtualization"], expected)
            with patch.object(
                lab.shutil, "which", side_effect=lambda name: name != "swtpm"
            ):
                result = lab.inspect_host(root, root)
                self.assertFalse(result["passed"])
                self.assertEqual(result["missing_tools"], ["swtpm"])
            kvm.return_value = "permission denied"
            self.assertFalse(lab.inspect_host(root, root)["passed"])


if __name__ == "__main__":
    unittest.main()
