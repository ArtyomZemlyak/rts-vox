"""Measure registered Nano Banana projections, build rigid GLBs and cut real cells.

The two recipes interpret designed assemblies and materials. The image data
sets the actual loft sections, paint, upper relief and internal clearances;
unmatched sheets fail rather than being replaced with a stock shape.
All design coordinates are decimetres (one simulation world cell).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import runpy
from itertools import pairwise
from math import cos, hypot, pi, radians, sin
from pathlib import Path
from statistics import median

import mesh_to_studio as mesh
from meridian import (
    ALLOY,
    COPPER,
    CORE,
    DISPLAY,
    ENERGY,
    GLASS,
    GRAPHITE,
    IVORY,
    OPTIC,
    ORANGE,
    PALETTE,
    PLATE,
    ROOT,
    RUBBER,
    SLATE,
    STEEL,
    Model,
    glb,
    normal,
    sub,
)
from studio_silhouette import audit

COAT = 15
N = 950
ART = ROOT / "data/asset-studio"
READ = runpy.run_path(str(ROOT / "scripts/asset-studio.py"))["read_rgb"]


def void(rgb):
    r, g, b = rgb
    return min(r, b) - g > 85 and max(r, b) > 163


def limits(values):
    samples = list(values)
    if not samples:
        raise ValueError("unregistered or empty view")
    return min(samples), max(samples)


def blend(a, b, t):
    return tuple(p + (q - p) * t for p, q in zip(a, b))


def clamp(value, lo, hi):
    return max(lo, min(hi, value))


def q(x):
    return round(x * 4) / 4


class Sheet:
    def __init__(self, name):
        self.name = name
        self.iris = name == "iris"
        self.path = ART / name
        self.cy = 238 if self.iris else 242
        self.audit = {"source": {}, "profiles": [], "paint": {}, "pockets": []}
        views = []
        for key in ["concept", "interior", "depth"]:
            path = self.path / (key + ".jpg")
            self.audit["source"][key] = hashlib.sha256(path.read_bytes()).hexdigest()
            views.append(READ(path, N))
        self.ink, self.section, self.depth = views
        for key in ["livery", "relief"]:
            self.audit["source"][key] = hashlib.sha256(
                (self.path / (key + ".jpg")).read_bytes()
            ).hexdigest()
        alignment = {}
        for i, k in enumerate(["top", "side", "front"]):
            x0, y0 = (i % 2) * (N // 2), (i // 2) * (N // 2)
            union = agree = 0
            for y in range(y0, y0 + N // 2, 2):
                for x in range(x0, x0 + N // 2, 2):
                    a = not void(self.ink[y * N + x])
                    b = not void(self.depth[y * N + x])
                    union += a or b
                    agree += a and b
            alignment[k] = round(agree / max(1, union), 5)
        mesh.require(min(alignment.values()) > 0.92, "depth pass is not registered")
        self.audit["depth_silhouette_iou"] = alignment
        # The six pixel windows deliberately avoid detached tracks, knee
        # caps and the turbine. Measure from both sides of the centreline.
        samples = (
            [91, 123, 181, 207, 262, 299, 345, 381, 400]
            if self.iris
            else [46, 61, 210, 239, 265, 370, 396, 420, 430]
        )
        curve = []
        for x in samples:
            radii = []
            for i in range(x - 1, x + 2):
                for sign in (-1, 1):
                    radii.append(
                        next(y for y in range(200) if void(self.ink[(self.cy + sign * y) * N + i]))
                    )
            curve.append((x, median(radii)))
        self.widths = curve
        self.audit["measured_half_width_px"] = curve
        self.x0, self.x1 = (90, 404) if self.iris else (43, 434)
        self.lo, self.hi = (9, 75) if self.iris else (3, 98)
        self.cz = 42 if self.iris else 38
        self.floor = 30 if self.iris else 11
        self.palette = self.read_paint()
        self.core_x = self.landmark(
            self.section,
            (267 if self.iris else 291, 215, 342, 261),
            lambda r, g, b: r > 245 and g > 200 and b < 166,
        )
        self.audit["compute_core_x"] = self.core_x
        self.crown = self.landmark(
            self.ink,
            (165, 194, 249, 283) if self.iris else (119, 202, 176, 276),
            (lambda r, g, b: r > 247 and g > 190 and b < 150)
            if self.iris
            else (lambda r, g, b: b > 202 and g > 181 and r < 166),
        )
        self.audit["crown_x"] = self.crown
        if not self.iris:
            levels = [
                median(
                    self.depth[(self.cy + dy) * N + px + dx][1]
                    for dy in range(-4, 5)
                    for dx in (-2, -1, 0, 1, 2)
                )
                for px in (94, 202)
            ]
            self.gradient = round(
                (levels[0] - levels[1]) * 46 / 255 / (self.xdm(202) - self.xdm(94)), 4
            )
            self.audit["fan_gradient"] = self.gradient

    def xdm(self, x):
        return self.lo + (x - self.x0) * (self.hi - self.lo) / (self.x1 - self.x0)

    def pix(self, x):
        return round(self.x0 + (x - self.lo) * (self.x1 - self.x0) / (self.hi - self.lo))

    def landmark(self, image, window, rule):
        l, t, r, b = window
        a = [x for y in range(t, b) for x in range(l, r) if rule(*image[y * N + x])]
        mesh.require(len(a) > 20, "missing art landmark")
        return q(self.xdm(median(a)))

    def read_paint(self):
        palette = list(PALETTE) + [("Ceramic", "356865", 0.38, 0.39)]
        samples = (
            [
                (COAT, (289, 168, 325, 206)),
                (IVORY, (222, 130, 258, 150)),
                (COPPER, (150, 208, 182, 251)),
                (CORE, (194, 223, 218, 252)),
                (SLATE, (117, 124, 138, 152)),
            ]
            if self.iris
            else [
                (COAT, (70, 151, 108, 187)),
                (IVORY, (202, 139, 263, 166)),
                (COPPER, (103, 195, 170, 276)),
                (GLASS, (373, 189, 417, 212)),
                (SLATE, (281, 106, 302, 132)),
            ]
        )
        for slot, (x0, y0, x1, y1) in samples:
            pts = [self.ink[y * N + x] for y in range(y0, y1) for x in range(x0, x1)]
            pts = [p for p in pts if not void(p)]
            mesh.require(len(pts) > 32, "paint patch is empty")
            # Sample lit diffuse paint, rejecting ink outlines and highlights.
            pts.sort(key=sum)
            mid = pts[len(pts) * 5 // 8 : len(pts) * 7 // 8]
            if slot == COPPER:
                mid = [p for p in pts if p[0] > p[2] * 1.55 and p[0] > 115]
            mesh.require(mid, "missing material")
            rgb = tuple(round(median(c)) for c in zip(*mid))
            label, _, rough, metal = palette[slot - 1]
            palette[slot - 1] = (label, bytes(rgb).hex(), rough, metal)
            self.audit["paint"][label] = {"sample": [x0, y0, x1, y1], "rgb": rgb}
        if self.iris:
            # Warm facets use three separate measured swatches. Keep a
            # high-luminance point at the centre, off the larger faces.
            samples = [self.ink[y * N + x] for y in range(218, 257) for x in range(183, 225)]
            warm = sorted((p for p in samples if p[0] > 205 and p[0] - p[2] > 85), key=sum)
            mesh.require(len(warm) > 75, "missing amber swatch")
            for slot, f in [(OPTIC, 0.62), (ORANGE, 0.19)]:
                label, _, rough, metal = palette[slot - 1]
                rgb = warm[int(len(warm) * f)]
                palette[slot - 1] = (label, bytes(rgb).hex(), rough, metal)
                self.audit["paint"][label] = {"sample": [183, 218, 225, 257], "rgb": rgb}
        return palette

    def width(self, x):
        px = clamp(self.pix(x), self.widths[0][0], self.widths[-1][0])
        for (u, a), (v, b) in zip(self.widths, self.widths[1:]):
            if u <= px <= v:
                return q((a + (b - a) * (px - u) / (v - u)) * (0.21 if self.iris else 0.233))
        raise ValueError(x)

    def roof(self, x):
        # Register the side elevation independently of the plan. On the
        # tractor the turbine and offset cabin are separate rigid solids.
        i = self.pix(x)
        if self.iris:
            px = clamp(round(568 + (i - 90) * (879 - 568) / (404 - 90)), 574, 874)
            y0 = 146
        else:
            px = clamp(round(512 + (i - 43) * (916 - 512) / (434 - 43)), 517, 909)
            y0 = 216 if x < 65 else 218 if x < 78 else 228
        ys = [
            next(y for y in range(y0, 276) if not void(self.ink[y * N + xx]))
            for xx in range(px - 1, px + 2)
        ]
        base = 401 if self.iris else 343
        return q((base - median(ys)) * (0.214 if self.iris else 0.245))

    def profile(self, x, fit=1, raise_by=0):
        width = q(self.width(x) * fit)
        px = clamp(self.pix(x), self.x0 + 5, self.x1 - 5)
        scale = 0.21 if self.iris else 0.233
        span = max(3, round(width / scale))

        def depth(t):
            return median(
                self.depth[(self.cy + round(t * span)) * N + px + dx][1] for dx in [-2, -1, 0, 1, 2]
            )

        # Grayscale is a relative prior. Use a robust, bounded estimate for
        # shoulder rise only, never raw image intensities as metric heights.
        relief = q(clamp((depth(0.48) - depth(0.86)) * 0.065, 0, 1.5))
        h = q(max(self.floor + 10, self.roof(x) + raise_by + relief))
        self.audit["profiles"].append([x, width, h, relief])
        return (x, width, h)

    def pocket(self, x):
        """Measure open space through the actual horizontal section at a bulkhead."""
        px = self.pix(x)
        span = max(3, round(self.width(x) / (0.21 if self.iris else 0.233)) - 9)
        points = [
            self.section[y * N + px + d]
            for y in range(self.cy - span, self.cy + span)
            for d in (-2, -1, 0, 1, 2)
        ]
        fraction = round(sum(map(void, points)) / len(points), 4)
        self.audit["pockets"].append((x, fraction))
        return fraction


def advance(p, d):
    return tuple(a + b for a, b in zip(p, d))


def centre(points):
    return tuple(sum(v) / len(v) for v in zip(*points))


class Craft(Model):
    def __init__(self, src, *, seated=True):
        super().__init__()
        self.art = src
        # The historical unarmed comparison packs retain their original
        # millimetre clearances. New art must have actual support surfaces.
        self.seated = seated

    def close(self, mat, rings, label="cladding"):
        faces = [rings[0], rings[-1]]
        for a, b in pairwise(rings):
            faces.extend([[a[i - 1], a[i], b[i], b[i - 1]] for i in range(len(a))])
        self.add(mat, faces, label)

    def skin(self, mat, face, d, trim=0.05, lip=0.08):
        """A narrow reveal and a straight authored rim on an arbitrary oblique plane."""
        c = centre(face)
        back = [advance(p, d) for p in face]
        cut = [blend(p, c, trim) for p in face]
        rings = [[blend(a, b, lip) for a, b in zip(face, back)], back]
        if trim:
            rings.insert(0, cut)
        else:
            rings[0] = face
        self.close(mat, rings)

    def strap(self, mat, p, t, w, sign=1, axis=2, depth=0.35):
        # A rectangular rail following the slope between two measured stations.
        j = (axis + 1) % 3
        k = (axis + 2) % 3
        dx, dy = t[j] - p[j], t[k] - p[k]
        length = hypot(dx, dy)
        a = [0.0] * 3
        a[j], a[k] = dy * w / length, -dx * w / length
        b = tuple(-v for v in a)
        c = [0.0] * 3
        c[axis] = sign * depth
        self.skin(mat, [advance(p, a), advance(t, a), advance(t, b), advance(p, b)], c, 0.04)

    def pipe(self, mat, points, r):
        for a, b in pairwise(points):
            self.tube(mat, a, b, r)
        for p in points[1:-1]:
            x, y, z = p
            self.cylinder(STEEL, 1, y - r * 1.04, y + r * 1.04, z, x, r * 1.18, 8, 0.08)

    def carcass(self, samples, colors, ends=True):
        """Hollow six-panel hull. Stations describe the *outside* silhouette."""
        m = self
        s = self.art
        base, z = s.floor, s.cz
        iris = s.iris
        b = 4.2 if iris else 4.7
        bevel = 5.1 if iris else 4.2
        for i, ((x, w, h), (u, v, k)) in enumerate(pairwise(samples)):
            paint = colors[i]
            roof = paint if iris else (IVORY if i or x > 50 else COAT)
            top = [(x, h, z - w + b), (x, h, z + w - b), (u, k, z + v - b), (u, k, z - v + b)]
            top_finish = panel(roof, (3, 1, 4, 2)[i % 4]) if u - x >= 7 else roof
            if iris and paint == COAT and u - x >= 7:
                top_finish = livery(COAT, 0)
            elif not iris and roof == IVORY and u - x >= 8:
                top_finish = livery(IVORY, 5)
            m.skin(top_finish, top, (0, -2.36, 0), 0.048, 0.15)
            m.skin(
                GRAPHITE,
                [
                    (x, base, z - w + 2.7),
                    (x, base, z + w - 2.7),
                    (u, base, z + v - 2.7),
                    (u, base, z - v + 2.7),
                ],
                (0, 2.4, 0),
                0.03,
            )
            for sg in (-1, 1):
                a = z + sg * w
                c = z + sg * v
                edge = [
                    (x, h, a - sg * b),
                    (x, h - bevel, a),
                    (u, k - bevel, c),
                    (u, k, c - sg * b),
                ]
                shoulder = paint
                if paint == COAT and u - x >= 7:
                    shoulder = livery(paint, 0 if iris else 4) if abs(h - k) < 3 else paint
                m.skin(shoulder, edge, (0, -1.9, -sg * 1.75), 0.057, 0.18)
                face = [(x, h - bevel, a), (x, base + 3, a), (u, base + 3, c), (u, k - bevel, c)]
                finish = panel(paint, 1 if i % 3 else 4, 2) if u - x >= 6 else paint
                if iris and paint == COAT and u - x >= 7:
                    finish = livery(COAT, 1 if i == 4 else 0, 2)
                if iris and paint == IVORY:
                    finish = livery(IVORY, 2, 2)
                if not iris and u - x >= 6:
                    finish = livery(paint, {COAT: 4, IVORY: 5, GRAPHITE: 6}.get(paint, 6), 2)
                m.skin(finish, face, (0, 0, -sg * 2.35), 0.06, 0.12)
                m.skin(
                    SLATE if iris else GRAPHITE,
                    [
                        (x, base + 3, a),
                        (x, base, a - sg * 2.7),
                        (u, base, c - sg * 2.7),
                        (u, base + 3, c),
                    ],
                    (0, 1.8, -sg * 1.7),
                    0.045,
                )
                for t in (0.15, 0.85):
                    ax, ay, az = blend(face[0], face[-1], t)
                    m.bolt(2, az, sg, ax, ay - 0.94, 0.29, STEEL if paint != IVORY else GRAPHITE)
                # Recessed louvres with raised slats on side service panels.
                if (iris and (i in [1, 5])) or (not iris and (u - x) > 9):
                    line1, line2 = blend(face[0], face[-1], 0.17), blend(face[0], face[-1], 0.83)
                    H = min(4.6, min(h, k) - bevel - base - 4.8)
                    if H > 1.8:
                        p1, p2 = (advance(p, (0, -1.5, sg * 0.1)) for p in (line1, line2))
                        m.skin(
                            GRAPHITE,
                            [p1, p2, advance(p2, (0, -H, 0)), advance(p1, (0, -H, 0))],
                            (0, 0, -sg * 0.45),
                            0.06,
                        )
                        for j in range(1, 5):
                            d = (0, -H * j / 5, sg * (-0.035 if self.seated else 0.07))
                            a1, a2 = blend(p1, p2, 0.11), blend(p1, p2, 0.89)
                            m.strap(
                                STEEL if j == 1 else SLATE,
                                advance(a1, d),
                                advance(a2, d),
                                0.13,
                                sg,
                                2,
                                0.325 if self.seated else 0.22,
                            )
                if i % 2 == 1 and u - x >= 7:
                    # An inlaid edge near the shoulder catches the light at RTS scale.
                    l1, l2 = blend(edge[0], edge[-1], 0.21), blend(edge[0], edge[-1], 0.79)
                    a1, a2 = blend(edge[1], edge[2], 0.21), blend(edge[1], edge[2], 0.79)
                    inset = [
                        blend(l1, a1, 0.43),
                        blend(l2, a2, 0.43),
                        blend(l2, a2, 0.56),
                        blend(l1, a1, 0.56),
                    ]
                    m.skin(
                        GRAPHITE,
                        [advance(p, (0, 0.07, sg * 0.06)) for p in inset],
                        (0, -0.15, -sg * 0.12),
                        0.03,
                    )
            if iris and x >= 42:
                # The split dorsal stripe belongs to the sloping plates.
                for side in (-1, 1):
                    edge = [
                        (x, h + 0.07, z + side * 0.78),
                        (x, h + 0.07, z + side * 3.1),
                        (u, k + 0.07, z + side * 3.1),
                        (u, k + 0.07, z + side * 0.78),
                    ]
                    m.skin(IVORY, edge, (0, -0.12, 0), 0.018)
        if ends:
            for (x, w, h), sg in [(samples[0], -1), (samples[-1], 1)]:
                outline = [
                    (base, z - w + 2.7),
                    (base, z + w - 2.7),
                    (base + 3, z + w),
                    (h - bevel, z + w),
                    (h, z + w - b),
                    (h, z - w + b),
                    (h - bevel, z - w),
                    (base + 3, z - w),
                ]
                lo, hi = sorted((x, x - sg * 2.2))
                m.extrusion(GRAPHITE, 0, lo, hi, outline, 0.32)
        # Read the air ratio in each of the generated cut planes. Light
        # frames leave large pockets. Full bays get extra battery racks.
        for x, w, h in samples[1:-1]:
            air = s.pocket(x)
            for sg in (-1, 1):
                a = z + sg * (w - 3.4)
                m.box(STEEL, (x - 0.88, base + 1.6, a - 1.11), (x + 0.88, h - 4, a + 1.11), 0.18)
                if air < 0.19 and w > 14:
                    for j in range(2):
                        v = z + sg * (w - 6.5)
                        u = base + 3.1 + j * 3.95
                        m.box(
                            livery(SLATE, 3, 2),
                            (x - 2.8, u, v - 2.5),
                            (x + 2.8, u + 3.69, v + 2.5),
                            0.31,
                            0.45,
                        )
                        m.box(COPPER, (x - 1.45, u + 1, v - 0.1), (x + 1.45, u + 2, v + 2.55), 0.13)
            m.box(STEEL, (x - 1, base + 1.8, z - w + 2.5), (x + 1, base + 3.4, z + w - 2.5), 0.15)

    def reactor(self, x, y, z):
        """One cubic functional core. Surrounding cage and coolant are separate solids."""
        self.role = 2
        self.box(CORE, (x - 3, y - 3, z - 3), (x + 3, y + 3, z + 3))
        self.role = 1
        for u in (-1, 1):
            for v in (-1, 1):
                for a in range(3):

                    def bar(t, a=a, u=u, v=v):
                        p = [x, y, z]
                        p[(a + 1) % 3] += u * 3.22
                        p[(a + 2) % 3] += v * 3.22
                        p[a] += t
                        return tuple(p)

                    self.tube(COPPER, bar(-3.64), bar(3.64), 0.49, 6)
        floor = self.art.floor
        self.box(
            GRAPHITE, (x - 4.15, floor + 1, z - 4.15), (x + 4.15, y - 3.08, z + 4.15), 0.3, 0.55
        )
        self.box(COPPER, (x - 4, y - 4.23, z - 4), (x + 4, y - 3.02, z + 4), 0.15, 0.42)
        for sg in (-1, 1):
            v = z + sg * 5.8
            self.box(STEEL, (x - 7.6, floor + 1, v - 1), (x - 5.8, y + 0.1, v + 1), 0.16)
            self.box(GRAPHITE, (x - 6.95, y - 1.75, v - 0.99), (x + 0.9, y, v + 0.99), 0.11)
            self.pipe(
                ENERGY,
                [(x, y, v - sg * 2.3), (x, y, v), (x - 6, y, v), (x - 7, floor + 2, v)],
                0.45,
            )

    def machinery(self, x, y, z):
        self.role = 3
        self.box(GRAPHITE, (x - 5, self.art.floor + 1, z - 5), (x + 6, y + 3, z + 5), 0.5, 0.9)
        self.role = 1
        for i in range(6):
            self.cylinder(
                COPPER if i in (0, 5) else STEEL,
                0,
                x + i * 1.8 - 4.6,
                x + i * 1.8 - 3.5,
                y,
                z,
                4.7,
                10,
                0.21,
            )
        for sg in (-1, 1):
            p = z + sg * 7
            self.box(STEEL, (x - 5, y - 3, p - 1.95), (x + 6, y + 1, p + 1.95), 0.38, 0.42)
            self.pipe(
                COPPER,
                [(x - 3, y - 1, p), (x - 3, y + 3, p), (x + 3, y + 3, p), (x + 4, y - 1, p)],
                0.54,
            )

    def annular(
        self, mat, x, z, base, inner, outer, thick, start=0, end=360, n=24, slope=0, bead=0
    ):
        """Segmented, inclined ring with a real open bore."""

        def at(r, t, offset):
            xx = r * cos(t)
            return (x + xx, base + offset + slope * xx, z + r * sin(t))

        for i in range(n):
            a, b = [radians(start + (end - start) * (i + v) / n) for v in (0, 1)]
            surface = [at(inner, a, 0), at(outer, a, 0), at(outer, b, 0), at(inner, b, 0)]
            self.skin(mat, surface, (0, -thick, 0), bead, 0.15)

    def halo(self):
        x, z = self.art.crown, self.art.cz
        for y1, y2, r, material in [
            (54, 56.9, 11.3, GRAPHITE),
            (56.7, 58.4, 10.5, STEEL),
            (58.2, 59.8, 9.9, COPPER),
            (59.6, 60.9, 8.2, GRAPHITE),
            (60.7, 61.4, 7.15, COPPER),
            (61.2, 62, 5.7, ORANGE),
        ]:
            self.cylinder(material, 1, y1, y2, z, x, r, 20, 0.26)

        # Gold crystal inside a real broken crown, on four inclined supports.
        def facet(y, r, spin):
            return [
                (x + cos(i * pi / 5 + spin) * r, y, z + sin(i * pi / 5 + spin) * r)
                for i in range(10)
            ]

        rr = [facet(y, r, 0) for y, r in [(61.5, 3.8), (63.4, 5.3), (65.7, 4.55), (68.25, 1.9)]]
        for j, (u, v) in enumerate(pairwise(rr)):
            for i in range(10):
                outer = [u[i - 1], u[i], v[i], v[i - 1]]
                mid = (x, (u[0][1] + v[0][1]) / 2, z)
                self.add(
                    [OPTIC, ORANGE, CORE if j == 2 else OPTIC, ORANGE, OPTIC][(j * 7 + i) % 5],
                    [outer] + [[outer[k - 1], outer[k], mid] for k in range(4)],
                    "citrine",
                )
        self.cylinder(OPTIC, 1, 67, 68.3, z, x, 2.1, 10, 0.06)
        self.cylinder(CORE, 1, 68.23, 68.63, z, x, 0.95, 10, 0.06)
        self.annular(CORE, x, z, 61.97, 5.67, 5.95, 0.64, n=16)
        for t in (40, 140, 220, 320):
            a = radians(t)
            top = (x + 15 * cos(a), 64.7 - 2.67 * cos(a), z + 15 * sin(a))
            self.tube(COPPER, (x + 6 * cos(a), 58, z + 6 * sin(a)), top, 1.62, 8)
            self.cylinder(COPPER, 1, top[1] - 1.4, top[1] + 0.58, top[2], top[0], 1.81, 10, 0.22)
        for angle in [0, 180]:
            self.annular(GRAPHITE, x, z, 65.6, 13.3, 16.9, 2, angle + 7, angle + 173, 18, -0.178)
            self.annular(
                IVORY, x, z, 66.9, 13.1, 17.4, 2.3, angle + 7, angle + 173, 18, -0.178, 0.026
            )
            self.annular(COPPER, x, z, 66.77, 12.85, 13.3, 2, angle + 7, angle + 173, 18, -0.178)
            self.annular(ALLOY, x, z, 66.82, 17.3, 17.52, 1.4, angle + 7, angle + 173, 18, -0.178)
            for a in [angle + 9, angle + 171]:
                # Seat the upper edge below the 7 m pivot in the mobile version.
                self.annular(
                    STEEL,
                    x,
                    z,
                    66.88 if self.seated else 66.98,
                    13.3,
                    17.22,
                    1.8,
                    a - 1.6,
                    a + 1.6,
                    1,
                    -0.178,
                )
        # Recessed bezel at the edge of the focusing ring. The main
        # facets are amber metal and glass; emission stays in small points.
        for begin in [0, 180]:
            for d in [26, 88, 150]:
                t = begin + d
                for a in [t - 1.6, t + 1.6]:
                    self.annular(
                        GRAPHITE, x, z, 67.1, 14.4, 16.9, 0.68, a - 0.74, a + 0.74, 1, -0.178
                    )
            for d in [12, 168]:
                t = radians(begin + d)
                px, pz = x + 15.2 * cos(t), z + 15.2 * sin(t)
                self.bolt(1, 66.84 - 0.178 * (px - x), 1, pz, px, 0.43, COPPER)
        for t in range(0, 360, 45):
            theta = radians(t)
            p = (x + 6.9 * cos(theta), 61, z + 6.9 * sin(theta))
            w = (x + 9.9 * cos(theta), 60, z + 9.9 * sin(theta))
            self.tube(COPPER, p, w, 0.49, 8)
            self.tube(GRAPHITE, w, advance(w, (0, -1.7, 0)), 0.72, 10)
        for i in range(20):
            t = i * pi / 10
            a, b = x + 9.4 * cos(t), z + 9.4 * sin(t)
            self.bolt(1, 59.7, 1, b, a, 0.32, GRAPHITE)

    def iris_leg(self, i):
        dx, dz = (1 if i & 1 else -1), (1 if i & 2 else -1)

        # A local y-up frame with 'along' facing the outside corner.
        def P(a, y, b=0):
            return (42 + dx * (a - b) * 2**-0.5, y, 42 + dz * (a + b) * 2**-0.5)

        def beam(mat, profile, r, label="link", bevel=0.22):
            # Sweep a profile in the radial plane in the tangential direction.
            small = Model()
            small.extrusion(mat, 2, -r, r, profile, bevel, label)
            for piece in next(iter(small.parts.values())):
                self.add(mat, [[P(x, y, z) for x, y, z in face] for face, _ in piece], label)

        def hub(a, y, r, w):
            self.tube(GRAPHITE, P(a, y, -w), P(a, y, w), r, 16)
            for sign in (-1, 1):
                self.tube(
                    STEEL, P(a, y, (w - 0.18) * sign), P(a, y, (w + 0.67) * sign), r * 0.82, 16
                )
                self.tube(
                    SLATE, P(a, y, (w + 0.57) * sign), P(a, y, (w + 0.94) * sign), r * 0.58, 12
                )
                self.tube(
                    COPPER, P(a, y, (w + 0.9) * sign), P(a, y, (w + 1.15) * sign), r * 0.27, 8
                )

        self.rigid = f"Boom.{i}"
        beam(
            GRAPHITE,
            [(12, 30), (19, 30), (31, 23), (34, 18), (26, 18), (13, 26)],
            3.8,
            "fold point",
        )
        beam(livery(COAT, 0), [(14, 30), (17, 30), (31, 21), (29, 18), (26, 18), (14, 26)], 4.16)
        beam(STEEL, [(25.2, 18), (35, 18), (43.6, 25), (40, 28.6), (30.6, 24)], 3.22)
        beam(COAT, [(28, 18), (34, 18), (43.5, 24.5), (40.8, 29), (30, 22.9)], 4)
        beam(
            panel(IVORY, 4),
            [(36.8, 26.8), (39.2, 29.3), (44, 29.1), (46.2, 24.2), (43.6, 21.6)],
            4.48,
            "knuckle",
        )
        hub(16.6, 26.45, 3.55, 4.46)
        hub(30, 21.08, 3.08, 4.52)
        hub(41, 25.24, 2.72, 4.72)
        for sg in (-1, 1):
            self.tube(COPPER, P(18.9, 27.2, 3.58 * sg), P(26.9, 21.6, 3.58 * sg), 0.38)
            self.tube(IVORY, P(32.1, 21.4, 4.06 * sg), P(38, 25.05, 4.06 * sg), 0.39)
        # Dark compression band and gold pins in the upper clevis.
        beam(GRAPHITE, [(40.75, 29.3), (42.47, 29.16), (46.55, 24.3), (45.31, 23.1)], 4.57)
        for t in [-2.7, 2.7]:
            a = P(42.4, 28.27, t)
            self.tube(COPPER, a, advance(a, (0, 1.04, 0)), 0.48, 8)
        self.rigid = f"Shin.{i}"
        beam(GRAPHITE, [(27.3, 18), (34.5, 18), (47, 9.5), (48.5, 6), (41, 6), (31, 12)], 3.5)
        beam(livery(SLATE, 3, 2), [(29, 18), (33.5, 18), (44.8, 9.5), (43, 7.2), (32, 13.6)], 3.84)
        beam(IVORY, [(28, 18), (35.5, 18), (40.1, 15), (35.6, 13), (30.5, 15)], 4.14)
        hub(44.6, 8.7, 2.68, 3.97)
        for sg in (-1, 1):
            self.tube(STEEL, P(34, 14, sg * 3.6), P(42.85, 8.1, sg * 3.6), 0.55)
            self.tube(COPPER, P(34, 14, sg * 3.6), P(37.8, 11.5, sg * 3.6), 0.74)
        # Twin telescoping lines lie along the outside edge of each shin.
        for t in [-1.46, 1.46]:
            self.tube(GRAPHITE, P(34.15, 17.1, t), P(46.52, 10.05, t), 1.08, 10)
            self.tube(COPPER, P(35, 17.14, t), P(40.44, 14.01, t), 0.91, 8)
            self.tube(STEEL, P(40.24, 14.12, t), P(46.73, 10.19, t), 0.71, 8)
        self.rigid = f"Foot.{i}"
        beam(GRAPHITE, [(39, 0), (50, 0), (50, 2), (47.3, 6), (41, 6), (39, 4)], 4.78)
        beam(
            livery(COAT, 0),
            [(38, 0), (54, 0), (54.6, 2.2), (48, 4.46), (41, 4.46), (38, 2.6)],
            3.88,
        )
        beam(RUBBER, [(37.9, 0), (54.8, 0), (54.8, 0.87), (38, 1)], 4.05)
        for a, b in [(52, -4), (52, 4), (43, -4), (43, 4)]:
            p = P(a, 0, b)
            self.cylinder(COPPER, 1, 0.65, 1.51, p[2], p[0], 0.65, 8, 0.1)
        for ta in (45.76, 47.02, 48.28):
            beam(
                STEEL,
                [(ta - 0.37, 3.98), (ta + 0.37, 3.98), (ta + 0.36, 4.76), (ta - 0.37, 4.76)],
                2.92,
                bevel=0.08,
            )
        beam(PLATE, [(42, 0), (47, 0), (47, 2), (44, 3.5), (42, 3.5)], 6.55)

    def service_door(self):
        iris = self.art.iris
        samples, _, _, _ = access_panel(iris)
        self.art.audit["rear_panel"] = samples
        z = self.art.cz
        y, x, span = (40.5, 7.44, 17.4) if iris else (20, 1.67, 11.67)
        side = span * 0.5
        # The depth pass provides the chamfers and raised structures. Keep
        # the small legends and seal in the material on the same element.
        finish = (COAT if iris else GRAPHITE) + 16 * (37 if iris else 38)
        self.box(
            finish,
            (x, y - side, z - side),
            (x + 1.77, y + side, z + side),
            0.22,
            span * samples["corner"],
            0,
        )
        if iris:
            r = span * samples["bezel"]
            peak = x - samples["relief"] * 1.56
            for i in range(20):
                arcs = [i * pi / 10, (i + 1) * pi / 10]
                outline = [
                    (y + a * cos(t), z + a * sin(t))
                    for a, t in [
                        (r - 0.72, arcs[0]),
                        (r + 0.58, arcs[0]),
                        (r + 0.58, arcs[1]),
                        (r - 0.72, arcs[1]),
                    ]
                ]
                self.extrusion(COPPER if i % 5 else ALLOY, 0, peak, x + 0.19, outline, 0.07)
            self.cylinder(GRAPHITE, 0, peak + 0.49, x + 0.14, y, z, r - 0.83, 16, 0.22)
            self.cylinder(STEEL, 0, peak + 0.42, peak + 0.59, y, z, r - 1.42, 16, 0.06)
            self.cylinder(OPTIC, 0, peak + 0.34, peak + 0.53, y, z, r - 1.69, 16, 0.06)
            for sg in (-1, 1):
                p = (x, y + 4.4, z + sg * 4.44)
                self.tube(
                    CORE,
                    advance(p, (0, -0.45, sg * 0.46)),
                    advance(p, (0, 0.45, -sg * 0.46)),
                    0.148,
                    6,
                )
        else:
            for d in samples["fins"]:
                centre = z + span * d
                reach = 3.12 if abs(d) < 0.23 else 3.38
                self.box(
                    STEEL,
                    (x - 0.32, y - reach, centre - 0.127),
                    (x + 0.07, y + reach, centre + 0.127),
                    0.045,
                    0.038,
                    0,
                )

    def iris(self):
        s = self.art
        self.rigid = "Carapace"
        self.carcass(
            [s.profile(x) for x in [9, 17, 28, 34, 43, 51, 61, 69, 75]],
            [COAT, COAT, COAT, IVORY, COAT, COAT, COAT, COAT],
        )
        self.machinery(23, 39, 42)
        self.reactor(round((s.core_x - 1) / 2) * 2 + 1, 39, 43)
        for sg in (-1, 1):
            z = 42 + sg * 9.5
            # U-channel supports follow the coolant loops. A thin hose may
            # inherit its carrier, never a remote wall across open air.
            self.box(GRAPHITE, (24, 37.7, z - 1.08), (34.8, 41.7, z + 1.08), 0.2)
            self.box(COPPER, (34, 38.05, z - 1.45), (42, 39.88, z + 1.45), 0.23)
            self.box(STEEL, (31, 35.6, z - 1.17), (48.15, 37.4, z + 1.17), 0.18)
            for xx in (32, 40, 47):
                self.box(SLATE, (xx - 1.24, 31.7, z - 1.08), (xx + 1.1, 37.42, z + 1.08), 0.2)
            self.pipe(
                COPPER,
                [(14, 38, z), (18, 38, z), (21, 42, z), (32, 42, z), (34, 37, z), (48, 37, z)],
                0.78,
            )
            self.pipe(ENERGY, [(16, 36, z), (19, 36, z), (21, 40, z), (41, 40, z)], 0.52)
            self.pipe(
                COPPER, [(8.4, 40, z), (7.2, 39, z), (6, 34, z), (8.2, 31, z), (13, 31, z)], 0.86
            )
            self.box(
                PLATE, (27, 54, 42 + sg * 12 - 1.4), (31, 56.04, 42 + sg * 12 + 1.4), 0.15, 0.22
            )
            for dx in (-1, 1):
                x, z1 = 42 + dx * 11.3, 42 + sg * 11.3
                self.cylinder(GRAPHITE, 1, 30, 34.2, z1, x, 5.1, 12, 0.54)
                self.cylinder(COPPER, 1, 30, 31.25, z1, x, 4.44, 12, 0.15)
        self.service_door()
        self.halo()
        self.role = 5
        self.box(GRAPHITE, (71, 31.5, 37.6), (75.4, 40.5, 46.4), 0.46, 0.5, 0)
        self.role = 1
        for y, z, r in [(37.6, 42.85, 2.02), (37.4, 39, 1.15), (33.85, 42.9, 1.03)]:
            for a, b, size, paint in [
                (75, 75.96, 1.15, STEEL),
                (75.9, 76.4, 0.93, COPPER),
                (76.3, 76.65, 0.73, CORE),
            ]:
                self.cylinder(paint, 0, a, b, y, z, r * size, 12, 0.075)
        for i in range(4):
            self.iris_leg(i)

    def tracks(self, x, sign):
        # Exposed independent tread pods with top-run return wheels and
        # articulated axle casing. The rubber occupies the actual contact patch.
        z = 38 + sign * 31

        def Z(d):
            return z + sign * d

        def hub(cx, cy, r, d1, d2, mat, bevel=0.16, n=12):
            self.cylinder(mat, 2, *sorted([Z(d1), Z(d2)]), cx, cy, r, n, bevel)

        def slab(mat, rim, a, b, cut=0):
            self.extrusion(mat, 2, *sorted([Z(a), Z(b)]), rim, cut)

        chassis = [
            (x - 12, 1),
            (x + 12, 1),
            (x + 15, 4),
            (x + 15, 7),
            (x + 6, 15),
            (x - 6, 15),
            (x - 15, 7),
            (x - 15, 4),
        ]
        slab(GRAPHITE, chassis, -4.76, 4.76, 0.46)

        # One continuous rubber belt and individual folded steel pads.
        # Wind round a pair of idler drums. The upper return run is inclined.
        def loop(offset):
            points = []
            for ax, ay, a, b, n in [
                (12, 5.5, -90, 42, 6),
                (5.5, 11.4, 42, 90, 3),
                (-5.5, 11.4, 90, 138, 3),
                (-12, 5.5, 138, 270, 6),
            ]:
                for i in range(n + 1):
                    theta = radians(a + (b - a) * i / n)
                    points.append((x + ax + cos(theta) * offset, ay + sin(theta) * offset))
            return points

        inner = loop(3.9)
        outer = loop(5.35)
        for i in range(len(outer)):
            a, b = outer[i - 1], outer[i]
            p, q = inner[i - 1], inner[i]
            length = hypot(*sub(a, b))
            n = max(1, round(length / 2.5))
            for j in range(n):
                t1, t2 = j / n, (j + 1) / n
                edge = [blend(p, q, t1), blend(p, q, t2), blend(a, b, t2), blend(a, b, t1)]
                slab(RUBBER, edge, -5.7, 5.7, 0.04)
                # Tangent cleat, pin and retaining tab.
                c1, c2 = blend(a, b, t1 + 0.044 / n), blend(a, b, t2 - 0.044 / n)
                size = hypot(*sub(c1, c2))
                out = ((c2[1] - c1[1]) / size, (c1[0] - c2[0]) / size)

                def lift(p, h, out=out):
                    return advance(p, tuple(t * h for t in out))

                pad = [lift(c1, -0.38), lift(c2, -0.38), lift(c2, 0.15), lift(c1, 0.15)]
                slab(GRAPHITE, pad, -6.45, 6.45, 0.055)
                if abs(c2[1] - c1[1]) > size * 0.35:
                    # Raised transverse grip, staying clear of adjacent pads.
                    u, v = blend(c1, c2, 0.48), blend(c1, c2, 0.72)
                    slab(
                        SLATE,
                        [lift(u, 0.06), lift(v, 0.06), lift(v, 0.37), lift(u, 0.37)],
                        -4.91,
                        4.91,
                        0.039,
                    )
                hub(*lift(c1, -0.56), 0.27, 5.54, 6.06, STEEL, 0.03, 6)
        for dx in [-12, 12]:
            hub(x + dx, 5.5, 3.98, -5.6, 5.6, SLATE)
            hub(x + dx, 5.5, 3.55, 5.5, 5.84, GRAPHITE)
            hub(x + dx, 5.5, 2.52, 5.8, 6.06, STEEL)
            hub(x + dx, 5.5, 1.8, 6, 6.34, SLATE)
            hub(x + dx, 5.5, 0.87, 6.26, 6.67, COPPER, n=8)
        for dx in [-6, -2, 2, 6]:
            hub(x + dx, 3.53, 1.92, -5.4, 5.4, STEEL)
            hub(x + dx, 3.53, 1.29, 5.31, 5.7, GRAPHITE)
            hub(x + dx, 3.53, 0.62, 5.58, 5.86, SLATE)
        # Axle enters the vehicle from the inner face.
        hub(x, 13.8, 3.9, -17, -3, GRAPHITE, 0.25)
        hub(x, 13.8, 4.4, -12, -8.5, STEEL, 0.3)
        slab(
            STEEL,
            [
                (x - 11.9, 5),
                (x + 11.9, 5),
                (x + 12.7, 6.4),
                (x + 3.2, 12.7),
                (x - 3.2, 12.7),
                (x - 12.7, 6.4),
            ],
            5,
            5.72,
            0.23,
        )
        slab(
            GRAPHITE,
            [
                (x - 5.8, 7.6),
                (x + 5.8, 7.6),
                (x + 8.2, 16.3),
                (x + 7.5, 18.75),
                (x - 7.5, 18.75),
                (x - 8.2, 16.3),
            ],
            4.85,
            6.3,
            0.24,
        )
        slab(
            livery(IVORY, 5, 2),
            [
                (x - 4.1, 8.35),
                (x + 4.1, 8.35),
                (x + 7.4, 16.9),
                (x + 7, 18.55),
                (x - 7, 18.55),
                (x - 7.4, 16.9),
            ],
            5.93,
            6.9,
            0.2,
        )
        self.box(
            IVORY,
            (x - 7.6, 16.63, min(Z(-7), Z(6.6))),
            (x + 7.6, 19.1, max(Z(-7), Z(6.6))),
            0.35,
            0.76,
        )
        self.box(STEEL, (x - 5.5, 18.95, z - 3.6), (x + 5.5, 19.3, z + 3.6), 0.11, 0.48)
        self.box(
            livery(SLATE, 6), (x - 4.94, 19.23, z - 3.21), (x + 4.94, 19.42, z + 3.21), 0.06, 0.27
        )
        for dx in [-4.6, 4.6]:
            self.bolt(2, Z(6.73), sign, x + dx, 16.5, 0.421, GRAPHITE)
            for dz in [-2.7, 2.7]:
                self.bolt(1, 19.39, 1, z + dz, x + dx, 0.23, ALLOY)
        slab(
            PLATE,
            [(x - 3.49, 9.24), (x + 3.49, 9.24), (x + 2.6, 10.36), (x - 2.6, 10.36)],
            6.74,
            7,
            0.035,
        )

    def impeller(self):
        x, z = self.art.crown, 38
        # Depth gradient controls the tilt of a physically recessed bay.
        slope = -clamp(self.art.gradient, 0.19, 0.36)
        self.cylinder(GRAPHITE, 1, 29, 34, z, x, 16.95, 16, 0.47)
        self.annular(SLATE, x, z, 39, 12.6, 17.4, 8, 0, 360, 16, slope)
        self.annular(COPPER, x, z, 39.6, 12.3, 17.15, 1.9, 0, 360, 16, slope)
        self.annular(GRAPHITE, x, z, 40.5, 11.74, 17.12, 1.6, 0, 360, 16, slope)
        self.annular(IVORY, x, z, 41.45, 12.55, 16.64, 2.1, 0, 360, 16, slope, 0.046)
        self.annular(STEEL, x, z, 41.6, 12.12, 12.69, 1.9, 0, 360, 16, slope)
        self.annular(DISPLAY, x, z, 39.43, 11.78, 12.18, 1.15, 0, 360, 32, slope)
        for i in range(24):
            t = i * pi / 12

            def pos(r, a, level):
                xx = r * cos(a)
                return (x + xx, level + slope * xx, z + r * sin(a))

            blade = [
                pos(4.5, t, 38.85),
                pos(11.98, t + 0.245, 38.85),
                pos(11.86, t + 0.405, 38.85),
                pos(4.48, t + 0.206, 38.85),
            ]
            self.skin(COPPER, blade, (0, -2.36, 0), 0.09, 0.24)
            if i % 3 == 0:
                self.tube(STEEL, pos(17.2, t, 33), pos(17.2, t, 37.42), 0.63)
            if i % 3 == 0:
                a = pos(14.55, t, 41.32)
                self.tube(STEEL, a, advance(a, (0.14, 0.45, 0)), 0.34)
        for y, r, t, material in [
            (35.8, 12, 6, GRAPHITE),
            (38.9, 5.84, 5, SLATE),
            (39.45, 5.39, 2, STEEL),
            (40.11, 4.96, 2, GRAPHITE),
            (40.42, 3.85, 1.35, DISPLAY),
            (40.63, 2.75, 0.71, OPTIC),
        ]:
            face = [
                (x + r * cos(a), y + slope * r * cos(a), z + r * sin(a))
                for a in [i * pi / 8 for i in range(16)]
            ]
            self.skin(material, face, (0, -t, 0), 0.04, 0.18)

    def hinge(self, rear):
        a, b = (43, 50) if rear else (50, 57)
        self.box(livery(GRAPHITE, 7, 2), (a, 13, 31), (b, 23, 45), 0.61, 1.2)
        for z in [32, 44]:
            self.cylinder(COPPER, 0, a, b, 18, z, 2.25, 10, 0.23)
            self.cylinder(STEEL, 0, a + 2, b - 2, 18, z, 2.63, 10, 0.18)
        self.box(STEEL, (a, 22.75, 32.35), (b, 24.5, 43.65), 0.23, 0.8)
        x = 47.1 if rear else 52.9
        self.cylinder(SLATE, 1, 24.05, 25.05, 38, x, 2.78, 10, 0.24)
        self.cylinder(COPPER, 1, 24.95, 25.3, 38, x, 1.73, 8, 0.08)
        for i in range(3):
            u = a + 1.6 * i + 1.64
            self.box(RUBBER, (u, 13, 30.43), (u + 0.73, 23.5, 32.6), 0.2)
            self.box(RUBBER, (u, 13, 43.4), (u + 0.73, 23.5, 45.57), 0.2)

    def fum_cabin(self):
        z = 30
        outline = [
            (68, 28),
            (91, 23.2),
            (93.8, 24),
            (93.8, 26.5),
            (85, 33.15),
            (73, 33.15),
            (69, 31.7),
        ]
        self.extrusion(GRAPHITE, 2, z - 6.55, z + 6.55, outline, 0.35)
        self.extrusion(
            COAT,
            2,
            z - 6.16,
            z + 6.16,
            [
                (69, 29),
                (87, 26),
                (94.2, 25.7),
                (94.2, 27),
                (85.46, 33.71),
                (73, 33.71),
                (69, 31.91),
            ],
            0.42,
        )
        self.box(IVORY, (69.9, 32.7, z - 5.77), (79.5, 34.07, z + 5.77), 0.28, 0.97)
        self.box(livery(IVORY, 5), (71.9, 33.88, z - 3.55), (78, 34.32, z + 3.55), 0.18, 0.5)
        for sx in (72.8, 77):
            for sz in (-2.77, 2.77):
                self.bolt(1, 34.27, 1, z + sz, sx, 0.245, STEEL)
        for sg in (-1, 1):
            # A dark, faceted canopy. Orange outside ribs and an aft monitor.
            self.extrusion(
                GLASS,
                2,
                *sorted((z + sg * 5.87, z + sg * 6.66)),
                [(80.4, 29.13), (91.63, 27.28), (85.51, 32.93), (80.4, 32.93)],
                0.12,
            )
            self.tube(COAT, (85, 33.58, z + sg * 5.7), (94.2, 26.72, z + sg * 5.7), 0.49)
        self.box(COAT, (84.64, 28.76, z - 6.77), (85.34, 33.45, z + 6.77), 0.13)
        self.box(GLASS, (80.1, 33.5, z - 5.55), (84.9, 33.97, z + 5.55), 0.17, 0.23)
        self.skin(
            GLASS,
            [
                (85.3, 33.88, z - 5.55),
                (85.3, 33.88, z + 5.55),
                (93.9, 27.3, z + 5.55),
                (93.9, 27.3, z - 5.55),
            ],
            (0, -0.82, 0),
            0.07,
            0.23,
        )
        self.tube(COAT, (85.5, 33.84, z), (94.3, 27, z), 0.32)
        self.tube(COAT, (85.2, 33.82, z - 5.67), (85.2, 33.82, z + 5.67), 0.39)
        self.role = 5
        self.box(GRAPHITE, (94.4, 14.25, 29.11), (99.51, 19.05, 46.89), 0.37, 0.94, 0)
        self.role = 1
        for sg in (-1, 1):
            z1 = 38 + sg * 10
            self.box(STEEL, (97.35, 14.93, z1 - 2.7), (99.63, 19.86, z1 + 2.7), 0.27, 0.63, 0)
            self.box(RUBBER, (99.29, 15.46, z1 - 2.24), (99.81, 19.47, z1 + 2.24), 0.13, 0.37, 0)
            for i in range(4):
                self.box(
                    SLATE,
                    (99.61, 15.8 + i * 0.87, z1 - 1.94),
                    (99.95, 16.22 + i * 0.87, z1 + 1.94),
                    0.064,
                    0.09,
                    0,
                )
            self.box(DISPLAY, (99.76, 19, z1 - 1.9), (99.92, 19.48, z1 + 1.9), 0.056)
        for z1 in (35, 41):
            self.box(
                panel(IVORY, 1, 0), (97.62, 13.43, z1 - 3), (99.92, 21.21, z1 + 3), 0.25, 0.25, 0
            )
        for z1 in (44.62, 46.25, 47.88):
            self.pipe(
                COPPER if z1 != 46.25 else STEEL,
                [(68, 29.53, z1), (70, 31.45, z1), (79.8, 31.45, z1), (82, 27, z1)],
                0.59,
            )
        self.box(livery(GRAPHITE, 7), (63, 29.6, 42.47), (70.3, 32.73, 50.2), 0.39, 0.67)
        for i in range(4):
            self.box(
                STEEL, (63.88 + i * 1.52, 32.6, 43), (64.64 + i * 1.52, 32.93, 49.57), 0.11, 0.16
            )

        # Optical stripe and recovery loops follow the cab's lower bezel.
        for sign in (-1, 1):
            z1 = self.art.cz + sign * 9.42
            self.pipe(
                STEEL,
                [
                    (96, 16, z1),
                    (97.37, 12.65, z1),
                    (97.37, 10.76, z1),
                    (94.34, 10.51, z1),
                    (93.8, 12.5, z1),
                ],
                0.58,
            )
            # Side channel, visible copper bus and inspection lights.
            joint = [
                (68.05, 29.03, z + sign * 10.75),
                (72.2, 29.7, z + sign * 10.58),
                (80.3, 29.83, z + sign * 10.51),
                (86.75, 28.71, z + sign * 10.15),
            ]
            self.pipe(GRAPHITE, joint, 1.43)
            for side, tint in [(-1, COPPER), (1, STEEL)]:
                self.pipe(tint, [advance(p, (0, 0.85, side * 0.67)) for p in joint], 0.54)
            for k in (0, 1):
                y = 18.94 + k * 1.04
                self.box(
                    DISPLAY if k == 1 else GRAPHITE,
                    (98.84, y - (0.32 if k and self.seated else 0), z1 - 0.81),
                    (99.84, y + 0.42, z1 + 0.81),
                    0.09,
                )
        # Recessed seal at the centre of the joint cover.
        z = self.art.cz
        self.box(livery(STEEL, 6), (55.28, 30.73, z - 4.62), (61.51, 32.13, z + 4.62), 0.19, 0.47)
        for y in [14.06, 15.45]:
            self.box(STEEL, (98.78, y, 34.7), (99.97, y + 0.57, 41.3), 0.12, 0.15, 0)

    def fumarole(self):
        s = self.art
        self.rigid = "Fore"
        fore = [
            s.profile(x, fit)
            for x, fit in [(55, 0.61), (61, 0.9), (67, 1), (77, 1), (86, 1), (94, 1), (98, 1)]
        ]
        self.carcass(fore, [GRAPHITE, IVORY, IVORY, IVORY, COAT, COAT])
        self.hinge(False)
        self.reactor(round((s.core_x - 1) / 2) * 2 + 1, 19, 39)
        self.machinery(62, 18, 38)
        self.fum_cabin()
        for sg in (-1, 1):
            self.tracks(77.5, sg)
            z = 38 + sg * 15
            self.box(PLATE, (65, 20, z - 1.45), (73, 24, z + 1.45), 0.23)
            if self.seated:
                # The inspection hood sits on two risers, with clearance
                # in the middle for the transverse cable bundle.
                for post in (67.7, 70.34):
                    self.box(
                        STEEL, (post - 0.59, 16.9, z - 1.02), (post + 0.59, 20.25, z + 1.02), 0.12
                    )
            # Retain the section's cable trays at their physical brackets;
            # a thin cable alone is too small to hold a full voxel.
            self.box(STEEL, (67.15, 12.42, z - 1.11), (70.82, 17.42, z + 1.11), 0.28)
            self.box(livery(SLATE, 7, 2), (66.48, 15.87, z - 1.34), (71.43, 18.16, z + 1.34), 0.18)
            self.pipe(
                COPPER, [(62, 18, z), (76, 18, z), (83, 21, z - sg * 4), (90, 20, z - sg * 4)], 0.78
            )
            self.tube(DISPLAY, (87, 22, 38 + sg * 17.89), (92, 19.85, 38 + sg * 16), 0.37)
        self.rigid = "Aft"
        rear = [
            s.profile(x, fit)
            for x, fit in [(3, 1), (9, 1), (19, 1), (31, 1), (40, 0.9), (45, 0.64)]
        ]
        self.carcass(rear, [COAT, COAT, COAT, IVORY, GRAPHITE])
        self.service_door()
        self.hinge(True)
        self.impeller()
        self.cylinder(STEEL, 0, 9, 38, 19, 38, 5.75, 12, 0.21)
        for i in range(7):
            self.cylinder(
                COPPER if i % 3 == 0 else GRAPHITE,
                0,
                10 + i * 3.6,
                11.44 + i * 3.6,
                19,
                38,
                6.42,
                12,
                0.17,
            )
        for sg in (-1, 1):
            self.tracks(22.5, sg)
            z = 38 + sg * 10
            self.box(STEEL, (16.1, 16.9, z - 2), (34.6, 20.07, z + 2), 0.27)
            for x1 in (18, 26, 34):
                self.box(GRAPHITE, (x1 - 1.6, 13, z - 2), (x1 + 1.6, 18.86, z + 2), 0.29)
            self.box(STEEL, (37.62, 12.6, z - 1.35), (40.11, 18.25, z + 1.35), 0.11)
            self.box(SLATE, (36.72, 17.5, z - 1.41), (40.03, 20.22, z + 1.41), 0.19)
            self.pipe(
                COPPER,
                [(11, 18, z), (18, 18, z), (21, 21, z), (28, 21, z), (35, 18, z), (42, 18, z)],
                1.08,
            )
            self.cylinder(STEEL, 0, 1.35, 5.2, 19.9, z, 3.8, 10, 0.25)
            self.cylinder(GRAPHITE, 0, 0.92, 1.75, 19.9, z, 3.2, 10, 0.15)
            self.cylinder(DISPLAY, 0, 0.81, 0.94, 19.9, z, 1.83, 10, 0.04)
            self.box(
                GRAPHITE, (12, 30, 38 + sg * 17.4 - 1.55), (25, 32.99, 38 + sg * 17.4 + 1.55), 0.34
            )
            self.box(
                livery(STEEL, 7),
                (12.54, 32.8, 38 + sg * 17.4 - 1.22),
                (24.4, 33.33, 38 + sg * 17.4 + 1.22),
                0.16,
            )


def build_panel_tile(out):
    """Compile the two registered images into the unused last PBR atlas slot."""
    src = ART / "foundry"
    size = 256
    panels = READ(src / "panels.jpg", size)
    normals = READ(src / "normals.jpg", size)
    # Test that non-flat areas in the normal map have matching painted edges.
    edge = lambda i: max(abs(panels[i][1] - panels[i + d][1]) for d in (-1, 1, -size, size))
    raised = [
        i
        for i, (r, g, b) in enumerate(normals)
        if 0 < i // size < size - 1
        and 0 < i % size < size - 1
        and max(abs(r - 128), abs(g - 128)) > 15
    ]
    agreement = sum(edge(i) > 10 for i in raised) / max(1, len(raised))
    mesh.require(len(raised) > 800 and agreement > 0.55, "normal sheet drifted off the artwork")
    level = [
        (round(clamp(sum(c) / 3 * 1.065, 8, 255)), n[0], n[1]) for c, n in zip(panels, normals)
    ]
    raw = bytearray()
    while size:
        for p in level:
            raw.extend(p)
        if size == 1:
            break
        level = [
            tuple(
                (sum(v) + 2) // 4
                for v in zip(level[i], level[i + 1], level[i + size], level[i + size + 1])
            )
            for y in range(0, size, 2)
            for x in range(0, size, 2)
            for i in [x + y * size]
        ]
        size //= 2
    path = out / "foundry"
    path.mkdir(parents=True, exist_ok=True)
    (path / "ceramic.tile").write_bytes(raw)
    print(
        "surface",
        len(raw),
        "bytes",
        len(raised),
        "relief pixels, edge agreement",
        round(agreement, 4),
    )


def access_panel(iris):
    """The first half of each row is base colour, the other is its depth.
    Both are measured on the same pixel grid before applying a UV guard.
    """
    src = ART / "foundry/access.jpg"
    sheet = READ(src, 640)
    offset = 32 if iris else 352

    def read(dx):
        return [sheet[(y + offset) * 640 + x + dx + 32] for y in range(256) for x in range(256)]

    colour = read(0)
    relief = read(320)
    mask = {i for i, p in enumerate(colour) if not void(p)}
    raised = {i for i, p in enumerate(relief) if not void(p)}
    iou = len(mask & raised) / max(1, len(mask | raised))
    mesh.require(iou > 0.96 and len(mask) > 52000, "colour and depth of access door diverged")
    # Sample the cutting plane a few pixels inside its anti-aliased edges.
    cuts = []
    for y in range(4, 9):
        left, right = limits(x for x in range(256) if y * 256 + x in mask)
        cuts += [left + y, 255 - right + y]
    trim = median(cuts) / 256
    mesh.require(0.08 < trim < 0.2, "unexpected access door outline")
    report = {
        "hash": hashlib.sha256(src.read_bytes()).hexdigest(),
        "depth_iou": round(iou, 5),
        "corner": round(trim, 4),
    }
    # Centreline of the registered relief. A broad ring surrounds the iris.
    # For the crawler each narrow, separated run is an individual raised fin.
    row = [median(relief[y * 256 + x][1] for y in range(119, 137)) for x in range(256)]
    if iris:
        ring = [abs(x - 127.5) for x in range(50, 206) if row[x] > 195]
        mesh.require(len(ring) > 16, "brass bearing missing in rear elevation")
        report["bezel"] = round(median(ring) / 256, 4)
        report["relief"] = round((max(row) - row[128]) / 255, 4)
    else:
        strips = []
        for x in range(48, 208):
            if row[x] < 112:
                continue
            if not strips or strips[-1][-1] + 1 != x:
                strips.append([])
            strips[-1].append(x)
        strips = [r for r in strips if 2 < len(r) < 13]
        mesh.require(8 <= len(strips) <= 16, "radiator fins missing in depth pass")
        report["fins"] = [round((median(r) - 127.5) / 256, 4) for r in strips]
    return report, colour, relief, mask & raised


def access_tile(iris):
    _, colour, relief, mask = access_panel(iris)
    tile = []
    # Extend the border material into the unused chamfered UV corners.
    # A bilinear footprint near the rim must never fetch the chroma key.
    for y in range(256):
        for x in range(256):
            px, py = x, y
            while not (2 <= px < 254 and 2 <= py < 254) or any(
                (py + b) * 256 + px + a not in mask
                for a, b in ((0, 0), (-2, 0), (2, 0), (0, 2), (0, -2))
            ):
                mesh.require((px, py) != (128, 128), "centre of access door is missing")
                px += (px < 128) - (px > 128)
                py += (py < 128) - (py > 128)
            i = py * 256 + px
            slope = [(relief[i - k][1] - relief[i + k][1]) / 125 for k in (1, 256)]
            scale = 120 / hypot(*slope, 1)
            tile.append((*colour[i], *(round(128 + v * scale) for v in slope)))
    mesh.require(all(not void(p[:3]) for p in tile), "chroma key leaked into door texture")
    return tile


def mip_chain(tile):
    """One independent 256 px layer. Mix its base colour in linear light."""
    raw = bytearray()
    edge = 256
    linear = [(v / 255.0) ** 2.2 for v in range(256)]
    mesh.require(len(tile) == edge * edge, "unexpected panel tile size")
    while edge:
        for p in tile:
            raw.extend(p)
        if edge == 1:
            break
        smaller = []
        for y in range(0, edge, 2):
            for x in range(0, edge, 2):
                i = x + y * edge
                taps = [tile[i], tile[i + 1], tile[i + edge], tile[i + edge + 1]]
                rgb = [
                    round(255 * (sum(linear[p[k]] for p in taps) * 0.25) ** (1 / 2.2))
                    for k in range(3)
                ]
                xy = [(sum(p[k] for p in taps) + 2) // 4 for k in (3, 4)]
                smaller.append((*rgb, *xy))
        edge //= 2
        tile = smaller
    return raw


def build_liveries(out):
    """Ten 256x256 PBR tiles. Downsample each separately.
    Interpolating RGB in linear light preserves thin paint and metal seams.
    """
    raw = bytearray()
    for name in ("iris", "fumarole"):
        w = 512
        colours = READ(ART / name / "livery.jpg", w)
        normals = READ(ART / name / "relief.jpg", w)
        # Compare pronounced gradients with the local albedo, allowing for
        # anti-aliasing. A slipped light map must not engrave flat panels.
        ids = [
            i
            for i, (r, g, b) in enumerate(normals)
            if 0 < i // w < w - 1 and 0 < i % w < w - 1 and max(abs(r - 128), abs(g - 128)) > 26
        ]
        aligned = sum(
            max(
                abs(colours[i][1] - colours[i + d][1])
                for d in (-1, 1, -w, w, -w - 1, w + 1, -w + 1, w - 1)
            )
            > 9
            for i in ids
        ) / max(1, len(ids))
        mesh.require(
            len(ids) > 950 and aligned > 0.49 and median(n[2] for n in normals) > 225,
            f"unregistered relief for {name}: {aligned:.2%}",
        )
        print(name, "normal field agreement", round(aligned, 3), "samples", len(ids))
        neutral = [median(n[i] for n in normals) for i in (0, 1)]
        for patch in range(4):
            edge = w // 2
            tile = []
            for y in range(edge):
                for x in range(edge):
                    i = (patch // 2 * edge + y) * w + patch % 2 * edge + x
                    n = [
                        round(clamp(128 + 0.68 * (normals[i][a] - neutral[a]), 0, 255))
                        for a in range(2)
                    ]
                    tile.append((*colours[i], *n))
            raw.extend(mip_chain(tile))
    for iris in [True, False]:
        raw.extend(mip_chain(access_tile(iris)))
    (out / "foundry/livery.tile").write_bytes(raw)


def panel(finish, variant, axis=1):
    """Four Nano Banana swatches, projected in the original rigid rest frame."""
    mesh.require(1 <= finish <= 15 and 1 <= variant <= 4, "invalid surface panel")
    return finish + 16 * (variant + 4 * {1: 0, 2: 1, 0: 2}[axis])


def livery(finish, patch, axis=1):
    """Eight painted quadrants of the two modular material sheets."""
    mesh.require(1 <= finish <= 15 and 0 <= patch < 8, "invalid coloured panel")
    return finish + 16 * (13 + patch + 8 * {1: 0, 2: 1, 0: 2}[axis])


def vent_boxes(info):
    """Read the registered horizontal cut as explicit keep-clear volumes.
    Outside the heel and roof margins the mechanical skeleton takes priority.
    The limit along Y is the thickness of this specific section (200 mm).
    """
    base = 38 if info.iris else 18
    pitch = 0.21 if info.iris else 0.233
    for x in range(0, info.hi, 2):
        s = x + 1
        if not info.lo + 4 < s < info.hi - 4:
            continue
        if not info.iris and 39 <= s <= 61:
            continue
        px = info.pix(s)
        span = info.width(s) - 5
        row = None
        for z in range(0, 2 * info.cz + 2, 2):
            offset = z + 1 - info.cz
            clear = abs(offset) <= span and void(
                info.section[(info.cy + round(offset / pitch)) * N + px]
            )
            if clear and row is None:
                row = z
            if row is not None and not clear:
                yield (x, base, row), (x + 2, base + 2, z)
                row = None


def subtract(faces, box):
    """Subtract one rectangular void from a convex solid, capping all cuts."""
    lo, hi = box
    source = faces
    result = []
    for axis in (1, 0, 2):
        values = [p[axis] for _, face in faces for p in face]
        a, b = min(values), max(values)
        if b <= lo[axis] + mesh.EPS or a >= hi[axis] - mesh.EPS:
            return [source]
        if a < lo[axis] - mesh.EPS:
            part, faces = mesh.bisect(faces, axis, lo[axis])
            result.append(part)
        if b > hi[axis] + mesh.EPS:
            faces, part = mesh.bisect(faces, axis, hi[axis])
            result.append(part)
    return result


def carve_bays(model):
    """A marked open slot is removed from both the visual source and the hull.
    It cannot change a different rigid linkage or cut out a functional block.
    """
    boxes = list(vent_boxes(model.art))
    cuts = 0
    for key, parts in list(model.parts.items()):
        group, _, role = key
        if group not in ("Fore", "Aft", "Carapace") or role != 1:
            continue
        retained = []
        for piece in parts:
            points = [p for face, _ in piece for p in face]
            bounds = [(min(c), max(c)) for c in zip(*points)]
            candidates = [
                (lo, hi)
                for lo, hi in boxes
                if all(
                    b > lo[k] + mesh.EPS and a < hi[k] - mesh.EPS for k, (a, b) in enumerate(bounds)
                )
            ]
            if not candidates:
                retained.append(piece)
                continue
            original = [(None, face) for face, _ in piece]
            left = [original]
            for box in candidates:
                left = [part for solid in left for part in subtract(solid, box)]
            if len(left) == 1 and left[0] is original:
                retained.append(piece)
                continue
            cuts += 1
            for solid in left:
                if mesh.volume(solid) < 1e-6:
                    continue
                retained.append([(poly, normal(*poly[:3])) for _, poly in solid])
        if retained:
            model.parts[key] = retained
        else:
            del model.parts[key]
    model.art.audit["clearance"] = {"regions": len(boxes), "trimmed_solids": cuts}


def build(name, out):
    info = Sheet(name)
    m = Craft(info, seated=False)  # Reproduce the original field-study controls.
    title, code = {"iris": ("Ирис", "ИРС"), "fumarole": ("Фумарола", "ФМЛ")}[name]
    if name == "iris":
        m.iris()
    else:
        m.fumarole()
    carve_bays(m)
    out.mkdir(exist_ok=True, parents=True)
    source = out / "model.glb"
    glb(m, source, title=title, callsign=code, generator="RTS Vox / Foundry", palette=info.palette)
    metadata = {}
    groups = mesh.load_glb(source, metadata)
    mm = 200
    threshold = mesh.DEFAULT_COVERAGE
    size, side, body, pack, metrics = mesh.bake(groups, mm, threshold, metadata, fit=True)
    drive = mesh.DRIVES[len(groups)]
    print(name, size, "core", side, "cells", sum(map(bool, body)), len(pack), "bytes")
    for i, group in enumerate(metrics):
        print(
            i,
            "occupied",
            group["cells"],
            "remote",
            group["max_offset_cells"],
            "disconnected",
            group["disconnected"],
        )
    report = {
        "title": title,
        "drive": drive,
        "size": size,
        "pitch_mm": mm,
        "coverage": threshold,
        "surface_fit": "six-views-v1",
        "cells": sum(map(bool, body)),
        "groups": metrics,
        "source_hash": hashlib.sha256(source.read_bytes()).hexdigest(),
        "pack_hash": hashlib.sha256(pack).hexdigest(),
        "comparison": audit(groups, body, size, mm, info, void),
        "images": info.audit,
    }
    # These are gates for this pair of designs. Other Studio assets may
    # intentionally have open trim, larger projections or a different pitch.
    check = report["comparison"]
    mesh.require(
        all(m["max_offset_cells"] <= 1.733 and not m["disconnected"] for m in metrics),
        "unconnected part or detail without an adjacent physical owner",
    )
    mesh.require(
        min(s["iou"] for s in check["silhouettes"].values()) > 0.92,
        "visible silhouette diverged from its hit grid",
    )
    mesh.require(
        check["bays"]["section_open"] == check["bays"]["preserved_open"] > 0,
        "machinery fills a marked air channel",
    )
    text = mesh.scene(size, side, body, mm, drive, [(208, 256, True, 2)])
    (out / "scene.ron").write_text(text, encoding="utf-8", newline="\n")
    (out / "model.vxp").write_bytes(pack)
    (out / "binding.json").write_text(
        json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("machine", choices=["iris", "fumarole", "both"])
    parser.add_argument("--out", type=Path, default=ART)
    args = parser.parse_args()
    build_panel_tile(args.out)
    build_liveries(args.out)
    for name in ["iris", "fumarole"] if args.machine == "both" else [args.machine]:
        build(name, args.out / name)


if __name__ == "__main__":
    main()
