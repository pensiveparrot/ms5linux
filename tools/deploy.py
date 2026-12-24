"""Package the live desktop and an installed copy for a VirtualBox playtest."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from build import Disk, ESP, LENGTH, home_image, snapshot_v2
from live_iso import iso
from vdi import publish

ROOT = Path(__file__).resolve().parents[1]
IMAGE = "ms5linux-x86_64.iso"
DISK = "ms5linux-disk.vdi"
FOLDER = "with-disk"
RAM_MIB = 2048
DISPLAY = "1280x800"
# A new installation starts with the text console until this setting is on.
SETTINGS = b"MS5DESKTOP1 wallpaper=5 scale=100 contrast=0 speed=5 swap=0 seconds=0 icons=1 start=1"


def inputs(build):
    """Read build outputs that still match their manifest."""
    hashes = json.loads((build/"manifest.json").read_text(encoding="utf8"))["sha256"]

    def verified(name):
        data = (build/name).read_bytes()
        if sha256(data).hexdigest() != hashes.get("build/" + name):
            raise ValueError(f"missing or changed build input: {name}")
        return data
    return verified


def live_image(verified):
    payload = verified("live/boot.efi")
    image = verified(IMAGE)
    if b"MS5 LIVE root=ram" not in payload or b"MS5 root=ahci" in payload or image != iso(payload):
        raise ValueError("expected the live RAM image")
    if verified("desktop.bin") not in payload:
        raise ValueError("expected the current desktop inside the live image")
    return image


def installed_disk(verified, programs=None, linux=None):
    """The layout that the installer writes, with the desktop at startup. More
    programs go into /home/Programs, files of a Linux distribution into /home/Linux."""
    payload = verified("boot.efi")
    if b"MS5 root=ahci" not in payload or b"MS5 LIVE root=ram" in payload:
        raise ValueError("expected the installed kernel")
    if verified("desktop.bin") not in payload:
        raise ValueError("expected the current desktop inside the installed kernel")
    if home_image() != verified("home.bin"):
        raise ValueError("rebuild after changing the first files of /home")
    disk = Disk(65536)
    disk.gpt(verified("live/programs.bin"), programs=programs, linux=linux)
    disk.fat(payload)
    disk.put(ESP + LENGTH, snapshot_v2([(b"desktop.cfg", SETTINGS)])*2)
    return disk


def profile(name, medium, disk=None):
    # Separate VM and media identities let independent playtests coexist.
    machine, media = uuid4(), disk or uuid4()
    if disk:
        registry = f'<HardDisks><HardDisk uuid="{{{media}}}" location="{medium}" format="VDI" type="Normal"/></HardDisks>'
        drive, order = 'type="HardDisk" hotpluggable="false" port="0"', "HardDisk"
    else:
        registry = f'<DVDImages><Image uuid="{{{media}}}" location="{medium}"/></DVDImages>'
        drive, order = 'type="DVD" port="1"', "DVD"
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<VirtualBox xmlns="http://www.virtualbox.org/" version="1.17-windows">
  <Machine uuid="{{{machine}}}" name="{name}" OSType="Other_64">
    <MediaRegistry>
      {registry}
    </MediaRegistry>
    <ExtraData>
      <ExtraDataItem name="VBoxInternal2/EfiGraphicsResolution" value="{DISPLAY}"/>
    </ExtraData>
    <Hardware>
      <CPU count="2"/>
      <Memory RAMSize="{RAM_MIB}"/>
      <Firmware type="EFI64"/>
      <Boot>
        <Order position="1" device="{order}"/>
        <Order position="2" device="None"/>
        <Order position="3" device="None"/>
        <Order position="4" device="None"/>
      </Boot>
      <Display controller="VMSVGA" VRAMSize="128"/>
      <BIOS><IOAPIC enabled="true"/></BIOS>
      <Network><Adapter slot="0" enabled="false"/></Network>
      <AudioAdapter enabled="false"/>
    </Hardware>
    <StorageControllers>
      <StorageController name="SATA" type="AHCI" PortCount="2" Bootable="true">
        <AttachedDevice {drive} device="0"><Image uuid="{{{media}}}"/></AttachedDevice>
      </StorageController>
    </StorageControllers>
  </Machine>
</VirtualBox>
"""


def contents(folder):
    """Files as they are, and folders as nested items."""
    return {p.name: contents(p) if p.is_dir() else p.read_bytes() for p in sorted(folder.iterdir())}


def disk_with(build, destination, folder=None, names=()):
    """One installed disk whose /home/Programs also holds the files of a folder,
    and whose /home/Linux holds packages of Alpine Linux with all they need."""
    verified = inputs(build)
    linux = None
    if names:
        import packages  # only this needs the network
        linux, chosen = packages.collect(names)
        for package in chosen:
            print(f"{package.name} {package.version}")
    disk = installed_disk(verified, contents(folder) if folder else None, linux)
    destination.mkdir(parents=True, exist_ok=True)
    label = "-".join([*([folder.name] if folder else []), *names])
    target = destination/f"ms5linux-playtest-{sha256(live_image(verified)).hexdigest()[:12]}-with-{label}.vdi"
    publish(target, disk.sectors // 2048, disk.indices(), disk.read)
    return target


def deploy(build, destination):
    verified = inputs(build)
    image, disk = live_image(verified), installed_disk(verified)
    digest = sha256(image).hexdigest()
    name = "ms5linux-live-" + digest[:12]
    installed = "ms5linux-disk-" + digest[:12]
    destination.mkdir(parents=True, exist_ok=True)
    target = destination/name
    if target.exists():
        raise FileExistsError(f"keep existing playtest intact: {target}")
    with TemporaryDirectory(dir=destination) as folder:
        stage = Path(folder)/name
        (stage/FOLDER).mkdir(parents=True)
        (stage/IMAGE).write_bytes(image)
        (stage/(name + ".vbox")).write_text(profile(name, IMAGE), encoding="utf8")
        # A new identity, so several playtests can be registered together.
        saved = publish(stage/FOLDER/DISK, disk.sectors // 2048, disk.indices(), disk.read)
        (stage/FOLDER/(installed + ".vbox")).write_text(profile(installed, DISK, saved.disk_id), encoding="utf8")
        # Not write_text: sha256sum cannot read Windows line endings.
        (stage/"SHA256SUMS").write_bytes(f"{digest}  {IMAGE}\n".encode())
        (stage/"PLAYTEST.txt").write_text(GUIDE.format(
            name=name, installed=installed, folder=FOLDER, disk=DISK, image=IMAGE, ram=RAM_MIB,
            display=DISPLAY.replace("x", " by ")), encoding="ascii")
        stage.rename(target)
    # The same installation once more, for machines that people set up themselves.
    loose = destination/f"ms5linux-playtest-{digest[:12]}.vdi"
    if not loose.exists():
        publish(loose, disk.sectors // 2048, disk.indices(), disk.read)
    return target


GUIDE = """ms5linux | Experimental desktop for VirtualBox

Keep this folder together. It holds two machines with the same system:

    {name}.vbox
        Live build. Everything is gone after shutdown.
    {folder}\\{installed}.vbox
        Installed on a virtual disk. Your files stay.

Open one of them in VirtualBox, select the machine and click Start. If it is
already registered, start it from VirtualBox Manager. The desktop appears
after a few seconds. The mouse moves in and out without being captured.

Ten-minute tour
 1. Click New note. Type a few lines and press Ctrl+S. Type hello and press
    Enter. The note is now hello.txt in Documents.
 2. Open Files from the taskbar and open Documents. Press Ctrl+Shift+N, type
    Trip and press Enter. Drag hello.txt onto Trip, then press Ctrl+Z.
 3. Right-click hello.txt and choose Duplicate. Select the copy, press
    Delete, open Trash on the left, select the copy and click Restore.
 4. Press Ctrl+F in Files and type a word from your note. The search also
    looks inside text files. Esc clears it.
 5. Open Getting started.txt. Press Ctrl+F and type trash. Try Ctrl+H to
    replace text and Ctrl+Z to undo it.
 6. Open Terminal and run these lines. Tab completes names.
        ls -l Documents
        cat Documents/hello.txt | sort > sorted.txt
        open sorted.txt
        tree
    Type help for all commands. Turn the wheel, drag the bar at the right
    edge or press Shift+Page Up to see the lines that scrolled away.
 7. Run programs that were made for other systems. Each asks your name.
        Programs/hello-linux
        Programs/hello-windows.exe
        Programs/hello-macos
        cat guests.txt
        Programs/hello-linux one two | grep one
        Programs/hello-linux colors
    The last line draws a card with the sixteen colors, bold and underlined
    text and a frame. A double-click in Files starts programs too. Ctrl+C
    stops a program. Or run Programs/hello-linux loop, press Ctrl+Shift+Esc,
    select hello-linux in Task Manager and click End task.
    Ctrl+Z pauses a program and gives the prompt back. This one counts to
    eight billion and prints a line for each. Press Ctrl+Z after a few:
        Programs/hello-linux count
        jobs
        bg
    It stops counting while it is paused, and Task Manager shows it as
    Paused. After bg it counts on behind the prompt, and the shell tells
    before the next prompt that it is done. fg brings a paused program
    back to the front instead.
 8. Press Ctrl+Esc or the Windows key, type calc and press Enter. Type
    0.1+0.2= and expect 0.3.
 9. Open Settings. Try 150%, High contrast and another wallpaper: Tsukiyo,
    Akane and Mikazuki, or a new one Every hour. Open Storage and click
    Check every file. Right-click the empty desktop and choose Next
    background to change it from there.
10. Type something into a new note and wait ten seconds without saving. Run
    probe-desktop in Terminal. The desktop crashes on purpose and the text
    console returns. Type desktop. Notepad offers your unsaved text.
11. On the machine with a disk, shut down and start again, or close the
    VirtualBox window with Power off the machine at any moment. A change is
    on the disk completely or not at all.
12. Press Ctrl+Esc, click Shut down and confirm.

Keys
    Windows key or Ctrl+Esc   Launch menu, type to search
    Alt+Tab                   Switch windows
    Alt+F4                    Close the window
    Windows key + arrows      Snap, maximize or restore
    Windows key + D           Show the desktop
    Tab, Enter, Space, Esc    Reach and use every control
    F1, F3, F4                US, Greek or Korean keyboard
Windows may keep the Windows key and Alt+Tab for itself. Click inside
the machine first, or use VirtualBox's Input > Keyboard menu.

Text console
Choose Text console in the launch menu or type console in Terminal. Type
menu for shortcuts and desktop to go back. Settings files and VM plans live
at /, so type cd / first for the older commands, such as vm registry and
vm media create 131072 for the RAM disk tools.

What to expect
- Notepad and shell pipelines handle up to 4 MB of text. Files can be larger.
- Terminal keeps the last 1024 lines that scrolled away, until you type
  clear.
- There are no accounts, permissions, encryption or backups of old versions.
- Programs of other systems have to be made for the command line. Linux
  programs may use threads, child processes and, with a distribution in
  /home/Linux, shared libraries. Others say what they are missing.
- Programs that take the whole Terminal, such as Vim, less and htop, work
  with the keyboard, and the wheel presses their arrow keys. They do not
  get the pointer yet.
- A command whose output goes into a file or another command cannot be
  paused. Up to eight commands can be paused or run behind the prompt.
- Virtual machine plans can be edited but not started yet.
- There is no login, sound, screen reader, browser or network.
- The live build keeps files in memory, up to a quarter of the RAM.
- If the pointer feels wrong, turn off Input > Mouse Integration and click
  inside the window. The Host key (normally Right Ctrl) releases it.

Do not use this unsigned test image on physical hardware or with
personal data.

Manual boot alternative
Create an Other 64-bit VM, skip unattended install, enable EFI and I/O
APIC, select 2 CPUs, {ram} MiB RAM and VMSVGA with 128 MiB video memory.
Disable networking. Either mount {image} in a SATA
optical drive and boot from DVD without a hard disk, or attach
{disk} to SATA port 0. The packaged profiles also set a
{display} display. SHA256SUMS covers the ISO.
"""


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--add", type=Path, metavar="FOLDER", help="only write one more disk, with these files in /home/Programs")
    parser.add_argument("--linux", nargs="+", default=(), metavar="PACKAGE",
                        help="only write one more disk, with these packages of Alpine Linux in /home/Linux, for example: bash python3")
    options = parser.parse_args()
    if options.add or options.linux:
        print(disk_with(ROOT/"build", ROOT/"deploy", options.add and options.add.resolve(), options.linux))
    else:
        print(deploy(ROOT/"build", ROOT/"deploy"))
