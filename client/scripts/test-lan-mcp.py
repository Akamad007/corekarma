"""Check the exact-address boundary in the repository's private LAN MCP launcher."""

from pathlib import Path
import runpy
import unittest

LAUNCHER = Path(__file__).resolve().parents[1] / ".agents/skills/compute-pool/scripts/lan-mcp.py"
peer_addresses = runpy.run_path(str(LAUNCHER))["peer_addresses"]


class PeerAddresses(unittest.TestCase):
    def test_large_fleet_round_trips_exact_addresses(self):
        pins = ",".join(f"10.20.{i // 254}.{1 + i % 254}" for i in range(1024))
        self.assertEqual(peer_addresses(pins), pins)
        with self.assertRaisesRegex(ValueError, "1024"):
            peer_addresses(pins + ",10.20.4.9")

    def test_rejects_excessive_input_and_invalid_entries(self):
        for value in (" " * 65_537, "", "10.20.0.1,", "10.20.0.0/16", "10.20.*.*", "8.8.8.8"):
            with self.subTest(prefix=value[:20]), self.assertRaises(ValueError):
                peer_addresses(value)


if __name__ == "__main__":
    unittest.main()
