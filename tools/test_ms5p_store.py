"""R05 offline custody drills. All identities, protected bytes and notices are synthetic."""
from dataclasses import replace
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from ms5p import Frame
from ms5p_store import Message, Notice, SECOND, Store

MID = bytes(range(16))
DATA = Message("A", "C", Frame(4, MID, 2, 1, 0, 1, 60, b"\xa5\x00\xff"))


class Custody(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.now = 0

    def node(self, name, epoch="boot1", **options):
        store = Store(self.root/name, name, epoch, clock=lambda: self.now, **options)
        self.addCleanup(store.close)
        return store

    def test_outage_restart_and_lost_receipt(self):
        a, b, c = self.node("A"), self.node("B", relay=True), self.node("C")
        self.assertIsNone(a.accept(DATA))
        self.assertEqual(a.status("A", MID), "queued")
        self.assertIsNone(a.notice("A", MID))
        self.now = 3*SECOND
        first = a.outgoing("A", MID)
        self.assertEqual((first.frame.hops, first.frame.lifetime), (1, 57))
        custody = b.accept(first)
        a.acknowledge(custody)
        self.assertEqual(a.status("A", MID), "relayed")
        self.assertEqual(c.inbox(), [])
        b.close()
        self.now += 5*SECOND
        b = self.node("B", relay=True)
        self.assertEqual(b.notice("A", MID), custody)
        self.assertEqual(b.pending(), [("A", MID)])
        second = b.outgoing(*b.pending()[0])
        self.assertEqual((second.frame.hops, second.frame.lifetime), (0, 52))
        dropped = c.accept(second)
        self.assertEqual(a.status("A", MID), "relayed")
        self.assertEqual(b.status("A", MID), "queued")
        c.close()
        self.now += SECOND
        c = self.node("C")
        retry = b.outgoing("A", MID)
        self.assertEqual(retry.frame.lifetime, 51)
        receipt = c.accept(retry)
        self.assertEqual(dropped, receipt)
        self.assertEqual(c.inbox(), [second])
        b.acknowledge(receipt)
        self.assertEqual(a.status("A", MID), "relayed")
        b.close()
        b = self.node("B", relay=True)
        a.acknowledge(b.notice("A", MID))
        a.acknowledge(custody)
        self.assertEqual(a.status("A", MID), "delivered")
        self.assertEqual(a.pending(), [])
        self.assertEqual(b.pending(), [])
        self.assertIsNone(a.outgoing("A", MID))
        self.assertIsNone(b.outgoing("A", MID))

    def test_expiry_and_unknown_clock(self):
        a, b, c = self.node("A"), self.node("B", relay=True), self.node("C")
        a.accept(DATA)
        b.accept(a.outgoing("A", MID))
        self.now = 59*SECOND
        b.accept(DATA)  # A duplicate cannot refresh the deadline.
        self.now += SECOND
        self.assertIsNone(b.outgoing("A", MID))
        self.assertIsNone(b.notice("A", MID))
        self.assertEqual(b.status("A", MID), "expired")
        self.assertEqual(c.inbox(), [])
        self.now = 0
        with self.assertRaisesRegex(ValueError, "clock"):
            b.outgoing("A", MID)
        reopened = self.node("A", "boot2")
        self.assertEqual(reopened.status("A", MID), "expired")
        with self.assertRaisesRegex(ValueError, "clock"):
            a.outgoing("A", MID)

    def test_limits_conflicts_and_relay_consent(self):
        b = self.node("B")
        with self.assertRaisesRegex(ValueError, "disabled"):
            b.accept(DATA)
        b = self.node("B", relay=True)
        for change in (dict(hops=0), dict(kind=6), dict(count=2), dict(lifetime=0)):
            with self.assertRaises(ValueError):
                b.accept(replace(DATA, frame=replace(DATA.frame, **change)))
        notice = b.accept(DATA)
        self.assertEqual(b.accept(DATA), notice)
        for change in (dict(destination="Z"), dict(frame=replace(DATA.frame, payload=b"x"))):
            with self.assertRaisesRegex(ValueError, "conflicting"):
                b.accept(replace(DATA, **change))
        with self.assertRaisesRegex(ValueError, "limit"):
            b.outgoing("A", MID, limit=2)
        self.assertEqual(b.outgoing("A", MID).frame.payload, DATA.frame.payload)
        offline = self.node("B")
        self.assertIsNone(offline.outgoing("A", MID))
        self.assertEqual(offline.pending(), [])
        with self.assertRaisesRegex(ValueError, "another node"):
            Store(self.root/"B", "C", "boot1")

    def test_receipt_binding_and_cancellation(self):
        a = self.node("A")
        a.accept(DATA)
        receipt = Notice("A", "C", MID, "C", "receipt")
        for change in (dict(issuer="B"), dict(destination="Z"), dict(message_id=bytes(16)),
                       dict(origin="B"), dict(kind="custody")):
            with self.assertRaises(ValueError):
                a.acknowledge(replace(receipt, **change))
        self.assertEqual(a.status("A", MID), "queued")
        self.assertFalse(a.forget("A", MID))
        self.assertTrue(a.cancel(MID))
        a.acknowledge(receipt)
        self.assertEqual(a.status("A", MID), "cancelled")
        self.assertIsNone(a.outgoing("A", MID))
        self.assertTrue(a.forget("A", MID))
        self.assertIsNone(a.status("A", MID))

    def test_quotas_and_local_reservation(self):
        b = self.node("B", relay=True, capacity=3, per_origin=1)
        b.accept(DATA)
        with self.assertRaisesRegex(ValueError, "quota"):
            b.accept(replace(DATA, frame=replace(DATA.frame, message_id=bytes(16))))
        b.accept(replace(DATA, origin="D"))
        with self.assertRaisesRegex(ValueError, "quota"):
            b.accept(replace(DATA, origin="E"))
        b.accept(replace(DATA, origin="B"))
        self.assertEqual(b.status("B", MID), "queued")
        self.now = 61*SECOND
        b.accept(replace(DATA, origin="E"))
        self.assertIsNone(b.status("A", MID))

    def test_disk_full_rolls_back(self):
        b = self.node("B", relay=True)
        pages = b.db.execute("PRAGMA page_count").fetchone()[0]
        b.db.execute(f"PRAGMA max_page_count={pages}")
        for i in range(32):
            mid = i.to_bytes(16, "big")
            try:
                b.accept(replace(DATA, frame=replace(DATA.frame, message_id=mid, payload=bytes(1024))))
            except sqlite3.OperationalError as error:
                self.assertEqual(error.sqlite_errorcode, sqlite3.SQLITE_FULL)
                break
        else:
            self.fail("expected full database")
        b.close()
        b = self.node("B", relay=True)
        self.assertIsNone(b.notice("A", mid))
        self.assertEqual(b.notice("A", bytes(16)).kind, "custody")

    def test_direct_delivery_and_duplicate_after_reopen(self):
        a, c = self.node("A"), self.node("C")
        a.accept(replace(DATA, frame=replace(DATA.frame, hops=1)))
        self.now += 1
        packet = a.outgoing("A", MID)
        self.assertEqual((packet.frame.hops, packet.frame.lifetime), (0, 59))
        receipt = c.accept(packet)
        self.assertEqual(self.node("C").accept(packet), receipt)
        self.assertEqual(c.inbox(), [packet])
        a.acknowledge(receipt)
        self.assertEqual(a.status("A", MID), "delivered")
        self.assertTrue(c.forget("A", MID))
        self.assertEqual(c.inbox(), [])

    def test_unsupported_store_version(self):
        b = self.node("B")
        b.db.execute("PRAGMA user_version=2")
        b.close()
        with self.assertRaisesRegex(ValueError, "version"):
            self.node("B")

    def test_process_exit_around_commit(self):
        script = """
import os, sys
from test_ms5p_store import DATA, Store
store = Store(sys.argv[1], "B", "boot1", relay=True, clock=lambda: 0)
if sys.argv[2] == "before":
    store._notice = lambda row: os._exit(41)
notice = store.accept(DATA)
os._exit(42 if notice.kind == "custody" else 1)
"""
        for stage, code in (("before", 41), ("after", 42)):
            result = subprocess.run([sys.executable, "-c", script, self.root/"B", stage],
                                    cwd=Path(__file__).parent, timeout=30)
            self.assertEqual(result.returncode, code)
            b = self.node("B", relay=True)
            self.assertEqual(b.notice("A", MID) is not None, stage == "after")
            b.close()


if __name__ == "__main__":
    unittest.main()
