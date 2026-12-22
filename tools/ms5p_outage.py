"""R05 three-node simulation. Temporary local stores and synthetic traffic only."""
import argparse
from contextlib import ExitStack
from io import BytesIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from ms5p import read_serial
from ms5p_routes import Policy, Route, dispatch
from ms5p_store import Message, SECOND, Store

MID = bytes(range(16))


def require(condition, reason):
    if not condition:
        raise ValueError(f"MS5P outage check failed: {reason}")


def _trial(gap, limit, expire):
    now = 0
    lifetime = 1 + gap if expire else 86400
    payload = b"".join(bytes([i])*limit for i in range(3))
    events = []
    lengths = []
    contacts = {}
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

        def send(sender, receiver, path):
            route = Route(path, (now+1)*SECOND, available=True, verified=True, limit=limit, cost=1)
            decision = dispatch(sender, "C", (route,), policy, contact=receiver)
            require(decision.status == "reserved", decision.status)
            packet = decision.packet
            raw = packet.frame.encode(limit, serial=True)
            lengths.append(len(raw))
            frame = read_serial(BytesIO(raw), limit)
            notice = receiver.accept(Message(packet.origin, packet.destination, frame))
            contacts[sender.node + "-" + receiver.node] = now
            return notice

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
        for index in range(3):
            notice = send(a, b, ("B", "C"))
            if index < 2:
                require(notice is None, "premature custody")
        require(notice is not None and notice.kind == "custody", "missing custody")
        a.acknowledge(notice)
        a.set_offline(True)
        b.close()
        b = open_node("B")
        require(b.notice("A", MID) == notice and a.status("A", MID) == "relayed",
                "custody lost on restart")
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
            for index in range(3):
                lost = send(b, c, ("C",))
                if index < 2:
                    require(lost is None, "premature receipt")
            require(lost is not None and lost.kind == "receipt", "missing receipt")
            require(len(c.inbox()) == 1 and c.inbox()[0].payload == payload, "inbox mismatch")
            require(b.status("A", MID) == "queued", "lost receipt applied")
            inbox_at = now
            record("receipt_dropped")
            now += 1
            receipt = send(b, c, ("C",))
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
