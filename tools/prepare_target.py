"""Prepare a new 64 GiB test VDI or inspect a stopped target without writing."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
from struct import iter_unpack, pack
from uuid import uuid4
from zlib import crc32

from build import OUT
import vdi


def verified_plan(iso_digest):
    hashes = json.loads((OUT/"manifest.json").read_text())["sha256"]
    plan = (OUT/"installer/plan.bin").read_bytes()
    if (sha256(plan).hexdigest() != hashes["build/installer/plan.bin"]
            or iso_digest != hashes["build/ms5linux-installer-x86_64.iso"]):
        raise ValueError("rebuild the installer before preparing a target")
    return plan


def new_marker(plan):
    label = uuid4().hex[:16]
    marker = b"MS5NEW01" + label.encode() + pack("<I", crc32(plan))
    return label, marker.ljust(512, b"\0")


def provision(path, plan):
    label, marker = new_marker(plan)
    block = marker.ljust(vdi.BLOCK, b"\0")
    image = vdi.publish(path, 65536, [0], lambda _: block)
    return image, label


def current_plan():
    optical = (OUT/"ms5linux-installer-x86_64.iso").read_bytes()
    return verified_plan(sha256(optical).hexdigest())


def prepare(path):
    _, label = provision(path, current_plan())
    return label


def inspect_target(path):
    """Mirror the installer preflight. Only the plan's sectors are in scope."""
    plan = current_plan()
    with vdi.locked(path) as stream:
        return inspect_plan(stream, vdi.parse(stream), plan)


def inspect_plan(stream, image, plan):
    """Check plan sectors while the caller holds the disk lock."""
    sectors = dict(iter_unpack("<Q512s", plan))
    if len(image.slots) != 65536:
        raise ValueError("expected a 64 GiB target")
    blocks = {}
    marker = image.read(stream, 0)[:512]
    published = marker == sectors.pop(0)
    report = dict(uuid=str(image.disk_id), state="blocked", target_id=None)
    if not published:
        if (not re.fullmatch(rb"MS5NEW01[0-9a-fA-F]{16}", marker[:24])
                or any(marker[28:])):
            return dict(report, reason="missing or invalid preparation marker")
        if marker[24:28] != pack("<I", crc32(plan)):
            return dict(report, reason="installer plan mismatch")
        report["target_id"] = marker[8:24].decode("ascii")
    matched = missing = 0
    conflicts = []
    for lba, expected in sectors.items():
        block, offset = divmod(lba*512, vdi.BLOCK)
        if block not in blocks:
            blocks[block] = image.read(stream, block)
        data = blocks[block][offset:offset+512]
        if data == expected:
            matched += int(any(expected))
        elif any(data):
            conflicts.append(lba)
        else:
            missing += 1
    report.update(matched_nonzero=matched, missing_nonzero=missing, conflict_lbas=conflicts)
    if published:
        report["state"] = "published-changed" if conflicts or missing else "published"
    elif conflicts:
        report["reason"] = "conflicting target data"
    else:
        report["state"] = "resumable" if matched else "prepared"
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    parser.add_argument("--inspect", action="store_true", help="compare plan sectors without writing")
    options = parser.parse_args()
    try:
        if options.inspect:
            print(json.dumps(inspect_target(options.path), indent=2))
        else:
            print("Prepared target ID", prepare(options.path))
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
