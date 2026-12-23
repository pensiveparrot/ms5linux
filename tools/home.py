"""List, copy out or check the files of a home volume in a powered-off VDI.

An independent implementation of MS5FS003. The build uses its writer for the
first generation, and the tests compare its reader with the kernel's code."""
import argparse
from datetime import datetime, timedelta, timezone
import os
from pathlib import Path
import re
from struct import pack, unpack_from
import sys
from zlib import crc32

BLOCK = 4096
SUPERS = (0, 256)
LEAST, DEPTH, PATH = 1024, 32, 512
NODE = "<BBBBIQQIIQII"  # kind, height, name, flags, note, size, time, root, totals
HOLE = (0, 0)
EPOCH = datetime(1970, 1, 1)


class Damaged(ValueError):
    pass


class Writer:
    """Lay out files and folders in consecutive blocks."""

    def __init__(self, time):
        self.blocks, self.next, self.time = {}, 1, time

    def store(self, data):
        block = self.next
        self.next += 2 if block + 1 in SUPERS else 1
        self.blocks[block] = data.ljust(BLOCK, b"\0")
        return block, crc32(self.blocks[block])

    def tree(self, pieces):
        """Root pointer, height and blocks of a tree over these pieces."""
        level = [self.store(piece) for piece in pieces]
        height, used = 0, len(level)
        while len(level) > 1:
            groups = [level[i:i+512] for i in range(0, len(level), 512)]
            level = [self.store(b"".join(pack("<II", *pointer) for pointer in group)) for group in groups]
            height, used = height + 1, used + len(level)
        return level[0] if level else HOLE, height, used

    def file(self, data):
        root, height, used = self.tree([data[i:i+BLOCK] for i in range(0, len(data), BLOCK)])
        return dict(kind=1, height=height, size=len(data), root=root, total=len(data), count=0, blocks=used)

    def folder(self, items):
        """Items map names to bytes or to further items."""
        leaves, total, count, inside = [], 0, 0, 0
        for name, value in items.items():
            node = self.folder(value) if isinstance(value, dict) else self.file(value)
            total, count, inside = total + node["total"], count + 1 + node["count"], inside + node["blocks"]
            entry = self.entry(node, name.encode())
            if not leaves or len(leaves[-1]) + len(entry) > BLOCK - 8:
                leaves.append(b"")
            leaves[-1] += entry
        packed = []
        for leaf in leaves:
            entries, at = 0, 0
            while at < len(leaf):
                name, note = leaf[at+2], unpack_from("<H", leaf, at+4)[0]
                at, entries = at + (48 + name + note + 7 & ~7), entries + 1
            packed.append(b"DIR3" + pack("<HH", 8 + len(leaf), entries) + leaf)
        root, height, used = self.tree(packed)
        return dict(kind=2, height=height, size=len(leaves)*BLOCK, root=root, total=total, count=count, blocks=used+inside)

    def entry(self, node, name, note=b""):
        head = pack(NODE, node["kind"], node["height"], len(name), 0, len(note), node["size"], self.time,
                    *node["root"], node["total"], node["count"], node["blocks"])
        data = head + name + note
        return data.ljust(len(data) + 7 & ~7, b"\0")

    def image(self, items, identity):
        """Every used block of a new volume, with both superblocks."""
        root = self.entry(self.folder(items), b"")
        for generation, block in enumerate(SUPERS, 1):
            head = b"MS5FS003" + pack("<QII16s", generation, LEAST, 0, identity) + root
            head = head.ljust(BLOCK - 4, b"\0")
            self.blocks[block] = head + pack("<I", crc32(head))
        return self.blocks


def valid_name(name):
    try:
        text = name.decode("utf-8")
    except UnicodeDecodeError:
        return False
    return (1 <= len(name) <= 255 and text not in (".", "..") and "/" not in text and text.strip(" ") == text
            and not any(ord(c) < 32 or 127 <= ord(c) < 160 or c in "\u2028\u2029" for c in text))


class Reader:
    """Follow checksums from the newest superblock whose tree is complete.

    Without a complete one, `items` holds what the newest still leads to and
    `problems` the damaged paths. A damaged root folder raises Damaged."""

    def __init__(self, read, capacity):
        self.fetch, self.capacity = read, capacity
        found = sorted((s for s in map(self.super, SUPERS) if s), key=lambda s: -s["generation"])
        if not found:
            raise Damaged("no home volume")
        self.generations = [s["generation"] for s in found]
        self.problems = None
        for self.top in found:
            try:
                self.items = dict(self.walk())
                self.problems = {}
                return
            except Damaged:
                pass
        self.top, self.problems = found[0], {}
        self.items = dict(self.walk())

    def super(self, block):
        data = self.fetch(block)
        root = self.node(data[40:])
        if (data[:8] != b"MS5FS003" or crc32(data[:-4]) != unpack_from("<I", data, BLOCK-4)[0]
                or any(data[88:-4]) or root is None or root["kind"] != 2):
            return None
        generation, blocks, zero, identity = unpack_from("<QII16s", data, 8)
        if not LEAST <= blocks <= self.capacity or zero:
            return None
        return dict(generation=generation, blocks=blocks, id=identity, root=root)

    @staticmethod
    def node(data):
        kind, height, name, flags, note, size, time, block, crc, total, count, blocks = unpack_from(NODE, data)
        if kind not in (1, 2) or flags or height > 3 or size > 512**height*BLOCK or (kind == 2 and size % BLOCK):
            return None
        if kind == 1 and (total != size or count):
            return None
        return dict(kind=kind, height=height, size=size, time=time, root=(block, crc), total=total,
                    count=count, blocks=blocks, name=data[48:48+name], note=data[48+name:48+name+note],
                    bytes=48 + name + note + 7 & ~7)

    def block(self, pointer):
        number, crc = pointer
        if pointer == HOLE:
            return bytes(BLOCK)
        if number in SUPERS or number >= self.capacity:
            raise Damaged(f"pointer to block {number}")
        data = self.fetch(number)
        if crc32(data) != crc:
            raise Damaged(f"checksum of block {number}")
        return data

    def pointers(self, pointer, height, seen):
        """Leaf pointers of a tree in order, counting every block once."""
        if pointer[0]:
            if pointer[0] in seen:
                raise Damaged(f"block {pointer[0]} has two owners")
            seen.add(pointer[0])
        if height == 0:
            return [pointer]
        rows = self.block(pointer)
        return [leaf for i in range(0, BLOCK, 8) for leaf in self.pointers(unpack_from("<II", rows, i), height-1, seen)]

    def data(self, node, seen=None):
        """Verified contents of an item."""
        leaves = self.pointers(node["root"], node["height"], set() if seen is None else seen)
        return b"".join(map(self.block, leaves[:-(-node["size"]//BLOCK)]))[:node["size"]]

    def walk(self):
        self.used = set()
        yield from self.folder(self.top["root"], "", 0)

    def folder(self, folder, prefix, depth):
        before = len(self.used)
        data = self.data(folder, self.used)
        total, count = 0, 0
        for start in range(0, len(data), BLOCK):
            leaf = data[start:start+BLOCK]
            magic, end, entries = unpack_from("<4sHH", leaf)
            at = 8
            for _ in range(entries):
                node = self.node(leaf[at:]) if at + 48 <= end else None
                if node is None or at + node["bytes"] > end or not valid_name(node["name"]) or depth >= DEPTH:
                    raise Damaged(f"entry in /{prefix}")
                at += node["bytes"]
                path = prefix + node["name"].decode()
                try:
                    if node["kind"] == 2:
                        yield from self.folder(node, path + "/", depth+1)
                    else:
                        self.pointers(node["root"], node["height"], self.used)
                except Damaged as error:
                    if self.problems is None:
                        raise
                    self.problems[path] = str(error)
                yield path, node
                total, count = total + node["total"], count + 1 + node["count"]
            if magic != b"DIR3" or at != end or any(leaf[end:]):
                raise Damaged(f"entry block in /{prefix}")
        if (self.problems is None
                and (total, count, len(self.used) - before) != (folder["total"], folder["count"], folder["blocks"])):
            raise Damaged(f"totals of /{prefix}")

    def check(self):
        """Read every file. Returns damaged paths with the first problem of each."""
        found = dict(self.problems)
        for path, node in self.items.items():
            if node["kind"] == 1 and path not in found:
                try:
                    self.data(node)
                except Damaged as error:
                    found[path] = str(error)
        return found


def partition(stream, image):
    """First and last sector of the home partition from either GPT copy, or None."""
    from build import identity
    ends = image.read(stream, 0), image.read(stream, len(image.slots)-1)
    for header, table in ((ends[0][512:604], ends[0][1024:1024+16384]), (ends[1][-512:-420], ends[1][-33*512:-512])):
        crc, = unpack_from("<I", header, 16)
        if (header[:8] == b"EFI PART" and crc == crc32(header[:16] + bytes(4) + header[20:])
                and unpack_from("<I", header, 88)[0] == crc32(table) and table[384:400] == identity(b"ms5-home")):
            return unpack_from("<QQ", table, 384 + 32)
    return None


def open_volume(stream, image, first, last):
    """Reader over a home volume between two sectors of an open VDI."""
    def read(block):
        index, offset = divmod((first + block*8)*512, 1 << 20)
        return image.read(stream, index)[offset:offset+BLOCK]

    return Reader(read, (last - first + 1)//8)


def open_disk(stream, image):
    """Reader over the home partition of an open VDI, or None without one."""
    span = partition(stream, image)
    return open_volume(stream, image, *span) if span else None


def host_name(part):
    """Close to the guest's name, without characters and names that Windows reserves."""
    part = re.sub(r'[<>:"\\|?*]', "_", part)
    reserved = getattr(os.path, "isreserved", lambda name: False)
    return part + "_" if reserved(part) else part


def copy_out(volume, source, target):
    """Write a file or folder of the volume to a new place on this computer.
    Returns the number of items and the damaged ones that were left out."""
    chosen = {path: node for path, node in volume.items.items()
              if path == source or path.startswith(source + "/") or not source}
    if not chosen:
        raise ValueError(f"no such item: {source}")
    if target.exists():
        raise ValueError(f"already exists: {target}")
    skipped = {path: volume.problems[path] for path in chosen.keys() & volume.problems.keys()}
    for path, node in sorted(chosen.items()):
        parts = [host_name(part) for part in path[len(source):].strip("/").split("/") if part]
        place = target.joinpath(*parts)
        if node["kind"] == 2:
            place.mkdir(parents=True, exist_ok=True)
            continue
        try:
            data = volume.data(node)
        except Damaged as error:
            skipped[path] = str(error)
            continue
        place.parent.mkdir(parents=True, exist_ok=True)
        while place.exists():  # guest names may differ in nothing but case
            place = place.with_name(place.name + "_")
        with place.open("xb") as out:
            out.write(data)
    return len(chosen) - len(skipped), skipped


def when(seconds):
    return (EPOCH + timedelta(seconds=seconds)).strftime("%Y-%m-%d %H:%M")


def seed(folder):
    """Folder contents as nested items in name order."""
    return {p.name: seed(p) if p.is_dir() else p.read_bytes().replace(b"\r\n", b"\n")
            for p in sorted(folder.iterdir()) if p.name != ".gitkeep"}


def stamp(text):
    return int(datetime.fromisoformat(text).replace(tzinfo=timezone.utc).timestamp())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("disk", type=Path, help="powered-off VDI")
    parser.add_argument("action", choices=("list", "get", "check"))
    parser.add_argument("paths", nargs="*", help="get: file or folder in the volume, then a new path on this computer")
    options = parser.parse_args()
    sys.stdout.reconfigure(errors="replace")  # names outside the console's code page
    from vdi import locked, parse
    try:
        with locked(options.disk) as stream:
            volume = open_disk(stream, parse(stream))
            if volume is None:
                raise ValueError("this disk predates home volumes")
            if options.action == "list":
                for path, node in sorted(volume.items.items()):
                    size = "folder" if node["kind"] == 2 else node["size"]
                    print(f"{when(node['time'])}  {size:>10}  /home/{path}")
                damaged = volume.problems
            elif options.action == "check":
                damaged = volume.check()
                print(f"generation {volume.top['generation']}, {len(volume.items)} items, "
                      f"{len(volume.used)} of {volume.capacity} blocks, "
                      + (f"{len(damaged)} damaged" if damaged else "every checksum matches"))
                if len(volume.generations) < 2:
                    print("one of two headers is damaged, the last change may be missing", file=sys.stderr)
                    sys.exit(1)
            else:
                if len(options.paths) != 2:
                    raise ValueError("get needs a file or folder in the volume and a new path on this computer")
                source, target = options.paths
                source = re.sub("^/?(home(/|$))?", "", source).strip("/")
                count, damaged = copy_out(volume, source, Path(target))
                print(f"copied {count} items to {target}")
            for path, problem in sorted(damaged.items()):
                print(f"damaged: /home/{path}: {problem}", file=sys.stderr)
            if damaged:
                sys.exit(1)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
