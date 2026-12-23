"""Exchange guest RAM disk archives and standalone VDIs on a powered-off guest."""
import argparse
from base64 import b64decode, b64encode
import json
import os
from pathlib import Path
from shutil import disk_usage
from struct import pack, unpack
from zlib import crc32

from build import Disk, ESP, LENGTH, snapshot_v2
from rescue import inspect_snapshots, valid_name
import vdi

MAGIC = b"MS5RAM01"
COMPACT = b"MS5RAM02"
MAX_SECTORS = 64
SECTORS = vdi.BLOCK // 512
LIMIT = (32 * 240 - 20) // 688


def part(name, index):
    return name if not index else name + f".{index:02}".encode()


def pack_sector(raw):
    groups = [raw[i:i+32] for i in range(4, 516, 32)]
    mask = sum(1 << i for i, group in enumerate(groups) if any(group))
    data = b"".join(group for group in groups if any(group))
    return raw[:4] + pack("<H", mask) + data + bytes(-len(data) % 3)


def records(body, count, compact):
    if b"=" in body:
        raise ValueError("unexpected archive padding")
    raw = b64decode(body, validate=True)
    for _ in range(count):
        if not compact:
            if len(raw) < 516:
                raise ValueError("invalid archive sector length")
            yield unpack("<I512s", raw[:516])
            raw = raw[516:]
            continue
        if len(raw) < 6:
            raise ValueError("truncated compact record")
        lba, mask = unpack("<IH", raw[:6])
        length = mask.bit_count() * 32
        end = 6 + length + (-length % 3)
        if not mask or len(raw) < end or any(raw[6+length:end]):
            raise ValueError("invalid compact sector mask, length or padding")
        groups = iter(raw[i:i+32] for i in range(6, 6+length, 32))
        sector = bytearray(512)
        for i in range(16):
            if mask & (1 << i):
                group = next(groups)
                if not any(group):
                    raise ValueError("empty compact group")
                sector[i*32:i*32+32] = group
        yield lba, sector
        raw = raw[end:]
    if raw:
        raise ValueError("trailing archive data")


def decode(files, name):
    first = files.get(name, b"")
    if not first.startswith((MAGIC, COMPACT)):
        raise ValueError("missing or invalid RAM disk archive")
    compact = first.startswith(COMPACT)
    start = 24 if compact else 20
    header = b64decode(first[8:start], validate=True)
    if len(header) != (12 if compact else 9):
        raise ValueError("invalid archive header")
    if compact:
        sectors, count, size, reserved, checksum = unpack("<IBHBI", header)
        if reserved or size > 32*240-start:
            raise ValueError("invalid compact archive header")
    else:
        sectors, count, checksum = unpack("<IBI", header)
        size = count * 688
    blocks, remainder = divmod(sectors, SECTORS)
    if remainder or not 1 <= blocks <= vdi.MAX_BLOCKS or count > (MAX_SECTORS if compact else LIMIT):
        raise ValueError("invalid archive capacity or sector count")
    length = start + size
    pieces = []
    for index, offset in enumerate(range(0, length, 240)):
        piece = files.get(part(name, index), b"")
        if len(piece) != min(240, length-offset):
            raise ValueError(f"missing or malformed archive part {index}")
        pieces.append(piece)
    body = b"".join(pieces)[start:]
    if crc32(header[:-4] + body) != checksum:
        raise ValueError("archive checksum mismatch")
    disk = Disk(blocks)
    seen = set()
    for lba, data in records(body, count, compact):
        if lba >= sectors or lba in seen or not any(data):
            raise ValueError("invalid or duplicate archive sector")
        disk.put(lba, data)
        seen.add(lba)
    return disk, count


def encode(stream, image, name, compact=False):
    records = []
    for index, slot in enumerate(image.slots):
        if slot >= vdi.FREE - 1:
            continue
        block = image.read(stream, index)
        if block == vdi.ZERO:
            continue
        for offset in range(0, vdi.BLOCK, 512):
            data = block[offset:offset+512]
            if any(data):
                if len(records) == MAX_SECTORS:
                    raise ValueError("guest supports at most 64 nonzero sectors")
                records.append(pack("<I", index*SECTORS + offset//512) + data)
    compact = compact or len(records) > LIMIT
    body = b64encode(b"".join(map(pack_sector, records) if compact else records))
    header = pack("<IB", len(image.slots)*SECTORS, len(records))
    if compact:
        if len(body) > 32*240-24:
            raise ValueError("archive exceeds 32 file slots")
        header += pack("<HB", len(body), 0)
    magic = COMPACT if compact else MAGIC
    archive = magic + b64encode(header + pack("<I", crc32(header + body))) + body
    parts = {part(name, i): archive[pos:pos+240] for i, pos in enumerate(range(0, len(archive), 240))}
    return parts, len(records)


def exchange(guest, archive, target, *, source=None, generation=None, fixed=False, review=False, compact=False):
    name = archive.encode("ascii")
    if len(name) > 13 or not valid_name(name):
        raise ValueError("choose an archive filename of 1 to 13 valid characters")
    if compact and source is None:
        raise ValueError("--compact applies only to imports")
    if fixed and source is not None:
        raise ValueError("--fixed applies only to exported disks")
    vdi.check_path(target)
    if os.path.lexists(target):
        raise FileExistsError(target)
    with vdi.locked(guest) as stream:
        image = vdi.parse(stream)
        report, system, files = inspect_snapshots(stream, image, generation)
        result = dict(saved=False, guest_uuid=str(image.disk_id), generation=report["selected"],
                      archive=archive, target=str(target.absolute()))
        if source is None:
            output, count = decode(files, name)
        else:
            with vdi.locked(source) as media:
                disk = vdi.parse(media)
                parts, count = encode(media, disk, name, compact)
            if files.keys() & parts.keys():
                raise ValueError("archive filename exists")
            if len(files) + len(parts) > 32:
                raise ValueError("insufficient free file slots for archive")
            # As in rescue, rebuild boot and apps locally, start a new history of
            # settings files and keep the home volume.
            system.put(ESP+LENGTH, snapshot_v2((files | parts).items()) * 2)
            output = system
            result.update(disk_uuid=str(disk.disk_id), archive_files=len(parts))
        blocks = output.sectors // SECTORS
        required = vdi.DATA + (blocks if fixed else len(output.indices()))*vdi.BLOCK
        free = disk_usage(target.parent).free
        result.update(nonzero_sectors=count, format="fixed" if fixed else "dynamic",
                      capacity_mib=blocks, file_bytes=required, host_free_bytes=free,
                      shortfall_bytes=max(0, required-free))
        if review:
            return result
        if required > free:
            raise OSError(f"output requires {required} bytes, only {free} available")
        saved = vdi.publish(target, blocks, output.indices(), output.read, fixed=fixed)
        return dict(result, saved=True, uuid=str(saved.disk_id))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    for action in ("export", "import"):
        sub = actions.add_parser(action)
        sub.add_argument("guest", type=Path, help="stopped ms5linux guest VDI")
        sub.add_argument("archive", help="guest archive base filename")
        if action == "import":
            sub.add_argument("--compact", action="store_true", help="omit zero groups even on small disks")
            sub.add_argument("source", type=Path, help="standalone VDI with up to 64 nonzero sectors")
        else:
            sub.add_argument("--fixed", action="store_true", help="materialize the full disk capacity")
        sub.add_argument("target", type=Path, help="unused output VDI path")
        sub.add_argument("--generation", type=int, help="guest snapshot (default newest valid)")
        sub.add_argument("--review", action="store_true", help="validate and estimate without writing")
    args = vars(parser.parse_args())
    args.pop("action")
    try:
        print(json.dumps(exchange(**args), indent=2))
    except (ValueError, OSError) as error:
        parser.error(str(error))
