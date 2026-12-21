"""Organic smooth-welded conifers, multi-lobed shrubs, arched grass tufts, and 3 chiseled rock variants."""
import math
from .geometry import cone, quad, ring, shade, triangle, weld_normals


def _bark_trunk(out, r_base, r_mid, y0, y_mid, y_top, sides, tint):
    start = len(out)
    ring0 = []
    ring1 = []
    for i in range(sides):
        a = math.tau * i / sides
        flare = 1.0 + 0.16 * math.cos(3.0 * a + 0.4)
        ring0.append((r_base * flare * math.cos(a), y0, r_base * flare * math.sin(a)))
        ring1.append((r_mid * math.cos(a) + 0.008, y_mid, r_mid * math.sin(a) - 0.006))
    c0 = shade(tint, 0.64)
    c1 = shade(tint, 0.95)
    c2 = shade(tint, 0.82)
    for i in range(sides):
        j = (i + 1) % sides
        u0 = 0.03 + 0.44 * (i / sides)
        u1 = 0.03 + 0.44 * ((i + 1) / sides)
        quad(
            out, ring0[i], ring0[j], ring1[j], ring1[i], tint,
            uvs=((u0, 0.0), (u1, 0.0), (u1, 1.8), (u0, 1.8)),
            colors=(c0, c0, c1, c1),
        )
        triangle(
            out, ring1[i], ring1[j], (0.0, y_top, 0.0), tint,
            uvs=((u0, 1.8), (u1, 1.8), (0.5 * (u0 + u1), 3.4)),
            colors=(c1, c1, c2),
        )
        triangle(
            out, ring0[j], ring0[i], (0.0, y0, 0.0), tint,
            uvs=((u1, 0.0), (u0, 0.0), (0.25, 0.0)),
            colors=(c0, c0, c0),
        )
    weld_normals(out, start, len(out), crease_cos=0.20)


def _drooping_whorl(out, cx, cz, y_tip, r_outer, h_whorl, count, phase, tint):
    """Curved 2-stage drooping conifer bough whorl with scalloped tips and closed dark soffit."""
    start = len(out)
    apex = (cx, y_tip + h_whorl, cz)
    mid_ring = []
    outer_ring = []
    for i in range(count):
        a = phase + math.tau * i / count
        lobe = 0.5 * (1.0 + math.sin(math.tau * ((i * 5) % count) / count + phase * 0.7))
        scallop = 0.5 * (1.0 - math.cos(math.tau * ((i * 3) % count) / count))
        r_o = r_outer * (0.76 + 0.28 * lobe - 0.14 * scallop)
        r_m = r_o * 0.54
        y_o = y_tip - 0.045 * r_outer * (1.0 - 0.5 * lobe) + 0.03 * r_outer * scallop
        y_m = y_tip + h_whorl * 0.52 + 0.015 * r_outer * lobe
        mid_ring.append((cx + r_m * math.cos(a), y_m, cz + r_m * math.sin(a)))
        outer_ring.append((cx + r_o * math.cos(a), y_o, cz + r_o * math.sin(a)))

    c_apex = shade(tint, 0.86)
    c_mid = shade(tint, 1.06, warm=0.25)
    c_tip = shade(tint, 0.96, warm=0.15)
    c_under = shade(tint, 0.58)
    c_core = shade(tint, 0.48)
    y_core = y_tip + h_whorl * 0.16

    for i in range(count):
        j = (i + 1) % count
        u0 = 0.53 + 0.44 * (i / count)
        u1 = 0.53 + 0.44 * ((i + 1) / count)
        um = 0.5 * (u0 + u1)
        triangle(
            out, mid_ring[i], mid_ring[j], apex, tint,
            uvs=((u0, 0.55), (u1, 0.55), (um, 0.96)),
            colors=(c_mid, c_mid, c_apex),
        )
        quad(
            out, outer_ring[i], outer_ring[j], mid_ring[j], mid_ring[i], tint,
            uvs=((u0, 0.06), (u1, 0.06), (u1, 0.55), (u0, 0.55)),
            colors=(c_tip, c_tip, c_mid, c_mid),
        )
        triangle(
            out, outer_ring[j], outer_ring[i], (cx, y_core, cz), tint,
            uvs=((u1, 0.06), (u0, 0.06), (um, 0.45)),
            colors=(c_under, c_under, c_core),
        )
    weld_normals(out, start, len(out), crease_cos=0.22)


def pine(lod):
    out = []
    _bark_trunk(
        out,
        r_base=(0.095, 0.088, 0.082)[lod],
        r_mid=(0.056, 0.052, 0.048)[lod],
        y0=-0.035,
        y_mid=0.46,
        y_top=0.97,
        sides=(10, 6, 5)[lod],
        tint=0x664834,
    )
    palette = [0x1f3d2f, 0x264b38, 0x2f5840, 0x396547, 0x44714c, 0x4f7c51]
    if lod == 2:
        # Compact closed (`close=True`) far LOD matching near/mid silhouette & color gradient
        for j in range(4):
            t = j / 4.0
            y = 0.19 + 0.63 * t
            radius = 0.50 * (1.0 - 0.76 * t)
            tip = (0.0, min(1.0, y + 0.34 - 0.10 * t), 0.0)
            shade_col = palette[min(int(6 * t), 5)]
            pts = list(ring(0.0, y, 0.0, radius, 6, j * 2.39996, ragged=0.22, droop=0.06))
            cone(out, pts, tip, shade_col, close=True, ao_inner=0.60, smooth=True)
        return out

    tiers, count = [(8, 14), (5, 10)][lod]
    for j in range(tiers):
        t = j / tiers
        y = 0.18 + 0.68 * t
        # Slightly fuller lower-mid crown tapering organically to the spire leader
        envelope = (1.0 - 0.80 * t) * (0.94 + 0.12 * math.sin(t * math.pi))
        radius = 0.51 * envelope
        h_whorl = min(1.0 - y, 0.30 - 0.11 * t)
        shade_col = palette[min(int(len(palette) * t), len(palette) - 1)]
        phase = j * 2.39996
        _drooping_whorl(out, 0.0, 0.0, y, radius, h_whorl, count, phase, shade_col)
        if lod == 0 and j < tiers - 1:
            tufts = 6 if j < 5 else 4
            for i in range(tufts):
                a = phase + 0.35 + math.tau * i / tufts
                reach = radius * (0.58 + 0.10 * ((i + j) % 2))
                tx, tz = reach * math.cos(a), reach * math.sin(a)
                sub_pts = list(ring(tx, y + 0.015, tz, radius * 0.30, 6, a, ragged=0.24, droop=0.08))
                cone(
                    out, sub_pts,
                    (0.32 * tx, min(0.99, y + h_whorl * 0.68), 0.32 * tz),
                    shade(shade_col, 1.04, warm=0.15),
                    close=True, ao_inner=0.58, smooth=True,
                )
    return out


def _foliage_dome(out, cx, y0, cz, rx, h, sides, phase, tint):
    start = len(out)
    low = []
    mid = []
    for i in range(sides):
        a = phase + math.tau * i / sides
        wobble = 0.86 + 0.20 * math.sin(3.0 * a + phase)
        r0 = rx * 0.82 * wobble
        r1 = rx * 1.02 * wobble
        low.append((cx + r0 * math.cos(a), y0, cz + r0 * math.sin(a)))
        mid.append((cx + r1 * math.cos(a), y0 + h * 0.46, cz + r1 * math.sin(a)))
    top = (cx + 0.04 * rx * math.cos(phase), y0 + h, cz + 0.04 * rx * math.sin(phase))
    c_bot = shade(tint, 0.62)
    c_mid = shade(tint, 0.96)
    c_top = shade(tint, 1.10, warm=0.25)
    for i in range(sides):
        j = (i + 1) % sides
        u0 = 0.54 + 0.42 * (i / sides)
        u1 = 0.54 + 0.42 * ((i + 1) / sides)
        quad(
            out, low[i], low[j], mid[j], mid[i], tint,
            uvs=((u0, 0.05), (u1, 0.05), (u1, 0.52), (u0, 0.52)),
            colors=(c_bot, c_bot, c_mid, c_mid),
        )
        triangle(
            out, mid[i], mid[j], top, tint,
            uvs=((u0, 0.52), (u1, 0.52), (0.5 * (u0 + u1), 0.96)),
            colors=(c_mid, c_mid, c_top),
        )
        triangle(
            out, low[j], low[i], (cx, y0, cz), tint,
            uvs=((u1, 0.05), (u0, 0.05), (0.75, 0.25)),
            colors=(c_bot, c_bot, c_bot),
        )
    weld_normals(out, start, len(out), crease_cos=0.15)


def shrub():
    out = []
    _bark_trunk(out, 0.085, 0.045, -0.18, 0.24, 0.48, 5, 0x54422e)
    shades = [0x3d5830, 0x4c6633, 0x5c753b, 0x456033]
    # Central crown + 6 surrounding rounded organic foliage cushions
    _foliage_dome(out, 0.0, 0.08, 0.0, 0.32, 0.72, 8, 0.5, 0x4f6b36)
    for i in range(6):
        a = i * 1.0472 + 0.18 * ((i * 3) % 4)
        dist = 0.23 + 0.04 * (i % 2)
        cx, cz = dist * math.cos(a), dist * math.sin(a)
        rx = 0.25 + 0.03 * ((i + 1) % 3)
        h = 0.54 + 0.07 * (i % 3)
        _foliage_dome(out, cx, -0.05, cz, rx, h, 7, a * 1.7, shades[i % len(shades)])
    return out


def grass():
    out = []
    palette = [0x6b7f3e, 0x829149, 0x586f38, 0x93944f]
    for i in range(12):
        a = i * 2.39996
        dx, dz = math.cos(a), math.sin(a)
        px, pz = -dz, dx
        r0 = 0.06 + 0.08 * ((i % 3) / 2.0)
        bx, bz = r0 * dx, r0 * dz
        lean = 0.24 + 0.16 * ((i * 5) % 4) / 3.0
        h = 0.54 + 0.36 * ((i * 3) % 5) / 4.0
        w0, w1 = 0.055, 0.032
        col = palette[i % len(palette)]
        c_root = shade(col, 0.66)
        c_mid = shade(col, 0.96)
        c_tip = shade(col, 1.12, warm=0.3)
        p0 = (bx - w0 * px, -0.14, bz - w0 * pz)
        p1 = (bx + w0 * px, -0.14, bz + w0 * pz)
        m0 = (bx + 0.42 * lean * dx - w1 * px, 0.42 * h, bz + 0.42 * lean * dz - w1 * pz)
        m1 = (bx + 0.42 * lean * dx + w1 * px, 0.42 * h, bz + 0.42 * lean * dz + w1 * pz)
        tip = (bx + lean * dx, h, bz + lean * dz)
        quad(
            out, p0, p1, m1, m0, col,
            uvs=((0.56, 0.04), (0.72, 0.04), (0.70, 0.52), (0.58, 0.52)),
            colors=(c_root, c_root, c_mid, c_mid),
        )
        triangle(
            out, m0, m1, tip, col,
            uvs=((0.58, 0.52), (0.70, 0.52), (0.64, 0.96)),
            colors=(c_mid, c_mid, c_tip),
        )
    return out


def _rock_polyhedron(sides, radii, heights, skew, base_tint, crease=0.70):
    """Stratified chiseled rock solid with beveled fracture planes and contact AO."""
    out = []
    rings = []
    for li, (ry, h_y, sx, sz, ph) in enumerate(zip(radii, heights, skew[0], skew[1], skew[2])):
        pts = []
        for i in range(sides):
            a = ph + math.tau * i / sides
            # Asymmetric chiseled rock facets (no regular pup-tent symmetry!)
            facet = (
                1.0
                + 0.16 * math.cos(2.0 * a + 0.7 * li)
                - 0.11 * math.sin(3.0 * a + 1.3)
                + 0.07 * math.cos(5.0 * a - 0.9 * li)
            )
            rx = ry * facet * (1.0 + sx * math.cos(a))
            rz = ry * facet * (0.92 + sz * math.sin(a))
            dy = 0.055 * ry * math.sin(2.0 * a + li * 1.1)
            pts.append((rx * math.cos(a) + sx * 0.04, h_y + dy, rz * math.sin(a) + sz * 0.03))
        rings.append(pts)

    ring_ao = [0.60, 0.76, 0.94, 1.05]
    for li in range(len(rings) - 1):
        r_lo, r_hi = rings[li], rings[li + 1]
        c_lo = shade(base_tint, ring_ao[li])
        c_hi = shade(base_tint, ring_ao[li + 1], warm=0.1 if li >= 1 else 0.0)
        for i in range(sides):
            j = (i + 1) % sides
            quad(
                out, r_lo[i], r_lo[j], r_hi[j], r_hi[i], base_tint,
                colors=(c_lo, c_lo, c_hi, c_hi),
                uv_scale=(2.2, 2.2),
            )
    top_ring = rings[-1]
    bot_ring = rings[0]
    apex = (skew[0][-1] * 0.06, heights[-1] + 0.11, skew[1][-1] * 0.05)
    nadir = (0.0, heights[0] - 0.18, 0.0)
    c_top = shade(base_tint, 1.08, warm=0.15)
    c_rim = shade(base_tint, ring_ao[-1])
    c_bot = shade(base_tint, 0.54)
    for i in range(sides):
        j = (i + 1) % sides
        triangle(out, top_ring[i], top_ring[j], apex, base_tint,
                 colors=(c_rim, c_rim, c_top), uv_scale=(2.2, 2.2))
        triangle(out, bot_ring[j], bot_ring[i], nadir, base_tint,
                 colors=(c_bot, c_bot, c_bot), uv_scale=(2.0, 2.0))
    weld_normals(out, 0, len(out), crease_cos=crease)
    return out


def boulder():
    return _rock_polyhedron(
        sides=11,
        radii=(0.46, 0.53, 0.41, 0.22),
        heights=(-0.22, 0.12, 0.56, 0.84),
        skew=((0.06, 0.10, -0.08, 0.12), (-0.05, 0.08, 0.11, -0.06), (0.0, 0.18, 0.34, 0.52)),
        base_tint=0x827f77,
        crease=0.68,
    )


def boulder_slab():
    return _rock_polyhedron(
        sides=10,
        radii=(0.50, 0.56, 0.48, 0.30),
        heights=(-0.20, 0.08, 0.42, 0.64),
        skew=((-0.10, -0.12, 0.09, 0.14), (0.08, -0.06, -0.10, 0.08), (0.3, 0.35, 0.42, 0.50)),
        base_tint=0x888379,
        crease=0.74,
    )


def boulder_angular():
    return _rock_polyhedron(
        sides=9,
        radii=(0.42, 0.51, 0.35, 0.16),
        heights=(-0.22, 0.16, 0.62, 0.90),
        skew=((0.12, -0.09, 0.15, -0.14), (0.09, 0.12, -0.08, 0.11), (0.6, 0.82, 1.05, 1.25)),
        base_tint=0x7b7972,
        crease=0.78,
    )
