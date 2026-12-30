"""Bake the holdfast and audit the Living Veins RON. No game or GPU required."""
import argparse
import json
import re
from collections import Counter
from math import atan2, cos, hypot, isqrt, sin, sqrt
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIELD = ROOT / "data/range-living-veins.ron"
NX, NY, NZ = 58, 54, 52
IRIS, TEAL, IVORY, GLOW, CORE = 0xF1, 0xB1, 0x81, 0x71, 0x52


def holdfast():
    """A fluted skirt with tapering buttresses, a bent stem and three shelves."""
    grid = bytearray(NX * NY * NZ)

    def put(x, y, z, code):
        assert 0 <= x < NX and 0 <= y < NY and 0 <= z < NZ, (x, y, z)
        grid[(z * NY + y) * NX + x] = code

    for y in range(42):
        t = y / 41
        cx, cz = 28 + 4 * sin(5 * t), 25 - 4 * t * t
        r = 6 + 6 * (1 - t) ** 3 + 3 * t ** 5
        for x in range(NX):
            for z in range(NZ):
                a = atan2(z - cz, x - cx)
                d = hypot(x - cx, z - cz)
                flute = cos(7 * a + t * 3)
                foot = max(0, 1 - y / 17) ** 2 * (3 + 7 * max(0, flute))
                if d <= r + flute + foot:
                    put(x, y, z, GLOW if flute > .92 else IVORY if flute > -.3 else TEAL)

    def shelf(cx, cz, level, radius, phase, height):
        for x in range(NX):
            for z in range(NZ):
                a = atan2(z - cz, x - cx)
                scallop = 1 + .075 * cos(5 * a + phase) + .035 * sin(9 * a)
                d = hypot(x - cx, (z - cz) * 1.12) / (radius * scallop)
                if d > 1:
                    continue
                wave = d * (1.4 * sin(3 * a + phase) + 2 * cos(a - phase))
                gill = cos(18 * a + phase + d * 3)
                base = level + wave
                bottom = round(base - height * (.55 * (1 - d) + .12 * max(0, gill)))
                top = round(base + height * (1 - d ** 2) ** .65)
                for y in range(bottom, top + 1):
                    if d > .91:
                        colour = IVORY if d > .96 else GLOW
                    elif y <= bottom + 1:
                        colour = GLOW if gill > .65 else TEAL
                    elif y >= top - 1 and (d < .16 or .47 < d < .55 or gill > .94):
                        colour = GLOW if d < .55 else IVORY
                    else:
                        colour = IRIS
                    put(x, y, z, colour)

    shelf(15, 29, 18, 13, 2, 7)
    shelf(43, 31, 25, 13, 4, 7)
    shelf(25, 21, 40, 21, 1, 12)
    for z in range(21, 28):
        for y in range(6, 13):
            for x in range(28, 35):
                put(x, y, z, CORE)
    return grid


def audit_body(grid):
    assert len(grid) == NX * NY * NZ
    assert grid.count(CORE) == 7 ** 3
    assert all(code == 0 or code == CORE or code & 15 == 1 for code in grid)
    # Validate against the same six face neighbours accepted by the unit volume.
    remaining = bytearray(grid)
    stack = [grid.index(CORE)]
    while stack:
        i = stack.pop()
        if not remaining[i]:
            continue
        remaining[i] = 0
        for stride, size in ((1, NX), (NX, NY), (NX * NY, NZ)):
            p = i // stride % size
            if p and remaining[i - stride]:
                stack.append(i - stride)
            if p + 1 < size and remaining[i + stride]:
                stack.append(i + stride)
    assert not any(remaining), f"detached voxels: {sum(map(bool, remaining))}"
    print(f"Holdfast: {sum(map(bool, grid))} connected voxels, core {grid.count(CORE)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bake", action="store_true", help="replace only the Studio voxel string")
    parser.add_argument("--stock", type=Path, default=ROOT / "data", help="path to stock data/")
    args = parser.parse_args()
    scene = FIELD.read_text(encoding="utf-8")
    grid = holdfast()
    audit_body(grid)
    match = re.search(r'voxels:Some\("([0-9a-f]*)"\)', scene)
    assert match and f"size:({NX},{NY},{NZ}), core_size:7, cell_mm:Some(200)" in scene
    if args.bake:
        scene = scene[:match.start(1)] + grid.hex() + scene[match.end(1):]
        FIELD.write_text(scene, encoding="utf-8", newline="\n")
    else:
        assert grid.hex() == match[1], "Studio body differs; inspect or re-bake"
    audit_field(scene, args.stock)



def audit_field(scene, stock):
    """Focused checks of authored coordinates. Engine placement is authoritative."""
    scene = re.sub(r"//.*", "", scene)
    data = re.sub(r"\s+", "", scene[:scene.index("unit_bodies")])

    def records(pattern):
        return [tuple(map(int, r)) for r in re.findall(pattern, data)]

    def rectangle(x, z, w, h):
        return (x - w, z - h, x + w, z + h)

    def overlaps(a, b):
        return all(a[i] < b[i+2] and b[i] < a[i+2] for i in (0, 1))

    sx, sy, sz, y = records(r"size:\((\d+),(\d+),(\d+)\),ground_level:(\d+)")[0]
    assert all(128 <= n <= 16384 and n % 16 == 0 for n in [sx, sy, sz])
    rx, ry, rz, reach = records(r"root:\((\d+),(\d+),(\d+)\),reach:(\d+)")[0]
    assert ry == y and 4 <= reach <= 1024
    ox, oz, cell, nx, nz = records(r"origin:\((\d+),(\d+)\),cell:(\d+),size:\((\d+),(\d+)\)")[0]
    packed = re.search(r'packed:"([0-9a-f]+)"', data)[1]
    assert len(packed) == 4 * nx * nz
    assert all(0 < int(packed[i:i+3], 16) < sy and packed[i+3] == "0" for i in range(0, len(packed), 4))
    bounds = [(ox, oz, ox + cell * nx, oz + cell * nz)]
    bounds.extend(records(r"min:\((\d+),(\d+)\),max:\((\d+),(\d+)\),density:"))
    boxes = records(r"min:\((\d+),(\d+),(\d+)\),max:\((\d+),(\d+),(\d+)\)")
    ores = records(r"min:\((\d+),(\d+),(\d+)\),max:\((\d+),(\d+),(\d+)\),material:(\d+)")
    hills = [b for b in boxes if b[1] == y]
    assert len(hills) <= 16 and len(ores) + len(hills) == len(boxes)
    assert len(ores) <= 32 and len(bounds) <= 17
    assert all(0 <= b[i] < b[i+3] <= size for b in boxes for i, size in enumerate((sx, sy, sz)))
    bounds.extend((x, z, u, v) for x, _, z, u, _, v in hills)

    def flat(box):
        assert box[0] > 0 and box[1] > 0 and box[2] < sx and box[3] < sz
        assert not any(overlaps(box, b) for b in bounds), box

    flat(rectangle(rx, rz, 1, 1))
    units = re.findall(r"kind:(\w+),allied:(true|false),at:\((\d+),(\d+),(\d+)\)", data)
    yaw = list(map(int, re.search(r"unit_yaws:\[([\d,]+)\]", data)[1].split(",")))
    assert len(yaw) == len(units) == 14 and units[0][:2] == ("Base", "true")
    actors, points = [], {}
    for i, (kind, side, x, py, z) in enumerate(units):
        x, z = int(x), int(z)
        assert y == int(py)
        if i == 0:
            w, h = NX, NZ
        else:
            src = stock / "asset-studio/foundry" / kind / "body.json"
            body = json.loads(src.read_text(encoding="utf-8"))
            w, height, h = body["frames"][0]["size"]
            assert height * body["mm"] <= (sy - y) * 100
            w, h = [(n * body["mm"] + 199) // 200 for n in (w, h)]
        assert yaw[i] in (0, 2)
        box = rectangle(x, z, w, h)
        flat(box)
        assert not any(overlaps(box, b) for b in actors), (i, kind)
        actors.append(box)
        points[kind] = x, z
    gx, gz = points["GrebenStorage"]
    cx, cz = points["Crawler"]
    reserve = rectangle(gx, gz + 400, 176, 80)
    flat(reserve)
    assert not any(overlaps(reserve, b) for b in actors)
    kx, kz = points["KilFactoryT1"]
    lane = (kx - 520, kz - 64, kx - 160, kz + 64)
    flat(lane)
    assert not any(overlaps(lane, b) for b in actors)
    # Coincidence of both reach circles on the east bank, before any ticks.
    materials = (stock / "range-materials.ron").read_text(encoding="utf-8")
    density = {int(m): int(d) for m, d in re.findall(r"id:\s*(\d+), density:\s*(\d+)", materials)}
    rules = (stock / "range-economy.ron").read_text(encoding="utf-8")
    def dig(kind):
        return int(re.search(rf"kind: {kind},.*?dig_reach: (\d+)", rules)[1])
    volume, exposed, mutual, crawler, distances = Counter(), Counter(), Counter(), Counter(), []
    rects = []
    for x, bottom, z, u, top, v, mat in ores:
        box = (x, z, u, v)
        assert mat in (17, 18, 19) and top == y
        flat(box)
        assert not any(overlaps(box, b) for b in actors + rects)
        rects.append(box)
        exposed[mat] += (u - x) * (v - z)
        volume[mat] += (u - x) * (v - z) * (top - bottom)
        def dist2(px, pz):
            return max(x - px, px - u + 1, 0)**2 + max(z - pz, pz - v + 1, 0)**2 + 1
        distances.append((dist2(rx, rz), dist2(cx, cz), dist2(gx, gz)))
        for a in (x, u-1):
            for b in (z, v-1):
                assert (a-rx)**2 + (b-rz)**2 + (y-bottom)**2 <= reach**2
    gr, cr = dig("Commander"), dig("Crawler")
    masses = Counter()
    def nearest(x, z):
        return min(((a-x)**2 + (b-z)**2, a, b)
                   for left, _, low, right, _, high, _ in ores
                   for a in [min(max(x, left), right-1)]
                   for b in [min(max(z, low), high-1)])
    _, tx, tz = nearest(gx, gz)
    d2, x2, z2 = nearest(gx, gz + 400)
    assert d2 < gr*gr < (x2-gx)**2 + (z2-gz)**2
    assert nearest(cx, cz)[1:] == (tx, tz)
    for x, bottom, z, u, top, v, mat in ores:
        for a in range(x, u):
            for b in range(z, v):
                if (a-gx)**2 + (b-gz)**2 + 1 <= gr**2:
                    mutual[mat] += 1
                if (a-cx)**2 + (b-cz)**2 + 1 <= cr**2:
                    crawler[mat] += 1
                for name, i, j, r in (("Greben", gx, gz, gr), ("Crawler", cx, cz, cr),
                                      ("South pad", gx, gz + 400, gr)):
                    d = max(0, r*r - (a-i)**2 - (b-j)**2)
                    masses[name] += min(top-bottom, isqrt(d)) * density[mat]
                for r in (16, 24):
                    if (a-tx)**2 + (b-tz)**2 <= r*r:
                        masses[f"r{r} top layer"] += density[mat]
                        masses[f"r{r} first 20 layers"] += min(top-bottom, 20) * density[mat]
    assert mutual[18] > 0 and crawler[18] > 0
    for name, counts in (("volume", volume), ("surface", exposed), ("Greben surface", mutual),
                         ("Crawler surface", crawler)):
        raw = sum(counts[i] * density[i] for i in counts)
        print(f"{name}: {dict(sorted(counts.items()))} = {raw:,} raw IU")
    print(f"Static radial bounds in raw IU, shaft centered at {(tx, tz)}: {dict(masses)}")
    print("Nearest face (root, crawler, Greben):", [round(sqrt(min(s)), 2) for s in zip(*distances)])
    print(f"{len(units)} occupied areas, {len(hills)} hills, {len(ores)} distinct ore blocks")


if __name__ == "__main__":
    main()
