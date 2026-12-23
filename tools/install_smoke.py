"""Exercise the installer only on newly created disposable VDIs."""
import argparse
from functools import partial
from hashlib import sha256
from struct import iter_unpack
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from build import compile_efi, toolchain
from live_iso import iso
from prepare_target import inspect_target, prepare
from smoke import OUT, boot, vbox
from machine_smoke import exercise as installed, preset, run_manager
import vdi

# GPT entries, EFI boot sector, EFI executable, root and backup entries.
SECTOR_CUTS = (2, 2048, 5155, 198656, 134217695)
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


def run(export=None, *, sectors_only=False):
    optical = OUT/"ms5linux-installer-x86_64.iso"
    with TemporaryDirectory(dir=OUT) as directory:
        disk = Path(directory)/"target.vdi"
        control = Path(directory)/"control.vdi"
        label = prepare(disk).encode()
        vdi.create(control, 65536)
        vdi.write_sector(control, 2048, uuid4().bytes*32)
        original = digest(control)
        before = digest(disk)
        second = Path(directory)/"second.vdi"
        prepare(second)
        def diagnostic(name, flag):
            _, _, payload = compile_efi(*toolchain(), Path(directory),
                                        ["--cfg", "installer", "--cfg", flag])
            medium = Path(directory)/(name+".iso")
            medium.write_bytes(iso(payload, installer=True))
            return medium

        def setup(phase, target, other, medium=optical, expected_id=label, ram_mib=4096):
            runner = partial(exercise, review=inspect_target(target))
            try:
                boot(target, phase, expected_id, runner, optical=medium, control=other,
                     ram_mib=ram_mib)
            finally:
                vbox("closemedium", "dvd", medium, check=False)
                for path in (target, other):
                    vbox("closemedium", "disk", path, check=False)
            if other == control and digest(control) != original:
                raise RuntimeError(f"control disk changed during {phase}")

        plan = dict(iter_unpack("<Q512s", (OUT/"installer/plan.bin").read_bytes()))
        interrupted = Path(directory)/"sectors.vdi"
        target_id = prepare(interrupted).encode()
        pending = dict.fromkeys(plan, bytes(512))
        pending[0] = vdi.read_sector(interrupted, 0)
        medium = diagnostic("sectors", 'install_cut="sector"')
        records = iter(plan)
        for checkpoint in SECTOR_CUTS:
            for lba in records:
                if lba == 0:
                    raise RuntimeError(f"missing sector checkpoint {checkpoint}")
                del pending[lba]
                if lba == checkpoint:
                    break
            if not any(plan[checkpoint]):
                raise RuntimeError("sector checkpoint must require a write")
            setup(f"install-sector-{checkpoint}", interrupted, control, medium, target_id)
            verify_disk(interrupted, pending)
        setup("install-sector-resume", interrupted, control, expected_id=target_id)
        verify_disk(interrupted)
        print("PASS sector cuts, ordinary installer resume and unchanged control")
        if sectors_only:
            return

        setup("install-cancel", disk, control)
        setup("install-wrong-id", disk, control)
        if digest(disk) != before:
            raise RuntimeError("cancelled operation changed target")
        other_hash = digest(second)
        setup("install-ambiguous", second, disk)
        if digest(disk) != before or digest(second) != other_hash:
            raise RuntimeError("ambiguous targets changed")
        vdi.write_sector(second, 2048, b"occupied".ljust(512, b"\0"))
        occupied = digest(second)
        setup("install-occupied", second, control)
        if digest(second) != occupied:
            raise RuntimeError("occupied disk changed")
        clean = Path(directory)/"clean.vdi"
        setup("install-clean", clean, control, expected_id=prepare(clean).encode())
        verify_disk(clean)
        marker = vdi.read_sector(disk, 0)

        def torn(name):
            phase = "install-torn-" + name
            copy = Path(directory)/(phase + ".vdi")
            vdi.clone(disk, copy)
            lba, boundary = TEARS[name]
            old = vdi.read_sector(copy, lba)
            partial = plan[lba][:boundary] + old[boundary:]
            if partial in (old, plan[lba]):
                raise RuntimeError(f"ineffective sector tear: {phase}")
            vdi.write_sector(copy, lba, partial)
            damaged = digest(copy)
            setup(phase, copy, control)
            if digest(copy) != damaged:
                raise RuntimeError(f"installer modified damaged disk: {phase}")

        def resume_clone():
            root = Path(directory)/"profiles"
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
            setup("resume-install", copy, control, Path(profile["iso"]["path"]), new_id,
                  profile["ram_mib"])
            verify_disk(copy)
            run_manager(root, "configure", "Resume", "--eject")
            checked = run_manager(root, "check", "Resume")["machine"]
            if checked["boot_order"] != ["disk"] or "target_id" in checked["disk"]:
                raise RuntimeError("resume clone did not transition to installed")
            token = uuid4().hex.encode()
            try:
                for phase in ("resume-write", "resume-restart"):
                    boot(copy, phase, token, installed, ram_mib=checked["ram_mib"])
            finally:
                vbox("closemedium", "disk", copy, check=False)
            if digest(disk) != source_hash:
                raise RuntimeError("resume changed interrupted source")
            (OUT/"resume-media.log").write_text(
                f"Source {label.decode()} clone {new_id.decode()}\nUnchanged source SHA256 {source_hash}\n",
                encoding="ascii")

        torn("payload")
        # Reconnect the same disk at successive publication checkpoints.
        # After the final flush it must already be a complete installation.
        for stage in STAGES:
            medium = diagnostic(stage, f'install_cut="{stage}"')
            setup("install-cut-"+stage, disk, control, medium)
            pending = {}
            if stage != "mbr":
                pending[0] = marker
            if stage in ("data", "backup"):
                pending[1] = bytes(512)
            if stage == "data":
                pending[(64 << 21)-1] = bytes(512)
            verify_disk(disk, pending)
            if stage == "data":
                resume_clone()
                # Model a subset of unflushed payload writes surviving in
                # arbitrary order. Leave later sectors present across gaps.
                cache = Path(directory)/"cache.vdi"
                vdi.clone(disk, cache)
                for lba in (2048, 2, (64 << 21)-33):
                    if not any(plan[lba]):
                        raise RuntimeError("cache fixture must discard nonzero data")
                    vdi.write_sector(cache, lba, bytes(512))
                setup("install-cache", cache, control)
                verify_disk(cache)
            if stage != "mbr":
                torn(STAGES[STAGES.index(stage)+1])
        # Start fresh for the lost-write test. Refuse publication, then
        # repair the missing sector with the ordinary installer.
        lost = Path(directory)/"lost.vdi"
        lost_id = prepare(lost).encode()
        marker = vdi.read_sector(lost, 0)
        setup("install-lost", lost, control, diagnostic("lost", "install_lost_write"), lost_id)
        verify_disk(lost, {0: marker, 2048: bytes(512)})
        setup("install", lost, control, expected_id=lost_id)
        verify_disk(lost)
        for target, prefix in ((disk, "published"), (lost, "installed")):
            try:
                token = uuid4().hex.encode()
                boot(target, prefix+"-write", token, installed)
                boot(target, prefix+"-restart", token, installed)
            finally:
                vbox("closemedium", "disk", target, check=False)
        (OUT/"install-media.log").write_text(
            f"Installer SHA256 {digest(optical)}\nUnchanged control VDI SHA256 {original}\n",
            encoding="ascii")
        if export is not None:
            vdi.clone(clean, export)
            verify_disk(export)
        print("PASS clean and resumed installation, persistent disk and unchanged control")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--sectors-only", action="store_true", help="only test pre-flush sector cuts and resume")
    mode.add_argument("--export", type=Path, help="unused VDI path for a verified clean clone")
    args = parser.parse_args()
    run(args.export, sectors_only=args.sectors_only)
