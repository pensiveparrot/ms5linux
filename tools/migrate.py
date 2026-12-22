"""Copy text files from a powered-off MS5FS001 developer VDI into a fresh MS5FS002 VDI."""
import argparse
from hashlib import file_digest
import json
from pathlib import Path
import re
from struct import unpack_from
from zlib import crc32

from build import BLOCK, BLOCKS, ESP, LENGTH, OUT, snapshot_v2
from vdi import DATA, FREE, locked, parse, publish


def root_offset(stream):
    """Only accept this project's standalone dynamic VDI geometry."""
    image = parse(stream)
    if image.fixed or len(image.slots) != BLOCKS:
        raise ValueError("expected a standalone ms5linux developer VDI")
    block, offset = divmod((ESP + LENGTH)*512, BLOCK)
    slot = image.slots[block]
    if slot >= FREE-1:
        raise ValueError("unallocated root block")
    return DATA + slot*BLOCK + offset


def decode(raw):
    if (len(raw) != 512 or raw[:8] != b"MS5FS001" or any(raw[12:28]) or
            unpack_from("<I", raw, 508)[0] != crc32(raw[:508])):
        return None
    files = {}
    for i in range(28, 508, 96):
        name = raw[i:i+16].rstrip(b"\0")
        text = raw[i+16:i+96].rstrip(b"\0")
        if not name and not text:
            continue
        if (not re.fullmatch(rb"[A-Za-z0-9_.-]+", name) or name in (b".", b"..") or
                name in files or not re.fullmatch(rb"[ -~]+", text)):
            return None
        files[name] = text
    return files


def migrate(source, target):
    with locked(source) as old:
        old.seek(root_offset(old))
        copies = [old.read(512), old.read(512)]
    valid = [(unpack_from("<I", raw, 8)[0], raw, files)
             for raw in copies if (files := decode(raw)) is not None]
    if not valid:
        raise ValueError("no valid MS5FS001 snapshot")
    if len(valid) == 2 and valid[0][0] == valid[1][0] and copies[0] != copies[1]:
        raise ValueError("conflicting generations")
    generation, _, files = max(valid, key=lambda item: item[0])

    template = OUT/"ms5linux-x86_64.vdi"
    expected = json.loads((OUT/"manifest.json").read_text())["sha256"]["build/" + template.name]
    with locked(template) as base:
        if file_digest(base, "sha256").hexdigest() != expected:
            raise ValueError("template changed since build")
        image = parse(base)
        block, offset = divmod((ESP + LENGTH)*512, BLOCK)
        root = bytearray(image.read(base, block))
        volume = snapshot_v2(files.items()) * 2
        if root[offset:offset+len(volume)] != snapshot_v2() * 2:
            raise ValueError("expected an empty MS5FS002 template")
        root[offset:offset+len(volume)] = volume
        indices = (i for i, slot in enumerate(image.slots) if slot < FREE-1)
        publish(target, BLOCKS, indices, lambda i: root if i == block else image.read(base, i))
    return generation, len(files), len(valid)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("target", type=Path)
    options = parser.parse_args()
    generation, count, good = migrate(options.source, options.target)
    print(f"Copied {count} files from generation {generation}. Valid old snapshots: {good}/2")
