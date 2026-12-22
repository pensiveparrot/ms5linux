"""Bounded MS5P route selection for synthetic link snapshots. No discovery or network I/O."""
from collections import Counter
from dataclasses import dataclass

from ms5p import decode
from ms5p_store import REPLAY_WINDOW, Message, Store, handle, remote_slots

MAX_ROUTES = 64


def bounded(value, low, high):
    if type(value) is not int or not low <= value <= high:
        raise ValueError("route metric or policy outside bounds")


@dataclass(frozen=True)
class Route:
    """Path excludes the local node. Metrics and payload limit cover the whole path."""
    path: tuple[str, ...]
    expires_ns: int
    medium: str = "local"
    available: bool = False
    verified: bool = False
    limit: int = 1024
    metered: bool = False
    cost: int = 0
    delivery_percent: int = 0
    queue_ms: int = 0

    def __post_init__(self):
        if type(self.path) is not tuple or not 1 <= len(self.path) <= 8:
            raise ValueError("expected one to eight hops")
        for peer in self.path:
            handle(peer)
        if self.medium not in ("local", "phone", "cable"):
            raise ValueError("unknown simulated link")
        if any(type(v) is not bool for v in (self.available, self.verified, self.metered)):
            raise ValueError("invalid link flags")
        bounded(self.expires_ns, 0, 2**63-1)
        bounded(self.limit, 1, 1024)
        bounded(self.cost, 0, 2**31-1)
        bounded(self.delivery_percent, 0, 100)
        bounded(self.queue_ms, 0, 2**31-1)

    def rank(self):
        return (len(self.path) > 1, self.cost, self.metered, -self.delivery_percent,
                self.queue_ms, len(self.path), self.path, self.medium, -self.limit, -self.expires_ns)


@dataclass(frozen=True)
class Policy:
    allow_relays: bool = False
    allow_metered: bool = False
    max_cost: int = 0
    dial_peer: str | None = None
    revoked: frozenset[str] = frozenset()

    def __post_init__(self):
        if type(self.allow_relays) is not bool or type(self.allow_metered) is not bool:
            raise ValueError("invalid consent flags")
        bounded(self.max_cost, 0, 2**31-1)
        if self.dial_peer is not None:
            handle(self.dial_peer)
        if type(self.revoked) is not frozenset:
            raise ValueError("expected a frozen set of revoked handles")
        for peer in self.revoked:
            handle(peer)

    def refusal(self, node, destination, route, now):
        if route.path[-1] != destination or not route.available or route.expires_ns <= now:
            return "no_path"
        if node in route.path or len(set(route.path)) != len(route.path):
            return "loop"
        if not route.verified or self.revoked.intersection(route.path):
            return "untrusted"
        if len(route.path) > 1 and not self.allow_relays:
            return "relay_disabled"
        if route.medium == "phone" and self.dial_peer != route.path[0]:
            return "dial_consent_required"
        if route.metered and not self.allow_metered:
            return "metered_disabled"
        if route.cost > self.max_cost:
            return "over_budget"
        return None


@dataclass(frozen=True)
class Decision:
    status: str
    route: Route | None = None
    packet: Message | None = None
    retry_after_ns: int | None = None


@dataclass
class _Inventory:
    partials: dict[tuple[str, bytes], int]
    relay_limit: int | None
    retained: dict[tuple[str, bytes], tuple[str, int, int]]
    expired: set[tuple[str, bytes]]
    retired: set[tuple[str, bytes]]
    full_origins: set
    remote_slots: int
    delays: dict[str, int]
    new_origin_delay: int

    def admission_delay(self, key):
        # Receiving a missing fragment spends a token even for an existing
        # partial message. A duplicate probe for a completed message does not.
        if key in self.retained and key not in self.partials:
            return 0
        return self.delays.get(key[0], self.new_origin_delay)

    def refusal(self, key, destination, row):
        # Reclaimable storage does not imply the peer can reuse this ID.
        if key in self.retired:
            return "peer_retired"
        if key in self.expired:
            return "peer_expired"
        if key in self.retained:
            if self.retained[key] != (destination, row["parts"], row["priority"]):
                return "fragment_conflict"
            return None
        if not self.remote_slots:
            return "peer_quota_full"
        if key[0] in self.full_origins:
            return "peer_origin_quota_full"
        return None


def _contact_snapshot(contact, destination, *, read_only=False):
    """Release the peer snapshot before rechecking the sender."""
    snapshot = contact.read_snapshot if read_only else contact.transaction
    with snapshot() as db:
        now = contact._now() if read_only else contact._tick()
        if contact._offline():
            return None
        # A read-only preview must project the same expiry as _tick without
        # deleting rows. All destinations compete for the node's slots.
        counts = Counter()
        retained = {}
        expired = set()
        retired = {(origin, mid) for origin, mid in db.execute(
            "SELECT origin, mid FROM retired WHERE tick>?", (now - REPLAY_WINDOW,))}
        rows = db.execute("SELECT origin, mid, destination, parts, priority, state, expires FROM messages")
        for origin, mid, dest, count, priority, state, expires in rows:
            key = origin, mid
            if state == "expired" or (state in ("partial", "queued", "relayed") and expires <= now):
                expired.add(key)
                continue
            counts[origin] += 1
            retained[key] = dest, count, priority
        capacity, per_origin = db.execute("SELECT capacity,per_origin FROM owner").fetchone()
        slots = remote_slots(capacity, sum(counts.values()), counts[contact.node])
        full = {origin for origin, count in counts.items() if count >= per_origin}
        rows = db.execute("""SELECT origin, mid, idx
            FROM messages JOIN frames USING(origin, mid)
            WHERE destination=? AND state='partial' AND expires>?""", (destination, now))
        partials = {}
        for origin, mid, index in rows:
            key = origin, mid
            partials[key] = partials.get(key, 0) | (1 << index)
        limit = contact._relay_limit() if contact.node != destination else None
        return _Inventory(partials, limit, retained, expired, retired, full, slots,
                          *contact._admission_delays(now))


def _missing_due(db, row, present, now, available):
    reason = "no_due_frame"
    for part in db.execute("""SELECT idx, data, attempts FROM frames
            WHERE origin=? AND mid=? AND retry_at<=? ORDER BY retry_at, idx""",
            (row["origin"], row["mid"], now)):
        if not present & (1 << part["idx"]):
            if len(part["data"]) <= available:
                return dict(row, data=part["data"], attempts=part["attempts"]), None
            reason = "bandwidth_limited"
    return None, reason


def _eligible(store, destination, routes, policy, now, *, details=None):
    remaining = store._route_budget()["remaining"]
    eligible = []
    reason = "no_path"
    for route in sorted(routes, key=Route.rank):
        refusal = policy.refusal(store.node, destination, route, now)
        if not refusal and route.cost > remaining:
            refusal = "route_budget_exceeded"
        if details is not None and route.path[-1] == destination:
            details.append(dict(path=list(route.path), medium=route.medium, cost=route.cost,
                                status=refusal or "permitted"))
        if not refusal:
            eligible.append(route)
        elif reason == "no_path":
            reason = refusal
    return eligible, reason, remaining


def _validate(destination, routes):
    handle(destination)
    if type(routes) is not tuple or len(routes) > MAX_ROUTES or not all(isinstance(r, Route) for r in routes):
        raise ValueError("expected a bounded route snapshot")


def _select(store, destination, eligible, policy, now, peer):
    """Choose a due frame in the current snapshot without reserving it."""
    db = store.db
    reason = "no_due_frame"
    retry_after = None
    available = store._available(now)
    relay_limit = store._relay_limit()
    for row in store._scheduled(destination, 1024, now):
        origin = row["origin"]
        if origin in policy.revoked:
            reason = "untrusted"
            continue
        if origin != store.node and row["largest"] > relay_limit:
            reason = "relay_payload_limit"
            continue
        present = 0
        if peer is not None:
            if peer.relay_limit is not None and row["largest"] > peer.relay_limit:
                reason = "peer_relay_payload_limit"
                continue
            key = origin, row["mid"]
            refusal = peer.refusal(key, destination, row)
            if refusal:
                reason = refusal
                continue
            present = peer.partials.get(key, 0)
        if present or len(row["data"]) > available:
            row, blocked = _missing_due(db, row, present, now, available)
            if row is None:
                if blocked != "no_due_frame":
                    reason = blocked
                continue
        # Even fragments already awaiting retry must fit the selected path.
        hops = min(decode(part[0]).hops for part in db.execute(
            "SELECT data FROM frames WHERE origin=? AND mid=?", (origin, row["mid"])))
        for route in eligible:
            if origin in route.path:
                reason = "loop"
            elif route.limit < row["largest"]:
                reason = "payload_limit"
            elif len(route.path) > hops:
                reason = "hop_limit"
            else:
                delay = peer.admission_delay((origin, row["mid"])) if peer is not None else 0
                if not delay:
                    return "ready", route, row, None
                if retry_after is None or delay < retry_after:
                    retry_after = delay
                break  # All eligible paths here use the same explicit contact.
    if retry_after is not None:
        return "peer_rate_limited", None, None, retry_after
    return reason, None, None, None


def _route_report(store, destination, routes, policy, now):
    details = []
    eligible, status, remaining = _eligible(store, destination, routes, policy, now, details=details)
    offline = store._offline()
    report = dict(destination=destination, as_of_ns=now, offline=offline,
                  status="offline" if offline else status, routes=details,
                  advertised_paths=sum(r["status"] != "no_path" for r in details),
                  permitted_paths=len(eligible), remaining_budget=remaining, projected=None)
    return report, eligible


def preview(store: Store, destination, routes: tuple[Route, ...], policy=Policy(), *, contact=None):
    """Project a dispatch, optionally using an explicitly supplied simulated next hop."""
    _validate(destination, routes)
    peer = None
    if contact is not None:
        routes = tuple(route for route in routes if route.path[0] == contact.node)
        with store.read_snapshot():
            report, eligible = _route_report(store, destination, routes, policy, store._now())
            if report["offline"] or not eligible:
                return report
            if contact.node != destination and not contact.relay:
                report["status"] = "relay_disabled"
                return report
        peer = _contact_snapshot(contact, destination, read_only=True)

    with store.read_snapshot():
        now = store._now()
        report, eligible = _route_report(store, destination, routes, policy, now)
        if report["offline"]:
            return report
        if peer is not None and peer.relay_limit is not None:
            report["peer_relay_limit"] = peer.relay_limit
        if contact is not None and peer is None:
            report["status"] = "peer_offline"
            return report
        if not eligible:
            return report
        status, route, row, delay = _select(store, destination, eligible, policy, now, peer)
        report["status"] = status
        if delay is not None:
            report["retry_after_ns"] = delay
        if route is not None:
            frame = decode(row["data"], route.limit)
            projected = dict(path=list(route.path), medium=route.medium,
                             origin=row["origin"], message_id=row["mid"].hex(),
                             index=frame.index, frame_bytes=len(row["data"]),
                             cost=route.cost, budget_after=report["remaining_budget"]-route.cost)
            if contact is not None:
                present = peer.partials.get((row["origin"], row["mid"]), 0)
                projected["peer_partial_parts"] = present.bit_count()
                projected["total_parts"] = frame.count
            report["projected"] = projected
        return report


def dispatch(store: Store, destination, routes: tuple[Route, ...], policy=Policy(), *, contact=None):
    """Reserve at most one frame. The harness decides whether the simulated transfer succeeds."""
    _validate(destination, routes)
    peer = None
    if contact is not None:
        routes = tuple(route for route in routes if route.path[0] == contact.node)
        # Check consent before consulting the peer. Recheck under the reservation
        # lock because expiry, offline state and remaining funds can change.
        with store.transaction():
            now = store._tick()
            if store._offline():
                return Decision("offline")
            eligible, reason, _ = _eligible(store, destination, routes, policy, now)
            if not eligible:
                return Decision(reason)
        if contact.node != destination and not contact.relay:
            return Decision("relay_disabled")
        peer = _contact_snapshot(contact, destination)
    with store.transaction() as db:
        now = store._tick()
        if store._offline():
            return Decision("offline")
        if contact is not None and peer is None:
            return Decision("peer_offline")
        eligible, reason, _ = _eligible(store, destination, routes, policy, now)
        if not eligible:
            return Decision(reason)

        status, route, row, delay = _select(store, destination, eligible, policy, now, peer)
        if route is None:
            return Decision(status, retry_after_ns=delay)
        packet = store._reserve(row, decode(row["data"], route.limit), now)
        if route.cost:
            db.execute("UPDATE owner SET spent=spent+?", (route.cost,))
        return Decision("reserved", route, packet)
