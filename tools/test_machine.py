"""Offline VM profile tests using only private media and temporary registries."""
import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import machine
import vdi


class Profiles(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.base = Path(directory.name)
        self.root = self.base/"profiles"
        self.disk = self.base/"existing.vdi"
        vdi.create(self.disk, 3)
        self.iso = self.base/"installer.iso"
        # Descriptor fixture only. It contains no boot code.
        self.iso.write_bytes(bytes(16*2048) + b"\x01CD001\x01" + bytes(2041))
        self.cli = machine.parser()
        self.limits = patch("machine.limits", return_value=(4, 8192))
        self.limits.start()
        self.addCleanup(self.limits.stop)

    def call(self, *args):
        return machine.run(self.cli.parse_args(["--root", str(self.root), *map(str, args)]))

    def test_m2_and_reopen(self):
        created = self.call("create", "Installer", "--iso", self.iso)
        self.assertEqual((created["cpus"], created["ram_mib"]), (2, 4096))
        self.assertEqual(created["disk"]["capacity_bytes"], 64 << 30)
        self.assertEqual(Path(created["disk"]["path"]).stat().st_size, vdi.DATA)
        self.assertTrue(created["iso"]["read_only"])
        self.assertEqual(created["boot_order"], ["iso", "disk"])
        self.assertFalse(created["devices"]["network"])
        self.assertFalse(created["devices"]["shared_folders"])
        command = [sys.executable, machine.__file__, "--root", self.root, "show", created["id"]]
        self.assertEqual(json.loads(subprocess.check_output(command, timeout=10)), created)
        checked = self.call("check", "installer")
        self.assertFalse(checked["execution_available"])
        self.assertEqual(checked["machine"], created)

    def test_fixed_disk_and_space_check(self):
        with patch("machine.disk_usage") as usage:
            usage.return_value.free = vdi.DATA
            with self.assertRaisesRegex(ValueError, "free at least 5 MiB"):
                self.call("create", "Fixed", "--fixed-mib", 3)
        self.assertEqual(self.call("list"), [])
        plan = self.call("create", "Fixed", "--fixed-mib", 3, "--review")
        self.assertEqual(plan["machine"]["disk"]["file_bytes"], 5*vdi.BLOCK)
        self.assertEqual(list(self.root.glob("*.vdi")), [])
        disk = self.call("create", "Fixed", "--fixed-mib", 3)["disk"]
        self.assertEqual(disk["format"], "fixed")
        self.assertEqual(Path(disk["path"]).stat().st_size, 5*vdi.BLOCK)
        self.assertEqual(self.call("check", "Fixed")["machine"]["disk"], disk)

    def test_cancel(self):
        before = self.disk.read_bytes()
        for args in ([], ["--disk", self.disk, "--iso", self.iso]):
            self.assertFalse(self.call("create", "Test", "--review", *args)["saved"])
        self.assertEqual(self.call("list"), [])
        self.assertEqual(list(self.root.glob("*.vdi")), [])
        self.assertEqual(before, self.disk.read_bytes())

    def test_resources_and_boot_order(self):
        for option, value in (("--cpus", 0), ("--cpus", 5), ("--ram-mib", 511),
                              ("--ram-mib", 8193), ("--boot-first", "iso"),
                              ("--size-mib", 0), ("--size-mib", vdi.MAX_BLOCKS+1)):
            with self.subTest(option=option, value=value), self.assertRaises(ValueError):
                self.call("create", "Bad", option, value)
        self.assertEqual(self.call("list"), [])
        self.assertEqual(list(self.root.glob("*.vdi")), [])
        self.call("create", "valid", "--size-mib", 2)
        with patch("machine.limits", return_value=(4, 1500)):
            with self.assertRaisesRegex(ValueError, "1500"):
                self.call("check", "valid")

    def test_detach_eject_and_unregister(self):
        created = self.call("create", "Work", "--disk", self.disk, "--iso", self.iso)
        before = self.disk.read_bytes()
        updated = self.call("configure", "Work", "--cpus", 3, "--ram-mib", 2048,
                            "--boot-first", "disk")
        self.assertEqual(updated["id"], created["id"])
        self.assertEqual(updated["boot_order"], ["disk", "iso"])
        self.assertEqual(updated, self.call("show", "work"))
        self.call("configure", "Work", "--eject", "--review")
        self.assertEqual(updated, self.call("show", "Work"))
        self.assertEqual(self.call("configure", "Work", "--eject")["boot_order"], ["disk"])
        with vdi.locked(self.disk), self.assertRaises(OSError):
            self.call("configure", "Work", "--detach-disk")
        self.assertEqual(self.call("configure", "Work", "--detach-disk")["boot_order"], [])
        with self.assertRaises(ValueError):
            self.call("check", "Work")
        self.call("create", "New", "--disk", self.disk)
        self.call("unregister", "New")
        self.assertEqual(before, self.disk.read_bytes())

    def test_alias_conflicts(self):
        self.call("create", "Alpha", "--disk", self.disk)
        alias = self.base/"linked.vdi"
        os.link(self.disk, alias)
        for name, path in (("alpha", self.disk), ("Beta", alias)):
            with self.assertRaises(ValueError):
                self.call("create", name, "--disk", path)
        self.assertEqual(len(self.call("list")), 1)

    def test_media_replacement(self):
        self.call("create", "A", "--disk", self.disk, "--iso", self.iso)
        with self.iso.open("r+b") as stream:
            stream.write(b"changed")
        with self.assertRaisesRegex(ValueError, "ISO changed"):
            self.call("check", "A")
        with self.assertRaisesRegex(ValueError, "ISO changed"):
            self.call("configure", "A", "--cpus", 3)
        self.assertEqual(self.call("show", "A")["cpus"], 2)
        self.call("configure", "A", "--eject")
        self.disk.unlink()
        vdi.create(self.disk, 3)
        with self.assertRaisesRegex(ValueError, "identity"):
            self.call("check", "A")

        with self.assertRaisesRegex(ValueError, "identity"):
            self.call("configure", "A", "--ram-mib", 2048)
        self.assertEqual(self.call("show", "A")["ram_mib"], 4096)

    def test_invalid_media(self):
        self.iso.write_bytes(bytes(2048))
        with self.assertRaises(ValueError):
            self.call("create", "bad", "--iso", self.iso)
        with self.disk.open("r+b") as stream:
            stream.seek(vdi.LOG)
            stream.write(b"torn")
        with self.assertRaisesRegex(ValueError, "journal"):
            self.call("create", "bad", "--disk", self.disk)
        self.assertEqual(self.call("list"), [])

    def test_lock_and_atomic_failure(self):
        first = self.call("create", "A", "--disk", self.disk)
        with machine.registry(self.root), self.assertRaises(OSError):
            self.call("create", "second")
        for call in ("fsync", "replace"):
            with patch("machine.os."+call, side_effect=OSError("failure")):
                with self.assertRaises(OSError):
                    self.call("create", "second")
                with self.assertRaises(OSError):
                    self.call("configure", "A", "--cpus", 4)
            self.assertEqual(self.call("list"), [first])
            self.assertEqual(list(self.root.glob("*.vdi")), [])

    def test_preserve_unsupported_registry(self):
        self.root.mkdir()
        path = self.root/"machines.json"
        for text in ('{"version":2,"machines":{}}', '{"version":1,"machines":[]}', '{'):
            path.write_text(text)
            with self.assertRaises(ValueError):
                self.call("create", "A")
            self.assertEqual(path.read_text(), text)


if __name__ == "__main__":
    unittest.main()
