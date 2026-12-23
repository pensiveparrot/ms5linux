"""Check the JPEG decoder of the desktop against pictures with known colors."""
from pathlib import Path
from struct import pack
import subprocess
from tempfile import TemporaryDirectory
import unittest
from zlib import compress, crc32

from build import OUT, ROOT, toolchain
from picture import encode

PROGRAM = OUT/"check_picture.exe"
SIZE = 150, 100


def color(x, y):
    """Smooth colors, a black area and a thin red line."""
    if x < 40:
        return (200, 30, 45) if y == 50 else (11, 10, 13)
    return 40 + x, 60 + y, 250 - x


def png(width, height, paint):
    rows = b"".join(b"\0" + bytes(v for x in range(width) for v in paint(x, y)) for y in range(height))

    def chunk(kind, data):
        return pack(">I", len(data)) + kind + data + pack(">I", crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) + chunk(b"IDAT", compress(rows)) + chunk(b"IEND", b"")


class Decoder(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        subprocess.run([toolchain()[0], "--edition=2021", "-Dwarnings", "-Copt-level=2", "-Cdebug-assertions=yes", "-Coverflow-checks=yes",
                        "tools/check_picture.rs", "-o", PROGRAM], cwd=ROOT, check=True)
        cls.folder = TemporaryDirectory()
        cls.file = Path(cls.folder.name)/"test.jpg"
        cls.file.write_bytes(encode(png(*SIZE, color), 95))

    @classmethod
    def tearDownClass(cls):
        cls.folder.cleanup()

    def draw(self, width, height, file=None):
        data = subprocess.run([PROGRAM, file or self.file, str(width), str(height)], capture_output=True, check=True).stdout
        self.assertEqual(len(data), width*height*3)
        return lambda x, y: tuple(data[(y*width + x)*3:][:3])

    def near(self, found, wanted, most, place):
        self.assertLessEqual(max(abs(a-b) for a, b in zip(found, wanted)), most, (place, found, wanted))

    def test_same_size(self):
        pixel = self.draw(*SIZE)
        for y in range(0, 100, 3):
            for x in (*range(0, 36, 5), *range(45, 150, 7)):
                self.near(pixel(x, y), color(x, y), 14 if x < 40 else 5, (x, y))
        # A red line of one pixel stays red and thin.
        self.near(pixel(20, 50), (200, 30, 45), 16, "line")
        self.near(pixel(20, 53), (11, 10, 13), 8, "beside the line")

    def test_other_sizes(self):
        for scale in (.4, .75, 1.6, 3):
            pixel = self.draw(round(150*scale), round(100*scale))
            for x, y in ((60, 20), (100, 50), (140, 90), (10, 20)):
                self.near(pixel(round(x*scale), round(y*scale)), color(x, y), 6, (scale, x, y))

    def test_other_shapes_cut_the_far_side(self):
        pixel = self.draw(100, 100)  # keeps the left and the full height
        for x, y in ((10, 10), (60, 40), (95, 95)):
            self.near(pixel(x, y), color(x, y), 6, (x, y))

    def test_damaged_files(self):
        result = subprocess.run([PROGRAM, self.file, "damage"], capture_output=True, text=True)
        self.assertEqual((result.returncode, result.stdout[:19]), (0, "PASS damaged files "), result.stderr[-600:])

    def test_emblem_at_every_size(self):
        result = subprocess.run([PROGRAM, "emblem"], capture_output=True, text=True, check=True).stdout.splitlines()
        for line in result[:-1]:
            side, crimson, ivory, most, corners = map(int, line.split())
            self.assertLessEqual(most, 255, line)
            if side >= 16:
                # A ring of crimson, a smaller crescent of ivory and empty corners.
                self.assertTrue(150 < crimson < 400 and 20 < ivory < 120 and corners == 0, line)
        self.assertEqual(result[-1], "(0, 0) (0, 0) 16777215")
        masks = (ROOT/"desktop/art/emblem.bin").read_bytes()
        self.assertEqual(len(masks), 2*256*256)
        # No point is crimson and ivory at once.
        self.assertLess(max(a + b for a, b in zip(masks[:65536], masks[65536:])), 300)

    def test_pictures_leave_the_icon_side_dark(self):
        files = sorted((ROOT/"desktop/art").glob("*.jpg"))
        self.assertEqual(len(files), 10)
        for file in files:
            pixel = self.draw(1280, 800, file)
            # Icons and their names lie on the calm side.
            dark = [max(pixel(x, y)) for x in range(20, 230, 14) for y in range(20, 700, 34)]
            self.assertLess(max(dark), 130, file.name)  # a petal may drift there
            self.assertLess(sum(dark)/len(dark), 24, file.name)


if __name__ == "__main__":
    unittest.main()
