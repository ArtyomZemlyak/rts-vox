"""Reusable Studio Polypore v1. X-fastest immutable role/finish bytes."""
from functools import cache
from math import atan2, cos, hypot, sin

NX, NY, NZ = 58, 54, 52
CORE_SIZE, CELL_MM = 7, 200
IRIS, TEAL, IVORY, GLOW, CORE = 0xF1, 0xB1, 0x81, 0x71, 0x52


@cache
def holdfast(*, buttressed=False):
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
    # Stagger the shoulders up the stipe. Every extra layer is actual tissue
    # in front of the same core. range_foundation::foot uses all three
    # lowest local layers to choose and bind piles before rotating the body.
    if buttressed:
        for y in range(3, 24):
            t = y / 41
            cx, cz = 28 + 4 * sin(5 * t), 25 - 4 * t * t
            for x in range(NX):
                for z in range(NZ):
                    if grid[(z * NY + y) * NX + x]:
                        continue
                    a = atan2(z - cz, x - cx)
                    rib = cos(7 * a + .071 * y + .42 * sin(3 * a + 1.5))
                    shoulder = 14.5 + 3.2 * sin(3 * a + .8) + 1.5 * cos(2 * a - .1)
                    along = min(1, max(0, (shoulder + 6 - y) / 12))
                    along *= along * (3 - 2 * along)
                    flute = .7 * rib + 2.7 * max(0, rib) ** 2 + .45 * cos(11 * a)
                    span = 6.2 + along * (9.8 - .092 * y + flute)
                    if hypot(x - cx, z - cz) <= span:
                        put(x, y, z, GLOW if rib > .96 else IVORY if rib > -.22 else TEAL)
    return bytes(grid)
