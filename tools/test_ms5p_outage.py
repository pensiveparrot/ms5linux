"""R05 evidence and CLI checks using synthetic local stores."""
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from ms5p import data_frames
from ms5p_outage import MID, _interrupt, outage_report
from ms5p_store import SECOND, Store


class Outage(unittest.TestCase):
    def test_cli_recovery_and_expiry(self):
        raw = subprocess.check_output([sys.executable, Path(__file__).with_name("ms5p_outage.py")])
        report = json.loads(raw)
        self.assertTrue(report["simulation"])
        self.assertEqual(report["path"], ["A", "B", "C"])
        success = report["delivery"]
        self.assertEqual([(e["event"], e["sender"], e["inbox_count"]) for e in success["events"]], [
            ("disconnected", "queued", 0), ("phone_no_path", "queued", 0),
            ("cable_no_path", "queued", 0), ("partial_recovered", "queued", 0),
            ("relay_reopened", "relayed", 0),
            ("receipt_dropped", "relayed", 1), ("receipt_recovered", "relayed", 1),
            ("sender_confirmed", "delivered", 1)])
        for trial in (success, report["expiry"]):
            self.assertEqual(trial["relay_process_exits"], 2)
            self.assertEqual(trial["events"][3]["relay"], "partial")
            self.assertEqual(trial["events"][4]["relay"], "queued")
        self.assertEqual(success["events"][-2]["last_contact_seconds"], {"A-B": 1, "B-C": 7})
        self.assertEqual(success["events"][-1]["last_contact_seconds"], {"A-B": 8, "B-C": 7})
        self.assertEqual(success["recipient_process_exits"], 1)
        self.assertEqual(report["expiry"]["recipient_process_exits"], 0)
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

    def test_exit_before_final_admission_commit(self):
        frames = data_frames(b"abcdef", MID, 1, 0, 60, 2)
        records = [frame.encode(2, serial=True) for frame in frames]
        with TemporaryDirectory() as folder:
            path = Path(folder)/"B"
            _interrupt(folder, "B", 1, 2, records[:2], complete=False)
            # Stop after the final state update but before accept commits it.
            script = """
import os, sys
from ms5p_outage import Store, _receive
Store._notice = lambda self, row: os._exit(43)
_receive(sys.argv[1], "B", 2, 2, 1)
"""
            result = subprocess.run([sys.executable, "-c", script, path], input=records[2],
                                    cwd=Path(__file__).parent, timeout=30)
            self.assertEqual(result.returncode, 43)
            b = Store(path, "B", "simulation", relay=True, clock=lambda: 3*SECOND)
            try:
                self.assertEqual(b.missing("A", MID), [2])
                self.assertIsNone(b.notice("A", MID))
                self.assertEqual(b.pending(), [])
            finally:
                b.close()
            _interrupt(folder, "B", 4, 2, records[2:], complete=True)
            b = Store(path, "B", "simulation", relay=True, clock=lambda: 5*SECOND)
            try:
                self.assertEqual(b.notice("A", MID).kind, "custody")
                self.assertEqual(b.pending(), [("A", MID)])
            finally:
                b.close()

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
