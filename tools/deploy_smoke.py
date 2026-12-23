"""Boot a copy of a packaged playtest exactly as shipped, without a serial port.

Both machines must show the same pixels as the desktop on this computer. The
one with a disk saves a note, loses power and has to find the note again."""
import argparse
from pathlib import Path
from shutil import copytree
from tempfile import TemporaryDirectory
import time
from xml.etree import ElementTree

from deploy import DISK, FOLDER, SETTINGS
from desktop_host import Desk, build_host
from desktop_smoke import Both, compare
import home
from smoke import OUT, vbox, wait_poweroff
from vdi import locked, parse

SIZE = (1280, 800)
NOTE = "Kept without a shutdown"


def session(config, phase, script, twin):
    """Register one copied machine, use it and forget it again."""
    vm = ElementTree.parse(config).getroot()[0].get("uuid").strip("{}")
    vbox("registervm", config)
    try:
        vbox("startvm", vm, "--type", "headless")
        both = Both(None, None, phase, vm, twin)
        try:
            appear(both)
            script(both)
        finally:
            both.close()
        problems = [problem for name, masks in both.frames if (problem := compare(name, masks))]
        if problems:
            raise RuntimeError("; ".join(problems))
        print("PASS", phase, len(both.frames), "frames", flush=True)
    finally:
        vbox("controlvm", vm, "poweroff", check=False)
        for attempt in range(20):  # VirtualBox releases the machine shortly after its process ends
            time.sleep(.5)
            if vbox("unregistervm", vm, check=attempt == 19).returncode == 0:
                break


def appear(both):
    """Nothing reports the start of the desktop here, so wait for its picture."""
    deadline = time.monotonic() + 90
    while True:
        result = vbox("controlvm", both.vm, "screenshotpng", OUT/f"{both.phase}-start.png", check=False)
        if result.returncode == 0:
            both.frames.clear()
            both.frame("start")
            problem = compare(*both.frames.pop())
            if problem is None:
                return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"the desktop did not appear: {problem if result.returncode == 0 else result.stderr}")
        time.sleep(1)


def live(both):
    both.key("super+e")
    both.frame("files")


def save(both):
    both.key("super+n")
    both.type(NOTE)
    both.key("ctrl+s")
    both.type("kept\n")
    both.frame("saved")


def reopen(both):
    both.key("super+e")
    both.item("Documents", 2)
    both.item("kept.txt")
    both.frame("again")
    both.key("super")
    both.click("Shut down")
    both.key("enter")
    wait_poweroff(both.vm)


def run(package):
    build_host()
    settings = [("desktop.cfg", SETTINGS.decode())]
    with TemporaryDirectory(dir=OUT, prefix="playtest copy ") as folder:
        copy = Path(folder)/package.name
        copytree(package, copy)
        config, = copy.glob("*.vbox")
        installed, = (copy/FOLDER).glob("*.vbox")
        session(config, "packaged-live", live, Desk(*SIZE))
        session(installed, "packaged-save", save, Desk(*SIZE, files=settings, live=False))
        with locked(copy/FOLDER/DISK) as stream:
            volume = home.open_disk(stream, parse(stream))
            if volume.check() or volume.data(volume.items["Documents/kept.txt"]) != NOTE.encode():
                raise RuntimeError("the note did not reach the disk")
        twin = Desk(*SIZE, files=settings, live=False)
        twin.tree("write", "/home/Documents/kept.txt", NOTE)
        session(installed, "packaged-again", reopen, twin)
        # Otherwise a crash of this computer could still lose a saved note.
        if "Async flushes will be passed to the disk" not in (copy/FOLDER/"Logs/VBox.log").read_text(errors="replace"):
            raise RuntimeError("VirtualBox ignores the flushes of the guest")
    print("PASS packaged live and installed machines, note kept after power loss")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, help="folder created by tools/deploy.py, not registered yet")
    run(parser.parse_args().package)
