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


def _clamp(v, lo, hi):
    return lo if v < lo else (min(v, hi))


def _bbox(g):
    lx, ly, lz = g.lo
    hx, hy, hz = g.hi
    dx = hx - lx
    dy = hy - ly
    dz = hz - lz
    return lx, ly, lz, hx, hy, hz, dx, dy, dz


def _fx(g, t):
    return g.lo[0] + t * (g.hi[0] - g.lo[0])


def _fy(g, t):
    return g.lo[1] + t * (g.hi[1] - g.lo[1])


def _fz(g, t):
    return g.lo[2] + t * (g.hi[2] - g.lo[2])


def _cyclic_to_xyz(axis, s0, s1, a0, a1, b0, b1):
    if axis == 0:
        return s0, a0, b0, s1, a1, b1
    if axis == 1:
        return b0, s0, a0, b1, s1, a1
    return a0, b0, s0, a1, b1, s1


def _cyclic_point(axis, s, a, b):
    if axis == 0:
        return (s, a, b)
    if axis == 1:
        return (b, s, a)
    return (a, b, s)


def _safe_box(m, mat, x0, y0, z0, x1, y1, z1, bevel=0.0, cut=0.0, axis=1, label="panel"):
    if x0 > x1:
        x0, x1 = x1, x0
    if y0 > y1:
        y0, y1 = y1, y0
    if z0 > z1:
        z0, z1 = z1, z0
    dx, dy, dz = x1 - x0, y1 - y0, z1 - z0
    if dx < 0.05 or dy < 0.05 or dz < 0.05:
        return False
    if axis == 0:
        wmin = min(dy, dz)
    elif axis == 1:
        wmin = min(dx, dz)
    else:
        wmin = min(dx, dy)
    cut = min(max(0.0, float(cut)), wmin * 0.34)
    if cut < 0.02:
        cut = 0.0
    mind = min(dx, dy, dz)
    bmax = mind * (0.16 if cut > 0.0 else 0.22)
    bevel = min(max(0.0, float(bevel)), bmax)
    if bevel < 0.015:
        bevel = 0.0
    m.box(mat, (x0, y0, z0), (x1, y1, z1), bevel=bevel, cut=cut, axis=axis, label=label)
    return True


def _safe_extrusion(m, mat, axis, lo, hi, pts, bevel=0.0, label="panel"):
    if lo > hi:
        lo, hi = hi, lo
    span_s = hi - lo
    if span_s < 0.05 or not pts or len(pts) < 3:
        return False
    cleaned = []
    for p in pts:
        pa, pb = float(p[0]), float(p[1])
        if not cleaned or math.hypot(pa - cleaned[-1][0], pb - cleaned[-1][1]) > 1e-3:
            cleaned.append((pa, pb))
    if (
        len(cleaned) >= 2
        and math.hypot(cleaned[0][0] - cleaned[-1][0], cleaned[0][1] - cleaned[-1][1]) <= 1e-3
    ):
        cleaned.pop()
    n = len(cleaned)
    if n < 3:
        return False
    sign_dir = 0
    min_edge = 1e9
    for i in range(n):
        p0 = cleaned[i]
        p1 = cleaned[(i + 1) % n]
        p2 = cleaned[(i + 2) % n]
        e1a, e1b = p1[0] - p0[0], p1[1] - p0[1]
        e2a, e2b = p2[0] - p1[0], p2[1] - p1[1]
        elen = math.hypot(e1a, e1b)
        if elen < 0.04:
            return False
        min_edge = min(min_edge, elen)
        cross = e1a * e2b - e1b * e2a
        if abs(cross) <= 1e-4:
            return False
        cs = 1 if cross > 0 else -1
        if sign_dir == 0:
            sign_dir = cs
        elif cs != sign_dir:
            return False
    if sign_dir < 0:
        cleaned.reverse()
    as_vals = [p[0] for p in cleaned]
    bs_vals = [p[1] for p in cleaned]
    span_ab = min(max(as_vals) - min(as_vals), max(bs_vals) - min(bs_vals))
    if span_ab < 0.08:
        return False
    bevel = min(max(0.0, float(bevel)), span_s * 0.22, span_ab * 0.16, min_edge * 0.22)
    if bevel < 0.015:
        bevel = 0.0
    m.extrusion(mat, axis, lo, hi, cleaned, bevel=bevel, label=label)
    return True


def _safe_cyl(m, mat, axis, lo, hi, a, b, r, sides=12, bevel=0.0, label="rotor"):
    if lo > hi:
        lo, hi = hi, lo
    span = hi - lo
    r = float(r)
    if span < 0.05 or r < 0.05:
        return False
    bevel = min(max(0.0, float(bevel)), span * 0.22, r * 0.22)
    if bevel < 0.015:
        bevel = 0.0
    m.cylinder(mat, axis, lo, hi, float(a), float(b), r, sides=sides, bevel=bevel, label=label)
    return True


def _safe_tube(m, mat, p, q, r, sides=8):
    r = float(r)
    if r < 0.03:
        return False
    d = math.sqrt((q[0] - p[0]) ** 2 + (q[1] - p[1]) ** 2 + (q[2] - p[2]) ** 2)
    if d < 0.08:
        return False
    m.tube(
        mat,
        (float(p[0]), float(p[1]), float(p[2])),
        (float(q[0]), float(q[1]), float(q[2])),
        r,
        sides=sides,
    )
    return True


def _sample_edge_patch(g, axis, sign, a0, a1, b0, b1, na=3, nb=3):
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    vals = []
    total = na * nb
    da = a1 - a0
    db = b1 - b0
    for i in range(na):
        a = a0 + da * ((i + 0.5) / na)
        for j in range(nb):
            b = b0 + db * ((j + 0.5) / nb)
            v = g.edge(axis, sign, a, b)
            if v is not None:
                vals.append(float(v))
    if not vals:
        return None
    vals.sort()
    mid = vals[len(vals) // 2]
    return vals[0], vals[-1], mid, len(vals) / float(total)


def _sample_poly_edge(g, axis, sign, pts):
    n = len(pts)
    if n < 3:
        return None
    ca = sum(p[0] for p in pts) / n
    cb = sum(p[1] for p in pts) / n
    probes = [(ca, cb)]
    for pa, pb in pts:
        probes.append((ca + 0.72 * (pa - ca), cb + 0.72 * (pb - cb)))
    vals = []
    for a, b in probes:
        v = g.edge(axis, sign, a, b)
        if v is not None:
            vals.append(float(v))
    if not vals:
        return None
    vals.sort()
    return vals[0], vals[-1], vals[len(vals) // 2], len(vals) / float(len(probes))


def _anchor_box(
    m,
    g,
    mat,
    axis,
    sign,
    a0,
    a1,
    b0,
    b1,
    out=0.55,
    embed=0.45,
    bevel=0.10,
    cut=0.0,
    cut_axis=None,
    min_cov=0.55,
    max_step=3.2,
    na=3,
    nb=3,
    label="panel",
):
    res = _sample_edge_patch(g, axis, sign, a0, a1, b0, b1, na=na, nb=nb)
    if res is None:
        return None
    smin, smax, smed, cov = res
    if cov < min_cov or (smax - smin) > max_step:
        return None
    out = _clamp(out, 0.14, 1.05)
    embed = _clamp(embed, 0.18, 0.70)
    if sign > 0:
        slo = smin - embed
        shi = smax + out
    else:
        slo = smin - out
        shi = smax + embed
    x0, y0, z0, x1, y1, z1 = _cyclic_to_xyz(axis, slo, shi, a0, a1, b0, b1)
    ok = _safe_box(
        m,
        mat,
        x0,
        y0,
        z0,
        x1,
        y1,
        z1,
        bevel=bevel,
        cut=cut,
        axis=axis if cut_axis is None else cut_axis,
        label=label,
    )
    if not ok:
        return None
    return slo, shi, smed


def _anchor_poly(
    m,
    g,
    mat,
    axis,
    sign,
    pts,
    out=0.55,
    embed=0.45,
    bevel=0.10,
    min_cov=0.55,
    max_step=3.2,
    label="panel",
):
    res = _sample_poly_edge(g, axis, sign, pts)
    if res is None:
        return None
    smin, smax, smed, cov = res
    if cov < min_cov or (smax - smin) > max_step:
        return None
    out = _clamp(out, 0.14, 1.05)
    embed = _clamp(embed, 0.18, 0.70)
    if sign > 0:
        slo = smin - embed
        shi = smax + out
    else:
        slo = smin - out
        shi = smax + embed
    ok = _safe_extrusion(m, mat, axis, slo, shi, pts, bevel=bevel, label=label)
    if not ok:
        return None
    return slo, shi, smed


def _anchor_cyl(
    m,
    g,
    mat,
    axis,
    sign,
    ca,
    cb,
    r,
    out=0.55,
    embed=0.45,
    sides=12,
    bevel=0.08,
    min_cov=0.55,
    max_step=2.8,
    label="rotor",
):
    res = _sample_edge_patch(
        g, axis, sign, ca - r * 0.75, ca + r * 0.75, cb - r * 0.75, cb + r * 0.75, na=3, nb=3
    )
    if res is None:
        return None
    smin, smax, smed, cov = res
    if cov < min_cov or (smax - smin) > max_step:
        return None
    out = _clamp(out, 0.14, 1.05)
    embed = _clamp(embed, 0.18, 0.75)
    if sign > 0:
        slo = smin - embed
        shi = smax + out
    else:
        slo = smin - out
        shi = smax + embed
    ok = _safe_cyl(m, mat, axis, slo, shi, ca, cb, r, sides=sides, bevel=bevel, label=label)
    if not ok:
        return None
    return slo, shi, smed


def _anchor_tube_on_face(m, g, mat, axis, sign, a0, b0, a1, b1, r, lift=0.35, sides=8):
    v0 = g.edge(axis, sign, a0, b0)
    v1 = g.edge(axis, sign, a1, b1)
    if v0 is None or v1 is None:
        return False
    vm = g.edge(axis, sign, 0.5 * (a0 + a1), 0.5 * (b0 + b1))
    s_ref = (
        max(v0, v1, vm)
        if (sign > 0 and vm is not None)
        else (
            min(v0, v1, vm)
            if (sign < 0 and vm is not None)
            else (max(v0, v1) if sign > 0 else min(v0, v1))
        )
    )
    lift = _clamp(lift, 0.10, 0.85)
    s = s_ref + sign * lift
    p0 = _cyclic_point(axis, s, a0, b0)
    p1 = _cyclic_point(axis, s, a1, b1)
    # Anchor end-caps slightly into the hull so the tube never floats
    p0_in = _cyclic_point(axis, v0 - sign * 0.35, a0, b0)
    p1_in = _cyclic_point(axis, v1 - sign * 0.35, a1, b1)
    _safe_tube(m, mat, p0_in, p0, r * 1.15, sides=sides)
    _safe_tube(m, mat, p1_in, p1, r * 1.15, sides=sides)
    return _safe_tube(m, mat, p0, p1, r, sides=sides)


def _poly_chamfer_rect(a0, a1, b0, b1, ca, cb):
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    ca = min(ca, (a1 - a0) * 0.36)
    cb = min(cb, (b1 - b0) * 0.36)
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


def _poly_taper_b(a0, a1, b0, b1, inset_b0=0.0, inset_b1=0.0):
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    da = a1 - a0
    inset_b0 = min(max(0.0, inset_b0), da * 0.40)
    inset_b1 = min(max(0.0, inset_b1), da * 0.40)
    return [
        (a0 + inset_b0, b0),
        (a1 - inset_b0, b0),
        (a1 - inset_b1, b1),
        (a0 + inset_b1, b1),
    ]


def _poly_shield_b(a0, a1, b0, b1, b_mid, inset_nose):
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    inset_nose = min(max(0.05, inset_nose), (a1 - a0) * 0.40)
    b_mid = _clamp(b_mid, b0 + (b1 - b0) * 0.15, b1 - (b1 - b0) * 0.15)
    return [
        (a0, b0),
        (a1, b0),
        (a1, b_mid),
        (a1 - inset_nose, b1),
        (a0 + inset_nose, b1),
        (a0, b_mid),
    ]


def _louver_vent(
    m,
    g,
    axis,
    sign,
    a0,
    a1,
    b0,
    b1,
    slats=3,
    along="b",
    out=0.45,
    embed=0.42,
    frame_mat=GRAPHITE,
    slat_mat=STEEL,
    min_cov=0.60,
):
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    da, db = a1 - a0, b1 - b0
    if da < 0.8 or db < 0.8:
        return None
    base = _anchor_box(
        m,
        g,
        frame_mat,
        axis,
        sign,
        a0,
        a1,
        b0,
        b1,
        out=out,
        embed=embed,
        bevel=0.08,
        min_cov=min_cov,
        label="vent",
    )
    if base is None:
        return None
    slo, shi, smed = base
    slat_proud = 0.16
    if sign > 0:
        ss0 = shi - 0.18
        ss1 = min(shi + slat_proud, smed + 1.05)
    else:
        ss0 = max(slo - slat_proud, smed - 1.05)
        ss1 = slo + 0.18
    if ss1 - ss0 < 0.08:
        return base
    pad_a = min(0.24, da * 0.14)
    pad_b = min(0.24, db * 0.14)
    if along == "b":
        usable = db - 2.0 * pad_b
        step = usable / max(1, slats)
        thick = min(step * 0.46, 0.36)
        for i in range(slats):
            bc = b0 + pad_b + step * (i + 0.5)
            x0, y0, z0, x1, y1, z1 = _cyclic_to_xyz(
                axis, ss0, ss1, a0 + pad_a, a1 - pad_a, bc - thick * 0.5, bc + thick * 0.5
            )
            _safe_box(m, slat_mat, x0, y0, z0, x1, y1, z1, bevel=0.04, label="slat")
    else:
        usable = da - 2.0 * pad_a
        step = usable / max(1, slats)
        thick = min(step * 0.46, 0.36)
        for i in range(slats):
            ac = a0 + pad_a + step * (i + 0.5)
            x0, y0, z0, x1, y1, z1 = _cyclic_to_xyz(
                axis, ss0, ss1, ac - thick * 0.5, ac + thick * 0.5, b0 + pad_b, b1 - pad_b
            )
            _safe_box(m, slat_mat, x0, y0, z0, x1, y1, z1, bevel=0.04, label="slat")
    return base


def _visor_pod(
    m,
    g,
    axis,
    sign,
    a0,
    a1,
    b0,
    b1,
    out=0.55,
    embed=0.45,
    hood_mat=GRAPHITE,
    lens_mat=OPTIC,
    brow_mat=PLATE,
    brow_side="a_hi",
    lenses=1,
    min_cov=0.55,
):
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    da, db = a1 - a0, b1 - b0
    if da < 0.6 or db < 0.6:
        return None
    base = _anchor_box(
        m,
        g,
        hood_mat,
        axis,
        sign,
        a0,
        a1,
        b0,
        b1,
        out=out,
        embed=embed,
        bevel=0.08,
        min_cov=min_cov,
        label="optic_housing",
    )
    if base is None:
        return None
    slo, shi, smed = base
    # Recessed / proud optic lens staggered from housing face
    if sign > 0:
        ls0 = shi - 0.16
        ls1 = min(shi + 0.14, smed + 0.95)
        bs0 = shi - 0.24
        bs1 = min(shi + 0.28, smed + 1.05)
    else:
        ls0 = max(slo - 0.14, smed - 0.95)
        ls1 = slo + 0.16
        bs0 = max(slo - 0.28, smed - 1.05)
        bs1 = slo + 0.24
    pad_a = min(0.24, da * 0.20)
    pad_b = min(0.26, db * 0.16)
    if lenses == 1:
        x0, y0, z0, x1, y1, z1 = _cyclic_to_xyz(
            axis, ls0, ls1, a0 + pad_a, a1 - pad_a, b0 + pad_b, b1 - pad_b
        )
        _safe_box(m, lens_mat, x0, y0, z0, x1, y1, z1, bevel=0.04, label="optic")
    else:
        usable = db - 2.0 * pad_b
        step = usable / lenses
        w = step * 0.66
        for i in range(lenses):
            bc = b0 + pad_b + step * (i + 0.5)
            x0, y0, z0, x1, y1, z1 = _cyclic_to_xyz(
                axis, ls0, ls1, a0 + pad_a, a1 - pad_a, bc - w * 0.5, bc + w * 0.5
            )
            _safe_box(m, lens_mat, x0, y0, z0, x1, y1, z1, bevel=0.04, label="optic")
    # Armored brow overhanging one edge (distinct depth from both housing and lens)
    if brow_mat is not None:
        brow_t = min(0.45, da * 0.26)
        if brow_side == "a_hi":
            ba0, ba1 = a1 - brow_t, a1 + 0.18
            bb0, bb1 = b0 - 0.12, b1 + 0.12
        else:
            ba0, ba1 = a0 - 0.18, a0 + brow_t
            bb0, bb1 = b0 - 0.12, b1 + 0.12
        x0, y0, z0, x1, y1, z1 = _cyclic_to_xyz(axis, bs0, bs1, ba0, ba1, bb0, bb1)
        _safe_box(m, brow_mat, x0, y0, z0, x1, y1, z1, bevel=0.06, label="brow")
    return base


def _find_occupied_region(g, axis, sign, a0, a1, b0, b1, step=1.5):
    if a0 > a1:
        a0, a1 = a1, a0
    if b0 > b1:
        b0, b1 = b1, b0
    na = max(3, int((a1 - a0) / step) + 1)
    nb = max(3, int((b1 - b0) / step) + 1)
    amin, amax = 1e9, -1e9
    bmin, bmax = 1e9, -1e9
    vals = []
    for i in range(na):
        a = a0 + (a1 - a0) * ((i + 0.5) / na)
        for j in range(nb):
            b = b0 + (b1 - b0) * ((j + 0.5) / nb)
            v = g.edge(axis, sign, a, b)
            if v is not None:
                amin = min(amin, a)
                amax = max(amax, a)
                bmin = min(bmin, b)
                bmax = max(bmax, b)
                vals.append(float(v))
    if not vals:
        return None
    vals.sort()
    return amin, amax, bmin, bmax, vals[0], vals[-1], vals[len(vals) // 2]


def _find_top_peak_zone(g, x0, x1, z0, z1, band=3.5, step=1.5):
    nx = max(4, int((x1 - x0) / step) + 1)
    nz = max(4, int((z1 - z0) / step) + 1)
    pts = []
    ymax = -1e9
    for i in range(nx):
        x = x0 + (x1 - x0) * ((i + 0.5) / nx)
        for j in range(nz):
            z = z0 + (z1 - z0) * ((j + 0.5) / nz)
            y = g.top(x, z)
            if y is not None:
                yf = float(y)
                pts.append((x, z, yf))
                ymax = max(ymax, yf)
    if not pts:
        return None
    hi_pts = [p for p in pts if p[2] >= ymax - band]
    xs = [p[0] for p in hi_pts]
    zs = [p[1] for p in hi_pts]
    return min(xs), max(xs), min(zs), max(zs), ymax


# ============================================================================
# UNIT 1: STRIDER (Agile Medium Assault Walker, mm=100)
# ============================================================================


def _strider_hull(m, g):
    lx, ly, lz, hx, hy, hz, _dx, dy, dz = _bbox(g)
    _cx, _cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # 3 stepped overlapping dorsal carapace plates stepping forward (+X)
    tiers = [
        (0.20, 0.44, 0.24, 0.76, 0.42, 0.55, PLATE),
        (0.42, 0.68, 0.22, 0.78, 0.55, 0.68, PLATE),
        (0.65, 0.90, 0.26, 0.74, 0.48, 0.56, PLATE),
    ]
    for tx0, tx1, tz0, tz1, inset_frac, out, mat in tiers:
        x0, x1 = _fx(g, tx0), _fx(g, tx1)
        z0, z1 = _fz(g, tz0), _fz(g, tz1)
        pts = _poly_taper_b(
            z0, z1, x0, x1, inset_b0=(z1 - z0) * 0.08, inset_b1=(z1 - z0) * inset_frac * 0.45
        )
        _anchor_poly(m, g, mat, 1, +1, pts, out=out, embed=0.45, bevel=0.14, label="carapace")

    # Central dorsal alloy spine rib sitting cleanly over mid-carapace
    _anchor_box(
        m,
        g,
        ALLOY,
        1,
        +1,
        cz - dz * 0.055,
        cz + dz * 0.055,
        _fx(g, 0.30),
        _fx(g, 0.80),
        out=0.84,
        embed=0.35,
        bevel=0.08,
        label="spine",
    )

    # Flanking angular cheek fenders on dorsal +/-Z
    for side in (-1, 1):
        za = cz + side * dz * 0.24
        zb = cz + side * dz * 0.43
        z0, z1 = min(za, zb), max(za, zb)
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(z0, z1, _fx(g, 0.24), _fx(g, 0.52), 0.7, 0.8),
            out=0.50,
            embed=0.45,
            bevel=0.12,
            label="fender",
        )
        _anchor_poly(
            m,
            g,
            SLATE,
            1,
            +1,
            _poly_chamfer_rect(z0, z1, _fx(g, 0.55), _fx(g, 0.80), 0.6, 0.7),
            out=0.46,
            embed=0.45,
            bevel=0.10,
            label="fender",
        )

    # Rear engine deck twin cooling louver vents & core exhaust glow
    for side in (-1, 1):
        za = cz + side * dz * 0.10
        zb = cz + side * dz * 0.34
        _louver_vent(
            m,
            g,
            1,
            +1,
            min(za, zb),
            max(za, zb),
            _fx(g, 0.04),
            _fx(g, 0.20),
            slats=3,
            along="b",
            out=0.44,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
        )
    _anchor_box(
        m,
        g,
        CORE,
        1,
        +1,
        cz - dz * 0.06,
        cz + dz * 0.06,
        _fx(g, 0.06),
        _fx(g, 0.18),
        out=0.38,
        embed=0.40,
        bevel=0.05,
        label="reactor_glow",
    )

    # Forward armored prow (+X) with chin sensor pod & ram teeth
    _anchor_poly(
        m,
        g,
        PLATE,
        0,
        +1,
        _poly_chamfer_rect(_fy(g, 0.44), _fy(g, 0.88), _fz(g, 0.26), _fz(g, 0.74), 0.8, 1.4),
        out=0.65,
        embed=0.50,
        bevel=0.14,
        label="prow",
    )
    _visor_pod(
        m,
        g,
        0,
        +1,
        _fy(g, 0.20),
        _fy(g, 0.42),
        _fz(g, 0.34),
        _fz(g, 0.66),
        out=0.62,
        hood_mat=GRAPHITE,
        lens_mat=OPTIC,
        brow_mat=ALLOY,
        lenses=2,
    )
    for side in (-1, 1):
        za = cz + side * dz * 0.22
        zb = cz + side * dz * 0.36
        _anchor_box(
            m,
            g,
            STEEL,
            0,
            +1,
            _fy(g, 0.16),
            _fy(g, 0.44),
            min(za, zb),
            max(za, zb),
            out=0.72,
            embed=0.45,
            bevel=0.10,
            cut=0.5,
            label="ram_tooth",
        )

    # Rear tail (-X) twin thruster shrouds & protective roll-bar
    for side in (-1, 1):
        zc = cz + side * dz * 0.20
        res = (
            _anchor_cyl(
                m,
                g,
                0,
                -1,
                _fy(g, 0.48),
                zc,
                r=min(2.2, dy * 0.16),
                out=0.62,
                embed=0.50,
                sides=10,
                mat_override=None,
            )
            if False
            else _anchor_cyl(
                m,
                g,
                GRAPHITE,
                0,
                -1,
                _fy(g, 0.48),
                zc,
                min(2.1, dy * 0.15),
                out=0.60,
                embed=0.50,
                sides=10,
                bevel=0.08,
                label="exhaust",
            )
        )
        if res is not None:
            slo, _shi, _ = res
            _safe_cyl(
                m,
                CORE,
                0,
                slo - 0.10,
                slo + 0.35,
                _fy(g, 0.48),
                zc,
                min(1.25, dy * 0.09),
                sides=10,
                label="exhaust_core",
            )
    _anchor_tube_on_face(
        m,
        g,
        STEEL,
        0,
        -1,
        _fy(g, 0.22),
        _fz(g, 0.28),
        _fy(g, 0.22),
        _fz(g, 0.72),
        r=0.38,
        lift=0.52,
    )

    # Lateral flanks (+/-Z): hip brow guards, side conduits, orange tactical trim
    for side in (-1, 1):
        for tx0, tx1 in ((0.18, 0.40), (0.58, 0.80)):
            _anchor_box(
                m,
                g,
                PLATE,
                2,
                side,
                _fx(g, tx0),
                _fx(g, tx1),
                _fy(g, 0.42),
                _fy(g, 0.84),
                out=0.58,
                embed=0.45,
                bevel=0.12,
                cut=0.8,
                label="hip_guard",
            )
        _anchor_box(
            m,
            g,
            SLATE,
            2,
            side,
            _fx(g, 0.43),
            _fx(g, 0.55),
            _fy(g, 0.36),
            _fy(g, 0.76),
            out=0.45,
            embed=0.42,
            bevel=0.08,
            label="side_panel",
        )
        _anchor_box(
            m,
            g,
            ORANGE,
            2,
            side,
            _fx(g, 0.45),
            _fx(g, 0.53),
            _fy(g, 0.64),
            _fy(g, 0.72),
            out=0.60,
            embed=0.30,
            bevel=0.04,
            label="marker",
        )
        _anchor_tube_on_face(
            m,
            g,
            ALLOY,
            2,
            side,
            _fx(g, 0.26),
            _fy(g, 0.26),
            _fx(g, 0.72),
            _fy(g, 0.26),
            r=0.34,
            lift=0.42,
        )

    # Ventral belly skid keel
    _anchor_box(
        m,
        g,
        GRAPHITE,
        1,
        -1,
        cz - dz * 0.20,
        cz + dz * 0.20,
        _fx(g, 0.22),
        _fx(g, 0.76),
        out=0.48,
        embed=0.45,
        bevel=0.10,
        cut=0.8,
        label="keel",
    )


def _strider_turret(m, g):
    lx, ly, lz, hx, hy, hz, dx, dy, dz = _bbox(g)
    _cx, _cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # Base traverse bearing ring under main turret mass
    _anchor_cyl(
        m,
        g,
        STEEL,
        1,
        -1,
        cz,
        _fx(g, 0.38),
        min(dz * 0.34, dx * 0.26),
        out=0.42,
        embed=0.50,
        sides=14,
        bevel=0.08,
        label="turret_ring",
    )

    # Main sloped turret crown roof (X 12..30 region)
    _anchor_poly(
        m,
        g,
        PLATE,
        1,
        +1,
        _poly_shield_b(
            _fz(g, 0.20), _fz(g, 0.80), _fx(g, 0.10), _fx(g, 0.64), _fx(g, 0.40), dz * 0.14
        ),
        out=0.62,
        embed=0.48,
        bevel=0.14,
        label="turret_crown",
    )
    # Commander hatch & rotary periscope pod on crown
    _anchor_cyl(
        m,
        g,
        SLATE,
        1,
        +1,
        cz - dz * 0.14,
        _fx(g, 0.32),
        min(2.4, dz * 0.12),
        out=0.78,
        embed=0.40,
        sides=10,
        bevel=0.08,
        label="hatch",
    )
    res_scope = _anchor_cyl(
        m,
        g,
        GRAPHITE,
        1,
        +1,
        cz + dz * 0.16,
        _fx(g, 0.38),
        min(1.8, dz * 0.09),
        out=0.88,
        embed=0.40,
        sides=8,
        bevel=0.06,
        label="periscope",
    )
    if res_scope is not None:
        _, shi, _ = res_scope
        _safe_box(
            m,
            OPTIC,
            _fx(g, 0.38) + 0.9,
            shi - 0.55,
            cz + dz * 0.16 - 0.8,
            _fx(g, 0.38) + 1.85,
            shi - 0.15,
            cz + dz * 0.16 + 0.8,
            bevel=0.04,
            label="optic",
        )

    # Twin short swept blade comms fins on rear roof (strictly <= 1.0 cell proud)
    for side in (-1, 1):
        zc = cz + side * dz * 0.24
        _anchor_box(
            m,
            g,
            ALLOY,
            1,
            +1,
            zc - 0.35,
            zc + 0.35,
            _fx(g, 0.12),
            _fx(g, 0.24),
            out=0.95,
            embed=0.40,
            bevel=0.05,
            label="comms_fin",
        )

    # Forward targeting visor over crown step
    _visor_pod(
        m,
        g,
        0,
        +1,
        _fy(g, 0.52),
        _fy(g, 0.86),
        cz - dz * 0.16,
        cz + dz * 0.16,
        out=0.65,
        hood_mat=GRAPHITE,
        lens_mat=OPTIC,
        brow_mat=PLATE,
        lenses=1,
        min_cov=0.45,
    )

    # Sloped cheek armor plates & side capacitor rails (+/-Z)
    for side in (-1, 1):
        _anchor_poly(
            m,
            g,
            PLATE,
            2,
            side,
            _poly_chamfer_rect(_fx(g, 0.12), _fx(g, 0.56), _fy(g, 0.18), _fy(g, 0.82), 1.4, 1.0),
            out=0.62,
            embed=0.48,
            bevel=0.12,
            label="turret_cheek",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            2,
            side,
            _fx(g, 0.08),
            _fx(g, 0.28),
            _fy(g, 0.28),
            _fy(g, 0.68),
            out=0.80,
            embed=0.35,
            bevel=0.08,
            label="cheek_pod",
        )
        _anchor_tube_on_face(
            m,
            g,
            COPPER,
            2,
            side,
            _fx(g, 0.22),
            _fy(g, 0.48),
            _fx(g, 0.52),
            _fy(g, 0.48),
            r=0.30,
            lift=0.72,
        )

    # Rear bustle (-X) cooling louver & counterweight bumper
    _louver_vent(
        m,
        g,
        0,
        -1,
        _fy(g, 0.22),
        _fy(g, 0.78),
        _fz(g, 0.26),
        _fz(g, 0.74),
        slats=3,
        along="a",
        out=0.52,
        frame_mat=GRAPHITE,
        slat_mat=STEEL,
    )

    # Forward-extending dual/central emitter housings (X 62%..100%)
    ex0, ex1 = _fx(g, 0.62), _fx(g, 0.96)
    e_reg = _find_occupied_region(g, 1, +1, _fz(g, 0.15), _fz(g, 0.85), ex0, ex1, step=1.2)
    if e_reg is not None:
        ez0, ez1, rx0, rx1, _, _, _ = e_reg
        ezc = 0.5 * (ez0 + ez1)
        ezw = max(2.0, ez1 - ez0)
        # Upper twin shroud rails leaving central glowing flux groove
        for side in (-1, 1):
            za = ezc + side * ezw * 0.14
            zb = ezc + side * ezw * 0.46
            _anchor_box(
                m,
                g,
                ALLOY,
                1,
                +1,
                min(za, zb),
                max(za, zb),
                rx0,
                rx1,
                out=0.55,
                embed=0.45,
                bevel=0.10,
                label="emitter_shroud",
            )
        _anchor_box(
            m,
            g,
            ENERGY,
            1,
            +1,
            ezc - ezw * 0.10,
            ezc + ezw * 0.10,
            rx0 + 0.5,
            rx1 - 0.5,
            out=0.42,
            embed=0.40,
            bevel=0.04,
            label="flux_rail",
        )
        # Stepped accelerator collar bands straddling the emitter
        for frac in (0.28, 0.68):
            bx = rx0 + frac * (rx1 - rx0)
            _anchor_box(
                m,
                g,
                STEEL,
                1,
                +1,
                ez0,
                ez1,
                bx - 0.8,
                bx + 0.8,
                out=0.76,
                embed=0.40,
                bevel=0.08,
                label="accel_collar",
            )
        # Side emitter shrouds & muzzle barrels on +X front
        for side in (-1, 1):
            _anchor_box(
                m,
                g,
                GRAPHITE,
                2,
                side,
                rx0,
                rx1,
                _fy(g, 0.28),
                _fy(g, 0.66),
                out=0.48,
                embed=0.42,
                bevel=0.08,
                min_cov=0.45,
                label="barrel_side",
            )
            zc = ezc + side * ezw * 0.26
            r_m = min(1.55, ezw * 0.18, dy * 0.20)
            muzzle = _anchor_cyl(
                m,
                g,
                STEEL,
                0,
                +1,
                _fy(g, 0.48),
                zc,
                r_m,
                out=0.68,
                embed=0.50,
                sides=10,
                bevel=0.06,
                min_cov=0.40,
                label="muzzle",
            )
            if muzzle is not None:
                _, mhi, _ = muzzle
                _safe_cyl(
                    m,
                    COPPER,
                    0,
                    mhi - 0.55,
                    mhi - 0.18,
                    _fy(g, 0.48),
                    zc,
                    r_m * 1.12,
                    sides=10,
                    label="coil_ring",
                )
                _safe_cyl(
                    m,
                    ENERGY,
                    0,
                    mhi - 0.22,
                    mhi + 0.12,
                    _fy(g, 0.48),
                    zc,
                    r_m * 0.55,
                    sides=8,
                    label="emitter_tip",
                )


def _strider_segment(m, g):
    lx, ly, lz, hx, hy, hz, dx, dy, dz = _bbox(g)
    cx, cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # Thin armor plates (16x2x7, 11x2x7, 7x2x7)
    if dy <= 3.5 and dx >= 5 and dz >= 5:
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(lz + 0.5, hz - 0.5, lx + 0.5, hx - 0.5, 0.9, 1.0),
            out=0.42,
            embed=0.35,
            bevel=0.08,
            label="armor_plate",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            1,
            +1,
            cz - dz * 0.14,
            cz + dz * 0.14,
            lx + 1.0,
            hx - 1.0,
            out=0.58,
            embed=0.30,
            bevel=0.06,
            label="plate_rib",
        )
        _anchor_box(
            m,
            g,
            STEEL,
            1,
            -1,
            lz + 0.8,
            hz - 0.8,
            lx + 0.8,
            hx - 0.8,
            out=0.30,
            embed=0.32,
            bevel=0.06,
            label="plate_back",
        )
        return

    # Articulated foot pad (12x5x10)
    if dy <= 6.5 and dz >= 8.0 and dx >= 9.0:
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(lz + 0.9, hz - 0.9, lx + 1.0, hx - 1.2, 1.0, 1.2),
            out=0.52,
            embed=0.42,
            bevel=0.10,
            label="foot_guard",
        )
        for side in (-1, 1):
            za = cz + side * dz * 0.08
            zb = cz + side * dz * 0.42
            _anchor_box(
                m,
                g,
                ALLOY,
                0,
                +1,
                ly + 0.4,
                hy - 0.6,
                min(za, zb),
                max(za, zb),
                out=0.65,
                embed=0.45,
                bevel=0.08,
                cut=0.5,
                label="toe_claw",
            )
        _anchor_box(
            m,
            g,
            GRAPHITE,
            0,
            -1,
            ly + 0.5,
            hy - 0.7,
            cz - dz * 0.28,
            cz + dz * 0.28,
            out=0.55,
            embed=0.42,
            bevel=0.08,
            label="heel_spur",
        )
        _anchor_box(
            m,
            g,
            RUBBER,
            1,
            -1,
            lz + 1.0,
            hz - 1.0,
            lx + 1.0,
            hx - 1.0,
            out=0.36,
            embed=0.35,
            bevel=0.06,
            label="tread",
        )
        return

    # Thigh femur (13x8x8)
    if dx >= 11.5 and dy >= 7.0 and dz >= 7.0:
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(lz + 0.6, hz - 0.6, lx + 0.8, hx - 0.8, 0.9, 1.2),
            out=0.58,
            embed=0.45,
            bevel=0.12,
            label="thigh_armor",
        )
        for side in (-1, 1):
            _anchor_box(
                m,
                g,
                SLATE,
                2,
                side,
                lx + 1.4,
                hx - 1.4,
                ly + 1.4,
                hy - 1.4,
                out=0.46,
                embed=0.42,
                bevel=0.08,
                cut=0.6,
                label="thigh_rib",
            )
        _anchor_tube_on_face(m, g, STEEL, 1, -1, cz, lx + 1.5, cz, hx - 1.5, r=0.62, lift=0.35)
        _anchor_box(
            m,
            g,
            ALLOY,
            0,
            -1,
            ly + 1.2,
            hy - 1.2,
            lz + 1.2,
            hz - 1.2,
            out=0.45,
            embed=0.40,
            bevel=0.08,
            label="hip_clevis",
        )
        return

    # Shin tibia (11x6x6)
    if dx >= 9.0 and dx > max(dy, dz) * 1.35:
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            lz + 0.5,
            hz - 0.5,
            lx + 0.8,
            hx - 0.8,
            out=0.52,
            embed=0.40,
            bevel=0.10,
            cut=0.7,
            label="shin_guard",
        )
        for side in (-1, 1):
            _anchor_tube_on_face(
                m, g, ALLOY, 2, side, lx + 1.2, cy, hx - 1.2, cy, r=0.42, lift=0.36
            )
        _anchor_box(
            m,
            g,
            GRAPHITE,
            1,
            -1,
            lz + 0.8,
            hz - 0.8,
            lx + 1.2,
            hx - 1.2,
            out=0.36,
            embed=0.35,
            bevel=0.06,
            label="shin_spine",
        )
        return

    # Large rotary joint (9x9x9)
    if max(dx, dy, dz) >= 8.0:
        r = min(dx, dy) * 0.34
        _safe_cyl(
            m, STEEL, 2, lz - 0.55, hz + 0.55, cx, cy, r, sides=12, bevel=0.08, label="joint_axle"
        )
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            lz + 1.0,
            hz - 1.0,
            lx + 1.0,
            hx - 1.0,
            out=0.55,
            embed=0.45,
            bevel=0.10,
            cut=0.8,
            label="joint_cap",
        )
        _anchor_box(
            m,
            g,
            GRAPHITE,
            0,
            +1,
            ly + 1.2,
            hy - 1.2,
            lz + 1.2,
            hz - 1.2,
            out=0.48,
            embed=0.42,
            bevel=0.08,
            label="knee_shield",
        )
        return

    # Small joint (7x7x7) or compact fallback
    r = max(0.8, min(dx, dy) * 0.32)
    _safe_cyl(m, STEEL, 2, lz - 0.42, hz + 0.42, cx, cy, r, sides=10, bevel=0.06, label="pivot_pin")
    _anchor_box(
        m,
        g,
        SLATE,
        1,
        +1,
        lz + 0.8,
        hz - 0.8,
        lx + 0.8,
        hx - 0.8,
        out=0.40,
        embed=0.38,
        bevel=0.08,
        label="pivot_cap",
    )


def _build_strider(m, g):
    if g.segment is None:
        _strider_hull(m, g)
    elif g.segment == 255:
        _strider_turret(m, g)
    else:
        _strider_segment(m, g)


# ============================================================================
# UNIT 2: SPIDER (Heavy 8-Legged Siege Arachnid Walker, mm=200)
# ============================================================================


def _spider_hull(m, g):
    lx, ly, lz, hx, hy, hz, _dx, _dy, dz = _bbox(g)
    _cx, _cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # Terraced arachnid carapace plates flanking a central dorsal energy spine
    for side in (-1, 1):
        za = cz + side * dz * 0.09
        zb = cz + side * dz * 0.40
        z0, z1 = min(za, zb), max(za, zb)
        for tx0, tx1, out in (
            (0.08, 0.30, 0.55),
            (0.31, 0.55, 0.66),
            (0.56, 0.78, 0.60),
            (0.79, 0.94, 0.52),
        ):
            x0, x1 = _fx(g, tx0), _fx(g, tx1)
            _anchor_poly(
                m,
                g,
                PLATE,
                1,
                +1,
                _poly_chamfer_rect(z0, z1, x0, x1, 1.4, 1.6),
                out=out,
                embed=0.50,
                bevel=0.14,
                label="carapace_slab",
            )

    # Central longitudinal spine trench with glowing energy conduit & bridge ribs
    _anchor_box(
        m,
        g,
        GRAPHITE,
        1,
        +1,
        cz - dz * 0.06,
        cz + dz * 0.06,
        _fx(g, 0.10),
        _fx(g, 0.88),
        out=0.40,
        embed=0.45,
        bevel=0.06,
        label="spine_channel",
    )
    _anchor_box(
        m,
        g,
        ENERGY,
        1,
        +1,
        cz - dz * 0.028,
        cz + dz * 0.028,
        _fx(g, 0.14),
        _fx(g, 0.84),
        out=0.56,
        embed=0.35,
        bevel=0.04,
        label="spine_core",
    )
    for tx in (0.24, 0.48, 0.72):
        _anchor_box(
            m,
            g,
            SLATE,
            1,
            +1,
            cz - dz * 0.08,
            cz + dz * 0.08,
            _fx(g, tx) - 1.2,
            _fx(g, tx) + 1.2,
            out=0.76,
            embed=0.40,
            bevel=0.08,
            label="spine_bridge",
        )

    # Rear-flank armored reactor service hatches
    for side in (-1, 1):
        zc = cz + side * dz * 0.25
        _anchor_cyl(
            m,
            g,
            SLATE,
            1,
            +1,
            zc,
            _fx(g, 0.19),
            min(3.4, dz * 0.075),
            out=0.76,
            embed=0.42,
            sides=10,
            bevel=0.08,
            label="service_hatch",
        )

    # Iconic Arachnid Multi-Eye Prow (+X) + armored mandible cheeks
    _visor_pod(
        m,
        g,
        0,
        +1,
        _fy(g, 0.34),
        _fy(g, 0.74),
        _fz(g, 0.26),
        _fz(g, 0.74),
        out=0.70,
        hood_mat=GRAPHITE,
        lens_mat=OPTIC,
        brow_mat=PLATE,
        lenses=4,
        min_cov=0.50,
    )
    for side in (-1, 1):
        za = cz + side * dz * 0.26
        zb = cz + side * dz * 0.44
        _anchor_poly(
            m,
            g,
            PLATE,
            0,
            +1,
            _poly_chamfer_rect(_fy(g, 0.18), _fy(g, 0.82), min(za, zb), max(za, zb), 1.0, 1.4),
            out=0.75,
            embed=0.50,
            bevel=0.14,
            min_cov=0.45,
            label="mandible_guard",
        )
        _anchor_box(
            m,
            g,
            ALLOY,
            0,
            +1,
            _fy(g, 0.24),
            _fy(g, 0.50),
            min(za, zb) + 0.8,
            max(za, zb) - 0.8,
            out=0.92,
            embed=0.40,
            bevel=0.08,
            cut=0.8,
            min_cov=0.45,
            label="mandible_tip",
        )

    # Lateral flanks (+/-Z): 4 pairs of leg-socket brow guards + recessed cooling vents
    for side in (-1, 1):
        for tx in (0.18, 0.39, 0.60, 0.81):
            _anchor_box(
                m,
                g,
                PLATE,
                2,
                side,
                _fx(g, tx) - 4.2,
                _fx(g, tx) + 4.2,
                _fy(g, 0.46),
                _fy(g, 0.86),
                out=0.68,
                embed=0.48,
                bevel=0.12,
                cut=1.2,
                min_cov=0.45,
                label="coxa_brow",
            )
        for tx in (0.285, 0.495, 0.705):
            _louver_vent(
                m,
                g,
                2,
                side,
                _fx(g, tx) - 2.6,
                _fx(g, tx) + 2.6,
                _fy(g, 0.24),
                _fy(g, 0.72),
                slats=2,
                along="b",
                out=0.48,
                frame_mat=GRAPHITE,
                slat_mat=STEEL,
                min_cov=0.45,
            )

    # Rear abdomen (-X): heavy siege reactor radiator bank & glowing core
    _anchor_box(
        m,
        g,
        SLATE,
        0,
        -1,
        _fy(g, 0.20),
        _fy(g, 0.82),
        _fz(g, 0.22),
        _fz(g, 0.78),
        out=0.58,
        embed=0.50,
        bevel=0.12,
        cut=1.2,
        label="abdomen_plate",
    )
    _anchor_box(
        m,
        g,
        CORE,
        0,
        -1,
        _fy(g, 0.34),
        _fy(g, 0.66),
        _fz(g, 0.34),
        _fz(g, 0.66),
        out=0.72,
        embed=0.35,
        bevel=0.06,
        label="abdomen_core",
    )
    for tz in (0.38, 0.46, 0.54, 0.62):
        zc = _fz(g, tz)
        _anchor_box(
            m,
            g,
            STEEL,
            0,
            -1,
            _fy(g, 0.26),
            _fy(g, 0.76),
            zc - 0.55,
            zc + 0.55,
            out=0.88,
            embed=0.35,
            bevel=0.05,
            label="heatsink_fin",
        )

    # Ventral belly keel plate
    _anchor_box(
        m,
        g,
        GRAPHITE,
        1,
        -1,
        cz - dz * 0.22,
        cz + dz * 0.22,
        _fx(g, 0.16),
        _fx(g, 0.84),
        out=0.55,
        embed=0.48,
        bevel=0.12,
        cut=1.6,
        label="belly_keel",
    )


def _spider_turret(m, g):
    lx, ly, lz, hx, hy, hz, _dx, dy, dz = _bbox(g)
    _cx, _cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # Base traverse ring under turret housing
    _anchor_cyl(
        m,
        g,
        STEEL,
        1,
        -1,
        cz,
        _fx(g, 0.42),
        min(dz * 0.38, 10.5),
        out=0.48,
        embed=0.55,
        sides=16,
        bevel=0.10,
        label="turret_ring",
    )

    # Rear low bustle deck (t_x 0.03..0.21): twin capacitor drums & cooling vent
    for side in (-1, 1):
        zc = cz + side * dz * 0.20
        res = _anchor_box(
            m,
            g,
            SLATE,
            1,
            +1,
            zc - 3.2,
            zc + 3.2,
            _fx(g, 0.04),
            _fx(g, 0.20),
            out=0.68,
            embed=0.45,
            bevel=0.12,
            cut=0.9,
            min_cov=0.45,
            label="bustle_drum",
        )
        if res is not None:
            _, shi, _ = res
            _safe_box(
                m,
                ORANGE,
                _fx(g, 0.08),
                shi - 0.20,
                zc - 2.4,
                _fx(g, 0.16),
                shi + 0.14,
                zc + 2.4,
                bevel=0.04,
                label="drum_band",
            )
    _louver_vent(
        m,
        g,
        0,
        -1,
        _fy(g, 0.12),
        _fy(g, 0.55),
        _fz(g, 0.26),
        _fz(g, 0.74),
        slats=3,
        along="a",
        out=0.50,
        frame_mat=GRAPHITE,
        slat_mat=STEEL,
        min_cov=0.45,
    )

    # Main armored siege turret body (t_x 0.22..0.58)
    _anchor_poly(
        m,
        g,
        PLATE,
        1,
        +1,
        _poly_chamfer_rect(_fz(g, 0.18), _fz(g, 0.82), _fx(g, 0.23), _fx(g, 0.57), 2.4, 2.8),
        out=0.68,
        embed=0.50,
        bevel=0.14,
        min_cov=0.50,
        label="turret_roof",
    )
    # Dorsal sensor cupola on turret roof
    _anchor_cyl(
        m,
        g,
        ALLOY,
        1,
        +1,
        cz - dz * 0.15,
        _fx(g, 0.40),
        2.8,
        out=0.88,
        embed=0.45,
        sides=10,
        bevel=0.08,
        label="sensor_cupola",
    )

    # Heavy turret cheeks (+/-Z) with forward cheek targeting pods & copper power cables
    for side in (-1, 1):
        _anchor_poly(
            m,
            g,
            PLATE,
            2,
            side,
            _poly_chamfer_rect(_fx(g, 0.24), _fx(g, 0.58), _fy(g, 0.14), _fy(g, 0.78), 2.0, 1.2),
            out=0.68,
            embed=0.48,
            bevel=0.12,
            min_cov=0.45,
            label="turret_cheek",
        )
        _anchor_tube_on_face(
            m,
            g,
            COPPER,
            2,
            side,
            _fx(g, 0.18),
            _fy(g, 0.36),
            _fx(g, 0.52),
            _fy(g, 0.46),
            r=0.45,
            lift=0.62,
        )
        za = cz + side * dz * 0.24
        zb = cz + side * dz * 0.44
        _visor_pod(
            m,
            g,
            0,
            +1,
            _fy(g, 0.22),
            _fy(g, 0.64),
            min(za, zb),
            max(za, zb),
            out=0.60,
            hood_mat=GRAPHITE,
            lens_mat=OPTIC,
            brow_mat=ALLOY,
            lenses=1,
            min_cov=0.40,
        )

    # Massive forward siege rail/beam emitter assembly (t_x 0.58..0.99, central Z ridge)
    b_reg = _find_occupied_region(
        g, 1, +1, cz - dz * 0.28, cz + dz * 0.28, _fx(g, 0.58), _fx(g, 0.98), step=1.5
    )
    if b_reg is not None:
        bz0, bz1, bx0, bx1, _, _, _ = b_reg
        bzc = 0.5 * (bz0 + bz1)
        bzw = max(3.0, bz1 - bz0)
        # Split upper armored rail shrouds with open central glowing plasma channel
        for side in (-1, 1):
            za = bzc + side * bzw * 0.16
            zb = bzc + side * bzw * 0.48
            _anchor_box(
                m,
                g,
                PLATE,
                1,
                +1,
                min(za, zb),
                max(za, zb),
                bx0,
                bx1 - 1.2,
                out=0.64,
                embed=0.48,
                bevel=0.10,
                min_cov=0.45,
                label="rail_shroud",
            )
        _anchor_box(
            m,
            g,
            ENERGY,
            1,
            +1,
            bzc - bzw * 0.11,
            bzc + bzw * 0.11,
            bx0 + 1.0,
            bx1 - 1.4,
            out=0.46,
            embed=0.42,
            bevel=0.05,
            min_cov=0.45,
            label="plasma_rail",
        )

        # 3 heavy spaced magnetic accelerator collars wrapping top & flanks
        for frac in (0.20, 0.52, 0.82):
            rx = bx0 + frac * (bx1 - bx0)
            _anchor_box(
                m,
                g,
                STEEL,
                1,
                +1,
                bz0 - 0.2,
                bz1 + 0.2,
                rx - 1.2,
                rx + 1.2,
                out=0.88,
                embed=0.42,
                bevel=0.08,
                min_cov=0.45,
                label="accel_ring",
            )
            for side in (-1, 1):
                _anchor_box(
                    m,
                    g,
                    STEEL,
                    2,
                    side,
                    rx - 1.0,
                    rx + 1.0,
                    _fy(g, 0.24),
                    _fy(g, 0.86),
                    out=0.72,
                    embed=0.42,
                    bevel=0.08,
                    min_cov=0.40,
                    label="accel_cheek",
                )

        # Lateral recessed plasma channels & copper induction bars along barrel sides
        for side in (-1, 1):
            _anchor_box(
                m,
                g,
                ALLOY,
                2,
                side,
                bx0 + 0.8,
                bx1 - 1.2,
                _fy(g, 0.62),
                _fy(g, 0.88),
                out=0.52,
                embed=0.45,
                bevel=0.08,
                min_cov=0.45,
                label="upper_rail",
            )
            _anchor_box(
                m,
                g,
                ALLOY,
                2,
                side,
                bx0 + 0.8,
                bx1 - 1.2,
                _fy(g, 0.20),
                _fy(g, 0.42),
                out=0.52,
                embed=0.45,
                bevel=0.08,
                min_cov=0.45,
                label="lower_rail",
            )
            _anchor_box(
                m,
                g,
                ENERGY,
                2,
                side,
                bx0 + 1.5,
                bx1 - 1.8,
                _fy(g, 0.45),
                _fy(g, 0.59),
                out=0.42,
                embed=0.38,
                bevel=0.04,
                min_cov=0.45,
                label="side_flux",
            )

        # Heavy siege focal muzzle on +X tip
        r_m = min(3.2, bzw * 0.36, dy * 0.30)
        muzzle = _anchor_cyl(
            m,
            g,
            GRAPHITE,
            0,
            +1,
            _fy(g, 0.56),
            bzc,
            r_m,
            out=0.75,
            embed=0.55,
            sides=12,
            bevel=0.10,
            min_cov=0.40,
            label="siege_muzzle",
        )
        if muzzle is not None:
            _, mhi, _ = muzzle
            _safe_cyl(
                m,
                COPPER,
                0,
                mhi - 0.65,
                mhi - 0.22,
                _fy(g, 0.56),
                bzc,
                r_m * 1.12,
                sides=12,
                label="muzzle_coil",
            )
            _safe_cyl(
                m,
                ENERGY,
                0,
                mhi - 0.25,
                mhi + 0.14,
                _fy(g, 0.56),
                bzc,
                r_m * 0.56,
                sides=10,
                label="muzzle_core",
            )


def _spider_segment(m, g):
    lx, ly, lz, hx, hy, hz, dx, dy, dz = _bbox(g)
    cx, cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # Thin armor skirt plates (25x2x7, 7x2x7) -> 2 solids
    if dy <= 3.5 and dx >= 5 and dz >= 5:
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(lz + 0.5, hz - 0.5, lx + 0.5, hx - 0.5, 0.9, 1.2),
            out=0.42,
            embed=0.34,
            bevel=0.08,
            label="skirt_plate",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            1,
            +1,
            cz - dz * 0.14,
            cz + dz * 0.14,
            lx + 1.0,
            hx - 1.0,
            out=0.58,
            embed=0.30,
            bevel=0.05,
            label="skirt_rib",
        )
        return

    # Foot pad (12x4x8) -> 3 solids
    if dy <= 5.5 and dz >= 6.8 and dx >= 9.5:
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(lz + 0.6, hz - 0.6, lx + 0.8, hx - 1.0, 0.9, 1.0),
            out=0.48,
            embed=0.38,
            bevel=0.08,
            label="foot_cap",
        )
        _anchor_box(
            m,
            g,
            ALLOY,
            0,
            +1,
            ly + 0.4,
            hy - 0.5,
            cz - dz * 0.28,
            cz + dz * 0.28,
            out=0.62,
            embed=0.42,
            bevel=0.08,
            cut=0.5,
            label="claw_tip",
        )
        _anchor_box(
            m,
            g,
            RUBBER,
            1,
            -1,
            lz + 0.8,
            hz - 0.8,
            lx + 0.8,
            hx - 0.8,
            out=0.32,
            embed=0.32,
            bevel=0.05,
            label="foot_pad",
        )
        return

    # Long slender femur (22x6x6) -> 3 solids
    if dx >= 18.5 and dy <= 8.0 and dz <= 8.0:
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_taper_b(lz + 0.4, hz - 0.4, lx + 0.8, hx - 0.8, inset_b0=0.4, inset_b1=1.0),
            out=0.52,
            embed=0.40,
            bevel=0.10,
            label="femur_armor",
        )
        _anchor_tube_on_face(m, g, STEEL, 1, -1, cz, lx + 2.0, cz, hx - 2.0, r=0.50, lift=0.34)
        _anchor_box(
            m,
            g,
            SLATE,
            1,
            +1,
            lz + 0.3,
            hz - 0.3,
            lx + 1.2,
            lx + 4.4,
            out=0.68,
            embed=0.38,
            bevel=0.08,
            label="femur_cuff",
        )
        return

    # Long slender tibia (16x5x5) -> 3 solids
    if dx >= 12.5 and dx > max(dy, dz) * 1.8:
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            lz + 0.4,
            hz - 0.4,
            lx + 0.8,
            hx - 0.8,
            out=0.48,
            embed=0.38,
            bevel=0.08,
            cut=0.6,
            label="tibia_blade",
        )
        _anchor_tube_on_face(m, g, ALLOY, 1, -1, cz, lx + 1.6, cz, hx - 1.6, r=0.40, lift=0.32)
        _anchor_box(
            m,
            g,
            GRAPHITE,
            1,
            +1,
            lz + 0.3,
            hz - 0.3,
            hx - 3.6,
            hx - 0.8,
            out=0.62,
            embed=0.36,
            bevel=0.06,
            label="ankle_cuff",
        )
        return

    # Large rotary ball joint (9x9x9) -> 2 solids
    if max(dx, dy, dz) >= 8.0:
        _safe_cyl(
            m,
            STEEL,
            2,
            lz - 0.50,
            hz + 0.50,
            cx,
            cy,
            min(dx, dy) * 0.34,
            sides=10,
            bevel=0.08,
            label="coxa_drum",
        )
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            lz + 1.0,
            hz - 1.0,
            lx + 1.0,
            hx - 1.0,
            out=0.52,
            embed=0.42,
            bevel=0.10,
            cut=0.8,
            label="coxa_hood",
        )
        return

    # Small joint (7x7x7) -> 2 solids
    _safe_cyl(
        m,
        STEEL,
        2,
        lz - 0.38,
        hz + 0.38,
        cx,
        cy,
        max(0.8, min(dx, dy) * 0.32),
        sides=10,
        bevel=0.06,
        label="knee_pin",
    )
    _anchor_box(
        m,
        g,
        SLATE,
        1,
        +1,
        lz + 0.8,
        hz - 0.8,
        lx + 0.8,
        hx - 0.8,
        out=0.38,
        embed=0.36,
        bevel=0.06,
        label="knee_cap",
    )


def _build_spider(m, g):
    if g.segment is None:
        _spider_hull(m, g)
    elif g.segment == 255:
        _spider_turret(m, g)
    else:
        _spider_segment(m, g)


# ============================================================================
# UNIT 3: WALKER04 (Colossal 38m Winged War-Titan, mm=500)
# ============================================================================


def _walker04_torso(m, g):
    lx, ly, lz, hx, hy, hz, _dx, _dy, dz = _bbox(g)
    cx, _cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # --- TIER 1: HEAD / HELM CROWN (t_y 0.80..1.00) ---
    head_y0, head_y1 = _fy(g, 0.80), _fy(g, 0.99)
    h_reg = _find_occupied_region(g, 0, +1, head_y0, head_y1, lz, hz, step=1.2)
    if h_reg is not None:
        hy0, hy1, hz0, hz1, _, _, _ = h_reg
        hzc = 0.5 * (hz0 + hz1)
        hzw = max(3.5, hz1 - hz0)
        # Crown helm cap & bold ivory crest blade on top
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(hz0 + 0.4, hz1 - 0.4, _fx(g, 0.15), _fx(g, 0.85), 0.8, 1.0),
            out=0.65,
            embed=0.45,
            bevel=0.12,
            min_cov=0.45,
            label="helm_cap",
        )
        _anchor_box(
            m,
            g,
            IVORY,
            1,
            +1,
            hzc - 0.65,
            hzc + 0.65,
            _fx(g, 0.18),
            _fx(g, 0.88),
            out=0.98,
            embed=0.40,
            bevel=0.08,
            min_cov=0.45,
            label="helm_crest",
        )
        # Wide titan visor facing +X
        _visor_pod(
            m,
            g,
            0,
            +1,
            hy0 + (hy1 - hy0) * 0.34,
            hy0 + (hy1 - hy0) * 0.72,
            hzc - hzw * 0.36,
            hzc + hzw * 0.36,
            out=0.66,
            hood_mat=GRAPHITE,
            lens_mat=OPTIC,
            brow_mat=PLATE,
            lenses=1,
            min_cov=0.45,
        )
        # Lower chin guard vent
        _anchor_box(
            m,
            g,
            SLATE,
            0,
            +1,
            hy0 + 0.4,
            hy0 + (hy1 - hy0) * 0.30,
            hzc - hzw * 0.26,
            hzc + hzw * 0.26,
            out=0.58,
            embed=0.42,
            bevel=0.08,
            min_cov=0.45,
            label="chin_guard",
        )
        # Lateral head ear-pods & ivory swept horns
        for side in (-1, 1):
            _anchor_box(
                m,
                g,
                ALLOY,
                2,
                side,
                _fx(g, 0.26),
                _fx(g, 0.72),
                hy0 + (hy1 - hy0) * 0.28,
                hy0 + (hy1 - hy0) * 0.76,
                out=0.58,
                embed=0.42,
                bevel=0.08,
                min_cov=0.40,
                label="head_pod",
            )
            _anchor_box(
                m,
                g,
                IVORY,
                2,
                side,
                _fx(g, 0.18),
                _fx(g, 0.56),
                hy0 + (hy1 - hy0) * 0.58,
                hy0 + (hy1 - hy0) * 0.90,
                out=0.86,
                embed=0.35,
                bevel=0.06,
                min_cov=0.40,
                label="head_horn",
            )

    # --- TIER 2: CHEST / PECTORAL CITADEL (t_y 0.48..0.80) ---
    chest_y0, chest_y1 = _fy(g, 0.48), _fy(g, 0.80)
    # Split V-shaped armored breastplates + ivory accents
    for side in (-1, 1):
        za = cz + side * dz * 0.14
        zb = cz + side * dz * 0.44
        z0, z1 = min(za, zb), max(za, zb)
        _anchor_poly(
            m,
            g,
            PLATE,
            0,
            +1,
            _poly_chamfer_rect(chest_y0 + 1.2, chest_y1 - 1.0, z0, z1, 1.4, 1.4),
            out=0.72,
            embed=0.48,
            bevel=0.14,
            min_cov=0.45,
            label="breastplate",
        )
        _anchor_box(
            m,
            g,
            IVORY,
            0,
            +1,
            chest_y1 - 4.2,
            chest_y1 - 2.2,
            z0 + 0.8,
            z1 - 0.8,
            out=0.88,
            embed=0.35,
            bevel=0.06,
            min_cov=0.45,
            label="chest_trim",
        )

    # Central recessed chest reactor core aperture
    cy_core = 0.5 * (chest_y0 + chest_y1)
    core_h = _anchor_cyl(
        m,
        g,
        GRAPHITE,
        0,
        +1,
        cy_core,
        cz,
        min(3.4, dz * 0.13),
        out=0.66,
        embed=0.48,
        sides=10,
        bevel=0.08,
        min_cov=0.45,
        label="reactor_bezel",
    )
    if core_h is not None:
        _, chi, _ = core_h
        _safe_cyl(
            m,
            CORE,
            0,
            chi - 0.24,
            chi + 0.12,
            cy_core,
            cz,
            min(2.2, dz * 0.085),
            sides=10,
            label="reactor_core",
        )
        _safe_cyl(
            m,
            ENERGY,
            0,
            chi - 0.12,
            chi + 0.24,
            cy_core,
            cz,
            min(1.25, dz * 0.05),
            sides=8,
            label="reactor_iris",
        )
        for dy_bar in (-1.2, 1.2):
            _safe_box(
                m,
                STEEL,
                chi - 0.10,
                cy_core + dy_bar - 0.28,
                cz - 2.4,
                chi + 0.30,
                cy_core + dy_bar + 0.28,
                cz + 2.4,
                bevel=0.04,
                label="core_bar",
            )

    # Lateral chest intake louvers & shoulder top decks (+/-Z)
    for side in (-1, 1):
        _louver_vent(
            m,
            g,
            2,
            side,
            _fx(g, 0.20),
            _fx(g, 0.80),
            _fy(g, 0.54),
            _fy(g, 0.76),
            slats=3,
            along="b",
            out=0.56,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            min_cov=0.45,
        )
        za = cz + side * dz * 0.26
        zb = cz + side * dz * 0.46
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            min(za, zb),
            max(za, zb),
            _fx(g, 0.16),
            _fx(g, 0.84),
            out=0.58,
            embed=0.45,
            bevel=0.10,
            min_cov=0.40,
            label="collar_plate",
        )

    # Dorsal upper back (-X): twin heavy wing-pylon docking collars & central vent
    for side in (-1, 1):
        zc = cz + side * dz * 0.24
        _anchor_cyl(
            m,
            g,
            STEEL,
            0,
            -1,
            _fy(g, 0.66),
            zc,
            2.8,
            out=0.72,
            embed=0.48,
            sides=10,
            bevel=0.10,
            min_cov=0.45,
            label="wing_pylon",
        )
        _anchor_cyl(
            m,
            g,
            COPPER,
            0,
            -1,
            _fy(g, 0.66),
            zc,
            1.6,
            out=0.88,
            embed=0.35,
            sides=10,
            bevel=0.06,
            min_cov=0.45,
            label="pylon_core",
        )
    _louver_vent(
        m,
        g,
        0,
        -1,
        _fy(g, 0.50),
        _fy(g, 0.78),
        cz - dz * 0.12,
        cz + dz * 0.12,
        slats=4,
        along="a",
        out=0.52,
        frame_mat=GRAPHITE,
        slat_mat=STEEL,
        min_cov=0.45,
    )

    # --- TIER 3: MID WAIST / HYDRAULIC SPINE (t_y 0.24..0.48) ---
    for ty0, ty1, mat in ((0.26, 0.32, SLATE), (0.34, 0.40, PLATE), (0.42, 0.47, PLATE)):
        _anchor_box(
            m,
            g,
            mat,
            0,
            +1,
            _fy(g, ty0),
            _fy(g, ty1),
            _fz(g, 0.28),
            _fz(g, 0.72),
            out=0.60,
            embed=0.45,
            bevel=0.10,
            cut=0.8,
            min_cov=0.45,
            label="ab_band",
        )

    # Exposed vertical hydraulic torso pistons on +/-Z waist flanks
    for side in (-1, 1):
        for tx in (0.34, 0.66):
            _anchor_tube_on_face(
                m,
                g,
                STEEL,
                2,
                side,
                _fx(g, tx),
                _fy(g, 0.26),
                _fx(g, tx),
                _fy(g, 0.48),
                r=0.52,
                lift=0.45,
            )
        _anchor_box(
            m,
            g,
            COPPER,
            2,
            side,
            _fx(g, 0.28),
            _fx(g, 0.72),
            _fy(g, 0.34),
            _fy(g, 0.40),
            out=0.68,
            embed=0.38,
            bevel=0.06,
            min_cov=0.40,
            label="piston_collar",
        )

    # Rear thruster exhaust bells (-X waist)
    for side in (-1, 1):
        zc = cz + side * dz * 0.20
        exh = _anchor_cyl(
            m,
            g,
            GRAPHITE,
            0,
            -1,
            _fy(g, 0.35),
            zc,
            2.3,
            out=0.70,
            embed=0.48,
            sides=10,
            bevel=0.08,
            min_cov=0.45,
            label="thruster_bell",
        )
        if exh is not None:
            slo, _, _ = exh
            _safe_cyl(
                m,
                CORE,
                0,
                slo - 0.12,
                slo + 0.32,
                _fy(g, 0.35),
                zc,
                1.35,
                sides=8,
                label="thruster_core",
            )

    # --- TIER 4: PELVIS / HIP CITADEL (t_y 0.02..0.24) ---
    _anchor_poly(
        m,
        g,
        PLATE,
        0,
        +1,
        _poly_shield_b(_fy(g, 0.04), _fy(g, 0.23), _fz(g, 0.30), _fz(g, 0.70), _fz(g, 0.50), 1.4),
        out=0.72,
        embed=0.48,
        bevel=0.12,
        min_cov=0.45,
        label="codpiece",
    )
    _anchor_box(
        m,
        g,
        IVORY,
        0,
        +1,
        _fy(g, 0.14),
        _fy(g, 0.20),
        _fz(g, 0.38),
        _fz(g, 0.62),
        out=0.88,
        embed=0.35,
        bevel=0.06,
        min_cov=0.45,
        label="pelvis_trim",
    )
    for side in (-1, 1):
        _anchor_box(
            m,
            g,
            PLATE,
            2,
            side,
            _fx(g, 0.20),
            _fx(g, 0.80),
            _fy(g, 0.08),
            _fy(g, 0.23),
            out=0.65,
            embed=0.45,
            bevel=0.12,
            cut=1.0,
            min_cov=0.45,
            label="hip_skirt",
        )
        _anchor_cyl(
            m,
            g,
            STEEL,
            2,
            side,
            cx,
            _fy(g, 0.11),
            2.4,
            out=0.82,
            embed=0.45,
            sides=10,
            bevel=0.08,
            min_cov=0.40,
            label="hip_hub",
        )
    _anchor_box(
        m,
        g,
        ALLOY,
        0,
        -1,
        _fy(g, 0.08),
        _fy(g, 0.22),
        _fz(g, 0.26),
        _fz(g, 0.74),
        out=0.58,
        embed=0.45,
        bevel=0.10,
        min_cov=0.45,
        label="rear_pelvis",
    )


def _walker04_wing(m, g):
    lx, ly, lz, hx, hy, hz, _dx, _dy, dz = _bbox(g)
    # Adaptively scan 5 spanwise Z-stations to hug the exact swept diagonal wing geometry
    n_bands = 5
    band_dz = dz / float(n_bands)
    chord_info = []
    for k in range(n_bands):
        zb0 = lz + k * band_dz + 0.5
        zb1 = lz + (k + 1) * band_dz - 0.5
        reg = _find_occupied_region(g, 1, +1, zb0, zb1, lx, hx, step=1.2)
        if reg is None:
            continue
        az0, az1, ax0, ax1, _, _, _ = reg
        chord = ax1 - ax0
        if chord < 3.5 or (az1 - az0) < 1.5:
            continue
        chord_info.append((k, az0, az1, ax0, ax1, chord))

    if not chord_info:
        return

    # Identify narrowest end as wingtip for navigation/emitter beacon
    tip_entry = min(chord_info, key=lambda item: item[5])

    for k, az0, az1, ax0, ax1, chord in chord_info:
        z0, z1 = az0 + 0.2, az1 - 0.2
        if z1 - z0 < 1.0:
            continue
        # 1. Leading-edge (+X) armored aerodynamic fairing
        le_x0 = max(ax0, ax1 - max(2.8, chord * 0.26))
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            z0,
            z1,
            le_x0,
            ax1,
            out=0.56,
            embed=0.45,
            bevel=0.12,
            cut=0.6,
            min_cov=0.50,
            label="wing_le",
        )
        # 2. Recessed grav-lift / energy vane strip tucked behind leading spar
        ev_x0 = ax0 + chord * 0.42
        ev_x1 = max(ev_x0 + 1.4, le_x0 - 0.5)
        if ev_x1 - ev_x0 >= 1.2:
            _anchor_box(
                m,
                g,
                GRAPHITE,
                1,
                +1,
                z0 + 0.3,
                z1 - 0.3,
                ev_x0,
                ev_x1,
                out=0.40,
                embed=0.40,
                bevel=0.06,
                min_cov=0.50,
                label="vane_slot",
            )
            _anchor_box(
                m,
                g,
                ENERGY,
                1,
                +1,
                z0 + 0.6,
                z1 - 0.6,
                ev_x0 + 0.3,
                ev_x1 - 0.3,
                out=0.58,
                embed=0.35,
                bevel=0.04,
                min_cov=0.50,
                label="grav_vane",
            )
        # 3. Trailing-edge (-X) aerospace flap / panel (alternating IVORY accent on mid-band)
        te_x1 = max(ax0 + 1.8, ev_x0 - 0.4)
        te_mat = IVORY if k == 2 else (ALLOY if k % 2 == 1 else SLATE)
        if te_x1 - ax0 >= 1.5:
            _anchor_box(
                m,
                g,
                te_mat,
                1,
                +1,
                z0 + 0.2,
                z1 - 0.2,
                ax0,
                te_x1,
                out=0.46,
                embed=0.42,
                bevel=0.08,
                min_cov=0.50,
                label="wing_flap",
            )
        # 4. Ventral underside structural spar rib (every other station for solid budget & silhouette)
        if k in (0, 2, 4):
            _anchor_box(
                m,
                g,
                SLATE,
                1,
                -1,
                z0 + 0.4,
                z1 - 0.4,
                ax0 + chord * 0.18,
                ax1 - chord * 0.18,
                out=0.45,
                embed=0.42,
                bevel=0.08,
                min_cov=0.45,
                label="wing_spar",
            )

    # Wingtip emitter / navigation pod on the tip band
    _, tz0, tz1, tx0, tx1, _ = tip_entry
    tzc = 0.5 * (tz0 + tz1)
    tip_sign = -1 if tzc < 0.5 * (lz + hz) else +1
    _anchor_box(
        m,
        g,
        ALLOY,
        2,
        tip_sign,
        tx0 + 0.5,
        tx1 - 0.5,
        ly + 0.8,
        hy - 0.8,
        out=0.62,
        embed=0.42,
        bevel=0.10,
        min_cov=0.40,
        label="wingtip_pod",
    )
    _anchor_box(
        m,
        g,
        OPTIC,
        0,
        +1,
        ly + 1.2,
        hy - 1.2,
        tz0 + 0.5,
        tz1 - 0.5,
        out=0.65,
        embed=0.40,
        bevel=0.06,
        min_cov=0.40,
        label="wingtip_beacon",
    )


def _walker04_segment(m, g):
    lx, ly, lz, hx, hy, hz, dx, dy, dz = _bbox(g)
    cx, cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # Massive swept wings (44x6x44 grid, occupied ~25x6x34)
    if dx >= 16 and dz >= 18 and dy <= 10:
        _walker04_wing(m, g)
        return

    # Massive titan foot (18x3x13)
    if dy <= 5.5 and dx >= 14 and dz >= 10:
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(lz + 1.0, hz - 1.0, lx + 1.5, hx - 1.5, 1.4, 1.8),
            out=0.55,
            embed=0.40,
            bevel=0.10,
            label="instep_guard",
        )
        for side in (-1, 1):
            za = cz + side * dz * 0.08
            zb = cz + side * dz * 0.44
            _anchor_box(
                m,
                g,
                ALLOY,
                0,
                +1,
                ly + 0.3,
                hy - 0.4,
                min(za, zb),
                max(za, zb),
                out=0.72,
                embed=0.42,
                bevel=0.08,
                cut=0.7,
                label="titan_toe",
            )
        _anchor_box(
            m,
            g,
            GRAPHITE,
            0,
            -1,
            ly + 0.4,
            hy - 0.5,
            cz - dz * 0.30,
            cz + dz * 0.30,
            out=0.62,
            embed=0.42,
            bevel=0.08,
            label="heel_anchor",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            1,
            +1,
            cz - dz * 0.20,
            cz + dz * 0.20,
            cx - dx * 0.22,
            cx + dx * 0.16,
            out=0.72,
            embed=0.35,
            bevel=0.08,
            label="ankle_plate",
        )
        _anchor_box(
            m,
            g,
            RUBBER,
            1,
            -1,
            lz + 1.2,
            hz - 1.2,
            lx + 1.5,
            hx - 1.5,
            out=0.38,
            embed=0.35,
            bevel=0.06,
            label="foot_tread",
        )
        return

    # Wrist / emitter hand (4x4x4)
    if max(dx, dy, dz) <= 5.5:
        _anchor_cyl(
            m,
            g,
            GRAPHITE,
            0,
            +1,
            cy,
            cz,
            min(dy, dz) * 0.36,
            out=0.55,
            embed=0.40,
            sides=8,
            bevel=0.05,
            label="emitter_nozzle",
        )
        _anchor_cyl(
            m,
            g,
            ENERGY,
            0,
            +1,
            cy,
            cz,
            min(dy, dz) * 0.20,
            out=0.70,
            embed=0.30,
            sides=8,
            label="emitter_tip",
        )
        _anchor_box(
            m,
            g,
            ALLOY,
            1,
            +1,
            lz + 0.4,
            hz - 0.4,
            lx + 0.4,
            hx - 0.4,
            out=0.42,
            embed=0.36,
            bevel=0.06,
            label="knuckle_cap",
        )
        return

    # Forearm emitter bracer (occupied ~8x4x5)
    if dy <= 5.5 and dz >= 4.5 and dz <= 6.5 and dx >= 6.5:
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            lz + 0.4,
            hz - 0.4,
            lx + 0.6,
            hx - 0.6,
            out=0.52,
            embed=0.40,
            bevel=0.08,
            cut=0.6,
            label="forearm_bracer",
        )
        _anchor_box(
            m,
            g,
            ENERGY,
            1,
            +1,
            cz - dz * 0.14,
            cz + dz * 0.14,
            lx + 1.2,
            hx - 1.0,
            out=0.68,
            embed=0.30,
            bevel=0.04,
            label="emitter_rail",
        )
        _anchor_box(
            m,
            g,
            STEEL,
            0,
            +1,
            ly + 0.5,
            hy - 0.5,
            lz + 0.5,
            hz - 0.5,
            out=0.58,
            embed=0.40,
            bevel=0.06,
            label="wrist_collar",
        )
        _anchor_box(
            m,
            g,
            ALLOY,
            1,
            -1,
            lz + 0.6,
            hz - 0.6,
            lx + 0.8,
            hx - 0.8,
            out=0.40,
            embed=0.36,
            bevel=0.06,
            label="forearm_guard",
        )
        return

    # Upper arm (occupied ~10x4x4)
    if dy <= 5.5 and dz <= 4.8 and dx >= 7.0:
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            lz + 0.3,
            hz - 0.3,
            lx + 0.6,
            hx - 0.6,
            out=0.50,
            embed=0.38,
            bevel=0.08,
            cut=0.5,
            label="bicep_armor",
        )
        for side in (-1, 1):
            _anchor_tube_on_face(
                m, g, STEEL, 2, side, lx + 1.0, cy, hx - 1.0, cy, r=0.36, lift=0.32
            )
        _anchor_box(
            m,
            g,
            ALLOY,
            0,
            -1,
            ly + 0.4,
            hy - 0.4,
            lz + 0.4,
            hz - 0.4,
            out=0.45,
            embed=0.36,
            bevel=0.06,
            label="shoulder_cuff",
        )
        return

    # Elbow (occupied ~5x7x7)
    if dx <= 6.5 and dy >= 6.0 and dz >= 6.0:
        _safe_cyl(
            m,
            STEEL,
            2,
            lz - 0.45,
            hz + 0.45,
            cx,
            cy,
            min(dx, dy) * 0.36,
            sides=10,
            bevel=0.06,
            label="elbow_hinge",
        )
        _anchor_box(
            m,
            g,
            PLATE,
            0,
            +1,
            ly + 0.8,
            hy - 0.8,
            lz + 0.8,
            hz - 0.8,
            out=0.52,
            embed=0.40,
            bevel=0.08,
            label="elbow_guard",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            1,
            +1,
            lz + 0.8,
            hz - 0.8,
            lx + 0.6,
            hx - 0.6,
            out=0.44,
            embed=0.38,
            bevel=0.06,
            label="elbow_cuff",
        )
        return

    # Heavy Knee (11x11x11)
    if dx >= 10.0 and dy >= 10.0 and dz >= 10.0:
        _anchor_poly(
            m,
            g,
            PLATE,
            0,
            +1,
            _poly_shield_b(ly + 1.0, hy - 1.0, lz + 1.0, hz - 1.0, cz, 1.5),
            out=0.68,
            embed=0.48,
            bevel=0.12,
            label="kneecap",
        )
        _safe_cyl(
            m,
            STEEL,
            2,
            lz - 0.60,
            hz + 0.60,
            cx,
            cy,
            min(dx, dy) * 0.34,
            sides=12,
            bevel=0.08,
            label="knee_drum",
        )
        _safe_cyl(
            m,
            COPPER,
            2,
            lz - 0.72,
            lz + 0.30,
            cx,
            cy,
            min(dx, dy) * 0.22,
            sides=10,
            label="knee_trim_l",
        )
        _anchor_box(
            m,
            g,
            GRAPHITE,
            0,
            -1,
            ly + 1.4,
            hy - 1.4,
            lz + 1.4,
            hz - 1.4,
            out=0.48,
            embed=0.42,
            bevel=0.08,
            label="knee_vent",
        )
        return

    # Heavy Thigh (10x10x12)
    if dx >= 9.0 and dy >= 9.0 and dz >= 11.0:
        _anchor_box(
            m,
            g,
            PLATE,
            0,
            +1,
            ly + 0.8,
            hy - 0.8,
            lz + 1.0,
            hz - 1.0,
            out=0.64,
            embed=0.46,
            bevel=0.12,
            cut=1.0,
            label="thigh_front",
        )
        for side in (-1, 1):
            _anchor_box(
                m,
                g,
                SLATE,
                2,
                side,
                lx + 1.0,
                hx - 1.0,
                ly + 1.0,
                hy - 1.0,
                out=0.52,
                embed=0.44,
                bevel=0.10,
                cut=0.8,
                label="thigh_side",
            )
        _anchor_tube_on_face(m, g, STEEL, 0, -1, ly + 1.2, cz, hy - 1.2, cz, r=0.62, lift=0.42)
        _anchor_box(
            m,
            g,
            ALLOY,
            1,
            +1,
            lz + 1.2,
            hz - 1.2,
            lx + 1.0,
            hx - 1.0,
            out=0.50,
            embed=0.42,
            bevel=0.08,
            label="thigh_collar",
        )
        return

    # Heavy Shin / Greave (11x8x12)
    if dx >= 9.5 and dz >= 10.5 and dy <= 9.5:
        _anchor_poly(
            m,
            g,
            PLATE,
            0,
            +1,
            _poly_chamfer_rect(ly + 0.6, hy - 0.6, lz + 0.8, hz - 0.8, 0.9, 1.4),
            out=0.65,
            embed=0.46,
            bevel=0.12,
            label="greave",
        )
        _anchor_box(
            m,
            g,
            IVORY,
            0,
            +1,
            cy - 1.0,
            cy + 1.0,
            lz + 1.8,
            hz - 1.8,
            out=0.82,
            embed=0.35,
            bevel=0.06,
            label="greave_stripe",
        )
        _anchor_tube_on_face(m, g, STEEL, 2, +1, lx + 1.2, cy, hx - 1.2, cy, r=0.50, lift=0.42)
        _anchor_box(
            m,
            g,
            GRAPHITE,
            0,
            -1,
            ly + 0.8,
            hy - 0.8,
            lz + 1.4,
            hz - 1.4,
            out=0.56,
            embed=0.44,
            bevel=0.08,
            label="calf_vent",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            1,
            +1,
            lz + 1.2,
            hz - 1.2,
            lx + 1.0,
            hx - 1.0,
            out=0.46,
            embed=0.40,
            bevel=0.08,
            label="shin_top",
        )
        return

    # Ankle joint (8x8x8) or fallback
    _safe_cyl(
        m,
        STEEL,
        2,
        lz - 0.50,
        hz + 0.50,
        cx,
        cy,
        max(0.8, min(dx, dy) * 0.34),
        sides=10,
        bevel=0.08,
        label="ankle_axle",
    )
    _anchor_box(
        m,
        g,
        SLATE,
        0,
        +1,
        ly + 0.8,
        hy - 0.8,
        lz + 0.8,
        hz - 0.8,
        out=0.48,
        embed=0.40,
        bevel=0.08,
        label="ankle_front",
    )
    _anchor_box(
        m,
        g,
        GRAPHITE,
        0,
        -1,
        ly + 0.8,
        hy - 0.8,
        lz + 0.8,
        hz - 0.8,
        out=0.45,
        embed=0.40,
        bevel=0.08,
        label="ankle_rear",
    )


def _build_walker04(m, g):
    if g.segment is None:
        _walker04_torso(m, g)
    else:
        _walker04_segment(m, g)


# ============================================================================
# UNIT 4: COMMANDER (Flagship Heavy Armored Command Unit / ACU, mm=100)
# ============================================================================


def _commander_hull(m, g):
    lx, ly, lz, hx, hy, hz, dx, _dy, dz = _bbox(g)
    cx, _cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # Top waist turret raceway bearing ring
    _anchor_cyl(
        m,
        g,
        STEEL,
        1,
        +1,
        cz,
        cx,
        min(dx, dz) * 0.38,
        out=0.55,
        embed=0.55,
        sides=16,
        bevel=0.10,
        label="waist_ring",
    )
    _anchor_cyl(
        m,
        g,
        GRAPHITE,
        1,
        +1,
        cz,
        cx,
        min(dx, dz) * 0.28,
        out=0.72,
        embed=0.45,
        sides=16,
        bevel=0.08,
        label="waist_hub",
    )

    # Forward (+X) waist glacis, armored codpiece prow, command chevrons & floodlights
    _anchor_poly(
        m,
        g,
        PLATE,
        0,
        +1,
        _poly_chamfer_rect(_fy(g, 0.52), _fy(g, 0.90), _fz(g, 0.20), _fz(g, 0.80), 2.4, 3.2),
        out=0.72,
        embed=0.52,
        bevel=0.16,
        label="waist_glacis",
    )
    _anchor_poly(
        m,
        g,
        PLATE,
        0,
        +1,
        _poly_shield_b(_fy(g, 0.08), _fy(g, 0.48), _fz(g, 0.30), _fz(g, 0.70), _fz(g, 0.50), 3.0),
        out=0.78,
        embed=0.52,
        bevel=0.16,
        label="codpiece_prow",
    )
    _anchor_box(
        m,
        g,
        IVORY,
        0,
        +1,
        _fy(g, 0.68),
        _fy(g, 0.78),
        _fz(g, 0.34),
        _fz(g, 0.66),
        out=0.92,
        embed=0.38,
        bevel=0.08,
        label="command_stripe",
    )
    for side in (-1, 1):
        za = cz + side * dz * 0.24
        zb = cz + side * dz * 0.36
        _visor_pod(
            m,
            g,
            0,
            +1,
            _fy(g, 0.56),
            _fy(g, 0.70),
            min(za, zb),
            max(za, zb),
            out=0.72,
            hood_mat=GRAPHITE,
            lens_mat=OPTIC,
            brow_mat=ALLOY,
            lenses=1,
            min_cov=0.45,
        )
    _louver_vent(
        m,
        g,
        0,
        +1,
        _fy(g, 0.18),
        _fy(g, 0.40),
        _fz(g, 0.36),
        _fz(g, 0.64),
        slats=3,
        along="a",
        out=0.58,
        frame_mat=GRAPHITE,
        slat_mat=STEEL,
    )

    # Lateral (+/-Z) armored hip skirts, rotary hip drums & roll guards
    for side in (-1, 1):
        _anchor_poly(
            m,
            g,
            PLATE,
            2,
            side,
            _poly_chamfer_rect(_fx(g, 0.14), _fx(g, 0.86), _fy(g, 0.48), _fy(g, 0.88), 2.2, 2.2),
            out=0.70,
            embed=0.50,
            bevel=0.14,
            label="hip_skirt_hi",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            2,
            side,
            _fx(g, 0.18),
            _fx(g, 0.82),
            _fy(g, 0.14),
            _fy(g, 0.44),
            out=0.58,
            embed=0.48,
            bevel=0.12,
            cut=1.6,
            label="hip_skirt_lo",
        )
        _anchor_box(
            m,
            g,
            IVORY,
            2,
            side,
            _fx(g, 0.26),
            _fx(g, 0.74),
            _fy(g, 0.64),
            _fy(g, 0.73),
            out=0.86,
            embed=0.35,
            bevel=0.06,
            label="skirt_trim",
        )
        _anchor_cyl(
            m,
            g,
            STEEL,
            2,
            side,
            cx,
            _fy(g, 0.26),
            min(4.8, dx * 0.15),
            out=0.82,
            embed=0.50,
            sides=12,
            bevel=0.10,
            label="hip_drum",
        )
        _anchor_cyl(
            m,
            g,
            COPPER,
            2,
            side,
            cx,
            _fy(g, 0.26),
            min(2.8, dx * 0.09),
            out=0.96,
            embed=0.38,
            sides=12,
            bevel=0.06,
            label="hip_cap",
        )

    # Rear (-X) power manifold: dual cooling louvers, vertical copper conduits & rear bumper
    for side in (-1, 1):
        za = cz + side * dz * 0.08
        zb = cz + side * dz * 0.36
        _louver_vent(
            m,
            g,
            0,
            -1,
            _fy(g, 0.44),
            _fy(g, 0.84),
            min(za, zb),
            max(za, zb),
            slats=3,
            along="a",
            out=0.56,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
        )
        zc = cz + side * dz * 0.24
        _anchor_tube_on_face(
            m, g, COPPER, 0, -1, _fy(g, 0.22), zc, _fy(g, 0.80), zc, r=0.75, lift=0.62
        )
    _anchor_box(
        m,
        g,
        SLATE,
        0,
        -1,
        _fy(g, 0.10),
        _fy(g, 0.34),
        _fz(g, 0.20),
        _fz(g, 0.80),
        out=0.66,
        embed=0.48,
        bevel=0.12,
        cut=1.6,
        label="rear_bumper",
    )
    _anchor_box(
        m,
        g,
        ORANGE,
        0,
        -1,
        _fy(g, 0.16),
        _fy(g, 0.26),
        _fz(g, 0.36),
        _fz(g, 0.64),
        out=0.82,
        embed=0.34,
        bevel=0.05,
        label="rear_hazard",
    )

    # Ventral pelvic keel
    _anchor_box(
        m,
        g,
        GRAPHITE,
        1,
        -1,
        _fz(g, 0.28),
        _fz(g, 0.72),
        _fx(g, 0.20),
        _fx(g, 0.80),
        out=0.55,
        embed=0.48,
        bevel=0.12,
        cut=1.8,
        label="pelvic_keel",
    )


def _commander_turret(m, g):
    lx, ly, lz, hx, hy, hz, _dx, _dy, dz = _bbox(g)
    _cx, _cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # --- HEROIC COMMAND HEAD / BRIDGE CROWN (detected adaptively at top peak) ---
    peak = _find_top_peak_zone(
        g, _fx(g, 0.24), _fx(g, 0.88), _fz(g, 0.32), _fz(g, 0.68), band=4.0, step=1.5
    )
    if peak is not None:
        px0, px1, pz0, pz1, pymax = peak
        pzc = 0.5 * (pz0 + pz1)
        pzw = max(6.0, pz1 - pz0)
        # Helm top cap & bold ivory crest
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(pz0 + 0.6, pz1 - 0.6, px0 + 0.6, px1 - 0.6, 1.4, 1.6),
            out=0.68,
            embed=0.48,
            bevel=0.12,
            min_cov=0.45,
            label="cmd_helm",
        )
        _anchor_box(
            m,
            g,
            IVORY,
            1,
            +1,
            pzc - 1.1,
            pzc + 1.1,
            px0 + 1.2,
            px1 - 0.8,
            out=1.00,
            embed=0.40,
            bevel=0.08,
            min_cov=0.45,
            label="cmd_crest",
        )
        # Wide panoramic command bridge visor on +X of head
        _visor_pod(
            m,
            g,
            0,
            +1,
            pymax - 6.8,
            pymax - 2.2,
            pzc - pzw * 0.40,
            pzc + pzw * 0.40,
            out=0.72,
            hood_mat=GRAPHITE,
            lens_mat=OPTIC,
            brow_mat=PLATE,
            lenses=1,
            min_cov=0.40,
        )
        # Telemetry display strip right under command visor
        _anchor_box(
            m,
            g,
            DISPLAY,
            0,
            +1,
            pymax - 8.2,
            pymax - 7.0,
            pzc - pzw * 0.26,
            pzc + pzw * 0.26,
            out=0.66,
            embed=0.40,
            bevel=0.05,
            min_cov=0.40,
            label="cmd_display",
        )
        # Twin side head comms pods + short upright stubs (<= 1.0 cell proud)
        for side in (-1, 1):
            zc = pzc + side * (pzw * 0.44)
            _anchor_box(
                m,
                g,
                ALLOY,
                1,
                +1,
                zc - 0.7,
                zc + 0.7,
                px0 + 1.5,
                px0 + 4.0,
                out=0.98,
                embed=0.42,
                bevel=0.06,
                min_cov=0.35,
                label="comms_stub",
            )

    # --- CHEST CITADEL (+X) ---
    for side in (-1, 1):
        za = cz + side * dz * 0.08
        zb = cz + side * dz * 0.26
        z0, z1 = min(za, zb), max(za, zb)
        _anchor_poly(
            m,
            g,
            PLATE,
            0,
            +1,
            _poly_chamfer_rect(_fy(g, 0.14), _fy(g, 0.74), z0, z1, 1.8, 2.0),
            out=0.76,
            embed=0.52,
            bevel=0.14,
            min_cov=0.45,
            label="chest_plate",
        )
        _anchor_box(
            m,
            g,
            IVORY,
            0,
            +1,
            _fy(g, 0.56),
            _fy(g, 0.66),
            z0 + 1.2,
            z1 - 1.2,
            out=0.92,
            embed=0.38,
            bevel=0.06,
            min_cov=0.45,
            label="chest_chevron",
        )

    # Central recessed chest fusion core
    cy_chest = _fy(g, 0.44)
    c_core = _anchor_cyl(
        m,
        g,
        GRAPHITE,
        0,
        +1,
        cy_chest,
        cz,
        4.2,
        out=0.68,
        embed=0.52,
        sides=12,
        bevel=0.10,
        min_cov=0.45,
        label="chest_bezel",
    )
    if c_core is not None:
        _, chi, _ = c_core
        _safe_cyl(
            m, CORE, 0, chi - 0.24, chi + 0.12, cy_chest, cz, 2.8, sides=12, label="chest_core"
        )
        _safe_cyl(
            m, ENERGY, 0, chi - 0.12, chi + 0.26, cy_chest, cz, 1.5, sides=10, label="chest_iris"
        )
        _safe_box(
            m,
            STEEL,
            chi - 0.12,
            cy_chest - 0.45,
            cz - 3.6,
            chi + 0.32,
            cy_chest + 0.45,
            cz + 3.6,
            bevel=0.06,
            label="core_guard",
        )

    # --- BROAD SHOULDER PLATFORMS (+/-Z, t_z 0.04..0.28 and 0.72..0.96) ---
    for side in (-1, 1):
        za = cz + side * dz * 0.24
        zb = cz + side * dz * 0.47
        z0, z1 = min(za, zb), max(za, zb)
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(z0, z1, _fx(g, 0.20), _fx(g, 0.86), 2.2, 2.4),
            out=0.68,
            embed=0.50,
            bevel=0.14,
            min_cov=0.45,
            label="shoulder_deck",
        )
        _anchor_box(
            m,
            g,
            IVORY,
            1,
            +1,
            z0 + 2.0,
            z1 - 2.0,
            _fx(g, 0.68),
            _fx(g, 0.80),
            out=0.84,
            embed=0.38,
            bevel=0.06,
            min_cov=0.45,
            label="shoulder_bar",
        )
        _louver_vent(
            m,
            g,
            1,
            +1,
            z0 + 2.2,
            z1 - 2.2,
            _fx(g, 0.28),
            _fx(g, 0.56),
            slats=3,
            along="b",
            out=0.58,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            min_cov=0.45,
        )
        # Forward shoulder glacis & outer shoulder armor cap
        _anchor_box(
            m,
            g,
            PLATE,
            0,
            +1,
            _fy(g, 0.18),
            _fy(g, 0.72),
            z0 + 1.0,
            z1 - 1.0,
            out=0.68,
            embed=0.48,
            bevel=0.12,
            cut=1.4,
            min_cov=0.40,
            label="shoulder_front",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            2,
            side,
            _fx(g, 0.24),
            _fx(g, 0.80),
            _fy(g, 0.20),
            _fy(g, 0.72),
            out=0.65,
            embed=0.48,
            bevel=0.12,
            cut=1.4,
            min_cov=0.40,
            label="shoulder_side",
        )

    # Asymmetric flagship shoulder hardware: radar dome on +Z, tactical sensor pod on -Z
    _anchor_cyl(
        m,
        g,
        ALLOY,
        1,
        +1,
        _fz(g, 0.85),
        _fx(g, 0.42),
        3.6,
        out=0.92,
        embed=0.45,
        sides=12,
        bevel=0.08,
        min_cov=0.40,
        label="radar_base",
    )
    _anchor_cyl(
        m,
        g,
        OPTIC,
        1,
        +1,
        _fz(g, 0.85),
        _fx(g, 0.42),
        1.6,
        out=1.04,
        embed=0.35,
        sides=10,
        min_cov=0.40,
        label="radar_eye",
    )
    _anchor_box(
        m,
        g,
        SLATE,
        1,
        +1,
        _fz(g, 0.11),
        _fz(g, 0.21),
        _fx(g, 0.34),
        _fx(g, 0.54),
        out=0.92,
        embed=0.45,
        bevel=0.10,
        min_cov=0.40,
        label="tac_pod",
    )
    _anchor_box(
        m,
        g,
        ORANGE,
        1,
        +1,
        _fz(g, 0.13),
        _fz(g, 0.19),
        _fx(g, 0.48),
        _fx(g, 0.52),
        out=1.02,
        embed=0.32,
        bevel=0.04,
        min_cov=0.40,
        label="tac_beacon",
    )

    # --- REAR FUSION REACTOR BACKPACK (-X) ---
    for side in (-1, 1):
        zc = cz + side * dz * 0.16
        silo = _anchor_box(
            m,
            g,
            SLATE,
            0,
            -1,
            _fy(g, 0.16),
            _fy(g, 0.82),
            zc - 5.2,
            zc + 5.2,
            out=0.72,
            embed=0.52,
            bevel=0.14,
            cut=1.4,
            min_cov=0.45,
            label="reactor_silo",
        )
        if silo is not None:
            slo, _, _ = silo
            _safe_box(
                m,
                ENERGY,
                slo - 0.14,
                _fy(g, 0.30),
                zc - 1.6,
                slo + 0.24,
                _fy(g, 0.68),
                zc + 1.6,
                bevel=0.05,
                label="silo_glow",
            )
            _safe_box(
                m,
                STEEL,
                slo - 0.22,
                _fy(g, 0.72),
                zc - 4.2,
                slo + 0.30,
                _fy(g, 0.80),
                zc + 4.2,
                bevel=0.06,
                label="silo_cap_hi",
            )
            _safe_box(
                m,
                STEEL,
                slo - 0.22,
                _fy(g, 0.18),
                zc - 4.2,
                slo + 0.30,
                _fy(g, 0.26),
                zc + 4.2,
                bevel=0.06,
                label="silo_cap_lo",
            )
        _anchor_tube_on_face(
            m,
            g,
            COPPER,
            0,
            -1,
            _fy(g, 0.50),
            zc + side * 4.2,
            _fy(g, 0.50),
            zc + side * 12.0,
            r=0.68,
            lift=0.58,
        )
    _louver_vent(
        m,
        g,
        0,
        -1,
        _fy(g, 0.22),
        _fy(g, 0.78),
        cz - 5.5,
        cz + 5.5,
        slats=4,
        along="a",
        out=0.56,
        frame_mat=GRAPHITE,
        slat_mat=STEEL,
        min_cov=0.45,
    )


def _commander_segment(m, g):
    lx, ly, lz, hx, hy, hz, dx, dy, dz = _bbox(g)
    cx, cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)
    vol = max(1.0, dx * dy * dz)
    fill = len(g.cells) / vol

    # Massive Mech Foot (32x5x23)
    if dy <= 8.0 and dx >= 25.0 and dz >= 17.0:
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(lz + 2.0, hz - 2.0, lx + 3.0, hx - 3.5, 2.2, 3.0),
            out=0.65,
            embed=0.45,
            bevel=0.14,
            label="foot_carapace",
        )
        for side in (-1, 1):
            za = cz + side * dz * 0.08
            zb = cz + side * dz * 0.44
            _anchor_box(
                m,
                g,
                ALLOY,
                0,
                +1,
                ly + 0.5,
                hy - 0.6,
                min(za, zb),
                max(za, zb),
                out=0.78,
                embed=0.48,
                bevel=0.10,
                cut=1.2,
                label="heavy_toe",
            )
            _anchor_box(
                m,
                g,
                RUBBER,
                1,
                -1,
                min(za, zb),
                max(za, zb),
                lx + 3.0,
                hx - 3.0,
                out=0.44,
                embed=0.40,
                bevel=0.08,
                label="foot_pad",
            )
        _anchor_box(
            m,
            g,
            GRAPHITE,
            0,
            -1,
            ly + 0.6,
            hy - 0.8,
            cz - dz * 0.30,
            cz + dz * 0.30,
            out=0.72,
            embed=0.45,
            bevel=0.10,
            label="heel_spur",
        )
        return

    # Heavy Forearm Emitter / Nano-Lathe Combat Pod (23x11x14)
    if dx >= 20.0 and 9.0 <= dy <= 13.5 and 12.0 <= dz <= 17.0:
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(lz + 1.0, hz - 1.0, lx + 1.5, hx - 2.5, 1.4, 2.0),
            out=0.65,
            embed=0.48,
            bevel=0.14,
            label="pod_top",
        )
        _louver_vent(
            m,
            g,
            1,
            +1,
            cz - dz * 0.28,
            cz + dz * 0.28,
            lx + 3.0,
            lx + dx * 0.48,
            slats=3,
            along="b",
            out=0.74,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            min_cov=0.45,
        )
        for side in (-1, 1):
            _anchor_box(
                m,
                g,
                ALLOY,
                2,
                side,
                lx + 2.0,
                hx - 2.2,
                ly + 1.5,
                hy - 1.5,
                out=0.58,
                embed=0.45,
                bevel=0.10,
                cut=1.2,
                label="pod_side",
            )
        _anchor_cyl(
            m,
            g,
            SLATE,
            2,
            +1,
            lx + dx * 0.42,
            cy,
            min(3.2, dy * 0.30),
            out=0.76,
            embed=0.45,
            sides=10,
            bevel=0.08,
            label="cap_drum",
        )
        _visor_pod(
            m,
            g,
            2,
            -1,
            hx - 7.5,
            hx - 3.0,
            cy - 1.8,
            cy + 1.8,
            out=0.68,
            hood_mat=GRAPHITE,
            lens_mat=OPTIC,
            brow_mat=ALLOY,
            lenses=1,
            min_cov=0.45,
        )
        # Forward flagship emitter nozzle + copper induction collar + energy core
        r_m = min(3.6, dy * 0.34, dz * 0.28)
        noz = _anchor_cyl(
            m,
            g,
            STEEL,
            0,
            +1,
            cy,
            cz,
            r_m,
            out=0.78,
            embed=0.55,
            sides=12,
            bevel=0.10,
            min_cov=0.40,
            label="lathe_nozzle",
        )
        if noz is not None:
            _, nhi, _ = noz
            _safe_cyl(
                m,
                COPPER,
                0,
                nhi - 0.70,
                nhi - 0.25,
                cy,
                cz,
                r_m * 1.12,
                sides=12,
                label="lathe_coil",
            )
            _safe_cyl(
                m,
                ENERGY,
                0,
                nhi - 0.24,
                nhi + 0.16,
                cy,
                cz,
                r_m * 0.56,
                sides=10,
                label="lathe_core",
            )
        return

    # Forearm (18x7x9)
    if dx >= 15.0 and dy <= 9.0 and 8.0 <= dz <= 11.5:
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            lz + 0.8,
            hz - 0.8,
            lx + 1.2,
            hx - 1.2,
            out=0.58,
            embed=0.42,
            bevel=0.12,
            cut=1.0,
            label="bracer",
        )
        for side in (-1, 1):
            _anchor_tube_on_face(
                m, g, ALLOY, 2, side, lx + 2.0, cy + 0.8, hx - 2.0, cy + 0.8, r=0.45, lift=0.42
            )
        _anchor_box(
            m,
            g,
            ENERGY,
            1,
            +1,
            cz - 1.1,
            cz + 1.1,
            lx + 2.8,
            hx - 2.4,
            out=0.74,
            embed=0.32,
            bevel=0.05,
            label="forearm_flux",
        )
        _anchor_box(
            m,
            g,
            STEEL,
            0,
            +1,
            ly + 0.8,
            hy - 0.8,
            lz + 1.0,
            hz - 1.0,
            out=0.55,
            embed=0.42,
            bevel=0.08,
            label="wrist_flange",
        )
        return

    # Upper Arm (18x7x7)
    if dx >= 15.0 and dy <= 9.0 and dz <= 8.5:
        _anchor_box(
            m,
            g,
            PLATE,
            1,
            +1,
            lz + 0.6,
            hz - 0.6,
            lx + 1.2,
            hx - 1.2,
            out=0.55,
            embed=0.42,
            bevel=0.10,
            cut=0.9,
            label="bicep_sleeve",
        )
        _anchor_tube_on_face(m, g, STEEL, 1, -1, cz, lx + 2.0, cz, hx - 2.0, r=0.55, lift=0.38)
        _anchor_box(
            m,
            g,
            ALLOY,
            0,
            -1,
            ly + 0.8,
            hy - 0.8,
            lz + 0.8,
            hz - 0.8,
            out=0.52,
            embed=0.42,
            bevel=0.08,
            label="arm_cuff",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            2,
            +1,
            lx + 2.5,
            hx - 2.5,
            ly + 1.2,
            hy - 1.2,
            out=0.48,
            embed=0.40,
            bevel=0.08,
            label="arm_rib",
        )
        return

    # Heavy Shoulder Pauldron (18x13x20, lower fill ~0.43) vs Heavy Shin (20x14x22, high fill ~0.78)
    if 16.0 <= dx <= 20.5 and 11.5 <= dy <= 15.5 and 18.0 <= dz <= 23.0:
        if fill < 0.60 or (g.segment is not None and g.segment >= 15):
            # Shoulder Pauldron
            _anchor_poly(
                m,
                g,
                PLATE,
                1,
                +1,
                _poly_chamfer_rect(lz + 1.4, hz - 1.4, lx + 1.2, hx - 1.2, 1.8, 2.0),
                out=0.68,
                embed=0.48,
                bevel=0.14,
                label="pauldron_top",
            )
            _anchor_box(
                m,
                g,
                IVORY,
                1,
                +1,
                lz + 2.4,
                hz - 2.4,
                hx - 5.2,
                hx - 2.6,
                out=0.86,
                embed=0.36,
                bevel=0.08,
                label="pauldron_chevron",
            )
            _anchor_box(
                m,
                g,
                ALLOY,
                1,
                +1,
                cz - 2.2,
                cz + 2.2,
                lx + 2.0,
                hx - 2.0,
                out=0.92,
                embed=0.40,
                bevel=0.08,
                label="pauldron_ridge",
            )
            _louver_vent(
                m,
                g,
                2,
                +1,
                lx + 2.5,
                hx - 2.5,
                ly + 2.5,
                hy - 2.5,
                slats=3,
                along="b",
                out=0.56,
                frame_mat=GRAPHITE,
                slat_mat=STEEL,
                min_cov=0.45,
            )
            _anchor_box(
                m,
                g,
                SLATE,
                0,
                +1,
                ly + 1.8,
                hy - 1.8,
                lz + 2.2,
                hz - 2.2,
                out=0.58,
                embed=0.45,
                bevel=0.10,
                cut=1.2,
                min_cov=0.45,
                label="pauldron_front",
            )
            return
        # Heavy Shin / Greave (20x14x22)
        _anchor_poly(
            m,
            g,
            PLATE,
            0,
            +1,
            _poly_chamfer_rect(ly + 1.2, hy - 1.2, lz + 1.6, hz - 1.6, 1.6, 2.4),
            out=0.72,
            embed=0.50,
            bevel=0.14,
            label="cmd_greave",
        )
        _anchor_box(
            m,
            g,
            IVORY,
            0,
            +1,
            cy - 1.6,
            cy + 1.6,
            lz + 3.4,
            hz - 3.4,
            out=0.88,
            embed=0.36,
            bevel=0.06,
            label="greave_chevron",
        )
        _anchor_tube_on_face(m, g, ALLOY, 2, +1, lx + 2.2, cy, hx - 2.2, cy, r=0.65, lift=0.48)
        _louver_vent(
            m,
            g,
            0,
            -1,
            ly + 1.8,
            hy - 1.8,
            lz + 3.0,
            hz - 3.0,
            slats=2,
            along="a",
            out=0.54,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
        )
        _anchor_box(
            m,
            g,
            SLATE,
            2,
            -1,
            lx + 2.4,
            hx - 2.4,
            ly + 2.0,
            hy - 2.0,
            out=0.52,
            embed=0.45,
            bevel=0.10,
            cut=1.2,
            label="shin_side",
        )
        return

    # Heavy Knee (20x20x20)
    if dx >= 19.0 and dy >= 18.0 and dz >= 19.0:
        _anchor_poly(
            m,
            g,
            PLATE,
            0,
            +1,
            _poly_shield_b(ly + 2.0, hy - 2.0, lz + 2.2, hz - 2.2, cz, 2.8),
            out=0.76,
            embed=0.52,
            bevel=0.16,
            label="cmd_kneecap",
        )
        _safe_cyl(
            m,
            STEEL,
            2,
            lz - 0.72,
            hz + 0.72,
            cx,
            cy,
            min(dx, dy) * 0.34,
            sides=14,
            bevel=0.10,
            label="knee_drum",
        )
        _safe_cyl(
            m,
            COPPER,
            2,
            lz - 0.85,
            lz + 0.35,
            cx,
            cy,
            min(dx, dy) * 0.22,
            sides=12,
            label="knee_trim_l",
        )
        _safe_cyl(
            m,
            COPPER,
            2,
            hz - 0.35,
            hz + 0.85,
            cx,
            cy,
            min(dx, dy) * 0.22,
            sides=12,
            label="knee_trim_r",
        )
        return

    # Heavy Thigh (18x18x22)
    if dx >= 16.0 and dy >= 16.0 and dz >= 20.0:
        _anchor_poly(
            m,
            g,
            PLATE,
            0,
            +1,
            _poly_chamfer_rect(ly + 1.8, hy - 1.8, lz + 2.0, hz - 2.0, 2.0, 2.4),
            out=0.72,
            embed=0.50,
            bevel=0.14,
            label="cmd_thigh_f",
        )
        _anchor_box(
            m,
            g,
            IVORY,
            0,
            +1,
            hy - 5.2,
            hy - 3.2,
            lz + 3.6,
            hz - 3.6,
            out=0.88,
            embed=0.35,
            bevel=0.06,
            label="thigh_stripe",
        )
        for side in (-1, 1):
            _anchor_box(
                m,
                g,
                SLATE,
                2,
                side,
                lx + 2.0,
                hx - 2.0,
                ly + 2.0,
                hy - 2.0,
                out=0.60,
                embed=0.48,
                bevel=0.12,
                cut=1.5,
                label="thigh_side",
            )
        _anchor_tube_on_face(m, g, STEEL, 0, -1, ly + 2.5, cz, hy - 2.5, cz, r=0.85, lift=0.52)
        return

    # Heavy Ankle (14x14x14) vs Heavy Elbow (12x12x12)
    is_elbow = max(dx, dy, dz) <= 13.0
    _safe_cyl(
        m,
        STEEL,
        2,
        lz - 0.60,
        hz + 0.60,
        cx,
        cy,
        max(1.0, min(dx, dy) * 0.35),
        sides=12,
        bevel=0.08,
        label="joint_drum",
    )
    _anchor_box(
        m,
        g,
        PLATE if is_elbow else SLATE,
        0,
        +1,
        ly + 1.5,
        hy - 1.5,
        lz + 1.5,
        hz - 1.5,
        out=0.60,
        embed=0.45,
        bevel=0.10,
        cut=1.2,
        label="joint_guard",
    )
    if is_elbow:
        _safe_cyl(
            m,
            COPPER,
            2,
            lz - 0.72,
            lz + 0.30,
            cx,
            cy,
            max(0.8, min(dx, dy) * 0.22),
            sides=10,
            label="elbow_ring",
        )
    else:
        _anchor_box(
            m,
            g,
            GRAPHITE,
            0,
            -1,
            ly + 1.5,
            hy - 1.5,
            lz + 1.5,
            hz - 1.5,
            out=0.52,
            embed=0.42,
            bevel=0.08,
            label="ankle_guard",
        )


def _build_commander(m, g):
    if g.segment is None:
        _commander_hull(m, g)
    elif g.segment == 255:
        _commander_turret(m, g)
    else:
        _commander_segment(m, g)


# ============================================================================
# UNIT 5: RAZLOMT3 (Heavy T3 Quad-Sponson Hammerhead Siege Tank, mm=300)
# ============================================================================


def _razlom_hull(m, g):
    lx, ly, lz, hx, hy, hz, dx, dy, dz = _bbox(g)
    cx, _cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # --- 1. FOUR HEAVY CORNER TRACK / DRIVE SPONSONS (H-FRAME CORNERS) ---
    # Quadrants: front/rear X in [0.00..0.33] & [0.67..1.00], left/right Z in [0.00..0.24] & [0.76..1.00]
    for is_front, (tx0, tx1) in ((False, (0.01, 0.33)), (True, (0.67, 0.99))):
        sx0, sx1 = _fx(g, tx0), _fx(g, tx1)
        x_sign = +1 if is_front else -1
        for side, (tz0, tz1) in ((-1, (0.01, 0.23)), (+1, (0.77, 0.99))):
            sz0, sz1 = _fz(g, tz0), _fz(g, tz1)
            reg = _find_occupied_region(g, 1, +1, sz0, sz1, sx0, sx1, step=1.2)
            if reg is None:
                continue
            oz0, oz1, ox0, ox1, _, _, _ = reg
            if (oz1 - oz0) < 2.5 or (ox1 - ox0) < 3.5:
                continue
            # Top sloped armored track fender
            _anchor_poly(
                m,
                g,
                PLATE,
                1,
                +1,
                _poly_chamfer_rect(oz0 + 0.4, oz1 - 0.4, ox0 + 0.5, ox1 - 0.5, 1.0, 1.2),
                out=0.62,
                embed=0.48,
                bevel=0.12,
                min_cov=0.50,
                label="sponson_fender",
            )
            # Outer lateral armored track skirt + bolted stiffener strip
            _anchor_box(
                m,
                g,
                PLATE,
                2,
                side,
                ox0 + 0.6,
                ox1 - 0.6,
                _fy(g, 0.42),
                _fy(g, 0.88),
                out=0.60,
                embed=0.45,
                bevel=0.10,
                cut=0.8,
                min_cov=0.45,
                label="track_skirt",
            )
            _anchor_box(
                m,
                g,
                SLATE,
                2,
                side,
                ox0 + 1.2,
                ox1 - 1.2,
                _fy(g, 0.62),
                _fy(g, 0.78),
                out=0.76,
                embed=0.35,
                bevel=0.06,
                min_cov=0.45,
                label="skirt_rib",
            )
            # Twin recessed lower track roadwheel / drive-sprocket drums along outer flank
            for rf in (0.28, 0.72):
                rx = ox0 + rf * (ox1 - ox0)
                r_w = min(1.85, dy * 0.22)
                wheel = _anchor_cyl(
                    m,
                    g,
                    RUBBER,
                    2,
                    side,
                    rx,
                    _fy(g, 0.28),
                    r_w,
                    out=0.54,
                    embed=0.45,
                    sides=10,
                    bevel=0.06,
                    min_cov=0.40,
                    label="roadwheel",
                )
                if wheel is not None:
                    wlo, whi, _ = wheel
                    if side > 0:
                        _safe_cyl(
                            m,
                            STEEL,
                            2,
                            whi - 0.20,
                            whi + 0.14,
                            rx,
                            _fy(g, 0.28),
                            r_w * 0.52,
                            sides=8,
                            label="wheel_hub",
                        )
                    else:
                        _safe_cyl(
                            m,
                            STEEL,
                            2,
                            wlo - 0.14,
                            wlo + 0.20,
                            rx,
                            _fy(g, 0.28),
                            r_w * 0.52,
                            sides=8,
                            label="wheel_hub",
                        )
            # Outward end-cap bumper ram (front +X gets steel wedge; rear -X gets slate guard) + clearance marker
            _anchor_box(
                m,
                g,
                STEEL if is_front else SLATE,
                0,
                x_sign,
                _fy(g, 0.22),
                _fy(g, 0.76),
                oz0 + 0.8,
                oz1 - 0.8,
                out=0.68,
                embed=0.48,
                bevel=0.10,
                cut=0.7,
                min_cov=0.45,
                label="sponson_bumper",
            )
            _anchor_box(
                m,
                g,
                ORANGE,
                1,
                +1,
                (oz0 + 0.8 if side < 0 else oz1 - 2.4),
                (oz0 + 2.4 if side < 0 else oz1 - 0.8),
                (ox1 - 2.4 if is_front else ox0 + 0.8),
                (ox1 - 0.8 if is_front else ox0 + 2.4),
                out=0.78,
                embed=0.35,
                bevel=0.05,
                min_cov=0.45,
                label="clearance_lamp",
            )

    # --- 2. CENTRAL ARMORED BRIDGE CHASSIS ---
    # Top turret raceway ring centered on hull deck
    _anchor_cyl(
        m,
        g,
        STEEL,
        1,
        +1,
        cz,
        cx,
        min(dx * 0.30, dz * 0.24),
        out=0.52,
        embed=0.52,
        sides=16,
        bevel=0.10,
        label="turret_raceway",
    )
    _anchor_cyl(
        m,
        g,
        GRAPHITE,
        1,
        +1,
        cz,
        cx,
        min(dx * 0.24, dz * 0.19),
        out=0.66,
        embed=0.45,
        sides=16,
        bevel=0.08,
        label="raceway_inner",
    )

    # Forward (+X) armored prow glacis, driver periscope & twin shock ribs
    _anchor_poly(
        m,
        g,
        PLATE,
        1,
        +1,
        _poly_taper_b(
            _fz(g, 0.28), _fz(g, 0.72), _fx(g, 0.72), _fx(g, 0.94), inset_b0=1.2, inset_b1=2.6
        ),
        out=0.62,
        embed=0.48,
        bevel=0.14,
        min_cov=0.50,
        label="front_glacis",
    )
    _anchor_box(
        m,
        g,
        STEEL,
        0,
        +1,
        _fy(g, 0.18),
        _fy(g, 0.78),
        _fz(g, 0.30),
        _fz(g, 0.70),
        out=0.66,
        embed=0.48,
        bevel=0.12,
        cut=0.9,
        min_cov=0.45,
        label="dozer_prow",
    )
    _visor_pod(
        m,
        g,
        0,
        +1,
        _fy(g, 0.44),
        _fy(g, 0.74),
        cz - 4.2,
        cz + 4.2,
        out=0.80,
        hood_mat=GRAPHITE,
        lens_mat=OPTIC,
        brow_mat=PLATE,
        lenses=1,
        min_cov=0.45,
    )
    for side in (-1, 1):
        zc = cz + side * dz * 0.14
        _anchor_box(
            m,
            g,
            ALLOY,
            0,
            +1,
            _fy(g, 0.46),
            _fy(g, 0.68),
            zc - 1.4,
            zc + 1.4,
            out=0.82,
            embed=0.42,
            bevel=0.06,
            min_cov=0.45,
            label="headlamp_pod",
        )
        _anchor_box(
            m,
            g,
            GLASS,
            0,
            +1,
            _fy(g, 0.50),
            _fy(g, 0.64),
            zc - 0.9,
            zc + 0.9,
            out=0.94,
            embed=0.30,
            bevel=0.04,
            min_cov=0.45,
            label="headlamp_lens",
        )

    # Recessed central lateral bay walls (inside the open H-frame gap at t_x 0.36..0.64!)
    for side in (-1, 1):
        _louver_vent(
            m,
            g,
            2,
            side,
            _fx(g, 0.38),
            _fx(g, 0.62),
            _fy(g, 0.24),
            _fy(g, 0.78),
            slats=3,
            along="b",
            out=0.52,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            min_cov=0.50,
        )
        _anchor_tube_on_face(
            m,
            g,
            COPPER,
            2,
            side,
            _fx(g, 0.37),
            _fy(g, 0.82),
            _fx(g, 0.63),
            _fy(g, 0.82),
            r=0.42,
            lift=0.55,
        )

    # Rear (-X) heavy engine deck: twin dorsal radiator louvers, twin exhaust stacks & core vent
    for side in (-1, 1):
        za = cz + side * dz * 0.08
        zb = cz + side * dz * 0.26
        _louver_vent(
            m,
            g,
            1,
            +1,
            min(za, zb),
            max(za, zb),
            _fx(g, 0.10),
            _fx(g, 0.28),
            slats=3,
            along="b",
            out=0.54,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            min_cov=0.45,
        )
        zc = cz + side * dz * 0.14
        ex = _anchor_cyl(
            m,
            g,
            GRAPHITE,
            0,
            -1,
            _fy(g, 0.52),
            zc,
            1.85,
            out=0.72,
            embed=0.48,
            sides=10,
            bevel=0.08,
            min_cov=0.45,
            label="exhaust_stack",
        )
        if ex is not None:
            slo, _, _ = ex
            _safe_cyl(
                m,
                CORE,
                0,
                slo - 0.12,
                slo + 0.28,
                _fy(g, 0.52),
                zc,
                1.05,
                sides=8,
                label="exhaust_glow",
            )
    _anchor_box(
        m,
        g,
        SLATE,
        0,
        -1,
        _fy(g, 0.18),
        _fy(g, 0.42),
        _fz(g, 0.32),
        _fz(g, 0.68),
        out=0.62,
        embed=0.45,
        bevel=0.10,
        min_cov=0.45,
        label="rear_bumper",
    )


def _razlom_turret(m, g):
    lx, ly, lz, hx, hy, hz, dx, dy, dz = _bbox(g)
    cx, cy, cz = 0.5 * (lx + hx), 0.5 * (ly + hy), 0.5 * (lz + hz)

    # Base traverse bearing ring anchored to turret underside
    _anchor_cyl(
        m,
        g,
        STEEL,
        1,
        -1,
        cz,
        cx,
        min(dx * 0.36, dz * 0.20),
        out=0.48,
        embed=0.55,
        sides=16,
        bevel=0.08,
        label="turret_base",
    )

    # --- 1. CENTRAL RIFT-CORE COMMAND CITADEL (t_z 0.33..0.67) ---
    # Heavy sloped front glacis shield facing +X
    _anchor_poly(
        m,
        g,
        PLATE,
        0,
        +1,
        _poly_chamfer_rect(_fy(g, 0.16), _fy(g, 0.86), _fz(g, 0.34), _fz(g, 0.66), 1.4, 2.0),
        out=0.74,
        embed=0.52,
        bevel=0.14,
        min_cov=0.50,
        label="citadel_glacis",
    )
    # Wide central tactical command optic deck & rangefinder display
    _visor_pod(
        m,
        g,
        0,
        +1,
        _fy(g, 0.52),
        _fy(g, 0.80),
        cz - dz * 0.11,
        cz + dz * 0.11,
        out=0.84,
        hood_mat=GRAPHITE,
        lens_mat=OPTIC,
        brow_mat=ALLOY,
        lenses=2,
        min_cov=0.50,
    )
    _anchor_box(
        m,
        g,
        DISPLAY,
        0,
        +1,
        _fy(g, 0.34),
        _fy(g, 0.46),
        cz - dz * 0.08,
        cz + dz * 0.08,
        out=0.84,
        embed=0.38,
        bevel=0.05,
        min_cov=0.50,
        label="citadel_display",
    )

    # Central dorsal Seismic / Rift Reactor Core (nested octagonal/cylindrical containment rings!)
    r_outer = min(dx * 0.34, dz * 0.14)
    c_base = _anchor_cyl(
        m,
        g,
        SLATE,
        1,
        +1,
        cz,
        cx,
        r_outer,
        out=0.58,
        embed=0.50,
        sides=8,
        bevel=0.10,
        min_cov=0.55,
        label="rift_housing",
    )
    if c_base is not None:
        _, chi, _ = c_base
        _safe_cyl(
            m,
            STEEL,
            1,
            chi - 0.18,
            chi + 0.18,
            cz,
            cx,
            r_outer * 0.78,
            sides=12,
            bevel=0.06,
            label="rift_collar",
        )
        _safe_cyl(
            m, CORE, 1, chi - 0.05, chi + 0.28, cz, cx, r_outer * 0.50, sides=12, label="rift_core"
        )
        _safe_cyl(
            m,
            ENERGY,
            1,
            chi + 0.08,
            chi + 0.38,
            cz,
            cx,
            r_outer * 0.28,
            sides=10,
            label="rift_crystal",
        )
        # 4 radial containment clamps framing the glowing rift core
        for side_x in (-1, 1):
            _safe_box(
                m,
                ALLOY,
                cx + side_x * r_outer * 0.56 - 0.8,
                chi - 0.10,
                cz - 1.2,
                cx + side_x * r_outer * 0.56 + 0.8,
                chi + 0.36,
                cz + 1.2,
                bevel=0.06,
                label="core_clamp",
            )

    # Twin heavy copper power-feed busbar conduits sweeping laterally from central core to BOTH hammerhead pods!
    for side in (-1, 1):
        for tx in (0.42, 0.62):
            _anchor_tube_on_face(
                m,
                g,
                COPPER,
                1,
                +1,
                cz + side * dz * 0.13,
                _fx(g, tx),
                cz + side * dz * 0.32,
                _fx(g, tx),
                r=0.48,
                lift=0.56,
            )

    # Central rear bustle (-X): twin recoil shock cylinders, radiator louver & seismic sensor stubs
    for side in (-1, 1):
        zc = cz + side * dz * 0.12
        _anchor_cyl(
            m,
            g,
            STEEL,
            0,
            -1,
            _fy(g, 0.56),
            zc,
            1.8,
            out=0.72,
            embed=0.50,
            sides=10,
            bevel=0.08,
            min_cov=0.45,
            label="recoil_drum",
        )
        _anchor_box(
            m,
            g,
            ALLOY,
            1,
            +1,
            zc - 0.6,
            zc + 0.6,
            _fx(g, 0.14),
            _fx(g, 0.28),
            out=0.98,
            embed=0.42,
            bevel=0.06,
            min_cov=0.45,
            label="seismic_mast",
        )
    _louver_vent(
        m,
        g,
        0,
        -1,
        _fy(g, 0.20),
        _fy(g, 0.78),
        cz - dz * 0.08,
        cz + dz * 0.08,
        slats=3,
        along="a",
        out=0.56,
        frame_mat=GRAPHITE,
        slat_mat=STEEL,
        min_cov=0.45,
    )

    # --- 2. LEFT & RIGHT MASSIVE HAMMERHEAD SIEGE EMITTER PODS (t_z 0.02..0.30 & 0.70..0.98) ---
    for side in (-1, 1):
        za = cz + side * dz * 0.20
        zb = cz + side * dz * 0.48
        pz0, pz1 = min(za, zb), max(za, zb)
        pzc = 0.5 * (pz0 + pz1)
        pzw = pz1 - pz0

        # Dorsal pod roof: stepped reactive armor slabs + dorsal heat-sink slats + access hatch
        _anchor_poly(
            m,
            g,
            PLATE,
            1,
            +1,
            _poly_chamfer_rect(pz0 + 0.6, pz1 - 0.6, _fx(g, 0.46), _fx(g, 0.92), 1.4, 1.4),
            out=0.66,
            embed=0.48,
            bevel=0.14,
            min_cov=0.50,
            label="pod_roof_f",
        )
        _louver_vent(
            m,
            g,
            1,
            +1,
            pz0 + 1.4,
            pz1 - 1.4,
            _fx(g, 0.14),
            _fx(g, 0.42),
            slats=3,
            along="b",
            out=0.56,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            min_cov=0.50,
        )
        _anchor_cyl(
            m,
            g,
            SLATE,
            1,
            +1,
            pzc,
            _fx(g, 0.68),
            min(2.4, pzw * 0.22),
            out=0.80,
            embed=0.40,
            sides=10,
            bevel=0.08,
            min_cov=0.50,
            label="pod_hatch",
        )

        # FORWARD (+X) MASSIVE BROADSIDE SIEGE RIFT-EMITTER ASSEMBLY
        # Upper and lower armored cowling jaws framing a deeply recessed glowing plasma/rift aperture
        _anchor_box(
            m,
            g,
            PLATE,
            0,
            +1,
            _fy(g, 0.68),
            _fy(g, 0.92),
            pz0 + 0.6,
            pz1 - 0.6,
            out=0.78,
            embed=0.50,
            bevel=0.12,
            cut=0.8,
            min_cov=0.50,
            label="emitter_jaw_hi",
        )
        _anchor_box(
            m,
            g,
            PLATE,
            0,
            +1,
            _fy(g, 0.10),
            _fy(g, 0.34),
            pz0 + 0.6,
            pz1 - 0.6,
            out=0.78,
            embed=0.50,
            bevel=0.12,
            cut=0.8,
            min_cov=0.50,
            label="emitter_jaw_lo",
        )
        # Dark recessed emitter bay housing
        bay = _anchor_box(
            m,
            g,
            GRAPHITE,
            0,
            +1,
            _fy(g, 0.34),
            _fy(g, 0.68),
            pz0 + 1.0,
            pz1 - 1.0,
            out=0.52,
            embed=0.48,
            bevel=0.08,
            min_cov=0.50,
            label="emitter_bay",
        )
        if bay is not None:
            _, bhi, _ = bay
            # Stepped focusing muzzle cylinder + copper induction collar + glowing energy emitter core
            r_em = min(2.3, dy * 0.18, pzw * 0.22)
            _safe_cyl(
                m,
                STEEL,
                0,
                bhi - 0.35,
                bhi + 0.32,
                cy,
                pzc,
                r_em,
                sides=12,
                bevel=0.08,
                label="rift_muzzle",
            )
            _safe_cyl(
                m,
                COPPER,
                0,
                bhi - 0.18,
                bhi + 0.16,
                cy,
                pzc,
                r_em * 1.15,
                sides=12,
                label="rift_coil",
            )
            _safe_cyl(
                m,
                ENERGY,
                0,
                bhi + 0.08,
                bhi + 0.42,
                cy,
                pzc,
                r_em * 0.58,
                sides=10,
                label="rift_emitter",
            )
            # Twin vertical copper accelerator rails flanking the emitter cylinder inside the bay
            for d_side in (-1, 1):
                rz = pzc + d_side * (pzw * 0.32)
                _safe_box(
                    m,
                    ALLOY,
                    bhi - 0.20,
                    _fy(g, 0.38),
                    rz - 0.55,
                    bhi + 0.26,
                    _fy(g, 0.64),
                    rz + 0.55,
                    bevel=0.05,
                    label="accel_vane",
                )

        # OUTER LATERAL BLAST SHIELD (at Z~4 and Z~44)
        _anchor_poly(
            m,
            g,
            PLATE,
            2,
            side,
            _poly_chamfer_rect(_fx(g, 0.14), _fx(g, 0.88), _fy(g, 0.16), _fy(g, 0.86), 1.8, 1.4),
            out=0.68,
            embed=0.50,
            bevel=0.14,
            min_cov=0.50,
            label="blast_shield",
        )
        _louver_vent(
            m,
            g,
            2,
            side,
            _fx(g, 0.24),
            _fx(g, 0.64),
            _fy(g, 0.30),
            _fy(g, 0.70),
            slats=3,
            along="b",
            out=0.78,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            min_cov=0.50,
        )
        _anchor_tube_on_face(
            m,
            g,
            ALLOY,
            2,
            side,
            _fx(g, 0.22),
            _fy(g, 0.80),
            _fx(g, 0.78),
            _fy(g, 0.80),
            r=0.38,
            lift=0.80,
        )
        _anchor_box(
            m,
            g,
            ORANGE,
            2,
            side,
            _fx(g, 0.72),
            _fx(g, 0.84),
            _fy(g, 0.42),
            _fy(g, 0.58),
            out=0.84,
            embed=0.36,
            bevel=0.05,
            min_cov=0.50,
            label="pod_beacon",
        )

        # REAR (-X) POD EXHAUST & VENTRAL CANTILEVER STIFFENING RIBS
        _anchor_box(
            m,
            g,
            SLATE,
            0,
            -1,
            _fy(g, 0.20),
            _fy(g, 0.80),
            pz0 + 1.0,
            pz1 - 1.0,
            out=0.58,
            embed=0.46,
            bevel=0.10,
            cut=1.0,
            min_cov=0.45,
            label="pod_rear",
        )
        _anchor_box(
            m,
            g,
            CORE,
            0,
            -1,
            _fy(g, 0.38),
            _fy(g, 0.62),
            pzc - 2.2,
            pzc + 2.2,
            out=0.72,
            embed=0.35,
            bevel=0.05,
            min_cov=0.45,
            label="pod_exhaust",
        )
        _anchor_box(
            m,
            g,
            SLATE,
            1,
            -1,
            pz0 + 1.2,
            pz1 - 1.2,
            _fx(g, 0.26),
            _fx(g, 0.78),
            out=0.52,
            embed=0.46,
            bevel=0.10,
            min_cov=0.45,
            label="pod_underspar",
        )


def _build_razlom_t3(m, g):
    if g.segment is None:
        _razlom_hull(m, g)
    elif g.segment == 255:
        _razlom_turret(m, g)


# ============================================================================
# ENTRY POINT
# ============================================================================

_BUILDERS = {
    "Strider": _build_strider,
    "Spider": _build_spider,
    "Walker04": _build_walker04,
    "Commander": _build_commander,
    "RazlomT3": _build_razlom_t3,
}


def build(m, kind, g):
    fn = _BUILDERS.get(kind)
    if fn is None or not g.cells:
        return
    _lx, _ly, _lz, _hx, _hy, _hz, dx, dy, dz = _bbox(g)
    if dx <= 0 or dy <= 0 or dz <= 0:
        return
    fn(m, g)
    return
