"""Exercise saved host profiles on disposable external VirtualBox guests."""
from hashlib import file_digest
from functools import partial
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
from uuid import uuid4

from build import ESP, LENGTH, ROOT_SECTORS
import machine
from rescue import verify_system
import smoke
import vdi


def exercise(conn, log, phase, token, vm):
    def receive(end, expected):
        data = bytearray()
        while not data.endswith(end):
            chunk = conn.recv(4096)
            if not chunk or len(data) > 65536:
                raise RuntimeError("incomplete guest response")
            log.write(chunk)
            data.extend(chunk)
        if expected not in data:
            raise RuntimeError(repr(data[-500:]))

    conn.settimeout(45)
    receive(b"ms5> ", b"MS5 user-shell abi=1 bounds=ok")
    conn.sendall(b"cd /\r")
    receive(b"\r\nms5> ", b"cd /")
    if phase in ("machine-write", "installed-write"):
        smoke.inspect_ms5p(conn, receive)
    if phase == "machine-write":
        for command, expected in (
            (b"vm", b"Native VM execution unavailable"),
            (b"vm plan Lab 2 1024 install 65536", b"Projected valid plans=1 vCPU=2\r\n"
             b"Memory MiB guest=1024 video=128 host=1024\r\nTotal RAM MiB=2176\r\n"
             b"VDI estimate (MiB) virtual=65536 initial=3 maximum=65538\r\n"
             b"Preview only. Use vm create to save."),
            (b"vm space", b"VDI estimate (MiB) virtual=0 initial=0 maximum=0"),
            (b"vm budget 0 0 0", b"Valid plans=0\r\nvCPU required=0 remaining=0"),
            (b"vm budget 1 512 2 Lab", b"error: absent"),
            *((b"vm budget " + args, b"usage: vm budget") for args in
              (b"1 512", b"01 512 2", b"1  2", b"1 512 -1", b"4294967296 512 2",
               b"1 512 2 ../bad", b"1 512 2 ")),
            (b"vm show Lab", b"error: absent"),
            (b"vm create Lab 0 1024 dynamic 4", b"error: invalid VM settings"),
            (b"vm create Lab 2 511 fixed 4", b"error: invalid VM settings"),
            (b"vm create Lab 2 1024 install 32", b"error: invalid VM settings"),
            (b"vm create Lab 2 1024 dynamic 4294967296", b"error: invalid VM settings"),
            (b"vm update Lab 2 1024 install 65536", b"error: absent"),
            (b"vm create Lab 1 512 dynamic 4", b"flushed"),
            (b"vm create Lab 1 512 fixed 2", b"error: exists"),
            (b"vm update Lab 1 512 install 4", b"error: invalid VM settings"),
            (b"vm plan Lab 2 1024 install 65536",
             b"Current: Lab [vCPU RAM-MiB mode disk-MiB] 1 512 dynamic 4 boot=disk UEFI AHCI network=off shares=off\r\n"
             b"VDI estimate (MiB) virtual=4 initial=2 maximum=6\r\n"
             b"Proposed: Lab [vCPU RAM-MiB mode disk-MiB] 2 1024 install 65536 boot=iso,disk"),
            (b"vm space", b"VDI estimate (MiB) virtual=4 initial=2 maximum=6"),
            (b"cat Lab", b"\r\nMS5VM001 1 512 dynamic 4\r\n"),
            (b"vm update Lab 2 1024 install 65536", b"flushed"),
            (b"vm update Lab 2 1024 install 65536", b"VM plan unchanged."),
            (b"vm list", b"2 1024 install 65536 boot=iso,disk"),
            (b"vm plan Archive 1 512 fixed 2", b"fixed 2 boot=disk"),
            (b"vm plan Thin 1 512 dynamic 8", b"dynamic 8 boot=disk"),
            (b"vm create Archive 1 512 fixed 2", b"flushed"),
            (b"vm create Thin 1 512 dynamic 8", b"flushed"),
            (b"vm plan Archive 3 2048 live 0", b"Projected valid plans=3 vCPU=6\r\n"
             b"Memory MiB guest=3584 video=384 host=1024\r\nTotal RAM MiB=4992\r\n"
             b"VDI estimate (MiB) virtual=65544 initial=5 maximum=65548\r\n"
             b"Preview only. Use vm update to save."),
            (b"vm space", b"Valid saved plans=3 (host free space unknown)\r\n"
             b"VDI estimate (MiB) virtual=65546 initial=9 maximum=65552"),
            (b"vm budget 3 2048 9", b"Valid plans=3\r\nvCPU required=4 shortfall=1\r\n"
             b"RAM MiB required=2048 remaining=0\r\nInitial VDI MiB required=9 remaining=0\r\n"
             b"Maximum VDI MiB required=65552 shortfall=65543"),
            (b"vm bu\t 2 1024 5 Th\t", b"vm budget 2 1024 5 Thin\r\n"
             b"Offline profile only. Native VM execution unavailable.\r\n"
             b"Budget comparison only. Valid plans=1\r\nvCPU required=1 remaining=1\r\n"
             b"RAM MiB required=512 remaining=512\r\nInitial VDI MiB required=2 remaining=3\r\n"
             b"Maximum VDI MiB required=10 shortfall=5"),
            (b"vm budget 1 511 3 Archive", b"RAM MiB required=512 shortfall=1\r\n"
             b"Initial VDI MiB required=4 shortfall=1\r\nMaximum VDI MiB required=4 shortfall=1"),
            (b"vm budget 2 1024 8 Archive Th\t", b"vm budget 2 1024 8 Archive Thin\r\n"
             b"Offline profile only. Native VM execution unavailable.\r\n"
             b"Budget comparison only. Valid plans=2\r\nvCPU required=2 remaining=0\r\n"
             b"RAM MiB required=1024 remaining=0\r\nInitial VDI MiB required=6 remaining=2\r\n"
             b"Maximum VDI MiB required=14 shortfall=6"),
            (b"vm budget 2 1024 8 Archive Thin Archive", b"error: duplicate VM plan"),
            (b"vm budget 2 1024 8 Lab missing", b"error: absent"),
            (b"rm Archive", b"flushed"),
            (b"rm Thin", b"flushed"),
        ):
            conn.sendall(command+b"\r")
            receive(b"ms5> ", expected)
    if phase == "machine-restart":
        conn.sendall(b"vm audit\r")
        receive(b"ms5> ", b"VM audit valid=1 invalid=0 name-conflict groups=0")
        conn.sendall(b"vm budget 2 1024 65538\r")
        receive(b"ms5> ", b"Valid plans=1\r\nvCPU required=2 remaining=0\r\n"
                b"RAM MiB required=1024 remaining=0\r\nInitial VDI MiB required=3 remaining=65535\r\n"
                b"Maximum VDI MiB required=65538 remaining=0")
        conn.sendall(b"vm space\r")
        receive(b"ms5> ", b"VDI estimate (MiB) virtual=65536 initial=3 maximum=65538")
        conn.sendall(b"vm show Lab\r")
        receive(b"ms5> ", b"2 1024 install 65536 boot=iso,disk")
        conn.sendall(b"cat Lab\r")
        receive(b"ms5> ", b"\r\nMS5VM001 2 1024 install 65536\r\n")
    if phase == "clone-write":
        inherited, token = token
        conn.sendall(b"cat profile\r")
        receive(b"ms5> ", b"\r\n" + inherited + b"\r\n")
        conn.sendall(b"vm create Copy 1 1024 fixed 128\r")
        receive(b"ms5> ", b"flushed")
        conn.sendall(b"vm create Demo 1 1024 live 0\r")
        receive(b"ms5> ", b"flushed")
    if phase == "clone-restart":
        conn.sendall(b"vm show Demo\r")
        receive(b"ms5> ", b"1 1024 live 0 boot=iso UEFI AHCI network=off shares=off\r\n"
                b"VDI estimate (MiB) virtual=0 initial=0 maximum=0")
        conn.sendall(b"vm budget 1 1024 0 Demo\r")
        receive(b"ms5> ", b"Valid plans=1\r\nvCPU required=1 remaining=0\r\n"
                b"RAM MiB required=1024 remaining=0\r\nInitial VDI MiB required=0 remaining=0\r\n"
                b"Maximum VDI MiB required=0 remaining=0")
        conn.sendall(b"vm fit 3 3328 133 Copy Lab\r")
        receive(b"ms5> ", b"Total RAM MiB required=3328 remaining=0")
        conn.sendall(b"vm budget 3 2048 133 Copy Lab\r")
        receive(b"ms5> ", b"Valid plans=2\r\nvCPU required=3 remaining=0\r\n"
                b"RAM MiB required=2048 remaining=0\r\nInitial VDI MiB required=133 remaining=0\r\n"
                b"Maximum VDI MiB required=65668 shortfall=65535")
    if phase in ("machine-write", "clone-write", "installed-write", "published-write", "import-write", "resume-write",
                 "scratch-fixed-write", "scratch-dynamic-write"):
        conn.sendall(b"write profile " + token + b"\r")
        receive(b"ms5> ", b"flushed\r\n")
    conn.sendall(b"cat profile\r")
    receive(b"ms5> ", b"\r\n" + token + b"\r\n")
    conn.sendall(b"halt\r")
    receive(b"MS5 halted\r\n", b"MS5 halted")


def run_manager(root, *args):
    command = [sys.executable, machine.__file__, "--root", root, *args]
    for _ in range(120):
        result = subprocess.run(command, capture_output=True, timeout=30)
        # The manager refuses while other programs hold the memory. Wait for them.
        if b"insufficient host memory" not in result.stderr and b"MiB of guest RAM" not in result.stderr:
            break
        time.sleep(5)
    sys.stderr.write(result.stderr.decode(errors="replace"))
    result.check_returncode()
    return json.loads(result.stdout)


def preset(root, name, *args):
    created = run_manager(root, "create", name, *args)
    checked = run_manager(root, "check", created["id"])["machine"]
    if checked != created or checked["boot_order"] != ["iso", "disk"]:
        raise RuntimeError("preset did not survive a new manager process")
    return checked


def scratch_boot(kind):
    from test_machine import interrupt_manager

    def digest(path):
        with vdi.locked(path) as stream:
            return file_digest(stream, "sha256").hexdigest()

    source = smoke.OUT/"ms5linux-x86_64.vdi"
    original = digest(source)
    with TemporaryDirectory(dir=smoke.OUT) as directory:
        root = Path(directory)
        manager = partial(run_manager, root)
        interrupt_manager(root, "after-link", "clone-disk", "--disk", source, "--format", kind)
        entry, = manager("staging")
        stage = Path(entry["path"])
        saved = digest(stage)
        action = ("salvage-disk", entry["folder"])
        review = manager(*action)
        if not review["clone_source"]["scratch_link"] or review["clone_source"]["sha256"] != saved:
            raise RuntimeError("unexpected staged source")
        copy = manager(*action, "--confirm", review["confirmation"])
        if copy["format"] != kind or copy["uuid"] == review["clone_source"]["uuid"]:
            raise RuntimeError("unexpected salvaged disk")
        manager("create", "Recovered", "--disk-id", copy["uuid"], "--ram-mib", "1024")
        marker = uuid4().hex.encode()
        for phase in ("write", "restart"):
            profile = manager("check", "Recovered")["machine"]
            path = Path(profile["disk"]["path"])
            try:
                smoke.boot(path, f"scratch-{kind}-{phase}", marker, exercise,
                           ram_mib=profile["ram_mib"], cpus=profile["cpus"])
            finally:
                smoke.vbox("closemedium", "disk", path, check=False)
        if digest(source) != original or digest(stage) != saved or stage.stat().st_nlink != 2:
            raise RuntimeError("source changed during salvage")
        print(f"PASS {kind} scratch recovery and cold restart, sources unchanged")


def grown_clones():
    """Check VirtualBox capacity and identity, then verify each logical block locally."""
    with TemporaryDirectory(dir=smoke.OUT) as directory:
        root = Path(directory)
        manager = partial(run_manager, root)
        source = root/"original.vdi"
        vdi.create(source, 2)
        marker = bytes(range(256))*2
        vdi.write_sector(source, 4095, marker)
        before = source.read_bytes()
        fixed = manager("clone-disk", "--disk", source, "--size-mib", "4", "--format", "fixed")
        manager("create", "Base", "--disk-id", fixed["uuid"], "--cpus", "1", "--ram-mib", "512")
        manager("clone-profile", "Base", "Larger", "--format", "dynamic", "--size-mib", "6")
        larger = manager("check", "Larger")["machine"]["disk"]
        report = manager("compare-disks", fixed["uuid"], larger["uuid"], "--verify-growth")
        if not report["growth_verified"] or report["added_sectors"] != 4096:
            raise RuntimeError("managed growth verification failed after restart")
        for name, size in (("Base", 4), ("Larger", 6)):
            disk = manager("check", name)["machine"]["disk"]
            path = Path(disk["path"])
            if disk["capacity_bytes"] != size*vdi.BLOCK:
                raise RuntimeError("expanded capacity lost on restart")
            try:
                report = smoke.vbox("showmediuminfo", "disk", path).stdout
                if f"Capacity: {size} MBytes" not in " ".join(report.split()) or disk["uuid"] not in report:
                    raise RuntimeError("VirtualBox disagrees with manager capacity or disk identity")
            finally:
                smoke.vbox("closemedium", "disk", path, check=False)
            with vdi.locked(path) as stream:
                image = vdi.parse(stream)
                for i in range(size):
                    expected = bytes(vdi.BLOCK-512) + marker if i == 1 else vdi.ZERO
                    if image.read(stream, i) != expected:
                        raise RuntimeError("unexpected original bytes or expanded disk tail")
        if source.read_bytes() != before:
            raise RuntimeError("expanded clone changed its source")
        print("PASS expanded fixed and dynamic clones through VirtualBox")


def run():
    grown_clones()
    with TemporaryDirectory(dir=smoke.OUT) as directory:
        root = Path(directory)
        source = smoke.OUT/"ms5linux-x86_64.vdi"

        def digest(path):
            with vdi.locked(path) as stream:
                return file_digest(stream, "sha256").hexdigest()

        manager = partial(run_manager, root)

        def boot(name, disk, phase, token):
            profile = manager("check", name)["machine"]
            path = Path(disk["path"])
            if (profile["disk"]["uuid"] != disk["uuid"] or profile["boot_order"] != ["disk"]
                    or Path(profile["disk"]["path"]) != path):
                raise RuntimeError("unexpected profile or media")
            try:
                smoke.boot(path, phase, token, exercise, ram_mib=profile["ram_mib"], cpus=profile["cpus"])
            finally:
                smoke.vbox("closemedium", "disk", path, check=False)

        original = digest(source)
        fixed = manager("clone-disk", "--disk", source, "--format", "fixed")
        if manager("list") or fixed["format"] != "fixed":
            raise RuntimeError("expected a detached fixed disk")
        manager("create", "Guest", "--disk-id", fixed["uuid"], "--ram-mib", "1024")
        first = uuid4().hex.encode()
        variable = (str(uuid4()), "TestMarker")
        manager("firmware", "Guest", *variable, "--set", first.decode())
        boot("Guest", fixed, "machine-write", first)
        saved = digest(Path(fixed["path"]))
        estimate = manager("disk-space", fixed["uuid"], "--scan")
        request = ("clone-profile", "Guest", "Copy", "--format", "dynamic")
        preview = manager(*request, "--review")
        copied = manager(*request)
        dynamic = copied["disk"]
        if (preview["machine"]["disk"]["file_bytes"] != dynamic["file_bytes"]
                or copied["id"] == preview["source_id"] or copied["ram_mib"] != 1024):
            raise RuntimeError("unexpected cloned profile or allocation")
        if (dynamic["uuid"] == fixed["uuid"] or dynamic["format"] != "dynamic"
                or estimate["dynamic_clone_bytes"] != dynamic["file_bytes"]
                or dynamic["file_bytes"] >= fixed["file_bytes"]):
            raise RuntimeError("expected an independent compact dynamic disk")
        compare = ("compare-disks", fixed["uuid"], dynamic["uuid"])
        initial = manager(*compare)
        if not initial["equal"] or initial["same_uuid"]:
            raise RuntimeError("clone differs from the source or reused its UUID")
        if manager("firmware", "Copy")["variables"]:
            raise RuntimeError("disk clone inherited source profile variables")
        second = uuid4().hex.encode()
        manager("firmware", "Copy", *variable, "--set", second.decode())
        boot("Copy", dynamic, "clone-write", (first, second))
        edited = manager(*compare)
        root_start = ESP + LENGTH
        if (edited["equal"] or edited["omitted_ranges"]
                or any(r["first_sector"] < root_start
                       or r["first_sector"] + r["sector_count"] > root_start + ROOT_SECTORS
                       for r in edited["ranges"])):
            raise RuntimeError("expected changes only in the clone's guest file table")
        from test_vdi import interrupt_write
        sector = 110 * 2048  # Free space of the home volume, which this session never writes.
        path = Path(dynamic["path"])
        if vdi.read_sector(path, sector) != bytes(512):
            raise RuntimeError("expected an unused test sector")
        before = manager("disk-space", dynamic["uuid"])
        def group_growth():
            checked = manager("check-group", "Guest", "Copy")
            volume, = checked["volumes"]
            if (volume["disks"] != [fixed["uuid"], dynamic["uuid"]]
                    or checked["budget"]["ram_mib"]["required"] != 2048
                    or checked["budget"]["cpus"]["required"] != 4
                    or any(m["effective_boot_order"] != ["disk"] for m in checked["machines"])):
                raise RuntimeError("registered group media or resources disagree")
            return volume["growth_bytes"]["required"]

        if group_growth() != before["remaining_growth_bytes"]:
            raise RuntimeError("registered group growth before allocation")
        interrupt_write(path, 2, sector)
        action = ("recover-disk", dynamic["uuid"])
        review = manager(*action)
        if review["disk"]["pending_sector"] != sector or review["disk"]["attached_to"] != ["Copy"]:
            raise RuntimeError("unexpected pending clone write")
        recovered = manager(*action, "--confirm", review["confirmation"])
        if not recovered["recovered"]:
            raise RuntimeError("clone recovery failed")
        after = manager("disk-space", dynamic["uuid"])
        if group_growth() != after["remaining_growth_bytes"]:
            raise RuntimeError("registered group growth after recovery")
        print("PASS registered group resource and growth checks across allocation recovery")
        if (after["file_bytes"] != before["file_bytes"] + vdi.BLOCK
                or before["remaining_growth_bytes"] != after["remaining_growth_bytes"] + vdi.BLOCK):
            raise RuntimeError("replayed allocation did not consume one block")
        print("PASS dynamic clone estimate and managed VDI growth")
        rename = ("configure", copied["id"], "--rename", "Archive")
        preview = manager(*rename, "--review")
        if preview["machine"]["name"] != "Archive" or manager("show", "Copy")["id"] != copied["id"]:
            raise RuntimeError("rename review changed the saved profile")
        renamed = manager(*rename)
        if (renamed != preview["machine"] or manager("show", "Archive")["id"] != copied["id"]
                or renamed["disk"]["uuid"] != dynamic["uuid"]):
            raise RuntimeError("rename changed machine or disk identity")
        boot("Archive", dynamic, "clone-restart", second)
        print("PASS renamed clone retained disk and guest marker across cold boot")
        replayed = manager(*compare)
        if (replayed["changed_sectors"] != edited["changed_sectors"] + 1
                or replayed["ranges"] != edited["ranges"] + [dict(first_sector=sector, sector_count=1)]):
            raise RuntimeError("replay and cold boot changed unexpected sectors")
        print("PASS logical clone comparison before edits and after journal recovery")
        group = manager("guest-plans", path, "--select", "Lab", "--select", "Copy")
        required = {key: entry["required"] for key, entry in group["budget"].items()}
        if required != dict(cpus=3, ram_mib=2048, total_ram_mib=3328, initial_bytes=133*vdi.BLOCK,
                            maximum_bytes=65668*vdi.BLOCK):
            raise RuntimeError("host and guest group budgets disagree")
        print("PASS selected host and guest VM budgets after clone restart")
        if vdi.read_sector(path, sector) != b"M"*512:
            raise RuntimeError("replayed sector did not survive cold boot")
        print("PASS managed disk recovery after interrupted allocation and cold boot")
        if digest(Path(fixed["path"])) != saved:
            raise RuntimeError("clone writes changed the fixed disk")
        boot("Guest", fixed, "machine-restart", first)
        for name, expected in (("Guest", first), ("Archive", second)):
            if manager("firmware", name, *variable)["value"] != expected.decode():
                raise RuntimeError("profile variable changed across external boots")
            manager("configure", name, "--detach-disk")
            manager("unregister", name)
        print("PASS independent host firmware variable stores across external boots")
        request = ("import-profile", dynamic["path"], "Copy", "--host-name", "Reattached",
                   "--disk-id", fixed["uuid"])
        review = manager(*request)
        if review["reuse"]["sha256"] != saved or manager("list"):
            raise RuntimeError("unexpected disk or registry during import review")
        attached = manager(*request, "--confirm", review["confirmation"])
        if attached["name"] != "Reattached" or attached["cpus"] != 1:
            raise RuntimeError("imported host name or CPU count changed")
        boot("Reattached", fixed, "reuse-restart", first)
        manager("unregister", "Reattached")
        if digest(Path(fixed["path"])) != saved:
            raise RuntimeError("import changed the reused disk")
        print("PASS renamed guest plan booted from the existing fixed disk")
        disks = manager("disks")
        if (manager("list") or digest(source) != original or any(d["attached_to"] for d in disks)
                or {d["uuid"] for d in disks} != {fixed["uuid"], dynamic["uuid"]}):
            raise RuntimeError("unexpected registry or disk after detach")
        (smoke.OUT/"clone-media.log").write_text(
            f"Unchanged source SHA256 {original}\nUnchanged fixed SHA256 {saved}\n"
            f"Fixed bytes {fixed['file_bytes']}\nDynamic bytes {dynamic['file_bytes']}\n",
            encoding="ascii")
        print("PASS independent fixed and dynamic guest disks, detach and unregister")

        from install_smoke import exercise as install, verify_disk
        catalog = manager("guest-plans", fixed["path"])
        plan, = catalog["plans"]
        if (catalog["source_uuid"] != fixed["uuid"] or catalog["rejected"]
                or catalog["name_conflicts"] or plan["issues"]
                or plan["name"] != "Lab" or plan["mode"] != "install"
                or catalog["totals"] != dict(capacity_bytes=65536*vdi.BLOCK,
                                             initial_bytes=3*vdi.BLOCK, maximum_bytes=65538*vdi.BLOCK,
                                             initial_shortfall_bytes=0)):
            raise RuntimeError("host catalog disagrees with persistent guest plans")
        request = ("import-profile", fixed["path"], plan["name"], "--boot-first", "disk", "--boot-next", "iso")
        review = manager(*request)
        if (review["saved"] or manager("list") or len(manager("disks")) != 2
                or review["effective_boot_order"] != ["iso", "disk"]
                or review["machine"]["boot_order"] != ["disk", "iso"]
                or review["source"]["generation"] != catalog["generation"]
                or review["machine"]["disk"]["file_bytes"] != plan["initial_bytes"]):
            raise RuntimeError("import review changed the registry")
        print("PASS guest plan discovery and import preview")
        imported = manager(*request, "--confirm", review["confirmation"])
        profile = manager("check", imported["id"])["machine"]
        if (profile != imported or profile["boot_order"] != ["disk", "iso"]
                or profile["boot_next"]["identity"] != profile["iso"]["sha256"]
                or profile["ram_mib"] != 1024 or profile["cpus"] != 2
                or profile["disk"]["file_bytes"] != 3 * vdi.BLOCK
                or profile["disk"]["capacity_bytes"] != 64 << 30):
            raise RuntimeError("imported settings changed")
        preview = manager("check", "Lab")
        plan = manager("consume-boot", "Lab")
        profile = plan["machine"]
        if (preview["effective_boot_order"] != ["iso", "disk"]
                or plan["effective_boot_order"] != ["iso", "disk"]
                or profile["boot_order"] != ["disk", "iso"] or "boot_next" in profile
                or manager("check", "Lab")["effective_boot_order"] != ["disk", "iso"]):
            raise RuntimeError("one-time ISO boot did not revert to disk priority")
        print("PASS one-time installer ISO selection with persistent disk priority")
        target = Path(profile["disk"]["path"])
        optical = Path(profile["iso"]["path"])
        label = profile["disk"]["target_id"]
        try:
            smoke.boot(target, "import-install", label.encode(), install, optical=optical,
                       ram_mib=profile["ram_mib"], cpus=profile["cpus"])
        finally:
            smoke.vbox("closemedium", "dvd", optical, check=False)
            smoke.vbox("closemedium", "disk", target, check=False)
        verify_disk(target)
        baseline = verify_system(target)
        manager("configure", "Lab", "--eject")
        marker = uuid4().hex.encode()
        for phase in ("import-write", "import-restart"):
            boot("Lab", profile["disk"], phase, marker)
        if verify_system(target) != baseline:
            raise RuntimeError("installed system changed after guest file writes")
        print("PASS installed boot and application regions after persistent guest edits")
        if digest(Path(fixed["path"])) != saved:
            raise RuntimeError("import changed the source guest")
        (smoke.OUT/"import-media.log").write_text(
            f"Installed target {label}\nUnchanged source SHA256 {saved}\n", encoding="ascii")
        print("PASS guest profile imported, installed and cold booted")

        from live_smoke import exercise as live
        source_disk = Path(dynamic["path"])
        source_hash = digest(source_disk)
        optical = smoke.OUT/"ms5linux-x86_64.iso"
        disks = manager("disks")
        request = ("import-profile", source_disk, "Demo", "--iso", optical)
        review = manager(*request)
        imported = manager(*request, "--confirm", review["confirmation"])
        profile = manager("check", "Demo")["machine"]
        if (profile != imported or profile["disk"] is not None or profile["boot_order"] != ["iso"]
                or profile["iso"] != review["machine"]["iso"] or not profile["iso"]["read_only"]
                or manager("disks") != disks):
            raise RuntimeError("unexpected diskless import")
        try:
            smoke.boot(None, "import-diskless", uuid4().hex.encode(), live, optical=optical,
                       ram_mib=profile["ram_mib"], cpus=profile["cpus"])
        finally:
            smoke.vbox("closemedium", "dvd", optical, check=False)
        if manager("check", "Demo")["machine"] != profile or digest(source_disk) != source_hash:
            raise RuntimeError("diskless boot changed the profile or source")
        print("PASS imported diskless ISO boot")
        request = ("import-profile", source_disk, "Copy", "--host-name", "Live",
                   "--iso", optical, "--boot-first", "iso")
        review = manager(*request)
        imported = manager(*request, "--confirm", review["confirmation"])
        profile = manager("check", "Live")["machine"]
        if (profile != imported or profile["boot_order"] != ["iso", "disk"]
                or profile["iso"] != review["machine"]["iso"] or not profile["iso"]["read_only"]
                or Path(profile["iso"]["path"]) != optical):
            raise RuntimeError("imported live ISO settings changed")
        target = Path(profile["disk"]["path"])
        before = digest(target)
        try:
            smoke.boot(target, "import-live", uuid4().hex.encode(), live, optical=optical,
                       ram_mib=profile["ram_mib"], cpus=profile["cpus"])
        finally:
            smoke.vbox("closemedium", "dvd", optical, check=False)
            smoke.vbox("closemedium", "disk", target, check=False)
        if (manager("check", "Live")["machine"] != profile or digest(target) != before
                or digest(source_disk) != source_hash):
            raise RuntimeError("live boot changed the profile or media")
        print("PASS imported live ISO boot with unchanged source, target and ISO")


if __name__ == "__main__":
    run()
    for kind in ("fixed", "dynamic"):
        scratch_boot(kind)
