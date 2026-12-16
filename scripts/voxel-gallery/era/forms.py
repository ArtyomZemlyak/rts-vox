"""Four hard-surface constructions from the common hero sheet. No B sheets as inputs."""

from math import hypot, pi, sin

STEEL, WHITE, DARK, LIGHT, GREY, MINT, BONE, FIRE, OXIDE, BLUE, ICE, SILVER, SLATE = (
    range(2, 15)
)
IRIS = 15
SIZES = {
    "lyra": (60, 58, 54),
    "atlas": (78, 58, 56),
    "spire": (60, 66, 60),
    "link": (96, 44, 42),
}
PITCH = {"lyra": 100, "atlas": 200, "spire": 200, "link": 200}
DRIVE = {"lyra": "Walk", "atlas": "Wheels", "spire": None, "link": "Joint"}


def octa(x, z):
    return max(abs(x), abs(z), 0.71 * (abs(x) + abs(z)))


def build(key):
    size = SIZES[key]
    nx, ny, nz = size
    cells = {}

    def block(x, y, z, c):
        assert 0 <= x < nx and 0 <= y < ny and 0 <= z < nz, (x, y, z)
        cells[x, y, z] = c

    def box(a, b, h, t, c, d, m):
        for x in range(a, b):
            for y in range(h, t):
                for z in range(c, d):
                    block(x, y, z, m)

    if key == "lyra":
        # Wide outriggers, segmented lower limbs and four ceramic shoes.
        for x0 in (7, 53):
            for z0 in (7, 47):
                for y in range(28):
                    r = (
                        7,
                        7,
                        7,
                        6,
                        5,
                        4,
                        3,
                        3,
                        4,
                        4,
                        4,
                        4,
                        4,
                        4,
                        4,
                        3,
                        3,
                        3,
                        4,
                        5,
                        5,
                        5,
                        5,
                        4,
                        4,
                        5,
                        5,
                        4,
                    )[y]
                    for x in range(x0 - r, x0 + r):
                        for z in range(z0 - r, z0 + r):
                            a, b = x + 0.5 - x0, z + 0.5 - z0
                            if octa(a, b) > r:
                                continue
                            c = (
                                WHITE
                                if y in (1, 2, 3, 4, 23, 24, 25, 26)
                                else OXIDE
                                if y in (0, 5, 14, 18, 22)
                                else BLUE
                            )
                            if y in (2, 10, 11, 12) and (abs(a) < 1 or abs(b) < 1):
                                c = MINT
                            if y >= 17 and hypot(a, y - 20) < 2:
                                c = ICE
                            bend = max(0, 3 - abs(y - 13) // 2)
                            block(x + (bend if x0 < 30 else -bend), y, z, c)
        for x in range(nx):
            for z in range(nz):
                a, b = abs(x - 29.5), abs(z - 26.5)
                r = octa(a, b)
                if r < 16 or (abs(a - 1.11 * b) < 6 and a <= 25):
                    for y in range(22, 28):
                        c = [SLATE, MINT, WHITE, BONE, WHITE, WHITE][y - 22]
                        if abs(a - 1.11 * b) < 2 and y == 27:
                            c = BLUE
                        if r < 16 and r > 14:
                            c = OXIDE
                        block(x, y, z, c)
                if r < 13:
                    box(x, x + 1, 28, 30, z, z + 1, OXIDE if r > 11 else MINT)
                for y in range(30, 44):
                    if (a * a + b * b) / 68 + ((y - 34) / 10) ** 2 < 1:
                        block(
                            x,
                            y,
                            z,
                            OXIDE if min(abs(a - b), abs(y - 36)) < 0.7 else BLUE,
                        )
        # Discrete double crescent ribs. Reinforce the tips without filling the aperture.
        for y in range(27, 58):
            t = (y - 27) / 30
            offset = 11 + round(7 * sin(pi * t) - 6 * t**5)
            radius = 4 if y < 48 else max(1, 4 - (y - 47) // 4)
            for s in (-1, 1):
                for j in range(-radius, radius + 1):
                    for z in range(24, 30):
                        c = (
                            MINT
                            if j == -radius
                            else OXIDE
                            if j == radius or y % 7 == 0
                            else WHITE
                        )
                        block(30 + s * (offset + j), y, z, c)

    if key == "atlas":
        for x0 in (15, 60):
            box(x0 - 3, x0 + 3, 13, 23, 9, 47, STEEL)
            for x in range(x0 - 12, x0 + 12):
                for y in range(24):
                    r = hypot(x + 0.5 - x0, y - 11.5)
                    if r > 12:
                        continue
                    for z in (*range(10), *range(46, 56)):
                        d = min(z, 55 - z)
                        c = DARK if r < 11.2 or (x + y + d // 5) % 3 else STEEL
                        if d < 2 and r <= 7:
                            c = WHITE if 5 < r or r < 3 else ICE if 4 < r else SLATE
                        block(x, y, z, c)
        for y in range(18, 44):
            i = (y - 31) // 3
            length = 78 - max(0, i) * 7 - max(0, 26 - y)
            for x in range(max(0, (22 - y) * 2), length):
                half = min(18, 13 + y - 18, 18 - max(0, i) * 2, max(4, 4 + length - x))
                for z in range(28 - half, 28 + half):
                    edge = min(z - 28 + half, 27 + half - z)
                    c = STEEL if y < 23 else WHITE
                    if 24 <= y <= 31 and y - (x // 23) % 2 == 28:
                        c = OXIDE
                    if y >= 31 and y % 3 != 1:
                        c = ICE if edge == 0 and x % 4 and y % 3 == 0 else BLUE
                    if y in (32, 35, 38, 41) and edge > 1:
                        c = MINT if x % 5 else BLUE
                    if x >= length - 1 and y in (24, 25):
                        c = ICE
                    block(x, y, z, c)
        for z0 in (21, 35):
            for y in range(40, 58):
                k = 58 - y
                for x in range(5, 11 + k):
                    for z in range(z0 - 4, z0 + 4):
                        c = BONE if abs(z + 0.5 - z0) > 3 else SLATE
                        if x >= 9 + k:
                            c = BLUE if (z + y) % 4 else STEEL
                        if x == 5 and y % 2 == 0:
                            c = FIRE
                        block(x, y, z, c)

    if key == "spire":
        for y in range(66):
            radius = (30, 25, 20, 15)[y // 6] if y < 24 else max(6, 13 - (y - 24) // 3)
            for x in range(nx):
                for z in range(nz):
                    a, b = x - 29.5, z - 29.5
                    r = octa(a, b)
                    if y < 44 and r <= radius:
                        c = BLUE if y % 6 != 0 or y >= 24 else SLATE
                        if min(abs(a), abs(b), abs(abs(a) - abs(b))) < 1.3:
                            c = OXIDE
                        elif y % 6 in (2, 3) and y < 24 and (x + z) % 8 < 6:
                            c = MINT
                        if y in (23, 43):
                            c = BONE
                        block(x, y, z, c)
                    if y <= 26 and a >= 9 and abs(b) < 4 and a <= 30 - y * 0.76:
                        block(x, y, z, WHITE if abs(b) < 3 else OXIDE)
                    if y >= 42 and r <= max(1, 3 - (y - 47) // 7) and y < 61:
                        block(x, y, z, MINT)
                    if y >= 39:
                        t = (y - 39) / 26
                        delta = abs(b) - (5 + 4 * sin(pi * t) - 3 * t**5)
                        if abs(delta) < (3 if y < 60 else 2) and abs(a) < (
                            4 if y < 60 else 2
                        ):
                            block(x, y, z, OXIDE if abs(a) > 3 or delta > 2 else WHITE)
    if key == "link":
        for x0 in (22, 73):
            for x in range(x0 - 19, x0 + 19):
                for y in range(11):
                    r = hypot(max(0, abs(x + 0.5 - x0) - 13.5), y - 5)
                    if r > 5.6:
                        continue
                    for z in (*range(11), *range(31, 42)):
                        c = DARK if x % 3 else STEEL
                        if r < 3.6 and min(z, 41 - z) < 2:
                            c = OXIDE if x % 6 else FIRE
                        block(x, y, z, c)
            box(x0 - 10, x0 + 10, 8, 15, 5, 37, STEEL)
        for x in range(nx):
            if 43 <= x < 53:
                for y in range(12, 26):
                    for z in range(17, 25):
                        if hypot(x - 47.5, z - 20.5) < 4 or 17 <= y <= 21:
                            block(x, y, z, FIRE if y in (13, 24) else SLATE)
                continue
            front = x >= 53
            local = x - 53 if front else x
            h = 31 - local // 4 if front else 32 - local // 9
            floor = 13 + max(0, local - 29) // 3 if front else 13
            half = 13 if not front else max(3, 14 - max(0, local - 20) // 2)
            for y in range(floor, h):
                w = half - max(0, y - h + 5)
                for z in range(21 - w, 21 + w):
                    c = STEEL if y % 6 else DARK
                    if y in (h - 1, 15):
                        c = OXIDE
                    if h - 6 <= y <= h - 3:
                        c = OXIDE if x % 6 else DARK
                    if 5 < (local - y // 2) < 14 and (local - y // 2) % 5 < 3:
                        c = BONE
                    block(x, y, z, c)
            if 3 <= local < 30:
                for z0 in (13, 26):
                    for y in range(h - 2, 44 - (local - 3) // 2 - (4 if front else 0)):
                        box(
                            x,
                            x + 1,
                            y,
                            y + 1,
                            z0,
                            z0 + 4,
                            OXIDE
                            if y >= 42 - (local - 3) // 2 - (4 if front else 0)
                            else FIRE
                            if x % 3 == 0
                            else DARK,
                        )
    if key in ("lyra", "spire"):
        cells = {p: (IRIS if value == BLUE else value) for p, value in cells.items()}
    # Detect diagonal roof runs. Use only supported plane codes on exposed tops.
    roof = {}
    for x, y, z in cells:
        roof[x, z] = max(roof.get((x, z), -1), y)
    cuts = {}
    for (x, z), y in roof.items():
        if (x, y - 1, z) not in cells or y < 3:
            continue
        for dx, dz, code in [(1, 0, 2), (-1, 0, 3), (0, 1, 4), (0, -1, 5)]:
            if (
                roof.get((x - dx, z - dz), -9) == y - 1
                and roof.get((x + dx, z + dz), -9) >= y
            ):
                cuts[x, y, z] = code
                break
    return cells, cuts


def internal(key, cells, skin):
    result = cells.copy()
    nx, _ny, nz = SIZES[key]
    for x, y, z in cells:
        if (x, y, z) in skin:
            continue
        a, b = abs(x + 0.5 - nx / 2), abs(z + 0.5 - nz / 2)
        if key == "lyra":
            if y < 23 or b > 11:
                continue
            if a < 3 and b < 3:
                result[x, y, z] = MINT
            elif (a < 7 and b < 7) or (y in (24, 25) and a < 14):
                del result[x, y, z]
            else:
                result[x, y, z] = OXIDE if y % 3 else WHITE
        elif key == "atlas":
            if y < 22 or y > 42:
                continue
            if y % 5 == 2:
                result[x, y, z] = SLATE
            elif x % 9 == 1 or b < 2:
                result[x, y, z] = ICE if y % 5 == 4 else BLUE
            else:
                del result[x, y, z]
        elif key == "spire":
            if octa(a, b) < 3:
                result[x, y, z] = ICE
            elif y % 6 == 0 or min(a, b) < 1:
                result[x, y, z] = OXIDE
            elif y > 2:
                del result[x, y, z]
        elif y > 14 and a > 8 and b < 10 and y < 30:
            if b < 1 or y % 5 == 0:
                result[x, y, z] = FIRE if x % 4 == 0 else STEEL
            else:
                del result[x, y, z]
    return result
