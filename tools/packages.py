"""Fetch programs of Alpine Linux for the folder /home/Linux.

ms5linux itself needs none of them, and none of their code is part of it. They
bring programs such as Python and Bash, together with the shared libraries that
these load. Every download is checked: the index carries a signature of Alpine,
the index knows the checksum of each package, and that covers its files."""
import argparse
from base64 import b64decode
from collections import namedtuple
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha1, sha256
from io import BytesIO
from pathlib import Path
import re
import tarfile
import time
from urllib.error import HTTPError, URLError
from urllib.request import ProxyHandler, Request, build_opener, getproxies
import zlib

ROOT = Path(__file__).resolve().parents[1]
KEPT = ROOT/"build/packages"
MIRRORS = ("https://dl-cdn.alpinelinux.org/alpine", "https://mirrors.edge.kernel.org/alpine")
RELEASE, REPOSITORIES = "v3.25", ("main", "community")
# What every other package expects: a shell, the usual commands and some folders.
BASE = ("alpine-baselayout-data", "busybox", "busybox-binsh", "musl")
LINK = b"!<link>"  # boot/handles.rs knows links by this
# The public key that signs packages for x86-64. Its SHA-256 is 207e4696...8df733f.
KEYS = {"alpine-devel@lists.alpinelinux.org-6165ee59.rsa.pub": """
MIICIjANBgkqhkiG9w0BAQEFAAOCAg8AMIICCgKCAgEAutQkua2CAig4VFSJ7v54ALyu/J1WB3oni7qwCZD3veURw7HxpNAj9hR+S5N/pNeZgubQvJWyaPuQDm7PTs1+
tFGiYNfAsiibX6Rv0wci3M+z2XEVAeR9Vzg6v4qoofDyoTbovn2LztaNEjTkB+oKtlvpNhg1zhou0jDVYFniEXvzjckxswHVb8cT0OMTKHALyLPrPOJzVtM9C1ew2Nnc
3848xLiApMu3NBk0JqfcS3Bo5Y2b1FRVBvdt+2gFoKZix1MnZdAEZ8xQzL/a0YS5Hd0wj5+EEKHfOd3A75uPa/WQmA+o0cBFfrzm69QDcSJSwGpzWrD1ScH3AK8nWvoj
v7e9gukK/9yl1b4fQQ00vttwJPSgm9EnfPHLAtgXkRloI27H6/PuLoNvSAMQwuCDhQRlyGLPBETKkHeodfLoULjhDi1K2gKJTMhtbnUcAA7nEphkMhPWkBpgFdrH+5z4
Lxy+3ek0cqcI7K68EtrffU8jtUj9LFTUC8dERaIBs7NgQ/LfDbDfGh9g6qVj1hZlk9aaIPTm/xsi8v3u+0qaq7KzIBc9s59JOoA8TlpOaYdVgSQhHHLBaahOuAigH+VI
isbC9vmqsThF2QdDtQt37keuqoda2E6sL7PUvIyVXDRfwX7uMDjlzTxHTymvq2CkhtBqojBnThmjJQFgZXocHG8CAwEAAQ=="""}
# The fixed part of a signature: which checksum it is about.
KINDS = {"RSA": (sha1, bytes.fromhex("3021300906052b0e03021a05000414")), "RSA256": (sha256, bytes.fromhex("3031300d060960864801650304020105000420"))}

Package = namedtuple("Package", "name version size checksum needs offers rank repository")


# A proxy that is set but not running must not stop a download.
WAYS = [(opener, mirror) for mirror in MIRRORS for opener in ([build_opener(), build_opener(ProxyHandler({}))] if getproxies() else [build_opener()])]


def download(path):
    """One file from the first server that answers. The next file asks it first."""
    problem = None
    for turn in range(3):
        for way in list(WAYS):
            opener, mirror = way
            try:
                with opener.open(Request(f"{mirror}/{path}", headers={"User-Agent": "package-tool"}), timeout=30) as answer:
                    data = answer.read()
                WAYS.sort(key=lambda other: other is not way)
                return data
            except HTTPError as error:
                if error.code == 404:
                    raise ValueError(f"{path} does not exist") from error
                problem = error
            except (URLError, OSError) as error:
                problem = error
        time.sleep(1 + turn)
    raise ValueError(f"cannot fetch {path}: {problem}")


def streams(data):
    """The compressed parts that a package joins: stored bytes and contents."""
    while data:
        part = zlib.decompressobj(31)
        contents = part.decompress(data) + part.flush()
        yield data[:len(data)-len(part.unused_data)], contents
        data = part.unused_data


def members(contents):
    # Only the last part has the end mark of an archive.
    with tarfile.open(fileobj=BytesIO(contents + bytes(1024))) as archive:
        for member in archive:
            yield member, archive.extractfile(member).read() if member.isreg() else b""


def numbers(key):
    """Modulus and exponent from the text form of a public key."""
    data = b64decode(key)

    def item(at):
        length, at = data[at+1], at + 2
        if length & 128:
            count, length = length & 127, 0
            for byte in data[at:at+count]:
                length = length << 8 | byte
            at += count
        return at, at + length
    at = item(item(0)[0])[1]  # skip the name of the method
    first = item(item(at)[0] + 1)[0]
    start, end = item(first)
    return int.from_bytes(data[start:end]), int.from_bytes(data[slice(*item(end))])


def verify(signature, signed):
    """Raise an error unless a known key signed these bytes."""
    member, value = next(members(signature))
    kind, _, name = member.name.removeprefix(".SIGN.").partition(".")
    if not member.name.startswith(".SIGN.") or kind not in KINDS or name not in KEYS:
        raise ValueError(f"unknown signature {member.name}")
    digest, mark = KINDS[kind]
    modulus, exponent = numbers(KEYS[name])
    size = (modulus.bit_length() + 7)//8
    wanted = mark + digest(signed).digest()
    if len(value) != size or pow(int.from_bytes(value), exponent, modulus).to_bytes(size) != b"\0\1".ljust(size-len(wanted)-1, b"\xff") + b"\0" + wanted:
        raise ValueError("the signature is wrong")


def index(release, repository):
    """All packages of a repository by name."""
    place = KEPT/f"{release}-{repository}.index"
    if not place.exists() or time.time() - place.stat().st_mtime > 86_400:
        fresh = download(f"{release}/{repository}/x86_64/APKINDEX.tar.gz")
        place.parent.mkdir(parents=True, exist_ok=True)
        place.write_bytes(fresh)
    (_, signature), (stored, contents) = streams(place.read_bytes())
    verify(signature, stored)
    text = next(data for member, data in members(contents) if member.name == "APKINDEX").decode()
    found = {}
    for block in text.split("\n\n"):
        fields = dict(line.split(":", 1) for line in block.splitlines() if ":" in line)
        if fields:
            found[fields["P"]] = Package(fields["P"], fields["V"], int(fields["S"]), fields["C"], fields.get("D", "").split(),
                                         fields.get("p", "").split(), int(fields.get("k", 0)), repository)
    return found


def plain(name):
    return re.split("[<>=~]", name, maxsplit=1)[0]


def choose(names, packages):
    """The named packages and everything that they need."""
    offers = {}
    for package in packages.values():
        for offer in package.offers:
            offers.setdefault(plain(offer), []).append(package)
    chosen, waiting = {}, [*names]
    while waiting:
        name = plain(waiting.pop(0))
        if name.startswith("!") or name in chosen:
            continue
        some = [packages[name]] if name in packages else sorted(offers.get(name, []), key=lambda p: (p.name not in chosen, -p.rank, p.name))
        if not some:
            raise ValueError(f"nothing offers {name}")
        if some[0].name not in chosen:
            chosen[some[0].name] = some[0]
            waiting += some[0].needs
    return [chosen[name] for name in sorted(chosen)]


def unpack(package, release):
    """Files, folders and links of one package after checking it."""
    place = KEPT/f"{package.name}-{package.version}.apk"
    for fresh in (False, True):
        if fresh or not place.exists():
            place.write_bytes(download(f"{release}/{package.repository}/x86_64/{package.name}-{package.version}.apk"))
        parts = list(streams(place.read_bytes()))
        control, data = parts[-2], parts[-1]
        facts = next(content for member, content in members(control[1]) if member.name == ".PKGINFO").decode()
        kind, digest = (sha256, b64decode(package.checksum[2:])) if package.checksum.startswith("Q2") else (sha1, b64decode(package.checksum[2:]))
        if kind(control[0]).digest() == digest and f"datahash = {sha256(data[0]).hexdigest()}" in facts.splitlines():
            return members(data[1])
    raise ValueError(f"{package.name} does not have its checksum")


def put(tree, path, data):
    *folders, name = path.strip("/").split("/")
    for folder in folders:
        tree = tree.setdefault(folder, {})
        if not isinstance(tree, dict):
            raise ValueError(f"{path} lies in a file")
    if data is None:
        tree.setdefault(name, {})
    else:
        tree[name] = data


def find(tree, path):
    for part in path.strip("/").split("/"):
        tree = tree.get(part, {}) if isinstance(tree, dict) else {}
    return tree


def collect(names, release=RELEASE):
    """The contents of /home/Linux, and the packages that they come from."""
    packages = {}
    for repository in reversed(REPOSITORIES):
        packages |= index(release, repository)
    chosen = choose([*BASE, *names], packages)
    tree = {name: {} for name in ("tmp", "root", "run", "var")}
    with ThreadPoolExecutor(6) as pool:
        unpacked = list(pool.map(lambda package: list(unpack(package, release)), chosen))
    for package in unpacked:
        for member, data in package:
            if member.isdir():
                put(tree, member.name, None)
            elif member.issym():
                put(tree, member.name, LINK + member.linkname.encode())
            elif member.islnk():
                put(tree, member.name, find(tree, member.linkname))
            elif member.isreg():
                put(tree, member.name, data)
    # Alpine makes these links while it installs the package.
    for path in find(tree, "etc/busybox-paths.d/busybox").decode().split():
        if not find(tree, path):
            put(tree, path, LINK + b"/bin/busybox")
    return tree, chosen


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("names", nargs="+", metavar="PACKAGE", help="for example python3 bash")
    parser.add_argument("--release", default=RELEASE)
    options = parser.parse_args()
    files, found = collect(options.names, options.release)

    def size(items):
        return sum(size(item) if isinstance(item, dict) else len(item) for item in items.values())
    for package in found:
        print(f"{package.name} {package.version} ({package.repository})")
    print(f"{len(found)} packages, {size(files) >> 20} MiB in /home/Linux")
