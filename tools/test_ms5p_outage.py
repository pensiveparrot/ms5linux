"""R05 evidence and CLI checks using synthetic local stores."""
import json
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

from ms5p_outage import outage_report


class Outage(unittest.TestCase):
    def test_cli_recovery_and_expiry(self):
        raw = subprocess.check_output([sys.executable, Path(__file__).with_name("ms5p_outage.py")])
        report = json.loads(raw)
        self.assertTrue(report["simulation"])
        self.assertEqual(report["path"], ["A", "B", "C"])
        success = report["delivery"]
        self.assertEqual([(e["event"], e["sender"], e["inbox_count"]) for e in success["events"]], [
            ("disconnected", "queued", 0), ("phone_no_path", "queued", 0),
            ("cable_no_path", "queued", 0), ("relay_reopened", "relayed", 0),
            ("receipt_dropped", "relayed", 1), ("receipt_recovered", "relayed", 1),
            ("sender_confirmed", "delivered", 1)])
        self.assertEqual(success["events"][-2]["last_contact_seconds"], {"A-B": 1, "B-C": 7})
        self.assertEqual(success["events"][-1]["last_contact_seconds"], {"A-B": 8, "B-C": 7})
        self.assertEqual(success["serial_data_bytes"], 7*(128+42))
        self.assertEqual(success["cost_units"], 7)
        self.assertEqual(success["delivered_bytes"], 384)
        self.assertEqual(success["goodput_bytes_per_second"], 64)
        self.assertEqual(success["inbox_delay_seconds"], 6)
        self.assertEqual(success["confirmation_delay_seconds"], 8)
        expired = report["expiry"]
        self.assertEqual(expired["events"][-1]["sender"], "expired")
        self.assertEqual(expired["events"][-1]["last_contact_seconds"], {"A-B": 1})
        self.assertEqual(expired["serial_data_bytes"], 3*(128+42))
        self.assertEqual(expired["cost_units"], 3)
        self.assertIsNone(expired["inbox_delay_seconds"])
        self.assertIsNone(expired["confirmation_delay_seconds"])
        self.assertEqual(expired["delivered_bytes"], 0)

    def test_bounds_and_retry_jitter(self):
        for gap, size in ((1, 1), (86396, 1024)):
            with patch("ms5p_store.randint", side_effect=min):
                early = outage_report(gap, size)
            with patch("ms5p_store.randint", side_effect=max):
                late = outage_report(gap, size)
            self.assertEqual(early, late)
            self.assertEqual(early["delivery"]["confirmation_delay_seconds"], gap+3)
            self.assertEqual(early["delivery"]["serial_data_bytes"], 7*(size+42))
        for args in ((0, 1), (86397, 1), (1, 0), (1, 1025)):
            with self.assertRaises(ValueError):
                outage_report(*args)


if __name__ == "__main__":
    unittest.main()
