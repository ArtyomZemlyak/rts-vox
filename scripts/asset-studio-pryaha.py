"""Compile the two registered Pryaha loom projections to a connected T4 body."""

import argparse
import runpy
import struct
from collections import deque
from itertools import pairwise
from pathlib import Path

import asset_studio_grid as grid

DIR = Path(__file__).resolve().parents[1] / "data/asset-studio/pryaha"
NX, NY, NZ = 56, 50, 84
STEEL, BLACK, HOT, GREY, CYAN, WHITE, ORANGE, CU, GLASS, LIGHT, ALLOY, SLATE = (
    2,
    4,
    5,
    6,
    7,
    8,
    9,
    10,
    11,
    12,
    13,
    14,
)
PALETTE = [
    "ff00ff",
    "236582",
    "263242",
    "52faff",
    "151c29",
    "ffcf6a",
    "7c8e9b",
    "14ccde",
    "f6ead4",
    "ff7821",
    "ac441d",
    "144160",
    "7efaff",
    "c4d2d3",
    "435971",
]
RGB = [bytes.fromhex(c) for c in PALETTE]
CORE, MOTOR, SENSOR = 1, 2, 4


def idx(x, y, z):
    return x + NX * (y + NY * z)


def assemble():
    body = bytearray(NX * NY * NZ)

    def box(x0, x1, y0, y1, z0, z1, colour, role=0):
        assert 0 <= x0 < x1 <= NX and 0 <= y0 < y1 <= NY and 0 <= z0 < z1 <= NZ
        for z in range(z0, z1):
            for y in range(y0, y1):
                i = idx(x0, y, z)
                body[i : i + x1 - x0] = bytes([colour | (role << 4)]) * (x1 - x0)

    # Three double bogies, split toes and an open web beneath the looms.
    for z in (18, 42, 66):
        for x in (2, 31):
            for y in range(6):
                rim = [2, 1, 0, 0, 1, 2][y]
                box(x + rim, x + 23 - rim, y, y + 1, z - 5, z + 5, BLACK)
            for s in (-5, 4):
                for i in range(4, 21, 5):
                    box(x + i - 1, x + i + 2, 1, 5, z + s, z + s + 1, SLATE)
                    box(x + i, x + i + 1, 2, 4, z + s, z + s + 1, CU if i == 4 else ALLOY)
            for i in range(3, 22, 3):
                box(x + i, x + i + 1, 0, 1, z - 5, z + 5, STEEL)
            box(x + 2, x + 21, 5, 7, z - 4, z + 4, STEEL)
            box(x + 3, x + 20, 7, 9, z - 5, z + 5, 1)
            for i in range(4, 20, 4):
                box(x + i, x + i + 2, 8, 9, z - 5, z + 5, ORANGE)
            box(x + 6, x + 16, 6, 9, z - 3, z + 3, CU, MOTOR)
        box(8, 48, 9, 12, z - 5, z + 5, SLATE)
        box(12, 44, 12, 15, z - 4, z + 4, STEEL)
        for x in (8, 47):
            box(x, x + 1, 10, 11, z - 4, z + 4, LIGHT)
    for x in (14, 36):
        box(x, x + 6, 10, 13, 16, 68, STEEL)
        box(x + 2, x + 4, 12, 14, 16, 68, ORANGE)
    # A walk-through engine room. Two floors, illuminated service aisles.
    box(11, 45, 12, 14, 34, 50, ALLOY)
    box(12, 44, 14, 24, 35, 49, 1)
    box(12, 44, 15, 23, 36, 48, 0)
    for x in (14, 21, 28, 35, 42):
        for z in (35, 48):
            box(x, x + 2, 16, 22, z, z + 1, GLASS)
            box(x, x + 2, 18, 19, z, z + 1, CYAN)
    box(20, 36, 14, 26, 39, 45, CU)
    box(25, 31, 17, 23, 39, 45, HOT, CORE)
    for x in (17, 38):
        box(x, x + 2, 14, 23, 37, 47, SLATE)
        box(x, x + 2, 16, 22, 40, 44, LIGHT)
    for x in (10, 44):
        box(x, x + 2, 13, 22, 38, 46, BLACK)
        box(x, x + 2, 16, 21, 40, 44, CYAN, SENSOR)
    # Cross section of the continuous ribbon. X offsets separate the
    # overpass from the underpass at the central crossing.
    points = [
        (0, 29, 12),
        (7, 34, 11),
        (15, 40, 8),
        (21, 44, 5),
        (26, 45, 2),
        (31, 44, 0),
        (35, 41, -2),
        (38, 36, -4),
        (39, 32, -5),
        (39, 26, -5),
        (37, 21, -4),
        (33, 17, -3),
        (28, 14, -3),
        (22, 14, -4),
        (16, 17, -6),
        (9, 22, -9),
        (0, 29, -12),
    ]
    for sign in (-1, 1):
        for a, b in pairwise(points):
            n = max(abs(i - j) for i, j in zip(a, b)) * 4
            for t in range(n + 1):
                u, y, d = [round(i + (j - i) * t / n) for i, j in zip(a, b)]
                z = 42 + sign * u
                x = 28 + sign * d
                for yy in range(y - 3, y + 4):
                    for zz in range(z - 3, z + 3):
                        r = (2 * (yy - y)) ** 2 + (2 * (zz - z) + 1) ** 2
                        if r > 37:
                            continue
                        for xx in range(x - 8, x + 8):
                            w = abs(xx + 0.5 - x)
                            if r > 26 and w > 6:
                                continue
                            colour = (
                                WHITE if w > 5 else ORANGE if 2 < w < 5 else CU if w > 1 else STEEL
                            )
                            if r < 8 and w < 4:
                                colour = HOT if w < 1 else BLACK
                            body[idx(xx, yy, zz)] = colour

        # Secondary cable ducts, service stands and heat exchange windows.
        def panel(a, b, h, k, c, f, col, sign=sign):
            z0, z1 = sorted((42 + sign * c, 42 + sign * f))
            box(a, b, h, k, z0, z1, col)

        centre = 28 - 5 * sign
        panel(centre - 9, centre + 9, 25, 34, 36, 41, STEEL)
        for x in (centre - 8, centre - 4, centre + 1, centre + 5):
            panel(x, x + 3, 26, 33, 40, 42, CU)
            panel(x + 1, x + 2, 27, 32, 41, 42, LIGHT)
        for x in (centre - 9, centre + 8):
            panel(x, x + 1, 26, 33, 37, 40, GLASS)
            panel(x, x + 1, 27, 32, 38, 39, LIGHT)
        for j in range(5):
            c = 17 + j * 2
            panel(21, 35, 15, 19, c, c + 2, STEEL)
            panel(22, 34, 18, 20, c, c + 1, ORANGE)
            panel(24, 32, 18, 19, c + 1, c + 2, CYAN)
        panel(20, 36, 42, 46, 22, 28, 1)
        for x in range(21, 36, 3):
            panel(x, x + 1, 45, 47, 23, 27, ALLOY)
        panel(25, 31, 44, 47, 26, 29, CU)
        panel(26, 30, 46, 47, 27, 28, CYAN)
    return body


def validate(body):
    # UnitBody::seat_core requires a complete cube, even after later passes.
    expected = {idx(x, y, z) for x in range(25, 31) for y in range(17, 23) for z in range(39, 45)}
    if {i for i, v in enumerate(body) if v >> 4 == CORE} != expected:
        raise ValueError("incomplete core")
    if body[idx(13, 7, 42)] >> 4 != MOTOR:
        raise ValueError("fuel cell outside engine")
    for x in (10, 44):
        if body[idx(x, 18, 42)] >> 4 != SENSOR:
            raise ValueError("missing induction sensor")
    for z in (20, 63):
        if not all(body[idx(x, 18, z)] for x in range(24, 32)):
            raise ValueError("incomplete spool")

    left = {i for i, v in enumerate(body) if v}
    count = len(left)
    queue = deque([left.pop()])
    while queue:
        i = queue.popleft()
        x, y, z = i % NX, i // NX % NY, i // (NX * NY)
        for a, n, d in ((x, NX, 1), (y, NY, NX), (z, NZ, NX * NY)):
            for q in (-1, 1):
                j = i + q * d
                if 0 <= a + q < n and j in left:
                    left.remove(j)
                    queue.append(j)
    if left:
        i = min(left)
        raise ValueError(
            f"{len(left)} detached voxels, first at {i % NX, i // NX % NY, i // (NX * NY)}"
        )
    print(f"{count} connected voxels")


def panels(body):
    for z in range(NZ):
        for y in range(NY):
            for x in range(NX - 1, -1, -1):
                i = idx(x, y, z)
                if body[i]:
                    yield (z + 2, NY - y + 1), i, 0
                    break
        for x in range(NX):
            for y in range(NY - 1, -1, -1):
                i = idx(x, y, z)
                if body[i]:
                    yield (z + 2, x + 55), i, 2
                    break


def guide(body):
    pitch = 14
    image = [[RGB[0]] * 88 for _ in range(113)]
    for (x, y), i, _ in panels(body):
        image[y][x] = RGB[body[i] & 15]
    rows = [b"".join(c * pitch for c in row) for row in image for _ in range(pitch)]
    return grid.png(rows, 88 * pitch, 113 * pitch)


def sample(rgb):
    r, g, b = rgb
    if r > 155 and b > 140 and g < 96:
        return 0
    if g > 120 and b > 125 and b - r > 55:
        return LIGHT if g > 176 else CYAN
    if r > 140 and g > 120 and b > 101 and r - b < 93:
        return WHITE if g > 166 else ALLOY
    if r > 72 and r > g * 1.35:
        return ORANGE if r > 180 else CU
    if b > 60 and b > r * 1.24:
        return 1
    return GREY if g > 110 else SLATE if g > 65 else STEEL if g > 36 else BLACK


def bake(body):
    read = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))["read_rgb"]
    # 2x2 subcells, indexed in the renderer's local face coordinates.
    art = DIR / "art.png"
    width, height = struct.unpack(">II", art.read_bytes()[16:24])
    if abs(width / height - 88 / 113) > 0.012:
        raise ValueError("atlas aspect changed")
    rgb = read(art, 176, 226, native_size=(width, height))
    paint = list(map(sample, rgb))
    guide_mask = set()
    rows = {}
    for (x, y), i, side in panels(body):
        block = [176 * (2 * y + dy) + 2 * x + dx for dy in (0, 1) for dx in (0, 1)]
        guide_mask.update(block)
        if body[i] >> 4:
            continue
        q = [paint[v] or body[i] for v in block]
        if side == 0:
            q = [q[k] for k in (2, 3, 0, 1)]
        else:
            q = [q[k] for k in (0, 2, 1, 3)]
        at = (i % NX, i // NX % NY, i // (NX * NY))
        rows[(0, *at, side)] = bytes(q)
        if side == 0:
            # Back face has its own depth, including at the cross-over.
            _, h, z = at
            j = next(a for a in range(NX) if body[idx(a, h, z)])
            if body[idx(j, h, z)] >> 4 == 0:
                rows[(0, j, h, z, 1)] = bytes(q)
    art_mask = {i for i, c in enumerate(paint) if c}
    overlap = len(guide_mask & art_mask) / len(guide_mask | art_mask)
    if overlap < 0.94:
        raise ValueError(f"check registration: {overlap:.2%}")
    print(f"{overlap:.2%} overlap, {len(rows)} face tiles")
    return b"".join(bytes(k) + v for k, v in sorted(rows.items()))


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    mode = args.add_mutually_exclusive_group()
    mode.add_argument(
        "--guide", action="store_true", help="write the projection template for ImageGen"
    )
    mode.add_argument(
        "--check", action="store_true", help="verify template, body and paint without writing files"
    )
    flags = args.parse_args()
    body = assemble()
    validate(body)
    template = guide(body)
    if flags.guide:
        (DIR / "guide.png").write_bytes(template)
    else:
        if (DIR / "guide.png").read_bytes() != template:
            raise ValueError("guide.png: stale template. Run --guide and review art registration.")
        tiles = bake(body)
        for file, data in [("body.bin", body), ("paint.bin", tiles)]:
            if flags.check:
                if (DIR / file).read_bytes() != data:
                    raise ValueError(f"{file}: stale data")
            else:
                (DIR / file).write_bytes(data)
