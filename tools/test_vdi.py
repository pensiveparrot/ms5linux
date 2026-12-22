"""Host-side VDI editor regression tests. All files live in disposable folders."""
import errno
from hashlib import sha256
import json
import os
import subprocess
import sys
from pathlib import Path
from struct import pack_into
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from vdi import (BLOCK, DATA, FREE, LOG, MAX_BLOCKS, ZERO, clone, compare, create, inspect_disk,
                 locked, parse, publish, read_sector, recover, store, write_sector)


def interrupt_write(path, stage, sector=2050):
    # Terminate without closing the writer or running Python cleanup.
    script = """
import os, sys, vdi
from pathlib import Path
remaining = int(sys.argv[2])
sync = vdi.flush
def crash(stream):
    global remaining
    sync(stream)
    remaining -= 1
    if not remaining:
        os._exit(31)
vdi.flush = crash
vdi.write_sector(Path(sys.argv[1]), int(sys.argv[3]), b'M'*512)
"""
    result = subprocess.run([sys.executable, "-c", script, path, str(stage), str(sector)],
                            cwd=Path(__file__).parent, timeout=20)
    if result.returncode != 31:
        raise RuntimeError(f"writer did not reach flush {stage}: {result.returncode}")


class Disks(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.source = self.root/"a.vdi"
        self.target = self.root/"b.vdi"

    def test_inspect_scan_compact_copy(self):
        publish(self.source, 4, [0, 2], lambda i: ZERO if i == 0 else b"x"*BLOCK)
        with self.source.open("r+b") as raw:
            raw.seek(BLOCK)
            raw.write(bytes.fromhex("01000000 feffffff 00000000 ffffffff"))
        before = self.source.read_bytes()
        with patch("vdi.Image.read", side_effect=AssertionError("unexpected payload read")):
            summary = inspect_disk(self.source)
        self.assertEqual(summary["free_blocks"], 1)
        self.assertEqual(summary["explicit_zero_blocks"], 1)
        self.assertEqual(summary["allocated_blocks"], 2)
        self.assertEqual(summary["remaining_growth_bytes"], 2*BLOCK)
        self.assertNotIn("mapped_zero_blocks", summary)
        output = subprocess.check_output([sys.executable, Path(__file__).with_name("vdi.py"),
                                          "inspect", self.source, "--scan"])
        scan = json.loads(output)
        self.assertEqual(scan["mapped_zero_blocks"], 1)
        self.assertEqual(scan["nonzero_blocks"], 1)
        self.assertEqual(scan["compact_savings_bytes"], BLOCK)
        clone(self.source, self.target, fixed=False)
        self.assertEqual(scan["dynamic_clone_bytes"], self.target.stat().st_size)
        self.assertTrue(compare(self.source, self.target)["equal"])
        self.assertEqual(before, self.source.read_bytes())

    def test_inspect_scan_pending_write(self):
        create(self.source, 2)
        interrupt_write(self.source, 1)
        before = self.source.read_bytes()
        self.assertTrue(inspect_disk(self.source)["recovery_required"])
        with self.assertRaisesRegex(ValueError, "recover before scanning"):
            inspect_disk(self.source, scan=True)
        self.assertEqual(before, self.source.read_bytes())
        recover(self.source)
        self.assertEqual(inspect_disk(self.source, scan=True)["nonzero_blocks"], 1)

    def test_inspect_scan_sparse_limit(self):
        create(self.source, MAX_BLOCKS)
        with patch("vdi.Image.read", side_effect=AssertionError("read a hole")), patch("vdi.disk_usage") as usage:
            usage.return_value.free = DATA - 1
            scan = inspect_disk(self.source, scan=True)
        self.assertEqual(scan["free_blocks"], MAX_BLOCKS)
        self.assertEqual(scan["dynamic_clone_bytes"], DATA)
        self.assertEqual(scan["compact_savings_bytes"], 0)
        self.assertEqual(scan["clone_shortfall_bytes"], 1)

    def test_create_and_zero_reads(self):
        for fixed, path in enumerate((self.source, self.target)):
            result = create(path, 3, bool(fixed))
            self.assertEqual(result.info()["file_bytes"], path.stat().st_size)
            self.assertEqual(path.stat().st_size, DATA + 3*BLOCK*fixed)
            with locked(path) as stream:
                image = parse(stream)
                self.assertEqual(result, image)
                for i in range(3):
                    self.assertEqual(image.read(stream, i), ZERO)
                for i in (-1, 3):
                    with self.assertRaises(ValueError):
                        image.read(stream, i)

    def test_grow_clone(self):
        create(self.source, 2)
        write_sector(self.source, 4095, b"x"*512)
        original = self.source.read_bytes()
        for fixed in (True, False, None):
            with self.subTest(fixed=fixed):
                plan = clone(self.source, self.target, fixed, size_mib=5, review=True)
                self.assertFalse(self.target.exists())
                self.assertEqual(plan["file_bytes"], DATA + (5 if fixed else 1)*BLOCK)
                result = clone(self.source, self.target, fixed, size_mib=5)
                self.assertEqual(result.info()["capacity_bytes"], 5*BLOCK)
                self.assertEqual(self.target.stat().st_size, plan["file_bytes"])
                self.assertEqual(read_sector(self.target, 4095), b"x"*512)
                for sector in (4096, 10239):
                    self.assertEqual(read_sector(self.target, sector), bytes(512))
                write_sector(self.target, 10239, b"y"*512)
                self.assertEqual(read_sector(self.target, 10239), b"y"*512)
                self.assertEqual(self.source.read_bytes(), original)
                self.target.unlink()

    def test_clone_capacity_limits(self):
        create(self.source, 2)
        for size in (1, MAX_BLOCKS+1):
            for review in (False, True):
                with self.assertRaisesRegex(ValueError, "clone capacity"):
                    clone(self.source, self.target, size_mib=size, review=review)
        with patch("vdi.disk_usage") as usage:
            usage.return_value.free = DATA + 2*BLOCK
            plan = clone(self.source, self.target, True, size_mib=3, review=True)
            self.assertEqual(plan["shortfall_bytes"], BLOCK)
            with self.assertRaises(OSError):
                clone(self.source, self.target, True, size_mib=3)
        write_sector(self.source, 0, b"MS5NEW01" + bytes(504))
        with self.assertRaisesRegex(ValueError, "prepared installer"):
            clone(self.source, self.target, size_mib=3)
        self.assertFalse(self.target.exists())
        clone(self.source, self.target, size_mib=2)

    def test_independent_clone(self):
        marker = b"MS5" + ZERO[3:]
        source = publish(self.source, 4, [2], lambda _: marker)
        digest = sha256(self.source.read_bytes()).digest()
        for fixed in (False, True):
            copy = clone(self.source, self.target, fixed)
            self.assertNotEqual(source.disk_id, copy.disk_id)
            with self.target.open("r+b") as stream:
                self.assertEqual(copy.read(stream, 2), marker)
                self.assertEqual(copy.read(stream, 3), ZERO)
                stream.seek(DATA + copy.slots[2]*BLOCK)
                stream.write(b"NEW")
            self.assertEqual(sha256(self.source.read_bytes()).digest(), digest)
            self.target.unlink()

    def test_compact_clone_cli_and_review(self):
        marker = bytes(BLOCK-1) + b"!"
        publish(self.source, 4, (), lambda i: marker if i == 3 else ZERO, fixed=True)
        before = self.source.read_bytes()
        cmd = [sys.executable, Path(__file__).with_name("vdi.py"), "clone", self.source, self.target]
        review = json.loads(subprocess.check_output([*cmd, "--dynamic", "--review"]))
        self.assertFalse(review["saved"])
        self.assertFalse(self.target.exists())
        self.assertEqual(review["source"]["format"], "fixed")
        self.assertEqual(review["format"], "dynamic")
        self.assertEqual(review["file_bytes"], DATA + BLOCK)
        self.assertEqual(review["shortfall_bytes"], 0)
        copy = json.loads(subprocess.check_output([*cmd, "--dynamic"]))
        for field in ("format", "capacity_bytes", "allocated_blocks", "file_bytes"):
            self.assertEqual(copy[field], review[field])
        self.assertEqual(self.target.stat().st_size, review["file_bytes"])
        report = compare(self.source, self.target)
        self.assertTrue(report["equal"])
        self.assertFalse(report["same_uuid"])
        write_sector(self.target, 0, b"m"*512)
        self.assertEqual(self.source.read_bytes(), before)

    def test_compact_clone_sparse_permuted_and_zero(self):
        publish(self.source, MAX_BLOCKS, [0, 1], lambda i: ZERO if i else b"a"*BLOCK)
        with self.source.open("r+b") as stream:
            stream.seek(BLOCK)
            stream.write(bytes.fromhex("01000000 feffffff"))
            stream.seek(BLOCK + 4*(MAX_BLOCKS-1))
            stream.write(bytes(4))
        self.assertEqual(clone(self.source, self.target, review=True)["allocated_blocks"], 2)
        fixed = clone(self.source, self.target, True, review=True)
        self.assertEqual(fixed["file_bytes"], DATA + MAX_BLOCKS*BLOCK)
        result = clone(self.source, self.target, False)
        self.assertEqual(result.info()["allocated_blocks"], 1)
        self.assertEqual(result.slots[-1], 0)
        self.assertTrue(compare(self.source, self.target)["equal"])

    def test_clone_review_space_and_revalidation(self):
        create(self.source, 2, True)
        with patch("vdi.disk_usage") as usage:
            usage.return_value.free = DATA - 1
            plan = clone(self.source, self.target, False, review=True)
            usage.assert_called_once_with(self.target.parent)
            self.assertEqual(plan["shortfall_bytes"], 1)
            with self.assertRaisesRegex(OSError, "requires"):
                clone(self.source, self.target, False)
            self.assertFalse(self.target.exists())
            usage.return_value.free = DATA
            self.assertEqual(clone(self.source, self.target, False, review=True)["shortfall_bytes"], 0)
            write_sector(self.source, 5, b"m"*512)
            with self.assertRaisesRegex(OSError, "requires"):
                clone(self.source, self.target, False)
        with locked(self.source), self.assertRaises(OSError):
            clone(self.source, self.target, False, review=True)
        self.target.write_bytes(b"other")
        with self.assertRaises(FileExistsError):
            clone(self.source, self.target, False, review=True)
        self.assertEqual(self.target.read_bytes(), b"other")

    def test_permuted_map_and_explicit_zero(self):
        publish(self.source, 3, [0, 1], lambda i: bytes([i+1])*BLOCK)
        with self.source.open("r+b") as stream:
            stream.seek(BLOCK)
            stream.write(bytes.fromhex("01000000 00000000 feffffff"))
        image = clone(self.source, self.target)
        with locked(self.target) as stream:
            self.assertEqual(image.read(stream, 0), b"\x02"*BLOCK)
            self.assertEqual(image.read(stream, 1), b"\x01"*BLOCK)
            self.assertEqual(image.read(stream, 2), ZERO)

    def test_compare_growth_and_cli(self):
        create(self.source, 2)
        write_sector(self.source, 4095, b"a"*512)
        clone(self.source, self.target, True, size_mib=4)
        with self.assertRaisesRegex(ValueError, "equal virtual"):
            compare(self.source, self.target)
        with self.assertRaisesRegex(ValueError, "larger second"):
            compare(self.target, self.source, verify_growth=True)
        command = [sys.executable, Path(__file__).with_name("vdi.py"),
                   "compare", self.source, self.target, "--verify-growth"]
        report = json.loads(subprocess.check_output(command))
        self.assertTrue(report["growth_verified"])
        self.assertFalse(report["equal"])
        self.assertEqual(report["added_sectors"], 4096)
        self.assertEqual(report["changed_sectors"], 0)
        for sector in (4095, 4096, 8191):
            write_sector(self.target, sector, b"b"*512)
        before = [p.read_bytes() for p in (self.source, self.target)]
        report = json.loads(subprocess.check_output(command))
        self.assertFalse(report["growth_verified"])
        self.assertEqual(report["changed_original_sectors"], 1)
        self.assertEqual(report["nonzero_added_sectors"], 2)
        self.assertEqual(report["changed_sectors"], 3)
        self.assertEqual(report["ranges"], [dict(first_sector=4095, sector_count=2),
                                            dict(first_sector=8191, sector_count=1)])
        self.assertEqual(before, [p.read_bytes() for p in (self.source, self.target)])

    def test_compare_growth_sparse_limit_and_identity(self):
        source = create(self.source, 1)
        create(self.target, MAX_BLOCKS)
        with patch("vdi.Image.read", side_effect=AssertionError("read a hole")):
            report = compare(self.source, self.target, verify_growth=True)
        self.assertTrue(report["growth_verified"])
        self.assertEqual(report["added_sectors"], (MAX_BLOCKS-1)*2048)
        with self.target.open("r+b") as stream:
            stream.seek(392)
            stream.write(source.disk_id.bytes_le)
        report = compare(self.source, self.target, verify_growth=True)
        self.assertTrue(report["same_uuid"])
        self.assertEqual(report["changed_sectors"], 0)
        self.assertFalse(report["growth_verified"])

    def test_compare_logical_sectors_and_cli(self):
        create(self.source, 3)
        create(self.target, 3, True)
        self.assertTrue(compare(self.source, self.target)["equal"])
        for sector in (0, 2047, 2048, 2049, 6143):
            write_sector(self.source, sector, b"M"*512)
        before = [p.read_bytes() for p in (self.source, self.target)]
        output = subprocess.check_output([sys.executable, Path(__file__).with_name("vdi.py"),
                                          "compare", self.source, self.target])
        report = json.loads(output)
        self.assertFalse(report["same_uuid"])
        self.assertFalse(report["equal"])
        self.assertEqual(report["changed_sectors"], 5)
        self.assertEqual(report["range_count"], 3)
        self.assertEqual(report["omitted_ranges"], 0)
        self.assertEqual(report["ranges"], [
            dict(first_sector=0, sector_count=1),
            dict(first_sector=2047, sector_count=3),
            dict(first_sector=6143, sector_count=1)])
        self.assertEqual(report["ranges"], compare(self.target, self.source)["ranges"])
        self.assertEqual(before, [p.read_bytes() for p in (self.source, self.target)])

    def test_compare_sparse_and_bounded_ranges(self):
        create(self.source, MAX_BLOCKS)
        block = (b"X"*512 + bytes(512))*1024
        publish(self.target, MAX_BLOCKS, [MAX_BLOCKS-1], lambda _: block)
        report = compare(self.source, self.target)
        self.assertEqual(report["changed_sectors"], 1024)
        self.assertEqual(report["range_count"], 1024)
        self.assertEqual(report["omitted_ranges"], 1008)
        self.assertEqual(len(report["ranges"]), 16)
        self.assertEqual(report["ranges"][-1]["first_sector"], (MAX_BLOCKS-1)*2048 + 30)

    def test_compare_explicit_zero_and_physical_order(self):
        publish(self.source, 3, [0, 1], lambda i: bytes([i+1])*BLOCK)
        with self.source.open("r+b") as stream:
            stream.seek(BLOCK)
            stream.write(bytes.fromhex("01000000 00000000 feffffff"))
        clone(self.source, self.target, True)
        self.assertTrue(compare(self.source, self.target)["equal"])
        self.target.write_bytes(self.source.read_bytes())
        self.assertTrue(compare(self.source, self.target)["same_uuid"])

    def test_compare_rejects_unsafe_or_incompatible_disks(self):
        create(self.source, 2)
        create(self.target, 1)
        with self.assertRaisesRegex(ValueError, "capacities"):
            compare(self.source, self.target)
        with locked(self.target), self.assertRaises(OSError):
            compare(self.source, self.target)
        with self.assertRaises(OSError):
            compare(self.source, self.source)
        with self.target.open("r+b") as stream:
            stream.seek(BLOCK)
            stream.write(bytes(4))
        with self.assertRaisesRegex(ValueError, "out-of-range"):
            compare(self.source, self.target)

    def test_invalid_metadata(self):
        publish(self.source, 3, [0, 1], lambda _: ZERO)
        original = self.source.read_bytes()
        for offset, value in ((64, 0), (68, 1), (72, 399), (76, 4), (76, 2), (80, 1),
                              (340, 512), (344, BLOCK), (352, 256), (360, 4096),
                              (368, 0), (376, 512), (380, 1), (384, MAX_BLOCKS+1),
                              (388, 3), (424, 1), (440, 1), (468, 0),
                              (BLOCK, 1), (BLOCK, 2), (BLOCK, FREE)):
            with self.subTest(offset=offset, value=value):
                damaged = bytearray(original)
                pack_into("<I", damaged, offset, value)
                self.source.write_bytes(damaged)
                with self.assertRaises(ValueError):
                    clone(self.source, self.target)
                self.assertFalse(self.target.exists())
                self.assertEqual(self.source.read_bytes(), damaged)
        for length in (511, BLOCK+2, len(original)-1):
            self.source.write_bytes(original[:length])
            with self.assertRaises(ValueError):
                clone(self.source, self.target)

    def test_alias_and_no_overwrite(self):
        create(self.source, 1)
        os.link(self.source, self.target)
        with locked(self.source):
            with self.assertRaises(OSError):
                with locked(self.target):
                    self.fail("second alias lock succeeded")
            if os.name == "nt":
                with self.assertRaises(OSError):
                    with self.target.open("r+b"):
                        self.fail("writer opened locked disk")
        with self.assertRaises(FileExistsError):
            clone(self.source, self.target)
        with self.assertRaises(FileExistsError):
            create(self.source, 1)
        self.assertTrue(self.source.samefile(self.target))

    def test_reject_bad_capacity_and_special_files(self):
        for size in (-1, 0, MAX_BLOCKS+1):
            with self.assertRaises(ValueError):
                create(self.source, size)
        self.source.mkdir()
        for path in (self.source, Path(os.devnull), self.root/"disk.raw"):
            with self.assertRaises(ValueError):
                clone(path, self.target)
        self.assertFalse(self.target.exists())

    def test_maximum_dynamic_capacity(self):
        image = create(self.source, MAX_BLOCKS)
        self.assertEqual(self.source.stat().st_size, DATA)
        self.assertEqual(image.info()["capacity_bytes"], 256 * (1 << 30))
        with locked(self.source) as stream:
            self.assertEqual(image.read(stream, MAX_BLOCKS-1), ZERO)

    def test_concurrent_destination(self):
        def competing_writer(_):
            if not self.target.exists():
                self.target.write_bytes(b"existing data")
            return ZERO

        with self.assertRaises(FileExistsError):
            publish(self.target, 1, [0], competing_writer)
        self.assertEqual(self.target.read_bytes(), b"existing data")
        self.assertEqual(list(self.root.iterdir()), [self.target])

    def test_sector_io(self):
        for path, fixed in ((self.source, False), (self.target, True)):
            image = create(path, 2, fixed)
            for sector in (4095, 2047, 2048, 0):
                payload = sector.to_bytes(2, "little")*256
                self.assertEqual(read_sector(path, sector), bytes(512))
                updated = write_sector(path, sector, payload)
                self.assertEqual(updated.disk_id, image.disk_id)
                self.assertEqual(read_sector(path, sector), payload)
            self.assertEqual(path.stat().st_size, DATA + 2*BLOCK)
            self.assertEqual(read_sector(path, 4094), bytes(512))
            self.assertEqual(read_sector(path, 2047), bytes.fromhex("ff07")*256)
            write_sector(path, 2048, b"W"*512)
            self.assertEqual(path.stat().st_size, DATA + 2*BLOCK)
            self.assertEqual(read_sector(path, 2048), b"W"*512)

    def test_sector_cli(self):
        def command(action, *args, expected=0):
            cli = Path(__file__).with_name("vdi.py")
            result = subprocess.run([sys.executable, cli, action, self.source, *args],
                                    text=True, capture_output=True, timeout=20)
            self.assertEqual(result.returncode, expected, result.stderr)
            return result.stdout.strip()

        command("create", "2")
        command("write-sector", "5", "ab", expected=2)
        command("write-sector", "5", "ab"*512)
        self.assertEqual(command("read-sector", "5"), "ab"*512)
        interrupt_write(self.source, 2)
        self.assertEqual(json.loads(command("inspect"))["pending_sector"], 2050)
        command("validate", expected=2)
        command("recover")
        command("validate")
        self.assertEqual(command("read-sector", "2050"), "4d"*512)
        self.assertEqual(command("read-sector", "5"), "ab"*512)

    def test_invalid_sector_requests(self):
        create(self.source, 1)
        before = self.source.read_bytes()
        for sector, count in ((-1, 512), (2048, 512), (3, 511), (1, 513)):
            with self.assertRaises(ValueError):
                write_sector(self.source, sector, bytes(count))
        os.link(self.source, self.target)
        with locked(self.source):
            with self.assertRaises(OSError):
                write_sector(self.target, 0, bytes(512))
        self.assertEqual(before, self.source.read_bytes())

    def test_process_exit_at_each_flush(self):
        for fixed in (False, True):
            for stage in range(1, 5):
                with self.subTest(fixed=fixed, stage=stage):
                    path = self.root/f"cut-{fixed}-{stage}.vdi"
                    create(path, 2, fixed)
                    write_sector(path, 1, b"A"*512)
                    interrupt_write(path, stage)
                    if stage < 4:
                        self.assertEqual(inspect_disk(path)["pending_sector"], 2050)
                        with self.assertRaises(ValueError):
                            clone(path, self.target)
                        with self.assertRaises(ValueError):
                            write_sector(path, 2, b"X"*512)
                    else:
                        self.assertNotIn("pending_sector", inspect_disk(path))
                    recover(path)
                    self.assertEqual(read_sector(path, 2050), b"M"*512)
                    self.assertEqual(read_sector(path, 1), b"A"*512)
                    before = path.read_bytes()
                    recover(path)
                    self.assertEqual(path.read_bytes(), before)

    def test_short_allocation_and_second_interruption(self):
        create(self.source, 2)
        interrupt_write(self.source, 1)
        with self.source.open("ab") as stream:
            stream.write(b"!"*8192)
        with patch("vdi.os.fsync", side_effect=OSError("storage full")):
            with self.assertRaises(OSError):
                recover(self.source)
        self.assertTrue(inspect_disk(self.source)["recovery_required"])
        recover(self.source)
        self.assertEqual(read_sector(self.source, 2048), bytes(512))
        self.assertEqual(read_sector(self.source, 2050), b"M"*512)

    def test_storage_full_during_allocation(self):
        create(self.source, 2)
        write_sector(self.source, 0, b"A"*512)

        def short_write(stream, offset, data):
            if offset == DATA + BLOCK:
                store(stream, offset, data[:1024])
                raise OSError(errno.ENOSPC, "storage full")
            store(stream, offset, data)

        with patch("vdi.store", side_effect=short_write):
            with self.assertRaises(OSError) as failed:
                write_sector(self.source, 4095, b"B"*512)
        self.assertEqual(failed.exception.errno, errno.ENOSPC)
        info = inspect_disk(self.source)
        self.assertEqual(info["allocated_blocks"], 1)
        self.assertEqual(info["pending_sector"], 4095)
        with self.source.open("rb") as raw:
            raw.seek(BLOCK + 4)
            self.assertEqual(raw.read(4), b"\xff"*4)
        recover(self.source)
        self.assertEqual(read_sector(self.source, 0), b"A"*512)
        self.assertEqual(read_sector(self.source, 4095), b"B"*512)

    def test_explicit_zero_and_reordered_blocks(self):
        publish(self.source, 3, [0, 1], lambda i: bytes([i+1])*BLOCK)
        with self.source.open("r+b") as raw:
            raw.seek(BLOCK)
            raw.write(bytes.fromhex("01000000 00000000 feffffff"))
        write_sector(self.source, 4096, b"C"*512)
        write_sector(self.source, 0, b"D"*512)
        self.assertEqual(read_sector(self.source, 0), b"D"*512)
        self.assertEqual(read_sector(self.source, 1), bytes([2])*512)
        self.assertEqual(read_sector(self.source, 2048), bytes([1])*512)
        self.assertEqual(read_sector(self.source, 4096), b"C"*512)
        self.assertEqual(read_sector(self.source, 4097), bytes(512))

    def test_interrupted_mapping(self):
        create(self.source, 2)
        interrupt_write(self.source, 2)
        with self.source.open("r+b") as stream:
            stream.seek(BLOCK+4)
            stream.write(bytes(4))
        recover(self.source)
        self.assertEqual(read_sector(self.source, 2050), b"M"*512)

    def test_corrupt_or_foreign_journal(self):
        create(self.source, 2)
        interrupt_write(self.source, 1)
        original = self.source.read_bytes()
        for offset in (LOG, LOG+128, LOG+1023, 392, 408, BLOCK, 388):
            damaged = bytearray(original)
            damaged[offset] ^= 4
            self.source.write_bytes(damaged)
            with self.assertRaises(ValueError):
                recover(self.source)
            self.assertEqual(self.source.read_bytes(), damaged)

    def test_interruption(self):
        create(self.source, 2)
        for point in ("fsync", "link"):
            with patch("vdi.os."+point, side_effect=OSError("interrupted")):
                with self.assertRaises(OSError):
                    clone(self.source, self.target, fixed=True)
            self.assertEqual(list(self.root.iterdir()), [self.source])
        blocks = iter((ZERO, b"x"*BLOCK))
        with self.assertRaisesRegex(ValueError, "verification"):
            publish(self.target, 1, [0], lambda _: next(blocks))
        self.assertEqual(list(self.root.iterdir()), [self.source])


if __name__ == "__main__":
    unittest.main()
