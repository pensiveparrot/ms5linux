"""Drive the desktop on the build host with real scan codes and pointer events."""
from collections import namedtuple
import re
import subprocess
from pathlib import Path
from build import ROOT, home_image, toolchain

HOST = ROOT/"build/desktop-host.exe"
Label = namedtuple("Label", "x y w h text")

# Scan code, extended prefix and the code the console shell expects.
NAMED = {
    "esc": (0x01, 0, 27), "backspace": (0x0e, 0, 8), "tab": (0x0f, 0, 9), "enter": (0x1c, 0, 13),
    "ctrl": (0x1d, 0, 0), "shift": (0x2a, 0, 0), "alt": (0x38, 0, 0), "space": (0x39, 0, 32),
    "f2": (0x3c, 0, 0), "f3": (0x3d, 0, 0), "f4": (0x3e, 0, 0), "f5": (0x3f, 0, 7), "f6": (0x40, 0, 12),
    # Keys that are no letters travel as 0x300 plus their number in boot/term.rs.
    "home": (0x47, 1, 0x305), "up": (0x48, 1, 0x301), "pageup": (0x49, 1, 0x309), "left": (0x4b, 1, 0x304),
    "right": (0x4d, 1, 0x303), "end": (0x4f, 1, 0x306), "down": (0x50, 1, 0x302), "pagedown": (0x51, 1, 0x30a),
    "insert": (0x52, 1, 0x307), "delete": (0x53, 1, 0x308), "super": (0x5b, 1, 0), "menu": (0x5d, 1, 0),
}
PLAIN = "\0\x001234567890-=\0\0qwertyuiop[]\0\0asdfghjkl;'`\0\\zxcvbnm,./"
UPPER = "\0\0!@#$%^&*()_+\0\0QWERTYUIOP{}\0\0ASDFGHJKL:\"~\0|ZXCVBNM<>?"


def stroke(char):
    """Scan code of one US character and whether it needs Shift."""
    if char == " ":
        return 0x39, False
    if char == "\n":
        return 0x1c, False
    at = PLAIN.find(char)
    return (at, False) if at > 0 else (UPPER.index(char), True)


def key(name):
    if name in NAMED:
        return NAMED[name]
    return stroke(name)[0], 0, ord(name)


def build_host(output=HOST):
    output.parent.mkdir(exist_ok=True)
    (ROOT/"build/home.bin").write_bytes(home_image())
    subprocess.run([toolchain()[0], "--edition=2021", "-Dwarnings", "-Copt-level=2",
                    "-Coverflow-checks=yes", "-Cdebug-assertions=yes",
                    "desktop/host.rs", "-o", output], cwd=ROOT, check=True)
    return output


class Desk:
    def __init__(self, width=1280, height=800, files=(), program=HOST, live=True):
        self.size, self.log, self.pixels, self.at = (width, height), [], 0, (width//2, height//2)
        self.process = subprocess.Popen([program, str(width), str(height), str(int(live))], text=True, encoding="utf-8",
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        for name, text in files:
            self.ask(f"seed {name} {text}")
        self.ask("start")

    def ask(self, command):
        self.process.stdin.write(command+"\n")
        self.process.stdin.flush()
        lines = []
        while True:
            line = self.process.stdout.readline()
            if not line:
                raise RuntimeError(f"the desktop stopped during: {command}")
            line = line.rstrip("\n")
            if line.startswith("ok"):
                self.pixels = int(line[3:] or 0)
                self.log += [x for x in lines if x.startswith(("log ", "exit "))]
                return lines
            lines.append(line)

    def press(self, names, *, down=True):
        scan, extended, code = key(names)
        self.ask(f"event {(1 if down else 2) | scan << 8 | extended << 16 | (code if down else 0) << 32}")

    def key(self, *chords):
        """Press chords such as ctrl+s one after another."""
        for chord in chords:
            names = chord.split("+") if len(chord) > 1 else [chord]
            for name in names:
                self.press(name)
            for name in reversed(names):
                self.press(name, down=False)

    def type(self, text):
        for char in text:
            scan, shift = stroke(char)
            if shift:
                self.press("shift")
            code = 13 if char == "\n" else ord(char)
            self.ask(f"event {1 | scan << 8 | code << 32}")
            self.ask(f"event {2 | scan << 8}")
            if shift:
                self.press("shift", down=False)

    def pointer(self, x, y, buttons=0, wheel=0):
        """Absolute position in display pixels."""
        if not (0 <= x < self.size[0] and 0 <= y < self.size[1]):
            raise ValueError(f"({x}, {y}) is outside the display")
        a, b = ((p*65535 + size-1)//size for p, size in zip((x, y), self.size))
        self.at = (x, y)
        self.ask(f"event {4 | buttons << 8 | (wheel & 255) << 16 | a << 32 | b << 48}")

    def nudge(self, dx, dy):
        """Relative motion, as from a captured mouse."""
        self.ask(f"event {3 | (dx & 0xffff) << 32 | (dy & 0xffff) << 48}")

    def labels(self):
        found = []
        for line in self.ask("labels"):
            if line.startswith("stale"):
                raise RuntimeError(f"the display is out of date at {line[6:]}")
            if line.startswith("label "):
                x, y, w, h, text = line[6:].split(" ", 4)
                found.append(Label(int(x), int(y), int(w), int(h), text))
        return found

    def front(self):
        """Place and size of the front window."""
        return tuple(map(int, self.ask("front")[0].split()[1:]))

    def texts(self):
        return [label.text for label in self.labels()]

    def find(self, text, index=-1):
        """A control or label by its text. The last one drawn is on top."""
        labels = self.labels()
        for match in (lambda t: t == text, lambda t: text in t):
            hits = [label for label in labels if match(label.text)]
            if hits:
                return hits[index]
        raise LookupError(f"{text!r} is not visible in {[x.text for x in labels]}")

    def spot(self, target):
        if isinstance(target, str):
            target = self.find(target)
        return target[0], target[1]

    def click(self, target, buttons=1, times=1):
        x, y = self.spot(target)
        self.wait(40)  # keep separate clicks separate
        self.pointer(x, y)
        for _ in range(times):
            self.pointer(x, y, buttons)
            self.pointer(x, y)

    def row(self, name, times=1):
        """Click a list row. Its name also titles the details drawn later."""
        self.click(self.find(name, 0), times=times)

    def place(self, name):
        """An item in the list of the Files window."""
        labels = self.labels()
        head = next(x for x in labels if x.text.split("  ")[0] == "Name")
        hits = [x for x in labels if x.text == name and x.y > head.y and abs((x.x-x.w//2) - (head.x-head.w//2)) < 12]
        if not hits:
            raise LookupError(f"{name!r} is not listed in {[x.text for x in labels]}")
        return hits[-1]

    def item(self, name, times=1, buttons=1):
        self.click(self.place(name), buttons, times)

    def items(self):
        """Names in the list of the Files window, from top to bottom."""
        labels = self.labels()
        head = next(x for x in labels if x.text.split("  ")[0] == "Name")
        return [x.text for x in labels if x.y > head.y and abs((x.x-x.w//2) - (head.x-head.w//2)) < 12]

    def tree(self, *parts):
        """Change files as a shell command would: write, folder, move or remove."""
        self.ask("tree " + "\t".join(p.replace("\\", "\\\\").replace("\n", "\\n") for p in parts))
        self.wait(20)  # the desktop looks for changes several times a second

    def home(self):
        """Every file and folder under /home. Folders map to None."""
        found = {}
        for line in self.ask("home"):
            path, note, *text = line[5:].split("\t", 2)
            found[path.removeprefix("/home/")] = re.sub(r"\\(.)", lambda m: {"n": "\n", "r": "\r"}.get(m[1], m[1]), text[0]) if text else None
        return found

    def double(self, target):
        self.click(target, times=2)

    def drag(self, start, end, steps=4):
        (x0, y0), (x1, y1) = self.spot(start), end
        self.wait(40)
        self.pointer(x0, y0)
        self.pointer(x0, y0, 1)
        for i in range(1, steps+1):
            self.pointer(x0+(x1-x0)*i//steps, y0+(y1-y0)*i//steps, 1)
        self.pointer(x1, y1)

    def wait(self, ticks):
        self.ask(f"wait {ticks}")

    def files(self):
        rows = (line.split(" ", 2) for line in self.ask("files"))
        return {name: text for _, name, text in rows}

    def shot(self, path):
        self.ask(f"shot {Path(path).as_posix()}")

    def close(self):
        self.process.stdin.close()
        self.process.stdout.close()
        return self.process.wait(10)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
