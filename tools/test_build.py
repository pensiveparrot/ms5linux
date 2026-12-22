"""Check the layout assumptions used to install bootstrap page permissions."""
from struct import pack_into, unpack_from
import unittest

from build import OUT, audit, shell_image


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
        self.assertEqual(shell_image(self.payload), (OUT/"shell.bin").read_bytes())

    def test_reject_bad_user_image(self):
        for offset, value in [(40, 8192), (48, 1), (144, 1), (264+8, 4097),
                              (264+36, 0xe0000020), (304+36, 0x60000040)]:
            with self.subTest(offset=offset):
                changed = self.payload.copy()
                pack_into("<I", changed, self.pe + offset, value)
                with self.assertRaises(ValueError):
                    shell_image(changed)


if __name__ == "__main__":
    unittest.main()
