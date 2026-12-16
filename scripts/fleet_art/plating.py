"""Fitted armour cassettes for exposed service areas of registered GLBs.

All dimensions here are in physical cells. A clear rectangle is a mounting
surface, not a smoothing kernel. The plate never bridges a cavity.
"""

import itertools

from meridian import (
    ALLOY,
    COPPER,
    CORE,
    DISPLAY,
    ENERGY,
    GLASS,
    GRAPHITE,
    IVORY,
    ORANGE,
    PLATE,
    RUBBER,
    SLATE,
    STEEL,
)


def regions(group, axis, sign):
    """Large unobstructed rectangles. Never extend a panel off a ledge."""
    a, b = (axis + 1) % 3, (axis + 2) % 3
    lo, hi = group.lo, group.hi
    width = hi[a] - lo[a]
    last, heights = [None] * width, [0] * width
    found = set()
    for y in range(lo[b], hi[b]):
        row = [group.edge(axis, sign, x, y) for x in range(lo[a], hi[a])]
        for i, face in enumerate(row):
            heights[i] = 0 if face is None else 1 + (heights[i] if last[i] == face else 0)
        stack = []
        prev = None
        for i in range(width + 1):
            h, face = (heights[i], row[i]) if i < width else (0, None)
            start = i
            while stack and (face != prev or stack[-1][1] > h):
                start, reach = stack.pop()
                if reach >= 4 and i - start >= 4:
                    found.add((prev, lo[a] + start, y + 1 - reach, lo[a] + i, y + 1))
            if face != prev:
                start = i
            if h and (not stack or stack[-1][1] < h):
                stack.append((start, h))
            prev = face
        last = row
    used = []
    for r in sorted(found, key=lambda p: (-(p[3] - p[1]) * (p[4] - p[2]), p)):
        plane, x, y, X, Y = r
        if any(plane == d and x < u and X > i and y < v and Y > j for d, i, j, u, v in used):
            continue
        used.append(r)
        yield r


# Panel colour, seam, highlight, equipment, rows per face, target span.
# A rail and an unpressurised shed should not share the same treatment.
FINISH = {
    "Tank": (PLATE, GRAPHITE, ORANGE, "armour", 1, 13),
    "LightningTank": (SLATE, GRAPHITE, ENERGY, "inductor", 2, 20),
    "EidolonTank": (PLATE, GRAPHITE, ENERGY, "suspension", 2, 24),
    "Artillery": (PLATE, SLATE, ORANGE, "armour", 2, 18),
    "ArtilleryT2": (IVORY, GRAPHITE, COPPER, "magazine", 2, 15),
    "Strider": (SLATE, PLATE, ORANGE, "armour", 1, 10),
    "Commander": (IVORY, GRAPHITE, DISPLAY, "armour", 1, 18),
    "Walker04": (SLATE, GRAPHITE, DISPLAY, "inductor", 2, 13),
    "Spider": (PLATE, GRAPHITE, ENERGY, "inductor", 1, 15),
    "RazlomT3": (IVORY, SLATE, ORANGE, "magazine", 2, 12),
    "TurretT1": (IVORY, GRAPHITE, DISPLAY, "sight", 1, 11),
    "TurretT2": (IVORY, GRAPHITE, ORANGE, "sight", 1, 12),
    "ArtilleryTurretT2": (SLATE, GRAPHITE, COPPER, "magazine", 2, 16),
    "ArtilleryTurretT3": (IVORY, SLATE, DISPLAY, "armour", 2, 20),
    "Base": (PLATE, GRAPHITE, DISPLAY, "bridge", 3, 26),
    "NuclearSilo": (SLATE, GRAPHITE, ORANGE, "magazine", 2, 18),
    "KilFactoryT1": (IVORY, SLATE, ORANGE, "dock", 1, 18),
    "KilFactoryT2": (SLATE, GRAPHITE, DISPLAY, "dock", 1, 16),
    "KilFactoryT3": (PLATE, GRAPHITE, ORANGE, "dock", 2, 16),
    "KilFactoryT4": (IVORY, GRAPHITE, ENERGY, "dock", 2, 21),
    "GrebenStorage": (SLATE, RUBBER, ORANGE, "dock", 1, 16),
    "PowerPlantT1": (PLATE, SLATE, DISPLAY, "inductor", 2, 26),
    "PowerPlantT2": (IVORY, GRAPHITE, ENERGY, "inductor", 2, 28),
    "PowerPlantT3": (SLATE, GRAPHITE, ORANGE, "inductor", 2, 23),
    "PryahaT4": (PLATE, GRAPHITE, COPPER, "suspension", 1, 15),
    "KupelT4": (IVORY, SLATE, ENERGY, "inductor", 1, 12),
    "SkobaDrone": (IVORY, GRAPHITE, DISPLAY, "suspension", 2, 23),
    "Crawler": (SLATE, GRAPHITE, ORANGE, "armour", 1, 22),
}


def cassette(m, group, style, axis, sign, rect, reverse):
    face, x, y, X, Y = rect
    paint, seam, accent, pattern, _, span = style
    width, height = X - x, Y - y
    # Lay the long profile down the long edge of the mounting face.
    swap = width < height
    if swap:
        width, height = height, width
    w = min(width, span)
    h = min(height, min(w * 0.86, 13))
    depth = min(1.0, 150 / group.mm) * min(1.0, h / 6)
    u, v = (width - w) * 0.5, (height - h) * 0.5

    def point(a, b):
        a = u + (1 - a if reverse else a) * w
        b = v + b * h
        return (x + b, y + a) if swap else (x + a, y + b)

    def extrusion(color, low, high, pts, bevel=0.036):
        left, right = sorted((face + sign * low * depth, face + sign * high * depth))
        m.extrusion(color, axis, left, right, [point(*p) for p in pts], bevel * depth)

    def bar(color, lo, hi, a, b, A, B, slant=0, bevel=0.036):
        extrusion(color, lo, hi, [(a, b), (A, b), (A + slant, B), (a + slant, B)], bevel)

    def cap(color, a, b, radius, lo, hi):
        start, end = sorted((face + sign * lo * depth, face + sign * hi * depth))
        m.cylinder(color, axis, start, end, *point(a, b), h * radius, 8, 0.029 * depth)

    # A thin shadow break sets off each bevel. Avoid perfectly coplanar caps.
    apron = [
        (0.018, 0.21),
        (0.081, 0.044),
        (0.9, 0.044),
        (0.982, 0.28),
        (0.982, 0.75),
        (0.90, 0.956),
        (0.10, 0.956),
        (0.018, 0.78),
    ]
    extrusion(seam, -0.085, 0.27, apron, 0.077)
    if pattern == "bridge":
        # Set-back control galleries with individual glass panes, a floating
        # visor on two side struts and a lower service hatch.
        extrusion(
            paint,
            0.194,
            0.69,
            [
                (0.03, 0.22),
                (0.16, 0.074),
                (0.82, 0.074),
                (0.974, 0.31),
                (0.974, 0.51),
                (0.03, 0.51),
            ],
            0.12,
        )
        for i in range(6):
            a = 0.104 + i * 0.133
            bar(GLASS, 0.20, 0.485, a, 0.52, a + 0.118, 0.78, 0.024)
            bar(accent, 0.465, 0.52, a + 0.01, 0.727, a + 0.105, 0.748, 0.006, 0.007)
        bar(ALLOY, 0.22, 0.85, 0.069, 0.78, 0.915, 0.913, 0.009, 0.08)
        for a in (0.048, 0.902):
            bar(IVORY, 0.20, 1.10, a, 0.21, a + 0.049, 0.78, 0.012, 0.09)
        bar(GRAPHITE, 0.65, 0.76, 0.32, 0.153, 0.65, 0.42, 0.032)
        for i in range(3):
            bar(STEEL, 0.745, 0.87, 0.342 + i * 0.101, 0.202, 0.43 + i * 0.101, 0.395, 0.024)
        bar(ORANGE, 0.65, 0.77, 0.788, 0.2, 0.834, 0.426, 0.037)
    elif pattern == "inductor":
        # Recessed core between disjoint copper winding covers.
        bar(RUBBER, 0.18, 0.46, 0.115, 0.21, 0.87, 0.81, 0.032)
        bar(accent, 0.425, 0.55, 0.124, 0.43, 0.871, 0.60)
        for i in range(4):
            a = 0.19 + i * 0.164
            bar(COPPER, 0.39, 0.69, a, 0.215, a + 0.065, 0.795, 0.041, 0.046)
            bar(paint, 0.22, 0.89, a - 0.035, 0.13, a + 0.093, 0.349, 0.016, 0.083)
            bar(paint, 0.22, 0.89, a + 0.004, 0.663, a + 0.131, 0.878, 0.016, 0.083)
        cap(STEEL, 0.1, 0.51, 0.086, 0.18, 0.87)
        cap(STEEL, 0.907, 0.51, 0.079, 0.18, 0.87)
    elif pattern == "suspension":
        # Exposed belt, sliding side skirts and recessed luminous notches.
        bar(accent, 0.245, 0.35, 0.08, 0.374, 0.913, 0.542, 0.019)
        for i in range(4):
            a = 0.04 + i * 0.212
            bar(paint, 0.20, 0.86, a, 0.09, a + 0.18, 0.812, 0.086, 0.105)
            bar(seam, 0.812, 0.95, a + 0.09, 0.238, a + 0.159, 0.700, 0.054, 0.041)
            bar(accent, 0.935, 1.00, a + 0.117, 0.545, a + 0.171, 0.652, 0.014, 0.014)
        bar(STEEL, 0.229, 0.70, 0.096, 0.815, 0.9, 0.893, -0.017)
    elif pattern == "magazine":
        bar(RUBBER, 0.234, 0.352, 0.102, 0.136, 0.91, 0.84)
        for i in range(5):
            a = 0.114 + i * 0.157
            bar(paint, 0.23, 0.709, a, 0.136, a + 0.127, 0.847, 0.045, 0.128)
            bar(accent, 0.688, 0.796, a + 0.019, 0.2, a + 0.131, 0.304, 0.007, 0.015)
            bar(STEEL, 0.681, 0.794, a + 0.037, 0.678, a + 0.147, 0.796, 0.006, 0.015)
        for a in (0.044, 0.903):
            bar(ALLOY, 0.18, 0.92, a, 0.24, a + 0.047, 0.74, 0, 0.074)
    elif pattern == "dock":
        # Two opposing latch lips form an asymmetric service bay.
        for i in range(3):
            a = 0.1 + i * 0.265
            bar(paint, 0.232, 0.58, a, 0.127, a + 0.25, 0.83, 0.052, 0.086)
            bar(seam, 0.54, 0.75, a + 0.041, 0.16, a + 0.091, 0.72, 0.035)
            bar(accent, 0.703, 0.77, a + 0.045, 0.181, a + 0.092, 0.35, 0.012, 0.013)
        bar(STEEL, 0.20, 0.762, 0.093, 0.814, 0.882, 0.901, 0.018, 0.062)
        for a in (0.056, 0.9):
            cap(ALLOY, a, 0.5, 0.054, 0.245, 0.764)
    elif pattern == "sight":
        bar(paint, 0.235, 0.63, 0.156, 0.13, 0.82, 0.862, 0.04, 0.098)
        bar(seam, 0.59, 0.78, 0.201, 0.235, 0.755, 0.697, 0.035, 0.075)
        bar(GLASS, 0.754, 0.85, 0.246, 0.296, 0.614, 0.634, 0.028)
        bar(accent, 0.823, 0.916, 0.281, 0.484, 0.544, 0.566, 0.011, 0.014)
        cap(ALLOY, 0.711, 0.466, 0.103, 0.70, 0.878)
        cap(DISPLAY, 0.711, 0.466, 0.059, 0.863, 0.971)
    else:
        extrusion(
            paint,
            0.223,
            0.793,
            [
                (0.04, 0.218),
                (0.112, 0.090),
                (0.47, 0.090),
                (0.589, 0.898),
                (0.137, 0.898),
                (0.04, 0.714),
            ],
            0.108,
        )
        extrusion(
            paint,
            0.198,
            0.703,
            [
                (0.509, 0.09),
                (0.861, 0.09),
                (0.949, 0.312),
                (0.949, 0.71),
                (0.867, 0.853),
                (0.623, 0.853),
            ],
            0.103,
        )
        bar(accent, 0.73, 0.863, 0.31, 0.162, 0.384, 0.82, 0.093)
        bar(IVORY, 0.734, 0.856, 0.412, 0.162, 0.438, 0.82, 0.093, 0.017)
        for j in range(3):
            a = 0.61 + j * 0.082
            bar(GRAPHITE, 0.68, 0.776, a, 0.301, a + 0.049, 0.680, 0.049, 0.022)
        cap(STEEL, 0.151, 0.506, 0.082, 0.76, 0.91)
        cap(RUBBER, 0.151, 0.506, 0.041, 0.9, 0.962)


def build(m, kind, g):
    if g.segment not in (None, 255):
        return
    style = FINISH[kind]
    rolling = kind in ("Artillery", "ArtilleryT2", "LightningTank") and g.segment is None
    if rolling:
        rollers(m, kind, g)
    if kind == "Base":
        observatory(m, g)
    if kind == "SkobaDrone":
        drone_tracks(m, g)
    # Keep the original painted glacis, characters and lit inscriptions
    # readable. Compact mechanisms live only on nonluminous surfaces.
    split = g.split
    light = {DISPLAY, ENERGY, CORE}
    faces = [(1, 1), (2, 1), (2, -1), (0, -1)]
    if kind in ("Base", "NuclearSilo", "SkobaDrone") or kind.startswith("PowerPlant"):
        faces.append((0, 1))
    for axis, sign in faces:
        if axis == 1 and g.segment is None and split:
            continue
        if (
            axis == 2
            and kind in ("Tank", "Strider", "Spider", "TurretT1", "TurretT2")
            and g.segment is None
        ):
            continue
        if rolling and axis == 2:
            continue
        count = 0
        for rect in regions(g, axis, sign):
            plane, x, y, X, Y = rect
            if (X - x) * (Y - y) < 38 or max(X - x, Y - y) < 8:
                break

            def lit(a, b, plane=plane, sign=sign, axis=axis):
                c = plane - (sign > 0)
                p = (c, a, b) if axis == 0 else (b, c, a) if axis == 1 else (a, b, c)
                return g.cells[p] in light

            if any(lit(i, j) for i in range(x, X, 2) for j in range(y, Y, 2)):
                continue
            if axis == 1 and plane < g.lo[1] + (g.hi[1] - g.lo[1]) * 0.35:
                continue
            if kind == "Base":
                if axis == 1 or y < 12 and axis == 2 or x < 12 and axis == 0:
                    continue
                if count:
                    break
            choice = style
            if count or (axis == 0 and sign < 0 and kind != "Base"):
                choice = (style[0], style[1], style[2], "armour", 1, style[5])
            if kind == "ArtilleryTurretT2" and g.segment is None:
                if count:
                    break
                choice = (IVORY, GRAPHITE, ORANGE, "dock", 1, 15)
            cassette(m, g, choice, axis, sign, rect, (sign < 0) != bool(count % 2))
            count += 1
            if count >= style[4]:
                break


def rollers(m, kind, g):
    """Hub faces for the two historical track registrations, in link space."""
    if kind == "LightningTank":
        centers = (10.5, 19, 32, 44, 56, 69.5, 78.5)
        height, radius = 6.5, 3.27
    else:
        centers = (6.6, 12.5, 19.5, 26.5, 33.5, 40.5, 47.5, 54)
        height, radius = 5.1, 2.38
    for sign in (-1, 1):
        for i, x in enumerate(centers):
            face = g.edge(2, sign, x, height)
            if face is None:
                continue

            def hub(mat, lo, hi, r, count, cut=0.05, *, face=face, sign=sign, x=x):
                a, b = sorted((face + lo * sign, face + hi * sign))
                m.cylinder(mat, 2, a, b, x, height, radius * r, count, cut)

            hub(RUBBER, -0.23, 0.29, 1, 16, 0.09)
            hub(SLATE, 0.213, 0.465, 0.81, 12)
            hub(GRAPHITE, 0.442, 0.598, 0.64, 12)
            hub(COPPER if i in (0, len(centers) - 1) else STEEL, 0.554, 0.769, 0.452, 8)
            hub(ALLOY, 0.716, 0.875, 0.252, 6)
            if kind == "LightningTank":
                for y in (height - 1.42, height + 1.42):
                    a, b = sorted((face + 0.572 * sign, face + 0.81 * sign))
                    m.cylinder(ENERGY, 2, a, b, x, y, 0.24, 8, 0.04)
        # Recessed springs follow the suspension, keeping the wheel faces free.
        for i, (l, r) in enumerate(itertools.pairwise(centers)):
            u = (l + r) / 2
            edge = g.edge(2, sign, u, height + radius + 0.92)
            if edge is None:
                continue
            a, b = sorted((edge - 0.125 * sign, edge + 0.488 * sign))
            y = height + radius + 0.92
            m.extrusion(
                GRAPHITE,
                2,
                a,
                b,
                [
                    (u - 1.9, y - 0.43),
                    (u + 1.58, y - 0.43),
                    (u + 1.91, y + 0.47),
                    (u - 1.39, y + 0.47),
                ],
                0.082,
            )
            a, b = sorted((edge + 0.392 * sign, edge + 0.61 * sign))
            m.box(
                ORANGE if i % 3 == 0 else STEEL,
                (u - 0.82, y - 0.23, a),
                (u + 0.9, y + 0.22, b),
                0.047,
                0.118,
                2,
            )

    # Stepped lower glacis with a framed central insert. The front is +X.
    rect = next(regions(g, 0, 1))
    cassette(m, g, (PLATE, GRAPHITE, ORANGE, "armour", 1, 22), 0, 1, rect, False)


def observatory(m, g):
    """The command building's roof and corner piers, including the radio dais."""
    # The roof has different levels and a free step around the antenna.
    for sign in (-1, 1):
        for z in (21.5, 58.5):
            x = 40 + sign * 17.98
            top = g.top(x, z)
            m.box(
                SLATE,
                (x - 2.37, top - 0.25, z - 2.16),
                (x + 2.37, top + 0.51, z + 2.16),
                0.14,
                0.42,
            )
            m.box(
                IVORY,
                (x - 2.08, top + 0.29, z - 1.69),
                (x + 2.08, top + 0.94, z + 1.69),
                0.118,
                0.38,
            )
            m.box(
                ORANGE,
                (x - 1.41, top + 0.75, z - 0.34),
                (x + 1.41, top + 1.09, z + 0.34),
                0.091,
                0.12,
            )
        for z in (13, 67):
            x = 40 + sign * 26.7
            y = g.top(x, z)
            m.cylinder(GRAPHITE, 1, y - 0.14, y + 0.41, z, x, 4.23, 8, 0.068)
            m.cylinder(STEEL, 1, y + 0.253, y + 0.65, z, x, 3.74, 12, 0.09)
            m.cylinder(SLATE, 1, y + 0.49, y + 0.78, z, x, 2.96, 12, 0.061)
            for i in range(-2, 3):
                w = 1.86 - 0.12 * i * i
                m.box(
                    ALLOY,
                    (x + i * 0.81 - 0.21, y + 0.646, z - w),
                    (x + i * 0.81 + 0.21, y + 0.987, z + w),
                    0.07,
                    0.08,
                )
            for s in (-1, 1):
                m.box(
                    DISPLAY,
                    (x - 0.7, y + 0.4, z + s * 3.4 - 0.15),
                    (x + 0.7, y + 0.879, z + s * 3.4 + 0.15),
                    0.049,
                    0.101,
                )
        # Split pressure columns on each side of the glass.
        for face in (-1, 1):
            z = 40 + face * 26.7
            x = 40 + sign * 33
            a, b = sorted((x - sign * 0.34, x + sign * 0.82))
            m.box(SLATE, (a, 9, z - 2.62), (b, 35, z + 2.62), 0.208, 0.846, 0)
            a, b = sorted((x + sign * 0.663, x + sign * 1.23))
            m.box(IVORY, (a, 10, z - 1.78), (b, 19, z + 1.78), 0.128, 0.627, 0)
            m.box(GRAPHITE, (a, 19.1, z - 1.04), (b, 34, z + 1.04), 0.081, 0.451, 0)
            a, b = sorted((x + sign * 1.024, x + sign * 1.57))
            m.box(DISPLAY, (a, 22, z - 0.32), (b, 30, z + 0.32), 0.077, 0.175, 0)
    # Access strip and bays at the actual pedestrian-height apron.
    for axis in (0, 2):
        for sign in (-1, 1):
            d = g.edge(axis, sign, 9, 40) if axis == 0 else g.edge(axis, sign, 40, 9)
            if d is None:
                continue
            for i in (-1, 1):
                centre = 40 + i * 18
                for j in range(3):
                    a, b = sorted((d - 0.2 * sign, d + 0.77 * sign))
                    u = centre + j * 1.43
                    if axis == 0:
                        lo, hi = (a, 7.36, u), (b, 14.23, u + 0.86)
                    else:
                        lo, hi = (u, 7.36, a), (u + 0.86, 14.23, b)
                    m.box(ORANGE if j == 2 else GRAPHITE, lo, hi, 0.12, 0.143, axis)


def drone_tracks(m, g):
    for z in (7, 55):
        for x in (9, 33, 57, 81, 105, 121):
            y = g.top(x, z)
            if y is None:
                continue
            m.box(
                GRAPHITE,
                (x - 3.52, y - 0.25, z - 1.83),
                (x + 3.46, y + 0.276, z + 1.83),
                0.071,
                0.55,
            )
            m.box(
                ORANGE, (x + 1.2, y + 0.178, z - 1.39), (x + 2.55, y + 0.73, z + 1.39), 0.072, 0.19
            )
            m.cylinder(ALLOY, 1, y + 0.206, y + 0.638, z, x - 1, 1.42, 10, 0.057)
            m.cylinder(GLASS, 1, y + 0.51, y + 0.83, z, x - 1, 1.12, 12, 0.082)
            m.cylinder(DISPLAY, 1, y + 0.74, y + 0.94, z, x - 1, 0.69, 10, 0.039)
