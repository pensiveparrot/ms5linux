"""Offline editor for standalone VDI 1.1 disks in the ms5linux profile."""
import argparse
from contextlib import contextmanager
from dataclasses import dataclass
from hashlib import sha256
import json
import os
from pathlib import Path
from shutil import disk_usage
import stat
from struct import Struct, pack, pack_into, unpack_from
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



# One redo record in otherwise unused space between the VDI header and map.
# The block map starts at 1 MiB in this profile. Never accept an occupied log.
LOG = 4096
EMPTY = bytes(1024)
RECORD = Struct("<8sQII16s16s32s512s")
MAGIC = b"MS5REDO1"


def metadata(stream):
    stream.seek(0)
    raw = bytearray(stream.read(DATA))
    if len(raw) != DATA:
        raise ValueError("truncated VDI metadata")
    return raw, stream.seek(0, os.SEEK_END)


def parse(stream):
    return validate(*metadata(stream))


def sector_address(image, sector):
    if not 0 <= sector < len(image.slots)*(BLOCK//512):
        raise ValueError("sector outside disk")
    return divmod(sector*512, BLOCK)


def store(stream, offset, data):
    stream.seek(offset)
    if stream.write(data) != len(data):
        raise OSError("short VDI write")


def flush(stream):
    stream.flush()
    os.fsync(stream.fileno())


def prepare(raw, length, sector, payload):
    image = validate(raw, length)
    index, _ = sector_address(image, sector)
    if len(payload) != 512:
        raise ValueError("expected exactly 512 bytes")
    used, = unpack_from("<I", raw, 388)
    body = RECORD.pack(MAGIC, sector, used, image.slots[index], raw[408:424],
                       uuid4().bytes_le, sha256(raw).digest(), payload)
    body = body.ljust(len(EMPTY)-32, b"\0")
    return body + sha256(body).digest()


def pending(raw, length):
    """Reconstruct and validate the pre-write map without changing the file."""
    log = raw[LOG:LOG+len(EMPTY)]
    if log == EMPTY:
        return None
    if (sha256(log[:-32]).digest() != log[-32:] or log[:8] != MAGIC
            or any(log[RECORD.size:-32])):
        raise ValueError("damaged or unsupported journal, preserve the disk for inspection")
    _, sector, used, previous, old_id, new_id, digest, payload = RECORD.unpack_from(log)
    index, offset = divmod(sector*512, BLOCK)
    if index >= MAX_BLOCKS:
        raise ValueError("invalid journal sector")
    allocating = previous >= FREE-1
    slot = used if allocating else previous
    map_offset = BLOCK + 4*index
    original = DATA + used*BLOCK
    # Only the transaction's own changes are eligible for replay.
    if (not original <= length <= original + int(allocating)*BLOCK
            or unpack_from("<I", raw, 388)[0] not in (used, used + int(allocating))
            or unpack_from("<I", raw, map_offset)[0] not in (previous, slot)
            or raw[408:424] not in (old_id, new_id)):
        raise ValueError("disk conflicts with pending write")
    raw[LOG:LOG+len(EMPTY)] = EMPTY
    pack_into("<I", raw, 388, used)
    pack_into("<I", raw, map_offset, previous)
    raw[408:424] = old_id
    if sha256(raw).digest() != digest:
        raise ValueError("journal does not match disk metadata")
    image = validate(raw, original)
    sector_address(image, sector)
    return image, sector, payload, new_id, slot, allocating


def replay(stream):
    raw, length = metadata(stream)
    transaction = pending(raw, length)
    if transaction is None:
        return validate(raw, length)
    image, sector, payload, new_id, slot, allocating = transaction
    index, offset = sector_address(image, sector)
    start = DATA + slot*BLOCK
    if allocating:
        block = bytearray(BLOCK)
        block[offset:offset+512] = payload
        store(stream, start, block)
    else:
        store(stream, start+offset, payload)
    flush(stream)
    if allocating:
        store(stream, BLOCK + 4*index, pack("<I", slot))
        store(stream, 388, pack("<I", slot+1))
    store(stream, 408, new_id)
    flush(stream)
    # Verify the committed state before dropping the only recovery record.
    committed, size = metadata(stream)
    if allocating:
        pack_into("<I", raw, BLOCK + 4*index, slot)
        pack_into("<I", raw, 388, slot+1)
    raw[408:424] = new_id
    committed[LOG:LOG+len(EMPTY)] = EMPTY
    if committed != raw:
        raise OSError("VDI metadata verification failed")
    result = validate(committed, size)
    actual = result.read(stream, index)
    if actual[offset:offset+512] != payload or (allocating and actual != block):
        raise OSError("VDI write verification failed")
    store(stream, LOG, EMPTY)
    flush(stream)
    return result


def write_sector(path, sector, payload):
    with locked(path, writable=True) as stream:
        raw, length = metadata(stream)
        record = prepare(raw, length, sector, payload)
        store(stream, LOG, record)
        flush(stream)
        return replay(stream)


def recover(path):
    with locked(path, writable=True) as stream:
        return replay(stream)


def host_allocation(stream):
    """Query the locked file, keeping an unknown allocation distinct from zero."""
    if os.name != "nt":
        blocks = getattr(os.fstat(stream.fileno()), "st_blocks", None)
        return None if blocks is None else blocks * 512

    import ctypes
    import msvcrt
    from ctypes import wintypes as w

    class FileStandardInfo(ctypes.Structure):
        _fields_ = [("allocation", ctypes.c_int64), ("end", ctypes.c_int64),
                    ("links", w.DWORD), ("deleting", w.BYTE), ("directory", w.BYTE)]

    info = FileStandardInfo()
    query = ctypes.WinDLL("kernel32").GetFileInformationByHandleEx
    query.argtypes = (w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD)
    query.restype = w.BOOL
    handle = msvcrt.get_osfhandle(stream.fileno())
    if query(handle, 1, ctypes.byref(info), ctypes.sizeof(info)):  # FileStandardInfo
        return info.allocation
    return None


def remaining_growth(disk):
    return DATA + disk["capacity_bytes"] - disk["file_bytes"]


def space_report(stream, image, path, *, scan=False):
    """Measure a validated image under the caller's lock. Only scan reads payloads."""
    info = image.info()
    info.update(host_allocated_bytes=host_allocation(stream),
                free_blocks=image.slots.count(FREE),
                explicit_zero_blocks=image.slots.count(FREE-1),
                remaining_growth_bytes=remaining_growth(info))
    if scan:
        count = sum(1 for _ in nonzero_blocks(stream, image))
        compact = DATA + count*BLOCK
        info.update(nonzero_blocks=count, mapped_zero_blocks=info["allocated_blocks"] - count,
                    dynamic_clone_bytes=compact, compact_savings_bytes=info["file_bytes"] - compact)
    free = disk_usage(path.parent).free
    info.update(host_free_bytes=free, growth_shortfall_bytes=max(0, info["remaining_growth_bytes"]-free))
    if scan:
        info["clone_shortfall_bytes"] = max(0, compact-free)
    return info


def inspect_disk(path, *, scan=False):
    with locked(path) as stream:
        raw, length = metadata(stream)
        transaction = pending(raw, length)
        if transaction is None:
            return space_report(stream, validate(raw, length), path, scan=scan)
        if scan:
            raise ValueError("pending sector write, recover before scanning")
        image, sector = transaction[:2]
        return dict(image.info(), pending_sector=sector, recovery_required=True)


def read_sector(path, sector):
    with locked(path) as stream:
        image = parse(stream)
        index, offset = sector_address(image, sector)
        return image.read(stream, index)[offset:offset+512]


def validate(raw, length):
    if raw[LOG:LOG+len(EMPTY)] != EMPTY:
        raise ValueError("journal occupied, inspect before recovery")
    h = bytes(raw[:512])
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
    if length != DATA + used*BLOCK:
        raise ValueError("VDI length mismatch")
    mapping = raw[BLOCK:BLOCK+4*blocks]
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
def locked(path, *, writable=False):
    """Exclude writers through hard links as well as the supplied filename."""
    check_path(path)
    before = path.lstat()
    if not stat.S_ISREG(before.st_mode):
        raise ValueError("expected a regular disk file")
    mode = os.O_RDWR if writable else os.O_RDONLY
    if os.name == "nt":
        import ctypes
        import msvcrt
        from ctypes import wintypes as w
        create = ctypes.WinDLL("kernel32", use_last_error=True).CreateFileW
        create.argtypes = (w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.DWORD, w.HANDLE)
        create.restype = w.HANDLE
        # Deny sharing, OPEN_EXISTING, OPEN_REPARSE_POINT.
        handle = create(str(path), 0xc0000000 if writable else 0x80000000, 0, None, 3, 0x200000, None)
        if handle == w.HANDLE(-1).value:
            raise ctypes.WinError(ctypes.get_last_error())
        fd = msvcrt.open_osfhandle(handle, mode | os.O_BINARY)
    else:
        import fcntl
        fd = os.open(path, mode | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "r+b" if writable else "rb") as stream:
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


def nonzero_blocks(stream, image):
    """Logical blocks needed by both standalone and managed compact clones."""
    for index, slot in enumerate(image.slots):
        if slot < FREE-1 and image.read(stream, index) != ZERO:
            yield index


def clone_capacity(stream, image, size_mib):
    original = len(image.slots)
    if size_mib is None:
        return original
    if not original <= size_mib <= MAX_BLOCKS:
        raise ValueError(f"clone capacity must be {original}..{MAX_BLOCKS} MiB")
    if size_mib > original and image.read(stream, 0).startswith(b"MS5NEW01"):
        raise ValueError("cannot expand a prepared installer target")
    return size_mib


def clone_block(stream, image, index):
    return image.read(stream, index) if index < len(image.slots) else ZERO


def clone(source, target, fixed=None, *, review=False, size_mib=None):
    check_path(target)
    if os.path.lexists(target):
        raise FileExistsError(target)
    with locked(source) as stream:
        image = parse(stream)
        blocks = clone_capacity(stream, image, size_mib)
        output_fixed = image.fixed if fixed is None else fixed
        if output_fixed:
            indices = range(blocks)
        elif fixed is False:
            indices = list(nonzero_blocks(stream, image))
        else:
            # Default clones retain mapped zero blocks without an extra data scan.
            indices = [i for i, slot in enumerate(image.slots) if slot < FREE-1]
        required = DATA + len(indices)*BLOCK
        free = disk_usage(target.parent).free
        if review:
            return dict(saved=False, source=image.info(), target=str(target.absolute()),
                        format="fixed" if output_fixed else "dynamic", capacity_bytes=blocks*BLOCK,
                        allocated_blocks=len(indices), file_bytes=required, host_free_bytes=free,
                        shortfall_bytes=max(0, required-free))
        if required > free:
            raise OSError(f"clone requires {required} bytes, only {free} available")
        return publish(target, blocks, indices, lambda i: clone_block(stream, image, i), fixed=output_fixed)


def compare_images(left_stream, left, right_stream, right, *, verify_growth=False):
    """Compare guest-visible sectors while the caller holds both image locks."""
    extra = len(right.slots) - len(left.slots)
    if verify_growth and extra <= 0:
        raise ValueError("growth verification requires a larger second disk")
    if not verify_growth and extra:
        raise ValueError("comparison requires equal virtual capacities")
    ranges = []
    changed = runs = nonzero_added = 0
    previous = None
    for index, slot in enumerate(right.slots):
        added = index >= len(left.slots)
        if slot >= FREE-1 and (added or left.slots[index] >= FREE-1):
            continue
        first = clone_block(left_stream, left, index)
        second = right.read(right_stream, index)
        if first == second:
            continue
        for offset in range(0, BLOCK, 512):
            if first[offset:offset+512] == second[offset:offset+512]:
                continue
            sector = (index*BLOCK + offset)//512
            changed += 1
            if added:
                nonzero_added += 1
            if previous is None or sector != previous + 1:
                runs += 1
                if runs <= 16:
                    ranges.append(dict(first_sector=sector, sector_count=1))
            elif runs <= 16:
                ranges[-1]["sector_count"] += 1
            previous = sector
    same_uuid = left.disk_id == right.disk_id
    report = dict(left=left.info(), right=right.info(), equal=not extra and changed == 0,
                  same_uuid=same_uuid, changed_sectors=changed, range_count=runs,
                  ranges=ranges, omitted_ranges=runs-len(ranges))
    if verify_growth:
        report.update(growth_verified=not same_uuid and changed == 0,
                      added_sectors=extra*(BLOCK//512), nonzero_added_sectors=nonzero_added,
                      changed_original_sectors=changed-nonzero_added)
    return report


def compare(source, target, *, verify_growth=False):
    with locked(source) as left, locked(target) as right:
        return compare_images(left, parse(left), right, parse(right), verify_growth=verify_growth)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(required=True, dest="action")
    for name in ("create", "inspect", "validate", "clone", "compare", "read-sector", "write-sector", "recover"):
        sub = actions.add_parser(name)
        sub.add_argument("path", type=Path)
        if name == "compare":
            sub.add_argument("--verify-growth", action="store_true",
                             help="check a larger copy for independent UUID, original data and zero extension")
        if name == "inspect":
            sub.add_argument("--scan", action="store_true",
                             help="read mapped blocks to estimate compact dynamic clone size")
        if name in ("read-sector", "write-sector"):
            sub.add_argument("sector", type=int, help="zero-based logical sector")
        if name == "write-sector":
            sub.add_argument("hex_data", help="exactly 512 bytes in hexadecimal")
        if name == "create":
            sub.add_argument("mib", type=int)
        if name in ("clone", "compare"):
            sub.add_argument("target", type=Path)
        if name == "create":
            sub.add_argument("--fixed", action="store_true")
        if name == "clone":
            sub.add_argument("--size-mib", type=int, help="new capacity, at least source size; partitions unchanged")
            mode = sub.add_mutually_exclusive_group()
            mode.add_argument("--fixed", action="store_true", default=None, help="materialize every block")
            mode.add_argument("--dynamic", dest="fixed", action="store_false", default=None,
                              help="omit all-zero blocks in an independent dynamic copy")
            sub.add_argument("--review", action="store_true", help="estimate destination space without writing")
    args = parser.parse_args()
    try:
        if args.action == "compare":
            print(json.dumps(compare(args.path, args.target, verify_growth=args.verify_growth), indent=2))
            return
        if args.action == "inspect":
            print(json.dumps(inspect_disk(args.path, scan=args.scan), indent=2))
            return
        if args.action == "read-sector":
            print(read_sector(args.path, args.sector).hex())
            return
        if args.action == "write-sector":
            image = write_sector(args.path, args.sector, bytes.fromhex(args.hex_data))
        elif args.action == "recover":
            image = recover(args.path)
        elif args.action == "create":
            image = create(args.path, args.mib, args.fixed)
        elif args.action == "clone":
            if args.review:
                print(json.dumps(clone(args.path, args.target, args.fixed, review=True, size_mib=args.size_mib), indent=2))
                return
            image = clone(args.path, args.target, args.fixed, size_mib=args.size_mib)
        else:
            with locked(args.path) as stream:
                image = parse(stream)
        print(json.dumps(image.info(), indent=2))
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
