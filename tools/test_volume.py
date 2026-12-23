"""Check the home volume on the build host.

The kernel's storage code runs over a simulated disk that drops, reorders and
tears every write after the last flush. home.py implements the same format a
second time, so each side also has to read what the other one wrote."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import random
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from zlib import crc32

from build import HOME, OUT, ROOT, toolchain
import home
from vdi import locked, parse

PROGRAM = OUT/"check_volume.exe"
# Independent runs, side by side. Every cut run replays about 700 interruptions.
PARTS = {"limits": [()], "driver": [("driver",)],
         "histories": [(kind, n, n+6) for kind in ("histories", "buffered", "cached", "waiting") for n in range(0, 30, 6)],
         "cuts": [("cuts", n, n+2) for n in range(100, 124, 2)] + [("waiting-cuts", n, n+3) for n in range(0, 18, 3)]}


def check(*args):
    return subprocess.run([PROGRAM, *map(str, args)], capture_output=True, text=True, encoding="utf-8", timeout=300)


def setUpModule():
    subprocess.run([toolchain()[0], "--edition=2021", "-Dwarnings", "-Copt-level=2", "-Cdebug-assertions=yes",
                    "-Coverflow-checks=yes", "tools/check_volume.rs", "-o", PROGRAM], cwd=ROOT, check=True)


def summary(items, prefix=""):
    """Paths with length and checksum, the form that check_volume prints."""
    found = {}
    for name, value in items.items():
        if isinstance(value, dict):
            found[prefix + name] = "folder"
            found.update(summary(value, f"{prefix}{name}/"))
        else:
            found[prefix + name] = f"{len(value)} {crc32(value):08x}"
    return found


def printed(text):
    found = {}
    for line in text.splitlines():
        kind, rest = line.split(" ", 1)
        if kind == "folder":
            found[rest] = kind
        elif kind.isdigit():
            checksum, path = rest.split(" ", 1)
            found[path] = f"{kind} {checksum}"
    return found


def sample(seed):
    """Nested folders with sizes around the block and tree boundaries."""
    rng = random.Random(seed)
    sizes = (0, 1, 47, 4095, 4096, 4097, 8192, 40_000, 512*4096, 512*4096 + 1)

    def folder(depth):
        items = {}
        for _ in range(rng.randrange(1, 9)):
            name = "".join(rng.choice("abc XYZ.é東🐉-") for _ in range(rng.randrange(1, 30))).strip(" ") or "x"
            if name in (".", ".."):
                continue
            items[name] = folder(depth+1) if depth < 4 and rng.random() < .3 else rng.randbytes(rng.choice(sizes[:8]))
        return items
    return {**folder(0), "large": rng.randbytes(sizes[8 + seed % 2]), "many": {f"file {i}": b"%d" % i for i in range(700)}}


class Kernel(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with ThreadPoolExecutor(min(6, os.cpu_count() or 1)) as pool:
            jobs = {part: [(args, pool.submit(check, *args)) for args in runs] for part, runs in PARTS.items()}
        cls.results = {part: [(args, job.result()) for args, job in runs] for part, runs in jobs.items()}

    def verify(self, part):
        for args, result in self.results[part]:
            with self.subTest(args=args):
                self.assertEqual(result.returncode, 0, (result.stdout + result.stderr)[-1500:])

    def test_sizes_space_failures_and_damage(self):
        self.verify("limits")

    def test_driver_buffers(self):
        self.verify("driver")

    def test_random_histories_match_a_model(self):
        self.verify("histories")

    def test_every_interruption_keeps_the_old_or_new_state(self):
        self.verify("cuts")


class Format(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory(dir=OUT)
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.image = self.folder/"volume.bin"

    def test_large_folders_cost_no_more_than_small_ones(self):
        lines = check("growth", 16_000).stdout.splitlines()
        self.assertEqual([line.split()[0] for line in lines], ["1000", "4000", "16000"])
        for line in lines:
            reads = [float(n) for n in re.findall(r"([\d.]+) reads", line)]
            self.assertEqual(len(reads), 6)
            self.assertLessEqual(max(reads), 2.5, line)  # the scan before needed 1,000

    def test_python_reads_what_the_kernel_code_wrote(self):
        for seed in range(6):
            with self.subTest(seed=seed):
                result = check("image", self.image, seed)
                self.assertEqual(result.returncode, 0, result.stderr)
                data = self.image.read_bytes()
                volume = home.Reader(lambda block: data[block*4096:(block+1)*4096], len(data)//4096)
                found = {path: "folder" if node["kind"] == 2 else
                         f"{node['size']} {crc32(volume.data(node)):08x}" for path, node in volume.items.items()}
                self.assertEqual(found, printed(result.stdout))

    def test_kernel_code_reads_what_python_wrote(self):
        for seed in range(6):
            with self.subTest(seed=seed):
                items = sample(seed)
                blocks = home.Writer(home.stamp("2026-12-22 12:00")).image(items, bytes(range(16)))
                data = bytearray(max(1024, max(blocks) + 256)*4096)
                for block, content in blocks.items():
                    data[block*4096:block*4096+4096] = content
                self.image.write_bytes(data)
                result = check("open", self.image)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertTrue(result.stdout.startswith("state Ready"), result.stdout[:200])
                self.assertEqual(printed(result.stdout), summary(items))

    def test_reader_finds_every_changed_byte(self):
        items = sample(1)
        blocks = home.Writer(0).image(items, bytes(16))
        rng = random.Random(8)

        def changed(target=None, at=0):
            def read(block):
                data = blocks.get(block, bytes(4096))
                return data[:at] + bytes([data[at] ^ 1]) + data[at+1:] if block == target else data
            return home.Reader(read, 65_536)
        self.assertEqual((changed().top["generation"], changed().check()), (2, {}))
        self.assertEqual(changed(256, 9).top["generation"], 1)  # the older superblock takes over
        whole = summary(items)
        for block in rng.sample(sorted(blocks.keys() - {0, 256}), 40):
            with self.subTest(block=block):
                try:
                    volume = changed(block, rng.randrange(4096))
                except home.Damaged:
                    self.assertEqual(block, max(blocks.keys() - {0, 256}))  # the root folder
                    continue
                damaged = volume.check()
                self.assertEqual(len(damaged), 1)
                # Everything outside the damaged item is still there and intact.
                for path, node in volume.items.items():
                    if path not in damaged and node["kind"] == 1:
                        self.assertEqual(whole[path], f"{node['size']} {crc32(volume.data(node)):08x}")
                lost = whole.keys() - volume.items.keys()
                self.assertTrue(all(path.startswith(tuple(damaged)) for path in lost), lost)


class CommandLine(unittest.TestCase):
    ITEMS = {"Documents": {"note.txt": b"first\n", "NOTE.txt": b"second\n", "a:b?.txt": b"third", "nul": b"fourth"},
             "Empty": {}, "big": bytes(range(256))*300}

    def setUp(self):
        from rescue import layout
        folder = TemporaryDirectory(dir=OUT)
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.disk = self.folder/"guest.vdi"
        self.layout = layout(128)
        self.layout.blocks.pop(HOME//2048)
        for block, data in home.Writer(home.stamp("2027-03-04 05:06")).image(self.ITEMS, bytes(16)).items():
            self.layout.put(HOME + block*8, data)
        self.layout.write(self.disk)

    def run_tool(self, *args):
        return subprocess.run([sys.executable, ROOT/"tools/home.py", self.disk, *args], capture_output=True, text=True)

    def test_list_and_check(self):
        before = self.disk.read_bytes()
        rows = self.run_tool("list").stdout.splitlines()
        self.assertEqual(len(rows), 7)
        self.assertIn("2027-03-04 05:06       76800  /home/big", rows)
        self.assertIn("2027-03-04 05:06      folder  /home/Empty", rows)
        self.assertRegex(self.run_tool("check").stdout, r"^generation 2, 7 items, \d+ of \d+ blocks, every checksum matches")
        self.assertEqual(self.disk.read_bytes(), before)

    def test_copy_out(self):
        target = self.folder/"out"
        result = self.run_tool("get", "/home/Documents", target)
        self.assertEqual(result.returncode, 0, result.stderr)
        texts = sorted(p.read_bytes() for p in target.iterdir())
        self.assertEqual(texts, [b"first\n", b"fourth", b"second\n", b"third"])
        self.assertIn("already exists", self.run_tool("get", "Documents", target).stderr)
        self.assertIn("no such item", self.run_tool("get", "missing", self.folder/"new").stderr)
        self.assertEqual(self.run_tool("get", "big", self.folder/"big.bin").returncode, 0)
        self.assertEqual((self.folder/"big.bin").read_bytes(), self.ITEMS["big"])
        self.assertEqual(self.run_tool("get", "/home", self.folder/"all").returncode, 0)
        self.assertTrue((self.folder/"all/Empty").is_dir())

    def test_backup_partition_table_and_older_disks(self):
        from vdi import write_sector
        write_sector(self.disk, 1, bytes(512))
        self.assertEqual(len(self.run_tool("list").stdout.splitlines()), 7)
        write_sector(self.disk, 128*2048-1, bytes(512))
        self.assertIn("predates home volumes", self.run_tool("list").stderr)

    def test_damaged_header(self):
        from vdi import write_sector
        write_sector(self.disk, HOME + 256*8, bytes(512))
        result = self.run_tool("check")
        self.assertEqual(result.returncode, 1)
        self.assertRegex(result.stdout, r"^generation 1, 7 items, .* every checksum matches")
        self.assertIn("the last change may be missing", result.stderr)

    def test_damage_is_reported(self):
        from vdi import read_sector, write_sector
        with locked(self.disk) as stream:
            volume = home.open_disk(stream, parse(stream))
            block = volume.items["big"]["root"][0]
        sector = HOME + block*8
        write_sector(self.disk, sector, bytes([read_sector(self.disk, sector)[0] ^ 1]) + read_sector(self.disk, sector)[1:])
        result = self.run_tool("check")
        self.assertEqual(result.returncode, 1)
        self.assertIn("1 damaged", result.stdout)
        self.assertIn("damaged: /home/big: checksum of block", result.stderr)
        # The other files still come out.
        result = self.run_tool("get", "/home", self.folder/"rest")
        self.assertEqual((result.returncode, len(list((self.folder/"rest/Documents").iterdir()))), (1, 4))
        self.assertIn("damaged: /home/big", result.stderr)
        self.assertFalse((self.folder/"rest/big").exists())
        self.assertIn("get needs", self.run_tool("get", "big").stderr)


if __name__ == "__main__":
    unittest.main()
