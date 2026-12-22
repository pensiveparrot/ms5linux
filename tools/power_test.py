"""Cut VirtualBox power before and after each MS5FS002 flush."""
import time
import uuid

from build import build
from smoke import run_copy, vbox

STAGES = ("data-pending", "data-flushed", "header-pending", "header-flushed")


def exercise(conn, log, phase, token, vm):
    action, stage = phase.split("-", 1)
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
            if (b"FAIL " in data and end != b"FAIL write-or-flush\r\n") or time.monotonic() >= deadline:
                raise RuntimeError(repr(data[-500:]))
        return bytes(data)

    receive()
    if action == "cut":
        conn.sendall(b"write marker " + token + b"\r")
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

    allowed = {
        "irq-timeout": (b"old",),
        "data-pending": (b"old",),
        "data-flushed": (b"old",),
        "header-pending": (b"old", token),
        "header-flushed": (token,),
    }
    value = read(b"marker")
    if value not in allowed[stage] or read(b"keep") != b"unchanged":
        raise RuntimeError(f"unexpected snapshot after {stage}: {value!r}")
    print(stage, "old" if value == b"old" else "new", flush=True)
    conn.sendall(b"halt\r")
    receive(b"MS5 halted\r\n")


if __name__ == "__main__":
    image = build(power_test=True)
    for stage in ("irq-timeout", *STAGES):
        run_copy(image, ("cut-" + stage, "check-" + stage), uuid.uuid4().hex.encode(), exercise)
