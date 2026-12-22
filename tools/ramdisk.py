"""Exchange MS5RAM01 archives and standalone VDIs on a powered-off guest."""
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
SECTORS = vdi.BLOCK // 512
LIMIT = (32 * 240 - 20) // 688


def part(name, index):
    return name if not index else name + f".{index:02}".encode()


def decode(files, name):
    first = files.get(name, b"")
    if not first.startswith(MAGIC) or len(first) < 20:
        raise ValueError("missing or invalid MS5RAM01 archive")
    header = b64decode(first[8:20], validate=True)
    if len(header) != 9:
        raise ValueError("invalid archive header")
    sectors, count, checksum = unpack("<IBI", header)
    blocks, remainder = divmod(sectors, SECTORS)
    if remainder or not 1 <= blocks <= vdi.MAX_BLOCKS or count > LIMIT:
        raise ValueError("invalid archive capacity or sector count")
    length = 20 + count * 688
    pieces = []
    for index, offset in enumerate(range(0, length, 240)):
        piece = files.get(part(name, index), b"")
        if len(piece) != min(240, length-offset):
            raise ValueError(f"missing or malformed archive part {index}")
        pieces.append(piece)
    body = b"".join(pieces)[20:]
    if crc32(header[:5] + body) != checksum:
        raise ValueError("archive checksum mismatch")
    disk = Disk(blocks)
    seen = set()
    for offset in range(0, len(body), 688):
        raw = b64decode(body[offset:offset+688], validate=True)
        if len(raw) != 516:
            raise ValueError("invalid archive sector length")
        lba, data = unpack("<I512s", raw)
        if lba >= sectors or lba in seen or not any(data):
            raise ValueError("invalid or duplicate archive sector")
        disk.put(lba, data)
        seen.add(lba)
    return disk, count


def encode(stream, image, name):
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
                if len(records) == LIMIT:
                    raise ValueError("guest supports at most 11 nonzero sectors")
                records.append(pack("<I", index*SECTORS + offset//512) + data)
    body = b64encode(b"".join(records))
    header = pack("<IB", len(image.slots)*SECTORS, len(records))
    archive = MAGIC + b64encode(header + pack("<I", crc32(header + body))) + body
    parts = {part(name, i): archive[pos:pos+240] for i, pos in enumerate(range(0, len(archive), 240))}
    return parts, len(records)


def exchange(guest, archive, target, *, source=None, generation=None, fixed=False, review=False):
    name = archive.encode("ascii")
    if len(name) > 13 or not valid_name(name):
        raise ValueError("choose an archive filename of 1 to 13 valid characters")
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
                parts, count = encode(media, disk, name)
            if files.keys() & parts.keys():
                raise ValueError("archive filename exists")
            if len(files) + len(parts) > 32:
                raise ValueError("insufficient free file slots for archive")
            # As in rescue, rebuild boot and apps locally and start a new history.
            system.put(ESP+LENGTH, snapshot_v2((files | parts).items()) * 2)
            output = system
            result.update(disk_uuid=str(disk.disk_id), archive_files=len(parts))
        blocks = output.sectors // SECTORS
        required = vdi.DATA + (blocks if fixed else len(output.blocks))*vdi.BLOCK
        free = disk_usage(target.parent).free
        result.update(nonzero_sectors=count, format="fixed" if fixed else "dynamic",
                      capacity_mib=blocks, file_bytes=required, host_free_bytes=free,
                      shortfall_bytes=max(0, required-free))
        if review:
            return result
        if required > free:
            raise OSError(f"output requires {required} bytes, only {free} available")
        saved = vdi.publish(target, blocks, output.blocks, lambda i: output.blocks.get(i, vdi.ZERO),
                            fixed=fixed)
        return dict(result, saved=True, uuid=str(saved.disk_id))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    for action in ("export", "import"):
        sub = actions.add_parser(action)
        sub.add_argument("guest", type=Path, help="stopped ms5linux guest VDI")
        sub.add_argument("archive", help="guest archive base filename")
        if action == "import":
            sub.add_argument("source", type=Path, help="standalone VDI with up to 11 nonzero sectors")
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
