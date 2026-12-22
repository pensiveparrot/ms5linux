"""Cut VirtualBox power before and after each MS5FS002 flush."""
import re
import time
import uuid

from build import build
from smoke import run_copy, vbox

STAGES = ("data-pending", "data-flushed", "header-pending", "header-flushed")
TRIALS = ("irq-timeout", *STAGES, "fault-data", "fault-header", *("rollback-" + s for s in STAGES))


def outcomes(trial, token):
    """Each acceptable generation has exactly one expected marker value."""
    if trial not in TRIALS:
        raise ValueError(f"unknown trial {trial}")
    if trial.startswith("rollback-"):
        before, after = (1, token), (2, b"old")
    else:
        before, after = (0, b"old"), (1, token)
    if trial.endswith("header-pending"):
        return (before, after)
    return (after,) if trial.endswith("header-flushed") else (before,)


def verify_trial(trial, cut, check):
    """Recheck the saved serial transcripts independently of the running VM."""
    token = re.search(rb"ms5> write marker ([0-9a-f]{32})\r\n", cut)
    if not token:
        raise ValueError(f"missing marker for {trial}")
    stage = trial.removeprefix("rollback-")
    end = {"irq-timeout": "data-pending", "fault-data": "data-flushed",
           "fault-header": "header-flushed"}.get(stage, stage)
    points = STAGES[:STAGES.index(end)+1]
    if trial.startswith("rollback-"):
        if b"flushed\r\nms5> rollback\r\n" not in cut or b"ms5> rollback confirm\r\n" not in cut:
            raise ValueError(f"missing rollback setup for {trial}")
        points = STAGES + points
    failure = {"irq-timeout": b"FAIL ahci-irq-timeout\r\nFAIL write-or-flush\r\n",
               "fault-data": b"FAIL snapshot-data-readback\r\n",
               "fault-header": b"FAIL snapshot-header-readback\r\n"}.get(stage, b"")
    if (re.findall(rb"CUT ([a-z-]+)\r\n", cut) != [point.encode() for point in points]
            or not cut.endswith(b"CUT " + end.encode() + b"\r\n" + failure)):
        raise ValueError(f"wrong interruption for {trial}")
    if (not any(b"cat marker\r\n" + value + b"\r\n" in check
                and f"MS5FS002 disk generation={generation} slots used=2 free=30".encode() in check
                for generation, value in outcomes(trial, token[1]))
            or b"cat keep\r\nunchanged\r\n" not in check or b"MS5 halted" not in check):
        raise ValueError(f"wrong recovery for {trial}")


def exercise(conn, log, phase, token, vm):
    action, trial = phase.split("-", 1)
    rollback = trial.startswith("rollback-")
    stage = trial.removeprefix("rollback-")
    deadline = time.monotonic() + 45

    def receive(end=b"ms5> "):
        data = bytearray()
        while not data.endswith(end):
            conn.settimeout(max(0.1, deadline - time.monotonic()))
            chunk = conn.recv(4096)
            if not chunk:
                raise RuntimeError("serial disconnected")
            log.write(chunk)
            log.flush()
            data.extend(chunk)
            if (b"FAIL " in data and not end.startswith(b"FAIL ")) or time.monotonic() >= deadline:
                raise RuntimeError(repr(data[-500:]))
        return bytes(data)

    receive()
    if action == "cut":
        conn.sendall(b"write marker " + token + b"\r")
        if rollback:
            for point in STAGES:
                receive(b"CUT " + point.encode() + b"\r\n")
                conn.sendall(b"+")
            if receive() != b"flushed\r\nms5> ":
                raise RuntimeError("initial write was not verified")
            conn.sendall(b"rollback\r")
            if b"modified marker\r\n" not in receive():
                raise RuntimeError("missing rollback preview")
            conn.sendall(b"rollback confirm\r")
        if stage == "irq-timeout":
            receive(b"CUT data-pending\r\n")
            conn.sendall(b"!")
            reply = receive(b"FAIL write-or-flush\r\n")
            if reply != b"FAIL ahci-irq-timeout\r\nFAIL write-or-flush\r\n":
                raise RuntimeError(repr(reply))
            vbox("controlvm", vm, "poweroff")
            return
        for point in STAGES:
            receive(b"CUT " + point.encode() + b"\r\n")
            if stage.startswith("fault-") and point == stage[6:] + "-flushed":
                conn.sendall(b"?")
                expected = b"FAIL snapshot-" + stage[6:].encode() + b"-readback\r\n"
                if receive(expected) != expected:
                    raise RuntimeError("unexpected readback diagnostic")
                vbox("controlvm", vm, "poweroff")
                return
            if stage == point:
                vbox("controlvm", vm, "poweroff")
                return
            conn.sendall(b"+")
        raise ValueError(stage)

    def read(name):
        command = b"cat " + name
        conn.sendall(command + b"\r")
        reply = receive()
        prefix = command + b"\r\n"
        suffix = b"\r\nms5> "
        if not reply.startswith(prefix) or not reply.endswith(suffix):
            raise RuntimeError(repr(reply))
        return reply[len(prefix):-len(suffix)]

    allowed = outcomes(trial, token)
    value = read(b"marker")
    conn.sendall(b"df\r")
    status = receive()
    if not any(value == expected and f"generation={generation} slots used=2 ".encode() in status
               for generation, expected in allowed) or read(b"keep") != b"unchanged":
        raise RuntimeError(f"unexpected snapshot after {phase}: {value!r} {status!r}")
    print(phase, "original" if value == b"old" else "updated", flush=True)
    conn.sendall(b"halt\r")
    receive(b"MS5 halted\r\n")


if __name__ == "__main__":
    image = build(power_test=True)
    for stage in TRIALS:
        run_copy(image, ("cut-" + stage, "check-" + stage), uuid.uuid4().hex.encode(), exercise)
