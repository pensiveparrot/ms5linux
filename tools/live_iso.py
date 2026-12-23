"""First-party ISO 9660 / El Torito writer for the x86-64 UEFI live image."""
from struct import pack, pack_into, unpack_from

SECTOR = 2048
FAT_SECTORS = 16384
CLUSTER = 2048
CATALOG = 22
IMAGE = 24


def fat12(payload):
    """8 MiB, four 512-byte sectors per cluster, two FATs, 512 root entries."""
    clusters = (len(payload)+CLUSTER-1)//CLUSTER
    first = 1 + 2*12 + 32
    # FAT12 ends at 4084 clusters, and twelve sectors of table hold as many.
    if not clusters or clusters+2 > min(4084, (FAT_SECTORS-first)*512//CLUSTER):
        raise ValueError("live EFI payload outside FAT12 capacity")
    volume = bytearray(FAT_SECTORS*512)
    pack_into("<3s8sHBHBHHBHHHII", volume, 0, b"\xeb\x3c\x90", b"MS5LINUX",
              512, CLUSTER//512, 1, 2, 512, FAT_SECTORS, 0xf8, 12, 32, 8, 0, 0)
    pack_into("<BBBI11s8s", volume, 36, 128, 0, 41, 5, b"MS5LIVE    ", b"FAT12   ")
    volume[510:512] = b"\x55\xaa"
    table = bytearray(12*512)
    chain = [0xff8, 0xfff, 0xfff, 0xfff, *range(5, 4+clusters), 0xfff]
    for i, value in enumerate(chain):
        offset = i*3//2
        previous, = unpack_from("<H", table, offset)
        pack_into("<H", table, offset, previous | (value << (4 if i % 2 else 0)))
    for sector in (1, 13):
        volume[sector*512:(sector+12)*512] = table

    def entry(name, cluster, size=0):
        return pack("<11sB14xHI", name.ljust(11), 32 if size else 16, cluster, size)

    def put(offset, data):
        volume[offset:offset+len(data)] = data

    put(25*512, entry(b"EFI", 2))
    put(first*512, entry(b".", 2) + entry(b"..", 0) + entry(b"BOOT", 3))
    put(first*512+CLUSTER, entry(b".", 3) + entry(b"..", 2)
        + entry(b"BOOTX64 EFI", 4, len(payload)))
    put(first*512+2*CLUSTER, payload)
    return volume


def both(n, size=4):
    return n.to_bytes(size, "little") + n.to_bytes(size, "big")


def record(name, sector, size, directory=False):
    length = (33 + len(name) + 1) & ~1
    date = bytes([126, 1, 1, 0, 0, 0, 0])
    return (bytes([length, 0]) + both(sector) + both(size) + date
            + bytes([2 if directory else 0, 0, 0]) + both(1, 2)
            + bytes([len(name)]) + name).ljust(length, b"\0")


def iso(payload, *, installer=False, recovery=False):
    if installer and recovery:
        raise ValueError("recovery and installation require separate media")
    esp = fat12(payload)
    total = IMAGE + len(esp)//SECTOR
    result = bytearray(total*SECTOR)

    def put(sector, data):
        if len(data) > SECTOR:
            raise ValueError("oversized ISO metadata")
        result[sector*SECTOR:sector*SECTOR+len(data)] = data

    root = record(b"\0", 21, SECTOR, True)
    primary = bytearray(SECTOR)
    primary[:7] = b"\x01CD001\x01"
    primary[8:40] = b"MS5LINUX".ljust(32)
    primary[40:72] = (b"MS5INSTALL" if installer else b"MS5LIVE").ljust(32)
    if recovery:
        primary[40:72] = b"MS5RECOVERY".ljust(32)
    primary[80:88] = both(total)
    primary[120:132] = both(1, 2)*2 + both(SECTOR, 2)
    primary[132:140] = both(10)
    pack_into("<I", primary, 140, 19)
    pack_into(">I", primary, 148, 20)
    primary[156:190] = root
    primary[190:813] = b" " * 623
    primary[813:881] = (b"2026010100000000\0"*2 + b"0000000000000000\0"*2)
    primary[881] = 1
    put(16, primary)
    put(17, pack("<7s32s32xI", b"\0CD001\x01", b"EL TORITO SPECIFICATION", CATALOG))
    put(18, b"\xffCD001\x01")
    for sector, endian in ((19, "<"), (20, ">")):
        put(sector, pack(endian+"BBIH2x", 1, 0, 21, 1))
    notice = b"ms5linux experimental live session. Files in RAM are lost on restart.\r\n"
    if installer:
        notice = b"Experimental ms5linux installer for prepared disposable VirtualBox disks only.\r\n"
    if recovery:
        notice = b"MS5 recovery for a single installed 64 GiB VDI. All edits stay in RAM.\r\n"
    put(21, root + record(b"\1", 21, SECTOR, True)
        + record(b"BOOT.CAT;1", CATALOG, SECTOR)
        + record(b"EFI.IMG;1", IMAGE, len(esp))
        + record(b"README.TXT;1", 23, len(notice)))
    catalog = bytearray(SECTOR)
    pack_into("<BB2x24s2xBB", catalog, 0, 1, 0xef, b"ms5linux UEFI", 0x55, 0xaa)
    pack_into("<H", catalog, 28, -sum(unpack_from("<16H", catalog)) & 0xffff)
    pack_into("<BBHBBHI", catalog, 32, 0x88, 0, 0, 0, 0, FAT_SECTORS, IMAGE)
    put(CATALOG, catalog)
    put(23, notice)
    result[IMAGE*SECTOR:] = esp
    return result
