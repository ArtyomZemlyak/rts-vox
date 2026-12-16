import math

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
    PLATE,
    RUBBER,
    SLATE,
    STEEL,
)


def _cyclic_to_xyz(axis, s, a, b):
    if axis == 0:
        return (s, a, b)
    if axis == 1:
        return (b, s, a)
    return (a, b, s)


def _cyclic_box(axis, s0, s1, a0, a1, b0, b1):
    if s0 > s1:
        s0, s1 = s1, s0
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    return _cyclic_to_xyz(axis, s0, a0, b0), _cyclic_to_xyz(axis, s1, a1, b1)


def _safe_box(m, mat, lo, hi, bevel=0.0, cut=0.0, axis=1, label="panel"):
    x0, y0, z0 = float(lo[0]), float(lo[1]), float(lo[2])
    x1, y1, z1 = float(hi[0]), float(hi[1]), float(hi[2])
    if x0 > x1:
        x0, x1 = x1, x0
    if y0 > y1:
        y0, y1 = y1, y0
    if z0 > z1:
        z0, z1 = z1, z0
    dx, dy, dz = x1 - x0, y1 - y0, z1 - z0
    if dx < 0.04 or dy < 0.04 or dz < 0.04:
        return False
    tw = min(dy, dz) if axis == 0 else (min(dx, dz) if axis == 1 else min(dx, dy))
    c = max(0.0, float(cut))
    if c > 0.0:
        c = min(c, 0.34 * tw)
        if c < 0.018:
            c = 0.0
    bv = max(0.0, float(bevel))
    if bv > 0.0:
        bv = min(bv, 0.26 * min(dx, dy, dz))
        if c > 0.0 and 2.0 * (c + bv) >= 0.88 * tw:
            bv = max(0.0, 0.42 * tw - c)
        if bv < 0.015:
            bv = 0.0
    m.box(mat, (x0, y0, z0), (x1, y1, z1), bevel=bv, cut=c, axis=axis, label=label)
    return True


def _convex_hull_2d(pts):
    cleaned = []
    for p in pts:
        u, v = float(p[0]), float(p[1])
        dup = False
        for q in cleaned:
            if abs(u - q[0]) < 1e-4 and abs(v - q[1]) < 1e-4:
                dup = True
                break
        if not dup:
            cleaned.append((u, v))
    if len(cleaned) < 3:
        return []
    cleaned.sort()

    def cross(o, a, b):
        return (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])

    lower = []
    for p in cleaned:
        while len(lower) >= 2 and cross(lower[-2], lower[-1], p) <= 1e-5:
            lower.pop()
        lower.append(p)
    upper = []
    for p in reversed(cleaned):
        while len(upper) >= 2 and cross(upper[-2], upper[-1], p) <= 1e-5:
            upper.pop()
        upper.append(p)
    hull = lower[:-1] + upper[:-1]
    if len(hull) < 3:
        return []
    area2 = 0.0
    min_edge = 1e9
    n = len(hull)
    for i in range(n):
        p0 = hull[i]
        p1 = hull[(i + 1) % n]
        area2 += p0[0] * p1[1] - p1[0] * p0[1]
        d = math.hypot(p1[0] - p0[0], p1[1] - p0[1])
        min_edge = min(min_edge, d)
    if area2 <= 2e-3 or min_edge < 0.03:
        return []
    return hull


def _safe_extrusion(m, mat, axis, low, high, outline, bevel=0.0, label="panel"):
    lo, hi = float(low), float(high)
    if lo > hi:
        lo, hi = hi, lo
    span = hi - lo
    if span < 0.04:
        return False
    hull = _convex_hull_2d(outline)
    if len(hull) < 3:
        return False
    us = [p[0] for p in hull]
    vs = [p[1] for p in hull]
    su = max(us) - min(us)
    sv = max(vs) - min(vs)
    min_edge = min(
        math.hypot(
            hull[(i + 1) % len(hull)][0] - hull[i][0], hull[(i + 1) % len(hull)][1] - hull[i][1]
        )
        for i in range(len(hull))
    )
    bv = max(0.0, float(bevel))
    if bv > 0.0:
        bv = min(bv, 0.20 * span, 0.20 * min_edge, 0.16 * min(su, sv))
        if bv < 0.015:
            bv = 0.0
    m.extrusion(mat, axis, lo, hi, hull, bevel=bv, label=label)
    return True


def _safe_cyl(m, mat, axis, lo, hi, c0, c1, r, sides=12, bevel=0.0, label="rotor"):
    a, b = float(lo), float(hi)
    if a > b:
        a, b = b, a
    rad = float(r)
    if b - a < 0.04 or rad < 0.04:
        return False
    bv = max(0.0, float(bevel))
    if bv > 0.0:
        bv = min(bv, 0.24 * min(b - a, rad))
        if bv < 0.015:
            bv = 0.0
    m.cylinder(
        mat, axis, a, b, float(c0), float(c1), rad, sides=max(6, int(sides)), bevel=bv, label=label
    )
    return True


def _safe_tube(m, mat, p, q, radius, sides=8):
    px, py, pz = float(p[0]), float(p[1]), float(p[2])
    qx, qy, qz = float(q[0]), float(q[1]), float(q[2])
    d = math.sqrt((qx - px) ** 2 + (qy - py) ** 2 + (qz - pz) ** 2)
    rad = float(radius)
    if d < 0.05 or rad < 0.03:
        return False
    m.tube(mat, (px, py, pz), (qx, qy, qz), rad, sides=max(6, int(sides)))
    return True


def _chamfer_poly(a0, a1, b0, b1, ca=0.35, cb=0.35):
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    da, db = a1 - a0, b1 - b0
    ca = min(max(0.0, ca), 0.34 * da)
    cb = min(max(0.0, cb), 0.34 * db)
    if ca < 0.04 or cb < 0.04:
        return [(a0, b0), (a1, b0), (a1, b1), (a0, b1)]
    return [
        (a0 + ca, b0),
        (a1 - ca, b0),
        (a1, b0 + cb),
        (a1, b1 - cb),
        (a1 - ca, b1),
        (a0 + ca, b1),
        (a0, b1 - cb),
        (a0, b0 + cb),
    ]


def _sample_top(g, x0, x1, z0, z1, nx=3, nz=3, min_frac=0.6, max_spread=3.0):
    if x0 > x1:
        x0, x1 = x1, x0
    if z0 > z1:
        z0, z1 = z1, z0
    vals = []
    total = nx * nz
    for ix in range(nx):
        fx = 0.5 if nx == 1 else ix / (nx - 1)
        x = x0 + (x1 - x0) * (0.08 + 0.84 * fx)
        for iz in range(nz):
            fz = 0.5 if nz == 1 else iz / (nz - 1)
            z = z0 + (z1 - z0) * (0.08 + 0.84 * fz)
            t = g.top(x, z)
            if t is not None:
                vals.append(float(t))
    if len(vals) < max(1, math.ceil(total * min_frac)):
        return None
    vals.sort()
    vmin, vmax = vals[0], vals[-1]
    if vmax - vmin > max_spread:
        return None
    med = vals[len(vals) // 2]
    return (vmax, vmin, med)


def _sample_edge(g, axis, sign, a0, a1, b0, b1, na=3, nb=3, min_frac=0.6, max_spread=2.5):
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    vals = []
    total = na * nb
    for ia in range(na):
        fa = 0.5 if na == 1 else ia / (na - 1)
        a = a0 + (a1 - a0) * (0.08 + 0.84 * fa)
        for ib in range(nb):
            fb = 0.5 if nb == 1 else ib / (nb - 1)
            b = b0 + (b1 - b0) * (0.08 + 0.84 * fb)
            v = g.edge(axis, sign, a, b)
            if v is not None:
                vals.append(float(v))
    if len(vals) < max(1, math.ceil(total * min_frac)):
        return None
    vals.sort()
    vmin, vmax = vals[0], vals[-1]
    if vmax - vmin > max_spread:
        return None
    if sign > 0:
        return (vmax, vmin, vals[len(vals) // 2])
    return (vmin, vmax, vals[len(vals) // 2])


def _edge_span(outer, inner, sign, embed, out):
    step = abs(outer - inner)
    eff_out = min(out, max(0.20, 1.12 - step * 0.65))
    if sign > 0:
        return (inner - embed, outer + eff_out)
    return (outer - eff_out, inner + embed)


def _find_top_band(g, x0, x1, z0, z1, y_lo, y_hi, step=1.5):
    xs, zs, ys = [], [], []
    x = x0 + 0.5
    while x <= x1 - 0.5:
        z = z0 + 0.5
        while z <= z1 - 0.5:
            t = g.top(x, z)
            if t is not None and y_lo <= t <= y_hi:
                xs.append(x)
                zs.append(z)
                ys.append(float(t))
            z += step
        x += step
    if len(ys) < 3:
        return None
    ys.sort()
    return (min(xs), max(xs), min(zs), max(zs), ys[len(ys) // 2], ys[-1], len(ys))


def _probe_emitter_slice(g, x, z_lo, z_hi, y_lo, y_hi):
    ys_hi, ys_lo, zs_hit = [], [], []
    z = z_lo
    while z <= z_hi:
        t = g.top(x, z)
        b = g.edge(1, -1, z, x)
        if t is not None and b is not None and t > y_lo and b < y_hi:
            ys_hi.append(float(t))
            ys_lo.append(float(b))
            zs_hit.append(float(z))
        z += 0.75
    if not ys_hi:
        return None
    cy = 0.5 * (min(ys_lo) + max(ys_hi))
    z_min_e = g.edge(2, -1, x, cy)
    z_max_e = g.edge(2, 1, x, cy)
    zl = float(z_min_e) if z_min_e is not None else min(zs_hit)
    zh = float(z_max_e) if z_max_e is not None else max(zs_hit) + 1.0
    return (min(ys_lo), max(ys_hi), zl, zh)


def _add_louver_vent(
    m,
    g,
    axis,
    sign,
    a0,
    a1,
    b0,
    b1,
    n_slats=4,
    slat_along_b=True,
    frame_mat=ALLOY,
    back_mat=GRAPHITE,
    slat_mat=STEEL,
    out=0.54,
    embed=0.28,
    max_spread=2.0,
):
    res = _sample_edge(
        g, axis, sign, a0, a1, b0, b1, na=3, nb=3, min_frac=0.65, max_spread=max_spread
    )
    if res is None:
        return False
    outer, inner, _ = res
    da, db = a1 - a0, b1 - b0
    if da < 1.2 or db < 1.2:
        return False
    fw = min(0.42, 0.14 * min(da, db))
    # Recessed dark plenum
    bs0, bs1 = _edge_span(outer, inner, sign, embed * 0.8, min(0.20, out * 0.38))
    lo, hi = _cyclic_box(axis, bs0, bs1, a0 + fw * 0.5, a1 - fw * 0.5, b0 + fw * 0.5, b1 - fw * 0.5)
    _safe_box(m, back_mat, lo, hi, bevel=0.0, axis=axis, label="vent_back")
    # Frame stiles & rails with staggered depths to avoid coplanar faces
    fs0, fs1 = _edge_span(outer, inner, sign, embed, out)
    fr0, fr1 = _edge_span(outer, inner, sign, embed * 0.85, out - 0.06)
    lo, hi = _cyclic_box(axis, fs0, fs1, a0, a1, b0, b0 + fw)
    _safe_box(m, frame_mat, lo, hi, bevel=0.06, axis=axis, label="vent_frame")
    lo, hi = _cyclic_box(axis, fs0, fs1, a0, a1, b1 - fw, b1)
    _safe_box(m, frame_mat, lo, hi, bevel=0.06, axis=axis, label="vent_frame")
    lo, hi = _cyclic_box(axis, fr0, fr1, a0, a0 + fw, b0 + fw - 0.05, b1 - fw + 0.05)
    _safe_box(m, frame_mat, lo, hi, bevel=0.05, axis=axis, label="vent_frame")
    lo, hi = _cyclic_box(axis, fr0, fr1, a1 - fw, a1, b0 + fw - 0.05, b1 - fw + 0.05)
    _safe_box(m, frame_mat, lo, hi, bevel=0.05, axis=axis, label="vent_frame")
    # Louver slats
    ss0, ss1 = _edge_span(outer, inner, sign, embed * 0.3, out * 0.72)
    n = max(2, int(n_slats))
    if slat_along_b:
        ia0, ia1 = a0 + fw + 0.12, a1 - fw - 0.12
        step = (ia1 - ia0) / n
        thick = min(0.28, step * 0.42)
        for i in range(n):
            ca = ia0 + (i + 0.5) * step
            lo, hi = _cyclic_box(
                axis, ss0, ss1, ca - 0.5 * thick, ca + 0.5 * thick, b0 + fw - 0.03, b1 - fw + 0.03
            )
            _safe_box(m, slat_mat, lo, hi, bevel=0.04, axis=axis, label="vent_slat")
    else:
        ib0, ib1 = b0 + fw + 0.12, b1 - fw - 0.12
        step = (ib1 - ib0) / n
        thick = min(0.28, step * 0.42)
        for i in range(n):
            cb = ib0 + (i + 0.5) * step
            lo, hi = _cyclic_box(
                axis, ss0, ss1, a0 + fw - 0.03, a1 - fw + 0.03, cb - 0.5 * thick, cb + 0.5 * thick
            )
            _safe_box(m, slat_mat, lo, hi, bevel=0.04, axis=axis, label="vent_slat")
    return True


def _add_armor_panel(
    m,
    g,
    axis,
    sign,
    a0,
    a1,
    b0,
    b1,
    mat=PLATE,
    trim_mat=None,
    out=0.62,
    embed=0.30,
    chamfer=0.55,
    bevel=0.10,
    max_spread=2.2,
    label="armor",
):
    res = _sample_edge(
        g, axis, sign, a0, a1, b0, b1, na=3, nb=3, min_frac=0.6, max_spread=max_spread
    )
    if res is None:
        return False
    outer, inner, _ = res
    s0, s1 = _edge_span(outer, inner, sign, embed, out)
    poly = _chamfer_poly(a0, a1, b0, b1, chamfer, chamfer)
    ok = _safe_extrusion(m, mat, axis, s0, s1, poly, bevel=bevel, label=label)
    if ok and trim_mat is not None and (a1 - a0) > 1.8 and (b1 - b0) > 1.8:
        ins_a = min(0.55, 0.18 * (a1 - a0))
        ins_b = min(0.55, 0.18 * (b1 - b0))
        t0, t1 = _edge_span(outer, inner, sign, -0.05, min(1.08, out + 0.22))
        tpoly = _chamfer_poly(
            a0 + ins_a, a1 - ins_a, b0 + ins_b, b1 - ins_b, chamfer * 0.55, chamfer * 0.55
        )
        _safe_extrusion(m, trim_mat, axis, t0, t1, tpoly, bevel=bevel * 0.7, label="armor_trim")
    return ok


def _add_optic_pod(
    m,
    g,
    axis,
    sign,
    ca,
    cb,
    wa,
    wb,
    hood_mat=ALLOY,
    lens_mat=OPTIC,
    glass_mat=GLASS,
    out=0.78,
    embed=0.30,
):
    a0, a1 = ca - 0.5 * wa, ca + 0.5 * wa
    b0, b1 = cb - 0.5 * wb, cb + 0.5 * wb
    res = _sample_edge(g, axis, sign, a0, a1, b0, b1, na=3, nb=3, min_frac=0.6, max_spread=2.2)
    if res is None:
        return False
    outer, inner, _ = res
    s0, s1 = _edge_span(outer, inner, sign, embed, out)
    lo, hi = _cyclic_box(axis, s0, s1, a0, a1, b0, b1)
    _safe_box(
        m, hood_mat, lo, hi, bevel=0.10, cut=0.22 * min(wa, wb), axis=axis, label="optic_hood"
    )
    # Dark optical recess
    r0, r1 = _edge_span(outer, inner, sign, -0.04, min(1.02, out + 0.10))
    lo, hi = _cyclic_box(
        axis, r0, r1, a0 + 0.22 * wa, a1 - 0.22 * wa, b0 + 0.18 * wb, b1 - 0.18 * wb
    )
    _safe_box(m, GRAPHITE, lo, hi, bevel=0.04, axis=axis, label="optic_recess")
    # Primary lens + secondary lens
    rad_main = min(0.28 * wa, 0.24 * wb, 0.75)
    l0, l1 = _edge_span(outer, inner, sign, -0.10, min(1.10, out + 0.20))
    off_b = -0.14 * wb if wb >= wa else 0.0
    off_a = -0.14 * wa if wa > wb else 0.0
    _safe_cyl(
        m,
        lens_mat,
        axis,
        l0,
        l1,
        ca + off_a,
        cb + off_b,
        rad_main,
        sides=12,
        bevel=0.04,
        label="optic_lens",
    )
    g0, g1 = _edge_span(outer, inner, sign, -0.12, min(1.14, out + 0.24))
    _safe_cyl(
        m,
        glass_mat,
        axis,
        g0,
        g1,
        ca + off_a,
        cb + off_b,
        rad_main * 0.62,
        sides=10,
        bevel=0.02,
        label="optic_glass",
    )
    # Secondary rangefinder optic
    _safe_cyl(
        m,
        glass_mat,
        axis,
        l0,
        l1,
        ca - off_a * 1.15,
        cb - off_b * 1.15,
        rad_main * 0.56,
        sides=10,
        bevel=0.02,
        label="optic_sub",
    )
    return True


def _add_catwalk(m, g, x0, x1, z0, z1, along_x=True, rail_sign=1, n_treads=5):
    res = _sample_top(
        g,
        x0,
        x1,
        z0,
        z1,
        nx=4 if along_x else 2,
        nz=2 if along_x else 4,
        min_frac=0.65,
        max_spread=1.8,
    )
    if res is None:
        return False
    ymax, ymin, _ = res
    # Sub-frame
    _safe_box(
        m,
        GRAPHITE,
        (x0 + 0.1, ymin - 0.28, z0 + 0.1),
        (x1 - 0.1, ymax + 0.16, z1 - 0.1),
        bevel=0.03,
        label="walk_sub",
    )
    # Slatted walkway treads
    if along_x:
        span = (x1 - x0) / max(1, n_treads)
        for i in range(n_treads):
            tx0 = x0 + i * span + 0.14
            tx1 = x0 + (i + 1) * span - 0.14
            _safe_box(
                m,
                STEEL,
                (tx0, ymax + 0.06, z0 + 0.22),
                (tx1, ymax + 0.30, z1 - 0.22),
                bevel=0.03,
                label="walk_tread",
            )
        rz = z1 - 0.26 if rail_sign > 0 else z0 + 0.26
        _safe_box(
            m,
            ORANGE,
            (x0 + 0.08, ymax + 0.52, rz - 0.14),
            (x1 - 0.08, ymax + 0.74, rz + 0.14),
            bevel=0.03,
            label="walk_rail",
        )
        for i in range(min(4, max(2, n_treads - 1))):
            px = x0 + 0.35 + (x1 - x0 - 0.70) * (i / max(1, min(4, max(2, n_treads - 1)) - 1))
            _safe_box(
                m,
                STEEL,
                (px - 0.12, ymax + 0.12, rz - 0.12),
                (px + 0.12, ymax + 0.62, rz + 0.12),
                label="walk_post",
            )
    else:
        span = (z1 - z0) / max(1, n_treads)
        for i in range(n_treads):
            tz0 = z0 + i * span + 0.14
            tz1 = z0 + (i + 1) * span - 0.14
            _safe_box(
                m,
                STEEL,
                (x0 + 0.22, ymax + 0.06, tz0),
                (x1 - 0.22, ymax + 0.30, tz1),
                bevel=0.03,
                label="walk_tread",
            )
        rx = x1 - 0.26 if rail_sign > 0 else x0 + 0.26
        _safe_box(
            m,
            ORANGE,
            (rx - 0.14, ymax + 0.52, z0 + 0.08),
            (rx + 0.14, ymax + 0.74, z1 - 0.08),
            bevel=0.03,
            label="walk_rail",
        )
        for i in range(min(4, max(2, n_treads - 1))):
            pz = z0 + 0.35 + (z1 - z0 - 0.70) * (i / max(1, min(4, max(2, n_treads - 1)) - 1))
            _safe_box(
                m,
                STEEL,
                (rx - 0.12, ymax + 0.12, pz - 0.12),
                (rx + 0.12, ymax + 0.62, pz + 0.12),
                label="walk_post",
            )
    return True


def _add_ring_collar(
    m, g, cx, cz, r_in, r_out, n_seg=8, mat=STEEL, accent_mat=GRAPHITE, out=0.45, embed=0.30
):
    r_mid = 0.5 * (r_in + r_out)
    radial = r_out - r_in
    tang = 2.0 * math.pi * r_mid / max(4, n_seg) * 0.62
    placed = 0
    for i in range(n_seg):
        ang = (i + 0.5) * 2.0 * math.pi / n_seg
        ca, sa = math.cos(ang), math.sin(ang)
        px = cx + r_mid * ca
        pz = cz + r_mid * sa
        t = g.top(px, pz)
        if t is None:
            continue
        # Oriented convex quad in (z, x) for axis=1 extrusion
        ux, uz = ca * 0.5 * radial, sa * 0.5 * radial
        vx, vz = -sa * 0.5 * tang, ca * 0.5 * tang
        poly = [
            (pz - uz - vz, px - ux - vx),
            (pz + uz - vz, px + ux - vx),
            (pz + uz + vz, px + ux + vx),
            (pz - uz + vz, px - ux + vx),
        ]
        use_mat = mat if i % 2 == 0 else accent_mat
        h_add = out if i % 2 == 0 else out * 0.72
        if _safe_extrusion(
            m, use_mat, 1, t - embed, t + h_add, poly, bevel=0.06, label="slew_ring"
        ):
            placed += 1
    return placed


def _add_capacitor_drum(
    m, g, x, z, r, h, body_mat=ALLOY, glow_mat=ENERGY, cap_mat=STEEL, embed=0.35
):
    res = _sample_top(
        g,
        x - r * 0.7,
        x + r * 0.7,
        z - r * 0.7,
        z + r * 0.7,
        nx=2,
        nz=2,
        min_frac=0.75,
        max_spread=1.8,
    )
    if res is None:
        return False
    ymax, ymin, _ = res
    h = min(h, 1.10)
    y_base = ymin - embed
    y_top = ymax + h
    _safe_cyl(
        m, body_mat, 1, y_base, ymax + h * 0.34, z, x, r, sides=12, bevel=0.05, label="cap_base"
    )
    _safe_cyl(
        m,
        glow_mat,
        1,
        ymax + h * 0.28,
        ymax + h * 0.78,
        z,
        x,
        r * 0.84,
        sides=12,
        bevel=0.03,
        label="cap_core",
    )
    _safe_cyl(
        m, cap_mat, 1, ymax + h * 0.72, y_top, z, x, r * 0.94, sides=12, bevel=0.06, label="cap_top"
    )
    return True


def _add_conduit_chain(m, pts, r=0.22, pipe_mat=COPPER, clamp_mat=ALLOY):
    for i in range(len(pts) - 1):
        p, q = pts[i], pts[i + 1]
        if _safe_tube(m, pipe_mat, p, q, r, sides=8):
            mx = 0.5 * (p[0] + q[0])
            my = 0.5 * (p[1] + q[1])
            mz = 0.5 * (p[2] + q[2])
            cr = r * 1.42
            _safe_box(
                m,
                clamp_mat,
                (mx - cr, my - cr, mz - cr),
                (mx + cr, my + cr, mz + cr),
                bevel=0.04,
                label="pipe_clamp",
            )


def _add_corner_stabilizer(
    m, g, x0, x1, z0, z1, sx, sz, plate_mat=PLATE, accent_mat=IVORY, out=0.68
):
    res = _sample_top(g, x0, x1, z0, z1, nx=2, nz=2, min_frac=0.65, max_spread=3.0)
    if res is None:
        return False
    ymax, ymin, _ = res
    cx, cz = 0.5 * (x0 + x1), 0.5 * (z0 + z1)
    w = min(x1 - x0, z1 - z0)
    # Top sloped knee armor
    poly = _chamfer_poly(z0 + 0.15, z1 - 0.15, x0 + 0.15, x1 - 0.15, 0.32 * w, 0.32 * w)
    _safe_extrusion(
        m, plate_mat, 1, ymin - 0.32, ymax + min(0.62, out), poly, bevel=0.09, label="leg_knee"
    )
    # Accent chevron plate
    ins = 0.24 * w
    _safe_box(
        m,
        accent_mat,
        (x0 + ins, ymax + 0.18, z0 + ins),
        (x1 - ins, ymax + min(0.82, out + 0.18), z1 - ins),
        bevel=0.05,
        cut=0.18 * w,
        axis=1,
        label="leg_trim",
    )
    # Outer flank seismic rubber pad & hydraulic ram on +sx / +sz corner
    ex = g.edge(0, sx, max(g.lo[1] + 0.8, ymin - 1.5), cz)
    ez = g.edge(2, sz, cx, max(g.lo[1] + 0.8, ymin - 1.5))
    y_bot = float(g.lo[1])
    if ex is not None:
        px0, px1 = _edge_span(float(ex), float(ex), sx, 0.30, 0.52)
        _safe_box(
            m,
            RUBBER,
            (px0, y_bot, cz - 0.34 * w),
            (px1, min(ymax - 0.4, y_bot + 2.2), cz + 0.34 * w),
            bevel=0.06,
            axis=0,
            label="foot_pad",
        )
        p_top = (cx + sx * 0.25 * w, ymax + 0.32, cz)
        p_bot = (float(ex) + sx * 0.34, y_bot + 1.0, cz)
        _safe_tube(m, STEEL, p_top, p_bot, min(0.32, 0.10 * w), sides=8)
    if ez is not None:
        pz0, pz1 = _edge_span(float(ez), float(ez), sz, 0.30, 0.50)
        _safe_box(
            m,
            ORANGE,
            (cx - 0.28 * w, max(y_bot + 0.6, ymax - 1.8), pz0),
            (cx + 0.28 * w, ymax - 0.3, pz1),
            bevel=0.05,
            axis=2,
            label="foot_cleat",
        )
    return True


def _add_emitter_shroud(m, g, x_start, x_end, z_lo, z_hi, y_lo, y_hi, n_collars=3, heavy=False):
    dx = x_end - x_start
    if dx < 2.0:
        return
    # Collect valid slices along emitter
    slices = []
    n_probe = max(4, n_collars + 2)
    for i in range(n_probe):
        fx = (i + 0.5) / n_probe
        x = x_start + dx * fx
        sl = _probe_emitter_slice(g, x, z_lo, z_hi, y_lo, y_hi)
        if sl is not None:
            slices.append((x, sl))
    if len(slices) < 2:
        return
    # Main upper and lower stabilization rails along valid span
    xa = slices[0][0] - 0.35
    xb = slices[-1][0] - 0.45
    mid_sl = slices[len(slices) // 2][1]
    my0, my1, mz0, mz1 = mid_sl
    mcz = 0.5 * (mz0 + mz1)
    mcy = 0.5 * (my0 + my1)
    rw = max(0.7, (mz1 - mz0) * (0.34 if not heavy else 0.42))
    out_r = 0.62 if not heavy else 0.78
    if xb - xa > 1.2:
        _safe_box(
            m,
            PLATE,
            (xa, my1 - 0.30, mcz - rw),
            (xb, my1 + out_r, mcz + rw),
            bevel=0.08,
            cut=0.20,
            axis=0,
            label="emit_rail_top",
        )
        _safe_box(
            m,
            SLATE,
            (xa, my0 - out_r * 0.85, mcz - rw * 0.86),
            (xb, my0 + 0.28, mcz + rw * 0.86),
            bevel=0.07,
            cut=0.18,
            axis=0,
            label="emit_rail_bot",
        )
        # Lateral glowing energy accelerator rails
        for sz in (-1, 1):
            ze = mz1 if sz > 0 else mz0
            zs0, zs1 = _edge_span(ze, ze, sz, 0.24, 0.44 if not heavy else 0.58)
            _safe_box(
                m,
                ENERGY,
                (xa + 0.4, mcy - 0.38, zs0),
                (xb - 0.3, mcy + 0.38, zs1),
                bevel=0.04,
                axis=2,
                label="emit_coil",
            )
            c_y = my0 + 0.22 * (my1 - my0)
            _safe_tube(
                m,
                COPPER,
                (xa + 0.2, c_y, ze + sz * 0.36),
                (xb - 0.5, c_y, ze + sz * 0.36),
                0.16 if not heavy else 0.22,
                sides=8,
            )

    # Stepped thermal accelerator collar rings
    for i in range(n_collars):
        idx = min(len(slices) - 1, int((i + 0.5) * len(slices) / n_collars))
        cx, (sy0, sy1, sz0, sz1) = slices[idx]
        cw = 0.75 if not heavy else 1.05
        0.5 * (sy0 + sy1)
        0.5 * (sz0 + sz1)
        mat_c = ALLOY if i % 2 == 0 else GRAPHITE
        # Left & right collar cheeks + top bridge
        for sz in (-1, 1):
            ze = sz1 if sz > 0 else sz0
            zs0, zs1 = _edge_span(ze, ze, sz, 0.28, 0.68 if not heavy else 0.84)
            _safe_box(
                m,
                mat_c,
                (cx - 0.5 * cw, sy0 - 0.18, zs0),
                (cx + 0.5 * cw, sy1 + 0.24, zs1),
                bevel=0.07,
                axis=0,
                label="emit_collar",
            )
        _safe_box(
            m,
            mat_c,
            (cx - 0.42 * cw, sy1 - 0.24, sz0 - 0.18),
            (cx + 0.42 * cw, sy1 + (0.76 if not heavy else 0.92), sz1 + 0.18),
            bevel=0.07,
            axis=1,
            label="emit_cap",
        )

    # Muzzle focus brake assembly at front-most occupied slice
    mx, (my0, my1, mz0, mz1) = slices[-1]
    mw = 1.05 if not heavy else 1.45
    mcz = 0.5 * (mz0 + mz1)
    mcy = 0.5 * (my0 + my1)
    _safe_box(
        m,
        STEEL,
        (mx - mw, my1 - 0.22, mz0 - 0.28),
        (mx + 0.48, my1 + 0.74, mz1 + 0.28),
        bevel=0.08,
        cut=0.22,
        axis=1,
        label="muzzle_top",
    )
    _safe_box(
        m,
        STEEL,
        (mx - mw, my0 - 0.64, mz0 - 0.28),
        (mx + 0.48, my0 + 0.22, mz1 + 0.28),
        bevel=0.08,
        cut=0.22,
        axis=1,
        label="muzzle_bot",
    )
    for sz in (-1, 1):
        ze = mz1 if sz > 0 else mz0
        zs0, zs1 = _edge_span(ze, ze, sz, 0.26, 0.72 if not heavy else 0.88)
        _safe_box(
            m,
            PLATE,
            (mx - mw * 0.85, mcy - 0.65, zs0),
            (mx + 0.56, mcy + 0.65, zs1),
            bevel=0.08,
            axis=2,
            label="muzzle_fin",
        )


# ---------------------------------------------------------------------------
# 1. TurretT1 (Light Point-Defense Pulse Sentry)
# ---------------------------------------------------------------------------
def _build_turret_t1(m, g):
    x0, y0, z0 = float(g.lo[0]), float(g.lo[1]), float(g.lo[2])
    x1, y1, z1 = float(g.hi[0]), float(g.hi[1]), float(g.hi[2])
    dx, dy, dz = x1 - x0, y1 - y0, z1 - z0
    cx, cy, cz = 0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * (z0 + z1)

    if g.segment is None:
        # Octagonal sentry pedestal base
        # 4 diagonal corner outrigger stabilizer shoes
        for sx in (-1, 1):
            for sz in (-1, 1):
                px0 = cx + sx * (0.23 * dx) - 2.3
                px1 = cx + sx * (0.23 * dx) + 2.3
                pz0 = cz + sz * (0.23 * dz) - 2.3
                pz1 = cz + sz * (0.23 * dz) + 2.3
                _add_corner_stabilizer(
                    m, g, px0, px1, pz0, pz1, sx, sz, plate_mat=PLATE, accent_mat=ALLOY, out=0.62
                )

        # Front +X reinforced glacis armor shield + ceramic insert + anchor bolts
        _add_armor_panel(
            m,
            g,
            0,
            1,
            y0 + 1.0,
            y0 + 0.72 * dy,
            cz - 5.2,
            cz + 5.2,
            mat=PLATE,
            trim_mat=IVORY,
            out=0.68,
            chamfer=0.95,
        )
        res_f = _sample_edge(g, 0, 1, y0 + 1.2, y0 + 3.0, cz - 3.6, cz + 3.6, na=2, nb=3)
        if res_f is not None:
            s0, s1 = _edge_span(res_f[0], res_f[1], 1, 0.25, 0.88)
            _safe_box(
                m,
                ORANGE,
                (s0, y0 + 1.5, cz - 3.4),
                (s1, y0 + 2.35, cz + 3.4),
                bevel=0.05,
                axis=0,
                label="front_caution",
            )

        # Rear -X recessed cooling louver bay
        _add_louver_vent(
            m,
            g,
            0,
            -1,
            y0 + 1.6,
            y0 + 0.74 * dy,
            cz - 5.4,
            cz + 5.4,
            n_slats=4,
            slat_along_b=True,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.56,
        )

        # Left & Right ±Z armored flank panels + junction boxes + copper power trunks
        for sz in (-1, 1):
            _add_armor_panel(
                m,
                g,
                2,
                sz,
                cx - 5.2,
                cx + 5.2,
                y0 + 1.4,
                y0 + 0.70 * dy,
                mat=PLATE,
                trim_mat=SLATE,
                out=0.62,
                chamfer=0.85,
            )
            jb = _sample_edge(g, 2, sz, cx - 1.6, cx + 1.6, y0 + 1.8, y0 + 4.4, na=2, nb=2)
            if jb is not None:
                s0, s1 = _edge_span(jb[0], jb[1], sz, 0.24, 0.82)
                _safe_box(
                    m,
                    ALLOY,
                    (cx - 1.5, y0 + 2.0, s0),
                    (cx + 1.5, y0 + 4.3, s1),
                    bevel=0.06,
                    axis=2,
                    label="side_jbox",
                )
                ez_f = g.edge(2, sz, cx + 5.5, y0 + 3.2)
                ez_r = g.edge(2, sz, cx - 5.5, y0 + 3.2)
                if ez_f is not None and ez_r is not None:
                    z_mid = jb[0] + sz * 0.56
                    _add_conduit_chain(
                        m,
                        [
                            (cx - 5.4, y0 + 3.1, float(ez_r) + sz * 0.40),
                            (cx - 1.5, y0 + 3.1, z_mid),
                            (cx + 1.5, y0 + 3.1, z_mid),
                            (cx + 5.4, y0 + 3.1, float(ez_f) + sz * 0.40),
                        ],
                        r=0.22,
                        pipe_mat=COPPER,
                        clamp_mat=STEEL,
                    )

        # Stepped top slew-ring bearing collar around central plateau
        _add_ring_collar(
            m,
            g,
            cx,
            cz,
            0.25 * min(dx, dz),
            0.34 * min(dx, dz),
            n_seg=12,
            mat=STEEL,
            accent_mat=GRAPHITE,
            out=0.44,
        )
        # 4 cardinal apron tie-down lugs on upper ledge
        for ang_deg in (45, 135, 225, 315):
            ang = math.radians(ang_deg)
            lx = cx + 0.38 * dx * math.cos(ang)
            lz = cz + 0.38 * dz * math.sin(ang)
            t = g.top(lx, lz)
            if t is not None:
                _safe_box(
                    m,
                    ORANGE,
                    (lx - 0.65, t - 0.25, lz - 0.65),
                    (lx + 0.65, t + 0.46, lz + 0.65),
                    bevel=0.06,
                    cut=0.18,
                    axis=1,
                    label="deck_lug",
                )
        return

    if g.segment == 255:
        # Rotating Point-Defense Turret Head
        # 1. Forward emitter shroud on protruding +X barrel
        _add_emitter_shroud(
            m,
            g,
            x0 + 0.66 * dx,
            x1 - 0.3,
            cz - 5.5,
            cz + 5.5,
            y0 + 2.0,
            y1 - 2.0,
            n_collars=3,
            heavy=False,
        )

        # Mantlet collar cheeks flanking emitter root
        for sz in (-1, 1):
            _add_armor_panel(
                m,
                g,
                0,
                1,
                y0 + 3.0,
                y1 - 3.2,
                cz + sz * 3.6 - 2.0,
                cz + sz * 3.6 + 2.0,
                mat=PLATE,
                trim_mat=GRAPHITE,
                out=0.64,
                chamfer=0.55,
            )

        # 2. Faceted Upper Crown, Hooded Sensor Brow & Comms Blades
        top_c = _sample_top(
            g, x0 + 0.24 * dx, x0 + 0.62 * dx, cz - 4.8, cz + 4.8, nx=3, nz=3, max_spread=3.0
        )
        if top_c is not None:
            ymax, ymin, _ = top_c
            poly = [
                (cz - 4.4, x0 + 0.24 * dx),
                (cz - 3.0, x0 + 0.64 * dx),
                (cz + 3.0, x0 + 0.64 * dx),
                (cz + 4.4, x0 + 0.24 * dx),
                (cz + 3.2, x0 + 0.16 * dx),
                (cz - 3.2, x0 + 0.16 * dx),
            ]
            _safe_extrusion(
                m, PLATE, 1, ymin - 0.35, ymax + 0.58, poly, bevel=0.10, label="turret_crown"
            )
            _safe_box(
                m,
                IVORY,
                (x0 + 0.26 * dx, ymax + 0.22, cz - 1.3),
                (x0 + 0.58 * dx, ymax + 0.80, cz + 1.3),
                bevel=0.06,
                cut=0.25,
                axis=1,
                label="crown_stripe",
            )
            # Rear twin low-profile IFF blade fins (within 1.12 cells outward)
            for sz in (-1, 1):
                fx = x0 + 0.24 * dx
                fz = cz + sz * 2.8
                ft = g.top(fx, fz)
                if ft is not None:
                    _safe_box(
                        m,
                        ALLOY,
                        (fx - 1.5, ft - 0.28, fz - 0.22),
                        (fx + 1.2, ft + 0.92, fz + 0.22),
                        bevel=0.04,
                        axis=2,
                        label="iff_fin",
                    )
                    _safe_box(
                        m,
                        ORANGE,
                        (fx - 1.3, ft + 0.62, fz - 0.16),
                        (fx - 0.3, ft + 1.08, fz + 0.16),
                        bevel=0.03,
                        axis=2,
                        label="iff_tip",
                    )

        # Frontal hooded panoramic sensor brow
        _add_optic_pod(
            m,
            g,
            0,
            1,
            y1 - 3.4,
            cz,
            2.8,
            5.2,
            hood_mat=ALLOY,
            lens_mat=OPTIC,
            glass_mat=GLASS,
            out=0.76,
        )

        # 3. Swept Left & Right Cheek Armor + Asymmetric Sensor / Telemetry Pods
        for sz in (-1, 1):
            # Primary faceted cheek shield
            _add_armor_panel(
                m,
                g,
                2,
                sz,
                x0 + 0.18 * dx,
                x0 + 0.62 * dx,
                y0 + 2.2,
                y1 - 2.6,
                mat=PLATE,
                trim_mat=SLATE,
                out=0.66,
                chamfer=1.10,
            )
            # Lower cooling fin slit
            _add_louver_vent(
                m,
                g,
                2,
                sz,
                x0 + 0.24 * dx,
                x0 + 0.54 * dx,
                y0 + 1.0,
                y0 + 4.2,
                n_slats=3,
                slat_along_b=False,
                frame_mat=GRAPHITE,
                back_mat=SLATE,
                slat_mat=STEEL,
                out=0.52,
            )

        # Left flank (-Z): Dedicated targeting optic pod
        _add_optic_pod(
            m,
            g,
            2,
            -1,
            x0 + 0.44 * dx,
            cy + 1.2,
            4.4,
            3.2,
            hood_mat=ALLOY,
            lens_mat=OPTIC,
            glass_mat=GLASS,
            out=0.86,
        )
        # Right flank (+Z): Dedicated capacitor & telemetry diagnostic bay
        res_r = _sample_edge(
            g, 2, 1, x0 + 0.32 * dx, x0 + 0.56 * dx, cy - 0.6, cy + 2.8, na=3, nb=2
        )
        if res_r is not None:
            s0, s1 = _edge_span(res_r[0], res_r[1], 1, 0.26, 0.80)
            _safe_box(
                m,
                ALLOY,
                (x0 + 0.32 * dx, cy - 0.6, s0),
                (x0 + 0.56 * dx, cy + 2.8, s1),
                bevel=0.08,
                cut=0.45,
                axis=2,
                label="telem_pod",
            )
            d0, d1 = _edge_span(res_r[0], res_r[1], 1, -0.05, 0.96)
            _safe_box(
                m,
                DISPLAY,
                (x0 + 0.36 * dx, cy + 0.7, d0),
                (x0 + 0.52 * dx, cy + 2.1, d1),
                bevel=0.03,
                axis=2,
                label="telem_disp",
            )
            _safe_box(
                m,
                ENERGY,
                (x0 + 0.36 * dx, cy - 0.2, d0),
                (x0 + 0.52 * dx, cy + 0.4, d1),
                bevel=0.03,
                axis=2,
                label="telem_cell",
            )
            _safe_box(
                m,
                ORANGE,
                (x0 + 0.52 * dx, cy + 0.2, d0),
                (x0 + 0.55 * dx, cy + 2.2, d1 + 0.06),
                bevel=0.02,
                axis=2,
                label="telem_clasp",
            )

        # 4. Rear Counterweight Radiator & Twin Vertical Charge Cells (-X)
        _add_louver_vent(
            m,
            g,
            0,
            -1,
            y0 + 2.4,
            y1 - 3.0,
            cz - 4.2,
            cz + 4.2,
            n_slats=5,
            slat_along_b=True,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.60,
        )
        for sz in (-1, 1):
            ec = _sample_edge(
                g, 0, -1, y0 + 3.0, y1 - 3.6, cz + sz * 5.2 - 1.2, cz + sz * 5.2 + 1.2, na=2, nb=2
            )
            if ec is not None:
                px = ec[0] - 0.56
                _safe_cyl(
                    m,
                    ENERGY,
                    1,
                    y0 + 3.4,
                    y1 - 4.0,
                    cz + sz * 5.2,
                    px,
                    0.68,
                    sides=10,
                    bevel=0.04,
                    label="rear_cell",
                )
                _safe_cyl(
                    m,
                    STEEL,
                    1,
                    y1 - 4.2,
                    y1 - 3.1,
                    cz + sz * 5.2,
                    px,
                    0.80,
                    sides=10,
                    bevel=0.05,
                    label="rear_cell_cap",
                )
                _safe_cyl(
                    m,
                    STEEL,
                    1,
                    y0 + 2.6,
                    y0 + 3.6,
                    cz + sz * 5.2,
                    px,
                    0.80,
                    sides=10,
                    bevel=0.05,
                    label="rear_cell_bot",
                )
                _safe_box(
                    m,
                    ALLOY,
                    (px - 0.82, y0 + 4.6, cz + sz * 5.2 - 0.92),
                    (px + 0.5, y0 + 5.2, cz + sz * 5.2 + 0.92),
                    bevel=0.04,
                    axis=1,
                    label="cell_cage",
                )
        # Rear copper jumper + hoist handle
        er = g.edge(0, -1, y1 - 2.6, cz)
        if er is not None:
            _safe_tube(
                m,
                COPPER,
                (float(er) - 0.52, y1 - 3.4, cz - 4.8),
                (float(er) - 0.52, y1 - 3.4, cz + 4.8),
                0.20,
                sides=8,
            )
            _safe_box(
                m,
                ORANGE,
                (float(er) - 0.72, y1 - 2.6, cz - 2.2),
                (float(er) + 0.25, y1 - 1.8, cz + 2.2),
                bevel=0.05,
                axis=0,
                label="rear_hoist",
            )


# ---------------------------------------------------------------------------
# 2. TurretT2 (Heavy Twin-Nacelle Bastion Turret)
# ---------------------------------------------------------------------------
def _build_turret_t2(m, g):
    x0, y0, z0 = float(g.lo[0]), float(g.lo[1]), float(g.lo[2])
    x1, y1, z1 = float(g.hi[0]), float(g.hi[1]), float(g.hi[2])
    dx, dy, dz = x1 - x0, y1 - y0, z1 - z0
    cx, _cy, cz = 0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * (z0 + z1)

    if g.segment is None:
        # Heavy 4-outrigger fortified pedestal (preserve open gaps between legs!)
        for sx in (-1, 1):
            for sz in (-1, 1):
                qx0 = x0 if sx < 0 else cx + 0.14 * dx
                qx1 = cx - 0.14 * dx if sx < 0 else x1
                qz0 = z0 if sz < 0 else cz + 0.14 * dz
                qz1 = cz - 0.14 * dz if sz < 0 else z1
                band = _find_top_band(g, qx0, qx1, qz0, qz1, y0 + 2.0, y0 + 0.62 * dy, step=1.8)
                if band is not None:
                    bx0, bx1, bz0, bz1, _, _, _ = band
                    _add_corner_stabilizer(
                        m,
                        g,
                        max(bx0, 0.5 * (bx0 + bx1) - 3.4),
                        min(bx1, 0.5 * (bx0 + bx1) + 3.4),
                        max(bz0, 0.5 * (bz0 + bz1) - 3.4),
                        min(bz1, 0.5 * (bz0 + bz1) + 3.4),
                        sx,
                        sz,
                        plate_mat=PLATE,
                        accent_mat=IVORY,
                        out=0.76,
                    )

        # Front +X twin armored chevron bunker glacis
        for sz in (-1, 1):
            zb0 = cz + sz * 5.2 - 4.2
            zb1 = cz + sz * 5.2 + 4.2
            _add_armor_panel(
                m,
                g,
                0,
                1,
                y0 + 2.2,
                y1 - 2.2,
                zb0,
                zb1,
                mat=PLATE,
                trim_mat=IVORY,
                out=0.74,
                chamfer=1.1,
            )
        res_fc = _sample_edge(g, 0, 1, y0 + 3.0, y1 - 3.0, cz - 2.6, cz + 2.6, na=2, nb=2)
        if res_fc is not None:
            s0, s1 = _edge_span(res_fc[0], res_fc[1], 1, 0.25, 0.56)
            _safe_box(
                m,
                SLATE,
                (s0, y0 + 3.0, cz - 2.4),
                (s1, y1 - 3.0, cz + 2.4),
                bevel=0.07,
                axis=0,
                label="glacis_center",
            )
            _safe_box(
                m,
                ORANGE,
                (s1 - 0.12, y0 + 3.8, cz - 1.8),
                (s1 + 0.24, y0 + 4.8, cz + 1.8),
                bevel=0.04,
                axis=0,
                label="glacis_bar",
            )

        # Rear -X heavy exhaust louver bay
        _add_louver_vent(
            m,
            g,
            0,
            -1,
            y0 + 2.4,
            y1 - 2.4,
            cz - 8.2,
            cz + 8.2,
            n_slats=5,
            slat_along_b=True,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.64,
        )

        # Left & Right ±Z recessed conduit manifolds on inner citadel wall between corner legs
        for sz in (-1, 1):
            _add_armor_panel(
                m,
                g,
                2,
                sz,
                cx - 8.5,
                cx + 8.5,
                y1 - 4.8,
                y1 - 1.4,
                mat=PLATE,
                trim_mat=ALLOY,
                out=0.66,
                chamfer=0.75,
            )
            res_s = _sample_edge(g, 2, sz, cx - 7.5, cx + 7.5, y0 + 3.2, y1 - 5.2, na=4, nb=2)
            if res_s is not None:
                s0, s1 = _edge_span(res_s[0], res_s[1], sz, 0.26, 0.34)
                _safe_box(
                    m,
                    GRAPHITE,
                    (cx - 7.4, y0 + 3.4, s0),
                    (cx + 7.4, y1 - 5.2, s1),
                    bevel=0.04,
                    axis=2,
                    label="side_bay",
                )
                z_pipe = res_s[0] + sz * 0.52
                for py in (y0 + 5.2, y0 + 7.6):
                    _add_conduit_chain(
                        m,
                        [(cx - 7.0, py, z_pipe), (cx, py, z_pipe), (cx + 7.0, py, z_pipe)],
                        r=0.28,
                        pipe_mat=COPPER,
                        clamp_mat=STEEL,
                    )
                _safe_box(
                    m,
                    ORANGE,
                    (cx - 1.2, y0 + 4.2, z_pipe - 0.32),
                    (cx + 1.2, y0 + 8.6, z_pipe + 0.32),
                    bevel=0.05,
                    axis=2,
                    label="manifold_lock",
                )

        # Heavy double-tiered turret slew ring around y1 plateau
        _add_ring_collar(
            m,
            g,
            cx,
            cz,
            0.26 * min(dx, dz),
            0.34 * min(dx, dz),
            n_seg=12,
            mat=STEEL,
            accent_mat=GRAPHITE,
            out=0.52,
        )
        _add_ring_collar(
            m,
            g,
            cx,
            cz,
            0.35 * min(dx, dz),
            0.41 * min(dx, dz),
            n_seg=8,
            mat=PLATE,
            accent_mat=SLATE,
            out=0.38,
        )
        return

    if g.segment == 255:
        # Heavy Twin-Nacelle Assault Turret Head
        # 1. Heavy forward emitter shroud
        _add_emitter_shroud(
            m,
            g,
            x0 + 0.66 * dx,
            x1 - 0.3,
            cz - 7.0,
            cz + 7.0,
            y0 + 2.0,
            y1 - 3.0,
            n_collars=4,
            heavy=True,
        )

        # Heavy armored mantlet cheeks
        for sz in (-1, 1):
            _add_armor_panel(
                m,
                g,
                0,
                1,
                y0 + 3.2,
                y0 + 0.72 * dy,
                cz + sz * 6.0 - 2.8,
                cz + sz * 6.0 + 2.8,
                mat=PLATE,
                trim_mat=SLATE,
                out=0.74,
                chamfer=0.75,
            )

        # 2. Twin Tall Rear Shoulder Capacitor Nacelles (iconic 'ffeba' towers)
        for sz in (-1, 1):
            qz0 = z0 if sz < 0 else cz + 3.0
            qz1 = cz - 3.0 if sz < 0 else z1
            nac = _find_top_band(
                g, x0 + 1.0, cx + 2.0, qz0, qz1, y0 + 0.76 * dy, y1 + 1.0, step=1.5
            )
            if nac is not None:
                nx0, nx1, nz0, nz1, _, nymax, _ = nac
                ncx, ncz = 0.5 * (nx0 + nx1), 0.5 * (nz0 + nz1)
                # Outer wing armor shield along Z
                _add_armor_panel(
                    m,
                    g,
                    2,
                    sz,
                    nx0 - 1.5,
                    nx1 + 3.5,
                    y0 + 4.0,
                    nymax - 1.2,
                    mat=PLATE,
                    trim_mat=IVORY,
                    out=0.78,
                    chamfer=1.2,
                )
                # Top glowing capacitor stack inside protective alloy frame
                _add_capacitor_drum(
                    m, g, ncx - 1.4, ncz, 1.35, 0.96, body_mat=ALLOY, glow_mat=CORE, cap_mat=STEEL
                )
                _add_capacitor_drum(
                    m, g, ncx + 1.6, ncz, 1.15, 0.88, body_mat=ALLOY, glow_mat=ENERGY, cap_mat=STEEL
                )
                for dz_bar in (-1.6, 1.6):
                    _safe_box(
                        m,
                        STEEL,
                        (nx0 - 0.3, nymax + 0.56, ncz + dz_bar - 0.18),
                        (nx1 + 0.3, nymax + 0.84, ncz + dz_bar + 0.18),
                        bevel=0.04,
                        axis=1,
                        label="nac_cage",
                    )
                # Rear vertical exhaust louver on nacelle
                _add_louver_vent(
                    m,
                    g,
                    0,
                    -1,
                    y0 + 5.0,
                    nymax - 2.0,
                    nz0 + 0.5,
                    nz1 - 0.5,
                    n_slats=4,
                    slat_along_b=True,
                    frame_mat=ALLOY,
                    back_mat=GRAPHITE,
                    slat_mat=STEEL,
                    out=0.62,
                )
                # Forward-facing rangefinder optic on inner shoulder
                _add_optic_pod(
                    m,
                    g,
                    0,
                    1,
                    nymax - 3.4,
                    ncz,
                    3.0,
                    3.6,
                    hood_mat=ALLOY,
                    lens_mat=OPTIC,
                    glass_mat=GLASS,
                    out=0.80,
                )

        # 3. Overlapping Composite Cheek Armor Plates (stepped along tapering cheeks)
        for sz in (-1, 1):
            for idx, (fx0, fx1) in enumerate(((0.34, 0.52), (0.54, 0.70))):
                _add_armor_panel(
                    m,
                    g,
                    2,
                    sz,
                    x0 + fx0 * dx,
                    x0 + fx1 * dx,
                    y0 + 2.6,
                    y0 + (0.68 - 0.10 * idx) * dy,
                    mat=PLATE,
                    trim_mat=GRAPHITE,
                    out=0.68 - 0.08 * idx,
                    chamfer=0.90,
                )
            # Lower skirt fender + orange hoist lug
            res_sk = _sample_edge(
                g, 2, sz, x0 + 0.24 * dx, x0 + 0.62 * dx, y0 + 0.8, y0 + 3.2, na=3, nb=2
            )
            if res_sk is not None:
                s0, s1 = _edge_span(res_sk[0], res_sk[1], sz, 0.25, 0.56)
                _safe_box(
                    m,
                    SLATE,
                    (x0 + 0.26 * dx, y0 + 1.0, s0),
                    (x0 + 0.60 * dx, y0 + 2.8, s1),
                    bevel=0.07,
                    axis=2,
                    label="cheek_skirt",
                )
                _safe_box(
                    m,
                    ORANGE,
                    (x0 + 0.40 * dx, y0 + 1.3, s1 - 0.12 if sz > 0 else s0 - 0.22),
                    (x0 + 0.48 * dx, y0 + 2.4, s1 + 0.22 if sz > 0 else s0 + 0.12),
                    bevel=0.04,
                    axis=2,
                    label="cheek_lug",
                )

        # 4. Central Panoramic Fire-Control Cupola & Upper Glacis Armor
        top_m = _sample_top(
            g, x0 + 0.26 * dx, x0 + 0.58 * dx, cz - 5.5, cz + 5.5, nx=3, nz=3, max_spread=3.0
        )
        if top_m is not None:
            ymax, ymin, _ = top_m
            _safe_box(
                m,
                PLATE,
                (x0 + 0.32 * dx, ymin - 0.30, cz - 5.2),
                (x0 + 0.60 * dx, ymax + 0.52, cz + 5.2),
                bevel=0.10,
                cut=1.1,
                axis=1,
                label="glacis_roof",
            )
            _safe_box(
                m,
                IVORY,
                (x0 + 0.44 * dx, ymax + 0.18, cz - 3.6),
                (x0 + 0.57 * dx, ymax + 0.72, cz + 3.6),
                bevel=0.06,
                cut=0.5,
                axis=1,
                label="glacis_ivory",
            )
            # Command sensor cupola
            _safe_box(
                m,
                ALLOY,
                (x0 + 0.26 * dx, ymax + 0.12, cz - 3.4),
                (x0 + 0.42 * dx, ymax + 0.96, cz + 3.4),
                bevel=0.08,
                cut=0.7,
                axis=1,
                label="cupola_base",
            )
            _safe_box(
                m,
                GLASS,
                (x0 + 0.40 * dx, ymax + 0.34, cz - 2.4),
                (x0 + 0.45 * dx, ymax + 0.80, cz + 2.4),
                bevel=0.02,
                axis=0,
                label="cupola_glass",
            )
            for dz_o in (-1.5, 0.0, 1.5):
                _safe_cyl(
                    m,
                    OPTIC,
                    0,
                    x0 + 0.40 * dx,
                    x0 + 0.48 * dx,
                    ymax + 0.56,
                    cz + dz_o,
                    0.26,
                    sides=8,
                    label="cupola_opt",
                )
            _safe_box(
                m,
                DISPLAY,
                (x0 + 0.24 * dx, ymax + 0.36, cz - 2.0),
                (x0 + 0.28 * dx, ymax + 0.78, cz + 2.0),
                bevel=0.02,
                axis=0,
                label="cupola_disp",
            )
            # Twin compact telemetry fins
            for sz in (-1, 1):
                _safe_box(
                    m,
                    STEEL,
                    (x0 + 0.24 * dx, ymax + 0.40, cz + sz * 3.1 - 0.18),
                    (x0 + 0.34 * dx, ymax + 1.08, cz + sz * 3.1 + 0.18),
                    bevel=0.04,
                    axis=2,
                    label="comms_fin",
                )

        # 5. Rear Bustle Radiator & Cross-Hull Power Trunk (-X)
        _add_louver_vent(
            m,
            g,
            0,
            -1,
            y0 + 3.0,
            y0 + 0.72 * dy,
            cz - 5.2,
            cz + 5.2,
            n_slats=5,
            slat_along_b=True,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.64,
        )
        er = _sample_edge(
            g, 0, -1, y0 + 0.68 * dy, y0 + 0.84 * dy, cz - 8.0, cz + 8.0, na=2, nb=3, max_spread=3.5
        )
        if er is not None:
            rx = er[0] - 0.56
            _add_conduit_chain(
                m,
                [
                    (rx, y0 + 0.76 * dy, cz - 8.2),
                    (rx, y0 + 0.76 * dy, cz),
                    (rx, y0 + 0.76 * dy, cz + 8.2),
                ],
                r=0.30,
                pipe_mat=COPPER,
                clamp_mat=ALLOY,
            )
            _safe_box(
                m,
                ORANGE,
                (rx - 0.24, y0 + 0.82 * dy, cz - 3.0),
                (rx + 0.52, y0 + 0.88 * dy, cz + 3.0),
                bevel=0.05,
                axis=0,
                label="bustle_bar",
            )


# ---------------------------------------------------------------------------
# 3. ArtilleryTurretT2 (Medium Siege Howitzer Emplacement)
# ---------------------------------------------------------------------------
def _build_artillery_t2(m, g):
    x0, y0, z0 = float(g.lo[0]), float(g.lo[1]), float(g.lo[2])
    x1, y1, z1 = float(g.hi[0]), float(g.hi[1]), float(g.hi[2])
    dx, dy, _dz = x1 - x0, y1 - y0, z1 - z0
    cx, cy, cz = 0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * (z0 + z1)

    if g.segment is None:
        # Elongated Siege Gun Platform
        # 4 Corner Recoil Anchor Spades
        for sx in (-1, 1):
            for sz in (-1, 1):
                px0 = x0 + 0.4 if sx < 0 else x1 - 5.8
                px1 = x0 + 5.8 if sx < 0 else x1 - 0.4
                pz0 = z0 + 0.4 if sz < 0 else z1 - 5.4
                pz1 = z0 + 5.4 if sz < 0 else z1 - 0.4
                _add_corner_stabilizer(
                    m, g, px0, px1, pz0, pz1, sx, sz, plate_mat=PLATE, accent_mat=ALLOY, out=0.72
                )

        # Articulated Perimeter Service Catwalks on ±Z low terrace ('5' ledge)
        for sz in (-1, 1):
            qz0 = z0 + 0.5 if sz < 0 else z1 - 4.2
            qz1 = z0 + 4.2 if sz < 0 else z1 - 0.5
            _add_catwalk(m, g, x0 + 7.5, x1 - 7.5, qz0, qz1, along_x=True, rail_sign=sz, n_treads=6)

        # Front +X Bunker Blast Glacis (lower apron & upper inner wall)
        for sz in (-1, 1):
            _add_armor_panel(
                m,
                g,
                0,
                1,
                y0 + 0.8,
                y0 + 0.36 * dy,
                cz + sz * 6.8 - 5.4,
                cz + sz * 6.8 + 5.4,
                mat=PLATE,
                trim_mat=SLATE,
                out=0.66,
                chamfer=0.8,
            )
            _add_armor_panel(
                m,
                g,
                0,
                1,
                y0 + 0.46 * dy,
                y1 - 1.4,
                cz + sz * 5.8 - 4.6,
                cz + sz * 5.8 + 4.6,
                mat=PLATE,
                trim_mat=IVORY,
                out=0.72,
                chamfer=0.95,
            )
        res_f = _sample_edge(g, 0, 1, y0 + 1.2, y0 + 4.5, cz - 2.4, cz + 2.4, na=2, nb=2)
        if res_f is not None:
            s0, s1 = _edge_span(res_f[0], res_f[1], 1, 0.25, 0.72)
            for dz_s in (-2.0, 2.0):
                _safe_box(
                    m,
                    STEEL,
                    (s0, y0 + 1.6, cz + dz_s - 0.55),
                    (s1, y0 + 3.4, cz + dz_s + 0.55),
                    bevel=0.06,
                    axis=0,
                    label="tow_shackle",
                )

        # Rear -X Service Bulkhead & Exhaust Louvers
        _add_louver_vent(
            m,
            g,
            0,
            -1,
            y0 + 0.46 * dy,
            y1 - 1.6,
            cz - 7.6,
            cz + 7.6,
            n_slats=4,
            slat_along_b=True,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.62,
        )
        _add_armor_panel(
            m,
            g,
            0,
            -1,
            y0 + 1.0,
            y0 + 0.36 * dy,
            cz - 8.0,
            cz + 8.0,
            mat=SLATE,
            trim_mat=ALLOY,
            out=0.58,
            chamfer=0.7,
        )
        er = _sample_edge(g, 0, -1, y0 + 1.6, y0 + 4.4, cz - 3.0, cz + 3.0, na=2, nb=2)
        if er is not None:
            s0, s1 = _edge_span(er[0], er[1], -1, 0.24, 0.74)
            _safe_box(
                m,
                ORANGE,
                (s0, y0 + 2.6, cz - 2.6),
                (s1, y0 + 3.4, cz + 2.6),
                bevel=0.04,
                axis=0,
                label="rear_hatch_bar",
            )

        # Inner Citadel Flanks (±Z, upper vertical wall): Louver bays + Hydraulic Recoil Accumulators
        for sz in (-1, 1):
            _add_louver_vent(
                m,
                g,
                2,
                sz,
                cx - 14.5,
                cx - 2.5,
                y0 + 0.46 * dy,
                y1 - 1.6,
                n_slats=4,
                slat_along_b=True,
                frame_mat=ALLOY,
                back_mat=GRAPHITE,
                slat_mat=STEEL,
                out=0.62,
            )
            # Twin horizontal hydraulic accumulator cylinders on forward flank
            acc = _sample_edge(
                g, 2, sz, cx + 1.5, cx + 14.5, y0 + 0.50 * dy, y1 - 2.2, na=4, nb=2, max_spread=2.2
            )
            if acc is not None:
                z_cyl = acc[0] + sz * 0.56
                for py in (y0 + 0.58 * dy, y0 + 0.78 * dy):
                    _safe_cyl(
                        m,
                        ALLOY,
                        0,
                        cx + 2.2,
                        cx + 13.8,
                        py,
                        z_cyl,
                        0.62,
                        sides=10,
                        bevel=0.06,
                        label="hyd_accum",
                    )
                    _safe_cyl(
                        m,
                        COPPER,
                        0,
                        cx + 5.0,
                        cx + 11.0,
                        py,
                        z_cyl,
                        0.68,
                        sides=10,
                        bevel=0.04,
                        label="hyd_collar",
                    )
                for px in (cx + 3.8, cx + 12.2):
                    _safe_box(
                        m,
                        STEEL,
                        (px - 0.35, y0 + 0.52 * dy, acc[1] - 0.28),
                        (px + 0.35, y0 + 0.86 * dy, z_cyl + sz * 0.32),
                        bevel=0.04,
                        axis=0,
                        label="hyd_strap",
                    )

        # Upper Siege Turntable Ring
        _add_ring_collar(
            m, g, cx, cz, 9.8, 12.2, n_seg=12, mat=STEEL, accent_mat=GRAPHITE, out=0.48
        )
        return

    if g.segment == 255:
        # Heavy Siege Howitzer Turret Breech & Long Emitter
        # 1. Long Siege Emitter Barrel & Hydraulic Recoil Cradle (+X)
        _add_emitter_shroud(
            m,
            g,
            x0 + 0.58 * dx,
            x1 - 0.4,
            cz - 7.5,
            cz + 7.5,
            y0 + 1.5,
            y1 - 1.0,
            n_collars=4,
            heavy=True,
        )
        # Twin heavy recoil recuperator cylinders under/beside barrel root
        sl_root = _probe_emitter_slice(g, x0 + 0.64 * dx, cz - 7.5, cz + 7.5, y0 + 1.5, y1 - 1.0)
        sl_mid = _probe_emitter_slice(g, x0 + 0.84 * dx, cz - 7.5, cz + 7.5, y0 + 1.5, y1 - 1.0)
        if sl_root is not None and sl_mid is not None:
            ry = 0.5 * (sl_root[0] + sl_root[1]) - 0.25 * (sl_root[1] - sl_root[0])
            for sz in (-1, 1):
                rz = (sl_root[3] if sz > 0 else sl_root[2]) + sz * 0.52
                _safe_cyl(
                    m,
                    STEEL,
                    0,
                    x0 + 0.54 * dx,
                    x0 + 0.80 * dx,
                    ry,
                    rz,
                    0.56,
                    sides=10,
                    bevel=0.06,
                    label="recoil_cyl",
                )
                _safe_cyl(
                    m,
                    ALLOY,
                    0,
                    x0 + 0.78 * dx,
                    x0 + 0.88 * dx,
                    ry,
                    rz,
                    0.36,
                    sides=10,
                    bevel=0.04,
                    label="recoil_rod",
                )
            # Ceramic thermal collar before flared muzzle
            _safe_box(
                m,
                IVORY,
                (x0 + 0.84 * dx, sl_mid[1] - 0.24, sl_mid[2] - 0.22),
                (x0 + 0.90 * dx, sl_mid[1] + 0.76, sl_mid[3] + 0.22),
                bevel=0.07,
                axis=1,
                label="muzzle_ivory",
            )

        # 2. Breech Housing, Massive Trunnion Bearings & Overlapping Cheek Armor
        for sz in (-1, 1):
            # Two overlapping angular cheek armor plates
            _add_armor_panel(
                m,
                g,
                2,
                sz,
                x0 + 0.08 * dx,
                x0 + 0.30 * dx,
                y0 + 4.0,
                y1 - 2.2,
                mat=PLATE,
                trim_mat=SLATE,
                out=0.72,
                chamfer=1.1,
            )
            _add_armor_panel(
                m,
                g,
                2,
                sz,
                x0 + 0.32 * dx,
                x0 + 0.56 * dx,
                y0 + 3.8,
                y1 - 2.0,
                mat=PLATE,
                trim_mat=IVORY,
                out=0.78,
                chamfer=1.0,
            )
            # Large machined circular trunnion bearing hub
            tr = _sample_edge(
                g, 2, sz, x0 + 0.36 * dx, x0 + 0.50 * dx, cy - 1.6, cy + 2.4, na=2, nb=2
            )
            if tr is not None:
                s0, s1 = _edge_span(tr[0], tr[1], sz, 0.30, 0.82)
                _safe_cyl(
                    m,
                    STEEL,
                    2,
                    s0,
                    s1,
                    x0 + 0.43 * dx,
                    cy + 0.4,
                    2.25,
                    sides=14,
                    bevel=0.10,
                    label="trunnion_hub",
                )
                t0, t1 = _edge_span(tr[0], tr[1], sz, -0.05, 1.02)
                _safe_cyl(
                    m,
                    ALLOY,
                    2,
                    t0,
                    t1,
                    x0 + 0.43 * dx,
                    cy + 0.4,
                    1.32,
                    sides=12,
                    bevel=0.06,
                    label="trunnion_cap",
                )
                _safe_cyl(
                    m,
                    ORANGE,
                    2,
                    t0,
                    t1 + (0.08 if sz > 0 else -0.08),
                    x0 + 0.43 * dx,
                    cy + 0.4,
                    0.55,
                    sides=8,
                    label="trunnion_pin",
                )
            # Lower sponson cooling louvers
            _add_louver_vent(
                m,
                g,
                2,
                sz,
                x0 + 0.14 * dx,
                x0 + 0.48 * dx,
                y0 + 0.8,
                y0 + 3.8,
                n_slats=4,
                slat_along_b=False,
                frame_mat=GRAPHITE,
                back_mat=SLATE,
                slat_mat=STEEL,
                out=0.52,
            )

        # Central recessed recoil trough on top deck
        t_ch = _sample_top(
            g, x0 + 0.14 * dx, x0 + 0.54 * dx, cz - 3.2, cz + 3.2, nx=4, nz=2, max_spread=3.5
        )
        if t_ch is not None:
            _ymax, ymin, med = t_ch
            for sz in (-1, 1):
                _safe_box(
                    m,
                    STEEL,
                    (x0 + 0.14 * dx, med - 0.25, cz + sz * 2.6 - 0.42),
                    (x0 + 0.55 * dx, med + 0.58, cz + sz * 2.6 + 0.42),
                    bevel=0.06,
                    axis=0,
                    label="breech_rail",
                )
            _safe_box(
                m,
                GRAPHITE,
                (x0 + 0.18 * dx, ymin - 0.25, cz - 1.8),
                (x0 + 0.50 * dx, med + 0.30, cz + 1.8),
                bevel=0.05,
                axis=1,
                label="breech_slide",
            )
            for fx in (0.26, 0.40):
                _safe_box(
                    m,
                    CORE,
                    (x0 + fx * dx - 1.4, med + 0.22, cz - 1.1),
                    (x0 + fx * dx + 1.4, med + 0.54, cz + 1.1),
                    bevel=0.04,
                    axis=1,
                    label="breech_charge",
                )
            # Twin raised cheek roof caps flanking recoil channel
            for sz in (-1, 1):
                tc = _sample_top(
                    g,
                    x0 + 0.16 * dx,
                    x0 + 0.50 * dx,
                    cz + sz * 6.8 - 2.4,
                    cz + sz * 6.8 + 2.4,
                    nx=3,
                    nz=2,
                    max_spread=3.0,
                )
                if tc is not None:
                    _safe_box(
                        m,
                        PLATE,
                        (x0 + 0.16 * dx, tc[1] - 0.30, cz + sz * 6.8 - 2.2),
                        (x0 + 0.50 * dx, tc[0] + 0.56, cz + sz * 6.8 + 2.2),
                        bevel=0.10,
                        cut=0.7,
                        axis=1,
                        label="cheek_cap",
                    )

        # 3. Rear Autoloader Counterweight Bustle (-X)
        for sz in (-1, 1):
            _add_louver_vent(
                m,
                g,
                0,
                -1,
                y0 + 2.6,
                y1 - 3.0,
                cz + sz * 5.2 - 3.4,
                cz + sz * 5.2 + 3.4,
                n_slats=4,
                slat_along_b=True,
                frame_mat=ALLOY,
                back_mat=GRAPHITE,
                slat_mat=STEEL,
                out=0.62,
            )
        er = _sample_edge(g, 0, -1, y0 + 3.0, y1 - 2.6, cz - 2.2, cz + 2.2, na=2, nb=2)
        if er is not None:
            s0, s1 = _edge_span(er[0], er[1], -1, 0.26, 0.72)
            _safe_box(
                m,
                PLATE,
                (s0, y0 + 3.2, cz - 1.8),
                (s1, y1 - 2.6, cz + 1.8),
                bevel=0.08,
                axis=0,
                label="breech_door",
            )
            _safe_box(
                m,
                ORANGE,
                (s0 - 0.18, y1 - 3.4, cz - 1.5),
                (s1 - 0.10, y1 - 2.5, cz + 1.5),
                bevel=0.04,
                axis=0,
                label="breech_hoist",
            )
            # Twin vertical rear capacitor cells
            for sz in (-1, 1):
                px = er[0] - 0.54
                _safe_cyl(
                    m,
                    ENERGY,
                    1,
                    y0 + 3.6,
                    y1 - 4.0,
                    cz + sz * 9.2,
                    px,
                    0.65,
                    sides=10,
                    bevel=0.04,
                    label="art_cap",
                )
                _safe_cyl(
                    m,
                    STEEL,
                    1,
                    y1 - 4.2,
                    y1 - 3.0,
                    cz + sz * 9.2,
                    px,
                    0.78,
                    sides=10,
                    bevel=0.05,
                    label="art_cap_top",
                )
                _safe_tube(
                    m,
                    COPPER,
                    (px, y1 - 3.2, cz + sz * 9.2),
                    (px, y1 - 3.2, cz + sz * 2.0),
                    0.22,
                    sides=8,
                )

        # 4. Offset Ballistic Fire-Control Sensor Pod (upper left shoulder)
        ts = _sample_top(
            g, x0 + 0.20 * dx, x0 + 0.36 * dx, cz - 9.2, cz - 4.8, nx=2, nz=2, max_spread=2.5
        )
        if ts is not None:
            _safe_box(
                m,
                ALLOY,
                (x0 + 0.21 * dx, ts[1] - 0.30, cz - 8.6),
                (x0 + 0.35 * dx, ts[0] + 0.94, cz - 5.2),
                bevel=0.08,
                cut=0.55,
                axis=1,
                label="fc_pod",
            )
            _safe_box(
                m,
                PLATE,
                (x0 + 0.20 * dx, ts[0] + 0.68, cz - 8.8),
                (x0 + 0.36 * dx, ts[0] + 1.06, cz - 5.0),
                bevel=0.06,
                cut=0.5,
                axis=1,
                label="fc_hood",
            )
            _safe_cyl(
                m,
                OPTIC,
                0,
                x0 + 0.33 * dx,
                x0 + 0.38 * dx,
                ts[0] + 0.44,
                cz - 7.4,
                0.38,
                sides=10,
                label="fc_optic1",
            )
            _safe_cyl(
                m,
                GLASS,
                0,
                x0 + 0.33 * dx,
                x0 + 0.38 * dx,
                ts[0] + 0.44,
                cz - 6.2,
                0.32,
                sides=10,
                label="fc_optic2",
            )
            _safe_box(
                m,
                DISPLAY,
                (x0 + 0.19 * dx, ts[0] + 0.26, cz - 7.8),
                (x0 + 0.22 * dx, ts[0] + 0.66, cz - 5.8),
                bevel=0.02,
                axis=0,
                label="fc_disp",
            )


# ---------------------------------------------------------------------------
# 4. ArtilleryTurretT3 (Superheavy Strategic Rail Artillery)
# ---------------------------------------------------------------------------
def _build_artillery_t3(m, g):
    x0, y0, z0 = float(g.lo[0]), float(g.lo[1]), float(g.lo[2])
    x1, y1, z1 = float(g.hi[0]), float(g.hi[1]), float(g.hi[2])
    dx, _dy, _dz = x1 - x0, y1 - y0, z1 - z0
    cx, cy, cz = 0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * (z0 + z1)

    if g.segment is None:
        # Massive Cruciform Seismic Baseplate (keep ±Z and ±X notches clear!)
        for sx in (-1, 1):
            for sz in (-1, 1):
                qx0 = x0 + 0.5 if sx < 0 else cx + 6.0
                qx1 = cx - 6.0 if sx < 0 else x1 - 0.5
                qz0 = z0 + 0.5 if sz < 0 else cz + 12.0
                qz1 = cz - 12.0 if sz < 0 else z1 - 0.5
                band = _find_top_band(g, qx0, qx1, qz0, qz1, y0 + 1.5, y1 - 1.5, step=1.8)
                if band is not None:
                    bx0, bx1, bz0, bz1, _, _, _ = band
                    mx, mz = 0.5 * (bx0 + bx1), 0.5 * (bz0 + bz1)
                    _add_corner_stabilizer(
                        m,
                        g,
                        mx - 4.2,
                        mx + 4.2,
                        mz - 3.8,
                        mz + 3.8,
                        sx,
                        sz,
                        plate_mat=PLATE,
                        accent_mat=IVORY,
                        out=0.76,
                    )

        # Heavy strategic slew-bearing gear ring around central plateau
        _add_ring_collar(
            m, g, cx, cz, 12.2, 15.2, n_seg=16, mat=STEEL, accent_mat=GRAPHITE, out=0.52
        )
        _add_ring_collar(m, g, cx, cz, 15.4, 17.8, n_seg=8, mat=PLATE, accent_mat=SLATE, out=0.38)

        # 4 High-voltage transformer feeder boxes + copper busbars on diagonal steps
        for sx in (-1, 1):
            for sz in (-1, 1):
                tx = cx + sx * 16.5
                tz = cz + sz * 15.0
                t = g.top(tx, tz)
                if t is not None:
                    _safe_box(
                        m,
                        ALLOY,
                        (tx - 2.0, t - 0.30, tz - 1.6),
                        (tx + 2.0, t + 0.74, tz + 1.6),
                        bevel=0.08,
                        cut=0.35,
                        axis=1,
                        label="hv_box",
                    )
                    _safe_box(
                        m,
                        ORANGE,
                        (tx - 0.9, t + 0.52, tz - 0.7),
                        (tx + 0.9, t + 0.92, tz + 0.7),
                        bevel=0.04,
                        axis=1,
                        label="hv_switch",
                    )
                    _safe_tube(
                        m,
                        COPPER,
                        (tx, t + 0.42, tz),
                        (cx + sx * 13.0, t + 0.42, cz + sz * 11.5),
                        0.24,
                        sides=8,
                    )
        return

    if g.segment == 255:
        # Rotating Strategic Artillery Carriage & Supercapacitor Deck
        # 1. Twin Heavy Elevation Trunnion Cheek Walls (±Z)
        for sz in (-1, 1):
            _add_armor_panel(
                m,
                g,
                2,
                sz,
                cx - 14.0,
                cx - 1.5,
                y0 + 1.6,
                y1 - 1.2,
                mat=PLATE,
                trim_mat=SLATE,
                out=0.76,
                chamfer=1.1,
            )
            _add_armor_panel(
                m,
                g,
                2,
                sz,
                cx + 1.0,
                cx + 13.5,
                y0 + 1.6,
                y1 - 1.2,
                mat=PLATE,
                trim_mat=IVORY,
                out=0.80,
                chamfer=1.1,
            )
            # Recessed cooling louver bay on lower cheek
            _add_louver_vent(
                m,
                g,
                2,
                sz,
                cx - 12.0,
                cx + 10.0,
                y0 + 1.2,
                y0 + 4.8,
                n_slats=6,
                slat_along_b=False,
                frame_mat=ALLOY,
                back_mat=GRAPHITE,
                slat_mat=STEEL,
                out=0.58,
            )
            # Massive cylindrical elevation trunnion hub
            tr = _sample_edge(g, 2, sz, cx - 3.0, cx + 3.0, cy - 1.8, cy + 2.4, na=2, nb=2)
            if tr is not None:
                s0, s1 = _edge_span(tr[0], tr[1], sz, 0.30, 0.88)
                _safe_cyl(
                    m,
                    STEEL,
                    2,
                    s0,
                    s1,
                    cx,
                    cy + 0.5,
                    2.8,
                    sides=16,
                    bevel=0.12,
                    label="t3_trunnion",
                )
                t0, t1 = _edge_span(tr[0], tr[1], sz, -0.04, 1.06)
                _safe_cyl(
                    m,
                    ALLOY,
                    2,
                    t0,
                    t1,
                    cx,
                    cy + 0.5,
                    1.65,
                    sides=12,
                    bevel=0.08,
                    label="t3_trunnion_cap",
                )
            # Top deck articulated service catwalk along outer ±Z flank (center open for barrel!)
            qz0 = z0 + 2.2 if sz < 0 else z1 - 6.8
            qz1 = z0 + 6.8 if sz < 0 else z1 - 2.2
            _add_catwalk(
                m, g, cx - 11.0, cx + 11.0, qz0, qz1, along_x=True, rail_sign=sz, n_treads=5
            )

        # 2. Rear Supercapacitor & High-Capacity Radiator Bustle (-X)
        _add_louver_vent(
            m,
            g,
            0,
            -1,
            y0 + 1.6,
            y1 - 1.4,
            cz - 9.0,
            cz + 9.0,
            n_slats=6,
            slat_along_b=True,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.66,
        )
        for sz in (-1, 1):
            _add_capacitor_drum(
                m,
                g,
                x0 + 6.5,
                cz + sz * 11.5,
                2.4,
                1.02,
                body_mat=ALLOY,
                glow_mat=CORE,
                cap_mat=STEEL,
            )
            _add_capacitor_drum(
                m,
                g,
                x0 + 12.2,
                cz + sz * 12.5,
                1.9,
                0.94,
                body_mat=ALLOY,
                glow_mat=ENERGY,
                cap_mat=STEEL,
            )
            t_b = g.top(x0 + 9.5, cz + sz * 11.8)
            if t_b is not None:
                _add_conduit_chain(
                    m,
                    [
                        (x0 + 6.5, t_b + 0.52, cz + sz * 11.5),
                        (x0 + 12.2, t_b + 0.52, cz + sz * 12.5),
                        (cx + 1.5, t_b + 0.52, cz + sz * 12.5),
                    ],
                    r=0.30,
                    pipe_mat=COPPER,
                    clamp_mat=STEEL,
                )
        # Rear hoist overhang
        er = _sample_edge(g, 0, -1, y1 - 2.8, y1 - 0.6, cz - 6.5, cz + 6.5, na=2, nb=3)
        if er is not None:
            s0, s1 = _edge_span(er[0], er[1], -1, 0.28, 0.78)
            _safe_box(
                m,
                PLATE,
                (s0, y1 - 2.6, cz - 6.4),
                (s1, y1 - 0.6, cz + 6.4),
                bevel=0.08,
                axis=0,
                label="t3_bustle_lip",
            )
            _safe_box(
                m,
                ORANGE,
                (s0 - 0.16, y1 - 2.0, cz - 3.2),
                (s0 + 0.32, y1 - 1.1, cz + 3.2),
                bevel=0.04,
                axis=0,
                label="t3_hoist",
            )

        # 3. Forward Blast Apron (+X)
        for sz in (-1, 1):
            _add_armor_panel(
                m,
                g,
                0,
                1,
                y0 + 1.4,
                y1 - 1.4,
                cz + sz * 7.8 - 5.4,
                cz + sz * 7.8 + 5.4,
                mat=PLATE,
                trim_mat=IVORY,
                out=0.74,
                chamfer=1.0,
            )

        # 4. Offset Strategic Ballistic Radar / Fire-Control Pod (front-left deck)
        t_fc = _sample_top(g, cx + 6.0, cx + 14.0, cz - 14.5, cz - 9.0, nx=2, nz=2, max_spread=2.2)
        if t_fc is not None:
            _safe_box(
                m,
                ALLOY,
                (cx + 6.4, t_fc[1] - 0.30, cz - 14.0),
                (cx + 13.6, t_fc[0] + 0.94, cz - 9.4),
                bevel=0.08,
                cut=0.7,
                axis=1,
                label="t3_fc_pod",
            )
            _safe_box(
                m,
                PLATE,
                (cx + 6.0, t_fc[0] + 0.66, cz - 14.2),
                (cx + 13.9, t_fc[0] + 1.08, cz - 9.2),
                bevel=0.06,
                cut=0.65,
                axis=1,
                label="t3_fc_hood",
            )
            _safe_cyl(
                m,
                OPTIC,
                0,
                cx + 13.4,
                cx + 14.1,
                t_fc[0] + 0.44,
                cz - 12.6,
                0.42,
                sides=10,
                label="t3_fc_opt",
            )
            _safe_cyl(
                m,
                GLASS,
                0,
                cx + 13.4,
                cx + 14.1,
                t_fc[0] + 0.44,
                cz - 11.0,
                0.36,
                sides=10,
                label="t3_fc_glass",
            )
            _safe_box(
                m,
                DISPLAY,
                (cx + 6.1, t_fc[0] + 0.28, cz - 13.0),
                (cx + 6.5, t_fc[0] + 0.68, cz - 10.4),
                bevel=0.02,
                axis=0,
                label="t3_fc_disp",
            )
        return

    # Segment 0 (or any moving barrel segment): Elevating Superheavy Rail/Plasma Siege Barrel!
    # 1. Breech Carapace (x0 .. x0 + 0.27*dx)
    bx1 = x0 + 0.27 * dx
    sl_b = _probe_emitter_slice(g, x0 + 0.14 * dx, z0, z1, y0 - 1.0, y1 + 1.0)
    if sl_b is not None:
        by0, by1, bz0, bz1 = sl_b
        _add_armor_panel(
            m,
            g,
            1,
            1,
            bz0 + 0.8,
            bz1 - 0.8,
            x0 + 0.6,
            bx1,
            mat=PLATE,
            trim_mat=IVORY,
            out=0.66,
            chamfer=0.8,
        )
        for sz in (-1, 1):
            _add_armor_panel(
                m,
                g,
                2,
                sz,
                x0 + 0.8,
                bx1,
                by0 + 0.6,
                by1 - 0.6,
                mat=PLATE,
                trim_mat=ALLOY,
                out=0.68,
                chamfer=0.6,
            )
            ze = bz1 if sz > 0 else bz0
            # Heavy lateral recoil recuperator cylinders
            _safe_cyl(
                m,
                STEEL,
                0,
                x0 + 1.2,
                x0 + 0.36 * dx,
                cy - 0.6,
                ze + sz * 0.56,
                0.58,
                sides=10,
                bevel=0.06,
                label="breech_recoil",
            )
            _safe_cyl(
                m,
                ALLOY,
                0,
                x0 + 0.34 * dx,
                x0 + 0.44 * dx,
                cy - 0.6,
                ze + sz * 0.56,
                0.38,
                sides=10,
                bevel=0.04,
                label="breech_rod",
            )
        # Rear breech block & charge bars
        _add_armor_panel(
            m,
            g,
            0,
            -1,
            by0 + 0.6,
            by1 - 0.6,
            bz0 + 1.2,
            bz1 - 1.2,
            mat=GRAPHITE,
            trim_mat=STEEL,
            out=0.56,
            chamfer=0.5,
        )
        for sz in (-1, 1):
            t_br = g.top(x0 + 0.16 * dx, cz + sz * 3.0)
            if t_br is not None:
                _safe_box(
                    m,
                    CORE,
                    (x0 + 0.08 * dx, t_br + 0.22, cz + sz * 3.0 - 0.65),
                    (x0 + 0.24 * dx, t_br + 0.78, cz + sz * 3.0 + 0.65),
                    bevel=0.04,
                    axis=1,
                    label="breech_core",
                )

    # 2. Segmented Electromagnetic Accelerator Spine (5 stations along x0+0.28*dx .. x0+0.84*dx)
    n_st = 5
    st_xs = [x0 + (0.30 + 0.125 * i) * dx for i in range(n_st)]
    valid_st = []
    for sx_pos in st_xs:
        sl = _probe_emitter_slice(g, sx_pos, z0, z1, y0 - 1.0, y1 + 1.0)
        if sl is not None:
            valid_st.append((sx_pos, sl))

    for i, (sx_pos, (sy0, sy1, sz0, sz1)) in enumerate(valid_st):
        scy = 0.5 * (sy0 + sy1)
        scz = 0.5 * (sz0 + sz1)
        # Side magnetic yoke cheeks
        for sz in (-1, 1):
            ze = sz1 if sz > 0 else sz0
            zs0, zs1 = _edge_span(ze, ze, sz, 0.28, 0.74)
            _safe_box(
                m,
                ALLOY if i % 2 == 0 else PLATE,
                (sx_pos - 0.95, sy0 - 0.16, zs0),
                (sx_pos + 0.95, sy1 + 0.22, zs1),
                bevel=0.07,
                axis=0,
                label="rail_yoke",
            )
            # Fin rib
            rf0, rf1 = _edge_span(ze, ze, sz, 0.18, 0.92)
            _safe_box(
                m,
                GRAPHITE,
                (sx_pos - 0.32, sy0 + 0.35, rf0),
                (sx_pos + 0.32, sy1 - 0.35, rf1),
                bevel=0.04,
                axis=0,
                label="rail_fin",
            )
        # Top bridge only where center is occupied (preserves twin-rail open slot if present!)
        t_mid = g.top(sx_pos, scz)
        if t_mid is not None:
            _safe_box(
                m,
                PLATE,
                (sx_pos - 0.75, t_mid - 0.24, sz0 + 0.6),
                (sx_pos + 0.75, t_mid + 0.64, sz1 - 0.6),
                bevel=0.07,
                axis=1,
                label="rail_bridge",
            )
        else:
            # Independent left & right top caps for twin-rail geometry
            for sz in (-1, 1):
                rz = sz1 - 1.6 if sz > 0 else sz0 + 1.6
                tl = g.top(sx_pos, rz)
                if tl is not None:
                    _safe_box(
                        m,
                        PLATE,
                        (sx_pos - 0.80, tl - 0.24, rz - 1.1),
                        (sx_pos + 0.80, tl + 0.64, rz + 1.1),
                        bevel=0.07,
                        axis=1,
                        label="twin_cap",
                    )

        # Glowing accelerator coil segments & copper power rails between stations
        if i + 1 < len(valid_st):
            nx_pos, (ny0, _ny1, nz0, nz1) = valid_st[i + 1]
            for sz in (-1, 1):
                ze = 0.5 * ((sz1 + nz1) if sz > 0 else (sz0 + nz0))
                zs0, zs1 = _edge_span(ze, ze, sz, 0.20, 0.48)
                _safe_box(
                    m,
                    ENERGY,
                    (sx_pos + 0.98, scy - 0.42, zs0),
                    (nx_pos - 0.98, scy + 0.42, zs1),
                    bevel=0.04,
                    axis=2,
                    label="rail_coil",
                )
                _safe_tube(
                    m,
                    COPPER,
                    (sx_pos + 0.8, sy0 + 0.55, ze + sz * 0.44),
                    (nx_pos - 0.8, ny0 + 0.55, ze + sz * 0.44),
                    0.18,
                    sides=8,
                )

    # 3. Heavy Muzzle Focus & Thermal Choke Array (front x0 + 0.85*dx .. x1)
    sl_m = _probe_emitter_slice(g, x1 - 2.2, z0, z1, y0 - 1.0, y1 + 1.0)
    if sl_m is not None:
        my0, my1, mz0, mz1 = sl_m
        mcy = 0.5 * (my0 + my1)
        # Ceramic thermal sleeve before muzzle brake
        for sz in (-1, 1):
            ze = mz1 if sz > 0 else mz0
            zs0, zs1 = _edge_span(ze, ze, sz, 0.24, 0.58)
            _safe_box(
                m,
                IVORY,
                (x1 - 5.2, my0 + 0.4, zs0),
                (x1 - 2.6, my1 - 0.4, zs1),
                bevel=0.06,
                axis=2,
                label="muzzle_ceramic",
            )
            # Heavy muzzle stabilizer fin + caution tab
            fs0, fs1 = _edge_span(ze, ze, sz, 0.26, 0.86)
            _safe_box(
                m,
                STEEL,
                (x1 - 2.4, my0 - 0.35, fs0),
                (x1 - 0.1, my1 + 0.35, fs1),
                bevel=0.08,
                axis=0,
                label="t3_muzzle_side",
            )
            _safe_box(
                m,
                PLATE,
                (x1 - 2.1, mcy - 0.72, fs1 - 0.12 if sz > 0 else fs0 - 0.22),
                (x1 + 0.25, mcy + 0.72, fs1 + 0.22 if sz > 0 else fs0 + 0.12),
                bevel=0.06,
                axis=2,
                label="t3_muzzle_fin",
            )
            _safe_box(
                m,
                ORANGE,
                (x1 - 2.2, my1 - 0.15, ze - 0.8 if sz > 0 else ze + 0.1),
                (x1 - 0.8, my1 + 0.52, ze + 0.1 if sz > 0 else ze + 0.8),
                bevel=0.03,
                axis=1,
                label="t3_muzzle_warn",
            )
        # Upper & lower muzzle frame bars (leaving front bore open!)
        if g.top(x1 - 1.4, 0.5 * (mz0 + mz1)) is not None:
            _safe_box(
                m,
                STEEL,
                (x1 - 2.3, my1 - 0.24, mz0 - 0.22),
                (x1 - 0.1, my1 + 0.68, mz1 + 0.22),
                bevel=0.08,
                axis=1,
                label="t3_muzzle_top",
            )
            _safe_box(
                m,
                STEEL,
                (x1 - 2.3, my0 - 0.62, mz0 - 0.22),
                (x1 - 0.1, my0 + 0.24, mz1 + 0.22),
                bevel=0.08,
                axis=1,
                label="t3_muzzle_bot",
            )


# ---------------------------------------------------------------------------
# 5. NuclearSilo (Strategic Launch Complex)
# ---------------------------------------------------------------------------
def _build_nuclear_silo(m, g):
    if g.segment not in (None, 255):
        return
    x0, y0, z0 = float(g.lo[0]), float(g.lo[1]), float(g.lo[2])
    x1, y1, z1 = float(g.hi[0]), float(g.hi[1]), float(g.hi[2])
    dx, dy, dz = x1 - x0, y1 - y0, z1 - z0
    cx, cz = 0.5 * (x0 + x1), 0.5 * (z0 + z1)

    # Adaptively discover architectural elevation bands
    spire = _find_top_band(
        g,
        x0 + 0.25 * dx,
        x1 - 0.25 * dx,
        z0 + 0.25 * dz,
        z1 - 0.25 * dz,
        y0 + 0.72 * dy,
        y1 + 1.0,
        step=1.8,
    )
    collar = _find_top_band(
        g,
        x0 + 0.18 * dx,
        x1 - 0.18 * dx,
        z0 + 0.18 * dz,
        z1 - 0.18 * dz,
        y0 + 0.48 * dy,
        y0 + 0.71 * dy,
        step=2.0,
    )
    bunker = _find_top_band(
        g, x0 + 1.0, cx - 2.0, z0 + 1.0, cz - 2.0, y0 + 0.34 * dy, y0 + 0.54 * dy, step=1.8
    )

    # 1. Central Launch Spire ('eeed') & Silo Blast Collar ('9')
    if spire is not None:
        sx0, sx1, sz0, sz1, _smed, symax, _ = spire
        scx, scz = 0.5 * (sx0 + sx1), 0.5 * (sz0 + sz1)
        # 4 vertical umbilical gantry buttress ribs on the 4 flanks of the tall launch spire
        y_sp_lo = y0 + 0.62 * dy
        y_sp_hi = symax - 2.0
        for axis_f in (0, 2):
            for sgn in (-1, 1):
                if axis_f == 0:
                    _add_armor_panel(
                        m,
                        g,
                        0,
                        sgn,
                        y_sp_lo,
                        y_sp_hi,
                        scz - 2.6,
                        scz + 2.6,
                        mat=ALLOY,
                        trim_mat=PLATE,
                        out=0.72,
                        chamfer=0.6,
                    )
                    _add_louver_vent(
                        m,
                        g,
                        0,
                        sgn,
                        symax - 9.5,
                        symax - 4.0,
                        scz - 3.6,
                        scz + 3.6,
                        n_slats=3,
                        slat_along_b=True,
                        frame_mat=GRAPHITE,
                        back_mat=SLATE,
                        slat_mat=STEEL,
                        out=0.56,
                    )
                else:
                    _add_armor_panel(
                        m,
                        g,
                        2,
                        sgn,
                        scx - 2.6,
                        scx + 2.6,
                        y_sp_lo,
                        y_sp_hi,
                        mat=ALLOY,
                        trim_mat=PLATE,
                        out=0.72,
                        chamfer=0.6,
                    )
                    _add_louver_vent(
                        m,
                        g,
                        2,
                        sgn,
                        scx - 3.6,
                        scx + 3.6,
                        symax - 9.5,
                        symax - 4.0,
                        n_slats=3,
                        slat_along_b=False,
                        frame_mat=GRAPHITE,
                        back_mat=SLATE,
                        slat_mat=STEEL,
                        out=0.56,
                    )
        # Crown blast-hatch seam ribs & 4 warning beacons
        _safe_box(
            m,
            STEEL,
            (sx0 + 0.8, symax - 0.25, scz - 0.55),
            (sx1 - 0.8, symax + 0.52, scz + 0.55),
            bevel=0.06,
            axis=1,
            label="silo_hatch_seam",
        )
        _safe_box(
            m,
            STEEL,
            (scx - 0.55, symax - 0.25, sz0 + 0.8),
            (scx + 0.55, symax + 0.44, sz1 - 0.8),
            bevel=0.06,
            axis=1,
            label="silo_hatch_seam2",
        )
        for dx_s in (-1, 1):
            for dz_s in (-1, 1):
                bx = scx + dx_s * max(2.2, 0.36 * (sx1 - sx0))
                bz = scz + dz_s * max(2.2, 0.36 * (sz1 - sz0))
                bt = g.top(bx, bz)
                if bt is not None:
                    _safe_box(
                        m,
                        GRAPHITE,
                        (bx - 0.85, bt - 0.24, bz - 0.85),
                        (bx + 0.85, bt + 0.46, bz + 0.85),
                        bevel=0.06,
                        cut=0.22,
                        axis=1,
                        label="beacon_base",
                    )
                    _safe_cyl(
                        m,
                        ORANGE if (dx_s * dz_s > 0) else ENERGY,
                        1,
                        bt + 0.36,
                        bt + 0.96,
                        bz,
                        bx,
                        0.48,
                        sides=8,
                        bevel=0.04,
                        label="silo_beacon",
                    )

    if collar is not None:
        kx0, kx1, kz0, kz1, kmed, _kymax, _ = collar
        kcx, kcz = 0.5 * (kx0 + kx1), 0.5 * (kz0 + kz1)
        kr = 0.44 * min(kx1 - kx0, kz1 - kz0)
        # 8 radial hydraulic blast-door clamp actuators around the silo collar
        for i in range(8):
            ang = i * math.pi / 4.0
            ca, sa = math.cos(ang), math.sin(ang)
            ax = kcx + kr * ca
            az = kcz + kr * sa
            t = g.top(ax, az)
            if t is None or t > y0 + 0.72 * dy:
                continue
            _safe_box(
                m,
                PLATE,
                (ax - 1.4, t - 0.30, az - 1.4),
                (ax + 1.4, t + 0.66, az + 1.4),
                bevel=0.08,
                cut=0.35,
                axis=1,
                label="clamp_house",
            )
            _safe_box(
                m,
                ORANGE,
                (ax - 0.65, t + 0.48, az - 0.65),
                (ax + 0.65, t + 0.92, az + 0.65),
                bevel=0.04,
                axis=1,
                label="clamp_latch",
            )
            _safe_tube(
                m,
                STEEL,
                (ax, t + 0.44, az),
                (ax - ca * 2.2, t + 0.44, az - sa * 2.2),
                0.24,
                sides=8,
            )
        # Collar vertical side armor ribs
        y_col_lo = y0 + 0.36 * dy
        y_col_hi = kmed - 1.2
        for sgn in (-1, 1):
            _add_armor_panel(
                m,
                g,
                0,
                sgn,
                y_col_lo,
                y_col_hi,
                kcz - 7.5,
                kcz + 7.5,
                mat=PLATE,
                trim_mat=SLATE,
                out=0.68,
                chamfer=1.0,
            )
            _add_armor_panel(
                m,
                g,
                2,
                sgn,
                kcx - 7.5,
                kcx + 7.5,
                y_col_lo,
                y_col_hi,
                mat=PLATE,
                trim_mat=SLATE,
                out=0.68,
                chamfer=1.0,
            )

    # 2. Asymmetric Launch Control Blockhouse ('7776' at -X, -Z corner)
    if bunker is not None:
        bx0, bx1, bz0, bz1, bmed, bymax, _ = bunker
        bcx, bcz = 0.5 * (bx0 + bx1), 0.5 * (bz0 + bz1)
        # Cantilevered armored command roof fascia + ivory thermal band
        _safe_box(
            m,
            PLATE,
            (bx0 + 0.4, bmed - 0.30, bz0 + 0.4),
            (bx1 - 0.4, bymax + 0.58, bz1 - 0.4),
            bevel=0.10,
            cut=0.9,
            axis=1,
            label="bunk_roof",
        )
        _safe_box(
            m,
            IVORY,
            (bx0 + 1.6, bymax + 0.22, bz0 + 1.6),
            (bx1 - 1.6, bymax + 0.78, bz1 - 1.6),
            bevel=0.06,
            cut=0.5,
            axis=1,
            label="bunk_trim",
        )
        # Blast-shuttered observation bridge facing central silo (+X and +Z sides of blockhouse)
        _add_optic_pod(
            m,
            g,
            0,
            1,
            bymax - 2.6,
            bcz,
            3.2,
            6.2,
            hood_mat=ALLOY,
            lens_mat=OPTIC,
            glass_mat=GLASS,
            out=0.76,
        )
        res_ob = _sample_edge(g, 2, 1, bx0 + 2.0, bx1 - 1.6, bymax - 3.8, bymax - 1.2, na=3, nb=2)
        if res_ob is not None:
            s0, s1 = _edge_span(res_ob[0], res_ob[1], 1, 0.26, 0.70)
            _safe_box(
                m,
                GRAPHITE,
                (bx0 + 2.0, bymax - 3.8, s0),
                (bx1 - 1.6, bymax - 1.2, s1),
                bevel=0.06,
                axis=2,
                label="bunk_win_frame",
            )
            _safe_box(
                m,
                GLASS,
                (bx0 + 2.6, bymax - 3.3, s1 - 0.14),
                (bx1 - 2.2, bymax - 1.7, s1 + 0.08),
                bevel=0.02,
                axis=2,
                label="bunk_glass",
            )
            _safe_box(
                m,
                DISPLAY,
                (bx0 + 3.0, bymax - 3.1, s1 - 0.20),
                (bx1 - 2.6, bymax - 2.2, s1 - 0.02),
                bevel=0.01,
                axis=2,
                label="bunk_disp",
            )
        # Exterior wall HVAC louver on -X side of blockhouse
        _add_louver_vent(
            m,
            g,
            0,
            -1,
            y0 + 0.22 * dy,
            bymax - 2.4,
            bz0 + 1.8,
            bz1 - 1.8,
            n_slats=4,
            slat_along_b=True,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.60,
        )
        # Roof comms / uplink array (compact, within 1.12 cells outward)
        _safe_box(
            m,
            ALLOY,
            (bcx - 2.0, bymax + 0.44, bcz - 2.0),
            (bcx + 2.0, bymax + 0.98, bcz + 2.0),
            bevel=0.06,
            cut=0.4,
            axis=1,
            label="uplink_base",
        )
        _safe_cyl(
            m,
            STEEL,
            1,
            bymax + 0.62,
            bymax + 1.12,
            bcz - 0.9,
            bcx - 0.9,
            0.24,
            sides=8,
            label="uplink_mast1",
        )
        _safe_cyl(
            m,
            ORANGE,
            1,
            bymax + 0.62,
            bymax + 1.12,
            bcz + 0.9,
            bcx + 0.9,
            0.24,
            sides=8,
            label="uplink_mast2",
        )
        # Heavy copper + steel umbilical pipes connecting blockhouse toward central collar
        if collar is not None:
            _add_conduit_chain(
                m,
                [
                    (bx1 - 0.5, bymax - 0.8, bcz),
                    (0.5 * (bx1 + collar[0]), bymax - 0.8, 0.5 * (bcz + cz)),
                    (collar[0] + 0.6, bymax - 0.8, cz - 4.0),
                ],
                r=0.34,
                pipe_mat=COPPER,
                clamp_mat=STEEL,
            )

    # 3. Main Blast Deck ('4'/'5' terrace): Cryo Propellant Tanks, Catwalks & Exhaust Louvers
    for tx, tz in ((x1 - 10.5, z1 - 10.5), (x0 + 10.5, z1 - 10.5), (x1 - 10.5, z0 + 10.5)):
        _add_capacitor_drum(m, g, tx, tz, 3.0, 1.05, body_mat=ALLOY, glow_mat=CORE, cap_mat=STEEL)
        _add_capacitor_drum(
            m,
            g,
            tx + (4.2 if tx < cx else -4.2),
            tz,
            1.85,
            0.92,
            body_mat=ALLOY,
            glow_mat=ENERGY,
            cap_mat=STEEL,
        )
        tt = g.top(tx, tz)
        if tt is not None:
            _safe_tube(
                m,
                COPPER,
                (tx, tt + 0.52, tz),
                (cx + (12.0 if tx > cx else -12.0), tt + 0.52, cz + (12.0 if tz > cz else -12.0)),
                0.30,
                sides=8,
            )

    # Articulated service catwalks on +X and +Z main deck aprons
    _add_catwalk(
        m, g, x1 - 11.5, x1 - 7.0, cz - 12.0, cz + 12.0, along_x=False, rail_sign=1, n_treads=6
    )
    _add_catwalk(
        m, g, cx - 12.0, cx + 12.0, z1 - 11.5, z1 - 7.0, along_x=True, rail_sign=1, n_treads=6
    )

    # Deep-slatted flame-trench exhaust vents in the vertical main bunker walls
    y_vent_lo = y0 + 0.14 * dy
    y_vent_hi = y0 + 0.28 * dy
    for sgn in (-1, 1):
        _add_louver_vent(
            m,
            g,
            0,
            sgn,
            y_vent_lo,
            y_vent_hi,
            cz - 10.5,
            cz + 10.5,
            n_slats=4,
            slat_along_b=True,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.64,
        )
        _add_louver_vent(
            m,
            g,
            2,
            sgn,
            cx - 10.5,
            cx + 10.5,
            y_vent_lo,
            y_vent_hi,
            n_slats=4,
            slat_along_b=False,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.64,
        )

    # 4. Outer Foundation Bastion Skirt ('1' rim), Corner Buttresses & Hazard Curbs
    for sx in (-1, 1):
        for sz in (-1, 1):
            px0 = x0 + 0.6 if sx < 0 else x1 - 6.8
            px1 = x0 + 6.8 if sx < 0 else x1 - 0.6
            pz0 = z0 + 0.6 if sz < 0 else z1 - 6.8
            pz1 = z0 + 6.8 if sz < 0 else z1 - 0.6
            _add_corner_stabilizer(
                m, g, px0, px1, pz0, pz1, sx, sz, plate_mat=PLATE, accent_mat=IVORY, out=0.76
            )

    # High-visibility hazard curb blocks along the 4 blast-zone perimeter aprons
    for sgn in (-1, 1):
        for offset in (-12.0, 0.0, 12.0):
            tx = cx + offset
            tz = z1 - 2.6 if sgn > 0 else z0 + 2.6
            t = g.top(tx, tz)
            if t is not None and t < y0 + 0.18 * dy:
                _safe_box(
                    m,
                    ORANGE,
                    (tx - 3.4, t - 0.24, tz - 0.85),
                    (tx + 3.4, t + 0.44, tz + 0.85),
                    bevel=0.05,
                    axis=1,
                    label="hazard_curb",
                )
            tx2 = x1 - 2.6 if sgn > 0 else x0 + 2.6
            tz2 = cz + offset
            t2 = g.top(tx2, tz2)
            if t2 is not None and t2 < y0 + 0.18 * dy:
                _safe_box(
                    m,
                    ORANGE,
                    (tx2 - 0.85, t2 - 0.24, tz2 - 3.4),
                    (tx2 + 0.85, t2 + 0.44, tz2 + 3.4),
                    bevel=0.05,
                    axis=1,
                    label="hazard_curb",
                )

    # Recessed perimeter maintenance portals on +X and +Z lower facade
    for axis_p in (0, 2):
        if axis_p == 0:
            ep = _sample_edge(g, 0, 1, y0 + 0.5, y0 + 5.2, cz - 3.2, cz + 3.2, na=2, nb=3)
            if ep is not None:
                s0, s1 = _edge_span(ep[0], ep[1], 1, 0.26, 0.64)
                _safe_box(
                    m,
                    SLATE,
                    (s0, y0 + 0.6, cz - 2.8),
                    (s1, y0 + 4.8, cz + 2.8),
                    bevel=0.06,
                    axis=0,
                    label="silo_portal",
                )
                _safe_box(
                    m,
                    ALLOY,
                    (s0, y0 + 4.6, cz - 3.4),
                    (s1 + 0.16, y0 + 5.6, cz + 3.4),
                    bevel=0.06,
                    axis=0,
                    label="portal_lintel",
                )
                _safe_box(
                    m,
                    DISPLAY,
                    (s1 - 0.08, y0 + 2.4, cz + 3.0),
                    (s1 + 0.16, y0 + 3.8, cz + 4.2),
                    bevel=0.02,
                    axis=0,
                    label="portal_pad",
                )
        else:
            ep = _sample_edge(g, 2, 1, cx - 3.2, cx + 3.2, y0 + 0.5, y0 + 5.2, na=3, nb=2)
            if ep is not None:
                s0, s1 = _edge_span(ep[0], ep[1], 1, 0.26, 0.64)
                _safe_box(
                    m,
                    SLATE,
                    (cx - 2.8, y0 + 0.6, s0),
                    (cx + 2.8, y0 + 4.8, s1),
                    bevel=0.06,
                    axis=2,
                    label="silo_portal",
                )
                _safe_box(
                    m,
                    ALLOY,
                    (cx - 3.4, y0 + 4.6, s0),
                    (cx + 3.4, y0 + 5.6, s1 + 0.16),
                    bevel=0.06,
                    axis=2,
                    label="portal_lintel",
                )
                _safe_box(
                    m,
                    DISPLAY,
                    (cx + 3.0, y0 + 2.4, s1 - 0.08),
                    (cx + 4.2, y0 + 3.8, s1 + 0.16),
                    bevel=0.02,
                    axis=2,
                    label="portal_pad",
                )


# ---------------------------------------------------------------------------
# 6. Base (Faction Command Headquarters Citadel — Non-Combat HQ)
# ---------------------------------------------------------------------------
def _build_base(m, g):
    if g.segment not in (None, 255):
        return
    x0, y0, z0 = float(g.lo[0]), float(g.lo[1]), float(g.lo[2])
    x1, y1, z1 = float(g.hi[0]), float(g.hi[1]), float(g.hi[2])
    _dx, dy, _dz = x1 - x0, y1 - y0, z1 - z0
    if dy < 10.0:
        return
    cx, cz = 0.5 * (x0 + x1), 0.5 * (z0 + z1)

    # 1. Four Tall Corner Bastion Pylons ('9999'/'aa')
    for sx in (-1, 1):
        for sz in (-1, 1):
            qx0 = x0 + 0.5 if sx < 0 else cx + 12.0
            qx1 = cx - 12.0 if sx < 0 else x1 - 0.5
            qz0 = z0 + 0.5 if sz < 0 else cz + 12.0
            qz1 = cz - 12.0 if sz < 0 else z1 - 0.5
            tow = _find_top_band(g, qx0, qx1, qz0, qz1, y0 + 0.50 * dy, y0 + 0.78 * dy, step=2.0)
            if tow is None:
                continue
            tx0, tx1, tz0, tz1, tmed, tymax, _ = tow
            tcx, tcz = 0.5 * (tx0 + tx1), 0.5 * (tz0 + tz1)

            # Outer corner architectural pilasters (PLATE + IVORY thermal inlay)
            _add_armor_panel(
                m,
                g,
                0,
                sx,
                y0 + 6.0,
                tymax - 2.5,
                tcz - 5.4,
                tcz + 5.4,
                mat=PLATE,
                trim_mat=IVORY,
                out=0.78,
                chamfer=1.1,
            )
            _add_armor_panel(
                m,
                g,
                2,
                sz,
                tcx - 5.4,
                tcx + 5.4,
                y0 + 6.0,
                tymax - 2.5,
                mat=PLATE,
                trim_mat=IVORY,
                out=0.78,
                chamfer=1.1,
            )
            # Lower plinth armor bumper + safety stripe
            _add_armor_panel(
                m,
                g,
                0,
                sx,
                y0 + 1.0,
                y0 + 5.2,
                tcz - 5.8,
                tcz + 5.8,
                mat=SLATE,
                trim_mat=ORANGE,
                out=0.62,
                chamfer=0.7,
            )
            # Inner courtyard-facing recessed HVAC louver vent
            _add_louver_vent(
                m,
                g,
                0,
                -sx,
                y0 + 14.0,
                tymax - 5.0,
                tcz - 4.2,
                tcz + 4.2,
                n_slats=4,
                slat_along_b=True,
                frame_mat=ALLOY,
                back_mat=GRAPHITE,
                slat_mat=STEEL,
                out=0.56,
            )

            # Rooftop parapet crown & specialized rooftop fixture
            _safe_box(
                m,
                ALLOY,
                (tx0 + 0.8, tmed - 0.30, tz0 + 0.8),
                (tx1 - 0.8, tymax + 0.54, tz1 - 0.8),
                bevel=0.10,
                cut=1.4,
                axis=1,
                label="pylon_crown",
            )
            _safe_box(
                m,
                ENERGY,
                (tcx - 3.6, tymax + 0.24, tcz - 3.6),
                (tcx + 3.6, tymax + 0.70, tcz + 3.6),
                bevel=0.05,
                cut=0.8,
                axis=1,
                label="pylon_beacon",
            )
            if sx > 0:
                # Front towers: Orbital Comms / Sensor Relay Pedestals
                _safe_box(
                    m,
                    PLATE,
                    (tcx - 2.4, tymax + 0.42, tcz - 2.4),
                    (tcx + 2.4, tymax + 0.94, tcz + 2.4),
                    bevel=0.07,
                    cut=0.5,
                    axis=1,
                    label="relay_base",
                )
                _safe_cyl(
                    m,
                    OPTIC,
                    1,
                    tymax + 0.62,
                    tymax + 1.12,
                    tcz,
                    tcx,
                    1.05,
                    sides=10,
                    bevel=0.05,
                    label="relay_dome",
                )
            else:
                # Rear towers: Heavy HVAC / Thermal Condenser Drums
                _add_capacitor_drum(
                    m, g, tcx - 2.0, tcz, 1.65, 0.98, body_mat=ALLOY, glow_mat=COPPER, cap_mat=STEEL
                )
                _add_capacitor_drum(
                    m, g, tcx + 2.0, tcz, 1.65, 0.98, body_mat=ALLOY, glow_mat=CORE, cap_mat=STEEL
                )

    # 2. Four Cardinal Logistics & Hangar Courtyards ('3' low aprons at ±X, ±Z)
    # Front (+X) Command Entrance Plaza & Main Hangar Gate
    ap_f = _sample_top(g, x1 - 12.0, x1 - 4.0, cz - 10.0, cz + 10.0, nx=2, nz=4, max_spread=2.5)
    if ap_f is not None:
        ay_f = ap_f[2]
        # Portal bulkhead set against inner citadel front wall above apron
        eg = _sample_edge(
            g, 0, 1, ay_f + 1.5, ay_f + 14.0, cz - 8.5, cz + 8.5, na=3, nb=4, max_spread=3.0
        )
        if eg is not None:
            s0, s1 = _edge_span(eg[0], eg[1], 1, 0.30, 0.66)
            _safe_box(
                m,
                SLATE,
                (s0, ay_f + 0.4, cz - 7.8),
                (s1, ay_f + 11.6, cz + 7.8),
                bevel=0.06,
                axis=0,
                label="hq_gate",
            )
            for gy in (ay_f + 3.2, ay_f + 6.4, ay_f + 9.4):
                _safe_box(
                    m,
                    STEEL,
                    (s1 - 0.14, gy - 0.28, cz - 7.4),
                    (s1 + 0.16, gy + 0.28, cz + 7.4),
                    bevel=0.04,
                    axis=0,
                    label="gate_rib",
                )
            for sz in (-1, 1):
                _safe_box(
                    m,
                    PLATE,
                    (s0, ay_f + 0.2, cz + sz * 8.6 - 1.4),
                    (s1 + 0.32, ay_f + 13.6, cz + sz * 8.6 + 1.4),
                    bevel=0.08,
                    axis=0,
                    label="gate_pillar",
                )
            _safe_box(
                m,
                IVORY,
                (s0, ay_f + 11.8, cz - 10.2),
                (s1 + 0.34, ay_f + 14.0, cz + 10.2),
                bevel=0.08,
                axis=0,
                label="gate_lintel",
            )
            _safe_box(
                m,
                DISPLAY,
                (s1 + 0.18, ay_f + 12.3, cz - 5.2),
                (s1 + 0.42, ay_f + 13.5, cz + 5.2),
                bevel=0.02,
                axis=0,
                label="gate_sign",
            )
        # Docking guide strips on front plaza apron
        for dz_g in (-6.5, -2.2, 2.2, 6.5):
            t_g = g.top(x1 - 7.5, cz + dz_g)
            if t_g is not None and t_g < y0 + 0.35 * dy:
                _safe_box(
                    m,
                    ORANGE,
                    (x1 - 11.0, t_g - 0.22, cz + dz_g - 0.45),
                    (x1 - 4.2, t_g + 0.36, cz + dz_g + 0.45),
                    bevel=0.04,
                    axis=1,
                    label="plaza_guide",
                )

    # Rear (-X) Engineering & Power Utility Bay
    ap_r = _sample_top(g, x0 + 4.5, x0 + 11.5, cz - 10.0, cz + 10.0, nx=2, nz=4, max_spread=3.5)
    if ap_r is not None:
        ay_r = ap_r[2]
        _add_louver_vent(
            m,
            g,
            0,
            -1,
            ay_r + 2.0,
            ay_r + 12.0,
            cz - 7.6,
            cz + 7.6,
            n_slats=5,
            slat_along_b=True,
            frame_mat=ALLOY,
            back_mat=GRAPHITE,
            slat_mat=STEEL,
            out=0.64,
        )
        for sz in (-1, 1):
            _add_capacitor_drum(
                m,
                g,
                x0 + 8.0,
                cz + sz * 6.8,
                2.2,
                1.02,
                body_mat=ALLOY,
                glow_mat=CORE,
                cap_mat=STEEL,
            )
        _add_catwalk(
            m, g, x0 + 4.5, x0 + 8.5, cz - 5.2, cz + 5.2, along_x=False, rail_sign=-1, n_treads=4
        )

    # Left & Right (±Z) Drone / Supply Logistics Bays
    for sz in (-1, 1):
        qz0 = z0 + 4.0 if sz < 0 else z1 - 12.0
        qz1 = z0 + 12.0 if sz < 0 else z1 - 4.0
        ap_s = _sample_top(g, cx - 10.0, cx + 10.0, qz0, qz1, nx=4, nz=2, max_spread=2.5)
        if ap_s is not None:
            ay_s = ap_s[2]
            es = _sample_edge(
                g, 2, sz, cx - 7.5, cx + 7.5, ay_s + 1.5, ay_s + 12.0, na=4, nb=3, max_spread=3.0
            )
            if es is not None:
                s0, s1 = _edge_span(es[0], es[1], sz, 0.28, 0.62)
                _safe_box(
                    m,
                    SLATE,
                    (cx - 6.8, ay_s + 0.5, s0),
                    (cx + 6.8, ay_s + 10.5, s1),
                    bevel=0.06,
                    axis=2,
                    label="bay_shutter",
                )
                for sy in (ay_s + 3.2, ay_s + 6.0, ay_s + 8.6):
                    _safe_box(
                        m,
                        STEEL,
                        (cx - 6.4, sy - 0.24, s1 - 0.14 if sz > 0 else s0 - 0.16),
                        (cx + 6.4, sy + 0.24, s1 + 0.16 if sz > 0 else s0 + 0.14),
                        bevel=0.04,
                        axis=2,
                        label="bay_rib",
                    )
                for sx_p in (-1, 1):
                    _safe_box(
                        m,
                        PLATE,
                        (cx + sx_p * 7.8 - 1.2, ay_s + 0.3, s0),
                        (cx + sx_p * 7.8 + 1.2, ay_s + 12.2, s1 + sz * 0.28),
                        bevel=0.08,
                        axis=2,
                        label="bay_gantry",
                    )
                _safe_box(
                    m,
                    ALLOY,
                    (cx - 9.0, ay_s + 10.8, s0),
                    (cx + 9.0, ay_s + 12.6, s1 + sz * 0.30),
                    bevel=0.07,
                    axis=2,
                    label="bay_header",
                )
            # Courtyard threshold bar & bollards
            bz_th = z0 + 6.8 if sz < 0 else z1 - 6.8
            t_th = g.top(cx, bz_th)
            if t_th is not None and t_th < y0 + 0.35 * dy:
                _safe_box(
                    m,
                    ORANGE,
                    (cx - 6.6, t_th - 0.22, bz_th - 0.55),
                    (cx + 6.6, t_th + 0.34, bz_th + 0.55),
                    bevel=0.04,
                    axis=1,
                    label="bay_thresh",
                )
                for dx_b in (-8.2, 8.2):
                    _safe_cyl(
                        m,
                        STEEL,
                        1,
                        t_th - 0.20,
                        t_th + 0.92,
                        bz_th,
                        cx + dx_b,
                        0.55,
                        sides=8,
                        bevel=0.05,
                        label="bay_bollard",
                    )

    # 3. Stepped Inner Fortress Curtain Ring ('b'/'c', y ~ 0.65..0.82 * dy)
    y_cur_lo = y0 + 0.56 * dy
    y_cur_hi = y0 + 0.78 * dy
    for sgn in (-1, 1):
        _add_armor_panel(
            m,
            g,
            0,
            sgn,
            y_cur_lo,
            y_cur_hi,
            cz - 13.5,
            cz + 13.5,
            mat=PLATE,
            trim_mat=ALLOY,
            out=0.72,
            chamfer=1.2,
        )
        _add_armor_panel(
            m,
            g,
            2,
            sgn,
            cx - 13.5,
            cx + 13.5,
            y_cur_lo,
            y_cur_hi,
            mat=PLATE,
            trim_mat=ALLOY,
            out=0.72,
            chamfer=1.2,
        )

    # 4. Elevated Central Command Citadel ('d'/'e'/'f')
    cit = _find_top_band(
        g, cx - 18.0, cx + 18.0, cz - 18.0, cz + 18.0, y0 + 0.78 * dy, y1 + 1.0, step=1.8
    )
    if cit is not None:
        _cx0, _cx1, _cz0, _cz1, cmed, _cymax, _ = cit
        # Wraparound Panoramic Command Bridge Fascia on all 4 faces
        y_br_lo = max(y0 + 0.76 * dy, cmed - 7.8)
        y_br_hi = cmed - 1.4
        for axis_b in (0, 2):
            for sgn in (-1, 1):
                if axis_b == 0:
                    eb = _sample_edge(
                        g,
                        0,
                        sgn,
                        y_br_lo,
                        y_br_hi,
                        cz - 10.5,
                        cz + 10.5,
                        na=2,
                        nb=4,
                        max_spread=2.5,
                    )
                    if eb is None:
                        continue
                    s0, s1 = _edge_span(eb[0], eb[1], sgn, 0.28, 0.68)
                    # Recessed display glow + outer dark glass band
                    _safe_box(
                        m,
                        DISPLAY,
                        (s0, y_br_lo + 1.1, cz - 9.8),
                        (s1 - sgn * 0.18, y_br_hi - 1.1, cz + 9.8),
                        bevel=0.02,
                        axis=0,
                        label="bridge_holo",
                    )
                    _safe_box(
                        m,
                        GLASS,
                        (s0, y_br_lo + 0.8, cz - 10.2),
                        (s1 - sgn * 0.04, y_br_hi - 0.8, cz + 10.2),
                        bevel=0.03,
                        axis=0,
                        label="bridge_glass",
                    )
                    # Cantilevered upper cornice brow & lower sill
                    _safe_box(
                        m,
                        IVORY,
                        (s0, y_br_hi - 0.9, cz - 11.4),
                        (s1 + sgn * 0.24, y_br_hi + 0.6, cz + 11.4),
                        bevel=0.07,
                        axis=0,
                        label="bridge_brow",
                    )
                    _safe_box(
                        m,
                        SLATE,
                        (s0, y_br_lo - 0.4, cz - 11.0),
                        (s1 + sgn * 0.16, y_br_lo + 0.9, cz + 11.0),
                        bevel=0.06,
                        axis=0,
                        label="bridge_sill",
                    )
                    # 3 sloped armored mullions
                    for dm in (-6.8, 0.0, 6.8):
                        _safe_box(
                            m,
                            PLATE,
                            (s0, y_br_lo + 0.4, cz + dm - 0.75),
                            (s1 + sgn * 0.20, y_br_hi - 0.4, cz + dm + 0.75),
                            bevel=0.05,
                            axis=0,
                            label="bridge_mullion",
                        )
                else:
                    eb = _sample_edge(
                        g,
                        2,
                        sgn,
                        cx - 10.5,
                        cx + 10.5,
                        y_br_lo,
                        y_br_hi,
                        na=4,
                        nb=2,
                        max_spread=2.5,
                    )
                    if eb is None:
                        continue
                    s0, s1 = _edge_span(eb[0], eb[1], sgn, 0.28, 0.68)
                    _safe_box(
                        m,
                        DISPLAY,
                        (cx - 9.8, y_br_lo + 1.1, s0),
                        (cx + 9.8, y_br_hi - 1.1, s1 - sgn * 0.18),
                        bevel=0.02,
                        axis=2,
                        label="bridge_holo",
                    )
                    _safe_box(
                        m,
                        GLASS,
                        (cx - 10.2, y_br_lo + 0.8, s0),
                        (cx + 10.2, y_br_hi - 0.8, s1 - sgn * 0.04),
                        bevel=0.03,
                        axis=2,
                        label="bridge_glass",
                    )
                    _safe_box(
                        m,
                        IVORY,
                        (cx - 11.4, y_br_hi - 0.9, s0),
                        (cx + 11.4, y_br_hi + 0.6, s1 + sgn * 0.24),
                        bevel=0.07,
                        axis=2,
                        label="bridge_brow",
                    )
                    _safe_box(
                        m,
                        SLATE,
                        (cx - 11.0, y_br_lo - 0.4, s0),
                        (cx + 11.0, y_br_lo + 0.9, s1 + sgn * 0.16),
                        bevel=0.06,
                        axis=2,
                        label="bridge_sill",
                    )
                    for dm in (-6.8, 0.0, 6.8):
                        _safe_box(
                            m,
                            PLATE,
                            (cx + dm - 0.75, y_br_lo + 0.4, s0),
                            (cx + dm + 0.75, y_br_hi - 0.4, s1 + sgn * 0.20),
                            bevel=0.05,
                            axis=2,
                            label="bridge_mullion",
                        )

        # Central Fusion Core Skylight Crown on the summit plateau ('eeee')
        sum_top = _sample_top(g, cx - 8.5, cx + 8.5, cz - 8.5, cz + 8.5, nx=3, nz=3, max_spread=3.0)
        if sum_top is not None:
            _symax, symin, smed = sum_top
            # Nested octagonal architectural ring frame
            poly_out = _chamfer_poly(cz - 8.6, cz + 8.6, cx - 8.6, cx + 8.6, 2.8, 2.8)
            _safe_extrusion(
                m, PLATE, 1, symin - 0.30, smed + 0.48, poly_out, bevel=0.10, label="core_frame_out"
            )
            poly_mid = _chamfer_poly(cz - 6.6, cz + 6.6, cx - 6.6, cx + 6.6, 2.1, 2.1)
            _safe_extrusion(
                m, ALLOY, 1, smed + 0.14, smed + 0.72, poly_mid, bevel=0.08, label="core_frame_mid"
            )
            # Recessed glowing fusion core skylight & protective cross ribs
            _safe_cyl(
                m,
                CORE,
                1,
                smed + 0.32,
                smed + 0.86,
                cz,
                cx,
                4.4,
                sides=16,
                bevel=0.05,
                label="hq_core_glow",
            )
            _safe_cyl(
                m,
                GLASS,
                1,
                smed + 0.60,
                smed + 0.98,
                cz,
                cx,
                3.6,
                sides=16,
                bevel=0.04,
                label="hq_core_glass",
            )
            _safe_box(
                m,
                STEEL,
                (cx - 5.4, smed + 0.72, cz - 0.45),
                (cx + 5.4, smed + 1.06, cz + 0.45),
                bevel=0.04,
                axis=1,
                label="core_rib_x",
            )
            _safe_box(
                m,
                STEEL,
                (cx - 0.45, smed + 0.78, cz - 5.4),
                (cx + 0.45, smed + 1.12, cz + 5.4),
                bevel=0.04,
                axis=1,
                label="core_rib_z",
            )
            # 4 diagonal anchor clamp lugs around skylight ring
            for sx in (-1, 1):
                for sz in (-1, 1):
                    lx = cx + sx * 6.4
                    lz = cz + sz * 6.4
                    _safe_box(
                        m,
                        STEEL,
                        (lx - 1.1, smed + 0.35, lz - 1.1),
                        (lx + 1.1, smed + 0.92, lz + 1.1),
                        bevel=0.06,
                        cut=0.28,
                        axis=1,
                        label="core_lug",
                    )

        # Twin Crown Pinnacles ('f' peaks)
        for sx in (-1, 1):
            px0 = cx - 15.0 if sx < 0 else cx + 3.0
            px1 = cx - 3.0 if sx < 0 else cx + 15.0
            pin = _find_top_band(
                g, px0, px1, cz - 14.0, cz + 14.0, y0 + 0.91 * dy, y1 + 1.0, step=1.4
            )
            if pin is not None:
                pcx = 0.5 * (pin[0] + pin[1])
                pcz = 0.5 * (pin[2] + pin[3])
                py = pin[5]
                _safe_box(
                    m,
                    ALLOY,
                    (pcx - 1.8, py - 0.30, pcz - 1.8),
                    (pcx + 1.8, py + 0.62, pcz + 1.8),
                    bevel=0.08,
                    cut=0.45,
                    axis=1,
                    label="spire_cap",
                )
                _safe_cyl(
                    m,
                    OPTIC,
                    1,
                    py + 0.44,
                    py + 0.96,
                    pcz,
                    pcx,
                    0.85,
                    sides=10,
                    bevel=0.05,
                    label="spire_optic",
                )
                _safe_cyl(
                    m,
                    ORANGE,
                    1,
                    py + 0.78,
                    py + 1.12,
                    pcz,
                    pcx,
                    0.32,
                    sides=8,
                    label="spire_beacon",
                )


_BUILDERS = {
    "TurretT1": _build_turret_t1,
    "TurretT2": _build_turret_t2,
    "ArtilleryTurretT2": _build_artillery_t2,
    "ArtilleryTurretT3": _build_artillery_t3,
    "NuclearSilo": _build_nuclear_silo,
    "Base": _build_base,
}


def build(m, kind, g):
    fn = _BUILDERS.get(kind)
    if fn is None or g is None or not g.cells:
        return
    if g.hi[0] - g.lo[0] < 2 or g.hi[1] - g.lo[1] < 2 or g.hi[2] - g.lo[2] < 2:
        return
    fn(m, g)
    return
