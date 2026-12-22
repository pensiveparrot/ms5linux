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


def dispatch(store: Store, destination, routes: tuple[Route, ...], policy=Policy()):
    """Reserve at most one frame. The harness decides whether the simulated transfer succeeds."""
    handle(destination)
    if type(routes) is not tuple or len(routes) > MAX_ROUTES or not all(isinstance(r, Route) for r in routes):
        raise ValueError("expected a bounded route snapshot")
    with store.transaction() as db:
        now = store._tick()
        if store._offline():
            return Decision("offline")
        remaining = store._route_budget()["remaining"]
        eligible = []
        reason = "no_path"
        for route in sorted(routes, key=Route.rank):
            refusal = policy.refusal(store.node, destination, route, now)
            if not refusal and route.cost > remaining:
                refusal = "route_budget_exceeded"
            if not refusal:
                eligible.append(route)
            elif reason == "no_path":
                reason = refusal
        if not eligible:
            return Decision(reason)

        reason = "no_due_frame"
        for row in store._scheduled(destination, 1024, now):
            origin = row["origin"]
            if origin in policy.revoked:
                reason = "untrusted"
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
                    packet = store._reserve(row, decode(row["data"], route.limit), now)
                    if route.cost:
                        db.execute("UPDATE owner SET spent=spent+?", (route.cost,))
                    return Decision("reserved", route, packet)
        return Decision(reason)
