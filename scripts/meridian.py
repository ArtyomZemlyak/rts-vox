"""Build the editable Meridian GLB, in metres, from ImageGen orthographics.

This is the art source for one rover. It only knows surfaces, mechanical groups
and materials. For the independent physics / game export see mesh_to_studio.py.
The measurements here are in decimetres until the final glTF conversion.
"""

import itertools
import json
import runpy
import struct
from collections import defaultdict
from math import cos, hypot, pi, sin, sqrt
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ART = ROOT / "data/asset-studio/meridian"
(
    PLATE,
    GRAPHITE,
    OPTIC,
    RUBBER,
    CORE,
    STEEL,
    ENERGY,
    IVORY,
    ORANGE,
    COPPER,
    GLASS,
    DISPLAY,
    ALLOY,
    SLATE,
) = range(1, 15)
# The tags are the existing rts-vox finishes, including the team-colour channel.
PALETTE = [
    ("Team", "22556e", 0.38, 0.44),
    ("Graphite", "30343a", 0.35, 0.63),
    ("Lens", "e0ebf0", 0.14, 0.26),
    ("Rubber", "1a1b1e", 0.84, 0.03),
    ("Core", "ffd534", 0.27, 0.04),
    ("Steel", "85888e", 0.4, 0.76),
    ("Energy", "15e0b3", 0.26, 0.04),
    ("Ivory", "e0ceba", 0.46, 0.52),
    ("Enamel", "ff710e", 0.33, 0.3),
    ("Copper", "d7642b", 0.36, 0.75),
    ("Glass", "114e6a", 0.17, 0.2),
    ("Display", "39d1fc", 0.2, 0.08),
    ("Alloy", "c4cbd0", 0.31, 0.75),
    ("Slate", "495965", 0.51, 0.42),
]


def sub(a, b):
    return tuple(x - y for x, y in zip(a, b))


def dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def normal(p, q, r):
    a, b = sub(q, p), sub(r, p)
    n = [a[j] * b[k] - a[k] * b[j] for j, k in [(1, 2), (2, 0), (0, 1)]]
    d = sqrt(dot(n, n))
    assert d > 1e-8, (p, q, r)
    return tuple(v / d for v in n)


def rect(x0, y0, x1, y1, cut=0):
    if not cut:
        return [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
    c = min(cut, (x1 - x0) * 0.44, (y1 - y0) * 0.44)
    return [
        (x0 + c, y0),
        (x1 - c, y0),
        (x1, y0 + c),
        (x1, y1 - c),
        (x1 - c, y1),
        (x0 + c, y1),
        (x0, y1 - c),
        (x0, y0 + c),
    ]


class Model:
    def __init__(self):
        self.parts = defaultdict(list)
        self.rigid = "Deck"
        self.role = 1

    def add(self, mat, faces, label):
        # Check closed outward convex solids in continuous object space.
        points = [p for f in faces for p in f]
        mid = tuple(sum(c) / len(c) for c in zip(*points))
        ordered = []
        for face in faces:
            n = normal(*face[:3])
            if dot(n, sub(mid, face[0])) > 0:
                face = face[::-1]
                n = tuple(-x for x in n)
            assert all(dot(n, sub(p, face[0])) < 1e-5 for p in points), label
            ordered.append((face, n))
        self.parts[self.rigid, mat, self.role].append(ordered)

    def extrusion(self, mat, axis, low, high, outline, bevel=0, label="panel"):
        # The profile is in cyclic coordinates. Axis Y uses (z,x).
        assert high > low + 1e-6
        mx, my = (sum(seq) / len(seq) for seq in zip(*outline))
        wx = max(abs(x - mx) for x, y in outline)
        wy = max(abs(y - my) for x, y in outline)
        # Orient every profile counter-clockwise before offsetting its edges.
        if sum(a[0] * b[1] - a[1] * b[0] for a, b in zip(outline, outline[1:] + outline[:1])) < 0:
            outline = outline[::-1]

        def ring(depth, shrink):
            verts = []
            for i, (x, y) in enumerate(outline):

                def edge(a, b):
                    u, v = sub(b, a)
                    f = hypot(u, v)
                    return -v / f, u / f

                a = edge(outline[i - 1], (x, y))
                b = edge((x, y), outline[(i + 1) % len(outline)])
                scale = shrink / (1 + dot(a, b))
                v = [depth, x + (a[0] + b[0]) * scale, y + (a[1] + b[1]) * scale]
                verts.append(tuple(v[-axis:] + v[:-axis]) if axis else tuple(v))
            return verts

        c = min(
            bevel,
            (high - low) * 0.38,
            wx * 0.32,
            wy * 0.32,
            min(hypot(*sub(a, b)) for a, b in zip(outline, outline[1:] + outline[:1])) * 0.58,
        )
        sections = (
            [(low, c), (low + c, 0), (high - c, 0), (high, c)] if c else [(low, 0), (high, 0)]
        )
        rings = [ring(*s) for s in sections]
        faces = [rings[0], rings[-1]]
        for r, s in itertools.pairwise(rings):
            for i in range(len(r)):
                face = [r[i - 1], r[i], s[i], s[i - 1]]
                faces.append(face)
        self.add(mat, faces, label)

    def box(self, mat, lo, hi, bevel=0, cut=0, axis=1, label="panel"):
        a, b = (axis + 1) % 3, (axis + 2) % 3
        self.extrusion(
            mat, axis, lo[axis], hi[axis], rect(lo[a], lo[b], hi[a], hi[b], cut), bevel, label
        )

    def cylinder(self, mat, axis, lo, hi, x, y, r, sides=12, bevel=0, label="rotor"):
        self.extrusion(
            mat,
            axis,
            lo,
            hi,
            [
                (x + r * cos((i + 0.5) * 2 * pi / sides), y + r * sin((i + 0.5) * 2 * pi / sides))
                for i in range(sides)
            ],
            bevel,
            label,
        )

    def bolt(self, axis, surface, sign, x, y, r=0.14, mat=ALLOY):
        a, b = sorted((surface - sign * 0.024, surface + sign * r * 0.62))
        self.cylinder(mat, axis, a, b, x, y, r, 6, label="bolt")

    def tube(self, mat, p, q, radius, sides=8):
        d = sub(q, p)
        i = min(range(3), key=lambda k: abs(d[k]))
        u = normal(p, q, tuple(x + int(k == i) for k, x in enumerate(p)))
        v = normal((0, 0, 0), d, u)

        def end(origin):
            return [
                tuple(x + radius * (a * cos(t) + b * sin(t)) for x, a, b in zip(origin, u, v))
                for t in (j * 2 * pi / sides for j in range(sides))
            ]

        a, b = end(p), end(q)
        self.add(mat, [a, b] + [[a[i - 1], a[i], b[i], b[i - 1]] for i in range(sides)], "conduit")

    def arc(self, mat, x, y, z0, z1, inner, outer, a, b, bevel=0):
        self.extrusion(
            mat,
            2,
            z0,
            z1,
            [
                (x + r * cos(t), y + r * sin(t))
                for t, r in ((a, inner), (a, outer), (b, outer), (b, inner))
            ],
            bevel,
            "arc",
        )


def trace():
    """Recover wheel stations, the open arch and the livery from the side view.

    Use a fixed registration of this sheet so a missing / different input
    fails, instead of silently turning into a procedurally coloured default.
    """
    rgb = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))["read_rgb"](
        ART / "meridian.png", 700
    )

    def span(y, a, b, orange=False):
        vals = []
        for x in range(a, b):
            r, g, blue = rgb[700 * y + x]
            if orange:
                on = r > 195 and 65 < g < 153 and blue < 55
            else:
                on = not (r > 160 and blue > 130 and g < 75 and r + blue > 380)
            if on:
                vals.append(x)
        if len(vals) < 4:
            raise ValueError(f"no reference silhouette at row {y}")
        return min(vals), max(vals) + 1

    rear, front = [span(250, *r) for r in [(320, 465), (548, 690)]]
    axle = (sum(rear) / 2, sum(front) / 2)
    if not 210 < axle[1] - axle[0] < 235:
        raise ValueError("unexpected registration of the two axles")
    x = lambda i: (i - axle[0]) * 48 / (axle[1] - axle[0]) + 14
    y = lambda i: 14 + (250 - i) * 0.202
    left, right = span(120, 380, 455), span(120, 550, 630)
    outer, inner = (x(right[1]) - x(left[0])) / 2, (x(right[0]) - x(left[1])) / 2
    cx = (x(left[0]) + x(right[1])) / 2
    stripe = [span(row, 475, 600, True) for row in (171, 185, 199)]
    stripe_top = [span(row, 475, 600, True) for row in range(167, 180)]
    top = min(i + 167 for i, s in enumerate(stripe_top) if s[1] - s[0] > 56)
    bottom = max(i + 167 for i, s in enumerate(stripe_top) if s[1] - s[0] > 56)
    dy = (stripe[1][1] - stripe[2][1]) / 14
    mark = [
        (x(stripe[2][0] - 2), y(201)),
        (x(stripe[2][1] - 2), y(201)),
        (x(stripe[1][1] + dy * (185 - bottom)), y(bottom)),
        (x(stripe[0][1]), y(bottom)),
        (x(stripe[0][1]), y(top)),
        (x(stripe[0][0] + dy * (171 - top)), y(top)),
    ]
    return cx, y(120), inner, outer, mark


def wheels(m, bearing=0):
    # The outer drums, rims, spokes, hubs and fasteners turn as a unit.
    for index in range(4):
        m.rigid = ["Aft.L", "Fore.L", "Aft.R", "Fore.R"][index]
        x, y = (62 if index & 1 else 14), 14
        z = (lambda d: 56 - d) if index >= 2 else (lambda d: d)

        def depth(a, b, z=z):
            return sorted((z(a), z(b)))

        def hub(mat, a, b, r, n=16, c=0, x=x, y=y):
            m.cylinder(mat, 2, *depth(a, b), x, y, r, n, c)

        hub(GRAPHITE, 0.56, 8, 4.21, 20, 0.25)
        hub(IVORY, 0.29, 0.86, 3.8, 20, 0.12)
        hub(STEEL, 0.16, 0.34, 2.77)
        hub(GLASS, 0.12, 0.17, 2.21)
        hub(DISPLAY, 0.095, 0.15, 1.76)
        hub(GRAPHITE, 0.04, 0.11, 1.44, 12)
        for i in range(6):
            a = pi * 0.5 + i * pi / 3 + bearing
            # Recessed spokes between the two rims. There is real air in between.
            m.extrusion(
                SLATE,
                2,
                *depth(1.35, 6.65),
                [
                    (x + r * cos(a) - u * sin(a), y + r * sin(a) + u * cos(a))
                    for r, u in [(2.6, -1.45), (10.7, -1.12), (10.7, 1.12), (2.6, 1.45)]
                ],
                0.18,
            )
            for radius, surface, r, mat in [(3.3, 0.29, 0.265, COPPER), (9.82, 0.48, 0.41, ORANGE)]:
                m.bolt(
                    2,
                    z(surface),
                    1 if index >= 2 else -1,
                    x + radius * cos(a),
                    y + radius * sin(a),
                    r,
                    mat,
                )
        # One solid rubber ring and separate staggered blocks on its crown.
        n = 30
        for i in range(n):
            a, b = (i - 0.5) * 2 * pi / n, (i + 0.5) * 2 * pi / n
            m.arc(RUBBER, x, y, *depth(0.55, 7.45), 9.78, 13.43, a, b)
            m.arc(GRAPHITE, x, y, *depth(0.48, 1.1), 9.45, 10.38, a, b)
            m.arc(
                RUBBER if i % 5 else GRAPHITE,
                x,
                y,
                *depth(0.075, 7.925),
                12.09,
                14,
                a + 0.013,
                b - 0.013,
            )
            if i % 2 == 0:
                m.arc(
                    SLATE if i % 5 == 0 else GRAPHITE,
                    x,
                    y,
                    *depth(0.38, 2.38),
                    13.82,
                    14.01,
                    a + 0.055,
                    b - 0.049,
                )
    m.rigid = "Deck"


def ring(m, profile, *, carrier_y=None):
    cx, cy, r0, r1, _ = profile
    # Longitudinal arches, from two parallel structural ribs. Constrain the crown
    # to the vehicle loading gauge while preserving the measured opening.
    r1 = min(r1, 59.14 - cy)
    print(f"arch centre {cx:.2f} {cy:.2f}, radii {r0:.2f} {r1:.2f} dm")
    for far in [False, True]:
        z = (lambda d: 56 - d) if far else (lambda d: d)

        def depth(a, b, z=z):
            return sorted((z(a), z(b)))

        for i in range(24):
            a, b = i * pi / 24, (i + 1) * pi / 24
            glow = DISPLAY if 8 <= i < 16 else STEEL
            for mat, za, zb, inner, outer, gap in [
                (GRAPHITE, 12.05, 18.95, r0, r1 - 0.75, 0),
                (glow, 11.86, 16.75, r0 - 0.09, r0 + 0.62, 0.003),
                (IVORY, 11.62, 19.38, r0 + 2.38, r1, 0.004),
            ]:
                m.arc(mat, cx, cy, *depth(za, zb), inner, outer, a + gap, b - gap)
            if i % 3 == 1:
                m.arc(
                    GRAPHITE, cx, cy, *depth(11.50, 11.75), r0 + 3.16, r1 - 0.83, a + 0.01, b - 0.01
                )
                m.arc(SLATE, cx, cy, *depth(13, 18), r1 - 0.12, r1 + 0.06, a + 0.018, b - 0.018)
            elif i % 3 == 0:
                t = (a + b) / 2
                for r in [r0 + 2.97, r1 - 0.58]:
                    m.bolt(
                        2,
                        z(11.62),
                        1 if far else -1,
                        cx + cos(t) * r,
                        cy + sin(t) * r,
                        0.16,
                        COPPER,
                    )
        for sign in (-1, 1):
            lo, hi = sorted([cx + sign * r0, cx + sign * r1])
            # A rotating cage seats on its own turntable, never halfway
            # through the deck. Preserve the fixed feet of the study rover.
            shoe = (31.42, 36.75) if carrier_y is None else (carrier_y + 0.10, carrier_y + 2.55)
            foot = 34 if carrier_y is None else carrier_y + 0.95
            m.box(
                GRAPHITE,
                (lo - 1, shoe[0], z(20) if far else 11.1),
                (hi + 1, shoe[1], z(11.1) if far else 20),
                0.31,
                0.86,
            )
            m.extrusion(
                IVORY,
                2,
                *depth(11.35, 19.8),
                [(lo, foot), (hi, foot), (hi, cy + 0.12), (lo, cy + 0.12)],
                0.2,
            )
            m.extrusion(
                PLATE,
                2,
                *depth(11.23, 11.65),
                rect(lo + 0.42, foot + 0.67, hi - 0.42, foot + 2.03, 0.22),
            )
    # Crown tie with a luminous transverse instrument strip.
    m.box(GRAPHITE, (cx - 2.37, cy + r1 - 3.72, 18.5), (cx + 2.37, cy + r1 - 0.8, 37.5), 0.19, 0.55)
    m.box(IVORY, (cx - 2.85, cy + r1 - 1.6, 10.9), (cx + 2.85, cy + r1 + 0.73, 45.1), 0.29, 0.49)
    for z in [12.4, 22, 32.8]:
        m.box(GLASS, (cx - 1.04, cy + r1 + 0.70, z), (cx + 1.04, cy + r1 + 0.77, z + 8.25), 0, 0.22)
        m.box(DISPLAY, (cx - 0.52, cy + r1 + 0.76, z + 0.58), (cx + 0.52, cy + r1 + 0.8, z + 7.7))


def chassis(m, profile):
    # A thin floor, access panels, two bulkheads and a roof around the air bay.
    mark = profile[-1]
    m.box(STEEL, (12, 19, 12), (62, 21, 44), 0.17, 0.92)
    m.box(GRAPHITE, (16.1, 30.9, 11.1), (60, 33, 44.9), 0.24, 0.8)
    for x in (17.7, 54):
        m.box(ALLOY, (x, 20.86, 12), (x + 2.05, 31.25, 44), 0.17)
        m.box(GRAPHITE, (x - 0.1, 21.6, 15), (x + 2.14, 30.4, 41), 0.14, 0.42, axis=0)
    # Longitudinal lower energy compartment. Visible through side service slots.
    m.box(GRAPHITE, (24, 12.12, 12), (50, 14.4, 44), 0.3, 1)
    for x in (24, 46.6):
        m.box(SLATE, (x, 14.04, 12), (x + 3.4, 19.5, 44), 0.21)
    for z in (16.5, 24.3, 31.7, 39.5):
        m.cylinder(GLASS, 0, 26.8, 47, 16.9, z, 2.52, 10)
        m.cylinder(DISPLAY, 0, 29, 44.9, 16.9, z, 2.58, 10)
        for x in (27.5, 32.4, 36.8, 41.2, 45.6):
            m.cylinder(STEEL, 0, x, x + 0.6, 16.9, z, 2.75, 10)
    # Fore and aft modules, behind the housing and connected to the lower pan.
    m.box(SLATE, (3, 19, 12), (18.2, 21.2, 44), 0.24, 0.95)
    m.box(STEEL, (56, 19, 12), (68.2, 21.2, 44), 0.17, 1.26)
    m.box(GRAPHITE, (2.16, 20, 12), (4.36, 31.2, 44), 0.21, 1, axis=0)
    m.role = 3
    for z in (17, 26, 35):
        m.cylinder(STEEL, 2, z - 3.68, z + 4.25, 10.43, 26.29, 5.64, 12, 0.23)
    m.role = 1
    for z in (13.7, 22.58, 31.32, 39):
        m.cylinder(COPPER, 2, z, z + 0.43, 10.43, 26.29, 5.86, 12)
        m.cylinder(GRAPHITE, 2, z + 0.43, z + 1.01, 10.43, 26.29, 5.89, 12)
    m.box(COPPER, (8, 17.92, 24), (16, 19.1, 32))
    m.role = 2
    m.box(CORE, (10, 14, 26), (14, 18, 30))
    m.role = 1
    m.box(SLATE, (7.7, 12.84, 22.1), (16.3, 14.02, 33.9), 0.13)
    for z in (22.1, 30):
        m.box(STEEL, (7.6, 14, z), (16.4, 18.96, z + 3.9))
    # Front service well with lens assembly and a tapered nose.
    m.extrusion(
        GRAPHITE,
        2,
        12.03,
        43.97,
        [(60.24, 21), (68, 19.64), (74, 24.3), (74, 27.7), (61, 30.2)],
        0.2,
    )
    m.extrusion(
        IVORY,
        2,
        11.75,
        44.25,
        [(56, 28.46), (74.9, 26.35), (75.5, 28.62), (67, 32.28), (56, 33.3)],
        0.31,
    )
    m.extrusion(IVORY, 2, 12.43, 43.57, [(56, 32), (67.35, 31.5), (63.9, 33.52), (56, 33.52)])
    m.role = 5
    m.extrusion(
        GLASS, 2, 11.31, 44.69, [(63.52, 27), (74.21, 24.41), (75.78, 26.66), (64.6, 29.24)], 0.21
    )
    m.role = 1
    m.extrusion(
        DISPLAY, 2, 11.28, 44.72, [(66, 27.31), (75.38, 25.25), (75.85, 26.04), (66, 28.17)]
    )
    m.box(IVORY, (4, 30.93, 11.75), (18.2, 33.35, 44.25), 0.29, 1.07)
    m.box(IVORY, (19.9, 32.7, 19.22), (55.2, 33.35, 36.78), 0.14, 0.49)
    m.box(ORANGE, (7, 33.31, 25), (63.42, 33.57, 31), 0.075, 0.55)
    for x in [9.58, 48]:
        m.box(GRAPHITE, (x - 0.34, 33.55, 24.06), (x + 6.6, 33.79, 31.94), 0.07, 0.42)
        for j in range(6):
            m.box(STEEL, (x + 0.45 + j, 33.75, 24.85), (x + 0.79 + j, 33.92, 31.15))
    for far in [False, True]:
        z = (lambda d: 56 - d) if far else (lambda d: d)

        def depth(a, b, z=z):
            return sorted((z(a), z(b)))

        def panel(mat, a, b, points, c=0):
            m.extrusion(mat, 2, *depth(a, b), points, c)

        # Chamfered side armour shields the bulkheads without filling the bay.
        panel(
            SLATE,
            10.18,
            12.17,
            [
                (2, 22),
                (8, 19.3),
                (61, 19.3),
                (69, 21.4),
                (69, 26.3),
                (57, 32.4),
                (7, 32.4),
                (2, 29.2),
            ],
            0.32,
        )
        panel(
            IVORY,
            9.79,
            10.5,
            [
                (17.1, 27.75),
                (24, 21.04),
                (50.2, 21.04),
                (57.25, 27.35),
                (57.25, 31.5),
                (17.1, 31.5),
            ],
            0.15,
        )
        panel(
            IVORY,
            9.71,
            10.49,
            [(4.4, 26.75), (16.52, 26.75), (16.52, 31.5), (7.38, 31.5), (4.4, 29)],
            0.12,
        )
        panel(
            IVORY,
            9.76,
            10.45,
            [(57.65, 27.36), (70.65, 25.75), (68.6, 28.7), (60.13, 31.5), (57.65, 31.5)],
            0.13,
        )
        for shape in [[mark[0], mark[1], mark[2], mark[5]], [mark[5], mark[2], mark[3], mark[4]]]:
            panel(ORANGE, 9.69, 9.81, shape)
        panel(GRAPHITE, 9.66, 9.83, rect(23.4, 26.78, 30.0, 30.57, 0.57))
        for y in (27.32, 28.52, 29.72):
            panel(STEEL, 9.56, 9.75, rect(24.07, y, 29.32, y + 0.32))
        for x in (21.71, 31.45, 52.92, 55.55):
            for y in (26.2, 30.68):
                if x == 55.55 and y < 27:
                    continue
                m.bolt(2, z(9.79), 1 if far else -1, x, y, 0.215, GRAPHITE)
        panel(PLATE, 9.41, 10.38, rect(5.47, 23, 13.43, 29.94, 0.76), 0.2)
        for y in (24, 27):
            panel(GRAPHITE, 9.08, 9.53, rect(6.39, y, 12.42, y + 1.94, 0.44))
            panel(DISPLAY, 8.94, 9.12, rect(7.21, y + 0.52, 11.7, y + 1.38, 0.22))
        # Fixed axle ends meet the inner bearing faces. Wheel drums stay separate.
        for x in (14, 62):
            m.cylinder(STEEL, 2, *depth(8, 21.23), x, 14, 2.55, 12, 0.19)
            m.tube(SLATE, (x, 14, z(17)), (x + (-5 if x < 38 else 5), 24, z(20)), 2.35)
            m.tube(COPPER, (x, 14, z(11)), (x, 23, z(14)), 1.08)
            m.cylinder(GRAPHITE, 2, *depth(8.13, 10.33), x, 14, 3.55, 12, 0.2)
        # Service conduits visible beside, through, and under the wheel rims.
        for a, b in [
            [(11.9, 21.55), (18, 21.55)],
            [(18, 21.55), (24, 16.33)],
            [(24, 16.33), (29, 16.33)],
            [(44.8, 16.33), (50.1, 16.33)],
            [(50.1, 16.33), (56.74, 22.14)],
        ]:
            m.tube(COPPER, (*a, z(9.38)), (*b, z(9.38)), 0.64)
        for x in (24.3, 46.51):
            panel(STEEL, 9.72, 12.42, rect(x, 13.05, x + 2.69, 19.63, 0.43), 0.22)
        panel(GRAPHITE, 10.62, 14.35, rect(26.47, 13.37, 47.12, 19.33, 0.68), 0.26)
        panel(GLASS, 10.47, 10.9, rect(28.52, 14.49, 45.55, 18.23, 0.57))
        panel(DISPLAY, 10.38, 10.59, rect(29.42, 15.46, 44.8, 17.41, 0.4))
        for x in (31.7, 36.8, 41.9):
            panel(STEEL, 10.06, 10.71, rect(x, 14.18, x + 0.49, 18.42))
        # Railings on the deck and ribs inside the hollow bay.
        for x in (5.66, 25.9, 36.38):
            points = [
                (x, 33.15, z(14)),
                (x + 1.53, 35, z(14)),
                (x + 7.13, 35, z(14)),
                (x + 8.66, 33.15, z(14)),
            ]
            for p, q in itertools.pairwise(points):
                m.tube(COPPER, p, q, 0.33)
        for x in (26.7, 36.0, 45.3):
            panel(STEEL, 11.92, 13.36, rect(x, 20.87, x + 1.44, 31.3, 0.22))
            panel(GRAPHITE, 12.36, 15, rect(x, 21, x + 1.44, 23.5, 0.22))

    # Recessed intake on the sloping nose. All of these panels follow the
    # actual hood, including the tapered vertical edge of the light bar.
    def hood(mat, x0, x1, z0, z1, lift=0, depth=0.17):
        def height(x):
            return 32.28 - (x - 67) * 3.66 / 8.5 + lift

        m.extrusion(
            mat,
            2,
            z0,
            z1,
            [
                (x0, height(x0) - 0.025),
                (x1, height(x1) - 0.025),
                (x1, height(x1) + depth),
                (x0, height(x0) + depth),
            ],
        )

    hood(GRAPHITE, 67.48, 74.9, 22.58, 33.42, depth=0.24)
    hood(ORANGE, 67.8, 69.3, 25.04, 30.96, 0.21)
    for i in range(6):
        x = 70.0 + i * 0.76
        hood(STEEL, x, x + 0.28, 23.13, 32.87, 0.22, 0.19)
    for far in [False, True]:
        z = (lambda d: 56 - d) if far else (lambda d: d)

        def depth(a, b, z=z):
            return sorted((z(a), z(b)))

        hood(SLATE, 67.28, 74.98, *depth(12.66, 13.07))
        hood(GRAPHITE, 67.49, 71.38, *depth(15.27, 20.54), depth=0.31)
        hood(GLASS, 67.53, 70.67, *depth(15.77, 20.04), 0.27, 0.14)
        hood(DISPLAY, 69.91, 70.24, *depth(16.16, 19.65), 0.4, 0.07)
        hood(ORANGE, 73.43, 74.78, *depth(14.03, 18.72))
        for x in (68.1, 74.15):
            m.bolt(1, 32.28 - (x - 67) * 3.66 / 8.5 + 0.015, 1, z(21.54), x, 0.22, GRAPHITE)
        m.extrusion(
            ALLOY,
            2,
            *depth(10.73, 11.86),
            [(63.21, 29.3), (73.23, 26.99), (73.82, 28.28), (65, 31.25)],
            0.16,
        )
        m.extrusion(
            GLASS,
            2,
            *depth(10.56, 11.9),
            [(62.75, 27.04), (73.34, 24.76), (74, 26.58), (63.53, 28.84)],
            0.15,
        )
        m.extrusion(
            DISPLAY,
            2,
            *depth(10.47, 10.64),
            [(64.16, 27.45), (73.03, 25.57), (73.27, 26.16), (64.44, 28.12)],
        )
        # Split the long top surfaces with service insets, collars and ties.
        m.box(
            SLATE,
            (58.15, 33.47, z(22.8) if far else 15.2),
            (62.84, 33.78, z(15.2) if far else 22.8),
            0.07,
            0.6,
        )
        for x in (58.75, 59.95, 61.15):
            m.box(
                GRAPHITE,
                (x, 33.73, z(22.3) if far else 15.7),
                (x + 0.4, 33.93, z(15.7) if far else 22.3),
            )
        for x in (29.3, 38.67, 45.4):
            m.box(
                SLATE,
                (x, 33.29, z(24.7) if far else 19.47),
                (x + 0.175, 33.4, z(19.47) if far else 24.7),
            )
        for x in (10.35, 61.87):
            # Paired scale marks on the two service covers.
            for k in range(3):
                m.extrusion(
                    ORANGE,
                    2,
                    *depth(9.59 if x < 12 else 9.62, 9.79),
                    rect(x + 0.89 * k, 29.98, x + 0.41 + 0.89 * k, 30.96),
                )
        # Underslung motor guards, visible front-on.
        m.extrusion(
            SLATE,
            2,
            *depth(14.92, 18.78),
            [(60.1, 13.22), (64.56, 13.32), (69.44, 20.11), (66.38, 22.88), (60.1, 16.3)],
            0.19,
        )
        m.tube(STEEL, (63, 14, z(13)), (67.19, 20.32, z(13)), 0.84)
        m.tube(COPPER, (64.94, 16.98, z(13)), (66.76, 19.72, z(13)), 1.09)
    m.box(GRAPHITE, (67.2, 17.85, 20.1), (70.38, 22.3, 35.9), 0.29, 0.87, axis=0)
    for z in (21.5, 23.6, 25.7, 27.8, 29.9, 32, 34.1):
        m.box(STEEL, (70.33, 18.6, z), (70.63, 21.32, z + 0.46))
    # Recessed rear cooling fins.
    m.box(GRAPHITE, (1.2, 21.38, 16), (2.31, 30.18, 40), 0.22, 0.47, axis=0)
    for i in range(8):
        m.box(ALLOY, (0.82, 21.75, 17 + i * 2.83), (1.45, 29.67, 18 + i * 2.83))


def glb(
    m,
    path,
    *,
    title="Меридиан",
    callsign="МРД",
    generator="RTS Vox / Meridian",
    palette=PALETTE,
    registration=None,
    studio=None,
):
    """Export a standard flat-shaded indexed glTF 2.0. Extras mark solid
    boundaries (triangle index offsets) and the existing gameplay roles.
    No external buffers, extensions or custom vertices are required to view it.
    """
    stream = bytearray()
    views, accessors, meshes, nodes, materials = [], [], [], [], []

    def buffer(rows, indices=False):
        start = len(stream)
        pack = struct.Struct("<I" if indices else "<fff").pack
        for row in rows:
            stream.extend(pack(*row))
        desc = {
            "bufferView": len(views),
            "componentType": 5125 if indices else 5126,
            "count": len(rows),
            "type": "SCALAR" if indices else "VEC3",
        }
        if not indices:
            # Bounds refer to the actual packed float32 data.
            column = list(zip(*struct.iter_unpack("<fff", stream[start:])))
            desc.update(min=list(map(min, column)), max=list(map(max, column)))
        views.append(
            {
                "buffer": 0,
                "byteOffset": start,
                "byteLength": len(stream) - start,
                "target": 34963 if indices else 34962,
            }
        )
        accessors.append(desc)
        return len(accessors) - 1

    used = {key[1] & 15 for key in m.parts}
    slots = {}
    for i, (name, code, rough, metal) in enumerate(palette, 1):
        if i not in used:
            continue
        slots[i] = len(materials)
        rgb = [(x / 255) ** 2.2 for x in bytes.fromhex(code)]
        materials.append(
            {
                "name": name,
                "extras": {"finish": i},
                "pbrMetallicRoughness": {
                    "baseColorFactor": [*rgb, 1],
                    "metallicFactor": metal,
                    "roughnessFactor": rough,
                },
                "emissiveFactor": rgb if i in (CORE, DISPLAY, ENERGY) else [0] * 3,
            }
        )
    total, solids = 0, 0
    for rigid in dict.fromkeys(k[0] for k in m.parts):
        primitives = []
        for (group, mat, role), pieces in m.parts.items():
            if group != rigid:
                continue
            positions, normals, indices, ends = [], [], [], []
            for piece in pieces:
                for points, n in piece:
                    base = len(positions)
                    for p in points:
                        positions.append(tuple(round(v * 0.1, 6) for v in p))
                        normals.append(n)
                    for i in range(1, len(points) - 1):
                        indices.extend([(base,), (base + i,), (base + i + 1,)])
                ends.append(len(indices))
            total += len(indices) // 3
            solids += len(pieces)
            primitives.append(
                {
                    "attributes": {"POSITION": buffer(positions), "NORMAL": buffer(normals)},
                    "indices": buffer(indices, True),
                    "material": slots[mat & 15],
                    "extras": {"role": role, "ends": ends},
                }
            )
            if mat > 15:
                primitives[-1]["extras"]["stamp"] = mat >> 4
        nodes.append({"name": rigid, "mesh": len(meshes)})
        if registration is not None:
            nodes[-1]["matrix"] = registration["frames"][rigid]
        meshes.append({"name": rigid, "primitives": primitives})
    doc = {
        "asset": {
            "version": "2.0",
            "generator": generator,
            "extras": {"title": title, "callsign": callsign},
        },
        "scene": 0,
        "scenes": [{"nodes": list(range(len(nodes)))}],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "buffers": [{"byteLength": len(stream)}],
        "bufferViews": views,
        "accessors": accessors,
    }
    if studio is not None:
        doc["asset"]["extras"]["studio"] = studio
    if registration is not None:
        doc["asset"]["extras"]["registration"] = registration
    if palette is not PALETTE:
        # Keep the material channel IDs (including team tint), with the
        # hand-off colour samples embedded in the same self-contained GLB.
        doc["asset"]["extras"]["paint"] = [color for _, color, _, _ in palette]
    meta = json.dumps(doc, ensure_ascii=True, separators=(",", ":")).encode("ascii")
    meta += b" " * (-len(meta) % 4)
    header = struct.pack("<4sIIII", b"glTF", 2, 28 + len(meta) + len(stream), len(meta), 0x4E4F534A)
    path.write_bytes(header + meta + struct.pack("<I4s", len(stream), b"BIN\0") + stream)
    if registration is None:
        print(f"{path.name}: {len(nodes)} rigid meshes, {solids} convex solids, {total} triangles")


def generate(path):
    profile = trace()
    model = Model()
    ring(model, profile)
    chassis(model, profile)
    wheels(model, 8 * pi / 180)
    glb(model, path)


if __name__ == "__main__":
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ART / "meridian.glb")
    dest = parser.parse_args().out
    dest.parent.mkdir(parents=True, exist_ok=True)
    generate(dest)
