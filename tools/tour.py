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

    def picture(self, name, area=None):
        """The front window with a little of what is around it, or a given area."""
        time.sleep(.6)
        if area is None:
            x, y, w, h = self.twin.front()
            x, y = max(x-14, 0), max(y-14, 0)
            area = x, y, min(w+28, SIZE[0]-x), min(h+28, SIZE[1]-y)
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
    t.picture("desktop", WHOLE)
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
    t.picture("files-menu")
    t.click("Duplicate")
    t.said(b"Copied 1 item to Documents.")
    t.item("hello 2.txt")
    t.key("delete")
    t.said(b"Moved to trash: 1 item.")
    t.click("Trash")
    t.item("hello 2.txt")
    t.forget_toast()
    t.picture("trash")
    t.click("Restore")
    t.said(b"Restored 1 item.")
    t.click("Documents")
    t.item("hello.txt")
    t.forget_toast()
    t.picture("files")
    # 4. Search.
    t.key("ctrl+f")
    t.type("dragon")
    t.picture("search")
    t.key("esc")
    # 5. Find and replace.
    t.item("Getting started.txt", 2)
    t.said(b"edit /home/Documents/Getting started.txt\r\n")
    t.key("ctrl+f")
    t.type("trash")
    t.key("ctrl+h")
    t.picture("notepad")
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
    t.picture("terminal")
    # 7. Programs of other systems. The copy on this computer cannot run them.
    for name in ("hello-linux", "hello-windows.exe", "hello-macos"):
        t.type(f"Programs/{name}\n")
        t.until(b"What is your name? ")
        t.type("Ada\n")
        t.until(b"You are in guests.txt now.\r\n")
        time.sleep(.3)
    t.type("cat guests.txt\n")
    t.until(b"says macOS.\r\n")
    t.type("Programs/hello-linux one two | grep one\n")
    t.until(b"Arguments: [one] [two]\r\n")
    time.sleep(.3)
    t.picture("programs")
    # Programs color their text, draw frames and send the cursor somewhere.
    t.type("clear\n")
    t.until(b"ms5> ")
    t.type("Programs/hello-linux colors\n")
    t.until(b"the cursor")
    # The pointer leaves the card before the picture.
    x, y, w, h = t.twin.front()
    t.pointer(x + w//2, y + h - 60, 0)
    time.sleep(.3)
    t.picture("colors")
    # Lines that scrolled away come back with the wheel. A bar shows where.
    t.type("help\n")
    t.until(b"probe-restart halt shutdown\r\n")
    t.pointer(x + w//2, y + h//2, 0, -4)
    time.sleep(.5)
    t.picture("scrollback")
    t.pointer(x + w//2, y + h//2, 0, 4)
    # Ctrl+Z pauses a program. It goes on behind the prompt, and the shell
    # tells when it is done.
    t.type("clear\n")
    t.until(b"ms5> ")
    t.type("Programs/hello-linux count\n")
    t.until(b"1 billion\r\n")
    t.key("ctrl+z")
    t.until(b"ms5> ")
    t.type("jobs\n")
    t.until(b"ms5> ")
    t.type("bg\n")
    t.until(b"Counted to eight billion.\r\n", 150)
    t.type("\n")
    t.until(b"done: Programs/hello-linux count\r\n")
    time.sleep(.3)
    t.picture("jobs")
    # 8. The calculator.
    t.key("ctrl+esc")
    t.picture("menu", (0, 230, 620, 570))
    t.type("calc\n")
    t.said(b"open Calculator\r\n")
    t.type("0.1+0.2=")
    t.picture("calculator")
    t.click("Programmer")
    t.type("255=")
    t.picture("programmer")
    t.click("Standard")
    # 9. Settings.
    t.key("super+i")
    t.said(b"open Settings\r\n")
    t.picture("settings")
    t.click("150%")
    t.click("High contrast")
    t.picture("contrast", WHOLE)
    t.click("High contrast")
    t.click("100%")
    t.click("Storage")
    t.click("Check every file")
    t.said(b"checked storage\r\n")
    t.picture("storage")
    for page in ("Pointer", "Keyboard", "About"):
        t.click(page)
        t.picture(page.lower())


def backgrounds(t):
    """The rest of step 9."""
    t.key("super+d")
    t.forget_toast()
    t.picture("tsukiyo", WHOLE)
    for name in ("akane", "mikazuki", "", "dragon", "circle", "phases"):
        t.click((420, 660), buttons=2)
        t.click("Next background")
        if name:
            t.forget_toast()
            t.pointer(420, 660)
            t.picture(name, WHOLE)
    t.key("super+d")


def more(t):
    """Windows that the short guide only mentions."""
    # A program shows what it was made for. Then a name that is taken.
    t.key("super+e")
    t.click("Home")
    t.item("Programs", 2)
    t.item("hello-linux")
    t.picture("program")
    t.click("Documents")
    t.item("hello.txt")
    t.key("ctrl+c")
    t.item("Trip", 2)
    t.key("ctrl+v")
    t.said(b"Copied 1 item to Trip.")
    t.key("ctrl+v")
    t.forget_toast()
    t.picture("clash")
    t.key("esc", "alt+f4", "super+n", "ctrl+o")
    t.picture("open")
    t.key("esc", "alt+f4", "super")
    t.type("se")
    t.picture("menu-search", (0, 230, 620, 570))
    t.key("esc", "super")
    t.click("Shut down")
    t.picture("power", (340, 240, 600, 320))
    t.key("esc")
    t.shell("write /lab MS5VM001 4 8192 dynamic 65536", b"~ ms5> ")
    t.twin.ask("store lab MS5VM001 4 8192 dynamic 65536")
    t.key("super")
    t.type("virtual\n")
    t.said(b"open Virtual Machines\r\n")
    t.picture("machines")
    # Task Manager lists what runs and ends it. The copy on this computer runs
    # no programs, so it is told about this one.
    t.key("alt+f4", "super")
    t.type("terminal\n")
    time.sleep(1)
    # One program is paused with Ctrl+Z. The other one says nothing and
    # works until someone ends it.
    t.type("Programs/hello-macos loop\n")
    time.sleep(1.5)
    t.key("ctrl+z")
    t.until(b"ms5> ")
    t.type("Programs/hello-linux loop\n")
    time.sleep(2)
    t.twin.ask("task 101 1 2 hello-macos")
    t.twin.ask("task 102 1 1 hello-linux")
    t.key("super")
    t.type("task\n")
    t.said(b"open Task Manager\r\n")
    time.sleep(6)
    t.click("hello-linux")
    # The pointer leaves the name before the picture.
    x, y, w, h = t.twin.front()
    t.pointer(x + w//4, y + h - 40, 0)
    t.picture("monitor")
    t.click("End task")
    t.until(b"ms5> ")
    # The paused one ends the same way, and the shell tells before a prompt.
    t.click("hello-macos")
    t.click("End task")
    time.sleep(1)
    t.shell("jobs", b"ended: Programs/hello-macos loop\r\n")
    t.until(b"ms5> ")
    time.sleep(1)
    t.key("super+e", "super+left", "super+n", "super+right")
    t.picture("snapped", WHOLE)
    t.hold("alt", True)
    t.key("tab", "tab")
    t.picture("switcher", WHOLE)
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
    t.picture("console", WHOLE)
    t.raw("desktop\n")
    t.said(b"ready\r\n")
    t.picture("recover")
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
