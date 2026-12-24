"""Check the layout assumptions used to install bootstrap page permissions."""
from struct import pack_into, unpack_from
import os
import re
import subprocess
import sys
from unicodedata import normalize
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from migrate import migrate, root_offset
from build import Disk, ESP, LENGTH, SNAPSHOT, snapshot_v2
from zlib import crc32

from build import DESKTOP_BASE, HOME, OUT, PROGRAMS, audit, desktop_image, identity, source_files, toolchain, user_image


class VmCapabilities(unittest.TestCase):
    def test_serial_diagnostic(self):
        rustc, _ = toolchain()
        with TemporaryDirectory() as folder:
            exe = Path(folder)/"vm_serial.exe"
            subprocess.run([rustc, "--edition=2021", "-Dwarnings", "--test",
                            OUT.parent/"boot/vm_serial.rs", "-o", exe], check=True)
            subprocess.run([exe], check=True, timeout=30)

    def test_cpu_feature_reports(self):
        rustc, _ = toolchain()
        with TemporaryDirectory() as folder:
            exe = Path(folder)/"vm_caps.exe"
            subprocess.run([rustc, "--edition=2021", "-Dwarnings", "--test",
                            OUT.parent/"boot/vm_caps.rs", "-o", exe], check=True)
            subprocess.run([exe], check=True, timeout=30)


class DesktopImage(unittest.TestCase):
    def test_packed_segments_match_the_linked_image(self):
        payload = (OUT/"desktop.exe").read_bytes()
        packed = desktop_image(payload)
        self.assertEqual(packed, (OUT/"desktop.bin").read_bytes())
        magic, entry, count = unpack_from("<8sII", packed)
        self.assertEqual(magic, b"MS5GUI01")
        segments = [unpack_from("<IIII", packed, 16+16*i) for i in range(count)]
        # Code comes first and is never writable. Nothing else can run.
        self.assertEqual([s[3] for s in segments], [1, *(2 if s[3] == 2 else 0 for s in segments[1:])])
        self.assertTrue(segments[0][0] <= entry < segments[0][0] + 4096*segments[0][1])
        self.assertEqual(len(packed), 80 + 4096*sum(s[2] for s in segments))
        for rva, mapped, stored, _ in segments:
            self.assertTrue(rva % 4096 == 0 and stored <= mapped)

    def test_unsafe_images_are_rejected(self):
        payload = bytearray((OUT/"desktop.exe").read_bytes())
        pe = unpack_from("<I", payload, 60)[0]
        count = unpack_from("<H", payload, pe+6)[0]
        data = next(s for s in (pe+264+40*i for i in range(count))
                    if unpack_from("<I", payload, s+36)[0] & 0xe0000000 == 0xc0000000)
        changes = {
            "base": (pe+48, "<Q", DESKTOP_BASE+0x10000),
            "imports": (pe+144, "<I", 0x5000),
            "entry": (pe+40, "<I", 0x1ff0000),
            "writable code": (pe+264+36, "<I", 0xe0000020),
            "executable data": (pe+264+40+36, "<I", 0x60000040),
            "overlap": (pe+264+40+12, "<I", 0x1000),
            "extent": (data+8, "<I", 0x7fffffff),
            "file range": (pe+264+20, "<I", len(payload)),
        }
        for name, (at, form, value) in changes.items():
            damaged = bytearray(payload)
            pack_into(form, damaged, at, value)
            with self.subTest(name=name), self.assertRaises(ValueError):
                desktop_image(damaged)

    def test_only_bootable_desktops_embed_it(self):
        for folder, expected in ((".", True), ("live", True), ("installer", True), ("recovery", False)):
            with self.subTest(folder=folder):
                # The installer carries the finished persistent payload.
                found = b"MS5GUI01" in (OUT/folder/"boot.efi").read_bytes()
                self.assertEqual(found, expected)

    def test_host_harness_is_not_an_image_input(self):
        names = source_files()
        self.assertIn("desktop/main.rs", names)
        self.assertIn("desktop/apps/files.rs", names)
        self.assertNotIn("desktop/host.rs", names)


class DesktopEvidence(unittest.TestCase):
    def test_workflow_and_media_are_required(self):
        from hashlib import sha256
        import json
        from evidence import DESKTOP_FRAMES, DESKTOP_STEPS as steps, verify_desktop
        images = {"ms5linux-x86_64.iso": b"iso", "ms5linux-x86_64.vdi": b"vdi"}
        report = {"media": {k: sha256(v).hexdigest() for k, v in images.items()},
                  "frames": [f"frame{i}" for i in range(DESKTOP_FRAMES)]}
        files = {f"build/{k}": v for k, v in images.items()} | {
            "build/desktop.json": json.dumps(report).encode(),
            "build/desktop-main.log": b"".join(steps),
            "build/desktop-start.log": b"MS5 desktop: ready\r\ncat disk.txt\r\nWritten in a window\r\n"
                                       b"check\r\nevery checksum matches\r\n"}
        verify_desktop(files)
        for key, invalid in (("build/ms5linux-x86_64.iso", b"other"),
                             ("build/desktop-main.log", b"".join(steps[:11] + steps[12:])),
                             ("build/desktop-main.log", b"".join(reversed(steps))),
                             ("build/desktop-start.log", b"Written in a window\r\nMS5 desktop: ready\r\n"),
                             ("build/desktop-start.log", b"MS5 desktop: ready\r\nWritten in a window\r\n"),
                             ("build/desktop.json", json.dumps(dict(report, frames=[])).encode())):
            with self.subTest(key=key, invalid=invalid), self.assertRaises(ValueError):
                verify_desktop({**files, key: invalid})


class Terminal(unittest.TestCase):
    def test_language_sheet_grid_and_signs(self):
        """The terminal of the kernel and the desktop, with overflow checks on:
        what the output of programs means, how it changes the sheet of cells,
        how a sheet takes another size, which rows it keeps when they scroll
        away, and how the signs for frames are drawn."""
        rustc, _ = toolchain()
        with TemporaryDirectory() as folder:
            exe = Path(folder)/"terminal.exe"
            subprocess.run([rustc, "--edition=2021", "-Dwarnings", "-Coverflow-checks=yes", "--test",
                            OUT.parent/"tools/check_terminal.rs", "-o", exe], check=True)
            result = subprocess.run([exe], check=True, timeout=120, capture_output=True, text=True)
            passed = re.search(r"test result: ok\. (\d+) passed; 0 failed", result.stdout)
            self.assertTrue(passed and int(passed[1]) >= 32, result.stdout[-600:])


class PowerEvidence(unittest.TestCase):
    def test_installer_sector_evidence(self):
        from evidence import SECTOR_CUTS, verify_sector_cuts
        target = b"a"*16
        prompt = b"Target 64 GiB ID " + target + b"\r\nERASE " + target
        logs = {f"build/install-sector-{n}.log": prompt + f"CUT installer sector {n}\r\n".encode()
                for n in SECTOR_CUTS}
        resume = "build/install-sector-resume.log"
        logs[resume] = prompt + b"MS5 installation verified"
        verify_sector_cuts(logs)
        first = f"build/install-sector-{SECTOR_CUTS[0]}.log"
        for key, invalid in ((first, prompt), (first, logs[first]*2),
                             (first, logs[first] + b"MS5 installation verified"),
                             (resume, logs[resume].replace(target, b"b"*16)),
                             (resume, prompt)):
            with self.subTest(key=key, invalid=invalid), self.assertRaises(ValueError):
                verify_sector_cuts({**logs, key: invalid})

    def test_rollback_generation_and_contents(self):
        from power_test import outcomes
        self.assertEqual(outcomes("rollback-data-flushed", b"new"), ((1, b"new"),))
        self.assertEqual(outcomes("rollback-header-pending", b"new"), ((1, b"new"), (2, b"old")))
        self.assertEqual(outcomes("rollback-header-flushed", b"new"), ((2, b"old"),))
        with self.assertRaises(ValueError):
            outcomes("unrecognized", b"new")

    def test_readback_log_rejection(self):
        from power_test import verify_trial
        cut = (b"ms5> write marker " + b"a"*32 + b"\r\nCUT data-pending\r\n"
               b"CUT data-flushed\r\nFAIL snapshot-data-readback\r\n")
        check = (b"ms5> cat marker\r\nold\r\nms5> df\r\nMS5FS002 disk generation=0 slots used=2 free=30\r\n"
                 b"ms5> cat keep\r\nunchanged\r\nms5> halt\r\nMS5 halted\r\n")
        verify_trial("fault-data", cut, check)
        for bad in (cut.replace(b"data-pending", b"header-pending"), cut.replace(b"FAIL", b"OK")):
            with self.assertRaises(ValueError):
                verify_trial("fault-data", bad, check)
        for bad in (check.replace(b"generation=0", b"generation=1"), check.replace(b"old", b"a"*32),
                    check.replace(b"unchanged", b"changed")):
            with self.assertRaises(ValueError):
                verify_trial("fault-data", cut, bad)


    def test_home_trial_rejects_mixed_states(self):
        from power_test import MOVE, STAGES, outcomes, verify_trial
        token = b"a"*32
        self.assertEqual(outcomes("home-header-pending", token), ((4, b"old"), (5, token)))
        cuts = b"".join(b"CUT home-" + stage.encode() + b"\r\n" for stage in STAGES)
        cut = b"".join(b"~ ms5> write " + line + b"\r\n" + cuts + b"flushed\r\n"
                       for line in (b"Documents/marker.txt old", b"draft.txt " + token))
        cut += b"~ ms5> " + MOVE + b"\r\nCUT home-data-pending\r\n"
        check = (b"~ ms5> cat Documents/marker.txt\r\nold\r\n~ ms5> cat draft.txt\r\n" + token +
                 b"\r\n~ ms5> df\r\nMS5FS003 disk generation=4 items=12\r\nKiB total=1024 free=900\r\n"
                 b"~ ms5> check\r\nevery checksum matches\r\n~ ms5> halt\r\nMS5 halted\r\n")
        verify_trial("home-data-pending", cut, check)
        with self.assertRaises(ValueError):
            verify_trial("home-data-pending", cut.replace(MOVE, b"mv draft.txt other"), check)
        for bad in (check.replace(b"draft.txt\r\n" + token, b"draft.txt\r\nerror: absent"),
                    check.replace(b"marker.txt\r\nold", b"marker.txt\r\n" + token),
                    check.replace(b"generation=4", b"generation=5"), check.replace(b"items=12", b"items=11"),
                    check.replace(b"every checksum matches", b"damaged items=1")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verify_trial("home-data-pending", cut, bad)


class Shutdown(unittest.TestCase):
    def test_unlock_requires_confirmed_poweroff(self):
        from unittest.mock import patch
        from smoke import wait_poweroff
        result = subprocess.CompletedProcess
        with patch("smoke.vbox", side_effect=[
            result([], 1, stderr="The object is not ready (session state: Unlocked)"),
            result([], 0, stdout='VMState="running"'),
            result([], 0, stdout='VMState="poweroff"'),
        ]) as query:
            wait_poweroff("guest")
            self.assertEqual(query.call_count, 3)
        # A query that keeps failing is reported with its reason.
        with patch("smoke.vbox", return_value=result([], 1, stderr="The object is not ready")):
            with patch("smoke.time.monotonic", side_effect=[0, 1, 31]), patch("smoke.time.sleep"):
                with self.assertRaisesRegex(RuntimeError, "The object is not ready"):
                    wait_poweroff("guest")


class Reproduction(unittest.TestCase):
    def test_reference_must_match_every_section(self):
        from copy import deepcopy
        from reproduce import compare_reports
        report = dict(format=3, tools={"host": ["test"]}, inputs={"boot/test.rs": "a"},
                      outputs={"build/test.iso": "b"}, links={"build/test.exe": {"entry": "test"}},
                      dependencies={"build/test.exe": {"files": ["boot/test.rs"]}})
        compare_reports(deepcopy(report), report)
        for section in ("tools", "inputs", "outputs", "links", "dependencies"):
            for change in ("added", "removed", "changed"):
                reference = deepcopy(report)
                entries = reference[section]
                key = next(iter(entries))
                if change == "removed":
                    del entries[key]
                else:
                    entries["extra" if change == "added" else key] = "different"
                with self.subTest(section=section, change=change), self.assertRaisesRegex(ValueError, section):
                    compare_reports(reference, report)
        for invalid in (None, {}, dict(report, format=1), dict(report, format=2), dict(report, format=True)):
            with self.assertRaises(ValueError):
                compare_reports(invalid, report)

    def test_link_inputs_and_entries(self):
        from reproduce import check_symbols, portable_map
        original = portable_map(OUT/"shell.map")
        check_symbols(original, "shell.obj", "shell")
        with self.assertRaisesRegex(ValueError, "missing link entry"):
            check_symbols(original, "shell.obj", "other")
        with self.assertRaisesRegex(ValueError, "unexpected link input"):
            check_symbols(portable_map(OUT/"negative.map"), "boot.obj", "efi_main")
        # Replace only the last static symbol, leaving the public entry intact.
        changed = b"extra.obj".join(original.rsplit(b"shell.obj", 1))
        with self.assertRaisesRegex(ValueError, "unexpected link input"):
            check_symbols(changed, "shell.obj", "shell")

    def test_single_object_relink(self):
        from unittest.mock import patch
        import reproduce
        with TemporaryDirectory() as folder, patch.object(reproduce, "EFI_VARIANTS", {}), \
                patch.object(reproduce, "USER_PROGRAMS", ("calc",)):
            root = Path(folder)
            dest = root/"build"
            dest.mkdir()
            for ext in ("map", "obj", "exe", "bin"):
                (dest/f"calc.{ext}").write_bytes((OUT/f"calc.{ext}").read_bytes())
            linker = toolchain()[1].resolve()
            reference = reproduce.link_inventory(root, linker)
            path = dest/"calc.map"
            lines = path.read_bytes().splitlines()
            lines[2] = b" Timestamp is 00000000 (another local time)"
            path.write_bytes(b"\r\n".join(lines) + b"\r\n")
            self.assertEqual(reproduce.link_inventory(root, linker), reference)
            for ext, error in (("bin", "packed program"), ("exe", "relink"), ("map", "link map")):
                path = dest/f"calc.{ext}"
                original = path.read_bytes()
                with self.subTest(ext=ext), self.assertRaisesRegex(ValueError, error):
                    path.write_bytes(original + b" " if ext != "map" else b"other" + original)
                    reproduce.link_inventory(root, linker)
                path.write_bytes(original)

    def test_dependency_records(self):
        from reproduce import compiler_inputs
        with TemporaryDirectory(prefix="dependency check ") as folder:
            root = Path(folder).resolve()
            allowed = {"boot/main.rs", "build/apps.idx"}
            files = "boot/main.rs boot/../build/apps.idx"
            records = f"test.d: {files}\n\ntest.obj: {files}\nboot/main.rs:\n"
            self.assertEqual(compiler_inputs(records, root, allowed), allowed)
            for bad in ("", records.replace("test.d", "test.obj"),
                        records.replace(files, "boot/main.rs", 1),
                        records.replace(files, "boot/../build/installer/plan.bin"),
                        records.replace(files, "../outside.rs"),
                        records.replace(files, (root/"boot/main.rs").as_posix()),
                        records + "# env-dep:OTHER=value"):
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    compiler_inputs(bad, root, allowed)

    def test_trace_shared_protocol_and_refuse_changed_object(self):
        from reproduce import digest, trace_objects
        files = ["protocol/ms5p/lib.rs", "user/abi.rs", "user/app.rs", "user/ms5p.rs"]
        with TemporaryDirectory(prefix="ms5 trace ") as folder:
            root = Path(folder).resolve()
            for name in files:
                (root/name).parent.mkdir(exist_ok=True, parents=True)
                (root/name).write_bytes((OUT.parent/name).read_bytes())
            link = {"object_sha256": digest(OUT/"ms5p.obj")}
            links = {"build/ms5p.exe": link}
            self.assertEqual(trace_objects(root, files, links)["build/ms5p.exe"]["files"], files)
            with self.assertRaisesRegex(ValueError, "unlisted compiler input"):
                trace_objects(root, files[1:], links)
            link["object_sha256"] = "0"*64
            with self.assertRaisesRegex(ValueError, "recompiled object mismatch"):
                trace_objects(root, files, links)

    def test_verify_tree_rehashes_outputs_and_inputs(self):
        import json
        from hashlib import sha256
        from unittest.mock import patch
        import reproduce
        with TemporaryDirectory() as folder, patch.object(reproduce, "OUTPUTS", {"build/test.iso"}):
            root = Path(folder)
            (root/"build").mkdir()
            image = root/"build/test.iso"
            image.write_bytes(b"image")
            inputs = {"boot/test.rs": b"source"}
            hashes = {"boot/test.rs": sha256(b"source").hexdigest(),
                      "build/test.iso": reproduce.digest(image)}
            lock = {"host": ["test"]}
            (root/"build/manifest.json").write_text(json.dumps(dict(lock, sha256=hashes)))
            reproduce.verify_tree(root, inputs, lock)
            with self.assertRaisesRegex(ValueError, "host versions"):
                reproduce.verify_tree(root, inputs, {"host": ["other"]})
            with self.assertRaisesRegex(ValueError, "boot/test.rs"):
                reproduce.verify_tree(root, {"boot/test.rs": b"changed"}, lock)
            image.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "build/test.iso"):
                reproduce.verify_tree(root, inputs, lock)
            image.unlink()
            with self.assertRaises(FileNotFoundError):
                reproduce.verify_tree(root, inputs, lock)

    def test_tool_mismatch_stops_before_invoking_compiler(self):
        from unittest.mock import patch
        import reproduce
        with patch.object(reproduce, "digest", return_value="wrong"), patch("subprocess.check_output") as run:
            with self.assertRaisesRegex(ValueError, "host binaries"):
                reproduce.check_tools()
            run.assert_not_called()


class Installer(unittest.TestCase):
    def test_each_write_and_flush_failure(self):
        rustc, linker = toolchain()
        with TemporaryDirectory(dir=OUT) as directory:
            obj = Path(directory)/"check.obj"
            exe = Path(directory)/"check.exe"
            subprocess.run([rustc, "--edition=2021", "--emit=obj", "-Cpanic=abort",
                            "-O", "--cfg", "installer", "--cfg", "install_check",
                            OUT.parent/"boot/main.rs", "-o", obj], check=True)
            subprocess.run([linker, "-flavor", "link", "/entry:check", "/subsystem:console",
                            "/nodefaultlib", f"/out:{exe}", obj], check=True)
            # Every write and flush fails in six ways. That took 200 s on a busy
            # host and 580 s on a very busy one, since the installation holds the
            # pictures and the samples.
            subprocess.run([exe], check=True, timeout=1200)

    def test_target_creation_is_exclusive(self):
        from prepare_target import prepare
        from vdi import read_sector, inspect_disk
        with TemporaryDirectory(dir=OUT) as folder:
            path = Path(folder)/"target.vdi"
            label = prepare(path)
            self.assertEqual(inspect_disk(path)["capacity_bytes"], 64 << 30)
            marker = read_sector(path, 0)
            self.assertEqual(marker[:24], b"MS5NEW01" + label.encode())
            self.assertEqual(unpack_from("<I", marker, 24)[0], crc32((OUT/"installer/plan.bin").read_bytes()))
            before = path.read_bytes()
            with self.assertRaises(FileExistsError):
                prepare(path)
            self.assertEqual(before, path.read_bytes())

    def test_inspect_interrupted_install(self):
        from prepare_target import inspect_target, prepare
        from struct import iter_unpack
        import vdi
        plan = dict(iter_unpack("<Q512s", (OUT/"installer/plan.bin").read_bytes()))
        with TemporaryDirectory(dir=OUT) as folder:
            path = Path(folder)/"target.vdi"
            label = prepare(path)
            report = inspect_target(path)
            self.assertEqual(report["state"], "prepared")
            self.assertEqual(report["target_id"], label)
            self.assertEqual(report["missing_nonzero"], sum(map(any, plan.values()))-1)
            vdi.write_sector(path, 2048, plan[2048])
            report = inspect_target(path)
            self.assertEqual(report["state"], "resumable")
            self.assertEqual(report["matched_nonzero"], 1)
            for lba in (1, 3):
                vdi.write_sector(path, lba, b"torn"+bytes(508))
            before = path.read_bytes()
            report = inspect_target(path)
            self.assertEqual(report["state"], "blocked")
            self.assertEqual(sorted(report["conflict_lbas"]), [1, 3])
            self.assertEqual(path.read_bytes(), before)
            marker = bytearray(vdi.read_sector(path, 0))
            marker[24] ^= 1
            vdi.write_sector(path, 0, marker)
            self.assertEqual(inspect_target(path)["reason"], "installer plan mismatch")
            marker[511] = 1
            vdi.write_sector(path, 0, marker)
            self.assertIn("invalid", inspect_target(path)["reason"])
            vdi.write_sector(path, 0, plan[0])
            self.assertEqual(inspect_target(path)["state"], "published-changed")

    def test_inspect_published_install(self):
        from prepare_target import inspect_target
        from struct import iter_unpack
        import vdi
        disk = Disk(65536)
        for lba, data in iter_unpack("<Q512s", (OUT/"installer/plan.bin").read_bytes()):
            disk.put(lba, data)
        with TemporaryDirectory(dir=OUT) as folder:
            path = Path(folder)/"published.vdi"
            disk.write(path)
            self.assertEqual(inspect_target(path)["state"], "published")
            with vdi.locked(path), self.assertRaises((OSError, ValueError)):
                inspect_target(path)
            other = Path(folder)/"other.vdi"
            vdi.create(other, 128)
            with self.assertRaisesRegex(ValueError, "64 GiB"):
                inspect_target(other)

    def test_plan_and_dual_gpt(self):
        from live_iso import iso
        payload = (OUT/"installer/boot.efi").read_bytes()
        plan = (OUT/"installer/plan.bin").read_bytes()
        self.assertIn(plan, payload)
        self.assertNotIn(b"CUT installer", payload)
        self.assertNotIn(b"TEST installer", payload)
        self.assertEqual(iso(payload, installer=True), (OUT/"ms5linux-installer-x86_64.iso").read_bytes())
        self.assertEqual(len(plan) % 520, 0)
        sectors = dict(unpack_from("<Q512s", plan, i) for i in range(0, len(plan), 520))
        self.assertEqual(len(sectors)*520, len(plan))
        last = (64 << 21)-1
        self.assertEqual(max(sectors), last)
        self.assertEqual(list(sectors)[-3:], [last, 1, 0])
        self.assertEqual(sectors[0][-2:], b"\x55\xaa")
        self.assertEqual(unpack_from("<I", sectors[0], 458)[0], last)
        for lba, backup, table in ((1, last, 2), (last, 1, last-32)):
            header = bytearray(sectors[lba][:92])
            self.assertEqual(header[:8], b"EFI PART")
            checksum, = unpack_from("<I", header, 16)
            pack_into("<I", header, 16, 0)
            self.assertEqual(crc32(header), checksum)
            self.assertEqual(unpack_from("<QQQQ", header, 24), (lba, backup, 34, last-33))
            self.assertEqual(unpack_from("<Q", header, 72)[0], table)
            entries = b"".join(sectors[s] for s in range(table, table+32))
            self.assertEqual(crc32(entries), unpack_from("<I", header, 88)[0])
        self.assertEqual(sectors[2], sectors[last-32])
        root = 198656
        self.assertEqual(b"".join(sectors[i] for i in range(root, root+34)), snapshot_v2()*2)
        self.assertEqual(b"".join(sectors[i] for i in range(root+34, root+34+17*len(PROGRAMS))),
                         (OUT/"live/programs.bin").read_bytes())
        efi = (OUT/"boot.efi").read_bytes()
        first = 2048 + 32 + 2*1536 + 3
        image = b"".join(sectors[first+i] for i in range((len(efi)+511)//512))
        self.assertEqual(image[:len(efi)], efi)
        # The home partition fills the rest up to the last MiB.
        self.assertEqual(sectors[2][384:400], identity(b"ms5-home"))
        self.assertEqual(unpack_from("<QQ", sectors[2], 416), (HOME, (64 << 21)-2049))
        records = (OUT/"home.bin").read_bytes()
        self.assertEqual(len(records) % 4100, 0)
        for at in range(0, len(records), 4100):
            start = HOME + unpack_from("<I", records, at)[0]*8
            self.assertEqual(b"".join(sectors[start+i] for i in range(8)), records[at+4:at+4100])


class LiveOptical(unittest.TestCase):
    def test_recovery_media(self):
        from live_iso import iso
        from struct import iter_unpack
        firmware = (OUT/"recovery/boot.efi").read_bytes()
        optical = (OUT/"ms5linux-recovery-x86_64.iso").read_bytes()
        self.assertEqual(optical, iso(firmware, recovery=True))
        self.assertEqual(optical[16*2048+40:16*2048+72].rstrip(), b"MS5RECOVERY")
        plan = (OUT/"installer/plan.bin").read_bytes()
        sectors = dict(iter_unpack("<Q512s", plan))
        last = (64 << 21)-1
        gpt = b"".join(sectors[i] for i in (*range(1, 34), *range(last-32, last+1)))
        self.assertEqual(gpt, (OUT/"recovery/gpt.bin").read_bytes())
        self.assertIn(gpt, firmware)
        self.assertIn((OUT/"live/programs.bin").read_bytes(), firmware)
        self.assertIn(b"MS5 LIVE root=ram", firmware)
        self.assertNotIn(b"MS5 root=ahci", firmware)
        self.assertNotIn(plan, firmware)
        with self.assertRaises(ValueError):
            iso(firmware, recovery=True, installer=True)

    def test_catalog_and_firmware(self):
        data = (OUT/"ms5linux-x86_64.iso").read_bytes()

        def sector(index):
            return data[2048*index:2048*(index+1)]

        self.assertEqual(sector(16)[:7], b"\x01CD001\x01")
        for endian, offset in (("<", 80), (">", 84)):
            self.assertEqual(unpack_from(endian+"I", sector(16), offset)[0]*2048, len(data))
        self.assertEqual(sector(17)[7:30], b"EL TORITO SPECIFICATION")
        self.assertEqual(sector(18)[:7], b"\xffCD001\x01")
        catalog = sector(unpack_from("<I", sector(17), 71)[0])
        self.assertEqual(sum(unpack_from("<16H", catalog)) & 65535, 0)
        self.assertEqual(catalog[:2], b"\x01\xef")
        self.assertEqual(catalog[30:34], b"\x55\xaa\x88\x00")
        sectors, start = unpack_from("<HI", catalog, 38)
        volume = data[start*2048:]
        self.assertEqual(len(volume), sectors*512)
        self.assertEqual(volume[510:512], b"\x55\xaa")
        self.assertEqual(unpack_from("<H", volume, 19)[0], sectors)
        table = volume[512:13*512]
        self.assertEqual(table, volume[13*512:25*512])
        self.assertEqual(volume[25*512:25*512+11], b"EFI        ")
        base = 57*512
        # Four sectors to a cluster, so that 8 MiB fit under the limit of FAT12.
        size_of_cluster = volume[13]*512
        self.assertEqual(size_of_cluster, 2048)
        self.assertEqual(volume[base+64:base+75], b"BOOT       ")
        entry = base+size_of_cluster+64
        self.assertEqual(volume[entry:entry+11], b"BOOTX64 EFI")
        cluster, size = unpack_from("<HI", volume, entry+26)
        firmware = bytearray()
        visited = set()
        while cluster != 0xfff:
            self.assertNotIn(cluster, visited)
            visited.add(cluster)
            offset = base+(cluster-2)*size_of_cluster
            self.assertTrue(base <= offset <= len(volume)-size_of_cluster)
            firmware.extend(volume[offset:offset+size_of_cluster])
            pair = unpack_from("<H", table, cluster*3//2)[0]
            cluster = (pair >> (4 if cluster % 2 else 0)) & 0xfff
        self.assertEqual(firmware[:size], (OUT/"live/boot.efi").read_bytes())
        self.assertIn((OUT/"live/programs.bin").read_bytes(), firmware)
        self.assertIn(b"MS5 LIVE root=ram", firmware)
        self.assertNotIn(b"MS5 root=ahci", firmware)

    def test_payload_limits_and_repeatability(self):
        from live_iso import iso
        for payload in (b"", bytes(8*1024*1024)):
            with self.assertRaises(ValueError):
                iso(payload)
        # The installer with everything it installs has outgrown 4 MiB.
        self.assertEqual(len(iso(bytes(6*1024*1024))), 24*2048 + 8*1024*1024)
        self.assertEqual(iso((OUT/"live/boot.efi").read_bytes()),
                         (OUT/"ms5linux-x86_64.iso").read_bytes())


class Unicode(unittest.TestCase):
    def test_decoder_font_and_groups(self):
        rustc, linker = toolchain()
        source = Path(__file__).with_name("check_unicode.rs")
        with TemporaryDirectory(dir=OUT) as directory:
            # The host Unicode database is a test oracle only.
            pairs = Path(directory)/"accents.bin"
            cases = bytearray()
            for code in range(160, 256):
                parts = normalize("NFD", chr(code))
                if len(parts) == 2:
                    cases.extend((code, ord(parts[0]), ord(parts[1])-0x300))
            self.assertEqual(len(cases), 53*3)
            pairs.write_bytes(cases)
            greek = Path(directory)/"greek.bin"
            records = bytearray()
            for code in range(0x386, 0x3cf):
                if chr(code).isalpha():
                    parts = normalize("NFD", chr(code))
                    records.extend((chr(code) + parts).encode("utf-16le").ljust(8, b"\0"))
            self.assertEqual(len(records), 69*8)
            greek.write_bytes(records)
            keys = Path(directory)/"keys.bin"
            leads = "rRseEfaqQtTdwWczxvg"
            vowels = "k o i O j p u P h hk ho hl y n nj np nl b m ml l".split()
            tails = [""] + "r R rt s sw sg e f fr fa fq ft fx fv fg a q qt t T d w c z x v g".split()
            keys.write_bytes(b"".join((l + v + t).encode().ljust(5, b"\0")
                                      for l in leads for v in vowels for t in tails))
            self.assertEqual(keys.stat().st_size, 11172*5)
            hangul = Path(directory)/"hangul.bin"
            hangul.write_bytes(b"".join(normalize("NFD", chr(code)).encode("utf-16le").ljust(6, b"\0")
                                        for code in range(0xac00, 0xd7a4)))
            obj = Path(directory)/"check.obj"
            exe = Path(directory)/"check.exe"
            subprocess.run([rustc, "--edition=2021", "--emit=obj", "-Cpanic=abort",
                            "-O", source, "-o", obj], check=True,
                           env=dict(os.environ, MS5_ACCENTS=str(pairs), MS5_GREEK=str(greek),
                                    MS5_HANGUL=str(hangul), MS5_KEYS=str(keys)))
            subprocess.run([linker, "-flavor", "link", "/entry:check", "/subsystem:console",
                            "/nodefaultlib", f"/out:{exe}", obj], check=True)
            subprocess.run([exe], check=True, timeout=15)


class Extensions(unittest.TestCase):
    def test_names(self):
        from extend import validate
        for names in ([], ["calc"], ["Boot"], ["../echo"], ["echo", "Echo"],
                      ["x"*17], [f"x{i}" for i in range(9)]):
            with self.subTest(names=names), self.assertRaises(ValueError):
                validate(names)

    def test_record(self):
        from extend import record
        binary = (OUT/"calc.bin").read_bytes()
        image = record("example", binary, bytes(range(256)))
        self.assertEqual(len(image), 17*512)
        self.assertEqual(image[:8], b"MS5APP03")
        self.assertEqual(image[34:290], bytes(range(256)))
        expected, = unpack_from("<I", image, 28)
        pack_into("<I", image, 28, 0)
        self.assertEqual(expected, crc32(image))
        for payload, tls in [(binary, bytes(257)), (binary[:-1], b""), (bytes(8196), b"")]:
            with self.assertRaises(ValueError):
                record("example", payload, tls)

    def test_extension_preserves_efi(self):
        from extend import extend
        with TemporaryDirectory() as directory:
            target = Path(directory)/"extended.vdi"
            extend(target, ["echo"])
            image = target.read_bytes()
            payload = (OUT/"boot.efi").read_bytes()
            self.assertEqual(image.count(payload), 1)
            self.assertEqual(image.count(b"MS5APP03" + (OUT/"echo.bin").read_bytes()[:4]
                                         + b"echo".ljust(16, b"\0")), 1)
            self.assertNotIn(b"echo", (OUT/"apps.idx").read_bytes())

    def test_no_overwrite(self):
        from extend import extend
        with TemporaryDirectory() as directory:
            path = Path(directory)/"existing.vdi"
            path.write_bytes(b"keep")
            with self.assertRaises(ValueError):
                extend(path, ["echo"])
            self.assertEqual(path.read_bytes(), b"keep")


class ImageAudit(unittest.TestCase):
    def setUp(self):
        self.payload = bytearray((OUT/"boot.efi").read_bytes())
        self.inventory = (OUT/"boot.map").read_text()
        self.first = unpack_from("<I", self.payload, 60)[0] + 264

    def test_normal(self):
        audit(self.payload, self.inventory)

    def test_reject_bad_layouts(self):
        for offset, value in [(8, 0), (12, 8192), (36, 0xe0000020),
                              (40 + 12, 4096), (40 + 36, 0x60000040)]:
            with self.subTest(offset=offset):
                changed = self.payload.copy()
                pack_into("<I", changed, self.first + offset, value)
                with self.assertRaises(ValueError):
                    audit(changed, self.inventory)

    def test_linker_exception_only_for_image_base(self):
        with self.assertRaisesRegex(ValueError, "unexpected link input"):
            audit(self.payload, self.inventory.replace("__ImageBase", "other"))


class ShellAudit(unittest.TestCase):
    def setUp(self):
        self.payload = bytearray((OUT/"shell.exe").read_bytes())
        self.pe = unpack_from("<I", self.payload, 60)[0]

    def test_packed_shell(self):
        image = user_image(self.payload, shell=True)
        self.assertEqual(image, (OUT/"shell.bin").read_bytes())
        self.assertEqual(unpack_from("<Q", self.payload, self.pe+48)[0], 0x100020000)
        self.assertGreater(len(image), 8196)
        with self.assertRaises(ValueError):
            user_image(self.payload)
        with self.assertRaises(ValueError):
            user_image((OUT/"calc.exe").read_bytes(), shell=True)

    def test_shell_page_limits_and_entry(self):
        text = self.pe + 264
        for pages in range(1, 7):
            with self.subTest(pages=pages):
                payload = self.payload.copy()
                size = pages * 4096
                pack_into("<I", payload, self.pe+40, 4096+size-1)
                pack_into("<IIII", payload, text+8, size, 4096, size, len(payload))
                pack_into("<I", payload, text+40+12, 4096+size)
                payload.extend(b"x"*size)
                if pages > 5:
                    with self.assertRaisesRegex(ValueError, "extent"):
                        user_image(payload, shell=True)
                    continue
                image = user_image(payload, shell=True)
                self.assertEqual(len(image), 4+size+4096)
                self.assertEqual(image[4:4+size], b"x"*size)
                pack_into("<I", payload, self.pe+40, 4096+size)
                with self.assertRaisesRegex(ValueError, "entry"):
                    user_image(payload, shell=True)

    def test_reject_bad_user_image(self):
        for offset, value in [(40, 4095), (48, 1), (144, 1), (264+8, 5*4096+1),
                              (304+12, 4096), (304+8, 4097),
                              (264+36, 0xe0000020), (304+36, 0x60000040)]:
            with self.subTest(offset=offset):
                changed = self.payload.copy()
                pack_into("<I", changed, self.pe + offset, value)
                with self.assertRaises(ValueError):
                    user_image(changed, shell=True)


class ProgramAudit(unittest.TestCase):
    def test_program_partition(self):
        with (OUT/"ms5linux-x86_64.vdi").open("rb") as disk:
            def read(lba, size):
                block, offset = divmod(lba * 512, 1048576)
                disk.seek(1048576 + 4*block)
                slot, = unpack_from("<I", disk.read(4))
                disk.seek((slot+2)*1048576 + offset)
                return disk.read(size)

            first, last, flags = unpack_from("<QQQ", read(2,512), 288)
            self.assertEqual((first,last,flags), (198690,198689+17*len(PROGRAMS),1 << 60))
            catalog = (OUT/"apps.idx").read_bytes()
            live = (OUT/"live/programs.bin").read_bytes()
            self.assertEqual(len(live), 17*512*len(PROGRAMS))
            self.assertEqual(len(catalog), 21*len(PROGRAMS))
            for i, name in enumerate(PROGRAMS):
                with self.subTest(app=name):
                    key, checksum, access = unpack_from("<16sIB", catalog, 21*i)
                    image = read(first+17*i, 17*512)
                    self.assertEqual(key.rstrip(b"\0"), name.encode())
                    self.assertEqual(image, live[i*17*512:(i+1)*17*512])
                    self.assertEqual(image[:8], b"MS5APP02")
                    self.assertEqual(image[12:28], key)
                    self.assertEqual(image[8:12] + image[512:], user_image((OUT/f"{name}.exe").read_bytes()))
                    self.assertEqual(crc32(image), checksum)
                    self.assertEqual(access, int(name in {"wc","grep","ms5p"}))

    def test_catalog_inputs(self):
        self.assertEqual(list(PROGRAMS), ["calc", "wc", "grep", "vmem", "ms5p"])
        for name in PROGRAMS:
            self.assertEqual((OUT/f"{name}.bin").stat().st_size, 8196)

    def test_invalid_headers(self):
        payload = (OUT/"calc.exe").read_bytes()
        for size in (0, 63, 150, 350, 512):
            with self.subTest(size=size), self.assertRaises(ValueError):
                user_image(payload[:size])


def legacy(generation, value):
    block = bytearray(512)
    pack_into("<8sI16x16s80s", block, 0, b"MS5FS001", generation, b"legacy", value)
    pack_into("<I", block, 508, crc32(block[:508]))
    return block


class Rescue(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory(dir=OUT)
        self.addCleanup(folder.cleanup)
        self.source = Path(folder.name)/"source.vdi"
        self.target = Path(folder.name)/"recovered.vdi"

    @staticmethod
    def snapshot(version, files):
        raw = bytearray(snapshot_v2(files))
        pack_into("<I", raw, 8, version)
        pack_into("<I", raw, 508, crc32(raw[:508]+raw[512:]))
        return bytes(raw)

    def fixture(self, left, right):
        from rescue import layout
        disk = layout(128)
        disk.put(ESP+LENGTH, left+right)
        disk.write(self.source)

    def test_ramdisk_round_trip(self):
        from ramdisk import exchange
        from vdi import compare, create, write_sector
        from rescue import verify_system
        empty = self.snapshot(0, [(b"keep", b"original")])
        self.fixture(empty, empty)
        guest = self.source.read_bytes()
        for fixed in (False, True):
            with self.subTest(fixed=fixed):
                disk = self.source.with_name(f"data-{fixed}.vdi")
                exported = self.source.with_name(f"export-{fixed}.vdi")
                rebuilt = self.source.with_name(f"guest-{fixed}.vdi")
                create(disk, 4, fixed)
                for i, sector in enumerate((8191, 0, 2047, 2048, 1, 2, 3, 4)):
                    write_sector(disk, sector, bytes([i+1])*512)
                before = disk.read_bytes()
                plan = exchange(self.source, "test", rebuilt, source=disk, review=True)
                self.assertEqual((plan["archive_files"], plan["nonzero_sectors"]), (24, 8))
                self.assertFalse(rebuilt.exists())
                exchange(self.source, "test", rebuilt, source=disk)
                self.assertEqual(rebuilt.stat().st_size, plan["file_bytes"])
                verify_system(rebuilt)
                plan = exchange(rebuilt, "test", exported, fixed=fixed, review=True)
                self.assertFalse(exported.exists())
                self.assertEqual(plan["file_bytes"], (6 if fixed else 5) << 20)
                exchange(rebuilt, "test", exported, fixed=fixed)
                self.assertEqual(exported.stat().st_size, plan["file_bytes"])
                report = compare(disk, exported)
                self.assertTrue(report["equal"])
                self.assertFalse(report["same_uuid"])
                self.assertEqual(disk.read_bytes(), before)
                self.assertEqual(self.source.read_bytes(), guest)

    def test_ramdisk_maximum_archive(self):
        from ramdisk import exchange
        from vdi import MAX_BLOCKS, create, compare, write_sector
        disk = self.source.with_name("large.vdi")
        copy = self.source.with_name("copy.vdi")
        empty = self.snapshot(0, [])
        self.fixture(empty, empty)
        create(disk, MAX_BLOCKS)
        for i in range(11):
            write_sector(disk, (MAX_BLOCKS-i)*2048-1, bytes([i+1])*512)
        report = exchange(self.source, "limit", self.target, source=disk)
        self.assertEqual(report["archive_files"], 32)
        self.assertEqual(exchange(self.target, "limit", copy)["nonzero_sectors"], 11)
        self.assertTrue(compare(disk, copy)["equal"])

    def test_ramdisk_compact_roundtrip(self):
        from ramdisk import exchange
        from vdi import BLOCK, compare, publish, write_sector
        disk = self.source.with_name("sparse.vdi")
        copy = self.source.with_name("copy.vdi")
        block = bytearray(BLOCK)
        for i in range(64):
            start = i*512 + (i % 16)*32
            block[start:start+32] = bytes([i+1])*32
        publish(disk, 1, [0], lambda _: bytes(block))
        empty = self.snapshot(0, [])
        self.fixture(empty, empty)
        report = exchange(self.source, "data", self.target, source=disk)
        self.assertEqual(report["archive_files"], 14)
        self.assertEqual(exchange(self.target, "data", copy)["nonzero_sectors"], 64)
        self.assertTrue(compare(disk, copy)["equal"])
        write_sector(disk, 64, bytes([1])*512)
        with self.assertRaisesRegex(ValueError, "64 nonzero"):
            exchange(self.source, "data", disk.with_name("extra.vdi"), source=disk, review=True)

    def test_ramdisk_explicit_compact_import(self):
        from ramdisk import exchange
        from vdi import create, compare, write_sector
        empty = self.snapshot(0, [])
        self.fixture(empty, empty)
        disk = self.source.with_name("small.vdi")
        copy = self.source.with_name("copy.vdi")
        create(disk, 1)
        write_sector(disk, 2047, b"A" + bytes(510) + b"B")
        plan = exchange(self.source, "tiny", self.target, source=disk, review=True)
        self.assertEqual(plan["archive_files"], 3)
        saved = exchange(self.source, "tiny", self.target, source=disk, compact=True)
        self.assertEqual(saved["archive_files"], 1)
        exchange(self.target, "tiny", copy)
        self.assertTrue(compare(disk, copy)["equal"])

    def test_ramdisk_compact_validation(self):
        from base64 import b64encode
        from struct import pack
        from zlib import crc32
        from ramdisk import decode

        def archive(record, count=1):
            body = b64encode(record)
            header = pack("<IBHB", 2048, count, len(body), 0)
            return b"MS5RAM02" + b64encode(header + pack("<I", crc32(header + body))) + body

        key = pack("<IH", 0, 1)
        record = key + bytes([1])*32 + bytes(1)
        good = archive(record)
        self.assertEqual(decode({b"x": good}, b"x")[1], 1)
        for bad in (archive(bytes(6)), archive(key), archive(key + bytes(33)),
                    archive(record[:-1] + b"x"), archive(record + bytes(3)),
                    archive(record*2, 2), archive(pack("<IH", 2048, 1) + record[6:]),
                    good[:-1] + b"B"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                decode({b"x": bad}, b"x")

    def test_ramdisk_rejections(self):
        from ramdisk import exchange
        from vdi import create, locked, write_sector
        disk = self.source.with_name("data.vdi")
        create(disk, 1)
        write_sector(disk, 0, bytes([1])*512)
        self.fixture(self.snapshot(1, [(b"test.02", b"occupied")]),
                     self.snapshot(2, [(str(i).encode(), b"x") for i in range(30)]))
        with self.assertRaisesRegex(ValueError, "filename exists"):
            exchange(self.source, "test", self.target, source=disk, generation=1)
        with self.assertRaisesRegex(ValueError, "file slots"):
            exchange(self.source, "test", self.target, source=disk)
        with locked(disk), self.assertRaises(OSError):
            exchange(self.source, "test", self.target, source=disk)
        for sector in range(1, 12):
            write_sector(disk, sector, bytes([sector])*512)
        with self.assertRaisesRegex(ValueError, "exceeds 32 file slots"):
            exchange(self.source, "test", self.target, source=disk)
        self.assertFalse(self.target.exists())
        with self.assertRaises(FileExistsError):
            exchange(self.source, "test", disk)
        with self.assertRaisesRegex(ValueError, "filename"):
            exchange(self.source, "../bad", self.target)

    def test_ramdisk_blank_and_space(self):
        from unittest.mock import patch
        from ramdisk import exchange
        from vdi import create, MAX_BLOCKS, DATA
        disk = self.source.with_name("blank.vdi")
        create(disk, MAX_BLOCKS)
        empty = self.snapshot(0, [])
        self.fixture(empty, empty)
        exchange(self.source, "blank", self.target, source=disk)
        dest = self.source.with_name("export.vdi")
        with patch("ramdisk.disk_usage") as usage:
            usage.return_value.free = DATA - 1
            plan = exchange(self.target, "blank", dest, review=True)
            self.assertEqual((plan["shortfall_bytes"], plan["capacity_mib"]), (1, MAX_BLOCKS))
            with self.assertRaises(OSError):
                exchange(self.target, "blank", dest)
        self.assertFalse(dest.exists())
        exchange(self.target, "blank", dest)
        self.assertEqual(dest.stat().st_size, DATA)

    def test_ramdisk_bad_archives(self):
        from base64 import b64encode
        from struct import pack
        from ramdisk import decode
        def fixture(sectors, records):
            body = b64encode(b"".join(pack("<I", lba) + data for lba, data in records))
            prefix = pack("<IB", sectors, len(records))
            blob = b"MS5RAM01" + b64encode(prefix + pack("<I", crc32(prefix + body))) + body
            return {b"test" if i == 0 else f"test.{i:02}".encode(): blob[pos:pos+240]
                    for i, pos in enumerate(range(0, len(blob), 240))}
        item = (0, b"A"*512)
        for sectors, records in ((0, []), (2049, []), (2048, [item, item]),
                                 (2048, [(2048, item[1])]), (2048, [(0, bytes(512))])):
            with self.assertRaises(ValueError):
                decode(fixture(sectors, records), b"test")
        files = fixture(2048, [item])
        files[b"test.01"] = b"Z"*240
        with self.assertRaisesRegex(ValueError, "checksum"):
            decode(files, b"test")
        del files[b"test.02"]
        with self.assertRaisesRegex(ValueError, "missing"):
            decode(files, b"test")

    def test_system_inventory_excludes_root_and_unused_space(self):
        from hashlib import sha256
        from rescue import layout, verify_system
        from vdi import write_sector
        for size in (128, 65536):
            with self.subTest(size=size):
                layout(size).write(self.source)
                report = verify_system(self.source)
                self.assertEqual(report["capacity_mib"], size)
                regions = report["regions"]
                self.assertEqual(len(regions), 4 + len(PROGRAMS))
                self.assertEqual(regions["backup-gpt"]["start_lba"], size*2048-33)
                programs = (OUT/"live/programs.bin").read_bytes()
                for i, name in enumerate(PROGRAMS):
                    record = programs[i*8704:(i+1)*8704]
                    self.assertEqual(regions[f"apps/{name}"]["sha256"], sha256(record).hexdigest())
                write_sector(self.source, ESP+LENGTH, b"x"*512)
                write_sector(self.source, 110*2048, b"z"*512)
                before = self.source.read_bytes()
                self.assertEqual(verify_system(self.source), report)
                self.assertEqual(self.source.read_bytes(), before)

    def test_system_inventory_matches_fixed_clone(self):
        from rescue import layout, verify_system
        from vdi import clone
        layout(128).write(self.source)
        clone(self.source, self.target, fixed=True)
        source = verify_system(self.source)
        fixed = verify_system(self.target)
        self.assertNotEqual(source["source_uuid"], fixed["source_uuid"])
        self.assertEqual(source["regions"], fixed["regions"])

    def test_system_inventory_reports_first_changed_sector(self):
        from rescue import layout, verify_system
        from vdi import read_sector, write_sector
        layout(128).write(self.source)
        for region, lba in (("protective-mbr", 0), ("primary-gpt", 33),
                            ("efi-system-partition", ESP + 32 + 3072 + 3),
                            ("efi-system-partition", ESP + LENGTH - 1),
                            ("apps/calc", ESP + LENGTH + 34),
                            ("apps/ms5p", ESP + LENGTH + 34 + 5*17 - 1),
                            ("backup-gpt", 128*2048 - 1)):
            with self.subTest(region=region, lba=lba):
                original = read_sector(self.source, lba)
                damaged = original[:-1] + bytes([original[-1] ^ 1])
                write_sector(self.source, lba, damaged)
                with self.assertRaisesRegex(ValueError, f"{region} at LBA {lba}$"):
                    verify_system(self.source)
                self.assertEqual(read_sector(self.source, lba), damaged)
                write_sector(self.source, lba, original)

    def test_system_inventory_requires_exclusive_clean_source(self):
        from rescue import layout, verify_system
        from test_vdi import interrupt_write
        from vdi import locked
        layout(128).write(self.source)
        with locked(self.source), self.assertRaises(OSError):
            verify_system(self.source)
        interrupt_write(self.source, 1)
        before = self.source.read_bytes()
        with self.assertRaisesRegex(ValueError, "journal"):
            verify_system(self.source)
        self.assertEqual(self.source.read_bytes(), before)

    def test_compare_and_recover_selected_files(self):
        import json
        from rescue import decode, verify_system
        from vdi import locked
        old = [(b"note", "café 東京".encode()), (b"lost", b"deleted"), (b"keep", b"same")]
        new = [(b"note", b"revised"), (b"keep", b"same"), (b"later", b"new")]
        self.fixture(self.snapshot(10, new), self.snapshot(9, old))
        before = self.source.read_bytes()
        command = [sys.executable, OUT.parent/"tools/rescue.py", self.source]
        diff = json.loads(subprocess.check_output([*command, "--compare"]))
        self.assertEqual((diff["older"], diff["latest"]), (9, 10))
        self.assertEqual(diff["older_only"], ["lost"])
        self.assertEqual(diff["latest_only"], ["later"])
        self.assertEqual(diff["changed"], ["note"])
        self.assertNotIn("revised", json.dumps(diff))
        args = [*command, "--generation", "9", "--copy-file", "note", "earlier",
                "--copy-file", "lost", "lost"]
        preview = json.loads(subprocess.check_output(args))
        self.assertEqual((preview["selected"], preview["output_files"]), (10, 5))
        self.assertFalse(self.target.exists())
        result = json.loads(subprocess.check_output([*args, "--restore", self.target]))
        self.assertNotEqual(result.pop("restored_uuid"), preview["source_uuid"])
        self.assertEqual(result, preview)
        verify_system(self.target)
        expected = dict(new + [(b"earlier", old[0][1]), old[1]])
        with locked(self.target) as stream:
            stream.seek(root_offset(stream))
            for _ in range(2):
                self.assertEqual(decode(stream.read(SNAPSHOT)), (0, expected))
        self.assertEqual(self.source.read_bytes(), before)

    def test_selective_restore_rejects_conflicts_before_publication(self):
        from rescue import rescue
        self.fixture(self.snapshot(0, [(b"x", b"old")]), self.snapshot(1, [(b"x", b"new")]))
        before = self.source.read_bytes()
        for generation, copies in [(None, [("x", "old")]), (1, [("x", "old")]), (2, [("x", "old")]),
                                   (0, [("x", "x")]), (0, [("x", "copy"), ("x", "copy")]),
                                   (0, [("absent", "old")]), (0, [("x", "../other")]),
                                   (0, [("x", "x"*17)]), (0, [("x", "..")])]:
            with self.subTest(copies=copies, generation=generation), self.assertRaises(ValueError):
                rescue(self.source, self.target, generation, copies=copies)
            self.assertFalse(self.target.exists())
        self.assertEqual(self.source.read_bytes(), before)
        self.target.write_bytes(b"existing")
        with self.assertRaises(FileExistsError):
            rescue(self.source, self.target, 0, copies=[("x", "old")])
        self.assertEqual(self.target.read_bytes(), b"existing")

    def test_selective_restore_requires_room_and_two_generations(self):
        from rescue import rescue
        older = self.snapshot(0, [(b"x", b"old")])
        for second in (older, bytes(SNAPSHOT)):
            self.fixture(older, second)
            with self.assertRaisesRegex(ValueError, "two distinct"):
                rescue(self.source, compare=True)
            with self.assertRaisesRegex(ValueError, "older"):
                rescue(self.source, self.target, 0, copies=[("x", "old")])
        self.fixture(older, self.snapshot(1, [(str(i).encode(), b"value") for i in range(32)]))
        with self.assertRaisesRegex(ValueError, "slots"):
            rescue(self.source, self.target, 0, copies=[("x", "old")])
        self.assertFalse(self.target.exists())

    def test_restore_previous_without_replacing_source(self):
        from rescue import rescue
        from vdi import locked
        files = [(b"doc", "café 東京".encode()), (b"x"*16, b"a"*240)]
        self.fixture(self.snapshot(12, files), self.snapshot(13, [(b"doc", b"new")]))
        before = self.source.read_bytes()
        self.assertEqual(rescue(self.source)["selected"], 13)
        with self.assertRaises(ValueError):
            rescue(self.source, self.target, 11)
        self.assertFalse(self.target.exists())
        report = rescue(self.source, self.target, 12)
        self.assertNotEqual(report["source_uuid"], report["restored_uuid"])
        with locked(self.target) as stream:
            stream.seek(root_offset(stream))
            self.assertEqual(stream.read(2*SNAPSHOT), snapshot_v2(files)*2)
        with self.assertRaises(FileExistsError):
            rescue(self.source, self.target)
        self.assertEqual(self.source.read_bytes(), before)

    def test_earlier_layouts_upgrade(self):
        from rescue import rescue
        from vdi import read_sector
        for size, programs in ((128, 4), (65536, 4), (128, len(PROGRAMS)), (65536, len(PROGRAMS))):
            with self.subTest(size=size, programs=programs):
                old = Disk(size)
                old.gpt(bytes(programs*17*512), home=False)
                old.put(1, bytes(512))
                saved = snapshot_v2([(b"saved", b"before upgrade")])
                old.put(ESP+LENGTH, saved*2)
                old.write(self.source)
                target = self.target.with_name(f"new-{size}-{programs}.vdi")
                before = self.source.read_bytes()
                result = rescue(self.source, target)
                self.assertTrue(result["previous_layout"])
                self.assertNotIn("home", result)
                self.assertFalse(result["primary_gpt"])
                self.assertEqual(before, self.source.read_bytes())
                upgraded = rescue(target)
                self.assertNotIn("previous_layout", upgraded)
                # Four folders, the trash, two documents and three sample programs.
                self.assertEqual((upgraded["home"]["generation"], upgraded["home"]["items"]), (2, 10))
                self.assertEqual(read_sector(target, ESP+LENGTH+1), saved[512:1024])
                self.assertEqual(read_sector(target, ESP+LENGTH+34+4*17)[12:16], b"ms5p")

    def test_home_volume_survives_offline_repairs(self):
        import home
        from ramdisk import exchange
        from rescue import layout, rescue
        from vdi import create, locked, parse, read_sector, write_sector
        disk = layout(128)
        disk.put(ESP+LENGTH, self.snapshot(3, [(b"note", b"new")]) + self.snapshot(2, [(b"note", b"old")]))
        disk.blocks.pop(HOME//2048)
        blocks = home.Writer(7).image({"Work": {"plan.txt": b"Ship it"}}, bytes(16))
        for block, data in blocks.items():
            disk.put(HOME + block*8, data)
        far = HOME + 20*2048
        disk.put(far, b"kept as well".ljust(512, b"\0"))
        disk.put(1, bytes(512))  # only the backup partition table is left
        disk.write(self.source)
        data = self.source.with_name("data.vdi")
        create(data, 1)
        write_sector(data, 5, b"x"*512)

        def outputs(name):
            for action in (lambda target: rescue(self.source, target, 2),
                           lambda target: exchange(self.source, "disk", target, source=data)):
                target = self.target.with_name(f"{name}-{action.__code__.co_firstlineno}.vdi")
                action(target)
                self.assertEqual(read_sector(target, far)[:12], b"kept as well")
                yield target
        self.assertEqual(rescue(self.source)["home"], dict(generation=2, items=2, used_bytes=3*4096))
        for target in outputs("whole"):
            with locked(target) as stream:
                volume = home.open_disk(stream, parse(stream))
                self.assertEqual(volume.data(volume.items["Work/plan.txt"]), b"Ship it")
        # A damaged volume is reported, and copied as it is for a later repair.
        sector = HOME + 8*max(blocks.keys() - {0, 256})
        torn = bytes([read_sector(self.source, sector)[0] ^ 1]) + read_sector(self.source, sector)[1:]
        write_sector(self.source, sector, torn)
        self.assertIn("checksum", rescue(self.source)["home"]["damaged"][0])
        for target in outputs("torn"):
            self.assertEqual(read_sector(target, sector), torn)

    def test_single_survivor_and_exhausted_generation(self):
        from rescue import rescue
        from vdi import write_sector
        full = self.snapshot(0xffffffff, [(b"last", b"saved")])
        self.fixture(full, bytes(SNAPSHOT))
        write_sector(self.source, 128*2048-1, bytes(512))
        result = rescue(self.source, self.target)
        self.assertFalse(result["backup_gpt"])
        self.assertIsNone(result["snapshots"][1])
        self.assertEqual(result["selected"], 0xffffffff)
        self.assertEqual(rescue(self.target)["selected"], 0)
        write_sector(self.source, 1, bytes(512))
        with self.assertRaisesRegex(ValueError, "GPT"):
            rescue(self.source)

    def test_conflicts_and_missing_snapshots(self):
        from rescue import rescue
        for left, right in ((snapshot_v2(), snapshot_v2([(b"a", b"b")])),
                            (bytes(SNAPSHOT), bytes(SNAPSHOT))):
            self.fixture(left, right)
            with self.assertRaises(ValueError):
                rescue(self.source, self.target)
            self.assertFalse(self.target.exists())

    def test_unfinished_install_and_changed_recovery_files(self):
        import json
        from unittest.mock import patch
        from rescue import rescue
        from vdi import write_sector
        self.fixture(snapshot_v2(), snapshot_v2())
        write_sector(self.source, 0, b"MS5NEW01".ljust(512, b"\0"))
        with self.assertRaisesRegex(ValueError, "unfinished"):
            rescue(self.source, self.target)
        folder = self.source.parent
        (folder/"live").mkdir()
        (folder/"live/programs.bin").write_bytes(b"changed")
        (folder/"manifest.json").write_text(json.dumps({"sha256": {"build/live/programs.bin": "0"*64}}))
        with patch("rescue.OUT", folder), self.assertRaisesRegex(ValueError, "changed recovery"):
            rescue(self.source, self.target)
        self.assertFalse(self.target.exists())

    def test_bad_records_with_correct_crc(self):
        from rescue import decode
        for files in ([(b"bad/name", b"x")], [(b"..", b"x")], [(b"a", b"x\0y")],
                      [(b"a", b"x"), (b"a", b"y")], [(b"a", b"\xc2\x80")],
                      [(b"a", b"\xed\xa0\x80")], [(b"a", b"\xff")]):
            self.assertIsNone(decode(snapshot_v2(files)))
        self.assertIsNone(decode(snapshot_v2()[:-1]+b"x"))


class Migration(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.source = Path(folder.name)/"v1.vdi"
        self.target = Path(folder.name)/"v2.vdi"

    def fixture(self, left, right):
        disk = Disk()
        disk.put(ESP+LENGTH, left+right)
        disk.write(self.source)

    def test_latest_and_no_overwrite(self):
        self.fixture(legacy(8, b"old"), legacy(9, b"new"))
        before = self.source.read_bytes()
        self.assertEqual(migrate(self.source, self.target), (9, 1, 2))
        with self.target.open("rb") as result:
            result.seek(root_offset(result))
            self.assertEqual(result.read(2*SNAPSHOT), snapshot_v2([(b"legacy", b"new")])*2)
        with self.assertRaises(FileExistsError):
            migrate(self.source, self.target)
        self.assertEqual(self.source.read_bytes(), before)

    def test_migration_flush_failure(self):
        from unittest.mock import patch
        self.fixture(legacy(8, b"old"), legacy(9, b"new"))
        before = self.source.read_bytes()
        with patch("vdi.os.fsync", side_effect=OSError("flush failed")):
            with self.assertRaisesRegex(OSError, "flush failed"):
                migrate(self.source, self.target)
        self.assertFalse(self.target.exists())
        self.assertEqual(self.source.read_bytes(), before)

    def test_fallback(self):
        broken = legacy(9, b"bad")
        broken[45] ^= 1
        self.fixture(legacy(8, b"safe"), broken)
        self.assertEqual(migrate(self.source, self.target), (8, 1, 1))

    def test_refuse_ambiguous_or_invalid(self):
        for left, right in [(legacy(1,b"a"), legacy(1,b"b")), (bytes(512), bytes(512))]:
            self.fixture(left, right)
            with self.assertRaises(ValueError):
                migrate(self.source, self.target)
            self.assertFalse(self.target.exists())


if __name__ == "__main__":
    unittest.main()
