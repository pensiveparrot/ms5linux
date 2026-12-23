"""Diskless playtest packaging tests using disposable build directories."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from xml.etree import ElementTree

from deploy import IMAGE, deploy
from live_iso import iso


class LivePackage(unittest.TestCase):
    DESKTOP = b"MS5GUI01 desktop"

    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.build = Path(temp.name)/"build"
        (self.build/"live").mkdir(parents=True)
        self.destination = Path(temp.name)/"play tests"
        self.payload = b"MS5 LIVE root=ram" + self.DESKTOP
        self.image = iso(self.payload)
        self.inputs(self.payload, self.image)

    def inputs(self, payload, image):
        hashes = {}
        for name, data in (("live/boot.efi", payload), (IMAGE, image), ("desktop.bin", self.DESKTOP)):
            (self.build/name).write_bytes(data)
            hashes["build/" + name] = sha256(data).hexdigest()
        (self.build/"manifest.json").write_text(json.dumps({"sha256": hashes}))

    def test_portable_diskless_profile_and_existing_folder(self):
        folder = deploy(self.build, self.destination)
        digest = sha256(self.image).hexdigest()
        self.assertEqual((folder/IMAGE).read_bytes(), self.image)
        self.assertEqual((folder/"SHA256SUMS").read_text(), f"{digest}  {IMAGE}\n")
        config = folder/(folder.name + ".vbox")
        machine = ElementTree.parse(config).getroot()[0]
        self.assertEqual(machine.get("name"), folder.name)
        self.assertEqual(machine.find(".//{*}Firmware").get("type"), "EFI64")
        self.assertEqual(machine.find(".//{*}Order").get("device"), "DVD")
        self.assertEqual(machine.find(".//{*}Adapter").get("enabled"), "false")
        drive, = machine.findall(".//{*}AttachedDevice")
        self.assertEqual(drive.get("type"), "DVD")
        medium, = machine.findall(".//{*}DVDImages/{*}Image")
        self.assertEqual(medium.get("location"), IMAGE)
        self.assertEqual(medium.get("uuid"), drive[0].get("uuid"))
        settings = {i.get("name"): i.get("value") for i in machine.findall(".//{*}ExtraDataItem")}
        self.assertEqual(settings, {"VBoxInternal2/EfiGraphicsResolution": "1280x800"})
        guide = (folder/"PLAYTEST.txt").read_text(encoding="ascii")
        self.assertIn(config.name, guide)
        self.assertIn(f"{machine.find('.//{*}Memory').get('RAMSize')} MiB RAM", guide)
        self.assertLessEqual(max(map(len, guide.splitlines())), 79)
        config.write_text("local VM settings")
        with self.assertRaises(FileExistsError):
            deploy(self.build, self.destination)
        self.assertEqual(config.read_text(), "local VM settings")

    def test_changed_artifacts_and_wrong_boot_mode_are_rejected(self):
        for name in (IMAGE, "live/boot.efi", "desktop.bin"):
            self.inputs(self.payload, self.image)
            (self.build/name).write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "changed"):
                deploy(self.build, self.destination)
        for payload, image in ((self.payload, iso(self.payload, installer=True)),
                               (b"MS5 root=ahci", iso(b"MS5 root=ahci"))):
            self.inputs(payload, image)
            with self.assertRaisesRegex(ValueError, "live RAM"):
                deploy(self.build, self.destination)
        stale = b"MS5 LIVE root=ram without the desktop"
        self.inputs(stale, iso(stale))
        with self.assertRaisesRegex(ValueError, "current desktop"):
            deploy(self.build, self.destination)
        self.assertFalse(self.destination.exists())


if __name__ == "__main__":
    unittest.main()
