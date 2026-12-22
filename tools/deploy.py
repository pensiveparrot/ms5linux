"""Package the experimental live shell for a diskless VirtualBox playtest."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from live_iso import iso

ROOT = Path(__file__).resolve().parents[1]
IMAGE = "ms5linux-x86_64.iso"


def live_image(build):
    hashes = json.loads((build/"manifest.json").read_text(encoding="utf8"))["sha256"]

    def verified(name):
        data = (build/name).read_bytes()
        if sha256(data).hexdigest() != hashes.get("build/" + name):
            raise ValueError(f"missing or changed build input: {name}")
        return data

    payload = verified("live/boot.efi")
    image = verified(IMAGE)
    if b"MS5 LIVE root=ram" not in payload or b"MS5 root=ahci" in payload or image != iso(payload):
        raise ValueError("expected the live RAM image")
    return image


def profile(name):
    # Separate VM and media identities let independent playtests coexist.
    machine, dvd = uuid4(), uuid4()
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<VirtualBox xmlns="http://www.virtualbox.org/" version="1.17-windows">
  <Machine uuid="{{{machine}}}" name="{name}" OSType="Other_64">
    <MediaRegistry>
      <DVDImages><Image uuid="{{{dvd}}}" location="{IMAGE}"/></DVDImages>
    </MediaRegistry>
    <Hardware>
      <CPU count="2"/>
      <Memory RAMSize="4096"/>
      <Firmware type="EFI64"/>
      <Boot>
        <Order position="1" device="DVD"/>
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
        <AttachedDevice type="DVD" port="1" device="0"><Image uuid="{{{dvd}}}"/></AttachedDevice>
      </StorageController>
    </StorageControllers>
  </Machine>
</VirtualBox>
"""


def deploy(build, destination):
    image = live_image(build)
    digest = sha256(image).hexdigest()
    name = "ms5linux-live-" + digest[:12]
    destination.mkdir(parents=True, exist_ok=True)
    target = destination/name
    if target.exists():
        raise FileExistsError(f"keep existing playtest intact: {target}")
    with TemporaryDirectory(dir=destination) as folder:
        stage = Path(folder)/name
        stage.mkdir()
        (stage/IMAGE).write_bytes(image)
        (stage/"SHA256SUMS").write_text(f"{digest}  {IMAGE}\n", encoding="ascii")
        (stage/(name + ".vbox")).write_text(profile(name), encoding="utf8")
        (stage/"PLAYTEST.txt").write_text(GUIDE.format(name=name, image=IMAGE), encoding="ascii")
        stage.rename(target)
    return target


GUIDE = """ms5linux | Experimental live shell for VirtualBox

Keep this folder together. Open {name}.vbox in VirtualBox.
Select the machine and click Start. If it is already registered, start
it from VirtualBox Manager. Click inside the window to type.
Use the Host key (normally Right Ctrl on Windows) to release input.

At the ms5> prompt, type a number and press Enter. Each shortcut prints
its command before running it. Try 7 for large text and 8 to restore it.
At an empty prompt, press F5 to browse the two columns with the arrow
keys. Enter runs the previewed command. Esc cancels. Use Home or End
to jump to the first or last entry. Type menu to see the list again.
Full commands work too.

    menu
    1
    2
    help
    new note
    Hello from ms5linux
    cat note
    df
    display large
    display normal
    vm caps
    vm wizard Lab
    vm media create 131072
    vm media save 1 demo
    vm media clone 1
    vm media patch 1 0 0 Lab
    vm media patch 1 0 0 Lab confirm
    vm media update 1 demo
    vm media update 1 demo confirm
    vm media diff 2 1
    vm media view 1 4096
    vm registry
    vm handles
    vm media view attached 1 0
    vm close 1
    shutdown

In vm wizard Lab, press 2 for a dynamic disk, then C, M and D once each.
Expect 4 CPUs, 8192 MiB RAM and 131072 MiB disk. Press Enter to save.
In the diff, disk 2 is the blank clone and disk 1 contains the VM plan.
Press Down to inspect more changes and Esc to exit.
In the sector viewer press N to jump from sector 4096 to MS5VM001 in
sector 0. Press Right then P to jump back. Use Up/Down to change pages
and Esc to exit. The second viewer should show zero bytes because it
reads the earlier disk. Press Esc to return.

In vm registry press P for the previous snapshot. Expect demo with zero
nonzero sectors and one changed sector versus current. Press Enter to open
a private RAM copy in a stopped handle for Lab. Check vm handles
and close the displayed ID (1 on a fresh boot). No guest runs. Live plans
disappear at shutdown.

After new note, type the next line at edit> and press Enter to create
the file. After cat note, press F6 or type files to browse local files.
Try files Hello to filter names and contents by exact text. Search is
case-sensitive. Use F6 again at the prompt to see all files.
In the list, C copies and R renames. Type a new name (1 to 16 letters,
digits, dots, underscores or hyphens) and press Enter. Esc cancels.
Existing names are protected. C also copies a previous version when
viewing it in the reader.
Press Space to read the full file. Tab switches between the current and
previous snapshots. Press Space again to return to your results. Only
the current file can be edited.
Up and Down select a file. Left and Right move five entries. Home and
End jump to the first and last file. Enter opens the selection for
editing. Esc closes the browser. Use arrows, Backspace and Delete to edit.
Press Enter to save or Esc to cancel. The editor accepts 1 to 240 bytes
of text on one line. Use cat note to check your changes.

To try recovery, run files note and press D. Check the displayed name.
Press Y to delete, or Esc to cancel. After deletion, run deleted.
Press Enter to open a draft and Enter again to save. Esc cancels.
Only the previous snapshot is available. Another filesystem change
replaces it, so recover before making further changes.

For bulk recovery, run recover to preview missing names, then run
recover confirm as the next filesystem command. Existing files keep
their current text. Use this before restoring any individual file.

Expect 42 from calc. The VM tools manage offline plans and RAM disks.
They cannot start a nested OS yet.

All guest changes disappear at shutdown. No hard disk or network is
needed. Use shutdown to power off. Do not use this unsigned test image
on physical hardware or with personal data.

Manual boot alternative
Create an Other 64-bit VM, skip unattended install, enable EFI and I/O
APIC, select 2 CPUs, 4096 MiB RAM and VMSVGA with 128 MiB video memory.
Disable networking. Add no hard disk. Mount {image} in
a SATA optical drive and boot from DVD. SHA256SUMS covers the ISO.
"""


if __name__ == "__main__":
    print(deploy(ROOT/"build", ROOT/"deploy"))
