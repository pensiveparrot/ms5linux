"""Copy text files from a powered-off MS5FS001 developer VDI into a fresh MS5FS002 VDI."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
from struct import unpack_from
from uuid import uuid4
from zlib import crc32

from build import BLOCK, BLOCKS, ESP, LENGTH, OUT, snapshot_v2


def root_offset(stream):
    """Only accept this project's standalone dynamic VDI geometry."""
    header = stream.read(512)
    if (len(header) != 512 or
            unpack_from("<III", header, 64) != (0xbeda107f, 0x10001, 400) or
            unpack_from("<I", header, 76)[0] != 1 or
            unpack_from("<II", header, 340) != (BLOCK, 2*BLOCK) or
            unpack_from("<QIII", header, 368) != (BLOCK*BLOCKS, BLOCK, 0, BLOCKS) or
            any(header[424:456])):
        raise ValueError("expected a standalone ms5linux developer VDI")
    block, offset = divmod((ESP + LENGTH)*512, BLOCK)
    stream.seek(BLOCK + 4*block)
    slot, = unpack_from("<I", stream.read(4))
    if slot >= unpack_from("<I", header, 388)[0]:
        raise ValueError("unallocated root block")
    return (slot+2)*BLOCK + offset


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
    with source.open("rb") as old:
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
    with template.open("rb") as base:
        offset = root_offset(base)
        base.seek(0)
        image = bytearray(base.read())
    if sha256(image).hexdigest() != expected:
        raise ValueError("template changed since build")
    volume = snapshot_v2(files.items()) * 2
    if image[offset:offset+len(volume)] != snapshot_v2() * 2:
        raise ValueError("expected an empty MS5FS002 template")
    image[offset:offset+len(volume)] = volume
    image[392:424] = uuid4().bytes_le + uuid4().bytes_le
    with target.open("xb") as output:
        output.write(image)
    return generation, len(files), len(valid)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("target", type=Path)
    options = parser.parse_args()
    generation, count, good = migrate(options.source, options.target)
    print(f"Copied {count} files from generation {generation}. Valid old snapshots: {good}/2")
