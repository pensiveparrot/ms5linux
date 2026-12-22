"""Offline VM profile tests using only private media and temporary registries."""
import json
import os
from pathlib import Path
from types import SimpleNamespace
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import machine
import vdi
from test_vdi import interrupt_write


def interrupt_manager(root, point, *args):
    # Terminate a real process without unwinding temporary directories,
    # locks or the Windows delete handle. No test switches in the CLI.
    script = """
import os, sys, machine, managed
from contextlib import contextmanager
point = sys.argv[1]
# Match Profiles.setUp in this fresh interpreter. The test only interrupts
# registry operations and never starts a VM.
machine.limits = lambda available=False: (4, 8192)
if point == "mid-write":
    publish = machine.vdi.publish
    def interrupted_publish(path, size, mapped, read, **kwargs):
        return publish(path, size, mapped, lambda index: os._exit(42), **kwargs)
    machine.vdi.publish = interrupted_publish
if point in ("before-link", "after-link", "after-unlink"):
    link = os.link
    def interrupted_link(source, target):
        if point == "before-link":
            os._exit(42)
        link(source, target)
        if point == "after-unlink":
            os.unlink(source)
        os._exit(42)
    os.link = interrupted_link
save = machine.save
def interrupted_save(root, doc):
    pending = "pending_disk" in doc
    if pending and point == "before-intent":
        os._exit(42)
    if not pending and point == "before-final":
        os._exit(42)
    save(root, doc)
    if point == ("intent" if pending else "committed"):
        os._exit(42)
machine.save = interrupted_save
original = managed.exclusive_delete_handle
@contextmanager
def interrupted_close(path):
    with original(path) as (stream, dispose):
        def remove():
            dispose()
            os._exit(42)
        yield stream, remove
if point == "marked":
    managed.exclusive_delete_handle = interrupted_close
machine.run(machine.parser().parse_args(sys.argv[2:]))
"""
    result = subprocess.run([sys.executable, "-c", script, point, "--root", root, *args],
                            cwd=Path(__file__).parent, timeout=30)
    if result.returncode != 42:
        raise RuntimeError(f"worker did not reach {point}: {result.returncode}")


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

    def guest(self, record, *extra):
        from build import ESP, LENGTH, snapshot_v2
        from rescue import layout
        disk = layout(128)
        disk.put(ESP + LENGTH, snapshot_v2([(b"Lab", record), *extra]) * 2)
        path = self.base/"guest.vdi"
        disk.write(path)
        return path

    def test_guest_plans(self):
        source = self.guest(b"MS5VM001 2 1024 install 65536",
                            (b"Archive", b"MS5VM001 1 512 fixed 2"),
                            (b"Thin", b"MS5VM001 1 512 dynamic 8"),
                            (b"notes", b"private text"), (b"Bad", b"MS5VM001 1 512 fixed 0"))
        before = source.read_bytes()
        result = self.call("guest-plans", source)
        self.assertEqual([p["name"] for p in result["plans"]], ["Archive", "Lab", "Thin"])
        self.assertEqual(result["rejected"], ["Bad"])
        self.assertNotIn("notes", json.dumps(result))
        self.assertEqual(result["totals"], dict(capacity_bytes=65546*vdi.BLOCK,
                         initial_bytes=9*vdi.BLOCK, maximum_bytes=65552*vdi.BLOCK, initial_shortfall_bytes=0))
        for plan in result["plans"]:
            self.assertEqual(plan["issues"], [])
            preview = self.call("import-profile", source, plan["name"])
            self.assertEqual(preview["machine"]["disk"]["file_bytes"], plan["initial_bytes"])
            self.assertEqual(preview["source"]["generation"], result["generation"])
        self.assertFalse((self.root/"machines.json").exists())
        self.assertEqual(source.read_bytes(), before)
        with vdi.locked(source), self.assertRaises(OSError):
            self.call("guest-plans", source)

    def test_selected_guest_budget(self):
        source = self.guest(b"MS5VM001 2 1024 install 65536",
                            (b"Archive", b"MS5VM001 1 512 fixed 2"),
                            (b"Thin", b"MS5VM001 2 512 dynamic 8"),
                            (b"Bad", b"MS5VM001 invalid"))
        original = source.read_bytes()
        with patch("machine.limits", side_effect=[(4, 8192), (2, 1151)]) as limits, \
                patch("machine.disk_usage") as usage, patch("machine.optical") as optical:
            usage.return_value.free = 8*vdi.BLOCK
            result = self.call("guest-plans", source, "--select", "Thin", "--select", "Archive")
            limits.assert_called_with(available=True)
            optical.assert_not_called()
        self.assertEqual([p["name"] for p in result["plans"]], ["Archive", "Thin"])
        self.assertEqual(result["rejected"], [])
        self.assertTrue(all(not p["issues"] for p in result["plans"]))
        self.assertEqual(result["budget"], dict(
            cpus=dict(required=3, available=2, remaining=0, shortfall=1),
            ram_mib=dict(required=1024, available=1023, remaining=0, shortfall=1),
            total_ram_mib=dict(required=2304, available=2303, remaining=0, shortfall=1),
            initial_bytes=dict(required=6*vdi.BLOCK, available=8*vdi.BLOCK,
                               remaining=2*vdi.BLOCK, shortfall=0),
            maximum_bytes=dict(required=14*vdi.BLOCK, available=8*vdi.BLOCK,
                               remaining=0, shortfall=6*vdi.BLOCK)))
        self.assertEqual(source.read_bytes(), original)
        self.assertFalse((self.root/"machines.json").exists())

    def test_guest_budget_invalid_selection(self):
        source = self.guest(b"MS5VM001 1 512 fixed 4", (b"Bad", b"MS5VM001 invalid"),
                            (b"Other", b"ordinary text"))
        for name, error in (("Lab", "duplicate"), ("lab", "absent"), ("Bad", "invalid"),
                            ("Other", "invalid"), ("Missing", "absent")):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, error):
                self.call("guest-plans", source, "--select", "Lab", "--select", name)

    def test_guest_budget_single_and_empty(self):
        source = self.guest(b"MS5VM001 4 8192 dynamic 8")
        budget = self.call("guest-plans", source, "--select", "Lab")["budget"]
        self.assertEqual(budget["ram_mib"], dict(required=8192, available=8192, remaining=0, shortfall=0))
        self.assertEqual(budget["cpus"]["remaining"], 0)
        with patch("machine.limits", return_value=(1, -12)):
            empty = machine.guest_plans(self.base, {}, dict(source_uuid="test", selected=1), {})
        self.assertEqual(empty["budget"]["ram_mib"], dict(required=0, available=0, remaining=0, shortfall=0))

    def test_group_video_reserve_exceeds_available_memory(self):
        with patch("machine.limits", return_value=(4, -640)):
            plans = [dict(cpus=1, ram_mib=512)]*2
            result = machine.compute_budget(plans)
            self.assertEqual(result["ram_mib"]["available"], 0)
            self.assertEqual(result["total_ram_mib"],
                             dict(required=2304, available=512, remaining=0, shortfall=1792))
            self.assertEqual(machine.compute_budget([])["total_ram_mib"]["required"], 0)

    def test_guest_plans_host_limits(self):
        self.call("create", "lab", "--disk", self.disk)
        source = self.guest(b"MS5VM001 5 512 fixed 3", (b"Big", b"MS5VM001 1 9000 dynamic 4"),
                            (b"Setup", b"MS5VM001 2 1024 install 65536"),
                            (b"setup", b"MS5VM001 2 1024 install 65536"))
        before = (self.root/"machines.json").read_bytes()
        with patch("machine.disk_usage") as usage, patch("machine.optical", side_effect=OSError) as iso:
            usage.return_value.free = 3*vdi.BLOCK
            result = self.call("guest-plans", source)
            iso.assert_called_once()
        issues = {p["name"]: p["issues"] for p in result["plans"]}
        self.assertEqual(issues["Lab"], ["machine name already registered",
                          "choose between 1 and 4 vCPUs", "free at least 5 MiB for this disk"])
        self.assertEqual(issues["Big"], ["choose between 512 and 8192 MiB of guest RAM"])
        self.assertEqual(issues["Setup"], ["rebuild the installer before importing"])
        self.assertEqual(issues["setup"], issues["Setup"])
        self.assertEqual(result["name_conflicts"], [["Setup", "setup"]])
        self.assertEqual(result["totals"]["initial_shortfall_bytes"], 10*vdi.BLOCK)
        self.assertEqual((self.root/"machines.json").read_bytes(), before)

    def test_diskless_creation(self):
        args = ("create", "Demo", "--diskless")
        with self.assertRaisesRegex(ValueError, "require --iso"):
            self.call(*args)
        with self.assertRaisesRegex(ValueError, "attach"):
            self.call(*args, "--iso", self.iso, "--boot-first", "disk")
        profile = self.call(*args, "--iso", self.iso, "--boot-next", "iso")
        self.assertIsNone(profile["disk"])
        self.assertEqual(profile["boot_order"], ["iso"])
        self.assertEqual(self.call("check-group", "Demo")["volumes"], [])
        self.assertFalse(list(self.root.rglob("*.vdi")))
        self.assertIsNotNone(self.call("configure", "Demo", "--disk", self.disk)["disk"])

    def test_live_import(self):
        source = self.guest(b"MS5VM001 1 1024 live 0", (b"Other", b"MS5VM001 1 512 fixed 3"))
        plans = self.call("guest-plans", source)
        self.assertEqual(plans["totals"]["initial_bytes"], 5*vdi.BLOCK)
        self.assertEqual(plans["totals"]["maximum_bytes"], 5*vdi.BLOCK)
        plan, = self.call("guest-plans", source, "--select", "Lab")["plans"]
        self.assertEqual(plan["capacity_bytes"], 0)
        self.assertIn("--iso", plan["issues"][0])
        args = ("import-profile", source, "Lab")
        with self.assertRaisesRegex(ValueError, "require --iso"):
            self.call(*args)
        args += ("--iso", self.iso)
        with self.assertRaisesRegex(ValueError, "cannot attach"):
            self.call(*args, "--disk-id", "unused")
        with self.assertRaisesRegex(ValueError, "attach"):
            self.call(*args, "--boot-next", "disk")
        review = self.call(*args)
        self.iso.write_bytes(b"x" + self.iso.read_bytes()[1:])
        with self.assertRaisesRegex(ValueError, "changed"):
            self.call(*args, "--confirm", review["confirmation"])
        self.assertFalse(self.call("list"))
        profile = self.call(*args, "--confirm", self.call(*args)["confirmation"])
        self.assertIsNone(profile["disk"])
        self.assertTrue(profile["iso"]["read_only"])
        self.assertFalse(list(self.root.rglob("*.vdi")))

    def test_live_size(self):
        for value in (b"live 1", b"live 00", b"fixed 0", b"dynamic 0", b"install 0"):
            with self.assertRaises(ValueError):
                machine.decode_plan(b"MS5VM001 1 512 " + value)

    def test_guest_blank_disks(self):
        for mode in ("fixed", "dynamic"):
            source = self.guest(f"MS5VM001 3 1024 {mode} 4".encode())
            before = source.read_bytes()
            args = ("import-profile", source, "Lab")
            review = self.call(*args)
            self.assertFalse(review["saved"])
            self.assertFalse(Path(review["machine"]["disk"]["path"]).exists())
            self.assertFalse(self.call("list"))
            profile = self.call(*args, "--confirm", review["confirmation"])
            self.assertEqual((profile["cpus"], profile["ram_mib"]), (3, 1024))
            self.assertEqual(profile["disk"]["format"], mode)
            self.assertEqual(profile["disk"]["capacity_bytes"], 4*vdi.BLOCK)
            self.assertFalse(profile["devices"]["network"])
            self.assertIsNone(profile["iso"])
            with self.assertRaisesRegex(ValueError, "already registered"):
                self.call(*args)
            self.call("unregister", "Lab")
            self.assertEqual(source.read_bytes(), before)

    def test_guest_reuse_and_rename(self):
        from hashlib import sha256
        self.call("create", "Lab", "--disk", self.disk)
        for kind in ("fixed", "dynamic"):
            with self.subTest(kind=kind):
                source = self.guest(f"MS5VM001 1 512 {kind} 3".encode())
                original = source.read_bytes()
                disk = self.call("create-disk", "--format", kind, "--size-mib", "3")
                path = Path(disk["path"])
                vdi.write_sector(path, 6143, b"x"*512)
                before = path.read_bytes()
                action = ("import-profile", source, "Lab", "--disk-id", disk["uuid"])
                with self.assertRaisesRegex(ValueError, "already registered"):
                    self.call(*action)
                args = (*action, "--host-name", "My guest")
                inventory = self.call("disks")
                with patch("machine.disk_usage", side_effect=AssertionError("new disk planned")):
                    review = self.call(*args)
                    self.assertEqual(review["source"]["name"], "Lab")
                    self.assertEqual(review["reuse"]["sha256"], sha256(before).hexdigest())
                    self.assertEqual(self.call("disks"), inventory)
                    machine = self.call(*args, "--confirm", review["confirmation"])
                self.assertEqual(machine["name"], "My guest")
                self.assertEqual(machine["disk"]["uuid"], disk["uuid"])
                self.assertEqual(self.call("check", machine["id"])["machine"], machine)
                with self.assertRaisesRegex(ValueError, "already attached"):
                    self.call(*action, "--host-name", "Another")
                self.call("unregister", machine["id"])
                self.assertEqual(self.call("disks"), inventory)
                self.assertEqual(source.read_bytes(), original)
                self.assertEqual(path.read_bytes(), before)

    def test_guest_reuse_review_binding(self):
        source = self.guest(b"MS5VM001 1 512 dynamic 3")
        first, second = [self.call("create-disk", "--size-mib", "3") for _ in range(2)]
        action = ("import-profile", source, "Lab")
        args = (*action, "--disk-id", first["uuid"])
        token = self.call(*args)["confirmation"]
        for changed in (action, (*action, "--disk-id", second["uuid"]), (*args, "--host-name", "Other")):
            with self.assertRaisesRegex(ValueError, "review"):
                self.call(*changed, "--confirm", token)
        path = Path(first["path"])
        vdi.write_sector(path, 1, b"a"*512)
        token = self.call(*args)["confirmation"]
        vdi.write_sector(path, 1, b"b"*512)
        with self.assertRaisesRegex(ValueError, "review"):
            self.call(*args, "--confirm", token)
        with vdi.locked(path), self.assertRaises(OSError):
            self.call(*args)
        self.assertEqual(self.call("list"), [])
        self.assertEqual(len(self.call("disks")), 2)

    def test_guest_reuse_constraints(self):
        disk = self.call("create-disk", "--size-mib", "3")
        for settings in ("fixed 3", "dynamic 4", "install 65536"):
            source = self.guest(f"MS5VM001 1 512 {settings}".encode())
            with self.assertRaisesRegex(ValueError, "matching|fresh target"):
                self.call("import-profile", source, "Lab", "--disk-id", disk["uuid"])
        source = self.guest(b"MS5VM001 1 512 dynamic 128")
        clone = self.call("clone-disk", "--disk", source)
        with self.assertRaisesRegex(ValueError, "own boot disk"):
            self.call("import-profile", clone["path"], "Lab", "--disk-id", clone["uuid"])
        target = self.call("create", "Installer", "--install-ms5")["disk"]
        self.call("unregister", "Installer")
        source = self.guest(b"MS5VM001 1 512 dynamic 65536")
        with self.assertRaisesRegex(ValueError, "prepared installer"):
            self.call("import-profile", source, "Lab", "--disk-id", target["uuid"])
        self.assertFalse(self.call("list"))

    def test_guest_iso_import(self):
        for kind, first in (("fixed", "iso"), ("dynamic", "disk")):
            with self.subTest(kind=kind):
                source = self.guest(f"MS5VM001 1 512 {kind} 3".encode())
                original = source.read_bytes(), self.iso.read_bytes()
                args = ("import-profile", source, "Lab", "--iso", self.iso, "--boot-first", first)
                if kind == "dynamic":
                    disk = self.call("create-disk", "--size-mib", "3")
                    args += ("--disk-id", disk["uuid"])
                review = self.call(*args)
                expected = review["machine"]
                self.assertEqual(expected["boot_order"][0], first)
                self.assertEqual(expected["iso"], machine.optical(self.iso))
                self.assertFalse(self.call("list"))
                saved = self.call(*args, "--confirm", review["confirmation"])
                self.assertEqual(saved["iso"], expected["iso"])
                self.assertEqual(saved["boot_order"], expected["boot_order"])
                self.assertEqual(self.call("check", "Lab")["machine"], saved)
                if kind == "dynamic":
                    self.assertEqual(saved["disk"]["uuid"], disk["uuid"])
                self.call("configure", "Lab", "--eject")
                self.assertEqual(self.call("check", "Lab")["effective_boot_order"], ["disk"])
                self.call("unregister", "Lab")
                self.assertEqual((source.read_bytes(), self.iso.read_bytes()), original)

    def test_guest_iso_confirmation(self):
        source = self.guest(b"MS5VM001 1 512 dynamic 4")
        action = ("import-profile", source, "Lab")
        args = (*action, "--iso", self.iso)
        review = self.call(*args)
        self.assertEqual(review["machine"]["boot_order"], ["iso", "disk"])
        other = self.base/"copy.iso"
        other.write_bytes(self.iso.read_bytes())
        for changed in (action, (*action, "--iso", other), (*args, "--boot-first", "disk")):
            with self.assertRaisesRegex(ValueError, "review"):
                self.call(*changed, "--confirm", review["confirmation"])
        with self.iso.open("r+b") as stream:
            stream.write(b"changed")
        with self.assertRaisesRegex(ValueError, "review"):
            self.call(*args, "--confirm", review["confirmation"])
        self.iso.write_bytes(b"invalid")
        with self.assertRaisesRegex(ValueError, "ISO 9660"):
            self.call(*args)
        with self.assertRaisesRegex(ValueError, "attach"):
            self.call(*action, "--boot-first", "iso")
        self.guest(b"MS5VM001 1 512 install 65536")
        for override in (("--iso", other), ("--boot-first", "disk")):
            with self.assertRaisesRegex(ValueError, "installer plans"):
                self.call(*action, *override)
        self.assertFalse(self.call("list"))
        self.assertFalse(self.call("disks"))

    def test_one_time_new_disk(self):
        args = ("create", "Lab", "--size-mib", "3", "--iso", self.iso, "--boot-next", "disk")
        review = self.call(*args, "--review")
        self.assertEqual(review["next_medium"], "disk")
        self.assertEqual(review["effective_boot_order"], ["disk", "iso"])
        self.assertEqual(review["machine"]["boot_order"], ["iso", "disk"])
        self.assertFalse(self.call("disks"))
        self.assertFalse(self.call("list"))
        item = self.call(*args)
        self.assertEqual(item["boot_next"]["identity"], item["disk"]["uuid"])
        self.assertEqual(item["boot_next"]["path"], item["disk"]["path"])
        self.assertEqual(self.call("check", "Lab")["machine"], item)
        self.assertEqual(self.call("consume-boot", "Lab")["effective_boot_order"], ["disk", "iso"])
        self.assertEqual(self.call("check", "Lab")["effective_boot_order"], ["iso", "disk"])

    def test_one_time_guest_import(self):
        source = self.guest(b"MS5VM001 1 512 dynamic 3")
        disk = self.call("create-disk", "--size-mib", "3")
        action = ("import-profile", source, "Lab", "--disk-id", disk["uuid"], "--iso", self.iso)
        args = (*action, "--boot-next", "disk")
        review = self.call(*args)
        self.assertEqual(review["effective_boot_order"], ["disk", "iso"])
        for changed in (action, (*action, "--boot-next", "iso"), (*args, "--boot-first", "disk")):
            with self.assertRaisesRegex(ValueError, "review"):
                self.call(*changed, "--confirm", review["confirmation"])
        self.assertFalse(self.call("list"))
        saved = self.call(*args, "--confirm", review["confirmation"])
        self.assertEqual(saved["boot_next"]["identity"], disk["uuid"])
        self.assertEqual(self.call("consume-boot", "Lab")["effective_boot_order"], ["disk", "iso"])
        self.assertEqual(self.call("check", "Lab")["effective_boot_order"], ["iso", "disk"])

    def test_one_time_installer_creation(self):
        args = ("create", "Lab", "--install-ms5", "--boot-first", "disk", "--boot-next", "iso")
        review = self.call(*args, "--review")
        self.assertEqual(review["effective_boot_order"], ["iso", "disk"])
        self.assertEqual(review["machine"]["boot_order"], ["disk", "iso"])
        self.assertFalse(self.call("disks"))
        item = self.call(*args)
        self.assertEqual(item["boot_next"]["identity"], item["iso"]["sha256"])
        self.assertEqual(self.call("consume-boot", "Lab")["effective_boot_order"], ["iso", "disk"])
        self.assertEqual(self.call("check", "Lab")["effective_boot_order"], ["disk", "iso"])

    def test_one_time_reject_missing_or_conflicting_media(self):
        source = self.guest(b"MS5VM001 1 512 install 65536")
        for args in (("create", "Lab", "--boot-next", "iso"),
                     ("create", "Lab", "--install-ms5", "--boot-next", "disk"),
                     ("import-profile", source, "Lab", "--boot-next", "disk")):
            with self.assertRaises(ValueError):
                self.call(*args)
        self.assertFalse(self.call("list"))
        self.assertFalse(self.call("disks"))

    def test_guest_install_review(self):
        source = self.guest(b"MS5VM001 2 1024 install 65536")
        args = ("import-profile", source, "Lab")
        review = self.call(*args)
        self.assertEqual(review["machine"]["boot_order"], ["iso", "disk"])
        self.assertEqual(review["machine"]["iso"],
                         self.call("create", "Lab", "--install-ms5", "--review")["machine"]["iso"])
        with self.assertRaisesRegex(ValueError, "review"):
            self.call(*args, "--confirm", "wrong")
        self.guest(b"MS5VM001 2 1024 fixed 4")
        with self.assertRaisesRegex(ValueError, "review"):
            self.call(*args, "--confirm", review["confirmation"])
        self.assertFalse(self.call("list"))
        self.assertFalse(self.call("disks"))

    def test_guest_review_tracks_snapshot_generation_and_deletion(self):
        from build import ESP, LENGTH, snapshot_v2
        from struct import pack_into
        from zlib import crc32

        record = b"MS5VM001 1 512 dynamic 4"
        source = self.guest(record)
        args = ("import-profile", source, "Lab")
        token = self.call(*args)["confirmation"]
        # Advance one copy without changing the plan or the VDI identity.
        newer = bytearray(snapshot_v2([(b"Lab", record)]))
        pack_into("<I", newer, 8, 1)
        pack_into("<I", newer, 508, crc32(newer[:508] + newer[512:]))
        vdi.write_sector(source, ESP + LENGTH, bytes(newer[:512]))
        with self.assertRaisesRegex(ValueError, "review"):
            self.call(*args, "--confirm", token)
        self.assertEqual(self.call(*args)["source"]["generation"], 1)
        # A deleted plan must not be resurrected from the older valid copy.
        newer[512:1024] = bytes(512)
        pack_into("<I", newer, 508, crc32(newer[:508] + newer[512:]))
        vdi.write_sector(source, ESP + LENGTH + 1, bytes(512))
        vdi.write_sector(source, ESP + LENGTH, bytes(newer[:512]))
        with self.assertRaisesRegex(ValueError, "absent"):
            self.call(*args)
        self.assertEqual(self.call("guest-plans", source)["plans"], [])

    def test_guest_rejects_invalid_records_and_unavailable_resources(self):
        for data in ("02 512 fixed 4", "1 512 install 4", "2 512 fixed 262145",
                     "2 512 dynamic 2 --iso x", "1 512 ../iso 4", "5 512 fixed 4",
                     "1 32768 dynamic 4", "1 511 fixed 4", "1 512 fixed 0"):
            with self.subTest(data=data), self.assertRaises(ValueError):
                self.call("import-profile", self.guest(b"MS5VM001 "+data.encode()), "Lab")
        source = self.guest(b"MS5VM001 2 512 dynamic 4")
        with vdi.locked(source), self.assertRaises((OSError, ValueError)):
            self.call("import-profile", source, "Lab")
        self.assertFalse(self.call("disks"))

    def test_standalone_disks_without_vm_resources(self):
        with patch("machine.limits", side_effect=AssertionError("unexpected VM resource probe")):
            for kind, count in (("fixed", 4), ("dynamic", 0)):
                args = ("create-disk", "--format", kind, "--size-mib", 4)
                plan = self.call(*args, "--review")
                self.assertFalse(plan["saved"])
                self.assertEqual(plan["disk"]["file_bytes"], vdi.DATA + count*vdi.BLOCK)
                self.assertFalse(Path(plan["disk"]["path"]).exists())
                disk = self.call(*args)
                self.assertEqual(disk["allocated_blocks"], count)
                self.assertEqual(disk["capacity_bytes"], 4*vdi.BLOCK)
                self.assertEqual(vdi.read_sector(Path(disk["path"]), 8191), bytes(512))
                copy = self.call("clone-disk", "--disk-id", disk["uuid"])
                self.assertEqual(copy["format"], kind)
                self.assertNotEqual(copy["uuid"], disk["uuid"])
        self.assertFalse(self.call("list"))
        self.assertEqual(len(self.call("disks")), 4)
        self.assertTrue(all(not d["attached_to"] for d in self.call("disks")))
        profile = self.call("create", "New", "--disk-id", copy["uuid"])
        self.assertEqual(profile["disk"], copy)

    def test_disk_space_growth_and_clone_estimate(self):
        for kind in ("fixed", "dynamic"):
            with self.subTest(kind=kind):
                disk = self.call("create-disk", "--size-mib", 4, "--format", kind)
                path = Path(disk["path"])
                action = ("disk-space", disk["uuid"])
                # Map the last logical block first and leave a mapped zero block.
                vdi.write_sector(path, 8191, b"z"*512)
                vdi.write_sector(path, 2048, bytes(512))
                before = path.read_bytes()
                with patch("vdi.Image.read", side_effect=AssertionError("unexpected block scan")):
                    summary = self.call(*action)
                self.assertNotIn("dynamic_clone_bytes", summary)
                self.assertEqual(summary["file_bytes"], len(before))
                self.assertEqual(summary["capacity_bytes"], 4*vdi.BLOCK)
                self.assertEqual(summary["remaining_growth_bytes"], 0 if kind == "fixed" else 2*vdi.BLOCK)
                self.assertEqual(summary["host_allocated_bytes"], self.call("disks")[-1]["host_allocated_bytes"])
                if os.name == "nt" or hasattr(path.stat(), "st_blocks"):
                    self.assertGreater(summary["host_allocated_bytes"], 0)
                scan = self.call(*action, "--scan")
                standalone = vdi.inspect_disk(path, scan=True)
                for key in ("free_blocks", "explicit_zero_blocks", "mapped_zero_blocks", "nonzero_blocks",
                            "host_allocated_bytes", "remaining_growth_bytes", "compact_savings_bytes"):
                    self.assertEqual(scan[key], standalone[key])
                self.assertEqual(scan["mapped_zero_blocks"], 3 if kind == "fixed" else 1)
                self.assertEqual(scan["dynamic_clone_bytes"], vdi.DATA + vdi.BLOCK)
                copy = self.call("clone-disk", "--disk-id", disk["uuid"], "--format", "dynamic")
                self.assertEqual(Path(copy["path"]).stat().st_size, scan["dynamic_clone_bytes"])
                self.assertEqual(path.read_bytes(), before)

    def test_disk_space_shortfalls(self):
        disk = self.call("create-disk", "--size-mib", 65536)
        action = ("disk-space", disk["uuid"], "--scan")
        with patch("vdi.disk_usage") as usage, patch("vdi.host_allocation", return_value=None):
            usage.return_value.free = vdi.DATA - 1
            info = self.call(*action)
            self.assertIsNone(info["host_allocated_bytes"])
            self.assertEqual(info["growth_shortfall_bytes"], disk["capacity_bytes"] - vdi.DATA + 1)
            self.assertEqual(info["clone_shortfall_bytes"], 1)
            usage.return_value.free = disk["capacity_bytes"]
            info = self.call(*action)
            self.assertEqual(info["growth_shortfall_bytes"], 0)
            self.assertEqual(info["clone_shortfall_bytes"], 0)

    def test_compare_managed_growth(self):
        a = self.call("create-disk", "--size-mib", 2)
        b = self.call("clone-disk", "--disk-id", a["uuid"], "--size-mib", 4)
        args = ("compare-disks", a["uuid"], b["uuid"])
        with self.assertRaisesRegex(ValueError, "equal virtual"):
            self.call(*args)
        action = (*args, "--verify-growth")
        self.assertTrue(self.call(*action)["growth_verified"])
        path = Path(b["path"])
        vdi.write_sector(path, 8191, b"x"*512)
        report = self.call(*action)
        self.assertFalse(report["growth_verified"])
        self.assertEqual(report["nonzero_added_sectors"], 1)
        self.assertEqual(report["changed_original_sectors"], 0)
        with vdi.locked(path), self.assertRaises(OSError):
            self.call(*action)
        interrupt_write(path, 1)
        with self.assertRaisesRegex(ValueError, "journal"):
            self.call(*action)

    def test_compare_managed_disks(self):
        a = self.call("create-disk", "--size-mib", 3)
        b = self.call("clone-disk", "--disk-id", a["uuid"], "--format", "fixed")
        action = ("compare-disks", a["uuid"], b["uuid"])
        self.assertTrue(self.call(*action)["equal"])
        with self.assertRaisesRegex(ValueError, "larger second"):
            self.call(*action, "--verify-growth")
        with self.assertRaisesRegex(ValueError, "distinct"):
            self.call("compare-disks", a["uuid"], a["uuid"])
        with self.assertRaisesRegex(ValueError, "manager-owned"):
            self.call("compare-disks", a["uuid"], "missing")
        path = Path(b["path"])
        with vdi.locked(path), self.assertRaises(OSError):
            self.call(*action)
        vdi.write_sector(Path(a["path"]), 5, b"x"*512)
        self.assertEqual(self.call(*action)["ranges"], [dict(first_sector=5, sector_count=1)])
        interrupt_write(path, 1)
        before = path.read_bytes()
        with self.assertRaisesRegex(ValueError, "journal"):
            self.call(*action)
        self.assertEqual(path.read_bytes(), before)
        path.rename(self.base/"other.vdi")
        vdi.create(path, 3, True)
        with self.assertRaises(ValueError):
            self.call(*action)

    def test_disk_space_rejects_unsafe_sources(self):
        disk = self.call("create-disk", "--size-mib", 3)
        path = Path(disk["path"])
        action = ("disk-space", disk["uuid"], "--scan")
        with vdi.locked(path), self.assertRaises(OSError):
            self.call(*action)
        interrupt_write(path, 1)
        before = path.read_bytes()
        with self.assertRaisesRegex(ValueError, "journal"):
            self.call(*action)
        self.assertEqual(path.read_bytes(), before)
        path.rename(self.base/"other.vdi")
        vdi.create(path, 3)
        with self.assertRaises(ValueError):
            self.call(*action)

    def test_grow_clone(self):
        vdi.write_sector(self.disk, 6143, b"a"*512)
        original = self.disk.read_bytes()
        args = ("clone-disk", "--disk", self.disk, "--format", "fixed")
        with self.assertRaisesRegex(ValueError, "clone capacity"):
            self.call(*args, "--size-mib", 2)
        plan = self.call(*args, "--size-mib", 4, "--review")
        self.assertFalse(self.call("disks"))
        fixed = self.call(*args, "--size-mib", 4)
        self.assertEqual(fixed["file_bytes"], plan["disk"]["file_bytes"])
        self.assertEqual(fixed["allocated_blocks"], 4)
        sparse = self.call("clone-disk", "--disk-id", fixed["uuid"], "--size-mib", 5,
                           "--format", "dynamic")
        self.assertEqual(sparse["allocated_blocks"], 1)
        self.call("create", "Lab", "--disk-id", sparse["uuid"], "--cpus", 1, "--ram-mib", 512)
        request = ("clone-profile", "Lab", "Copy", "--size-mib", 6)
        preview = self.call(*request, "--review")
        self.assertEqual(preview["machine"]["disk"]["capacity_bytes"], 6*vdi.BLOCK)
        self.call(*request)
        for name, size in (("Lab", 5), ("Copy", 6)):
            disk = self.call("check", name)["machine"]["disk"]
            self.assertEqual(disk["capacity_bytes"], size*vdi.BLOCK)
            self.assertEqual(vdi.read_sector(Path(disk["path"]), 6143), b"a"*512)
            self.assertEqual(vdi.read_sector(Path(disk["path"]), size*2048-1), bytes(512))
        self.assertEqual(self.disk.read_bytes(), original)

    def test_clone_conversion_and_independence(self):
        # Allocate the final logical block first, including an allocated
        # all-zero block and a nonzero block at both ends of the image.
        vdi.write_sector(self.disk, 6143, b"b"*512)
        vdi.write_sector(self.disk, 2048, bytes(512))
        vdi.write_sector(self.disk, 0, b"a"*512)
        before = self.disk.read_bytes()
        args = ("clone-disk", "--disk", self.disk)
        plan = self.call(*args, "--review")
        self.assertEqual(plan["clone_source"]["allocated_blocks"], 3)
        self.assertEqual(plan["disk"]["allocated_blocks"], 2)
        self.assertFalse(self.call("disks"))
        fixed = self.call(*args, "--format", "fixed")
        dynamic = self.call("clone-disk", "--disk-id", fixed["uuid"], "--format", "dynamic")
        self.assertEqual(dynamic["file_bytes"], plan["disk"]["file_bytes"])
        for disk in (fixed, dynamic):
            with vdi.locked(self.disk) as source, vdi.locked(Path(disk["path"])) as dest:
                original, clone = vdi.parse(source), vdi.parse(dest)
                self.assertNotEqual(original.disk_id, clone.disk_id)
                for index in range(3):
                    self.assertEqual(original.read(source, index), clone.read(dest, index))
        vdi.write_sector(Path(dynamic["path"]), 0, b"c"*512)
        self.assertEqual(vdi.read_sector(Path(fixed["path"]), 0), b"a"*512)
        self.assertEqual(self.disk.read_bytes(), before)

    def test_disk_only_refusal(self):
        for size in (0, vdi.MAX_BLOCKS+1):
            with self.assertRaises(ValueError):
                self.call("create-disk", "--size-mib", size)
        args = ("clone-disk", "--disk", self.disk)
        with patch("machine.disk_usage") as usage:
            usage.return_value.free = vdi.DATA
            with self.assertRaisesRegex(ValueError, "free at least 5 MiB"):
                self.call(*args, "--format", "fixed")
        with vdi.locked(self.disk), self.assertRaises(OSError):
            self.call(*args)
        with self.disk.open("r+b") as stream:
            stream.seek(vdi.LOG)
            stream.write(b"torn")
        before = self.disk.read_bytes()
        with self.assertRaisesRegex(ValueError, "journal"):
            self.call(*args)
        self.assertEqual(self.disk.read_bytes(), before)
        self.assertFalse(self.call("disks"))
        self.assertFalse(self.call("list"))

    def orphan(self, kind="dynamic", point="before-intent"):
        interrupt_manager(self.root, point, "clone-disk", "--disk", self.disk, "--format", kind)
        entry, = self.call("staging")
        self.assertEqual(entry["status"], "unverified")
        self.assertEqual(self.call("disks"), [])
        return Path(entry["path"]), ("salvage-disk", entry["folder"])

    def test_salvage_scratch_interruption(self):
        vdi.write_sector(self.disk, 6143, b"s"*512)
        original = self.disk.read_bytes()
        for kind in ("dynamic", "fixed"):
            for point in ("mid-write", "before-link", "after-link", "after-unlink"):
                with self.subTest(kind=kind, point=point):
                    self.root = self.base/kind/point
                    if point in ("mid-write", "before-link"):
                        interrupt_manager(self.root, point, "clone-disk", "--disk", self.disk, "--format", kind)
                        entry, = self.call("staging")
                        self.assertEqual(entry["status"], "unavailable")
                        scratch, = self.root.glob(".ms5-stage-*/.ms5-vdi-*/disk.tmp")
                        before = scratch.read_bytes()
                        with self.assertRaises(ValueError):
                            self.call("salvage-disk", entry["folder"])
                        self.assertEqual(scratch.read_bytes(), before)
                        self.assertEqual(self.call("disks"), [])
                    else:
                        path, action = self.orphan(kind, point)
                        before = path.read_bytes()
                        review = self.call(*action)
                        copy = self.call(*action, "--confirm", review["confirmation"])
                        self.assertEqual(copy["format"], kind)
                        self.assertEqual(vdi.read_sector(Path(copy["path"]), 6143), b"s"*512)
                        self.assertEqual(path.read_bytes(), before)
                        self.assertEqual(path.stat().st_nlink, 2 if point == "after-link" else 1)
                    self.assertEqual(self.disk.read_bytes(), original)

    def test_salvage_scratch_identity(self):
        path, action = self.orphan(point="after-link")
        scratch, = path.parent.glob(".ms5-vdi-*/disk.tmp")
        token = self.call(*action)["confirmation"]
        extra = scratch.parent/"extra"
        extra.touch()
        with self.assertRaises(ValueError):
            self.call(*action)
        extra.unlink()
        with vdi.locked(path), self.assertRaises(OSError):
            self.call(*action)
        (self.base/"third.vdi").hardlink_to(path)
        with self.assertRaises(ValueError):
            self.call(*action)
        scratch.unlink()
        scratch.write_bytes(path.read_bytes())
        with self.assertRaises(ValueError):
            self.call(*action)
        scratch.unlink()
        (self.base/"third.vdi").unlink()
        with self.assertRaisesRegex(ValueError, "changed"):
            self.call(*action, "--confirm", token)
        self.assertEqual(self.call("disks"), [])

    def test_salvage_before_intent(self):
        vdi.write_sector(self.disk, 6143, b"m"*512)
        for kind in ("dynamic", "fixed"):
            with self.subTest(kind=kind):
                self.root = self.base/kind
                path, action = self.orphan(kind)
                before = path.read_bytes()
                review = self.call(*action)
                self.assertFalse(review["saved"])
                self.assertFalse((self.root/"machines.json").exists())
                with self.assertRaisesRegex(ValueError, "confirmation"):
                    self.call(*action, "--confirm", "wrong")
                copy = self.call(*action, "--confirm", review["confirmation"])
                self.assertNotEqual(copy["uuid"], review["clone_source"]["uuid"])
                self.assertEqual(copy["format"], kind)
                self.assertEqual(self.call("disks")[0]["attached_to"], [])
                self.assertEqual(self.call("list"), [])
                target = Path(copy["path"])
                self.assertEqual(vdi.read_sector(target, 6143), b"m"*512)
                vdi.write_sector(target, 6143, bytes(512))
                self.assertEqual(path.read_bytes(), before)
                self.assertEqual(vdi.read_sector(self.disk, 6143), b"m"*512)

    def test_salvage_review_binds_identity_and_bytes(self):
        path, action = self.orphan("fixed")
        token = self.call(*action)["confirmation"]
        vdi.write_sector(path, 1, b"x"*512)
        with self.assertRaisesRegex(ValueError, "changed"):
            self.call(*action, "--confirm", token)
        token = self.call(*action)["confirmation"]
        original = self.base/"original.vdi"
        path.rename(original)
        path.write_bytes(original.read_bytes())
        with self.assertRaisesRegex(ValueError, "changed"):
            self.call(*action, "--confirm", token)
        with vdi.locked(path), self.assertRaises(OSError):
            self.call(*action)
        (self.base/"alias.vdi").hardlink_to(path)
        with self.assertRaisesRegex(ValueError, "aliases"):
            self.call(*action)
        self.assertEqual(self.call("disks"), [])

    def test_salvage_rejects_incomplete_and_registered_stages(self):
        registry, state, path = self.staged_fixture()
        self.assertEqual(self.call("staging"), [])
        with self.assertRaisesRegex(ValueError, "registered"):
            self.call("salvage-disk", path.parent.name)
        with self.assertRaisesRegex(ValueError, "directory"):
            self.call("salvage-disk", "../outside")
        folder = self.root/".ms5-stage-abcdefgh"
        folder.mkdir()
        scratch = folder/".ms5-vdi-12345678"
        scratch.mkdir()
        (scratch/"disk.tmp").write_bytes(b"partial")
        self.assertEqual(self.call("staging")[0]["status"], "unavailable")
        with self.assertRaisesRegex(ValueError, "completed"):
            self.call("salvage-disk", folder.name)
        self.assertEqual((scratch/"disk.tmp").read_bytes(), b"partial")
        self.assertEqual(len(self.call("disks")), 1)

    def test_salvage_rejects_registered_uuid_and_pending_writes(self):
        path, action = self.orphan()
        owned = self.call("create-disk", "--size-mib", "3")
        path.write_bytes(Path(owned["path"]).read_bytes())
        with self.assertRaisesRegex(ValueError, "registered media"):
            self.call(*action)
        path.write_bytes(self.disk.read_bytes())
        with path.open("r+b") as stream:
            stream.seek(vdi.LOG)
            stream.write(b"pending")
        before = path.read_bytes()
        with self.assertRaises(ValueError):
            self.call(*action)
        self.assertEqual(path.read_bytes(), before)
        self.assertEqual([entry["uuid"] for entry in self.call("disks")], [owned["uuid"]])

    def test_clone_profile_isolates_disk_firmware_and_boot_override(self):
        vdi.write_sector(self.disk, 42, b"m"*512)
        original = self.call("create", "Lab", "--disk", self.disk, "--cpus", 1, "--ram-mib", 768,
                             "--iso", self.iso, "--boot-first", "disk", "--boot-next", "iso")
        self.call("firmware", "Lab", original["id"], "Marker", "--set", "ab")
        action = ("clone-profile", original["id"], "Copy", "--format", "fixed")
        preview = self.call(*action, "--review")
        self.assertFalse(preview["saved"])
        self.assertFalse(Path(preview["machine"]["disk"]["path"]).exists())
        self.assertEqual(self.call("list"), [original])
        copy = self.call(*action)
        self.assertNotEqual(copy["id"], original["id"])
        for field in ("iso", "boot_order", "cpus", "ram_mib", "devices"):
            self.assertEqual(copy[field], original[field])
        self.assertNotIn("boot_next", copy)
        self.assertEqual(self.call("firmware", "Copy")["variables"], [])
        self.assertEqual(self.call("check", "Copy")["effective_boot_order"], ["disk", "iso"])
        self.assertEqual(self.call("check", "Lab")["effective_boot_order"], ["iso", "disk"])
        path = Path(copy["disk"]["path"])
        self.assertEqual(copy["disk"]["format"], "fixed")
        self.assertNotEqual(copy["disk"]["uuid"], original["disk"]["uuid"])
        self.assertTrue(vdi.compare(self.disk, path)["equal"])
        vdi.write_sector(path, 42, bytes(512))
        self.assertEqual(vdi.read_sector(self.disk, 42), b"m"*512)
        self.assertEqual(self.call("show", "Lab"), original)

    def test_clone_profile_diskless_and_changed_iso(self):
        live = self.call("create", "Live", "--diskless", "--iso", self.iso)
        with self.assertRaisesRegex(ValueError, "diskless"):
            self.call("clone-profile", "Live", "Copy", "--format", "dynamic")
        with self.assertRaisesRegex(ValueError, "diskless"):
            self.call("clone-profile", "Live", "Copy", "--size-mib", 8)
        copy = self.call("clone-profile", "live", "Copy")
        self.assertIsNone(copy["disk"])
        self.assertEqual(copy["iso"], live["iso"])
        self.assertEqual(self.call("disks"), [])
        self.iso.write_bytes(self.iso.read_bytes() + bytes(2048))
        with self.assertRaisesRegex(ValueError, "ISO changed"):
            self.call("clone-profile", "Live", "Another")

    def test_clone_profile_refusals_preserve_source(self):
        original = self.call("create", "Lab", "--disk", self.disk)
        with self.assertRaisesRegex(ValueError, "registered"):
            self.call("clone-profile", "Lab", "lab")
        with vdi.locked(self.disk), self.assertRaises(OSError):
            self.call("clone-profile", "Lab", "Locked")
        vdi.write_sector(self.disk, 0, b"MS5NEW01" + bytes(504))
        with self.assertRaisesRegex(ValueError, "prepared target"):
            self.call("clone-profile", "Lab", "Prepared")
        other = self.base/"other.vdi"
        vdi.create(other, 3)
        self.disk.write_bytes(other.read_bytes())
        with self.assertRaisesRegex(ValueError, "identity"):
            self.call("clone-profile", "Lab", "Replaced")
        self.assertEqual(self.call("list"), [original])
        self.assertEqual(self.call("disks"), [])

    def test_clone_profile_interrupted_publication(self):
        original = self.call("create", "Lab", "--disk", self.disk, "--cpus", 1, "--ram-mib", 512)
        interrupt_manager(self.root, "before-final", "clone-profile", "Lab", "Copy")
        recovered, = self.call("disks")
        self.assertEqual(recovered["format"], "dynamic")
        self.assertTrue(vdi.compare(self.disk, Path(recovered["path"]))["equal"])
        self.assertEqual(self.call("list"), [original])

    def test_interrupted_standalone_clone(self):
        vdi.write_sector(self.disk, 42, b"m"*512)
        before = self.disk.read_bytes()
        interrupt_manager(self.root, "intent", "clone-disk", "--disk", self.disk, "--format", "fixed")
        recovered, = self.call("disks")
        self.assertTrue(recovered["recovered_from_staging"])
        self.assertEqual(vdi.read_sector(Path(recovered["path"]), 42), b"m"*512)
        self.assertFalse(self.call("list"))
        self.assertEqual(self.disk.read_bytes(), before)

    def test_interrupt_creation(self):
        for kind in ("--size-mib", "--fixed-mib"):
            for point in ("intent", "before-final", "committed"):
                with self.subTest(kind=kind, point=point):
                    self.root = self.base/(kind+point)
                    interrupt_manager(self.root, point, "create", "Guest", kind, "2", "--cpus", "1", "--ram-mib", "512")
                    disks = self.call("disks")
                    self.assertEqual(disks, self.call("disks"))
                    self.assertEqual(len(self.call("list")), int(point == "committed"))
                    self.assertEqual(len(disks), 1)
                    self.assertEqual(disks[0].get("recovered_from_staging", False), point == "intent")
                    self.assertEqual(disks[0]["status"], "available")
                    self.assertEqual(disks[0]["attached_to"], ["Guest"] if point == "committed" else [])
                    if point != "committed":
                        self.call("create", "Recovered", "--disk-id", disks[0]["uuid"])
                        self.assertEqual(self.call("check", "Recovered")["machine"]["disk"]["uuid"],
                                         disks[0]["uuid"])

    def test_publication_collision_does_not_claim_another_disk(self):
        interrupt_manager(self.root, "intent", "create", "New", "--size-mib", "1", "--cpus", "1", "--ram-mib", "512")
        registry = self.root/"machines.json"
        state = json.loads(registry.read_text())
        key = state["pending_disk"]["uuid"]
        path = Path(state["managed_disks"][key]["path"])
        path.write_bytes(self.disk.read_bytes())
        recovered, = self.call("disks")
        self.assertTrue(recovered["recovered_from_staging"])
        self.assertNotEqual(path, Path(recovered["path"]))
        self.assertEqual(path.read_bytes(), self.disk.read_bytes())
        self.assertNotIn("pending_disk", json.loads(registry.read_text()))

    def staged_fixture(self):
        interrupt_manager(self.root, "intent", "create", "Guest", "--fixed-mib", "1",
                          "--cpus", "1", "--ram-mib", "512")
        registry = self.root/"machines.json"
        state = json.loads(registry.read_text())
        pending = state["pending_disk"]
        target = Path(state["managed_disks"][pending["uuid"]]["path"])
        return registry, state, self.root/pending["folder"]/target.name

    def test_staged_content_change_and_retry(self):
        registry, state, path = self.staged_fixture()
        before = path.read_bytes()
        with path.open("r+b") as out:
            out.seek(-1, 2)
            out.write(b"x")
        with self.assertRaisesRegex(ValueError, "contents changed"):
            self.call("disks")
        self.assertEqual(json.loads(registry.read_text()), state)
        self.assertEqual(path.read_bytes(), before[:-1]+b"x")
        path.write_bytes(before)
        with patch("machine.os.replace", side_effect=OSError("no space")), self.assertRaises(OSError):
            self.call("disks")
        self.assertEqual(json.loads(registry.read_text()), state)
        self.assertEqual(Path(self.call("disks")[0]["path"]), path)
        self.assertEqual(path.read_bytes(), before)

    def test_staged_identity_alias_and_lock(self):
        registry, state, path = self.staged_fixture()
        with vdi.locked(path), self.assertRaises(OSError):
            self.call("disks")
        alias = self.base/"alias.vdi"
        os.link(path, alias)
        with self.assertRaisesRegex(ValueError, "other links"):
            self.call("disks")
        path.unlink()
        path.write_bytes(alias.read_bytes())
        with self.assertRaisesRegex(ValueError, "identity"):
            self.call("disks")
        self.assertEqual(json.loads(registry.read_text()), state)
        self.assertEqual(alias.read_bytes(), path.read_bytes())

    def test_staged_path_validation_and_legacy_intent(self):
        registry, state, path = self.staged_fixture()
        pending = state["pending_disk"]
        for bad in ("../outside", ".ms5-stage-abcdefgh/..", str(self.base), None):
            pending["folder"] = bad
            registry.write_text(json.dumps(state))
            with self.assertRaisesRegex(ValueError, "staging directory"):
                self.call("list")
        # Older records have no binding to any particular staged file.
        del pending["folder"], pending["sha256"]
        registry.write_text(json.dumps(state))
        self.assertEqual(self.call("disks"), [])
        self.assertTrue(path.exists())

    def test_recovery_refuses_bad_intent_and_live_references(self):
        disk = self.call("create", "Guest", "--size-mib", 1)["disk"]
        path = Path(disk["path"])
        before = path.read_bytes()
        registry = self.root/"machines.json"
        state = json.loads(registry.read_text())
        for pending in (None, {}, {"action": "unknown", "uuid": disk["uuid"]},
                        {"action": "remove", "uuid": disk["uuid"]}):
            state["pending_disk"] = pending
            registry.write_text(json.dumps(state))
            with self.assertRaises(ValueError):
                self.call("list")
            self.assertEqual(json.loads(registry.read_text()), state)
            self.assertEqual(path.read_bytes(), before)

    @unittest.skipUnless(os.name == "nt", "Windows handle disposal")
    def test_recovery_keeps_replacement_after_disposition(self):
        disk = self.call("create", "Guest", "--size-mib", 1)["disk"]
        self.call("unregister", "Guest")
        action = ("delete-disk", disk["uuid"])
        token = self.call(*action)["confirmation"]
        interrupt_manager(self.root, "before-final", *action, "--confirm", token)
        path = Path(disk["path"])
        self.assertFalse(path.exists())
        path.write_bytes(self.disk.read_bytes())
        self.assertEqual(self.call("disks")[0]["status"], "unavailable")
        with self.assertRaises(ValueError):
            self.call(*action, "--confirm", token)
        self.assertEqual(path.read_bytes(), self.disk.read_bytes())

    @unittest.skipUnless(os.name == "nt", "Windows handle disposal")
    def test_interrupt_removal(self):
        iso = self.iso.read_bytes()
        for kind in ("--size-mib", "--fixed-mib"):
            for point in ("intent", "marked", "before-final", "committed"):
                with self.subTest(kind=kind, point=point):
                    self.root = self.base/(kind+point)
                    kept = self.call("create", "Keep", "--size-mib", 1)
                    control = Path(kept["disk"]["path"])
                    original = control.read_bytes()
                    disk = self.call("create", "Guest", kind, 2, "--iso", self.iso)["disk"]
                    self.call("unregister", "Guest")
                    path = Path(disk["path"])
                    before = path.read_bytes()
                    action = ("delete-disk", disk["uuid"])
                    confirm = (*action, "--confirm", self.call(*action)["confirmation"])
                    interrupt_manager(self.root, point, *confirm)
                    disks = self.call("disks")
                    self.assertEqual(disks, self.call("disks"))
                    self.assertEqual(self.call("list"), [kept])
                    self.assertEqual(control.read_bytes(), original)
                    self.assertEqual(self.iso.read_bytes(), iso)
                    if point == "intent":
                        self.assertEqual(len(disks), 2)
                        with self.assertRaisesRegex(ValueError, "confirmation"):
                            self.call(*confirm)
                        self.assertEqual(path.read_bytes(), before)
                    else:
                        self.assertFalse(path.exists())
                        self.assertEqual([d["uuid"] for d in disks], [kept["disk"]["uuid"]])

    @unittest.skipUnless(os.name == "nt", "Windows handle disposal")
    def test_registry_write_failure_before_and_after_removal(self):
        disk = self.call("create", "Guest", "--size-mib", 1)["disk"]
        self.call("unregister", "Guest")
        path = Path(disk["path"])
        action = ("delete-disk", disk["uuid"])
        confirm = (*action, "--confirm", self.call(*action)["confirmation"])
        with patch("machine.os.replace", side_effect=OSError("intent failure")), self.assertRaises(OSError):
            self.call(*confirm)
        self.assertTrue(path.exists())
        replace = os.replace

        def fail_final(stage, target):
            if not path.exists():
                raise OSError("final failure")
            replace(stage, target)

        with patch("machine.os.replace", side_effect=fail_final), self.assertRaisesRegex(OSError, "reopen"):
            self.call(*confirm)
        self.assertFalse(path.exists())
        self.assertEqual(self.call("disks"), [])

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

    def test_managed_recovery_after_interrupted_writes(self):
        for kind in ("--fixed-mib", "--size-mib"):
            with self.subTest(kind=kind):
                self.root = self.base/kind
                disk = self.call("create", "Lab", kind, 3)["disk"]
                path = Path(disk["path"])
                action = ("recover-disk", disk["uuid"])
                vdi.write_sector(path, 1, b"A"*512)
                interrupt_write(path, 2)
                before = path.read_bytes()
                entry, = self.call("disks")
                self.assertEqual(entry["status"], "recovery_required")
                self.assertEqual(entry["file_bytes"], len(before))
                self.assertEqual(entry["pending_sector"], 2050)
                with self.assertRaisesRegex(ValueError, "journal"):
                    self.call("check", "Lab")
                review = self.call(*action)
                self.assertFalse(review["recovered"])
                self.assertEqual(review["disk"]["attached_to"], ["Lab"])
                with self.assertRaisesRegex(ValueError, "confirmation"):
                    self.call(*action, "--confirm", "wrong")
                self.assertEqual(path.read_bytes(), before)
                confirm = (*action, "--confirm", review["confirmation"])
                result = self.call(*confirm)
                self.assertTrue(result["recovered"])
                self.assertEqual(result["sector"], 2050)
                self.assertEqual(vdi.read_sector(path, 2050), b"M"*512)
                self.assertEqual(vdi.read_sector(path, 1), b"A"*512)
                self.assertEqual(self.call("check", "Lab")["machine"]["disk"]["uuid"], disk["uuid"])
                self.assertEqual(self.call("disks")[0]["status"], "available")
                self.assertNotIn("confirmation", self.call(*action))
                with self.assertRaisesRegex(ValueError, "no pending"):
                    self.call(*confirm)

    def test_managed_recovery_storage_failure(self):
        disk = self.call("create-disk", "--size-mib", 3)
        path = Path(disk["path"])
        interrupt_write(path, 1)
        action = ("recover-disk", disk["uuid"])
        token = self.call(*action)["confirmation"]
        with patch("vdi.flush", side_effect=OSError("storage full")), self.assertRaises(OSError):
            self.call(*action, "--confirm", token)
        retry = self.call(*action)
        self.assertEqual(retry["disk"]["pending_sector"], 2050)
        with self.assertRaisesRegex(ValueError, "confirmation"):
            self.call(*action, "--confirm", token)
        self.call(*action, "--confirm", retry["confirmation"])
        self.assertEqual(vdi.read_sector(path, 2050), b"M"*512)

    def test_managed_recovery_rejects_replacement_and_bad_journal(self):
        disk = self.call("create-disk", "--size-mib", 3)
        path = Path(disk["path"])
        interrupt_write(path, 1)
        action = ("recover-disk", disk["uuid"])
        confirm = (*action, "--confirm", self.call(*action)["confirmation"])
        with vdi.locked(path), self.assertRaises(OSError):
            self.call(*confirm)
        original = self.base/"original.vdi"
        path.rename(original)
        path.write_bytes(original.read_bytes())
        with self.assertRaisesRegex(ValueError, "identity"):
            self.call(*confirm)
        self.assertEqual(path.read_bytes(), original.read_bytes())
        original.replace(path)
        alias = self.base/"alias.vdi"
        alias.hardlink_to(path)
        with self.assertRaisesRegex(ValueError, "hard links"):
            self.call(*confirm)
        alias.unlink()
        with path.open("r+b") as stream:
            stream.seek(vdi.LOG)
            stream.write(b"broken")
        before = path.read_bytes()
        self.assertEqual(self.call("disks")[0]["status"], "unavailable")
        with self.assertRaisesRegex(ValueError, "journal"):
            self.call(*confirm)
        self.assertEqual(path.read_bytes(), before)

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

    def interrupted(self):
        from struct import iter_unpack
        profile = self.call("create", "Source", "--install-ms5")
        disk = profile["disk"]
        path = Path(disk["path"])
        plan = dict(iter_unpack("<Q512s", (machine.OUT/"installer/plan.bin").read_bytes()))
        vdi.write_sector(path, 2048, plan[2048])
        return disk, path, plan

    def test_resume_clone_preserves_source_and_unplanned_data(self):
        from prepare_target import inspect_target
        disk, path, plan = self.interrupted()
        vdi.write_sector(path, 1000, b"u"*512)
        original = path.read_bytes()
        args = ("create", "Copy", "--resume-from", path, disk["target_id"])
        review = self.call(*args, "--review")
        self.assertEqual(review["clone_source"], inspect_target(path))
        self.assertEqual(len(self.call("disks")), 1)
        self.assertFalse(Path(review["machine"]["disk"]["path"]).exists())
        profile = self.call(*args)
        copy = profile["disk"]
        target = Path(copy["path"])
        self.assertEqual(copy["file_bytes"], review["machine"]["disk"]["file_bytes"])
        self.assertNotEqual(copy["uuid"], disk["uuid"])
        self.assertNotEqual(copy["target_id"], disk["target_id"])
        self.assertEqual(inspect_target(target)["target_id"], copy["target_id"])
        self.assertEqual(vdi.read_sector(target, 1000), b"u"*512)
        self.assertEqual(vdi.read_sector(target, 2048), plan[2048])
        self.assertEqual(profile, self.call("check", "Copy")["machine"])
        self.assertEqual(profile["boot_order"], ["iso", "disk"])
        vdi.write_sector(target, 2048, bytes(512))
        self.assertEqual(path.read_bytes(), original)

    def test_resume_requires_current_id_and_matching_partial_data(self):
        disk, path, plan = self.interrupted()
        args = ("create", "Copy", "--resume-from", path)
        label = disk["target_id"]
        with self.assertRaisesRegex(ValueError, "ID changed"):
            self.call(*args, "wrong")
        with vdi.locked(path), self.assertRaises((ValueError, OSError)):
            self.call(*args, label)
        self.call(*args, label, "--review")
        for lba, data in ((2048, plan[2048][:256]+bytes(256)), (2048, bytes(512)), (0, plan[0])):
            vdi.write_sector(path, lba, data)
            before = path.read_bytes()
            with self.assertRaisesRegex(ValueError, "interrupted"):
                self.call(*args, label)
            self.assertEqual(path.read_bytes(), before)
        self.assertEqual(len(self.call("list")), 1)
        self.assertEqual(len(self.call("disks")), 1)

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

    def test_firmware_per_machine_and_vendor(self):
        first = self.call("create", "Lab", "--disk", self.disk, "--iso", self.iso)
        second = self.call("create", "Other", "--size-mib", "1")
        vendor = "8b52bf56-0eee-4406-a9e6-fd6456bea623"
        key = ("firmware", "Lab", vendor, "Test")
        other = ("firmware", "Lab", second["id"], "Test")
        before = self.disk.read_bytes()
        self.call(*key, "--set", "AB00ff")
        self.call(*other, "--set", "01")
        self.assertEqual(self.call("firmware", "Other")["variables"], [])
        with self.assertRaisesRegex(ValueError, "absent"):
            self.call("firmware", "Other", vendor, "Test")
        with self.assertRaisesRegex(ValueError, "absent"):
            self.call("firmware", "Lab", vendor, "test")
        self.call("configure", "Lab", "--boot-next", "disk")
        self.call("consume-boot", "Lab")
        self.assertEqual(self.call("firmware", first["id"], vendor.upper(), "Test")["value"], "ab00ff")
        self.assertEqual(self.call("firmware", "Lab")["used_bytes"], 4)
        for args in [("list",), ("check", "Lab"), ("show", "Lab"), ("firmware", "Lab")]:
            self.assertNotIn('"ab00ff"', json.dumps(self.call(*args)))
        self.assertTrue(self.call(*key, "--delete")["deleted"])
        self.assertEqual(self.call(*other)["value"], "01")
        self.call("unregister", "Lab")
        self.call("create", "Lab", "--disk", self.disk)
        self.assertEqual(self.call("firmware", "Lab")["variables"], [])
        self.assertEqual(self.disk.read_bytes(), before)

    def test_firmware_limits(self):
        vendor = self.call("create", "Lab", "--disk", self.disk)["id"]
        base = ("firmware", "Lab", vendor)
        for name, data in [("A", ""), ("B", "1"), ("C", "ff 00"), ("D", "ff"*4097),
                           ("X"*65, "00"), ("A:B", "00")]:
            with self.assertRaises(ValueError):
                self.call(*base, name, "--set", data)
        with self.assertRaises(ValueError):
            self.call("firmware", "Lab", "--delete")
        for n in range(8):
            self.call(*base, str(n), "--set", "55"*4096)
        with self.assertRaisesRegex(ValueError, "quota"):
            self.call(*base, "more", "--set", "00")
        self.assertEqual(self.call("firmware", "Lab")["used_bytes"], 32768)
        self.call(*base, "0", "--set", "aa")
        with patch("firmware.MAX_VARIABLES", 8):
            with self.assertRaisesRegex(ValueError, "count"):
                self.call(*base, "more", "--set", "00")
        self.call(*base, "1", "--delete")
        self.assertEqual(self.call(*base, "more", "--set", "00")["used_bytes"], 6*4096+2)

    def test_firmware_interrupted_update(self):
        vendor = self.call("create", "Lab", "--disk", self.disk)["id"]
        key = ("firmware", "Lab", vendor, "Marker")
        self.call(*key, "--set", "01")
        interrupt_manager(self.root, "before-final", *key, "--set", "02")
        self.assertEqual(self.call(*key)["value"], "01")
        interrupt_manager(self.root, "committed", *key, "--set", "02")
        self.assertEqual(self.call(*key)["value"], "02")
        with patch("machine.os.replace", side_effect=OSError("no space")), self.assertRaises(OSError):
            self.call(*key, "--delete")
        self.assertEqual(self.call(*key)["value"], "02")

    def test_firmware_malformed_registry(self):
        owner = self.call("create", "Lab", "--disk", self.disk)["id"]
        path = self.root/"machines.json"
        doc = json.loads(path.read_bytes())
        for invalid in ([], {"unknown": {}}, {owner: []}, {owner: {owner+":a": "xyz"}}):
            doc["firmware"] = invalid
            path.write_text(json.dumps(doc), encoding="utf8")
            before = path.read_bytes()
            with self.assertRaises(ValueError):
                self.call("unregister", "Lab")
            self.assertEqual(path.read_bytes(), before)

    def test_one_time_boot_isolated_and_consumed_once(self):
        for name in ("Lab", "Other"):
            self.call("create", name, "--size-mib", "1", "--iso", self.iso, "--boot-first", "disk")
        normal, once = ["disk", "iso"], ["iso", "disk"]
        override = ("configure", "Lab", "--boot-next", "iso")
        review = self.call(*override, "--review")["machine"]
        self.assertEqual(review["boot_next"]["medium"], "iso")
        self.assertEqual(self.call("check", "Lab")["effective_boot_order"], normal)
        profile = self.call(*override)
        self.call("configure", "Lab", "--ram-mib", "1024")
        self.assertEqual(self.call("check", profile["id"])["effective_boot_order"], once)
        self.assertEqual(self.call("consume-boot", "Other")["effective_boot_order"], normal)
        plan = self.call("consume-boot", "Lab")
        self.assertEqual(plan["effective_boot_order"], once)
        self.assertEqual(plan["machine"]["boot_order"], normal)
        self.assertNotIn("boot_next", plan["machine"])
        self.assertFalse(plan["execution_available"])
        self.assertEqual(self.call("consume-boot", "Lab")["effective_boot_order"], normal)

    def test_one_time_boot_interrupted_commit(self):
        self.call("create", "Lab", "--disk", self.disk, "--iso", self.iso,
                  "--cpus", "1", "--ram-mib", "512")
        self.call("configure", "Lab", "--boot-next", "disk")
        interrupt_manager(self.root, "before-final", "consume-boot", "Lab")
        self.assertEqual(self.call("check", "Lab")["effective_boot_order"], ["disk", "iso"])
        interrupt_manager(self.root, "committed", "consume-boot", "Lab")
        self.assertEqual(self.call("check", "Lab")["effective_boot_order"], ["iso", "disk"])

    def test_failed_handoff_preserves_one_time_boot(self):
        self.call("create", "Lab", "--disk", self.disk, "--iso", self.iso)
        saved = self.call("configure", "Lab", "--boot-next", "disk")
        with vdi.locked(self.disk), self.assertRaises(OSError):
            self.call("consume-boot", "Lab")
        with patch("machine.limits", return_value=(1, 512)), self.assertRaises(ValueError):
            self.call("consume-boot", "Lab")
        with patch("machine.os.replace", side_effect=OSError("no space")), self.assertRaises(OSError):
            self.call("consume-boot", "Lab")
        self.assertEqual(self.call("show", "Lab"), saved)
        self.assertEqual(self.call("consume-boot", "Lab")["effective_boot_order"], ["disk", "iso"])

    def test_one_time_boot_media_changes(self):
        self.call("create", "Lab", "--disk", self.disk)
        with self.assertRaisesRegex(ValueError, "attach"):
            self.call("configure", "Lab", "--boot-next", "iso")
        saved = self.call("configure", "Lab", "--iso", self.iso, "--boot-next", "iso")
        self.iso.write_bytes(self.iso.read_bytes() + bytes(2048))
        with self.assertRaisesRegex(ValueError, "ISO changed"):
            self.call("consume-boot", "Lab")
        self.assertEqual(self.call("show", "Lab"), saved)
        self.assertNotIn("boot_next", self.call("configure", "Lab", "--iso", self.iso))
        self.call("configure", "Lab", "--boot-next", "disk")
        self.assertNotIn("boot_next", self.call("configure", "Lab", "--detach-disk"))
        self.call("configure", "Lab", "--boot-next", "iso")
        self.assertNotIn("boot_next", self.call("configure", "Lab", "--boot-next", "clear"))

    def test_invalid_one_time_boot_binding(self):
        profile = self.call("create", "Lab", "--disk", self.disk)
        self.call("configure", "Lab", "--boot-next", "disk")
        path = self.root/"machines.json"
        doc = json.loads(path.read_bytes())
        doc["machines"][profile["id"]]["boot_next"]["identity"] = "different"
        path.write_text(json.dumps(doc), encoding="utf8")
        with self.assertRaisesRegex(ValueError, "binding"):
            self.call("check", "Lab")

    def test_check_group_shared_volume_and_boot_override(self):
        first = self.call("create", "One", "--disk", self.disk, "--iso", self.iso,
                          "--boot-next", "disk", "--cpus", 3)
        second = self.call("create", "Two", "--size-mib", 5)
        registry = self.root/"machines.json"
        original = registry.read_bytes()
        vdi.write_sector(self.disk, 0, b"x"*512)
        with patch("machine.disk_usage") as usage:
            usage.return_value.free = 6*vdi.BLOCK
            result = self.call("check-group", first["id"], "two")
            usage.assert_called_once()
        self.assertFalse(result["execution_available"])
        self.assertEqual(result["budget"]["cpus"]["shortfall"], 1)
        self.assertEqual(result["budget"]["ram_mib"]["shortfall"], 128)
        self.assertEqual(result["budget"]["total_ram_mib"],
                         dict(required=9472, available=9344, remaining=0, shortfall=128))
        self.assertEqual(result["volumes"], [dict(disks=[first["disk"]["uuid"], second["disk"]["uuid"]],
            growth_bytes=dict(required=7*vdi.BLOCK, available=6*vdi.BLOCK,
                              remaining=0, shortfall=vdi.BLOCK))])
        checked, other = result["machines"]
        self.assertEqual(checked["disk"]["allocated_blocks"], 1)
        self.assertEqual(checked["effective_boot_order"], ["disk", "iso"])
        self.assertEqual(checked["boot_order"], ["iso", "disk"])
        self.assertEqual(other["effective_boot_order"], ["disk"])
        self.assertEqual(registry.read_bytes(), original)
        self.assertEqual(self.call("show", "One")["boot_next"], first["boot_next"])

    def test_check_group_selection_and_media(self):
        item = self.call("create", "Work", "--disk", self.disk, "--iso", self.iso)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.call("check-group", item["id"], "WORK")
        with self.assertRaisesRegex(ValueError, "select one"):
            self.call("check-group", "Work", "absent")
        self.call("configure", "Work", "--detach-disk")
        self.assertEqual(self.call("check-group", "Work")["volumes"], [])
        with self.iso.open("r+b") as stream:
            stream.write(b"changed")
        with self.assertRaisesRegex(ValueError, "Work: ISO changed"):
            self.call("check-group", "Work")
        self.call("create", "Empty", "--disk", self.disk)
        self.call("configure", "Empty", "--detach-disk")
        with self.assertRaisesRegex(ValueError, "Empty: attach"):
            self.call("check-group", "Empty")

    def test_check_group_lock_lifetime(self):
        self.call("create", "One", "--disk", self.disk)
        other = self.call("create", "Two", "--fixed-mib", 2)
        path = Path(other["disk"]["path"])
        with vdi.locked(path), self.assertRaisesRegex(OSError, "Two"):
            self.call("check-group", "One", "Two")
        with vdi.locked(self.disk):
            pass

        def sample(available):
            self.assertTrue(available)
            for disk in (self.disk, path):
                with self.assertRaises(OSError), vdi.locked(disk):
                    pass
            return 4, 8192

        with patch("machine.limits", side_effect=sample):
            result = self.call("check-group", "One", "Two")
        self.assertEqual(result["volumes"][0]["growth_bytes"]["required"], 3*vdi.BLOCK)
        with vdi.locked(self.disk), vdi.locked(path):
            pass

    def test_check_group_independent_volumes(self):
        one = self.call("create", "One", "--disk", self.disk)
        two = self.call("create", "Two", "--size-mib", 5)
        doc = dict(machines={m["id"]: m for m in (one, two)}, managed_disks={})
        # Simulate different devices independently of the host's mount layout.
        with self.disk.open("rb") as stream, patch("machine.verify_media", return_value=(stream, None)), \
                patch("machine.os.fstat") as info, \
                patch("machine.disk_usage") as usage:
            info.side_effect = [SimpleNamespace(st_dev=1), SimpleNamespace(st_dev=2)]
            usage.side_effect = [SimpleNamespace(free=10*vdi.BLOCK), SimpleNamespace(free=2*vdi.BLOCK)]
            result = machine.check_group(doc, None, ["One", "Two"])
        first, second = result["volumes"]
        self.assertEqual(first["growth_bytes"]["remaining"], 7*vdi.BLOCK)
        self.assertEqual(second["growth_bytes"]["shortfall"], 3*vdi.BLOCK)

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

    def test_rename_preserves_registry_identity_media_and_boot_next(self):
        original = self.call("create", "Lab", "--size-mib", 3, "--iso", self.iso,
                             "--boot-first", "disk", "--boot-next", "iso")
        key = original["id"]
        self.call("firmware", key, key, "Label", "--set", "ff")
        disk = Path(original["disk"]["path"])
        before = disk.read_bytes(), self.iso.read_bytes()
        registry = self.root/"machines.json"
        saved = registry.read_bytes()
        change = ("configure", key, "--rename", "  Project One  ")
        review = self.call(*change, "--review")
        self.assertEqual(review["machine"], dict(original, name="Project One"))
        self.assertEqual(review["effective_boot_order"], ["iso", "disk"])
        self.assertEqual(registry.read_bytes(), saved)
        self.assertEqual(self.call(*change), review["machine"])
        self.assertEqual(self.call("show", key), self.call("show", "project ONE"))
        with self.assertRaises(ValueError):
            self.call("show", "Lab")
        self.assertEqual(self.call("firmware", "Project One", key, "Label")["value"], "ff")
        self.assertEqual(self.call("disks")[0]["attached_to"], ["Project One"])
        self.assertEqual(self.call("consume-boot", key)["effective_boot_order"], ["iso", "disk"])
        self.assertEqual(self.call("check", "Project One")["effective_boot_order"], ["disk", "iso"])
        self.assertEqual(before, (disk.read_bytes(), self.iso.read_bytes()))

    def test_rename_validates_names_and_combined_configuration(self):
        lab = self.call("create", "Lab", "--disk", self.disk)
        other = self.call("create", "Straße", "--diskless", "--iso", self.iso)
        for name in (" ", "x"*81, "a\nb", "STRASSE", lab["id"], other["id"].upper()):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.call("configure", "Lab", "--rename", name, "--cpus", 1)
        with self.assertRaises(ValueError):
            self.call("configure", "Lab", "--rename", "Next", "--cpus", 0)
        with vdi.locked(self.disk), self.assertRaises(OSError):
            self.call("configure", "Lab", "--rename", "Next")
        self.assertEqual(self.call("show", lab["id"]), lab)
        changed = self.call("configure", "Lab", "--rename", "LAB", "--cpus", 1)
        self.assertEqual(changed, dict(lab, name="LAB", cpus=1))
        self.assertEqual(self.call("show", "lab"), changed)

    def test_rename_interrupted_commit(self):
        original = self.call("create", "Lab", "--diskless", "--iso", self.iso)
        change = ("configure", "Lab", "--rename", "Live", "--ram-mib", "1024")
        interrupt_manager(self.root, "before-final", *change)
        self.assertEqual(self.call("list"), [original])
        interrupt_manager(self.root, "committed", *change)
        self.assertEqual(self.call("list"), [dict(original, name="Live", ram_mib=1024)])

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
