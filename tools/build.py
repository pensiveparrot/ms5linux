"""Build the persistent VDI and live ISO with Python, rustc and LLD."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from struct import pack, pack_into, unpack_from
from uuid import UUID
from zlib import crc32

import home
import samples
from vdi import BLOCK, ZERO, publish
from live_iso import iso

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "build"
BLOCKS = 128
SECTORS = BLOCKS * 2048
ESP = 2048
LENGTH = 96 * 2048
SNAPSHOT = 17 * 512
ROOT_SECTORS = 34
# The home partition follows the programs and ends before the last MiB, which
# holds the backup GPT. Both ends are whole MiB, so tools can copy it by block.
HOME = 98 * 2048
# Files of a new home volume get this date in every build.
HOME_DATE = "2026-12-22 12:00"
# Independent compiler processes. Each output has its own files, so the
# order cannot affect the bytes. Four keeps peak memory near 1 GiB.
JOBS = min(4, os.cpu_count() or 1)


def snapshot_v2(files=()):
    records = bytearray(SNAPSHOT-512)
    for i, (name, text) in enumerate(files):
        if i >= 32 or not 1 <= len(name) <= 16 or not 1 <= len(text) <= 240:
            raise ValueError("invalid file extent")
        pack_into("<16s240s", records, 256*i, name, text)
    header = b"MS5FS002" + bytes(500)
    return header + pack("<I", crc32(header + records)) + records


# True grants a read-only snapshot of the file named by argument one.
PROGRAMS = {"calc": False, "wc": True, "grep": True, "vmem": False, "ms5p": True}


def identity(data):
    return UUID(bytes=hashlib.sha256(data).digest()[:16], version=4).bytes_le


def home_volume(programs=None, linux=None):
    """Used blocks of a new home volume. It grows into its partition when mounted."""
    items = {".trash": {}, **home.seed(ROOT/"seed"), "Programs": {**samples.programs(), **(programs or {})}}
    if linux:
        items["Linux"] = linux  # what packages.py collected
    return home.Writer(home.stamp(HOME_DATE)).image(items, identity(b"ms5-home-volume"))


def home_image():
    """The same blocks as records of number and contents, for the live image."""
    return b"".join(pack("<I", block) + data for block, data in sorted(home_volume().items()))


class Disk:
    """Only materialize touched MiB blocks, including the backup GPT."""

    def __init__(self, blocks=BLOCKS):
        self.sectors = blocks * (BLOCK // 512)
        self.blocks = {}
        self.kept, self.source = frozenset(), None

    def keep(self, span, indices, read):
        """Take a span of MiB blocks from another disk. Only these indices hold data."""
        for index in span:
            self.blocks.pop(index, None)
        self.kept, self.source = frozenset(indices), read

    def indices(self):
        return self.blocks.keys() | self.kept

    def read(self, index):
        return self.source(index) if index in self.kept else self.blocks.get(index, ZERO)

    def put(self, sector, data):
        offset = sector * 512
        if sector < 0 or offset + len(data) > self.sectors * 512:
            raise ValueError("disk bounds")
        while data:
            index, start = divmod(offset, BLOCK)
            if index not in self.blocks:
                self.blocks[index] = bytearray(BLOCK)
            length = min(BLOCK - start, len(data))
            self.blocks[index][start:start + length] = data[:length]
            offset += length
            data = data[length:]

    def gpt(self, program, *, home=True, programs=None, linux=None):
        """Partition the disk. Disks made before home volumes have three entries.
        More programs go into /home/Programs, and files of Linux into /home/Linux."""
        mbr = bytearray(512)
        pack_into("<B3sB3sII", mbr, 446, 0, bytes([0, 2, 0]), 238,
                  bytes([255]*3), 1, self.sectors - 1)
        mbr[510:] = b"\x55\xaa"
        self.put(0, mbr)
        entries = bytearray(128 * 128)
        kind = UUID("c12a7328-f81f-11d2-ba4b-00a0c93ec93b")
        pack_into("<16s16sQQQ72s", entries, 0, kind.bytes_le, identity(b"ms5-esp"),
                  ESP, ESP + LENGTH - 1, 0, "MS5 EFI".encode("utf-16le"))
        root = ESP + LENGTH
        pack_into("<16s16sQQQ72s", entries, 128, identity(b"ms5-type"),
                  identity(b"ms5-marker"), root, root + ROOT_SECTORS - 1, 0, "MS5 root".encode("utf-16le"))
        pack_into("<16s16sQQQ72s", entries, 256, identity(b"ms5-program"),
                  identity(b"ms5-apps"), root + ROOT_SECTORS, root + ROOT_SECTORS - 1 + len(program)//512, 1 << 60, "MS5 apps".encode("utf-16le"))
        if home:
            if root + ROOT_SECTORS + len(program)//512 > HOME:
                raise ValueError("programs reach the home partition")
            pack_into("<16s16sQQQ72s", entries, 384, identity(b"ms5-home"), identity(b"ms5-files"),
                      HOME, self.sectors - 2049, 0, "MS5 home".encode("utf-16le"))
            for block, data in home_volume(programs, linux).items():
                self.put(HOME + block*8, data)
        self.put(root + ROOT_SECTORS, program)
        self.put(root, snapshot_v2() * 2)
        last = self.sectors - 1
        for current, backup, table in [(1, last, 2), (last, 1, last - 32)]:
            header = bytearray(pack("<8sIIIIQQQQ16sQIII", b"EFI PART", 65536,
                                    92, 0, 0, current, backup, 34, last - 33,
                                    identity(b"ms5-disk"), table, 128, 128, crc32(entries)))
            pack_into("<I", header, 16, crc32(header))
            self.put(current, header)
            self.put(table, entries)

    def fat(self, payload):
        # One sector per cluster. Clusters 2, 3, 4 are directories.
        fat_size = 1536
        first = ESP + 32 + 2 * fat_size
        count = (len(payload) + 511) // 512
        if not count or count + 3 > ESP + LENGTH - first:
            raise ValueError("invalid EFI payload size")
        boot = bytearray(512)
        pack_into("<3s8sHBHBHHBHHHIIIHHIHH", boot, 0, b"\xeb\x58\x90",
                  b"MS5LINUX", 512, 1, 32, 2, 0, 0, 248, 0, 63, 255,
                  ESP, LENGTH, fat_size, 0, 0, 2, 1, 6)
        pack_into("<BBBI11s8s", boot, 64, 128, 0, 41, 5, b"NO NAME    ", b"FAT32   ")
        boot[510:] = b"\x55\xaa"
        info = bytearray(512)
        info[:4] = b"RRaA"
        pack_into("<4sII", info, 484, b"rrAa", 0xffffffff, 0xffffffff)
        info[510:] = boot[510:]
        for offset in [0, 6]:
            self.put(ESP + offset, boot + info)
        chain = [0xffffff8] + [0xfffffff]*4 + list(range(6, 5 + count)) + [0xfffffff]
        for start in (ESP + 32, ESP + 32 + fat_size):
            self.put(start, pack(f"<{len(chain)}I", *chain))

        def entry(name, cluster, size=0):
            return pack("<11sB8xH4xHI", name.ljust(11), 32 if size else 16,
                        cluster >> 16, cluster & 65535, size)

        self.put(first, entry(b"EFI        ", 3))
        self.put(first + 1, entry(b".", 3) + entry(b"..", 0) + entry(b"BOOT       ", 4))
        self.put(first + 2, entry(b".", 4) + entry(b"..", 3)
                 + entry(b"BOOTX64 EFI", 5, len(payload)))
        self.put(first + 3, payload)

    def write(self, path, *, exclusive=False):
        digest = hashlib.sha256()
        for index in sorted(self.blocks):
            digest.update(pack("<I", index))
            digest.update(self.blocks[index])
        ids = identity(digest.digest()) + identity(b"mod" + digest.digest())
        publish(path, self.sectors // 2048, self.blocks, self.blocks.__getitem__, ids=ids, replace=not exclusive)


def audit(payload, link_map):
    pe = unpack_from("<I", payload, 60)[0]
    # Keep the PE layout synchronized with boot/paging.rs.
    count = unpack_from("<H", payload, pe + 6)[0]
    if not count or pe > 3500 or unpack_from("<H", payload, pe + 20)[0] != 240:
        raise ValueError("unsupported EFI header")
    first = pe + 264
    size, rva = unpack_from("<II", payload, first + 8)
    if rva != 4096 or not 0 < size <= 1048576:
        raise ValueError("unsupported EFI text layout")
    end = (rva + size + 4095) & ~4095
    for i in range(count):
        section = first + 40*i
        flags = unpack_from("<I", payload, section + 36)[0]
        if bool(flags & 0x20000000) != (i == 0) or (i == 0 and flags & 0x80000000):
            raise ValueError("unexpected executable section permissions")
        if i and unpack_from("<I", payload, section + 12)[0] < end:
            raise ValueError("section overlaps EFI text pages")
    if unpack_from("<II", payload, pe + 144) != (0, 0):
        raise ValueError("unexpected imports")
    # LLD lists public and private symbols after the Lib:Object column header.
    rows = link_map.split("Lib:Object", 1)
    if len(rows) != 2:
        raise ValueError("missing LLD input inventory")
    symbols = [row.split() for row in rows[1].splitlines() if ":" in row and not row.strip().startswith("entry point at ")]
    if not any(row[1:2] == ["efi_main"] for row in symbols):
        raise ValueError("missing EFI entry")
    for row in symbols:
        if len(row) == 4 and row[1] == "__ImageBase" and row[-1] == "<linker-defined>":
            continue
        if len(row) < 4 or row[-1] != "boot.obj":
            raise ValueError(f"unexpected link input {row[-1]}")


def test_archive_rejection(linker, obj):
    # Same guest object inside a static library, with no dynamic imports.
    library = OUT/"negative.lib"
    subprocess.run([linker, "-flavor", "link", "/lib", "/machine:x64",
                    "/out:build/negative.lib", obj], cwd=ROOT, check=True)
    subprocess.run([linker, "-flavor", "link", "/entry:efi_main",
                    "/subsystem:efi_application", "/nodefaultlib", "/timestamp:0",
                    "/map:build/negative.map", "/machine:x64", "/out:build/negative.efi", library],
                   cwd=ROOT, check=True)
    try:
        audit((OUT/"negative.efi").read_bytes(), (OUT/"negative.map").read_text())
    except ValueError as error:
        if str(error) == "unexpected link input negative:boot.obj":
            print("PASS static archive rejected")
            return
        raise
    raise RuntimeError("static archive was accepted")


def user_base(name):
    # The shell and probe workers live above the fixed stack, heap and TLS.
    return 0x100020000 if name == "shell" else 0x100000000


def user_image(payload, *, shell=False):
    """Pack a fixed-address user program as entry offset followed by RX and RO pages."""
    if len(payload) < 64 or payload[:2] != b"MZ":
        raise ValueError("missing PE header")
    pe = unpack_from("<I", payload, 60)[0]
    if (pe + 264 > len(payload) or payload[pe:pe+4] != b"PE\0\0" or
            unpack_from("<H", payload, pe+4)[0] != 0x8664 or
            unpack_from("<H", payload, pe+20)[0] != 240 or
            unpack_from("<H", payload, pe+24)[0] != 0x20b):
        raise ValueError("invalid x86-64 user header")
    count = unpack_from("<H", payload, pe+6)[0]
    if count not in (2, 3) or pe + 264 + 40*count > len(payload):
        raise ValueError("invalid user section table")
    entry = unpack_from("<I", payload, pe+40)[0]
    if (unpack_from("<Q", payload, pe+48)[0] != user_base("shell" if shell else "app") or
            unpack_from("<II", payload, pe+144) != (0, 0)):
        raise ValueError("unexpected user image base or imports")
    image = bytearray()
    seen = set()
    for i in range(count):
        s = pe + 264 + 40*i
        name = bytes(payload[s:s+8]).rstrip(b"\0")
        length, rva, size, start = unpack_from("<IIII", payload, s+8)
        flags = unpack_from("<I", payload, s+36)[0]
        if name == b".pdata" and flags & 0xa0000000 == 0:
            continue  # no unwinder in the guest
        expected = (b".text", 0x60000000) if not seen else (b".rdata", 0x40000000)
        if (name, flags & 0xe0000000) != expected or rva != 4096 + len(image):
            raise ValueError(f"unsupported user section {name}")
        limit = 5*4096 if shell and name == b".text" else 4096
        if name in seen or not 0 < length <= size <= limit or start + size > len(payload):
            raise ValueError("bad user section extent")
        if name == b".text" and not rva <= entry < rva + length:
            raise ValueError("invalid user entry")
        seen.add(name)
        image.extend(payload[start:start+length])
        image.extend(bytes(-length % 4096))
    if len(seen) != 2:
        raise ValueError("incomplete user image")
    return pack("<I",entry) + image


DESKTOP_BASE = 0x110000000
DESKTOP_FLAGS = ("-Copt-level=3", "-Cno-redzone=yes", "-Coverflow-checks=no")
USER_FLAGS = ("-Copt-level=2", "-Cno-redzone=yes", "-Coverflow-checks=yes")


def desktop_image(payload):
    """Pack the graphical task as a segment table followed by its file-backed pages.

    Each 16-byte entry holds the page RVA, mapped pages, stored pages and access
    bits (1 execute, 2 write). The kernel supplies zeroed pages past the stored part.
    """
    pe = unpack_from("<I", payload, 60)[0]
    if (payload[:2] != b"MZ" or payload[pe:pe+4] != b"PE\0\0" or
            unpack_from("<HH", payload, pe+20)[0] != 240 or
            unpack_from("<Q", payload, pe+48)[0] != DESKTOP_BASE or
            unpack_from("<II", payload, pe+144) != (0, 0)):
        raise ValueError("unexpected desktop header, base or imports")
    entry = unpack_from("<I", payload, pe+40)[0]
    segments, pages, next_rva = [], bytearray(), 4096
    for i in range(unpack_from("<H", payload, pe+6)[0]):
        s = pe + 264 + 40*i
        name = bytes(payload[s:s+8]).rstrip(b"\0")
        length, rva, size, start = unpack_from("<IIII", payload, s+8)
        flags = unpack_from("<I", payload, s+36)[0]
        if name == b".pdata" and flags & 0xa0000000 == 0:
            continue  # no unwinder in the guest
        access = {0x60000000: 1, 0x40000000: 0, 0xc0000000: 2}.get(flags & 0xe0000000)
        if (access is None or not length or rva % 4096 or rva < next_rva
                or start + size > len(payload) or (access == 1) != (not segments)):
            raise ValueError(f"unsupported desktop section {name}")
        stored = bytes(payload[start:start+min(length, size)]).rstrip(b"\0")
        mapped = (length+4095)//4096
        kept = (len(stored)+4095)//4096
        segments.append((rva, mapped, kept, access))
        pages.extend(stored.ljust(kept*4096, b"\0"))
        next_rva = rva + mapped*4096
    first = segments[0] if segments else (0, 0, 0, 0)
    if len(segments) > 4 or next_rva > 0x2000000 or not first[0] <= entry < first[0]+first[1]*4096:
        raise ValueError("invalid desktop entry or extent")
    table = b"".join(pack("<IIII", *segment) for segment in segments).ljust(64, b"\0")
    return pack("<8sII", b"MS5GUI01", entry, len(segments)) + table + pages


def toolchain():
    target = "x86_64-pc-windows-gnu"
    base = Path(os.environ.get("RUST_TOOLCHAIN", Path.home()/".rustup"/"toolchains"/("stable-"+target)))
    rustc = base/"bin/rustc.exe"
    linker = base/"lib/rustlib"/target/"bin/rust-lld.exe"
    return rustc, linker


def source_files():
    """Every tracked input that can change a generated image."""
    desktop = [p for p in sorted((ROOT/"desktop").rglob("*.rs")) if p.name != "host.rs"]
    return [p.relative_to(ROOT).as_posix() for p in (
        *sorted((ROOT/"boot").glob("*.rs")), *sorted((ROOT/"user").glob("*.rs")),
        *desktop, *sorted(p for p in (ROOT/"desktop/art").iterdir() if p.suffix in (".jpg", ".bin")), ROOT/"protocol/ms5p/lib.rs", ROOT/"samples/hello.rs",
        *(p for p in sorted((ROOT/"seed").rglob("*")) if p.is_file()),
        *(ROOT/"tools"/name for name in ("build.py", "home.py", "live_iso.py", "samples.py", "vdi.py")))]


def compile_desktop(rustc, linker):
    # Coordinates wrap in the guest. The host tests build the same sources with
    # overflow checks on, and a possible panic still fails this link.
    subprocess.run([rustc, "--edition=2021", "--emit=obj", "-Cpanic=abort", *DESKTOP_FLAGS,
                    "desktop/main.rs", "-o", "build/desktop.obj"], cwd=ROOT, check=True)
    subprocess.run([linker, "-flavor", "link", "/entry:desktop", "/fixed",
                    f"/base:{DESKTOP_BASE:#x}", "/subsystem:native", "/nodefaultlib",
                    "/timestamp:0", "/map:build/desktop.map", "/out:build/desktop.exe",
                    "build/desktop.obj"], cwd=ROOT, check=True)
    (OUT/"desktop.bin").write_bytes(desktop_image((OUT/"desktop.exe").read_bytes()))


def compile_user(name, rustc, linker):
    subprocess.run([rustc, "--edition=2021", "--emit=obj", "-Cpanic=abort", *USER_FLAGS,
                    f"user/{name}.rs", "-o", f"build/{name}.obj"], cwd=ROOT, check=True)
    subprocess.run([linker, "-flavor", "link", f"/entry:{name}", "/fixed",
                    f"/base:{user_base(name):#x}", "/subsystem:native", "/nodefaultlib",
                    "/timestamp:0", f"/map:build/{name}.map", f"/out:build/{name}.exe",
                    f"build/{name}.obj"], cwd=ROOT, check=True)
    (OUT/f"{name}.bin").write_bytes(user_image((OUT/f"{name}.exe").read_bytes(), shell=name == "shell"))


def compile_efi(rustc, linker, dest, flags):
    obj, efi = dest/"boot.obj", dest/"boot.efi"
    subprocess.run([rustc, "--edition=2021", "--emit=obj", "-Cpanic=abort", *USER_FLAGS,
                    *flags, "boot/main.rs", "-o", obj], cwd=ROOT, check=True)
    subprocess.run([linker, "-flavor", "link", "/entry:efi_main",
                    "/subsystem:efi_application", "/nodefaultlib", "/timestamp:0",
                    f"/map:{dest/'boot.map'}", f"/out:{efi}", obj], cwd=ROOT, check=True)
    payload = efi.read_bytes()
    audit(payload, (dest/"boot.map").read_text())
    return obj, efi, payload


def installation_plan(payload, program):
    """Sparse 64 GiB layout. Publish the protective MBR over the marker last."""
    disk = Disk(65536)
    disk.gpt(program)
    disk.fat(payload)
    files = home_volume()
    records = {}
    for block, data in disk.blocks.items():
        for offset in range(0, BLOCK, 512):
            sector = data[offset:offset+512]
            lba = block*2048 + offset//512
            # Include empty sectors inside the GPT tables, boot executable,
            # application records and root so stale bytes cannot enter them.
            boot = ESP + 32 + 2*1536
            root = ESP + LENGTH
            if (any(sector) or lba < 34 or lba >= disk.sectors-33 or (lba - HOME)//8 in files
                    or boot <= lba < boot + 3 + (len(payload)+511)//512
                    or root <= lba < root + ROOT_SECTORS + len(program)//512):
                records[lba] = sector
    # Flush data before advertising it through either GPT header. LBA zero
    # retains the provisioning marker until the final full-sector write.
    publish = [disk.sectors-1, 1, 0]
    order = sorted(records.keys() - set(publish)) + publish
    return b"".join(pack("<Q", lba) + records[lba] for lba in order)


def parallel(tasks):
    """Run independent build steps together and re-raise the first failure."""
    with ThreadPoolExecutor(max_workers=JOBS) as pool:
        return [future.result() for future in [pool.submit(*task) for task in tasks]]


def catalog_records():
    program = bytearray()
    catalog = bytearray()
    for name, reads_file in PROGRAMS.items():
        if not name.isascii() or not name.isalnum() or len(name) > 16:
            raise ValueError("invalid program name")
        binary = (OUT/f"{name}.bin").read_bytes()
        header = pack("<8s4s16s484x", b"MS5APP02", binary[:4], name.encode())
        record = header + binary[4:]
        program.extend(record)
        catalog.extend(pack("<16sIB", name.encode(), crc32(record), reads_file))
    return program, catalog


def build(power_test=False):
    OUT.mkdir(exist_ok=True)
    rustc, linker = toolchain()
    versions = [subprocess.check_output(cmd, text=True).strip() for cmd in
                ([rustc, "-V"], [linker, "-flavor", "link", "--version"])]
    parallel([*((compile_user, name, rustc, linker) for name in ("shell", *PROGRAMS)),
              (compile_desktop, rustc, linker), (samples.compile_samples, rustc, linker)])
    program, catalog = catalog_records()
    (OUT/"apps.idx").write_bytes(catalog)
    dest = OUT/"power" if power_test else OUT
    live, installer, recovery = (OUT/name for name in ("live", "installer", "recovery"))
    for folder in (dest, live, installer, recovery):
        folder.mkdir(exist_ok=True)
    plan, gpt = installer/"plan.bin", recovery/"gpt.bin"
    main = [(compile_efi, rustc, linker, dest, ["--cfg", "power_test"] if power_test else [])]
    if not power_test:
        reference = Disk(65536)
        reference.gpt(program)
        (live/"programs.bin").write_bytes(program)
        (OUT/"home.bin").write_bytes(home_image())
        gpt.write_bytes(reference.blocks[0][512:34*512] + reference.blocks[65535][-33*512:])
        main += [(compile_efi, rustc, linker, live, ["--cfg", "live"]),
                 (compile_efi, rustc, linker, recovery, ["--cfg", "live", "--cfg", "recovery"])]
    (obj, efi, payload), *optical_payloads = parallel(main)
    if (b"CUT data-pending" in payload) != power_test:
        raise ValueError("unexpected power test configuration")
    if not power_test:
        test_archive_rejection(linker, obj)
    disk = Disk()
    disk.gpt(program)
    if power_test:
        disk.put(ESP + LENGTH, snapshot_v2([(b"marker", b"old"), (b"keep", b"unchanged")]) * 2)
    disk.fat(payload)
    path = dest/"ms5linux-x86_64.vdi"
    disk.write(path)
    files = [*(ROOT/name for name in source_files()), OUT/"shell.bin", OUT/"desktop.bin",
             *(OUT/f"{name}.bin" for name in PROGRAMS), OUT/"apps.idx", obj, efi, path]
    if not power_test:
        (live_obj, live_efi, live_payload), (rec_obj, rec_efi, rescue) = optical_payloads
        if b"MS5 LIVE root=ram" not in live_payload or b"MS5 root=ahci" in live_payload:
            raise ValueError("unexpected live storage configuration")
        optical = OUT/"ms5linux-x86_64.iso"
        optical.write_bytes(iso(live_payload))
        # The installer embeds the finished persistent payload, so it builds last.
        plan.write_bytes(installation_plan(payload, program))
        install_obj, install_efi, setup = compile_efi(rustc, linker, installer, ["--cfg", "installer"])
        if b"CUT installer" in setup or b"TEST installer" in setup:
            raise ValueError("diagnostic installer in normal build")
        setup_iso = OUT/"ms5linux-installer-x86_64.iso"
        setup_iso.write_bytes(iso(setup, installer=True))
        if (gpt.read_bytes() not in rescue or b"MS5 LIVE root=ram" not in rescue
                or b"MS5 root=ahci" in rescue or plan.read_bytes() in rescue):
            raise ValueError("unexpected recovery configuration")
        recovery_iso = OUT/"ms5linux-recovery-x86_64.iso"
        recovery_iso.write_bytes(iso(rescue, recovery=True))
        files.extend([OUT/"home.bin", live/"programs.bin", live_obj, live_efi, optical,
                      plan, install_obj, install_efi, setup_iso,
                      gpt, rec_obj, rec_efi, recovery_iso])
        for image in (recovery_iso, setup_iso, optical):
            print(image, hashlib.sha256(image.read_bytes()).hexdigest())
    manifest = {"host": [sys.version, *versions], "guest": ["EFI/BOOT/BOOTX64.EFI", *(f"GPT3/MS5APP02 {name}" for name in PROGRAMS)],
                "sha256": {f.relative_to(ROOT).as_posix(): hashlib.sha256(f.read_bytes()).hexdigest()
                           for f in files}}
    if not power_test:
        manifest["guest"].append("ISO/EFI/BOOT/BOOTX64.EFI with embedded MS5APP02 programs")
        manifest["guest"].append("Installer ISO with 64 GiB sparse installation plan")
        manifest["guest"].append("Recovery ISO with read-only snapshot selection and RAM root")
    manifest["guest"].append("Embedded MS5GUI01 desktop image in the persistent and live EFI payloads")
    (dest/"manifest.json").write_text(json.dumps(manifest, indent=2))
    print(path, manifest["sha256"][path.relative_to(ROOT).as_posix()])
    return path


if __name__ == "__main__":
    build()
