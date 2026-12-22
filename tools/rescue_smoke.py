"""Rehearse offline recovery on a freshly installed disposable guest."""
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from build import ESP, LENGTH, OUT, ROOT_SECTORS
from install_smoke import digest, exercise as install
from prepare_target import prepare
from rescue import rescue
from smoke import boot, vbox, wait_poweroff
from vdi import clone, write_sector


def exercise(conn, log, phase, tokens, vm):
    def prompt(expected):
        data = bytearray()
        while not data.endswith(b"ms5> "):
            chunk = conn.recv(4096)
            if not chunk or len(data) > 65536:
                raise RuntimeError("incomplete guest response")
            data.extend(chunk)
            log.write(chunk)
        if expected not in data:
            raise RuntimeError(repr(data[-500:]))

    conn.settimeout(45)
    prompt(b"MS5 user-shell abi=1 bounds=ok")
    if phase == "rescue-seed":
        for token in tokens:
            conn.sendall(b"write profile " + token + b"\r")
            prompt(b"flushed\r\n")
    else:
        conn.sendall(b"cat profile\r")
        prompt(b"\r\n"+tokens[0]+b"\r\n")
        conn.sendall(b"calc 6 * 7\r")
        prompt(b"\r\n42\r\n")
    conn.sendall(b"halt\r")
    data = bytearray()
    while b"MS5 halted" not in data:
        chunk = conn.recv(4096)
        if not chunk or len(data) > 65536:
            raise RuntimeError("guest did not halt")
        data.extend(chunk)
        log.write(chunk)


def recovery(conn, log, phase, token, vm):
    conn.settimeout(35)

    def receive(end, *expected):
        data = bytearray()
        while end not in data:
            chunk = conn.recv(4096)
            if not chunk or len(data) > 65536:
                raise RuntimeError(repr(data[-500:]))
            data.extend(chunk)
            log.write(chunk)
            log.flush()
        if any(value not in data for value in expected) or b"FAIL " in data:
            raise RuntimeError(repr(data[-500:]))
        return data

    stops = {"ambiguous": b"STOP attach one installed", "gpt": b"STOP no matching GPT",
             "invalid": b"STOP unreadable or conflicting snapshots"}
    action = phase.removeprefix("recovery-")
    if action in stops:
        receive(stops[action])
        return
    # Wait for the full firmware prompt before sending a single serial byte.
    menu = receive(b"Esc cancels.\r\n", b"MS5 recovery")
    if (b"Using backup GPT" in menu) != (action != "primary"):
        raise RuntimeError("wrong GPT path")
    if action in ("single", "primary"):
        version = b"0" if action == "primary" else b"1"
        if b"1 Latest generation " + version not in menu or b"2 Previous" in menu:
            raise RuntimeError("bad single snapshot menu")
    elif b"1 Latest generation 2" not in menu or b"2 Previous generation 1" not in menu:
        raise RuntimeError("bad snapshot menu")
    if action == "cancel":
        conn.sendall(b"\x1b")
        receive(b"MS5 recovery cancelled")
        return
    if action == "previous":
        vbox("controlvm", vm, "keyboardputstring", "2")
    else:
        conn.sendall(b"1")
    prompt = b"ms5> "
    receive(prompt, b"Snapshot copied to RAM", b"MS5 LIVE root=ram")
    for command, expected in ((b"cat profile", b"\r\n"+token+b"\r\n"),
                              (b"calc 6 * 7", b"\r\n42\r\n"),
                              (b"write profile temporary", b"saved in RAM only"),
                              (b"cat profile", b"\r\ntemporary\r\n"),
                              (b"irqs", b"sata=00000000")):
        conn.sendall(command+b"\r")
        receive(prompt, expected)
    conn.sendall(b"shutdown\r")
    receive(b"MS5 shutdown discarding RAM files")
    wait_poweroff(vm)


def check_recovery(source, restored, tokens):
    optical = OUT/"ms5linux-recovery-x86_64.iso"
    original = digest(optical)
    saved = digest(source)
    test = source.with_name("recovery-test.vdi")
    clone(restored, test)
    control = source.with_name("second.vdi")

    def check(action, token=b""):
        before = digest(test)
        other = digest(control) if action == "ambiguous" else None
        try:
            boot(test, "recovery-"+action, token, recovery, optical=optical,
                 control=control if action == "ambiguous" else None)
        finally:
            vbox("closemedium", "dvd", optical, check=False)
            for path in (test, control):
                vbox("closemedium", "disk", path, check=False)
        if (digest(test) != before or digest(source) != saved or digest(optical) != original
                or other is not None and digest(control) != other):
            raise RuntimeError(f"media changed during {action}")

    check("primary", tokens[1])
    # VirtualBox EFI repairs a damaged primary header before booting the
    # DVD when the protective MBR is intact. Exercise fallback on a clone
    # missing both sectors so firmware leaves the backup GPT alone.
    test = source.with_name("damaged.vdi")
    clone(source, test)
    write_sector(test, 0, bytes(512))
    clone(test, control)
    check("latest", tokens[1])
    check("previous", tokens[0])
    check("cancel")
    check("ambiguous")
    write_sector(test, ESP+LENGTH, bytes(512))
    check("single", tokens[0])
    write_sector(test, ESP+LENGTH+17, bytes(512))
    check("invalid")
    write_sector(test, (64 << 21)-1, bytes(512))
    check("gpt")
    (OUT/"recovery-media.log").write_text(f"Unchanged recovery ISO SHA256 {original}\n",
                                          encoding="ascii")


def run():
    with TemporaryDirectory(dir=OUT) as directory:
        source = Path(directory)/"source.vdi"
        optical = OUT/"ms5linux-installer-x86_64.iso"
        tokens = [uuid4().hex.encode() for _ in range(2)]
        try:
            boot(source, "rescue-install", prepare(source).encode(), install, optical=optical)
            boot(source, "rescue-seed", tokens, exercise)
        finally:
            vbox("closemedium", "dvd", optical, check=False)
            vbox("closemedium", "disk", source, check=False)
        # Remove the primary GPT header, EFI boot sector and calculator header.
        for lba in (1, ESP, ESP+LENGTH+ROOT_SECTORS):
            write_sector(source, lba, bytes(512))
        before = digest(source)
        for phase, generation, token in (("latest", None, tokens[1]), ("previous", 1, tokens[0])):
            target = Path(directory)/(phase+".vdi")
            result = rescue(source, target, generation)
            if (result["primary_gpt"] or not result["backup_gpt"]
                    or result["selected"] != (generation or 2) or digest(source) != before):
                raise RuntimeError("wrong recovery state")
            try:
                boot(target, "rescue-"+phase, [token], exercise)
            finally:
                vbox("closemedium", "disk", target, check=False)
        (OUT/"rescue-media.log").write_text(f"Unchanged source VDI SHA256 {before}\n", encoding="ascii")
        print("PASS recovered both generations from backup GPT without changing source")
        check_recovery(source, Path(directory)/"latest.vdi", tokens)


if __name__ == "__main__":
    run()
