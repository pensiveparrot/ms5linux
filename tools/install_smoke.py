"""Exercise the installer only on newly created disposable VDIs."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from hashlib import sha256
from struct import iter_unpack
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from build import HOME, compile_efi, toolchain
from live_iso import iso
from prepare_target import inspect_target, prepare
from smoke import OUT, boot, vbox
from machine_smoke import exercise as installed, preset, run_manager
import vdi

# GPT entries, EFI boot sector, EFI executable, root, home and backup entries.
SECTOR_CUTS = (2, 2048, 5155, 198656, HOME, 134217695)
STAGES = ("data", "backup", "primary", "mbr")
# Simulate a prefix reaching persistent storage before the next flush.
# Each fixture starts at the preceding verified publication checkpoint.
TEARS = {"payload": (2048, 256), "backup": ((64 << 21)-1, 32),
         "primary": (1, 32), "mbr": (0, 456)}


def exercise(conn, log, phase, label, vm, *, review=None):
    # The installer reads about 2,000 sectors one by one before each change.
    conn.settimeout(60)

    def receive(end):
        data = bytearray()
        while end not in data:
            chunk = conn.recv(4096)
            if not chunk or len(data) > 65536:
                raise RuntimeError(repr(data[-400:]))
            log.write(chunk)
            log.flush()
            data.extend(chunk)
            if b"installation cancelled" in data and phase not in ("install-cancel", "install-wrong-id"):
                raise RuntimeError(repr(data[-400:]))
            if b"STOP " in data and not end.startswith(b"STOP"):
                raise RuntimeError(repr(data[-400:]))
        return data

    if phase in ("install-ambiguous", "install-torn-mbr"):
        receive(b"STOP no unique prepared")
        return
    if phase == "install-occupied" or phase.startswith("install-torn-"):
        receive(b"STOP conflicting target")
        return
    prompt = receive(b"Esc cancels.\r\n")
    if b"Target 64 GiB ID " + label not in prompt:
        raise RuntimeError(repr(prompt[-400:]))
    if review is not None:
        summary = (f"Already matched: {review['matched_nonzero']}\r\n"
                   f"Still to write: {review['missing_nonzero']}\r\n"
                   "Final write: replace preparation marker with MBR\r\n").encode()
        if summary not in prompt:
            raise RuntimeError(f"installer review disagrees with offline inspection: {prompt[-500:]!r}")
    if phase in ("install-cancel", "install-wrong-id"):
        wrong = (b"1" if label.startswith(b"0") else b"0") + label[1:]
        conn.sendall(b"\x1b" if phase == "install-cancel" else b"ERASE " + wrong + b"\r")
        receive(b"MS5 installation cancelled")
    else:
        if phase == "install-clean":
            vbox("controlvm", vm, "keyboardputstring", "ERASE " + label.decode())
            vbox("controlvm", vm, "keyboardputscancode", "1c", "9c")
        else:
            conn.sendall(b"ERASE " + label + b"\r")
        if phase.startswith("install-sector-") and phase != "install-sector-resume":
            receive(b"CUT installer sector " + phase.removeprefix("install-sector-").encode() + b"\r\n")
            vbox("controlvm", vm, "poweroff")
            return
        if phase.startswith("install-cut-"):
            receive(b"CUT installer " + phase.removeprefix("install-cut-").encode() + b" flushed")
            vbox("controlvm", vm, "poweroff")
            return
        if phase == "install-lost":
            # This STOP is expected only after the diagnostic deleted the ESP sector.
            receive(b"STOP write or verification failed")
            return
        receive(b"then boot SATA port zero.")
    vbox("controlvm", vm, "screenshotpng", OUT/(phase+".png"))


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def verify_disk(path, overrides=None):
    # Unmapped blocks are zero by VDI definition. Compare every mapped byte,
    # including padding and any block allocated outside the intended layout.
    expected = {}
    for lba, data in iter_unpack("<Q512s", (OUT/"installer/plan.bin").read_bytes()):
        if overrides:
            data = overrides.get(lba, data)
        block, offset = divmod(lba*512, vdi.BLOCK)
        if block not in expected:
            expected[block] = bytearray(vdi.BLOCK)
        expected[block][offset:offset+512] = data
    with vdi.locked(path) as stream:
        image = vdi.parse(stream)
        for i, slot in enumerate(image.slots):
            if i in expected or slot < vdi.FREE-1:
                if image.read(stream, i) != expected.get(i, vdi.ZERO):
                    raise RuntimeError(f"unexpected installed block {i}")


class Lab:
    """Disposable targets for one part of the suite, next to a control disk that must never change."""

    def __init__(self, folder):
        self.folder = Path(folder)
        # VirtualBox closes media by path, so parts cannot share one file.
        self.optical = self.folder/"installer.iso"
        self.optical.write_bytes((OUT/"ms5linux-installer-x86_64.iso").read_bytes())
        self.plan = dict(iter_unpack("<Q512s", (OUT/"installer/plan.bin").read_bytes()))
        self.control = self.path("control")
        vdi.create(self.control, 65536)
        vdi.write_sector(self.control, 2048, uuid4().bytes*32)
        self.original = digest(self.control)

    def path(self, name):
        return self.folder/(name + ".vdi")

    def target(self, name):
        """A new prepared disk and the ID that its installation must confirm."""
        path = self.path(name)
        return path, prepare(path).encode()

    def diagnostic(self, name, flag):
        folder = self.folder/name
        folder.mkdir()
        _, _, payload = compile_efi(*toolchain(), folder, ["--cfg", "installer", "--cfg", flag])
        medium = folder/"installer.iso"
        medium.write_bytes(iso(payload, installer=True))
        return medium

    def setup(self, phase, target, label, *, other=None, medium=None, ram_mib=1024):
        other, medium = other or self.control, medium or self.optical
        try:
            boot(target, phase, label, partial(exercise, review=inspect_target(target)),
                 optical=medium, control=other, ram_mib=ram_mib)
        finally:
            vbox("closemedium", "dvd", medium, check=False)
            for path in (target, other):
                vbox("closemedium", "disk", path, check=False)
        if other == self.control and digest(self.control) != self.original:
            raise RuntimeError(f"control disk changed during {phase}")

    def restart(self, target, prefix):
        """Write a file on an installed disk and read it after a cold boot."""
        token = uuid4().hex.encode()
        try:
            for phase in ("write", "restart"):
                boot(target, f"{prefix}-{phase}", token, installed, ram_mib=1024)
        finally:
            vbox("closemedium", "disk", target, check=False)


def sectors(lab):
    """Cut power right after single writes, before any flush."""
    interrupted, label = lab.target("sectors")
    pending = dict.fromkeys(lab.plan, bytes(512))
    pending[0] = vdi.read_sector(interrupted, 0)
    medium = lab.diagnostic("sectors", 'install_cut="sector"')
    records = iter(lab.plan)
    for checkpoint in SECTOR_CUTS:
        for lba in records:
            if lba == 0:
                raise RuntimeError(f"missing sector checkpoint {checkpoint}")
            del pending[lba]
            if lba == checkpoint:
                break
        if not any(lab.plan[checkpoint]):
            raise RuntimeError("sector checkpoint must require a write")
        lab.setup(f"install-sector-{checkpoint}", interrupted, label, medium=medium)
        verify_disk(interrupted, pending)
    lab.setup("install-sector-resume", interrupted, label)
    verify_disk(interrupted)
    print("PASS sector cuts, ordinary installer resume and unchanged control")


def refusals(lab, export=None):
    """Cancel, refuse unclear targets, then install with the keyboard."""
    disk, label = lab.target("target")
    second, _ = lab.target("second")
    before, other = digest(disk), digest(second)
    lab.setup("install-cancel", disk, label)
    lab.setup("install-wrong-id", disk, label)
    if digest(disk) != before:
        raise RuntimeError("cancelled operation changed target")
    lab.setup("install-ambiguous", second, label, other=disk)
    if digest(disk) != before or digest(second) != other:
        raise RuntimeError("ambiguous targets changed")
    vdi.write_sector(second, 2048, b"occupied".ljust(512, b"\0"))
    occupied = digest(second)
    lab.setup("install-occupied", second, label)
    if digest(second) != occupied:
        raise RuntimeError("occupied disk changed")
    clean, label = lab.target("clean")
    lab.setup("install-clean", clean, label, ram_mib=4096)
    verify_disk(clean)
    if export is not None:
        vdi.clone(clean, export)
        verify_disk(export)


def torn(lab, disk, label, name):
    """Leave one sector half written on a copy. The installer must refuse it."""
    phase = "install-torn-" + name
    copy = lab.path(phase)
    vdi.clone(disk, copy)
    lba, boundary = TEARS[name]
    old = vdi.read_sector(copy, lba)
    half = lab.plan[lba][:boundary] + old[boundary:]
    if half in (old, lab.plan[lba]):
        raise RuntimeError(f"ineffective sector tear: {phase}")
    vdi.write_sector(copy, lba, half)
    damaged = digest(copy)
    lab.setup(phase, copy, label)
    if digest(copy) != damaged:
        raise RuntimeError(f"installer modified damaged disk: {phase}")


def resume_clone(lab, disk, label, pending):
    root = lab.folder/"profiles"
    source_hash = digest(disk)
    args = ("--resume-from", disk, label.decode(), "--ram-mib", "1024")
    review = run_manager(root, "create", "Resume", *args, "--review")
    if review["saved"] or run_manager(root, "disks") or run_manager(root, "list"):
        raise RuntimeError("resume preview published media")
    profile = preset(root, "Resume", *args)
    copy = Path(profile["disk"]["path"])
    new_id = profile["disk"]["target_id"].encode()
    if new_id == label or profile["disk"]["uuid"] == review["clone_source"]["uuid"]:
        raise RuntimeError("resume clone reused source identity")
    verify_disk(copy, {**pending, 0: vdi.read_sector(copy, 0)})
    lab.setup("resume-install", copy, new_id, medium=Path(profile["iso"]["path"]))
    verify_disk(copy)
    run_manager(root, "configure", "Resume", "--eject")
    checked = run_manager(root, "check", "Resume")["machine"]
    if checked["boot_order"] != ["disk"] or "target_id" in checked["disk"]:
        raise RuntimeError("resume clone did not transition to installed")
    lab.restart(copy, "resume")
    if digest(disk) != source_hash:
        raise RuntimeError("resume changed interrupted source")
    (OUT/"resume-media.log").write_text(
        f"Source {label.decode()} clone {new_id.decode()}\nUnchanged source SHA256 {source_hash}\n",
        encoding="ascii")


def lost_cache(lab, disk, label):
    """A subset of unflushed payload writes survives in arbitrary order."""
    cache = lab.path("cache")
    vdi.clone(disk, cache)
    for lba in (2048, 2, (64 << 21)-33):
        if not any(lab.plan[lba]):
            raise RuntimeError("cache fixture must discard nonzero data")
        vdi.write_sector(cache, lba, bytes(512))
    lab.setup("install-cache", cache, label)
    verify_disk(cache)


def checkpoints(lab):
    """Reconnect one disk at successive publication checkpoints.
    After the final flush it must already be a complete installation."""
    disk, label = lab.target("target")
    marker = vdi.read_sector(disk, 0)
    torn(lab, disk, label, "payload")
    for stage in STAGES:
        lab.setup("install-cut-" + stage, disk, label, medium=lab.diagnostic(stage, f'install_cut="{stage}"'))
        pending = {}
        if stage != "mbr":
            pending[0] = marker
        if stage in ("data", "backup"):
            pending[1] = bytes(512)
        if stage == "data":
            pending[(64 << 21)-1] = bytes(512)
        verify_disk(disk, pending)
        if stage == "data":
            resume_clone(lab, disk, label, pending)
            lost_cache(lab, disk, label)
        if stage != "mbr":
            torn(lab, disk, label, STAGES[STAGES.index(stage)+1])
    lab.restart(disk, "published")


def lost_write(lab):
    """Refuse publication after a lost write, then repair it with the ordinary installer."""
    lost, label = lab.target("lost")
    marker = vdi.read_sector(lost, 0)
    lab.setup("install-lost", lost, label, medium=lab.diagnostic("lost", "install_lost_write"))
    verify_disk(lost, {0: marker, 2048: bytes(512)})
    lab.setup("install", lost, label)
    verify_disk(lost)
    lab.restart(lost, "installed")


# No part shares a disk with another, so three can run side by side.
PARTS = {"sectors": sectors, "refusals": refusals, "checkpoints": checkpoints, "lost": lost_write}


def run(parts=PARTS, export=None):
    def part(name):
        with TemporaryDirectory(dir=OUT) as folder:
            lab = Lab(folder)
            PARTS[name](lab, export) if name == "refusals" else PARTS[name](lab)
            print("PASS part", name, flush=True)
            return lab.original
    with ThreadPoolExecutor(3) as pool:
        controls = [job.result() for job in [pool.submit(part, name) for name in parts]]
    if len(controls) == len(PARTS):
        (OUT/"install-media.log").write_text(
            f"Installer SHA256 {digest(OUT/'ms5linux-installer-x86_64.iso')}\n"
            + "".join(f"Unchanged control VDI SHA256 {original}\n" for original in controls), encoding="ascii")
        print("PASS clean and resumed installation, persistent disk and unchanged controls")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("parts", nargs="*", choices=PARTS, help="run only these parts (default: all)")
    parser.add_argument("--export", type=Path, help="unused VDI path for a verified clean clone")
    args = parser.parse_args()
    if args.export and args.parts and "refusals" not in args.parts:
        parser.error("--export copies the disk of the refusals part")
    run(args.parts or PARTS, args.export)
