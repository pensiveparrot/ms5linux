"""Inspect MS5FS002 snapshots or restore one to a new bootable dynamic VDI."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
from struct import unpack_from
from zlib import crc32

from build import BLOCK, BLOCKS, Disk, ESP, LENGTH, OUT, SNAPSHOT, snapshot_v2
from vdi import locked, parse, publish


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
        if (not re.fullmatch(rb"[A-Za-z0-9_.-]+", name) or name in (b".", b"..")
                or name in files or not text):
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

    disk = Disk(blocks)
    disk.gpt(verified("live/programs.bin"))
    disk.fat(verified("boot.efi"))
    return disk


def inspect_snapshots(stream, image, generation=None, *, allow_previous=False):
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
    if allow_previous and not (primary or backup):
        # Only the app partition grew. Restore the old root into today's layout.
        legacy = Disk(blocks)
        legacy.gpt(bytes(4 * 17 * 512))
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
    selected = max(valid) if generation is None else generation
    if selected not in valid:
        raise ValueError("requested generation unavailable")
    files = valid[selected]
    report = dict(source_uuid=str(image.disk_id), capacity_mib=blocks,
                  primary_gpt=primary, backup_gpt=backup,
                  snapshots=[dict(generation=s[0], files=len(s[1])) if s else None
                             for s in snapshots], selected=selected)
    if previous:
        report["previous_catalog"] = True
    return report, disk, files


def rescue(source, target=None, generation=None):
    with locked(source) as stream:
        image = parse(stream)
        report, disk, files = inspect_snapshots(stream, image, generation, allow_previous=True)
        if target is not None:
            # Start a new history, including when the old counter is exhausted.
            disk.put(ESP+LENGTH, snapshot_v2(files.items())*2)
            result = publish(target, len(image.slots), disk.blocks, disk.blocks.__getitem__)
            report["restored_uuid"] = str(result.disk_id)
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="powered-off source VDI")
    parser.add_argument("--restore", type=Path, help="unused output path (default: inspect only)")
    parser.add_argument("--generation", type=int, help="select a valid generation (default: newest)")
    args = parser.parse_args()
    try:
        print(json.dumps(rescue(args.source, args.restore, args.generation), indent=2))
    except (OSError, ValueError, KeyError) as exc:
        parser.error(str(exc))
