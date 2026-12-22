"""Offline MS5P contact and route policy drills using synthetic link advertisements."""
from dataclasses import replace
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from ms5p import Frame
from ms5p_routes import MAX_ROUTES, Policy, Route, dispatch
from ms5p_store import Message, SECOND, Store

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
        decision = dispatch(self.a, "D", routes, policy)
        self.assertEqual(decision.status, reason)
        self.assertIsNone(decision.packet)
        self.assertIsNone(decision.route)
        self.assertEqual(self.a.status("A", MID), "queued")
        self.assertEqual(self.a.db.execute("SELECT attempts FROM frames").fetchone()[0], 0)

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

    def test_whole_message_and_priority(self):
        small = replace(DIRECT, limit=2)
        self.refused("payload_limit", small)
        mid = bytes(16)
        for i, hops in enumerate((3, 1)):
            self.a.accept(replace(DATA, frame=replace(DATA.frame, message_id=mid, priority=0,
                                                     index=i, count=2, payload=b"x", hops=hops)))
        # The higher-ranked message cannot travel three hops as a complete set.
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
