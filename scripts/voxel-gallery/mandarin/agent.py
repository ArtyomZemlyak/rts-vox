"""Mandarin study. Only hero.jpg is used to design the chassis and the A finish."""

from math import atan2, pi

SIZE = (60, 40, 36)
STEEL, WHITE, RUBBER, GOLD, METAL, ICE, BONE, FIRE, COPPER, TEAL, SKY, SILVER, SLATE = (
    range(2, 15)
)


def octagon(x, z):
    a, b = abs(x - 29.5), abs(z - 17.5)
    return max(a, b, (a + b) * 0.71)


def chassis():
    cells, cuts = {}, {}

    def set_cell(x, y, z, finish, cut=0):
        cells[x, y, z] = finish
        if cut:
            cuts[x, y, z] = cut
        else:
            cuts.pop((x, y, z), None)

    def panel(x0, x1, y0, y1, z0, z1, material):
        for x in range(x0, x1):
            for y in range(y0, y1):
                for z in range(z0, z1):
                    set_cell(x, y, z, material)

    # Ladder frame and ceramic side panels.
    panel(2, 59, 10, 14, 8, 28, TEAL)
    panel(3, 58, 9, 11, 10, 26, STEEL)
    panel(14, 46, 11, 16, 6, 30, TEAL)
    panel(16, 44, 16, 17, 7, 29, SLATE)
    for mirror in (False, True):
        for x in range(17, 43):
            for y in range(11, 15):
                i = (x - 17) % 9
                bolt = i in (0, 7) and y in (11, 14)
                set_cell(
                    x, y, 5 if not mirror else 30, STEEL if bolt or i == 8 else BONE
                )

    for x0 in (9, 51):
        panel(x0 - 2, x0 + 2, 7, 11, 6, 30, STEEL)
        for z in range(36):
            k = min(z, 35 - z)
            if k < 6:
                for x in range(x0 - 8, x0 + 8):
                    for y in range(16):
                        dx, dy = x + 0.5 - x0, y - 7.5
                        radius = (dx * dx + dy * dy) ** 0.5
                        if radius > 8:
                            continue
                        sector = round(atan2(dy, dx) * 12 / pi)
                        tread = radius > 6.6 and (sector + k // 3) % 2
                        mat = STEEL if tread else RUBBER
                        if k < 2:
                            if radius <= 5.2:
                                mat = COPPER if radius > 3.9 else STEEL
                            if radius <= 2.45:
                                mat = METAL if k == 1 or radius > 1.4 else SLATE
                            if 3 < radius <= 4 and sector % 3 == 0:
                                mat = BONE
                        set_cell(x, y, z, mat)
            if 2 <= k < 10:
                for x in range(max(0, x0 - 9), min(60, x0 + 9)):
                    d = abs(x + 0.5 - x0)
                    roof = 19 - max(0, int(d) - 5)
                    set_cell(x, roof - 1, z, BONE)
                    set_cell(
                        x,
                        roof,
                        z,
                        STEEL if k in (3, 8) and int(d) == 4 else WHITE,
                        (2 if x < x0 else 3) if d > 6 else 0,
                    )

    # Paired rear heat exchangers, with grilles facing upwards and aft.
    for z0 in (8, 19):
        panel(1, 15, 14, 23, z0, z0 + 9, TEAL)
        panel(2, 14, 23, 24, z0 + 1, z0 + 8, STEEL)
        for x in range(3, 14, 2):
            panel(x, x + 1, 23, 24, z0 + 1, z0 + 8, SILVER)
        for z in range(z0 + 1, z0 + 8):
            panel(0, 1, 16, 22, z, z + 1, METAL if z % 2 else RUBBER)

    # Glazed cab, leaning forward edge, roof vents and inset lamps.
    panel(44, 60, 13, 19, 8, 28, TEAL)
    for x in range(44, 59):
        roof = min(25, 77 - x)
        for z in range(9, 27):
            for y in range(19, roof + 1):
                rim = z in (9, 26) or x < 47 or (y == roof and x <= 52)
                mat = TEAL if rim else (SILVER if z in (14, 15) else SLATE)
                set_cell(x, y, z, mat, 3 if x >= 52 and y == roof else 0)
    for z in (12, 21):
        panel(46, 50, 26, 27, z, z + 3, TEAL)
    for z in range(10, 26):
        for y in range(14, 18):
            lamp = z in (11, 12, 23, 24) and y in (15, 16)
            set_cell(
                59,
                y,
                z,
                GOLD if lamp else (RUBBER if z < 14 or z > 21 or y % 2 else SLATE),
            )

    # Faceted kiln. Keep the central well open in both exterior variants.
    for x in range(17, 43):
        for z in range(5, 31):
            d = octagon(x, z)
            for y in range(16, 40):
                belt = y in (18, 19, 31, 32)
                if d > (12 if belt else 11 if y <= 35 else 10 if y == 36 else 7):
                    continue
                if y >= 37 and d < 5:
                    continue
                if y >= 37:
                    mat = STEEL
                elif y == 36 and d < 5:
                    mat = FIRE if d > 3 else GOLD
                elif belt:
                    mat = METAL if y % 2 and (x + z) % 4 == 0 else STEEL
                else:
                    mat = FIRE if y in (33, 35, 36) or (x + z) % 7 == 0 else COPPER
                set_cell(x, y, z, mat)
    for z in (6, 29):
        panel(25, 35, 21, 30, z, z + 1, STEEL)
        panel(26, 34, 22, 29, z, z + 1, BONE)
        panel(31, 32, 24, 27, z, z + 1, SLATE)
        for x in (20, 39):
            panel(x, x + 1, 16, 26, z, z + 1, STEEL)
            panel(x, x + 1, 25, 26, min(z, 24), max(z, 11) + 1, STEEL)
            panel(x, x + 1, 17, 18, z, z + 1, SILVER)
    return cells, cuts


def interior(cells, skin):
    """Cold aisle, two cooling cores, cab, firebrick lining and crucible."""
    body = cells.copy()
    for x, y, z in cells:
        p = x, y, z
        if p in skin:
            continue
        d = octagon(x, z)
        if 19 <= y <= 35 and d < 10:
            if d <= 3:
                body[p] = GOLD if y > 28 else FIRE
            elif 4 <= d < 6:
                body[p] = BONE
            elif 7 <= d < 9 and y % 3 == 0:
                body[p] = COPPER
            elif x == 29 or z == 17:
                body[p] = SLATE
            else:
                del body[p]
        elif 46 <= x <= 56 and 17 <= y <= 23 and 11 <= z <= 24:
            if x <= 48 and abs(z - 17) < 4:
                body[p] = STEEL
            elif x >= 54 and y <= 19:
                body[p] = ICE if y == 19 else SLATE
            else:
                del body[p]
        elif 3 <= x <= 12 and 15 <= y <= 21:
            if z % 3 == 1 and x % 3:
                del body[p]
            else:
                body[p] = COPPER if y % 2 else SLATE
        elif 11 <= y <= 13 and 13 <= z <= 22:
            body[p] = COPPER if z in (14, 21) else STEEL
    return body
