"""Use folders and large files through the shell on the live ISO and on a disk.

The disk is then read by home.py on the host, damaged while powered off, and
booted again. Every reply is compared as a whole."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
from struct import unpack_from
from tempfile import TemporaryDirectory
from uuid import uuid4

from build import HOME, Disk
import home
from smoke import OUT, boot, shared, vbox, wait_poweroff
from vdi import clone, locked, parse, read_sector, write_sector

PHASES = tuple("folders-" + name for name in ("live", "disk", "restart", "damaged", "fallback", "repaired", "absent"))
NOTE = "Rent 900 | food > fun, it's \"tight\""
UNICODE = "Ünï 東京.txt"
CHECKED = "every checksum matches"
ABSENT, EXISTS, FULL = "error: absent", "error: exists", "error: full"


class Shell:
    """Commands and whole replies over COM1."""

    def __init__(self, conn, log, live=False):
        self.conn, self.log, self.live = conn, log, live
        self.saved = "saved in RAM only" if live else "flushed"
        self.prompt = "~"
        conn.settimeout(60)

    def until(self, *ends):
        data = b""
        while not data.endswith(ends):
            chunk = self.conn.recv(65536)
            if not chunk or len(data) > 1 << 20:
                raise RuntimeError(f"no {ends!r} after {data[-300:]!r}")
            self.log.write(chunk)
            self.log.flush()
            data += chunk
            if b"FAIL " in data:
                raise RuntimeError(repr(data[-500:]))
        return data.decode()

    def ask(self, line, typed=None):
        """Reply without the echoed line and the prompt, which is kept."""
        self.conn.sendall((typed or line).encode() + b"\r")
        text = self.until(b"ms5> ")
        if typed is None and not text.startswith(line + "\r\n"):
            raise RuntimeError(f"{line!r} was echoed as {text[:200]!r}")
        head = self.at_prompt(text)
        return head[len(line)+2:] if typed is None else head

    def at_prompt(self, text):
        head, _, prompt = text.rpartition("\r\n")
        self.prompt = prompt.removesuffix("ms5> ").strip()
        return head

    def expect(self, line, reply, prompt=None):
        found = self.ask(line)
        reply = self.saved if reply is None else reply
        good = reply.fullmatch(found) if isinstance(reply, re.Pattern) else found == reply
        if not good or prompt is not None and self.prompt != prompt:
            raise RuntimeError(f"{line!r} answered {found!r} at {self.prompt!r}, expected {reply!r} at {prompt!r}")
        return found

    def expect_set(self, line, *names):
        """Rows in any order, as a search visits folders."""
        found = sorted(self.ask(line).split("\r\n"))
        if found != sorted(names):
            raise RuntimeError(f"{line!r} answered {found!r}, expected {names!r}")


def rows(*lines):
    return "\r\n".join(lines)


def start(shell):
    """Wait for the shell. The live ISO opens the desktop over it."""
    if shell.live:
        text = shell.until(b"MS5 desktop: ready\r\n")
        if "MS5 home=ram ms5fs-v3" not in text:
            raise RuntimeError("missing home volume in memory")
        shell.expect("console", "MS5 desktop closed. Type desktop or press F7 to reopen it.")
        return text
    text = shell.until(b"ms5> ")
    shell.at_prompt(text)
    return text


def commands(shell):
    """Every folder command with its reply. None stands for a saved change."""
    where = "live RAM only" if shell.live else "ahci"
    say = shell.expect
    say("pwd", f"/home ({where})", "~")
    say("ls", rows("Documents/", "Downloads/", "Pictures/", "Programs/"))
    say("ls -a", rows(".trash/", "Documents/", "Downloads/", "Pictures/", "Programs/"))
    say('mkdir -p Work/2027/"Q1 plans"', None)
    say("mkdir Work", EXISTS)
    say("cd Work/2027", "", "~/Work/2027")
    say("pwd", f"/home/Work/2027 ({where})")
    # Text after the name is literal.
    say(f'write "first note.txt" {NOTE}', None)
    say(r"append first\ note.txt second line", None)
    say('cat "first note.txt"', rows(NOTE, "second line"))
    text = NOTE + "\nsecond line\n"
    say("wc 'first note.txt'", f"2 lines, {len(text.split())} words, {len(text)} bytes")
    say('stat "first note.txt"',
        re.compile(rf"/home/Work/2027/first note\.txt file bytes={len(text)} modified=20\d\d-\d\d-\d\d  ?\d\d:\d\d"))
    done = shell.ask("", typed="cat fir\t")
    if not done.endswith(rows(r"cat first\ note.txt", NOTE, "second line")):
        raise RuntimeError(f"wrong completion: {done!r}")
    say('cp "first note.txt" "Q1 plans"', None)
    say('cp "first note.txt" "Q1 plans"', EXISTS)
    say('cp -f "first note.txt" "Q1 plans"', None)
    say('mv "Q1 plans" ../Plans', None)
    say("ls ..", rows("2027/", "Plans/"))
    say("cd nowhere", ABSENT)
    say("cd first\\ note.txt", "error: not a folder")
    say("cd ../Plans", "", "~/Work/Plans")
    say("cd ../..", "", "~")
    say("mv Work Work/inside", "error: destination is inside the folder")
    say("mkdir a/b", ABSENT)
    say('touch " x"', "error: invalid name")

    # Pipelines over any number of rows.
    for word in ("pear", "apple", "pear"):
        say(f"append words.txt {word}", None)
    say("cat words.txt | sort | uniq -c", rows("1 apple", "2 pear"))
    say("cat words.txt | sort | uniq -c > counts.txt", None)
    say("cat counts.txt | sort -nr | head -n 1", "2 pear")
    say("grep -v pear words.txt", "apple")
    say("ls | grep .txt | wc -l", "2")
    say("ls *.txt", rows("counts.txt", "words.txt"))
    say("cat *.txt | awk '{print NR,$1}' | tail -n 2", rows("4 apple", "5 pear"))
    say("cat words.txt | paste -s -d , >> counts.txt", None)
    say("tail -n 1 counts.txt", "pear,apple,pear")
    shell.expect_set("find apple", "counts.txt", "words.txt")
    shell.expect_set("find ~/Work rent", "2027/first note.txt", "Plans/first note.txt")
    say("rm counts.txt missing", ABSENT)
    say("ls counts.txt", ABSENT)

    # The trash keeps the place that an item came from.
    say("trash Work/Plans", None)
    number = re.fullmatch(r"(\d+)  /home/Work/Plans", shell.ask("trash"))
    say("ls Work", "2027/")
    say(f"trash restore {number[1]}", rows("/home/Work/Plans", shell.saved))
    say("trash", "the trash is empty")
    say("rmdir Work/Plans", "error: folder not empty, use rm -r")
    say("rm Work/Plans", "error: is a folder, use rm -r or trash")
    say("rm -r Work/Plans", None)
    say("trash words.txt", None)
    say("trash empty", None)
    say("trash", "the trash is empty")

    # Settings files stay one line without a break at the end.
    say("write /lab MS5VM001 1 512 live 0", None)
    say("cat /lab", "MS5VM001 1 512 live 0")
    say("cp /lab Work", None)
    say("cat Work/lab > /copy", None)
    say("stat /copy", "/copy setting bytes=21")
    say("ls /", rows("copy", "home/", "lab"))
    say("mkdir /new", "error: / holds only settings, use a folder under /home")
    say("write /much-too-long-name x", "error: invalid name")
    say("rm /copy", None)

    say(f'write "{UNICODE}" 한글 text', None)
    say(f'cat "{UNICODE}"', "한글 text")
    say("tree Work", rows("/home/Work", "  2027/", "    first note.txt", "  lab"))
    say("du Work", re.compile(r" +\d+  2027/\r\n +\d+  lab\r\n +\d+  total"))
    # The deepest folders that a volume allows, on the real kernel stack.
    deep = "/".join("d"*32)
    say(f"mkdir -p {deep}", None)
    say(f"mkdir {deep}/d", "error: path too long")
    say("cp d e", None)
    say("mv e f", None)
    say("check", CHECKED)
    say("rm -r d f", None)
    say("check", CHECKED)


def grow(shell):
    """Double a file until it no longer fits a pipeline. Returns its size."""
    size, name, other = 0, "a.txt", "b.txt"
    shell.expect(f"write {name} {'0123456789abcdef' * 4}", None)
    size = 65
    while size * 2 < 4 << 20:
        shell.expect(f"cat {name} {name} > {other}", None)
        name, other, size = other, name, size * 2
    shell.expect(f"cat {name} {name} > {other}", "error: pipelines hold up to 4 MiB of text")
    shell.expect(f"wc {name}", f"{size//65} lines, {size//65} words, {size} bytes")
    shell.expect(f"mv {name} large.txt", None)
    shell.expect(f"rm {other}", None)
    return size


def space(shell):
    found = shell.expect("df", re.compile(
        r"MS5FS003 (disk|ram) generation=(\d+) items=(\d+)( restored)?\r\nKiB total=(\d+) free=(\d+)"))
    numbers = re.search(r"generation=(\d+) items=(\d+).*total=(\d+) free=(\d+)", found, re.S)
    return dict(zip(("generation", "items", "total", "free"), map(int, numbers.groups())), restored=" restored" in found)


def fill(shell, size):
    """Copy the large file until the volume refuses, then make room again."""
    before, copies = space(shell), 0
    while (reply := shell.ask(f"cp large.txt copy{copies}.txt")) == shell.saved:
        copies += 1
    after = space(shell)
    if reply != FULL or abs(copies - before["free"]*1024 // size) > 1 or after["free"]*1024 > size + (1 << 20):
        raise RuntimeError(f"filled {copies} times to {after} from {before}: {reply!r}")
    shell.expect("ls copy*.txt | wc -l", str(copies))
    shell.expect("check", CHECKED)
    shell.expect("rm copy*.txt", None)
    if space(shell)["free"] != before["free"]:
        raise RuntimeError("deleted files kept their space")


def session(script, live=False):
    def run(conn, log, phase, token, vm):
        shell = Shell(conn, log, live)
        shell.vm = vm  # for pictures of the display
        script(shell, start(shell))
        conn.sendall(b"shutdown\r")
        shell.until(b"MS5 shutdown discarding RAM files\r\n" if live else b"MS5 shutdown flushed\r\n")
        wait_poweroff(vm)
    return run


def everything(shell, _):
    commands(shell)
    grow(shell)
    if shell.live:
        def settled():
            """Free frames once the state before the last change is gone too."""
            shell.expect("write settle.txt 1", None)
            shell.expect("write settle.txt 2", None)
            return int(shell.ask("mem"), 16)
        free = settled()
        for _ in range(3):
            shell.expect("cp large.txt second.txt", None)
            shell.expect("rm second.txt", None)
        # Each further 2 MiB of blocks keeps one page for their addresses.
        if not 0 <= free - settled() <= 4:
            raise RuntimeError("deleted files kept memory")


def reopened(shell, text):
    if "MS5 home=ahci ms5fs-v3" not in text or "WARN" in text:
        raise RuntimeError("home volume not mounted cleanly")
    shell.expect("tree Work", rows("/home/Work", "  2027/", "    first note.txt", "  lab"))
    shell.expect('cat "Work/2027/first note.txt"', rows(NOTE, "second line"))
    shell.expect(f'cat "{UNICODE}"', "한글 text")
    shell.expect("cat /lab", "MS5VM001 1 512 live 0")
    shell.expect("check", CHECKED)
    size = int(re.search(r"bytes=(\d+)", shell.ask("stat large.txt"))[1])
    fill(shell, size)
    shell.expect("write last.txt after", None)


def inspect(disk):
    """Compare the files on the powered-off disk with an independent reader."""
    with locked(disk) as stream:
        volume = home.open_disk(stream, parse(stream))
        texts = {path: volume.data(node) for path, node in volume.items.items() if node["kind"] == 1}
    expected = {"last.txt": b"after\n", UNICODE: "한글 text\n".encode(), "Work/lab": b"MS5VM001 1 512 live 0",
                "Work/2027/first note.txt": (NOTE + "\nsecond line\n").encode()}
    large = texts["large.txt"]
    if (any(texts[path] != text for path, text in expected.items()) or len(large) % 65
            or large != b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n" * (len(large)//65)):
        raise RuntimeError("the host reads other files from the disk")
    return volume


def flip(disk, sector):
    data = bytearray(read_sector(disk, sector))
    data[100] ^= 1
    write_sector(disk, sector, data)


def damaged(shell, _):
    """One changed bit in a file. Everything else stays readable."""
    shell.expect(f'cat "{UNICODE}"', "error: damaged data")
    shell.expect("check", f"damaged items=1 first=/home/{UNICODE}")
    shell.expect("cat last.txt", "after")
    shell.expect(f'write "{UNICODE}" repaired', None)
    shell.expect("check", CHECKED)
    shell.expect("write last.txt before", None)
    shell.expect("write last.txt after", None)


def fallback(shell, text):
    """The newest superblock is damaged, so the change before it returns."""
    if "WARN" not in text or not space(shell)["restored"]:
        raise RuntimeError("the restored volume went unnoticed")
    shell.expect("cat last.txt", "before")
    shell.expect("check", CHECKED)
    shell.expect("write last.txt again", None)


def repaired(shell, text):
    """The next change rewrote the damaged header."""
    if "WARN" in text or space(shell)["restored"]:
        raise RuntimeError("a save must complete the repair")
    shell.expect("cat last.txt", "again")


def absent(shell, text):
    """Disks from earlier releases have no home partition."""
    if "MS5 home=absent" not in text or shell.prompt != "":
        raise RuntimeError("expected a shell at / without a home volume")
    shell.expect("cd /home", "error: no home volume")
    shell.expect("write note works", "flushed", "")
    shell.expect("cat note", "works")
    shell.expect("ls /home", "error: no home volume")


def run():
    with TemporaryDirectory(dir=OUT) as folder:
        disk, old = Path(folder)/"disk.vdi", Path(folder)/"old.vdi"
        optical = Path(folder)/"live.iso"
        optical.write_bytes((OUT/"ms5linux-x86_64.iso").read_bytes())
        shared(clone, OUT/"ms5linux-x86_64.vdi", disk, fixed=False)
        layout = Disk()
        layout.gpt((OUT/"live/programs.bin").read_bytes(), home=False)
        layout.fat((OUT/"boot.efi").read_bytes())
        layout.write(old)

        def step(phase, script, medium, **media):
            try:
                boot(medium, phase, uuid4().hex.encode(), session(script, live="optical" in media), ram_mib=1024, **media)
            finally:
                if medium is not None:
                    vbox("closemedium", "disk", medium, check=False)

        def installed():
            step("folders-disk", everything, disk)
            step("folders-restart", reopened, disk)
            volume = inspect(disk)
            flip(disk, HOME + volume.items[UNICODE]["root"][0]*8)
            step("folders-damaged", damaged, disk)
            newest = max(home.SUPERS, key=lambda block: unpack_from("<Q", read_sector(disk, HOME + block*8), 8))
            flip(disk, HOME + newest*8)
            step("folders-fallback", fallback, disk)
            step("folders-repaired", repaired, disk)
            step("folders-absent", absent, old)
        try:
            with ThreadPoolExecutor(2) as pool:
                jobs = [pool.submit(installed), pool.submit(step, "folders-live", everything, None, optical=optical)]
                for job in jobs:
                    job.result()
        finally:
            vbox("closemedium", "dvd", optical, check=False)
        print("PASS folders on the live ISO and on disk, read back by the host tool")


if __name__ == "__main__":
    run()
