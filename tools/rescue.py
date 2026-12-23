"""Inspect MS5FS002 snapshots or restore one to a new bootable dynamic VDI."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
from struct import unpack_from
from zlib import crc32

from build import BLOCK, BLOCKS, Disk, ESP, HOME, LENGTH, OUT, PROGRAMS, ROOT_SECTORS, SNAPSHOT, snapshot_v2
from home import Damaged, open_volume
from vdi import FREE, ZERO, locked, parse, publish

APP_SECTORS = 17


def valid_name(name):
    return name not in (b".", b"..") and re.fullmatch(rb"[A-Za-z0-9_.-]{1,16}", name)


def decode(raw):
    """Mirror boot/fs.rs including zero padding and the guest's UTF-8 policy."""
    if (len(raw) != SNAPSHOT or raw[:8] != b"MS5FS002" or any(raw[12:508])
            or unpack_from("<I", raw, 508)[0] != crc32(raw[:508] + raw[512:])):
        return None
    files = {}
    for offset in range(512, SNAPSHOT, 256):
        name = raw[offset:offset+16].rstrip(b"\0")
        text = raw[offset+16:offset+256].rstrip(b"\0")
        if not name and not text:
            continue
        if not valid_name(name) or name in files or not text:
            return None
        try:
            if any(ord(c) < 32 or 127 <= ord(c) < 160 for c in text.decode("utf-8")):
                return None
        except UnicodeDecodeError:
            return None
        files[name] = text
    return unpack_from("<I", raw, 8)[0], files


def layout(blocks):
    if blocks not in (BLOCKS, 65536):
        raise ValueError("expected a 128 MiB developer or 64 GiB installed disk")
    hashes = json.loads((OUT/"manifest.json").read_text())["sha256"]

    def verified(name):
        data = (OUT/name).read_bytes()
        if sha256(data).hexdigest() != hashes["build/"+name]:
            raise ValueError(f"changed recovery input: {name}")
        return data

    programs = verified("live/programs.bin")
    stride = APP_SECTORS * 512
    if len(programs) != len(PROGRAMS)*stride:
        raise ValueError("unexpected built-in program count")
    for index, name in enumerate(PROGRAMS):
        magic, stored = unpack_from("<8s4x16s", programs, index*stride)
        if magic != b"MS5APP02" or stored != name.encode().ljust(16, b"\0"):
            raise ValueError(f"unexpected built-in program record: {name}")
    disk = Disk(blocks)
    disk.gpt(programs)
    disk.fat(verified("boot.efi"))
    return disk


def system_regions(sectors):
    """Immutable areas in the standard image. Never include the writable root or home."""
    yield "protective-mbr", 0, 1
    yield "primary-gpt", 1, 33
    yield "efi-system-partition", ESP, LENGTH
    start = ESP + LENGTH + ROOT_SECTORS
    for index, name in enumerate(PROGRAMS):
        yield f"apps/{name}", start + index*APP_SECTORS, APP_SECTORS
    yield "backup-gpt", sectors-33, 33


def verify_system(source):
    """Check only system regions while holding the powered-off VDI exclusively."""
    with locked(source) as stream:
        return system_inventory(stream)


def system_inventory(stream):
    image = parse(stream)
    reference = layout(len(image.slots))
    regions = {}
    for name, start, count in system_regions(reference.sectors):
        digest = sha256()
        lba = start
        while lba < start + count:
            block, offset = divmod(lba*512, BLOCK)
            size = min(BLOCK-offset, (start+count-lba)*512)
            actual = image.read(stream, block)[offset:offset+size]
            expected = reference.blocks.get(block, ZERO)[offset:offset+size]
            if actual != expected:
                first = next(i for i in range(0, size, 512)
                             if actual[i:i+512] != expected[i:i+512])
                raise ValueError(f"system mismatch in {name} at LBA {lba + first//512}")
            digest.update(actual)
            lba += size//512
        regions[name] = dict(start_lba=start, sectors=count, sha256=digest.hexdigest())
    return dict(source_uuid=str(image.disk_id), capacity_mib=len(image.slots),
                system_matches=True, regions=regions)


def keep_home(disk, stream, image):
    """Let a rebuilt disk take the home volume of its source, and describe it."""
    span = range(HOME//2048, len(image.slots)-1)
    disk.keep(span, (i for i in span if image.slots[i] < FREE-1), lambda i: image.read(stream, i))
    try:
        volume = open_volume(stream, image, HOME, disk.sectors-2049)
    except Damaged as error:
        return dict(damaged=[str(error)])
    report = dict(generation=volume.top["generation"], items=len(volume.items), used_bytes=len(volume.used)*4096)
    if volume.problems:
        report["damaged"] = [f"/home/{path}: {error}" for path, error in sorted(volume.problems.items())]
    return report


def read_snapshots(stream, image, *, allow_previous=False):
    """Validate the already locked image without reopening it by path."""
    blocks = len(image.slots)
    disk = layout(blocks)
    # Require a complete known header and partition array on at least
    # one side. Never follow offsets or load code from the damaged disk.
    first = image.read(stream, 0)
    if first.startswith(b"MS5NEW01"):
        raise ValueError("unfinished installation, use the matching installer")
    end = image.read(stream, blocks-1)[-33*512:]

    def matches(expected):
        return (first[512:34*512] == expected.blocks[0][512:34*512],
                end == expected.blocks[blocks-1][-33*512:])

    primary, backup = matches(disk)
    previous = False
    if allow_previous:
        # Earlier releases had fewer programs or no home partition. Restore
        # their settings files into today's layout, next to a new home volume.
        for programs in (len(PROGRAMS), 4):
            if primary or backup:
                break
            legacy = Disk(blocks)
            legacy.gpt(bytes(programs * APP_SECTORS * 512), home=False)
            primary, backup = matches(legacy)
            previous = primary or backup
    if not primary and not backup:
        raise ValueError("neither GPT copy matches the supported layout")
    block, offset = divmod((ESP+LENGTH)*512, BLOCK)
    root = image.read(stream, block)[offset:offset+2*SNAPSHOT]
    copies = (root[:SNAPSHOT], root[SNAPSHOT:])
    snapshots = [decode(raw) for raw in copies]
    valid = {item[0]: item[1] for item in snapshots if item is not None}
    if not valid:
        raise ValueError("neither MS5FS002 snapshot is valid")
    if all(snapshots) and len(valid) == 1 and copies[0] != copies[1]:
        raise ValueError("conflicting snapshots with the same generation")
    report = dict(source_uuid=str(image.disk_id), capacity_mib=blocks,
                  primary_gpt=primary, backup_gpt=backup,
                  snapshots=[dict(generation=s[0], files=len(s[1])) if s else None for s in snapshots])
    if previous:
        report["previous_layout"] = True
    else:
        report["home"] = keep_home(disk, stream, image)
    return report, disk, valid


def inspect_snapshots(stream, image, generation=None, *, allow_previous=False):
    report, disk, valid = read_snapshots(stream, image, allow_previous=allow_previous)
    selection, files = select_files(valid, generation, ())
    return dict(report, **selection), disk, files


def select_files(valid, generation, copies):
    latest = max(valid)
    if not copies:
        selected = latest if generation is None else generation
        if selected not in valid:
            raise ValueError("requested generation unavailable")
        return dict(selected=selected), valid[selected]
    if generation not in valid or generation == latest:
        raise ValueError("select an available older generation with --generation")
    files = valid[latest].copy()
    if len(files) + len(copies) > 32:
        raise ValueError("not enough file slots in the latest snapshot")
    for name, dest in copies:
        key, alias = name.encode("ascii"), dest.encode("ascii")
        if key not in valid[generation]:
            raise ValueError(f"file absent from older generation: {name}")
        if not valid_name(alias) or alias in files:
            raise ValueError(f"invalid or occupied destination: {dest}")
        files[alias] = valid[generation][key]
    return dict(selected=latest, copied_from=generation, copies=copies, output_files=len(files)), files


def rescue(source, target=None, generation=None, *, compare=False, copies=()):
    if compare and (target is not None or generation is not None or copies):
        raise ValueError("--compare is a separate read-only operation")
    with locked(source) as stream:
        image = parse(stream)
        report, disk, valid = read_snapshots(stream, image, allow_previous=True)
        if compare:
            if len(valid) != 2:
                raise ValueError("comparison requires two distinct valid generations")
            older, latest = sorted(valid)
            a, b = valid[older], valid[latest]
            return dict(report, older=older, latest=latest,
                        older_only=sorted(k.decode() for k in a.keys() - b.keys()),
                        latest_only=sorted(k.decode() for k in b.keys() - a.keys()),
                        changed=sorted(k.decode() for k in a.keys() & b.keys() if a[k] != b[k]))
        selection, files = select_files(valid, generation, copies)
        report.update(selection)
        if target is not None:
            # Start a new history, including when the old counter is exhausted.
            disk.put(ESP+LENGTH, snapshot_v2(files.items())*2)
            result = publish(target, len(image.slots), disk.indices(), disk.read)
            report["restored_uuid"] = str(result.disk_id)
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="powered-off source VDI")
    actions = parser.add_mutually_exclusive_group()
    actions.add_argument("--restore", type=Path, help="unused output path (default: inspect only)")
    actions.add_argument("--compare", action="store_true", help="list differences between saved generations")
    actions.add_argument("--verify-system", action="store_true",
                         help="compare GPT, boot partition and built-in programs to the local build")
    parser.add_argument("--generation", type=int, help="select a valid generation (default: newest)")
    parser.add_argument("--copy-file", nargs=2, action="append", default=[], metavar=("NAME", "DEST"),
                        help="copy an older file into the newest snapshot under an unused name")
    args = parser.parse_args()
    try:
        if args.verify_system and (args.generation is not None or args.copy_file):
            parser.error("file selection cannot be used with --verify-system")
        result = verify_system(args.source) if args.verify_system else rescue(
            args.source, args.restore, args.generation, compare=args.compare, copies=args.copy_file)
        print(json.dumps(result, indent=2))
    except (OSError, ValueError, KeyError) as exc:
        parser.error(str(exc))
