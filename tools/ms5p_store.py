"""Offline MS5P custody model for synthetic DATA. No network or authentication."""
from contextlib import contextmanager
from dataclasses import dataclass, replace
from pathlib import Path
from random import randint
import sqlite3
from time import monotonic_ns

from ms5p import HEADER, Frame, check_length, data_frames, decode

SCHEMA_VERSION = 10
SECOND = 1_000_000_000
MAX_FRAME = HEADER.size + 1024
FRAGMENT_INTERVAL = SECOND // 16
BURST = 256
MAX_ORIGINS = 4096
REPLAY_WINDOW = 86400 * SECOND
REPLAY_LIMIT = 4096
MAX_ROUTE_COST = 2**63 - 1


def fragment_delay(full_at, now):
    # The next admission adds one interval of debt to the origin's bucket.
    return max(0, full_at - now - (BURST - 1) * FRAGMENT_INTERVAL)


class RateLimited(ValueError):
    def __init__(self, retry_after_ns):
        self.retry_after_ns = retry_after_ns
        super().__init__(f"fragment rate limited, retry in {retry_after_ns} ns")


@dataclass(frozen=True)
class Message:
    origin: str
    destination: str
    frame: Frame
    rest: tuple[Frame, ...] = ()

    @property
    def payload(self):
        return b"".join(part.payload for part in (self.frame, *self.rest))


@dataclass(frozen=True)
class Notice:
    """Trusted test event, never decoded from peer input."""
    origin: str
    destination: str
    message_id: bytes
    issuer: str
    kind: str


def handle(value):
    if not isinstance(value, str) or not value.isascii() or not value.isalnum() or len(value) > 64:
        raise ValueError("expected a short local identity handle")
    return value


def remote_slots(capacity, used, local):
    """Keep one slot for local submissions until the first local message is retained."""
    return max(0, capacity - used - int(local == 0))


def check_quotas(capacity, per_origin):
    if type(capacity) is not int or type(per_origin) is not int or not 1 <= per_origin <= capacity <= 4096:
        raise ValueError("invalid custody quotas")


def migrate(db):
    version = db.execute("PRAGMA user_version").fetchone()[0]
    if version == SCHEMA_VERSION:
        return False
    if version not in range(SCHEMA_VERSION):
        raise ValueError("unsupported custody database version")
    if version < 3:
        migrate_frames(db, version)
    if version < 4:
        db.execute("CREATE TABLE admission (origin TEXT PRIMARY KEY, full_at INTEGER NOT NULL)")
        db.execute("CREATE INDEX refill ON admission(full_at)")
    if version < 5:
        migrate_retired(db)
    if version < 6:
        db.execute("ALTER TABLE owner ADD COLUMN spent INTEGER NOT NULL DEFAULT 0")
        db.execute(f"ALTER TABLE owner ADD COLUMN ceiling INTEGER NOT NULL DEFAULT {MAX_ROUTE_COST}")
    if version < 7:
        db.execute("""CREATE TABLE bandwidth (rate INTEGER NOT NULL, credit INTEGER NOT NULL,
                    tick INTEGER NOT NULL)""")
    if version < 8:
        db.execute("""CREATE TABLE confirmations (
            origin TEXT, mid BLOB, issuer TEXT NOT NULL, kind TEXT NOT NULL, tick INTEGER,
            PRIMARY KEY (origin, mid),
            FOREIGN KEY (origin, mid) REFERENCES messages(origin, mid) ON DELETE CASCADE)""")
    if version < 9:
        db.execute("""ALTER TABLE owner ADD COLUMN relay_limit INTEGER NOT NULL DEFAULT 1024
                      CHECK(relay_limit BETWEEN 1 AND 1024)""")
    db.execute("""ALTER TABLE owner ADD COLUMN capacity INTEGER NOT NULL DEFAULT 256
                  CHECK(capacity BETWEEN 1 AND 4096)""")
    db.execute("""ALTER TABLE owner ADD COLUMN per_origin INTEGER NOT NULL DEFAULT 64
                  CHECK(per_origin BETWEEN 1 AND capacity)""")
    db.execute(f"PRAGMA user_version={SCHEMA_VERSION}")
    return version < 10  # Earlier schemas had no stored quotas.


def migrate_retired(db):
    db.execute("""CREATE TABLE retired (seq INTEGER PRIMARY KEY, origin TEXT, mid BLOB,
                tick INTEGER NOT NULL, UNIQUE (origin, mid))""")
    db.execute("CREATE INDEX retired_time ON retired(tick)")
    # Cover both explicit deletion and automatic expiry reclamation atomically.
    db.execute(f"""CREATE TRIGGER remember_remote AFTER DELETE ON messages
        WHEN OLD.origin != (SELECT node FROM owner)
        BEGIN
            INSERT INTO retired(origin,mid,tick) SELECT OLD.origin, OLD.mid, tick FROM owner;
            DELETE FROM retired WHERE seq=(SELECT min(seq) FROM retired)
                AND (SELECT count(*) FROM retired) > {REPLAY_LIMIT};
        END""")


def migrate_frames(db, version):
    """Separate scheduling of fragments from whole-message custody, preserving v1/v2 rows."""
    if version == 0:
        db.execute("CREATE TABLE owner (node TEXT PRIMARY KEY, epoch TEXT, tick INTEGER)")
    else:
        db.execute("DROP TRIGGER IF EXISTS clear_rotation")
        db.execute("ALTER TABLE messages RENAME TO legacy")
    if version < 2:
        db.execute("ALTER TABLE owner ADD COLUMN offline INTEGER NOT NULL DEFAULT 0")
        db.execute("CREATE TABLE rotation (destination TEXT PRIMARY KEY, priority INTEGER NOT NULL)")
    db.execute("""CREATE TABLE messages (
        origin TEXT, mid BLOB, destination TEXT, expires INTEGER, state TEXT,
        priority INTEGER, parts INTEGER, largest INTEGER, PRIMARY KEY (origin, mid))""")
    db.execute("""CREATE TABLE frames (
        origin TEXT, mid BLOB, idx INTEGER, data BLOB, attempts INTEGER, retry_at INTEGER,
        PRIMARY KEY (origin, mid, idx),
        FOREIGN KEY (origin, mid) REFERENCES messages(origin, mid) ON DELETE CASCADE)""")
    db.execute("""CREATE TRIGGER clear_rotation AFTER DELETE ON messages
        WHEN NOT EXISTS (SELECT 1 FROM messages WHERE destination=OLD.destination)
        BEGIN DELETE FROM rotation WHERE destination=OLD.destination; END""")
    if version:
        for row in db.execute("SELECT * FROM legacy ORDER BY rowid"):
            frame = decode(row["data"])
            if frame.kind != 4 or frame.count != 1 or frame.message_id != row["mid"]:
                raise ValueError("invalid legacy DATA record")
            db.execute("INSERT INTO messages VALUES (?,?,?,?,?,?,1,?)",
                       (row["origin"], row["mid"], row["destination"], row["expires"],
                        row["state"], frame.priority, len(frame.payload)))
            db.execute("INSERT INTO frames VALUES (?,?,0,?,?,?)",
                       (row["origin"], row["mid"], row["data"],
                        row["attempts"] if version == 2 else 0, row["retry_at"] if version == 2 else 0))
        db.execute("DROP TABLE legacy")


class Store:
    """Each operation commits before returning. Use a new epoch on uncertain clock continuity."""

    def __init__(self, path: Path, node, epoch, *, relay=False, clock=monotonic_ns,
                 capacity=None, per_origin=None):
        self.node = handle(node)
        self.epoch = handle(epoch)
        self.relay = relay
        self.clock = clock
        self.db = sqlite3.connect(path, isolation_level=None, timeout=2)
        try:
            self.db.row_factory = sqlite3.Row
            self.db.execute("PRAGMA synchronous=FULL")
            self.db.execute("PRAGMA journal_mode=DELETE")
            self.db.execute("PRAGMA foreign_keys=ON")
            with self.transaction() as db:
                initializing = migrate(db)
                owner = db.execute("SELECT * FROM owner").fetchone()
                if owner is None:
                    db.execute("INSERT INTO owner(node,epoch,tick) VALUES (?,?,?)", (node, epoch, self.clock()))
                    owner = db.execute("SELECT * FROM owner").fetchone()
                    initializing = True
                if owner["node"] != node:
                    raise ValueError("store belongs to another node")
                limits = (owner["capacity"], owner["per_origin"])
                requested = (capacity if capacity is not None else limits[0],
                             per_origin if per_origin is not None else limits[1])
                check_quotas(*requested)
                if requested != limits:
                    if not initializing:
                        raise ValueError("custody quotas differ from store, use set_quotas")
                    db.execute("UPDATE owner SET capacity=?, per_origin=?", requested)
                if owner["epoch"] != epoch:
                    now = self.clock()
                    # Elapsed time is unknown. Restart the hold for retained IDs.
                    db.execute("UPDATE retired SET tick=?", (now,))
                    db.execute("DELETE FROM admission")
                    db.execute("UPDATE confirmations SET tick=NULL")
                    db.execute("UPDATE bandwidth SET tick=?", (now,))
                    db.execute("UPDATE messages SET state='expired' WHERE state IN ('partial','queued','relayed')")
                    db.execute("UPDATE owner SET epoch=?, tick=?", (epoch, now))
        except BaseException:
            self.db.close()
            raise

    def close(self):
        self.db.close()

    @contextmanager
    def transaction(self):
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            yield self.db

    @contextmanager
    def read_snapshot(self):
        """Hold a consistent read without persisting the simulator clock."""
        self.db.execute("BEGIN")
        with self.db:
            yield self.db

    def _now(self):
        owner = self.db.execute("SELECT * FROM owner").fetchone()
        now = self.clock()
        if owner["epoch"] != self.epoch or now < owner["tick"]:
            raise ValueError("uncertain clock continuity, reopen with a fresh epoch")
        return now

    def _tick(self):
        now = self._now()
        self.db.execute("UPDATE owner SET tick=?", (now,))
        self.db.execute("DELETE FROM retired WHERE tick<=?", (now - REPLAY_WINDOW,))
        self.db.execute("""UPDATE messages SET state='expired'
            WHERE state IN ('partial','queued','relayed') AND expires <= ?""", (now,))
        return now

    def _find(self, origin, mid):
        return self.db.execute("SELECT * FROM messages WHERE origin=? AND mid=?", (origin, mid)).fetchone()

    def set_offline(self, offline):
        if type(offline) is not bool:
            raise ValueError("expected a boolean offline setting")
        with self.transaction() as db:
            self._tick()
            db.execute("UPDATE owner SET offline=?", (offline,))

    @property
    def capacity(self):
        return self.db.execute("SELECT capacity FROM owner").fetchone()[0]

    @property
    def per_origin(self):
        return self.db.execute("SELECT per_origin FROM owner").fetchone()[0]

    def set_quotas(self, capacity, per_origin):
        """Change new-message limits without evicting existing custody records."""
        check_quotas(capacity, per_origin)
        with self.transaction() as db:
            self._tick()
            db.execute("UPDATE owner SET capacity=?, per_origin=?", (capacity, per_origin))

    def set_relay_limit(self, limit):
        """Set the node's forwarding ceiling in payload bytes per fragment."""
        if type(limit) is not int or not 1 <= limit <= 1024:
            raise ValueError("relay payload limit must be 1..1024 bytes")
        with self.transaction() as db:
            self._tick()
            db.execute("UPDATE owner SET relay_limit=?", (limit,))

    def _relay_limit(self):
        return self.db.execute("SELECT relay_limit FROM owner").fetchone()[0]

    def set_route_budget(self, ceiling):
        """Set an absolute cumulative ceiling. Never reset previous charges."""
        if type(ceiling) is not int or not 0 <= ceiling <= MAX_ROUTE_COST:
            raise ValueError("invalid route budget")
        with self.transaction() as db:
            self._tick()
            db.execute("UPDATE owner SET ceiling=?", (ceiling,))

    def _route_budget(self):
        spent, ceiling = self.db.execute("SELECT spent, ceiling FROM owner").fetchone()
        return dict(spent=spent, ceiling=ceiling, remaining=max(0, ceiling - spent))

    def route_budget(self):
        with self.transaction():
            self._tick()
            return self._route_budget()

    def _bandwidth(self, now):
        # Scale bytes by SECOND to retain fractional refill without floating point.
        row = self.db.execute("SELECT rate, credit, tick FROM bandwidth").fetchone()
        if row is None:
            return None
        rate, credit, tick = row
        capacity = max(MAX_FRAME, rate)
        return rate, min(capacity * SECOND, credit + (now - tick) * rate)

    def set_bandwidth(self, rate):
        """Set aggregate outgoing frame bytes per second, or None for unlimited."""
        if rate is not None and (type(rate) is not int or not 1 <= rate <= 2**31-1):
            raise ValueError("invalid bandwidth")
        with self.transaction() as db:
            now = self._tick()
            previous = self._bandwidth(now)
            db.execute("DELETE FROM bandwidth")
            if rate is not None:
                credit = max(MAX_FRAME, rate) * SECOND
                if previous is not None:
                    credit = min(credit, previous[1])
                db.execute("INSERT INTO bandwidth VALUES (?,?,?)", (rate, credit, now))

    def bandwidth(self):
        with self.transaction():
            current = self._bandwidth(self._tick())
            if current is None:
                return None
            rate, credit = current
            return dict(bytes_per_second=rate, capacity=max(MAX_FRAME, rate), available=credit // SECOND)

    def _available(self, now):
        current = self._bandwidth(now)
        return MAX_FRAME if current is None else current[1] // SECOND

    def _offline(self):
        return bool(self.db.execute("SELECT offline FROM owner").fetchone()[0])

    def _notice(self, row):
        if row["state"] in ("inbox", "delivered"):
            issuer, kind = row["destination"], "receipt"
        elif row["state"] in ("queued", "relayed") and row["origin"] != self.node:
            issuer, kind = self.node, "custody"
        else:
            return None
        return Notice(row["origin"], row["destination"], row["mid"], issuer, kind)

    def enqueue(self, destination, mid, payload, *, limit=1024, hops=8, priority=0, lifetime=86400):
        """Commit one complete local object, or return its retained state on an exact retry."""
        if handle(destination) == self.node:
            raise ValueError("choose a different destination")
        frames = data_frames(payload, mid, hops, priority, lifetime, limit)
        encoded = tuple(frame.encode(limit) for frame in frames)
        key = self.node, mid
        with self.transaction() as db:
            now = self._tick()
            old = self._find(*key)
            if old:
                saved = db.execute("SELECT data FROM frames WHERE origin=? AND mid=? ORDER BY idx", key)
                if old["destination"] != destination or tuple(r[0] for r in saved) != encoded:
                    raise ValueError("conflicting message ID")
                return old["state"]
            self._admit(self.node)
            db.execute("""INSERT INTO messages VALUES (?,?,?,?,'queued',?,?,?)""",
                       (*key, destination, now + lifetime*SECOND, priority, len(frames), len(frames[0].payload)))
            db.executemany("INSERT INTO frames VALUES (?,?,?,?,0,?)",
                           ((*key, i, raw, now) for i, raw in enumerate(encoded)))
            return "queued"

    def accept(self, message):
        """Queue locally or simulate verified receipt by a relay or destination."""
        origin, destination, frame = handle(message.origin), handle(message.destination), message.frame
        if origin == destination or frame.kind != 4 or message.rest:
            raise ValueError("submit one DATA fragment between different nodes")
        raw = frame.encode()
        if self.node != destination:
            if not frame.hops:
                raise ValueError("no remaining hops")
            if self.node != origin and not self.relay:
                raise ValueError("relay disabled")
        with self.transaction() as db:
            now = self._tick()
            if origin != self.node and self._offline():
                raise ValueError("node offline")
            key = origin, frame.message_id
            old = self._find(*key)
            if old:
                if (old["destination"] != destination or old["parts"] != frame.count
                        or old["priority"] != frame.priority):
                    raise ValueError("conflicting message ID")
                prior = db.execute("SELECT data FROM frames WHERE origin=? AND mid=? AND idx=?",
                                   (*key, frame.index)).fetchone()
                if prior:
                    if decode(prior["data"]).payload != frame.payload:
                        raise ValueError("conflicting fragment payload")
                    return self._notice(old)
                if old["state"] != "partial":
                    return None
            elif db.execute("SELECT 1 FROM retired WHERE origin=? AND mid=?", key).fetchone():
                return None
            # Recheck the entire partial set if the forwarding ceiling changed.
            # A matching retry of committed custody above still gets its notice.
            if self.node not in (origin, destination):
                largest = max(old["largest"] if old else 0, len(frame.payload))
                if largest > self._relay_limit():
                    raise ValueError("relay payload limit exceeded")
            if old:
                db.execute("""UPDATE messages SET expires=min(expires,?), largest=max(largest,?)
                              WHERE origin=? AND mid=?""",
                           (now + frame.lifetime*SECOND, len(frame.payload), *key))
            else:
                self._admit(origin)
                db.execute("INSERT INTO messages VALUES (?,?,?,?,'partial',?,?,?)",
                           (*key, destination, now + frame.lifetime*SECOND, frame.priority,
                            frame.count, len(frame.payload)))
            if origin != self.node:
                self._charge_fragment(origin, now)
            db.execute("INSERT INTO frames VALUES (?,?,?,?,0,?)", (*key, frame.index, raw, now))
            received = db.execute("SELECT count(*) FROM frames WHERE origin=? AND mid=?", key).fetchone()[0]
            if received != frame.count:
                return None
            state = "inbox" if self.node == destination else "queued"
            db.execute("UPDATE messages SET state=? WHERE origin=? AND mid=?", (state, *key))
            return self._notice(self._find(*key))

    def _admission_delays(self, now):
        """Read remaining waits for active origins and for an untracked origin."""
        active = self.db.execute("SELECT origin,full_at FROM admission WHERE full_at>?", (now,))
        delays = {}
        earliest = None
        for origin, full_at in active:
            delays[origin] = fragment_delay(full_at, now)
            if earliest is None or full_at < earliest:
                earliest = full_at
        # A tracked origin can still use its own credit when the table is full.
        new_origin = earliest - now if len(delays) >= MAX_ORIGINS else 0
        return delays, new_origin

    def _charge_fragment(self, origin, now):
        # One interval of debt per new fragment. Forgetting a message cannot refund it.
        db = self.db
        db.execute("DELETE FROM admission WHERE full_at<=?", (now,))
        row = db.execute("SELECT full_at FROM admission WHERE origin=?", (origin,)).fetchone()
        if row is None and db.execute("SELECT count(*) FROM admission").fetchone()[0] >= MAX_ORIGINS:
            raise RateLimited(db.execute("SELECT min(full_at) FROM admission").fetchone()[0] - now)
        full_at = row[0] if row else now
        delay = fragment_delay(full_at, now)
        if delay > 0:
            raise RateLimited(delay)
        db.execute("INSERT OR REPLACE INTO admission VALUES (?,?)", (origin, full_at + FRAGMENT_INTERVAL))

    def _admit(self, origin):
        self.db.execute("DELETE FROM messages WHERE state='expired'")
        total, used, local = self.db.execute("""SELECT count(*), count(*) FILTER (WHERE origin=?),
            count(*) FILTER (WHERE origin=?) FROM messages""", (origin, self.node)).fetchone()
        capacity, per_origin = self.db.execute("SELECT capacity,per_origin FROM owner").fetchone()
        available = capacity - total if origin == self.node else remote_slots(capacity, total, local)
        if available <= 0 or used >= per_origin:
            raise ValueError("custody quota exhausted")

    def missing(self, origin, mid):
        """Return absent indices for a live partial message, in ascending order."""
        with self.transaction() as db:
            self._tick()
            row = self._find(origin, mid)
            if not row or row["state"] != "partial":
                return []
            got = {r[0] for r in db.execute("SELECT idx FROM frames WHERE origin=? AND mid=?", (origin, mid))}
            return [i for i in range(row["parts"]) if i not in got]

    def pending(self):
        """List eligible message keys once, even when several fragments are due."""
        with self.transaction() as db:
            now = self._tick()
            if self._offline():
                return []
            return [(r["origin"], r["mid"]) for r in db.execute("""
                SELECT origin, mid FROM messages m JOIN frames f USING(origin,mid)
                WHERE state IN ('queued','relayed') AND expires >= ? AND retry_at <= ? AND length(data)<=?
                  AND (origin=? OR (? AND largest<=?)) GROUP BY origin, mid ORDER BY min(retry_at), m.rowid""",
                (now + SECOND, now, self._available(now), self.node, self.relay, self._relay_limit()))]

    def queue_status(self):
        """Count queued messages and bytes across all their frames."""
        with self.transaction() as db:
            self._tick()
            count, size = db.execute("""SELECT count(*), coalesce(sum(bytes),0) FROM (
                SELECT sum(length(data)) AS bytes FROM messages JOIN frames USING(origin,mid)
                WHERE state IN ('queued','relayed') GROUP BY origin,mid)""").fetchone()
            return dict(offline=self._offline(), pending=count, frame_bytes=size)

    def _reserve(self, row, frame, now):
        current = self._bandwidth(now)
        if current is not None:
            remaining_credit = current[1] - len(row["data"]) * SECOND
            if remaining_credit < 0:
                raise ValueError("insufficient bandwidth")
            self.db.execute("UPDATE bandwidth SET credit=?, tick=?", (remaining_credit, now))
        # Equal jitter over the upper half of a doubling window, capped at five minutes.
        window = min(300, 1 << min(row["attempts"], 9)) * SECOND
        deadline = now + randint(window // 2, window)
        self.db.execute("""UPDATE frames SET attempts=attempts+1, retry_at=?
                           WHERE origin=? AND mid=? AND idx=?""", (deadline, row["origin"], row["mid"], frame.index))
        self.db.execute("INSERT OR REPLACE INTO rotation VALUES (?,?)", (row["destination"], frame.priority))
        remaining = (row["expires"] - now) // SECOND
        return Message(row["origin"], row["destination"],
                       replace(frame, hops=frame.hops-1, lifetime=remaining))

    def _scheduled(self, destination, limit, now, available=MAX_FRAME):
        """Yield the first due fragment per message in priority order within a store snapshot."""
        cursor = self.db.execute("SELECT priority FROM rotation WHERE destination=?", (destination,)).fetchone()
        last = cursor[0] if cursor else -1
        return self.db.execute("""SELECT m.*, f.data, f.attempts FROM messages m JOIN frames f
                ON f.rowid=(SELECT rowid FROM frames WHERE origin=m.origin AND mid=m.mid AND length(data)<=?
                            ORDER BY retry_at, idx LIMIT 1)
                WHERE state IN ('queued','relayed') AND expires >= ? AND retry_at <= ?
                  AND (m.origin=? OR ?) AND destination=? AND largest<=?
                ORDER BY (priority - ? + 255) % 256, retry_at, m.rowid""",
                (available, now + SECOND, now, self.node, self.relay, destination, limit, last))

    def next_outgoing(self, destination, limit=1024):
        """Reserve one due frame for a reachable destination, rotating priority classes."""
        handle(destination)
        check_length(0, limit)
        with self.transaction():
            now = self._tick()
            if self._offline():
                return None
            ceiling = self._relay_limit()
            rows = self._scheduled(destination, limit, now, self._available(now))
            row = next((r for r in rows if r["origin"] == self.node or r["largest"] <= ceiling), None)
            return self._reserve(row, decode(row["data"], limit), now) if row else None

    def outgoing(self, origin, mid, limit=1024, *, index=None):
        """Reserve one eligible fragment, optionally selected from a peer's missing indices."""
        with self.transaction() as db:
            now = self._tick()
            if self._offline() or (origin != self.node and not self.relay):
                return None
            row = db.execute("""SELECT * FROM messages JOIN frames USING(origin,mid)
                WHERE origin=? AND mid=? AND state IN ('queued','relayed')
                  AND expires >= ? AND retry_at <= ? AND (? IS NULL OR idx=?) AND length(data)<=?
                ORDER BY retry_at, idx LIMIT 1""",
                (origin, mid, now + SECOND, now, index, index, self._available(now))).fetchone()
            if not row or (origin != self.node and row["largest"] > self._relay_limit()):
                return None
            check_length(row["largest"], limit)
            return self._reserve(row, decode(row["data"], limit), now)

    def acknowledge(self, notice):
        """Apply an already verified event. Only a destination receipt proves delivery."""
        handle(notice.issuer)
        with self.transaction() as db:
            now = self._tick()
            if self._offline():
                raise ValueError("node offline")
            row = self._find(notice.origin, notice.message_id)
            if not row or row["destination"] != notice.destination:
                raise ValueError("unmatched notice")
            if notice.kind == "receipt" and notice.issuer == notice.destination:
                state = "delivered"
            elif notice.kind == "custody" and notice.issuer not in (self.node, notice.origin, notice.destination):
                state = "relayed"
            else:
                raise ValueError("invalid notice issuer or kind")
            if row["state"] in ("queued", "relayed"):
                db.execute("UPDATE messages SET state=? WHERE origin=? AND mid=?",
                           (state, notice.origin, notice.message_id))
                db.execute("""INSERT INTO confirmations VALUES (?,?,?,?,?)
                    ON CONFLICT(origin,mid) DO UPDATE SET issuer=excluded.issuer,
                    kind=excluded.kind, tick=excluded.tick""",
                           (notice.origin, notice.message_id, notice.issuer, notice.kind, now))

    def delivery_report(self):
        """Refresh expiry and report custody metadata without reserving any frame."""
        with self.transaction() as db:
            self._tick()
            return delivery_snapshot(db)

    def status(self, origin, mid):
        with self.transaction():
            self._tick()
            row = self._find(origin, mid)
            return row["state"] if row else None

    def notice(self, origin, mid):
        """Return committed custody or receipt state for a reconnected upstream node."""
        with self.transaction():
            self._tick()
            if self._offline():
                return None
            row = self._find(origin, mid)
            return self._notice(row) if row else None

    def cancel(self, mid):
        """Stop local retries. A forwarded copy may still reach the recipient."""
        with self.transaction() as db:
            self._tick()
            return bool(db.execute("""UPDATE messages SET state='cancelled'
                WHERE origin=? AND mid=? AND state IN ('partial','queued','relayed')""",
                                   (self.node, mid)).rowcount)

    def forget(self, origin, mid):
        """Release a terminal record, retaining only bounded remote replay history."""
        with self.transaction() as db:
            self._tick()
            return bool(db.execute("""DELETE FROM messages WHERE origin=? AND mid=?
                AND state IN ('inbox','delivered','expired','cancelled')""", (origin, mid)).rowcount)

    def inbox(self):
        with self.transaction() as db:
            result = []
            for row in db.execute("SELECT * FROM messages WHERE state='inbox' ORDER BY rowid"):
                parts = tuple(decode(r[0]) for r in db.execute(
                    "SELECT data FROM frames WHERE origin=? AND mid=? ORDER BY idx", (row["origin"], row["mid"])))
                if len(parts) != row["parts"]:
                    raise ValueError("incomplete inbox record")
                result.append(Message(row["origin"], self.node, parts[0], parts[1:]))
            return result


def delivery_snapshot(db):
    """Read one consistent snapshot at the store's last committed monotonic tick."""
    owner = db.execute("SELECT node,epoch,tick,offline,relay_limit,capacity,per_origin FROM owner").fetchone()
    if owner is None:
        raise ValueError("missing custody store owner")
    node, epoch, now, offline, relay_limit, capacity, per_origin = owner
    messages = []
    for origin, mid, destination, state, expires, parts, received, issuer, kind, tick in db.execute("""
            SELECT m.origin, m.mid, destination, state, expires, parts,
                   (SELECT count(*) FROM frames f WHERE f.origin=m.origin AND f.mid=m.mid),
                   c.issuer, c.kind, c.tick
            FROM messages m LEFT JOIN confirmations c USING(origin, mid)
            ORDER BY m.rowid"""):
        remaining = None
        if state in ("partial", "queued", "relayed"):
            remaining = max(0, expires-now)
        elif state == "expired":
            remaining = 0
        notice = None
        if issuer is not None:
            notice = dict(issuer=issuer, kind=kind, age_ns=None if tick is None else now-tick)
        messages.append(dict(origin=origin, destination=destination, message_id=mid.hex(),
                             state=state, remaining_ns=remaining, received_parts=received,
                             total_parts=parts, last_notice=notice))
    # Admission reclaims expired rows, but all other states occupy a slot.
    used = sum(m["state"] != "expired" for m in messages)
    local = sum(m["origin"] == node and m["state"] != "expired" for m in messages)
    free = max(0, capacity - used)
    quotas = dict(capacity=capacity, per_origin=per_origin, used=used,
                  reclaimable=len(messages) - used, local_available=max(0, min(free, per_origin - local)),
                  remote_pool=remote_slots(capacity, used, local))
    return dict(node=node, epoch=epoch, as_of_ns=now, offline=bool(offline),
                relay_limit=relay_limit, quotas=quotas, messages=messages)


def inspect_store(path):
    """Inspect an existing simulator database without changing its clock or migrating it."""
    db = sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)
    try:
        db.execute("BEGIN")
        if db.execute("PRAGMA user_version").fetchone()[0] != SCHEMA_VERSION:
            raise ValueError("open the custody store in the simulator to migrate it first")
        return delivery_snapshot(db)
    finally:
        db.close()


if __name__ == "__main__":
    import argparse
    import json

    cli = argparse.ArgumentParser(description="Read MS5P delivery status at the last saved simulator tick")
    cli.add_argument("database", type=Path)
    try:
        print(json.dumps(inspect_store(cli.parse_args().database), indent=2))
    except (OSError, sqlite3.Error, ValueError) as error:
        cli.error(str(error))
