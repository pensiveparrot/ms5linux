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

    def test_inventory_survives_detach_and_unregister(self):
        created = self.call("create", "First", "--size-mib", 4)
        disk = created["disk"]
        path = Path(disk["path"])
        vdi.write_sector(path, 100, b"x"*512)
        self.assertEqual(self.call("disks")[0]["attached_to"], ["First"])
        self.call("configure", "First", "--detach-disk")
        self.assertEqual(self.call("disks")[0]["attached_to"], [])
        self.assertEqual(self.call("disks")[0]["allocated_blocks"], 1)
        self.call("configure", "First", "--disk-id", disk["uuid"])
        self.call("unregister", "First")
        self.assertEqual(self.call("list"), [])
        reopened = self.call("create", "Second", "--disk-id", disk["uuid"])
        self.assertEqual(reopened["disk"]["uuid"], disk["uuid"])
        self.assertEqual(vdi.read_sector(path, 100), b"x"*512)
        with self.assertRaises(ValueError):
            self.call("create", "Duplicate", "--disk-id", disk["uuid"])
        other = self.base/"other"
        with self.assertRaisesRegex(ValueError, "another registry"):
            machine.run(self.cli.parse_args(["--root", str(other), "create", "Alias", "--disk", str(path)]))

    def test_external_and_old_disks_are_never_owned(self):
        profile = self.call("create", "External", "--disk", self.disk, "--iso", self.iso)
        registry = self.root/"machines.json"
        old = json.loads(registry.read_text())
        old.pop("managed_disks")
        registry.write_text(json.dumps(old))
        self.call("unregister", "External")
        self.assertEqual(self.call("disks"), [])
        with self.assertRaises(ValueError):
            self.call("delete-disk", profile["disk"]["uuid"], "--confirm", "yes")
        self.assertTrue(self.disk.exists())
        self.assertTrue(self.iso.exists())

    @unittest.skipUnless(os.name == "nt", "Windows handle disposal")
    def test_confirmed_deletion(self):
        iso_before = self.iso.read_bytes()
        for kind in ("--size-mib", "--fixed-mib"):
            profile = self.call("create", "Guest", kind, 3, "--iso", self.iso)
            disk = profile["disk"]
            path = Path(disk["path"])
            action = ("delete-disk", disk["uuid"])
            with self.assertRaisesRegex(ValueError, "referenced"):
                self.call(*action)
            self.call("unregister", "Guest")
            before = path.read_bytes()
            preview = self.call(*action)
            self.assertFalse(preview["deleted"])
            self.assertEqual(preview["disk"], disk)
            self.assertEqual(path.read_bytes(), before)
            confirm = (*action, "--confirm", preview["confirmation"])
            self.call("create", "Again", "--disk-id", disk["uuid"])
            with self.assertRaisesRegex(ValueError, "referenced"):
                self.call(*confirm)
            self.call("unregister", "Again")
            with vdi.locked(path), self.assertRaises(OSError):
                self.call(*confirm)
            alias = self.base/"alias.vdi"
            os.link(path, alias)
            with self.assertRaisesRegex(ValueError, "hard links"):
                self.call(*confirm)
            alias.unlink()
            vdi.write_sector(path, 0, b"x"*512)
            with self.assertRaisesRegex(ValueError, "confirmation"):
                self.call(*confirm)
            self.assertEqual(vdi.read_sector(path, 0), b"x"*512)
            current = self.call(*action)
            self.assertTrue(self.call(*action, "--confirm", current["confirmation"])["deleted"])
            self.assertFalse(path.exists())
            self.assertEqual(self.call("disks"), [])
            self.assertEqual(self.iso.read_bytes(), iso_before)

    def test_replaced_managed_disk(self):
        disk = self.call("create", "First", "--size-mib", 3)["disk"]
        path = Path(disk["path"])
        self.call("unregister", "First")
        original = path.with_name("original.vdi")
        path.rename(original)
        path.write_bytes(original.read_bytes())
        self.assertEqual(self.call("disks")[0]["status"], "unavailable")
        with self.assertRaisesRegex(ValueError, "identity"):
            self.call("create", "Replaced", "--disk-id", disk["uuid"])
        with self.assertRaises(ValueError):
            self.call("delete-disk", disk["uuid"])
        self.assertEqual(path.read_bytes(), original.read_bytes())

    def test_unavailable_inventory_and_invalid_owner_path(self):
        disk = self.call("create", "Test", "--size-mib", 2)["disk"]
        self.call("unregister", "Test")
        path = Path(disk["path"])
        with path.open("r+b") as stream:
            stream.seek(vdi.LOG)
            stream.write(b"torn")
        self.assertEqual(self.call("disks")[0]["status"], "unavailable")
        with self.assertRaises(ValueError):
            self.call("delete-disk", disk["uuid"])
        with self.assertRaisesRegex(ValueError, "journal"):
            self.call("create", "Retry", "--disk-id", disk["uuid"])
        registry = self.root/"machines.json"
        doc = json.loads(registry.read_text())
        doc["managed_disks"][disk["uuid"]]["path"] = str(self.base/path.name)
        registry.write_text(json.dumps(doc))
        with self.assertRaisesRegex(ValueError, "invalid managed disk"):
            self.call("delete-disk", disk["uuid"])
        self.assertTrue(path.exists())

    def test_install_preset_lifecycle(self):
        plan = self.call("create", "Install", "--install-ms5", "--review")["machine"]
        self.assertEqual(plan["disk"]["file_bytes"], vdi.DATA + vdi.BLOCK)
        self.assertEqual(plan["boot_order"], ["iso", "disk"])
        self.assertEqual(self.call("list"), [])
        self.assertEqual(list(self.root.glob("*.vdi")), [])
        profile = self.call("create", "Install", "--install-ms5")
        disk = Path(profile["disk"]["path"])
        marker = vdi.read_sector(disk, 0)
        self.assertEqual(marker[:24], b"MS5NEW01"+profile["disk"]["target_id"].encode())
        self.assertEqual(profile, self.call("check", "Install")["machine"])
        vdi.write_sector(disk, 0, marker[:-1]+b"x")
        with self.assertRaisesRegex(ValueError, "marker changed"):
            self.call("check", "Install")
        vdi.write_sector(disk, 0, (machine.OUT/"installer/plan.bin").read_bytes()[-512:])
        installed = self.call("configure", "Install", "--eject")
        self.assertNotIn("target_id", installed["disk"])
        self.assertEqual(installed["boot_order"], ["disk"])
        self.assertEqual(installed["disk"]["uuid"], profile["disk"]["uuid"])

    def test_recovery_preset_copies_only_to_new_disk(self):
        from rescue import layout
        source = self.base/"installed.vdi"
        disk = layout(65536)
        disk.put(1, bytes(512))
        disk.put(100*2048, b"outside the filesystem")
        original = vdi.publish(source, 65536, disk.blocks, disk.blocks.__getitem__)
        before = source.read_bytes()
        args = ("create", "Rescue", "--recover-from", source)
        plan = self.call(*args, "--review")
        self.assertFalse(plan["clone_source"]["primary_gpt"])
        self.assertTrue(plan["clone_source"]["backup_gpt"])
        self.assertEqual(plan["clone_source"]["source_uuid"], str(original.disk_id))
        self.assertEqual(plan["machine"]["disk"]["file_bytes"], len(before))
        self.assertEqual(self.call("list"), [])
        self.assertEqual(list(self.root.glob("*.vdi")), [])
        with vdi.locked(source), self.assertRaises(OSError):
            self.call(*args)
        with patch("machine.os.replace", side_effect=OSError("failure")), self.assertRaises(OSError):
            self.call(*args)
        self.assertEqual(list(self.root.glob("*.vdi")), [])
        profile = self.call(*args)
        self.assertEqual(self.call("check", "Rescue")["machine"], profile)
        self.assertNotEqual(profile["disk"]["uuid"], str(original.disk_id))
        self.assertEqual(profile["boot_order"], ["iso", "disk"])
        copy = Path(profile["disk"]["path"])
        self.assertFalse(copy.samefile(source))
        self.assertEqual(vdi.read_sector(copy, 100*2048), vdi.read_sector(source, 100*2048))
        vdi.write_sector(copy, 100*2048, bytes(512))
        self.assertEqual(before, source.read_bytes())

    def test_preset_refusal(self):
        for args in (("--install-ms5", "--iso", self.iso),
                     ("--install-ms5", "--boot-first", "disk"),
                     ("--recover-from", self.disk)):
            with self.assertRaises(ValueError):
                self.call("create", "Bad", *args)
        with patch("machine.disk_usage") as usage:
            usage.return_value.free = vdi.DATA
            with self.assertRaisesRegex(ValueError, "free at least 3 MiB"):
                self.call("create", "Bad", "--install-ms5")
        with patch("machine.optical", return_value={"sha256": "0"*64}):
            for args in (("--install-ms5",), ("--recover-from", self.disk)):
                with self.assertRaisesRegex(ValueError, "rebuild"):
                    self.call("create", "Bad", *args)
        self.assertEqual(self.call("list"), [])
        self.assertEqual(list(self.root.glob("*.vdi")), [])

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
