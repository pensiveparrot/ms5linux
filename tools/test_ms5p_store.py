"""R05 offline custody drills. All identities, protected bytes and notices are synthetic."""
from dataclasses import replace
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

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
        first = a.next_outgoing("C")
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
        second = b.next_outgoing("C")
        self.assertEqual((second.frame.hops, second.frame.lifetime), (0, 52))
        dropped = c.accept(second)
        self.assertEqual(a.status("A", MID), "relayed")
        self.assertEqual(b.status("A", MID), "queued")
        c.close()
        c = self.node("C")
        self.assertIsNone(b.next_outgoing("C"))
        self.now += SECOND
        retry = b.next_outgoing("C")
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

    def test_retry_deadlines_survive_restart_and_cap(self):
        a = self.node("A")
        a.accept(replace(DATA, frame=replace(DATA.frame, lifetime=86400)))
        for attempt in range(12):
            window = min(300, 2**attempt)*SECOND
            delay = window if attempt % 2 else window//2
            with patch("ms5p_store.randint", return_value=delay) as jitter:
                packet = a.next_outgoing("C")
                jitter.assert_called_once_with(window//2, window)
            self.assertEqual(packet.frame.hops, 1)
            self.assertEqual(packet.frame.lifetime, (86400*SECOND - self.now)//SECOND)
            a.close()
            a = self.node("A")
            self.now += delay - 1
            self.assertIsNone(a.outgoing("A", MID))
            self.assertEqual(a.pending(), [])
            self.now += 1
            self.assertEqual(a.pending(), [("A", MID)])

    def test_priority_rotation_and_link_budget(self):
        a = self.node("A")
        for i, priority in enumerate((0, 0, 1, 255, 0)):
            frame = replace(DATA.frame, message_id=bytes([i])*16, priority=priority,
                            payload=bytes(20 if i == 2 else 1))
            a.accept(Message("A", "D" if i == 4 else "C", frame))
        self.assertIsNone(a.next_outgoing("E"))
        self.assertEqual(a.next_outgoing("C").frame.message_id, bytes(16))
        a.close()
        a = self.node("A")
        self.assertEqual(a.next_outgoing("C", limit=2).frame.priority, 255)
        self.assertEqual(a.next_outgoing("D").frame.priority, 0)
        self.assertEqual(a.next_outgoing("C").frame.message_id, bytes([1])*16)
        self.assertEqual(a.next_outgoing("C").frame.priority, 1)
        self.assertIsNone(a.next_outgoing("C"))
        for i in range(5):
            mid = bytes([i])*16
            self.assertTrue(a.cancel(mid))
            self.assertTrue(a.forget("A", mid))
        self.assertEqual(a.db.execute("SELECT count(*) FROM rotation").fetchone()[0], 0)

    def test_offline_across_connections(self):
        a = self.node("A")
        other = self.node("A")
        other.set_offline(True)
        a.accept(DATA)
        self.assertEqual(a.queue_status(), dict(offline=True, pending=1, frame_bytes=41))
        self.assertIsNone(a.outgoing("A", MID))
        self.assertIsNone(self.node("A").next_outgoing("C"))
        receipt = Notice("A", "C", MID, "C", "receipt")
        with self.assertRaisesRegex(ValueError, "offline"):
            a.acknowledge(receipt)
        c = self.node("C")
        c.set_offline(True)
        with self.assertRaisesRegex(ValueError, "offline"):
            c.accept(DATA)
        c.set_offline(False)
        a.set_offline(False)
        packet = a.next_outgoing("C")
        self.assertIsNone(other.next_outgoing("C"))
        self.assertEqual(c.accept(packet), receipt)
        c.set_offline(True)
        self.assertIsNone(c.notice("A", MID))
        self.assertEqual(c.inbox(), [packet])
        a.acknowledge(receipt)
        self.assertEqual(other.queue_status(), dict(offline=False, pending=0, frame_bytes=0))

    def test_failed_reservation_is_retryable(self):
        a = self.node("A")
        a.accept(DATA)
        a.db.execute("""CREATE TEMP TRIGGER reject BEFORE INSERT ON rotation
                        BEGIN SELECT RAISE(ABORT, 'failed rotation'); END""")
        with self.assertRaisesRegex(sqlite3.IntegrityError, "failed rotation"):
            a.next_outgoing("C")
        self.assertEqual(self.node("A").pending(), [("A", MID)])
        self.assertIsNotNone(self.node("A").next_outgoing("C"))

    def test_simultaneous_dispatch(self):
        from concurrent.futures import ThreadPoolExecutor
        from contextlib import closing
        from threading import Barrier

        self.node("A").accept(DATA)
        start = Barrier(2, timeout=10)

        def dispatch():
            with closing(Store(self.root/"A", "A", "boot1", clock=lambda: self.now)) as sender:
                start.wait()
                return sender.next_outgoing("C")

        with ThreadPoolExecutor(max_workers=2) as pool:
            attempts = [pool.submit(dispatch) for _ in range(2)]
            self.assertEqual(sum(task.result() is not None for task in attempts), 1)

    def test_offline_time_still_counts_toward_expiry(self):
        a = self.node("A")
        a.set_offline(True)
        a.accept(DATA)
        self.now = 60*SECOND
        a.set_offline(False)
        self.assertEqual(a.queue_status()["pending"], 0)
        self.assertIsNone(a.next_outgoing("C"))
        self.assertEqual(a.status("A", MID), "expired")

    def test_v1_migration(self):
        db = sqlite3.connect(self.root/"B")
        try:
            db.executescript("""
                PRAGMA user_version=1;
                CREATE TABLE owner (node TEXT PRIMARY KEY, epoch TEXT, tick INTEGER);
                INSERT INTO owner VALUES ('B','boot1',0);
                CREATE TABLE messages (origin TEXT, mid BLOB, destination TEXT, data BLOB,
                    expires INTEGER, state TEXT, PRIMARY KEY (origin,mid));
            """)
            db.execute("INSERT INTO messages VALUES ('A',?,'C',?,?,'queued')",
                       (MID, DATA.frame.encode(), 60*SECOND))
            db.commit()
        finally:
            db.close()
        self.now = 4*SECOND
        b = self.node("B", relay=True)
        self.assertEqual(b.db.execute("PRAGMA user_version").fetchone()[0], 2)
        self.assertEqual(b.next_outgoing("C").frame.lifetime, 56)
        self.assertIsNone(self.node("B", relay=True).next_outgoing("C"))

    def test_unsupported_store_version(self):
        b = self.node("B")
        b.db.execute("PRAGMA user_version=3")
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
