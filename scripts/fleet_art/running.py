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


def _median(vals):
    s = sorted(vals)
    n = len(s)
    mid = n // 2
    if n % 2 == 1:
        return float(s[mid])
    return 0.5 * (s[mid - 1] + s[mid])


def _mirror_z(cz, z0, z1):
    a = 2.0 * cz - z1
    b = 2.0 * cz - z0
    return (a, b) if a <= b else (b, a)


def _safe_box(m, mat, lo, hi, bevel=0.0, cut=0.0, axis=1, label="panel"):
    x0, y0, z0 = float(lo[0]), float(lo[1]), float(lo[2])
    x1, y1, z1 = float(hi[0]), float(hi[1]), float(hi[2])
    dx, dy, dz = x1 - x0, y1 - y0, z1 - z0
    if dx < 0.04 or dy < 0.04 or dz < 0.04:
        return False
    if axis == 0:
        w = min(dy, dz)
    elif axis == 1:
        w = min(dz, dx)
    else:
        w = min(dx, dy)
    c = min(float(cut), 0.34 * w) if cut > 0.0 else 0.0
    if c < 0.02:
        c = 0.0
    b = min(float(bevel), 0.20 * min(dx, dy, dz)) if bevel > 0.0 else 0.0
    if c > 0.0:
        rem = w - 2.0 * c
        b = min(b, 0.22 * max(0.0, rem))
    if b < 0.01:
        b = 0.0
    m.box(mat, (x0, y0, z0), (x1, y1, z1), bevel=b, cut=c, axis=axis, label=label)
    return True


def _clean_convex_outline(outline):
    pts = []
    for p in outline:
        a, b = float(p[0]), float(p[1])
        if not pts or math.hypot(a - pts[-1][0], b - pts[-1][1]) > 1e-3:
            pts.append((a, b))
    if len(pts) >= 2 and math.hypot(pts[0][0] - pts[-1][0], pts[0][1] - pts[-1][1]) <= 1e-3:
        pts.pop()
    if len(pts) < 3:
        return None
    area2 = 0.0
    n = len(pts)
    for i in range(n):
        x0, y0 = pts[i]
        x1, y1 = pts[(i + 1) % n]
        area2 += x0 * y1 - x1 * y0
    if abs(area2) < 1e-3:
        return None
    if area2 < 0.0:
        pts.reverse()
    min_edge = 1e9
    for i in range(n):
        p0 = pts[(i - 1) % n]
        p1 = pts[i]
        p2 = pts[(i + 1) % n]
        e1x, e1y = p1[0] - p0[0], p1[1] - p0[1]
        e2x, e2y = p2[0] - p1[0], p2[1] - p1[1]
        cross = e1x * e2y - e1y * e2x
        if cross <= 1e-4:
            return None
        el = math.hypot(e2x, e2y)
        min_edge = min(min_edge, el)
    if min_edge < 0.03:
        return None
    return pts, min_edge


def _safe_extrusion(m, mat, axis, low, high, outline, bevel=0.0, label="panel"):
    low_f, high_f = float(low), float(high)
    span = high_f - low_f
    if span < 0.04:
        return False
    res = _clean_convex_outline(outline)
    if res is None:
        return False
    pts, min_edge = res
    b = min(float(bevel), 0.16 * min(span, min_edge)) if bevel > 0.0 else 0.0
    if b < 0.01:
        b = 0.0
    m.extrusion(mat, axis, low_f, high_f, pts, bevel=b, label=label)
    return True


def _safe_cylinder(m, mat, axis, lo, hi, a, b, r, sides=12, bevel=0.0, label="rotor"):
    lo_f, hi_f, r_f = float(lo), float(hi), float(r)
    span = hi_f - lo_f
    if span < 0.04 or r_f < 0.04:
        return False
    bv = min(float(bevel), 0.20 * min(span, r_f)) if bevel > 0.0 else 0.0
    if bv < 0.01:
        bv = 0.0
    m.cylinder(
        mat, axis, lo_f, hi_f, float(a), float(b), r_f, sides=int(sides), bevel=bv, label=label
    )
    return True


def _safe_tube(m, mat, p, q, radius, sides=8):
    px, py, pz = float(p[0]), float(p[1]), float(p[2])
    qx, qy, qz = float(q[0]), float(q[1]), float(q[2])
    dist = math.sqrt((qx - px) ** 2 + (qy - py) ** 2 + (qz - pz) ** 2)
    r_f = float(radius)
    if dist < 0.08 or r_f < 0.04:
        return False
    m.tube(mat, (px, py, pz), (qx, qy, qz), r_f, sides=int(sides))
    return True


def _grid_samples(a0, a1, n):
    if n <= 1 or a1 - a0 < 1e-4:
        return [0.5 * (a0 + a1)]
    pad = min(0.08 * (a1 - a0), 0.25)
    s0 = a0 + pad
    s1 = a1 - pad
    if s1 <= s0:
        return [0.5 * (a0 + a1)]
    step = (s1 - s0) / float(n - 1)
    return [s0 + i * step for i in range(n)]


def _sample_top(g, x0, x1, z0, z1, nx=4, nz=4):
    xs = _grid_samples(x0, x1, nx)
    zs = _grid_samples(z0, z1, nz)
    vals = []
    total = len(xs) * len(zs)
    for x in xs:
        for z in zs:
            v = g.top(x, z)
            if v is not None:
                vals.append(float(v))
    if not vals:
        return None
    return min(vals), max(vals), _median(vals), float(len(vals)) / float(total)


def _sample_edge(g, axis, sign, a0, a1, b0, b1, na=4, nb=4):
    sa = _grid_samples(a0, a1, na)
    sb = _grid_samples(b0, b1, nb)
    vals = []
    total = len(sa) * len(sb)
    for a in sa:
        for b in sb:
            v = g.edge(axis, sign, a, b)
            if v is not None:
                vals.append(float(v))
    if not vals:
        return None
    return min(vals), max(vals), _median(vals), float(len(vals)) / float(total)


def _top_plate(
    m,
    g,
    mat,
    x0,
    x1,
    z0,
    z1,
    thick=0.40,
    embed=0.16,
    bevel=0.07,
    cut=0.0,
    max_step=1.5,
    min_cov=0.72,
    label="armor_plate",
):
    if x1 - x0 < 0.12 or z1 - z0 < 0.12:
        return None
    st = _sample_top(g, x0, x1, z0, z1, nx=4, nz=4)
    if st is None:
        return None
    y_min, y_max, y_med, cov = st
    if cov < min_cov or (y_max - y_min) > max_step:
        return None
    y_lo = y_min - embed
    y_hi = min(y_max + thick, y_med + min(1.06, thick + 0.45))
    if y_hi <= y_max + 0.08:
        y_hi = y_max + min(thick, 0.36)
    if y_hi - y_lo < 0.12:
        return None
    if _safe_box(m, mat, (x0, y_lo, z0), (x1, y_hi, z1), bevel=bevel, cut=cut, axis=1, label=label):
        return y_hi, y_med
    return None


def _top_chevron(
    m,
    g,
    mat,
    pts_zx,
    thick=0.42,
    embed=0.18,
    bevel=0.06,
    max_step=1.6,
    min_cov=0.72,
    label="chevron_plate",
):
    res = _clean_convex_outline(pts_zx)
    if res is None:
        return None
    pts, _ = res
    cz = sum(p[0] for p in pts) / float(len(pts))
    cx = sum(p[1] for p in pts) / float(len(pts))
    probes = [(cz, cx)]
    for pz, px in pts:
        probes.append((0.82 * pz + 0.18 * cz, 0.82 * px + 0.18 * cx))
        probes.append((0.45 * pz + 0.55 * cz, 0.45 * px + 0.55 * cx))
    vals = []
    for pz, px in probes:
        v = g.top(px, pz)
        if v is not None:
            vals.append(float(v))
    if not vals:
        return None
    cov = float(len(vals)) / float(len(probes))
    y_min, y_max, y_med = min(vals), max(vals), _median(vals)
    if cov < min_cov or (y_max - y_min) > max_step:
        return None
    y_lo = y_min - embed
    y_hi = min(y_max + thick, y_med + min(1.06, thick + 0.45))
    if y_hi <= y_max + 0.08:
        y_hi = y_max + min(thick, 0.36)
    if _safe_extrusion(m, mat, 1, y_lo, y_hi, pts, bevel=bevel, label=label):
        return y_hi, y_med
    return None


def _side_plate(
    m,
    g,
    mat,
    sign_z,
    x0,
    x1,
    y0,
    y1,
    thick=0.40,
    embed=0.16,
    bevel=0.07,
    cut=0.0,
    max_step=1.6,
    min_cov=0.68,
    label="side_armor",
):
    if x1 - x0 < 0.12 or y1 - y0 < 0.12:
        return None
    st = _sample_edge(g, 2, sign_z, x0, x1, y0, y1, na=4, nb=4)
    if st is None:
        return None
    s_min, s_max, s_med, cov = st
    if cov < min_cov or (s_max - s_min) > max_step:
        return None
    if sign_z > 0:
        z_lo = s_min - embed
        z_hi = min(s_max + thick, s_med + min(1.06, thick + 0.45))
        if z_hi <= s_max + 0.08:
            z_hi = s_max + min(thick, 0.36)
        surf = z_hi
    else:
        z_hi = s_max + embed
        z_lo = max(s_min - thick, s_med - min(1.06, thick + 0.45))
        if z_lo >= s_min - 0.08:
            z_lo = s_min - min(thick, 0.36)
        surf = z_lo
    if _safe_box(m, mat, (x0, y0, z_lo), (x1, y1, z_hi), bevel=bevel, cut=cut, axis=2, label=label):
        return surf, s_med
    return None


def _side_chevron(
    m,
    g,
    mat,
    sign_z,
    pts_xy,
    thick=0.42,
    embed=0.18,
    bevel=0.06,
    max_step=1.6,
    min_cov=0.68,
    label="side_facet",
):
    res = _clean_convex_outline(pts_xy)
    if res is None:
        return None
    pts, _ = res
    cx = sum(p[0] for p in pts) / float(len(pts))
    cy = sum(p[1] for p in pts) / float(len(pts))
    probes = [(cx, cy)]
    for px, py in pts:
        probes.append((0.82 * px + 0.18 * cx, 0.82 * py + 0.18 * cy))
        probes.append((0.45 * px + 0.55 * cx, 0.45 * py + 0.55 * cy))
    vals = []
    for px, py in probes:
        v = g.edge(2, sign_z, px, py)
        if v is not None:
            vals.append(float(v))
    if not vals:
        return None
    cov = float(len(vals)) / float(len(probes))
    s_min, s_max, s_med = min(vals), max(vals), _median(vals)
    if cov < min_cov or (s_max - s_min) > max_step:
        return None
    if sign_z > 0:
        z_lo = s_min - embed
        z_hi = min(s_max + thick, s_med + min(1.06, thick + 0.45))
        if z_hi <= s_max + 0.08:
            z_hi = s_max + min(thick, 0.36)
        surf = z_hi
    else:
        z_hi = s_max + embed
        z_lo = max(s_min - thick, s_med - min(1.06, thick + 0.45))
        if z_lo >= s_min - 0.08:
            z_lo = s_min - min(thick, 0.36)
        surf = z_lo
    if _safe_extrusion(m, mat, 2, z_lo, z_hi, pts, bevel=bevel, label=label):
        return surf, s_med
    return None


def _front_plate(
    m,
    g,
    mat,
    sign_x,
    y0,
    y1,
    z0,
    z1,
    thick=0.40,
    embed=0.16,
    bevel=0.07,
    cut=0.0,
    max_step=1.6,
    min_cov=0.68,
    label="front_armor",
):
    if y1 - y0 < 0.12 or z1 - z0 < 0.12:
        return None
    st = _sample_edge(g, 0, sign_x, y0, y1, z0, z1, na=4, nb=4)
    if st is None:
        return None
    s_min, s_max, s_med, cov = st
    if cov < min_cov or (s_max - s_min) > max_step:
        return None
    if sign_x > 0:
        x_lo = s_min - embed
        x_hi = min(s_max + thick, s_med + min(1.06, thick + 0.45))
        if x_hi <= s_max + 0.08:
            x_hi = s_max + min(thick, 0.36)
        surf = x_hi
    else:
        x_hi = s_max + embed
        x_lo = max(s_min - thick, s_med - min(1.06, thick + 0.45))
        if x_lo >= s_min - 0.08:
            x_lo = s_min - min(thick, 0.36)
        surf = x_lo
    if _safe_box(m, mat, (x_lo, y0, z0), (x_hi, y1, z1), bevel=bevel, cut=cut, axis=0, label=label):
        return surf, s_med
    return None


def _top_slat_vent(
    m,
    g,
    x0,
    x1,
    z0,
    z1,
    slats=4,
    along_x=True,
    frame_mat=GRAPHITE,
    slat_mat=SLATE,
    accent_mat=None,
    height=0.46,
    max_step=1.5,
):
    st = _sample_top(g, x0, x1, z0, z1, nx=4, nz=4)
    if st is None:
        return None
    y_min, y_max, _y_med, cov = st
    if cov < 0.72 or (y_max - y_min) > max_step:
        return None
    y_base = y_min - 0.16
    y_frame = y_max + height * 0.62
    y_slat_hi = y_max + height
    w_x = x1 - x0
    w_z = z1 - z0
    if w_x < 1.2 or w_z < 1.2:
        return None
    rim = min(0.32, 0.14 * min(w_x, w_z))
    _safe_box(m, frame_mat, (x0, y_base, z0), (x1, y_max + 0.14, z1), bevel=0.03, label="vent_bed")
    _safe_box(
        m, frame_mat, (x0, y_max + 0.08, z0), (x1, y_frame, z0 + rim), bevel=0.04, label="vent_rail"
    )
    _safe_box(
        m, frame_mat, (x0, y_max + 0.08, z1 - rim), (x1, y_frame, z1), bevel=0.04, label="vent_rail"
    )
    if accent_mat is not None:
        _safe_box(
            m,
            accent_mat,
            (x0 + rim * 1.1, y_max + 0.10, z0 + rim * 1.1),
            (x1 - rim * 1.1, y_max + 0.24, z1 - rim * 1.1),
            bevel=0.02,
            label="vent_core",
        )
    inner_x0, inner_x1 = x0 + rim * 0.9, x1 - rim * 0.9
    inner_z0, inner_z1 = z0 + rim * 1.2, z1 - rim * 1.2
    if along_x:
        span = inner_x1 - inner_x0
        if span > 0.6 and slats >= 2:
            pitch = span / float(slats)
            sw = pitch * 0.44
            for i in range(slats):
                sx0 = inner_x0 + (i + 0.28) * pitch
                _safe_box(
                    m,
                    slat_mat,
                    (sx0, y_max + 0.16, inner_z0),
                    (sx0 + sw, y_slat_hi, inner_z1),
                    bevel=0.04,
                    label="vent_slat",
                )
    else:
        span = inner_z1 - inner_z0
        if span > 0.6 and slats >= 2:
            pitch = span / float(slats)
            sw = pitch * 0.44
            for i in range(slats):
                sz0 = inner_z0 + (i + 0.28) * pitch
                _safe_box(
                    m,
                    slat_mat,
                    (inner_x0, y_max + 0.16, sz0),
                    (inner_x1, y_slat_hi, sz0 + sw),
                    bevel=0.04,
                    label="vent_slat",
                )
    return y_slat_hi


def _side_slat_vent(
    m,
    g,
    sign_z,
    x0,
    x1,
    y0,
    y1,
    slats=4,
    frame_mat=GRAPHITE,
    slat_mat=ALLOY,
    accent_mat=None,
    thick=0.44,
    max_step=1.4,
):
    st = _sample_edge(g, 2, sign_z, x0, x1, y0, y1, na=4, nb=4)
    if st is None:
        return None
    s_min, s_max, _s_med, cov = st
    if cov < 0.68 or (s_max - s_min) > max_step:
        return None
    w_x = x1 - x0
    w_y = y1 - y0
    if w_x < 1.2 or w_y < 1.0:
        return None
    rim = min(0.28, 0.15 * min(w_x, w_y))
    if sign_z > 0:
        z_in = s_min - 0.14
        z_bed = s_max + 0.14
        z_frm = s_max + thick * 0.65
        z_out = s_max + thick
        _safe_box(m, frame_mat, (x0, y0, z_in), (x1, y1, z_bed), bevel=0.03, label="svent_bed")
        _safe_box(
            m,
            frame_mat,
            (x0, y0, s_max + 0.06),
            (x1, y0 + rim, z_frm),
            bevel=0.03,
            label="svent_rail",
        )
        _safe_box(
            m,
            frame_mat,
            (x0, y1 - rim, s_max + 0.06),
            (x1, y1, z_frm),
            bevel=0.03,
            label="svent_rail",
        )
        if accent_mat is not None:
            _safe_box(
                m,
                accent_mat,
                (x0 + rim, y0 + rim * 1.1, s_max + 0.09),
                (x1 - rim, y1 - rim * 1.1, s_max + 0.22),
                bevel=0.02,
                label="svent_core",
            )
        span = (x1 - rim) - (x0 + rim)
        if span > 0.6 and slats >= 2:
            pitch = span / float(slats)
            sw = pitch * 0.42
            for i in range(slats):
                sx0 = x0 + rim + (i + 0.29) * pitch
                _safe_box(
                    m,
                    slat_mat,
                    (sx0, y0 + rim * 1.1, s_max + 0.16),
                    (sx0 + sw, y1 - rim * 1.1, z_out),
                    bevel=0.03,
                    label="svent_slat",
                )
        return z_out
    else:
        z_in = s_max + 0.14
        z_bed = s_min - 0.14
        z_frm = s_min - thick * 0.65
        z_out = s_min - thick
        _safe_box(m, frame_mat, (x0, y0, z_bed), (x1, y1, z_in), bevel=0.03, label="svent_bed")
        _safe_box(
            m,
            frame_mat,
            (x0, y0, z_frm),
            (x1, y0 + rim, s_min - 0.06),
            bevel=0.03,
            label="svent_rail",
        )
        _safe_box(
            m,
            frame_mat,
            (x0, y1 - rim, z_frm),
            (x1, y1, s_min - 0.06),
            bevel=0.03,
            label="svent_rail",
        )
        if accent_mat is not None:
            _safe_box(
                m,
                accent_mat,
                (x0 + rim, y0 + rim * 1.1, s_min - 0.22),
                (x1 - rim, y1 - rim * 1.1, s_min - 0.09),
                bevel=0.02,
                label="svent_core",
            )
        span = (x1 - rim) - (x0 + rim)
        if span > 0.6 and slats >= 2:
            pitch = span / float(slats)
            sw = pitch * 0.42
            for i in range(slats):
                sx0 = x0 + rim + (i + 0.29) * pitch
                _safe_box(
                    m,
                    slat_mat,
                    (sx0, y0 + rim * 1.1, z_out),
                    (sx0 + sw, y1 - rim * 1.1, s_min - 0.16),
                    bevel=0.03,
                    label="svent_slat",
                )
        return z_out


def _optic_pod(
    m,
    g,
    x0,
    x1,
    z0,
    z1,
    facing_x=1,
    housing_mat=GRAPHITE,
    trim_mat=ALLOY,
    lens_mat=OPTIC,
    height=0.82,
    max_step=1.6,
):
    st = _sample_top(g, x0, x1, z0, z1, nx=3, nz=3)
    if st is None:
        return None
    y_min, y_max, _y_med, cov = st
    if cov < 0.65 or (y_max - y_min) > max_step:
        return None
    w_x = x1 - x0
    w_z = z1 - z0
    if w_x < 0.6 or w_z < 0.6:
        return None
    y_lo = y_min - 0.18
    y_mid = y_max + height * 0.72
    y_hi = y_max + height
    _safe_box(
        m,
        housing_mat,
        (x0, y_lo, z0),
        (x1, y_mid, z1),
        bevel=0.06,
        cut=0.14 * min(w_x, w_z),
        axis=1,
        label="optic_housing",
    )
    hood_x0 = x0 - (0.0 if facing_x > 0 else 0.22)
    hood_x1 = x1 + (0.22 if facing_x > 0 else 0.0)
    _safe_box(
        m,
        trim_mat,
        (hood_x0 + 0.06, y_mid - 0.06, z0 + 0.06),
        (hood_x1 - 0.06, y_hi, z1 - 0.06),
        bevel=0.05,
        cut=0.12 * min(w_x, w_z),
        axis=1,
        label="optic_hood",
    )
    ins_z = max(0.18, 0.16 * w_z)
    if facing_x > 0:
        lx0, lx1 = x1 - 0.16, x1 + 0.12
    else:
        lx0, lx1 = x0 - 0.12, x0 + 0.16
    _safe_box(
        m,
        lens_mat,
        (lx0, y_max + 0.14, z0 + ins_z),
        (lx1, y_mid - 0.10, z1 - ins_z),
        bevel=0.03,
        label="optic_lens",
    )
    return y_hi


def _cupola_assembly(
    m,
    g,
    cx,
    cz,
    r_outer,
    mat_ring=PLATE,
    mat_hatch=ALLOY,
    mat_optic=OPTIC,
    height=0.72,
):
    st = _sample_top(g, cx - r_outer, cx + r_outer, cz - r_outer, cz + r_outer, nx=4, nz=4)
    if st is None:
        return None
    y_min, y_max, _y_med, cov = st
    if cov < 0.75 or (y_max - y_min) > 1.3:
        return None
    y_base = y_min - 0.18
    y_ring = y_max + height * 0.56
    y_opt = y_max + height * 0.80
    y_lid = y_max + height
    _safe_cylinder(
        m, mat_ring, 1, y_base, y_ring, cz, cx, r_outer, sides=10, bevel=0.07, label="cupola_ring"
    )
    _safe_cylinder(
        m,
        mat_optic,
        1,
        y_ring - 0.05,
        y_opt,
        cz,
        cx,
        r_outer * 0.84,
        sides=10,
        bevel=0.03,
        label="cupola_vision",
    )
    _safe_cylinder(
        m,
        mat_hatch,
        1,
        y_opt - 0.04,
        y_lid,
        cz,
        cx,
        r_outer * 0.72,
        sides=10,
        bevel=0.06,
        label="cupola_hatch",
    )
    _safe_box(
        m,
        GRAPHITE,
        (cx - r_outer * 0.88, y_ring - 0.04, cz - 0.24),
        (cx - r_outer * 0.45, y_lid + 0.08, cz + 0.24),
        bevel=0.04,
        label="cupola_hinge",
    )
    return y_lid


def _piston_strut(m, p, q, r_outer=0.30, r_inner=0.17, mat_body=GRAPHITE, mat_rod=STEEL):
    dx = q[0] - p[0]
    dy = q[1] - p[1]
    dz = q[2] - p[2]
    dist = math.sqrt(dx * dx + dy * dy + dz * dz)
    if dist < 0.45:
        return False
    mid = (p[0] + 0.58 * dx, p[1] + 0.58 * dy, p[2] + 0.58 * dz)
    _safe_tube(m, mat_body, p, mid, r_outer, sides=8)
    _safe_tube(m, mat_rod, p, q, r_inner, sides=8)
    return True


def _probe_barrel_station(g, x, z_center, z_half):
    zs = _grid_samples(z_center - z_half, z_center + z_half, 7)
    tops = []
    bots = []
    valid_z = []
    for z in zs:
        yt = g.top(x, z)
        yb = g.edge(1, -1, z, x)
        if yt is not None and yb is not None and yt > yb:
            tops.append(float(yt))
            bots.append(float(yb))
            valid_z.append(z)
    if not tops:
        return None
    y_top = max(tops)
    y_bot = min(bots)
    y_mid = 0.5 * (y_top + y_bot)
    z_lo_e = g.edge(2, -1, x, y_mid)
    z_hi_e = g.edge(2, 1, x, y_mid)
    if z_lo_e is not None and z_hi_e is not None and z_hi_e > z_lo_e:
        # Clamp within expected probe window so side cheeks do not pollute barrel width
        z_lo = max(float(z_lo_e), z_center - z_half - 1.0)
        z_hi = min(float(z_hi_e), z_center + z_half + 1.0)
    else:
        z_lo = min(valid_z)
        z_hi = max(valid_z) + 1.0
    if z_hi - z_lo < 0.5:
        return None
    return y_bot, y_top, z_lo, z_hi


def _barrel_collar(
    m, g, mat, x0, x1, z_center, z_half, thick=0.38, sides=10, bevel=0.06, label="barrel_collar"
):
    xm = 0.5 * (x0 + x1)
    st = _probe_barrel_station(g, xm, z_center, z_half)
    if st is None:
        return None
    y_bot, y_top, z_lo, z_hi = st
    yc = 0.5 * (y_bot + y_top)
    zc = 0.5 * (z_lo + z_hi)
    ry = 0.5 * (y_top - y_bot)
    rz = 0.5 * (z_hi - z_lo)
    r = max(ry, rz) + min(thick, 0.72)
    if _safe_cylinder(m, mat, 0, x0, x1, yc, zc, r, sides=sides, bevel=bevel, label=label):
        return yc, zc, r
    return None


def _barrel_box_shroud(
    m,
    g,
    mat,
    x0,
    x1,
    z_center,
    z_half,
    thick_y=0.38,
    thick_z=0.38,
    cut=0.22,
    bevel=0.06,
    label="barrel_shroud",
):
    xm = 0.5 * (x0 + x1)
    st = _probe_barrel_station(g, xm, z_center, z_half)
    if st is None:
        return None
    y_bot, y_top, z_lo, z_hi = st
    ty = min(thick_y, 0.78)
    tz = min(thick_z, 0.78)
    if _safe_box(
        m,
        mat,
        (x0, y_bot - ty, z_lo - tz),
        (x1, y_top + ty, z_hi + tz),
        bevel=bevel,
        cut=cut,
        axis=0,
        label=label,
    ):
        return y_bot - ty, y_top + ty, z_lo - tz, z_hi + tz
    return None


def _probe_column_slice(g, y, x0, x1, z0, z1):
    z_samples = _grid_samples(z0, z1, 7)
    x_samples = _grid_samples(x0, x1, 7)
    x_mins, x_maxs = [], []
    for z in z_samples:
        lo_x = g.edge(0, -1, y, z)
        hi_x = g.edge(0, 1, y, z)
        if (lo_x is not None and hi_x is not None and hi_x > lo_x) and (
            lo_x >= x0 - 2.0 and hi_x <= x1 + 2.0
        ):
            x_mins.append(float(lo_x))
            x_maxs.append(float(hi_x))
    z_mins, z_maxs = [], []
    for x in x_samples:
        lo_z = g.edge(2, -1, x, y)
        hi_z = g.edge(2, 1, x, y)
        if (lo_z is not None and hi_z is not None and hi_z > lo_z) and (
            lo_z >= z0 - 2.0 and hi_z <= z1 + 2.0
        ):
            z_mins.append(float(lo_z))
            z_maxs.append(float(hi_z))
    if not x_mins or not z_mins:
        return None
    return _median(x_mins), _median(x_maxs), _median(z_mins), _median(z_maxs)


# =============================================================================
# MOVING SEGMENT ADAPTIVE DETAILERS
# =============================================================================


def _build_tank_segment(m, g, heavy_tesla=False):
    lx, ly, lz = g.lo
    hx, hy, hz = g.hi
    wx, wy, wz = hx - lx, hy - ly, hz - lz
    if wx <= 0 or wy <= 0 or wz <= 0:
        return
    cx = 0.5 * (lx + hx)
    cy = 0.5 * (ly + hy)
    cz = 0.5 * (lz + hz)

    # Small cubic sensor / countermeasure pod (e.g. Tank seg 6: 4x2x2)
    if wx <= 5 and wz <= 5:
        _top_plate(
            m,
            g,
            GRAPHITE,
            lx + 0.15,
            hx - 0.15,
            lz + 0.15,
            hz - 0.15,
            thick=0.34,
            bevel=0.06,
            cut=0.25,
            label="pod_cap",
        )
        _front_plate(
            m,
            g,
            ALLOY,
            1,
            ly + 0.15,
            hy - 0.15,
            lz + 0.2,
            hz - 0.2,
            thick=0.28,
            bevel=0.05,
            label="pod_bezel",
        )
        _front_plate(
            m,
            g,
            OPTIC,
            1,
            ly + 0.45,
            hy - 0.45,
            lz + 0.48,
            hz - 0.48,
            thick=0.40,
            bevel=0.03,
            label="pod_lens",
        )
        _front_plate(
            m,
            g,
            GRAPHITE,
            -1,
            ly + 0.2,
            hy - 0.2,
            lz + 0.25,
            hz - 0.25,
            thick=0.26,
            bevel=0.05,
            label="pod_mount",
        )
        _side_plate(
            m,
            g,
            PLATE,
            -1,
            lx + 0.3,
            hx - 0.3,
            ly + 0.2,
            hy - 0.2,
            thick=0.24,
            bevel=0.04,
            label="pod_guard",
        )
        _side_plate(
            m,
            g,
            PLATE,
            1,
            lx + 0.3,
            hx - 0.3,
            ly + 0.2,
            hy - 0.2,
            thick=0.24,
            bevel=0.04,
            label="pod_guard",
        )
        return

    # Elongated slender bar / recoil or emitter rod (e.g. Tank seg 12: 9x2x2)
    if wx >= 6 and wz <= 4 and wy <= 4:
        r_base = 0.5 * max(wy, wz)
        _safe_cylinder(
            m,
            GRAPHITE,
            0,
            lx + 0.2,
            lx + wx * 0.34,
            cy,
            cz,
            r_base + 0.26,
            sides=8,
            bevel=0.05,
            label="rod_sleeve",
        )
        _safe_cylinder(
            m,
            ALLOY,
            0,
            lx + wx * 0.38,
            lx + wx * 0.52,
            cy,
            cz,
            r_base + 0.32,
            sides=8,
            bevel=0.05,
            label="rod_collar",
        )
        _safe_cylinder(
            m,
            COPPER if heavy_tesla else STEEL,
            0,
            lx + wx * 0.58,
            lx + wx * 0.78,
            cy,
            cz,
            r_base + 0.22,
            sides=8,
            bevel=0.04,
            label="rod_band",
        )
        _safe_cylinder(
            m,
            GRAPHITE,
            0,
            hx - 1.1,
            hx - 0.1,
            cy,
            cz,
            r_base + 0.34,
            sides=8,
            bevel=0.06,
            label="rod_muzzle",
        )
        _safe_box(
            m,
            ALLOY,
            (lx + 0.5, hy - 0.1, cz - 0.25),
            (hx - 0.6, hy + 0.28, cz + 0.25),
            bevel=0.04,
            label="rod_rib",
        )
        return

    # Flat armor plate / hatch / skirt module (Tank seg 0,1,2,4; LightningTank seg 0,2)
    if wy <= 5 and wx >= 5 and wz >= 5:
        pad_x = min(0.55, 0.08 * wx)
        pad_z = min(0.55, 0.08 * wz)
        primary_mat = PLATE
        res = _top_plate(
            m,
            g,
            GRAPHITE,
            lx + pad_x * 0.5,
            hx - pad_x * 0.5,
            lz + pad_z * 0.5,
            hz - pad_z * 0.5,
            thick=0.26,
            embed=0.14,
            bevel=0.05,
            cut=0.25,
            label="seg_backing",
        )
        if res is not None:
            _, y_med = res
            n_tiles = 3 if wz >= 16 else (2 if wz >= 10 else 1)
            if heavy_tesla and wx >= 18:
                # Longitudinal dielectric armor tiles with copper busbars & ceramic lugs
                n_x = 3 if wx >= 22 else 2
                gap = 0.55
                tw = (wx - 2.0 * pad_x - (n_x - 1) * gap) / float(n_x)
                for i in range(n_x):
                    tx0 = lx + pad_x + i * (tw + gap)
                    tx1 = tx0 + tw
                    _safe_box(
                        m,
                        primary_mat,
                        (tx0, y_med + 0.18, lz + pad_z + 0.35),
                        (tx1, y_med + 0.62, hz - pad_z - 0.35),
                        bevel=0.08,
                        cut=0.45,
                        axis=1,
                        label="tesla_seg_plate",
                    )
                    _safe_box(
                        m,
                        COPPER,
                        (tx0 + 0.55, y_med + 0.54, cz - 0.55),
                        (tx1 - 0.55, y_med + 0.80, cz + 0.55),
                        bevel=0.05,
                        label="tesla_seg_busbar",
                    )
                for sz_c in (lz + 1.4, hz - 1.4):
                    _safe_cylinder(
                        m,
                        IVORY,
                        1,
                        y_med + 0.12,
                        y_med + 0.72,
                        sz_c,
                        lx + 1.8,
                        0.55,
                        sides=8,
                        bevel=0.05,
                        label="ceramic_lug",
                    )
                    _safe_cylinder(
                        m,
                        IVORY,
                        1,
                        y_med + 0.12,
                        y_med + 0.72,
                        sz_c,
                        hx - 1.8,
                        0.55,
                        sides=8,
                        bevel=0.05,
                        label="ceramic_lug",
                    )
            else:
                gap = 0.45
                tz_span = wz - 2.0 * pad_z - (n_tiles - 1) * gap
                tw = tz_span / float(n_tiles)
                for i in range(n_tiles):
                    tz0 = lz + pad_z + i * (tw + gap)
                    tz1 = tz0 + tw
                    _safe_box(
                        m,
                        primary_mat,
                        (lx + pad_x + 0.35, y_med + 0.18, tz0),
                        (hx - pad_x - 0.35, y_med + 0.56, tz1),
                        bevel=0.07,
                        cut=min(0.45, 0.22 * min(wx - 2.0 * pad_x, tw)),
                        axis=1,
                        label="seg_era_tile",
                    )
                    _safe_box(
                        m,
                        ALLOY,
                        (cx - 0.35, y_med + 0.48, tz0 + 0.45),
                        (cx + 0.35, y_med + 0.70, tz1 - 0.45),
                        bevel=0.04,
                        label="seg_rib",
                    )
            # Edge hinge/clamp lugs
            _front_plate(
                m,
                g,
                ALLOY,
                1,
                ly + 0.35,
                hy - 0.35,
                lz + 1.2,
                lz + min(3.2, wz * 0.32),
                thick=0.30,
                bevel=0.05,
                label="seg_latch",
            )
            _front_plate(
                m,
                g,
                ALLOY,
                1,
                ly + 0.35,
                hy - 0.35,
                hz - min(3.2, wz * 0.32),
                hz - 1.2,
                thick=0.30,
                bevel=0.05,
                label="seg_latch",
            )
            _front_plate(
                m,
                g,
                ORANGE if heavy_tesla else STEEL,
                -1,
                ly + 0.4,
                hy - 0.4,
                cz - min(2.2, wz * 0.22),
                cz + min(2.2, wz * 0.22),
                thick=0.28,
                bevel=0.04,
                label="seg_hinge",
            )
        return

    # Generic fallback for any other rigid moving block
    _top_plate(
        m,
        g,
        PLATE,
        lx + 0.3,
        hx - 0.3,
        lz + 0.3,
        hz - 0.3,
        thick=0.38,
        bevel=0.07,
        cut=0.3,
        label="seg_cap",
    )
    _side_plate(
        m,
        g,
        ALLOY,
        -1,
        lx + 0.4,
        hx - 0.4,
        ly + 0.4,
        hy - 0.4,
        thick=0.32,
        bevel=0.06,
        label="seg_side",
    )
    _side_plate(
        m,
        g,
        ALLOY,
        1,
        lx + 0.4,
        hx - 0.4,
        ly + 0.4,
        hy - 0.4,
        thick=0.32,
        bevel=0.06,
        label="seg_side",
    )


# =============================================================================
# UNIT 1: TANK (Frontline Composite-Armor MBT, Year 2500)
# =============================================================================


def _build_tank_hull(m, g):
    lx, ly, lz = g.lo
    hx, _hy, hz = g.hi
    cz = 0.5 * (lz + hz)

    # 1. Front armored composite glacis (+X, x=48..59)
    glacis_pts = [
        (cz - 7.4, hx - 9.2),
        (cz + 7.4, hx - 9.2),
        (cz + 5.6, hx - 2.4),
        (cz - 5.6, hx - 2.4),
    ]
    res = _top_chevron(
        m,
        g,
        PLATE,
        glacis_pts,
        thick=0.48,
        embed=0.20,
        bevel=0.08,
        max_step=2.2,
        min_cov=0.68,
        label="glacis_plate",
    )
    if res is not None:
        _, ym = res
        inner_glacis = [
            (cz - 4.2, hx - 8.2),
            (cz + 4.2, hx - 8.2),
            (cz + 3.0, hx - 3.6),
            (cz - 3.0, hx - 3.6),
        ]
        _safe_extrusion(
            m, ALLOY, 1, ym + 0.36, ym + 0.68, inner_glacis, bevel=0.06, label="glacis_crest"
        )

    # Forward prow ram-brow, tow shackles & splash bumpers
    _front_plate(
        m,
        g,
        GRAPHITE,
        1,
        ly + 6.5,
        ly + 10.5,
        cz - 7.8,
        cz + 7.8,
        thick=0.45,
        bevel=0.07,
        cut=0.4,
        max_step=2.0,
        label="prow_brow",
    )
    for sgn in (-1, 1):
        z0, z1 = (cz + 5.2, cz + 8.6) if sgn > 0 else _mirror_z(cz, cz + 5.2, cz + 8.6)
        _front_plate(
            m,
            g,
            ALLOY,
            1,
            ly + 4.0,
            ly + 7.8,
            z0,
            z1,
            thick=0.58,
            bevel=0.06,
            max_step=2.0,
            label="tow_lug",
        )
        bz0, bz1 = (cz + 10.0, hz - 1.2) if sgn > 0 else _mirror_z(cz, cz + 10.0, hz - 1.2)
        _front_plate(
            m,
            g,
            RUBBER,
            1,
            ly + 4.0,
            ly + 8.5,
            bz0,
            bz1,
            thick=0.42,
            bevel=0.06,
            max_step=2.0,
            label="fender_bumper",
        )
        # Front armored headlight / thermal driving optics on track shoulders
        oz0, oz1 = (cz + 9.2, cz + 12.6) if sgn > 0 else _mirror_z(cz, cz + 9.2, cz + 12.6)
        _optic_pod(
            m,
            g,
            hx - 7.5,
            hx - 3.8,
            oz0,
            oz1,
            facing_x=1,
            housing_mat=GRAPHITE,
            trim_mat=ALLOY,
            lens_mat=OPTIC,
            height=0.72,
            max_step=2.0,
        )

    # Offset driver periscope hood on front-right hull deck
    _optic_pod(
        m,
        g,
        hx - 13.5,
        hx - 10.0,
        cz + 1.2,
        cz + 5.2,
        facing_x=1,
        housing_mat=GRAPHITE,
        trim_mat=PLATE,
        lens_mat=OPTIC,
        height=0.68,
        max_step=1.8,
    )

    # 2. Mid-hull track fenders (segmented ERA tiles) & armored hull shoulders
    fender_xs = [(14.5, 25.0), (26.0, 36.5), (37.5, 48.0)]
    for sgn in (-1, 1):
        fz0, fz1 = (hz - 4.8, hz - 0.8) if sgn > 0 else (lz + 0.8, lz + 4.8)
        for fx0, fx1 in fender_xs:
            r = _top_plate(
                m,
                g,
                PLATE,
                fx0,
                fx1,
                fz0,
                fz1,
                thick=0.44,
                bevel=0.08,
                cut=0.45,
                max_step=1.8,
                label="fender_armor",
            )
            if r is not None:
                yh, _ = r
                _safe_box(
                    m,
                    ALLOY,
                    (fx0 + 1.2, yh - 0.08, 0.5 * (fz0 + fz1) - 0.45),
                    (fx1 - 1.2, yh + 0.16, 0.5 * (fz0 + fz1) + 0.45),
                    bevel=0.04,
                    label="fender_rib",
                )
        # Hull shoulder deck plates flanking turret ring
        sz0, sz1 = (cz + 6.4, cz + 9.6) if sgn > 0 else _mirror_z(cz, cz + 6.4, cz + 9.6)
        _top_plate(
            m,
            g,
            SLATE,
            21.0,
            44.5,
            sz0,
            sz1,
            thick=0.34,
            bevel=0.06,
            cut=0.35,
            max_step=1.5,
            label="shoulder_deck",
        )
        # Armored conduit rail nestled along sponson crease
        z_tube = (cz + 9.8) if sgn > 0 else (cz - 9.8)
        yt1 = g.top(21.0, z_tube)
        yt2 = g.top(44.0, z_tube)
        if yt1 is not None and yt2 is not None and abs(yt1 - yt2) <= 1.2:
            _safe_tube(
                m, STEEL, (20.5, yt1 + 0.24, z_tube), (44.5, yt2 + 0.24, z_tube), 0.26, sides=8
            )

    # 3. Rear engine deck radiator louvers & armored exhaust transom (x=0..18)
    _top_slat_vent(
        m,
        g,
        lx + 3.5,
        lx + 14.5,
        cz - 9.4,
        cz - 2.0,
        slats=5,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=SLATE,
        accent_mat=COPPER,
        height=0.52,
        max_step=1.8,
    )
    _top_slat_vent(
        m,
        g,
        lx + 3.5,
        lx + 14.5,
        cz + 2.0,
        cz + 9.4,
        slats=5,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=SLATE,
        accent_mat=COPPER,
        height=0.52,
        max_step=1.8,
    )
    r_sp = _top_plate(
        m,
        g,
        ALLOY,
        lx + 3.5,
        lx + 15.0,
        cz - 1.6,
        cz + 1.6,
        thick=0.46,
        bevel=0.07,
        cut=0.25,
        max_step=1.6,
        label="engine_spine",
    )
    if r_sp is not None:
        yh, _ = r_sp
        _safe_cylinder(
            m,
            STEEL,
            2,
            cz - 1.2,
            cz + 1.2,
            lx + 5.2,
            yh - 0.04,
            0.28,
            sides=8,
            bevel=0.04,
            label="hatch_hinge",
        )
        _safe_cylinder(
            m,
            STEEL,
            2,
            cz - 1.2,
            cz + 1.2,
            lx + 13.0,
            yh - 0.04,
            0.28,
            sides=8,
            bevel=0.04,
            label="hatch_hinge",
        )

    # Rear transom exhaust boxes & markers
    for sgn in (-1, 1):
        ez0, ez1 = (cz + 2.8, cz + 8.8) if sgn > 0 else _mirror_z(cz, cz + 2.8, cz + 8.8)
        re = _front_plate(
            m,
            g,
            GRAPHITE,
            -1,
            ly + 8.2,
            ly + 13.4,
            ez0,
            ez1,
            thick=0.52,
            bevel=0.07,
            cut=0.35,
            max_step=1.8,
            label="exhaust_shroud",
        )
        if re is not None:
            sx_out, _ = re
            _safe_cylinder(
                m,
                COPPER,
                0,
                sx_out - 0.28,
                sx_out + 0.20,
                ly + 10.8,
                0.5 * (ez0 + ez1),
                1.15,
                sides=10,
                bevel=0.06,
                label="exhaust_pipe",
            )
        mz0, mz1 = (cz + 10.2, cz + 12.6) if sgn > 0 else _mirror_z(cz, cz + 10.2, cz + 12.6)
        _front_plate(
            m,
            g,
            ORANGE,
            -1,
            ly + 9.2,
            ly + 11.2,
            mz0,
            mz1,
            thick=0.34,
            bevel=0.04,
            max_step=1.8,
            label="tail_marker",
        )
    _front_plate(
        m,
        g,
        RUBBER,
        -1,
        ly + 3.2,
        ly + 6.2,
        cz - 9.5,
        cz + 9.5,
        thick=0.40,
        bevel=0.06,
        max_step=1.8,
        label="rear_bumper",
    )

    # 4. Armored reactive side skirts, mounting rails, dust skirts & roadwheel hub caps
    skirt_xs = [(5.0, 14.2), (15.0, 24.2), (25.0, 34.2), (35.0, 44.2), (45.0, 53.5)]
    for sgn in (-1, 1):
        _side_plate(
            m,
            g,
            GRAPHITE,
            sgn,
            4.5,
            54.0,
            ly + 9.2,
            ly + 11.8,
            thick=0.28,
            bevel=0.04,
            max_step=2.0,
            label="skirt_rail",
        )
        for sx0, sx1 in skirt_xs:
            _side_plate(
                m,
                g,
                PLATE,
                sgn,
                sx0,
                sx1,
                ly + 4.8,
                ly + 10.8,
                thick=0.52,
                bevel=0.08,
                cut=0.45,
                max_step=2.0,
                label="era_skirt",
            )
            _side_plate(
                m,
                g,
                ALLOY,
                sgn,
                sx0 + 1.4,
                sx1 - 1.4,
                ly + 9.4,
                ly + 10.4,
                thick=0.66,
                bevel=0.04,
                max_step=2.0,
                label="skirt_clamp",
            )
        # Lower flexible dust skirts & armored hub access caps
        for rx0, rx1 in ((7.0, 20.5), (22.5, 36.5), (38.5, 51.0)):
            _side_plate(
                m,
                g,
                RUBBER,
                sgn,
                rx0,
                rx1,
                ly + 1.8,
                ly + 4.4,
                thick=0.34,
                bevel=0.05,
                max_step=2.0,
                label="dust_skirt",
            )
        for wx_c in (12.0, 24.0, 36.0, 48.0):
            st = _sample_edge(g, 2, sgn, wx_c - 1.2, wx_c + 1.2, ly + 2.5, ly + 4.5, na=3, nb=3)
            if st is not None and st[3] >= 0.7:
                s_min, s_max, _, _ = st
                if sgn > 0:
                    _safe_cylinder(
                        m,
                        ALLOY,
                        2,
                        s_min - 0.12,
                        s_max + 0.56,
                        wx_c,
                        ly + 3.4,
                        1.05,
                        sides=8,
                        bevel=0.06,
                        label="hub_cap",
                    )
                else:
                    _safe_cylinder(
                        m,
                        ALLOY,
                        2,
                        s_min - 0.56,
                        s_max + 0.12,
                        wx_c,
                        ly + 3.4,
                        1.05,
                        sides=8,
                        bevel=0.06,
                        label="hub_cap",
                    )


def _build_tank_turret(m, g):
    lx, ly, lz = g.lo
    hx, _hy, hz = g.hi
    cz = 0.5 * (lz + hz)

    # 1. Faceted wedge cheek armor & countermeasure dischargers
    for sgn in (-1, 1):
        cheek_xy = [
            (23.5, ly + 1.8),
            (37.5, ly + 1.5),
            (41.5, ly + 4.2),
            (38.0, ly + 8.2),
            (25.0, ly + 8.6),
        ]
        _side_chevron(
            m,
            g,
            PLATE,
            sgn,
            cheek_xy,
            thick=0.55,
            embed=0.22,
            bevel=0.08,
            max_step=2.4,
            min_cov=0.60,
            label="turret_cheek",
        )
        _side_plate(
            m,
            g,
            GRAPHITE,
            sgn,
            24.0,
            37.5,
            ly + 2.0,
            ly + 4.2,
            thick=0.38,
            bevel=0.05,
            max_step=2.4,
            label="cheek_skirt",
        )
        _side_plate(
            m,
            g,
            ALLOY,
            sgn,
            34.5,
            40.5,
            ly + 4.5,
            ly + 7.2,
            thick=0.66,
            bevel=0.06,
            cut=0.3,
            max_step=2.4,
            label="cheek_brow",
        )
        # Smoke / active countermeasure triple launcher rack
        st = _sample_edge(g, 2, sgn, 34.0, 38.5, ly + 6.5, ly + 8.8, na=3, nb=3)
        if st is not None and st[3] >= 0.65:
            z_anchor = st[1] if sgn > 0 else st[0]
            z_off = z_anchor + sgn * 0.45
            _safe_box(
                m,
                GRAPHITE,
                (34.5, ly + 6.4, min(z_anchor - sgn * 0.15, z_off)),
                (38.2, ly + 8.4, max(z_anchor - sgn * 0.15, z_off)),
                bevel=0.05,
                label="smoke_mount",
            )
            for k in range(3):
                sx = 35.1 + k * 1.15
                p = (sx, ly + 7.2, z_anchor)
                q = (sx + 1.4, ly + 8.3, z_anchor + sgn * 0.92)
                _safe_tube(m, ALLOY, p, q, 0.24, sides=8)

    # 2. Stepped faceted turret roof, commander cupola, gunner thermal optic & comms masts
    roof_pts = [
        (cz - 4.6, 24.5),
        (cz + 4.6, 24.5),
        (cz + 3.4, 39.0),
        (cz - 3.4, 39.0),
    ]
    _top_chevron(
        m,
        g,
        PLATE,
        roof_pts,
        thick=0.40,
        embed=0.18,
        bevel=0.07,
        max_step=1.6,
        min_cov=0.72,
        label="turret_roof",
    )
    _cupola_assembly(
        m, g, 29.0, cz - 2.3, 2.35, mat_ring=PLATE, mat_hatch=ALLOY, mat_optic=OPTIC, height=0.78
    )
    _optic_pod(
        m,
        g,
        34.5,
        39.2,
        cz + 1.4,
        cz + 4.6,
        facing_x=1,
        housing_mat=GRAPHITE,
        trim_mat=ALLOY,
        lens_mat=OPTIC,
        height=0.88,
        max_step=1.8,
    )

    # Compact twin comms/sensor mast bases at rear roof
    for sgn in (-1, 1):
        za = cz + sgn * 3.8
        yt = g.top(24.5, za)
        if yt is not None:
            _safe_cylinder(
                m,
                GRAPHITE,
                1,
                yt - 0.18,
                yt + 0.55,
                za,
                24.5,
                0.42,
                sides=8,
                bevel=0.05,
                label="mast_base",
            )
            _safe_cylinder(
                m,
                STEEL,
                1,
                yt + 0.45,
                yt + 1.08,
                za,
                24.5,
                0.16,
                sides=8,
                bevel=0.02,
                label="mast_stub",
            )

    # 3. Rear bustle ammunition blow-off panels & armored stowage rack (x=12..23)
    _top_plate(
        m,
        g,
        ALLOY,
        lx + 1.2,
        22.0,
        cz - 4.6,
        cz - 0.5,
        thick=0.42,
        bevel=0.07,
        cut=0.35,
        max_step=1.6,
        label="blowoff_panel",
    )
    _top_plate(
        m,
        g,
        ALLOY,
        lx + 1.2,
        22.0,
        cz + 0.5,
        cz + 4.6,
        thick=0.42,
        bevel=0.07,
        cut=0.35,
        max_step=1.6,
        label="blowoff_panel",
    )
    _top_plate(
        m,
        g,
        GRAPHITE,
        lx + 1.4,
        21.8,
        cz - 0.35,
        cz + 0.35,
        thick=0.48,
        bevel=0.04,
        max_step=1.6,
        label="bustle_spine",
    )
    rb = _front_plate(
        m,
        g,
        GRAPHITE,
        -1,
        ly + 2.2,
        ly + 7.2,
        cz - 4.8,
        cz + 4.8,
        thick=0.50,
        bevel=0.07,
        cut=0.35,
        max_step=2.0,
        label="bustle_rack",
    )
    if rb is not None:
        bx_out, _ = rb
        _safe_box(
            m,
            STEEL,
            (bx_out - 0.18, ly + 6.4, cz - 4.4),
            (bx_out + 0.22, ly + 7.0, cz + 4.4),
            bevel=0.04,
            label="bustle_bar",
        )
        _safe_box(
            m,
            STEEL,
            (bx_out - 0.18, ly + 2.6, cz - 4.4),
            (bx_out + 0.22, ly + 3.2, cz + 4.4),
            bevel=0.04,
            label="bustle_bar",
        )
        _safe_box(
            m,
            ORANGE,
            (bx_out - 0.10, ly + 4.3, cz - 2.2),
            (bx_out + 0.18, ly + 5.2, cz + 2.2),
            bevel=0.03,
            label="bustle_mark",
        )

    # 4. Heavy gun mantlet, coaxial sensor/emitter pod & main linear rail barrel (x=40..60)
    _top_plate(
        m,
        g,
        ALLOY,
        39.8,
        44.8,
        cz - 2.8,
        cz + 2.8,
        thick=0.46,
        bevel=0.07,
        cut=0.3,
        max_step=1.8,
        label="mantlet_roof",
    )
    _front_plate(
        m,
        g,
        GRAPHITE,
        1,
        ly + 3.2,
        ly + 7.4,
        cz - 2.8,
        cz + 2.8,
        thick=0.46,
        bevel=0.07,
        max_step=2.2,
        label="mantlet_face",
    )
    # Coaxial emitter pod on right side of mantlet (matches '88' lobe in height stamp)
    coax = _probe_barrel_station(g, 46.5, cz + 4.2, 2.2)
    if coax is not None:
        cb, ct, cz0, cz1 = coax
        _safe_box(
            m,
            GRAPHITE,
            (43.2, cb - 0.28, cz0 - 0.28),
            (49.2, ct + 0.28, cz1 + 0.28),
            bevel=0.06,
            cut=0.2,
            axis=0,
            label="coax_housing",
        )
        _safe_cylinder(
            m,
            ENERGY,
            0,
            48.8,
            49.8,
            0.5 * (cb + ct),
            0.5 * (cz0 + cz1),
            0.42,
            sides=8,
            bevel=0.03,
            label="coax_emitter",
        )

    # Adaptive main barrel assembly (x=45..60)
    _barrel_box_shroud(
        m,
        g,
        PLATE,
        45.2,
        49.2,
        cz,
        2.6,
        thick_y=0.42,
        thick_z=0.44,
        cut=0.35,
        bevel=0.06,
        label="barrel_sleeve",
    )
    c_mid = _barrel_collar(
        m, g, ALLOY, 50.0, 54.4, cz, 2.6, thick=0.52, sides=10, bevel=0.08, label="bore_evacuator"
    )
    if c_mid is not None:
        yc, zc_b, r_b = c_mid
        _safe_cylinder(
            m, ENERGY, 0, 50.8, 51.5, yc, zc_b, r_b + 0.08, sides=10, bevel=0.02, label="coil_ring"
        )
        _safe_cylinder(
            m, ENERGY, 0, 52.9, 53.6, yc, zc_b, r_b + 0.08, sides=10, bevel=0.02, label="coil_ring"
        )
    _barrel_collar(
        m, g, GRAPHITE, 55.2, 56.6, cz, 2.4, thick=0.34, sides=10, bevel=0.05, label="barrel_clamp"
    )
    # Upper & lower stiffening rails along barrel
    b0 = _probe_barrel_station(g, 46.5, cz, 2.4)
    b1 = _probe_barrel_station(g, 57.5, cz, 2.4)
    if b0 is not None and b1 is not None:
        zc0 = 0.5 * (b0[2] + b0[3])
        zc1 = 0.5 * (b1[2] + b1[3])
        _safe_tube(m, STEEL, (46.0, b0[1] + 0.24, zc0), (57.6, b1[1] + 0.24, zc1), 0.22, sides=8)
        _safe_tube(m, STEEL, (46.0, b0[0] - 0.24, zc0), (57.6, b1[0] - 0.24, zc1), 0.22, sides=8)
    # Multi-baffle muzzle brake (x=57.2..60)
    mb = _barrel_box_shroud(
        m,
        g,
        GRAPHITE,
        57.2,
        hx - 0.1,
        cz,
        2.4,
        thick_y=0.46,
        thick_z=0.56,
        cut=0.35,
        bevel=0.07,
        label="muzzle_brake",
    )
    if mb is not None:
        my0, my1, mz0, mz1 = mb
        _safe_box(
            m,
            ALLOY,
            (57.6, my0 + 0.25, mz0 - 0.18),
            (59.4, my1 - 0.25, mz0 + 0.12),
            bevel=0.04,
            label="muzzle_baffle",
        )
        _safe_box(
            m,
            ALLOY,
            (57.6, my0 + 0.25, mz1 - 0.12),
            (59.4, my1 - 0.25, mz1 + 0.18),
            bevel=0.04,
            label="muzzle_baffle",
        )


# =============================================================================
# UNIT 2: LIGHTNING TANK (Heavy High-Voltage Arc / Tesla Siege Tank, Year 2500)
# =============================================================================


def _build_lightning_hull(m, g):
    _lx, ly, lz = g.lo
    _hx, _hy, hz = g.hi
    cz = 0.5 * (lz + hz)

    # 1. Twin massive armored track sponsons (z=0..16 and z=38..54, x=6..85)
    sponson_tiles = [(12.0, 26.5), (27.5, 42.0), (43.0, 57.5), (58.5, 72.5)]
    for sgn in (-1, 1):
        z_out0, z_out1 = (hz - 13.5, hz - 2.0) if sgn > 0 else (lz + 2.0, lz + 13.5)
        for tx0, tx1 in sponson_tiles:
            r = _top_plate(
                m,
                g,
                PLATE,
                tx0,
                tx1,
                z_out0,
                z_out1,
                thick=0.52,
                bevel=0.10,
                cut=0.85,
                max_step=2.0,
                label="sponson_deck",
            )
            if r is not None:
                yh, _ = r
                _safe_box(
                    m,
                    GRAPHITE,
                    (tx0 + 1.8, yh - 0.08, 0.5 * (z_out0 + z_out1) - 1.2),
                    (tx1 - 1.8, yh + 0.22, 0.5 * (z_out0 + z_out1) + 1.2),
                    bevel=0.05,
                    label="sponson_rib",
                )
        # High-voltage capacitor radiator louvers integrated on mid-sponson tops
        vz0, vz1 = (hz - 12.2, hz - 4.2) if sgn > 0 else (lz + 4.2, lz + 12.2)
        _top_slat_vent(
            m,
            g,
            28.5,
            41.0,
            vz0,
            vz1,
            slats=5,
            along_x=True,
            frame_mat=GRAPHITE,
            slat_mat=ALLOY,
            accent_mat=ENERGY,
            height=0.68,
            max_step=1.8,
        )
        # Forward sponson armored prow wedges & amber high-voltage hazard trim
        pz0, pz1 = (hz - 12.5, hz - 2.8) if sgn > 0 else (lz + 2.8, lz + 12.5)
        _top_plate(
            m,
            g,
            ALLOY,
            73.5,
            82.0,
            pz0,
            pz1,
            thick=0.50,
            bevel=0.09,
            cut=0.7,
            max_step=2.2,
            label="sponson_prow",
        )
        _front_plate(
            m,
            g,
            GRAPHITE,
            1,
            ly + 5.5,
            ly + 13.0,
            pz0,
            pz1,
            thick=0.55,
            bevel=0.08,
            cut=0.6,
            max_step=2.4,
            label="sponson_bumper",
        )
        _front_plate(
            m,
            g,
            ORANGE,
            1,
            ly + 10.5,
            ly + 12.5,
            pz0 + 1.2,
            pz1 - 1.2,
            thick=0.70,
            bevel=0.04,
            max_step=2.4,
            label="hv_warning",
        )

        # Massive outer flank heavy skirts + ceramic grounding insulators
        _side_plate(
            m,
            g,
            GRAPHITE,
            sgn,
            10.0,
            79.0,
            ly + 14.2,
            ly + 17.6,
            thick=0.38,
            bevel=0.06,
            max_step=2.2,
            label="flank_rail",
        )
        for sx0, sx1 in ((11.0, 26.5), (27.8, 43.3), (44.6, 60.1), (61.4, 77.0)):
            _side_plate(
                m,
                g,
                PLATE,
                sgn,
                sx0,
                sx1,
                ly + 6.5,
                ly + 15.8,
                thick=0.66,
                bevel=0.10,
                cut=0.8,
                max_step=2.4,
                label="heavy_skirt",
            )
            _side_plate(
                m,
                g,
                ALLOY,
                sgn,
                sx0 + 2.0,
                sx1 - 2.0,
                ly + 13.5,
                ly + 15.0,
                thick=0.84,
                bevel=0.05,
                max_step=2.4,
                label="skirt_rib",
            )
            _side_plate(
                m,
                g,
                RUBBER,
                sgn,
                sx0 + 0.6,
                sx1 - 0.6,
                ly + 2.4,
                ly + 5.6,
                thick=0.42,
                bevel=0.06,
                max_step=2.4,
                label="track_flap",
            )
        # Ceramic stand-off grounding lugs along outer sponson lip
        for ix in (20.0, 38.0, 56.0, 72.0):
            iz = (hz - 1.4) if sgn > 0 else (lz + 1.4)
            yt = g.top(ix, iz)
            if yt is not None:
                _safe_cylinder(
                    m,
                    IVORY,
                    1,
                    yt - 0.16,
                    yt + 0.68,
                    iz,
                    ix,
                    0.62,
                    sides=8,
                    bevel=0.06,
                    label="hv_insulator",
                )
                _safe_cylinder(
                    m,
                    COPPER,
                    1,
                    yt + 0.56,
                    yt + 0.88,
                    iz,
                    ix,
                    0.34,
                    sides=8,
                    bevel=0.04,
                    label="hv_cap",
                )

    # 2. Central armored prow glacis, driver optics & copper high-voltage power trunks
    prow_pts = [
        (cz - 9.2, 65.5),
        (cz + 9.2, 65.5),
        (cz + 6.8, 79.5),
        (cz - 6.8, 79.5),
    ]
    rp = _top_chevron(
        m,
        g,
        PLATE,
        prow_pts,
        thick=0.52,
        embed=0.22,
        bevel=0.09,
        max_step=2.4,
        min_cov=0.68,
        label="center_glacis",
    )
    if rp is not None:
        _, ym = rp
        _safe_box(
            m,
            ALLOY,
            (66.5, ym + 0.36, cz - 1.8),
            (78.5, ym + 0.72, cz + 1.8),
            bevel=0.07,
            cut=0.35,
            axis=1,
            label="prow_spine",
        )
    _optic_pod(
        m,
        g,
        64.0,
        69.5,
        cz - 3.6,
        cz + 3.6,
        facing_x=1,
        housing_mat=GRAPHITE,
        trim_mat=ALLOY,
        lens_mat=OPTIC,
        height=0.82,
        max_step=2.0,
    )
    _front_plate(
        m,
        g,
        STEEL,
        1,
        ly + 5.5,
        ly + 10.5,
        cz - 7.5,
        cz + 7.5,
        thick=0.62,
        bevel=0.08,
        cut=0.5,
        max_step=2.4,
        label="ram_bar",
    )

    # Twin insulated copper power trunk busbars along inner sponson channels
    for sgn in (-1, 1):
        zt = cz + sgn * 10.2
        y1 = g.top(22.0, zt)
        y2 = g.top(62.0, zt)
        if y1 is not None and y2 is not None and abs(y1 - y2) <= 2.2:
            max(y1, y2) + 0.44
            _safe_tube(m, COPPER, (21.5, y1 + 0.42, zt), (62.5, y2 + 0.42, zt), 0.44, sides=10)
            for cx_clamp in (28.0, 42.0, 56.0):
                ytc = g.top(cx_clamp, zt)
                if ytc is not None:
                    _safe_box(
                        m,
                        IVORY,
                        (cx_clamp - 0.65, ytc - 0.12, zt - 0.72),
                        (cx_clamp + 0.65, ytc + 0.92, zt + 0.72),
                        bevel=0.06,
                        label="busbar_clamp",
                    )

    # 3. Rear super-capacitor generator deck, cylindrical drums & exhaust louvers
    _top_slat_vent(
        m,
        g,
        8.5,
        22.5,
        cz - 14.5,
        cz - 6.0,
        slats=5,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=SLATE,
        accent_mat=COPPER,
        height=0.56,
        max_step=2.0,
    )
    _top_slat_vent(
        m,
        g,
        8.5,
        22.5,
        cz + 6.0,
        cz + 14.5,
        slats=5,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=SLATE,
        accent_mat=COPPER,
        height=0.56,
        max_step=2.0,
    )
    # Twin horizontal armored capacitor drums on rear central deck
    for sgn in (-1, 1):
        zd = cz + sgn * 3.1
        st = _sample_top(g, 9.0, 22.0, zd - 1.8, zd + 1.8, nx=4, nz=3)
        if st is not None and st[3] >= 0.75 and (st[1] - st[0]) <= 1.8:
            ym_d = st[1]
            _safe_cylinder(
                m,
                ALLOY,
                0,
                9.5,
                21.5,
                ym_d + 0.25,
                zd,
                0.85,
                sides=10,
                bevel=0.08,
                label="cap_drum",
            )
            _safe_cylinder(
                m,
                COPPER,
                0,
                12.2,
                13.8,
                ym_d + 0.25,
                zd,
                0.94,
                sides=10,
                bevel=0.04,
                label="cap_band",
            )
            _safe_cylinder(
                m,
                COPPER,
                0,
                17.2,
                18.8,
                ym_d + 0.25,
                zd,
                0.94,
                sides=10,
                bevel=0.04,
                label="cap_band",
            )
            _safe_cylinder(
                m,
                IVORY,
                0,
                14.8,
                16.2,
                ym_d + 0.25,
                zd,
                0.92,
                sides=10,
                bevel=0.04,
                label="cap_insul",
            )
    _front_plate(
        m,
        g,
        STEEL,
        -1,
        ly + 4.5,
        ly + 10.2,
        cz - 14.0,
        cz + 14.0,
        thick=0.55,
        bevel=0.08,
        cut=0.5,
        max_step=2.4,
        label="rear_beam",
    )
    for sgn in (-1, 1):
        ez0, ez1 = (cz + 6.5, cz + 13.0) if sgn > 0 else _mirror_z(cz, cz + 6.5, cz + 13.0)
        _front_plate(
            m,
            g,
            ORANGE,
            -1,
            ly + 10.5,
            ly + 12.6,
            ez0,
            ez1,
            thick=0.42,
            bevel=0.05,
            max_step=2.4,
            label="rear_caution",
        )


def _build_lightning_turret(m, g):
    _lx, ly, lz = g.lo
    _hx, hy, hz = g.hi
    cz = 0.5 * (lz + hz)
    wy = hy - ly

    # 1. Towering central Tesla / Arc Spire (x=32..54, z=16..38, rising up to y=60!)
    ring_specs = [
        (0.24, GRAPHITE, 0.62, 1.35),
        (0.38, COPPER, 0.68, 1.25),
        (0.51, IVORY, 0.56, 1.15),
        (0.64, COPPER, 0.68, 1.25),
        (0.76, ENERGY, 0.52, 1.05),
        (0.87, ALLOY, 0.62, 1.15),
    ]
    spire_slices = []
    for y_frac, mat_r, thick_r, h_ring in ring_specs:
        ys = ly + y_frac * wy
        sl = _probe_column_slice(g, ys, 31.0, 55.0, cz - 12.5, cz + 12.5)
        if sl is not None:
            sx0, sx1, sz0, sz1 = sl
            if sx1 - sx0 >= 4.0 and sz1 - sz0 >= 4.0:
                spire_slices.append((ys, sx0, sx1, sz0, sz1))
                cx_s = 0.5 * (sx0 + sx1)
                cz_s = 0.5 * (sz0 + sz1)
                rx = 0.5 * (sx1 - sx0) + thick_r
                rz = 0.5 * (sz1 - sz0) + thick_r
                # Octagonal bevelled high-voltage collar hugging actual spire slice
                _safe_box(
                    m,
                    mat_r,
                    (cx_s - rx, ys - 0.5 * h_ring, cz_s - rz),
                    (cx_s + rx, ys + 0.5 * h_ring, cz_s + rz),
                    bevel=0.10,
                    cut=0.28 * min(2.0 * rx, 2.0 * rz),
                    axis=1,
                    label="tesla_ring",
                )

    # 4 vertical Faraday cage armored buttress ribs climbing the spire corners
    if len(spire_slices) >= 2:
        y_b, bx0, bx1, bz0, bz1 = spire_slices[0]
        y_t, tx0, tx1, tz0, tz1 = spire_slices[-1]
        for ix, iz in ((-1, -1), (-1, 1), (1, -1), (1, 1)):
            p = (
                bx1 + 0.35 if ix > 0 else bx0 - 0.35,
                y_b - 1.2,
                bz1 + 0.35 if iz > 0 else bz0 - 0.35,
            )
            q = (
                tx1 + 0.25 if ix > 0 else tx0 - 0.25,
                y_t + 0.8,
                tz1 + 0.25 if iz > 0 else tz0 - 0.25,
            )
            _safe_tube(m, ALLOY, p, q, 0.52, sides=8)

    # Iconic top toroidal arc crown cap at spire apex
    apex_st = _sample_top(g, 35.0, 50.0, cz - 7.5, cz + 7.5, nx=5, nz=5)
    if apex_st is not None and apex_st[3] >= 0.45:
        y_apex = apex_st[1]
        # Find centroid of highest cells
        top_xs, top_zs = [], []
        for tx in _grid_samples(33.0, 52.0, 7):
            for tz in _grid_samples(cz - 8.0, cz + 8.0, 7):
                yv = g.top(tx, tz)
                if yv is not None and yv >= y_apex - 1.5:
                    top_xs.append(tx)
                    top_zs.append(tz)
        if top_xs:
            ax = sum(top_xs) / float(len(top_xs))
            az = sum(top_zs) / float(len(top_zs))
            r_cap = min(
                5.2, max(2.8, 0.5 * max(max(top_xs) - min(top_xs), max(top_zs) - min(top_zs)) + 0.6)
            )
            _safe_cylinder(
                m,
                GRAPHITE,
                1,
                y_apex - 0.25,
                y_apex + 0.48,
                az,
                ax,
                r_cap,
                sides=12,
                bevel=0.08,
                label="crown_base",
            )
            _safe_cylinder(
                m,
                COPPER,
                1,
                y_apex + 0.36,
                y_apex + 0.84,
                az,
                ax,
                r_cap * 0.82,
                sides=12,
                bevel=0.08,
                label="crown_toroid",
            )
            _safe_cylinder(
                m,
                ENERGY,
                1,
                y_apex + 0.68,
                y_apex + 1.04,
                az,
                ax,
                r_cap * 0.48,
                sides=12,
                bevel=0.06,
                label="crown_emitter",
            )

    # 2. Flanking armored capacitor wing-pods (z=10..17 & z=37..44) + ceramic bushings + copper jumpers
    for sgn in (-1, 1):
        cheek_xy = [
            (31.5, ly + 1.8),
            (51.5, ly + 1.5),
            (54.5, ly + 6.0),
            (49.5, ly + 12.5),
            (34.5, ly + 13.0),
        ]
        _side_chevron(
            m,
            g,
            PLATE,
            sgn,
            cheek_xy,
            thick=0.62,
            embed=0.24,
            bevel=0.10,
            max_step=3.0,
            min_cov=0.55,
            label="pod_armor",
        )
        _side_plate(
            m,
            g,
            GRAPHITE,
            sgn,
            34.0,
            50.0,
            ly + 3.0,
            ly + 7.2,
            thick=0.44,
            bevel=0.06,
            max_step=2.8,
            label="pod_frame",
        )
        _side_plate(
            m,
            g,
            ORANGE,
            sgn,
            36.0,
            48.0,
            ly + 3.8,
            ly + 5.2,
            thick=0.72,
            bevel=0.04,
            max_step=2.8,
            label="pod_warning",
        )
        # Vertical ceramic insulator stacks on wing-pod tops + copper busbar jumpers into spire
        z_pod = cz + sgn * 12.5
        for bx in (38.5, 46.0):
            yp = g.top(bx, z_pod)
            if yp is not None:
                _safe_cylinder(
                    m,
                    IVORY,
                    1,
                    yp - 0.18,
                    yp + 0.92,
                    z_pod,
                    bx,
                    0.88,
                    sides=10,
                    bevel=0.07,
                    label="pod_bushing",
                )
                _safe_cylinder(
                    m,
                    COPPER,
                    1,
                    yp + 0.78,
                    yp + 1.08,
                    z_pod,
                    bx,
                    0.52,
                    sides=10,
                    bevel=0.04,
                    label="bushing_tip",
                )
                # Jumper conduit into spire side
                z_in_e = g.edge(2, sgn, bx, yp + 0.5)
                if z_in_e is not None:
                    _safe_tube(
                        m,
                        COPPER,
                        (bx, yp + 0.86, z_pod),
                        (bx, yp + 0.86, cz + sgn * 7.2),
                        0.34,
                        sides=8,
                    )

    # Rear bustle transformer bank
    _front_plate(
        m,
        g,
        GRAPHITE,
        -1,
        ly + 3.0,
        ly + 15.0,
        cz - 8.5,
        cz + 8.5,
        thick=0.56,
        bevel=0.08,
        cut=0.6,
        max_step=2.6,
        label="rear_coil_bay",
    )
    _front_plate(
        m,
        g,
        COPPER,
        -1,
        ly + 5.0,
        ly + 12.5,
        cz - 6.0,
        cz - 1.5,
        thick=0.72,
        bevel=0.06,
        max_step=2.6,
        label="rear_busbar",
    )
    _front_plate(
        m,
        g,
        COPPER,
        -1,
        ly + 5.0,
        ly + 12.5,
        cz + 1.5,
        cz + 6.0,
        thick=0.72,
        bevel=0.06,
        max_step=2.6,
        label="rear_busbar",
    )

    # 3. Broad forward arc-projector boom & twin emitter rails (x=53..96)
    shroud_pts = [
        (cz - 8.2, 53.5),
        (cz + 8.2, 53.5),
        (cz + 6.4, 71.5),
        (cz - 6.4, 71.5),
    ]
    _top_chevron(
        m,
        g,
        PLATE,
        shroud_pts,
        thick=0.52,
        embed=0.22,
        bevel=0.09,
        max_step=2.4,
        min_cov=0.62,
        label="boom_shroud",
    )
    _optic_pod(
        m,
        g,
        54.5,
        60.5,
        cz + 4.0,
        cz + 8.2,
        facing_x=1,
        housing_mat=GRAPHITE,
        trim_mat=ALLOY,
        lens_mat=OPTIC,
        height=0.92,
        max_step=2.2,
    )

    # Central energy accelerator core & flanking copper arc rails along the forward boom (x=60..94)
    boom_c0 = _probe_barrel_station(g, 62.0, cz, 5.5)
    boom_c1 = _probe_barrel_station(g, 92.0, cz, 5.5)
    if boom_c0 is not None and boom_c1 is not None:
        # Transverse ceramic/graphite field-shaping yokes along the emitter boom
        for yx0, yx1 in ((64.0, 66.2), (72.5, 74.7), (81.0, 83.2), (89.0, 91.2)):
            st_y = _probe_barrel_station(g, 0.5 * (yx0 + yx1), cz, 9.5)
            if st_y is not None:
                yb, yt, zl, zh = st_y
                _safe_box(
                    m,
                    IVORY,
                    (yx0, yt - 0.14, zl - 0.35),
                    (yx1, yt + 0.68, zh + 0.35),
                    bevel=0.07,
                    cut=0.3,
                    axis=0,
                    label="arc_yoke",
                )
                _safe_box(
                    m,
                    GRAPHITE,
                    (yx0 + 0.35, yb - 0.35, zl - 0.45),
                    (yx1 - 0.35, yt + 0.40, zl + 0.35),
                    bevel=0.05,
                    label="arc_fin",
                )
                _safe_box(
                    m,
                    GRAPHITE,
                    (yx0 + 0.35, yb - 0.35, zh - 0.35),
                    (yx1 - 0.35, yt + 0.40, zh + 0.45),
                    bevel=0.05,
                    label="arc_fin",
                )
        # Twin upper copper discharge rails + central glowing energy bus
        for sgn in (-1, 1):
            zr = cz + sgn * 4.2
            yt_a = g.top(62.0, zr)
            yt_b = g.top(93.0, zr)
            if yt_a is not None and yt_b is not None:
                _safe_tube(
                    m, COPPER, (61.5, yt_a + 0.46, zr), (93.8, yt_b + 0.46, zr), 0.46, sides=10
                )
        yt_ca = g.top(62.0, cz)
        yt_cb = g.top(93.5, cz)
        if yt_ca is not None and yt_cb is not None:
            _safe_tube(m, ENERGY, (62.0, yt_ca + 0.36, cz), (94.0, yt_cb + 0.36, cz), 0.38, sides=8)

    # Outer lateral emitter wing-rails (matches the wider '22333' lobes at z~14..21 & z~33..40)
    for sgn in (-1, 1):
        z_wing = cz + sgn * 10.2
        st_w = _sample_top(g, 76.0, 94.0, z_wing - 2.2, z_wing + 2.2, nx=4, nz=3)
        if st_w is not None and st_w[3] >= 0.60 and (st_w[1] - st_w[0]) <= 2.2:
            _safe_box(
                m,
                ALLOY,
                (76.5, st_w[0] - 0.16, z_wing - 1.5),
                (94.2, st_w[1] + 0.48, z_wing + 1.5),
                bevel=0.07,
                cut=0.3,
                axis=1,
                label="outer_arc_rail",
            )
            _safe_box(
                m,
                ENERGY,
                (86.0, st_w[1] + 0.32, z_wing - 0.55),
                (94.6, st_w[1] + 0.68, z_wing + 0.55),
                bevel=0.04,
                label="outer_arc_tip",
            )

    # Muzzle discharge focal fork cap at x=92.5..96
    mf = _front_plate(
        m,
        g,
        GRAPHITE,
        1,
        ly + 7.5,
        ly + 13.5,
        cz - 8.5,
        cz + 8.5,
        thick=0.52,
        bevel=0.07,
        max_step=2.5,
        min_cov=0.55,
        label="muzzle_fork",
    )
    if mf is not None:
        mx_out, _ = mf
        for sgn in (-1, 0, 1):
            _safe_cylinder(
                m,
                COPPER if sgn != 0 else ENERGY,
                0,
                mx_out - 0.25,
                mx_out + 0.35,
                ly + 10.5,
                cz + sgn * 5.0,
                0.72 if sgn != 0 else 0.92,
                sides=10,
                bevel=0.05,
                label="arc_node",
            )


# =============================================================================
# UNIT 3: EIDOLON TANK (Stealth / Phase-Optic Catamaran Hover Tank, Year 2500)
# =============================================================================


def _build_eidolon_hull(m, g):
    _lx, ly, lz = g.lo
    _hx, _hy, hz = g.hi
    cz = 0.5 * (lz + hz)

    # 1. Twin sweeping outer hover nacelles (z=2..13 & z=41..52, x=12..52)
    for sgn in (-1, 1):
        z_in = cz + sgn * 15.2
        z_mid = cz + sgn * 19.6
        z_out = cz + sgn * 23.6
        # Forward swept stealth nacelle cowling
        fwd_nac = [
            (z_in, 32.5),
            (z_out, 32.5),
            (z_mid + sgn * 1.6, 50.5),
            (z_in + sgn * 1.4, 51.0),
        ]
        _top_chevron(
            m,
            g,
            PLATE,
            fwd_nac,
            thick=0.44,
            embed=0.18,
            bevel=0.07,
            max_step=1.8,
            min_cov=0.65,
            label="nacelle_fwd",
        )
        # Rear swept stealth nacelle cowling
        aft_nac = [
            (z_in + sgn * 1.2, 13.8),
            (z_mid + sgn * 1.8, 14.2),
            (z_out, 31.2),
            (z_in, 31.2),
        ]
        _top_chevron(
            m,
            g,
            PLATE,
            aft_nac,
            thick=0.44,
            embed=0.18,
            bevel=0.07,
            max_step=1.8,
            min_cov=0.65,
            label="nacelle_aft",
        )
        # Crisp ivory stealth ridge trim along nacelle crest
        _top_plate(
            m,
            g,
            IVORY,
            17.5,
            47.5,
            z_mid - 0.65,
            z_mid + 0.65,
            thick=0.58,
            bevel=0.04,
            max_step=1.8,
            label="nacelle_ridge",
        )

        # Recessed phase-lift ENERGY glow cells framed along outer nacelle shoulder
        z_glow = cz + sgn * 21.8
        for gx0, gx1 in ((18.5, 25.5), (27.5, 34.5), (36.5, 43.5)):
            rg = _top_plate(
                m,
                g,
                GRAPHITE,
                gx0,
                gx1,
                z_glow - 0.95,
                z_glow + 0.95,
                thick=0.34,
                bevel=0.04,
                max_step=1.8,
                label="lift_cell_frame",
            )
            if rg is not None:
                yh, _ = rg
                _safe_box(
                    m,
                    ENERGY,
                    (gx0 + 0.55, yh - 0.08, z_glow - 0.42),
                    (gx1 - 0.55, yh + 0.16, z_glow + 0.42),
                    bevel=0.03,
                    label="lift_energy",
                )

        # Outer stealth flank chine & hover-skirt louver panel
        flank_xy = [
            (15.5, ly + 5.2),
            (48.5, ly + 5.2),
            (51.0, ly + 9.2),
            (46.0, ly + 11.6),
            (17.5, ly + 11.6),
        ]
        _side_chevron(
            m,
            g,
            PLATE,
            sgn,
            flank_xy,
            thick=0.46,
            embed=0.18,
            bevel=0.07,
            max_step=2.2,
            min_cov=0.60,
            label="nacelle_chine",
        )
        _side_slat_vent(
            m,
            g,
            sgn,
            21.0,
            43.5,
            ly + 2.0,
            ly + 5.0,
            slats=6,
            frame_mat=GRAPHITE,
            slat_mat=SLATE,
            accent_mat=ENERGY,
            thick=0.40,
            max_step=2.2,
        )

        # Forward aerodynamic intake shroud + splitter vane + optic nav slit
        iz0, iz1 = (z_in + 1.0, z_out - 0.8) if sgn > 0 else (z_out + 0.8, z_in - 1.0)
        ri = _front_plate(
            m,
            g,
            GRAPHITE,
            1,
            ly + 4.2,
            ly + 10.2,
            iz0,
            iz1,
            thick=0.48,
            bevel=0.07,
            cut=0.4,
            max_step=2.2,
            min_cov=0.60,
            label="intake_shroud",
        )
        if ri is not None:
            ix_out, _ = ri
            _safe_box(
                m,
                ALLOY,
                (ix_out - 0.30, ly + 6.9, iz0 + 0.7),
                (ix_out + 0.14, ly + 7.5, iz1 - 0.7),
                bevel=0.03,
                label="intake_vane",
            )
            _safe_box(
                m,
                OPTIC,
                (ix_out - 0.15, ly + 8.8, iz0 + 1.2),
                (ix_out + 0.16, ly + 9.4, iz1 - 1.2),
                bevel=0.02,
                label="nav_slit",
            )
        # Rear vector thruster exhaust nozzle
        re = _front_plate(
            m,
            g,
            GRAPHITE,
            -1,
            ly + 4.5,
            ly + 10.0,
            iz0 + 0.4,
            iz1 - 0.4,
            thick=0.48,
            bevel=0.07,
            cut=0.4,
            max_step=2.2,
            min_cov=0.60,
            label="thruster_nozzle",
        )
        if re is not None:
            ex_out, _ = re
            _safe_box(
                m,
                ENERGY,
                (ex_out - 0.14, ly + 6.4, iz0 + 1.4),
                (ex_out + 0.18, ly + 8.0, iz1 - 1.4),
                bevel=0.03,
                label="thruster_glow",
            )

    # 2. Wing bridges joining outer nacelles to central delta hull (z=13..19 & z=35..41)
    for sgn in (-1, 1):
        wz0, wz1 = (cz + 9.0, cz + 14.5) if sgn > 0 else _mirror_z(cz, cz + 9.0, cz + 14.5)
        _top_plate(
            m,
            g,
            SLATE,
            13.0,
            27.5,
            wz0,
            wz1,
            thick=0.38,
            bevel=0.07,
            cut=0.4,
            max_step=1.6,
            label="wing_bridge_aft",
        )
        _top_plate(
            m,
            g,
            PLATE,
            29.0,
            46.5,
            wz0,
            wz1,
            thick=0.42,
            bevel=0.07,
            cut=0.45,
            max_step=1.6,
            label="wing_bridge_fwd",
        )
        _top_slat_vent(
            m,
            g,
            15.0,
            25.5,
            wz0 + 0.8,
            wz1 - 0.8,
            slats=4,
            along_x=True,
            frame_mat=GRAPHITE,
            slat_mat=ALLOY,
            accent_mat=None,
            height=0.46,
            max_step=1.6,
        )
        _top_plate(
            m,
            g,
            IVORY,
            47.2,
            52.5,
            wz0 + 1.0,
            wz1 - 1.0,
            thick=0.38,
            bevel=0.05,
            cut=0.3,
            max_step=1.8,
            label="wing_leading_trim",
        )

    # 3. Central delta stealth hull, panoramic sensor visor & rear gravitic diffuser
    prow_pts = [
        (cz - 8.0, 44.0),
        (cz + 8.0, 44.0),
        (cz + 5.2, 58.2),
        (cz - 5.2, 58.2),
    ]
    rp = _top_chevron(
        m,
        g,
        PLATE,
        prow_pts,
        thick=0.46,
        embed=0.18,
        bevel=0.08,
        max_step=1.8,
        min_cov=0.68,
        label="stealth_prow",
    )
    if rp is not None:
        _, ym = rp
        _safe_box(
            m,
            IVORY,
            (45.2, ym + 0.34, cz - 1.2),
            (56.8, ym + 0.64, cz + 1.2),
            bevel=0.05,
            cut=0.25,
            axis=1,
            label="prow_crest",
        )
    # Recessed wrap-around stealth GLASS/OPTIC visor bar on forward delta nose
    _front_plate(
        m,
        g,
        GRAPHITE,
        1,
        ly + 4.8,
        ly + 9.2,
        cz - 6.8,
        cz + 6.8,
        thick=0.44,
        bevel=0.06,
        cut=0.35,
        max_step=2.0,
        label="visor_bezel",
    )
    _front_plate(
        m,
        g,
        OPTIC,
        1,
        ly + 6.4,
        ly + 8.0,
        cz - 5.6,
        cz + 5.6,
        thick=0.58,
        bevel=0.03,
        max_step=2.0,
        label="visor_slit",
    )

    # Central raised turret-plinth collar trim
    _top_plate(
        m,
        g,
        SLATE,
        22.5,
        43.0,
        cz - 8.6,
        cz - 6.2,
        thick=0.38,
        bevel=0.06,
        cut=0.3,
        max_step=1.6,
        label="plinth_trim",
    )
    _top_plate(
        m,
        g,
        SLATE,
        22.5,
        43.0,
        cz + 6.2,
        cz + 8.6,
        thick=0.38,
        bevel=0.06,
        cut=0.3,
        max_step=1.6,
        label="plinth_trim",
    )

    # Rear gravitic diffuser deck + twin dorsal stabilizer fins
    _top_slat_vent(
        m,
        g,
        7.5,
        19.5,
        cz - 6.8,
        cz + 6.8,
        slats=5,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=SLATE,
        accent_mat=ENERGY,
        height=0.50,
        max_step=1.6,
    )
    for sgn in (-1, 1):
        zf = cz + sgn * 7.6
        st_f = _sample_top(g, 8.0, 19.5, zf - 0.6, zf + 0.6, nx=4, nz=2)
        if st_f is not None and st_f[3] >= 0.70 and (st_f[1] - st_f[0]) <= 1.5:
            fin_xy = [
                (8.5, st_f[0] - 0.16),
                (19.0, st_f[0] - 0.16),
                (16.5, st_f[1] + 0.88),
                (9.8, st_f[1] + 0.72),
            ]
            _safe_extrusion(
                m, ALLOY, 2, zf - 0.34, zf + 0.34, fin_xy, bevel=0.05, label="dorsal_fin"
            )
    _front_plate(
        m,
        g,
        GRAPHITE,
        -1,
        ly + 4.0,
        ly + 8.8,
        cz - 7.5,
        cz + 7.5,
        thick=0.46,
        bevel=0.06,
        cut=0.35,
        max_step=2.0,
        label="aft_diffuser",
    )
    _front_plate(
        m,
        g,
        ENERGY,
        -1,
        ly + 5.8,
        ly + 7.2,
        cz - 5.2,
        cz + 5.2,
        thick=0.58,
        bevel=0.03,
        max_step=2.0,
        label="aft_core_slit",
    )


def _build_eidolon_turret(m, g):
    _lx, ly, lz = g.lo
    hx, _hy, hz = g.hi
    cz = 0.5 * (lz + hz)

    # 1. Central faceted phase-core crown (x=23..43, z=19..35)
    crown_pts = [
        (cz - 5.2, 24.5),
        (cz + 5.2, 24.5),
        (cz + 6.6, 32.5),
        (cz + 4.4, 41.2),
        (cz - 4.4, 41.2),
        (cz - 6.6, 32.5),
    ]
    rc = _top_chevron(
        m,
        g,
        PLATE,
        crown_pts,
        thick=0.42,
        embed=0.18,
        bevel=0.07,
        max_step=1.8,
        min_cov=0.68,
        label="phase_crown",
    )
    if rc is not None:
        yc_hi, _ = rc
        # Octagonal phase-resonator ring + glowing core dome + 4 magnetic clamp prongs
        _safe_cylinder(
            m,
            GRAPHITE,
            1,
            yc_hi - 0.12,
            yc_hi + 0.34,
            cz,
            32.8,
            3.65,
            sides=8,
            bevel=0.06,
            label="resonator_ring",
        )
        _safe_cylinder(
            m,
            ENERGY,
            1,
            yc_hi + 0.18,
            yc_hi + 0.46,
            cz,
            32.8,
            2.75,
            sides=8,
            bevel=0.04,
            label="resonator_glow",
        )
        _safe_cylinder(
            m,
            CORE,
            1,
            yc_hi + 0.30,
            yc_hi + 0.62,
            cz,
            32.8,
            1.45,
            sides=10,
            bevel=0.06,
            label="phase_core",
        )
        for ang_deg in (45, 135, 225, 315):
            rad = math.radians(ang_deg)
            px = 32.8 + 3.2 * math.cos(rad)
            pz = cz + 3.2 * math.sin(rad)
            qx = 32.8 + 1.55 * math.cos(rad)
            qz = cz + 1.55 * math.sin(rad)
            _safe_tube(m, ALLOY, (px, yc_hi + 0.28, pz), (qx, yc_hi + 0.54, qz), 0.28, sides=6)
    # Rear panoramic stealth optic visor on crown aft edge
    _optic_pod(
        m,
        g,
        23.0,
        27.2,
        cz - 3.6,
        cz + 3.6,
        facing_x=-1,
        housing_mat=GRAPHITE,
        trim_mat=IVORY,
        lens_mat=GLASS,
        height=0.62,
        max_step=1.8,
    )
    _front_plate(
        m,
        g,
        GRAPHITE,
        -1,
        ly + 2.0,
        ly + 6.2,
        cz - 5.2,
        cz + 5.2,
        thick=0.42,
        bevel=0.06,
        cut=0.35,
        max_step=2.0,
        label="crown_aft",
    )

    # 2. Swept lateral sensor / stabilizer winglets (z=3..14 & z=40..51, x=19..41)
    for sgn in (-1, 1):
        z_root = cz + sgn * 13.5
        z_tip = cz + sgn * 22.8
        wing_pts = [
            (z_root, 20.5),
            (z_tip, 22.5),
            (z_tip, 36.5),
            (z_root, 39.2),
        ]
        rw = _top_chevron(
            m,
            g,
            PLATE,
            wing_pts,
            thick=0.40,
            embed=0.16,
            bevel=0.07,
            max_step=1.8,
            min_cov=0.58,
            label="turret_winglet",
        )
        if rw is not None:
            yw_hi, _ = rw
            # Transverse heat-dissipation micro-slats
            for sx in (24.5, 28.5, 32.5):
                za0, za1 = (z_root + 1.4, z_tip - 1.6) if sgn > 0 else (z_tip + 1.6, z_root - 1.4)
                _safe_box(
                    m,
                    ALLOY,
                    (sx, yw_hi - 0.08, za0),
                    (sx + 1.1, yw_hi + 0.16, za1),
                    bevel=0.03,
                    label="wing_slat",
                )
        # Outer winglet tip optic housing + ivory leading-edge cap
        _side_plate(
            m,
            g,
            GRAPHITE,
            sgn,
            23.0,
            35.5,
            ly + 0.8,
            ly + 3.2,
            thick=0.42,
            bevel=0.05,
            max_step=2.0,
            min_cov=0.55,
            label="wingtip_pod",
        )
        _side_plate(
            m,
            g,
            OPTIC,
            sgn,
            26.0,
            33.0,
            ly + 1.4,
            ly + 2.5,
            thick=0.54,
            bevel=0.03,
            max_step=2.0,
            min_cov=0.55,
            label="wingtip_sensor",
        )
        tz0, tz1 = (z_root + 1.0, z_tip - 0.8) if sgn > 0 else (z_tip + 0.8, z_root - 1.0)
        _front_plate(
            m,
            g,
            IVORY,
            1,
            ly + 0.8,
            ly + 3.2,
            tz0,
            tz1,
            thick=0.40,
            bevel=0.05,
            max_step=2.2,
            min_cov=0.55,
            label="wing_le_trim",
        )

    # 3. Twin forward phase-emitter prongs (z~15..22 & z~32..39, x=43..71)
    # Probed independently per prong so open centerline gap (z~23..31) stays completely clear!
    for sgn in (-1, 1):
        z_prong = cz + sgn * 8.4
        # Probe prong stations from root (x=44) to tip (x=69)
        _probe_barrel_station(g, 46.0, z_prong, 4.2)
        st_mid = _probe_barrel_station(g, 57.5, z_prong, 4.2)
        st_tip = _probe_barrel_station(g, 68.0, z_prong, 4.2)
        if st_mid is None and st_tip is None:
            continue
        ref = st_mid if st_mid is not None else st_tip
        yb_m, yt_m, zl_m, zh_m = ref
        zc_p = 0.5 * (zl_m + zh_m)
        # Upper stealth armor shroud along prong
        p_pts = [
            (zl_m + 0.2, 44.5),
            (zh_m - 0.2, 44.5),
            (zc_p + 2.0, 67.5),
            (zc_p - 2.0, 67.5),
        ]
        rp = _top_chevron(
            m,
            g,
            PLATE,
            p_pts,
            thick=0.44,
            embed=0.18,
            bevel=0.07,
            max_step=2.0,
            min_cov=0.60,
            label="prong_cowling",
        )
        if rp is not None:
            yp_hi, _ = rp
            _safe_box(
                m,
                IVORY,
                (46.5, yp_hi - 0.06, zc_p - 0.52),
                (65.5, yp_hi + 0.18, zc_p + 0.52),
                bevel=0.04,
                label="prong_ridge",
            )
        # Outer flank stealth armor plate on each prong
        _side_plate(
            m,
            g,
            PLATE,
            sgn,
            45.0,
            66.5,
            yb_m + 0.4,
            yt_m - 0.3,
            thick=0.44,
            bevel=0.07,
            cut=0.35,
            max_step=2.2,
            min_cov=0.58,
            label="prong_outer",
        )
        _side_plate(
            m,
            g,
            SLATE,
            sgn,
            47.0,
            64.5,
            yb_m + 0.8,
            yb_m + 2.2,
            thick=0.56,
            bevel=0.05,
            max_step=2.2,
            min_cov=0.58,
            label="prong_chine",
        )

        # INNER facing phase-focusing rails facing the open center gap!
        z_inner = zl_m if sgn > 0 else zh_m
        in_dir = -sgn
        # Recessed dark channel flush on inner wall + 3 glowing ENERGY phase-emitter strips + ALLOY focusing teeth
        z_ch0 = min(z_inner - in_dir * 0.16, z_inner + in_dir * 0.36)
        z_ch1 = max(z_inner - in_dir * 0.16, z_inner + in_dir * 0.36)
        _safe_box(
            m,
            GRAPHITE,
            (47.5, yb_m + 0.6, z_ch0),
            (67.5, yt_m - 0.5, z_ch1),
            bevel=0.04,
            label="phase_channel",
        )
        z_e0 = min(z_inner + in_dir * 0.18, z_inner + in_dir * 0.50)
        z_e1 = max(z_inner + in_dir * 0.18, z_inner + in_dir * 0.50)
        for ex0, ex1 in ((49.0, 53.8), (55.2, 60.0), (61.4, 66.2)):
            _safe_box(
                m,
                ENERGY,
                (ex0, yb_m + 1.2, z_e0),
                (ex1, yt_m - 1.1, z_e1),
                bevel=0.03,
                label="phase_rail",
            )
        for tx in (54.5, 60.7, 66.8):
            z_t0 = min(z_inner + in_dir * 0.05, z_inner + in_dir * 0.62)
            z_t1 = max(z_inner + in_dir * 0.05, z_inner + in_dir * 0.62)
            _safe_box(
                m,
                ALLOY,
                (tx - 0.45, yb_m + 0.5, z_t0),
                (tx + 0.45, yt_m - 0.4, z_t1),
                bevel=0.04,
                label="focus_tooth",
            )

        # Prong tip focal emitter cap (x=66.5..71)
        if st_tip is not None:
            tyb, tyt, tzl, tzh = st_tip
            _safe_box(
                m,
                ALLOY,
                (66.8, tyb - 0.30, tzl - 0.32),
                (hx - 0.15, tyt + 0.32, tzh + 0.32),
                bevel=0.07,
                cut=0.32,
                axis=0,
                label="prong_tip_shroud",
            )
            _safe_cylinder(
                m,
                OPTIC,
                0,
                hx - 0.45,
                hx + 0.25,
                0.5 * (tyb + tyt),
                0.5 * (tzl + tzh),
                0.72,
                sides=8,
                bevel=0.04,
                label="prong_emitter_lens",
            )


# =============================================================================
# UNIT 4: ARTILLERY (Tier-1 Mobile Siege Howitzer SPG, Year 2500)
# =============================================================================


def _build_artillery_hull(m, g):
    _lx, ly, lz = g.lo
    _hx, _hy, hz = g.hi
    cz = 0.5 * (lz + hz)

    # 1. Forward engine deck radiator louvers & armored driver cab (x=45..59)
    _top_slat_vent(
        m,
        g,
        46.5,
        55.8,
        cz - 8.2,
        cz - 0.6,
        slats=5,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=ALLOY,
        accent_mat=COPPER,
        height=0.50,
        max_step=1.8,
    )
    _top_plate(
        m,
        g,
        PLATE,
        46.5,
        55.5,
        cz + 0.8,
        cz + 8.4,
        thick=0.44,
        bevel=0.07,
        cut=0.4,
        max_step=1.8,
        label="driver_cab",
    )
    _optic_pod(
        m,
        g,
        50.8,
        55.2,
        cz + 2.2,
        cz + 7.2,
        facing_x=1,
        housing_mat=GRAPHITE,
        trim_mat=ALLOY,
        lens_mat=GLASS,
        height=0.72,
        max_step=1.8,
    )
    # Heavy front bumper beam, rubber bump pads, headlights & hazard markers
    _front_plate(
        m,
        g,
        STEEL,
        1,
        ly + 4.2,
        ly + 8.2,
        cz - 10.5,
        cz + 10.5,
        thick=0.52,
        bevel=0.07,
        cut=0.4,
        max_step=2.2,
        label="spg_bumper",
    )
    for sgn in (-1, 1):
        pz0, pz1 = (cz + 7.2, cz + 10.2) if sgn > 0 else _mirror_z(cz, cz + 7.2, cz + 10.2)
        _front_plate(
            m,
            g,
            RUBBER,
            1,
            ly + 4.6,
            ly + 7.8,
            pz0,
            pz1,
            thick=0.66,
            bevel=0.05,
            max_step=2.2,
            label="bump_pad",
        )
        lz0, lz1 = (cz + 10.6, hz - 1.4) if sgn > 0 else _mirror_z(cz, cz + 10.6, hz - 1.4)
        _front_plate(
            m,
            g,
            ORANGE,
            1,
            ly + 6.0,
            ly + 7.8,
            lz0,
            lz1,
            thick=0.44,
            bevel=0.04,
            max_step=2.2,
            label="clearance_mark",
        )
        _optic_pod(
            m,
            g,
            54.0,
            57.5,
            lz0,
            lz1,
            facing_x=1,
            housing_mat=GRAPHITE,
            trim_mat=STEEL,
            lens_mat=OPTIC,
            height=0.62,
            max_step=2.0,
        )

    # 2. Track sponsons, stowage bins, steel grab rails & roadwheel hub caps
    for sgn in (-1, 1):
        uz0, uz1 = (hz - 4.8, hz - 0.8) if sgn > 0 else (lz + 0.8, lz + 4.8)
        for bx0, bx1 in ((15.5, 28.5), (30.5, 43.5)):
            rb = _top_plate(
                m,
                g,
                SLATE,
                bx0,
                bx1,
                uz0,
                uz1,
                thick=0.48,
                bevel=0.07,
                cut=0.35,
                max_step=1.8,
                label="ammo_stowage",
            )
            if rb is not None:
                yh, _ = rb
                _safe_box(
                    m,
                    ALLOY,
                    (bx0 + 1.4, yh - 0.06, 0.5 * (uz0 + uz1) - 0.45),
                    (bx1 - 1.4, yh + 0.16, 0.5 * (uz0 + uz1) + 0.45),
                    bevel=0.03,
                    label="stow_latch",
                )
        # Heavy flank side-skirt boxes
        _side_plate(
            m,
            g,
            GRAPHITE,
            sgn,
            4.0,
            54.0,
            ly + 7.4,
            ly + 9.8,
            thick=0.30,
            bevel=0.05,
            max_step=2.0,
            label="chassis_rail",
        )
        for sx0, sx1 in ((5.0, 16.5), (17.5, 29.0), (30.0, 41.5), (42.5, 53.5)):
            _side_plate(
                m,
                g,
                PLATE,
                sgn,
                sx0,
                sx1,
                ly + 4.2,
                ly + 9.2,
                thick=0.48,
                bevel=0.07,
                cut=0.4,
                max_step=2.0,
                label="spg_skirt",
            )
            _side_plate(
                m,
                g,
                RUBBER,
                sgn,
                sx0 + 0.8,
                sx1 - 0.8,
                ly + 1.8,
                ly + 3.8,
                thick=0.32,
                bevel=0.04,
                max_step=2.0,
                label="spg_mudflap",
            )
        for wx_c in (11.0, 23.0, 35.0, 47.0):
            st = _sample_edge(g, 2, sgn, wx_c - 1.2, wx_c + 1.2, ly + 2.2, ly + 4.0, na=3, nb=3)
            if st is not None and st[3] >= 0.7:
                if sgn > 0:
                    _safe_cylinder(
                        m,
                        ALLOY,
                        2,
                        st[0] - 0.12,
                        st[1] + 0.52,
                        wx_c,
                        ly + 3.1,
                        0.96,
                        sides=8,
                        bevel=0.05,
                        label="bogie_cap",
                    )
                else:
                    _safe_cylinder(
                        m,
                        ALLOY,
                        2,
                        st[0] - 0.52,
                        st[1] + 0.12,
                        wx_c,
                        ly + 3.1,
                        0.96,
                        sides=8,
                        bevel=0.05,
                        label="bogie_cap",
                    )

    # 3. Rear hydraulic recoil-spade stabilizer deck (x=0..15)
    for sgn in (-1, 1):
        spz0, spz1 = (cz + 4.2, cz + 10.6) if sgn > 0 else _mirror_z(cz, cz + 4.2, cz + 10.6)
        rs = _top_plate(
            m,
            g,
            ALLOY,
            1.5,
            11.8,
            spz0,
            spz1,
            thick=0.52,
            bevel=0.08,
            cut=0.4,
            max_step=1.8,
            label="spade_housing",
        )
        if rs is not None:
            yh, _ = rs
            zc_s = 0.5 * (spz0 + spz1)
            _piston_strut(
                m,
                (11.2, yh + 0.18, zc_s),
                (2.2, yh + 0.28, zc_s),
                r_outer=0.38,
                r_inner=0.22,
                mat_body=GRAPHITE,
                mat_rod=STEEL,
            )
            _safe_box(
                m,
                ORANGE,
                (2.2, yh - 0.06, spz0 + 0.6),
                (4.2, yh + 0.16, spz1 - 0.6),
                bevel=0.03,
                label="spade_caution",
            )
    # Central rear ammunition resupply hatch
    rh = _top_plate(
        m,
        g,
        PLATE,
        2.0,
        12.2,
        cz - 3.4,
        cz + 3.4,
        thick=0.42,
        bevel=0.07,
        cut=0.35,
        max_step=1.6,
        label="ammo_hatch",
    )
    if rh is not None:
        yh, _ = rh
        _safe_box(
            m,
            GRAPHITE,
            (3.2, yh - 0.06, cz - 2.2),
            (10.8, yh + 0.14, cz + 2.2),
            bevel=0.04,
            label="hatch_recess",
        )
        _safe_cylinder(
            m,
            STEEL,
            2,
            cz - 2.4,
            cz + 2.4,
            11.4,
            yh + 0.06,
            0.26,
            sides=8,
            bevel=0.03,
            label="hatch_pin",
        )
    # Serrated rear recoil spade transom blade
    _front_plate(
        m,
        g,
        STEEL,
        -1,
        ly + 2.5,
        ly + 8.8,
        cz - 11.2,
        cz + 11.2,
        thick=0.56,
        bevel=0.08,
        cut=0.45,
        max_step=2.0,
        label="spade_blade",
    )
    _front_plate(
        m,
        g,
        ORANGE,
        -1,
        ly + 7.2,
        ly + 8.5,
        cz - 9.8,
        cz - 4.2,
        thick=0.70,
        bevel=0.04,
        max_step=2.0,
        label="spade_stripe",
    )
    _front_plate(
        m,
        g,
        ORANGE,
        -1,
        ly + 7.2,
        ly + 8.5,
        cz + 4.2,
        cz + 9.8,
        thick=0.70,
        bevel=0.04,
        max_step=2.0,
        label="spade_stripe",
    )


def _build_artillery_turret(m, g):
    _lx, ly, lz = g.lo
    hx, _hy, hz = g.hi
    cz = 0.5 * (lz + hz)

    # 1. Boxy armored breech & autoloader casemate (x=13..44, z=6..24)
    for sgn in (-1, 1):
        _side_plate(
            m,
            g,
            PLATE,
            sgn,
            14.5,
            28.5,
            ly + 1.8,
            ly + 8.2,
            thick=0.50,
            bevel=0.08,
            cut=0.45,
            max_step=2.2,
            label="casemate_aft",
        )
        _side_plate(
            m,
            g,
            PLATE,
            sgn,
            29.5,
            42.5,
            ly + 1.8,
            ly + 8.4,
            thick=0.50,
            bevel=0.08,
            cut=0.45,
            max_step=2.2,
            label="casemate_fwd",
        )
        _side_plate(
            m,
            g,
            GRAPHITE,
            sgn,
            15.0,
            42.0,
            ly + 1.5,
            ly + 3.2,
            thick=0.62,
            bevel=0.05,
            max_step=2.2,
            label="casemate_sill",
        )
        _side_plate(
            m,
            g,
            ALLOY,
            sgn,
            28.2,
            29.8,
            ly + 2.2,
            ly + 8.0,
            thick=0.64,
            bevel=0.04,
            max_step=2.2,
            label="casemate_rib",
        )

    # Rear autoloader ammunition bustle doors & hazard stripe
    _front_plate(
        m,
        g,
        ALLOY,
        -1,
        ly + 2.2,
        ly + 8.0,
        cz - 7.6,
        cz - 0.6,
        thick=0.48,
        bevel=0.07,
        cut=0.35,
        max_step=2.0,
        label="autoloader_door",
    )
    _front_plate(
        m,
        g,
        ALLOY,
        -1,
        ly + 2.2,
        ly + 8.0,
        cz + 0.6,
        cz + 7.6,
        thick=0.48,
        bevel=0.07,
        cut=0.35,
        max_step=2.0,
        label="autoloader_door",
    )
    _front_plate(
        m,
        g,
        GRAPHITE,
        -1,
        ly + 4.2,
        ly + 6.4,
        cz - 6.6,
        cz + 6.6,
        thick=0.60,
        bevel=0.04,
        max_step=2.0,
        label="bustle_bar",
    )
    _front_plate(
        m,
        g,
        ORANGE,
        -1,
        ly + 2.6,
        ly + 3.8,
        cz - 6.8,
        cz + 6.8,
        thick=0.60,
        bevel=0.03,
        max_step=2.0,
        label="ammo_stripe",
    )

    # Casemate roof armor, breech exhaust vent, commander hatch & ballistic fire-control pod
    _top_plate(
        m,
        g,
        PLATE,
        15.5,
        38.5,
        cz - 6.5,
        cz + 6.5,
        thick=0.38,
        bevel=0.07,
        cut=0.5,
        max_step=1.8,
        label="casemate_roof",
    )
    _top_slat_vent(
        m,
        g,
        16.0,
        25.5,
        cz - 6.2,
        cz - 1.2,
        slats=4,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=SLATE,
        accent_mat=None,
        height=0.48,
        max_step=1.6,
    )
    _cupola_assembly(
        m, g, 21.5, cz + 3.6, 2.2, mat_ring=PLATE, mat_hatch=ALLOY, mat_optic=OPTIC, height=0.74
    )
    # Right-side ballistic fire-control rangefinder & weather mast
    _optic_pod(
        m,
        g,
        31.0,
        38.5,
        cz + 2.8,
        cz + 7.4,
        facing_x=1,
        housing_mat=GRAPHITE,
        trim_mat=ALLOY,
        lens_mat=DISPLAY,
        height=0.86,
        max_step=1.8,
    )
    ym_m = g.top(26.5, cz + 6.2)
    if ym_m is not None:
        _safe_cylinder(
            m,
            ALLOY,
            1,
            ym_m - 0.16,
            ym_m + 0.52,
            cz + 6.2,
            26.5,
            0.44,
            sides=8,
            bevel=0.04,
            label="met_base",
        )
        _safe_cylinder(
            m,
            STEEL,
            1,
            ym_m + 0.44,
            ym_m + 1.06,
            cz + 6.2,
            26.5,
            0.18,
            sides=8,
            bevel=0.02,
            label="met_mast",
        )

    # 2. Gun elevation cradle, calibrated trunnion sectors & twin hydraulic recoil recuperators
    b_root = _probe_barrel_station(g, 43.5, cz, 4.0)
    b_mid = _probe_barrel_station(g, 51.0, cz, 4.0)
    b_tip = _probe_barrel_station(g, 58.0, cz, 4.0)
    if b_root is not None:
        rb0, rt0, rzl, rzh = b_root
        ryc = 0.5 * (rb0 + rt0)
        0.5 * (rzl + rzh)
        # Trunnion elevation hubs + amber calibration arcs flanking the cradle
        for sgn in (-1, 1):
            z_tr = (rzh + 0.42) if sgn > 0 else (rzl - 0.42)
            _safe_cylinder(
                m,
                STEEL,
                2,
                z_tr - 0.45,
                z_tr + 0.45,
                38.5,
                ryc - 0.4,
                1.35,
                sides=10,
                bevel=0.07,
                label="trunnion_hub",
            )
            _safe_box(
                m,
                ORANGE,
                (36.8, ryc - 1.2, z_tr - 0.56),
                (40.2, ryc - 0.55, z_tr + 0.56),
                bevel=0.03,
                label="elev_gauge",
            )
        # Armored mantlet dust-boot collar
        _safe_box(
            m,
            RUBBER,
            (39.5, rb0 - 0.35, rzl - 0.45),
            (43.2, rt0 + 0.35, rzh + 0.45),
            bevel=0.08,
            cut=0.35,
            axis=0,
            label="mantlet_boot",
        )

    # 3. Elevated long siege barrel, hydraulic recoil cylinders, bore evacuator & muzzle brake (x=43..60)
    if b_root is not None and b_mid is not None:
        0.5 * (b_root[2] + b_root[3])
        0.5 * (b_mid[2] + b_mid[3])
        # Twin flanking hydraulic recoil recuperator pistons hugging barrel root to mid
        for sgn in (-1, 1):
            p_rec = (
                40.5,
                0.5 * (b_root[0] + b_root[1]) + 0.2,
                (b_root[3] + 0.34) if sgn > 0 else (b_root[2] - 0.34),
            )
            q_rec = (
                50.5,
                0.5 * (b_mid[0] + b_mid[1]) + 0.2,
                (b_mid[3] + 0.30) if sgn > 0 else (b_mid[2] - 0.30),
            )
            _piston_strut(
                m, p_rec, q_rec, r_outer=0.40, r_inner=0.22, mat_body=GRAPHITE, mat_rod=STEEL
            )

    _barrel_box_shroud(
        m,
        g,
        PLATE,
        43.4,
        48.2,
        cz,
        3.6,
        thick_y=0.44,
        thick_z=0.44,
        cut=0.35,
        bevel=0.07,
        label="barrel_cradle",
    )
    ev = _barrel_collar(
        m, g, ALLOY, 49.0, 53.4, cz, 3.6, thick=0.58, sides=12, bevel=0.09, label="fume_extractor"
    )
    if ev is not None:
        eyc, ezc, er = ev
        _safe_cylinder(
            m, ORANGE, 0, 50.6, 51.8, eyc, ezc, er + 0.08, sides=12, bevel=0.02, label="calib_band"
        )
    _barrel_collar(
        m, g, GRAPHITE, 54.4, 55.8, cz, 3.4, thick=0.36, sides=10, bevel=0.05, label="barrel_band"
    )

    # Parallel upper recoil-guide rail following exact elevated barrel slope
    if b_root is not None and b_tip is not None:
        _safe_tube(
            m,
            STEEL,
            (43.5, b_root[1] + 0.32, 0.5 * (b_root[2] + b_root[3])),
            (56.2, b_tip[1] + 0.32, 0.5 * (b_tip[2] + b_tip[3])),
            0.25,
            sides=8,
        )

    # Heavy multi-chamber slotted siege muzzle brake (x=56.4..60)
    mb = _barrel_box_shroud(
        m,
        g,
        GRAPHITE,
        56.4,
        hx - 0.1,
        cz,
        3.4,
        thick_y=0.52,
        thick_z=0.64,
        cut=0.4,
        bevel=0.08,
        label="siege_muzzle",
    )
    if mb is not None:
        my0, my1, mz0, mz1 = mb
        _safe_box(
            m,
            ALLOY,
            (56.8, my0 + 0.25, mz0 - 0.20),
            (57.8, my1 - 0.25, mz0 + 0.14),
            bevel=0.04,
            label="baffle_vane",
        )
        _safe_box(
            m,
            ALLOY,
            (58.4, my0 + 0.25, mz0 - 0.20),
            (59.4, my1 - 0.25, mz0 + 0.14),
            bevel=0.04,
            label="baffle_vane",
        )
        _safe_box(
            m,
            ALLOY,
            (56.8, my0 + 0.25, mz1 - 0.14),
            (57.8, my1 - 0.25, mz1 + 0.20),
            bevel=0.04,
            label="baffle_vane",
        )
        _safe_box(
            m,
            ALLOY,
            (58.4, my0 + 0.25, mz1 - 0.14),
            (59.4, my1 - 0.25, mz1 + 0.20),
            bevel=0.04,
            label="baffle_vane",
        )
        # Chronograph sensor ring at muzzle collar
        _barrel_collar(
            m, g, ENERGY, 55.9, 56.4, cz, 3.4, thick=0.40, sides=10, bevel=0.02, label="chrono_ring"
        )


# =============================================================================
# UNIT 5: ARTILLERY T2 (Heavy Strategic Dual-Rail Siege Accelerator, Year 2500)
# =============================================================================


def _build_artillery_t2_hull(m, g):
    _lx, ly, lz = g.lo
    _hx, _hy, hz = g.hi
    cz = 0.5 * (lz + hz)

    # 1. Reinforced Tier-2 prow glacis, phased terrain radar & armored engine intake
    glacis_pts = [
        (cz - 8.2, 46.2),
        (cz + 8.2, 46.2),
        (cz + 6.4, 56.8),
        (cz - 6.4, 56.8),
    ]
    _top_chevron(
        m,
        g,
        PLATE,
        glacis_pts,
        thick=0.48,
        embed=0.18,
        bevel=0.08,
        max_step=2.0,
        min_cov=0.68,
        label="t2_glacis",
    )
    _top_slat_vent(
        m,
        g,
        47.0,
        55.2,
        cz - 7.4,
        cz - 1.2,
        slats=4,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=SLATE,
        accent_mat=COPPER,
        height=0.52,
        max_step=1.8,
    )
    _optic_pod(
        m,
        g,
        48.0,
        54.5,
        cz + 1.5,
        cz + 7.2,
        facing_x=1,
        housing_mat=GRAPHITE,
        trim_mat=ALLOY,
        lens_mat=DISPLAY,
        height=0.84,
        max_step=1.8,
    )

    # Heavy twin armored prow bull-tusks + strategic orange chevron bar
    _front_plate(
        m,
        g,
        ALLOY,
        1,
        ly + 4.0,
        ly + 8.6,
        cz - 9.8,
        cz + 9.8,
        thick=0.58,
        bevel=0.08,
        cut=0.45,
        max_step=2.2,
        label="t2_bullbar",
    )
    _front_plate(
        m,
        g,
        ORANGE,
        1,
        ly + 6.8,
        ly + 8.2,
        cz - 6.8,
        cz + 6.8,
        thick=0.72,
        bevel=0.04,
        max_step=2.2,
        label="t2_prow_mark",
    )
    for sgn in (-1, 1):
        tz0, tz1 = (cz + 6.5, cz + 9.4) if sgn > 0 else _mirror_z(cz, cz + 6.5, cz + 9.4)
        _front_plate(
            m,
            g,
            STEEL,
            1,
            ly + 3.0,
            ly + 9.2,
            tz0,
            tz1,
            thick=0.76,
            bevel=0.07,
            max_step=2.2,
            label="prow_tusk",
        )
        bz0, bz1 = (cz + 10.2, hz - 1.2) if sgn > 0 else _mirror_z(cz, cz + 10.2, hz - 1.2)
        _front_plate(
            m,
            g,
            RUBBER,
            1,
            ly + 4.2,
            ly + 7.6,
            bz0,
            bz1,
            thick=0.44,
            bevel=0.05,
            max_step=2.2,
            label="fender_pad",
        )

    # 2. Heavy track sponsons with mid-flank hydraulic ground-lock outriggers & copper power busbars
    for sgn in (-1, 1):
        uz0, uz1 = (hz - 4.8, hz - 0.8) if sgn > 0 else (lz + 0.8, lz + 4.8)
        for bx0, bx1 in ((14.5, 27.0), (29.5, 43.0)):
            _top_plate(
                m,
                g,
                PLATE,
                bx0,
                bx1,
                uz0,
                uz1,
                thick=0.46,
                bevel=0.08,
                cut=0.4,
                max_step=1.8,
                label="t2_sponson_cap",
            )
        # Copper high-current power conduit along upper sponson shoulder feeding turret ring
        z_bus = (hz - 3.0) if sgn > 0 else (lz + 3.0)
        y1 = g.top(14.0, z_bus)
        y2 = g.top(43.0, z_bus)
        if y1 is not None and y2 is not None and abs(y1 - y2) <= 1.8:
            _safe_tube(m, COPPER, (14.0, y1 + 0.52, z_bus), (43.0, y2 + 0.52, z_bus), 0.34, sides=8)
            for cx_b in (20.5, 29.0, 37.5):
                ytb = g.top(cx_b, z_bus)
                if ytb is not None:
                    _safe_box(
                        m,
                        GRAPHITE,
                        (cx_b - 0.55, ytb + 0.12, z_bus - 0.55),
                        (cx_b + 0.55, ytb + 0.88, z_bus + 0.55),
                        bevel=0.04,
                        label="bus_clamp",
                    )

        # Tiered composite flank skirts
        for sx0, sx1 in ((5.0, 15.8), (34.2, 44.0), (45.0, 54.0)):
            _side_plate(
                m,
                g,
                PLATE,
                sgn,
                sx0,
                sx1,
                ly + 4.0,
                ly + 9.6,
                thick=0.52,
                bevel=0.08,
                cut=0.4,
                max_step=2.0,
                label="t2_skirt",
            )
            _side_plate(
                m,
                g,
                ALLOY,
                sgn,
                sx0 + 1.4,
                sx1 - 1.4,
                ly + 7.8,
                ly + 9.0,
                thick=0.68,
                bevel=0.04,
                max_step=2.0,
                label="t2_skirt_rib",
            )

        # Mid-flank heavy hydraulic ground-lock outrigger jack housing (x=17..33)
        ro = _side_plate(
            m,
            g,
            GRAPHITE,
            sgn,
            17.2,
            32.8,
            ly + 3.2,
            ly + 10.4,
            thick=0.56,
            bevel=0.08,
            cut=0.45,
            max_step=2.0,
            label="outrigger_housing",
        )
        if ro is not None:
            z_out, _ = ro
            z_j = z_out + sgn * 0.16
            _piston_strut(
                m,
                (21.5, ly + 9.8, z_j),
                (21.5, ly + 2.4, z_j),
                r_outer=0.42,
                r_inner=0.24,
                mat_body=ALLOY,
                mat_rod=STEEL,
            )
            _piston_strut(
                m,
                (28.5, ly + 9.8, z_j),
                (28.5, ly + 2.4, z_j),
                r_outer=0.42,
                r_inner=0.24,
                mat_body=ALLOY,
                mat_rod=STEEL,
            )
            _safe_box(
                m,
                ORANGE,
                (23.2, ly + 8.6, min(z_out - sgn * 0.1, z_out + sgn * 0.22)),
                (26.8, ly + 9.8, max(z_out - sgn * 0.1, z_out + sgn * 0.22)),
                bevel=0.03,
                label="jack_caution",
            )

    # 3. Dual-bay rear stabilizer jacks & central auxiliary capacitor core bay (x=0..15)
    for sgn in (-1, 1):
        sz0, sz1 = (cz + 4.4, cz + 11.2) if sgn > 0 else _mirror_z(cz, cz + 4.4, cz + 11.2)
        rj = _top_plate(
            m,
            g,
            ALLOY,
            1.5,
            12.2,
            sz0,
            sz1,
            thick=0.54,
            bevel=0.08,
            cut=0.4,
            max_step=1.8,
            label="rear_jack_box",
        )
        if rj is not None:
            yh, _ = rj
            zc_j = 0.5 * (sz0 + sz1)
            _piston_strut(
                m,
                (11.5, yh + 0.24, zc_j),
                (2.2, yh + 0.30, zc_j),
                r_outer=0.40,
                r_inner=0.23,
                mat_body=GRAPHITE,
                mat_rod=STEEL,
            )
            _safe_box(
                m,
                ORANGE,
                (2.4, yh - 0.06, sz0 + 0.7),
                (4.6, yh + 0.18, sz1 - 0.7),
                bevel=0.03,
                label="rear_jack_mark",
            )
    # Central auxiliary capacitor core bay on rear hull deck
    _top_slat_vent(
        m,
        g,
        2.2,
        12.2,
        cz - 3.6,
        cz + 3.6,
        slats=4,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=ALLOY,
        accent_mat=ENERGY,
        height=0.54,
        max_step=1.6,
    )
    _front_plate(
        m,
        g,
        STEEL,
        -1,
        ly + 2.5,
        ly + 9.2,
        cz - 11.5,
        cz + 11.5,
        thick=0.58,
        bevel=0.08,
        cut=0.45,
        max_step=2.0,
        label="t2_spade_blade",
    )
    _front_plate(
        m,
        g,
        COPPER,
        -1,
        ly + 5.0,
        ly + 7.2,
        cz - 3.2,
        cz + 3.2,
        thick=0.72,
        bevel=0.04,
        max_step=2.0,
        label="rear_bus_port",
    )


def _build_artillery_t2_turret(m, g):
    lx, ly, lz = g.lo
    hx, _hy, hz = g.hi
    cz = 0.5 * (lz + hz)

    # 1. Dual rear counterweight / reactor sponsons (x=5..15, z=6..12 & z=18..24 — preserving open center notch!)
    for sgn in (-1, 1):
        rz0, rz1 = (cz + 3.0, cz + 8.6) if sgn > 0 else _mirror_z(cz, cz + 3.0, cz + 8.6)
        rr = _top_plate(
            m,
            g,
            PLATE,
            lx + 0.6,
            14.8,
            rz0,
            rz1,
            thick=0.48,
            bevel=0.07,
            cut=0.35,
            max_step=1.8,
            min_cov=0.60,
            label="reactor_pod",
        )
        if rr is not None:
            yh, _ = rr
            _safe_box(
                m,
                COPPER,
                (lx + 2.0, yh - 0.06, 0.5 * (rz0 + rz1) - 1.1),
                (13.2, yh + 0.22, 0.5 * (rz0 + rz1) + 1.1),
                bevel=0.04,
                label="reactor_sink",
            )
            _safe_box(
                m,
                ENERGY,
                (lx + 3.5, yh + 0.12, 0.5 * (rz0 + rz1) - 0.45),
                (11.5, yh + 0.30, 0.5 * (rz0 + rz1) + 0.45),
                bevel=0.02,
                label="reactor_gauge",
            )
        _front_plate(
            m,
            g,
            GRAPHITE,
            -1,
            ly + 1.4,
            ly + 6.4,
            rz0 + 0.3,
            rz1 - 0.3,
            thick=0.48,
            bevel=0.06,
            cut=0.3,
            max_step=2.2,
            min_cov=0.58,
            label="reactor_aft",
        )
        _front_plate(
            m,
            g,
            ORANGE,
            -1,
            ly + 2.2,
            ly + 3.2,
            rz0 + 1.0,
            rz1 - 1.0,
            thick=0.60,
            bevel=0.03,
            max_step=2.2,
            min_cov=0.58,
            label="reactor_caution",
        )

    # 2. Twin outboard gyro-capacitor wing-pods (z=3..8 & z=22..27, x=17..43)
    for sgn in (-1, 1):
        pz0, pz1 = (hz - 4.4, hz - 0.6) if sgn > 0 else (lz + 0.6, lz + 4.4)
        pod_pts = [
            (pz0, 18.0),
            (pz1, 19.5),
            (pz1, 41.0),
            (pz0, 42.5),
        ]
        _top_chevron(
            m,
            g,
            PLATE,
            pod_pts,
            thick=0.46,
            embed=0.18,
            bevel=0.07,
            max_step=1.8,
            min_cov=0.62,
            label="gyro_pod_roof",
        )
        _side_plate(
            m,
            g,
            PLATE,
            sgn,
            18.0,
            29.0,
            ly + 2.2,
            ly + 8.6,
            thick=0.50,
            bevel=0.07,
            cut=0.4,
            max_step=2.2,
            min_cov=0.58,
            label="gyro_pod_aft",
        )
        _side_plate(
            m,
            g,
            PLATE,
            sgn,
            30.2,
            42.0,
            ly + 2.2,
            ly + 8.6,
            thick=0.50,
            bevel=0.07,
            cut=0.4,
            max_step=2.2,
            min_cov=0.58,
            label="gyro_pod_fwd",
        )
        _side_slat_vent(
            m,
            g,
            sgn,
            20.0,
            39.5,
            ly + 3.2,
            ly + 6.4,
            slats=5,
            frame_mat=GRAPHITE,
            slat_mat=SLATE,
            accent_mat=COPPER,
            thick=0.66,
            max_step=2.2,
        )
        # Forward gyro-pod capacitor nose cap
        rf = _front_plate(
            m,
            g,
            GRAPHITE,
            1,
            ly + 2.6,
            ly + 7.6,
            pz0 + 0.3,
            pz1 - 0.3,
            thick=0.48,
            bevel=0.06,
            cut=0.3,
            max_step=2.2,
            min_cov=0.55,
            label="pod_nose",
        )
        if rf is not None:
            fx_out, _ = rf
            _safe_cylinder(
                m,
                COPPER,
                0,
                fx_out - 0.20,
                fx_out + 0.24,
                ly + 5.1,
                0.5 * (pz0 + pz1),
                1.05,
                sides=10,
                bevel=0.05,
                label="pod_cap_ring",
            )
            _safe_cylinder(
                m,
                ENERGY,
                0,
                fx_out + 0.08,
                fx_out + 0.34,
                ly + 5.1,
                0.5 * (pz0 + pz1),
                0.55,
                sides=8,
                bevel=0.03,
                label="pod_cap_node",
            )
        # Power jumper conduit tying outboard pod into main casemate roof
        for bx in (24.5, 35.5):
            y_out = g.top(bx, 0.5 * (pz0 + pz1))
            y_in = g.top(bx, cz + sgn * 6.5)
            if y_out is not None and y_in is not None:
                _safe_tube(
                    m,
                    COPPER,
                    (bx, y_out + 0.35, 0.5 * (pz0 + pz1)),
                    (bx, y_in + 0.35, cz + sgn * 6.5),
                    0.30,
                    sides=8,
                )

    # 3. Main casemate roof, phased-array fire-control dish & heavy elevation actuators (x=15..38)
    roof_pts = [
        (cz - 6.2, 16.5),
        (cz + 6.2, 16.5),
        (cz + 5.6, 36.8),
        (cz - 5.6, 36.8),
    ]
    _top_chevron(
        m,
        g,
        PLATE,
        roof_pts,
        thick=0.40,
        embed=0.18,
        bevel=0.07,
        max_step=1.8,
        min_cov=0.68,
        label="t2_roof",
    )
    _top_slat_vent(
        m,
        g,
        17.5,
        27.5,
        cz - 5.4,
        cz - 0.8,
        slats=4,
        along_x=True,
        frame_mat=GRAPHITE,
        slat_mat=ALLOY,
        accent_mat=ENERGY,
        height=0.50,
        max_step=1.6,
    )
    # Strategic phased-array targeting dish on right-rear casemate roof
    st_dish = _sample_top(g, 19.0, 27.5, cz + 1.0, cz + 6.2, nx=4, nz=4)
    if st_dish is not None and st_dish[3] >= 0.72 and (st_dish[1] - st_dish[0]) <= 1.6:
        yd = st_dish[1]
        _safe_cylinder(
            m,
            ALLOY,
            1,
            st_dish[0] - 0.16,
            yd + 0.42,
            cz + 3.6,
            23.2,
            2.2,
            sides=10,
            bevel=0.06,
            label="radar_pedestal",
        )
        _safe_box(
            m,
            GRAPHITE,
            (21.6, yd + 0.32, cz + 1.2),
            (24.4, yd + 1.02, cz + 6.0),
            bevel=0.06,
            cut=0.35,
            axis=0,
            label="radar_frame",
        )
        _safe_box(
            m,
            DISPLAY,
            (24.1, yd + 0.44, cz + 1.6),
            (24.7, yd + 0.92, cz + 5.6),
            bevel=0.03,
            label="phased_array",
        )

    # Heavy twin hydraulic elevation actuators & calibrated orange arcs flanking accelerator breech
    for sgn in (-1, 1):
        za = cz + sgn * 7.2
        yt_b = g.top(31.5, za)
        yt_f = g.top(39.5, cz + sgn * 6.4)
        if yt_b is not None and yt_f is not None:
            _piston_strut(
                m,
                (31.0, yt_b + 0.25, za),
                (39.5, yt_f + 0.30, cz + sgn * 6.4),
                r_outer=0.42,
                r_inner=0.24,
                mat_body=GRAPHITE,
                mat_rod=STEEL,
            )
            _safe_box(
                m,
                ORANGE,
                (33.5, yt_b - 0.08, za - 0.55),
                (36.5, yt_b + 0.24, za + 0.55),
                bevel=0.03,
                label="elev_arc",
            )

    # 4. Massive broad dual-rail siege accelerator assembly (x=36..60, z=9..21)
    # Probe twin outer armored rails (z~9.5..13.5 & z~16.5..20.5) leaving a central electromagnetic channel!
    acc_r0 = _probe_barrel_station(g, 39.0, cz, 6.5)
    acc_r1 = _probe_barrel_station(g, 57.5, cz, 6.5)
    if acc_r0 is not None and acc_r1 is not None:
        # Twin upper & lateral rail armor shrouds flanking central channel
        for sgn in (-1, 1):
            rz0, rz1 = (cz + 1.6, cz + 5.6) if sgn > 0 else _mirror_z(cz, cz + 1.6, cz + 5.6)
            _top_plate(
                m,
                g,
                PLATE,
                37.5,
                47.0,
                rz0,
                rz1,
                thick=0.48,
                bevel=0.07,
                cut=0.35,
                max_step=2.0,
                min_cov=0.65,
                label="rail_shroud_aft",
            )
            _top_plate(
                m,
                g,
                PLATE,
                48.0,
                56.5,
                rz0,
                rz1,
                thick=0.48,
                bevel=0.07,
                cut=0.35,
                max_step=2.0,
                min_cov=0.65,
                label="rail_shroud_fwd",
            )
            _top_plate(
                m,
                g,
                ALLOY,
                38.5,
                56.0,
                cz + sgn * 3.2 - 0.55,
                cz + sgn * 3.2 + 0.55,
                thick=0.66,
                bevel=0.05,
                max_step=2.0,
                min_cov=0.65,
                label="rail_spine",
            )
            # Lateral field-containment ribs along barrel flanks
            for rx0, rx1 in ((40.0, 42.0), (45.2, 47.2), (50.4, 52.4), (54.8, 56.6)):
                st_f = _probe_barrel_station(g, 0.5 * (rx0 + rx1), cz, 6.5)
                if st_f is not None:
                    yb_f, yt_f, zl_f, zh_f = st_f
                    z_rib0 = (zh_f - 0.16) if sgn > 0 else (zl_f - 0.54)
                    z_rib1 = (zh_f + 0.54) if sgn > 0 else (zl_f + 0.16)
                    _safe_box(
                        m,
                        GRAPHITE,
                        (rx0, yb_f + 0.4, z_rib0),
                        (rx1, yt_f + 0.25, z_rib1),
                        bevel=0.06,
                        label="field_rib",
                    )

        # Central recessed electromagnetic acceleration channel (z=cz-1.3..cz+1.3):
        # 5 sequential transverse COPPER induction bridges + glowing ENERGY acceleration core strips!
        for idx, cx_coil in enumerate((39.5, 43.5, 47.5, 51.5, 55.2)):
            yt_c = g.top(cx_coil, cz)
            if yt_c is not None:
                _safe_box(
                    m,
                    COPPER,
                    (cx_coil - 0.65, yt_c - 0.10, cz - 1.55),
                    (cx_coil + 0.65, yt_c + 0.54, cz + 1.55),
                    bevel=0.05,
                    label="induct_bridge",
                )
                if idx < 4:
                    _safe_box(
                        m,
                        ENERGY,
                        (cx_coil + 0.85, yt_c - 0.08, cz - 0.85),
                        (cx_coil + 3.05, yt_c + 0.34, cz + 0.85),
                        bevel=0.03,
                        label="accel_plasma",
                    )

        # Heavy muzzle focusing gate (x=56.8..60)
        mg = _barrel_box_shroud(
            m,
            g,
            GRAPHITE,
            56.8,
            hx - 0.1,
            cz,
            6.5,
            thick_y=0.52,
            thick_z=0.58,
            cut=0.45,
            bevel=0.08,
            label="muzzle_gate",
        )
        if mg is not None:
            gy0, gy1, gz0, gz1 = mg
            _safe_box(
                m,
                ALLOY,
                (57.3, gy0 + 0.35, gz0 - 0.18),
                (59.3, gy1 - 0.35, gz0 + 0.18),
                bevel=0.05,
                label="muzzle_clamp",
            )
            _safe_box(
                m,
                ALLOY,
                (57.3, gy0 + 0.35, gz1 - 0.18),
                (59.3, gy1 - 0.35, gz1 + 0.18),
                bevel=0.05,
                label="muzzle_clamp",
            )
            _safe_box(
                m,
                COPPER,
                (57.6, gy1 - 0.12, gz0 + 1.0),
                (59.0, gy1 + 0.22, gz1 - 1.0),
                bevel=0.04,
                label="muzzle_coil",
            )
            _safe_box(
                m,
                ENERGY,
                (58.8, gy0 + 1.2, cz - 1.4),
                (hx + 0.18, gy1 - 1.2, cz + 1.4),
                bevel=0.04,
                label="muzzle_aperture",
            )
            _safe_box(
                m,
                ORANGE,
                (57.2, gy1 - 0.10, gz0 + 0.25),
                (58.8, gy1 + 0.16, gz0 + 1.45),
                bevel=0.03,
                label="muzzle_hazard",
            )
            _safe_box(
                m,
                ORANGE,
                (57.2, gy1 - 0.10, gz1 - 1.45),
                (58.8, gy1 + 0.16, gz1 - 0.25),
                bevel=0.03,
                label="muzzle_hazard",
            )


# =============================================================================
# PUBLIC DISPATCH ENTRY POINT
# =============================================================================


def build(m, kind, g):
    if g is None or not getattr(g, "cells", None):
        return
    lx, ly, lz = g.lo
    hx, hy, hz = g.hi
    if hx <= lx or hy <= ly or hz <= lz:
        return

    seg = g.segment
    if kind == "Tank":
        if seg is None:
            _build_tank_hull(m, g)
        elif seg == 255:
            _build_tank_turret(m, g)
        else:
            _build_tank_segment(m, g, heavy_tesla=False)
    elif kind == "LightningTank":
        if seg is None:
            _build_lightning_hull(m, g)
        elif seg == 255:
            _build_lightning_turret(m, g)
        else:
            _build_tank_segment(m, g, heavy_tesla=True)
    elif kind == "EidolonTank":
        if seg is None:
            _build_eidolon_hull(m, g)
        elif seg == 255:
            _build_eidolon_turret(m, g)
        else:
            _build_tank_segment(m, g, heavy_tesla=False)
    elif kind == "Artillery":
        if seg is None:
            _build_artillery_hull(m, g)
        elif seg == 255:
            _build_artillery_turret(m, g)
        else:
            _build_tank_segment(m, g, heavy_tesla=False)
    elif kind == "ArtilleryT2":
        if seg is None:
            _build_artillery_t2_hull(m, g)
        elif seg == 255:
            _build_artillery_t2_turret(m, g)
        else:
            _build_tank_segment(m, g, heavy_tesla=True)
    return
