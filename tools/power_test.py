"""Cut VirtualBox power before and after each flush of settings and home files."""
from concurrent.futures import ThreadPoolExecutor
import re
import time
import uuid

from build import build
from smoke import run_copy, vbox

STAGES = ("data-pending", "data-flushed", "header-pending", "header-flushed")
TRIALS = ("irq-timeout", *STAGES, "fault-data", "fault-header", *("rollback-" + s for s in STAGES),
          "home-irq-timeout", *("home-" + s for s in STAGES))
# Replacing a file from another folder changes three folders and one file.
MOVE = b"mv -f draft.txt Documents/marker.txt"


def outcomes(trial, token):
    """Each acceptable generation has exactly one expected marker value."""
    if trial not in TRIALS:
        raise ValueError(f"unknown trial {trial}")
    if trial.startswith("home-"):
        before, after = (4, b"old"), (5, token)
    elif trial.startswith("rollback-"):
        before, after = (1, token), (2, b"old")
    else:
        before, after = (0, b"old"), (1, token)
    if trial.endswith("header-pending"):
        return (before, after)
    return (after,) if trial.endswith("header-flushed") else (before,)


def home_state(trial, token, marker, draft, status):
    """The moved file is at one place, in the generation that belongs to it."""
    for generation, value in outcomes(trial, token):
        items = 12 if value == b"old" else 11  # with the programs that every disk has
        if (marker == value and draft == (token if value == b"old" else b"error: absent")
                and f"MS5FS003 disk generation={generation} items={items}\r\n".encode() in status):
            return value
    raise ValueError(f"unexpected home volume after {trial}: {marker!r} {draft!r} {status!r}")


def verify_home(trial, cut, check):
    token = re.search(rb"~ ms5> write draft.txt ([0-9a-f]{32})\r\n", cut)
    stage = trial.removeprefix("home-")
    end = "data-pending" if stage == "irq-timeout" else stage
    points = STAGES*2 + STAGES[:STAGES.index(end)+1]
    failure = (b"FAIL ahci-irq-timeout\r\nerror: read-only\r\n~ ms5> cat Documents/marker.txt\r\n"
               b"error: damaged data\r\n~ ms5> " if stage == "irq-timeout" else b"")
    if (not token or cut.count(b"flushed\r\n~ ms5> ") != 2 or b"~ ms5> " + MOVE + b"\r\n" not in cut
            or re.findall(rb"CUT ([a-z-]+)\r\n", cut) != [b"home-" + point.encode() for point in points]
            or not cut.endswith(b"CUT home-" + end.encode() + b"\r\n" + failure)):
        raise ValueError(f"wrong interruption for {trial}")

    def reply(command):
        found = re.search(rb"~ ms5> " + re.escape(command) + rb"\r\n(.*?)\r\n~ ms5> ", check, re.S)
        if not found:
            raise ValueError(f"missing {command!r} for {trial}")
        return found[1]

    home_state(trial, token[1], reply(b"cat Documents/marker.txt"), reply(b"cat draft.txt"), reply(b"df") + b"\r\n")
    if reply(b"check") != b"every checksum matches" or b"MS5 halted" not in check:
        raise ValueError(f"wrong recovery for {trial}")


def verify_trial(trial, cut, check):
    """Recheck the saved serial transcripts independently of the running VM."""
    if trial.startswith("home-"):
        return verify_home(trial, cut, check)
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


def exercise_home(conn, receive, action, trial, token, vm):
    def ask(line):
        conn.sendall(line + b"\r")
        reply = receive(b"\r\n~ ms5> ")
        if not reply.startswith(line + b"\r\n"):
            raise RuntimeError(repr(reply))
        return reply[len(line)+2:-len(b"\r\n~ ms5> ")]

    stage = trial.removeprefix("home-")
    if action == "check":
        value = home_state(trial, token, ask(b"cat Documents/marker.txt"), ask(b"cat draft.txt"), ask(b"df") + b"\r\n")
        if ask(b"check") != b"every checksum matches":
            raise RuntimeError("damaged home volume")
        print(trial, "original" if value == b"old" else "updated", flush=True)
        conn.sendall(b"halt\r")
        receive(b"MS5 halted\r\n")
        return
    for line in (b"write Documents/marker.txt old", b"write draft.txt " + token, MOVE):
        conn.sendall(line + b"\r")
        for point in STAGES:
            receive(b"CUT home-" + point.encode() + b"\r\n")
            if line == MOVE and stage == "irq-timeout":
                conn.sendall(b"!")
                receive(b"FAIL ahci-irq-timeout\r\n")
                if receive() != b"error: read-only\r\n~ ms5> " or ask(b"cat Documents/marker.txt") != b"error: damaged data":
                    raise RuntimeError("a stopped disk must refuse every request")
            if line == MOVE and stage in ("irq-timeout", point):
                vbox("controlvm", vm, "poweroff")
                return
            conn.sendall(b"+")
        if receive() != b"flushed\r\n~ ms5> ":
            raise RuntimeError("the change was not saved")


def exercise(conn, log, phase, token, vm):
    action, trial = phase.split("-", 1)
    rollback = trial.startswith("rollback-")
    stage = trial.removeprefix("rollback-")

    def receive(end=b"ms5> "):
        data = bytearray()
        deadline = time.monotonic() + 45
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
    if trial.startswith("home-"):
        return exercise_home(conn, receive, action, trial, token, vm)
    conn.sendall(b"cd /\r")
    receive(b"\r\nms5> ")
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
    # Every trial has its own disk, so three of them can run side by side.
    with ThreadPoolExecutor(3) as pool:
        trials = [pool.submit(run_copy, image, ("cut-" + stage, "check-" + stage), uuid.uuid4().hex.encode(),
                              exercise, 1024) for stage in TRIALS]
        for trial in trials:
            trial.result()
    print(f"PASS {len(TRIALS)} power cuts and refused writes")
