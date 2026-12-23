"""Turn a PNG picture into the JPEG form that desktop/picture.rs draws.

Colors keep their full resolution, because thin red lines on black would blur
otherwise. Dark areas become one calm color, so that nothing flickers behind
the icons and the file stays small."""
import argparse
from heapq import heapify, heappop, heappush
from math import cos, pi, sqrt
from pathlib import Path
from struct import pack, unpack
from zlib import decompress

LIGHT = (16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62,
         18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99)
COLOR = (17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99, *[99]*32)
ZIGZAG = sorted(range(64), key=lambda i: (i//8 + i%8, (i//8 if (i//8 + i%8) % 2 else i%8)))
NIGHT = (11, 10, 13)


def load(data, most=None):
    """Width, height and one row of bytes per line of an 8-bit PNG, or of its
    first lines only."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG picture")
    at, packed = 8, b""
    while at < len(data):
        size, kind = unpack(">I4s", data[at:at+8])
        body = data[at+8:at+8+size]
        if kind == b"IHDR":
            width, height, depth, color, _, _, interlaced = unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            packed += body
        at += size + 12
    step = {2: 3, 6: 4}.get(color)
    if depth != 8 or interlaced or not step:
        raise ValueError("expected plain 8-bit colors")
    raw, stride = decompress(packed), width*step
    rows, above = [], bytearray(stride)
    for y in range(height if most is None else min(height, most)):
        kind, row = raw[y*(stride+1)], bytearray(raw[y*(stride+1)+1:(y+1)*(stride+1)])
        for x in range(stride):
            left, up, corner = (row[x-step] if x >= step else 0), above[x], (above[x-step] if x >= step else 0)
            if kind == 1:
                guess = left
            elif kind == 2:
                guess = up
            elif kind == 3:
                guess = (left + up) >> 1
            elif kind == 4:
                a, b, c = abs(up - corner), abs(left - corner), abs(left + up - 2*corner)
                guess = left if a <= b and a <= c else up if b <= c else corner
            else:
                break
            row[x] = (row[x] + guess) & 255
        rows.append(row)
        above = row
    return width, height, step, rows


def smaller(width, height, step, rows, wide):
    """A copy of this width. Every point is the mean of the area that it covers."""
    high = max(1, round(height*wide/width))
    sums = [[0]*(wide*3) for _ in range(high)]
    counts = [[0]*wide for _ in range(high)]
    columns = [x*wide//width for x in range(width)]
    for y, row in enumerate(rows):
        line, count = sums[y*high//height], counts[y*high//height]
        for x, to in enumerate(columns):
            at = x*step
            line[to*3] += row[at]
            line[to*3+1] += row[at+1]
            line[to*3+2] += row[at+2]
            count[to] += 1
    return wide, high, 3, [bytearray(v//max(n, 1) for v, n in zip(line, (c for c in count for _ in range(3)))) for line, count in zip(sums, counts)]


def planes(width, height, step, rows, light=1.0):
    """Brightness and two color differences, padded to whole blocks."""
    wide, high = -(-width//8)*8, -(-height//8)*8
    out = [[], [], []]
    for y in range(high):
        row = rows[min(y, height-1)]
        lines = [[], [], []]
        for x in range(wide):
            at = min(x, width-1)*step
            r, g, b = row[at]*light, row[at+1]*light, row[at+2]*light
            top = max(r, g, b)
            if top < 34:
                t = max(0.0, (top - 14)/20)
                r, g, b = (n + (v-n)*t for n, v in zip(NIGHT, (r, g, b)))
            lines[0].append(.299*r + .587*g + .114*b - 128)
            lines[1].append(-.168736*r - .331264*g + .5*b)
            lines[2].append(.5*r - .418688*g - .081312*b)
        for plane, line in zip(out, lines):
            plane.append(line)
    return wide, high, out


WAVE = [[cos((2*x+1)*u*pi/16)*(sqrt(.125) if u == 0 else .5) for x in range(8)] for u in range(8)]


def transform(v):
    """Eight values as frequencies."""
    a, b, c, d = v[0]+v[7], v[1]+v[6], v[2]+v[5], v[3]+v[4]
    e, f, g, h = v[0]-v[7], v[1]-v[6], v[2]-v[5], v[3]-v[4]
    p, q, r, s = a+d, b+c, a-d, b-c
    w1, w2, w3, w5, w6, w7 = WAVE[1], WAVE[2], WAVE[3], WAVE[5], WAVE[6], WAVE[7]
    return ((p+q)*WAVE[0][0], e*w1[0]+f*w1[1]+g*w1[2]+h*w1[3], r*w2[0]+s*w2[1], e*w3[0]+f*w3[1]+g*w3[2]+h*w3[3],
            (p-q)*WAVE[4][0], e*w5[0]+f*w5[1]+g*w5[2]+h*w5[3], r*w6[0]+s*w6[1], e*w7[0]+f*w7[1]+g*w7[2]+h*w7[3])


def blocks(plane, wide, high, table):
    """Rounded frequencies of every block in reading order."""
    scale = [1/table[i] for i in ZIGZAG]
    places = [(i % 8, i//8) for i in ZIGZAG]
    for y in range(0, high, 8):
        lines = plane[y:y+8]
        for x in range(0, wide, 8):
            rows = [transform(line[x:x+8]) for line in lines]
            columns = [transform([row[i] for row in rows]) for i in range(8)]
            yield [round(columns[c][r]*s) for (c, r), s in zip(places, scale)]


def symbols(block, before):
    """Pairs of a code and its extra bits: (table, symbol, value, size)."""
    change = block[0] - before
    size = abs(change).bit_length()
    out = [(0, size, change if change >= 0 else change + (1 << size) - 1, size)]
    zeros = 0
    last = max((i for i in range(1, 64) if block[i]), default=0)
    for value in block[1:last+1]:
        if value == 0:
            zeros += 1
            continue
        while zeros > 15:
            out.append((1, 0xf0, 0, 0))
            zeros -= 16
        size = abs(value).bit_length()
        out.append((1, zeros << 4 | size, value if value >= 0 else value + (1 << size) - 1, size))
        zeros = 0
    if last < 63:
        out.append((1, 0, 0, 0))
    return out


def lengths(counts):
    """Best code lengths up to 16 bits. The code of ones only stays unused."""
    heap = [(n, i, [s]) for i, (s, n) in enumerate(sorted(counts.items()))] + [(0, 999, [256])]
    size = dict.fromkeys([*counts, 256], 0)
    heapify(heap)
    while len(heap) > 1:
        a, b = heappop(heap), heappop(heap)
        for s in a[2] + b[2]:
            size[s] += 1
        heappush(heap, (a[0]+b[0], min(a[1], b[1]), a[2]+b[2]))
    amount = [0]*64
    for n in size.values():
        amount[max(n, 1)] += 1
    for i in range(63, 16, -1):
        while amount[i]:
            j = next(j for j in range(i-2, 0, -1) if amount[j])
            amount[i] -= 2
            amount[i-1] += 1
            amount[j+1] += 2
            amount[j] -= 1
    amount[max(i for i in range(17) if amount[i])] -= 1
    order = sorted(counts, key=lambda s: (size[s], s))
    return amount[1:17], order


def codes(amount, order):
    found, code, place = {}, 0, 0
    for size, n in enumerate(amount, 1):
        for symbol in order[place:place+n]:
            found[symbol] = code, size
            code += 1
        place, code = place + n, code << 1
    return found


def encode(png, quality, wide=None, light=1.0):
    width, height, step, rows = load(png)
    if wide:
        width, height, step, rows = smaller(width, height, step, rows, wide)
    wide, high, parts = planes(width, height, step, rows, light)
    factor = 5000/quality if quality < 50 else 200 - 2*quality
    tables = [[min(255, max(1, int((v*factor + 50)/100))) for v in table] for table in (LIGHT, COLOR)]
    streams = [blocks(part, wide, high, tables[i > 0]) for i, part in enumerate(parts)]
    before, stream, counts = [0, 0, 0], [], [{}, {}, {}, {}]
    for three in zip(*streams):
        for i, block in enumerate(three):
            for kind, symbol, value, size in symbols(block, before[i]):
                which = kind + 2*(i > 0)
                counts[which][symbol] = counts[which].get(symbol, 0) + 1
                stream.append((which, symbol, value, size))
            before[i] = block[0]
    plans = [lengths(count) for count in counts]
    books = [codes(*plan) for plan in plans]
    out = bytearray(b"\xff\xd8\xff\xe0\0\x10JFIF\0\1\1\0\0\1\0\1\0\0")
    for i, table in enumerate(tables):
        out += b"\xff\xdb" + pack(">HB", 67, i) + bytes(table[z] for z in ZIGZAG)
    out += b"\xff\xc0" + pack(">HBHHB", 17, 8, height, width, 3) + bytes([1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1])
    for which, (amount, order) in enumerate(plans):
        out += b"\xff\xc4" + pack(">HB", 19 + len(order), (which & 1) << 4 | which >> 1) + bytes(amount) + bytes(order)
    out += b"\xff\xda" + pack(">HB", 12, 3) + bytes([1, 0, 2, 0x11, 3, 0x11, 0, 63, 0])
    held, used = 0, 0
    for which, symbol, value, size in stream:
        code, length = books[which][symbol]
        held, used = (held << length | code) << size | value, used + length + size
        while used >= 8:
            used -= 8
            byte = held >> used
            held &= (1 << used) - 1
            out.append(byte)
            if byte == 255:
                out.append(0)
    if used:
        out.append((held << 8-used | (1 << 8-used) - 1) & 255)
    return bytes(out + b"\xff\xd9")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("source", type=Path)
    parser.add_argument("target", type=Path)
    parser.add_argument("--quality", type=int, default=90)
    parser.add_argument("--width", type=int, help="make a smaller copy of this width")
    parser.add_argument("--light", type=int, default=100, metavar="PERCENT", help="make a bright picture calmer")
    options = parser.parse_args()
    data = encode(options.source.read_bytes(), options.quality, options.width, options.light/100)
    options.target.write_bytes(data)
    print(f"{options.target}: {len(data)} bytes")
