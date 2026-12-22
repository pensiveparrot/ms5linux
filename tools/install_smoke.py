"""Exercise the installer only on newly created disposable VDIs."""
import argparse
from hashlib import sha256
from struct import iter_unpack
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from build import compile_efi, toolchain
from live_iso import iso
from prepare_target import prepare
from smoke import OUT, boot, vbox
from machine_smoke import exercise as installed
import vdi


def exercise(conn, log, phase, label, vm):
    conn.settimeout(25)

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

    if phase == "install-ambiguous":
        receive(b"STOP no unique prepared")
        return
    if phase == "install-occupied":
        receive(b"STOP conflicting target")
        return
    prompt = receive(b"Esc cancels.\r\n")
    if b"Target 64 GiB ID " + label not in prompt:
        raise RuntimeError(repr(prompt[-400:]))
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
        if phase == "install-cut":
            receive(b"CUT installer data flushed")
            vbox("controlvm", vm, "poweroff")
            return
        receive(b"then boot SATA port zero.")
    vbox("controlvm", vm, "screenshotpng", OUT/(phase+".png"))


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def verify_disk(path):
    # Unmapped blocks are zero by VDI definition. Compare every mapped byte,
    # including padding and any block allocated outside the intended layout.
    expected = {}
    for lba, data in iter_unpack("<Q512s", (OUT/"installer/plan.bin").read_bytes()):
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


def run(export=None):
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
        _, _, payload = compile_efi(*toolchain(), Path(directory),
                                    ["--cfg", "installer", "--cfg", "install_cut"])
        diagnostic = Path(directory)/"cut.iso"
        diagnostic.write_bytes(iso(payload, installer=True))

        def setup(phase, target, other, medium=optical, expected_id=label):
            try:
                boot(target, phase, expected_id, exercise, optical=medium, control=other)
            finally:
                vbox("closemedium", "dvd", medium, check=False)
                for path in (target, other):
                    vbox("closemedium", "disk", path, check=False)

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
        setup("install-cut", disk, control, diagnostic)
        if (not vdi.read_sector(disk, 0).startswith(b"MS5NEW01"+label)
                or vdi.read_sector(disk, 1) != bytes(512)
                or vdi.read_sector(disk, 2048)[3:11] != b"MS5LINUX"):
            raise RuntimeError("unexpected state before GPT publication")
        setup("install", disk, control)
        verify_disk(disk)
        if digest(control) != original:
            raise RuntimeError("control disk changed")
        try:
            token = uuid4().hex.encode()
            boot(disk, "installed-write", token, installed)
            boot(disk, "installed-restart", token, installed)
        finally:
            vbox("closemedium", "disk", disk, check=False)
        (OUT/"install-media.log").write_text(
            f"Installer SHA256 {digest(optical)}\nUnchanged control VDI SHA256 {original}\n",
            encoding="ascii")
        if export is not None:
            vdi.clone(clean, export)
            verify_disk(export)
        print("PASS clean and resumed installation, persistent disk and unchanged control")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--export", type=Path, help="unused VDI path for a verified clean clone")
    run(parser.parse_args().export)
