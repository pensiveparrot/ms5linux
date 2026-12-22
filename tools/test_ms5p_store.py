"""R05 offline custody drills. All identities, protected bytes and notices are synthetic."""
from dataclasses import replace
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from ms5p import Frame
from ms5p_store import FRAGMENT_INTERVAL, Message, Notice, RateLimited, REPLAY_WINDOW, SECOND, Store

MID = bytes(range(16))
DATA = Message("A", "C", Frame(4, MID, 2, 1, 0, 1, 60, b"\xa5\x00\xff"))


def fragment(index, count=3, payload=None, **changes):
    if payload is None:
        payload = bytes([index]) * (index + 1)
    return replace(DATA, frame=replace(DATA.frame, index=index, count=count, payload=payload, **changes))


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

    def test_enqueue_offline_resume_and_receipt(self):
        a, c = self.node("A"), self.node("C")
        a.set_offline(True)
        self.assertEqual(a.enqueue("C", MID, b"abcdefg", limit=3, lifetime=60), "queued")
        self.assertEqual(a.queue_status(), dict(offline=True, pending=1, frame_bytes=121))
        a.close()
        self.now = SECOND
        a = self.node("A")
        a.set_offline(False)
        for index in (2, 0, 1):
            packet = a.outgoing("A", MID, 3, index=index)
            self.assertEqual(packet.frame.lifetime, 59)
            receipt = c.accept(packet)
            if index != 1:
                self.assertIsNone(receipt)
        a.acknowledge(receipt)
        self.assertEqual(c.inbox()[0].payload, b"abcdefg")
        self.assertEqual(a.enqueue("C", MID, b"abcdefg", limit=3, lifetime=60), "delivered")
        self.assertEqual(a.pending(), [])

    def test_enqueue_retry_conflict_and_expiry(self):
        a = self.node("A")
        a.enqueue("C", MID, b"abc", limit=2, lifetime=3)
        a.outgoing("A", MID, index=0)
        self.now = 1
        self.assertEqual(a.enqueue("C", MID, b"abc", limit=2, lifetime=3), "queued")
        self.assertIsNone(a.outgoing("A", MID, index=0))
        for dest, data, limit in (("B", b"abc", 2), ("C", b"abd", 2), ("C", b"abc", 3)):
            with self.assertRaisesRegex(ValueError, "conflicting"):
                a.enqueue(dest, MID, data, limit=limit, lifetime=3)
        self.now = 3*SECOND
        self.assertEqual(a.enqueue("C", MID, b"abc", limit=2, lifetime=3), "expired")

    def test_enqueue_rollback_and_maximum(self):
        a = self.node("A", capacity=1, per_origin=1)
        a.db.execute("""CREATE TRIGGER fail_last BEFORE INSERT ON frames WHEN NEW.idx=255
                        BEGIN SELECT RAISE(ABORT, 'no space'); END""")
        data = bytes(range(256))*1024
        with self.assertRaisesRegex(sqlite3.IntegrityError, "no space"):
            a.enqueue("C", MID, data)
        a.close()
        a = self.node("A", capacity=1, per_origin=1)
        self.assertIsNone(a.status("A", MID))
        self.assertEqual(a.db.execute("SELECT count(*) FROM frames").fetchone()[0], 0)
        a.db.execute("DROP TRIGGER fail_last")
        a.enqueue("C", MID, data)
        self.assertEqual(a.queue_status()["frame_bytes"], 256*(1024+38))
        with self.assertRaisesRegex(ValueError, "quota"):
            a.enqueue("C", MID[::-1], b"x")
        self.assertEqual(a.outgoing("A", MID, index=255).frame.payload, data[-1024:])

    def test_enqueue_rejects_invalid_and_partial(self):
        a = self.node("A")
        for kwargs in (dict(hops=0), dict(priority=256), dict(limit=0), dict(lifetime=0)):
            with self.assertRaises(ValueError):
                a.enqueue("C", MID, b"abc", **kwargs)
        with self.assertRaises(ValueError):
            a.enqueue("A", MID, b"abc")
        self.assertIsNone(a.status("A", MID))
        a.accept(fragment(0))
        with self.assertRaisesRegex(ValueError, "conflicting"):
            a.enqueue("C", MID, bytes(3), limit=1)
        self.assertEqual(a.missing("A", MID), [1, 2])

    def test_delivery_report_restart_receipt_and_forget(self):
        a, b, c = self.node("A"), self.node("B", relay=True), self.node("C")
        a.accept(DATA)
        queued = a.delivery_report()["messages"][0]
        self.assertEqual(queued["remaining_ns"], 60*SECOND)
        self.assertIsNone(queued["last_notice"])
        self.assertEqual(a.pending(), [("A", MID)])
        self.now = SECOND
        custody = b.accept(a.outgoing("A", MID))
        a.acknowledge(custody)
        a.close()
        self.now = 3*SECOND
        a = self.node("A")
        relayed = a.delivery_report()["messages"][0]
        self.assertEqual(relayed["state"], "relayed")
        self.assertEqual(relayed["remaining_ns"], 57*SECOND)
        self.assertEqual(relayed["last_notice"], dict(kind="custody", issuer="B", age_ns=2*SECOND))
        receipt = c.accept(b.outgoing("A", MID))
        a.acknowledge(receipt)
        self.now += 10
        a.acknowledge(custody)
        a.acknowledge(receipt)
        delivered = a.delivery_report()["messages"][0]
        self.assertEqual(delivered["state"], "delivered")
        self.assertIsNone(delivered["remaining_ns"])
        self.assertEqual(delivered["last_notice"], dict(kind="receipt", issuer="C", age_ns=10))
        self.now = 0
        a = self.node("A", "boot2")
        self.assertIsNone(a.delivery_report()["messages"][0]["last_notice"]["age_ns"])
        self.assertTrue(a.forget("A", MID))
        self.assertEqual(a.delivery_report()["messages"], [])
        self.assertEqual(a.db.execute("SELECT count(*) FROM confirmations").fetchone()[0], 0)

    def test_delivery_report_read_only_cli(self):
        a = self.node("A")
        a.accept(fragment(2, payload=b"private payload"))
        a.set_offline(True)
        self.now = 5*SECOND
        report = a.delivery_report()
        self.assertTrue(report["offline"])
        self.assertEqual(report["messages"], [dict(origin="A", destination="C", message_id=MID.hex(),
            state="partial", received_parts=1, total_parts=3, remaining_ns=55*SECOND, last_notice=None)])
        self.now = 60*SECOND
        path = self.root/"A"
        before = path.read_bytes()
        command = [sys.executable, Path(__file__).with_name("ms5p_store.py")]
        self.assertEqual(json.loads(subprocess.check_output([*command, path])), report)
        self.assertEqual(path.read_bytes(), before)
        missing = self.root/"missing"
        self.assertNotEqual(subprocess.run([*command, missing], capture_output=True).returncode, 0)
        self.assertFalse(missing.exists())
        expired = a.delivery_report()["messages"][0]
        self.assertEqual((expired["state"], expired["remaining_ns"]), ("expired", 0))

    def test_delivery_report_hides_uncommitted_changes(self):
        from ms5p_store import inspect_store
        a = self.node("A")
        a.accept(DATA)
        before = a.delivery_report()
        with a.transaction() as db:
            db.execute("UPDATE messages SET state='relayed'")
            db.execute("INSERT INTO confirmations VALUES (?,?,?,?,?)",
                       ("A", MID, "B", "custody", self.now))
            self.assertEqual(inspect_store(self.root/"A"), before)
        after = inspect_store(self.root/"A")["messages"][0]
        self.assertEqual(after["state"], "relayed")
        self.assertEqual(after["last_notice"]["issuer"], "B")

    def test_delivery_report_rollback(self):
        a = self.node("A")
        a.accept(DATA)
        a.db.execute("""CREATE TRIGGER refuse BEFORE INSERT ON confirmations
                        BEGIN SELECT RAISE(ABORT, 'no space'); END""")
        with self.assertRaisesRegex(sqlite3.IntegrityError, "no space"):
            a.acknowledge(Notice("A", "C", MID, "B", "custody"))
        a.close()
        record = self.node("A").delivery_report()["messages"][0]
        self.assertEqual(record["state"], "queued")
        self.assertIsNone(record["last_notice"])

    def test_v8_migration_keeps_confirmation_and_relay_limit_survives_restart(self):
        a = self.node("A")
        a.accept(DATA)
        a.acknowledge(Notice("A", "C", MID, "B", "custody"))
        before = a.delivery_report()
        a.db.executescript("""ALTER TABLE owner DROP COLUMN per_origin; ALTER TABLE owner DROP COLUMN capacity;
                            ALTER TABLE owner DROP COLUMN relay_limit; PRAGMA user_version=8;""")
        a.close()
        a = self.node("A")
        self.assertEqual(before["relay_limit"], 1024)
        self.assertEqual(a.delivery_report(), before)
        for limit in (0, 1025, 1.5, True):
            with self.assertRaises(ValueError):
                a.set_relay_limit(limit)
        a.set_relay_limit(1)
        a.close()
        self.assertEqual(self.node("A", "boot2").delivery_report()["relay_limit"], 1)

    def test_relay_limit_checks_whole_partial_without_spending_admission(self):
        b = self.node("B", relay=True)
        b.set_relay_limit(2)
        with self.assertRaisesRegex(ValueError, "relay payload limit"):
            b.accept(DATA)
        self.assertIsNone(b.status("A", MID))
        self.assertEqual(b.db.execute("SELECT count(*) FROM admission").fetchone()[0], 0)
        self.assertIsNone(b.accept(fragment(1, count=2)))
        other = self.node("B", relay=True)
        other.set_relay_limit(1)
        debt = b.db.execute("SELECT full_at FROM admission").fetchone()[0]
        with self.assertRaisesRegex(ValueError, "relay payload limit"):
            b.accept(fragment(0, count=2))
        self.assertEqual(b.missing("A", MID), [0])
        self.assertIsNone(b.notice("A", MID))
        self.assertEqual(b.db.execute("SELECT full_at FROM admission").fetchone()[0], debt)
        other.set_relay_limit(2)
        self.assertEqual(b.accept(fragment(0, count=2)).kind, "custody")

    def test_relay_limit_holds_committed_data_but_allows_endpoints(self):
        b = self.node("B", relay=True)
        custody = b.accept(DATA)
        b.set_relay_limit(1)
        self.assertEqual(b.accept(DATA), custody)
        self.assertEqual(b.pending(), [])
        self.assertIsNone(b.outgoing("A", MID))
        self.assertIsNone(b.next_outgoing("C"))
        self.assertEqual(b.enqueue("C", MID, b"local"), "queued")
        self.assertEqual(b.pending(), [("B", MID)])
        self.assertEqual(b.next_outgoing("C").origin, "B")
        b.set_relay_limit(3)
        c = self.node("C")
        c.set_relay_limit(1)
        self.assertEqual(c.accept(b.outgoing("A", MID)).kind, "receipt")
        self.assertEqual(c.inbox()[0].payload, DATA.payload)

    def test_v7_migration_preserves_state_without_inventing_notice(self):
        a = self.node("A")
        a.accept(DATA)
        a.acknowledge(Notice("A", "C", MID, "B", "custody"))
        a.db.executescript("""ALTER TABLE owner DROP COLUMN per_origin; ALTER TABLE owner DROP COLUMN capacity;
                            ALTER TABLE owner DROP COLUMN relay_limit; DROP TABLE confirmations; PRAGMA user_version=7;""")
        a.close()
        self.now = 5*SECOND
        a = self.node("A")
        record = a.delivery_report()["messages"][0]
        self.assertEqual(record["state"], "relayed")
        self.assertEqual(record["remaining_ns"], 55*SECOND)
        self.assertIsNone(record["last_notice"])
        a.acknowledge(Notice("A", "C", MID, "C", "receipt"))
        self.assertEqual(a.delivery_report()["messages"][0]["last_notice"]["issuer"], "C")

    def test_bandwidth_refill_restart_and_epoch(self):
        a = self.node("A")
        full = fragment(0, count=1, payload=bytes(1024))
        size = len(full.frame.encode())
        a.accept(full)
        a.set_bandwidth(2)
        self.assertEqual(a.bandwidth(), dict(bytes_per_second=2, capacity=size, available=size))
        self.assertIsNotNone(a.next_outgoing("C"))
        a.close()
        a = self.node("A")
        small = fragment(0, count=1, message_id=MID[::-1])
        a.accept(small)
        self.now = len(small.frame.encode()) * SECOND // 2 - 1
        self.assertEqual(a.pending(), [])
        self.assertIsNone(a.outgoing("A", MID[::-1]))
        a.set_bandwidth(2)
        self.now += 1
        self.assertEqual(a.pending(), [("A", MID[::-1])])
        self.assertIsNotNone(a.outgoing("A", MID[::-1]))
        self.assertEqual(a.bandwidth()["available"], 0)
        self.now = 0
        reopened = self.node("A", "boot2")
        self.assertEqual(reopened.bandwidth()["available"], 0)
        self.now = 1000 * SECOND
        self.assertEqual(reopened.bandwidth()["available"], size)

    def test_bandwidth_selects_smaller_due_fragment(self):
        for explicit in (True, False):
            a = self.node("A" if explicit else "B", relay=True)
            a.set_bandwidth(100)
            a.accept(fragment(0, count=1, payload=bytes(950), message_id=MID[::-1]))
            a.next_outgoing("C")
            a.accept(fragment(0, count=2, payload=bytes(100)))
            a.accept(fragment(1, count=2))
            self.assertIsNone(a.outgoing("A", MID, index=0))
            packet = a.outgoing("A", MID) if explicit else a.next_outgoing("C")
            self.assertEqual(packet.frame.index, 1)
            self.assertIsNone(a.next_outgoing("C"))
            self.assertEqual(a.pending(), [])

    def test_bandwidth_configuration_and_v6_migration(self):
        a = self.node("A")
        a.set_route_budget(9)
        a.accept(DATA)
        a.db.executescript("""ALTER TABLE owner DROP COLUMN per_origin; ALTER TABLE owner DROP COLUMN capacity;
                            ALTER TABLE owner DROP COLUMN relay_limit; DROP TABLE confirmations; DROP TABLE bandwidth; PRAGMA user_version=6;""")
        a.close()
        a = self.node("A")
        self.assertIsNone(a.bandwidth())
        self.assertEqual(a.route_budget()["ceiling"], 9)
        for invalid in (0, -1, False, 1.0, 2**31):
            with self.assertRaises(ValueError):
                a.set_bandwidth(invalid)
        a.set_bandwidth(2000)
        a.next_outgoing("C")
        a.set_bandwidth(4000)
        self.assertEqual(a.bandwidth()["available"], 2000 - len(DATA.frame.encode()))
        a.set_bandwidth(None)
        self.assertIsNone(a.bandwidth())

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
        for change in (dict(hops=0), dict(kind=6), dict(count=0), dict(lifetime=0)):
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

    def test_shared_quotas_reserve_local_slot_across_reopen(self):
        b = self.node("B", relay=True, capacity=2, per_origin=1)
        b.accept(DATA)
        other = self.node("B", relay=True)
        remote = replace(DATA, origin="D")
        with self.assertRaisesRegex(ValueError, "quota"):
            other.accept(remote)
        with self.assertRaisesRegex(ValueError, "differ"):
            self.node("B", capacity=256, per_origin=64)
        self.assertEqual(other.delivery_report()["quotas"], dict(
            capacity=2, per_origin=1, used=1, reclaimable=0, local_available=1, remote_pool=0))
        other.enqueue("C", MID, b"local", lifetime=60)
        b.set_quotas(3, 1)
        self.assertEqual((other.capacity, other.per_origin), (3, 1))
        with self.assertRaisesRegex(ValueError, "quota"):
            other.enqueue("C", bytes(16), b"another")
        self.assertEqual(other.accept(remote).kind, "custody")
        self.now = 61*SECOND
        self.assertEqual(b.delivery_report()["quotas"], dict(
            capacity=3, per_origin=1, used=0, reclaimable=3, local_available=1, remote_pool=2))
        b.close()
        other.close()
        self.assertEqual(self.node("B", "boot2").capacity, 3)

    def test_simultaneous_remote_admissions_share_quota(self):
        from concurrent.futures import ThreadPoolExecutor
        from contextlib import closing
        from threading import Barrier

        b = self.node("B", relay=True, capacity=2, per_origin=1)
        start = Barrier(2, timeout=10)

        def admit(origin):
            with closing(Store(self.root/"B", "B", "boot1", relay=True, clock=lambda: self.now)) as peer:
                start.wait()
                try:
                    return peer.accept(replace(DATA, origin=origin)).kind
                except ValueError as error:
                    return str(error)

        with ThreadPoolExecutor(max_workers=2) as pool:
            self.assertCountEqual(pool.map(admit, ("A", "D")), ["custody", "custody quota exhausted"])
        self.assertEqual(b.db.execute("SELECT count(*) FROM admission").fetchone()[0], 1)
        self.assertEqual(b.enqueue("C", MID, b"local"), "queued")
        self.assertEqual(b.delivery_report()["quotas"]["used"], 2)

    def test_tightening_quotas_keeps_partial_and_completed_messages(self):
        c = self.node("C")
        other = self.node("C")
        c.accept(fragment(0, count=2))
        c.accept(replace(DATA, origin="D"))
        other.set_quotas(1, 1)
        self.assertEqual(c.accept(fragment(1, count=2)).kind, "receipt")
        self.assertEqual(c.accept(fragment(1, count=2)).kind, "receipt")
        self.assertEqual(len(c.inbox()), 2)
        with self.assertRaisesRegex(ValueError, "quota"):
            c.enqueue("B", MID, b"local")
        self.assertEqual(c.delivery_report()["quotas"], dict(
            capacity=1, per_origin=1, used=2, reclaimable=0, local_available=0, remote_pool=0))
        for args in [(True, 1), (2, 0), (2, 3), (3, 1.0), (4097, 1)]:
            with self.assertRaisesRegex(ValueError, "quotas"):
                other.set_quotas(*args)
        self.assertEqual(c.capacity, 1)

    def test_v9_quota_migration_and_policy_rollback(self):
        a = self.node("A")
        a.set_relay_limit(17)
        a.accept(DATA)
        a.acknowledge(Notice("A", "C", MID, "B", "custody"))
        before = a.delivery_report()
        a.db.executescript("""ALTER TABLE owner DROP COLUMN per_origin;
                            ALTER TABLE owner DROP COLUMN capacity; PRAGMA user_version=9;""")
        a.close()
        with self.assertRaisesRegex(ValueError, "quotas"):
            self.node("A", capacity=2, per_origin=3)
        with sqlite3.connect(self.root/"A") as db:
            self.assertEqual(db.execute("PRAGMA user_version").fetchone()[0], 9)
            self.assertNotIn("capacity", [r[1] for r in db.execute("PRAGMA table_info(owner)")])
        db.close()
        a = self.node("A", capacity=5, per_origin=2)
        after = a.delivery_report()
        self.assertEqual(after.pop("quotas")["capacity"], 5)
        before.pop("quotas")
        self.assertEqual(after, before)
        a.db.execute("""CREATE TRIGGER block_policy BEFORE UPDATE OF capacity ON owner
                     BEGIN SELECT RAISE(ABORT, 'blocked'); END""")
        self.now = 61*SECOND
        with self.assertRaisesRegex(sqlite3.IntegrityError, "blocked"):
            a.set_quotas(3, 1)
        self.assertEqual((a.capacity, a.per_origin), (5, 2))
        self.assertEqual(a.db.execute("SELECT state FROM messages").fetchone()[0], "relayed")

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

    def test_deleted_inbox_replay_after_restart(self):
        c = self.node("C")
        c.accept(DATA)
        self.assertTrue(c.forget("A", MID))
        c.close()
        c = self.node("C")
        self.now = REPLAY_WINDOW - 1
        self.assertIsNone(c.accept(DATA))
        self.assertIsNone(c.accept(fragment(0)))
        self.assertEqual(c.inbox(), [])
        self.assertIsNone(c.notice("A", MID))
        self.assertEqual(c.db.execute("SELECT count(*) FROM frames").fetchone()[0], 0)
        self.assertEqual(c.accept(replace(DATA, origin="B")).kind, "receipt")
        self.now += 1
        self.assertEqual(c.accept(DATA).kind, "receipt")

    def test_reclaimed_relay_and_partial_survive_clock_change(self):
        b = self.node("B", relay=True)
        b.accept(DATA)
        b.accept(replace(fragment(0), origin="D"))
        self.now = 60 * SECOND
        b.accept(replace(DATA, origin="E"))
        self.assertIsNone(b.status("A", MID))
        self.assertIsNone(b.status("D", MID))
        self.now = 0
        b = self.node("B", "boot2", relay=True)
        self.assertIsNone(b.accept(DATA))
        self.assertIsNone(b.accept(replace(fragment(1), origin="D")))
        self.assertIsNone(b.status("D", MID))
        self.assertEqual(b.pending(), [])
        self.now = REPLAY_WINDOW
        self.assertEqual(b.accept(DATA).kind, "custody")

    @patch("ms5p_store.REPLAY_LIMIT", 2)
    def test_replay_history_evicts_oldest_at_equal_ticks(self):
        c = self.node("C")
        for origin in ("Z", "B", "A"):
            c.accept(replace(DATA, origin=origin))
            c.forget(origin, MID)
        self.assertIsNone(c.accept(DATA))
        self.assertIsNone(c.accept(replace(DATA, origin="B")))
        self.assertEqual(c.accept(replace(DATA, origin="Z")).kind, "receipt")

    def test_retirement_failure_preserves_payload(self):
        c = self.node("C")
        notice = c.accept(DATA)
        c.db.execute("""CREATE TEMP TRIGGER reject BEFORE INSERT ON retired
                        BEGIN SELECT RAISE(ABORT,'no history'); END""")
        with self.assertRaisesRegex(sqlite3.IntegrityError, "no history"):
            c.forget("A", MID)
        c.close()
        c = self.node("C")
        self.assertEqual(c.inbox(), [DATA])
        self.assertEqual(c.accept(DATA), notice)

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

    def test_fragmented_outage(self):
        a, b, c = self.node("A"), self.node("B", relay=True), self.node("C")
        for idx in (2, 0, 1):
            a.accept(fragment(idx))
        self.assertEqual(a.queue_status(), dict(offline=False, pending=1, frame_bytes=120))
        self.assertEqual(a.pending(), [("A", MID)])
        self.assertIsNone(a.next_outgoing("C", limit=2))
        with self.assertRaisesRegex(ValueError, "limit"):
            a.outgoing("A", MID, limit=2, index=0)
        packets = [a.next_outgoing("C", limit=3) for _ in range(3)]
        self.assertEqual([p.frame.index for p in packets], [0, 1, 2])
        self.assertIsNone(a.next_outgoing("C"))
        for idx in (2, 0, 0):
            self.assertIsNone(b.accept(packets[idx]))
        self.assertEqual(b.status("A", MID), "partial")
        self.assertIsNone(b.notice("A", MID))
        self.assertEqual(b.pending(), [])
        self.assertIsNone(b.next_outgoing("C"))
        b.close()
        b = self.node("B", relay=True)
        self.now += SECOND
        self.assertEqual(b.missing("A", MID), [1])
        retry = a.outgoing("A", MID, index=1)
        self.assertEqual(retry.frame.lifetime, 59)
        custody = b.accept(retry)
        self.assertEqual(custody.kind, "custody")
        a.acknowledge(custody)
        self.assertEqual(b.missing("A", MID), [])
        for idx in (1, 0):
            self.assertIsNone(c.accept(b.outgoing("A", MID, index=idx)))
        self.assertEqual(c.inbox(), [])
        self.assertEqual(c.missing("A", MID), [2])
        final = b.outgoing("A", MID, index=2)
        self.assertEqual(final.frame.hops, 0)
        lost = c.accept(final)
        c.close()
        self.now += SECOND
        c = self.node("C")
        receipt = c.accept(b.outgoing("A", MID, index=0))
        self.assertEqual(receipt, lost)
        self.assertEqual(receipt.kind, "receipt")
        item, = c.inbox()
        self.assertEqual(item.payload, bytes([0, 1, 1, 2, 2, 2]))
        b.acknowledge(receipt)
        a.acknowledge(b.notice("A", MID))
        self.assertEqual(a.status("A", MID), "delivered")
        self.assertEqual(b.pending(), [])

    def test_partial_conflict_expiry_and_quota(self):
        c = self.node("C", capacity=2, per_origin=1)
        c.accept(fragment(0))
        for conflict in [fragment(0, payload=b"x"), fragment(1, count=4),
                         fragment(1, priority=2), replace(fragment(1), destination="B")]:
            with self.assertRaises(ValueError):
                c.accept(conflict)
        with self.assertRaisesRegex(ValueError, "quota"):
            c.accept(replace(DATA, frame=replace(DATA.frame, message_id=bytes(16))))
        self.assertEqual(c.missing("A", MID), [1, 2])
        c.accept(fragment(1, lifetime=2))
        self.now = SECOND
        c.accept(fragment(1))  # No lifetime extension.
        self.now += SECOND
        self.assertIsNone(c.accept(fragment(2)))
        self.assertEqual(c.status("A", MID), "expired")
        self.assertEqual(c.inbox(), [])
        c.accept(replace(DATA, frame=replace(DATA.frame, message_id=bytes(16))))
        self.assertEqual(c.db.execute("SELECT count(*) FROM frames").fetchone()[0], 1)

    def test_partial_cancellation_and_epoch(self):
        a = self.node("A")
        a.accept(fragment(1))
        self.assertTrue(a.cancel(MID))
        a.accept(fragment(2))
        self.assertEqual(a.status("A", MID), "cancelled")
        self.assertTrue(a.forget("A", MID))
        self.assertEqual(a.db.execute("SELECT count(*) FROM frames").fetchone()[0], 0)
        a.accept(fragment(0))
        self.assertEqual(self.node("A", "newboot").status("A", MID), "expired")

    @patch("ms5p_store.BURST", 2)
    def test_rate_survives_restart_and_forget(self):
        c = self.node("C")
        receipt = c.accept(DATA)
        self.assertEqual(c.accept(DATA), receipt)
        self.assertTrue(c.forget("A", MID))
        self.assertIsNone(c.accept(DATA))
        fragment_id = MID[::-1]
        c.accept(fragment(0, count=2, message_id=fragment_id))
        c.close()
        c = self.node("C")
        self.now = FRAGMENT_INTERVAL - 1
        with self.assertRaises(RateLimited) as error:
            c.accept(fragment(1, count=2, message_id=fragment_id))
        self.assertEqual(error.exception.retry_after_ns, 1)
        self.assertEqual(c.missing("A", fragment_id), [1])
        self.assertIsNone(c.notice("A", fragment_id))
        self.assertEqual(c.accept(replace(DATA, origin="B")).kind, "receipt")
        self.now += 1
        receipt = c.accept(fragment(1, count=2, message_id=fragment_id))
        self.assertEqual(receipt.kind, "receipt")
        self.assertEqual(c.accept(fragment(0, count=2, message_id=fragment_id)), receipt)
        self.assertEqual(len(c.inbox()), 2)

    @patch("ms5p_store.BURST", 1)
    def test_relay_shares_rate_across_connections_and_destinations(self):
        b = self.node("B", relay=True)
        other = self.node("B", relay=True)
        notice = b.accept(DATA)
        self.assertEqual(other.accept(DATA), notice)
        second = replace(DATA, destination="D", frame=replace(DATA.frame, message_id=MID[::-1]))
        with self.assertRaises(RateLimited):
            other.accept(second)
        self.assertIsNone(b.status("A", MID[::-1]))
        self.assertEqual(b.pending(), [("A", MID)])
        fresh = self.node("B", "boot2", relay=True)
        self.assertEqual(fresh.accept(second).kind, "custody")
        with self.assertRaisesRegex(ValueError, "clock"):
            b.accept(DATA)

    @patch("ms5p_store.MAX_ORIGINS", 1)
    def test_rate_table_bound_and_refill(self):
        c = self.node("C")
        c.accept(DATA)
        c.forget("A", MID)
        with self.assertRaises(RateLimited) as error:
            c.accept(replace(DATA, origin="B"))
        self.assertEqual(error.exception.retry_after_ns, FRAGMENT_INTERVAL)
        self.assertEqual(c.inbox(), [])
        c.accept(replace(DATA, origin="C", destination="A"))
        self.assertEqual(c.status("C", MID), "queued")
        self.now = FRAGMENT_INTERVAL
        self.assertEqual(c.accept(replace(DATA, origin="B")).kind, "receipt")
        self.assertEqual(c.db.execute("SELECT count(*) FROM admission").fetchone()[0], 1)

    @patch("ms5p_store.BURST", 2)
    def test_final_fragment_rollback(self):
        c = self.node("C")
        c.accept(fragment(0, count=2))
        c.db.execute("""CREATE TEMP TRIGGER reject BEFORE UPDATE OF state ON messages
            WHEN NEW.state='inbox' BEGIN SELECT RAISE(ABORT, 'failed inbox'); END""")
        with self.assertRaisesRegex(sqlite3.IntegrityError, "failed inbox"):
            c.accept(fragment(1, count=2))
        c.close()
        c = self.node("C")
        self.assertEqual(c.missing("A", MID), [1])
        self.assertIsNone(c.notice("A", MID))
        self.assertEqual(c.inbox(), [])
        self.assertEqual(c.accept(fragment(1, count=2)).kind, "receipt")

    def test_maximum_fragmented_object(self):
        c = self.node("C")
        for idx in reversed(range(256)):
            notice = c.accept(fragment(idx, count=256, payload=bytes([idx])*1024))
            self.assertEqual(notice is None, idx != 0)
        item, = c.inbox()
        self.assertEqual(item.payload, b"".join(bytes([i])*1024 for i in range(256)))

    @patch("ms5p_store.BURST", 1)
    def test_v4_migration_preserves_rate_and_inbox(self):
        c = self.node("C")
        c.accept(DATA)
        c.db.executescript("""ALTER TABLE owner DROP COLUMN per_origin; ALTER TABLE owner DROP COLUMN capacity;
                            ALTER TABLE owner DROP COLUMN relay_limit; DROP TABLE confirmations; DROP TABLE bandwidth; ALTER TABLE owner DROP COLUMN spent;
                            ALTER TABLE owner DROP COLUMN ceiling;
                            DROP TABLE retired; DROP TRIGGER remember_remote;
                            PRAGMA user_version=4;""")
        c.close()
        c = self.node("C")
        self.assertEqual(c.inbox(), [DATA])
        self.assertTrue(c.forget("A", MID))
        self.assertIsNone(c.accept(DATA))
        with self.assertRaises(RateLimited):
            c.accept(fragment(0, message_id=MID[::-1]))

    def test_v3_migration_preserves_partial_frames(self):
        c = self.node("C")
        c.accept(fragment(1, count=2))
        c.set_offline(True)
        c.db.executescript("""ALTER TABLE owner DROP COLUMN per_origin; ALTER TABLE owner DROP COLUMN capacity;
                            ALTER TABLE owner DROP COLUMN relay_limit; DROP TABLE confirmations; DROP TABLE bandwidth; ALTER TABLE owner DROP COLUMN spent;
                            ALTER TABLE owner DROP COLUMN ceiling;
                            DROP TABLE retired; DROP TRIGGER remember_remote;
                            DROP TABLE admission; PRAGMA user_version=3;""")
        c.close()
        c = self.node("C")
        self.assertTrue(c.queue_status()["offline"])
        self.assertEqual(c.missing("A", MID), [0])
        c.set_offline(False)
        self.assertEqual(c.accept(fragment(0, count=2)).kind, "receipt")
        self.assertEqual(c.inbox()[0].payload, b"\x00\x01\x01")

    def test_v2_migration(self):
        db = sqlite3.connect(self.root/"A")
        try:
            db.executescript("""
                PRAGMA user_version=2;
                CREATE TABLE owner (node TEXT PRIMARY KEY, epoch TEXT, tick INTEGER, offline INTEGER);
                INSERT INTO owner VALUES ('A','boot1',0,1);
                CREATE TABLE rotation (destination TEXT PRIMARY KEY, priority INTEGER);
                INSERT INTO rotation VALUES ('C',1);
                CREATE TABLE messages (origin TEXT, mid BLOB, destination TEXT, data BLOB,
                    expires INTEGER, state TEXT, attempts INTEGER, retry_at INTEGER, PRIMARY KEY (origin,mid));
            """)
            db.execute("INSERT INTO messages VALUES ('A',?,'C',?,?,'relayed',3,?)",
                       (MID, DATA.frame.encode(), 60*SECOND, 5*SECOND))
            db.commit()
        finally:
            db.close()
        a = self.node("A")
        self.assertTrue(a.queue_status()["offline"])
        self.assertEqual(a.status("A", MID), "relayed")
        a.set_offline(False)
        self.assertIsNone(a.next_outgoing("C"))
        self.now = 5*SECOND
        with patch("ms5p_store.randint", return_value=4*SECOND) as jitter:
            self.assertEqual(a.next_outgoing("C").frame.lifetime, 55)
            jitter.assert_called_once_with(4*SECOND, 8*SECOND)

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
        self.assertEqual(b.db.execute("PRAGMA user_version").fetchone()[0], 10)
        self.assertEqual(b.next_outgoing("C").frame.lifetime, 56)
        self.assertIsNone(self.node("B", relay=True).next_outgoing("C"))

    def test_unsupported_store_version(self):
        b = self.node("B")
        b.db.execute("PRAGMA user_version=11")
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
