"""Exercise the actual serial shell on an isolated disposable VM."""
from pathlib import Path
from build import HOME, ROOT_SECTORS, SNAPSHOT
from picture import load
import re
from shutil import rmtree
import socket
from vdi import clone, compare, inspect_disk, read_sector, write_sector
from struct import unpack
import subprocess
import time
import uuid

TRANSFER_PHASES = ("vm-load", "vm-reopen")
ROLLBACK_PHASES = ("rollback-write", "rollback-restart", "rollback-damage", "rollback-mirror", "rollback-repaired")
DISPLAY_PHASES = ("display-save", "display-restart", "display-invalid", "display-reset")
MODES = {"compact": (800, 600), "large": (1280, 1024)}

OUT = Path(__file__).resolve().parents[1]/"build"
VBOX = Path("C:/Program Files/Oracle/VirtualBox/VBoxManage.exe")


def vbox(*args, check=True):
    for attempt in range(3):
        try:
            return subprocess.run([VBOX, *args], check=check, capture_output=True, text=True, timeout=90)
        except subprocess.TimeoutExpired:
            # A query can hang inside VirtualBox while other machines change.
            if args[0] != "showvminfo" or attempt == 2:
                raise


def shared(action, *args, **options):
    """Suites that run side by side wait for each other's lock on the built disk."""
    deadline = time.monotonic() + 60
    while True:
        try:
            return action(*args, **options)
        except PermissionError:
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.1)


def keyboard_demo(vm):
    # Use scan codes for backspace, D and Enter after a deliberate typo.
    vbox("controlvm", vm, "keyboardputstring", "pwz")
    vbox("controlvm", vm, "keyboardputscancode", "0e", "8e", "20", "a0", "1c", "9c")
    for text in ("apps", "calc 6 * 7"):
        vbox("controlvm", vm, "keyboardputstring", text)
        vbox("controlvm", vm, "keyboardputscancode", "1c", "9c")


def wait_screen(vm, reference, capture):
    expected = (OUT/reference).read_bytes()
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        result = vbox("controlvm", vm, "screenshotpng", OUT/capture, check=False)
        if result.returncode and "screen shot: 0x0" in result.stderr:
            continue  # firmware has not enabled the display yet
        result.check_returncode()
        if (OUT/capture).read_bytes() == expected:
            return
    raise RuntimeError(f"{capture} did not match {reference}")


def wait_poweroff(vm):
    deadline = time.monotonic()+30
    while True:
        # The query itself can fail while VirtualBox releases the VM.
        state = vbox("showvminfo", vm, "--machinereadable", check=False)
        if state.returncode == 0 and 'VMState="poweroff"' in state.stdout.splitlines():
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"guest did not power down: {state.stderr.strip()[-300:]}")
        time.sleep(0.1)


def inspect_ms5p(conn, receive, *, live=False):
    fixtures = OUT.parent/"protocol/ms5p"
    data = (fixtures/"data.bin").read_bytes().hex().encode()
    serial = (fixtures/"receipt.serial").read_bytes().hex().upper().encode()
    saved = b"saved in RAM only" if live else b"flushed"
    invalid = b"error: invalid MS5P hex frame"
    usage = b"usage: run ms5p NAME"
    preview = b" datagram=43 serial=47 bytes\r\nOffline preview only. Nothing sent.\r\n"
    warning = b"\r\nOffline inspection only. Identity and delivery unverified.\r\n"
    for command, expected in (
        (b"run ms5p", b"usage: run ms5p"),
        (b"run ms5p capture", b"error: absent"),
        (b"write capture " + data, saved),
        (b"run ms5p capture", b"MS5P datagram DATA index=255 count=256 bytes=5 hops=8 ttl=86400s" + warning),
        (b"run ms5p capture relay 0 5", b"Relay preview hops=7 ttl=86400s" + preview),
        (b"run ms5p capture relay 1001 1024", b"Relay preview hops=7 ttl=86398s" + preview),
        (b"run ms5p capture relay 86399000 5", b"Relay preview hops=7 ttl=1s" + preview),
        (b"run ms5p capture relay 86399001 5", b"Relay blocked: lifetime exhausted"),
        (b"run ms5p capture relay 0 4", b"Relay blocked: payload exceeds link limit"),
        (b"run ms5p capture relay 0 0", usage),
        (b"run ms5p capture relay 0 1025", usage),
        (b"run ms5p capture relay 4294967296 5", usage),
        (b"run ms5p capture relay -1 5", usage),
        (b"run ms5p capture relay 0", usage),
        (b"run ms5p capture relay 0 5 extra", usage),
        (b"cat capture", b"\r\n" + data + b"\r\n"),
        (b"write capture " + serial, saved),
        (b"run ms5p capture", b"MS5P serial RECEIPT index=0 count=1 bytes=2 hops=0 ttl=1s" + warning),
        (b"run ms5p capture relay 0 2", b"Relay blocked: no hops left"),
        (b"append capture 00", saved),
        (b"run ms5p capture relay 0 2", invalid),
        (b"run ms5p capture", invalid),
        (b"write capture " + data[:-1], saved),
        (b"run ms5p capture", invalid),
        (b"run ms5p capture plan 0", usage),
        (b"run ms5p capture plan 1025", usage),
        (b"run ms5p capture plan 3 extra", usage),
        (b"write capture abcdefg", saved),
        (b"run ms5p capture plan 3", b"DATA plan payload=7 fragments=3 datagram=121 serial=133 bytes"),
        (b"run ms5p capture plan 1", b"DATA plan payload=7 fragments=7 datagram=273 serial=301 bytes"),
        (b"run ms5p capture plan 1024", b"DATA plan payload=7 fragments=1 datagram=45 serial=49 bytes"),
        (b"cat capture", b"\r\nabcdefg\r\n"),
        (b"write capture xx", saved),
        (b"run ms5p capture", invalid),
        (b"rm capture", saved),
    ):
        conn.sendall(command + b"\r")
        receive(b"ms5> ", expected)


def history_checks(conn, receive, vm):
    def submit(line, expected):
        conn.sendall(line + b"\r")
        receive(b"ms5> ", expected + b"\r\n")

    # Fill and wrap the seven slots. An eighth Up stays at the oldest entry.
    for i in range(1, 10):
        submit(f"calc {i} + 10".encode(), str(i + 10).encode())
    submit(b"\x10"*8, b"calc 3 + 10\r\n13")
    submit(b"\x10\x08\x08" + b"20", b"\r\n23")
    submit(b"calc 6 * 9\x10\x0e", b"calc 6 * 9\r\n54")
    submit(b"find caf\xc3\xa9\x10\x0e", b"find caf\xc3\xa9\r\nno match")
    submit(b"\x10\x08e", b"\x08 \x08e\r\nno match")
    submit(b"calc 7 * 8", b"56")
    submit(b"x"*241, b"error: line too long")
    submit(b"\xff", b"error: invalid UTF-8")
    submit(b"\x10", b"calc 7 * 8\r\n56")
    # PS/2 extended make/break codes must recall without executing.
    vbox("controlvm", vm, "keyboardputscancode", "e0", "48", "e0", "c8")
    receive(b"calc 7 * 8", b"calc 7 * 8")
    submit(b"\x089", b"\r\n63")
    conn.sendall(b"calc 5 * 5")
    receive(b"calc 5 * 5", b"calc 5 * 5")
    vbox("controlvm", vm, "keyboardputscancode", "e0", "48", "e0", "c8",
         "e0", "50", "e0", "d0", "1c", "9c")
    receive(b"ms5> ", b"calc 5 * 5\r\n25\r\n")
    conn.sendall(b"cal")
    receive(b"cal", b"cal")
    vbox("controlvm", vm, "keyboardputscancode", "0f", "8f")
    receive(b"c", b"c")
    submit(b" 8 * 9", b"\r\n72")
    submit(b"\x10", b"calc 8 * 9\r\n72")
    # The guest must execute the edited line, including edits after recall.
    submit(b"calc 4  5\x1b[D\x1b[D*", b"\r\n20")
    submit(b"\x1b[A\x1b[D\x1b[3~6", b"\r\n24")
    submit(b"alc 7 * 8\x1b[Hc\x1b[F", b"\r\n56")
    submit(b"calc 8x * 9" + b"\x02"*4 + b"\x08\x05", b"\r\n72")
    submit(b"bad\x15calc 11 * 11", b"\r\n121")
    submit(b"write abort bad\x1b[Z", b"error: unsupported escape sequence")
    submit(b"cat abort", b"error: absent")
    # Home, Delete, End, Left, Right, Enter on the virtual PS/2 keyboard.
    conn.sendall(b"xcalc 7 * 9")
    receive(b"xcalc 7 * 9", b"xcalc 7 * 9")
    vbox("controlvm", vm, "keyboardputscancode", *(
        "e0 47 e0 c7 e0 53 e0 d3 e0 4f e0 cf e0 4b e0 cb e0 4d e0 cd 1c 9c").split())
    receive(b"ms5> ", b"\r\n63\r\n")


def exercise(conn, log, phase, token, vm):
    def receive(end, expected):
        data = bytearray()
        deadline = time.monotonic() + 45  # for this reply, however many came before
        while not data.endswith(end):
            conn.settimeout(max(0.1, deadline - time.monotonic()))
            chunk = conn.recv(4096)
            if not chunk:
                raise RuntimeError("serial disconnected")
            log.write(chunk)
            log.flush()
            if b"ACPI S5 unavailable" in data + chunk:
                raise RuntimeError("ACPI S5 unavailable")
            if b"FAIL " in chunk and phase != "invalid":
                raise RuntimeError(repr(chunk))
            data.extend(chunk)
        if expected == b"MS5 KERNEL boot-services=off":
            for stage in (b"MS5 framebuffer=ready", b"MS5 keyboard=ps2",
                          b"MS5 trap-14 write-protection=ok",
                          b"MS5 trap-14 guard=ok nx=ok",
                          b"MS5 frames=dynamic partial-oom=ok",
                          b"MS5 VM handles=private stale=blocked frames=reclaimed",
                          b"MS5 paging=owned stack=guarded text=rx data=nx"):
                if stage not in data:
                    raise RuntimeError(f"missing boot evidence {stage!r}")
        if end == b"ms5> " and expected == b"MS5 KERNEL boot-services=off":
            if b"MS5 input=ioapic queue=ok" not in data:
                raise RuntimeError("missing interrupt input or queue check")
            if b"MS5 user-shell abi=1 bounds=ok" not in data or b"MS5 timer=advancing" not in data:
                raise RuntimeError("missing user task or timer evidence")
        if expected not in data:
            raise RuntimeError(repr(data[-500:]))
        return bytes(data)

    if phase == "invalid":
        receive(b"FAIL root-fs\r\n", b"MS5 KERNEL boot-services=off")
        return
    startup = receive(b"ms5> ", b"MS5 KERNEL boot-services=off")
    if phase == "control":
        vbox("controlvm", vm, "screenshotpng", OUT/"prompt.png")
        keyboard_demo(vm)
        # A single socket read can contain all three keyboard exchanges.
        demo = receive(b"42\r\n~ ms5> ", b"\r\n/home (ahci)\r\n")
        if b"calc\r\nwc\r\ngrep\r\nvmem" not in demo:
            raise RuntimeError("keyboard catalog output missing")
        vbox("controlvm", vm, "screenshotpng", OUT/"console.png")
    # The shell starts in /home. These phases work on the settings files at /.
    if b"MS5 home=ahci ms5fs-v3\r\n" not in startup or not startup.endswith(b"\r\n~ ms5> "):
        raise RuntimeError("home volume missing at startup")
    conn.sendall(b"cd /\r")
    receive(b"\r\nms5> ", b"cd /\r\n")
    if phase in DISPLAY_PHASES:
        if phase == "display-restart" and b"text: large, contrast\r\n" not in startup:
            raise RuntimeError("display preferences missing at startup")
        if phase == "display-invalid" and b"error: invalid display.cfg" not in startup:
            raise RuntimeError("damaged display settings silently accepted")
        if phase == "display-restart":
            if b"layout: korean\r\n" not in startup:
                raise RuntimeError("keyboard preferences missing at startup")
            # Type gksrmf with the restored map, then F1 and Enter.
            conn.sendall(b"write typed ")
            receive(b"write typed ", b"write typed ")
            vbox("controlvm", vm, "keyboardputscancode", "22", "a2", "25", "a5", "1f", "9f",
                 "13", "93", "32", "b2", "21", "a1", "3b", "bb", "1c", "9c")
            receive(b"ms5> ", b"flushed")
        if phase == "display-invalid" and b"error: invalid layout.cfg" not in startup:
            raise RuntimeError("damaged keyboard settings silently accepted")
        normal = b"text: normal, color"
        enlarged = b"text: large, contrast"
        cases = {
            "display-save": [
                (b"layout load", b"error: absent"),
                (b"layout save bogus", b"usage: layout"),
                (b"layout sa\t ko\t", b"layout save korean\r\nflushed"),
                (b"layout", b"layout: us"),
                (b"layout save korean", b"layout settings unchanged"),
                (b"previous layout.cfg", b"error: absent"),
                (b"display load", b"error: absent"),
                (b"display large", b"text: large, color"),
                (b"display contrast", enlarged),
                (b"display sa\t", b"display save\r\nflushed"),
                (b"display save", b"display settings unchanged"),
                (b"previous display.cfg", b"error: absent"),
                (b"display normal", b"text: normal, contrast"),
                (b"display color", normal),
                (b"display lo\t", enlarged),
                (b"display normal", b"text: normal, contrast"),
            ],
            "display-restart": [
                (b"display", enlarged),
                (b"cat typed", "\r\n한글\r\n".encode()),
                (b"layout", b"layout: us"),
                (b"layout lo\t", b"layout: korean"),
                (b"layout uk", b"layout: uk"),
                (b"cat display.cfg", b"MS5DISPLAY1 large contrast"),
                (b"display normal", b"text: normal, contrast"),
                *((f"write f{i} x".encode(), b"flushed") for i in range(29)),
                (b"df", b"slots used=32 free=0"),
                (b"layout save", b"flushed"),
                (b"previous layout.cfg", b"MS5LAYOUT1 korean"),
                (b"cat layout.cfg", b"MS5LAYOUT1 uk"),
                (b"write layout.cfg MS5LAYOUT1 greek extra", b"flushed"),
                (b"layout load", b"error: invalid layout.cfg"),
                (b"layout", b"layout: uk"),
                (b"display save", b"flushed"),
                (b"previous display.cfg", b"MS5DISPLAY1 large contrast"),
                (b"cat display.cfg", b"MS5DISPLAY1 normal contrast"),
                (b"write display.cfg MS5DISPLAY1 large bogus", b"flushed"),
                (b"display load", b"error: invalid display.cfg"),
                (b"display", b"text: normal, contrast"),
            ],
            "display-invalid": [
                (b"display", normal),
                (b"layout", b"layout: us"),
                (b"layout save", b"error: move layout.cfg before saving"),
                (b"mv layout.cfg map", b"flushed"),
                (b"layout save greek", b"error: full"),
                (b"display save", b"error: move display.cfg before saving"),
                (b"mv display.cfg keep", b"flushed"),
                (b"display save", b"error: full"),
                (b"cat keep", b"MS5DISPLAY1 large bogus"),
            ],
            "display-reset": [
                (b"layout", b"layout: us"),
                (b"layout load", b"error: absent"),
                (b"cat map", b"MS5LAYOUT1 greek extra"),
                (b"display", normal),
                (b"display load", b"error: absent"),
                (b"cat keep", b"MS5DISPLAY1 large bogus"),
            ],
        }
        for line, expected in cases[phase]:
            conn.sendall(line + b"\r")
            receive(b"ms5> ", expected)
        conn.sendall(b"halt\r")
        receive(b"MS5 halted\r\n", b"MS5 halted")
        return

    def interrupts():
        conn.sendall(b"irqs\r")
        response = receive(b"ms5> ", b"ps2=")
        counts = re.search(rb"ps2=([0-9a-f]{8}) com1=([0-9a-f]{8}) overflow=00000000 sata=([0-9a-f]{8})\r\n", response)
        if not counts:
            raise RuntimeError(f"input overflow or missing counters: {response!r}")
        return tuple(int(value, 16) for value in counts.groups())

    if phase in MODES:
        width, height = MODES[phase]
        cols, rows = (width - 48)//12, (height - 118)//20

        def command(line, expected):
            conn.sendall(line + b"\r")
            receive(b"ms5> ", expected + b"\r\n")

        def capture(suffix):
            name = f"{phase}-{suffix}.png"
            vbox("controlvm", vm, "screenshotpng", OUT/name)
            if unpack(">II", (OUT/name).read_bytes()[16:24]) != (width, height):
                raise RuntimeError("unexpected screenshot dimensions")
            return name

        def type_keys(scans, expected):
            conn.sendall(b"write keys ")
            receive(b"write keys ", b"write keys ")
            vbox("controlvm", vm, "keyboardputscancode", *scans.split(), "e0", "1c", "e0", "9c")
            receive(b"ms5> ", b"flushed\r\n")
            command(b"cat keys", b"\r\n" + expected)

        command(b"display", f"display: {width}x{height} pixels, {cols}x{rows} cells".encode())
        command(b"layout", b"layout: us")
        command(b"layout uk", b"layout: uk")
        type_keys("2a 03 83 28 a8 2b ab 56 d6 aa 2b ab 56 d6", b'"@~|#\\')
        # UK shifted keys, F2 E9 and F2 20AC.
        type_keys("2a 04 84 29 a9 aa 3c bc 12 92 0a 8a 1c 9c "
                  "3c bc 03 83 0b 8b 1e 9e 2e ae 1c 9c", "\u00a3\u00ac\u00e9\u20ac".encode())
        # F2 D55C, F2 AE00 using the physical US keys, even with UK selected.
        type_keys("3c bc 20 a0 06 86 06 86 2e ae 1c 9c "
                  "3c bc 1e 9e 12 92 0b 8b 0b 8b 1c 9c", "한글".encode())
        command(b"layout dvorak", b"layout: dvorak")
        command(b"layout bad", b"usage: layout us|uk|dvorak|greek|korean|save [NAME]|load")
        command(b"layout", b"layout: dvorak")
        type_keys("10 90 11 91 12 92 13 93 14 94 15 95 3a ba 1f 9f 2a 1f 9f aa", b"',.pyfOo")
        type_keys("3b bb 10 90 11 91 12 92 13 93 14 94 15 95", b"qwerty")
        command(b"layout", b"layout: us")
        command(b"layout gr\t", b"layout: greek")
        type_keys("2a 1e 9e aa 16 96 23 a3 27 a7 31 b1 1e 9e", "Αθη\u0301να".encode())
        type_keys("3b bb 1e 9e 3d bd 11 91 1f 9f 3a ba 11 91 2a 1f 9f aa 3b bb",
                  "aςσΣσ".encode())
        command(b"layout", b"layout: us")
        type_keys("3d bd 17 97 2a 27 a7 aa 27 a7 0e 8e 15 95 2a 27 a7 aa 27 a7 3b bb",
                  "υ\u0308\u0301".encode())
        command(b"layout ko\t", b"layout: korean")
        # gksrmf (한글), with Caps Lock ignored, then F1.
        type_keys("3a ba 22 a2 25 a5 1f 9f 13 93 32 b2 21 a1 3b bb", "한글".encode())
        command(b"layout", b"layout: us")
        # F4, rkqt + k splits 값 into 갑사. Shift-R and hk make 꽈.
        type_keys("3e be 13 93 25 a5 10 90 14 94 25 a5 39 b9 "
                  "2a 13 93 aa 23 a3 25 a5 3b bb", "갑사 꽈".encode())
        # Insert rksk before a suffix, then delete the second syllable.
        type_keys("2d ad e0 4b e0 cb 3e be 13 93 25 a5 1f 9f 25 a5 0e 8e 3b bb", "가x".encode())
        command(b"layout us", b"layout: us")
        capture("layout")
        # Render identical text from two encodings, including a mark at the wrap boundary.
        from unicodedata import normalize
        for form in ("NFC", "NFD"):
            conn.sendall(b"clear\r")
            receive(b"ms5> ", b"\x1b[2J\x1b[H")
            for sample in ("Caf\u00e9  No\u00ebl  pi\u00f1ata  fa\u00e7ade  \u00c5ngstr\u00f6m",
                           "\u00c0\u00c9\u00ce\u00d6\u00dc  \u00c6\u00d8\u00df  \u00bfQu\u00e9?  \u00a3 \u00a5 \u00d7 \u00f7",
                           "Αθήνα  Ελληνικά  Μαΐου  ΰ  Ϊ  Ϋ  Ώ  ς σ",
                           "한글 서울 읽다 꽃 값 왜 희 힣",
                           "x" * (cols - len("ms5> write keys ") - 1) + "\u00e9!"):
                data = normalize(form, sample).encode()
                typed = data.replace(b"e\xcc\x81", b"ex\x08\xcc\x81")
                command(b"write keys " + typed, b"flushed")
                command(b"cat keys", b"\r\n" + data)
            if form == "NFC":
                composed = capture("composed")
            else:
                wait_screen(vm, composed, f"{phase}-decomposed.png")
        conn.sendall(b"clear\r")
        receive(b"ms5> ", b"\x1b[2J\x1b[H")
        reference = capture("clear")
        normal = f"display: {width}x{height} pixels, {cols}x{rows} cells".encode()
        large = f"display: {width}x{height} pixels, {cols//2}x{rows//2} cells".encode()
        command(b"display la\t", b"text: large, color\r\n" + large)
        command(b"display invalid", b"usage: display [normal|large|contrast|color|save|load]")
        command(b"display", b"text: large, color\r\n" + large)
        sample = "Café  Αθήνα  한글".encode()
        command(b"write keys " + sample, b"flushed")

        def contrast_sample():
            conn.sendall(b"clear\r")
            receive(b"ms5> ", b"\x1b[2J\x1b[H")
            command(b"cat keys", b"\r\n" + sample)
            command(b"display contr\t", b"text: large, contrast\r\n" + large)

        contrast_sample()
        contrast = capture("contrast")
        # Drawing directly in high contrast must match repainting existing cells.
        contrast_sample()
        wait_screen(vm, contrast, f"{phase}-repaint.png")
        command(b"help", b"halt shutdown")
        command(b"cat keys", b"\r\n" + sample)
        command(b"display normal", b"text: normal, contrast\r\n" + normal)
        command(b"display color", b"text: normal, color\r\n" + normal)
        conn.sendall(b"clear\r")
        receive(b"ms5> ", b"\x1b[2J\x1b[H")
        wait_screen(vm, reference, f"{phase}-restored.png")

        def tinted(suffix):
            """The pixels of the first three rows of text, and their colors."""
            _, _, step, lines = load((OUT/capture(suffix)).read_bytes(), 132)
            part = [bytes(line) for line in lines[72:]]
            return part, {line[at:at+3].hex() for line in part for at in range(0, len(line), step)}

        # Prompts and a failure have the tints of the terminal on the desktop:
        # the folder in gold, the mark in crimson, the failure in light red.
        command(b"cd", b"cd")
        command(b"display invalid", b"usage: display [normal|large|contrast|color|save|load]")
        direct, colors = tinted("tinted")
        if colors != {"0b0a0d", "d9c9b8", "bf2e43", "eae6e9", "ff7b88"}:
            raise RuntimeError(f"tints of the console: {sorted(colors)}")
        # Painting every cell again, twice, must give what drawing them one by one gave.
        command(b"display contrast", b"text: normal, contrast\r\n" + normal)
        command(b"display color", b"text: normal, color\r\n" + normal)
        if tinted("tinted-again")[0] != direct:
            raise RuntimeError("repainting changed the tints of the console")
        conn.sendall(b"cd /\r")
        receive(b"\r\nms5> ", b"cd /\r\n")
        conn.sendall(b"clear\r")
        receive(b"ms5> ", b"\x1b[2J\x1b[H")
        for _ in range(rows//2 + 1):
            command(b"help", b"halt shutdown")
        after_scroll = capture("scroll")
        if (OUT/after_scroll).read_bytes() == (OUT/reference).read_bytes():
            raise RuntimeError("scroll left display blank")
        conn.sendall(b"clear\r")
        receive(b"ms5> ", b"\x1b[2J\x1b[H")
        wait_screen(vm, reference, f"{phase}-cleared-again.png")
        if not all(interrupts()):
            raise RuntimeError("missing device events")
        conn.sendall(b"halt\r")
        receive(b"MS5 halted\r\n", b"MS5 halted")
        return
    if phase == "shutdown":
        for line, expected in ((b"cat note", b"old text"), (b"previous note", b"repaired")):
            conn.sendall(line + b"\r")
            receive(b"ms5> ", b"\r\n" + expected + b"\r\n")
        conn.sendall(b"write note " + token + b"\r")
        receive(b"ms5> ", b"flushed")
        conn.sendall(b"shutdown\r")
        receive(b"MS5 shutdown flushed\r\n", b"MS5 shutdown flushed")
        return wait_poweroff(vm)
    if phase == "control":
        conn.sendall(b"clear\r")
        receive(b"ms5> ", b"\x1b[2J\x1b[H")
        vbox("controlvm", vm, "screenshotpng", OUT/"clear.png")
        conn.sendall(b"help\r")
        receive(b"ms5> ", b"probe-restart halt shutdown")
        vbox("controlvm", vm, "screenshotpng", OUT/"wrap.png")
        conn.sendall(b"clear\r")
        receive(b"ms5> ", b"\x1b[2J\x1b[H")
        wait_screen(vm, "clear.png", "cleared-again.png")
    keys, uart, sata = interrupts()
    if not sata or not uart or (phase == "control" and not keys):
        raise RuntimeError("missing input interrupts")

    def free_frames():
        conn.sendall(b"mem\r")
        output = receive(b"ms5> ", b"mem\r\n")
        return int(output.split(b"\r\n")[-2], 16)

    baseline = free_frames()
    if not 96 <= baseline < 1 << 20:
        raise RuntimeError("invalid available frame count")

    def ticks():
        conn.sendall(b"ticks\r")
        output = receive(b"ms5> ", b"ticks\r\n")
        return int(output.split(b"\r\n")[-2], 16)

    first = ticks()
    conn.sendall(b"pwz\x08d\r")
    receive(b"ms5> ", b"/ (ahci)")
    # The edit may complete within a single APIC interval.
    tick_deadline = time.monotonic() + 2
    while ticks() <= first:
        if time.monotonic() >= tick_deadline:
            raise RuntimeError("timer failed to advance across input")
    conn.sendall(b"probe\r")
    receive(b"ms5> ", b"MS5 preemption=ok stacks=private faults=14,6,13 workers=4 registers=ok heap=ok")
    conn.sendall(b"apps\r")
    listing = receive(b"ms5> ", b"\r\ncalc\r\nwc\r\ngrep\r\nvmem\r\nms5p\r\n")
    if phase == "extended":
        inspect_ms5p(conn, receive)
    if (b"\r\necho\r\n" in listing) != (phase in ("extended", "bad-extra")):
        raise RuntimeError("unexpected extension list")
    report = b"vmem: 16 reserved, 8 zero-page reads, 8 copy-on-write, 8 direct writes, 16 released\r\n"
    conn.sendall(b"run vmem\r")
    receive(b"ms5> ", report)
    if phase == "write":
        history_checks(conn, receive, vm)
        for pair in (b"vmem tls A | vmem tls B", b"vmem tls B | vmem tls A"):
            conn.sendall(b"pair " + pair + b"\r")
            reply = receive(b"ms5> ", b"tls A: offset 8 preserved\r\n")
            if b"tls B: offset 4088 preserved\r\n" not in reply or b"error:" in reply:
                raise RuntimeError("task-local storage lost on switch or slot reuse")
        conn.sendall(b"pair vmem stale | vmem\r")
        reply = receive(b"ms5> ", b"error: program failed")
        if reply.count(report) != 1 or free_frames() != baseline:
            raise RuntimeError("unmapped access affected sibling or leaked pages")
        conn.sendall(b"run vmem\r")
        receive(b"ms5> ", report)
    if phase == "bad-app":
        for _ in range(2):
            conn.sendall(b"calc 6 * 7\r")
            receive(b"ms5> ", b"error: program unavailable")
        conn.sendall(b"probe\r")
        receive(b"ms5> ", b"MS5 preemption=ok stacks=private faults=14,6,13 workers=4 registers=ok heap=ok")
    else:
        conn.sendall(b"calc 6 * 7\r")
        receive(b"ms5> ", b"\r\n42\r\n")
    if phase in ("write", "bad-app"):
        conn.sendall(b"pair wc absent | calc 7 * 6\r" if phase == "bad-app"
                     else b"pair calc 7 * 6 | unknown\r")
        reply = receive(b"ms5> ", b"error: program unavailable")
        if b"error: absent" in reply or b"\r\n42\r\n" in reply:
            raise RuntimeError("partially loaded batch ran")
    marker = (b"cat marker", b"\r\n" + token + b"\r\n")
    absent = (b"cat marker", b"error: absent")
    missing = (b"cat five", b"error: absent")
    unicode_text = "caf\u00e9 \u20ac \U0001f680".encode()
    erase_groups = "".join(group + "\b" for group in (
        "e\u0301", "n\u0303\u0301", "\U0001f1fa\U0001f1f8", "\U0001f44d\U0001f3fd",
        "\u2764\ufe0f", "\U0001f469\u200d\U0001f4bb")).encode()
    unicode_file = (b"cat four", b"\r\n" + unicode_text + b"\r\n")
    cases = {
        "vm-packed": [
            (b"menu", b"QUICK MENU"),
            (b"2", b"calc 6 * 7\r\n42\r\n"),
            (b"vm create Small 1 512 dynamic 8", b"flushed"),
            (b"vm open Small", b"Stopped VM handle 1"),
            (b"vm load 1 0 Small", b"Loaded bytes="),
            (b"vm load 1 1024 Small", b"Loaded bytes="),
            *((f"vm sector 1 write {i} {0 if i < 32 else 544}".encode(),
               b"Transferred 512 bytes") for i in range(64)),
            (b"vm media detach 1", b"Detached RAM disk 1"),
            (b"vm media patch 1 64 0 Small", b"error: RAM disk full (64 nonzero sectors)"),
            (b"vm media verify 1 64 0 Small", b"Different bytes=24"),
            (b"vm media patch 1 0 8 Small", b"Changed bytes="),
            (b"vm media patch 1 0 8 Small confirm", b"RAM sector updated (volatile)"),
            (b"vm media verify 1 0 8 Small", b"Different bytes=0"),
            (b"vm media attach 1 1", b"RAM disk attached"),
            (b"write DiskTest BAF803B044EEB04BEEF4", b"flushed"),
            (b"vm hex 1 2550 DiskTest", b"Loaded bytes=10"),
            (b"vm sector 1 write 62 2048", b"Transferred 512 bytes"),
            (b"rm DiskTest", b"flushed"),
            (b"vm media save attached 1 packed compact", b"flushed"),
            (b"vm load 1 8 Small", b"Loaded bytes=24"),
            (b"vm sector 1 write 1 0", b"Transferred 512 bytes"),
            (b"vm media update attached 1 packed", b"Changed sectors=1 file slots=14 -> 14"),
            (b"vm media update attached 1 packed confirm", b"flushed"),
            (b"vm media detach 1", b"Detached RAM disk 2"),
            (b"vm media archives", b"packed MiB=8 nonzero=64 files=14"),
            (b"vm media restore packed", b"Detached RAM disk 3"),
            (b"vm media clone 3 16", b"Detached RAM disk 4"),
            (b"vm media compare 3 4 extended", b"Expected zero extension MiB=8\r\nDifferent sectors=0"),
            (b"vm media inspect 4", b"Volatile disk MiB=16 frame bytes=32768"),
            (b"vm media discard 4 confirm", b"Detached RAM disk discarded"),
            (b"vm media compare 2 3", b"Different sectors=0"),
            (b"vm media discard 2 confirm", b"Detached RAM disk discarded"),
            (b"vm media discard 3 confirm", b"Detached RAM disk discarded"),
            (b"vm close 1", b"VM handle closed"),
            (b"vm media create 1", b"Detached RAM disk 5"),
            (b"vm media patch 5 2047 0 Small", b"Changed bytes=24"),
            (b"vm media patch 5 2047 0 Small confirm", b"RAM sector updated (volatile)"),
            (b"vm media clone 5 16", b"Detached RAM disk 6"),
            (b"vm media save 6 grown compact", b"flushed"),
            (b"vm media discard 5 confirm", b"Detached RAM disk discarded"),
            (b"vm media discard 6 confirm", b"Detached RAM disk discarded"),
        ],
        "vm-packed-reopen": [
            (b"vm media restore packed", b"Detached RAM disk 1"),
            (b"vm media restore roundtrip", b"Detached RAM disk 2"),
            (b"vm media verify 2 0 8 Small", b"Different bytes=0"),
            (b"vm media compare 1 2", b"Different sectors=0"),
            (b"vm media zero 1 0", b"Changed bytes=32"),
            (b"vm media zero 1 0 confirm", b"RAM sector updated (volatile)"),
            (b"vm media compare 1 2", b"Different sectors=1"),
            (b"vm media verify 2 0 8 Small", b"Different bytes=0"),
            (b"vm media discard 1 confirm", b"Detached RAM disk discarded"),
            (b"vm open Small", b"Stopped VM handle 1"),
            (b"vm media detach 1", b"Detached RAM disk 3"),
            (b"vm media attach 1 2", b"\r\nRAM disk attached\r\n"),
            (b"vm sector 1 read 63 0", b"Transferred 512 bytes"),
            (b"vm verify 1 480 Small", b"Verified bytes="),
            (b"vm close 1", b"VM handle closed"),
            (b"vm media save 3 blank compact", b"flushed"),
            (b"vm media archives", b"Archives valid=4 invalid=0"),
            (b"vm media restore grown", b"Detached RAM disk 4"),
            (b"vm media inspect 4", b"Volatile disk MiB=16 frame bytes=4096"),
            (b"vm media verify 4 2047 0 Small", b"Different bytes=0"),
            (b"vm media verify 4 32767 0 Small", b"Different bytes=24"),
            (b"vm open Small grown", b"error: RAM disk capacity mismatch"),
            (b"vm open Small roundtrip", b"Stopped VM handle 2"),
            (b"vm sector 2", b"nonzero=64/64"),
            (b"vm serial 2 disk 62 502 10", b"Software x86 HLT, virtual COM1: DK\r\n"),
            (b"vm sector 2 read 0 0", b"Transferred 512 bytes"),
            (b"vm verify 2 8 Small", b"Verified bytes=24"),
            (b"vm sector 2 read 1 0", b"Transferred 512 bytes"),
            (b"vm verify 2 8 Small", b"Verified bytes=24"),
            (b"vm close 2", b"VM handle closed"),
            (b"vm media discard 4 confirm", b"Detached RAM disk discarded"),
            (b"vm media discard 3 confirm", b"Detached RAM disk discarded"),
        ],
        "vm-max": [
            (b"vm create Large 1 512 dynamic 262144", b"flushed"),
            (b"vm open Large", b"Stopped VM handle 1"),
            (b"vm load 1 0 Large", b"Loaded bytes="),
            *((f"vm load 1 {i*32} Large".encode(), b"Loaded bytes=") for i in range(1, 16)),
            (b"rm Large", b"flushed"),
            *((f"vm sector 1 write {i} 0".encode(), b"Transferred 512 bytes") for i in range(12)),
            (b"vm media detach 1", b"Detached RAM disk 1"),
            (b"vm media save 1 limit", b"error: archive exceeds 32 file slots"),
            (b"df", b"generation=2 slots used=0 free=32"),
            (b"vm media attach 1 1", b"\r\nRAM disk attached\r\n"),
            (b"vm sector 1 write 0 512", b"Transferred 512 bytes"),
            (b"vm media detach 1", b"Detached RAM disk 2"),
            (b"vm media inspect 2", b"Volatile disk MiB=262144 frame bytes=8192"),
            (b"vm media save 2 limit", b"flushed"),
            (b"df", b"generation=3 slots used=32 free=0"),
            (b"vm media restore limit", b"Detached RAM disk 3"),
            (b"vm media compare 2 3", b"Different sectors=0"),
            (b"vm media discard 2 confirm", b"Detached RAM disk discarded"),
            (b"vm media discard 3 confirm", b"Detached RAM disk discarded"),
            (b"vm close 1", b"VM handle closed"),
        ],
        "vm-max-reopen": [
            (b"vm media archives", b"limit MiB=262144 nonzero=11 files=32"),
            (b"vm media restore limit", b"Detached RAM disk 1"),
            (b"vm media compact limit", b"Archive unchanged: no file slots saved"),
            (b"vm media remove limit", b"limit.31\r\nTo remove, type vm media remove limit confirm"),
            (b"vm media remove limit confirm", b"flushed"),
            (b"vm create Large 1 512 dynamic 262144", b"flushed"),
            (b"vm open Large", b"Stopped VM handle 1"),
            (b"vm media detach 1", b"Detached RAM disk 2"),
            (b"vm media attach 1 1", b"\r\nRAM disk attached\r\n"),
            (b"vm sector 1 read 11 0", b"Transferred 512 bytes"),
            (b"vm verify 1 0 Large", b"Verified bytes="),
            (b"vm media detach 1", b"Detached RAM disk 3"),
            (b"vm media discard 3 confirm", b"Detached RAM disk discarded"),
            (b"vm media attach 1 2", b"\r\nRAM disk attached\r\n"),
            (b"vm load 1 512 Large", b"Loaded bytes="),
            (b"rm Large", b"flushed"),
            *((f"vm sector 1 write {i} 512".encode(), b"Transferred 512 bytes") for i in range(11)),
            (b"vm media detach 1", b"Detached RAM disk 4"),
            (b"vm close 1", b"VM handle closed"),
            (b"vm media preview 4 full", b"Archive file slots=32 free after save=0"),
            (b"vm media preview 4 full compact", b"Archive file slots=3 free after save=29"),
            (b"vm media save 4 full", b"flushed"),
            (b"vm media compact full", b"Compact archive file slots=32 -> 3"),
            (b"df", b"slots used=32 free=0"),
            (b"vm media compact full confirm", b"error: preview compaction"),
            (b"vm media compact full", b"To compact, type vm media compact full confirm"),
            (b"vm media compact full confirm", b"flushed"),
            (b"vm media compact full", b"Archive unchanged: no file slots saved"),
            (b"df", b"slots used=3 free=29"),
            (b"vm media discard 4 confirm", b"Detached RAM disk discarded"),
        ],
        "vm-compact-reopen": [
            (b"vm media archives", b"full MiB=262144 nonzero=11 files=3"),
            (b"vm media archives previous", b"full MiB=262144 nonzero=11 files=32"),
            (b"vm media restore full", b"Detached RAM disk 1"),
            (b"vm media restore full previous", b"Detached RAM disk 2"),
            (b"vm media compare 1 2", b"Different sectors=0"),
            (b"vm media discard 1 confirm", b"Detached RAM disk discarded"),
            (b"vm media discard 2 confirm", b"Detached RAM disk discarded"),
            (b"write checked ok", b"flushed"),
        ],
        "vm-exchange": [
            (b"vm media restore backup", b"Detached RAM disk 1"),
            (b"vm media restore imported", b"Detached RAM disk 2"),
            (b"vm media compare 1 2", b"Different sectors=0"),
            (b"vm media discard 1 confirm", b"Detached RAM disk discarded"),
            (b"vm open Demo", b"Stopped VM handle 1"),
            (b"vm media detach 1", b"Detached RAM disk 3"),
            (b"vm media attach 1 2", b"\r\nRAM disk attached\r\n"),
            (b"vm sector 1 read 16383 0", b"Transferred 512 bytes"),
            (b"vm verify 1 0 original", b"Verified bytes=240"),
            (b"vm close 1", b"VM handle closed"),
            (b"write exchanged ok", b"flushed"),
            (b"vm media archives", b"Archives valid=2 invalid=0"),
            (b"vm media remove imported", b"Remove archive files=3\r\nimported\r\nimported.01\r\nimported.02\r\n"),
            (b"vm media remove imported confirm", b"flushed"),
        ],
        "vm-removed": [
            (b"vm media archives", b"Archive generation=2\r\nbackup MiB=8 nonzero=1 files=3\r\nArchives valid=1 invalid=0"),
            (b"vm media archives previous", b"Archives valid=2 invalid=0"),
            (b"vm media restore imported", b"error: absent"),
            (b"cat imported.01", b"error: absent"),
            (b"cat imported.02", b"error: absent"),
            (b"vm media restore imported previous", b"Detached RAM disk 1"),
            (b"vm media restore backup", b"Detached RAM disk 2"),
            (b"vm media compare 1 2", b"Different sectors=0"),
            (b"vm media discard 1 confirm", b"Detached RAM disk discarded"),
            (b"vm media discard 2 confirm", b"Detached RAM disk discarded"),
            (b"cat exchanged", b"\r\nok\r\n"),
            (b"write checked ok", b"flushed"),
        ],
        "vm-load": [
            (b"vm create Demo 1 512 dynamic 8", b"flushed"),
            (b"write payload " + b"A"*80, b"flushed"),
            (b"append payload " + b"B"*80, b"flushed"),
            (b"append payload " + b"C"*80, b"flushed"),
            (b"vm open Demo", b"Stopped VM handle 1"),
            (b"vm map 1 1 1", b"VM page range updated"),
            (b"vm load 1 4000 payload", b"Loaded bytes=240"),
            (b"vm pr\t 1 1 1 ro", b"VM page permissions updated"),
            (b"vm sector 1 write 16383 4000", b"Transferred 512 bytes"),
            (b"vm sector 1 read 0 4000", b"error: VM page is read-only"),
            (b"vm sector 1 read 16383 512", b"Transferred 512 bytes"),
            (b"vm verify 1 512 payload", b"Verified bytes=240"),
            (b"vm load 1 4094 Demo", b"error: VM page is read-only"),
            (b"vm verify 1 4000 payload", b"Verified bytes=240"),
            (b"vm pages 1", b"Read-only pages: 1\r\n"),
            (b"df", b"generation=4 slots used=2"),
            (b"write payload changed", b"flushed"),
            (b"vm verify 1 4000 payload", b"error: VM bytes differ"),
            (b"restore payload original", b"flushed"),
            (b"vm verify 1 4000 original", b"Verified bytes=240"),
            (b"vm media detach 1", b"Detached RAM disk 1"),
            (b"vm close 1", b"VM handle closed"),
            (b"vm media", b"disk 1 sectors=16384 nonzero=1/64"),
            (b"vm open Demo", b"Stopped VM handle 2"),
            (b"vm media detach 2", b"Detached RAM disk 2"),
            (b"vm media clone 1", b"Detached RAM disk 3"),
            (b"vm media inspect 3", b"Volatile disk MiB=8 frame bytes=4096\r\nNonzero sectors: 16383"),
            (b"vm media compare 1 3", b"Different sectors=0"),
            (b"vm media save 2 backup", b"flushed"),
            (b"vm media update 3 backup", b"Changed sectors=1 file slots=1 -> 3"),
            (b"vm media update 3 backup confirm", b"flushed"),
            (b"vm media update 3 backup", b"Archive unchanged"),
            (b"vm media save 3 backup", b"error: archive filename exists"),
            (b"df", b"generation=8 slots used=6"),
            (b"vm media discard 1 confirm", b"Detached RAM disk discarded"),
            (b"vm media attach 2 3", b"\r\nRAM disk attached\r\n"),
            (b"vm sector 2 read 16383 0", b"Transferred 512 bytes"),
            (b"vm verify 2 0 original", b"Verified bytes=240"),
            (b"vm close 2", b"VM handle closed"),
        ],
        "vm-reopen": [
            (b"df", b"generation=8 slots used=6"),
            (b"vm handles", b"VM handles=0"),
            (b"vm open Demo", b"Stopped VM handle 1"),
            (b"vm map 1 1 1", b"VM page range updated"),
            (b"vm media", b"Detached RAM disks=0/4 volatile"),
            (b"vm sector 1", b"RAM disk sectors=16384 nonzero=0/64 volatile"),
            (b"vm pages 1", b"Read-only pages: none\r\n"),
            (b"vm verify 1 4000 original", b"error: VM bytes differ"),
            (b"vm media restore backup", b"Detached RAM disk 1"),
            (b"vm media restore backup previous", b"Detached RAM disk 2"),
            (b"vm media compare 1 2", b"Different sectors=1"),
            (b"vm media discard 2 confirm", b"Detached RAM disk discarded"),
            (b"vm media inspect 1", b"Volatile disk MiB=8 frame bytes=4096\r\nNonzero sectors: 16383"),
            (b"vm media detach 1", b"Detached RAM disk 3"),
            (b"vm media attach 1 1", b"\r\nRAM disk attached\r\n"),
            (b"vm sector 1 read 16383 0", b"Transferred 512 bytes"),
            (b"vm verify 1 0 original", b"Verified bytes=240"),
            (b"vm load 1 4000 original", b"Loaded bytes=240"),
            (b"vm verify 1 4000 original", b"Verified bytes=240"),
            (b"df", b"generation=8 slots used=6"),
            (b"write serial baf803b04feeb04beef4", b"flushed"),
            (b"vm hex 1 4094 serial", b"Loaded bytes=10"),
            (b"vm protect 1 0 1 ro", b"VM page permissions updated"),
            (b"vm serial 1 4094 10", b"error: protect VM code pages read-only first"),
            (b"vm protect 1 1 1 ro", b"VM page permissions updated"),
            (b"vm serial 1 4094 10 3", b"Software serial paused, instructions remaining=253"),
            (b"vm open Demo", b"Stopped VM handle 2"),
            (b"vm hex 2 0 serial", b"Loaded bytes=10"),
            (b"vm protect 2 0 1 ro", b"VM page permissions updated"),
            (b"vm serial 2 0 10 1", b"Software serial paused, instructions remaining=255"),
            (b"vm close 2", b"VM handle closed"),
            (b"vm resume 2", b"error: unknown VM handle"),
            (b"vm resume 1", b"Software x86 HLT, virtual COM1: OK\r\n"),
            (b"write serial baf803eceeeceef4", b"flushed"),
            (b"vm protect 1 0 2 rw", b"VM page permissions updated"),
            (b"vm hex 1 4094 serial", b"Loaded bytes=8"),
            (b"vm protect 1 0 2 ro", b"VM page permissions updated"),
            (b"vm serial 1 4094 8", b"Waiting for virtual COM1 input"),
            (b"vm open Demo", b"Stopped VM handle 3"),
            (b"vm hex 3 0 serial", b"Loaded bytes=8"),
            (b"vm protect 3 0 1 ro", b"VM page permissions updated"),
            (b"vm serial 3 0 8", b"Waiting for virtual COM1 input"),
            (b"vm input 1 A", b"Virtual COM1 queued=1"),
            (b"vm input 3 XY", b"Virtual COM1 queued=2"),
            (b"vm input 1 B", b"Virtual COM1 queued=2"),
            (b"vm resume 3", b"Software x86 HLT, virtual COM1: XY\r\n"),
            (b"vm resume 1", b"Software x86 HLT, virtual COM1: AB\r\n"),
            (b"vm close 3", b"VM handle closed"),
            (b"vm close 1", b"VM handle closed"),
            (b"vm serial 1 4094 10", b"error: unknown VM handle"),
            (b"vm exits 2", b"handle 2 exit=close offset=0 completed=1\r\nms5> "),
            (b"vm exits", b"handle 1 exit=halt offset=7 completed=6\r\n"
             b"handle 3 exit=halt offset=7 completed=6\r\n"
             b"handle 1 exit=halt offset=9 completed=6\r\n"
             b"handle 2 exit=close offset=0 completed=1\r\nms5> "),
        ],
        "rollback-write": [
            (b"rollback", b"error: no previous snapshot"),
            (b"write note " + unicode_text, b"flushed"),
            *((f"write f{i} keep".encode(), b"flushed") for i in range(31)),
            (b"mv note renamed", b"flushed"),
            (b"rol\t", b"rollback\r\nRestore all files from generation 32. Changes to current files:\r\n"
             b"added note\r\ndeleted renamed\r\nTo replace the file table, type rollback confirm"),
            (b"df", b"generation=33 slots used=32 free=0"),
            (b"rollback confirm", b"error: preview with rollback first"),
            (b"rollback", b"added note"),
            (b"probe-restart", b"MS5 shell restart fault=6"),
            (b"rollback confirm", b"error: preview with rollback first"),
            (b"rollback", b"deleted renamed"),
            (b"rollback confirm", b"flushed"),
            (b"rollback confirm", b"error: preview with rollback first"),
            (b"df", b"generation=34 slots used=32 free=0"),
            (b"cat note", unicode_file[1]),
            (b"previous renamed", unicode_file[1]),
        ],
        "rollback-restart": [
            (b"repair", b"both snapshots valid"),
            (b"df", b"generation=34 slots used=32 free=0"),
            (b"cat note", unicode_file[1]),
            (b"cat renamed", b"error: absent"),
            (b"rollback", b"added renamed\r\ndeleted note"),
            (b"rollback confirm", b"flushed"),
            (b"cat renamed", unicode_file[1]),
            (b"write renamed next", b"flushed"),
            (b"revert renamed", b"Current: next"),
            (b"rollback confirm", b"error: preview"),
            (b"rollback", b"modified renamed"),
            (b"revert renamed confirm", b"error: preview"),
            (b"rollback", b"modified renamed"),
            (b"rollback confirm", b"flushed"),
            (b"cat renamed", unicode_file[1]),
            (b"previous renamed", b"\r\nnext\r\n"),
            (b"rollback", b"modified renamed"),
            (b"rollback confirm", b"flushed"),
            (b"df", b"generation=38 slots used=32 free=0"),
        ],
        "rollback-damage": [
            (b"df", b"generation=37 slots used=32 free=0"),
            (b"rollback confirm", b"error: no previous snapshot"),
            (b"repair confirm", b"error: preview with repair first"),
            (b"repa\t", b"Replace damaged snapshot with generation 37"),
            (b"cat renamed", unicode_file[1]),
            (b"repair confirm", b"error: preview with repair first"),
            (b"repair", b"type repair confirm"),
            (b"repair confirm", b"snapshot repaired and verified"),
            (b"repair", b"both snapshots valid"),
            (b"rollback", b"error: no previous snapshot"),
            (b"df", b"generation=37 slots used=32 free=0"),
        ],
        "rollback-mirror": [
            (b"df", b"generation=37 slots used=32 free=0"),
            (b"repair", b"Replace damaged snapshot with generation 37"),
            (b"cat renamed", unicode_file[1]),
            (b"rm renamed", b"flushed"),
            (b"rollback", b"added renamed"),
            (b"rollback confirm", b"flushed"),
            (b"df", b"generation=39 slots used=32 free=0"),
        ],
        "rollback-repaired": [
            (b"repair", b"both snapshots valid"),
            (b"df", b"generation=39 slots used=32 free=0"),
            (b"cat renamed", unicode_file[1]),
            (b"previous renamed", b"error: absent"),
            (b"ls | grep -v renamed | xargs cat | grep -x keep | wc -l", b"\r\n31\r\n"),
        ],
        "extended": [absent, (b"write note private", b"flushed"),
                     (b"run ec\t note", b"run echo note\r\nnote\r\n"),
                     (b"run echo " + token, b"\r\n" + token + b"\r\n"),
                     (b"pair echo first | echo second", b"\r\nfirst\r\n")],
        "bad-extra": [(b"run echo test", b"error: program unavailable"),
                      (b"calc 7 * 8", b"\r\n56\r\n")],
        "duplicate-extra": [(b"run echo test", b"error: program unavailable"),
                            (b"calc 7 * 8", b"\r\n56\r\n")],
        "bad-app": [absent, (b"write test still usable", b"flushed"),
                    (b"run wc test", b"2 words, 12 bytes"),
                    (b"grep test usable", b"\r\nstill usable\r\n")],
        "write": [
            (b"vm handles", b"VM handles=0"),
            (b"vm caps", b"Firmware enablement unchecked. Offline VM plans available."),
            (b"calc -14 + 3", b"\r\n-11\r\n"),
            (b"calc 0 - 9", b"\r\n-9\r\n"),
            (b"calc -17 / 3", b"\r\n-5\r\n"),
            (b"calc 19 % 5", b"\r\n4\r\n"),
            (b"calc -9223372036854775808 + 0", b"\r\n-9223372036854775808\r\n"),
            (b"calc 9223372036854775807 + 1", b"error: integer overflow"),
            (b"calc 1 / 0", b"error: division by zero"),
            (b"calc 1 x 2", b"usage: calc"),

            (b"pwd", b"/ (ahci)"), absent,
            (b"help", b"write|append FILE TEXT cat head tail wc FILE ..."),
            (b"df", b"MS5FS002 disk generation=0 slots used=0 free=32\r\n"
                    b"Text bytes used=0 appendable=0 new-file capacity=7680"),
            (b"du", b"\r\n0 bytes total\r\n"),
            (b"stat missing", b"error: absent"),
            (b"du bad!", b"error: invalid name"),
            (b"du ../bad", b"error: absent"),
            (b"previous", b"error: no previous snapshot"),
            (b"previous | sort", b"error: no previous snapshot"),
            (b"ls | sort | tail", b"ls | sort | tail\r\nms5> "),
            (b"changes", b"error: no previous snapshot"),
            (b"write draft caf\xc3\xa9", b"flushed"),
            (b"ca\tt dr\t", b"cat draft\r\ncaf\xc3\xa9\r\n"),
            (b"run w\t dra\t", b"run wc draft\r\n1 words, 5 bytes"),
            (b"layout u\ts", b"layout us\r\nlayout: us"),
            (b"stat draft", b"draft bytes=5 appendable=235 previous-bytes=absent"),
            (b"du draft", b"\r\n5 draft\r\n"),
            (b"df", b"generation=1 slots used=1 free=31\r\n"
                    b"Text bytes used=5 appendable=235 new-file capacity=7440"),
            (b"changes", b"\r\nadded draft\r\n"),
            (b"revert draft", b"error: absent from previous snapshot"),
            (b"write draft revised", b"flushed"),
            (b"stat draft", b"draft bytes=7 appendable=233 previous-bytes=5"),
            (b"changes", b"\r\nmodified draft\r\n"),
            (b"previous", b"\r\ndraft\r\n"),
            (b"restore draft draft", b"error: exists"),
            (b"restore draft ../copy", b"error: invalid name"),
            (b"restore absent earlier", b"error: absent"),
            (b"previous draft", b"\r\ncaf\xc3\xa9\r\n"),
            (b"restore draft earlier", b"flushed"),
            (b"du", b"\r\n7 draft\r\n5 earlier\r\n12 bytes total\r\n"),
            (b"cat earlier", b"\r\ncaf\xc3\xa9\r\n"),
            (b"cat draft", b"\r\nrevised\r\n"),
            (b"previous draft", b"\r\nrevised\r\n"),
            (b"rm draft", b"flushed"),
            (b"changes", b"\r\ndeleted draft\r\n"),
            (b"previous dr\t", b"previous draft\r\nrevised"),
            (b"cat dr\t", b"cat dr\r\nerror: absent"),
            (b"revert draft", b"error: deleted file"),
            (b"restore draft draft", b"flushed"),
            (b"cat draft", b"\r\nrevised\r\n"),
            (b"rm draft", b"flushed"),
            (b"rm earlier", b"flushed"),
            (b"find", b"usage: find TEXT"),
            (b"write menu caf\xc3\xa9 / caf\xc3\xa9", b"flushed"),
            (b"cu\t men\t -c 4", b"cut menu -c 4\r\n\xc3\xa9\r\n"),
            (b"cut menu -c -4", b"\r\ncaf\xc3\xa9\r\n"),
            (b"cut menu -c 8-", b"\r\ncaf\xc3\xa9\r\n"),
            (b"cut menu -f 2", b"\r\n/\r\n"),
            (b"cut menu -f 2 -d /", b"\r\n caf\xc3\xa9\r\n"),
            (b"cut menu -c 12", b"\r\n\r\nms5> "),
            (b"cut absent -f 1", b"error: absent"),
            *((b"cut menu " + bad, b"usage: cut NAME") for bad in
              (b"-c 0", b"-c 4-2", b"-c -", b"-c 2--3", b"-c 18446744073709551616",
               b"-c 1 -d ,", b"-f 1 -d aa", b"-f 1 -d", b"-f 2x")),
            (b"write index menu", b"flushed"),
            (b"cat menu | se\t s/caf\xc3\xa9/tea room/", b"sed s/caf\xc3\xa9/tea room/\r\ntea room / caf\xc3\xa9\r\n"),
            (b"cat menu index | sed s#caf\xc3\xa9#tea#g | sort", b"\r\nmenu\r\ntea / tea\r\nms5> "),
            (b"cat menu | sed s# / #,# | sed s/caf\xc3\xa9/x/g | cut -f 2 -d ,", b"\r\nx\r\n"),
            (b"cat index | sed s/menu// | wc -l", b"\r\n1\r\n"),
            (b"cat index | sed s/menu// > menu", b"error: empty output"),
            *((b"cat menu | sed " + bad + b" > menu", b"usage: sed") for bad in
              (b"s//a/", b"s/a/b", b"s/a/b/i", b"s#a#b#g#", b"s/a/b/gg")),
            (b"ls | grep absent | sed s///", b"usage: sed"),
            (b"previous menu | sed s/caf\xc3\xa9/tea/g > index", b"flushed"),
            (b"cat index", b"\r\ntea / tea\r\n"),
            (b"previous index > index", b"flushed"),
            (b"find menu", b"\r\nmenu\r\nindex\r\n"),
            (b"find caf\xc3\xa9 /", b"\r\nmenu\r\n"),
            (b"find MENU", b"no match"),
            (b"preview menu |caf\xc3\xa9|tea room|", b"\r\ntea room / tea room\r\n"),
            (b"cat menu", b"\r\ncaf\xc3\xa9 / caf\xc3\xa9\r\n"),
            (b"replace menu |caf\xc3\xa9|tea room|", b"flushed"),
            (b"replace menu # / ##", b"flushed"),
            (b"cat menu", b"\r\ntea roomtea room\r\n"),
            (b"replace menu /tea room//", b"error: empty file"),
            (b"replace menu /tea/tea/", b"file unchanged"),
            (b"replace menu /Tea/coffee/", b"no match"),
            (b"replace absent /a/b/", b"error: absent"),
            *((b"replace menu " + bad, b"usage: preview|replace") for bad in
              (b"//a/", b"/a/b", b"/a/b/c/", b"aaa", b"||")),
            (b"previous menu", b"\r\ntea room / tea room\r\n"),
            (b"rm menu", b"flushed"),
            (b"rm index", b"flushed"),
            (b"write alpha1 first", b"flushed"),
            (b"write alpha2 second", b"flushed"),
            (b"cat al\t2", b"cat alpha2\r\nsecond"),
            (b"write alpha prefix", b"flushed"),
            (b"ls | so\t | he\t -n 3", b"ls | sort | head -n 3\r\nalpha\r\nalpha1\r\nalpha2\r\nms5> "),
            (b"previous | sort -r", b"\r\nalpha2\r\nalpha1\r\nms5> "),
            (b"ls | gr\t -v alpha2 | cu\t -c 1-5 | sort -u | w\t -l", b"wc -l\r\n1\r\nms5> "),
            (b"ls | grep -x alpha", b"\r\nalpha\r\nms5> "),
            (b"previous | grep alpha | sort -r | cut -c 6 | paste -s", b"\r\n2 1\r\n"),
            (b"ls | sort | xa\t c\t", b"xargs cat\r\nprefix\r\nfirst\r\nsecond\r\nms5> "),
            (b"previous | sort -r | xargs du", b"\r\n6 alpha2\r\n5 alpha1\r\nms5> "),
            (b"previous | sort -r | xargs du | aw\t '{print NR,$2,$1}'",
             b"awk '{print NR,$2,$1}'\r\n1 alpha2 6\r\n2 alpha1 5\r\nms5> "),
            (b"ls | grep absent | awk '{sum += $1} END {print sum}'", b"\r\n0\r\nms5> "),
            (b"ls | grep absent | awk '{print $bad}'", b"usage: awk"),
            (b"ls | grep absent | xargs cat | wc -l", b"\r\n0\r\n"),
            (b"write names alpha2  alpha1 alpha2", b"flushed"),
            (b"cat names | awk '{print NF, $2, $NF}'", b"\r\n3 alpha1 alpha2\r\nms5> "),
            (b"cat names | awk '{print $2}' | xargs cat", b"\r\nfirst\r\nms5> "),
            (b"cat names | awk '{print $0}'", b"\r\nalpha2  alpha1 alpha2\r\nms5> "),
            (b"cat names | xargs sort", b"\r\nfirst\r\nsecond\r\nsecond\r\nms5> "),
            (b"ls | grep -x names | xargs cat | xargs cat | paste -s -d , > joined", b"flushed"),
            (b"cat joined", b"\r\nsecond,first,second\r\n"),
            (b"write names alpha1 missing", b"flushed"),
            (b"previous names | xargs cat | head -n 1", b"\r\nsecond\r\nms5> "),
            (b"cat names | xargs cat > joined", b"joined\r\nerror: absent\r\nms5> "),
            (b"cat names | xargs rm", b"usage: xargs cat|sort|du"),
            (b"cat joined", b"\r\nsecond,first,second\r\n"),
            (b"rm joined", b"flushed"),
            (b"rm names", b"flushed"),
            (b"ls | xargs du | awk '{sum += $1} END {print sum}' > total", b"flushed"),
            (b"cat total", b"\r\n17\r\n"),
            (b"write max 18446744073709551615", b"flushed"),
            (b"cat max | awk '{sum += $1} END {print sum}' | wc -c", b"\r\n21\r\n"),
            (b"cat max total | awk '{sum += $1} END {print sum}' > total", b"error: sum overflow"),
            (b"cat alpha | awk '{sum += $1} END {print sum}' > total", b"error: expected unsigned integer"),
            (b"cat alpha | awk '{print $2}' > total", b"error: empty output"),
            (b"cat total", b"\r\n17\r\n"),
            (b"previous max", b"error: absent"),
            (b"rm max", b"flushed"),
            (b"rm total", b"flushed"),
            (b"cat alpha1 alpha2 | grep missing | wc -l", b"\r\n0\r\n"),
            (b"cat alpha1 alpha2 | grep -v first", b"\r\nsecond\r\nms5> "),
            (b"cat alpha1 alpha2 | wc -w > tally", b"flushed"),
            (b"cat tally", b"\r\n2\r\n"),
            (b"rm tally", b"flushed"),
            (b"so\t alpha2 alpha1 alpha", b"sort alpha2 alpha1 alpha\r\nfirst\r\nprefix\r\nsecond\r\n"),
            (b"cat alpha2 alpha1 alpha2 | sort -ru", b"\r\nsecond\r\nfirst\r\nms5> "),
            (b"cat alpha2 alpha1 alpha2 | sort | un\t -c | sort -nr > tally", b"error: multiple"),
            (b"cat alpha2 alpha1 alpha2 | sort | uniq -c | sort -nr | head -n 1 > tally", b"flushed"),
            (b"cat tally", b"\r\n2 second\r\nms5> "),
            (b"cat alpha1 | uniq -x > tally", b"usage: ls | sort"),
            (b"cat tally", b"\r\n2 second\r\nms5> "),
            (b"rm tally", b"flushed"),
            (b"cat alpha1 alpha | tail -n 0", b"tail -n 0\r\nms5> "),
            (b"cat alpha1 absent | sort", b"sort\r\nerror: absent\r\nms5> "),
            *((b"cat alpha1 | " + bad, bad + b"\r\nusage: ls | sort") for bad in
              (b"sort -x", b"head -n -1", b"tail -n 18446744073709551616", b"sort | rm alpha1", b"sort |")),
            (b"cat alpha1", b"\r\nfirst\r\n"),
            (b"cat alpha2 alpha1 | sort | pa\t -s -d , > result", b"paste -s -d , > result\r\nflushed"),
            (b"cat result", b"\r\nfirst,second\r\n"),
            (b"cat alpha1 >> res\t", b"cat alpha1 >> result\r\nflushed"),
            (b"cat result > result", b"file unchanged"),
            (b"cat result | cut -f 2 -d , | grep second", b"\r\nsecondfirst\r\n"),
            (b"cat result | cut -c 99 > result", b"error: empty output"),
            (b"cat result | grep missing > result", b"error: empty output"),
            (b"cat result | wc -l | sort > result", b"error: wc must be last"),
            *((b"cat result | " + stage + b" > result", b"usage: ls | sort") for stage in
              (b"grep", b"grep -v", b"grep -z test", b"wc -q", b"grep missing | cut -c 0")),
            (b"cat alpha1 alpha2 > result", b"error: multiple rows"),
            (b"cat alpha1 | tail -n 0 > result", b"error: empty output"),
            (b"cat alpha1 | sort -x > result", b"usage: ls | sort"),
            (b"cat absent > result", b"error: absent"),
            (b"cat alpha1 | paste -s | sort > result", b"error: paste must be last"),
            *((b"cat alpha1 " + bad, b"usage: > NAME") for bad in
              (b">", b"> bad!", b"> result > alpha", b">>> result", b"> result | sort")),
            (b"cat result", b"\r\nfirst,secondfirst\r\n"),
            (b"previous result", b"\r\nfirst,second\r\n"),
            (b"previous result > result", b"flushed"),
            (b"cat result", b"\r\nfirst,second\r\n"),
            (b"previous result", b"\r\nfirst,secondfirst\r\n"),
            (b"rm result", b"flushed"),
            (b"cat alpha\t", b"cat alpha\r\nprefix"),
            (b"rm alpha2", b"flushed"),
            (b"cat alpha\t", b"cat alpha\r\nprefix"),
            (b"rm alpha1", b"flushed"),
            (b"rm alpha", b"flushed"),
            (b"write marker " + token, b"flushed"),
            (b"run vmem tls B", b"tls B: offset 4088 preserved"),
            (b"probe-restart", b"MS5 shell restart fault=6\r\nMS5 user-shell abi=1 bounds=ok"),
            (b"\x10calc 9 * 9", b"calc 9 * 9\r\n81\r\n"),
            marker,
            (b"probe", b"MS5 preemption=ok stacks=private faults=14,6,13 workers=4 registers=ok heap=ok"),
            (b"run vmem tls A", b"tls A: offset 8 preserved"),
            (b"write note old text", b"flushed"),
            (b"pair | wc note", b"error: program unavailable"),
            (b"pair wc note |", b"error: program unavailable"),
            (b"pair calc 2 + 2", b"error: program unavailable"),
            (b"pair wc note | wc note | wc note", b"error: program unavailable"),
            (b"run missing", b"error: program unavailable"),
            (b"run calc 8 / 2", b"\r\n4\r\n"),
            (b"wc missing", b"error: absent"),
            (b"cp note temp", b"flushed"),
            (b"mv temp marker", b"error: exists"),
            (b"mv temp three", b"flushed"),
            (b"changes", b"\r\nadded three\r\ndeleted temp\r\n"),
            (b"cat temp", b"error: absent"),
            (b"append three  here", b"flushed"),
            (b"wc three", b"3 words, 13 bytes"),
            (b"run grep three text here", b"\r\nold text here\r\n"),
            (b"grep three TEXT", b"no match"),
            (b"cat note", b"\r\nold text\r\n"),
            (b"write four " + "한글각\b한\b".encode(), b"flushed"),
            (b"cat four", "\r\n한글\r\nms5> ".encode()),
            (b"write four " + unicode_text + b"\xf0\x9f\x9a\x80\x08" + erase_groups, b"flushed"),
            (b"wc four", b"3 words, 14 bytes"),
            (b"grep four \xe2\x82\xac", unicode_file[1]),
            (b"write four " + b"a" * 228 + b"\xc3\xa9", b"error: line too long"),
            *[(b"write four " + bad, b"error: invalid UTF-8") for bad in
              (b"\xc0\xaf", b"\xe2", b"\xed\xa0\x80", b"\xf4\x90\x80\x80", b"\xc2\x85")],
            unicode_file,
            (b"write five 5", b"flushed"),
            (b"write long " + b"a "*40, b"flushed"),
            (b"append long " + b"b "*40, b"flushed"),
            (b"append long " + b"c "*40, b"flushed"),
            (b"append long x", b"error: too long"),
            (b"wc long", b"120 words, 240 bytes"),
            (b"grep long c", b"\r\n" + b"a "*40 + b"b "*40 + b"c "*40 + b"\r\n"),
            *((f"write f{i} value{i}".encode(), b"flushed") for i in range(7,33)),
            (b"cp three six", b"error: full"),
            (b"write six 6", b"error: full"),
            (b"write bad! 0", b"error: invalid name"),
            (b"write ../bad 0", b"error: full"),
            (b"write marker " + b"x"*228, b"error: line too long"),
            (b"ls", b"\r\nmarker\r\nnote\r\nthree\r\nfour\r\nfive\r\n"),
            (b"ls | sort | head", b"\r\nf10\r\nf11\r\nf12\r\nf13\r\nf14\r\nf15\r\nf16\r\nf17\r\nf18\r\nf19\r\nms5> "),
            (b"rm four", b"flushed"),
            (b"df", b"slots used=31 free=1"),
            (b"restore four four", b"flushed"),
            (b"rm five", b"flushed"), missing,
            (b"cp long backup", b"flushed"),
            (b"cat note > overflow", b"error: full"),
            (b"cat note >> backup", b"error: too long"),
            (b"cat long note | paste -s > backup", b"error: too long"),
            (b"cat note > backup", b"flushed"),
            (b"cat note long | tail -n 1 > backup", b"flushed"),
            (b"previous backup", b"\r\nold text\r\n"),
            (b"cat note long | sed s/a/aa/g > backup", b"error: too long"),
            (b"previous backup", b"\r\nold text\r\n"),
            (b"cat backup | sed s/a/x/g > backup", b"flushed"),
            (b"cat backup | sed s/x/a/g > backup", b"flushed"),
            (b"replace long /a/aa/", b"error: too long"),
            (b"wc long", b"120 words, 240 bytes"),
            (b"replace note /old/new/", b"flushed"), marker,
        ],
        "restart": [marker, unicode_file, missing, (b"wc backup", b"120 words, 240 bytes"),
                    (b"ls | wc -l", b"\r\n32\r\n"),
                    (b"ls | xargs cat | wc -c", b"\r\n758\r\nms5> "),
                    (b"ls | xargs du | awk '{sum += $1} END {print sum}'", b"\r\n726\r\nms5> "),
                    (b"cat long | awk '{print NF,$NF}'", b"\r\n120 c\r\nms5> "),
                    (b"cat long | awk '{print NR,$0}' > note", b"error: too long"),
                    (b"ls | xargs du | sort -nr | head -n 2 | sort", b"\r\n240 backup\r\n240 long\r\nms5> "),
                    (b"cat long backup | uniq -c > note", b"error: too long"),
                    (b"ls | xargs du | grep 240 | sort", b"\r\n240 backup\r\n240 long\r\nms5> "),
                    (b"previous | grep -x note | xargs cat", b"\r\nold text\r\nms5> "),
                    (b"ls | grep -x note | xargs cat", b"\r\nnew text\r\nms5> "),
                    (b"cat long long long long backup | wc -c", b"\r\n1205\r\n"),
                    (b"cat long backup | wc -w", b"\r\n240\r\n"),
                    (b"cat " + b" ".join([b"long"]*16) + b"|sed s/a/x/|sed s/x/y/|wc -c", b"\r\n3856\r\n"),
                    (b"cat " + b" ".join([b"long"]*17) + b"|sed s/a/x/|sed s/x/y/", b"error: pipeline storage full"),
                    (b"cat long | sed s/a/x/g | cut -c 1-3", b"\r\nx x\r\n"),
                    (b"cat note three | grep new text | cut -f 1", b"\r\nnew\r\nms5> "),
                    (b"cat overflow", b"error: absent"),
                    (b"df", b"slots used=32 free=0\r\nText bytes used=726 appendable=6954 new-file capacity=0"),
                    (b"du", b"\r\n726 bytes total\r\n"),
                    (b"stat long", b"long bytes=240 appendable=0 previous-bytes=240"),
                    (b"cut long -c 239-999", b"\r\nc \r\n"),
                    (b"cut long -f 40-41", b"\r\na b\r\n"),
                    (b"cut note -f 1", b"\r\nnew\r\n"),
                    (b"ls | sort | tail -n 3", b"\r\nmarker\r\nnote\r\nthree\r\nms5> "),
                    (b"cat long backup | sort -u", b"\r\n" + b"a "*40 + b"b "*40 + b"c "*40 + b"\r\nms5> "),
                    (b"find new text", b"\r\nnote\r\n"),
                    (b"restore note earlier", b"error: full"), (b"previous note", b"\r\nold text\r\n"),
                    (b"cat f32", b"value32"), (b"wc three", b"3 words, 13 bytes"), (b"cat note", b"\r\nnew text\r\n")],
        "recover": [marker, missing, (b"previous note", b"error: no previous snapshot"),
                    (b"stat note", b"note bytes=8 appendable=232 previous-bytes=unavailable"),
                    (b"cat note", b"\r\nold text\r\n"),
                    (b"write note repaired", b"flushed")],
        "repaired": [marker, (b"cat note", b"\r\nrepaired\r\n"),
                     (b"restore note earlier", b"error: full"),
                     (b"revert marker", b"file unchanged"),
                     (b"revert note confirm", b"error: preview"),
                     (b"revert note", b"Current: repaired\r\nPrevious: old text"),
                     (b"changes", b"modified note"),
                     (b"revert note confirm", b"error: preview"),
                     (b"revert note", b"To replace this file, type revert note confirm"),
                     (b"revert note confirm", b"flushed"),
                     (b"revert note confirm", b"error: preview"),
                     (b"cat note", b"\r\nold text\r\n"),
                     (b"previous note", b"\r\nrepaired\r\n"), marker],
        "reboot": [marker, unicode_file, (b"cat note", b"\r\n" + token + b"\r\n")],
        "control": [absent],
        "migrated": [(b"cat legacy", b"\r\nsaved from v1\r\n"),
                     (b"append legacy  ok", b"flushed"),
                     (b"wc legacy", b"4 words, 16 bytes")],
    }
    for line, result in cases[phase]:
        if line == b"write note old text":
            before_write = interrupts()[2]
        conn.sendall(line + b"\r")
        reply = receive(b"ms5> ", result)
        if line == b"help" and b"changes previous [NAME] restore NAME DEST" not in reply:
            raise RuntimeError("incomplete shell help")
        if line.startswith(b"pair echo ") and b"\r\nsecond\r\n" not in reply:
            raise RuntimeError("second TLS instance failed")
        if line == b"write note old text":
            if interrupts()[2] - before_write != 36:
                raise RuntimeError("expected 17 writes, two flushes and 17 verification reads")
            for _ in range(3):
                conn.sendall(b"pair calc 6 * 7 | wc note\r")
                reply = receive(b"ms5> ", b"\r\n42\r\n")
                if b"\r\n2 words, 8 bytes\r\n" not in reply or b"error:" in reply:
                    raise RuntimeError(repr(reply))
    _, final_uart, final_sata = interrupts()
    if final_sata <= sata:
        raise RuntimeError("SATA completions stalled")
    if final_uart <= uart:
        raise RuntimeError("COM1 interrupts stalled")
    if free_frames() != baseline:
        raise RuntimeError("leaked child frames")
    if phase == "write":
        vbox("controlvm", vm, "screenshotpng", OUT/"scroll.png")
    conn.sendall(b"halt\r")
    receive(b"MS5 halted\r\n", b"MS5 halted")


def boot(disk, phase, token, runner=exercise, *, ram_mib=2048, cpus=2, optical=None, control=None, display=None):
    vm = "ms5-test-" + uuid.uuid4().hex
    with socket.socket() as server:
        server.bind(("127.0.0.1", 0))
        server.listen()
        server.settimeout(45)
        port = server.getsockname()[1]
        vbox("createvm", "--name", vm, "--basefolder", OUT, "--register")
        try:
            vbox("modifyvm", vm, "--firmware", "efi64", "--memory", str(ram_mib),
                 "--cpus", str(cpus), "--ioapic", "on", "--nic1", "none",
                 "--graphicscontroller", "vmsvga", "--vram", "128",
                 "--uart1", "0x3F8", "4", "--uartmode1", "tcpclient", f"127.0.0.1:{port}")
            vbox("storagectl", vm, "--name", "SATA", "--add", "sata")
            if disk is not None:
                vbox("storageattach", vm, "--storagectl", "SATA", "--port", "0",
                     "--device", "0", "--type", "hdd", "--medium", disk)
            if control is not None:
                vbox("storageattach", vm, "--storagectl", "SATA", "--port", "2",
                     "--device", "0", "--type", "hdd", "--medium", control)
            if optical is not None:
                vbox("modifyvm", vm, "--boot1", "dvd", "--boot2", "none", "--boot3", "none")
                vbox("storageattach", vm, "--storagectl", "SATA", "--port", "1",
                     "--device", "0", "--type", "dvddrive", "--medium", optical)
            if display or phase in MODES:
                width, height = display or MODES[phase]
                vbox("setextradata", vm, "VBoxInternal2/EfiGraphicsResolution", f"{width}x{height}")
            if phase == "local":
                vbox("modifyvm", vm, "--uart1", "off")
            vbox("startvm", vm, "--type", "headless")
            if phase == "local":
                wait_screen(vm, "prompt.png", "local-prompt.png")
                keyboard_demo(vm)
                wait_screen(vm, "console.png", "local.png")
                print("PASS local display and keyboard without COM1", flush=True)
                return
            with server.accept()[0] as conn, (OUT/f"{phase}.log").open("wb") as log:
                runner(conn, log, phase, token, vm)
            print("PASS", phase, flush=True)
        finally:
            vbox("controlvm", vm, "poweroff", check=False)
            for port, medium in (("0", disk), ("1", optical), ("2", control)):
                if medium is not None:
                    vbox("storageattach", vm, "--storagectl", "SATA", "--port", port,
                         "--device", "0", "--medium", "none", check=False)
            forget(vm)


def forget(vm):
    """Forget a test machine and remove its folder. VirtualBox holds it for a
    moment after it stops. Its disks are not its own: VirtualBox must never
    delete them with it. On a busy computer a disk can still be attached at
    this point, and the caller reads it afterwards."""
    for attempt in range(20):
        if vbox("unregistervm", vm, check=attempt == 19).returncode == 0:
            break
        time.sleep(.5)
    for attempt in range(6):
        rmtree(OUT/vm, ignore_errors=True)  # one log can stay behind for a moment
        if not (OUT/vm).exists():
            break
        time.sleep(.5)


def damage(path, phase, survivor=None):
    # Only alter the disposable copy. Preserve the previous snapshot on recovery.
    with path.open("r+b") as stream:
        stream.seek(1048576 + 97 * 4)
        slot, = unpack("<I", stream.read(4))
        start = (slot + 2) * 1048576
        stream.seek(start)
        if phase in ("bad-extra", "duplicate-extra"):
            from build import PROGRAMS
            header = start + (ROOT_SECTORS + 17*len(PROGRAMS))*512
            stream.seek(header)
            if stream.read(8) != b"MS5APP03":
                raise ValueError("unexpected extension location")
            if phase == "duplicate-extra":
                stream.seek(header + 12)
                stream.write(b"calc".ljust(16, b"\0"))
            else:
                stream.seek(header + 512)
                byte = stream.read(1)[0]
                stream.seek(-1, 1)
                stream.write(bytes([byte ^ 1]))
            return
        if phase == "bad-app":
            stream.seek(start + ROOT_SECTORS*512)
            if stream.read(8) != b"MS5APP02":
                raise ValueError("unexpected program location")
            stream.seek(start + (ROOT_SECTORS+1)*512)
            byte = stream.read(1)[0]
            stream.seek(-1, 1)
            stream.write(bytes([byte ^ 1]))
            return
        copies = [stream.read(SNAPSHOT), stream.read(SNAPSHOT)]
        if not all(data.startswith(b"MS5FS002") for data in copies):
            raise ValueError("unexpected snapshot location")
        newest = max(range(2), key=lambda i: unpack("<I", copies[i][8:12])[0])
        if phase == "rollback-mirror":
            if survivor is None or copies != [survivor[1], survivor[1]]:
                raise ValueError("repair must duplicate the surviving snapshot exactly")
            newest = survivor[0]  # Force a cold boot from the repaired slot.
        for idx in range(2) if phase == "invalid" else [newest]:
            # Damage the final data sector while leaving the header intact.
            offset = SNAPSHOT - 200
            stream.seek(start + idx * SNAPSHOT + offset)
            stream.write(bytes([copies[idx][offset] ^ 1]))
        if phase == "rollback-damage":
            return 1 - newest, copies[1 - newest]


def migrated_boot():
    from tempfile import TemporaryDirectory
    from build import Disk, ESP, LENGTH
    from migrate import migrate
    from test_build import legacy

    with TemporaryDirectory(dir=OUT) as directory:
        source = Path(directory)/"legacy.vdi"
        target = Path(directory)/"upgraded.vdi"
        fixture = Disk()
        fixture.put(ESP + LENGTH, legacy(8, b"previous") + legacy(9, b"saved from v1"))
        fixture.write(source)
        shared(migrate, source, target)
        try:
            boot(target, "migrated", b"")
        finally:
            vbox("closemedium", "disk", target, check=False)


def run_copy(image, phases, token, runner=exercise, ram_mib=2048):
    disk = OUT/(uuid.uuid4().hex + ".vdi")
    # Boot fixed clones for the control pair and dynamic clones for persistence.
    shared(clone, image, disk, fixed=phases[0] == "control")
    try:
        if phases[0] in ("write", "control"):
            # Unpartitioned space between the programs and the home volume.
            sector = HOME - 1
            marker = token.ljust(512, b"\0")
            if read_sector(disk, sector) != bytes(512):
                raise ValueError("expected an unused test sector")
            write_sector(disk, sector, marker)
        survivor = None
        for phase in phases:
            if phase in ("recover", "rollback-damage", "rollback-mirror", "invalid",
                         "bad-app", "bad-extra", "duplicate-extra"):
                survivor = damage(disk, phase, survivor)
            boot(disk, phase, token, runner, ram_mib=ram_mib)
        if phases[0] in ("write", "control"):
            vbox("closemedium", "disk", disk, check=False)
            if read_sector(disk, sector) != marker:
                raise ValueError("host sector did not survive guest boots")
    finally:
        vbox("closemedium", "disk", disk, check=False)
        disk.unlink(missing_ok=True)


def check_ram_archive(path):
    """Independently encode the guest fixture and verify its on-disk records."""
    from base64 import b64encode
    from struct import pack
    from zlib import crc32
    from rescue import inspect_snapshots
    from vdi import locked, parse

    with locked(path) as stream:
        _, _, files = inspect_snapshots(stream, parse(stream))
    payload = b"A"*80 + b"B"*80 + b"C"*80
    record = b64encode(pack("<I", 16383) + payload.ljust(512, b"\0"))
    header = pack("<IB", 16384, 1)
    expected = b"MS5RAM01" + b64encode(header + pack("<I", crc32(header + record))) + record
    for i, name in enumerate((b"backup", b"backup.01", b"backup.02")):
        if files.get(name) != expected[i*240:(i+1)*240]:
            raise RuntimeError(f"unexpected RAM disk archive bytes in {name!r}")
    print("PASS guest RAM disk archive matches independent encoding")


def compact_boot(image, token):
    from ramdisk import exchange
    from tempfile import TemporaryDirectory
    with TemporaryDirectory(dir=OUT) as folder:
        fixed = Path(folder)/"fixed.vdi"
        compact = Path(folder)/"compact.vdi"
        original = shared(clone, image, fixed, fixed=True)
        scan = inspect_disk(fixed, scan=True)
        review = clone(fixed, compact, fixed=False, review=True)
        if (scan["dynamic_clone_bytes"] != review["file_bytes"]
                or scan["compact_savings_bytes"] != fixed.stat().st_size - review["file_bytes"]):
            raise RuntimeError("standalone scan and clone review disagree")
        if compact.exists() or review["file_bytes"] >= original.info()["file_bytes"]:
            raise RuntimeError("expected a smaller unpublished clone")
        clone(fixed, compact, fixed=False)
        report = compare(fixed, compact)
        if not report["equal"] or report["same_uuid"] or compact.stat().st_size != review["file_bytes"]:
            raise RuntimeError("unexpected compact clone contents, identity or length")
        try:
            for phase in TRANSFER_PHASES:
                boot(compact, phase, token, ram_mib=1024)
        finally:
            vbox("closemedium", "disk", compact, check=False)
        check_ram_archive(compact)
        exported = Path(folder)/"exported.vdi"
        rebuilt = Path(folder)/"rebuilt.vdi"
        exchange(compact, "backup", exported)
        exchange(compact, "imported", rebuilt, source=exported)
        try:
            boot(rebuilt, "vm-exchange", token, ram_mib=1024)
            boot(rebuilt, "vm-removed", token, ram_mib=1024)
        finally:
            vbox("closemedium", "disk", rebuilt, check=False)
        sparse = Path(folder)/"sparse.vdi"
        shared(clone, image, sparse)
        try:
            boot(sparse, "vm-packed", token, ram_mib=1024)
        finally:
            vbox("closemedium", "disk", sparse, check=False)
        data = Path(folder)/"packed.vdi"
        imported = Path(folder)/"roundtrip.vdi"
        exchange(sparse, "packed", data)
        exchange(sparse, "roundtrip", imported, source=data)
        try:
            boot(imported, "vm-packed-reopen", token, ram_mib=1024)
        finally:
            vbox("closemedium", "disk", imported, check=False)
        maximum = Path(folder)/"maximum.vdi"
        shared(clone, image, maximum)
        try:
            boot(maximum, "vm-max", token, ram_mib=1024)
            vbox("closemedium", "disk", maximum, check=False)
            report = exchange(maximum, "limit", Path(folder)/"limit.vdi")
            if report["capacity_mib"] != 262144 or report["nonzero_sectors"] != 11:
                raise RuntimeError("wrong maximum archive export")
            boot(maximum, "vm-max-reopen", token, ram_mib=1024)
            boot(maximum, "vm-compact-reopen", token, ram_mib=1024)
        finally:
            vbox("closemedium", "disk", maximum, check=False)
        if not shared(compare, image, fixed)["equal"]:
            raise RuntimeError("guest edits changed the fixed source")
        print("PASS standalone compact clone review and cold restart")


def extended_boot(token):
    from tempfile import TemporaryDirectory
    from extend import extend
    with TemporaryDirectory(dir=OUT) as directory:
        extended = Path(directory)/"extended.vdi"
        extend(extended, ["echo"])
        for phase in ("extended", "bad-extra", "duplicate-extra"):
            run_copy(extended, (phase,), token)


def copies(*sequences, ram_mib=2048):
    return lambda token: [run_copy(OUT/"ms5linux-x86_64.vdi", phases, token, ram_mib=ram_mib) for phases in sequences]


# No group depends on another, so several can run at the same time.
GROUPS = {
    "console": copies(("control", "local"), ("bad-app",), ("invalid",)),
    "files": copies(("write", "restart", "recover", "repaired", "shutdown", "reboot")),
    "transfer": lambda token: compact_boot(OUT/"ms5linux-x86_64.vdi", token),
    "history": copies(ROLLBACK_PHASES, DISPLAY_PHASES),
    # Part of this memory lies above the 4 GiB border, where the kernel stops.
    "modes": copies(*((phase,) for phase in MODES), ram_mib=4096),
    "upgrade": lambda token: (migrated_boot(), extended_boot(token)),
}


def run(groups=GROUPS):
    token = uuid.uuid4().hex.encode()
    for group in groups:
        GROUPS[group](token)


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("groups", nargs="*", choices=GROUPS, help="run only these groups (default: all)")
    try:
        run(parser.parse_args().groups or GROUPS)
    except subprocess.CalledProcessError as error:
        print(error.stderr)
        raise
