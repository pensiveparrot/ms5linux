"""Package existing local boot test output for a clean checkout. No upload."""
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile

from build import OUT, ROOT
from desktop_smoke import DISPLAYS
from extend import extend
from folder_smoke import PHASES as FOLDER_PHASES
from install_smoke import PARTS as INSTALL_PARTS, SECTOR_CUTS, STAGES as INSTALL_STAGES, TEARS
from ms5p_outage import outage_report
from power_test import TRIALS, verify_trial
from reproduce import LOCK, portable_map, reproduce
from rescue import system_inventory
from smoke import DISPLAY_PHASES, MODES, ROLLBACK_PHASES, TRANSFER_PHASES


def revision():
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()

    if git("status", "--porcelain"):
        raise ValueError("commit your changes before labeling test evidence")
    return git("rev-parse", "HEAD")


def evidence_files():
    for folder in (OUT, OUT/"power"):
        manifest = folder/"manifest.json"
        for name, digest in json.loads(manifest.read_text())["sha256"].items():
            if sha256((ROOT/name).read_bytes()).hexdigest() != digest:
                raise ValueError(f"changed build input or output: {name}")
        yield manifest

    yield ROOT/"BOOT.md"
    for name in ("data.bin", "receipt.serial"):
        yield ROOT/"protocol/ms5p"/name
    yield LOCK
    yield OUT/"ms5linux-x86_64.vdi"
    yield OUT/"ms5linux-x86_64.iso"
    yield OUT/"ms5linux-installer-x86_64.iso"
    yield OUT/"ms5linux-recovery-x86_64.iso"
    yield OUT/"recovery/gpt.bin"
    yield OUT/"installer/plan.bin"
    yield OUT/"install-media.log"
    for phase in ("install", "install-clean", "install-wrong-id", "install-cancel", "install-occupied", "install-ambiguous",
                  "install-lost", "installed-write", "installed-restart", "published-write", "published-restart"):
        yield OUT/f"{phase}.log"
    for checkpoint in (*SECTOR_CUTS, "resume"):
        yield OUT/f"install-sector-{checkpoint}.log"
    for stage in INSTALL_STAGES:
        yield OUT/f"install-cut-{stage}.log"
    for stage in TEARS:
        yield OUT/f"install-torn-{stage}.log"
    yield OUT/"install-cache.log"
    yield OUT/"install-cache.png"
    for phase in ("install", "write", "restart", "media"):
        yield OUT/f"resume-{phase}.log"
    yield OUT/"resume-install.png"
    yield OUT/"install.png"
    yield OUT/"install-cancel.png"
    yield OUT/"install-clean.png"
    yield OUT/"preset.log"
    yield OUT/"removal.log"
    yield OUT/"staging.log"
    yield OUT/"reuse-restart.log"
    for kind in ("fixed", "dynamic"):
        for phase in ("write", "restart"):
            yield OUT/f"scratch-{kind}-{phase}.log"
    for phase in ("install", "seed", "latest", "previous", "combined", "media"):
        yield OUT/f"rescue-{phase}.log"
    for phase in ("primary", "latest", "previous", "single", "cancel", "ambiguous", "gpt", "invalid", "media"):
        yield OUT/f"recovery-{phase}.log"
    yield OUT/"live-media.log"
    for phase in ("live", "live-control", "import-live", "import-diskless"):
        yield OUT/f"{phase}.log"
        yield OUT/f"{phase}.png"
    for phase in FOLDER_PHASES:
        yield OUT/f"{phase}.log"
    yield OUT/"desktop.json"
    yield OUT/"desktop-fallback.png"
    for phase in DISPLAYS:
        yield OUT/f"{phase}.log"
    for name in json.loads((OUT/"desktop.json").read_bytes())["frames"]:
        yield OUT/f"{name}.png"
    phases = ("control", "write", "restart", "recover", "repaired", "shutdown", "reboot",
              "bad-app", "invalid", "migrated", "extended", "bad-extra", "duplicate-extra",
              "machine-write", "machine-restart", "clone-write", "clone-restart", "clone-media",
              "import-install", "import-write", "import-restart", "import-media")
    yield OUT/"import-install.png"
    for phase in (*phases, "vm-exchange", "vm-removed", "vm-max", "vm-max-reopen", "vm-compact-reopen",
                  "vm-packed", "vm-packed-reopen", *MODES, *DISPLAY_PHASES, *ROLLBACK_PHASES, *TRANSFER_PHASES):
        yield OUT/f"{phase}.log"
    for stage in TRIALS:
        for action in ("cut", "check"):
            yield OUT/f"{action}-{stage}.log"
    for name in ("prompt", "console", "local-prompt", "local", "wrap", "scroll", "clear",
                 "cleared-again"):
        yield OUT/f"{name}.png"
    for mode in MODES:
        for name in ("layout", "composed", "decomposed", "scroll", "clear", "cleared-again",
                     "contrast", "repaint", "restored", "tinted", "tinted-again"):
            yield OUT/f"{mode}-{name}.png"


def verify_sector_cuts(files):
    target = None
    for checkpoint in (*SECTOR_CUTS, "resume"):
        phase = f"install-sector-{checkpoint}"
        log = files[f"build/{phase}.log"]
        match = re.search(rb"Target 64 GiB ID ([0-9a-f]{16})", log)
        if (not match or b"ERASE " + match[1] not in log
                or target is not None and target != match[1]):
            raise ValueError(f"missing or mismatched installer target: {phase}")
        target = match[1]
        cuts = re.findall(rb"CUT installer sector (\d+)\r\n", log)
        expected = [] if checkpoint == "resume" else [str(checkpoint).encode()]
        if cuts != expected or (b"MS5 installation verified" in log) != (checkpoint == "resume"):
            raise ValueError(f"wrong installer checkpoint: {phase}")


DESKTOP_STEPS = (
    b"MS5 desktop: ready\r\n", b"MS5 desktop: saved /home/Documents/list.txt\r\n", b"Eggs & \"tea\"\r\n",
    b"MS5 desktop: created Photos\r\n", b"MS5 desktop: Moved 1 item to Photos.",
    b"MS5 desktop: Undone for 1 item.\r\n", b"MS5 desktop: renamed to essentials.txt\r\n",
    b"MS5 desktop: Moved to trash: 1 item.", b"MS5 desktop: Restored 1 item.",
    b"MS5 desktop: edit /home/Documents/Getting started.txt\r\n", b"MS5 desktop: checked storage\r\n",
    b"MS5 desktop stopped fault=14. Type desktop to restart it.\r\n~ ms5> ",
    b"MS5 desktop closed. Type desktop or press F7 to reopen it.\r\n",
    b"MS5 desktop: saved /home/Documents/thought.txt\r\n", b"Not saved yet\r\n~ ms5> ",
    b"MS5 desktop: shut down\r\nMS5 shutdown discarding RAM files\r\n",
)
DESKTOP_FRAMES = 27


def verify_desktop(files):
    """Matched frames must come from the packaged images and cover each display."""
    report = json.loads(files["build/desktop.json"])
    for name, digest in report["media"].items():
        if sha256(files[f"build/{name}"]).hexdigest() != digest:
            raise ValueError(f"desktop evidence covers another image: {name}")
    if len(report["media"]) != 2 or len(report["frames"]) < DESKTOP_FRAMES:
        raise ValueError("incomplete desktop evidence")
    log = files["build/desktop-main.log"]
    places = [log.find(step) for step in DESKTOP_STEPS]
    if -1 in places or places != sorted(places):
        raise ValueError("missing desktop workflow step")
    restarted = files["build/desktop-start.log"].split(b"MS5 desktop: ready\r\n")[-1]
    if b"Written in a window\r\n" not in restarted or b"every checksum matches\r\n" not in restarted:
        raise ValueError("missing desktop file after a cold boot")


def verify_folders(files):
    """Folders work in memory and on disk, survive a restart and report damage."""
    live, disk, restart, damaged, fallback, repaired, absent = (files[f"build/{phase}.log"] for phase in FOLDER_PHASES)
    for log, saved in ((live, b"saved in RAM only\r\n"), (disk, b"flushed\r\n")):
        for step in (b'mkdir -p Work/2027/"Q1 plans"\r\n' + saved,
                     b"mv Work Work/inside\r\nerror: destination is inside the folder\r\n",
                     b"cat words.txt | sort | uniq -c\r\n1 apple\r\n2 pear\r\n",
                     b"\r\n/home/Work/Plans\r\n" + saved, b"trash empty\r\n" + saved,
                     b"error: pipelines hold up to 4 MiB of text\r\n", b"check\r\nevery checksum matches\r\n"):
            if step not in log:
                raise ValueError(f"missing folder evidence: {step!r}")
    if (b"WARN" in restart or b"error: full\r\n" not in restart
            or b"tree Work\r\n/home/Work\r\n  2027/\r\n    first note.txt\r\n  lab\r\n" not in restart
            or b"damaged items=1 first=/home/" not in damaged or b"cat last.txt\r\nafter\r\n" not in damaged
            or b"WARN home was repaired. The last change may be missing\r\n" not in fallback
            or b"cat last.txt\r\nbefore\r\n" not in fallback
            or b"WARN" in repaired or b"cat last.txt\r\nagain\r\n" not in repaired
            or b"MS5 home=absent\r\n" not in absent or b"cat note\r\nworks\r\n" not in absent):
        raise ValueError("missing folders after a restart, damage or an older layout")


def verify_plan_audit(files):
    for phase in ("live", "live-control"):
        log = files[f"build/{phase}.log"]
        if (b"Invalid VM plan: LaB\r\nHost name conflict: Lab lab LAB\r\n"
                b"Host name conflict: Pair pair\r\nVM audit valid=5 invalid=1 name-conflict groups=2\r\n" not in log
                or b"Invalid VM plan: slot0\r\nVM audit valid=30 invalid=1 name-conflict groups=0\r\n" not in log):
            raise ValueError(f"missing guest VM plan audit: {phase}")
    if b"VM audit valid=1 invalid=0 name-conflict groups=0\r\n" not in files["build/machine-restart.log"]:
        raise ValueError("missing persistent VM plan audit")


def verify_relay_preview(log, phase):
    for limit, count in ((1, 7), (3, 3), (1024, 1)):
        line = (f"run ms5p capture plan {limit}\r\nDATA plan payload=7 fragments={count} "
                f"datagram={7+38*count} serial={7+42*count} bytes\r\n"
                "Offline preview only. Nothing sent.\r\n")
        if line.encode() not in log:
            raise ValueError(f"missing MS5P fragment plan: {phase} {limit}")
    for args, result in (
        (b"1001 1024", b"Relay preview hops=7 ttl=86398s datagram=43 serial=47 bytes\r\n"
                       b"Offline preview only. Nothing sent."),
        (b"86399001 5", b"Relay blocked: lifetime exhausted"),
        (b"0 4", b"Relay blocked: payload exceeds link limit"),
        (b"0 2", b"Relay blocked: no hops left"),
        (b"0 2", b"error: invalid MS5P hex frame"),
    ):
        if b"run ms5p capture relay " + args + b"\r\n" + result + b"\r\n" not in log:
            raise ValueError(f"missing MS5P relay preview: {phase} {args!r}")


def package():
    rev = revision()
    target = OUT/f"ms5linux-experimental-{rev[:7]}.zip"
    files = {p.relative_to(ROOT).as_posix(): p.read_bytes() for p in evidence_files()}
    report = reproduce(local=True)
    for name, link in report["links"].items():
        path = (ROOT/name).with_suffix(".map")
        data = portable_map(path)
        if sha256(data).hexdigest() != link["map_sha256"]:
            raise ValueError(f"link map changed during packaging: {name}")
        files[path.relative_to(ROOT).as_posix()] = data
    for name, expected in report["outputs"].items():
        if name in files and sha256(files[name]).hexdigest() != expected:
            raise ValueError(f"archived output differs from clean rebuild: {name}")
    files["build/reproduction.json"] = (json.dumps(report, sort_keys=True, indent=2) + "\n").encode()
    files["build/ms5p-outage.json"] = (json.dumps(outage_report(), indent=2) + "\n").encode()
    inventory = system_inventory(BytesIO(files["build/ms5linux-x86_64.vdi"]))
    files["build/system-inventory.json"] = (json.dumps(inventory, indent=2) + "\n").encode()
    for name, data in files.items():
        if name.endswith((".log", ".png")):
            folder = OUT/"power" if name.startswith(("build/cut-", "build/check-")) else OUT
            if not data or (ROOT/name).stat().st_mtime_ns < (folder/"manifest.json").stat().st_mtime_ns:
                raise ValueError(f"empty or stale evidence: {name}")

    for trial in TRIALS:
        verify_trial(trial, files[f"build/cut-{trial}.log"], files[f"build/check-{trial}.log"])

    packed = files["build/vm-packed.log"]
    imported = files["build/vm-packed-reopen.log"]
    if not (0 < packed.find(b"error: RAM disk full (64 nonzero sectors)")
            < packed.find(b"Different bytes=24") < packed.find(b"RAM sector updated (volatile)")
            < packed.find(b"Different bytes=0") < packed.find(b"vm media save attached 1 packed compact")
            < packed.find(b"ms5> vm media update attached 1 packed confirm") < packed.find(b"packed MiB=8 nonzero=64 files=14")
            < packed.find(b"Expected zero extension MiB=8\r\nDifferent sectors=0")
            < packed.find(b"Volatile disk MiB=16 frame bytes=32768")
            < packed.rfind(b"Different sectors=0") < packed.find(b"vm media save 6 grown compact")
            < packed.find(b"MS5 halted")
            and 0 < imported.find(b"vm media restore roundtrip")
            < imported.find(b"vm media verify 2 0 8 Small") < imported.find(b"Different bytes=0")
            < imported.find(b"Different sectors=0") < imported.find(b"Changed bytes=32")
            < imported.find(b"Different sectors=1") < imported.find(b"Different bytes=0", imported.find(b"Different sectors=1"))
            < imported.find(b"vm sector 1 read 63 0")
            < imported.find(b"vm verify 1 480 Small") < imported.find(b"Verified bytes=24")
            < imported.find(b"vm media save 3 blank compact")
            < imported.find(b"roundtrip MiB=8 nonzero=64 files=14")
            < imported.find(b"Archives valid=4 invalid=0")
            < imported.find(b"vm media restore grown") < imported.find(b"Volatile disk MiB=16 frame bytes=4096")
            < imported.rfind(b"Different bytes=0") < imported.find(b"vm media verify 4 32767 0 Small")
            < imported.rfind(b"Different bytes=24")
            < imported.find(b"error: RAM disk capacity mismatch")
            < imported.find(b"vm open Small roundtrip") < imported.find(b"Stopped VM handle 2")
            < imported.find(b"vm serial 2 disk 62 502 10") < imported.find(b"Software x86 HLT, virtual COM1: DK")
            < imported.find(b"vm verify 2 8 Small") < imported.find(b"vm sector 2 read 1 0")
            < imported.rfind(b"vm verify 2 8 Small") < imported.rfind(b"Verified bytes=24")
            < imported.find(b"MS5 halted")):
        raise ValueError("missing compact RAM archive round trip")
    maximum = files["build/vm-max.log"]
    restored = files["build/vm-max-reopen.log"]
    if not (0 < maximum.find(b"error: archive exceeds 32 file slots")
            < maximum.find(b"generation=2 slots used=0 free=32")
            < maximum.find(b"Volatile disk MiB=262144 frame bytes=8192")
            < maximum.find(b"generation=3 slots used=32 free=0")
            < maximum.find(b"Different sectors=0") < maximum.find(b"MS5 halted")
            and 0 < restored.find(b"limit MiB=262144 nonzero=11 files=32")
            < restored.find(b"limit.31\r\nTo remove, type vm media remove limit confirm")
            < restored.find(b"vm sector 1 read 11 0") < restored.find(b"Verified bytes=")
            < restored.find(b"MS5 halted")):
        raise ValueError("missing maximum archive and cold restart evidence")

    compacted = files["build/vm-compact-reopen.log"]
    if not (0 < restored.find(b"Archive unchanged: no file slots saved")
            < restored.find(b"Archive file slots=32 free after save=0")
            < restored.find(b"Archive file slots=3 free after save=29")
            < restored.find(b"Compact archive file slots=32 -> 3")
            < restored.find(b"slots used=32 free=0")
            < restored.find(b"error: preview compaction of this archive first")
            < restored.rfind(b"vm media compact full confirm\r\n")
            < restored.rfind(b"flushed\r\n") < restored.find(b"slots used=3 free=29")
            < restored.find(b"MS5 halted")
            and 0 < compacted.find(b"full MiB=262144 nonzero=11 files=3\r\n")
            < compacted.find(b"full MiB=262144 nonzero=11 files=32\r\n")
            < compacted.find(b"vm media restore full previous\r\n")
            < compacted.find(b"Different sectors=0") < compacted.find(b"MS5 halted")):
        raise ValueError("missing full filesystem compaction or previous snapshot evidence")

    exchanged = files["build/vm-exchange.log"]
    if not (0 < exchanged.find(b"vm media restore imported\r\n")
            < exchanged.find(b"Different sectors=0\r\n") < exchanged.find(b"vm media attach 1 2\r\n")
            < exchanged.find(b"vm sector 1 read 16383 0\r\n") < exchanged.find(b"Verified bytes=240\r\n")
            < exchanged.find(b"write exchanged ok\r\nflushed\r\n")
            < exchanged.find(b"Remove archive files=3\r\nimported\r\nimported.01\r\nimported.02\r\n")
            < exchanged.find(b"ms5> vm media remove imported confirm\r\n")
            < exchanged.rfind(b"flushed\r\n") < exchanged.find(b"MS5 halted")):
        raise ValueError("missing VDI exchange evidence")

    removed = files["build/vm-removed.log"]
    if not (0 < removed.find(b"Archive generation=2\r\nbackup MiB=8 nonzero=1 files=3\r\nArchives valid=1 invalid=0")
            < removed.find(b"Archive generation=1\r\n") < removed.find(b"Archives valid=2 invalid=0")
            < removed.find(b"cat imported.02\r\nerror: absent")
            < removed.find(b"vm media restore imported previous\r\n")
            < removed.find(b"Different sectors=0\r\n") < removed.find(b"cat exchanged\r\nok\r\n")
            < removed.find(b"write checked ok\r\nflushed\r\n") < removed.find(b"MS5 halted")):
        raise ValueError("missing archive removal and recovery evidence")

    loaded, reopened = (files[f"build/{phase}.log"] for phase in TRANSFER_PHASES)
    if (loaded.count(b"Verified bytes=240") != 4
            or loaded.count(b"Transferred 512 bytes (RAM only)") != 3
            or b"generation=8 slots used=6" not in loaded
            or b"error: archive filename exists" not in loaded
            or not (0 < loaded.find(b"Changed sectors=1 file slots=1 -> 3\r\n")
                    < loaded.find(b"ms5> vm media update 3 backup confirm\r\n")
                    < loaded.find(b"Archive unchanged\r\n"))
            or not (0 < reopened.find(b"vm media restore backup previous\r\n")
                    < reopened.find(b"Different sectors=1\r\n")
                    < reopened.find(b"vm media attach 1 1\r\n"))
            or b"Detached RAM disks=0/4 volatile" not in reopened
            or not (0 < loaded.find(b"Detached RAM disk 1\r\n") < loaded.find(b"VM handle closed")
                    < loaded.find(b"disk 1 sectors=16384 nonzero=1/64")
                    < loaded.find(b"vm media clone 1\r\n")
                    < loaded.find(b"Volatile disk MiB=8 frame bytes=4096\r\nNonzero sectors: 16383")
                    < loaded.find(b"Different sectors=0\r\n") < loaded.find(b"Detached RAM disk discarded")
                    < loaded.find(b"\r\nRAM disk attached\r\n") < loaded.find(b"vm verify 2 0 original")
                    < loaded.rfind(b"Verified bytes=240"))
            or b"vm sector 1 read 0 4000\r\nOffline profile only. Native VM execution unavailable.\r\n"
               b"error: VM page is read-only" not in loaded
            or b"RAM disk sectors=16384 nonzero=0/64 volatile" not in reopened
            or b"Read-only pages: 1\r\n" not in loaded
            or b"error: VM page is read-only" not in loaded
            or b"Read-only pages: none\r\n" not in reopened
            or b"error: protect VM code pages read-only first" not in reopened
            or b"handle 1 exit=halt offset=7 completed=6\r\nhandle 3 exit=halt offset=7 completed=6" not in reopened
            or b"handle 2 exit=close offset=0 completed=1" not in reopened
            or b"Software serial paused, instructions remaining=253" not in reopened
            or b"Software serial paused, instructions remaining=255" not in reopened
            or b"Software x86 HLT, virtual COM1: OK\r\n" not in reopened
            or not (0 < reopened.find(b"Software x86 HLT, virtual COM1: XY\r\n")
                    < reopened.find(b"Software x86 HLT, virtual COM1: AB\r\n"))
            or b"error: VM bytes differ" not in loaded
            or reopened.count(b"generation=8 slots used=6") != 2
            or not (0 < reopened.find(b"VM handles=0") < reopened.find(b"error: VM bytes differ")
                    < reopened.find(b"vm media restore backup") < reopened.find(b"vm verify 1 0 original")
                    < reopened.find(b"Verified bytes=240") < reopened.find(b"Loaded bytes=240")
                    < reopened.rfind(b"Verified bytes=240"))):
        raise ValueError("missing stopped VM transfer or cold boot evidence")

    first, undo, damaged, mirror, recovered = (files[f"build/{phase}.log"] for phase in ROLLBACK_PHASES)
    if (b"added note\r\ndeleted renamed" not in first
            or first.count(b"rollback confirm\r\nerror: preview with rollback first") != 3
            or b"generation=34 slots used=32 free=0" not in undo
            or b"added renamed\r\ndeleted note" not in undo
            or b"generation=38 slots used=32 free=0" not in undo
            or b"WARN recovered single snapshot" not in damaged
            or b"rollback confirm\r\nerror: no previous snapshot" not in damaged
            or damaged.count(b"repair confirm\r\nerror: preview with repair first") != 2
            or b"snapshot repaired and verified" not in damaged
            or b"WARN recovered single snapshot" not in mirror
            or b"Replace damaged snapshot with generation 37" not in mirror
            or b"both snapshots valid" not in recovered
            or b"generation=39 slots used=32 free=0" not in recovered
            or "cat renamed\r\ncafé € 🚀\r\n".encode() not in recovered
            or b"xargs cat | grep -x keep | wc -l\r\n31\r\n" not in recovered):
        raise ValueError("missing full-volume rollback or recovery evidence")

    saved, restored, invalid, reset = (files[f"build/{phase}.log"] for phase in DISPLAY_PHASES)
    if (b"layout save korean\r\nflushed" not in saved or b"layout settings unchanged" not in saved
            or b"layout: korean" not in restored.split(b"ms5> ", 1)[0]
            or "cat typed\r\n한글\r\n".encode() not in restored
            or b"layout\r\nlayout: us\r\nms5> layout load\r\nlayout: korean" not in restored
            or b"previous layout.cfg\r\nMS5LAYOUT1 korean" not in restored
            or b"error: invalid layout.cfg" not in invalid.split(b"ms5> ", 1)[0]
            or b"error: move layout.cfg before saving" not in invalid
            or b"layout save greek\r\nerror: full" not in invalid
            or b"layout load\r\nerror: absent" not in reset
            or b"cat map\r\nMS5LAYOUT1 greek extra" not in reset):
        raise ValueError("missing keyboard layout persistence or fallback evidence")
    if (b"display save\r\nflushed" not in saved or b"display settings unchanged" not in saved
            or b"text: large, contrast" not in restored.split(b"ms5> ", 1)[0]
            or b"previous display.cfg\r\nMS5DISPLAY1 large contrast" not in restored
            or b"error: invalid display.cfg" not in invalid.split(b"ms5> ", 1)[0]
            or b"error: move display.cfg before saving" not in invalid
            or b"display save\r\nerror: full" not in invalid
            or b"display load\r\nerror: absent" not in reset
            or b"cat keep\r\nMS5DISPLAY1 large bogus" not in reset):
        raise ValueError("missing display preference persistence or fallback evidence")

    for mode in MODES:
        log = files[f"build/{mode}.log"]
        for sample in ("한글", "갑사 꽈", "가x", "Αθη\u0301να", "aςσΣσ", "υ\u0308\u0301"):
            if b"cat keys\r\n" + sample.encode() + b"\r\n" not in log:
                raise ValueError(f"missing Unicode keyboard read-back: {mode}")
        if (b"text: large, contrast\r\n" not in log or b"text: normal, contrast\r\n" not in log
                or files[f"build/{mode}-contrast.png"] != files[f"build/{mode}-repaint.png"]
                or files[f"build/{mode}-contrast.png"] == files[f"build/{mode}-clear.png"]
                or files[f"build/{mode}-clear.png"] != files[f"build/{mode}-restored.png"]):
            raise ValueError(f"display settings mismatch: {mode}")
        if files[f"build/{mode}-composed.png"] != files[f"build/{mode}-decomposed.png"]:
            raise ValueError(f"accent rendering mismatch: {mode}")

    for phase in ("live", "live-control", "import-live", "import-diskless", "extended", "machine-write", "installed-write"):
        log = files[f"build/{phase}.log"]
        for fixture, line in (("data.bin", b"datagram DATA index=255 count=256 bytes=5 hops=8 ttl=86400s"),
                              ("receipt.serial", b"serial RECEIPT index=0 count=1 bytes=2 hops=0 ttl=1s")):
            capture = files[f"protocol/ms5p/{fixture}"].hex().encode()
            if (b"write capture " + capture + b"\r\n" not in log.lower()
                    or b"run ms5p capture\r\nMS5P " + line +
                    b"\r\nOffline inspection only. Identity and delivery unverified.\r\n" not in log):
                raise ValueError(f"missing guest MS5P inspection: {phase} {fixture}")
        verify_relay_preview(log, phase)
        if log.count(b"run ms5p capture\r\nerror: invalid MS5P hex frame\r\n") != 3:
            raise ValueError(f"missing guest MS5P refusals: {phase}")

    digest = sha256(files["build/ms5linux-x86_64.iso"]).hexdigest()
    media = files["build/live-media.log"].splitlines()
    if (len(media) != 2 or media[0] != f"Unchanged ISO SHA256 {digest}".encode()
            or not re.fullmatch(rb"Unchanged control VDI SHA256 [0-9a-f]{64}", media[1])):
        raise ValueError("wrong live image evidence")
    for phase in ("live", "live-control", "import-live", "import-diskless"):
        log = files[f"build/{phase}.log"]
        match = re.search(rb"write session ([0-9a-f]{32})\r\nsaved in RAM only", log)
        if (not match or b"MS5 LIVE root=ram" not in log or b"cat session\r\nerror: absent" not in log
                or b"SETTINGS FILES  6 / 6\r\n\r\n> fox" not in log
                or b"cat bee\r\nitem-bee!\r\n" not in log
                or b"DELETED     1 / 1\r\n  memoir    240 bytes" not in log
                or b"Restore snap.23\r\nMissing files=24" not in log
                or b"error: not enough free slots to recover all files" not in log
                or b"DELETED     24 / 24\r\n  snap.23    " not in log
                or b"Delete archive?\r\n  Replaces the previous snapshot." not in log
                or log.count(b"saved in RAM only\r\nUse deleted before the next save.") != 2
                or b"cat Trial\r\nMS5VM001 2 4096 install 65536\r\n" not in log
                or b"cat Trial\r\nMS5VM001 4 8192 dynamic 131072\r\n" not in log
                or b"cat Trial\r\nMS5VM001 8 16384 fixed 131072\r\n" not in log
                or b"LBA 3    Sector 1/2\r\n  Changed bytes 32    Page 1/4" not in log
                or b"LBA 16383    Sector 2/2" not in log
                or b"LBA 536870911    Sector 1/1" not in log
                or b"LBA 2047    Page 8/8\r\n  Nonzero sectors: 2" not in log
                or b"LBA 16383    Page 8/8" not in log
                or b"LBA 536870911    Page 8/8" not in log
                or b"VM handle 19    READ ONLY" not in log
                or b"1F8 00 00 00 00 00 00 00 00  ........" not in log
                or b"Previous generation " not in log
                or b"Changed sectors vs current: 8" not in log
                or b"Current file absent" not in log
                or b"Current archive invalid" not in log
                or b"SAVED DISKS     2 / 2" not in log
                or b"Archive     spare\r\n  Capacity    8 MiB" not in log
                or b"No matching archive" not in log
                or b"VM REGISTRY     1 / 30" not in log
                or b"slot5 [vCPU RAM-MiB mode disk-MiB]" not in log
                or b"handle 3 slot1 vCPU=1 RAM-MiB=512" not in log
                or b"vm wizard trial\r\nerror: exists" not in log
                or b"Restore as> oldbee\r\nsaved in RAM only" not in log
                or b"Rename to> archive\r\nsaved in RAM only" not in log
                or b"cat archive copy\r\nitem-bee\r\nitem-bee\r\n" not in log
                or b"CURRENT     bee\r\n\r\n9 bytes\r\n\r\nitem-bee!" not in log
                or b"PREVIOUS    bee\r\n\r\n8 bytes\r\n\r\nitem-bee\r\n" not in log
                or b"Search: dog saved\r\n> dog" not in log
                or b"Preview\r\n  ...\xc3\xa9" + b"y" * 66 + b"..." not in log
                or b"edit> shutdown!\r\ncanceled\r\n" not in log
                or b"cat memoir\r\n" + b"x" * 111 + b"\xc3\xa9" + b"y" * 125 + b"ok\r\n" not in log
                or b"[2] calc 6 * 7" + b"\x08 \x08" * 14 + b"2\r\ncalc 6 * 7\r\n42\r\n" not in log
                or not (0 < log.find(b"QUICK MENU") < log.find(b"ms5> vm caps")
                        < log.find(b"ms5> menu\r\n") < log.find(b"ms5> 2\r\ncalc 6 * 7\r\n42\r\n")
                        < log.find(b"ms5> 7\r\ndisplay large") < log.find(b"ms5> 0\r\ndisplay color"))
                or b"MS5 VM handles=private stale=blocked frames=reclaimed" not in log
                or b"error: close a VM handle first" not in log
                or b"Guest pages (4 KiB) fixed=0,131071 extra: 1 2 3\r\n" not in log
                or b"error: range overlaps backed pages" not in log
                or b"error: range contains unbacked pages" not in log
                or b"error: limit 16 extra pages per handle" not in log
                or b"handle 1 Lab vCPU=1 RAM-MiB=512 backed-KiB=72 stopped" not in log
                or log.count(b"error: unknown VM handle") != 8
                or b"error: RAM disk capacity mismatch" not in log
                or not (0 < log.find(b"vm media clone 21 262144")
                        < log.find(b"error: clone cannot shrink RAM disk")
                        < log.find(b"Expected zero extension MiB=262143\r\nDifferent sectors=0")
                        < log.find(b"Expected zero extension MiB=262143\r\nDifferent sectors=1")
                        < log.rfind(b"Different bytes=0")
                        < log.find(b"Volatile disk MiB=1 frame bytes=4096\r\nNonzero sectors: 2047"))
                or log.count(b"error: detached disk table full") != 3
                or not (0 < log.find(b"vm media patch 9 536870911 481 session")
                        < log.find(b"error: preview this sector edit first")
                        < log.find(b"RAM sector updated (volatile)")
                        < log.find(b"Different bytes=0") < log.find(b"Changed bytes=64")
                        < log.find(b"vm media zero 9 536870911 confirm", log.find(b"Changed bytes=64"))
                        < log.rfind(b"Different bytes=32")
                        < log.rfind(b"Volatile disk MiB=262144 frame bytes=0\r\nNonzero sectors: none"))
                or b"error: insufficient free file slots for archive" not in log
                or b"cat snap.23\r\noccupied\r\n" not in log
                or log.count(b"error: invalid or incomplete RAM disk archive") != 6
                or log.count(b"error: preview removal of this archive first") != 4
                or not (0 < log.find(b"Archive file slots=2 free after save=22")
                        < log.find(b"Compact archive file slots=24 -> 2")
                        < log.find(b"error: preview removal of this archive first")
                        < log.find(b"error: preview compaction of this archive first"))
                or b"Invalid archive: snap" not in log or b"Archives valid=1 invalid=1" not in log
                or not (0 < log.find(b"Remove archive files=24\r\nsnap\r\nsnap.01\r\n")
                        < log.find(b"slots used=8 free=24", log.find(b"Remove archive files=24"))
                        < log.find(b"Archives valid=0 invalid=0")
                        < log.find(b"vm media archives previous\r\n")
                        < log.find(b"cat snap.24\r\nuntouched\r\n"))
                or log.count(b"error: preview this disk and archive first") != 6
                or not (0 < log.find(b"Changed sectors=8 file slots=24 -> 1\r\n")
                        < log.find(b"vm media restore snap previous\r\n")
                        < log.find(b"vm media compare 17 20\r\n")
                        < log.find(b"vm open Lab snap previous\r\n")
                        < log.find(b"vm sector 18 write 7 0")
                        < log.find(b"vm verify 19 0 session")
                        < log.find(b"vm media save attached 19 saved compact")
                        < log.find(b"vm media update 18 saved confirm")
                        < log.find(b"ms5> vm media update attached 18 saved confirm")
                        < log.find(b"vm media remove saved confirm")
                        < log.find(b"vm serial 19 disk 16383 502 10 3")
                        < log.find(b"vm resume 19") < log.find(b"Software x86 HLT, virtual COM1: DK")
                        < log.find(b"handle 19 exit=halt offset=9 completed=6")
                        < log.find(b"vm serial 19 disk 0 0 52 9")
                        < log.find(b"Software x86 HLT, virtual COM1: UP")
                        < log.find(b"handle 19 exit=halt offset=51 completed=27")
                        < log.find(b"vm serial 19 disk 1 0 32 6")
                        < log.find(b"vm input 19 Z") < log.find(b"vm resume 19 3")
                        < log.find(b"Software x86 HLT, virtual COM1: Z\r\n")
                        < log.find(b"handle 19 exit=halt offset=31 completed=17")
                        < log.find(b"Changed sectors=8 file slots=1 -> 24\r\n")
                        < log.find(b"cat keepfile\r\nuntouched\r\n"))
                or b"vm media compare 17 18\r\nOffline profile only. Native VM execution unavailable.\r\n"
                   b"Different sectors=0\r\n" not in log
                or log.count(b"Different sectors=2\r\n") != 2
                or not (0 < log.find(b"Nonzero sectors: 16383 3\r\n")
                        < log.find(b"vm media clone 13\r\n") < log.find(b"Nonzero sectors: 3 16383\r\n")
                        < log.find(b"Different sectors=0\r\n", log.find(b"vm media compare 13 15")) < log.find(b"Different sectors=1\r\n")
                        < log.find(b"vm verify 15 0 session") < log.rfind(b"Verified bytes=32"))
                or b"Detached RAM disks=4/4 volatile" not in log
                or b"Detached RAM disk discarded" not in log
                or not (0 < log.find(b"Detached RAM disk 1\r\n") < log.find(b"MS5 shell restart fault=6")
                        < log.find(b"Detached RAM disks=0/4 volatile") < log.find(b"Detached RAM disk 2\r\n")
                        < log.find(b"vm close 8") < log.find(b"\r\nRAM disk attached\r\n")
                        < log.find(b"vm verify 9 992 session") < log.rfind(b"Verified bytes=32"))
                or b"error: RAM disk full (64 nonzero sectors)" not in log
                or b"RAM disk sectors=8192 nonzero=63/64 volatile" not in log
                or b"error: sector outside VM disk" not in log
                or b"RAM disk sectors=536870912 nonzero=1/64 volatile" not in log
                or b"vm verify 8 480 session\r\nOffline profile only. Native VM execution unavailable.\r\n"
                   b"Verified bytes=32" not in log
                or b"Page 1 left-only\r\nPage 2 right-only\r\nDifferent VM pages=2" not in log
                or b"Page 268435455 contents\r\nDifferent VM pages=1" not in log
                or b"Page 0 contents\r\nPage 1 contents permissions\r\nDifferent VM pages=2" not in log
                or log.count(b"Different VM pages=0\r\n") != 2
                or log.count(b"Software x86 HLT, virtual COM1: OK\r\n") != 1
                or b"serial-waiting remaining=255 queued=0" not in log
                or b"error: virtual COM1 input full" not in log
                or b"serial-paused remaining=255 queued=1" not in log
                or b"Software x86 HLT, virtual COM1: A B\r\n" not in log
                or b"Software serial paused, instructions remaining=1\r\n" not in log
                or b"handle 1 exit=shell-reset offset=3 completed=1\r\n" not in log
                or b"handle 1 exit=limit offset=0 completed=256\r\nhandle 1 exit=fetch offset=9 completed=5" not in log
                or b"Software serial diagnostic stopped" not in log
                or b"error: resume or stop the paused diagnostic first" not in log
                or b"error: VM instruction limit" not in log
                or b"error: unsupported virtual port" not in log
                or b"Read-only pages: 0 2 3\r\n" not in log
                or log.count(b"error: VM page is read-only") != 6
                or b"Copied stopped VM handle 8" not in log
                or b"handle 8 slot1 vCPU=1 RAM-MiB=1048576 backed-KiB=72 stopped" not in log
                or b"vm verify 8 1099511627744 session" not in log
                or b"Verified bytes=8" not in log
                or log.count(b"Verified bytes=32") < 3
                or b"vm verify 7 1099511627744 session" not in log
                or b"error: VM range not fully backed" not in log
                or b"error: VM bytes differ" not in log
                or not (0 < log.find(b"VM handles=4") < log.find(b"MS5 shell restart fault=6")
                        < log.find(b"VM handles=0") < log.find(b"handle 6 Lab vCPU=2 RAM-MiB=1024"))
                or b"VMX not exposed\r\nSVM not exposed\r\nNo virtualization extensions visible." not in log
                or b"Firmware enablement unchecked. Offline VM plans available." not in log
                or b"MS5FS002 ram generation=0 slots used=0 free=32" not in log
                or b"layout save dvorak\r\nsaved in RAM only" not in log
                or b"layout load\r\nlayout: dvorak" not in log
                or b"display save\r\nsaved in RAM only" not in log
                or b"display load\r\ntext: normal, color" not in log
                or b"session bytes=32 appendable=208 previous-bytes=absent" not in log
                or b"slots used=32 free=0" not in log
                or b"vm show Lab\r\n" not in log
                or b"previous\r\nerror: no previous snapshot" not in log
                or b"restore draft draft\r\nsaved in RAM only" not in log
                or b"error: repair requires a persistent disk" not in log
                or log.count(b"rollback confirm\r\nsaved in RAM only") != 2
                or b"revert draft confirm\r\nsaved in RAM only" not in log
                or b"previous draft\r\nnew\r\n" not in log
                or b"replace draft /text/new/\r\nsaved in RAM only" not in log
                or b"cat draft | grep \xf0\x9f\x8c\x8d | wc -c\r\n10\r\n" not in log
                or b"cat draft | wc -m\r\n7\r\n" not in log
                or b"cat draft | cut -f 3 -d , >> draft\r\nerror: empty output" not in log
                or b"cat draft | awk -F, '{print NF,$2,$3,$NF}'\r\n4 \xf0\x9f\x8c\x8d  z\r\n" not in log
                or b"cat draft | awk -F, '{print $3}' >> draft\r\nerror: empty output" not in log
                or b"cat draft | awk -F, '{print $2,$2}' | wc -m\r\n4\r\n" not in log
                or b"cat names | xargs cat | uniq -c\r\n32 \xc3\xa9\r\n" not in log
                or b"cat x z y | sort -urn\r\n-.04\r\n-02.50 first\r\n" not in log
                or b"ls | sort | xargs du\r\n3 a\r\n2 b\r\n" not in log
                or b"cat names | xargs cat | wc -c\r\n96\r\n" not in log
                or b"cat names | xargs cat > b\r\nerror: too many files" not in log
                or b"cat a | xargs cat > b\r\nerror: invalid name" not in log
                or b"cat globe | sed s/\xf0\x9f\x8c\x8d/terre/ > globe\r\nsaved in RAM only" not in log
                or b"previous globe\r\n\xf0\x9f\x8c\x8d\r\n" not in log
                or b"cat globe | sed s/r/rr/g\r\nterrrre\r\n" not in log
                or b"cat globe | sed s/terre// >> globe\r\nerror: empty output" not in log
                or b"cat globe\r\n\xf0\x9f\x8c\x8d\r\n" not in log
                or b"cat joined >> joined\r\nsaved in RAM only" not in log
                or b"cat joined\r\nz|a,\xc3\xa9z|a,\xc3\xa9\r\n" not in log
                or b"previous joined\r\nz|a,\xc3\xa9\r\n" not in log
                or b"cat joined\r\na > b\r\n" not in log
                or b"cat b a b | sort\r\nz|a\r\n\xc3\xa9\r\n\xc3\xa9\r\n" not in log
                or b"previous a | head -n 99\r\nz|a\r\n" not in log
                or b"error: too many files\r\n" not in log
                or b"cut draft -c 3\r\n\xf0\x9f\x8c\x8d\r\n" not in log
                or b"cut draft -f 2-4 -d ,\r\n\xf0\x9f\x8c\x8d,,z\r\n" not in log
                or b"cut draft -f 3 -d ,\r\n\r\n" not in log
                or b"previous draft\r\noriginal\r\n" not in log
                or log.count(b"cat draft\r\nab\r\n") != 2
                or b"cat draft\r\na\xc3\xa9c\r\n" not in log
                or b"cat draft\r\naaaaaaa\r\n" not in log
                or b"calc 6 * 7\x08 \x088\r\n48\r\n" not in log
                or b"cat draft\r\ntext\r\n" not in log
                or log.count(b"cat session\r\n" + match[1] + b"\r\n") != 2
                or b"error: invalid VM profile" not in log or b"error: full" not in log
                or b"Host name conflict: Pair\r\nHost name conflict: pair\r\nProjected valid plans=6" not in log
                or b"Preview only. File table full." not in log
                or b"Projected valid plans=30 vCPU=31\r\nMemory MiB guest=15872 video=3840 host=1024\r\n"
                   b"Total RAM MiB=20736\r\nVDI estimate (MiB) virtual=7602184 initial=7602244 maximum=7602244\r\n"
                   b"Preview only. Use vm update to save." not in log
                or b"vm update Lab 2 1024 fixed 8" not in log
                or b"cat Lab\r\nMS5VM001 2 1024 fixed 8\r\n" not in log
                or b"vm budget 1 512 4 slot0\r\nOffline profile only. Native VM execution unavailable.\r\nerror: invalid VM profile" not in log
                or b"Valid plans=2\r\nvCPU required=3 remaining=0\r\nRAM MiB required=1536 remaining=0\r\n"
                   b"Initial VDI MiB required=262156 remaining=0\r\nMaximum VDI MiB required=262156 remaining=0" not in log
                or b"Memory MiB guest=15872 video=3840 host=1024" not in log
                or b"Total RAM MiB required=20736 shortfall=1" not in log
                or b"Total RAM MiB required=2816 remaining=0" not in log
                or b"Valid plans=30\r\nvCPU required=31 shortfall=1\r\nRAM MiB required=15872 remaining=0\r\n"
                   b"Initial VDI MiB required=7602244 shortfall=1\r\nMaximum VDI MiB required=7602244 shortfall=1" not in log
                or b"Valid saved plans=30 (host free space unknown)\r\n"
                   b"VDI estimate (MiB) virtual=7602184 initial=7602244 maximum=7602244" not in log
                or b"MS5 shutdown discarding RAM files" not in log):
            raise ValueError(f"missing live session evidence: {phase}")

    setup = sha256(files["build/ms5linux-installer-x86_64.iso"]).hexdigest()
    media = files["build/install-media.log"].splitlines()
    if (len(media) != 1 + len(INSTALL_PARTS) or media[0] != f"Installer SHA256 {setup}".encode()
            or len(set(media[1:])) != len(INSTALL_PARTS)
            or not all(re.fullmatch(rb"Unchanged control VDI SHA256 [0-9a-f]{64}", line) for line in media[1:])):
        raise ValueError("wrong installer evidence")
    for phase, expected in (("install-cancel", b"MS5 installation cancelled"),
                            ("install-wrong-id", b"MS5 installation cancelled"),
                            ("install-clean", b"MS5 installation verified"),
                            ("install-cache", b"MS5 installation verified"),
                            ("install-occupied", b"STOP conflicting target"),
                            ("install-ambiguous", b"STOP no unique prepared"),
                            ("install-lost", b"TEST installer lost ESP sector"),
                            ("install-lost", b"STOP write or verification failed"),
                            ("install", b"MS5 installation verified")):
        if expected not in files[f"build/{phase}.log"]:
            raise ValueError(f"incomplete installer evidence: {phase}")
    for stage in TEARS:
        log = files[f"build/install-torn-{stage}.log"]
        stop = b"STOP no unique prepared" if stage == "mbr" else b"STOP conflicting target"
        if stop not in log or b"ERASE " in log or b"MS5 installation verified" in log:
            raise ValueError(f"missing refusal of torn sector: {stage}")
    verify_desktop(files)
    verify_folders(files)
    verify_sector_cuts(files)
    cuts = ["install-cache"]
    for stage in INSTALL_STAGES:
        phase = f"install-cut-{stage}"
        if f"CUT installer {stage} flushed".encode() not in files[f"build/{phase}.log"]:
            raise ValueError(f"missing interruption: {phase}")
        cuts.append(phase)
    for phases in (cuts, ("install-lost", "install")):
        disk_id = None
        for phase in phases:
            log = files[f"build/{phase}.log"]
            match = re.search(rb"Target 64 GiB ID ([0-9a-f]{16})", log)
            if (not match or b"ERASE " + match[1] not in log
                    or disk_id is not None and match[1] != disk_id):
                raise ValueError(f"missing or mismatched installer target: {phase}")
            disk_id = match[1]

    resume = re.fullmatch(rb"Source ([0-9a-f]{16}) clone ([0-9a-f]{16})\r?\n"
                          rb"Unchanged source SHA256 [0-9a-f]{64}",
                          files["build/resume-media.log"].strip())
    resumed = files["build/resume-install.log"]
    if (not resume or resume[1] == resume[2]
            or b"ERASE " + resume[1] not in files["build/install-cut-data.log"]
            or b"Target 64 GiB ID " + resume[2] not in resumed
            or b"ERASE " + resume[2] not in resumed
            or b"MS5 installation verified" not in resumed):
        raise ValueError("missing or mismatched resume clone evidence")

    preset = re.fullmatch(rb"Installed target ([0-9a-f]{16}) disk [0-9a-f-]{36}\r?\n"
                          rb"Verified two independent recovery clones at [0-9]+ MiB",
                          files["build/preset.log"].strip())
    if not preset or b"ERASE " + preset[1] not in files["build/rescue-install.log"]:
        raise ValueError("missing or mismatched installer preset")
    versions = re.findall(rb"write profile ([0-9a-f]{32})\r\nflushed", files["build/rescue-seed.log"])
    if (len(versions) != 2 or versions[0] == versions[1]
            or b"MS5 installation verified" not in files["build/rescue-install.log"]
            or not re.fullmatch(rb"Unchanged source VDI SHA256 [0-9a-f]{64}",
                                files["build/rescue-media.log"].strip())):
        raise ValueError("incomplete recovery drill")
    for phase, token in zip(("previous", "latest"), versions):
        log = files[f"build/rescue-{phase}.log"]
        if b"cat profile\r\n" + token + b"\r\n" not in log or b"calc 6 * 7\r\n42\r\n" not in log:
            raise ValueError(f"wrong recovered guest: {phase}")

    combined = files["build/rescue-combined.log"]
    if (b"cat profile\r\n" + versions[1] + b"\r\n" not in combined
            or b"cat earlier\r\n" + versions[0] + b"\r\n" not in combined):
        raise ValueError("missing selective recovery evidence")
    recovery = sha256(files["build/ms5linux-recovery-x86_64.iso"]).hexdigest()
    removal = files["build/removal.log"].splitlines()
    if (len(removal) != 3 or not re.fullmatch(rb"Reopened and removed clone [0-9a-f-]{36}", removal[0])
            or files["build/staging.log"].strip() != b"Recovered staged clone " + removal[0].split()[-1]
            or not re.fullmatch(rb"Unchanged source SHA256 [0-9a-f]{64}", removal[1])
            or removal[2] != f"Unchanged ISO SHA256 {recovery}".encode()):
        raise ValueError("missing disk removal evidence")
    if files["build/recovery-media.log"].strip() != f"Unchanged recovery ISO SHA256 {recovery}".encode():
        raise ValueError("wrong recovery ISO")
    for phase, token in (("primary", versions[1]), ("latest", versions[1]),
                         ("previous", versions[0]), ("single", versions[0])):
        log = files[f"build/recovery-{phase}.log"]
        menu, _, preview = log.partition(b"Esc cancels.\r\n")
        preview = preview.partition(b"Snapshot copied to RAM")[0]
        copies = 1 if phase in ("primary", "single") else 2
        if (menu.count(b"Files 1  Text bytes 32") != copies or b"profile" in menu
                or any(value in menu + preview for value in versions)
                or preview.count(b"profile  bytes 32") != (0 if phase == "primary" else copies)):
            raise ValueError(f"incomplete recovery inventory: {phase}")
        if ((b"Using backup GPT" in log) != (phase != "primary")
                or b"cat profile\r\n" + token + b"\r\n" not in log
                or b"previous profile\r\nerror: no previous snapshot" not in log
                or b"previous profile\r\n" + token + b"\r\n" not in log
                or b"cat saved\r\n" + token + b"\r\n" not in log
                or b"calc 6 * 7\r\n42\r\n" not in log
                or b"cat profile\r\ntemporary\r\n" not in log
                or b"sata=00000000" not in log
                or b"MS5 shutdown discarding RAM files" not in log):
            raise ValueError(f"incomplete recovery session: {phase}")
    cancel = files["build/recovery-cancel.log"]
    if (b"Files 32  Text bytes 7680" not in cancel or b"private!" in cancel
            or cancel.count(b"L for next page.") != 5
            or re.findall(rb"item(\d\d)  bytes 240", cancel) != [f"{i:02}".encode() for i in range(32)]):
        raise ValueError("missing paginated recovery inventory")
    for phase, expected in (("cancel", b"MS5 recovery cancelled"),
                            ("ambiguous", b"STOP attach one installed"),
                            ("gpt", b"STOP no matching GPT"),
                            ("invalid", b"STOP unreadable or conflicting snapshots")):
        log = files[f"build/recovery-{phase}.log"]
        if expected not in log or b"Snapshot copied to RAM" in log:
            raise ValueError(f"missing recovery refusal: {phase}")

    edits = files["build/write.log"]
    if (b"calc 4 * 5\x08\x08 5\r\n20\r\n" not in edits
            or b"calc 4 * 6\r\n24\r\n" not in edits
            or b"calc 7 * 9\x089\r\n63\r\n" not in edits
            or b"write abort bad\r\nerror: unsupported escape sequence" not in edits
            or b"cat abort\r\nerror: absent" not in edits):
        raise ValueError("missing shell editing evidence")
    if (edits.count(b"calc 8 * 9\r\n72\r\n") < 2
            or b"run wc draft\r\n1 words, 5 bytes" not in edits
            or b"cat alpha2\r\nsecond" not in edits
            or b"cat dr\r\nerror: absent" not in edits
            or b"run echo note\r\nnote\r\n" not in files["build/extended.log"]):
        raise ValueError("missing shell completion evidence")
    if (b"calc 3 + 10\r\n13\r\n" not in edits
            or b"calc 7 * 8\x08 \x089\r\n63\r\n" not in edits
            or b"calc 5 * 5\r\n25\r\n" not in edits
            or b"ms5> calc 9 * 9\r\n81\r\n" not in edits):
        raise ValueError("missing keyboard or serial command history evidence")
    restart = files["build/restart.log"]
    if (b"write|append FILE TEXT cat head tail wc FILE ..." not in edits
            or b"changes previous [NAME] restore NAME DEST" not in edits
            or b"draft bytes=7 appendable=233 previous-bytes=5" not in edits
            or b"slots used=32 free=0\r\nText bytes used=726 appendable=6954 new-file capacity=0" not in restart
            or b"726 bytes total\r\n" not in restart
            or b"long bytes=240 appendable=0 previous-bytes=240" not in restart
            or b"note bytes=8 appendable=232 previous-bytes=unavailable" not in files["build/recover.log"]):
        raise ValueError("missing guest storage accounting evidence")
    if (edits.count(b"cat tally\r\n2 second\r\n") != 2
            or b"ls | xargs du | sort -nr | head -n 2 | sort\r\n240 backup\r\n240 long\r\n" not in restart
            or b"cat long backup | uniq -c > note\r\nerror: too long" not in restart):
        raise ValueError("missing numeric ranking and adjacent count evidence")
    if (b"awk '{print NR,$2,$1}'\r\n1 alpha2 6\r\n2 alpha1 5\r\n" not in edits
            or b"cat max total | awk '{sum += $1} END {print sum}' > total\r\nerror: sum overflow" not in edits
            or edits.count(b"cat total\r\n17\r\n") != 2
            or b"ls | xargs du | awk '{sum += $1} END {print sum}'\r\n726\r\n" not in restart
            or b"cat long | awk '{print NF,$NF}'\r\n120 c\r\n" not in restart):
        raise ValueError("missing guest field projection and sum evidence")
    if (b"ls | sort | xargs cat\r\nprefix\r\nfirst\r\nsecond\r\n" not in edits
            or b"cat names | xargs sort\r\nfirst\r\nsecond\r\nsecond\r\n" not in edits
            or b"cat names | xargs cat > joined\r\nerror: absent" not in edits
            or edits.count(b"cat joined\r\nsecond,first,second\r\n") != 2
            or b"ls | xargs cat | wc -c\r\n758\r\n" not in restart
            or b"previous | grep -x note | xargs cat\r\nold text\r\n" not in restart
            or b"ls | grep -x note | xargs cat\r\nnew text\r\n" not in restart):
        raise ValueError("missing filename expansion evidence")
    if (b"cat menu | sed s/caf\xc3\xa9/tea room/\r\ntea room / caf\xc3\xa9\r\n" not in edits
            or b"previous menu | sed s/caf\xc3\xa9/tea/g > index\r\nflushed" not in edits
            or b"cat note long | sed s/a/aa/g > backup\r\nerror: too long" not in edits
            or b"|sed s/a/x/|sed s/x/y/|wc -c\r\n3856\r\n" not in restart
            or b"|sed s/a/x/|sed s/x/y/\r\nerror: pipeline storage full" not in restart
            or b"cat long | sed s/a/x/g | cut -c 1-3\r\nx x\r\n" not in restart):
        raise ValueError("missing pipeline substitution evidence")
    if (b"ls | grep -v alpha2 | cut -c 1-5 | sort -u | wc -l\r\n1\r\n" not in edits
            or b"previous | grep alpha | sort -r | cut -c 6 | paste -s\r\n2 1\r\n" not in edits
            or b"cat tally\r\n2\r\n" not in edits
            or b"cat result | cut -c 99 > result\r\nerror: empty output" not in edits
            or b"ls | wc -l\r\n32\r\n" not in restart
            or b"cat long long long long backup | wc -c\r\n1205\r\n" not in restart):
        raise ValueError("missing guest filter and count evidence")
    if (b"cat alpha2 alpha1 | sort | paste -s -d , > result\r\nflushed" not in edits
            or b"cat alpha1 >> result\r\nflushed" not in edits
            or b"previous result > result\r\nflushed" not in edits
            or b"previous result\r\nfirst,secondfirst\r\n" not in edits
            or b"cat note >> backup\r\nerror: too long" not in edits
            or b"cat note long | tail -n 1 > backup\r\nflushed" not in edits
            or b"wc backup\r\n120 words, 240 bytes" not in restart):
        raise ValueError("missing guest redirection evidence")
    if (b"ls | sort | head -n 3\r\nalpha\r\nalpha1\r\nalpha2\r\nms5> " not in edits
            or b"previous | sort -r\r\nalpha2\r\nalpha1\r\nms5> " not in edits
            or b"cat alpha2 alpha1 alpha2 | sort -ru\r\nsecond\r\nfirst\r\nms5> " not in edits
            or b"cat alpha1 | sort | rm alpha1\r\nusage: ls | sort" not in edits
            or b"ls | sort | tail -n 3\r\nmarker\r\nnote\r\nthree\r\nms5> " not in restart):
        raise ValueError("missing guest pipeline evidence")
    if (b"cut menu -c 4\r\n\xc3\xa9\r\n" not in edits
            or b"cut menu -c 4-2\r\nusage: cut NAME" not in edits
            or b"cut long -c 239-999\r\nc \r\n" not in restart
            or b"cut long -f 40-41\r\na b\r\n" not in restart):
        raise ValueError("missing guest text extraction evidence")
    if (b"find menu\r\nmenu\r\nindex\r\n" not in edits
            or b"preview menu |caf\xc3\xa9|tea room|\r\ntea room / tea room\r\n" not in edits
            or b"previous menu\r\ntea room / tea room\r\n" not in edits
            or b"replace long /a/aa/\r\nerror: too long" not in edits
            or b"replace note /old/new/\r\nflushed" not in edits
            or b"find new text\r\nnote\r\n" not in files["build/restart.log"]):
        raise ValueError("missing guest search and replacement evidence")
    if (b"restore draft draft\r\nerror: exists" not in edits
            or b"cat earlier\r\ncaf\xc3\xa9\r\n" not in edits
            or b"restore draft draft\r\nflushed" not in edits
            or "cat four\r\n한글\r\n".encode() not in edits
            or b"restore four four\r\nflushed" not in edits
            or "cat four\r\ncaf\u00e9 \u20ac \U0001f680\r\n".encode() not in files["build/restart.log"]
            or b"restore note earlier\r\nerror: full" not in files["build/restart.log"]
            or b"previous note\r\nold text\r\n" not in files["build/restart.log"]
            or b"previous note\r\nerror: no previous snapshot" not in files["build/recover.log"]):
        raise ValueError("missing previous snapshot or file restore evidence")
    repaired = files["build/repaired.log"]
    if (b"changes\r\nadded three\r\ndeleted temp\r\n" not in edits
            or b"changes\r\nmodified note\r\n" not in repaired
            or b"restore note earlier\r\nerror: full" not in repaired
            or repaired.count(b"revert note confirm\r\nerror: preview") != 3
            or b"revert note confirm\r\nflushed" not in repaired
            or b"cat note\r\nold text\r\nms5> previous note\r\nrepaired\r\n" not in files["build/shutdown.log"]):
        raise ValueError("missing confirmed full-volume revert evidence")
    marker = re.search(rb"write marker ([0-9a-f]{32})\r\nflushed", edits)
    if not marker:
        raise ValueError("missing write marker")
    for phase in ("restart", "recover", "repaired", "reboot"):
        if b"cat marker\r\n" + marker[1] + b"\r\n" not in files[f"build/{phase}.log"]:
            raise ValueError(f"mismatched marker: {phase}")
    if b"cat marker\r\nerror: absent" not in files["build/control.log"]:
        raise ValueError("missing untouched control")

    profiles = {}
    for prefix in ("machine", "clone", "import", "installed", "published", "resume",
                   "scratch-fixed", "scratch-dynamic"):
        profile = re.search(rb"write profile ([0-9a-f]{32})\r\nflushed", files[f"build/{prefix}-write.log"])
        if not profile or b"cat profile\r\n" + profile[1] + b"\r\n" not in files[f"build/{prefix}-restart.log"]:
            raise ValueError(f"missing or mismatched profile marker: {prefix}")
        profiles[prefix] = profile[1]
    if (b"vm create Demo 1 1024 live 0" not in files["build/clone-write.log"]
            or b"1 1024 live 0 boot=iso UEFI AHCI network=off shares=off\r\n"
               b"VDI estimate (MiB) virtual=0 initial=0 maximum=0" not in files["build/clone-restart.log"]):
        raise ValueError("missing persistent diskless plan")
    inherited = b"cat profile\r\n" + profiles["machine"] + b"\r\n"
    if (b"vm create Copy 1 1024 fixed 128" not in files["build/clone-write.log"]
            or inherited not in files["build/reuse-restart.log"]):
        raise ValueError("missing reused guest disk marker")
    if (profiles["machine"] == profiles["clone"]
            or inherited not in files["build/clone-write.log"].split(b"write profile ", 1)[0]):
        raise ValueError("clone did not inherit an independent profile marker")
    media = files["build/clone-media.log"].splitlines()
    source_hash = sha256(files["build/ms5linux-x86_64.vdi"]).hexdigest()
    if (len(media) != 4 or media[0] != f"Unchanged source SHA256 {source_hash}".encode()
            or not re.fullmatch(rb"Unchanged fixed SHA256 [0-9a-f]{64}", media[1])
            or not re.fullmatch(rb"Fixed bytes [0-9]+", media[2])
            or not re.fullmatch(rb"Dynamic bytes [0-9]+", media[3])
            or not 0 < int(media[3].split()[-1]) < int(media[2].split()[-1])):
        raise ValueError("missing disk conversion evidence")
    imported = files["build/import-media.log"].splitlines()
    install = files["build/import-install.log"]
    edits = files["build/machine-write.log"]
    if (b"vm budget 2 1024 8 Archive Thin\r\n" not in edits
            or b"Total RAM MiB required=3328 remaining=0" not in files["build/clone-restart.log"]
            or b"Maximum VDI MiB required=14 shortfall=6" not in edits
            or b"error: duplicate VM plan" not in edits
            or b"Valid plans=2\r\nvCPU required=3 remaining=0\r\nRAM MiB required=2048 remaining=0\r\n"
               b"Initial VDI MiB required=133 remaining=0\r\nMaximum VDI MiB required=65668 shortfall=65535"
               not in files["build/clone-restart.log"]):
        raise ValueError("missing selected VM group evidence")
    if (b"Valid plans=3\r\nvCPU required=4 shortfall=1\r\nRAM MiB required=2048 remaining=0\r\n"
            b"Initial VDI MiB required=9 remaining=0\r\nMaximum VDI MiB required=65552 shortfall=65543" not in edits
            or b"vm budget 2 1024 5 Thin\r\n" not in edits
            or b"Maximum VDI MiB required=10 shortfall=5" not in edits
            or b"Initial VDI MiB required=3 remaining=65535\r\nMaximum VDI MiB required=65538 remaining=0"
               not in files["build/machine-restart.log"]):
        raise ValueError("missing VM resource budget evidence")
    verify_plan_audit(files)
    if (b"Valid saved plans=3 (host free space unknown)\r\n"
            b"VDI estimate (MiB) virtual=65546 initial=9 maximum=65552" not in edits
            or b"Valid saved plans=1 (host free space unknown)\r\n"
            b"VDI estimate (MiB) virtual=65536 initial=3 maximum=65538" not in files["build/machine-restart.log"]):
        raise ValueError("missing saved VM plan space estimates")
    if (len(imported) != 2 or not re.fullmatch(rb"Installed target [0-9a-f]{16}", imported[0])
            or imported[1] != media[1].replace(b"fixed", b"source")
            or b"ERASE " + imported[0].split()[-1] not in install
            or b"MS5 installation verified" not in install
            or b"Projected valid plans=1 vCPU=2\r\nMemory MiB guest=1024 video=128 host=1024\r\n"
               b"Total RAM MiB=2176\r\nVDI estimate (MiB) virtual=65536 initial=3 maximum=65538\r\n"
               b"Preview only. Use vm create to save." not in edits
            or b"Projected valid plans=3 vCPU=6\r\nMemory MiB guest=3584 video=384 host=1024\r\n"
               b"Total RAM MiB=4992\r\nVDI estimate (MiB) virtual=65544 initial=5 maximum=65548\r\n"
               b"Preview only. Use vm update to save." not in edits
            or b"vm create Lab 1 512 dynamic 4" not in edits
            or b"Preview only. Use vm update to save.\r\nms5> vm space\r\n"
            b"Offline profile only. Native VM execution unavailable.\r\n"
            b"Valid saved plans=1 (host free space unknown)\r\n"
            b"VDI estimate (MiB) virtual=4 initial=2 maximum=6\r\n"
            b"ms5> cat Lab\r\nMS5VM001 1 512 dynamic 4" not in edits
            or b"vm update Lab 2 1024 install 65536" not in edits or b"VM plan unchanged." not in edits
            or b"MS5VM001 2 1024 install 65536" not in files["build/machine-restart.log"]):
        raise ValueError("missing guest VM import evidence")

    with TemporaryDirectory(dir=OUT) as directory:
        extension = Path(directory)/"ms5linux-echo.vdi"
        extend(extension, ["echo"])
        files["build/ms5linux-echo.vdi"] = extension.read_bytes()
    if revision() != rev:
        raise ValueError("checkout changed during packaging")
    files["revision.txt"] = (rev + "\n").encode()
    hashes = {name: sha256(data).hexdigest() for name, data in files.items()}
    buffer = BytesIO()
    with ZipFile(buffer, "w", ZIP_DEFLATED) as archive:
        for name, data in files.items():
            archive.writestr(name, data)
        archive.writestr("sha256.json", json.dumps(hashes, indent=2))
    with ZipFile(buffer) as archive:
        if archive.testzip() is not None:
            raise ValueError("archive verification failed")
    with target.open("xb") as output:
        output.write(buffer.getbuffer())
    return target


if __name__ == "__main__":
    print(package())
