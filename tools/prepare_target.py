"""Create a new disposable 64 GiB VirtualBox target for this installer build."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
from struct import pack
from uuid import uuid4
from zlib import crc32

from build import OUT
import vdi


def prepare(path):
    hashes = json.loads((OUT/"manifest.json").read_text())["sha256"]
    plan = (OUT/"installer/plan.bin").read_bytes()
    optical = (OUT/"ms5linux-installer-x86_64.iso").read_bytes()
    if (sha256(plan).hexdigest() != hashes["build/installer/plan.bin"]
            or sha256(optical).hexdigest() != hashes["build/ms5linux-installer-x86_64.iso"]):
        raise ValueError("rebuild the installer before preparing a target")
    label = uuid4().hex[:16]
    marker = b"MS5NEW01" + label.encode() + pack("<I", crc32(plan))
    block = marker.ljust(vdi.BLOCK, b"\0")
    vdi.publish(path, 65536, [0], lambda _: block)
    return label


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    options = parser.parse_args()
    try:
        print("Prepared target ID", prepare(options.path))
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
