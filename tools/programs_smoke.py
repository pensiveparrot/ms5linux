"""Run programs made for Linux, macOS and Windows in VirtualBox."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import time
from uuid import uuid4

from build import ROOT, Disk, toolchain
from desktop_smoke import read_png
from folder_smoke import ABSENT, CHECKED, session
from samples import compile_sample
from smoke import OUT, boot, vbox

ELSEWHERE = ROOT/"build/third-party"  # optional programs of other projects, never part of the system


def talk(shell, command, *answers):
    """Send a command that reads from the keyboard, then its answers."""
    shell.conn.sendall(command.encode() + b"\r")
    for question, answer in answers:
        shell.until(question.encode())
        shell.conn.sendall(answer)
    return shell.until(b"ms5> ")


def samples(shell, _):
    say = shell.expect
    say("ls Programs/hello*", "hello-linux\r\nhello-macos\r\nhello-windows.exe")
    for name, system in (("hello-linux", "Linux"), ("hello-macos", "macOS"), ("hello-windows.exe", "Windows")):
        reply = talk(shell, f"Programs/{name}", ("What is your name? ", b"Adb\x08a\r"))
        if "Welcome, Ada!\r\nYou are in guests.txt now.\r\n" not in reply:
            raise RuntimeError(f"{name}: {reply!r}")
        say(f'run ./Programs/{name} one "two words"', "Arguments: [one] [two words]")
        say(f"Programs/{name} memory", "48 MiB of memory hold what was written.")
        say(f"Programs/{name} exit", "exit code 7")
        say(f"Programs/{name} crash", "stopped: it used memory that does not belong to it")
        say(f"Programs/{name} divide", "stopped: division by zero")
        say(f"Programs/{name} halt", "stopped: fault in the program")
        shell.conn.sendall(f"Programs/{name} loop\r".encode())
        shell.until(b"loop\r\n")
        shell.conn.sendall(b"\x03")
        shell.until(b"ms5> ")
        talk(shell, f"Programs/{name}", ("What is your name? ", b"\x03"))
    say("cat guests.txt", "".join(f"Ada was here, says {s}.\r\n" for s in ("Linux", "macOS", "Windows")).rstrip())
    paused(shell)
    say("Documents/", "error: this is a folder. cd enters it")
    say("./guests.txt", "error: this file is not a program")
    say("./missing", ABSENT)
    # Programs take part in pipelines, with the shell's filters and with each other.
    for name, system in (("hello-linux", "Linux"), ("hello-macos", "macOS"), ("hello-windows.exe", "Windows")):
        say(f"Programs/{name} one two | grep one", "Arguments: [one] [two]")
        say(f"Programs/{name} b a | sed s/A/a/", "arguments: [b] [a]")
        say(f"Programs/{name} kept > out.txt", shell.saved)
        say(f"Programs/{name} more >> out.txt", shell.saved)
        say("cat out.txt", "Arguments: [kept]\r\nArguments: [more]")
        say("write name.txt Eve", shell.saved)
        say(f"cat name.txt | Programs/{name}", f"Hello! I am a program for {system}.\r\nWhat is your name? Welcome, Eve!\r\nYou are in guests.txt now.")
        say(f"cat name.txt | Programs/{name} | grep -v Hello | wc -l", "2")
        say(f"Programs/{name} x | Programs/hello-linux | tail -n 2 | head -n 1", "What is your name? Welcome, Arguments: [x]!")
        say(f"{name} by name", "Arguments: [by] [name]")
        say("tail -n 2 guests.txt", f"Eve was here, says {system}.\r\nArguments: [x] was here, says Linux.")
    say("Programs/hello-linux one | sort -x", re.compile("usage: .*", re.S))
    say("Programs/hello-linux one > Documents", "error: is a folder")
    say("rm out.txt name.txt guests.txt", shell.saved)
    say("check", CHECKED)
    # Every page and table comes back, whatever ended the program.
    free = shell.ask("mem")
    for _ in range(5):
        shell.ask("Programs/hello-linux memory")
        shell.ask("Programs/hello-windows.exe crash")
    if shell.ask("mem") != free:
        raise RuntimeError("programs kept memory")


HINT = "    fg goes on with it, bg lets it run behind the prompt\r\n"
NONE = "No command is paused or runs behind the prompt."


def paused(shell):
    """Ctrl+Z sets a command aside. jobs lists such commands, bg lets one run
    on behind the prompt, fg brings one back, and all memory returns."""
    say = shell.expect

    def press(line, key, end=b"ms5> "):
        """Start a command and press a key while it runs. Returns what it leaves."""
        shell.conn.sendall(line.encode() + b"\r")
        shell.until(line.encode() + b"\r\n")
        time.sleep(.4)
        shell.conn.sendall(key)
        return shell.at_prompt(shell.until(end))
    say("jobs", NONE)
    # A program behind the prompt that wants the keyboard waits until it gets it.
    line = "Programs/hello-linux"
    shell.conn.sendall(line.encode() + b"\r")
    shell.until(b"What is your name? ")
    shell.conn.sendall(b"\x1a")
    if f"^Z\r\n[1] paused: {line}\r\n{HINT}" not in shell.until(b"ms5> "):
        raise RuntimeError("a program that reads the keyboard was not paused")
    shell.conn.sendall(b"bg\r")
    text = shell.until(b"ms5> ")
    time.sleep(.5)
    shell.conn.sendall(b"\r")
    text += shell.until(b"ms5> ")
    # It goes on, wants a key, and rests again. The shell says both.
    if f"[1] runs behind the prompt: {line}\r\n" not in text or f"[1] paused: {line}\r\n" not in text:
        raise RuntimeError("a program read the keyboard from behind the prompt")
    shell.conn.sendall(b"fg\r")
    shell.until(f"fg\r\n{line}\r\n".encode())
    shell.conn.sendall(b"Eve\r")
    if "Welcome, Eve!" not in shell.until(b"ms5> "):
        raise RuntimeError("the program did not get the keyboard back")
    free = shell.ask("mem")
    # A program of each system rests where it is, and other commands run meanwhile.
    listed = []
    for number, name in enumerate(("hello-linux", "hello-macos", "hello-windows.exe"), 1):
        line = f"Programs/{name} loop"
        if press(line, b"\x1a") != f"^Z\r\n[{number}] paused: {line}\r\n{HINT}".rstrip():
            raise RuntimeError(f"{name} was not paused")
        listed.append(f"[{number}] paused   {line}")
        say("jobs", "\r\n".join(listed))
        say(f"Programs/{name} exit", "exit code 7")
    say("Programs/hello-linux one | grep one", "Arguments: [one]")
    # What prints into a file or for another command cannot wait.
    note = "note: this command cannot be paused, because something waits for what it prints"
    if press("Programs/hello-linux loop > kept.txt", b"\x1a", note.encode() + b"\r\n") != f"^Z\r\n{note}":
        raise RuntimeError("a command with its output in a file was paused")
    shell.conn.sendall(b"\x03")
    shell.until(b"ms5> ")
    # The second one comes back and ends. The newest of the rest is the third.
    shell.conn.sendall(b"fg 2\r")
    shell.until(b"fg 2\r\nPrograms/hello-macos loop\r\n")
    shell.conn.sendall(b"\x03")
    # Nothing of the pipeline that ran in between comes back with it.
    if shell.at_prompt(shell.until(b"ms5> ")) != "^C":
        raise RuntimeError("a command that came back left more than its end")
    say("jobs", "\r\n".join(listed[::2]))
    shell.conn.sendall(b"fg\r")
    shell.until(b"fg\r\nPrograms/hello-windows.exe loop\r\n")
    shell.conn.sendall(b"\x1a")
    if shell.at_prompt(shell.until(b"ms5> ")) != f"^Z\r\n[2] paused: Programs/hello-windows.exe loop\r\n{HINT}".rstrip():
        raise RuntimeError("a command that came back was not paused again")
    say("bg %1", "[1] runs behind the prompt: Programs/hello-linux loop")
    say("jobs", "[1] running  Programs/hello-linux loop\r\n[2] paused   Programs/hello-windows.exe loop")
    say("fg 9", "error: no such command. jobs lists those that are paused")
    say("fg 3", "error: no such command. jobs lists those that are paused")
    say("jobs > kept.txt", "usage: jobs, fg [NUMBER] or bg [NUMBER]")
    say("fg 1 2", "usage: jobs, fg [NUMBER] or bg [NUMBER]")
    for number in (1, 2):
        shell.conn.sendall(f"fg {number}\r".encode())
        shell.until(b" loop\r\n")
        shell.conn.sendall(b"\x03")
        shell.until(b"ms5> ")
    say("jobs", NONE)
    # Work that goes on behind the prompt ends by itself. The shell says so
    # before its next prompt.
    line = "Programs/hello-linux count"
    shell.conn.sendall(line.encode() + b"\r")
    text = shell.until(*(f"{billions} billion\r\n".encode() for billions in range(1, 9)))
    shell.conn.sendall(b"\x1a")
    text += shell.until(b"ms5> ")
    shell.conn.sendall(b"bg\r")
    text += shell.until(b"Counted to eight billion.\r\n")
    if f"[1] runs behind the prompt: {line}\r\n" not in text:
        raise RuntimeError("bg did not say that the command runs on")
    # It went on where it was paused: every step once, in its order.
    if re.findall(r"(\d) billion\r\n", text) != list("12345678"):
        raise RuntimeError("a paused program lost or repeated work")
    time.sleep(.3)
    shell.conn.sendall(b"\r")
    if f"[1] done: {line}\r\n" not in shell.until(b"ms5> "):
        raise RuntimeError("the shell did not tell that the command behind the prompt was done")
    say("jobs", NONE)
    if shell.ask("mem") != free:
        raise RuntimeError("paused programs kept memory")


# The text console: letters of 12 by 20 points, the first one at (24, 72).
LETTER, FIRST = (12, 20), (24, 72)
SIXTEEN = ("2b2930", "bf2e43", "8fb89a", "c9a66b", "7f96bd", "b07aa1", "7fb3b0", "cfc9ce",
           "6f6972", "ff7b88", "b5dcbd", "f0dcae", "a9bde0", "d6a6c9", "a9d6d3", "ffffff")
TEXT, GROUND, GOLD = "eae6e9", "0b0a0d", "d9c9b8"


def card(shell, name):
    """Colors, frames and cursor movement of a program, as the display shows them."""
    shell.ask("clear")
    shell.expect(f"Programs/{name} colors", re.compile("Colors of the terminal.*", re.S))
    time.sleep(.5)
    picture = OUT/f"programs-colors-{name.split('.')[0]}.png"
    vbox("controlvm", shell.vm, "screenshotpng", picture)
    _, height, rows = read_png(picture)

    def cell(column, row):
        """The points of one letter, row by row."""
        x, y = FIRST[0] + column*LETTER[0], FIRST[1] + row*LETTER[1]
        return [rows[y + dy][(x + dx)*3:(x + dx)*3 + 3].hex() for dy in range(LETTER[1]) for dx in range(LETTER[0])]

    def line(column, row, dy, columns=1):
        """One row of points across some letters."""
        return {point for c in range(column, column + columns) for point in cell(c, row)[dy*LETTER[0]:(dy + 1)*LETTER[0]]}

    wrong = []

    def check(what, fine):
        if not fine:
            wrong.append(what)
    # The command stands in the first row and the card below it: a title,
    # sixteen papers, seven inks, the same in bold, and a frame of five rows.
    for number in range(8):
        check(f"paper {number}", set(cell(2*number, 2) + cell(2*number + 1, 2)) == {SIXTEEN[number]})
        check(f"bright paper {number}", set(cell(17 + 2*number, 2) + cell(18 + 2*number, 2)) == {SIXTEEN[8 + number]})
    check("gap between the papers", set(cell(16, 2)) == {GROUND})
    for number, column in enumerate((0, 4, 10, 17, 22, 30, 35), 1):
        plain, bold = cell(column, 3), cell(column, 4)
        check(f"ink {number}", set(plain) == {GROUND, SIXTEEN[number]})
        check(f"bold ink {number}", set(bold) == {GROUND, SIXTEEN[8 + number]} and bold.count(SIXTEEN[8 + number]) > plain.count(SIXTEEN[number]))
    # Lines of neighbors meet: across the frame at its top, middle and bottom,
    # and down its left side, its middle and its right side.
    for row in (5, 7, 9):
        points = [cell(column, row)[9*LETTER[0]:11*LETTER[0]] for column in range(27)]
        points[0], points[26] = [p for i, p in enumerate(points[0]) if i % 12 >= 5], [p for i, p in enumerate(points[26]) if i % 12 < 7]
        check(f"line across row {row}", {p for part in points for p in part} == {TEXT})
    for column in (0, 13, 26):
        points = [[p for i, p in enumerate(cell(column, row)) if i % 12 in (5, 6)] for row in range(5, 10)]
        points[0], points[4] = points[0][9*2:], points[4][:11*2]
        check(f"line down column {column}", {p for part in points for p in part} == {TEXT})
    check("bold letters", cell(2, 6).count(TEXT) > 30 and set(cell(2, 6)) == {GROUND, TEXT})
    check("underlined", line(15, 6, 17, 10) == {TEXT} and line(14, 6, 17) == {GROUND} and line(25, 6, 17) == {GROUND})
    check("reversed", set(cell(1, 8)) == {TEXT} and set(cell(2, 8)) == {TEXT, GROUND} and cell(2, 8).count(TEXT) > 150)
    check("shades", [cell(column, 8).count(TEXT) for column in (15, 17, 19, 21, 22)] == [60, 120, 180, 240, 240])
    check("text that the cursor placed", TEXT in cell(29, 5) and TEXT in cell(29, 6) and set(cell(27, 5) + cell(28, 5) + cell(28, 6)) == {GROUND})
    check("the prompt below the card", set(cell(0, 10)) == {GROUND, GOLD} and all(set(cell(column, 11)) == {GROUND} for column in range(40)))
    if wrong:
        raise RuntimeError(f"{name} colors: {wrong} in {picture}")


def older(shell):
    """Rows that left the text console come back with Shift and Page Up, and
    Shift with Page Down shows the screen again, point for point."""
    shell.ask("clear")
    for line in ("help", "Programs/hello-linux colors", "help", "ls -l Programs", "help"):
        shell.ask(line)

    def text(step):
        """The points of every row of letters."""
        time.sleep(.7)
        picture = OUT/f"programs-rows-{step}.png"
        vbox("controlvm", shell.vm, "screenshotpng", picture)
        _, height, points = read_png(picture)
        count = (height - 118)//LETTER[1]
        return [[bytes(row) for row in points[FIRST[1] + y*LETTER[1]:FIRST[1] + (y + 1)*LETTER[1]]] for y in range(count)]

    def press(key):
        # Left Shift, the key with its prefix, and both released again.
        vbox("controlvm", shell.vm, "keyboardputscancode", "2a", "e0", key, "e0", f"{int(key, 16) | 0x80:02x}", "aa")
    screen = text("screen")
    press("49")
    back = text("back")
    # A page is one row less than the display has: its first row is the last one now.
    if back[-1] != screen[0] or back == screen:
        raise RuntimeError("Shift and Page Up did not show the rows that scrolled away")
    press("49")
    if text("further")[-1] != back[0]:
        raise RuntimeError("the second page back does not join the first")
    press("51")
    press("51")
    if text("forth") != screen:
        raise RuntimeError("Shift and Page Down did not return to the screen")
    # Whoever types sees the prompt again. Backspace takes the letter back.
    press("49")
    vbox("controlvm", shell.vm, "keyboardputscancode", "26", "a6")
    typed = text("typed")
    if typed[:-1] != screen[:-1] or typed[-1] == screen[-1]:
        raise RuntimeError("typing did not return to the screen")
    vbox("controlvm", shell.vm, "keyboardputscancode", "0e", "8e")
    if text("rubbed") != screen:
        raise RuntimeError("the display differs after typing and taking it back")
    # A cleared console has no older rows. The serial line still holds the
    # letter that was typed and taken back, in front of the command.
    shell.ask("clear", typed="clear")
    empty = text("cleared")
    press("49")
    if text("nothing") != empty:
        raise RuntimeError("clear kept rows that scrolled away")


def calls(shell, _):
    samples(shell, _)
    shell.expect("Programs/check one two", re.compile(r"(?s).*writev works\r\n(\d+) checks passed, 0000 failed"))
    for name in ("hello-linux", "hello-macos", "hello-windows.exe"):
        card(shell, name)
    older(shell)
    # A script names its interpreter, and a link names its target.
    shell.expect("write Programs/again #!/home/Programs/hello-linux script", shell.saved)
    shell.expect("again more", "Arguments: [script] [/home/Programs/again] [more]")
    for name in sorted(p.name for p in ELSEWHERE.iterdir()) if ELSEWHERE.is_dir() else ():
        print(f"INFO {name}: {shell.ask(f'Programs/{name} --help')[:300]!r}", flush=True)


def machine(path, extra, linux=None):
    """An installed disk with more programs under /home/Programs."""
    disk = Disk(65536)
    disk.gpt((OUT/"live/programs.bin").read_bytes(), programs=extra, linux=linux)
    disk.fat((OUT/"boot.efi").read_bytes())
    disk.write(path)


def run():
    with TemporaryDirectory(dir=OUT) as folder:
        disk, optical = Path(folder)/"disk.vdi", Path(folder)/"live.iso"
        optical.write_bytes((OUT/"ms5linux-x86_64.iso").read_bytes())
        extra = {"check": compile_sample(*toolchain(), "linux", "samples/check.rs")}
        if ELSEWHERE.is_dir():
            extra |= {p.name: p.read_bytes() for p in ELSEWHERE.iterdir()}
        machine(disk, extra)

        def step(phase, script, medium, **media):
            try:
                boot(medium, phase, uuid4().hex.encode(), session(script, live="optical" in media), ram_mib=1024, **media)
            finally:
                if medium is not None:
                    vbox("closemedium", "disk", medium, check=False)
        try:
            with ThreadPoolExecutor(2) as pool:
                for job in [pool.submit(step, "programs-disk", calls, disk), pool.submit(step, "programs-live", samples, None, optical=optical)]:
                    job.result()
        finally:
            vbox("closemedium", "dvd", optical, check=False)
        print("PASS programs of three systems on the live ISO and on disk")


if __name__ == "__main__":
    run()
