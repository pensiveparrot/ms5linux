"""Rehearse offline recovery on a freshly installed disposable guest."""
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

from build import ESP, LENGTH, OUT, ROOT_SECTORS
from install_smoke import digest, exercise as install
from prepare_target import prepare
from rescue import rescue
from smoke import boot, vbox
from vdi import write_sector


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
    if phase == "rescue-seed":
        for token in tokens:
            conn.sendall(b"write profile " + token + b"\r")
            prompt(b"flushed\r\n")
    else:
        conn.sendall(b"cat profile\r")
        prompt(b"\r\n"+tokens[0]+b"\r\n")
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


def run():
    with TemporaryDirectory(dir=OUT) as directory:
        source = Path(directory)/"source.vdi"
        optical = OUT/"ms5linux-installer-x86_64.iso"
        tokens = [uuid4().hex.encode() for _ in range(2)]
        try:
            boot(source, "rescue-install", prepare(source).encode(), install, optical=optical)
            boot(source, "rescue-seed", tokens, exercise)
        finally:
            vbox("closemedium", "dvd", optical, check=False)
            vbox("closemedium", "disk", source, check=False)
        # Remove the primary GPT header, EFI boot sector and calculator header.
        for lba in (1, ESP, ESP+LENGTH+ROOT_SECTORS):
            write_sector(source, lba, bytes(512))
        before = digest(source)
        for phase, generation, token in (("latest", None, tokens[1]), ("previous", 1, tokens[0])):
            target = Path(directory)/(phase+".vdi")
            result = rescue(source, target, generation)
            if (result["primary_gpt"] or not result["backup_gpt"]
                    or result["selected"] != (generation or 2) or digest(source) != before):
                raise RuntimeError("wrong recovery state")
            try:
                boot(target, "rescue-"+phase, [token], exercise)
            finally:
                vbox("closemedium", "disk", target, check=False)
        (OUT/"rescue-media.log").write_text(f"Unchanged source VDI SHA256 {before}\n", encoding="ascii")
        print("PASS recovered both generations from backup GPT without changing source")


if __name__ == "__main__":
    run()
