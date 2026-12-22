"""Bounded MS5P route selection for synthetic link snapshots. No discovery or network I/O."""
from dataclasses import dataclass

from ms5p import decode
from ms5p_store import Message, Store, handle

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


def _partials(contact, destination):
    """Snapshot one simulated next hop. Release its lock before reserving locally."""
    with contact.transaction() as db:
        contact._tick()
        if contact._offline():
            return None
        rows = db.execute("""SELECT origin, mid, parts, priority, idx
            FROM messages JOIN frames USING(origin, mid)
            WHERE destination=? AND state='partial'""", (destination,))
        partials = {}
        for origin, mid, count, priority, index in rows:
            key = origin, mid
            present = partials[key][2] if key in partials else 0
            partials[key] = count, priority, present | (1 << index)
        return partials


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


def _select(store, destination, eligible, policy, now, partials):
    """Choose a due frame in the current snapshot without reserving it."""
    db = store.db
    reason = "no_due_frame"
    available = store._available(now)
    for row in store._scheduled(destination, 1024, now):
        origin = row["origin"]
        if origin in policy.revoked:
            reason = "untrusted"
            continue
        partial = partials.get((origin, row["mid"]))
        present = 0
        if partial is not None:
            count, priority, present = partial
            if (count, priority) != (row["parts"], row["priority"]):
                reason = "fragment_conflict"
                continue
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
                return "ready", route, row
    return reason, None, None


def preview(store: Store, destination, routes: tuple[Route, ...], policy=Policy()):
    """Project a local dispatch. Never query a peer or return frame contents."""
    _validate(destination, routes)
    store.db.execute("BEGIN")
    with store.db:
        now = store._now()
        offline = store._offline()
        details = []
        eligible, status, remaining = _eligible(store, destination, routes, policy, now, details=details)
        route = None
        if offline:
            status = "offline"
        elif eligible:
            status, route, row = _select(store, destination, eligible, policy, now, {})
        report = dict(destination=destination, as_of_ns=now, offline=offline, status=status,
                      routes=details, advertised_paths=sum(r["status"] != "no_path" for r in details),
                      permitted_paths=len(eligible), remaining_budget=remaining, projected=None)
        if route is not None:
            frame = decode(row["data"], route.limit)
            report["projected"] = dict(path=list(route.path), medium=route.medium,
                                       origin=row["origin"], message_id=row["mid"].hex(),
                                       index=frame.index, frame_bytes=len(row["data"]),
                                       cost=route.cost, budget_after=remaining-route.cost)
        return report


def dispatch(store: Store, destination, routes: tuple[Route, ...], policy=Policy(), *, contact=None):
    """Reserve at most one frame. The harness decides whether the simulated transfer succeeds."""
    _validate(destination, routes)
    partials = {}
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
        partials = _partials(contact, destination)
    with store.transaction() as db:
        now = store._tick()
        if store._offline():
            return Decision("offline")
        if partials is None:
            return Decision("peer_offline")
        eligible, reason, _ = _eligible(store, destination, routes, policy, now)
        if not eligible:
            return Decision(reason)

        status, route, row = _select(store, destination, eligible, policy, now, partials)
        if route is None:
            return Decision(status)
        packet = store._reserve(row, decode(row["data"], route.limit), now)
        if route.cost:
            db.execute("UPDATE owner SET spent=spent+?", (route.cost,))
        return Decision("reserved", route, packet)
