"""Rehearse offline recovery on a freshly installed disposable guest."""
import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from build import ESP, LENGTH, OUT, ROOT_SECTORS, snapshot_v2
from install_smoke import digest, exercise as install
from machine_smoke import preset, run_manager as manager
from rescue import rescue, verify_system
from smoke import boot, vbox, wait_poweroff
from vdi import clone, write_sector


def exercise(conn, log, phase, tokens, vm):
    def prompt(expected):
        data = bytearray()
        while not data.endswith(b"ms5> "):
            chunk = conn.recv(4096)
            if not chunk or len(data) > 65536:
                raise RuntimeError("incomplete guest response")
            data.extend(chunk)
            log.write(chunk)
        if expected not in data:
            raise RuntimeError(repr(data[-500:]))

    conn.settimeout(45)
    prompt(b"MS5 user-shell abi=1 bounds=ok")
    seeding = phase == "rescue-seed"
    # Recovery of settings files must also carry the home volume over.
    note = b'"Kept here/saved note.txt"'
    if seeding:
        conn.sendall(b'mkdir "Kept here"\r')
        prompt(b"\r\n~ ms5> ")
        conn.sendall(b"write " + note + b" " + tokens[-1] + b" at home\r")
        prompt(b"\r\n~ ms5> ")
    conn.sendall(b"cat " + note + b"\r")
    prompt(b" at home\r\n~ ms5> ")
    conn.sendall(b"check\r")
    prompt(b"every checksum matches")
    conn.sendall(b"cd /\r")
    prompt(b"cd /\r\nms5> ")
    if seeding:
        for token in tokens:
            conn.sendall(b"write profile " + token + b"\r")
            prompt(b"flushed\r\n")
    else:
        conn.sendall(b"cat profile\r")
        prompt(b"\r\n"+tokens[0]+b"\r\n")
        if phase == "rescue-combined":
            conn.sendall(b"cat earlier\r")
            prompt(b"\r\n"+tokens[1]+b"\r\n")
        conn.sendall(b"calc 6 * 7\r")
        prompt(b"\r\n42\r\n")
    conn.sendall(b"halt\r")
    data = bytearray()
    while b"MS5 halted" not in data:
        chunk = conn.recv(4096)
        if not chunk or len(data) > 65536:
            raise RuntimeError("guest did not halt")
        data.extend(chunk)
        log.write(chunk)


def recovery(conn, log, phase, token, vm):
    conn.settimeout(35)

    def receive(end, *expected):
        data = bytearray()
        while end not in data:
            chunk = conn.recv(4096)
            if not chunk or len(data) > 65536:
                raise RuntimeError(repr(data[-500:]))
            data.extend(chunk)
            log.write(chunk)
            log.flush()
        if any(value not in data for value in expected) or b"FAIL " in data:
            raise RuntimeError(repr(data[-500:]))
        return data

    stops = {"ambiguous": b"STOP attach one installed", "gpt": b"STOP no matching GPT",
             "invalid": b"STOP unreadable or conflicting snapshots"}
    action = phase.removeprefix("recovery-")
    if action in stops:
        receive(stops[action])
        return
    # Wait for the full firmware prompt before sending a single serial byte.
    menu = receive(b"Esc cancels.\r\n", b"MS5 recovery")
    if (b"Using backup GPT" in menu) != (action != "primary"):
        raise RuntimeError("wrong GPT path")
    summary = b"Files 1  Text bytes 32"
    if b"L lists files." not in menu or b"profile" in menu or (token and token in menu):
        raise RuntimeError("unexpected recovery preview before listing")
    if action == "cancel":
        if (b"1 Latest generation 1" not in menu or b"2 Previous generation 0" not in menu
                or summary not in menu or b"Files 32  Text bytes 7680" not in menu):
            raise RuntimeError("bad full snapshot menu")
        for first in range(0, 32, 6):
            conn.sendall(b"L")
            page = receive(b"Esc cancels.\r\n", b"Files 32  Text bytes 7680")
            entries = [line.strip() for line in page.splitlines() if b"item" in line]
            expected = [f"item{i:02}  bytes 240".encode() for i in range(first, min(first+6, 32))]
            if (entries != expected or (b"L for next page." in page) != (first+6 < 32)
                    or b"private" in page or (b"profile  bytes 32" in page) != (first == 0)):
                raise RuntimeError(repr(page[-500:]))
        conn.sendall(b"\x1b")
        receive(b"MS5 recovery cancelled")
        return
    if action in ("single", "primary"):
        version = b"0" if action == "primary" else b"1"
        if b"1 Latest generation " + version not in menu or b"2 Previous" in menu:
            raise RuntimeError("bad single snapshot menu")
    elif b"1 Latest generation 2" not in menu or b"2 Previous generation 1" not in menu:
        raise RuntimeError("bad snapshot menu")
    copies = 1 if action in ("primary", "single") else 2
    if menu.count(summary) != copies:
        raise RuntimeError(repr(menu[-500:]))
    if action != "primary":
        conn.sendall(b"l")
        page = receive(b"Esc cancels.\r\n", summary)
        if page.count(b"profile  bytes 32") != copies or token in page:
            raise RuntimeError(repr(page[-500:]))
    if action == "previous":
        vbox("controlvm", vm, "keyboardputstring", "2")
    else:
        conn.sendall(b"1")
    prompt = b"ms5> "
    receive(prompt, b"Snapshot copied to RAM", b"MS5 LIVE root=ram")
    for command, expected in ((b"cat profile", b"\r\n"+token+b"\r\n"),
                              (b"previous profile", b"error: no previous snapshot"),
                              (b"calc 6 * 7", b"\r\n42\r\n"),
                              (b"write profile temporary", b"saved in RAM only"),
                              (b"previous profile", b"\r\n"+token+b"\r\n"),
                              (b"restore profile saved", b"saved in RAM only"),
                              (b"cat saved", b"\r\n"+token+b"\r\n"),
                              (b"cat profile", b"\r\ntemporary\r\n"),
                              (b"irqs", b"sata=00000000")):
        conn.sendall(command+b"\r")
        receive(prompt, expected)
    conn.sendall(b"shutdown\r")
    receive(b"MS5 shutdown discarding RAM files")
    wait_poweroff(vm)


def check_recovery(source, restored, tokens, ram_mib):
    from test_machine import interrupt_manager

    restored_hash = digest(restored)
    root = source.parent
    interrupt_manager(root, "intent", "create", "Interrupted", "--recover-from", restored,
                      "--ram-mib", str(ram_mib))
    staged, = [entry for entry in manager(root, "disks") if entry.get("recovered_from_staging")]
    if staged["attached_to"] or staged["status"] != "available":
        raise RuntimeError("staged clone was not recovered independently")
    profile = preset(root, "Restored", "--disk-id", staged["uuid"], "--iso",
                     OUT/"ms5linux-recovery-x86_64.iso", "--ram-mib", str(ram_mib))
    optical = Path(profile["iso"]["path"])
    original = digest(optical)
    saved = digest(source)
    test = Path(profile["disk"]["path"])
    if test.samefile(restored):
        raise RuntimeError("recovery attached the original")
    disk_id = profile["disk"]["uuid"]
    manager(root, "unregister", profile["id"])
    entry = next(d for d in manager(root, "disks") if d["uuid"] == disk_id)
    if entry["attached_to"] or entry["status"] != "available":
        raise RuntimeError("detached recovery clone unavailable")
    profile = preset(root, "Reopened", "--disk-id", disk_id, "--iso", optical,
                     "--ram-mib", str(ram_mib))
    if Path(profile["disk"]["path"]) != test:
        raise RuntimeError("wrong disk reopened")
    control = source.with_name("second.vdi")

    def check(action, token=b""):
        before = digest(test)
        other = digest(control) if action == "ambiguous" else None
        try:
            boot(test, "recovery-"+action, token, recovery, optical=optical,
                 ram_mib=profile["ram_mib"], cpus=profile["cpus"],
                 control=control if action == "ambiguous" else None)
        finally:
            vbox("closemedium", "dvd", optical, check=False)
            for path in (test, control):
                vbox("closemedium", "disk", path, check=False)
        if (digest(test) != before or digest(source) != saved or digest(optical) != original
                or other is not None and digest(control) != other):
            raise RuntimeError(f"media changed during {action}")

    check("primary", tokens[1])
    manager(root, "unregister", profile["id"])
    before = digest(test)
    preview = manager(root, "delete-disk", disk_id)
    if (preview["deleted"] or digest(test) != before or Path(preview["disk"]["path"]) != test
            or preview["disk"]["capacity_bytes"] != 64 << 30):
        raise RuntimeError("unexpected deletion preview")
    result = manager(root, "delete-disk", disk_id, "--confirm", preview["confirmation"])
    if (not result["deleted"] or test.exists() or digest(restored) != restored_hash
            or digest(optical) != original or any(d["uuid"] == disk_id for d in manager(root, "disks"))):
        raise RuntimeError("clone removal did not preserve unrelated media")
    (OUT/"removal.log").write_text(
        f"Reopened and removed clone {disk_id}\nUnchanged source SHA256 {restored_hash}\n"
        f"Unchanged ISO SHA256 {original}\n", encoding="ascii")
    (OUT/"staging.log").write_text(f"Recovered staged clone {disk_id}\n", encoding="ascii")
    print("PASS recovered, reopened and removed staged clone without changing source or ISO")
    # VirtualBox EFI repairs a damaged primary header before booting the
    # DVD when the protective MBR is intact. Exercise fallback on a clone
    # missing both sectors so firmware leaves the backup GPT alone.
    profile = preset(source.parent, "Damaged", "--recover-from", source, "--ram-mib", str(ram_mib))
    test = Path(profile["disk"]["path"])
    if test.samefile(source) or Path(profile["iso"]["path"]) != optical:
        raise RuntimeError("unexpected recovery media")
    write_sector(test, 0, bytes(512))
    clone(test, control)
    check("latest", tokens[1])
    check("previous", tokens[0])
    check("ambiguous")
    full = snapshot_v2([(f"item{i:02}".encode(), b"private!" * 30) for i in range(32)])
    for offset in range(0, len(full), 512):
        write_sector(test, ESP+LENGTH+offset//512, full[offset:offset+512])
    check("cancel")
    write_sector(test, ESP+LENGTH, bytes(512))
    check("single", tokens[0])
    write_sector(test, ESP+LENGTH+17, bytes(512))
    check("invalid")
    write_sector(test, (64 << 21)-1, bytes(512))
    check("gpt")
    (OUT/"recovery-media.log").write_text(f"Unchanged recovery ISO SHA256 {original}\n",
                                          encoding="ascii")


def run(ram_mib=4096):
    with TemporaryDirectory(dir=OUT) as directory:
        root = Path(directory)
        profile = preset(root, "Install", "--install-ms5", "--ram-mib", str(ram_mib))
        source = Path(profile["disk"]["path"])
        optical = Path(profile["iso"]["path"])
        label = profile["disk"]["target_id"]
        tokens = [uuid4().hex.encode() for _ in range(2)]
        try:
            boot(source, "rescue-install", label.encode(), install, optical=optical,
                 ram_mib=profile["ram_mib"], cpus=profile["cpus"])
        finally:
            vbox("closemedium", "dvd", optical, check=False)
            vbox("closemedium", "disk", source, check=False)
        manager(root, "configure", profile["id"], "--eject")
        installed = manager(root, "check", profile["id"])["machine"]
        if (installed["boot_order"] != ["disk"] or "target_id" in installed["disk"]
                or installed["disk"]["uuid"] != profile["disk"]["uuid"]):
            raise RuntimeError("unexpected installed profile")
        try:
            boot(source, "rescue-seed", tokens, exercise,
                 ram_mib=installed["ram_mib"], cpus=installed["cpus"])
        finally:
            vbox("closemedium", "disk", source, check=False)
        # Remove the primary GPT header, EFI boot sector and calculator header.
        for lba in (1, ESP, ESP+LENGTH+ROOT_SECTORS):
            write_sector(source, lba, bytes(512))
        before = digest(source)
        for phase, generation, token in (("latest", None, tokens[1]), ("previous", 1, tokens[0])):
            target = Path(directory)/(phase+".vdi")
            result = rescue(source, target, generation)
            if (result["primary_gpt"] or not result["backup_gpt"] or result["home"]["items"] < 8
                    or result["selected"] != (generation or 2) or digest(source) != before):
                raise RuntimeError("wrong recovery state")
            try:
                boot(target, "rescue-"+phase, [token], exercise, ram_mib=ram_mib)
            finally:
                vbox("closemedium", "disk", target, check=False)
        changes = rescue(source, compare=True)
        if changes["changed"] != ["profile"] or changes["older"] != 1 or changes["latest"] != 2:
            raise RuntimeError("incorrect snapshot comparison")
        target = Path(directory)/"combined.vdi"
        rescue(source, target, changes["older"], copies=[("profile", "earlier")])
        verify_system(target)
        try:
            boot(target, "rescue-combined", [tokens[1], tokens[0]], exercise, ram_mib=ram_mib)
        finally:
            vbox("closemedium", "disk", target, check=False)
        if digest(source) != before:
            raise RuntimeError("selective recovery changed source")
        print("PASS both file versions on the same recovered guest")
        (OUT/"rescue-media.log").write_text(f"Unchanged source VDI SHA256 {before}\n", encoding="ascii")
        print("PASS recovered both generations from backup GPT without changing source")
        check_recovery(source, Path(directory)/"latest.vdi", tokens, ram_mib)
        (OUT/"preset.log").write_text(f"Installed target {label} disk {installed['disk']['uuid']}\n"
                                      f"Verified two independent recovery clones at {ram_mib} MiB\n", encoding="ascii")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--ram-mib", type=int, default=4096)
    run(cli.parse_args().ram_mib)
