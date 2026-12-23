"""Follow PLAYTEST.txt word for word in VirtualBox and take the pictures of the manual.

Every step waits for the message that the desktop sends for it, so a guide that
no longer matches the system fails here. The pictures are real screenshots."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
import time
from struct import pack
from zlib import compress, crc32

from desktop_host import Desk, build_host, stroke
from desktop_smoke import Both, read_png
from smoke import OUT, boot, vbox, wait_poweroff

SIZE = (1280, 800)
WHOLE = (0, 0, *SIZE)
GUEST = OUT/"ms5linux-x86_64.iso"
NOTE = "Buy milk\nCall the dragon\nWater plants"


def write_png(path, width, rows):
    """An RGB picture. Each row uses the filter that leaves the smallest numbers."""
    packed, last = bytearray(), bytes(width*3)
    for row in rows:
        left = bytes(3) + row[:-3]
        choices = (row, bytes(a-b & 255 for a, b in zip(row, left)), bytes(a-b & 255 for a, b in zip(row, last)),
                   bytes(a-(b+c >> 1) & 255 for a, b, c in zip(row, left, last)))
        kind = min(range(4), key=lambda i: sum(v if v < 128 else 256-v for v in choices[i]))
        packed += bytes([kind]) + choices[kind]
        last = row

    def chunk(name, data):
        return pack(">I", len(data)) + name + data + pack(">I", crc32(name + data))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", pack(">IIBBBBB", width, len(rows), 8, 2, 0, 0, 0))
                     + chunk(b"IDAT", compress(bytes(packed), 9)) + chunk(b"IEND", b""))


class Tour(Both):
    pictures = None

    def picture(self, name, area=WHOLE):
        time.sleep(.6)
        shot = OUT/"tour.png"
        vbox("controlvm", self.vm, "screenshotpng", shot)
        if self.pictures:
            x, y, w, h = area
            rows = [bytes(row[x*3:(x+w)*3]) for row in read_png(shot)[2][y:y+h]]
            write_png(self.pictures/f"{name}.png", w, rows)
        shot.unlink()
        print("picture", name, flush=True)

    def said(self, text):
        self.until(b"MS5 desktop: " + text)

    def at(self, x, y):
        for buttons in (0, 1, 0):
            self.pointer(x, y, buttons)

    def raw(self, text):
        """Keys for the text console only. The copy on this computer has none."""
        self.scan(sum((self.codes(stroke(c)[0], 0, down) for c in text for down in (True, False)), []))


def guide(t):
    t.said(b"ready\r\n")
    time.sleep(1)
    t.picture("desktop")
    # 1. A first note.
    t.click("New note")
    t.type(NOTE)
    t.key("ctrl+s")
    t.type("hello\n")
    t.said(b"saved /home/Documents/hello.txt\r\n")
    # 2. Folders. Files is the first icon on the taskbar.
    t.at(87, 777)
    t.said(b"open Files\r\n")
    t.item("Documents", 2)
    t.key("ctrl+shift+n")
    t.type("Trip\n")
    t.said(b"created Trip\r\n")
    t.drag(t.twin.place("hello.txt"), t.twin.spot(t.twin.place("Trip")))
    t.said(b"Moved 1 item to Trip. Ctrl+Z undoes it.\r\n")
    t.key("ctrl+z")
    t.said(b"Undone for 1 item.\r\n")
    # 3. Copy, delete and restore.
    t.forget_toast()
    t.item("hello.txt", buttons=2)
    t.picture("files-menu", (210, 100, 940, 620))
    t.click("Duplicate")
    t.said(b"Copied 1 item to Documents.")
    t.item("hello 2.txt")
    t.key("delete")
    t.said(b"Moved to trash: 1 item.")
    t.click("Trash")
    t.item("hello 2.txt")
    t.forget_toast()
    t.picture("trash", (210, 100, 940, 620))
    t.click("Restore")
    t.said(b"Restored 1 item.")
    t.click("Documents")
    t.item("hello.txt")
    t.forget_toast()
    t.picture("files", (210, 100, 940, 620))
    # 4. Search.
    t.key("ctrl+f")
    t.type("dragon")
    t.picture("search", (210, 100, 940, 620))
    t.key("esc")
    # 5. Find and replace.
    t.item("Getting started.txt", 2)
    t.said(b"edit /home/Documents/Getting started.txt\r\n")
    t.key("ctrl+f")
    t.type("trash")
    t.key("ctrl+h")
    t.picture("notepad", (290, 105, 720, 550))
    t.key("esc", "alt+f4")
    # 6. The shell.
    t.key("super+t")
    t.said(b"open Terminal\r\n")
    for line in ("ls -l Documents", "cat Documents/hello.txt | sort > sorted.txt", "open sorted.txt", "tree"):
        if line == "tree":
            t.key("super+t")
            time.sleep(.4)
        t.type(line + "\n")
        t.until(line.encode() + b"\r\n")
        if line.startswith("open"):
            t.said(b"edit /home/sorted.txt\r\n")
            # The copy on this computer has no shell. Its windows must match.
            t.twin.tree("write", "/home/sorted.txt", NOTE + "\n")
            t.twin.ask("open /home/sorted.txt")
        time.sleep(.5)
    t.picture("terminal", (250, 60, 800, 640))
    # 7. The calculator.
    t.key("ctrl+esc")
    t.picture("menu", (0, 230, 620, 570))
    t.type("calc\n")
    t.said(b"open Calculator\r\n")
    t.type("0.1+0.2=")
    t.picture("calculator", (520, 170, 420, 570))
    # 8. Settings.
    t.key("super+i")
    t.said(b"open Settings\r\n")
    t.picture("settings", (240, 75, 760, 555))
    t.click("150%")
    t.click("High contrast")
    t.picture("contrast")
    t.click("High contrast")
    t.click("100%")
    t.click("Storage")
    t.click("Check every file")
    t.said(b"checked storage\r\n")
    t.picture("storage", (240, 75, 760, 555))


def backgrounds(t):
    """The rest of step 8."""
    t.key("super+d")
    t.forget_toast()
    t.picture("hotaru")
    for name in ("akari", "tsubaki"):
        t.click((620, 560), buttons=2)
        t.click("Next background")
        t.forget_toast()
        t.pointer(620, 560)
        t.picture(name)
    t.key("super+d")


def more(t):
    """Windows that the short guide only mentions."""
    t.shell("write /lab MS5VM001 4 8192 dynamic 65536", b"~ ms5> ")
    t.twin.ask("store lab MS5VM001 4 8192 dynamic 65536")
    t.key("super")
    t.type("virtual\n")
    t.said(b"open Virtual Machines\r\n")
    t.picture("machines", (200, 85, 880, 560))
    t.key("alt+f4", "super")
    t.type("monitor\n")
    t.said(b"open System Monitor\r\n")
    time.sleep(6)
    t.picture("monitor", (290, 100, 700, 560))
    t.key("super+e", "super+left", "super+n", "super+right")
    t.picture("snapped")
    t.hold("alt", True)
    t.key("tab", "tab")
    t.picture("switcher")
    t.hold("alt", False)


def crash(t):
    # 9. Break the desktop and get the text back.
    t.key("super+n", "ctrl+n")
    t.type("Not saved, only typed")
    time.sleep(8)
    t.key("super+t")
    time.sleep(.5)
    t.type("probe-desktop\n")
    t.until(b"MS5 desktop stopped fault=14. Type desktop to restart it.\r\n~ ms5> ")
    t.raw("menu\n")
    t.until(b"~ ms5> ")
    t.picture("console")
    t.raw("desktop\n")
    t.said(b"ready\r\n")
    t.picture("recover", (290, 105, 720, 550))
    t.raw("\n")
    t.said(b"recovered draft\r\n")
    # 11. Shut down. The copy on this computer starts like a fresh session.
    t.twin.ask("restart")
    t.key("ctrl+esc")
    t.click("Shut down")
    t.key("enter")
    wait_poweroff(t.vm)


def run(guest=GUEST, pictures=None):
    build_host()
    if pictures:
        pictures.mkdir(parents=True, exist_ok=True)

    def session(conn, log, phase, token, vm):
        tour = Tour(conn, log, phase, vm, Desk(*SIZE))
        tour.pictures = pictures
        try:
            guide(tour)
            backgrounds(tour)
            more(tour)
            crash(tour)
        finally:
            tour.close()
    with TemporaryDirectory(dir=OUT) as folder:
        medium = Path(folder)/"tour.iso"
        medium.write_bytes(guest.read_bytes())
        try:
            boot(None, "tour", b"", session, optical=medium, display=SIZE)
        finally:
            vbox("closemedium", "dvd", medium, check=False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("iso", nargs="?", type=Path, default=GUEST, help="live ISO (default: the one just built)")
    parser.add_argument("--pictures", type=Path, metavar="FOLDER", help="also write the pictures of the manual here")
    options = parser.parse_args()
    run(options.iso, options.pictures)
