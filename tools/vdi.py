"""Offline editor for standalone VDI 1.1 disks in the ms5linux profile."""
import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import json
import os
from pathlib import Path
import stat
from struct import pack_into, unpack_from
from tempfile import TemporaryDirectory
from uuid import UUID, uuid4

BLOCK = 1 << 20
MAX_BLOCKS = BLOCK // 4
FREE = 0xffffffff
ZERO = bytes(BLOCK)
DATA = 2 * BLOCK


@dataclass(frozen=True)
class Image:
    fixed: bool
    slots: tuple
    disk_id: UUID

    def info(self):
        count = sum(slot < FREE - 1 for slot in self.slots)
        return dict(format="fixed" if self.fixed else "dynamic", uuid=str(self.disk_id),
                    capacity_bytes=len(self.slots)*BLOCK, allocated_blocks=count,
                    file_bytes=DATA + count*BLOCK)

    def read(self, stream, index):
        if not 0 <= index < len(self.slots):
            raise ValueError("block outside disk")
        slot = self.slots[index]
        if slot >= FREE - 1:
            return ZERO
        stream.seek(DATA + slot*BLOCK)
        data = stream.read(BLOCK)
        if len(data) != BLOCK:
            raise ValueError("short VDI block")
        return data


def parse(stream):
    stream.seek(0)
    h = stream.read(512)
    if len(h) != 512 or unpack_from("<III", h, 64) != (0xbeda107f, 0x10001, 400):
        raise ValueError("expected a VDI 1.1 header")
    kind, flags = unpack_from("<II", h, 76)
    if kind not in (1, 2) or flags or any(h[424:456]) or not any(h[392:408]):
        raise ValueError("unsupported variant, parent or disk ID")
    if unpack_from("<II", h, 340) != (BLOCK, DATA) or any(h[364:368]):
        raise ValueError("unsupported VDI offsets")
    for offset in (348, 456):
        cylinders, heads, sectors, size = unpack_from("<4I", h, offset)
        if size != 512 or (any((cylinders, heads, sectors)) and not
                           (1 <= cylinders <= 65535 and 1 <= heads <= 255 and 1 <= sectors <= 63)):
            raise ValueError("unsupported disk geometry")
    capacity, size, extra, blocks, used = unpack_from("<Q4I", h, 368)
    if (not 1 <= blocks <= MAX_BLOCKS or size != BLOCK or extra or capacity != blocks*BLOCK
            or used > blocks or (kind == 2 and used != blocks)):
        raise ValueError("inconsistent capacity or block geometry")
    if stream.seek(0, os.SEEK_END) != DATA + used*BLOCK:
        raise ValueError("VDI length mismatch")
    stream.seek(BLOCK)
    mapping = stream.read(4*blocks)
    if len(mapping) != 4*blocks:
        raise ValueError("truncated block map")
    slots = unpack_from(f"<{blocks}I", mapping)
    seen = bytearray(used)
    for slot in slots:
        if slot in (FREE, FREE-1):
            continue
        if slot >= used or seen[slot]:
            raise ValueError("out-of-range or overlapping VDI block")
        seen[slot] = 1
    if not all(seen):
        raise ValueError("unreferenced VDI data")
    return Image(kind == 2, slots, UUID(bytes_le=h[392:408]))


def check_path(path):
    if path.suffix.lower() != ".vdi" or (os.name == "nt" and
            (str(path).startswith("\\\\") or os.path.isreserved(path))):
        raise ValueError("expected a local .vdi file")


@contextmanager
def locked(path):
    """Exclude writers through hard links as well as the supplied filename."""
    check_path(path)
    before = path.lstat()
    if not stat.S_ISREG(before.st_mode):
        raise ValueError("expected a regular disk file")
    if os.name == "nt":
        import ctypes
        import msvcrt
        from ctypes import wintypes as w
        create = ctypes.WinDLL("kernel32", use_last_error=True).CreateFileW
        create.argtypes = (w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.DWORD, w.HANDLE)
        create.restype = w.HANDLE
        # GENERIC_READ, no sharing, OPEN_EXISTING, OPEN_REPARSE_POINT.
        handle = create(str(path), 0x80000000, 0, None, 3, 0x200000, None)
        if handle == w.HANDLE(-1).value:
            raise ctypes.WinError(ctypes.get_last_error())
        fd = msvcrt.open_osfhandle(handle, os.O_RDONLY | os.O_BINARY)
    else:
        import fcntl
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        if os.name != "nt":
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if not os.path.samestat(before, os.fstat(fd)):
            raise ValueError("disk identity changed")
        yield stream


def publish(path, blocks, indices, read, *, fixed=False, ids=None, replace=False):
    """Stage, flush and verify every mapped block before exposing the filename."""
    check_path(path)
    if not 1 <= blocks <= MAX_BLOCKS:
        raise ValueError(f"capacity must be 1..{MAX_BLOCKS} MiB")
    if not replace and os.path.lexists(path):
        raise FileExistsError(path)
    order = range(blocks) if fixed else sorted(indices)
    header = bytearray(DATA)
    pack_into("<64sIIIII", header, 0, b"<<< ms5linux developer disk >>>\n",
              0xbeda107f, 0x10001, 400, 2 if fixed else 1, 0)
    pack_into("<7I", header, 340, BLOCK, DATA, 0, 0, 0, 512, 0)
    pack_into("<Q4I", header, 368, blocks*BLOCK, BLOCK, 0, blocks, len(order))
    header[392:424] = ids or uuid4().bytes_le + uuid4().bytes_le
    pack_into("<I", header, 468, 512)
    header[BLOCK:BLOCK + 4*blocks] = b"\xff" * (4*blocks)
    for slot, index in enumerate(order):
        if not 0 <= index < blocks:
            raise ValueError("invalid block index")
        pack_into("<I", header, BLOCK + 4*index, slot)
    with TemporaryDirectory(dir=path.parent, prefix=".ms5-vdi-") as directory:
        stage = Path(directory)/"disk.tmp"
        with stage.open("xb+") as out:
            out.write(header)
            for index in order:
                out.write(read(index))
            out.flush()
            os.fsync(out.fileno())
            result = parse(out)
            for index in order:
                if result.read(out, index) != read(index):
                    raise ValueError("VDI verification failed")
        if replace:
            os.replace(stage, path)
        else:
            os.link(stage, path)
    return result


def create(path, mib, fixed=False):
    return publish(path, mib, (), lambda index: ZERO, fixed=fixed)


def clone(source, target, fixed=None):
    with locked(source) as stream:
        image = parse(stream)
        indices = (i for i, slot in enumerate(image.slots) if slot < FREE-1)
        return publish(target, len(image.slots), indices, lambda i: image.read(stream, i),
                       fixed=image.fixed if fixed is None else fixed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(required=True, dest="action")
    for name in ("create", "inspect", "validate", "clone"):
        sub = actions.add_parser(name)
        sub.add_argument("path", type=Path)
        if name == "create":
            sub.add_argument("mib", type=int)
        if name == "clone":
            sub.add_argument("target", type=Path)
        if name in ("create", "clone"):
            sub.add_argument("--fixed", action="store_true", default=None)
    args = parser.parse_args()
    try:
        if args.action == "create":
            image = create(args.path, args.mib, args.fixed)
        elif args.action == "clone":
            image = clone(args.path, args.target, args.fixed)
        else:
            with locked(args.path) as stream:
                image = parse(stream)
        print(json.dumps(image.info(), indent=2))
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
