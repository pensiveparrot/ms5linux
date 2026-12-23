"""Playtest packaging tests using disposable build directories."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from xml.etree import ElementTree

from build import ESP, HOME, LENGTH, SNAPSHOT, home_image
from deploy import DISK, FOLDER, IMAGE, SETTINGS, deploy
import home
from live_iso import iso
from rescue import decode
from vdi import locked, parse


class LivePackage(unittest.TestCase):
    DESKTOP = b"MS5GUI01 desktop"

    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.build = Path(temp.name)/"build"
        (self.build/"live").mkdir(parents=True)
        self.destination = Path(temp.name)/"play tests"
        payload = b"MS5 LIVE root=ram" + self.DESKTOP
        self.files = {"live/boot.efi": payload, IMAGE: iso(payload), "desktop.bin": self.DESKTOP,
                      "boot.efi": b"MS5 root=ahci" + self.DESKTOP, "live/programs.bin": bytes(range(256))*34,
                      "home.bin": home_image()}
        self.inputs()

    def inputs(self):
        hashes = {}
        for name, data in self.files.items():
            (self.build/name).write_bytes(data)
            hashes["build/" + name] = sha256(data).hexdigest()
        (self.build/"manifest.json").write_text(json.dumps({"sha256": hashes}))

    def machine(self, config, order, port):
        """Settings that both profiles share, and their only drive."""
        machine = ElementTree.parse(config).getroot()[0]
        self.assertEqual(machine.get("name"), config.stem)
        self.assertEqual(machine.find(".//{*}Firmware").get("type"), "EFI64")
        self.assertEqual(machine.find(".//{*}Order").get("device"), order)
        self.assertEqual(machine.find(".//{*}Adapter").get("enabled"), "false")
        drive, = machine.findall(".//{*}AttachedDevice")
        self.assertEqual((drive.get("type"), drive.get("port")), (order, port))
        settings = {i.get("name"): i.get("value") for i in machine.findall(".//{*}ExtraDataItem")}
        self.assertEqual(settings, {"VBoxInternal2/EfiGraphicsResolution": "1280x800"})
        return machine, drive[0].get("uuid")

    def test_portable_profiles_and_existing_folder(self):
        folder = deploy(self.build, self.destination)
        digest = sha256(self.files[IMAGE]).hexdigest()
        self.assertEqual((folder/IMAGE).read_bytes(), self.files[IMAGE])
        self.assertEqual((folder/"SHA256SUMS").read_bytes(), f"{digest}  {IMAGE}\n".encode())
        config = folder/(folder.name + ".vbox")
        live, media = self.machine(config, "DVD", "1")
        medium, = live.findall(".//{*}DVDImages/{*}Image")
        self.assertEqual((medium.get("location"), medium.get("uuid")), (IMAGE, media))
        self.assertFalse(live.findall(".//{*}HardDisk"))
        second = folder/FOLDER/(folder.name.replace("live", "disk") + ".vbox")
        guide = (folder/"PLAYTEST.txt").read_text(encoding="ascii")
        for part in (config.name, f"{FOLDER}\\{second.name}", f"{live.find('.//{*}Memory').get('RAMSize')} MiB RAM"):
            self.assertIn(part, guide)
        self.assertLessEqual(max(map(len, guide.splitlines())), 79)
        config.write_text("local VM settings")
        with self.assertRaises(FileExistsError):
            deploy(self.build, self.destination)
        self.assertEqual(config.read_text(), "local VM settings")

    def test_installed_machine(self):
        folder = deploy(self.build, self.destination)
        config, = (folder/FOLDER).glob("*.vbox")
        machine, media = self.machine(config, "HardDisk", "0")
        medium, = machine.findall(".//{*}HardDisks/{*}HardDisk")
        self.assertEqual((medium.get("location"), medium.get("uuid")), (DISK, media))
        with locked(folder/FOLDER/DISK) as stream:
            image = parse(stream)
            self.assertEqual((len(image.slots), f"{{{image.disk_id}}}"), (65536, media))
            root = image.read(stream, (ESP+LENGTH)//2048)[:SNAPSHOT]
            self.assertEqual(decode(root), (0, {b"desktop.cfg": SETTINGS}))
            self.assertIn("Documents/Getting started.txt", home.open_disk(stream, image).items)
            self.assertEqual(home.partition(stream, image), (HOME, (64 << 21) - 2049))

    def test_changed_artifacts_and_wrong_boot_mode_are_rejected(self):
        for name in self.files:
            self.inputs()
            (self.build/name).write_bytes(b"changed")
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "changed"):
                deploy(self.build, self.destination)
        live, installed, stale = self.files["live/boot.efi"], self.files["boot.efi"], b"MS5 LIVE root=ram without it"
        for reason, changes in (
                ("live RAM", {IMAGE: iso(live, installer=True)}),
                ("live RAM", {"live/boot.efi": installed, IMAGE: iso(installed)}),
                ("current desktop", {"live/boot.efi": stale, IMAGE: iso(stale)}),
                ("installed kernel", {"boot.efi": live}),
                ("current desktop", {"boot.efi": b"MS5 root=ahci"}),
                ("first files", {"home.bin": b"older"})):
            files, self.files = self.files, self.files | changes
            self.inputs()
            self.files = files
            with self.subTest(changes=list(changes)), self.assertRaisesRegex(ValueError, reason):
                deploy(self.build, self.destination)
        self.assertFalse(self.destination.exists())


if __name__ == "__main__":
    unittest.main()
