"""Turn a picture of the emblem into the two masks that desktop/emblem.rs draws.

The emblem has three colors: crimson, ivory and black. Each point of the result
tells how much crimson and how much ivory it has, from 0 to 255, so the system
can draw the emblem at any size and in its own colors."""
import argparse
from pathlib import Path

from picture import load

SIDE = 256


def masks(png):
    width, height, step, rows = load(png)
    lit = [(x, y) for y in range(0, height, 2) for x in range(0, width, 2) if max(rows[y][x*step:x*step+3]) > 48]
    left, right = min(x for x, _ in lit), max(x for x, _ in lit)
    top, bottom = min(y for _, y in lit), max(y for _, y in lit)
    half = max(right - left, bottom - top)/2*1.02
    middle = (left + right)/2, (top + bottom)/2

    def mean(wanted):
        """The typical color of all points of one kind."""
        found = [rows[y][x*step:x*step+3] for x, y in lit if wanted(*rows[y][x*step:x*step+3])]
        return [sum(color[i] for color in found)/len(found) for i in range(3)]
    crimson = mean(lambda r, g, b: r > 140 and g < 90 and b < 90)
    ivory = mean(lambda r, g, b: g > 180 and b > 150)
    cc, ci, ii = (sum(a*b for a, b in zip(u, v)) for u, v in ((crimson, crimson), (crimson, ivory), (ivory, ivory)))
    planes = bytearray(2*SIDE*SIDE)
    size = 2*half/SIDE
    for row in range(SIDE):
        first, last = int(middle[1] - half + row*size), int(middle[1] - half + (row+1)*size)
        lines = [rows[y] for y in range(max(first, 0), min(max(last, first+1), height))]
        for column in range(SIDE):
            start, end = int(middle[0] - half + column*size), int(middle[0] - half + (column+1)*size)
            spots = range(max(start, 0)*step, min(max(end, start+1), width)*step, step)
            count = len(lines)*len(spots)
            if not count:
                continue
            color = [sum(line[at+i] for line in lines for at in spots)/count for i in range(3)]
            # The mixture of both colors that comes closest to this point.
            cp, ip = (sum(a*b for a, b in zip(u, color)) for u in (crimson, ivory))
            red = (cp*ii - ip*ci)/(cc*ii - ci*ci)
            pale = (ip*cc - cp*ci)/(cc*ii - ci*ci)
            planes[row*SIDE + column] = round(255*min(max(red, 0), 1))
            planes[SIDE*SIDE + row*SIDE + column] = round(255*min(max(pale, 0), 1))
    return bytes(planes)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("source", type=Path)
    parser.add_argument("target", type=Path)
    options = parser.parse_args()
    options.target.write_bytes(masks(options.source.read_bytes()))
    print(f"{options.target}: {2*SIDE*SIDE} bytes")
