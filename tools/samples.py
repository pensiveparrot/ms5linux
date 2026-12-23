"""Build the sample programs for Linux, macOS and Windows from one source.

The compiler and linker of this project only make Windows files. The two other
formats are written here, so no foreign toolchain or library is involved."""
from pathlib import Path
from struct import pack, unpack_from
import subprocess

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT/"build/samples"
FUNCTIONS = ("ExitProcess", "GetStdHandle", "WriteFile", "ReadFile", "CreateFileA", "CloseHandle", "GetCommandLineA", "VirtualAlloc")
# Linux programs usually live at 4 MiB, those for macOS above 4 GiB.
SYSTEMS = {"linux": 0x400000, "mac": 0x100000000, "windows_program": 0x140000000}
NAMES = {"hello-linux": "linux", "hello-macos": "mac", "hello-windows.exe": "windows_program"}


def parts(exe):
    """Base, first instruction and the loaded parts: address, size, contents, rights."""
    pe = unpack_from("<I", exe, 60)[0]
    entry, base = unpack_from("<I", exe, pe+40)[0], unpack_from("<Q", exe, pe+48)[0]
    found = []
    for i in range(unpack_from("<H", exe, pe+6)[0]):
        at = pe + 24 + unpack_from("<H", exe, pe+20)[0] + 40*i
        size, address, stored, start = unpack_from("<IIII", exe, at+8)
        flags = unpack_from("<I", exe, at+36)[0]
        if exe[at:at+8].rstrip(b"\0") != b".pdata":
            rights = (flags >> 30 & 1) | (flags >> 31) << 1 | (flags >> 29 & 1) << 2
            found.append((base+address, size, exe[start:start+min(size, stored)], rights))
    return base, base+entry, found


def laid_out(head, pieces):
    """A file with its header first and every part on a page of its own."""
    image, places = bytearray(head.ljust(4096, b"\0")), []
    for _, _, data, _ in pieces:
        places.append(len(image))
        image += data.ljust(-(-len(data)//4096)*4096, b"\0")
    return bytes(image), places


def elf(exe):
    base, entry, pieces = parts(exe)
    _, places = laid_out(b"", pieces)
    table = pack("<IIQQQQQQ", 1, 4, 0, base, base, 4096, 4096, 4096)
    for (address, size, data, rights), place in zip(pieces, places):
        # Execute, write and read are bits 0, 1 and 2 here.
        table += pack("<IIQQQQQQ", 1, rights >> 2 | rights & 2 | (rights & 1) << 2, place, address, address, len(data), size, 4096)
    head = pack("<16sHHIQQQIHHHHHH", b"\x7fELF\2\1\1", 2, 62, 1, entry, 64, 0, 0, 64, 56, len(table)//56, 0, 0, 0)
    return laid_out(head + table, pieces)[0]


def macho(exe):
    base, entry, pieces = parts(exe)
    _, places = laid_out(b"", pieces)

    def segment(name, address, size, place, stored, rights):
        return pack("<II16sQQQQIIII", 0x19, 72, name, address, size, place, stored, rights, rights, 0, 0)
    commands = [segment(b"__PAGEZERO", 0, base, 0, 0, 0), segment(b"__HEADER", base, 4096, 0, 4096, 1)]
    for index, ((address, size, data, rights), place) in enumerate(zip(pieces, places)):
        commands.append(segment(b"__PART%d" % index, address, -(-size//4096)*4096, place, len(data), rights))
    registers = [0]*21
    registers[16] = entry
    commands.append(pack("<IIII21Q", 5, 184, 4, 42, *registers))
    table = b"".join(commands)
    return laid_out(pack("<IIIIIIII", 0xfeedfacf, 0x1000007, 3, 2, len(commands), len(table), 1, 0) + table, pieces)[0]


def compile_sample(rustc, linker, system, source="samples/hello.rs", output=None):
    """Returns the finished file for one system."""
    OUT.mkdir(parents=True, exist_ok=True)
    stem = output or f"{Path(source).stem}-{system}"
    subprocess.run([rustc, "--edition=2021", "--emit=obj", "-Cpanic=abort", "-Copt-level=2", "-Cno-redzone=yes",
                    "--check-cfg=cfg(linux,mac,windows_program)", "--cfg", system, source, "-o", OUT/f"{stem}.obj"], cwd=ROOT, check=True)
    extra = []
    if system == "windows_program":
        definition, library = OUT/"kernel32.def", OUT/"kernel32.lib"
        definition.write_text("LIBRARY KERNEL32.dll\nEXPORTS\n" + "\n".join(FUNCTIONS) + "\n", encoding="ascii")
        subprocess.run([linker, "-flavor", "link", "/lib", f"/def:{definition}", "/machine:x64", f"/out:{library}"], cwd=ROOT, check=True)
        extra = [library]
    subprocess.run([linker, "-flavor", "link", "/entry:start", "/fixed", f"/base:{SYSTEMS[system]:#x}", "/subsystem:console",
                    "/nodefaultlib", "/timestamp:0", f"/out:{OUT/(stem + '.exe')}", OUT/f"{stem}.obj", *extra], cwd=ROOT, check=True)
    exe = (OUT/f"{stem}.exe").read_bytes()
    return {"linux": elf, "mac": macho}.get(system, bytes)(exe)


def compile_samples(rustc, linker):
    for name, system in NAMES.items():
        (OUT/name).parent.mkdir(parents=True, exist_ok=True)
        (OUT/name).write_bytes(compile_sample(rustc, linker, system))


def programs():
    """The finished samples as a folder. The build has to run first."""
    return {name: (OUT/name).read_bytes() for name in NAMES}
