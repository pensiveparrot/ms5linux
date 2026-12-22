"""Offline MS5P custody model for synthetic, single-frame DATA. No network or authentication."""
from contextlib import contextmanager
from dataclasses import dataclass, replace
from pathlib import Path
from random import randint
import sqlite3
from time import monotonic_ns

from ms5p import HEADER, Frame, check_length, decode

SECOND = 1_000_000_000


@dataclass(frozen=True)
class Message:
    origin: str
    destination: str
    frame: Frame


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


class Store:
    """Each operation commits before returning. Use a new epoch on uncertain clock continuity."""

    def __init__(self, path: Path, node, epoch, *, relay=False, clock=monotonic_ns,
                 capacity=256, per_origin=64):
        self.node = handle(node)
        self.epoch = handle(epoch)
        self.relay = relay
        self.clock = clock
        if type(capacity) is not int or type(per_origin) is not int or not 1 <= per_origin <= capacity <= 4096:
            raise ValueError("invalid custody quotas")
        self.capacity = capacity
        self.per_origin = per_origin
        self.db = sqlite3.connect(path, isolation_level=None, timeout=2)
        try:
            self.db.row_factory = sqlite3.Row
            self.db.execute("PRAGMA synchronous=FULL")
            self.db.execute("PRAGMA journal_mode=DELETE")
            with self.transaction() as db:
                version = db.execute("PRAGMA user_version").fetchone()[0]
                if version not in (0, 1, 2):
                    raise ValueError("unsupported custody database version")
                db.execute("CREATE TABLE IF NOT EXISTS owner (node TEXT PRIMARY KEY, epoch TEXT, tick INTEGER)")
                db.execute("""CREATE TABLE IF NOT EXISTS messages (
                    origin TEXT, mid BLOB, destination TEXT, data BLOB, expires INTEGER,
                    state TEXT, PRIMARY KEY (origin, mid))""")
                owner = db.execute("SELECT * FROM owner").fetchone()
                if owner is None:
                    db.execute("INSERT INTO owner(node,epoch,tick) VALUES (?,?,?)", (node, epoch, self.clock()))
                elif owner["node"] != node:
                    raise ValueError("store belongs to another node")
                elif owner["epoch"] != epoch:
                    db.execute("UPDATE messages SET state='expired' WHERE state IN ('queued','relayed')")
                    db.execute("UPDATE owner SET epoch=?, tick=?", (epoch, self.clock()))
                if version < 2:
                    db.execute("ALTER TABLE owner ADD COLUMN offline INTEGER NOT NULL DEFAULT 0")
                    db.execute("""CREATE TABLE rotation (
                        destination TEXT PRIMARY KEY, priority INTEGER NOT NULL)""")
                    db.execute("""CREATE TRIGGER clear_rotation AFTER DELETE ON messages
                        WHEN NOT EXISTS (SELECT 1 FROM messages WHERE destination=OLD.destination)
                        BEGIN DELETE FROM rotation WHERE destination=OLD.destination; END""")
                    db.execute("ALTER TABLE messages ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0")
                    db.execute("ALTER TABLE messages ADD COLUMN retry_at INTEGER NOT NULL DEFAULT 0")
                    db.execute("PRAGMA user_version=2")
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

    def _tick(self):
        owner = self.db.execute("SELECT * FROM owner").fetchone()
        now = self.clock()
        if owner["epoch"] != self.epoch or now < owner["tick"]:
            raise ValueError("uncertain clock continuity, reopen with a fresh epoch")
        self.db.execute("UPDATE owner SET tick=?", (now,))
        self.db.execute("""UPDATE messages SET state='expired'
            WHERE state IN ('queued','relayed') AND expires <= ?""", (now,))
        return now

    def _find(self, origin, mid):
        return self.db.execute("SELECT * FROM messages WHERE origin=? AND mid=?", (origin, mid)).fetchone()

    def set_offline(self, offline):
        if type(offline) is not bool:
            raise ValueError("expected a boolean offline setting")
        with self.transaction() as db:
            self._tick()
            db.execute("UPDATE owner SET offline=?", (offline,))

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

    def accept(self, message):
        """Queue locally or simulate verified receipt by a relay or destination."""
        origin, destination, frame = handle(message.origin), handle(message.destination), message.frame
        if origin == destination or frame.kind != 4 or frame.count != 1:
            raise ValueError("expected a single DATA frame between different nodes")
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
            old = self._find(origin, frame.message_id)
            if old:
                prior = decode(old["data"])
                if (old["destination"] != destination or prior.payload != frame.payload
                        or prior.priority != frame.priority):
                    raise ValueError("conflicting message ID")
                return self._notice(old)
            db.execute("DELETE FROM messages WHERE state='expired'")
            total, used, local = db.execute("""SELECT count(*), count(*) FILTER (WHERE origin=?),
                count(*) FILTER (WHERE origin=?) FROM messages""", (origin, self.node)).fetchone()
            # Reserve one slot for a locally originated message.
            reserve = int(origin != self.node and local == 0)
            if total >= self.capacity - reserve or used >= self.per_origin:
                raise ValueError("custody quota exhausted")
            state = "inbox" if self.node == destination else "queued"
            db.execute("""INSERT INTO messages(origin,mid,destination,data,expires,state,retry_at)
                          VALUES (?,?,?,?,?,?,?)""",
                       (origin, frame.message_id, destination, raw, now + frame.lifetime*SECOND, state, now))
            return self._notice(self._find(origin, frame.message_id))

    def _due(self, now, destination=None, limit=1024):
        if self._offline():
            return ()
        return self.db.execute("""SELECT * FROM messages
            WHERE state IN ('queued','relayed') AND expires >= ? AND retry_at <= ?
              AND (origin=? OR ?) AND (? IS NULL OR destination=?) AND length(data)<=?
            ORDER BY retry_at, rowid""",
            (now + SECOND, now, self.node, self.relay, destination, destination, HEADER.size + limit))

    def pending(self):
        """List currently eligible retry keys without reserving a transmission."""
        with self.transaction():
            return [(row["origin"], row["mid"]) for row in self._due(self._tick())]

    def queue_status(self):
        """Count pending frames including delayed retries, even while offline."""
        with self.transaction() as db:
            self._tick()
            count, size = db.execute("""SELECT count(*), coalesce(sum(length(data)),0)
                FROM messages WHERE state IN ('queued','relayed')""").fetchone()
            return dict(offline=self._offline(), pending=count, frame_bytes=size)

    def _reserve(self, row, frame, now):
        # Equal jitter over the upper half of a doubling window, capped at five minutes.
        window = min(300, 1 << min(row["attempts"], 9)) * SECOND
        deadline = now + randint(window // 2, window)
        self.db.execute("""UPDATE messages SET attempts=attempts+1, retry_at=?
                           WHERE origin=? AND mid=?""", (deadline, row["origin"], row["mid"]))
        self.db.execute("INSERT OR REPLACE INTO rotation VALUES (?,?)", (row["destination"], frame.priority))
        remaining = (row["expires"] - now) // SECOND
        return Message(row["origin"], row["destination"],
                       replace(frame, hops=frame.hops-1, lifetime=remaining))

    def next_outgoing(self, destination, limit=1024):
        """Reserve one due frame for a reachable destination, rotating priority classes."""
        handle(destination)
        check_length(0, limit)
        with self.transaction() as db:
            now = self._tick()
            cursor = db.execute("SELECT priority FROM rotation WHERE destination=?", (destination,)).fetchone()
            last = cursor[0] if cursor else -1
            candidates = ((row, decode(row["data"], limit)) for row in self._due(now, destination, limit))
            # min keeps the first (oldest deadline) on ties within a class.
            chosen = min(candidates, key=lambda pair: (pair[1].priority - last - 1) % 256, default=None)
            return self._reserve(*chosen, now) if chosen else None

    def outgoing(self, origin, mid, limit=1024):
        """Retry from the stored copy. Never refresh lifetime or spend a hop twice."""
        with self.transaction():
            now = self._tick()
            row = self._find(origin, mid)
            if not row or row["state"] not in ("queued", "relayed") or self._offline():
                return None
            if row["retry_at"] > now or row["expires"] < now + SECOND:
                return None
            if origin != self.node and not self.relay:
                return None
            return self._reserve(row, decode(row["data"], limit), now)

    def acknowledge(self, notice):
        """Apply an already verified event. Only a destination receipt proves delivery."""
        handle(notice.issuer)
        with self.transaction() as db:
            self._tick()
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
                WHERE origin=? AND mid=? AND state IN ('queued','relayed')""",
                                   (self.node, mid)).rowcount)

    def forget(self, origin, mid):
        """Explicitly release a terminal record, including its duplicate history."""
        with self.transaction() as db:
            self._tick()
            return bool(db.execute("""DELETE FROM messages WHERE origin=? AND mid=?
                AND state IN ('inbox','delivered','expired','cancelled')""", (origin, mid)).rowcount)

    def inbox(self):
        return [Message(row["origin"], self.node, decode(row["data"])) for row in
                self.db.execute("SELECT * FROM messages WHERE state='inbox' ORDER BY rowid")]
