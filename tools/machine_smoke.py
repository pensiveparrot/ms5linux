"""Exercise saved host profiles on disposable external VirtualBox guests."""
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from uuid import uuid4

import machine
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
    if phase in ("machine-write", "installed-write", "published-write"):
        conn.sendall(b"write profile " + token + b"\r")
        receive(b"ms5> ", b"flushed\r\n")
    conn.sendall(b"cat profile\r")
    receive(b"ms5> ", b"\r\n" + token + b"\r\n")
    conn.sendall(b"halt\r")
    receive(b"MS5 halted\r\n", b"MS5 halted")


def run():
    with TemporaryDirectory(dir=smoke.OUT) as directory:
        root = Path(directory)
        disk = root/"guest.vdi"
        image = vdi.clone(smoke.OUT/"ms5linux-x86_64.vdi", disk)
        token = uuid4().hex.encode()

        def manager(*args):
            command = [sys.executable, machine.__file__, "--root", root, *args]
            return json.loads(subprocess.check_output(command, timeout=20))

        created = manager("create", "Guest", "--disk", disk, "--ram-mib", "1024")
        for phase in ("machine-write", "machine-restart"):
            profile = manager("check", created["id"])["machine"]
            if (profile["disk"]["uuid"] != str(image.disk_id) or profile["boot_order"] != ["disk"]
                    or Path(profile["disk"]["path"]) != disk):
                raise RuntimeError("unexpected profile or media")
            try:
                smoke.boot(disk, phase, token, exercise, ram_mib=profile["ram_mib"], cpus=profile["cpus"])
            finally:
                smoke.vbox("closemedium", "disk", disk, check=False)
        manager("configure", "Guest", "--detach-disk")
        manager("unregister", "Guest")
        if manager("list") or vdi.inspect_disk(disk)["uuid"] != str(image.disk_id):
            raise RuntimeError("unexpected registry or disk after detach")
        print("PASS profile detach and unregister")


if __name__ == "__main__":
    run()
