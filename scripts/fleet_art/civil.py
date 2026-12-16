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

# ---------------------------------------------------------------------------
# Safe geometry primitives & cyclic-axis wrappers
# ---------------------------------------------------------------------------


def sbox(m, mat, x0, y0, z0, x1, y1, z1, bevel=0.0, cut=0.0, axis=1, label="panel"):
    dx = x1 - x0
    dy = y1 - y0
    dz = z1 - z0
    if dx <= 0.02 or dy <= 0.02 or dz <= 0.02:
        return False
    if axis == 0:
        perp = min(dy, dz)
    elif axis == 1:
        perp = min(dx, dz)
    else:
        perp = min(dx, dy)
    c = min(max(0.0, cut), 0.35 * perp)
    if c < 0.01:
        c = 0.0
    max_b = 0.25 * min(dx, dy, dz)
    if c > 0.0:
        rem = perp - 2.0 * c
        if rem > 0.04:
            max_b = min(max_b, 0.22 * rem)
        else:
            max_b = 0.0
    b = min(max(0.0, bevel), max_b)
    if b < 0.006:
        b = 0.0
    m.box(
        mat,
        (float(x0), float(y0), float(z0)),
        (float(x1), float(y1), float(z1)),
        bevel=float(b),
        cut=float(c),
        axis=axis,
        label=label,
    )
    return True


def _clean_convex(pts):
    if len(pts) < 3:
        return None
    out = []
    for p in pts:
        px, py = float(p[0]), float(p[1])
        if not out or math.hypot(px - out[-1][0], py - out[-1][1]) > 1e-3:
            out.append((px, py))
    if len(out) >= 2 and math.hypot(out[0][0] - out[-1][0], out[0][1] - out[-1][1]) <= 1e-3:
        out.pop()
    n = len(out)
    if n < 3:
        return None
    area2 = 0.0
    for i in range(n):
        x0, y0 = out[i]
        x1, y1 = out[(i + 1) % n]
        area2 += x0 * y1 - x1 * y0
    if abs(area2) < 1e-4:
        return None
    if area2 < 0.0:
        out.reverse()
    min_edge = 1e9
    for i in range(n):
        ax, ay = out[i]
        bx, by = out[(i + 1) % n]
        cx, cy = out[(i + 2) % n]
        e1x, e1y = bx - ax, by - ay
        e2x, e2y = cx - bx, cy - by
        el = math.hypot(e1x, e1y)
        if el < 1e-3:
            return None
        min_edge = min(min_edge, el)
        if e1x * e2y - e1y * e2x <= 1e-5:
            return None
    return out, min_edge


def sext(m, mat, axis, low, high, pts, bevel=0.0, label="panel"):
    span = high - low
    if span <= 0.02:
        return False
    res = _clean_convex(pts)
    if res is None:
        return False
    clean, min_edge = res
    b = min(max(0.0, bevel), 0.24 * span, 0.20 * min_edge)
    if b < 0.006:
        b = 0.0
    m.extrusion(mat, axis, float(low), float(high), clean, bevel=float(b), label=label)
    return True


def ext_y(m, mat, y0, y1, xz_pts, bevel=0.0, label="panel"):
    zx_pts = [(z, x) for x, z in xz_pts]
    return sext(m, mat, 1, y0, y1, zx_pts, bevel=bevel, label=label)


def cyl_x(m, mat, x0, x1, cy, cz, r, sides=12, bevel=0.0, label="rotor"):
    span = x1 - x0
    if span <= 0.02 or r <= 0.02:
        return False
    b = min(max(0.0, bevel), 0.24 * span, 0.24 * r)
    if b < 0.006:
        b = 0.0
    m.cylinder(
        mat,
        0,
        float(x0),
        float(x1),
        float(cy),
        float(cz),
        float(r),
        sides=max(6, int(sides)),
        bevel=float(b),
        label=label,
    )
    return True


def cyl_y(m, mat, y0, y1, cx, cz, r, sides=12, bevel=0.0, label="rotor"):
    span = y1 - y0
    if span <= 0.02 or r <= 0.02:
        return False
    b = min(max(0.0, bevel), 0.24 * span, 0.24 * r)
    if b < 0.006:
        b = 0.0
    m.cylinder(
        mat,
        1,
        float(y0),
        float(y1),
        float(cz),
        float(cx),
        float(r),
        sides=max(6, int(sides)),
        bevel=float(b),
        label=label,
    )
    return True


def chamfer_rect_pts(u0, u1, v0, v1, ch):
    du = u1 - u0
    dv = v1 - v0
    c = min(ch, 0.34 * du, 0.34 * dv)
    if c < 0.05:
        return [(u0, v0), (u1, v0), (u1, v1), (u0, v1)]
    return [
        (u0 + c, v0),
        (u1 - c, v0),
        (u1, v0 + c),
        (u1, v1 - c),
        (u1 - c, v1),
        (u0 + c, v1),
        (u0, v1 - c),
        (u0, v0 + c),
    ]


def regular_poly_pts(cu, cv, r, sides=8, phase=0.0):
    pts = []
    step = 2.0 * math.pi / sides
    for i in range(sides):
        ang = phase + i * step
        pts.append((cu + r * math.cos(ang), cv + r * math.sin(ang)))
    return pts


# ---------------------------------------------------------------------------
# Adaptive surface query helpers
# ---------------------------------------------------------------------------


def _lin_samples(a0, a1, n):
    span = a1 - a0
    if span <= 0.0:
        return [a0]
    pad = min(0.25, 0.12 * span)
    lo = a0 + pad
    hi = a1 - pad
    if n <= 1 or hi <= lo:
        return [0.5 * (a0 + a1)]
    step = (hi - lo) / (n - 1)
    return [lo + i * step for i in range(n)]


def top_patch(g, x0, x1, z0, z1, nx=4, nz=4, tol=1.0, min_cov=0.95):
    if x1 <= x0 or z1 <= z0:
        return None
    xs = _lin_samples(x0, x1, nx)
    zs = _lin_samples(z0, z1, nz)
    ys = []
    total = len(xs) * len(zs)
    for x in xs:
        for z in zs:
            y = g.top(x, z)
            if y is not None:
                ys.append(float(y))
    if not ys or len(ys) < total * min_cov:
        return None
    if min_cov >= 0.9:
        for cx in (xs[0], xs[-1]):
            for cz in (zs[0], zs[-1]):
                if g.top(cx, cz) is None:
                    return None
    ys.sort()
    lo_y, hi_y = ys[0], ys[-1]
    if hi_y - lo_y > tol + 1e-6:
        return None
    med_y = ys[len(ys) // 2]
    return lo_y, hi_y, med_y


def median_top(g, x0, x1, z0, z1, nx=5, nz=5):
    xs = _lin_samples(x0, x1, nx)
    zs = _lin_samples(z0, z1, nz)
    ys = []
    for x in xs:
        for z in zs:
            y = g.top(x, z)
            if y is not None:
                ys.append(float(y))
    if not ys:
        return None
    ys.sort()
    return ys[len(ys) // 2]


def edge_patch(g, axis, sign, a0, a1, b0, b1, na=4, nb=4, tol=1.0, min_cov=0.95):
    if a1 <= a0 or b1 <= b0:
        return None
    aas = _lin_samples(a0, a1, na)
    bbs = _lin_samples(b0, b1, nb)
    vals = []
    total = len(aas) * len(bbs)
    for a in aas:
        for b in bbs:
            e = g.edge(axis, sign, a, b)
            if e is not None:
                vals.append(float(e))
    if not vals or len(vals) < total * min_cov:
        return None
    if min_cov >= 0.9:
        for ca in (aas[0], aas[-1]):
            for cb in (bbs[0], bbs[-1]):
                if g.edge(axis, sign, ca, cb) is None:
                    return None
    vals.sort()
    lo_e, hi_e = vals[0], vals[-1]
    if hi_e - lo_e > tol + 1e-6:
        return None
    med_e = vals[len(vals) // 2]
    return lo_e, hi_e, med_e


def scan_inner_z_face(g, x, y, z_start, step_dir, max_steps):
    ix = math.floor(x)
    iy = math.floor(y)
    iz = math.floor(z_start)
    if (ix, iy, iz) in g.cells:
        return None
    for s in range(1, max_steps + 1):
        cz = iz + step_dir * s
        if (ix, iy, cz) in g.cells:
            return float(cz + 1) if step_dir < 0 else float(cz)
    return None


def inner_z_patch(g, x0, x1, y0, y1, z_start, step_dir, max_steps=18, tol=1.0):
    xs = _lin_samples(x0, x1, 4)
    ys = _lin_samples(y0, y1, 4)
    vals = []
    total = len(xs) * len(ys)
    for x in xs:
        for y in ys:
            v = scan_inner_z_face(g, x, y, z_start, step_dir, max_steps)
            if v is not None:
                vals.append(v)
    if len(vals) < total * 0.92:
        return None
    vals.sort()
    if vals[-1] - vals[0] > tol + 1e-6:
        return None
    return vals[0], vals[-1], vals[len(vals) // 2]


# ---------------------------------------------------------------------------
# Reusable hard-surface architectural assemblies
# ---------------------------------------------------------------------------


def roof_box(
    m,
    g,
    mat,
    x0,
    x1,
    z0,
    z1,
    h=0.58,
    sink=0.45,
    cut=0.0,
    bevel=0.10,
    tol=1.0,
    min_cov=0.95,
    label="panel",
):
    tp = top_patch(g, x0, x1, z0, z1, tol=tol, min_cov=min_cov)
    if tp is None:
        return None
    lo_y, hi_y, _ = tp
    y_hi = min(hi_y + h, lo_y + 1.12)
    if y_hi <= hi_y + 0.14:
        y_hi = hi_y + 0.28
    y_lo = lo_y - sink
    if sbox(m, mat, x0, y_lo, z0, x1, y_hi, z1, bevel=bevel, cut=cut, axis=1, label=label):
        return lo_y, hi_y, y_hi
    return None


def roof_chamfer(
    m,
    g,
    mat,
    x0,
    x1,
    z0,
    z1,
    h=0.62,
    sink=0.45,
    ch=1.0,
    bevel=0.10,
    tol=1.0,
    min_cov=0.95,
    label="armor",
):
    tp = top_patch(g, x0, x1, z0, z1, tol=tol, min_cov=min_cov)
    if tp is None:
        return None
    lo_y, hi_y, _ = tp
    y_hi = min(hi_y + h, lo_y + 1.12)
    if y_hi <= hi_y + 0.14:
        y_hi = hi_y + 0.28
    pts = chamfer_rect_pts(x0, x1, z0, z1, ch)
    if ext_y(m, mat, lo_y - sink, y_hi, pts, bevel=bevel, label=label):
        return lo_y, hi_y, y_hi
    return None


def roof_louver_bay(m, g, frame_mat, slat_mat, x0, x1, z0, z1, slats=4, along="x", h=0.62, tol=1.0):
    tp = top_patch(g, x0, x1, z0, z1, tol=tol, min_cov=0.95)
    if tp is None:
        return False
    lo_y, hi_y, _ = tp
    dx = x1 - x0
    dz = z1 - z0
    if dx < 2.2 or dz < 2.2:
        return False
    y_top = min(hi_y + h, lo_y + 1.08)
    y_back = min(hi_y + 0.22, y_top - 0.18)
    y_slat = min(hi_y + h * 0.72, y_top - 0.10)
    rw = min(0.55, 0.16 * min(dx, dz))
    # Dark recessed core base
    sbox(
        m,
        GRAPHITE,
        x0 + rw * 0.5,
        lo_y - 0.42,
        z0 + rw * 0.5,
        x1 - rw * 0.5,
        y_back,
        z1 - rw * 0.5,
        bevel=0.04,
        label="vent",
    )
    # Perimeter frame rails (non-coplanar end caps)
    sbox(m, frame_mat, x0, lo_y - 0.45, z0, x0 + rw, y_top, z1, bevel=0.07, label="frame")
    sbox(m, frame_mat, x1 - rw, lo_y - 0.45, z0, x1, y_top, z1, bevel=0.07, label="frame")
    sbox(
        m,
        frame_mat,
        x0 + rw + 0.04,
        lo_y - 0.45,
        z0,
        x1 - rw - 0.04,
        y_top - 0.04,
        z0 + rw,
        bevel=0.06,
        label="frame",
    )
    sbox(
        m,
        frame_mat,
        x0 + rw + 0.04,
        lo_y - 0.45,
        z1 - rw,
        x1 - rw - 0.04,
        y_top - 0.04,
        z1,
        bevel=0.06,
        label="frame",
    )
    # Slats
    ix0, ix1 = x0 + rw + 0.12, x1 - rw - 0.12
    iz0, iz1 = z0 + rw + 0.12, z1 - rw - 0.12
    if along == "x" and ix1 - ix0 > 0.8:
        step = (ix1 - ix0) / slats
        bw = min(0.38, step * 0.46)
        for i in range(slats):
            cx = ix0 + (i + 0.5) * step
            sbox(
                m,
                slat_mat,
                cx - bw * 0.5,
                y_back - 0.08,
                iz0,
                cx + bw * 0.5,
                y_slat,
                iz1,
                bevel=0.05,
                label="louver",
            )
    elif iz1 - iz0 > 0.8:
        step = (iz1 - iz0) / slats
        bw = min(0.38, step * 0.46)
        for i in range(slats):
            cz = iz0 + (i + 0.5) * step
            sbox(
                m,
                slat_mat,
                ix0,
                y_back - 0.08,
                cz - bw * 0.5,
                ix1,
                y_slat,
                cz + bw * 0.5,
                bevel=0.05,
                label="louver",
            )
    return True


def roof_drum_cluster(
    m, g, body_mat, ring_mat, cap_mat, cx, cz, r, h=0.88, sink=0.48, sides=12, tol=1.0
):
    tp = top_patch(
        g, cx - r * 0.9, cx + r * 0.9, cz - r * 0.9, cz + r * 0.9, nx=3, nz=3, tol=tol, min_cov=0.95
    )
    if tp is None:
        return False
    lo_y, hi_y, _ = tp
    y_top = min(hi_y + h, lo_y + 1.06)
    y_cap = min(y_top + 0.14, lo_y + 1.14)
    cyl_y(m, body_mat, lo_y - sink, y_top, cx, cz, r, sides=sides, bevel=0.08, label="drum")
    cyl_y(
        m,
        ring_mat,
        hi_y + 0.18,
        y_top - 0.16,
        cx,
        cz,
        r + 0.14,
        sides=sides,
        bevel=0.05,
        label="collar",
    )
    cyl_y(m, cap_mat, y_top - 0.12, y_cap, cx, cz, r * 0.68, sides=sides, bevel=0.06, label="cap")
    return True


def optic_pod(m, g, cx, cz, scale=1.0, facing=1, h=0.86, tol=1.0):
    rx = 1.25 * scale
    rz = 1.15 * scale
    tp = top_patch(g, cx - rx, cx + rx, cz - rz, cz + rz, nx=3, nz=3, tol=tol, min_cov=0.95)
    if tp is None:
        return False
    lo_y, hi_y, _ = tp
    y_base = min(hi_y + 0.42, lo_y + 0.60)
    y_head = min(hi_y + h, lo_y + 1.08)
    sbox(
        m,
        ALLOY,
        cx - rx,
        lo_y - 0.45,
        cz - rz,
        cx + rx,
        y_base,
        cz + rz,
        bevel=0.08,
        cut=0.22 * scale,
        axis=1,
        label="mount",
    )
    sbox(
        m,
        GRAPHITE,
        cx - rx * 0.72,
        y_base - 0.10,
        cz - rz * 0.74,
        cx + rx * 0.72,
        y_head,
        cz + rz * 0.74,
        bevel=0.06,
        label="sensor",
    )
    lx0 = cx + (0.28 * rx if facing >= 0 else -0.84 * rx)
    lx1 = cx + (0.84 * rx if facing >= 0 else -0.28 * rx)
    sbox(
        m,
        OPTIC,
        lx0,
        y_base + 0.04,
        cz - rz * 0.46,
        lx1,
        y_head - 0.08,
        cz + rz * 0.46,
        bevel=0.04,
        label="optic",
    )
    return True


def wall_box(
    m,
    g,
    axis,
    sign,
    a0,
    a1,
    b0,
    b1,
    mat,
    depth=0.55,
    sink=0.45,
    cut=0.0,
    bevel=0.09,
    tol=1.0,
    min_cov=0.95,
    label="panel",
):
    ep = edge_patch(g, axis, sign, a0, a1, b0, b1, tol=tol, min_cov=min_cov)
    if ep is None:
        return None
    lo_e, hi_e, _ = ep
    if sign > 0:
        c0 = lo_e - sink
        c1 = min(hi_e + depth, lo_e + 1.12)
        if c1 <= hi_e + 0.14:
            c1 = hi_e + 0.26
    else:
        c1 = hi_e + sink
        c0 = max(lo_e - depth, hi_e - 1.12)
        if c0 >= lo_e - 0.14:
            c0 = lo_e - 0.26
    if axis == 0:
        ok = sbox(m, mat, c0, a0, b0, c1, a1, b1, bevel=bevel, cut=cut, axis=0, label=label)
    elif axis == 2:
        ok = sbox(m, mat, a0, b0, c0, a1, b1, c1, bevel=bevel, cut=cut, axis=2, label=label)
    else:
        return None
    if ok:
        return (c1 if sign > 0 else c0), lo_e, hi_e
    return None


def wall_louver_vent(
    m, g, axis, sign, a0, a1, b0, b1, frame_mat, slat_mat, slats=4, depth=0.64, tol=1.0
):
    ep = edge_patch(g, axis, sign, a0, a1, b0, b1, tol=tol, min_cov=0.95)
    if ep is None:
        return False
    lo_e, hi_e, _ = ep
    da = a1 - a0
    db = b1 - b0
    if da < 2.2 or db < 2.2:
        return False
    rw = min(0.55, 0.15 * min(da, db))

    def _wbox(mat, ca0, ca1, cb0, cb1, d_in, d_out, bev=0.06, lbl="vent"):
        if sign > 0:
            c0 = lo_e - d_in
            c1 = min(hi_e + d_out, lo_e + 1.12)
            if c1 <= hi_e + 0.10:
                c1 = hi_e + 0.18
        else:
            c1 = hi_e + d_in
            c0 = max(lo_e - d_out, hi_e - 1.12)
            if c0 >= lo_e - 0.10:
                c0 = lo_e - 0.18
        if axis == 0:
            sbox(m, mat, c0, ca0, cb0, c1, ca1, cb1, bevel=bev, axis=0, label=lbl)
        else:
            sbox(m, mat, ca0, cb0, c0, ca1, cb1, c1, bevel=bev, axis=2, label=lbl)

    # Dark backplate
    _wbox(
        GRAPHITE,
        a0 + rw * 0.5,
        a1 - rw * 0.5,
        b0 + rw * 0.5,
        b1 - rw * 0.5,
        0.42,
        0.22,
        0.04,
        "vent",
    )
    # Frame rails
    _wbox(frame_mat, a0, a0 + rw, b0, b1, 0.45, depth, 0.07, "frame")
    _wbox(frame_mat, a1 - rw, a1, b0, b1, 0.45, depth, 0.07, "frame")
    _wbox(frame_mat, a0 + rw + 0.04, a1 - rw - 0.04, b0, b0 + rw, 0.45, depth - 0.04, 0.06, "frame")
    _wbox(frame_mat, a0 + rw + 0.04, a1 - rw - 0.04, b1 - rw, b1, 0.45, depth - 0.04, 0.06, "frame")
    # Horizontal slats (stacked along vertical Y: a for axis=0, b for axis=2)
    ia0, ia1 = a0 + rw + 0.12, a1 - rw - 0.12
    ib0, ib1 = b0 + rw + 0.12, b1 - rw - 0.12
    sd = depth * 0.72
    if axis == 0 and ia1 - ia0 > 0.8:
        step = (ia1 - ia0) / slats
        bw = min(0.42, step * 0.46)
        for i in range(slats):
            cy = ia0 + (i + 0.5) * step
            _wbox(slat_mat, cy - bw * 0.5, cy + bw * 0.5, ib0, ib1, 0.05, sd, 0.05, "louver")
    elif axis == 2 and ib1 - ib0 > 0.8:
        step = (ib1 - ib0) / slats
        bw = min(0.42, step * 0.46)
        for i in range(slats):
            cy = ib0 + (i + 0.5) * step
            _wbox(slat_mat, ia0, ia1, cy - bw * 0.5, cy + bw * 0.5, 0.05, sd, 0.05, "louver")
    return True


def wall_pilaster(m, g, axis, sign, u0, u1, y0, y1, main_mat, trim_mat, depth=0.78, tol=1.0):
    if axis == 0:
        res = wall_box(
            m,
            g,
            0,
            sign,
            y0,
            y1,
            u0,
            u1,
            main_mat,
            depth=depth,
            cut=0.22 * (u1 - u0),
            bevel=0.09,
            tol=tol,
            label="pilaster",
        )
        if res is not None and (y1 - y0) > 6.0:
            wall_box(
                m,
                g,
                0,
                sign,
                y0 + 0.6,
                y0 + 2.4,
                u0 - 0.25,
                u1 + 0.25,
                trim_mat,
                depth=min(depth + 0.20, 1.05),
                bevel=0.08,
                tol=tol,
                label="foot",
            )
            wall_box(
                m,
                g,
                0,
                sign,
                y1 - 2.4,
                y1 - 0.6,
                u0 - 0.25,
                u1 + 0.25,
                trim_mat,
                depth=min(depth + 0.20, 1.05),
                bevel=0.08,
                tol=tol,
                label="cap",
            )
        return res is not None
    else:
        res = wall_box(
            m,
            g,
            2,
            sign,
            u0,
            u1,
            y0,
            y1,
            main_mat,
            depth=depth,
            cut=0.22 * (u1 - u0),
            bevel=0.09,
            tol=tol,
            label="pilaster",
        )
        if res is not None and (y1 - y0) > 6.0:
            wall_box(
                m,
                g,
                2,
                sign,
                u0 - 0.25,
                u1 + 0.25,
                y0 + 0.6,
                y0 + 2.4,
                trim_mat,
                depth=min(depth + 0.20, 1.05),
                bevel=0.08,
                tol=tol,
                label="foot",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                u0 - 0.25,
                u1 + 0.25,
                y1 - 2.4,
                y1 - 0.6,
                trim_mat,
                depth=min(depth + 0.20, 1.05),
                bevel=0.08,
                tol=tol,
                label="cap",
            )
        return res is not None


def sloped_rib_strip(
    m,
    g,
    mat,
    x0,
    x1,
    z0,
    z1,
    steps=6,
    along="x",
    h=0.64,
    sink=0.52,
    bevel=0.09,
    tol=1.6,
    label="rib",
):
    placed = 0
    if along == "x":
        step = (x1 - x0) / steps
        for i in range(steps):
            sx0 = x0 + i * step + 0.14
            sx1 = x0 + (i + 1) * step - 0.14
            if (
                roof_box(
                    m,
                    g,
                    mat,
                    sx0,
                    sx1,
                    z0,
                    z1,
                    h=h,
                    sink=sink,
                    cut=0.18 * min(sx1 - sx0, z1 - z0),
                    bevel=bevel,
                    tol=tol,
                    min_cov=0.90,
                    label=label,
                )
                is not None
            ):
                placed += 1
    else:
        step = (z1 - z0) / steps
        for i in range(steps):
            sz0 = z0 + i * step + 0.14
            sz1 = z0 + (i + 1) * step - 0.14
            if (
                roof_box(
                    m,
                    g,
                    mat,
                    x0,
                    x1,
                    sz0,
                    sz1,
                    h=h,
                    sink=sink,
                    cut=0.18 * min(x1 - x0, sz1 - sz0),
                    bevel=bevel,
                    tol=tol,
                    min_cov=0.90,
                    label=label,
                )
                is not None
            ):
                placed += 1
    return placed


def ring_petal_on_top(
    m, g, mat, cx, cz, r_in, r_out, a0, a1, h=0.62, sink=0.48, bevel=0.10, tol=1.2, label="petal"
):
    ca0, sa0 = math.cos(a0), math.sin(a0)
    ca1, sa1 = math.cos(a1), math.sin(a1)
    am = 0.5 * (a0 + a1)
    cam, sam = math.cos(am), math.sin(am)
    rm = 0.5 * (r_in + r_out)
    pts = [
        (cx + r_in * ca0, cz + r_in * sa0),
        (cx + r_out * ca0, cz + r_out * sa0),
        (cx + r_out * ca1, cz + r_out * sa1),
        (cx + r_in * ca1, cz + r_in * sa1),
    ]
    samples = [
        (cx + rm * cam, cz + rm * sam),
        (cx + (r_in + 0.35) * ca0, cz + (r_in + 0.35) * sa0),
        (cx + (r_out - 0.35) * ca0, cz + (r_out - 0.35) * sa0),
        (cx + (r_out - 0.35) * ca1, cz + (r_out - 0.35) * sa1),
        (cx + (r_in + 0.35) * ca1, cz + (r_in + 0.35) * sa1),
        (cx + (r_in + 0.35) * cam, cz + (r_in + 0.35) * sam),
        (cx + (r_out - 0.35) * cam, cz + (r_out - 0.35) * sam),
    ]
    ys = []
    for sx, sz in samples:
        y = g.top(sx, sz)
        if y is None:
            return None
        ys.append(float(y))
    ys.sort()
    lo_y, hi_y = ys[0], ys[-1]
    if hi_y - lo_y > tol + 1e-6:
        return None
    y_top = min(hi_y + h, lo_y + 1.10)
    if y_top <= hi_y + 0.14:
        y_top = hi_y + 0.26
    if ext_y(m, mat, lo_y - sink, y_top, pts, bevel=bevel, label=label):
        return lo_y, hi_y, y_top
    return None


# ---------------------------------------------------------------------------
# KilFactory T1 - T4
# ---------------------------------------------------------------------------


def _kil_front_jambs(m, g, primary_mat, accent_mat, trim_mat, y_max, energy_bar=False):
    for z0, z1 in ((1.6, 10.6), (49.4, 58.4)):
        wall_box(
            m,
            g,
            0,
            1,
            2.2,
            y_max - 2.0,
            z0,
            z1,
            primary_mat,
            depth=0.68,
            cut=1.1,
            bevel=0.10,
            tol=1.0,
            label="jamb",
        )
        wall_box(
            m,
            g,
            0,
            1,
            2.8,
            5.2,
            z0 + 0.8,
            z1 - 0.8,
            RUBBER,
            depth=0.92,
            bevel=0.08,
            tol=1.0,
            label="bumper",
        )
        wall_box(
            m,
            g,
            0,
            1,
            y_max - 6.2,
            y_max - 3.6,
            z0 + 1.2,
            z1 - 1.2,
            ORANGE,
            depth=0.88,
            bevel=0.07,
            tol=1.0,
            label="hazard",
        )
        if energy_bar:
            wall_box(
                m,
                g,
                0,
                1,
                6.8,
                y_max - 7.6,
                z0 + 3.4,
                z1 - 3.4,
                ENERGY,
                depth=0.86,
                bevel=0.05,
                tol=1.0,
                label="beacon",
            )
        else:
            wall_box(
                m,
                g,
                0,
                1,
                7.2,
                10.4,
                z0 + 3.0,
                z1 - 3.0,
                OPTIC,
                depth=0.90,
                bevel=0.06,
                tol=1.0,
                label="optic",
            )
            wall_box(
                m,
                g,
                0,
                1,
                11.4,
                14.0,
                z0 + 2.2,
                z1 - 2.2,
                trim_mat,
                depth=0.84,
                bevel=0.06,
                tol=1.0,
                label="trim",
            )


def _build_kil_factory_t1(m, g):
    if g.segment is not None:
        return
    y_side = median_top(g, 25, 50, 2, 5) or 20.0
    y_hood = median_top(g, 60, 73, 22, 38) or 26.0

    # 1. Main hall transverse ribs (aligned to dd bands in stamp)
    rib_bands = [(9.6, 16.8), (22.6, 30.2), (40.2, 44.2), (53.2, 57.0)]
    for rx0, rx1 in rib_bands:
        for rz0, rz1 in ((12.8, 22.8), (24.4, 35.6), (37.2, 47.2)):
            res = roof_chamfer(
                m, g, PLATE, rx0, rx1, rz0, rz1, h=0.60, ch=0.7, bevel=0.09, tol=1.0, label="rib"
            )
            if res is not None:
                lo_y, _, y_hi = res
                sbox(
                    m,
                    ALLOY,
                    rx0 + 0.7,
                    y_hi - 0.14,
                    rz0 + 1.2,
                    rx1 - 0.7,
                    min(y_hi + 0.24, lo_y + 1.06),
                    rz1 - 1.2,
                    bevel=0.06,
                    label="clamp",
                )

    # Recessed roof bays: cooling louver vents & copper feed conduits
    for bx0, bx1 in ((17.6, 21.8), (31.2, 39.2), (45.2, 52.2)):
        roof_louver_bay(
            m,
            g,
            ALLOY,
            STEEL,
            bx0,
            bx1,
            23.0,
            37.0,
            slats=3 if (bx1 - bx0) < 5.5 else 4,
            along="x",
            h=0.58,
        )
        for pz in (16.5, 43.5):
            roof_box(
                m,
                g,
                COPPER,
                bx0 + 0.3,
                bx1 - 0.3,
                pz - 0.65,
                pz + 0.65,
                h=0.52,
                bevel=0.08,
                tol=1.0,
                label="conduit",
            )

    # Outer aisle roof trim along z=1..10 & 50..59
    for sz0, sz1 in ((1.6, 5.2), (54.8, 58.4)):
        for sx0, sx1 in ((10.5, 29.0), (31.5, 50.0), (52.5, 72.0)):
            roof_box(
                m,
                g,
                ALLOY,
                sx0,
                sx1,
                sz0,
                sz1,
                h=0.48,
                cut=0.5,
                bevel=0.08,
                tol=1.0,
                label="catwalk",
            )

    # 2. Front exit gantry hood (x=58..75, z=12..48)
    for hz0, hz1 in ((13.0, 23.6), (36.4, 47.0)):
        res = roof_chamfer(
            m, g, PLATE, 58.6, 74.0, hz0, hz1, h=0.68, ch=1.2, bevel=0.10, tol=1.0, label="hood"
        )
        if res is not None:
            lo_y, _, y_hi = res
            sbox(
                m,
                ORANGE,
                70.6,
                y_hi - 0.14,
                hz0 + 1.4,
                73.2,
                min(y_hi + 0.24, lo_y + 1.06),
                hz1 - 1.4,
                bevel=0.05,
                label="hazard",
            )
    roof_chamfer(
        m, g, ALLOY, 59.0, 73.6, 25.0, 35.0, h=0.56, ch=0.9, bevel=0.09, tol=1.0, label="bridge"
    )
    roof_box(m, g, DISPLAY, 70.4, 73.0, 26.6, 33.4, h=0.82, bevel=0.05, tol=1.0, label="display")
    optic_pod(m, g, 63.0, 18.2, scale=1.05, facing=1, h=0.92)
    optic_pod(m, g, 63.0, 41.8, scale=1.05, facing=1, h=0.92)

    # Side cheek details on raised gantry hood (y > y_side + 1)
    for sign in (-1, 1):
        wall_box(
            m,
            g,
            2,
            sign,
            60.0,
            73.0,
            y_side + 1.5,
            y_hood - 1.2,
            ALLOY,
            depth=0.58,
            cut=0.6,
            bevel=0.08,
            tol=1.0,
            label="cheek",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            62.5,
            70.5,
            y_side + 2.4,
            y_hood - 2.2,
            ORANGE,
            depth=0.78,
            bevel=0.05,
            tol=1.0,
            label="stripe",
        )

    # 3. Rear twin exhaust stacks (e towers at x=4.5..9, z=6..12 & 48..54) + rear wall
    for rz in (9.0, 51.0):
        roof_drum_cluster(m, g, GRAPHITE, ALLOY, STEEL, 6.8, rz, r=1.8, h=0.92, sides=10)
    wall_louver_vent(m, g, 0, -1, 5.5, y_side - 3.5, 19.0, 41.0, ALLOY, STEEL, slats=4, depth=0.66)
    for rz0, rz1 in ((5.0, 15.0), (45.0, 55.0)):
        wall_box(
            m,
            g,
            0,
            -1,
            4.0,
            y_side - 3.0,
            rz0,
            rz1,
            PLATE,
            depth=0.62,
            cut=1.0,
            bevel=0.09,
            tol=1.0,
            label="armor",
        )
        wall_box(
            m,
            g,
            0,
            -1,
            7.5,
            y_side - 6.0,
            rz0 + 2.6,
            rz1 - 2.6,
            COPPER,
            depth=0.84,
            bevel=0.07,
            tol=1.0,
            label="manifold",
        )

    # 4. Side walls (-Z and +Z): pilasters, cooling louvers, hatch, hydraulic manifold
    pil_xs = [(4.0, 7.6), (20.5, 24.1), (37.5, 41.1), (54.5, 58.1), (71.5, 75.1)]
    for sign in (-1, 1):
        for px0, px1 in pil_xs:
            wall_pilaster(m, g, 2, sign, px0, px1, 2.0, y_side - 1.8, PLATE, ALLOY, depth=0.76)
        # 4 bays between pilasters
        wall_louver_vent(
            m, g, 2, sign, 9.2, 18.8, 5.5, y_side - 3.6, GRAPHITE, STEEL, slats=4, depth=0.62
        )
        wall_louver_vent(
            m, g, 2, sign, 25.8, 35.8, 5.5, y_side - 3.6, GRAPHITE, STEEL, slats=4, depth=0.62
        )
        # Service access hatch
        wall_box(
            m,
            g,
            2,
            sign,
            42.8,
            52.8,
            4.0,
            y_side - 3.8,
            PLATE,
            depth=0.58,
            cut=0.9,
            bevel=0.09,
            tol=1.0,
            label="hatch",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            44.8,
            50.8,
            6.2,
            9.6,
            DISPLAY,
            depth=0.78,
            bevel=0.05,
            tol=1.0,
            label="display",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            44.5,
            51.0,
            11.2,
            13.0,
            ORANGE,
            depth=0.82,
            bevel=0.05,
            tol=1.0,
            label="trim",
        )
        # Forward hydraulic block
        wall_box(
            m,
            g,
            2,
            sign,
            59.8,
            69.8,
            5.0,
            y_side - 4.0,
            ALLOY,
            depth=0.62,
            cut=0.8,
            bevel=0.08,
            tol=1.0,
            label="housing",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            61.5,
            68.0,
            7.2,
            10.0,
            COPPER,
            depth=0.88,
            bevel=0.07,
            tol=1.0,
            label="pipe",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            61.5,
            68.0,
            11.6,
            14.4,
            COPPER,
            depth=0.88,
            bevel=0.07,
            tol=1.0,
            label="pipe",
        )
        # Base skirt bumpers
        for bx0, bx1 in ((8.5, 19.5), (25.2, 36.4), (42.2, 53.4), (59.2, 70.4)):
            wall_box(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                1.2,
                3.2,
                RUBBER,
                depth=0.74,
                bevel=0.06,
                tol=1.0,
                label="bumper",
            )

    # 5. Front +X jambs (flanking exit doorway)
    _kil_front_jambs(m, g, PLATE, ORANGE, ALLOY, y_side, energy_bar=False)


def _build_kil_factory_t2(m, g):
    if g.segment is not None:
        return
    y_side = median_top(g, 25, 50, 2, 5) or 24.0
    y_hood = median_top(g, 60, 73, 22, 38) or 31.0

    # 1. Twin longitudinal overhead crane rails across the ribbed roof
    rail_segs = [
        (9.6, 17.0),
        (17.8, 22.0),
        (22.8, 30.4),
        (31.2, 39.2),
        (40.2, 44.4),
        (45.2, 52.4),
        (53.2, 57.2),
    ]
    for rz0, rz1 in ((15.4, 19.4), (40.6, 44.6)):
        for rx0, rx1 in rail_segs:
            res = roof_box(
                m, g, STEEL, rx0, rx1, rz0, rz1, h=0.68, bevel=0.08, tol=1.0, label="rail"
            )
            if res is not None:
                lo_y, _, y_hi = res
                sbox(
                    m,
                    ALLOY,
                    rx0 + 0.4,
                    y_hi - 0.12,
                    rz0 + 0.7,
                    rx1 - 0.4,
                    min(y_hi + 0.24, lo_y + 1.06),
                    rz1 - 0.7,
                    bevel=0.05,
                    label="track",
                )

    # Central forge vent bays & blast shutters between rails
    for bx0, bx1 in ((17.6, 21.8), (31.2, 39.2), (45.2, 52.2)):
        roof_louver_bay(
            m,
            g,
            GRAPHITE,
            COPPER,
            bx0,
            bx1,
            21.6,
            38.4,
            slats=3 if (bx1 - bx0) < 5.5 else 4,
            along="x",
            h=0.66,
        )
    for rx0, rx1 in ((9.8, 16.8), (23.0, 30.2), (40.2, 44.2), (53.2, 57.0)):
        roof_chamfer(
            m, g, PLATE, rx0, rx1, 22.2, 37.8, h=0.66, ch=0.9, bevel=0.10, tol=1.0, label="shutter"
        )

    # Outer aisle accumulator drums
    for dx in (14.0, 35.0, 50.0):
        for dz in (8.6, 51.4):
            roof_drum_cluster(m, g, COPPER, STEEL, ALLOY, dx, dz, r=1.55, h=0.84, sides=10)

    # 2. Heavy Front Forge Gantry Crown (x=58..75, z=12..48)
    for hz0, hz1 in ((12.8, 22.8), (37.2, 47.2)):
        res = roof_chamfer(
            m, g, PLATE, 58.4, 74.2, hz0, hz1, h=0.72, ch=1.3, bevel=0.10, tol=1.0, label="carapace"
        )
        if res is not None:
            lo_y, _, y_hi = res
            sbox(
                m,
                ENERGY,
                68.5,
                y_hi - 0.12,
                hz0 + 2.2,
                72.8,
                min(y_hi + 0.24, lo_y + 1.08),
                hz1 - 2.2,
                bevel=0.05,
                label="energy",
            )
    roof_chamfer(
        m, g, ALLOY, 58.8, 73.8, 24.4, 35.6, h=0.68, ch=1.1, bevel=0.10, tol=1.0, label="crown"
    )
    roof_box(m, g, GLASS, 69.8, 73.0, 25.8, 34.2, h=0.92, bevel=0.06, tol=1.0, label="visor")
    optic_pod(m, g, 63.0, 17.8, scale=1.1, facing=1, h=0.94)
    optic_pod(m, g, 63.0, 42.2, scale=1.1, facing=1, h=0.94)

    # High hood side gills
    for sign in (-1, 1):
        wall_louver_vent(
            m,
            g,
            2,
            sign,
            59.5,
            73.0,
            y_side + 1.4,
            y_hood - 1.2,
            ALLOY,
            GRAPHITE,
            slats=3,
            depth=0.66,
        )

    # 3. Rear twin forge stacks & armored -X bulkhead
    for rz in (9.0, 51.0):
        roof_drum_cluster(m, g, GRAPHITE, COPPER, ALLOY, 6.8, rz, r=2.0, h=0.96, sides=12)
    wall_box(
        m,
        g,
        0,
        -1,
        y_side - 5.2,
        y_side - 1.6,
        5.0,
        55.0,
        PLATE,
        depth=0.72,
        cut=0.8,
        bevel=0.09,
        tol=1.0,
        label="brow",
    )
    wall_louver_vent(m, g, 0, -1, 5.0, y_side - 6.8, 7.0, 26.0, ALLOY, STEEL, slats=4, depth=0.66)
    wall_louver_vent(m, g, 0, -1, 5.0, y_side - 6.8, 34.0, 53.0, ALLOY, STEEL, slats=4, depth=0.66)
    wall_box(
        m,
        g,
        0,
        -1,
        4.5,
        y_side - 6.5,
        27.6,
        32.4,
        STEEL,
        depth=0.86,
        cut=0.6,
        bevel=0.08,
        tol=1.0,
        label="spine",
    )
    wall_box(
        m,
        g,
        0,
        -1,
        7.0,
        y_side - 9.0,
        28.8,
        31.2,
        COPPER,
        depth=1.02,
        bevel=0.06,
        tol=1.0,
        label="conduit",
    )

    # 4. Double-tier side walls (-Z and +Z)
    y_mid = 0.52 * y_side
    pil_xs = [(3.8, 7.6), (22.0, 25.8), (41.0, 44.8), (59.5, 63.3), (72.0, 75.6)]
    for sign in (-1, 1):
        # Horizontal belt armor stringer
        wall_box(
            m,
            g,
            2,
            sign,
            3.0,
            76.2,
            y_mid - 1.1,
            y_mid + 1.1,
            ALLOY,
            depth=0.84,
            bevel=0.08,
            tol=1.0,
            label="belt",
        )
        for px0, px1 in pil_xs:
            wall_pilaster(m, g, 2, sign, px0, px1, 2.0, y_side - 1.6, PLATE, STEEL, depth=0.76)
        # Upper tier: 3 heavy copper/graphite heat-exchanger bays
        for bx0, bx1 in ((9.2, 20.4), (27.4, 39.4), (46.4, 57.8)):
            wall_louver_vent(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                y_mid + 2.0,
                y_side - 2.4,
                GRAPHITE,
                COPPER,
                slats=3,
                depth=0.68,
            )
        # Forward upper telemetry bay
        wall_box(
            m,
            g,
            2,
            sign,
            64.6,
            70.8,
            y_mid + 2.0,
            y_side - 2.6,
            PLATE,
            depth=0.62,
            cut=0.6,
            bevel=0.08,
            tol=1.0,
            label="panel",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            65.8,
            69.6,
            y_mid + 3.2,
            y_side - 4.0,
            ENERGY,
            depth=0.82,
            bevel=0.05,
            tol=1.0,
            label="indicator",
        )
        # Lower tier: buttresses, pipes, service bay
        for bx0, bx1 in ((9.2, 20.4), (27.4, 39.4)):
            wall_box(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                3.2,
                y_mid - 2.0,
                PLATE,
                depth=0.58,
                cut=0.8,
                bevel=0.08,
                tol=1.0,
                label="armor",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0 + 1.4,
                bx1 - 1.4,
                5.2,
                7.6,
                COPPER,
                depth=0.84,
                bevel=0.06,
                tol=1.0,
                label="pipe",
            )
        wall_box(
            m,
            g,
            2,
            sign,
            46.4,
            57.8,
            3.2,
            y_mid - 2.0,
            ALLOY,
            depth=0.60,
            cut=0.8,
            bevel=0.08,
            tol=1.0,
            label="hatch",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            48.2,
            56.0,
            5.0,
            8.2,
            ORANGE,
            depth=0.80,
            bevel=0.05,
            tol=1.0,
            label="hazard",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            64.6,
            70.8,
            3.2,
            y_mid - 2.0,
            RUBBER,
            depth=0.76,
            bevel=0.06,
            tol=1.0,
            label="bumper",
        )

    # 5. Front +X reinforced exit pillars
    _kil_front_jambs(m, g, PLATE, ORANGE, ALLOY, y_side, energy_bar=True)


def _build_kil_factory_t3(m, g):
    if g.segment is not None:
        return
    y_outer = median_top(g, 25, 50, 2, 4.5) or 29.0
    y_valley = median_top(g, 60, 72, 26, 34) or 37.0
    y_tower = median_top(g, 60, 72, 15, 21) or 45.0

    # 1. Twin Monumental Front Pylon Towers (x=58..75, z=12..24 & 36..48)
    for tz0, tz1, sgn_in in ((12.8, 23.2, -1), (36.8, 47.2, 1)):
        tzc = 0.5 * (tz0 + tz1)
        res = roof_chamfer(
            m, g, PLATE, 59.0, 74.2, tz0, tz1, h=0.72, ch=1.5, bevel=0.10, tol=1.5, label="crown"
        )
        if res is not None:
            lo_y, _, y_hi = res
            sbox(
                m,
                IVORY,
                61.0,
                y_hi - 0.14,
                tz0 + 1.8,
                72.0,
                min(y_hi + 0.24, lo_y + 1.06),
                tz1 - 1.8,
                bevel=0.07,
                cut=0.9,
                axis=1,
                label="shroud",
            )
        optic_pod(m, g, 70.2, tzc, scale=1.05, facing=1, h=0.94, tol=1.5)
        roof_drum_cluster(m, g, COPPER, ALLOY, ENERGY, 63.2, tzc, r=2.0, h=0.88, sides=10, tol=1.5)

        # Inner canyon walls facing z=30
        if y_tower - y_valley >= 4.0:
            ip = inner_z_patch(
                g, 60.0, 73.5, y_valley + 1.2, y_tower - 1.2, 30.0, sgn_in, max_steps=16, tol=1.2
            )
            if ip is not None:
                lo_z, hi_z, _ = ip
                # If sgn_in == -1, tower is on -Z side, inner face faces +Z
                face_dir = -sgn_in
                if face_dir > 0:
                    c_in, c_out = lo_z - 0.45, min(hi_z + 0.65, lo_z + 1.08)
                    c_en = min(hi_z + 0.90, lo_z + 1.12)
                else:
                    c_in, c_out = hi_z + 0.45, max(lo_z - 0.65, hi_z - 1.08)
                    c_en = max(lo_z - 0.90, hi_z - 1.12)
                z_a, z_b = (c_in, c_out) if face_dir > 0 else (c_out, c_in)
                sbox(
                    m,
                    ALLOY,
                    60.4,
                    y_valley + 1.2,
                    z_a,
                    73.2,
                    y_tower - 1.2,
                    z_b,
                    bevel=0.07,
                    label="canyon_wall",
                )
                ze_a, ze_b = (c_out - 0.10, c_en) if face_dir > 0 else (c_en, c_out + 0.10)
                for ex in (62.8, 66.8, 70.8):
                    sbox(
                        m,
                        ENERGY,
                        ex - 0.55,
                        y_valley + 1.8,
                        ze_a,
                        ex + 0.55,
                        y_tower - 1.8,
                        ze_b,
                        bevel=0.04,
                        label="emitter_rib",
                    )

        # Front +X tower face
        wall_box(
            m,
            g,
            0,
            1,
            y_valley - 2.0,
            y_tower - 1.8,
            tz0 + 0.6,
            tz1 - 0.6,
            PLATE,
            depth=0.68,
            cut=1.0,
            bevel=0.09,
            tol=1.2,
            label="tower_face",
        )
        wall_box(
            m,
            g,
            0,
            1,
            y_valley + 0.5,
            y_tower - 3.0,
            tzc - 1.4,
            tzc + 1.4,
            GRAPHITE,
            depth=0.88,
            bevel=0.05,
            tol=1.2,
            label="slit",
        )
        wall_box(
            m,
            g,
            0,
            1,
            y_valley + 1.5,
            y_tower - 4.0,
            tzc - 0.5,
            tzc + 0.5,
            ENERGY,
            depth=1.02,
            bevel=0.04,
            tol=1.2,
            label="conduit",
        )

    # 2. Central Recessed Front Valley: Foundry Control Bridge (x=58..74, z=24..36)
    res = roof_chamfer(
        m, g, ALLOY, 59.5, 73.0, 25.4, 34.6, h=0.68, ch=1.1, bevel=0.09, tol=1.2, label="bridge"
    )
    if res is not None:
        lo_y, _, y_hi = res
        sbox(
            m,
            GLASS,
            68.8,
            y_hi - 0.12,
            26.6,
            72.2,
            min(y_hi + 0.30, lo_y + 1.08),
            33.4,
            bevel=0.06,
            label="visor",
        )
        sbox(
            m,
            DISPLAY,
            65.2,
            y_hi - 0.12,
            27.6,
            68.0,
            min(y_hi + 0.24, lo_y + 1.04),
            32.4,
            bevel=0.05,
            label="display",
        )
        sbox(
            m,
            IVORY,
            60.6,
            y_hi - 0.12,
            26.8,
            64.4,
            min(y_hi + 0.22, lo_y + 1.02),
            33.2,
            bevel=0.06,
            label="roof_cap",
        )

    # 3. Terraced Hall Roof: outer buttress caps, mid busbars, central vault louvers
    outer_ribs = [(9.2, 17.2), (22.6, 30.6), (36.0, 40.4), (49.2, 57.0)]
    for rz0, rz1 in ((1.0, 5.2), (54.8, 59.0)):
        for rx0, rx1 in outer_ribs:
            roof_chamfer(
                m,
                g,
                PLATE,
                rx0,
                rx1,
                rz0,
                rz1,
                h=0.64,
                ch=0.6,
                bevel=0.08,
                tol=1.2,
                label="buttress_cap",
            )

    # Mid terrace longitudinal high-voltage busbars (r1 & r8: z=6.5..11.5 & 48.5..53.5)
    for mz0, mz1 in ((7.2, 11.2), (48.8, 52.8)):
        for rx0, rx1 in ((6.0, 20.0), (22.5, 36.5), (39.0, 53.0)):
            res = roof_box(
                m,
                g,
                COPPER,
                rx0,
                rx1,
                mz0 + 0.7,
                mz1 - 0.7,
                h=0.62,
                bevel=0.08,
                tol=1.2,
                label="busbar",
            )
            if res is not None:
                lo_y, _, y_hi = res
                xm = 0.5 * (rx0 + rx1)
                sbox(
                    m,
                    IVORY,
                    xm - 1.1,
                    lo_y - 0.42,
                    mz0,
                    xm + 1.1,
                    min(y_hi + 0.24, lo_y + 1.06),
                    mz1,
                    bevel=0.06,
                    label="insulator",
                )

    # Central hall vault roof (z=14..46, x=10..56)
    for bx0, bx1 in ((11.0, 21.0), (24.5, 34.5), (38.0, 48.0)):
        roof_louver_bay(
            m, g, ALLOY, STEEL, bx0, bx1, 21.0, 39.0, slats=4, along="x", h=0.64, tol=1.2
        )
    for rx0, rx1 in ((21.4, 24.1), (34.9, 37.6), (48.6, 55.6)):
        roof_chamfer(
            m, g, PLATE, rx0, rx1, 15.0, 45.0, h=0.64, ch=0.9, bevel=0.09, tol=1.4, label="rib"
        )

    # 4. Monumental Side Walls (-Z and +Z)
    y_mid = 0.54 * y_outer
    pil_xs = [(3.5, 7.5), (17.5, 21.5), (31.5, 35.5), (45.5, 49.5), (60.0, 64.0), (72.5, 76.2)]
    for sign in (-1, 1):
        wall_box(
            m,
            g,
            2,
            sign,
            3.0,
            76.8,
            y_mid - 1.2,
            y_mid + 1.2,
            ALLOY,
            depth=0.82,
            bevel=0.08,
            tol=1.0,
            label="belt",
        )
        for px0, px1 in pil_xs:
            wall_pilaster(m, g, 2, sign, px0, px1, 2.2, y_outer - 1.6, PLATE, IVORY, depth=0.78)
        for bx0, bx1 in ((9.2, 16.0), (23.2, 30.0), (37.2, 44.0), (51.2, 58.4)):
            wall_louver_vent(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                y_mid + 2.2,
                y_outer - 2.4,
                GRAPHITE,
                STEEL,
                slats=4,
                depth=0.66,
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                3.5,
                y_mid - 2.4,
                PLATE,
                depth=0.56,
                cut=0.8,
                bevel=0.08,
                tol=1.0,
                label="skirt",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0 + 1.0,
                bx1 - 1.0,
                y_mid - 4.4,
                y_mid - 3.0,
                ENERGY,
                depth=0.80,
                bevel=0.04,
                tol=1.0,
                label="indicator",
            )
        wall_box(
            m,
            g,
            2,
            sign,
            65.4,
            71.2,
            3.5,
            y_outer - 2.8,
            ALLOY,
            depth=0.64,
            cut=0.8,
            bevel=0.08,
            tol=1.0,
            label="bay",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            66.6,
            70.0,
            5.5,
            11.5,
            ORANGE,
            depth=0.84,
            bevel=0.05,
            tol=1.0,
            label="hazard",
        )

    # 5. Rear -X bulkhead & front +X lower jambs
    wall_louver_vent(m, g, 0, -1, 5.5, y_outer - 4.5, 7.0, 22.0, ALLOY, STEEL, slats=5, depth=0.66)
    wall_louver_vent(m, g, 0, -1, 5.5, y_outer - 4.5, 38.0, 53.0, ALLOY, STEEL, slats=5, depth=0.66)
    ep_r = edge_patch(g, 0, -1, 10.0, 22.0, 25.0, 35.0, tol=1.0)
    if ep_r is not None:
        lo_x, hi_x, _ = ep_r
        cyl_x(
            m, ALLOY, lo_x - 0.65, hi_x + 0.50, 16.0, 30.0, 4.4, sides=12, bevel=0.10, label="hub"
        )
        cyl_x(
            m, COPPER, lo_x - 0.90, lo_x - 0.30, 16.0, 30.0, 3.1, sides=12, bevel=0.08, label="coil"
        )
        cyl_x(
            m,
            GRAPHITE,
            lo_x - 1.04,
            lo_x - 0.55,
            16.0,
            30.0,
            1.8,
            sides=10,
            bevel=0.05,
            label="core",
        )
    _kil_front_jambs(m, g, PLATE, ORANGE, IVORY, y_outer, energy_bar=True)


def _build_kil_factory_t4(m, g):
    if g.segment is not None:
        return
    y_outer = median_top(g, 25, 50, 2, 4.5) or 35.0
    y_valley = median_top(g, 62, 72, 26, 34) or 43.0
    y_spire = median_top(g, 63, 72, 15, 21) or 55.0

    # 1. Twin Soaring Matter-Assembler Citadel Spires (x=62..75, z=12..24 & 36..48)
    for tz0, tz1, sgn_in in ((12.8, 23.2, -1), (36.8, 47.2, 1)):
        tzc = 0.5 * (tz0 + tz1)
        res = roof_chamfer(
            m,
            g,
            IVORY,
            62.2,
            74.4,
            tz0,
            tz1,
            h=0.72,
            ch=1.6,
            bevel=0.10,
            tol=1.5,
            label="spire_crown",
        )
        if res is not None:
            lo_y, _, y_hi = res
            sbox(
                m,
                PLATE,
                64.0,
                y_hi - 0.12,
                tz0 + 1.6,
                72.6,
                min(y_hi + 0.26, lo_y + 1.08),
                tz1 - 1.6,
                bevel=0.07,
                cut=0.9,
                axis=1,
                label="cap",
            )
        roof_drum_cluster(m, g, COPPER, ENERGY, IVORY, 67.6, tzc, r=2.3, h=0.94, sides=12, tol=1.5)
        optic_pod(m, g, 72.0, tzc, scale=0.95, facing=1, h=0.92, tol=1.5)

        # Inner canyon plasma channels
        if y_spire - y_valley >= 4.0:
            ip = inner_z_patch(
                g, 62.6, 73.8, y_valley + 1.4, y_spire - 1.4, 30.0, sgn_in, max_steps=16, tol=1.2
            )
            if ip is not None:
                lo_z, hi_z, _ = ip
                face_dir = -sgn_in
                if face_dir > 0:
                    c_in, c_out = lo_z - 0.45, min(hi_z + 0.65, lo_z + 1.06)
                    c_en = min(hi_z + 0.94, lo_z + 1.12)
                else:
                    c_in, c_out = hi_z + 0.45, max(lo_z - 0.65, hi_z - 1.06)
                    c_en = max(lo_z - 0.94, hi_z - 1.12)
                za, zb = (c_in, c_out) if face_dir > 0 else (c_out, c_in)
                sbox(
                    m,
                    IVORY,
                    63.0,
                    y_valley + 1.4,
                    za,
                    73.4,
                    y_spire - 1.4,
                    zb,
                    bevel=0.08,
                    label="canyon_clad",
                )
                ea, eb = (c_out - 0.10, c_en) if face_dir > 0 else (c_en, c_out + 0.10)
                for ex in (65.0, 68.2, 71.4):
                    sbox(
                        m,
                        ENERGY,
                        ex - 0.55,
                        y_valley + 2.0,
                        ea,
                        ex + 0.55,
                        y_spire - 2.0,
                        eb,
                        bevel=0.04,
                        label="projector",
                    )
                sbox(
                    m,
                    COPPER,
                    63.6,
                    0.5 * (y_valley + y_spire) - 0.7,
                    ea,
                    72.8,
                    0.5 * (y_valley + y_spire) + 0.7,
                    eb,
                    bevel=0.04,
                    label="coil_bar",
                )

        # Front +X spire face
        wall_box(
            m,
            g,
            0,
            1,
            y_valley - 3.0,
            y_spire - 1.8,
            tz0 + 0.6,
            tz1 - 0.6,
            IVORY,
            depth=0.68,
            cut=1.1,
            bevel=0.10,
            tol=1.2,
            label="spire_face",
        )
        wall_box(
            m,
            g,
            0,
            1,
            y_valley - 1.0,
            y_spire - 3.2,
            tzc - 1.8,
            tzc + 1.8,
            CORE,
            depth=0.86,
            bevel=0.05,
            tol=1.2,
            label="channel",
        )
        wall_box(
            m,
            g,
            0,
            1,
            y_valley + 0.4,
            y_spire - 4.4,
            tzc - 0.7,
            tzc + 0.7,
            ENERGY,
            depth=1.04,
            bevel=0.04,
            tol=1.2,
            label="energy_vein",
        )
        wall_box(
            m,
            g,
            0,
            1,
            y_spire - 6.8,
            y_spire - 5.2,
            tz0 + 1.4,
            tz1 - 1.4,
            COPPER,
            depth=0.98,
            bevel=0.05,
            tol=1.2,
            label="ring",
        )

    # 2. Central High-Canyon Overseer Deck (x=60..74, z=24..36)
    res = roof_chamfer(
        m, g, IVORY, 60.5, 73.5, 25.2, 34.8, h=0.70, ch=1.3, bevel=0.10, tol=1.2, label="overseer"
    )
    if res is not None:
        lo_y, _, y_hi = res
        sbox(
            m,
            GLASS,
            69.2,
            y_hi - 0.12,
            26.4,
            72.4,
            min(y_hi + 0.30, lo_y + 1.08),
            33.6,
            bevel=0.06,
            label="visor",
        )
        sbox(
            m,
            DISPLAY,
            65.4,
            y_hi - 0.12,
            27.6,
            68.4,
            min(y_hi + 0.24, lo_y + 1.04),
            32.4,
            bevel=0.05,
            label="display",
        )
        for ez in (26.0, 34.0):
            sbox(
                m,
                ENERGY,
                61.5,
                y_hi - 0.10,
                ez - 0.45,
                68.6,
                min(y_hi + 0.26, lo_y + 1.04),
                ez + 0.45,
                bevel=0.04,
                label="rail",
            )

    # 3. Longitudinal Superstructure Roof: twin cryo-energy spines + central vault hatches
    for sz0, sz1 in ((6.8, 11.4), (48.6, 53.2)):
        szc = 0.5 * (sz0 + sz1)
        for rx0, rx1 in ((6.0, 21.0), (23.5, 38.5), (41.0, 56.0)):
            res = roof_box(
                m, g, ALLOY, rx0, rx1, sz0, sz1, h=0.64, bevel=0.08, tol=1.2, label="spine"
            )
            if res is not None:
                lo_y, _, y_hi = res
                sbox(
                    m,
                    ENERGY,
                    rx0 + 0.8,
                    y_hi - 0.12,
                    szc - 0.55,
                    rx1 - 0.8,
                    min(y_hi + 0.24, lo_y + 1.06),
                    szc + 0.55,
                    bevel=0.04,
                    label="conduit",
                )
                xm = 0.5 * (rx0 + rx1)
                sbox(
                    m,
                    COPPER,
                    xm - 1.2,
                    lo_y - 0.40,
                    sz0 - 0.25,
                    xm + 1.2,
                    min(y_hi + 0.30, lo_y + 1.10),
                    sz1 + 0.25,
                    bevel=0.06,
                    label="collar",
                )

    # Central vault alternating hatches & cryo louvers
    for bx0, bx1 in ((10.5, 20.5), (26.0, 36.0), (41.5, 51.5)):
        roof_louver_bay(
            m, g, GRAPHITE, COPPER, bx0, bx1, 20.5, 39.5, slats=4, along="x", h=0.66, tol=1.2
        )
    for hx0, hx1 in ((21.2, 25.2), (36.8, 40.8), (52.4, 58.6)):
        res = roof_chamfer(
            m, g, PLATE, hx0, hx1, 14.8, 45.2, h=0.68, ch=0.9, bevel=0.10, tol=1.4, label="baffle"
        )
        if res is not None:
            lo_y, _, y_hi = res
            sbox(
                m,
                IVORY,
                hx0 + 0.8,
                y_hi - 0.12,
                22.0,
                hx1 - 0.8,
                min(y_hi + 0.24, lo_y + 1.06),
                38.0,
                bevel=0.06,
                label="clad",
            )

    # Outer perimeter ledges
    for oz0, oz1 in ((1.0, 4.8), (55.2, 59.0)):
        for rx0, rx1 in ((8.0, 32.0), (36.0, 60.0)):
            roof_box(m, g, SLATE, rx0, rx1, oz0, oz1, h=0.46, bevel=0.07, tol=1.2, label="curb")

    # 4. Monumental Multi-Tier Side Walls (-Z and +Z)
    y_mid = 0.52 * y_outer
    pil_xs = [(4.0, 8.0), (19.0, 23.0), (34.0, 38.0), (49.0, 53.0), (64.0, 68.0)]
    for sign in (-1, 1):
        wall_box(
            m,
            g,
            2,
            sign,
            3.0,
            76.5,
            y_mid - 1.3,
            y_mid + 1.3,
            IVORY,
            depth=0.84,
            bevel=0.08,
            tol=1.0,
            label="belt",
        )
        for px0, px1 in pil_xs:
            wall_pilaster(m, g, 2, sign, px0, px1, 2.2, y_outer - 1.8, IVORY, PLATE, depth=0.80)
        for bx0, bx1 in ((9.8, 17.4), (24.8, 32.4), (39.8, 47.4), (54.8, 62.4)):
            wall_louver_vent(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                y_mid + 2.6,
                y_outer - 4.4,
                GRAPHITE,
                COPPER,
                slats=4,
                depth=0.68,
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0 + 0.6,
                bx1 - 0.6,
                y_outer - 3.6,
                y_outer - 2.0,
                ENERGY,
                depth=0.86,
                bevel=0.05,
                tol=1.0,
                label="sight",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                3.8,
                y_mid - 2.6,
                PLATE,
                depth=0.60,
                cut=0.9,
                bevel=0.09,
                tol=1.0,
                label="armor",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0 + 1.2,
                bx1 - 1.2,
                1.4,
                3.2,
                RUBBER,
                depth=0.76,
                bevel=0.06,
                tol=1.0,
                label="bumper",
            )
        # Forward flank accent
        wall_box(
            m,
            g,
            2,
            sign,
            69.6,
            76.0,
            4.0,
            y_outer - 3.0,
            ALLOY,
            depth=0.66,
            cut=0.9,
            bevel=0.09,
            tol=1.0,
            label="shield",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            71.0,
            74.6,
            6.0,
            12.0,
            ORANGE,
            depth=0.86,
            bevel=0.05,
            tol=1.0,
            label="hazard",
        )

    # 5. Rear -X Cryo-Reactor Intake Wall (uniform height 9) & Front +X Portals
    y_rear = median_top(g, 1.0, 3.5, 20.0, 40.0) or 32.0
    yc = 0.52 * y_rear
    ep_r = edge_patch(g, 0, -1, yc - 7.0, yc + 7.0, 22.0, 38.0, tol=1.0)
    if ep_r is not None:
        lo_x, hi_x, _ = ep_r
        cyl_x(
            m, ALLOY, lo_x - 0.66, hi_x + 0.50, yc, 30.0, 6.8, sides=16, bevel=0.10, label="intake"
        )
        cyl_x(
            m, COPPER, lo_x - 0.86, lo_x - 0.25, yc, 30.0, 5.1, sides=16, bevel=0.08, label="coil"
        )
        cyl_x(m, CORE, lo_x - 0.96, lo_x - 0.45, yc, 30.0, 3.4, sides=14, bevel=0.06, label="core")
        cyl_x(
            m, ENERGY, lo_x - 1.08, lo_x - 0.65, yc, 30.0, 1.8, sides=12, bevel=0.05, label="node"
        )
    wall_louver_vent(
        m, g, 0, -1, 5.5, y_rear - 4.5, 5.5, 19.0, GRAPHITE, STEEL, slats=5, depth=0.66
    )
    wall_louver_vent(
        m, g, 0, -1, 5.5, y_rear - 4.5, 41.0, 54.5, GRAPHITE, STEEL, slats=5, depth=0.66
    )
    _kil_front_jambs(m, g, IVORY, ORANGE, PLATE, y_outer, energy_bar=True)


# ---------------------------------------------------------------------------
# GrebenStorage (hull root + repeated moving segments)
# ---------------------------------------------------------------------------


def _build_greben_hull(m, g):
    lx, _, lz = g.lo
    hx, hy, hz = g.hi
    zc = 0.5 * (lz + hz)
    y_apron = median_top(g, lx + 6, lx + 30, zc - 20, zc + 20) or 22.0
    y_vault = median_top(g, lx + 65, hx - 12, zc - 20, zc + 20) or float(hy)

    # Locate exact X transition from low apron to tall vault
    y_thresh = 0.5 * (y_apron + y_vault)
    x_step = lx + 39.0
    for ix in range(int(lx + 16), int(min(hx - 16, lx + 72))):
        t = g.top(ix + 0.5, zc)
        if t is not None and t >= y_thresh:
            x_step = float(ix)
            break

    # 1. Dorsal "Greben" Comb Crest & Telemetry Spine on tall vault roof
    vx0 = x_step + 4.0
    vx1 = hx - 4.0
    vlen = vx1 - vx0
    n_ribs = 7
    rib_step = vlen / n_ribs
    for i in range(n_ribs):
        rx = vx0 + (i + 0.5) * rib_step
        rx0, rx1 = rx - 3.8, rx + 3.8
        # Left, Center, Right adaptive comb-rib segments
        for rz0, rz1 in ((lz + 4.0, lz + 25.0), (lz + 28.0, hz - 28.0), (hz - 25.0, hz - 4.0)):
            res = roof_chamfer(
                m,
                g,
                PLATE,
                rx0,
                rx1,
                rz0,
                rz1,
                h=0.72,
                ch=1.2,
                bevel=0.10,
                tol=1.2,
                label="comb_rib",
            )
            if res is not None:
                lo_y, _, y_hi = res
                sbox(
                    m,
                    ALLOY,
                    rx0 + 1.2,
                    y_hi - 0.12,
                    rz0 + 2.0,
                    rx1 - 1.2,
                    min(y_hi + 0.26, lo_y + 1.08),
                    rz1 - 2.0,
                    bevel=0.06,
                    label="crest",
                )
        # Between ribs: cooling louvers + telemetry capacity bar
        if i < n_ribs - 1:
            bx0 = rx1 + 1.6
            bx1 = rx + rib_step - 3.8 - 1.6
            if bx1 - bx0 > 4.0:
                if i % 2 == 0:
                    roof_louver_bay(
                        m,
                        g,
                        GRAPHITE,
                        STEEL,
                        bx0,
                        bx1,
                        lz + 8.0,
                        lz + 24.0,
                        slats=3,
                        along="x",
                        h=0.62,
                        tol=1.2,
                    )
                    roof_louver_bay(
                        m,
                        g,
                        GRAPHITE,
                        STEEL,
                        bx0,
                        bx1,
                        hz - 24.0,
                        hz - 8.0,
                        slats=3,
                        along="x",
                        h=0.62,
                        tol=1.2,
                    )
                else:
                    for cz_p in (lz + 16.0, hz - 16.0):
                        roof_box(
                            m,
                            g,
                            COPPER,
                            bx0 + 0.5,
                            bx1 - 0.5,
                            cz_p - 1.6,
                            cz_p + 1.6,
                            h=0.68,
                            bevel=0.09,
                            tol=1.2,
                            label="manifold",
                        )
                # Capacity gauge bars down center spine
                roof_box(
                    m,
                    g,
                    GRAPHITE,
                    bx0,
                    bx1,
                    zc - 5.2,
                    zc + 5.2,
                    h=0.46,
                    bevel=0.06,
                    tol=1.2,
                    label="gauge_frame",
                )
                bar_mat = ENERGY if i < 4 else DISPLAY
                roof_box(
                    m,
                    g,
                    bar_mat,
                    bx0 + 0.9,
                    bx1 - 0.9,
                    zc - 3.4,
                    zc + 3.4,
                    h=0.76,
                    bevel=0.05,
                    tol=1.2,
                    label="capacity_bar",
                )

    # 2. Long Vault Side Walls (-Z and +Z): pilasters, louvers, hatches, pipes
    y_mid = 0.52 * y_vault
    n_pils = 6
    pil_span = (vx1 - vx0) / (n_pils - 1)
    pil_xs = [vx0 + i * pil_span for i in range(n_pils)]
    for sign in (-1, 1):
        # Horizontal structural belt
        for i in range(n_pils - 1):
            bx0, bx1 = pil_xs[i] + 3.2, pil_xs[i + 1] - 3.2
            wall_box(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                y_mid - 2.0,
                y_mid + 2.0,
                ALLOY,
                depth=0.80,
                bevel=0.08,
                tol=1.0,
                label="belt",
            )
        for px in pil_xs:
            wall_pilaster(
                m,
                g,
                2,
                sign,
                px - 2.4,
                px + 2.4,
                4.0,
                y_vault - 4.0,
                PLATE,
                ALLOY,
                depth=0.84,
                tol=1.0,
            )
        for i in range(n_pils - 1):
            bx0, bx1 = pil_xs[i] + 4.2, pil_xs[i + 1] - 4.2
            if bx1 - bx0 < 6.0:
                continue
            # Upper bay: slatted thermal louver + status bar
            wall_louver_vent(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                y_mid + 6.0,
                y_vault - 12.0,
                GRAPHITE,
                STEEL,
                slats=4,
                depth=0.68,
                tol=1.0,
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0 + 2.0,
                bx1 - 2.0,
                y_vault - 9.2,
                y_vault - 6.0,
                ENERGY if i % 2 == 0 else ORANGE,
                depth=0.84,
                bevel=0.05,
                tol=1.0,
                label="status",
            )
            # Lower bay: armored canister hatch + copper transfer pipe + rubber dock bumper
            wall_box(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                10.0,
                y_mid - 6.0,
                PLATE,
                depth=0.62,
                cut=1.6,
                bevel=0.10,
                tol=1.0,
                label="hatch",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0 + 2.4,
                bx1 - 2.4,
                y_mid - 14.0,
                y_mid - 10.4,
                COPPER,
                depth=0.90,
                bevel=0.07,
                tol=1.0,
                label="pipe",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0 + 1.0,
                bx1 - 1.0,
                2.5,
                6.5,
                RUBBER,
                depth=0.78,
                bevel=0.07,
                tol=1.0,
                label="bumper",
            )

    # 3. Front +X Monumental Vault Bulkhead
    for z0, z1 in ((lz + 7.0, zc - 4.0), (zc + 4.0, hz - 7.0)):
        wall_box(
            m,
            g,
            0,
            1,
            10.0,
            y_mid - 4.0,
            z0,
            z1,
            PLATE,
            depth=0.72,
            cut=2.2,
            bevel=0.10,
            tol=1.0,
            label="vault_door",
        )
        wall_box(
            m,
            g,
            0,
            1,
            y_mid + 4.0,
            y_vault - 16.0,
            z0,
            z1,
            PLATE,
            depth=0.72,
            cut=2.2,
            bevel=0.10,
            tol=1.0,
            label="vault_door",
        )
        wall_box(
            m,
            g,
            0,
            1,
            14.0,
            22.0,
            z0 + 4.0,
            z1 - 4.0,
            ORANGE,
            depth=0.92,
            bevel=0.06,
            tol=1.0,
            label="hazard",
        )
        wall_louver_vent(
            m,
            g,
            0,
            1,
            y_mid + 9.0,
            y_vault - 22.0,
            z0 + 4.0,
            z1 - 4.0,
            GRAPHITE,
            STEEL,
            slats=3,
            depth=0.88,
            tol=1.0,
        )
    # Central locking spine & upper inspection kiosk on +X face
    wall_box(
        m,
        g,
        0,
        1,
        8.0,
        y_vault - 14.0,
        zc - 2.8,
        zc + 2.8,
        STEEL,
        depth=0.92,
        cut=0.7,
        bevel=0.09,
        tol=1.0,
        label="lock_bar",
    )
    wall_box(
        m,
        g,
        0,
        1,
        y_vault - 13.0,
        y_vault - 4.5,
        zc - 15.0,
        zc + 15.0,
        ALLOY,
        depth=0.76,
        cut=1.2,
        bevel=0.09,
        tol=1.0,
        label="kiosk",
    )
    wall_box(
        m,
        g,
        0,
        1,
        y_vault - 11.2,
        y_vault - 6.5,
        zc - 11.0,
        zc + 11.0,
        GLASS,
        depth=0.96,
        bevel=0.06,
        tol=1.0,
        label="window",
    )
    wall_box(
        m,
        g,
        0,
        1,
        2.5,
        6.5,
        lz + 10.0,
        hz - 10.0,
        RUBBER,
        depth=0.82,
        bevel=0.07,
        tol=1.0,
        label="bumper",
    )

    # 4. Vertical Step Wall at x ≈ x_step (-X face of tall vault above apron)
    y_st0 = y_apron + 6.0
    y_st1 = y_vault - 6.0
    if y_st1 - y_st0 > 18.0:
        wall_louver_vent(
            m,
            g,
            0,
            -1,
            y_st0 + 8.0,
            y_st1 - 12.0,
            zc - 14.0,
            zc + 14.0,
            GRAPHITE,
            STEEL,
            slats=5,
            depth=0.70,
            tol=1.2,
        )
        for rz in (lz + 14.0, hz - 14.0):
            wall_box(
                m,
                g,
                0,
                -1,
                y_st0,
                y_st1,
                rz - 3.0,
                rz + 3.0,
                ALLOY,
                depth=0.78,
                cut=0.6,
                bevel=0.08,
                tol=1.2,
                label="riser_frame",
            )
            wall_box(
                m,
                g,
                0,
                -1,
                y_st0 + 2.0,
                y_st1 - 2.0,
                rz - 1.5,
                rz + 1.5,
                COPPER,
                depth=0.98,
                bevel=0.07,
                tol=1.2,
                label="riser_pipe",
            )
        wall_box(
            m,
            g,
            0,
            -1,
            y_st1 - 7.0,
            y_st1 - 1.5,
            zc - 16.0,
            zc + 16.0,
            PLATE,
            depth=0.86,
            cut=1.0,
            bevel=0.09,
            tol=1.2,
            label="hoist_brow",
        )
        wall_box(
            m,
            g,
            0,
            -1,
            y_st1 - 5.5,
            y_st1 - 2.8,
            zc - 5.0,
            zc + 5.0,
            OPTIC,
            depth=1.04,
            bevel=0.05,
            tol=1.2,
            label="camera",
        )

    # 5. Low -X Cargo Transfer Apron (x ∈ [lx+2, x_step-2])
    ax0, ax1 = lx + 3.0, x_step - 3.0
    if ax1 - ax0 > 12.0:
        # Perimeter guide curbs
        for cz0, cz1 in ((lz + 2.5, lz + 7.5), (hz - 7.5, hz - 2.5)):
            roof_box(
                m, g, ALLOY, ax0, ax1, cz0, cz1, h=0.62, cut=0.8, bevel=0.08, tol=1.2, label="curb"
            )
            roof_box(
                m,
                g,
                ORANGE,
                ax0 + 3.0,
                ax1 - 3.0,
                cz0 + 1.2,
                cz1 - 1.2,
                h=0.88,
                bevel=0.05,
                tol=1.2,
                label="hazard",
            )
        # Longitudinal cargo guide rails
        for gz in (zc - 14.0, zc, zc + 14.0):
            roof_box(
                m,
                g,
                STEEL,
                ax0 + 3.0,
                ax1 - 1.5,
                gz - 1.3,
                gz + 1.3,
                h=0.52,
                bevel=0.07,
                tol=1.2,
                label="guide_rail",
            )
        # Twin valve coupling drums & docking console
        roof_drum_cluster(
            m, g, COPPER, STEEL, ALLOY, ax1 - 6.0, lz + 16.0, r=3.4, h=0.92, sides=12, tol=1.2
        )
        roof_drum_cluster(
            m, g, COPPER, STEEL, ALLOY, ax1 - 6.0, hz - 16.0, r=3.4, h=0.92, sides=12, tol=1.2
        )
        optic_pod(m, g, ax0 + 6.5, lz + 15.0, scale=1.6, facing=-1, h=0.96, tol=1.2)
        roof_box(
            m,
            g,
            DISPLAY,
            ax0 + 4.0,
            ax0 + 9.5,
            hz - 19.0,
            hz - 11.0,
            h=0.72,
            bevel=0.06,
            tol=1.2,
            label="console",
        )
        # Apron front -X dock bumpers
        for bz0, bz1 in ((lz + 6.0, lz + 24.0), (zc - 10.0, zc + 10.0), (hz - 24.0, hz - 6.0)):
            wall_box(
                m,
                g,
                0,
                -1,
                3.0,
                max(7.0, y_apron - 5.0),
                bz0,
                bz1,
                RUBBER,
                depth=0.78,
                bevel=0.07,
                tol=1.2,
                label="dock_bumper",
            )


def _build_greben_moving_segment(m, g):
    # Sparse moving segment (e.g. 32x36x44, ~3330 occupied cells): scan actual solid patches
    lx, ly, lz = g.lo
    hx, hy, hz = g.hi
    sx, sy, sz = hx - lx, hy - ly, hz - lz
    if sx < 3 or sy < 3 or sz < 3:
        return

    placed = 0
    # 1. Top (+Y) solid patches
    pw = max(3.0, min(6.0, sx * 0.25))
    pd = max(3.0, min(6.0, sz * 0.25))
    top_hits = []
    x = lx + 1.0
    while x + pw <= hx - 0.5:
        z = lz + 1.0
        while z + pd <= hz - 0.5:
            tp = top_patch(g, x, x + pw, z, z + pd, nx=3, nz=3, tol=1.0, min_cov=0.95)
            if tp is not None:
                top_hits.append((tp[1], x, x + pw, z, z + pd))
                z += pd + 1.5
            else:
                z += 2.0
        x += pw + 1.5
    top_hits.sort(reverse=True)
    for idx, (_, x0, x1, z0, z1) in enumerate(top_hits[:6]):
        mat = PLATE if idx % 2 == 0 else ALLOY
        res = roof_chamfer(
            m, g, mat, x0, x1, z0, z1, h=0.60, ch=0.55, bevel=0.08, tol=1.0, label="seg_cap"
        )
        if res is not None:
            placed += 1
            lo_y, _, y_hi = res
            accent = ENERGY if idx == 0 else (ORANGE if idx < 3 else COPPER)
            sbox(
                m,
                accent,
                x0 + 0.7,
                y_hi - 0.10,
                z0 + 0.7,
                x1 - 0.7,
                min(y_hi + 0.22, lo_y + 1.04),
                z1 - 0.7,
                bevel=0.04,
                label="seg_trim",
            )
            placed += 1

    # 2. Lateral (-Z and +Z) solid patches
    for sign in (-1, 1):
        hits = 0
        x = lx + 1.0
        while x + 4.0 <= hx - 0.5 and hits < 4:
            y = ly + 1.5
            while y + 4.5 <= hy - 1.0 and hits < 4:
                res = wall_box(
                    m,
                    g,
                    2,
                    sign,
                    x,
                    x + 4.0,
                    y,
                    y + 4.5,
                    ALLOY if hits % 2 == 0 else PLATE,
                    depth=0.58,
                    cut=0.55,
                    bevel=0.08,
                    tol=1.0,
                    label="seg_side",
                )
                if res is not None:
                    wall_box(
                        m,
                        g,
                        2,
                        sign,
                        x + 0.8,
                        x + 3.2,
                        y + 1.2,
                        y + 3.3,
                        ORANGE if hits == 0 else STEEL,
                        depth=0.82,
                        bevel=0.05,
                        tol=1.0,
                        label="shoe",
                    )
                    hits += 1
                    placed += 2
                    y += 6.5
                else:
                    y += 2.5
            x += 5.5

    # 3. Fore/Aft (-X and +X) solid patches
    for sign in (-1, 1):
        hits = 0
        z = lz + 1.0
        while z + 4.5 <= hz - 0.5 and hits < 3:
            y = ly + 1.5
            while y + 4.5 <= hy - 1.0 and hits < 3:
                res = wall_box(
                    m,
                    g,
                    0,
                    sign,
                    y,
                    y + 4.5,
                    z,
                    z + 4.5,
                    STEEL if hits % 2 == 0 else PLATE,
                    depth=0.58,
                    cut=0.55,
                    bevel=0.08,
                    tol=1.0,
                    label="seg_end",
                )
                if res is not None:
                    wall_box(
                        m,
                        g,
                        0,
                        sign,
                        y + 1.0,
                        y + 3.5,
                        z + 1.0,
                        z + 3.5,
                        OPTIC if hits == 0 else COPPER,
                        depth=0.82,
                        bevel=0.05,
                        tol=1.0,
                        label="detail",
                    )
                    hits += 1
                    placed += 2
                    y += 6.5
                else:
                    y += 2.5
            z += 6.0


def _build_greben_storage(m, g):
    if g.segment is None:
        _build_greben_hull(m, g)
    else:
        _build_greben_moving_segment(m, g)


# ---------------------------------------------------------------------------
# PowerPlant T1 - T3
# ---------------------------------------------------------------------------


def _build_power_plant_t1(m, g):
    if g.segment is not None:
        return
    lx, _, lz = g.lo
    hx, hy, hz = g.hi
    xc = 0.5 * (lx + hx)
    zc = 0.5 * (lz + hz)
    y_pod = median_top(g, lx + 12, lx + 28, zc - 6, zc + 6) or 25.0

    # 1. Central Arched Dynamo Core (x ≈ 42..120, z ≈ 12..27)
    rib_xs = [46.0, 57.0, 68.0, 80.0, 92.0, 103.0, 114.0]
    for i, rx in enumerate(rib_xs):
        mat = COPPER if i % 2 == 0 else ALLOY
        res = roof_box(
            m,
            g,
            mat,
            rx - 2.2,
            rx + 2.2,
            zc - 5.8,
            zc + 5.8,
            h=0.72,
            cut=0.55,
            bevel=0.09,
            tol=1.8,
            min_cov=0.90,
            label="field_rib",
        )
        if res is not None:
            lo_y, _, y_hi = res
            sbox(
                m,
                PLATE if i % 2 == 0 else IVORY,
                rx - 1.1,
                y_hi - 0.10,
                zc - 3.6,
                rx + 1.1,
                min(y_hi + 0.24, lo_y + 1.08),
                zc + 3.6,
                bevel=0.05,
                label="collar",
            )

    # Crown apex dorsal collector spine & phase-sync optics
    res_apex = roof_chamfer(
        m,
        g,
        PLATE,
        xc - 11.0,
        xc + 14.0,
        zc - 4.4,
        zc + 4.4,
        h=0.68,
        ch=1.2,
        bevel=0.09,
        tol=1.6,
        min_cov=0.90,
        label="collector",
    )
    if res_apex is not None:
        lo_y, _, y_hi = res_apex
        sbox(
            m,
            ENERGY,
            xc - 8.5,
            y_hi - 0.12,
            zc - 1.4,
            xc + 11.5,
            min(y_hi + 0.28, lo_y + 1.08),
            zc + 1.4,
            bevel=0.05,
            label="plasma_arc",
        )
    optic_pod(m, g, xc - 13.5, zc, scale=0.95, facing=-1, h=0.90, tol=1.8)
    optic_pod(m, g, xc + 16.5, zc, scale=0.95, facing=1, h=0.90, tol=1.8)

    # Tall central dynamo flanks (-Z and +Z walls above shoulder height)
    for sign in (-1, 1):
        for bx0, bx1 in ((52.0, 74.0), (86.0, 108.0)):
            wall_louver_vent(
                m,
                g,
                2,
                sign,
                bx0,
                bx1,
                y_pod + 6.0,
                hy - 18.0,
                GRAPHITE,
                STEEL,
                slats=4,
                depth=0.68,
                tol=1.2,
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx0 + 2.0,
                bx1 - 2.0,
                y_pod + 14.0,
                y_pod + 19.0,
                ENERGY,
                depth=0.92,
                bevel=0.05,
                tol=1.2,
                label="core_slot",
            )
        wall_box(
            m,
            g,
            2,
            sign,
            75.5,
            84.5,
            y_pod + 4.0,
            hy - 10.0,
            PLATE,
            depth=0.76,
            cut=1.0,
            bevel=0.09,
            tol=1.2,
            label="cheek",
        )
        wall_box(
            m,
            g,
            2,
            sign,
            77.6,
            82.4,
            y_pod + 10.0,
            hy - 16.0,
            COPPER,
            depth=0.96,
            bevel=0.06,
            tol=1.2,
            label="coil_bar",
        )

    # 2. Lateral Shoulder Buttresses (x ≈ 62..97, z ≈ 8..12 & 27..31)
    for sz0, sz1 in ((lz + 6.2, lz + 9.8), (hz - 9.8, hz - 6.2)):
        for bx0, bx1 in ((63.0, 77.5), (82.5, 96.5)):
            roof_chamfer(
                m,
                g,
                ALLOY,
                bx0,
                bx1,
                sz0,
                sz1,
                h=0.62,
                ch=0.6,
                bevel=0.08,
                tol=1.4,
                min_cov=0.90,
                label="shoulder",
            )
            roof_box(
                m,
                g,
                ORANGE,
                bx0 + 2.2,
                bx1 - 2.2,
                sz0 + 0.9,
                sz1 - 0.9,
                h=0.86,
                bevel=0.05,
                tol=1.4,
                min_cov=0.90,
                label="hv_trim",
            )
            roof_box(
                m,
                g,
                COPPER,
                0.5 * (bx0 + bx1) - 1.8,
                0.5 * (bx0 + bx1) + 1.8,
                sz0 + 0.4,
                sz1 - 0.4,
                h=0.96,
                bevel=0.06,
                tol=1.4,
                min_cov=0.90,
                label="coupling",
            )

    # 3. Symmetrical Fore & Aft Wing Capacitor Pods
    pod_specs = [(lx + 9.0, lx + 32.0, -1), (hx - 32.0, hx - 9.0, 1)]
    for px0, px1, end_sign in pod_specs:
        pxm = 0.5 * (px0 + px1)
        # Beveled transformer skirt on pod top
        roof_chamfer(
            m,
            g,
            PLATE,
            px0 + 1.0,
            px1 - 1.0,
            zc - 6.5,
            zc + 6.5,
            h=0.52,
            ch=1.2,
            bevel=0.09,
            tol=1.2,
            label="pod_deck",
        )
        # Twin vertical capacitor drums
        roof_drum_cluster(
            m, g, COPPER, IVORY, STEEL, pxm - 5.2, zc, r=3.1, h=0.94, sides=12, tol=1.2
        )
        roof_drum_cluster(
            m, g, COPPER, IVORY, STEEL, pxm + 5.2, zc, r=3.1, h=0.94, sides=12, tol=1.2
        )
        # Side louvers & armor on pod flanks
        for sign in (-1, 1):
            wall_louver_vent(
                m,
                g,
                2,
                sign,
                px0 + 3.0,
                px1 - 3.0,
                9.0,
                y_pod - 3.5,
                GRAPHITE,
                STEEL,
                slats=3,
                depth=0.64,
                tol=1.2,
            )
            wall_box(
                m,
                g,
                2,
                sign,
                px0 + 1.0,
                px0 + 3.2,
                8.0,
                y_pod - 2.5,
                ALLOY,
                depth=0.76,
                bevel=0.07,
                tol=1.2,
                label="rib",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                px1 - 3.2,
                px1 - 1.0,
                8.0,
                y_pod - 2.5,
                ALLOY,
                depth=0.76,
                bevel=0.07,
                tol=1.2,
                label="rib",
            )
        # Outer -X / +X end cap bulkheads
        wall_box(
            m,
            g,
            0,
            end_sign,
            8.0,
            y_pod - 2.5,
            zc - 6.2,
            zc + 6.2,
            PLATE,
            depth=0.68,
            cut=1.0,
            bevel=0.09,
            tol=1.2,
            label="end_shield",
        )
        wall_box(
            m,
            g,
            0,
            end_sign,
            11.5,
            16.0,
            zc - 4.0,
            zc + 4.0,
            DISPLAY,
            depth=0.88,
            bevel=0.05,
            tol=1.2,
            label="meter",
        )
        wall_box(
            m,
            g,
            0,
            end_sign,
            17.5,
            20.5,
            zc - 4.4,
            zc + 4.4,
            ORANGE,
            depth=0.90,
            bevel=0.05,
            tol=1.2,
            label="hazard",
        )
        wall_box(
            m,
            g,
            0,
            end_sign,
            9.0,
            10.6,
            zc - 2.4,
            zc + 2.4,
            OPTIC,
            depth=0.94,
            bevel=0.04,
            tol=1.2,
            label="status",
        )

    # 4. Low Stepped Perimeter Plinth: longitudinal power-bus rails & base isolation pads
    for sz0, sz1 in ((lz + 2.4, lz + 5.4), (hz - 5.4, hz - 2.4)):
        for bx0, bx1 in (
            (lx + 10.0, lx + 42.0),
            (lx + 46.0, lx + 78.0),
            (lx + 82.0, lx + 114.0),
            (lx + 118.0, hx - 10.0),
        ):
            roof_box(
                m,
                g,
                COPPER,
                bx0,
                bx1,
                sz0 + 0.6,
                sz1 - 0.6,
                h=0.58,
                bevel=0.07,
                tol=1.2,
                min_cov=0.90,
                label="busbar",
            )
    for sign in (-1, 1):
        for bx in range(int(lx + 10), int(hx - 14), 22):
            wall_box(
                m,
                g,
                2,
                sign,
                bx,
                bx + 11.0,
                1.2,
                5.2,
                SLATE,
                depth=0.66,
                bevel=0.06,
                tol=1.2,
                label="plinth_pad",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                bx + 2.5,
                bx + 8.5,
                1.8,
                4.4,
                RUBBER,
                depth=0.86,
                bevel=0.05,
                tol=1.2,
                label="isolator",
            )


def _build_power_plant_t2(m, g):
    if g.segment is not None:
        return
    lx, _, lz = g.lo
    hx, hy, hz = g.hi
    xc = 0.5 * (lx + hx)
    zc = 0.5 * (lz + hz)
    y_deck = median_top(g, xc - 34, xc - 18, zc - 10, zc + 10) or 116.0
    y_cond = median_top(g, lx + 18, lx + 42, zc - 14, zc + 14) or 26.0

    # 1. Central Soaring Tokamak Core Spire (x ≈ 107..133, z ≈ 48..72, up to hy)
    res_sp = roof_chamfer(
        m,
        g,
        IVORY,
        xc - 11.0,
        xc + 11.0,
        zc - 10.0,
        zc + 10.0,
        h=0.68,
        ch=3.2,
        bevel=0.10,
        tol=1.8,
        min_cov=0.90,
        label="spire_cap",
    )
    if res_sp is not None:
        lo_y, _, y_hi = res_sp
        cyl_y(
            m,
            COPPER,
            lo_y - 0.45,
            min(y_hi + 0.24, lo_y + 1.06),
            xc,
            zc,
            7.6,
            sides=16,
            bevel=0.08,
            label="coil_ring",
        )
        cyl_y(
            m,
            ENERGY,
            y_hi - 0.10,
            min(y_hi + 0.34, lo_y + 1.12),
            xc,
            zc,
            4.8,
            sides=16,
            bevel=0.06,
            label="core_lens",
        )
    for ox, oz, fac in (
        (xc - 8.5, zc, -1),
        (xc + 8.5, zc, 1),
        (xc, zc - 7.8, 1),
        (xc, zc + 7.8, -1),
    ):
        optic_pod(m, g, ox, oz, scale=1.0, facing=fac, h=0.94, tol=1.8)

    # Vertical spire faces (between y_deck + 6 and hy - 6)
    sy0, sy1 = y_deck + 7.0, hy - 7.0
    if sy1 - sy0 > 14.0:
        ym1 = sy0 + 0.33 * (sy1 - sy0)
        ym2 = sy0 + 0.67 * (sy1 - sy0)
        for sign in (-1, 1):
            # X faces of spire
            wall_box(
                m,
                g,
                0,
                sign,
                sy0,
                sy1,
                zc - 8.5,
                zc + 8.5,
                CORE,
                depth=0.58,
                cut=1.2,
                bevel=0.08,
                tol=1.5,
                label="spire_wall",
            )
            for ry in (ym1, ym2):
                wall_box(
                    m,
                    g,
                    0,
                    sign,
                    ry - 2.0,
                    ry + 2.0,
                    zc - 9.2,
                    zc + 9.2,
                    COPPER,
                    depth=0.92,
                    bevel=0.07,
                    tol=1.5,
                    label="coil_band",
                )
            wall_box(
                m,
                g,
                0,
                sign,
                sy0 + 3.0,
                sy1 - 3.0,
                zc - 2.0,
                zc + 2.0,
                ENERGY,
                depth=1.04,
                bevel=0.05,
                tol=1.5,
                label="plasma_flute",
            )
            # Z faces of spire
            wall_box(
                m,
                g,
                2,
                sign,
                xc - 9.5,
                xc + 9.5,
                sy0,
                sy1,
                CORE,
                depth=0.58,
                cut=1.2,
                bevel=0.08,
                tol=1.5,
                label="spire_wall",
            )
            for ry in (ym1, ym2):
                wall_box(
                    m,
                    g,
                    2,
                    sign,
                    xc - 10.2,
                    xc + 10.2,
                    ry - 2.0,
                    ry + 2.0,
                    COPPER,
                    depth=0.92,
                    bevel=0.07,
                    tol=1.5,
                    label="coil_band",
                )
            wall_box(
                m,
                g,
                2,
                sign,
                xc - 2.0,
                xc + 2.0,
                sy0 + 3.0,
                sy1 - 3.0,
                ENERGY,
                depth=1.04,
                bevel=0.05,
                tol=1.5,
                label="plasma_flute",
            )

    # 2. Broad Main Reactor Deck (x ≈ 68..172, z ≈ 16..104)
    # 4 Quadrant chamfered armor petals surrounding spire
    quads = [
        (xc - 46.0, xc - 18.0, zc - 38.0, zc - 14.0),
        (xc + 18.0, xc + 46.0, zc - 38.0, zc - 14.0),
        (xc - 46.0, xc - 18.0, zc + 14.0, zc + 38.0),
        (xc + 18.0, xc + 46.0, zc + 14.0, zc + 38.0),
    ]
    for qx0, qx1, qz0, qz1 in quads:
        res = roof_chamfer(
            m, g, PLATE, qx0, qx1, qz0, qz1, h=0.68, ch=2.6, bevel=0.10, tol=1.4, label="deck_petal"
        )
        if res is not None:
            lo_y, _, y_hi = res
            sbox(
                m,
                ALLOY,
                qx0 + 4.0,
                y_hi - 0.12,
                qz0 + 4.0,
                qx1 - 4.0,
                min(y_hi + 0.24, lo_y + 1.06),
                qz1 - 4.0,
                bevel=0.07,
                cut=1.4,
                axis=1,
                label="deck_inlay",
            )
        # Corner telemetry pod on outer corner of each quadrant
        cx_c = qx0 + 5.5 if qx0 < xc else qx1 - 5.5
        cz_c = qz0 + 5.5 if qz0 < zc else qz1 - 5.5
        roof_box(
            m,
            g,
            DISPLAY,
            cx_c - 3.0,
            cx_c + 3.0,
            cz_c - 2.5,
            cz_c + 2.5,
            h=0.92,
            bevel=0.06,
            tol=1.4,
            label="telemetry",
        )

    # 4 Cardinal deck heat-exchanger louvers & superconducting radial busbars
    for lx0, lx1 in ((xc - 46.0, xc - 20.0), (xc + 20.0, xc + 46.0)):
        roof_louver_bay(
            m,
            g,
            GRAPHITE,
            STEEL,
            lx0,
            lx1,
            zc - 10.5,
            zc + 10.5,
            slats=4,
            along="x",
            h=0.66,
            tol=1.4,
        )
        roof_box(
            m,
            g,
            COPPER,
            lx0 + 2.0,
            lx1 - 2.0,
            zc - 2.4,
            zc + 2.4,
            h=0.92,
            bevel=0.07,
            tol=1.4,
            label="busbar",
        )
    for lz0, lz1 in ((zc - 40.0, zc - 17.0), (zc + 17.0, zc + 40.0)):
        roof_louver_bay(
            m,
            g,
            GRAPHITE,
            STEEL,
            xc - 11.0,
            xc + 11.0,
            lz0,
            lz1,
            slats=4,
            along="z",
            h=0.66,
            tol=1.4,
        )
        roof_box(
            m,
            g,
            ENERGY,
            xc - 2.2,
            xc + 2.2,
            lz0 + 2.0,
            lz1 - 2.0,
            h=0.92,
            bevel=0.06,
            tol=1.4,
            label="conduit",
        )

    # 3. Four Sloped Flying Buttress Ramps (r2: z=24..36, r7: z=84..96)
    for rz0, rz1 in ((lz + 19.5, lz + 29.5), (hz - 29.5, hz - 19.5)):
        sloped_rib_strip(
            m,
            g,
            PLATE,
            lx + 26.0,
            lx + 65.0,
            rz0 + 1.2,
            rz1 - 1.2,
            steps=6,
            along="x",
            h=0.68,
            tol=2.2,
            label="ramp_rib",
        )
        sloped_rib_strip(
            m,
            g,
            PLATE,
            hx - 65.0,
            hx - 26.0,
            rz0 + 1.2,
            rz1 - 1.2,
            steps=6,
            along="x",
            h=0.68,
            tol=2.2,
            label="ramp_rib",
        )
        # Copper coolant spine along outer ramp edge
        roof_box(
            m,
            g,
            ORANGE,
            lx + 27.0,
            lx + 35.0,
            rz0 + 2.0,
            rz1 - 2.0,
            h=0.88,
            bevel=0.06,
            tol=2.0,
            min_cov=0.88,
            label="ramp_foot",
        )
        roof_box(
            m,
            g,
            ORANGE,
            hx - 35.0,
            hx - 27.0,
            rz0 + 2.0,
            rz1 - 2.0,
            h=0.88,
            bevel=0.06,
            tol=2.0,
            min_cov=0.88,
            label="ramp_foot",
        )

    # 4. Fore & Aft Low Condenser Decks (x ≈ 16..51 & 189..224, z ≈ 38..82)
    # Open trenches at x ≈ 53..66 & 174..186 are left completely clear!
    for cx0, cx1, esign in ((lx + 14.0, lx + 48.0, -1), (hx - 48.0, hx - 14.0, 1)):
        cxm = 0.5 * (cx0 + cx1)
        roof_chamfer(
            m,
            g,
            ALLOY,
            cx0 + 1.5,
            cx1 - 1.5,
            zc - 20.0,
            zc + 20.0,
            h=0.52,
            ch=2.0,
            bevel=0.09,
            tol=1.2,
            label="cond_deck",
        )
        roof_drum_cluster(
            m, g, STEEL, COPPER, IVORY, cxm, zc - 11.5, r=5.6, h=0.96, sides=14, tol=1.2
        )
        roof_drum_cluster(
            m, g, STEEL, COPPER, IVORY, cxm, zc + 11.5, r=5.6, h=0.96, sides=14, tol=1.2
        )
        roof_louver_bay(
            m,
            g,
            GRAPHITE,
            STEEL,
            cx0 + 5.0,
            cx1 - 5.0,
            zc - 4.2,
            zc + 4.2,
            slats=4,
            along="x",
            h=0.64,
            tol=1.2,
        )
        edge_x0 = cx0 + 1.5 if esign < 0 else cx1 - 4.5
        edge_x1 = cx0 + 4.5 if esign < 0 else cx1 - 1.5
        roof_box(
            m,
            g,
            ORANGE,
            edge_x0,
            edge_x1,
            zc - 17.0,
            zc + 17.0,
            h=0.84,
            bevel=0.06,
            tol=1.2,
            label="hv_strip",
        )
        wall_box(
            m,
            g,
            0,
            esign,
            5.0,
            max(12.0, y_cond - 4.0),
            zc - 18.0,
            zc + 18.0,
            PLATE,
            depth=0.68,
            cut=1.4,
            bevel=0.09,
            tol=1.4,
            label="end_skirt",
        )

    # 5. Tall Central Reactor Flanks (-Z and +Z walls at x ≈ 74..166)
    fy0 = max(24.0, y_cond + 6.0)
    fy1 = y_deck - 8.0
    if fy1 - fy0 > 24.0:
        pil_xs = [xc - 42.0, xc - 14.0, xc + 14.0, xc + 42.0]
        for sign in (-1, 1):
            for px in pil_xs:
                wall_pilaster(
                    m, g, 2, sign, px - 3.2, px + 3.2, fy0, fy1, PLATE, ALLOY, depth=0.82, tol=1.4
                )
            for i in range(len(pil_xs) - 1):
                bx0, bx1 = pil_xs[i] + 5.0, pil_xs[i + 1] - 5.0
                wall_louver_vent(
                    m,
                    g,
                    2,
                    sign,
                    bx0,
                    bx1,
                    fy0 + 8.0,
                    fy1 - 12.0,
                    GRAPHITE,
                    COPPER,
                    slats=5,
                    depth=0.70,
                    tol=1.4,
                )
                wall_box(
                    m,
                    g,
                    2,
                    sign,
                    bx0 + 3.0,
                    bx1 - 3.0,
                    fy1 - 9.0,
                    fy1 - 5.0,
                    ENERGY,
                    depth=0.90,
                    bevel=0.05,
                    tol=1.4,
                    label="coolant_sight",
                )
            # Base isolation bumpers
            for bx in (xc - 36.0, xc, xc + 36.0):
                wall_box(
                    m,
                    g,
                    2,
                    sign,
                    bx - 10.0,
                    bx + 10.0,
                    2.5,
                    8.5,
                    RUBBER,
                    depth=0.76,
                    bevel=0.07,
                    tol=1.4,
                    label="isolator",
                )


def _build_power_plant_t3(m, g):
    if g.segment is not None:
        return
    lx, _, lz = g.lo
    hx, hy, hz = g.hi
    xc = 0.5 * (lx + hx)
    zc = 0.5 * (lz + hz)
    y_ring = median_top(g, xc - 42, xc - 28, zc - 12, zc + 12) or 142.0

    # 1. Central Apex Singularity/Fusion Crown (r <= 18 around xc, zc, up to hy)
    tp_apex = top_patch(
        g, xc - 11.0, xc + 11.0, zc - 11.0, zc + 11.0, nx=4, nz=4, tol=2.0, min_cov=0.90
    )
    if tp_apex is not None:
        lo_y, hi_y, _ = tp_apex
        y_oct = min(hi_y + 0.66, lo_y + 1.02)
        ext_y(
            m,
            IVORY,
            lo_y - 0.50,
            y_oct,
            regular_poly_pts(xc, zc, 12.0, sides=8, phase=math.pi / 8.0),
            bevel=0.10,
            label="apex_bezel",
        )
        cyl_y(
            m,
            COPPER,
            lo_y - 0.45,
            min(y_oct + 0.18, lo_y + 1.08),
            xc,
            zc,
            8.8,
            sides=16,
            bevel=0.08,
            label="halo_coil",
        )
        cyl_y(
            m,
            CORE,
            y_oct - 0.10,
            min(y_oct + 0.22, lo_y + 1.10),
            xc,
            zc,
            6.2,
            sides=16,
            bevel=0.06,
            label="core_ring",
        )
        cyl_y(
            m,
            ENERGY,
            y_oct - 0.06,
            min(y_oct + 0.30, lo_y + 1.14),
            xc,
            zc,
            3.8,
            sides=16,
            bevel=0.05,
            label="singularity_lens",
        )
    for ox, oz, fac in (
        (xc - 10.0, zc, -1),
        (xc + 10.0, zc, 1),
        (xc, zc - 10.0, 1),
        (xc, zc + 10.0, -1),
    ):
        optic_pod(m, g, ox, oz, scale=0.95, facing=fac, h=0.92, tol=2.0)

    # Vertical upper core column faces (between y_ring + 6 and hy - 6)
    cy0, cy1 = y_ring + 6.0, hy - 6.0
    if cy1 - cy0 > 12.0:
        ym = 0.5 * (cy0 + cy1)
        for sign in (-1, 1):
            wall_box(
                m,
                g,
                0,
                sign,
                cy0,
                cy1,
                zc - 9.0,
                zc + 9.0,
                IVORY,
                depth=0.60,
                cut=1.2,
                bevel=0.08,
                tol=1.6,
                label="core_clad",
            )
            wall_box(
                m,
                g,
                0,
                sign,
                ym - 2.4,
                ym + 2.4,
                zc - 9.8,
                zc + 9.8,
                COPPER,
                depth=0.90,
                bevel=0.07,
                tol=1.6,
                label="pinch_coil",
            )
            wall_box(
                m,
                g,
                0,
                sign,
                cy0 + 2.5,
                cy1 - 2.5,
                zc - 2.2,
                zc + 2.2,
                ENERGY,
                depth=1.04,
                bevel=0.05,
                tol=1.6,
                label="flux_flute",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                xc - 9.0,
                xc + 9.0,
                cy0,
                cy1,
                IVORY,
                depth=0.60,
                cut=1.2,
                bevel=0.08,
                tol=1.6,
                label="core_clad",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                xc - 9.8,
                xc + 9.8,
                ym - 2.4,
                ym + 2.4,
                COPPER,
                depth=0.90,
                bevel=0.07,
                tol=1.6,
                label="pinch_coil",
            )
            wall_box(
                m,
                g,
                2,
                sign,
                xc - 2.2,
                xc + 2.2,
                cy0 + 2.5,
                cy1 - 2.5,
                ENERGY,
                depth=1.04,
                bevel=0.05,
                tol=1.6,
                label="flux_flute",
            )

    # 2. Main Elevated Octagonal/Circular Ring Deck (r ≈ 22..64 around xc, zc)
    step_ang = 2.0 * math.pi / 8.0
    # Inner superconducting coil ring (8 segments)
    for i in range(8):
        a0 = i * step_ang + 0.08
        a1 = (i + 1) * step_ang - 0.08
        ring_petal_on_top(
            m,
            g,
            COPPER if i % 2 == 0 else ENERGY,
            xc,
            zc,
            23.0,
            31.5,
            a0,
            a1,
            h=0.72,
            tol=1.6,
            label="inner_ring",
        )

    # Mid ring: 4 diagonal monumental IVORY+PLATE armor petals & GLASS blisters
    for i in (0, 2, 4, 6):
        ang_c = (i + 0.5) * step_ang  # 45, 135, 225, 315 deg
        a0 = ang_c - 0.30
        a1 = ang_c + 0.30
        res = ring_petal_on_top(
            m, g, PLATE, xc, zc, 34.0, 51.5, a0, a1, h=0.64, tol=1.6, label="diag_petal"
        )
        if res is not None:
            ring_petal_on_top(
                m,
                g,
                IVORY,
                xc,
                zc,
                37.5,
                48.0,
                a0 + 0.07,
                a1 - 0.07,
                h=0.92,
                tol=1.6,
                label="diag_ceramic",
            )
        bx = xc + 42.5 * math.cos(ang_c)
        bz = zc + 42.5 * math.sin(ang_c)
        roof_box(
            m,
            g,
            GLASS,
            bx - 3.2,
            bx + 3.2,
            bz - 3.2,
            bz + 3.2,
            h=1.02,
            cut=0.7,
            bevel=0.06,
            tol=1.6,
            label="sensor_blister",
        )

    # Mid ring: 4 cardinal cryogenic louver arrays + copper plasma-injector feeders
    for sx in (-1, 1):
        lx0 = xc + (34.0 if sx > 0 else -52.0)
        lx1 = xc + (52.0 if sx > 0 else -34.0)
        roof_louver_bay(
            m,
            g,
            GRAPHITE,
            STEEL,
            lx0,
            lx1,
            zc - 10.5,
            zc + 10.5,
            slats=4,
            along="x",
            h=0.66,
            tol=1.6,
        )
        roof_box(
            m,
            g,
            ENERGY,
            lx0 + 1.5,
            lx1 - 1.5,
            zc - 2.2,
            zc + 2.2,
            h=0.94,
            bevel=0.06,
            tol=1.6,
            label="injector_rail",
        )
    for sz in (-1, 1):
        lz0 = zc + (34.0 if sz > 0 else -52.0)
        lz1 = zc + (52.0 if sz > 0 else -34.0)
        roof_louver_bay(
            m,
            g,
            GRAPHITE,
            STEEL,
            xc - 10.5,
            xc + 10.5,
            lz0,
            lz1,
            slats=4,
            along="z",
            h=0.66,
            tol=1.6,
        )
        roof_box(
            m,
            g,
            ENERGY,
            xc - 2.2,
            xc + 2.2,
            lz0 + 1.5,
            lz1 - 1.5,
            h=0.94,
            bevel=0.06,
            tol=1.6,
            label="injector_rail",
        )

    # Outer parapet shield ring (8 segments, r=53.5..62.5)
    for i in range(8):
        a0 = i * step_ang + 0.09
        a1 = (i + 1) * step_ang - 0.09
        ring_petal_on_top(
            m,
            g,
            ALLOY if i % 2 == 0 else PLATE,
            xc,
            zc,
            53.5,
            62.5,
            a0,
            a1,
            h=0.66,
            tol=1.8,
            label="parapet",
        )

    # 3. Four Cardinal Buttress Pylons / Ramps (+X, -X, +Z, -Z)
    # -X and +X sloped ramps (47a / 74)
    sloped_rib_strip(
        m,
        g,
        IVORY,
        lx + 12.0,
        xc - 50.0,
        zc - 9.0,
        zc + 9.0,
        steps=5,
        along="x",
        h=0.70,
        tol=2.4,
        label="card_ramp",
    )
    sloped_rib_strip(
        m,
        g,
        IVORY,
        xc + 50.0,
        hx - 12.0,
        zc - 9.0,
        zc + 9.0,
        steps=5,
        along="x",
        h=0.70,
        tol=2.4,
        label="card_ramp",
    )
    for sx in (-1, 1):
        rx0 = lx + 12.0 if sx < 0 else hx - 22.0
        rx1 = lx + 22.0 if sx < 0 else hx - 12.0
        roof_box(
            m,
            g,
            ORANGE,
            rx0,
            rx1,
            zc - 7.5,
            zc + 7.5,
            h=0.90,
            bevel=0.06,
            tol=2.2,
            min_cov=0.88,
            label="ramp_marker",
        )
        wall_box(
            m,
            g,
            0,
            sx,
            8.0,
            32.0,
            zc - 9.5,
            zc + 9.5,
            PLATE,
            depth=0.72,
            cut=1.2,
            bevel=0.09,
            tol=1.6,
            label="ramp_end",
        )
        wall_box(
            m,
            g,
            0,
            sx,
            14.0,
            24.0,
            zc - 4.5,
            zc + 4.5,
            DISPLAY,
            depth=0.94,
            bevel=0.05,
            tol=1.6,
            label="display",
        )

    # -Z and +Z stepped cardinal piers (22/88 and 33/99)
    for sz in (-1, 1):
        # Outer low step (22 / 33) and inner high step (88 / 99)
        z_lo0 = lz + 4.0 if sz < 0 else hz - 18.0
        z_lo1 = lz + 18.0 if sz < 0 else hz - 4.0
        z_hi0 = lz + 22.0 if sz < 0 else hz - 42.0
        z_hi1 = lz + 42.0 if sz < 0 else hz - 22.0
        roof_chamfer(
            m,
            g,
            PLATE,
            xc - 9.0,
            xc + 9.0,
            z_lo0,
            z_lo1,
            h=0.68,
            ch=1.4,
            bevel=0.09,
            tol=1.8,
            min_cov=0.90,
            label="pier_low",
        )
        roof_box(
            m,
            g,
            ORANGE,
            xc - 6.0,
            xc + 6.0,
            z_lo0 + 3.0,
            z_lo1 - 3.0,
            h=0.92,
            bevel=0.05,
            tol=1.8,
            min_cov=0.90,
            label="pier_trim",
        )
        roof_chamfer(
            m,
            g,
            IVORY,
            xc - 9.5,
            xc + 9.5,
            z_hi0,
            z_hi1,
            h=0.72,
            ch=1.5,
            bevel=0.10,
            tol=1.8,
            min_cov=0.90,
            label="pier_high",
        )
        roof_box(
            m,
            g,
            ENERGY,
            xc - 2.6,
            xc + 2.6,
            z_hi0 + 2.5,
            z_hi1 - 2.5,
            h=0.98,
            bevel=0.05,
            tol=1.8,
            min_cov=0.90,
            label="pier_flux",
        )
        # Outer face of high pier
        wall_box(
            m,
            g,
            2,
            sz,
            xc - 8.5,
            xc + 8.5,
            42.0,
            96.0,
            ALLOY,
            depth=0.72,
            cut=1.2,
            bevel=0.09,
            tol=1.8,
            label="pier_face",
        )
        wall_box(
            m,
            g,
            2,
            sz,
            xc - 2.2,
            xc + 2.2,
            48.0,
            90.0,
            ENERGY,
            depth=0.96,
            bevel=0.05,
            tol=1.8,
            label="pier_conduit",
        )

    # 4. Four Diagonal Lower Condenser Terraces (111 / 222 pads, clear of empty corners & 00 trenches)
    diag_pads = [
        (xc - 50.0, zc - 66.0),
        (xc + 50.0, zc - 66.0),
        (xc - 50.0, zc + 66.0),
        (xc + 50.0, zc + 66.0),
    ]
    for dx, dz in diag_pads:
        roof_chamfer(
            m,
            g,
            ALLOY,
            dx - 12.0,
            dx + 12.0,
            dz - 8.0,
            dz + 8.0,
            h=0.52,
            ch=1.6,
            bevel=0.08,
            tol=1.8,
            min_cov=0.88,
            label="diag_pad",
        )
        roof_drum_cluster(
            m, g, COPPER, STEEL, IVORY, dx - 5.2, dz, r=3.8, h=0.92, sides=12, tol=1.8
        )
        roof_drum_cluster(
            m, g, COPPER, STEEL, IVORY, dx + 5.2, dz, r=3.8, h=0.92, sides=12, tol=1.8
        )

    # 5. Octagonal Outer Core Drum Walls (tall mid-level exterior cooling bays)
    for sign in (-1, 1):
        wall_louver_vent(
            m,
            g,
            0,
            sign,
            66.0,
            y_ring - 18.0,
            zc - 22.0,
            zc + 22.0,
            GRAPHITE,
            COPPER,
            slats=5,
            depth=0.72,
            tol=1.6,
        )
        wall_louver_vent(
            m,
            g,
            2,
            sign,
            xc - 22.0,
            xc + 22.0,
            66.0,
            y_ring - 18.0,
            GRAPHITE,
            COPPER,
            slats=5,
            depth=0.72,
            tol=1.6,
        )
        for off in (-28.0, 28.0):
            wall_pilaster(
                m,
                g,
                0,
                sign,
                zc + off - 3.0,
                zc + off + 3.0,
                58.0,
                y_ring - 12.0,
                PLATE,
                IVORY,
                depth=0.80,
                tol=1.6,
            )
            wall_pilaster(
                m,
                g,
                2,
                sign,
                xc + off - 3.0,
                xc + off + 3.0,
                58.0,
                y_ring - 12.0,
                PLATE,
                IVORY,
                depth=0.80,
                tol=1.6,
            )


# ---------------------------------------------------------------------------
# Entry point
# ---------------------------------------------------------------------------

_BUILDERS = {
    "KilFactoryT1": _build_kil_factory_t1,
    "KilFactoryT2": _build_kil_factory_t2,
    "KilFactoryT3": _build_kil_factory_t3,
    "KilFactoryT4": _build_kil_factory_t4,
    "GrebenStorage": _build_greben_storage,
    "PowerPlantT1": _build_power_plant_t1,
    "PowerPlantT2": _build_power_plant_t2,
    "PowerPlantT3": _build_power_plant_t3,
}


def build(m, kind, g):
    if not g.cells:
        return
    if g.hi[0] <= g.lo[0] or g.hi[1] <= g.lo[1] or g.hi[2] <= g.lo[2]:
        return
    fn = _BUILDERS.get(kind)
    if fn is not None:
        fn(m, g)
    return
