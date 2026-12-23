"""Package the experimental live desktop for a diskless VirtualBox playtest."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from live_iso import iso

ROOT = Path(__file__).resolve().parents[1]
IMAGE = "ms5linux-x86_64.iso"
RAM_MIB = 2048
DISPLAY = "1280x800"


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
    if verified("desktop.bin") not in payload:
        raise ValueError("expected the current desktop inside the live image")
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
    <ExtraData>
      <ExtraDataItem name="VBoxInternal2/EfiGraphicsResolution" value="{DISPLAY}"/>
    </ExtraData>
    <Hardware>
      <CPU count="2"/>
      <Memory RAMSize="{RAM_MIB}"/>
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
        (stage/"PLAYTEST.txt").write_text(GUIDE.format(name=name, image=IMAGE, ram=RAM_MIB, display=DISPLAY.replace("x", " by ")), encoding="ascii")
        stage.rename(target)
    return target


GUIDE = """ms5linux | Experimental live desktop for VirtualBox

Keep this folder together. Open {name}.vbox in VirtualBox.
Select the machine and click Start. If it is already registered, start
it from VirtualBox Manager. The desktop appears after a few seconds.
The mouse moves in and out of the window without being captured.

Five-minute tour
1. Click New note. Type a few lines, press Ctrl+S, name it hello.txt and
   press Enter. A green message confirms the save.
2. Press Ctrl+Esc or the Windows key, type calc and press Enter. Type
   0.1+0.2= and expect 0.3. Switch to Programmer for hex and binary.
3. Open Files from the taskbar. Select hello.txt, click Copy and confirm
   a new name. Delete the copy, open Previous snapshot and Restore it.
4. Open Terminal and run cat hello.txt, then vm registry. This is the full
   ms5linux shell. Type help for its commands.
5. Open Virtual Machines and click New machine. Name it Lab, move the
   sliders and save. Run vm list in Terminal to see the same plan.
6. Open Settings. Try 150%, High contrast and another wallpaper.
7. Drag a window by its title to the left, right or top edge to snap it.
   Drag its borders to resize. Hover over the taskbar for previews.
8. In Terminal type probe-desktop. The desktop crashes on purpose and the
   text console returns. Type desktop to reopen it. hello.txt is still
   there, but open windows and unsaved text are gone.
9. Press Ctrl+Esc, click Shut down and confirm.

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
menu for shortcuts, F6 for the file browser and desktop to go back. Try
vm media create 131072, vm media save 1 demo and vm media view 1 4096
for the RAM disk tools.

What to expect
- Files hold up to 240 bytes and there are 32 of them.
- Everything disappears at shutdown. No disk or network is attached.
- Virtual machine plans can be edited but not started yet.
- There is no login, sound, screen reader, browser or network.
- If the pointer feels wrong, turn off Input > Mouse Integration and click
  inside the window. The Host key (normally Right Ctrl) releases it.

Do not use this unsigned test image on physical hardware or with
personal data.

Manual boot alternative
Create an Other 64-bit VM, skip unattended install, enable EFI and I/O
APIC, select 2 CPUs, {ram} MiB RAM and VMSVGA with 128 MiB video memory.
Disable networking. Add no hard disk. Mount {image} in
a SATA optical drive and boot from DVD. The packaged profile also sets a
{display} display. SHA256SUMS covers the ISO.
"""


if __name__ == "__main__":
    print(deploy(ROOT/"build", ROOT/"deploy"))
