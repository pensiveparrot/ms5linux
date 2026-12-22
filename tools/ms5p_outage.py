"""R05 three-node simulation. Temporary local stores and synthetic traffic only."""
import argparse
from contextlib import ExitStack
from io import BytesIO
import json
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from ms5p import read_serial
from ms5p_routes import Policy, Route, dispatch
from ms5p_store import Message, SECOND, Store

MID = bytes(range(16))
PARTIAL, COMMITTED = 41, 42


def require(condition, reason):
    if not condition:
        raise ValueError(f"MS5P outage check failed: {reason}")


def _receive(path, node, second, limit, count):
    """Exit immediately after admission, without closing the store or returning a notice."""
    receiver = Store(Path(path), node, "simulation", relay=node == "B", clock=lambda: second * SECOND)
    expected = "custody" if node == "B" else "receipt"
    for index in range(count):
        frame = read_serial(sys.stdin.buffer, limit)
        notice = receiver.accept(Message("A", "C", frame))
        if notice is not None:
            require(index == count-1 and notice.kind == expected, "unexpected notice")
    require(not sys.stdin.buffer.read(1), "trailing relay data")
    os._exit(COMMITTED if notice else PARTIAL)


def _interrupt(folder, node, second, limit, records, *, complete):
    """Pass only length-prefixed DATA records through the child input pipe."""
    command = [sys.executable, "-c",
               "import sys; from ms5p_outage import _receive; "
               "_receive(sys.argv[1], sys.argv[2], *map(int, sys.argv[3:]))",
               str(Path(folder)/node), node, str(second), str(limit), str(len(records))]
    result = subprocess.run(command, cwd=Path(__file__).parent, input=b"".join(records), timeout=30)
    require(result.returncode == (COMMITTED if complete else PARTIAL),
            f"unexpected {node} process exit {result.returncode}")


def _trial(gap, limit, expire):
    now = 0
    lifetime = 1 + gap if expire else 86400
    payload = b"".join(bytes([i])*limit for i in range(3))
    events = []
    lengths = []
    contacts = {}
    exits = {"B": 0, "C": 0}
    inbox_at = None
    policy = Policy(allow_relays=True, max_cost=1)

    with TemporaryDirectory() as folder, ExitStack() as stack:
        def open_node(name):
            node = Store(Path(folder)/name, name, "simulation", relay=name == "B",
                         clock=lambda: now * SECOND)
            stack.callback(node.close)
            return node

        def record(event):
            events.append(dict(seconds=now, event=event, sender=a.status("A", MID),
                               relay=b.status("A", MID), inbox_count=len(c.inbox()),
                               last_contact_seconds=contacts.copy()))

        def reserve(sender, receiver, path):
            route = Route(path, (now+1)*SECOND, available=True, verified=True, limit=limit, cost=1)
            decision = dispatch(sender, "C", (route,), policy, contact=receiver)
            require(decision.status == "reserved", decision.status)
            packet = decision.packet
            raw = packet.frame.encode(limit, serial=True)
            lengths.append(len(raw))
            return raw

        def interrupt(receiver, records, *, complete):
            node = receiver.node
            receiver.close()
            _interrupt(folder, node, now, limit, records, complete=complete)
            exits[node] += 1
            return open_node(node)

        a, b, c = (open_node(name) for name in "ABC")
        b.set_relay_limit(limit)
        c.set_offline(True)
        a.enqueue("C", MID, payload, limit=limit, lifetime=lifetime, hops=2)
        require(dispatch(a, "C", ()).status == "no_path", "unexpected initial route")
        require(a.status("A", MID) == "queued", "premature confirmation")
        record("disconnected")
        for medium in ("phone", "cable"):
            unavailable = Route(("C",), SECOND, medium=medium, verified=True, available=False)
            status = dispatch(a, "C", (unavailable,), Policy(dial_peer="C")).status
            require(status == "no_path", f"{medium} reported {status}")
            record(f"{medium}_{status}")

        now = 1
        first = [reserve(a, b, ("B", "C")) for _ in range(2)]
        b = interrupt(b, first, complete=False)
        contacts["A-B"] = now
        require(b.missing("A", MID) == [2] and b.notice("A", MID) is None,
                "partial set lost or acknowledged after process exit")
        require(a.status("A", MID) == "queued", "sender advanced before custody")
        record("partial_recovered")

        last = reserve(a, b, ("B", "C"))
        b = interrupt(b, [last], complete=True)
        notice = b.notice("A", MID)
        require(notice is not None and notice.kind == "custody", "custody lost on process exit")
        a.acknowledge(notice)
        a.set_offline(True)
        require(a.status("A", MID) == "relayed", "custody not recorded")
        require(dispatch(b, "C", ()).status == "no_path", "unexpected relay route")
        record("relay_reopened")

        now += gap
        c.set_offline(False)
        if expire:
            route = Route(("C",), (now+1)*SECOND, available=True, verified=True)
            blocked = dispatch(b, "C", (route,), contact=c)
            require(blocked.status == "no_due_frame" and not c.inbox(), "expired DATA forwarded")
            require(a.status("A", MID) == b.status("A", MID) == "expired", "deadline missed")
            record("expired")
        else:
            records = [reserve(b, c, ("C",)) for _ in range(3)]
            c = interrupt(c, records, complete=True)
            contacts["B-C"] = now
            lost = c.notice("A", MID)
            require(lost is not None and lost.kind == "receipt", "missing receipt")
            require(len(c.inbox()) == 1 and c.inbox()[0].payload == payload, "inbox mismatch")
            require(b.status("A", MID) == "queued", "lost receipt applied")
            inbox_at = now
            record("receipt_dropped")
            now += 1
            retry = read_serial(BytesIO(reserve(b, c, ("C",))), limit)
            receipt = c.accept(Message("A", "C", retry))
            contacts["B-C"] = now
            require(receipt == lost and len(c.inbox()) == 1, "retry changed receipt or inbox")
            b.acknowledge(receipt)
            require(a.status("A", MID) == "relayed", "false delivery during partition")
            record("receipt_recovered")
            now += 1
            a.set_offline(False)
            a.acknowledge(b.notice("A", MID))
            contacts["A-B"] = now
            require(a.status("A", MID) == "delivered", "missing recipient confirmation")
            record("sender_confirmed")

        spent = a.route_budget()["spent"] + b.route_budget()["spent"]
        require(spent == len(lengths), "unexpected reservation charges")
        delivered = sum(len(item.payload) for item in c.inbox())
        return dict(lifetime_seconds=lifetime, events=events, data_attempts=len(lengths),
                    relay_process_exits=exits["B"], recipient_process_exits=exits["C"],
                    serial_data_bytes=sum(lengths), cost_units=spent,
                    delivered_bytes=delivered, inbox_delay_seconds=inbox_at,
                    confirmation_delay_seconds=None if expire else now,
                    goodput_bytes_per_second=delivered/inbox_at if inbox_at else 0)


def outage_report(outage_seconds=5, fragment_bytes=128):
    if type(outage_seconds) is not int or not 1 <= outage_seconds <= 86396:
        raise ValueError("outage must be 1..86396 seconds")
    if type(fragment_bytes) is not int or not 1 <= fragment_bytes <= 1024:
        raise ValueError("fragment size must be 1..1024 bytes")
    return dict(simulation=True, path=["A", "B", "C"], outage_seconds=outage_seconds,
                fragment_bytes=fragment_bytes, delivery=_trial(outage_seconds, fragment_bytes, False),
                expiry=_trial(outage_seconds, fragment_bytes, True))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--outage-seconds", type=int, default=5)
    cli.add_argument("--fragment-bytes", type=int, default=128)
    try:
        print(json.dumps(outage_report(**vars(cli.parse_args())), indent=2))
    except ValueError as error:
        cli.error(str(error))
