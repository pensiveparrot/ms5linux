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
from extend import extend
from power_test import STAGES
from smoke import MODES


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
    yield OUT/"ms5linux-x86_64.vdi"
    yield OUT/"ms5linux-x86_64.iso"
    yield OUT/"live-media.log"
    for phase in ("live", "live-control"):
        yield OUT/f"{phase}.log"
        yield OUT/f"{phase}.png"
    phases = ("control", "write", "restart", "recover", "repaired", "shutdown", "reboot",
              "bad-app", "invalid", "migrated", "extended", "bad-extra", "duplicate-extra",
              "machine-write", "machine-restart")
    for phase in (*phases, *MODES):
        yield OUT/f"{phase}.log"
    for stage in ("irq-timeout", *STAGES):
        for action in ("cut", "check"):
            yield OUT/f"{action}-{stage}.log"
    for name in ("prompt", "console", "local-prompt", "local", "wrap", "scroll", "clear",
                 "cleared-again"):
        yield OUT/f"{name}.png"
    for mode in MODES:
        for name in ("layout", "composed", "decomposed", "scroll", "clear", "cleared-again"):
            yield OUT/f"{mode}-{name}.png"


def package():
    rev = revision()
    target = OUT/f"ms5linux-experimental-{rev[:7]}.zip"
    files = {p.relative_to(ROOT).as_posix(): p.read_bytes() for p in evidence_files()}
    for name, data in files.items():
        if name.endswith((".log", ".png")):
            folder = OUT/"power" if name.startswith(("build/cut-", "build/check-")) else OUT
            if not data or (ROOT/name).stat().st_mtime_ns < (folder/"manifest.json").stat().st_mtime_ns:
                raise ValueError(f"empty or stale evidence: {name}")

    for mode in MODES:
        if files[f"build/{mode}-composed.png"] != files[f"build/{mode}-decomposed.png"]:
            raise ValueError(f"accent rendering mismatch: {mode}")

    digest = sha256(files["build/ms5linux-x86_64.iso"]).hexdigest()
    media = files["build/live-media.log"].splitlines()
    if (len(media) != 2 or media[0] != f"Unchanged ISO SHA256 {digest}".encode()
            or not re.fullmatch(rb"Unchanged control VDI SHA256 [0-9a-f]{64}", media[1])):
        raise ValueError("wrong live image evidence")
    for phase in ("live", "live-control"):
        log = files[f"build/{phase}.log"]
        match = re.search(rb"write session ([0-9a-f]{32})\r\nsaved in RAM only", log)
        if (not match or b"MS5 LIVE root=ram" not in log or b"cat session\r\nerror: absent" not in log
                or log.count(b"cat session\r\n" + match[1] + b"\r\n") != 2
                or b"MS5 shutdown discarding RAM files" not in log):
            raise ValueError(f"missing live session evidence: {phase}")

    marker = re.search(rb"write marker ([0-9a-f]{32})\r\nflushed", files["build/write.log"])
    if not marker:
        raise ValueError("missing write marker")
    for phase in ("restart", "recover", "repaired", "reboot"):
        if b"cat marker\r\n" + marker[1] + b"\r\n" not in files[f"build/{phase}.log"]:
            raise ValueError(f"mismatched marker: {phase}")
    if b"cat marker\r\nerror: absent" not in files["build/control.log"]:
        raise ValueError("missing untouched control")

    profile = re.search(rb"write profile ([0-9a-f]{32})\r\nflushed", files["build/machine-write.log"])
    if not profile or b"cat profile\r\n" + profile[1] + b"\r\n" not in files["build/machine-restart.log"]:
        raise ValueError("missing or mismatched machine profile marker")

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
