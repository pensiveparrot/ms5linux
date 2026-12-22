"""Offline MS5P contact and route policy drills using synthetic link advertisements."""
from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from pathlib import Path
from tempfile import TemporaryDirectory
import json
import sqlite3
from threading import Barrier
import unittest
from unittest.mock import patch

from ms5p import Frame
from ms5p_routes import MAX_ROUTES, Policy, Route, dispatch, preview
from ms5p_store import FRAGMENT_INTERVAL, REPLAY_WINDOW, Message, SECOND, Store

MID = bytes(range(16))
DATA = Message("A", "D", Frame(4, MID, 3, 1, 0, 1, 60, b"\xba\x0d\xf0\x0d"))
DIRECT = Route(("D",), 90*SECOND, available=True, verified=True)
VIA = replace(DIRECT, path=("B", "C", "D"))
RELAYS = Policy(allow_relays=True)


class Contacts(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.now = 0
        self.a = self.node("A")
        self.a.accept(DATA)

    def node(self, name, **options):
        node = Store(self.root/name, name, "boot1", clock=lambda: self.now, **options)
        self.addCleanup(node.close)
        return node

    def refused(self, reason, *routes, policy=Policy()):
        report = preview(self.a, "D", routes, policy)
        self.assertEqual(report["status"], reason)
        self.assertIsNone(report["projected"])
        decision = dispatch(self.a, "D", routes, policy)
        self.assertEqual(decision.status, reason)
        self.assertIsNone(decision.packet)
        self.assertIsNone(decision.route)
        self.assertEqual(self.a.status("A", MID), "queued")
        self.assertEqual(self.a.db.execute("SELECT attempts FROM frames").fetchone()[0], 0)

    def test_preview_does_not_reserve_or_disclose_payload(self):
        self.a.set_bandwidth(100)
        self.a.set_route_budget(8)
        self.now = SECOND
        routes = (VIA, replace(DIRECT, cost=3), replace(DIRECT, path=("E",)),
                  replace(DIRECT, expires_ns=self.now), replace(DIRECT, medium="phone"))
        policy = Policy(max_cost=3, allow_relays=True)
        before = (self.root/"A").read_bytes()
        self.a.db.execute("PRAGMA query_only=ON")
        report = preview(self.a, "D", routes, policy)
        self.assertEqual(preview(self.a, "D", routes, policy), report)
        self.a.db.execute("PRAGMA query_only=OFF")
        self.assertEqual((self.root/"A").read_bytes(), before)
        self.assertEqual(report["status"], "ready")
        self.assertEqual((report["advertised_paths"], report["permitted_paths"]), (3, 2))
        self.assertCountEqual([r["status"] for r in report["routes"]],
                              ["no_path", "permitted", "permitted", "dial_consent_required"])
        self.assertEqual(report["remaining_budget"], 8)
        self.assertEqual(report["projected"], dict(path=["D"], medium="local", origin="A",
                         message_id=MID.hex(), index=0, frame_bytes=len(DATA.frame.encode()),
                         cost=3, budget_after=5))
        self.assertEqual(json.loads(json.dumps(report)), report)
        actual = dispatch(self.a, "D", routes, policy)
        self.assertEqual(actual.route.cost, report["projected"]["cost"])
        self.assertEqual(actual.packet.frame.message_id.hex(), report["projected"]["message_id"])
        self.assertEqual(self.a.route_budget()["remaining"], 5)
        self.assertEqual(preview(self.a, "D", routes, policy)["status"], "no_due_frame")

    def test_preview_rechecks_policy_and_clock(self):
        paid = replace(DIRECT, cost=2)
        policy = Policy(max_cost=2)
        self.assertEqual(preview(self.a, "D", (paid,), policy)["status"], "ready")
        short = replace(DIRECT, expires_ns=SECOND)
        self.assertEqual(preview(self.a, "D", (short,))["status"], "ready")
        self.now = SECOND
        self.refused("no_path", short)
        other = self.node("A")
        other.set_route_budget(1)
        self.refused("route_budget_exceeded", paid, policy=policy)
        other.set_offline(True)
        report = preview(self.a, "D", (DIRECT,))
        self.assertEqual(report["status"], "offline")
        self.assertEqual(report["permitted_paths"], 1)
        self.assertIsNone(report["projected"])
        other.set_offline(False)
        self.now = 60*SECOND
        self.assertEqual(preview(self.a, "D", (DIRECT,))["status"], "no_due_frame")
        self.assertEqual(self.a.db.execute("SELECT state FROM messages").fetchone()[0], "queued")
        self.assertEqual(other.status("A", MID), "expired")
        self.now -= 1
        with self.assertRaisesRegex(ValueError, "clock"):
            preview(self.a, "D", (DIRECT,))
        self.assertFalse(self.a.db.in_transaction)

    def test_unavailable_phone_and_isolated_cable(self):
        self.refused("no_path")
        for medium in ("phone", "cable"):
            self.refused("no_path", replace(DIRECT, available=False, medium=medium))
        self.refused("no_path", replace(DIRECT, path=("X",)))
        self.now = 5*SECOND
        self.refused("no_path", replace(DIRECT, expires_ns=self.now))
        self.a.set_offline(True)
        self.refused("offline", DIRECT)
        self.a.set_offline(False)
        packet = dispatch(self.a, "D", (DIRECT,)).packet
        self.assertEqual(packet.frame.lifetime, 55)
        self.assertEqual(dispatch(self.a, "D", (DIRECT,)).status, "no_due_frame")

    def test_consent_is_specific_to_peer_and_cost(self):
        phone = replace(VIA, medium="phone", metered=True, cost=3)
        self.refused("relay_disabled", phone)
        self.refused("dial_consent_required", phone, policy=RELAYS)
        self.refused("dial_consent_required", phone, policy=replace(RELAYS, dial_peer="C"))
        consent = replace(RELAYS, dial_peer="B")
        self.refused("metered_disabled", phone, policy=consent)
        consent = replace(consent, allow_metered=True, max_cost=2)
        self.refused("over_budget", phone, policy=consent)
        approved = dispatch(self.a, "D", (phone,), replace(consent, max_cost=3))
        self.assertEqual(approved.route, phone)
        self.assertEqual(approved.packet.frame.hops, 2)
        self.assertEqual(self.a.status("A", MID), "queued")

    def test_cumulative_cost_survives_retry_restart_and_epoch_change(self):
        paid = replace(DIRECT, cost=3)
        policy = replace(RELAYS, max_cost=3)
        self.a.set_route_budget(6)
        self.assertEqual(dispatch(self.a, "D", (paid,), policy).route, paid)
        self.assertEqual(dispatch(self.a, "D", (paid,), policy).status, "no_due_frame")
        self.a.close()
        self.a = self.node("A")
        self.assertEqual(self.a.route_budget(), dict(spent=3, ceiling=6, remaining=3))
        self.now += SECOND
        self.assertEqual(dispatch(self.a, "D", (paid,), policy).route, paid)
        self.now += 2*SECOND
        self.assertEqual(dispatch(self.a, "D", (paid,), policy).status, "route_budget_exceeded")
        self.assertEqual(self.a.db.execute("SELECT attempts FROM frames").fetchone()[0], 2)
        self.a.set_route_budget(1)
        self.assertEqual(dispatch(self.a, "D", (paid, VIA), policy).route, VIA)
        self.a.close()
        reopened = Store(self.root/"A", "A", "boot2", clock=lambda: 0)
        self.addCleanup(reopened.close)
        self.assertEqual(reopened.route_budget(), dict(spent=6, ceiling=1, remaining=0))
        reopened.set_route_budget(8)
        self.assertEqual(reopened.route_budget()["remaining"], 2)

    def test_each_fragment_charges_once_and_can_use_cheaper_path(self):
        self.a.cancel(MID)
        self.a.forget("A", MID)
        for index in (0, 1):
            self.a.accept(replace(DATA, frame=replace(DATA.frame, count=2, index=index)))
        self.a.set_route_budget(5)
        policy = replace(RELAYS, max_cost=3)
        direct, relay = replace(DIRECT, cost=3), replace(VIA, cost=2)
        first = dispatch(self.a, "D", (direct, relay), policy)
        second = dispatch(self.a, "D", (direct, relay), policy)
        self.assertEqual((first.route, first.packet.frame.index), (direct, 0))
        self.assertEqual((second.route, second.packet.frame.index), (relay, 1))
        self.assertEqual(self.a.route_budget(), dict(spent=5, ceiling=5, remaining=0))

    def test_shared_budget_serializes_destinations(self):
        self.a.set_route_budget(4)
        self.compete("route_budget_exceeded")

    def test_shared_bandwidth_serializes_destinations(self):
        self.a.set_bandwidth(1)
        drain = replace(DATA, destination="F", frame=replace(DATA.frame, message_id=bytes(16),
                                                           payload=bytes(1024 - len(DATA.frame.encode()))))
        self.a.accept(drain)
        self.a.next_outgoing("F")
        self.compete("bandwidth_limited")
        self.assertEqual(self.a.bandwidth()["available"], 0)

    def compete(self, refusal):
        self.a.accept(replace(DATA, destination="E", frame=replace(DATA.frame, message_id=MID[::-1])))
        start = Barrier(2)

        def reserve(destination):
            store = Store(self.root/"A", "A", "boot1", clock=lambda: 0)
            try:
                route = replace(DIRECT, path=(destination,), cost=4)
                start.wait(timeout=5)
                return dispatch(store, destination, (route,), Policy(max_cost=4)).status
            finally:
                store.close()

        with ThreadPoolExecutor(max_workers=2) as pool:
            results = list(pool.map(reserve, ("D", "E")))
        self.assertCountEqual(results, ["reserved", refusal])
        self.assertEqual(self.a.route_budget()["spent"], 4)
        self.assertEqual(self.a.db.execute("SELECT sum(attempts) FROM frames WHERE mid != zeroblob(16)").fetchone()[0], 1)

    def test_bandwidth_shared_with_direct_reservations_and_retries(self):
        other = self.node("A")
        self.a.set_bandwidth(100)
        full = replace(DATA, destination="E", frame=replace(DATA.frame, message_id=MID[::-1],
                                                           payload=bytes(1024)))
        self.a.accept(full)
        other.next_outgoing("E")
        paid = replace(DIRECT, cost=2)
        policy = Policy(max_cost=2)
        self.assertEqual(preview(self.a, "D", (paid,), policy)["status"], "bandwidth_limited")
        self.assertEqual(dispatch(self.a, "D", (paid,), policy).status, "bandwidth_limited")
        self.assertEqual(self.a.route_budget()["spent"], 0)
        self.now = SECOND
        self.assertEqual(dispatch(self.a, "D", (paid,), policy).status, "reserved")
        self.now += SECOND
        self.assertEqual(dispatch(other, "D", (paid,), policy).status, "reserved")
        self.assertEqual(self.a.bandwidth()["available"], 200 - 2 * len(DATA.frame.encode()))
        self.assertEqual(self.a.route_budget()["spent"], 4)

    def test_bandwidth_with_partial_contact(self):
        self.a.set_bandwidth(100)
        parts = self.fragments()
        d = self.node("D")
        d.accept(parts[0])
        drain = replace(DATA, frame=replace(DATA.frame, message_id=MID[::-1], payload=bytes(1024 - len(parts[0].frame.encode()) + 1)))
        self.a.accept(drain)
        self.a.outgoing("A", MID[::-1])
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), contact=d).status, "bandwidth_limited")
        self.now += SECOND
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), contact=d).packet.frame.index, 1)

    def test_charge_failure_rolls_back_retry_and_rotation(self):
        self.a.set_bandwidth(2000)
        self.a.db.execute("""CREATE TRIGGER reject_charge BEFORE UPDATE OF spent ON owner
                            BEGIN SELECT RAISE(ABORT, 'charge failed'); END""")
        with self.assertRaisesRegex(sqlite3.IntegrityError, "charge failed"):
            dispatch(self.a, "D", (replace(DIRECT, cost=1),), Policy(max_cost=1))
        self.assertEqual(self.a.route_budget()["spent"], 0)
        self.assertEqual(self.a.bandwidth()["available"], 2000)
        self.assertIsNone(self.a.db.execute("SELECT * FROM rotation").fetchone())
        self.assertEqual(tuple(self.a.db.execute("SELECT attempts, retry_at FROM frames").fetchone()), (0, 0))
        self.assertEqual(dispatch(self.a, "D", (DIRECT,)).status, "reserved")

    def test_v5_migration_preserves_retry_and_offline(self):
        self.a.next_outgoing("D")
        self.a.set_offline(True)
        self.a.db.executescript("""ALTER TABLE owner DROP COLUMN per_origin; ALTER TABLE owner DROP COLUMN capacity;
                            ALTER TABLE owner DROP COLUMN relay_limit; DROP TABLE confirmations; DROP TABLE bandwidth; ALTER TABLE owner DROP COLUMN spent;
                                ALTER TABLE owner DROP COLUMN ceiling;
                                PRAGMA user_version=5;""")
        self.a.close()
        self.a = self.node("A")
        self.assertEqual(self.a.route_budget()["spent"], 0)
        self.assertEqual(dispatch(self.a, "D", (DIRECT,)).status, "offline")
        self.a.set_offline(False)
        self.assertEqual(dispatch(self.a, "D", (DIRECT,)).status, "no_due_frame")
        self.now += SECOND
        self.assertEqual(dispatch(self.a, "D", (DIRECT,)).status, "reserved")

    def test_route_budget_bounds(self):
        for invalid in (-1, True, 1.5, 2**63):
            with self.assertRaises(ValueError):
                self.a.set_route_budget(invalid)
        self.a.set_route_budget(0)
        self.refused("route_budget_exceeded", replace(DIRECT, cost=1), policy=Policy(max_cost=1))
        self.assertEqual(dispatch(self.a, "D", (DIRECT,)).status, "reserved")

    def test_untrusted_and_cyclic_paths(self):
        self.refused("untrusted", replace(DIRECT, verified=False))
        revoked = replace(RELAYS, revoked=frozenset({"C"}))
        self.refused("untrusted", VIA, policy=revoked)
        for path in [("B", "A", "D"), ("B", "B", "D"), ("D", "C", "D")]:
            self.refused("loop", replace(VIA, path=path), policy=RELAYS)
        self.refused("hop_limit", replace(VIA, path=("B", "C", "E", "D")), policy=RELAYS)
        relay = self.node("B", relay=True)
        relay.accept(dispatch(self.a, "D", (VIA,), RELAYS).packet)
        loop = replace(VIA, path=("A", "D"))
        self.assertEqual(dispatch(relay, "D", (loop,), RELAYS).status, "loop")
        blocked = replace(RELAYS, revoked=frozenset({"A"}))
        self.assertEqual(dispatch(relay, "D", (DIRECT,), blocked).status, "untrusted")
        self.assertEqual(relay.pending(), [("A", MID)])

    def test_direct_then_cost_history_and_delay(self):
        direct = replace(DIRECT, cost=2)
        policy = replace(RELAYS, max_cost=2, allow_metered=True)
        self.assertEqual(dispatch(self.a, "D", (VIA, direct), policy).route, direct)
        self.now += SECOND
        best = replace(VIA, delivery_percent=90, queue_ms=25)
        alternatives = (replace(best, cost=1), replace(best, metered=True),
                        replace(best, delivery_percent=89, queue_ms=0), replace(best, queue_ms=26))
        for routes in ((best, *alternatives), (*alternatives, best)):
            self.assertEqual(dispatch(self.a, "D", routes, policy).route, best)
            self.now += 5*SECOND

    def test_three_hop_outage_lost_receipt(self):
        b, c, d = self.node("B", relay=True), self.node("C", relay=True), self.node("D")
        first = dispatch(self.a, "D", (VIA,), RELAYS)
        self.a.acknowledge(b.accept(first.packet))
        b.close()
        self.now += 4*SECOND
        b = self.node("B", relay=True)
        self.assertEqual(dispatch(b, "D", (), RELAYS).status, "no_path")
        self.assertEqual(d.inbox(), [])
        self.now += 2*SECOND
        next_link = replace(VIA, path=("C", "D"))
        second = dispatch(b, "D", (next_link,), RELAYS)
        b.acknowledge(c.accept(second.packet))
        final = dispatch(c, "D", (DIRECT,))
        self.assertEqual((final.packet.frame.hops, final.packet.frame.lifetime), (0, 54))
        lost = d.accept(final.packet)
        self.assertEqual(self.a.status("A", MID), "relayed")
        self.now += SECOND
        recovered = d.accept(dispatch(c, "D", (DIRECT,)).packet)
        self.assertEqual(lost, recovered)
        self.assertEqual(d.inbox(), [final.packet])
        c.acknowledge(recovered)
        b.acknowledge(c.notice("A", MID))
        self.assertEqual(self.a.status("A", MID), "relayed")
        self.a.acknowledge(b.notice("A", MID))
        self.assertEqual(self.a.status("A", MID), "delivered")

    def fragments(self, count=3):
        self.a.cancel(MID)
        self.a.forget("A", MID)
        parts = [replace(DATA, frame=replace(DATA.frame, index=i, count=count, payload=bytes([i])))
                 for i in range(count)]
        for part in parts:
            self.a.accept(part)
        return parts

    @patch("ms5p_store.BURST", 1)
    def test_peer_rate_limit_resume_is_read_only_until_exact_refill(self):
        parts = self.fragments(2)
        d = self.node("D")
        d.accept(parts[0])
        d.close()
        d = self.node("D")
        paid = replace(DIRECT, cost=3)
        policy = Policy(max_cost=3)
        self.a.set_bandwidth(100)
        before = self.a.bandwidth()
        self.now = FRAGMENT_INTERVAL - 1
        d.db.execute("PRAGMA query_only=ON")
        report = preview(self.a, "D", (paid,), policy, contact=d)
        self.assertEqual(report["status"], "peer_rate_limited")
        self.assertEqual(report["retry_after_ns"], 1)
        self.assertIsNone(report["projected"])
        d.db.execute("PRAGMA query_only=OFF")
        denied = dispatch(self.a, "D", (paid,), policy, contact=d)
        self.assertEqual((denied.status, denied.retry_after_ns), ("peer_rate_limited", 1))
        self.assertEqual(self.a.route_budget()["spent"], 0)
        self.assertEqual(self.a.bandwidth(), before)
        self.assertEqual(self.a.db.execute("SELECT sum(attempts) FROM frames").fetchone()[0], 0)
        self.now += 1
        report = preview(self.a, "D", (paid,), policy, contact=d)
        self.assertNotIn("retry_after_ns", report)
        self.assertEqual(report["projected"]["index"], 1)
        decision = dispatch(self.a, "D", (paid,), policy, contact=d)
        self.assertEqual(d.accept(decision.packet).kind, "receipt")
        self.assertEqual(self.a.route_budget()["spent"], 3)
        # Fragment zero is still due. The recipient needs no token to repeat its notice.
        retry = dispatch(self.a, "D", (paid,), policy, contact=d)
        self.assertEqual(retry.packet.frame.index, 0)
        self.assertEqual(d.accept(retry.packet).kind, "receipt")
        self.assertEqual(len(d.inbox()), 1)

    @patch("ms5p_store.BURST", 1)
    def test_peer_rate_limit_selects_earliest_origin_and_skips_blocked_work(self):
        b = self.node("B", relay=True)
        sender = self.node("A", relay=True)
        other = replace(DATA, origin="E", frame=replace(DATA.frame, priority=2))
        sender.accept(other)
        b.accept(replace(other, destination="F", frame=replace(other.frame, message_id=MID[::-1])))
        self.now = 17
        self.assertEqual(preview(sender, "D", (VIA,), RELAYS, contact=b)["status"], "ready")
        b.accept(replace(DATA, destination="F", frame=replace(DATA.frame, message_id=MID[::-1])))
        report = preview(sender, "D", (VIA,), RELAYS, contact=b)
        self.assertEqual(report["retry_after_ns"], FRAGMENT_INTERVAL - 17)
        denied = dispatch(sender, "D", (VIA,), RELAYS, contact=b)
        self.assertEqual(denied.retry_after_ns, report["retry_after_ns"])
        self.now = FRAGMENT_INTERVAL
        decision = dispatch(sender, "D", (VIA,), RELAYS, contact=b)
        self.assertEqual(decision.packet.origin, "E")
        self.assertEqual(b.accept(decision.packet).kind, "custody")

    @patch("ms5p_store.MAX_ORIGINS", 1)
    def test_peer_rate_limit_origin_table_exempts_existing_bucket(self):
        d = self.node("D")
        sender = self.node("A", relay=True)
        d.accept(replace(DATA, origin="E", frame=replace(DATA.frame, message_id=MID[::-1])))
        denied = dispatch(sender, "D", (DIRECT,), contact=d)
        self.assertEqual((denied.status, denied.retry_after_ns), ("peer_rate_limited", FRAGMENT_INTERVAL))
        sender.accept(replace(DATA, origin="E"))
        packet = dispatch(sender, "D", (DIRECT,), contact=d).packet
        self.assertEqual(packet.origin, "E")
        self.assertEqual(d.accept(packet).kind, "receipt")
        self.now = 2 * FRAGMENT_INTERVAL
        packet = dispatch(sender, "D", (DIRECT,), contact=d).packet
        self.assertEqual(packet.origin, "A")
        self.assertEqual(d.accept(packet).kind, "receipt")

    def test_peer_quota_refusal_preserves_retry_bandwidth_and_budget(self):
        d = self.node("D", capacity=1, per_origin=1)
        paid = replace(DIRECT, cost=3)
        policy = Policy(max_cost=3)
        self.a.set_bandwidth(100)
        before = self.a.bandwidth()
        report = preview(self.a, "D", (paid,), policy, contact=d)
        self.assertEqual(report["status"], "peer_quota_full")
        self.assertIsNone(report["projected"])
        self.assertEqual(dispatch(self.a, "D", (paid,), policy, contact=d).status, report["status"])
        self.assertEqual(self.a.route_budget()["spent"], 0)
        self.assertEqual(self.a.bandwidth(), before)
        self.assertEqual(self.a.db.execute("SELECT attempts FROM frames").fetchone()[0], 0)
        # A route alone makes no claim about peer storage.
        self.assertEqual(preview(self.a, "D", (paid,), policy)["status"], "ready")
        d.set_quotas(2, 1)
        self.assertEqual(preview(self.a, "D", (paid,), policy, contact=d)["status"], "ready")
        d.set_quotas(1, 1)
        self.assertEqual(dispatch(self.a, "D", (paid,), policy, contact=d).status, "peer_quota_full")
        self.assertEqual(self.a.route_budget()["spent"], 0)

    def test_peer_origin_quota_counts_other_destinations_and_skips_blocked_work(self):
        b = self.node("B", relay=True, capacity=4, per_origin=1)
        b.accept(replace(DATA, destination="E", frame=replace(DATA.frame, message_id=MID[::-1])))
        report = preview(self.a, "D", (VIA,), RELAYS, contact=b)
        self.assertEqual(report["status"], "peer_origin_quota_full")
        self.assertEqual(dispatch(self.a, "D", (VIA,), RELAYS, contact=b).status, report["status"])
        sender = self.node("A", relay=True)
        sender.accept(replace(DATA, origin="F", frame=replace(DATA.frame, priority=2)))
        report = preview(sender, "D", (VIA,), RELAYS, contact=b)
        self.assertEqual(report["projected"]["origin"], "F")
        packet = dispatch(sender, "D", (VIA,), RELAYS, contact=b).packet
        self.assertEqual(packet.origin, "F")
        self.assertEqual(b.accept(packet).kind, "custody")

    def test_peer_quota_allows_partial_completion_and_lost_receipt(self):
        parts = self.fragments(2)
        d = self.node("D", capacity=2, per_origin=1)
        d.accept(parts[0])
        d.set_quotas(1, 1)
        report = preview(self.a, "D", (DIRECT,), contact=d)
        self.assertEqual(report["projected"]["index"], 1)
        packet = dispatch(self.a, "D", (DIRECT,), contact=d).packet
        self.assertEqual(d.accept(packet).kind, "receipt")
        self.now = 2*SECOND
        retry = dispatch(self.a, "D", (DIRECT,), contact=d)
        self.assertEqual(retry.status, "reserved")
        self.assertEqual(d.accept(retry.packet).kind, "receipt")
        self.assertEqual(len(d.inbox()), 1)

    def test_peer_quota_preview_projects_expiry_without_changing_peer(self):
        b = self.node("B", relay=True, capacity=2, per_origin=1)
        b.accept(replace(DATA, origin="F", destination="E", frame=replace(DATA.frame, lifetime=1)))
        self.now = SECOND-1
        self.assertEqual(preview(self.a, "D", (VIA,), RELAYS, contact=b)["status"], "peer_quota_full")
        self.now = SECOND
        b.db.execute("PRAGMA query_only=ON")
        self.assertEqual(preview(self.a, "D", (VIA,), RELAYS, contact=b)["status"], "ready")
        self.assertEqual(b.db.execute("SELECT state FROM messages").fetchone()[0], "queued")
        b.db.execute("PRAGMA query_only=OFF")
        packet = dispatch(self.a, "D", (VIA,), RELAYS, contact=b).packet
        self.assertEqual(b.accept(packet).kind, "custody")

    def test_peer_relay_limit_skips_whole_message_before_charging(self):
        b = self.node("B", relay=True)
        b.set_relay_limit(2)
        self.a.set_bandwidth(100)
        paid = replace(VIA, cost=3)
        policy = replace(RELAYS, max_cost=3)
        before = self.a.bandwidth()
        report = preview(self.a, "D", (paid,), policy, contact=b)
        self.assertEqual(report["peer_relay_limit"], 2)
        self.assertEqual(report["status"], "peer_relay_payload_limit")
        self.assertIsNone(report["projected"])
        decision = dispatch(self.a, "D", (paid,), policy, contact=b)
        self.assertEqual(decision.status, report["status"])
        self.assertEqual(self.a.route_budget()["spent"], 0)
        self.assertEqual(self.a.bandwidth(), before)
        self.assertEqual(self.a.db.execute("SELECT attempts FROM frames").fetchone()[0], 0)
        self.a.enqueue("D", MID[::-1], b"fit", limit=2, priority=2)
        packet = dispatch(self.a, "D", (paid,), policy, contact=b).packet
        self.assertEqual(packet.frame.message_id, MID[::-1])
        self.assertEqual(self.a.route_budget()["spent"], 3)

    def test_peer_relay_limit_includes_fragments_waiting_for_retry(self):
        b = self.node("B", relay=True)
        self.a.cancel(MID)
        self.a.forget("A", MID)
        self.a.enqueue("D", MID, b"abcde", limit=4)
        # The only due fragment fits, but the first fragment is still too large.
        self.a.outgoing("A", MID, index=0)
        b.set_relay_limit(1)
        self.assertEqual(dispatch(self.a, "D", (VIA,), RELAYS, contact=b).status,
                         "peer_relay_payload_limit")
        b.set_relay_limit(4)
        packet = dispatch(self.a, "D", (VIA,), RELAYS, contact=b).packet
        self.assertEqual(packet.frame.payload, b"e")

    def test_relay_limit_rechecked_after_snapshot_and_on_forwarding(self):
        b = self.node("B", relay=True)
        d = self.node("D")
        d.set_relay_limit(1)
        first = dispatch(self.a, "D", (VIA,), RELAYS, contact=b)
        b.set_relay_limit(3)
        with self.assertRaisesRegex(ValueError, "relay payload limit"):
            b.accept(first.packet)
        self.assertIsNone(b.notice("A", MID))
        b.set_relay_limit(4)
        self.assertEqual(b.accept(first.packet).kind, "custody")
        b.set_relay_limit(3)
        self.assertEqual(preview(b, "D", (DIRECT,), contact=d)["status"], "relay_payload_limit")
        self.assertEqual(dispatch(b, "D", (DIRECT,), contact=d).status, "relay_payload_limit")
        b.set_relay_limit(4)
        self.assertEqual(d.accept(dispatch(b, "D", (DIRECT,), contact=d).packet).kind, "receipt")

    def test_preview_contact_resumes_after_restart_without_writes(self):
        parts = self.fragments()
        b = self.node("B", relay=True)
        b.accept(parts[2])
        b.accept(parts[0])
        b.close()
        b = self.node("B", relay=True)
        self.now = SECOND
        self.a.set_route_budget(5)
        paid = replace(VIA, cost=3)
        policy = replace(RELAYS, max_cost=3)
        routes = (DIRECT, paid)
        self.assertEqual(preview(self.a, "D", routes, policy)["projected"]["index"], 0)
        before = [(self.root/name).read_bytes() for name in ("A", "B")]
        for store in (self.a, b):
            store.db.execute("PRAGMA query_only=ON")
        self.now += SECOND
        report = preview(self.a, "D", routes, policy, contact=b)
        self.assertEqual(report, preview(self.a, "D", routes, policy, contact=b))
        self.assertEqual(report["status"], "ready")
        self.assertEqual(report["advertised_paths"], 1)
        self.assertEqual(report["projected"], dict(origin="A", message_id=MID.hex(), index=1,
                         medium="local", path=list(VIA.path), peer_partial_parts=2, total_parts=3,
                         frame_bytes=len(parts[1].frame.encode()), cost=3, budget_after=2))
        self.assertEqual(before, [(self.root/name).read_bytes() for name in ("A", "B")])
        for store in (self.a, b):
            store.db.execute("PRAGMA query_only=OFF")
        packet = dispatch(self.a, "D", routes, policy, contact=b).packet
        self.assertEqual(packet.frame.index, report["projected"]["index"])
        self.assertEqual(self.a.route_budget()["remaining"], 2)
        self.assertEqual(b.accept(packet).kind, "custody")

    def test_preview_contact_expiry(self):
        parts = self.fragments(2)
        d = self.node("D")
        d.accept(replace(parts[0], frame=replace(parts[0].frame, lifetime=1)))
        self.now = SECOND-1
        self.assertEqual(preview(self.a, "D", (DIRECT,), contact=d)["projected"]["index"], 1)
        self.now = SECOND
        report = preview(self.a, "D", (DIRECT,), contact=d)
        self.assertEqual(report["status"], "peer_expired")
        self.assertIsNone(report["projected"])
        self.assertEqual(d.db.execute("SELECT state FROM messages").fetchone()[0], "partial")
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), contact=d).status, "peer_expired")
        self.assertEqual(d.status("A", MID), "expired")
        # Reclaiming the expired slot moves its ID into the replay history.
        d.accept(replace(DATA, origin="E"))
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), contact=d).status, "peer_retired")
        self.assertEqual(self.a.db.execute("SELECT sum(attempts) FROM frames").fetchone()[0], 0)

    def test_peer_retired_after_lost_receipt_preserves_credit_and_falls_back(self):
        d = self.node("D")
        paid = replace(DIRECT, cost=3)
        policy = Policy(max_cost=3)
        self.a.set_bandwidth(100)
        first = dispatch(self.a, "D", (paid,), policy, contact=d)
        self.assertEqual(d.accept(first.packet).kind, "receipt")
        self.assertTrue(d.forget("A", MID))
        d.close()
        d = self.node("D")
        self.now = 2*SECOND
        before = self.a.bandwidth()
        d.db.execute("PRAGMA query_only=ON")
        report = preview(self.a, "D", (paid,), policy, contact=d)
        self.assertEqual(report["status"], "peer_retired")
        self.assertIsNone(report["projected"])
        self.assertNotIn(MID.hex(), json.dumps(report))
        d.db.execute("PRAGMA query_only=OFF")
        self.assertEqual(dispatch(self.a, "D", (paid,), policy, contact=d).status, "peer_retired")
        self.assertEqual(self.a.route_budget()["spent"], 3)
        self.assertEqual(self.a.bandwidth(), before)
        self.assertEqual(self.a.db.execute("SELECT attempts FROM frames").fetchone()[0], 1)
        self.assertEqual(self.a.status("A", MID), "queued")
        self.assertEqual(d.inbox(), [])
        self.a.enqueue("D", MID[::-1], b"next", priority=2)
        packet = dispatch(self.a, "D", (paid,), policy, contact=d).packet
        self.assertEqual(packet.frame.message_id, MID[::-1])
        self.assertEqual(d.accept(packet).kind, "receipt")
        self.assertEqual(self.a.route_budget()["spent"], 6)

    def test_peer_retired_window_uses_peer_clock_and_read_only_preview(self):
        tick = 0
        d = Store(self.root/"D", "D", "boot1", clock=lambda: tick)
        self.addCleanup(d.close)
        d.accept(DATA)
        d.forget("A", MID)
        tick = REPLAY_WINDOW - 1
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), contact=d).status, "peer_retired")
        tick += 1
        self.assertEqual(preview(self.a, "D", (DIRECT,), contact=d)["status"], "ready")
        self.assertEqual(d.db.execute("SELECT count(*) FROM retired").fetchone()[0], 1)
        decision = dispatch(self.a, "D", (DIRECT,), contact=d)
        self.assertEqual(d.accept(decision.packet).kind, "receipt")
        self.assertEqual(len(d.inbox()), 1)

    def test_peer_retired_is_local_to_contact_and_origin(self):
        b = self.node("B", relay=True)
        b.accept(replace(DATA, destination="B"))
        b.forget("A", MID)
        self.assertEqual(preview(self.a, "D", (VIA,), RELAYS, contact=b)["status"], "peer_retired")
        d = self.node("D")
        self.assertEqual(preview(self.a, "D", (DIRECT,), contact=d)["status"], "ready")
        sender = self.node("A", relay=True)
        sender.accept(replace(DATA, origin="E"))
        decision = dispatch(sender, "D", (VIA,), RELAYS, contact=b)
        self.assertEqual(decision.packet.origin, "E")
        self.assertEqual(b.accept(decision.packet).kind, "custody")

    def test_peer_complete_metadata_conflicts_do_not_charge(self):
        b = self.node("B", relay=True)
        b.accept(replace(DATA, destination="E"))
        d = self.node("D")
        d.accept(replace(DATA, frame=replace(DATA.frame, priority=2)))
        for contact, route in ((b, VIA), (d, DIRECT)):
            self.assertEqual(preview(self.a, "D", (route,), RELAYS, contact=contact)["status"],
                             "fragment_conflict")
            self.assertEqual(dispatch(self.a, "D", (route,), RELAYS, contact=contact).status,
                             "fragment_conflict")
        self.assertEqual(self.a.db.execute("SELECT attempts FROM frames").fetchone()[0], 0)

    def test_preview_contact_requires_consent(self):
        b = self.node("B", relay=True)
        b.close()  # Any attempt to inspect its database would fail.
        phone = replace(VIA, medium="phone")
        for route, status in ((phone, "dial_consent_required"), (DIRECT, "no_path")):
            report = preview(self.a, "D", (route,), RELAYS, contact=b)
            self.assertEqual(report["status"], status)
            self.assertIsNone(report["projected"])
        self.a.set_offline(True)
        self.assertEqual(preview(self.a, "D", (VIA,), RELAYS, contact=b)["status"], "offline")

    def test_restart_resume_only_gaps_then_recover_lost_receipt(self):
        parts = self.fragments()
        b = self.node("B", relay=True)
        for i in (2, 0):
            b.accept(self.a.outgoing("A", MID, index=i))
        b.close()
        self.now += SECOND
        b = self.node("B", relay=True)
        paid = replace(VIA, cost=2)
        policy = replace(RELAYS, max_cost=2)
        self.a.set_route_budget(2)
        decision = dispatch(self.a, "D", (DIRECT, paid), policy, contact=b)
        self.assertEqual(decision.route, paid)
        self.assertEqual(decision.packet.frame.index, 1)
        self.assertEqual(b.missing("A", MID), [1])
        self.assertEqual(self.a.route_budget()["spent"], 2)
        self.a.acknowledge(b.accept(decision.packet))
        self.assertEqual(self.a.status("A", MID), "relayed")
        d = self.node("D")
        d.accept(parts[0])
        d.accept(parts[2])
        packet = dispatch(b, "D", (DIRECT,), contact=d).packet
        self.assertEqual(packet.frame.index, 1)
        lost = d.accept(packet)
        self.assertEqual(b.status("A", MID), "queued")
        retry = dispatch(b, "D", (DIRECT,), contact=d)
        self.assertEqual(d.accept(retry.packet), lost)
        self.assertEqual([item.payload for item in d.inbox()], [bytes(range(3))])
        b.acknowledge(lost)
        self.assertEqual(b.status("A", MID), "delivered")

    def test_contact_backoff_skips_received_frames_without_charging(self):
        parts = self.fragments(2)
        d = self.node("D")
        d.accept(parts[0])
        paid = replace(DIRECT, cost=1)
        policy = Policy(max_cost=1)
        for due in (0, SECOND):
            self.now = due
            packet = dispatch(self.a, "D", (paid,), policy, contact=d).packet
            self.assertEqual(packet.frame.index, 1)
            self.assertEqual(dispatch(self.a, "D", (paid,), policy, contact=d).status, "no_due_frame")
        self.assertEqual(self.a.route_budget()["spent"], 2)
        self.assertEqual([r[0] for r in self.a.db.execute("SELECT attempts FROM frames ORDER BY idx")], [0, 2])
        self.a.accept(replace(DATA, frame=replace(DATA.frame, message_id=MID[::-1])))
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), contact=d).packet.frame.message_id, MID[::-1])

    def test_contact_last_index_in_maximum_set(self):
        parts = self.fragments(256)
        d = self.node("D")
        for part in parts[:-1]:
            d.accept(part)
        report = preview(self.a, "D", (DIRECT,), contact=d)
        self.assertEqual(report["projected"]["peer_partial_parts"], 255)
        self.assertEqual(report["projected"]["index"], 255)
        packet = dispatch(self.a, "D", (DIRECT,), contact=d).packet
        self.assertEqual(packet.frame.index, 255)
        self.assertEqual(d.accept(packet).kind, "receipt")
        self.assertEqual(d.inbox()[0].payload, bytes(range(256)))

    def test_budget_changes_during_contact_snapshot(self):
        d = self.node("D")
        other = self.node("A")

        def peer_clock():
            # Another sender connection can commit while the peer is sampled.
            other.set_route_budget(0)
            return self.now

        d.clock = peer_clock
        paid = replace(DIRECT, cost=1)
        report = preview(self.a, "D", (paid,), Policy(max_cost=1), contact=d)
        self.assertEqual(report["status"], "route_budget_exceeded")
        self.assertIsNone(report["projected"])
        self.a.set_route_budget(1)
        decision = dispatch(self.a, "D", (paid,), Policy(max_cost=1), contact=d)
        self.assertEqual(decision.status, "route_budget_exceeded")
        self.assertEqual(self.a.route_budget()["spent"], 0)
        self.assertEqual(self.a.db.execute("SELECT attempts FROM frames").fetchone()[0], 0)

    def test_contact_checks_before_exchange(self):
        d = self.node("D")
        d.set_offline(True)
        self.assertEqual(preview(self.a, "D", (DIRECT,), contact=d)["status"], "peer_offline")
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), contact=d).status, "peer_offline")
        self.assertEqual(dispatch(self.a, "D", (VIA,), RELAYS, contact=d).status, "no_path")
        d.set_offline(False)
        d.accept(replace(DATA, frame=replace(DATA.frame, count=2)))
        self.assertEqual(preview(self.a, "D", (DIRECT,), contact=d)["status"], "fragment_conflict")
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), contact=d).status, "fragment_conflict")
        b = self.node("B")
        self.assertEqual(dispatch(self.a, "D", (VIA,), RELAYS, contact=b).status, "relay_disabled")
        d.close()  # The following refusals must not query the peer.
        revoked = Policy(revoked=frozenset({"D"}))
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), revoked, contact=d).status, "untrusted")
        self.a.set_offline(True)
        self.assertEqual(dispatch(self.a, "D", (DIRECT,), contact=d).status, "offline")
        self.assertEqual(self.a.db.execute("SELECT attempts FROM frames").fetchone()[0], 0)

    def test_whole_message_and_priority(self):
        small = replace(DIRECT, limit=2)
        self.refused("payload_limit", small)
        mid = bytes(16)
        for i, hops in enumerate((3, 1)):
            self.a.accept(replace(DATA, frame=replace(DATA.frame, message_id=mid, priority=0,
                                                     index=i, count=2, payload=b"x", hops=hops)))
        # The higher-ranked message cannot travel three hops as a complete set.
        self.assertEqual(preview(self.a, "D", (VIA,), RELAYS)["projected"]["message_id"], MID.hex())
        self.assertEqual(dispatch(self.a, "D", (VIA,), RELAYS).packet.frame.message_id, MID)
        self.assertEqual(dispatch(self.a, "D", (VIA,), RELAYS).status, "hop_limit")
        self.assertEqual(dispatch(self.a, "D", (small,), RELAYS).packet.frame.message_id, mid)
        self.now += SECOND
        self.assertEqual(dispatch(self.a, "D", (small, VIA), RELAYS).route, VIA)

    def test_largest_fragment_must_fit_even_while_waiting_for_retry(self):
        self.a.cancel(MID)
        self.a.forget("A", MID)
        for i, payload in enumerate((bytes(1024), b"x")):
            self.a.accept(replace(DATA, frame=replace(DATA.frame, count=2, index=i, payload=payload)))
        slow = replace(DIRECT, limit=128)
        self.refused("payload_limit", slow)
        first = dispatch(self.a, "D", (slow, VIA), RELAYS)
        self.assertEqual(first.route, VIA)
        self.assertEqual(first.packet.frame.index, 0)
        self.assertEqual(dispatch(self.a, "D", (slow,)).status, "payload_limit")
        second = dispatch(self.a, "D", (slow, VIA), RELAYS)
        self.assertEqual(second.packet.frame.index, 1)
        self.assertEqual(second.route, VIA)

    def test_partition_outlasts_message(self):
        self.refused("no_path")
        self.now = 60*SECOND
        self.assertEqual(dispatch(self.a, "D", (DIRECT,)).status, "no_due_frame")
        self.assertEqual(self.a.status("A", MID), "expired")
        self.assertEqual(self.a.queue_status()["pending"], 0)

    def test_invalid_snapshots(self):
        for change in (dict(path=()), dict(path=("X",)*9), dict(limit=0), dict(limit=1025),
                       dict(delivery_percent=101), dict(verified=1), dict(medium="unknown"),
                       dict(cost=-1), dict(queue_ms=-1), dict(expires_ns=-1)):
            with self.assertRaises(ValueError):
                replace(DIRECT, **change)
        with self.assertRaises(ValueError):
            dispatch(self.a, "D", (DIRECT,)*(MAX_ROUTES+1))
        self.assertEqual(self.a.pending(), [("A", MID)])


if __name__ == "__main__":
    unittest.main()
