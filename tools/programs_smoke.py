"""Run programs made for Linux, macOS and Windows in VirtualBox."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
from tempfile import TemporaryDirectory
from uuid import uuid4

from build import ROOT, Disk, toolchain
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


def calls(shell, _):
    samples(shell, _)
    shell.expect("Programs/check one two", re.compile(r"writev works\r\n(\d+) checks passed, 0000 failed"))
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
