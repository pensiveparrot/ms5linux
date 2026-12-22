"""MS5P framing conformance tests for the host and freestanding Rust library."""
from dataclasses import replace
from io import BytesIO
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from build import ROOT, toolchain
from ms5p import Frame, data_frames, decode, read_serial

SOURCE = ROOT/"protocol/ms5p"
DATA = (SOURCE/"data.bin").read_bytes()
RECEIPT = (SOURCE/"receipt.serial").read_bytes()


class Framing(unittest.TestCase):
    def test_rust(self):
        rustc, _ = toolchain()
        with TemporaryDirectory() as folder:
            exe = Path(folder)/"ms5p.exe"
            command = [rustc, "--edition=2021", "-Dwarnings", "--crate-name", "ms5p", SOURCE/"lib.rs"]
            subprocess.run([*command, "--crate-type=lib", "-o", exe.with_suffix(".rlib")], check=True)
            subprocess.run([*command, "--test", "-o", exe], check=True)
            subprocess.run([exe], check=True, timeout=30)

    def test_local_data_frames(self):
        data = decode(DATA)
        frames = data_frames(bytes(1275) + data.payload, data.message_id, 8, 2, 86400, 5)
        self.assertEqual(len(frames), 256)
        self.assertEqual(frames[-1].encode(), DATA)
        self.assertEqual(len(data_frames(b"", data.message_id, 1, 0, 1)), 1)
        for size, limit in ((257, 1), (262145, 1024), (1, 0), (1, 1025)):
            with self.assertRaises(ValueError):
                data_frames(bytes(size), data.message_id, 1, 0, 60, limit)

    def test_vectors(self):
        data = Frame(4, bytes(range(0, 256, 17)), 8, 2, 255, 256, 86400, bytes.fromhex("00ff804d35"))
        receipt = Frame(6, data.message_id[::-1], 0, 1, 0, 1, 1, bytes.fromhex("dead"))
        self.assertEqual(data.encode(5), DATA)
        self.assertEqual(decode(DATA), data)
        self.assertEqual(receipt.encode(serial=True), RECEIPT)
        self.assertEqual(read_serial(BytesIO(RECEIPT)), receipt)

    def test_stream_boundaries(self):
        class Slow(BytesIO):
            def read(self, n):
                return super().read(min(1, n))

        stream = Slow(RECEIPT + RECEIPT)
        self.assertEqual(read_serial(stream), read_serial(stream))
        self.assertEqual(stream.tell(), 2*len(RECEIPT))
        for end in range(len(RECEIPT)):
            with self.assertRaises(EOFError):
                read_serial(Slow(RECEIPT[:end]))
        for size in (0, 37, 41, 0xffffffff):
            stream = Slow(size.to_bytes(4, "big") + RECEIPT)
            with self.assertRaises(ValueError):
                read_serial(stream, 2)
            self.assertEqual(stream.tell(), 4)
        stream = Slow(RECEIPT[:4] + DATA)
        with self.assertRaises(ValueError):
            read_serial(stream)
        self.assertEqual(stream.tell(), 42)

    def test_invalid_headers(self):
        for offset, value in [(0, 1), (4, 0), (5, 9), (6, 1), (8, 1), (28, 9),
                              (30, 1), (32, 0), (33, 1), (37, 129)]:
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                decode(DATA[:offset] + bytes([value]) + DATA[offset+1:])
        for invalid in (DATA + b"x", DATA[:-1], DATA[:34] + bytes(4) + DATA[38:]):
            with self.assertRaises(ValueError):
                decode(invalid)
        for limit in (0, 4, 1025):
            with self.assertRaises(ValueError):
                decode(DATA, limit)

    def test_encoding_limits(self):
        frame = decode(DATA)
        for change in (dict(count=257), dict(lifetime=0), dict(hops=9), dict(kind=0),
                       dict(message_id=bytes(15)), dict(payload=bytes(1025))):
            with self.assertRaises(ValueError):
                replace(frame, **change).encode()
        for kind in range(1, 9):
            for size in (0, 1024):
                item = replace(frame, kind=kind, payload=bytes(size))
                self.assertEqual(decode(item.encode()), item)
                self.assertEqual(read_serial(BytesIO(item.encode(serial=True))), item)


if __name__ == "__main__":
    unittest.main()
