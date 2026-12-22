"""Host-side VDI editor regression tests. All files live in disposable folders."""
from hashlib import sha256
import os
from pathlib import Path
from struct import pack_into
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from vdi import BLOCK, DATA, FREE, MAX_BLOCKS, ZERO, clone, create, locked, parse, publish


class Disks(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.source = self.root/"a.vdi"
        self.target = self.root/"b.vdi"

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
