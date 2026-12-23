"""Compare the desktop in VirtualBox with the same program on the build host.

Both get the same keys, pointer positions and changes to files. Outside the
clock, dates, free space and other text that belongs to one machine, every
captured frame must match pixel for pixel."""
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from hashlib import sha256
import json
from pathlib import Path
import re
from struct import unpack, unpack_from
import subprocess
from tempfile import TemporaryDirectory
import time
from uuid import uuid4
from zlib import decompress

from desktop_host import Desk, build_host, key, stroke
import home
from smoke import OUT, boot, shared, vbox, wait_poweroff
from vdi import clone, locked, parse

# Dates of files, and space that depends on the memory or disk of a machine.
VARIES = re.compile(r"^\d{4}-\d\d-\d\d  \d\d:\d\d$| free of | used$")

# VBoxManage has no pointer command, so use the COM interface it wraps.
POINTER = r"""
$ErrorActionPreference = 'Stop'
$box = New-Object -ComObject VirtualBox.VirtualBox
$session = New-Object -ComObject VirtualBox.Session
$box.FindMachine($args[0]).LockMachine($session, 1)
$mouse = $session.Console.Mouse
[Console]::Out.WriteLine("absolute=$($mouse.AbsoluteSupported) arrow=$($mouse.PointerShape.Visible)")
while ($null -ne ($line = [Console]::In.ReadLine())) {
  $v = $line.Split(' ') | ForEach-Object { [int]$_ }
  if ($v[4]) { $mouse.PutMouseEvent($v[0], $v[1], $v[2], 0, $v[3]) }
  else { $mouse.PutMouseEventAbsolute($v[0], $v[1], $v[2], 0, $v[3]) }
  [Console]::Out.WriteLine('ok')
}
try { $session.UnlockMachine() } catch {}  # already powered off
"""


def read_png(path):
    """Decode the 8-bit RGB files that VBoxManage writes."""
    data = Path(path).read_bytes()
    at, packed = 8, []
    while at < len(data):
        length, kind = unpack_from(">I4s", data, at)
        body = data[at+8:at+8+length]
        if kind == b"IHDR":
            width, height, *form = unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            packed.append(body)
        at += length + 12
    if data[:8] != b"\x89PNG\r\n\x1a\n" or form != [8, 2, 0, 0, 0]:
        raise ValueError("unexpected screenshot format")
    raw, stride = decompress(b"".join(packed)), width*3
    rows, last = [], bytes(stride)
    for y in range(height):
        start = y*(stride+1)
        kind, line = raw[start], bytearray(raw[start+1:start+1+stride])
        if kind == 2:
            line = bytearray((a+b) & 255 for a, b in zip(line, last))
        elif kind:
            for i in range(stride):
                left, up, corner = (line[i-3], last[i], last[i-3]) if i > 2 else (0, last[i], 0)
                if kind == 1:
                    guess = left
                elif kind == 3:
                    guess = (left+up) >> 1
                else:
                    near = left + up - corner
                    a, b, c = abs(near-left), abs(near-up), abs(near-corner)
                    guess = left if a <= b and a <= c else up if b <= c else corner
                line[i] = (line[i]+guess) & 255
        rows.append(bytes(line))
        last = rows[-1]
    return width, height, rows


def compare(name, masks):
    """Return a message when the guest frame differs outside the masks."""
    width, height, guest = read_png(OUT/f"{name}.png")
    expected = OUT/f"{name}.ppm"
    header, pixels = f"P6\n{width} {height}\n255\n".encode(), expected.read_bytes()
    if not pixels.startswith(header):
        return f"{name}: unexpected display size {width}x{height}"
    host = [pixels[len(header)+y*width*3:len(header)+(y+1)*width*3] for y in range(height)]
    wrong = []
    for y in range(height):
        a, b = guest[y], host[y]
        if a != b:
            hidden = [(x, x+w) for x, top, w, h in masks if top <= y < top+h]
            wrong += [(x, y) for x in range(width) if a[x*3:x*3+3] != b[x*3:x*3+3]
                      and not any(left <= x < right for left, right in hidden)]
    if wrong:
        return f"{name}: {len(wrong)} pixels differ, first {wrong[0]}, last {wrong[-1]}"
    expected.unlink()  # the matching screenshot is the evidence
    return None


class Both:
    """Send the same input to a machine and to its twin on the host."""

    def __init__(self, conn, log, phase, vm, twin):
        self.conn, self.log, self.phase, self.vm, self.twin = conn, log, phase, vm, twin
        self.unread, self.frames, self.mouse = b"", [], None

    def until(self, marker, seconds=40):
        """Read COM1 up to a marker and return everything before it."""
        deadline = time.monotonic() + seconds
        while marker not in self.unread:
            self.conn.settimeout(max(.05, deadline - time.monotonic()))
            chunk = self.conn.recv(65536)
            if not chunk:
                raise RuntimeError(f"COM1 closed before {marker!r}")
            self.log.write(chunk)
            self.log.flush()
            self.unread += chunk
            if b"FAIL " in self.unread:
                raise RuntimeError(repr(self.unread[-800:]))
        before, self.unread = self.unread.split(marker, 1)
        return before

    def shell(self, line, expected=b"ms5> "):
        """Run a command over COM1 while the desktop keeps the screen."""
        self.conn.sendall(line.encode() + b"\r")
        self.until(line.encode() + b"\r\n")
        return self.until(expected)

    def scan(self, codes):
        for i in range(0, len(codes), 40):
            vbox("controlvm", self.vm, "keyboardputscancode", *codes[i:i+40])

    @staticmethod
    def codes(scan, extended, down):
        return ["e0"]*extended + [f"{scan if down else scan | 0x80:02x}"]

    def key(self, *chords):
        self.twin.key(*chords)
        codes = []
        for chord in chords:
            keys = [key(name)[:2] for name in (chord.split("+") if len(chord) > 1 else [chord])]
            for down, order in ((True, keys), (False, reversed(keys))):
                for scan, extended in order:
                    codes += self.codes(scan, extended, down)
        self.scan(codes)

    def hold(self, name, down):
        self.twin.press(name, down=down)
        self.scan(self.codes(*key(name)[:2], down))

    def type(self, text):
        self.twin.type(text)
        codes = []
        for char in text:
            scan, shift = stroke(char)
            codes += ["2a"]*shift + self.codes(scan, 0, True) + self.codes(scan, 0, False) + ["aa"]*shift
        self.scan(codes)

    def mouse_event(self, x, y, wheel=0, buttons=0, relative=False):
        if self.mouse is None:
            script = OUT/f"{self.phase}-pointer.ps1"
            script.write_text(POINTER, encoding="ascii")
            self.mouse = subprocess.Popen(
                ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, self.vm],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
            state = self.mouse.stdout.readline().strip()
            if state != "absolute=1 arrow=0":
                raise RuntimeError(f"unexpected host pointer state: {state}")
        self.mouse.stdin.write(f"{x} {y} {wheel} {buttons} {int(relative)}\n")
        self.mouse.stdin.flush()
        if self.mouse.stdout.readline().strip() != "ok":
            raise RuntimeError("pointer event refused")
        time.sleep(.03)  # one packet per event, as a hand would move

    def pointer(self, x, y, buttons=0, wheel=0):
        self.twin.pointer(x, y, buttons, wheel)
        self.mouse_event(x+1, y+1, wheel, buttons)  # VirtualBox counts pixels from one

    def nudge(self, dx, dy):
        self.twin.nudge(dx, dy)
        self.mouse_event(dx, dy, relative=True)

    def click(self, target, buttons=1, times=1):
        x, y = self.twin.spot(target)
        self.twin.wait(40)
        time.sleep(.5)  # longer than a double click
        self.pointer(x, y)
        for _ in range(times):
            self.pointer(x, y, buttons)
            self.pointer(x, y)

    def item(self, name, times=1, buttons=1):
        """Click an item in the list of the Files window."""
        self.click(self.twin.place(name), buttons, times)

    def drag(self, target, end):
        x, y = self.twin.spot(target)
        self.twin.wait(40)
        time.sleep(.5)
        self.pointer(x, y)
        for i in range(5):
            self.pointer(x+(end[0]-x)*i//4, y+(end[1]-y)*i//4, 1)
        self.pointer(*end)

    def frame(self, step, *masks, scale=1):
        """Capture both displays now and compare them after the run."""
        name = f"{self.phase}-{step}"
        time.sleep(.35)
        vbox("controlvm", self.vm, "screenshotpng", OUT/f"{name}.png")
        self.twin.shot(OUT/f"{name}.ppm")
        width, height = self.twin.size
        clock = (int(width - 152*scale), int(height - 46*scale), int(152*scale), int(46*scale))
        # A meter sits right above the text about used space.
        varying = [(t.x - t.w//2 - 2, t.y - t.h//2 - (22 if t.text.endswith(" used") else 2), t.w + 4, t.h + 24)
                   for t in self.twin.labels() if VARIES.search(t.text)]
        self.frames.append((name, [clock, *varying, *masks]))

    def forget_toast(self):
        time.sleep(5.4)
        self.twin.wait(400)

    def close(self):
        if self.mouse is not None:
            self.mouse.stdin.close()
            self.mouse.wait(20)
            (OUT/f"{self.phase}-pointer.ps1").unlink()
        self.twin.close()


FRAMES = []
IMAGES = ("ms5linux-x86_64.iso", "ms5linux-x86_64.vdi")


def session(script, *, live=True):
    """Adapt a script over both displays to the shared machine runner."""
    def run(conn, log, phase, token, vm):
        both = Both(conn, log, phase, vm, Desk(*DISPLAYS[phase], live=live))
        try:
            script(both)
        finally:
            both.close()
            FRAMES.extend(both.frames)
    return run


DISPLAYS = {
    "desktop-main": (1280, 800), "desktop-compact": (800, 600), "desktop-large": (1920, 1080),
    "desktop-save": (1024, 768), "desktop-start": (1024, 768),
}


LIST = "Milk\nEggs & \"tea\""


def organize(b):
    """Folders, drag and drop, the context menu, search and the trash."""
    b.key("super+e")
    b.until(b"MS5 desktop: open Files\r\n")
    # The shell adds a folder. The open window must follow.
    b.shell('mkdir "Trip 2026"', b"~ ms5> ")
    b.twin.tree("folder", "/home/Trip 2026")
    b.shell('cp Documents/list.txt "Trip 2026/packing list.txt"', b"~ ms5> ")
    b.twin.tree("write", "/home/Trip 2026/packing list.txt", LIST)
    time.sleep(.6)
    b.item("Trip 2026", 2)
    b.key("ctrl+shift+n", "ctrl+a")
    b.type("Photos\n")
    b.until(b"MS5 desktop: created Photos\r\n")
    b.drag(b.twin.place("packing list.txt"), b.twin.spot(b.twin.place("Photos")))
    b.until(b"MS5 desktop: Moved 1 item to Photos. Ctrl+Z undoes it.\r\n")
    b.shell('ls "Trip 2026/Photos"', b"packing list.txt\r\n~ ms5> ")
    b.key("ctrl+z")
    b.until(b"MS5 desktop: Undone for 1 item.\r\n")
    b.forget_toast()
    b.item("packing list.txt")
    b.frame("folders")
    b.item("packing list.txt", buttons=2)
    b.frame("context")
    b.key("esc", "f2")
    b.type("essentials\n")  # the suffix stays
    b.until(b"MS5 desktop: renamed to essentials.txt\r\n")
    b.key("ctrl+c", "ctrl+v")
    b.until(b"MS5 desktop: Copied 1 item to Trip 2026.")
    b.key("delete")
    b.until(b"MS5 desktop: Moved to trash: 1 item.")
    b.key("ctrl+f")
    b.type("TEA")
    b.forget_toast()
    b.frame("search")
    b.key("esc", "ctrl+f")
    b.click("Trash")
    b.item("essentials 2.txt")
    b.frame("trash")
    b.click("Restore")
    b.until(b"MS5 desktop: Restored 1 item.")
    b.shell('ls "Trip 2026"', b"Photos/\r\nessentials 2.txt\r\nessentials.txt\r\n~ ms5> ")
    b.shell('open "Documents/Getting started.txt"', b"MS5 desktop: edit /home/Documents/Getting started.txt\r\n")
    b.twin.ask("open /home/Documents/Getting started.txt")
    b.key("ctrl+f")
    b.type("trash")
    b.key("ctrl+h")  # the second row must not cover the match
    b.forget_toast()
    b.frame("find")
    b.key("esc", "alt+f4")


def workflow(b):
    """Write, organize, calculate, plan, adjust, crash, recover and shut down."""
    boot_log = b.until(b"MS5 desktop: ready\r\n")
    for line in (b"MS5 home=ram ms5fs-v3", b"MS5 pointer=ps2", b"MS5 desktop=ring3 buffer=private", b"QUICK MENU"):
        if line not in boot_log:
            raise RuntimeError(f"missing at startup: {line!r}")
    b.frame("start")
    b.click("New note")
    b.type(LIST)
    b.key("ctrl+s")
    b.frame("save-as")
    b.type("list\n")
    b.until(b"MS5 desktop: saved /home/Documents/list.txt\r\n")
    b.frame("saved")
    b.shell("cat Documents/list.txt", b'Milk\r\nEggs & "tea"\r\n~ ms5> ')
    organize(b)
    # A program for Linux starts from its icon and talks through the window.
    b.key("super+e")
    b.click("Home")
    b.item("Programs", 2)
    b.item("hello-linux", 2)
    b.until(b"MS5 desktop: open Terminal\r\n")
    b.until(b"What is your name? ")
    b.type("Ada\n")
    b.until(b"Welcome, Ada!\r\nYou are in guests.txt now.\r\n~ ms5> ")
    b.twin.tree("write", "/home/guests.txt", "Ada was here, says Linux.\n")
    b.key("alt+f4")
    b.shell("rm guests.txt", b"saved in RAM only\r\n~ ms5> ")
    b.twin.tree("remove", "/home/guests.txt")
    b.shell("write /lab MS5VM001 4 8192 dynamic 65536", b"saved in RAM only\r\n~ ms5> ")
    b.twin.ask("store lab MS5VM001 4 8192 dynamic 65536")
    b.click("System")
    b.item("lab")
    b.frame("files")
    b.drag("Files", (900, 420))
    b.frame("moved")
    b.key("super")
    b.type("virtual\n")
    b.until(b"MS5 desktop: open Virtual Machines\r\n")
    notice = b.twin.find("Hardware virtualization")
    b.frame("machines", (notice.x-notice.w//2-50, notice.y-20, notice.w+60, 90))  # CPU of this host
    b.key("alt+f4", "super")
    b.type("calc\n")
    b.type("12.5*3=")
    b.frame("calculator")
    b.hold("alt", True)
    b.key("tab", "tab")
    b.frame("switcher")
    b.hold("alt", False)
    b.key("super+i")
    b.click("150%")
    b.click("Akane")
    b.frame("settings", scale=1.5)
    b.click("High contrast")
    b.frame("contrast", scale=1.5)
    b.click("100%")
    b.click("High contrast")
    b.click("Mikazuki")
    b.click("Save settings")
    b.until(b"MS5 desktop: MS5DESKTOP1 wallpaper=6 scale=100 contrast=0 ")
    b.shell("cat /desktop.cfg", b"seconds=0 icons=1 start=0\r\n~ ms5> ")
    b.click("Storage")
    b.click("Check every file")
    b.until(b"MS5 desktop: checked storage\r\n")
    saves = b.twin.find("Saved changes")  # a real pause writes one more draft
    b.frame("storage", (saves.x + saves.w//2, saves.y - 12, 120, 24))

    # Unsaved text reaches the draft a few seconds after the last key.
    b.key("super+n")
    b.type("Not saved yet")
    b.twin.wait(1)
    b.forget_toast()
    time.sleep(2)
    b.shell("ls .drafts", b"notepad\r\n~ ms5> ")
    # A window forwards real keys to the shell, which then breaks the desktop.
    b.key("super+t")
    b.until(b"MS5 desktop: open Terminal\r\n")
    b.type("probe-desktop\n")
    b.until(b"probe-desktop\r\n")
    b.until(b"MS5 desktop stopped fault=14. Type desktop to restart it.\r\n~ ms5> ")
    vbox("controlvm", b.vm, "screenshotpng", OUT/"desktop-fallback.png")
    b.shell("check", b"every checksum matches\r\n~ ms5> ")  # fills the cache of the home volume
    free = b.shell("mem")
    for _ in range(3):  # starting and closing must return every frame
        b.shell("desktop", b"MS5 desktop: ready\r\n")
        b.shell("console", b"MS5 desktop closed. Type desktop or press F7 to reopen it.\r\n~ ms5> ")
    if b.shell("mem") != free:
        raise RuntimeError("the desktop kept memory after closing")
    b.shell("desktop", b"MS5 desktop: ready\r\n")
    b.twin.ask("restart")
    b.frame("draft")
    b.click("Recover")
    b.key("ctrl+s")
    b.type("thought\n")
    b.until(b"MS5 desktop: saved /home/Documents/thought.txt\r\n")
    b.shell("cat Documents/thought.txt", b"Not saved yet\r\n~ ms5> ")
    b.key("super+e")
    b.frame("again")
    b.key("super")
    b.click("Shut down")
    b.key("enter")
    b.until(b"MS5 shutdown discarding RAM files\r\n")
    wait_poweroff(b.vm)


def gallery(b):
    """Other display sizes, with the menu open over a maximized window."""
    b.until(b"MS5 desktop: ready\r\n")
    b.frame("start")
    b.key("super+e", "super+up", "super")
    b.type("note")
    b.frame("menu")
    # A captured mouse sends relative motion, then the host pointer returns.
    b.key("esc")
    b.nudge(-37, 21)
    b.frame("relative")
    b.key("super+i")
    b.click("125%")
    x, y = b.twin.spot("Interface size")
    b.pointer(x, y)
    b.pointer(x, y, wheel=2)
    b.frame("wheel", scale=1.25)


def save(b):
    b.until(b"~ ms5> ")
    b.shell("desktop", b"MS5 desktop: ready\r\n")
    b.key("super+n")
    b.type("Written in a window")
    b.key("ctrl+s")
    b.type("disk\n")
    b.until(b"MS5 desktop: saved /home/Documents/disk.txt\r\n")
    b.frame("saved")
    b.shell("mkdir Backup", b"flushed\r\n~ ms5> ")
    b.shell("cp Documents Backup", b"flushed\r\n~ ms5> ")
    b.shell("rm Documents/disk.txt", b"flushed\r\n~ ms5> ")
    b.shell("trash Backup/Documents/Getting*", b"flushed\r\n~ ms5> ")
    b.key("super+i")
    b.click("Start with the desktop")
    b.click("Save settings")
    b.until(b" start=1\r\n")
    b.key("super")
    b.click("Shut down")
    b.key("enter")
    b.until(b"MS5 shutdown flushed\r\n")
    wait_poweroff(b.vm)


def restart(b):
    """Nothing is typed before the saved setting opens the desktop."""
    b.until(b"MS5 desktop: ready\r\n")
    b.shell("cat Backup/Documents/disk.txt", b"Written in a window\r\n~ ms5> ")
    b.shell("tree Backup", b"/home/Backup\r\n  Documents/\r\n    Shell commands.txt\r\n    disk.txt\r\n~ ms5> ")
    b.shell("cat Documents/disk.txt", b"error: absent\r\n~ ms5> ")
    b.shell("check", b"every checksum matches\r\n~ ms5> ")


def installed_files(disk):
    """Read the powered-off disk with the independent host tool."""
    with locked(disk) as stream:
        volume = home.open_disk(stream, parse(stream))
        texts = {path: volume.data(node) for path, node in volume.items.items() if node["kind"] == 1}
    kept = [node["note"] for path, node in volume.items.items() if path.startswith(".trash/")]
    if (texts["Backup/Documents/disk.txt"] != b"Written in a window" or "Documents/disk.txt" in texts
            or kept != [b"Backup/Documents/Getting started.txt"]):
        raise RuntimeError("the host reads other files from the installed disk")


def run():
    build_host()
    with TemporaryDirectory(dir=OUT) as folder:
        optical = Path(folder)/"live.iso"
        optical.write_bytes((OUT/IMAGES[0]).read_bytes())
        disk = Path(folder)/"disk.vdi"
        shared(clone, OUT/IMAGES[1], disk, fixed=False)

        def start(phase, script, **media):
            live = "optical" in media
            boot(media.pop("disk", None), phase, uuid4().hex.encode(), session(script, live=live),
                 ram_mib=1024, display=DISPLAYS[phase], **media)

        def installed():
            start("desktop-save", save, disk=disk)
            start("desktop-start", restart, disk=disk)
            vbox("closemedium", "disk", disk, check=False)
            installed_files(disk)
        try:
            # Two machines of 1 GiB at a time.
            with ThreadPoolExecutor(2) as pool:
                jobs = [pool.submit(start, "desktop-main", workflow, optical=optical), pool.submit(installed)]
                jobs += [pool.submit(start, phase, gallery, optical=optical)
                         for phase in ("desktop-compact", "desktop-large")]
                problems = [f"{type(e).__name__}: {e}" for e in (job.exception() for job in jobs) if e]
        finally:
            vbox("closemedium", "dvd", optical, check=False)
            vbox("closemedium", "disk", disk, check=False)
    with ProcessPoolExecutor(4) as pool:
        problems += [p for p in pool.map(compare, *zip(*FRAMES)) if p]
    if problems:
        raise RuntimeError("; ".join(problems))
    media = {name: sha256((OUT/name).read_bytes()).hexdigest() for name in IMAGES}
    (OUT/"desktop.json").write_text(json.dumps(
        {"media": media, "frames": sorted(name for name, _ in FRAMES)}, indent=2), encoding="ascii")
    print(f"PASS {len(FRAMES)} desktop frames match the host rendering", flush=True)


if __name__ == "__main__":
    run()
