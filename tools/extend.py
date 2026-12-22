"""Create a fresh experimental VDI with additional first-party native programs."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
from struct import pack, pack_into
from zlib import crc32

from build import Disk, OUT, PROGRAMS, ROOT, compile_user, toolchain


def validate(names):
    if not 1 <= len(names) <= 8 or len({name.lower() for name in names}) != len(names):
        raise ValueError("expected one to eight distinct programs")
    for name in names:
        if (not re.fullmatch("[A-Za-z][A-Za-z0-9]{0,15}", name)
                or name.lower() in {*PROGRAMS, "shell", "boot", "negative", "abi", "app"}):
            raise ValueError(f"invalid or reserved name: {name}")


def record(name, binary, tls=b""):
    validate([name])
    if len(binary) != 8196 or not 4096 <= int.from_bytes(binary[:4], "little") < 8192 or len(tls) > 256:
        raise ValueError("invalid native image or TLS size")
    header = pack("<8s4s16sIH478s", b"MS5APP03", binary[:4], name.encode(), 0, len(tls), tls)
    image = bytearray(header + binary[4:])
    pack_into("<I", image, 28, crc32(image))
    return image


def extend(target, names):
    validate(names)
    if target.exists() or target.suffix.lower() != ".vdi":
        raise ValueError("supply an unused .vdi output path")
    hashes = json.loads((OUT/"manifest.json").read_text())["sha256"]

    def verified(filename):
        data = (OUT/filename).read_bytes()
        if sha256(data).hexdigest() != hashes["build/" + filename]:
            raise ValueError(f"rebuild changed input: {filename}")
        return data

    payload = verified("boot.efi")
    programs = bytearray()
    for name in PROGRAMS:
        binary = verified(name + ".bin")
        programs.extend(pack("<8s4s16s484x", b"MS5APP02", binary[:4], name.encode()))
        programs.extend(binary[4:])
    rustc, linker = toolchain()
    for name in names:
        compile_user(name, rustc, linker)
        template = ROOT/"user"/(name + ".tls")
        programs.extend(record(name, (OUT/(name + ".bin")).read_bytes(),
                               template.read_bytes() if template.exists() else b""))
    disk = Disk()
    disk.gpt(programs)
    disk.fat(payload)
    disk.write(target, exclusive=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", type=Path)
    parser.add_argument("names", nargs="+")
    args = parser.parse_args()
    extend(args.target, args.names)
    print(args.target, sha256(args.target.read_bytes()).hexdigest())
