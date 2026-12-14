"""Build the connected Kupel T4 volume and bake exterior paint from three registered projections."""

import argparse
import runpy
import struct
from collections import deque
from pathlib import Path

import asset_studio_grid as grid

DIR = Path(__file__).resolve().parents[1] / "data/asset-studio/kupel"
NX, NY, NZ = 76, 58, 68
PLATE, STEEL, OPTIC, BLACK, HOT, GREY, CYAN, WHITE, ORANGE, CU, GLASS, LIGHT, ALLOY, SLATE = (
    1,
    2,
    3,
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
ATLAS_W, ATLAS_H = NZ + 4, NY + NX + 7  # 72 x 141

KUPEL_BELLS = (
    ((23, 42, 23), (28, 48, 28)),
    ((23, 42, 40), (28, 48, 45)),
    ((48, 42, 23), (53, 48, 28)),
    ((48, 42, 40), (53, 48, 45)),
)


def idx(x, y, z):
    return x + NX * (y + NY * z)


def in_oct(x, z, x0, x1, z0, z1, cut):
    if x < x0 or x >= x1 or z < z0 or z >= z1:
        return False
    cx = min(x - x0, x1 - 1 - x)
    cz = min(z - z0, z1 - 1 - z)
    return cx + cz >= cut


def assemble():
    body = bytearray(NX * NY * NZ)

    def set_cell(x, y, z, colour, role=0):
        body[idx(x, y, z)] = (colour & 15) | (role << 4)

    def clear_cell(x, y, z):
        body[idx(x, y, z)] = 0

    def box(x0, x1, y0, y1, z0, z1, colour, role=0):
        assert 0 <= x0 < x1 <= NX and 0 <= y0 < y1 <= NY and 0 <= z0 < z1 <= NZ
        val = bytes([(colour & 15) | (role << 4)]) * (x1 - x0)
        for z in range(z0, z1):
            for y in range(y0, y1):
                i = idx(x0, y, z)
                body[i : i + x1 - x0] = val

    def clear_box(x0, x1, y0, y1, z0, z1):
        zero = bytes(x1 - x0)
        for z in range(z0, z1):
            for y in range(y0, y1):
                i = idx(x0, y, z)
                body[i : i + x1 - x0] = zero

    def mark(x0, x1, y0, y1, z0, z1, colour):
        for z in range(z0, z1):
            for y in range(y0, y1):
                for x in range(x0, x1):
                    i = idx(x, y, z)
                    if body[i]:
                        body[i] = (body[i] & 0xF0) | (colour & 15)

    # 1. Four splayed corner tracked pontoon outriggers (y = 0..12).
    for xi, (x0, x1) in enumerate(((5, 27), (49, 71))):
        for zi, (z0, z1) in enumerate(((3, 20), (48, 65))):
            box(x0 + 2, x1 - 2, 0, 2, z0 + 1, z1 - 1, BLACK)
            box(x0 + 1, x1 - 1, 1, 4, z0 + 1, z1 - 1, BLACK)
            box(x0, x1, 3, 7, z0 + 1, z1 - 1, BLACK)
            box(x0 + 1, x1 - 1, 7, 9, z0 + 1, z1 - 1, BLACK)
            box(x0 + 2, x1 - 2, 2, 8, z0 + 2, z1 - 2, SLATE)
            for z in (z0 + 1, z1 - 2):
                clear_box(x0 + 3, x1 - 3, 2, 7, z, z + 1)
            for wx in (x0 + 3, x0 + 8, x0 + 12, x0 + 17):
                box(wx, wx + 3, 1, 7, z0, z1, ALLOY)
                mark(wx + 1, wx + 2, 3, 5, z0, z1, GREY)
            for x in range(x0 + 3, x1 - 3, 2):
                mark(x, x + 1, 0, 1, z0 + 1, z1 - 1, SLATE)
                mark(x, x + 1, 8, 9, z0 + 1, z1 - 1, SLATE)
            box(x0 + 1, x1 - 1, 8, 11, z0 + 1, z1 - 1, WHITE)
            box(x0 + 3, x1 - 3, 11, 12, z0 + 2, z1 - 2, ORANGE)
            oz0, oz1 = (z0 + 1, z0 + 2) if zi == 0 else (z1 - 2, z1 - 1)
            mark(x0 + 3, x1 - 3, 9, 11, oz0, oz1, PLATE)
            mark(x0 + 7, x0 + 15, 10, 11, oz0, oz1, CU)

            ex0, ex1 = (12, 22) if xi == 0 else (54, 64)
            ez0, ez1 = (11, 18) if zi == 0 else (50, 57)
            box(ex0, ex1, 5, 10, ez0, ez1, CU, MOTOR)

    # 2. Four vaulted arch piers & cruciform under-hull clearance arches (y = 10..15).
    for xi, (px0, px1) in enumerate(((11, 26), (50, 65))):
        for zi, (pz0, pz1) in enumerate(((9, 22), (46, 59))):
            for y in range(10, 15):
                f = SLATE if y < 13 else ALLOY
                for z in range(pz0, pz1):
                    for x in range(px0, px1):
                        ox = (x - px0) if xi == 0 else (px1 - 1 - x)
                        oz = (z - pz0) if zi == 0 else (pz1 - 1 - z)
                        if ox + oz >= 3:
                            set_cell(x, y, z, f)
    for xs in ((26, 29), (47, 50)):
        for zs in ((12, 22), (46, 56)):
            box(xs[0], xs[1], 11, 13, zs[0], zs[1], ALLOY)
    for xs in ((14, 26), (50, 62)):
        for zs in ((22, 25), (43, 46)):
            box(xs[0], xs[1], 11, 13, zs[0], zs[1], ALLOY)

    # 3. Octagonal lower hull & vaulted subterranean smelting hall (y = 12..25).
    for y in range(12, 15):
        base_f = SLATE if y == 12 else ORANGE
        for z in range(10, 58):
            for x in range(10, 66):
                if in_oct(x, z, 10, 66, 10, 58, 10):
                    f = CU if (y == 12 and (36 <= x < 40 or 32 <= z < 36)) else base_f
                    set_cell(x, y, z, f)
    for y in range(15, 25):
        base_f = SLATE if y < 17 else (WHITE if y < 23 else ALLOY)
        for z in range(9, 59):
            for x in range(9, 67):
                if in_oct(x, z, 9, 67, 9, 59, 10):
                    set_cell(x, y, z, base_f)
    for zs in ((9, 11), (57, 59)):
        mark(22, 33, 18, 22, zs[0], zs[1], PLATE)
        mark(43, 54, 18, 22, zs[0], zs[1], PLATE)
        mark(35, 41, 17, 22, zs[0], zs[1], CU)
        for x in (36, 39):
            mark(x, x + 1, 18, 21, zs[0], zs[1], CYAN)
    for xs in ((9, 11), (65, 67)):
        mark(xs[0], xs[1], 18, 22, 25, 43, PLATE)
        mark(xs[0], xs[1], 19, 21, 32, 36, CU)

    # Hollow subterranean smelting chamber (y = 15..23).
    for y in range(15, 23):
        for z in range(14, 54):
            for x in range(14, 62):
                if in_oct(x, z, 14, 62, 14, 54, 8):
                    clear_cell(x, y, z)
    mark(18, 58, 14, 15, 33, 35, HOT)
    mark(37, 39, 14, 15, 20, 48, HOT)
    mark(24, 52, 14, 15, 32, 33, CYAN)
    mark(24, 52, 14, 15, 35, 36, CYAN)

    for y in range(15, 23):
        for z in range(29, 39):
            for x in range(33, 43):
                if in_oct(x, z, 33, 43, 29, 39, 2):
                    edge = (x in (33, 42)) or (z in (29, 38))
                    if 18 <= y < 20 and edge and (36 <= x < 40 or 32 <= z < 36):
                        f = LIGHT
                    elif y in (15, 22):
                        f = ALLOY
                    else:
                        f = CU
                    set_cell(x, y, z, f)
    box(35, 41, 15, 21, 31, 37, HOT, CORE)

    for zs in ((16, 20), (48, 52)):
        box(21, 55, 15, 19, zs[0], zs[1], CU, MOTOR)
        for xs in ((23, 30), (46, 53)):
            box(xs[0], xs[1], 19, 22, zs[0], zs[1], CU, MOTOR)
            mark(xs[0] + 1, xs[1] - 1, 21, 22, zs[0], zs[1], CYAN)
    for xs in ((24, 27), (49, 52)):
        for zs in ((24, 27), (41, 44)):
            box(xs[0], xs[1], 15, 23, zs[0], zs[1], ALLOY)
            mark(xs[0], xs[1], 18, 20, zs[0], zs[1], CU)
    for xs in ((16, 18), (58, 60)):
        box(xs[0], xs[1], 15, 18, 29, 39, SLATE)
        mark(xs[0], xs[1], 17, 18, 30, 38, LIGHT)

    # 4. Upper octagonal amphitheatre, open 5-tier sunken step-well, & glazed gallery (y = 23..39).
    for y in range(23, 39):
        if y < 25:
            f = ALLOY
        elif y in (28, 32):
            f = ORANGE
        elif 35 <= y < 38:
            f = PLATE
        else:
            f = WHITE
        for z in range(8, 60):
            for x in range(8, 68):
                if in_oct(x, z, 8, 68, 8, 60, 11):
                    set_cell(x, y, z, f)
    for x in (23, 27, 48, 52):
        mark(x, x + 1, 25, 38, 8, 10, ALLOY)
        mark(x, x + 1, 25, 38, 58, 60, ALLOY)
    for z in (22, 34, 45):
        mark(8, 10, 25, 38, z, z + 1, ALLOY)
        mark(66, 68, 25, 38, z, z + 1, ALLOY)

    tiers = (
        ((15, 61, 15, 53), 9, (36, 39)),
        ((18, 58, 18, 50), 8, (33, 36)),
        ((21, 55, 21, 47), 7, (30, 33)),
        ((24, 52, 24, 44), 6, (27, 30)),
        ((27, 49, 27, 41), 5, (25, 27)),
    )
    for (x0, x1, z0, z1), cut, (y0, y1) in tiers:
        for y in range(y0, y1):
            for z in range(z0, z1):
                for x in range(x0, x1):
                    if in_oct(x, z, x0, x1, z0, z1, cut):
                        clear_cell(x, y, z)

    terrace_treads = (
        ((15, 61, 15, 53), 9, (18, 58, 18, 50), 8, 35),
        ((18, 58, 18, 50), 8, (21, 55, 21, 47), 7, 32),
        ((21, 55, 21, 47), 7, (24, 52, 24, 44), 6, 29),
        ((24, 52, 24, 44), 6, (27, 49, 27, 41), 5, 26),
    )
    for (ox0, ox1, oz0, oz1), ocut, (ix0, ix1, iz0, iz1), icut, ty in terrace_treads:
        for z in range(oz0, oz1):
            for x in range(ox0, ox1):
                i = idx(x, ty, z)
                if (
                    in_oct(x, z, ox0, ox1, oz0, oz1, ocut)
                    and not in_oct(x, z, ix0, ix1, iz0, iz1, icut)
                    and body[i]
                ):
                    inner_lip = in_oct(x, z, ix0 - 1, ix1 + 1, iz0 - 1, iz1 + 1, icut + 1)
                    stair = 36 <= x < 40 or 32 <= z < 36
                    rail = x in (35, 40) or z in (31, 36)
                    f = SLATE if stair else (CYAN if rail else (CU if inner_lip else ORANGE))
                    body[i] = (body[i] & 0xF0) | f
                    if inner_lip and ty >= 2 and body[idx(x, ty - 1, z)]:
                        j = idx(x, ty - 1, z)
                        body[j] = (body[j] & 0xF0) | ALLOY

    for z in range(13, 55):
        for x in range(13, 63):
            i = idx(x, 38, z)
            if body[i] and in_oct(x, z, 14, 62, 14, 54, 9):
                body[i] = (body[i] & 0xF0) | CU

    for z in range(27, 41):
        for x in range(27, 49):
            i = idx(x, 24, z)
            if in_oct(x, z, 27, 49, 27, 41, 5) and body[i]:
                in_heart = 35 <= x < 41 and 31 <= z < 37
                in_collar = 34 <= x < 42 and 30 <= z < 38
                rib = x in (37, 38) or z in (33, 34) or (x + z) % 3 == 0
                f = HOT if in_heart else (CU if in_collar else (ALLOY if rib else CYAN))
                body[i] = (body[i] & 0xF0) | f

    # Hollow perimeter walk-around observation gallery (y = 26..32).
    for y in range(26, 32):
        for z in range(11, 57):
            for x in range(11, 65):
                if in_oct(x, z, 11, 65, 11, 57, 10) and not in_oct(x, z, 15, 61, 15, 53, 8):
                    clear_cell(x, y, z)
    for xs in ((25, 27), (49, 51)):
        for zs in ((11, 15), (53, 57)):
            box(xs[0], xs[1], 26, 32, zs[0], zs[1], ALLOY)
    for zs in ((23, 25), (43, 45)):
        for xs in ((11, 15), (61, 65)):
            box(xs[0], xs[1], 26, 32, zs[0], zs[1], ALLOY)
    for xs in ((29, 34), (42, 47)):
        for z in (14, 53):
            box(xs[0], xs[1], 26, 28, z, z + 1, SLATE)
            mark(xs[0], xs[1], 27, 28, z, z + 1, LIGHT)
    for zs in ((27, 31), (37, 41)):
        for x in (14, 61):
            box(x, x + 1, 26, 28, zs[0], zs[1], SLATE)
            mark(x, x + 1, 27, 28, zs[0], zs[1], LIGHT)
    for zs in ((8, 11), (57, 60)):
        for xs in ((20, 23), (28, 35), (41, 48), (53, 56)):
            mark(xs[0], xs[1], 28, 31, zs[0], zs[1], GLASS)
            mark(xs[0], xs[1], 27, 28, zs[0], zs[1], SLATE)
    for xs in ((8, 11), (65, 68)):
        for zs in ((20, 23), (26, 31), (37, 42), (45, 48)):
            mark(xs[0], xs[1], 28, 31, zs[0], zs[1], GLASS)
            mark(xs[0], xs[1], 27, 28, zs[0], zs[1], SLATE)
    for xs in ((29, 34), (42, 47)):
        mark(xs[0], xs[1], 30, 32, 18, 21, GLASS)
        mark(xs[0], xs[1], 30, 32, 47, 50, GLASS)

    # 5. Fore & aft acoustic phase sensor cupolas (SENSOR) & 4 corner lanterns (y = 39..44).
    for hx0, hx1, sx0, sx1 in ((9, 15, 10, 14), (61, 67, 62, 66)):
        box(hx0, hx1, 39, 43, 30, 38, WHITE)
        box(hx0 + 1, hx1 - 1, 43, 44, 31, 37, ALLOY)
        mark(hx0, hx1, 39, 40, 30, 38, SLATE)
        box(sx0, sx1, 40, 43, 31, 37, OPTIC, SENSOR)
        mark(sx0, sx1, 41, 42, 33, 35, CYAN)
    for xs in ((16, 19), (57, 60)):
        for zs in ((12, 15), (53, 56)):
            box(xs[0], xs[1], 39, 42, zs[0], zs[1], CU)
            mark(xs[0] + 1, xs[1] - 1, 41, 42, zs[0] + 1, zs[1] - 1, CYAN)

    # 6. Three soaring tuning-fork belfry arches & four destructible acoustic resonator bells (y = 39..58).
    for ax0, ax1 in ((23, 28), (48, 53)):
        for y in range(39, 54):
            dy = y - 39
            shift = (dy * 11) // 14
            zp0 = 10 + shift
            zs1 = 58 - shift
            for z0, z1, inner_z in ((zp0, zp0 + 5, zp0 + 4), (zs1 - 5, zs1, zs1 - 5)):
                for z in range(z0, z1):
                    for x in range(ax0, ax1):
                        if z == inner_z:
                            f = CU
                        elif x == ax0 or x + 1 == ax1:
                            f = PLATE if 42 <= y < 46 else WHITE
                        else:
                            f = ALLOY
                        set_cell(x, y, z, f)
        for y in range(52, 55):
            for z in range(19, 49):
                for x in range(ax0, ax1):
                    f = CU if y == 52 else (WHITE if (x == ax0 or x + 1 == ax1) else ALLOY)
                    set_cell(x, y, z, f)
        box(ax0, ax1, 55, 56, 20, 48, ALLOY)
        for zs in ((21, 23), (26, 28), (40, 42), (45, 47)):
            box(ax0 + 1, ax1 - 1, 56, 57, zs[0], zs[1], CU)
            box(ax0 + 1, ax1 - 1, 57, 58, zs[0], zs[1], CYAN)

    for zs in ((31, 33), (35, 37)):
        for y in range(53, 57):
            f = CU if y == 53 else (ALLOY if y == 56 else WHITE)
            box(20, 56, y, y + 1, zs[0], zs[1], f)
        mark(20, 22, 55, 57, zs[0], zs[1], CYAN)
        mark(54, 56, 55, 57, zs[0], zs[1], CYAN)
    for xs in ((23, 28), (34, 42), (48, 53)):
        box(xs[0], xs[1], 53, 56, 33, 35, CU)
    for y in range(55, 57):
        for z in range(31, 37):
            for x in range(35, 41):
                if in_oct(x, z, 35, 41, 31, 37, 1):
                    set_cell(x, y, z, CU)
    for zs in ((31, 33), (35, 37)):
        box(36, 40, 57, 58, zs[0], zs[1], CYAN)

    for (bx0, _, bz0), (bx1, _, bz1) in KUPEL_BELLS:
        box(bx0 + 1, bx0 + 4, 48, 52, bz0 + 1, bz0 + 4, ALLOY)
        mark(bx0 + 2, bx0 + 3, 48, 52, bz0 + 1, bz0 + 4, CU)
        for y in range(45, 48):
            max_md = 2 if y == 47 else 3
            for z in range(bz0, bz1):
                for x in range(bx0, bx1):
                    if abs(x - (bx0 + 2)) + abs(z - (bz0 + 2)) <= max_md:
                        set_cell(x, y, z, ALLOY if y == 47 else CU)
        for y in range(43, 45):
            for z in range(bz0, bz1):
                for x in range(bx0, bx1):
                    md = abs(x - (bx0 + 2)) + abs(z - (bz0 + 2))
                    if 2 <= md <= 3:
                        axial_lip = y == 43 and (x == bx0 + 2 or z == bz0 + 2)
                        set_cell(x, y, z, CYAN if axial_lip else CU)
        box(bx0 + 2, bx0 + 3, 43, 46, bz0 + 2, bz0 + 3, CYAN)
        box(bx0 + 2, bx0 + 3, 42, 43, bz0 + 2, bz0 + 3, HOT)

    return body


def validate(body):
    expected_core = {idx(x, y, z) for x in range(35, 41) for y in range(15, 21) for z in range(31, 37)}
    if {i for i, v in enumerate(body) if v >> 4 == CORE} != expected_core:
        raise ValueError("incomplete 6x6x6 core")
    if body[idx(15, 7, 14)] >> 4 != MOTOR:
        raise ValueError("fuel cell [15, 7, 14] outside engine")
    for x in (11, 64):
        if body[idx(x, 41, 34)] >> 4 != SENSOR:
            raise ValueError(f"missing acoustic sensor cupola at x={x}")
    if body[idx(38, 6, 34)] or body[idx(30, 18, 25)] or body[idx(38, 29, 12)]:
        raise ValueError("under-hull archway, smelting vault, or perimeter gallery blocked")
    if any(body[idx(38, y, 34)] for y in range(25, 53)) or not body[idx(38, 24, 34)]:
        raise ValueError("sunken step-well skywell or crucible grate malformed")
    for (bx0, _, bz0), _ in KUPEL_BELLS:
        if not body[idx(bx0 + 2, 42, bz0 + 2)] or body[idx(bx0 + 1, 44, bz0 + 2)]:
            raise ValueError(f"bell at {(bx0, bz0)} missing clapper or hollow cavity")

    left = {i for i, v in enumerate(body) if v}
    count = len(left)
    seed = idx(35, 15, 31)
    left.remove(seed)
    queue = deque([seed])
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
    top_y0 = NY + 5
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
                    yield (z + 2, x + top_y0), i, 2
                    break


def side_panels(body):
    for y in range(NY):
        for x in range(NX):
            for z in reversed(range(NZ)):
                i = idx(x, y, z)
                if body[i]:
                    yield (x + 2, NY - y + 1), i, 4
                    break


# Views share the same body but each image has its own registration mask.
SHEETS = (
    ("guide.png", "art.png", ATLAS_W, ATLAS_H, 12, panels),
    ("side-guide.png", "side.png", NX + 4, NY + 4, 18, side_panels),
)


def guide(body, sheet):
    _, _, w, h, pitch, project = sheet
    image = [[RGB[0]] * w for _ in range(h)]
    for (x, y), i, _ in project(body):
        image[y][x] = RGB[body[i] & 15]
    rows = [b"".join(c * pitch for c in row) for row in image for _ in range(pitch)]
    return grid.png(rows, w * pitch, h * pitch)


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
        return PLATE
    return GREY if g > 110 else SLATE if g > 65 else STEEL if g > 36 else BLACK


def painted_faces(body, i, side):
    # On opposite walls the same motif lies at a different depth. Never
    # propagate paint through a cavity or onto an internal component.
    x, y, z = i % NX, i // NX % NY, i // (NX * NY)
    yield i, side
    if side == 0:
        yield next(j for a in range(NX) if body[j := idx(a, y, z)]), 1
    elif side == 4:
        yield next(j for a in range(NZ) if body[j := idx(x, y, a)]), 5


def bake_sheet(body, rows, read, sheet):
    _, filename, w, h, _, project = sheet
    art = DIR / filename
    width, height = struct.unpack(">II", art.read_bytes()[16:24])
    if abs(width / height - w / h) > 0.015:
        raise ValueError(f"{filename}: atlas aspect changed")
    rgb = read(art, w * 2, h * 2, native_size=(width, height))
    paint = list(map(sample, rgb))
    guide_mask = set()
    # Stock paint is indexed by the two local axes in model::others,
    # not by image scanline order. Elevations have Y pointing up.
    order = {0: (2, 0, 3, 1), 2: (0, 1, 2, 3), 4: (2, 3, 0, 1)}
    for (x, y), i, side in project(body):
        block = [2 * w * (2 * y + dy) + 2 * x + dx for dy in (0, 1) for dx in (0, 1)]
        guide_mask.update(block)
        for cell, face in painted_faces(body, i, side):
            if body[cell] >> 4:
                continue
            at = (cell % NX, cell // NX % NY, cell // (NX * NY))
            rows[(0, *at, face)] = bytes(paint[block[k]] or body[cell] for k in order[side])
    art_mask = {i for i, c in enumerate(paint) if c}
    overlap = len(guide_mask & art_mask) / len(guide_mask | art_mask)
    if overlap < 0.94:
        raise ValueError(f"{filename}: check registration: {overlap:.2%}")
    print(f"{filename}: {overlap:.2%} overlap")


def bake(body):
    read = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))["read_rgb"]
    rows = {}
    for sheet in SHEETS:
        bake_sheet(body, rows, read, sheet)
    print(f"{len(rows)} face tiles")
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
    DIR.mkdir(parents=True, exist_ok=True)
    body = assemble()
    validate(body)
    for sheet in SHEETS:
        template = guide(body, sheet)
        path = DIR / sheet[0]
        if flags.guide:
            path.write_bytes(template)
        elif path.read_bytes() != template:
            raise ValueError(f"{path.name}: stale template. Run --guide and review art registration.")
    if flags.guide:
        (DIR / "body.bin").write_bytes(body)
    else:
        tiles = bake(body)
        for file, data in [("body.bin", body), ("paint.bin", tiles)]:
            if flags.check:
                if (DIR / file).read_bytes() != data:
                    raise ValueError(f"{file}: stale data")
            else:
                (DIR / file).write_bytes(data)
