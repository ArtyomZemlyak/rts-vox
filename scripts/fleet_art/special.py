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

_KINDS = ("PryahaT4", "KupelT4", "Crawler", "SkobaDrone")
_MAX_OUT = 1.08


# ---------------------------------------------------------------------------
# Safe convex primitive wrappers
# ---------------------------------------------------------------------------


def _box(m, mat, lo, hi, bevel=0.0, cut=0.0, axis=1, label="panel"):
    x0, y0, z0 = float(lo[0]), float(lo[1]), float(lo[2])
    x1, y1, z1 = float(hi[0]), float(hi[1]), float(hi[2])
    dx, dy, dz = x1 - x0, y1 - y0, z1 - z0
    if dx < 0.06 or dy < 0.06 or dz < 0.06:
        return False
    if axis == 0:
        sw = min(dy, dz)
    elif axis == 1:
        sw = min(dz, dx)
    else:
        sw = min(dx, dy)
    sw_all = min(dx, dy, dz)
    if cut > 0.0:
        cut = min(float(cut), 0.34 * sw)
        if cut < 0.02:
            cut = 0.0
    else:
        cut = 0.0
    if bevel > 0.0:
        bevel = min(float(bevel), 0.26 * sw_all)
        if cut > 0.0:
            bevel = min(bevel, 0.20 * sw)
        if bevel < 0.015:
            bevel = 0.0
    else:
        bevel = 0.0
    m.box(mat, (x0, y0, z0), (x1, y1, z1), bevel=bevel, cut=cut, axis=axis, label=label)
    return True


def _cyl(m, mat, axis, lo, hi, cx, cy, cz, r, sides=12, bevel=0.0, label="rotor"):
    lo, hi, r = float(lo), float(hi), float(r)
    span = hi - lo
    if span < 0.05 or r < 0.04:
        return False
    if axis == 0:
        a, b = float(cy), float(cz)
    elif axis == 1:
        a, b = float(cz), float(cx)
    else:
        a, b = float(cx), float(cy)
    if bevel > 0.0:
        bevel = min(float(bevel), 0.24 * span, 0.24 * r)
        if bevel < 0.015:
            bevel = 0.0
    else:
        bevel = 0.0
    m.cylinder(mat, axis, lo, hi, a, b, r, sides=int(sides), bevel=bevel, label=label)
    return True


def _tube(m, mat, p, q, radius, sides=8):
    px, py, pz = float(p[0]), float(p[1]), float(p[2])
    qx, qy, qz = float(q[0]), float(q[1]), float(q[2])
    r = float(radius)
    if r < 0.035:
        return False
    dist = math.sqrt((qx - px) ** 2 + (qy - py) ** 2 + (qz - pz) ** 2)
    if dist < 0.08:
        return False
    m.tube(mat, (px, py, pz), (qx, qy, qz), r, sides=int(sides))
    return True


def _clean_convex(pts):
    cleaned = []
    for a, b in pts:
        fa, fb = float(a), float(b)
        if cleaned:
            pa, pb = cleaned[-1]
            if (fa - pa) ** 2 + (fb - pb) ** 2 < 1e-6:
                continue
        cleaned.append((fa, fb))
    if (len(cleaned) >= 2) and (
        (cleaned[0][0] - cleaned[-1][0]) ** 2 + (cleaned[0][1] - cleaned[-1][1]) ** 2 < 1e-6
    ):
        cleaned.pop()
    n = len(cleaned)
    if n < 3:
        return None
    area2 = 0.0
    for i in range(n):
        a0, b0 = cleaned[i]
        a1, b1 = cleaned[(i + 1) % n]
        area2 += a0 * b1 - a1 * b0
    if abs(area2) < 1e-4:
        return None
    if area2 < 0.0:
        cleaned.reverse()
    min_edge = 1e9
    for i in range(n):
        p0 = cleaned[i - 1]
        p1 = cleaned[i]
        p2 = cleaned[(i + 1) % n]
        e1a, e1b = p1[0] - p0[0], p1[1] - p0[1]
        e2a, e2b = p2[0] - p1[0], p2[1] - p1[1]
        l1 = math.hypot(e1a, e1b)
        l2 = math.hypot(e2a, e2b)
        if l1 < 1e-3 or l2 < 1e-3:
            return None
        min_edge = min(min_edge, l1)
        cross = e1a * e2b - e1b * e2a
        if cross <= 1e-3 * l1 * l2:
            return None
    return cleaned, min_edge


def _extrude(m, mat, axis, lo, hi, outline, bevel=0.0, label="panel"):
    lo, hi = float(lo), float(hi)
    span = hi - lo
    if span < 0.05:
        return False
    res = _clean_convex(outline)
    if res is None:
        return False
    pts, min_edge = res
    if bevel > 0.0:
        bevel = min(float(bevel), 0.24 * span, 0.22 * min_edge)
        if bevel < 0.015:
            bevel = 0.0
    else:
        bevel = 0.0
    m.extrusion(mat, axis, lo, hi, pts, bevel=bevel, label=label)
    return True


def _reg_poly(ca, cb, ra, rb, sides=8, phase=0.0):
    pts = []
    for i in range(sides):
        ang = phase + (2.0 * math.pi * i) / sides
        pts.append((ca + ra * math.cos(ang), cb + rb * math.sin(ang)))
    return pts


# ---------------------------------------------------------------------------
# Surface query and local cavity scanning helpers
# ---------------------------------------------------------------------------


def _top_patch(g, x0, x1, z0, z1, nx=4, nz=4, min_cov=0.75):
    if x1 <= x0 + 0.05 or z1 <= z0 + 0.05:
        return None
    mx = min(0.18, 0.12 * (x1 - x0))
    mz = min(0.18, 0.12 * (z1 - z0))
    corners = (
        g.top(x0 + mx, z0 + mz),
        g.top(x1 - mx, z0 + mz),
        g.top(x0 + mx, z1 - mz),
        g.top(x1 - mx, z1 - mz),
    )
    if any(c is None for c in corners):
        return None
    vals = []
    total = nx * nz
    for ix in range(nx):
        tx = (ix + 0.5) / nx
        x = x0 + mx + tx * max(0.01, (x1 - x0) - 2.0 * mx)
        for iz in range(nz):
            tz = (iz + 0.5) / nz
            z = z0 + mz + tz * max(0.01, (z1 - z0) - 2.0 * mz)
            v = g.top(x, z)
            if v is not None:
                vals.append(float(v))
    if len(vals) < max(1, math.ceil(total * min_cov)):
        return None
    vals.sort()
    return vals[0], vals[len(vals) // 2], vals[-1], len(vals) / float(total)


def _bot_patch(g, x0, x1, z0, z1, nx=4, nz=4, min_cov=0.75):
    if x1 <= x0 + 0.05 or z1 <= z0 + 0.05:
        return None
    mx = min(0.18, 0.12 * (x1 - x0))
    mz = min(0.18, 0.12 * (z1 - z0))
    corners = (
        g.edge(1, -1, z0 + mz, x0 + mx),
        g.edge(1, -1, z0 + mz, x1 - mx),
        g.edge(1, -1, z1 - mz, x0 + mx),
        g.edge(1, -1, z1 - mz, x1 - mx),
    )
    if any(c is None for c in corners):
        return None
    vals = []
    total = nx * nz
    for ix in range(nx):
        tx = (ix + 0.5) / nx
        x = x0 + mx + tx * max(0.01, (x1 - x0) - 2.0 * mx)
        for iz in range(nz):
            tz = (iz + 0.5) / nz
            z = z0 + mz + tz * max(0.01, (z1 - z0) - 2.0 * mz)
            v = g.edge(1, -1, z, x)
            if v is not None:
                vals.append(float(v))
    if len(vals) < max(1, math.ceil(total * min_cov)):
        return None
    vals.sort()
    return vals[0], vals[len(vals) // 2], vals[-1], len(vals) / float(total)


def _face_x(g, sign, y0, y1, z0, z1, ny=4, nz=4, min_cov=0.75):
    if y1 <= y0 + 0.05 or z1 <= z0 + 0.05:
        return None
    my = min(0.18, 0.12 * (y1 - y0))
    mz = min(0.18, 0.12 * (z1 - z0))
    corners = (
        g.edge(0, sign, y0 + my, z0 + mz),
        g.edge(0, sign, y1 - my, z0 + mz),
        g.edge(0, sign, y0 + my, z1 - mz),
        g.edge(0, sign, y1 - my, z1 - mz),
    )
    if any(c is None for c in corners):
        return None
    vals = []
    total = ny * nz
    for iy in range(ny):
        ty = (iy + 0.5) / ny
        y = y0 + my + ty * max(0.01, (y1 - y0) - 2.0 * my)
        for iz in range(nz):
            tz = (iz + 0.5) / nz
            z = z0 + mz + tz * max(0.01, (z1 - z0) - 2.0 * mz)
            v = g.edge(0, sign, y, z)
            if v is not None:
                vals.append(float(v))
    if len(vals) < max(1, math.ceil(total * min_cov)):
        return None
    vals.sort()
    return vals[0], vals[len(vals) // 2], vals[-1], len(vals) / float(total)


def _face_z(g, sign, x0, x1, y0, y1, nx=4, ny=4, min_cov=0.75):
    if x1 <= x0 + 0.05 or y1 <= y0 + 0.05:
        return None
    mx = min(0.18, 0.12 * (x1 - x0))
    my = min(0.18, 0.12 * (y1 - y0))
    corners = (
        g.edge(2, sign, x0 + mx, y0 + my),
        g.edge(2, sign, x1 - mx, y0 + my),
        g.edge(2, sign, x0 + mx, y1 - my),
        g.edge(2, sign, x1 - mx, y1 - my),
    )
    if any(c is None for c in corners):
        return None
    vals = []
    total = nx * ny
    for ix in range(nx):
        tx = (ix + 0.5) / nx
        x = x0 + mx + tx * max(0.01, (x1 - x0) - 2.0 * mx)
        for iy in range(ny):
            ty = (iy + 0.5) / ny
            y = y0 + my + ty * max(0.01, (y1 - y0) - 2.0 * my)
            v = g.edge(2, sign, x, y)
            if v is not None:
                vals.append(float(v))
    if len(vals) < max(1, math.ceil(total * min_cov)):
        return None
    vals.sort()
    return vals[0], vals[len(vals) // 2], vals[-1], len(vals) / float(total)


def _local_edge_z(g, x, y, z_seed, direction, max_step=18, air_clear=2):
    cells = g.cells
    ix = math.floor(x)
    iy = math.floor(y)
    iz = math.floor(z_seed)
    if (ix, iy, iz) not in cells:
        found = False
        for d in range(1, 5):
            if (ix, iy, iz - direction * d) in cells:
                iz -= direction * d
                found = True
                break
            if (ix, iy, iz + direction * d) in cells:
                iz += direction * d
                found = True
                break
        if not found:
            return None
    steps = 0
    while (ix, iy, iz + direction) in cells:
        iz += direction
        steps += 1
        if steps > max_step:
            return None
    for k in range(1, air_clear + 1):
        if (ix, iy, iz + direction * k) in cells:
            return None
    return float(iz + 1 if direction > 0 else iz)


def _local_edge_x(g, x_seed, y, z, direction, max_step=24, air_clear=2):
    cells = g.cells
    ix = math.floor(x_seed)
    iy = math.floor(y)
    iz = math.floor(z)
    if (ix, iy, iz) not in cells:
        found = False
        for d in range(1, 5):
            if (ix - direction * d, iy, iz) in cells:
                ix -= direction * d
                found = True
                break
            if (ix + direction * d, iy, iz) in cells:
                ix += direction * d
                found = True
                break
        if not found:
            return None
    steps = 0
    while (ix + direction, iy, iz) in cells:
        ix += direction
        steps += 1
        if steps > max_step:
            return None
    for k in range(1, air_clear + 1):
        if (ix + direction * k, iy, iz) in cells:
            return None
    return float(ix + 1 if direction > 0 else ix)


def _find_peak_top(g, x0, x1, z0, z1, nx=10, nz=10):
    best_y = -1e9
    pts = []
    for ix in range(nx):
        x = x0 + (ix + 0.5) * (x1 - x0) / nx
        for iz in range(nz):
            z = z0 + (iz + 0.5) * (z1 - z0) / nz
            v = g.top(x, z)
            if v is not None:
                fv = float(v)
                best_y = max(best_y, fv)
                pts.append((x, z, fv))
    if not pts:
        return None
    near = [(x, z, y) for (x, z, y) in pts if y >= best_y - 1.5]
    cx = sum(p[0] for p in near) / len(near)
    cz = sum(p[1] for p in near) / len(near)
    cy = g.top(cx, cz)
    if cy is None:
        near.sort(key=lambda p: (p[0] - cx) ** 2 + (p[1] - cz) ** 2)
        cx, cz, cy = near[0]
    return cx, cz, float(cy), best_y


def _find_band_y_z(g, sign, x0, x1, y_lo, y_hi, max_var=1.3):
    xs = [x0 + (i + 0.5) * (x1 - x0) / 5.0 for i in range(5)]
    ya = math.floor(y_lo)
    yb = math.ceil(y_hi)
    best = None
    cur_start = None
    cur_vals = []
    for iy in range(ya, yb):
        ym = iy + 0.5
        row = []
        ok = True
        for x in xs:
            e = g.edge(2, sign, x, ym)
            if e is None:
                ok = False
                break
            row.append(float(e))
        if ok and (max(row) - min(row)) <= max_var:
            if cur_start is None:
                cur_start = iy
                cur_vals = list(row)
            else:
                cand = cur_vals + row
                if max(cand) - min(cand) <= max_var + 0.4:
                    cur_vals = cand
                else:
                    if best is None or (iy - cur_start) > (best[1] - best[0]):
                        best = (cur_start, iy)
                    cur_start = iy
                    cur_vals = list(row)
        else:
            if cur_start is not None:
                if best is None or (iy - cur_start) > (best[1] - best[0]):
                    best = (cur_start, iy)
                cur_start = None
                cur_vals = []
    if (cur_start is not None) and (best is None or (yb - cur_start) > (best[1] - best[0])):
        best = (cur_start, yb)
    if best is None or (best[1] - best[0]) < 1.5:
        return None
    return float(best[0]) + 0.15, float(best[1]) - 0.15


def _find_band_y_x(g, sign, y_lo, y_hi, z0, z1, max_var=1.4):
    zs = [z0 + (i + 0.5) * (z1 - z0) / 5.0 for i in range(5)]
    ya = math.floor(y_lo)
    yb = math.ceil(y_hi)
    best = None
    cur_start = None
    cur_vals = []
    for iy in range(ya, yb):
        ym = iy + 0.5
        row = []
        ok = True
        for z in zs:
            e = g.edge(0, sign, ym, z)
            if e is None:
                ok = False
                break
            row.append(float(e))
        if ok and (max(row) - min(row)) <= max_var:
            if cur_start is None:
                cur_start = iy
                cur_vals = list(row)
            else:
                cand = cur_vals + row
                if max(cand) - min(cand) <= max_var + 0.4:
                    cur_vals = cand
                else:
                    if best is None or (iy - cur_start) > (best[1] - best[0]):
                        best = (cur_start, iy)
                    cur_start = iy
                    cur_vals = list(row)
        else:
            if cur_start is not None:
                if best is None or (iy - cur_start) > (best[1] - best[0]):
                    best = (cur_start, iy)
                cur_start = None
                cur_vals = []
    if (cur_start is not None) and (best is None or (yb - cur_start) > (best[1] - best[0])):
        best = (cur_start, yb)
    if best is None or (best[1] - best[0]) < 1.5:
        return None
    return float(best[0]) + 0.15, float(best[1]) - 0.15


# ---------------------------------------------------------------------------
# Hard-surface mechanical & architectural sub-assemblies
# ---------------------------------------------------------------------------


def _armor_panel_top(
    m,
    g,
    x0,
    x1,
    z0,
    z1,
    mat=PLATE,
    out=0.52,
    embed=0.45,
    cut=0.0,
    bevel=0.12,
    max_var=1.2,
    label="panel",
):
    info = _top_patch(g, x0, x1, z0, z1)
    if info is None:
        return None
    y_min, _y_med, y_max, _ = info
    if y_max - y_min > max_var:
        return None
    top_y = min(y_max + out, y_min + _MAX_OUT)
    if top_y <= y_max + 0.08:
        top_y = y_max + min(0.32, out)
    if top_y - y_min > 1.14:
        return None
    bot_y = y_min - embed
    if _box(m, mat, (x0, bot_y, z0), (x1, top_y, z1), bevel=bevel, cut=cut, axis=1, label=label):
        return top_y
    return None


def _sloped_panel_x(
    m,
    g,
    x0,
    x1,
    z0,
    z1,
    mat=PLATE,
    out=0.54,
    embed=0.45,
    taper=0.35,
    bevel=0.10,
    max_z_var=1.3,
    label="panel",
):
    if x1 - x0 < 0.8 or z1 - z0 < 0.6:
        return None
    zs = [z0 + 0.2 * (z1 - z0), 0.5 * (z0 + z1), z1 - 0.2 * (z1 - z0)]
    xs = [
        x0 + 0.08 * (x1 - x0),
        x0 + 0.35 * (x1 - x0),
        x0 + 0.65 * (x1 - x0),
        x1 - 0.08 * (x1 - x0),
    ]
    y_lo_list = []
    y_hi_list = []
    for x in xs:
        col = []
        for z in zs:
            v = g.top(x, z)
            if v is None:
                return None
            col.append(float(v))
        if max(col) - min(col) > max_z_var:
            return None
        y_lo_list.append(min(col))
        y_hi_list.append(max(col))
    y_r, y_f = y_hi_list[0], y_hi_list[-1]
    y_r_lo, y_f_lo = y_lo_list[0], y_lo_list[-1]
    # Check intermediate samples stay close to linear ramp
    max_above = 0.0
    max_below = 0.0
    for idx, t in enumerate((0.08, 0.35, 0.65, 0.92)):
        yl = y_r + t * (y_f - y_r)
        max_above = max(max_above, y_hi_list[idx] - yl)
        max_below = max(max_below, yl - y_lo_list[idx])
    if max_above + max_below > 1.8:
        return None
    lift = min(_MAX_OUT, max(out, max_above + 0.26))
    if lift + max_below > 1.15:
        lift = max(0.24, 1.12 - max_below)
    if lift <= max_above + 0.05:
        return None
    drop = max(embed, max_below + 0.32)
    L = x1 - x0
    dy = y_f - y_r
    H = lift + drop
    tip = min(taper, 0.24 * L, 0.32 * H * L / (abs(dy) + H + 0.01))
    pts = [
        (x0, y_r_lo - drop),
        (x1, y_f_lo - drop),
        (x1 - tip, y_f + lift),
        (x0 + tip, y_r + lift),
    ]
    if _extrude(m, mat, 2, z0, z1, pts, bevel=bevel, label=label):
        return (y_r + lift, y_f + lift)
    return None


def _armor_panel_z(
    m,
    g,
    sign,
    x0,
    x1,
    y0,
    y1,
    mat=PLATE,
    out=0.52,
    embed=0.45,
    cut=0.0,
    bevel=0.10,
    max_var=1.2,
    label="panel",
):
    info = _face_z(g, sign, x0, x1, y0, y1)
    if info is None:
        return None
    e_min, _, e_max, _ = info
    if e_max - e_min > max_var:
        return None
    if sign > 0:
        z_out = min(e_max + out, e_min + _MAX_OUT)
        if z_out <= e_max + 0.06:
            z_out = e_max + min(0.30, out)
        if z_out - e_min > 1.14:
            return None
        z_lo, z_hi = e_min - embed, z_out
    else:
        z_out = max(e_min - out, e_max - _MAX_OUT)
        if z_out >= e_min - 0.06:
            z_out = e_min - min(0.30, out)
        if e_max - z_out > 1.14:
            return None
        z_lo, z_hi = z_out, e_max + embed
    if _box(m, mat, (x0, y0, z_lo), (x1, y1, z_hi), bevel=bevel, cut=cut, axis=2, label=label):
        return z_out
    return None


def _armor_panel_x(
    m,
    g,
    sign,
    y0,
    y1,
    z0,
    z1,
    mat=PLATE,
    out=0.52,
    embed=0.45,
    cut=0.0,
    bevel=0.10,
    max_var=1.3,
    label="panel",
):
    info = _face_x(g, sign, y0, y1, z0, z1)
    if info is None:
        return None
    e_min, _, e_max, _ = info
    if e_max - e_min > max_var:
        return None
    if sign > 0:
        x_out = min(e_max + out, e_min + _MAX_OUT)
        if x_out <= e_max + 0.06:
            x_out = e_max + min(0.30, out)
        if x_out - e_min > 1.14:
            return None
        x_lo, x_hi = e_min - embed, x_out
    else:
        x_out = max(e_min - out, e_max - _MAX_OUT)
        if x_out >= e_min - 0.06:
            x_out = e_min - min(0.30, out)
        if e_max - x_out > 1.14:
            return None
        x_lo, x_hi = x_out, e_max + embed
    if _box(m, mat, (x_lo, y0, z0), (x_hi, y1, z1), bevel=bevel, cut=cut, axis=0, label=label):
        return x_out
    return None


def _louver_bay_z(
    m,
    g,
    sign,
    x0,
    x1,
    y0,
    y1,
    n_slats=4,
    frame_mat=GRAPHITE,
    slat_mat=STEEL,
    trim_mat=ALLOY,
    out=0.68,
):
    info = _face_z(g, sign, x0, x1, y0, y1)
    if info is None:
        return False
    e_min, _, e_max, _ = info
    if e_max - e_min > 1.2:
        return False
    dx, dy = x1 - x0, y1 - y0
    if dx < 2.0 or dy < 2.0:
        return False
    t = min(0.65, 0.16 * min(dx, dy))
    out = min(out, _MAX_OUT - (e_max - e_min))
    if out < 0.34:
        out = 0.42
    if sign > 0:
        base = e_max
        in_z = e_min - 0.42
        back_z = base + 0.14
        side_z = base + out * 0.84
        tb_z = base + out
        slat_z = base + out * 0.66
        _box(
            m, frame_mat, (x0 + 0.08, y0 + 0.08, in_z), (x1 - 0.08, y1 - 0.08, back_z), label="vent"
        )
        _box(m, trim_mat, (x0, y1 - t, in_z), (x1, y1, tb_z), bevel=0.07, label="vent")
        _box(m, trim_mat, (x0, y0, in_z), (x1, y0 + t, tb_z), bevel=0.07, label="vent")
        _box(m, frame_mat, (x0, y0 + t, in_z), (x0 + t, y1 - t, side_z), bevel=0.05, label="vent")
        _box(m, frame_mat, (x1 - t, y0 + t, in_z), (x1, y1 - t, side_z), bevel=0.05, label="vent")
        iy0, iy1 = y0 + t + 0.10, y1 - t - 0.10
        ix0, ix1 = x0 + t + 0.08, x1 - t - 0.08
        if iy1 > iy0 + 0.4 and ix1 > ix0 + 0.4:
            step = (iy1 - iy0) / (n_slats + 0.4)
            st = min(0.38, 0.44 * step)
            for i in range(n_slats):
                sy = iy0 + (i + 0.5) * ((iy1 - iy0) / n_slats)
                _box(
                    m,
                    slat_mat,
                    (ix0, sy - 0.5 * st, back_z - 0.08),
                    (ix1, sy + 0.5 * st, slat_z),
                    bevel=0.04,
                    label="vent",
                )
    else:
        base = e_min
        in_z = e_max + 0.42
        back_z = base - 0.14
        side_z = base - out * 0.84
        tb_z = base - out
        slat_z = base - out * 0.66
        _box(
            m, frame_mat, (x0 + 0.08, y0 + 0.08, back_z), (x1 - 0.08, y1 - 0.08, in_z), label="vent"
        )
        _box(m, trim_mat, (x0, y1 - t, tb_z), (x1, y1, in_z), bevel=0.07, label="vent")
        _box(m, trim_mat, (x0, y0, tb_z), (x1, y0 + t, in_z), bevel=0.07, label="vent")
        _box(m, frame_mat, (x0, y0 + t, side_z), (x0 + t, y1 - t, in_z), bevel=0.05, label="vent")
        _box(m, frame_mat, (x1 - t, y0 + t, side_z), (x1, y1 - t, in_z), bevel=0.05, label="vent")
        iy0, iy1 = y0 + t + 0.10, y1 - t - 0.10
        ix0, ix1 = x0 + t + 0.08, x1 - t - 0.08
        if iy1 > iy0 + 0.4 and ix1 > ix0 + 0.4:
            step = (iy1 - iy0) / (n_slats + 0.4)
            st = min(0.38, 0.44 * step)
            for i in range(n_slats):
                sy = iy0 + (i + 0.5) * ((iy1 - iy0) / n_slats)
                _box(
                    m,
                    slat_mat,
                    (ix0, sy - 0.5 * st, slat_z),
                    (ix1, sy + 0.5 * st, back_z + 0.08),
                    bevel=0.04,
                    label="vent",
                )
    return True


def _louver_bay_x(
    m,
    g,
    sign,
    y0,
    y1,
    z0,
    z1,
    n_slats=4,
    frame_mat=GRAPHITE,
    slat_mat=STEEL,
    trim_mat=ALLOY,
    out=0.68,
):
    info = _face_x(g, sign, y0, y1, z0, z1)
    if info is None:
        return False
    e_min, _, e_max, _ = info
    if e_max - e_min > 1.3:
        return False
    dy, dz = y1 - y0, z1 - z0
    if dy < 2.0 or dz < 2.0:
        return False
    t = min(0.65, 0.16 * min(dy, dz))
    out = min(out, _MAX_OUT - (e_max - e_min))
    if out < 0.34:
        out = 0.42
    if sign > 0:
        base = e_max
        in_x = e_min - 0.42
        back_x = base + 0.14
        side_x = base + out * 0.84
        tb_x = base + out
        slat_x = base + out * 0.66
        _box(
            m, frame_mat, (in_x, y0 + 0.08, z0 + 0.08), (back_x, y1 - 0.08, z1 - 0.08), label="vent"
        )
        _box(m, trim_mat, (in_x, y1 - t, z0), (tb_x, y1, z1), bevel=0.07, label="vent")
        _box(m, trim_mat, (in_x, y0, z0), (tb_x, y0 + t, z1), bevel=0.07, label="vent")
        _box(m, frame_mat, (in_x, y0 + t, z0), (side_x, y1 - t, z0 + t), bevel=0.05, label="vent")
        _box(m, frame_mat, (in_x, y0 + t, z1 - t), (side_x, y1 - t, z1), bevel=0.05, label="vent")
        iy0, iy1 = y0 + t + 0.10, y1 - t - 0.10
        iz0, iz1 = z0 + t + 0.08, z1 - t - 0.08
        if iy1 > iy0 + 0.4 and iz1 > iz0 + 0.4:
            step = (iy1 - iy0) / (n_slats + 0.4)
            st = min(0.38, 0.44 * step)
            for i in range(n_slats):
                sy = iy0 + (i + 0.5) * ((iy1 - iy0) / n_slats)
                _box(
                    m,
                    slat_mat,
                    (back_x - 0.08, sy - 0.5 * st, iz0),
                    (slat_x, sy + 0.5 * st, iz1),
                    bevel=0.04,
                    label="vent",
                )
    else:
        base = e_min
        in_x = e_max + 0.42
        back_x = base - 0.14
        side_x = base - out * 0.84
        tb_x = base - out
        slat_x = base - out * 0.66
        _box(
            m, frame_mat, (back_x, y0 + 0.08, z0 + 0.08), (in_x, y1 - 0.08, z1 - 0.08), label="vent"
        )
        _box(m, trim_mat, (tb_x, y1 - t, z0), (in_x, y1, z1), bevel=0.07, label="vent")
        _box(m, trim_mat, (tb_x, y0, z0), (in_x, y0 + t, z1), bevel=0.07, label="vent")
        _box(m, frame_mat, (side_x, y0 + t, z0), (in_x, y1 - t, z0 + t), bevel=0.05, label="vent")
        _box(m, frame_mat, (side_x, y0 + t, z1 - t), (in_x, y1 - t, z1), bevel=0.05, label="vent")
        iy0, iy1 = y0 + t + 0.10, y1 - t - 0.10
        iz0, iz1 = z0 + t + 0.08, z1 - t - 0.08
        if iy1 > iy0 + 0.4 and iz1 > iz0 + 0.4:
            step = (iy1 - iy0) / (n_slats + 0.4)
            st = min(0.38, 0.44 * step)
            for i in range(n_slats):
                sy = iy0 + (i + 0.5) * ((iy1 - iy0) / n_slats)
                _box(
                    m,
                    slat_mat,
                    (slat_x, sy - 0.5 * st, iz0),
                    (back_x + 0.08, sy + 0.5 * st, iz1),
                    bevel=0.04,
                    label="vent",
                )
    return True


def _louver_bay_top(
    m,
    g,
    x0,
    x1,
    z0,
    z1,
    n_slats=4,
    frame_mat=GRAPHITE,
    slat_mat=STEEL,
    trim_mat=ALLOY,
    out=0.62,
    slats_along_z=True,
):
    info = _top_patch(g, x0, x1, z0, z1)
    if info is None:
        return False
    y_min, _, y_max, _ = info
    if y_max - y_min > 1.2:
        return False
    dx, dz = x1 - x0, z1 - z0
    if dx < 2.0 or dz < 2.0:
        return False
    t = min(0.75, 0.16 * min(dx, dz))
    out = min(out, _MAX_OUT - (y_max - y_min))
    if out < 0.34:
        out = 0.42
    in_y = y_min - 0.42
    back_y = y_max + 0.14
    side_y = y_max + out * 0.84
    main_y = y_max + out
    slat_y = y_max + out * 0.66
    _box(m, frame_mat, (x0 + 0.08, in_y, z0 + 0.08), (x1 - 0.08, back_y, z1 - 0.08), label="vent")
    _box(m, trim_mat, (x0, in_y, z0), (x1, main_y, z0 + t), bevel=0.07, label="vent")
    _box(m, trim_mat, (x0, in_y, z1 - t), (x1, main_y, z1), bevel=0.07, label="vent")
    _box(m, frame_mat, (x0, in_y, z0 + t), (x0 + t, side_y, z1 - t), bevel=0.05, label="vent")
    _box(m, frame_mat, (x1 - t, in_y, z0 + t), (x1, side_y, z1 - t), bevel=0.05, label="vent")
    ix0, ix1 = x0 + t + 0.10, x1 - t - 0.10
    iz0, iz1 = z0 + t + 0.10, z1 - t - 0.10
    if ix1 > ix0 + 0.4 and iz1 > iz0 + 0.4:
        if slats_along_z:
            step = (ix1 - ix0) / (n_slats + 0.4)
            st = min(0.45, 0.42 * step)
            for i in range(n_slats):
                sx = ix0 + (i + 0.5) * ((ix1 - ix0) / n_slats)
                _box(
                    m,
                    slat_mat,
                    (sx - 0.5 * st, back_y - 0.08, iz0),
                    (sx + 0.5 * st, slat_y, iz1),
                    bevel=0.04,
                    label="vent",
                )
        else:
            step = (iz1 - iz0) / (n_slats + 0.4)
            st = min(0.45, 0.42 * step)
            for i in range(n_slats):
                sz = iz0 + (i + 0.5) * ((iz1 - iz0) / n_slats)
                _box(
                    m,
                    slat_mat,
                    (ix0, back_y - 0.08, sz - 0.5 * st),
                    (ix1, slat_y, sz + 0.5 * st),
                    bevel=0.04,
                    label="vent",
                )
    return True


def _oct_ring_top(
    m, g, cx, cz, r_outer, ring_mat=STEEL, inner_mat=COPPER, core_mat=ENERGY, cap_mat=CORE, lugs=4
):
    if r_outer < 1.0:
        return False
    ys = []
    c_y = g.top(cx, cz)
    if c_y is None:
        return False
    ys.append(float(c_y))
    for k in range(8):
        ang = k * math.pi * 0.25
        v = g.top(cx + 0.82 * r_outer * math.cos(ang), cz + 0.82 * r_outer * math.sin(ang))
        if v is None:
            return False
        ys.append(float(v))
    y_min, y_max = min(ys), max(ys)
    if y_max - y_min > 1.6:
        return False
    in_y = y_min - 0.45
    h_base = min(y_max + 0.28, y_min + 0.60)
    h_ring = min(y_max + 0.54, y_min + 0.82)
    h_lug = min(y_max + 0.68, y_min + 0.94)
    h_core = min(y_max + 0.80, y_min + 1.02)
    h_cap = min(y_max + 0.98, y_min + 1.10)
    # Base octagonal plinth (axis 1 cyclic is (z, x))
    pts = _reg_poly(cz, cx, r_outer, r_outer, sides=8, phase=math.pi / 8.0)
    _extrude(m, GRAPHITE, 1, in_y, h_base, pts, bevel=0.08, label="ring")
    # Concentric metallic coil collar
    _cyl(
        m,
        inner_mat,
        1,
        in_y + 0.10,
        h_ring,
        cx,
        0.0,
        cz,
        r_outer * 0.78,
        sides=12,
        bevel=0.07,
        label="ring",
    )
    # Glowing resonance ring
    _cyl(
        m,
        core_mat,
        1,
        in_y + 0.16,
        h_core,
        cx,
        0.0,
        cz,
        r_outer * 0.56,
        sides=12,
        bevel=0.06,
        label="emitter",
    )
    # Central spindle cap
    _cyl(
        m,
        cap_mat,
        1,
        in_y + 0.20,
        h_cap,
        cx,
        0.0,
        cz,
        r_outer * 0.31,
        sides=10,
        bevel=0.06,
        label="core",
    )
    # Radial clamp lugs
    lug_w = max(0.32, r_outer * 0.20)
    lug_l = max(0.45, r_outer * 0.34)
    for k in range(lugs):
        ang = (2.0 * math.pi * k) / lugs + (math.pi / 4.0 if lugs == 4 else 0.0)
        ca, sa = math.cos(ang), math.sin(ang)
        r_mid = r_outer * 0.78
        lx, lz = cx + r_mid * ca, cz + r_mid * sa
        # Axis-aligned small lug rotated cleanly via extrusion in (z, x)
        pa, pb = -sa, ca
        hl, hw = 0.5 * lug_l, 0.5 * lug_w
        lpts = [
            (lz - hl * sa - hw * pb, lx - hl * ca - hw * pa),
            (lz + hl * sa - hw * pb, lx + hl * ca - hw * pa),
            (lz + hl * sa + hw * pb, lx + hl * ca + hw * pa),
            (lz - hl * sa + hw * pb, lx - hl * ca + hw * pa),
        ]
        _extrude(m, ring_mat, 1, in_y + 0.12, h_lug, lpts, bevel=0.05, label="clamp")
    return True


def _emitter_housing_x(
    m,
    g,
    sign,
    cy,
    cz,
    ry,
    rz,
    shroud_mat=PLATE,
    cheek_mat=SLATE,
    collar_mat=COPPER,
    core_mat=ENERGY,
):
    info = _face_x(g, sign, cy - ry, cy + ry, cz - rz, cz + rz)
    if info is None:
        return False
    e_min, _, e_max, _ = info
    if e_max - e_min > 1.5:
        return False
    r_core = min(ry, rz) * 0.58
    if r_core < 0.45:
        return False
    if sign > 0:
        in_x = e_min - 0.48
        back_x = e_max + 0.18
        col_x = min(e_max + 0.56, e_min + 0.85)
        core_x = min(e_max + 0.78, e_min + 0.98)
        shroud_x = min(e_max + 0.96, e_min + 1.10)
        vane_x = min(e_max + 0.86, e_min + 1.04)
        # Recessed backing plate
        _box(
            m,
            GRAPHITE,
            (in_x, cy - ry * 0.92, cz - rz * 0.92),
            (back_x, cy + ry * 0.92, cz + rz * 0.92),
            bevel=0.06,
            label="emitter",
        )
        # Upper and lower armored brow shrouds
        ht = max(0.45, ry * 0.34)
        _box(
            m,
            shroud_mat,
            (in_x, cy + ry - ht, cz - rz),
            (shroud_x, cy + ry, cz + rz),
            bevel=0.08,
            cut=0.22 * ht,
            axis=0,
            label="shroud",
        )
        _box(
            m,
            cheek_mat,
            (in_x, cy - ry, cz - rz),
            (shroud_x - 0.08, cy - ry + ht, cz + rz),
            bevel=0.08,
            cut=0.22 * ht,
            axis=0,
            label="shroud",
        )
        # Flanking steel focus rails
        vt = max(0.32, rz * 0.22)
        _box(
            m,
            STEEL,
            (in_x, cy - ry + ht + 0.06, cz - rz),
            (vane_x, cy + ry - ht - 0.06, cz - rz + vt),
            bevel=0.05,
            label="rail",
        )
        _box(
            m,
            STEEL,
            (in_x, cy - ry + ht + 0.06, cz + rz - vt),
            (vane_x, cy + ry - ht - 0.06, cz + rz),
            bevel=0.05,
            label="rail",
        )
        # Concentric copper wave-guide collar + glowing emitter lens
        _cyl(
            m,
            collar_mat,
            0,
            in_x + 0.10,
            col_x,
            0.0,
            cy,
            cz,
            r_core * 1.12,
            sides=12,
            bevel=0.06,
            label="emitter",
        )
        _cyl(
            m,
            core_mat,
            0,
            in_x + 0.16,
            core_x,
            0.0,
            cy,
            cz,
            r_core * 0.72,
            sides=12,
            bevel=0.05,
            label="emitter",
        )
        _cyl(
            m,
            CORE,
            0,
            in_x + 0.22,
            min(core_x + 0.12, shroud_x + 0.02),
            0.0,
            cy,
            cz,
            r_core * 0.34,
            sides=10,
            bevel=0.04,
            label="core",
        )
    else:
        in_x = e_max + 0.48
        back_x = e_min - 0.18
        col_x = max(e_min - 0.56, e_max - 0.85)
        core_x = max(e_min - 0.78, e_max - 0.98)
        shroud_x = max(e_min - 0.96, e_max - 1.10)
        vane_x = max(e_min - 0.86, e_max - 1.04)
        _box(
            m,
            GRAPHITE,
            (back_x, cy - ry * 0.92, cz - rz * 0.92),
            (in_x, cy + ry * 0.92, cz + rz * 0.92),
            bevel=0.06,
            label="emitter",
        )
        ht = max(0.45, ry * 0.34)
        _box(
            m,
            shroud_mat,
            (shroud_x, cy + ry - ht, cz - rz),
            (in_x, cy + ry, cz + rz),
            bevel=0.08,
            label="shroud",
        )
        _box(
            m,
            cheek_mat,
            (shroud_x + 0.08, cy - ry, cz - rz),
            (in_x, cy - ry + ht, cz + rz),
            bevel=0.08,
            label="shroud",
        )
        vt = max(0.32, rz * 0.22)
        _box(
            m,
            STEEL,
            (vane_x, cy - ry + ht + 0.06, cz - rz),
            (in_x, cy + ry - ht - 0.06, cz - rz + vt),
            bevel=0.05,
            label="rail",
        )
        _box(
            m,
            STEEL,
            (vane_x, cy - ry + ht + 0.06, cz + rz - vt),
            (in_x, cy + ry - ht - 0.06, cz + rz),
            bevel=0.05,
            label="rail",
        )
        _cyl(
            m,
            collar_mat,
            0,
            col_x,
            in_x - 0.10,
            0.0,
            cy,
            cz,
            r_core * 1.12,
            sides=12,
            bevel=0.06,
            label="emitter",
        )
        _cyl(
            m,
            core_mat,
            0,
            core_x,
            in_x - 0.16,
            0.0,
            cy,
            cz,
            r_core * 0.72,
            sides=12,
            bevel=0.05,
            label="emitter",
        )
    return True


def _optic_cluster_x(
    m, g, sign, cy, cz, hy, hz, x_plane=None, hood_mat=SLATE, lens_mat=OPTIC, accent_mat=IVORY
):
    if x_plane is None:
        info = _face_x(g, sign, cy - hy, cy + hy, cz - hz, cz + hz)
        if info is None:
            return False
        e_min, _, e_max, _ = info
        if e_max - e_min > 1.3:
            return False
        x_plane = e_max if sign > 0 else e_min
        in_x = (e_min - 0.42) if sign > 0 else (e_max + 0.42)
    else:
        in_x = (x_plane - 0.42) if sign > 0 else (x_plane + 0.42)
    if hy < 0.45 or hz < 0.8:
        return False
    hood_t = max(0.24, hy * 0.34)
    if sign > 0:
        _box(
            m,
            GRAPHITE,
            (in_x, cy - hy * 0.9, cz - hz * 0.92),
            (x_plane + 0.38, cy + hy * 0.85, cz + hz * 0.92),
            bevel=0.05,
            label="optic",
        )
        _box(
            m,
            hood_mat,
            (in_x, cy + hy - hood_t, cz - hz),
            (x_plane + 0.84, cy + hy + 0.08, cz + hz),
            bevel=0.06,
            label="optic",
        )
        r_lens = min(hy * 0.52, hz * 0.28)
        _cyl(
            m,
            lens_mat,
            0,
            in_x + 0.10,
            x_plane + 0.62,
            0.0,
            cy - 0.08 * hy,
            cz - hz * 0.40,
            r_lens,
            sides=10,
            bevel=0.04,
            label="optic",
        )
        _cyl(
            m,
            GLASS,
            0,
            in_x + 0.10,
            x_plane + 0.56,
            0.0,
            cy - 0.08 * hy,
            cz + hz * 0.34,
            r_lens * 0.78,
            sides=10,
            bevel=0.04,
            label="optic",
        )
        _box(
            m,
            accent_mat,
            (in_x + 0.08, cy - hy, cz - hz * 0.65),
            (x_plane + 0.52, cy - hy + hood_t * 0.75, cz + hz * 0.65),
            bevel=0.03,
            label="trim",
        )
    else:
        _box(
            m,
            GRAPHITE,
            (x_plane - 0.38, cy - hy * 0.9, cz - hz * 0.92),
            (in_x, cy + hy * 0.85, cz + hz * 0.92),
            bevel=0.05,
            label="optic",
        )
        _box(
            m,
            hood_mat,
            (x_plane - 0.84, cy + hy - hood_t, cz - hz),
            (in_x, cy + hy + 0.08, cz + hz),
            bevel=0.06,
            label="optic",
        )
        r_lens = min(hy * 0.52, hz * 0.28)
        _cyl(
            m,
            lens_mat,
            0,
            x_plane - 0.62,
            in_x - 0.10,
            0.0,
            cy - 0.08 * hy,
            cz - hz * 0.40,
            r_lens,
            sides=10,
            bevel=0.04,
            label="optic",
        )
        _cyl(
            m,
            GLASS,
            0,
            x_plane - 0.56,
            in_x - 0.10,
            0.0,
            cy - 0.08 * hy,
            cz + hz * 0.34,
            r_lens * 0.78,
            sides=10,
            bevel=0.04,
            label="optic",
        )
        _box(
            m,
            accent_mat,
            (x_plane - 0.52, cy - hy, cz - hz * 0.65),
            (in_x - 0.08, cy - hy + hood_t * 0.75, cz + hz * 0.65),
            bevel=0.03,
            label="trim",
        )
    return True


def _hydraulic_strut(m, p0, p1, r=0.28, rod_mat=STEEL, sleeve_mat=GRAPHITE):
    _tube(m, rod_mat, p0, p1, r, sides=8)
    mx0 = (
        p0[0] + 0.22 * (p1[0] - p0[0]),
        p0[1] + 0.22 * (p1[1] - p0[1]),
        p0[2] + 0.22 * (p1[2] - p0[2]),
    )
    mx1 = (
        p0[0] + 0.74 * (p1[0] - p0[0]),
        p0[1] + 0.74 * (p1[1] - p0[1]),
        p0[2] + 0.74 * (p1[2] - p0[2]),
    )
    _tube(m, sleeve_mat, mx0, mx1, r * 1.48, sides=8)


# ---------------------------------------------------------------------------
# Unit 1: PryahaT4 (Exotic T4 Kinetic Torsion Loom / Phase-Spinner)
# ---------------------------------------------------------------------------


def _build_pryaha_hull(m, g):
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    sx, sy, sz = float(x1 - x0), float(y1 - y0), float(z1 - z0)
    z_mid = 0.5 * (z0 + z1)

    # 1. Twin Asymmetric High Pylons (port & starboard crests)
    pylon_peaks = []
    for side, zv0, zv1 in ((-1, 0.06, 0.36), (1, 0.64, 0.94)):
        pk = _find_peak_top(
            g, x0 + 0.18 * sx, x0 + 0.82 * sx, z0 + zv0 * sz, z0 + zv1 * sz, nx=12, nz=8
        )
        if pk is None:
            continue
        px, pz, py, _ = pk
        pylon_peaks.append((side, px, pz, py))

        # Torsion resonator halo seated on the pylon crown
        r_ring = min(4.8, 0.105 * sx, 0.08 * sz)
        _oct_ring_top(
            m,
            g,
            px,
            pz,
            r_ring,
            ring_mat=STEEL,
            inner_mat=COPPER,
            core_mat=ENERGY,
            cap_mat=CORE,
            lugs=4,
        )

        # Overlapping angular armor mantles fore & aft of the ring
        half_w = min(5.4, 0.075 * sz)
        _sloped_panel_x(
            m,
            g,
            max(x0 + 2.0, px - 12.0),
            px - r_ring - 0.4,
            pz - half_w,
            pz + half_w,
            mat=PLATE,
            out=0.58,
            taper=0.8,
            bevel=0.14,
            label="cowl",
        )
        _sloped_panel_x(
            m,
            g,
            px + r_ring + 0.4,
            min(x1 - 2.0, px + 11.5),
            pz - half_w,
            pz + half_w,
            mat=PLATE,
            out=0.58,
            taper=0.8,
            bevel=0.14,
            label="cowl",
        )
        # Flanking SLATE ridge plates & IVORY calibration ribs on each pylon crest
        for dz_s in (-1, 1):
            rz0 = pz + dz_s * (r_ring * 0.72) - 1.6
            rz1 = pz + dz_s * (r_ring * 0.72) + 1.6
            _armor_panel_top(
                m,
                g,
                px - 6.5,
                px + 6.5,
                rz0,
                rz1,
                mat=SLATE if dz_s == side else ALLOY,
                out=0.44,
                cut=0.45,
                bevel=0.10,
                max_var=1.6,
                label="ridge",
            )
        _armor_panel_top(
            m,
            g,
            px - 9.5,
            px - r_ring - 1.0,
            pz - 1.2,
            pz + 1.2,
            mat=IVORY,
            out=0.82,
            bevel=0.06,
            max_var=1.4,
            label="trim",
        )
        _armor_panel_top(
            m,
            g,
            px + r_ring + 1.0,
            px + 8.8,
            pz - 1.2,
            pz + 1.2,
            mat=IVORY,
            out=0.82,
            bevel=0.06,
            max_var=1.4,
            label="trim",
        )

        # Inner canyon-facing phase stator bars (facing center Z)
        in_dir = -side
        for dx_off in (-4.8, 0.0, 4.8):
            ex = px + dx_off
            ey = py - 5.5
            ez = _local_edge_z(g, ex, ey, pz, in_dir, max_step=18, air_clear=2)
            if ez is not None:
                if in_dir > 0:
                    _box(
                        m,
                        GRAPHITE,
                        (ex - 1.3, ey - 3.6, ez - 0.45),
                        (ex + 1.3, ey + 3.6, ez + 0.36),
                        bevel=0.06,
                        label="stator",
                    )
                    _box(
                        m,
                        COPPER,
                        (ex - 0.65, ey - 2.9, ez - 0.10),
                        (ex + 0.65, ey + 2.9, ez + 0.72),
                        bevel=0.05,
                        label="coil",
                    )
                    _box(
                        m,
                        ENERGY,
                        (ex - 0.25, ey - 2.2, ez + 0.35),
                        (ex + 0.25, ey + 2.2, ez + 0.94),
                        bevel=0.04,
                        label="conduit",
                    )
                else:
                    _box(
                        m,
                        GRAPHITE,
                        (ex - 1.3, ey - 3.6, ez - 0.36),
                        (ex + 1.3, ey + 3.6, ez + 0.45),
                        bevel=0.06,
                        label="stator",
                    )
                    _box(
                        m,
                        COPPER,
                        (ex - 0.65, ey - 2.9, ez - 0.72),
                        (ex + 0.65, ey + 2.9, ez + 0.10),
                        bevel=0.05,
                        label="coil",
                    )
                    _box(
                        m,
                        ENERGY,
                        (ex - 0.25, ey - 2.2, ez - 0.94),
                        (ex + 0.25, ey + 2.2, ez - 0.35),
                        bevel=0.04,
                        label="conduit",
                    )

        # Forward pylon breast optical fire-control clusters (step-down facing +X)
        fx_step = _local_edge_x(g, px + 3.0, py - 6.0, pz, +1, max_step=18, air_clear=2)
        if fx_step is not None:
            _optic_cluster_x(
                m,
                g,
                +1,
                py - 6.0,
                pz,
                hy=1.8,
                hz=3.2,
                x_plane=fx_step,
                hood_mat=PLATE,
                lens_mat=OPTIC,
                accent_mat=IVORY,
            )

    # 2. Outer Lateral Flanks (Z- and Z+)
    for side in (-1, 1):
        fl_x0, fl_x1 = x0 + 0.24 * sx, x0 + 0.68 * sx
        band_mid = _find_band_y_z(
            g, side, fl_x0, fl_x1, y0 + 0.24 * sy, y0 + 0.76 * sy, max_var=1.4
        )
        if band_mid is not None:
            by0, by1 = band_mid
            bm = 0.5 * (by0 + by1)
            bh = min(10.0, by1 - by0)
            lx0, lx1 = fl_x0 + 2.5, fl_x1 - 2.5
            # Real slatted lateral radiator bay
            _louver_bay_z(
                m,
                g,
                side,
                lx0,
                lx1,
                bm - 0.42 * bh,
                bm + 0.38 * bh,
                n_slats=4,
                frame_mat=GRAPHITE,
                slat_mat=STEEL,
                trim_mat=ALLOY,
                out=0.68,
            )
            # Flanking beveled armor shields fore & aft of the radiator
            _armor_panel_z(
                m,
                g,
                side,
                x0 + 0.14 * sx,
                lx0 - 0.6,
                bm - 0.36 * bh,
                bm + 0.44 * bh,
                mat=PLATE,
                out=0.62,
                cut=0.7,
                bevel=0.10,
                max_var=1.6,
                label="flank",
            )
            _armor_panel_z(
                m,
                g,
                side,
                lx1 + 0.6,
                x0 + 0.80 * sx,
                bm - 0.36 * bh,
                bm + 0.44 * bh,
                mat=SLATE,
                out=0.62,
                cut=0.7,
                bevel=0.10,
                max_var=1.6,
                label="flank",
            )
            # Upper flank shoulder plate + lower copper busbar
            if by1 + 4.5 < y1:
                _armor_panel_z(
                    m,
                    g,
                    side,
                    lx0 - 1.5,
                    lx1 + 1.5,
                    bm + 0.44 * bh,
                    min(y1 - 1.5, bm + 0.44 * bh + 5.5),
                    mat=PLATE,
                    out=0.52,
                    cut=0.6,
                    bevel=0.10,
                    max_var=1.8,
                    label="shoulder",
                )
            # Lower diagonal stabilizer struts anchored on the outer flank
            e_lo = g.edge(2, side, fl_x0 + 4.0, max(y0 + 2.5, by0 - 2.5))
            e_hi = g.edge(2, side, fl_x0 + 10.0, min(y1 - 4.0, bm + 2.0))
            if e_lo is not None and e_hi is not None and abs(e_hi - e_lo) < 2.2:
                off = side * 0.48
                _hydraulic_strut(
                    m,
                    (fl_x0 + 3.5, max(y0 + 2.5, by0 - 2.5), float(e_lo) + off),
                    (fl_x0 + 10.5, min(y1 - 4.0, bm + 2.0), float(e_hi) + off),
                    r=0.36,
                    rod_mat=STEEL,
                    sleeve_mat=COPPER,
                )
            e_lo2 = g.edge(2, side, fl_x1 - 4.0, max(y0 + 2.5, by0 - 2.5))
            e_hi2 = g.edge(2, side, fl_x1 - 10.0, min(y1 - 4.0, bm + 2.0))
            if e_lo2 is not None and e_hi2 is not None and abs(e_hi2 - e_lo2) < 2.2:
                off = side * 0.48
                _hydraulic_strut(
                    m,
                    (fl_x1 - 3.5, max(y0 + 2.5, by0 - 2.5), float(e_lo2) + off),
                    (fl_x1 - 10.5, min(y1 - 4.0, bm + 2.0), float(e_hi2) + off),
                    r=0.36,
                    rod_mat=STEEL,
                    sleeve_mat=COPPER,
                )
            # Lower horizontal induction busbar
            e_b0 = g.edge(2, side, lx0 + 1.0, max(y0 + 2.5, bm - 0.50 * bh))
            e_b1 = g.edge(2, side, lx1 - 1.0, max(y0 + 2.5, bm - 0.50 * bh))
            if e_b0 is not None and e_b1 is not None and abs(e_b1 - e_b0) < 1.5:
                y_bar = max(y0 + 2.5, bm - 0.50 * bh)
                _tube(
                    m,
                    COPPER,
                    (lx0 + 0.5, y_bar, float(e_b0) + side * 0.42),
                    (lx1 - 0.5, y_bar, float(e_b1) + side * 0.42),
                    radius=0.38,
                    sides=8,
                )

    # 3. Central Terraced Spine & Segmented Energy Conduit Channel
    spine_stations = (0.20, 0.37, 0.54, 0.71)
    for idx, u in enumerate(spine_stations):
        sx0 = x0 + (u - 0.065) * sx
        sx1 = x0 + (u + 0.065) * sx
        # Port-center and starboard-center spine tracks independently (respects Pryaha asymmetry!)
        for zs0, zs1 in ((z_mid - 6.2, z_mid - 0.6), (z_mid + 0.6, z_mid + 6.2)):
            p_info = _top_patch(g, sx0, sx1, zs0, zs1)
            if p_info is None:
                continue
            ymn, _, ymx, _ = p_info
            if ymx - ymn > 1.8:
                continue
            zc = 0.5 * (zs0 + zs1)
            # Graphite conduit bed + glowing energy bar + copper clamp yoke
            _box(
                m,
                GRAPHITE,
                (sx0, ymn - 0.45, zc - 2.1),
                (sx1, min(ymx + 0.30, ymn + 0.72), zc + 2.1),
                bevel=0.06,
                label="conduit",
            )
            _box(
                m,
                ENERGY,
                (sx0 + 0.35, ymn - 0.15, zc - 0.85),
                (sx1 - 0.35, min(ymx + 0.62, ymn + 0.96), zc + 0.85),
                bevel=0.05,
                label="conduit",
            )
            xm = 0.5 * (sx0 + sx1)
            _box(
                m,
                COPPER,
                (xm - 0.85, ymn - 0.20, zc - 2.4),
                (xm + 0.85, min(ymx + 0.84, ymn + 1.08), zc + 2.4),
                bevel=0.06,
                label="clamp",
            )
            if idx % 2 == 0:
                _box(
                    m,
                    STEEL,
                    (sx0 + 0.2, ymn - 0.20, zs0 + 0.15),
                    (sx1 - 0.2, min(ymx + 0.52, ymn + 0.88), zs0 + 0.75),
                    bevel=0.04,
                    label="rail",
                )

    # Asymmetric dorsal sensor & tactical display node on the raised starboard-center shoulder
    sh_pk = _find_peak_top(g, x0 + 0.54 * sx, x0 + 0.80 * sx, z_mid + 1.0, z_mid + 14.0, nx=8, nz=6)
    if sh_pk is not None:
        spx, spz, spy, _ = sh_pk
        if (
            _armor_panel_top(
                m,
                g,
                spx - 3.6,
                spx + 3.6,
                spz - 2.8,
                spz + 2.8,
                mat=SLATE,
                out=0.58,
                cut=0.55,
                bevel=0.10,
                max_var=1.6,
                label="sensor",
            )
            is not None
        ):
            _box(
                m,
                IVORY,
                (spx - 2.4, spy - 0.2, spz - 1.6),
                (spx + 2.0, spy + 0.92, spz + 1.6),
                bevel=0.06,
                label="sensor",
            )
            _box(
                m,
                DISPLAY,
                (spx + 1.4, spy + 0.25, spz - 1.2),
                (spx + 2.6, spy + 0.76, spz + 1.2),
                bevel=0.03,
                label="display",
            )
            _cyl(
                m,
                OPTIC,
                0,
                spx + 1.6,
                spx + 3.4,
                0.0,
                spy + 0.55,
                spz,
                0.52,
                sides=10,
                bevel=0.04,
                label="optic",
            )

    # 4. Forward +X Combat Prow & Emitter Housings
    band_front = _find_band_y_x(
        g, +1, y0 + 2.0, y0 + 0.65 * sy, z_mid - 7.5, z_mid + 7.5, max_var=1.8
    )
    if band_front is not None:
        fy0, fy1 = band_front
        fym = 0.5 * (fy0 + fy1)
        fry = min(3.8, 0.42 * (fy1 - fy0))
        _emitter_housing_x(
            m,
            g,
            +1,
            fym,
            z_mid,
            ry=fry,
            rz=4.6,
            shroud_mat=PLATE,
            cheek_mat=SLATE,
            collar_mat=COPPER,
            core_mat=ENERGY,
        )
    # Sloped prow glacis armor on the central forward spine & lower forward sponsons
    _sloped_panel_x(
        m,
        g,
        x0 + 0.78 * sx,
        x1 - 1.2,
        z_mid - 6.0,
        z_mid + 6.0,
        mat=PLATE,
        out=0.58,
        taper=0.7,
        bevel=0.12,
        max_z_var=1.8,
        label="prow",
    )
    for zv0, zv1 in ((0.12, 0.28), (0.72, 0.88)):
        _sloped_panel_x(
            m,
            g,
            x0 + 0.72 * sx,
            x1 - 1.5,
            z0 + zv0 * sz,
            z0 + zv1 * sz,
            mat=PLATE,
            out=0.54,
            taper=0.6,
            bevel=0.10,
            max_z_var=1.6,
            label="sponson",
        )
        _sloped_panel_x(
            m,
            g,
            x0 + 0.78 * sx,
            x1 - 2.2,
            z0 + (zv0 + 0.03) * sz,
            z0 + (zv1 - 0.03) * sz,
            mat=SLATE,
            out=0.82,
            taper=0.5,
            bevel=0.08,
            max_z_var=1.6,
            label="sponson",
        )
        # Front sponson accent trim
        bf_s = _find_band_y_x(
            g,
            +1,
            y0 + 1.5,
            y0 + 0.40 * sy,
            z0 + (zv0 + 0.02) * sz,
            z0 + (zv1 - 0.02) * sz,
            max_var=1.8,
        )
        if bf_s is not None:
            _armor_panel_x(
                m,
                g,
                +1,
                bf_s[0],
                min(bf_s[1], bf_s[0] + 4.8),
                z0 + (zv0 + 0.02) * sz,
                z0 + (zv1 - 0.02) * sz,
                mat=IVORY,
                out=0.56,
                cut=0.4,
                bevel=0.08,
                max_var=1.8,
                label="prow",
            )

    # 5. Rear -X Exhaust Manifolds & Spine Capacitor Drums
    for side, zv0, zv1 in ((-1, 0.14, 0.30), (1, 0.70, 0.86)):
        br = _find_band_y_x(
            g, -1, y0 + 2.0, y0 + 0.55 * sy, z0 + zv0 * sz, z0 + zv1 * sz, max_var=1.8
        )
        if br is not None:
            ry0, ry1 = br
            if ry1 - ry0 >= 3.0:
                _louver_bay_x(
                    m,
                    g,
                    -1,
                    ry0 + 0.4,
                    min(ry1 - 0.4, ry0 + 8.5),
                    z0 + zv0 * sz,
                    z0 + zv1 * sz,
                    n_slats=4,
                    frame_mat=GRAPHITE,
                    slat_mat=STEEL,
                    trim_mat=COPPER,
                    out=0.66,
                )
        # Rear low tail armor blades
        _sloped_panel_x(
            m,
            g,
            x0 + 1.4,
            x0 + 0.24 * sx,
            z0 + zv0 * sz,
            z0 + zv1 * sz,
            mat=SLATE,
            out=0.50,
            taper=0.5,
            bevel=0.10,
            max_z_var=1.6,
            label="tail",
        )

    # Rear spine twin capacitor drums
    for dz_c in (-3.6, 3.6):
        cx_c = x0 + 0.12 * sx
        cz_c = z_mid + dz_c
        cy_c = g.top(cx_c, cz_c)
        if (
            cy_c is not None
            and g.top(cx_c + 2.4, cz_c) is not None
            and g.top(cx_c - 2.2, cz_c) is not None
        ):
            yf = float(cy_c)
            _cyl(
                m,
                ALLOY,
                0,
                cx_c - 2.6,
                cx_c + 2.8,
                0.0,
                yf + 0.12,
                cz_c,
                0.88,
                sides=10,
                bevel=0.08,
                label="capacitor",
            )
            _cyl(
                m,
                GRAPHITE,
                0,
                cx_c - 1.6,
                cx_c - 0.9,
                0.0,
                yf + 0.12,
                cz_c,
                0.98,
                sides=10,
                bevel=0.05,
                label="clamp",
            )
            _cyl(
                m,
                COPPER,
                0,
                cx_c + 0.9,
                cx_c + 1.6,
                0.0,
                yf + 0.12,
                cz_c,
                0.98,
                sides=10,
                bevel=0.05,
                label="clamp",
            )


def _build_pryaha_turret(m, g):
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    sx, sy, sz = float(x1 - x0), float(y1 - y0), float(z1 - z0)
    xm, ym, zm = 0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * (z0 + z1)
    # Dorsal torsion crown
    _oct_ring_top(
        m,
        g,
        xm,
        zm,
        min(0.28 * sx, 0.28 * sz, 4.5),
        ring_mat=STEEL,
        inner_mat=COPPER,
        core_mat=ENERGY,
        cap_mat=CORE,
        lugs=4,
    )
    # Armored prow cheeks & central emitter
    _emitter_housing_x(
        m,
        g,
        +1,
        ym,
        zm,
        ry=min(0.32 * sy, 3.2),
        rz=min(0.26 * sz, 3.6),
        shroud_mat=PLATE,
        cheek_mat=SLATE,
    )
    for side in (-1, 1):
        _louver_bay_z(
            m,
            g,
            side,
            x0 + 0.22 * sx,
            x0 + 0.72 * sx,
            y0 + 0.24 * sy,
            y0 + 0.72 * sy,
            n_slats=3,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            trim_mat=PLATE,
            out=0.60,
        )
    _louver_bay_x(
        m,
        g,
        -1,
        y0 + 0.25 * sy,
        y0 + 0.75 * sy,
        z0 + 0.25 * sz,
        z0 + 0.75 * sz,
        n_slats=3,
        frame_mat=GRAPHITE,
        slat_mat=STEEL,
        trim_mat=COPPER,
        out=0.58,
    )


# ---------------------------------------------------------------------------
# Unit 2: KupelT4 (Exotic T4 Quad-Pylon Containment Crucible)
# ---------------------------------------------------------------------------


def _build_kupel_hull(m, g):
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    sx, sy, sz = float(x1 - x0), float(y1 - y0), float(z1 - z0)
    xm, zm = 0.5 * (x0 + x1), 0.5 * (z0 + z1)

    # 1. Central Crucible Spire & Nested Containment Altar
    cpk = _find_peak_top(
        g, xm - 0.14 * sx, xm + 0.14 * sx, zm - 0.14 * sz, zm + 0.14 * sz, nx=10, nz=10
    )
    if cpk is not None:
        cpx, cpz, _cpy, _ = cpk
        _oct_ring_top(
            m,
            g,
            cpx,
            cpz,
            min(4.2, 0.075 * sx, 0.075 * sz),
            ring_mat=STEEL,
            inner_mat=COPPER,
            core_mat=ENERGY,
            cap_mat=GLASS,
            lugs=4,
        )
        # Cardinal power bridges radiating onto the inner ee basin ridges
        for dx_d, dz_d in ((1, 0), (-1, 0), (0, 1), (0, -1)):
            bx0 = cpx + dx_d * 4.2 - (2.4 if dx_d == 0 else 1.8)
            bx1 = cpx + dx_d * 4.2 + (2.4 if dx_d == 0 else 1.8)
            bz0 = cpz + dz_d * 4.2 - (2.4 if dz_d == 0 else 1.8)
            bz1 = cpz + dz_d * 4.2 + (2.4 if dz_d == 0 else 1.8)
            info = _top_patch(g, bx0, bx1, bz0, bz1)
            if info is not None and (info[2] - info[0]) <= 2.2:
                ymn, _, ymx, _ = info
                _box(
                    m,
                    GRAPHITE,
                    (bx0, ymn - 0.45, bz0),
                    (bx1, min(ymx + 0.32, ymn + 0.72), bz1),
                    bevel=0.06,
                    label="bridge",
                )
                _box(
                    m,
                    ENERGY,
                    (bx0 + 0.45, ymn - 0.10, bz0 + 0.45),
                    (bx1 - 0.45, min(ymx + 0.68, ymn + 0.98), bz1 - 0.45),
                    bevel=0.05,
                    label="conduit",
                )
                _box(
                    m,
                    COPPER,
                    (0.5 * (bx0 + bx1) - 0.65, ymn - 0.10, 0.5 * (bz0 + bz1) - 0.65),
                    (
                        0.5 * (bx0 + bx1) + 0.65,
                        min(ymx + 0.88, ymn + 1.08),
                        0.5 * (bz0 + bz1) + 0.65,
                    ),
                    bevel=0.05,
                    label="clamp",
                )

    # 2. Four Corner Tall Monolith Pylons (ff peaks around the crucible)
    quadrants = (
        (-1, -1, 0.22, 0.44, 0.22, 0.42),
        (-1, +1, 0.22, 0.44, 0.58, 0.78),
        (+1, -1, 0.56, 0.78, 0.22, 0.42),
        (+1, +1, 0.56, 0.78, 0.58, 0.78),
    )
    for su, sv, u0, u1, v0, v1 in quadrants:
        pk = _find_peak_top(g, x0 + u0 * sx, x0 + u1 * sx, z0 + v0 * sz, z0 + v1 * sz, nx=9, nz=9)
        if pk is None:
            continue
        px, pz, py, _ = pk
        # Mitered crown armor cap + secondary slate collar + ivory accent + core spire finial
        _armor_panel_top(
            m,
            g,
            px - 3.6,
            px + 3.6,
            pz - 3.4,
            pz + 3.4,
            mat=PLATE,
            out=0.52,
            cut=0.95,
            bevel=0.12,
            max_var=1.8,
            label="pylon",
        )
        _armor_panel_top(
            m,
            g,
            px - 2.3,
            px + 2.3,
            pz - 2.1,
            pz + 2.1,
            mat=SLATE,
            out=0.78,
            cut=0.60,
            bevel=0.08,
            max_var=1.8,
            label="pylon",
        )
        _cyl(
            m,
            COPPER,
            1,
            py - 0.25,
            py + 0.94,
            px,
            0.0,
            pz,
            1.35,
            sides=10,
            bevel=0.06,
            label="emitter",
        )
        _cyl(
            m,
            ENERGY,
            1,
            py - 0.15,
            py + 1.08,
            px,
            0.0,
            pz,
            0.78,
            sides=10,
            bevel=0.05,
            label="emitter",
        )
        # Outer diagonal corner rib & ivory fin descending onto the outer shoulder
        ox = px + su * 2.4
        oz = pz + sv * 2.4
        if g.top(ox, oz) is not None:
            oy = float(g.top(ox, oz))
            _box(
                m,
                IVORY,
                (ox - 0.75, oy - 0.45, oz - 0.75),
                (ox + 0.75, oy + 0.84, oz + 0.75),
                bevel=0.06,
                label="fin",
            )

        # Crucible-facing inward field projector on the pylon's inner Z wall
        in_z = _local_edge_z(g, px, py - 5.2, pz, -sv, max_step=12, air_clear=2)
        if in_z is not None:
            if -sv > 0:
                _box(
                    m,
                    GRAPHITE,
                    (px - 2.0, py - 8.2, in_z - 0.45),
                    (px + 2.0, py - 2.2, in_z + 0.34),
                    bevel=0.06,
                    label="projector",
                )
                _cyl(
                    m,
                    COPPER,
                    2,
                    in_z - 0.15,
                    in_z + 0.64,
                    px,
                    py - 5.2,
                    0.0,
                    1.45,
                    sides=10,
                    bevel=0.06,
                    label="projector",
                )
                _cyl(
                    m,
                    ENERGY,
                    2,
                    in_z + 0.20,
                    in_z + 0.88,
                    px,
                    py - 5.2,
                    0.0,
                    0.88,
                    sides=10,
                    bevel=0.05,
                    label="emitter",
                )
            else:
                _box(
                    m,
                    GRAPHITE,
                    (px - 2.0, py - 8.2, in_z - 0.34),
                    (px + 2.0, py - 2.2, in_z + 0.45),
                    bevel=0.06,
                    label="projector",
                )
                _cyl(
                    m,
                    COPPER,
                    2,
                    in_z - 0.64,
                    in_z + 0.15,
                    px,
                    py - 5.2,
                    0.0,
                    1.45,
                    sides=10,
                    bevel=0.06,
                    label="projector",
                )
                _cyl(
                    m,
                    ENERGY,
                    2,
                    in_z - 0.88,
                    in_z - 0.20,
                    px,
                    py - 5.2,
                    0.0,
                    0.88,
                    sides=10,
                    bevel=0.05,
                    label="emitter",
                )

        # Outer buttress vertical armor rib (on the outer step-down shoulder along Z)
        out_z = _local_edge_z(g, px, py - 6.0, pz, sv, max_step=14, air_clear=1)
        if out_z is not None:
            z_a = out_z - 0.45 if sv > 0 else out_z - 0.62
            z_b = out_z + 0.62 if sv > 0 else out_z + 0.45
            _box(
                m,
                SLATE,
                (px - 2.1, py - 10.0, z_a),
                (px + 2.1, py - 2.0, z_b),
                bevel=0.08,
                label="buttress",
            )
            z_c = out_z + 0.22 if sv > 0 else out_z - 0.82
            z_d = out_z + 0.82 if sv > 0 else out_z - 0.22
            _box(
                m,
                STEEL,
                (px - 0.55, py - 9.2, z_c),
                (px + 0.55, py - 2.8, z_d),
                bevel=0.05,
                label="rib",
            )

        # Inner X-wall busbar facing central spire
        in_x = _local_edge_x(g, px, py - 5.5, pz, -su, max_step=12, air_clear=2)
        if in_x is not None:
            xa = in_x - 0.40 if -su > 0 else in_x - 0.66
            xb = in_x + 0.66 if -su > 0 else in_x + 0.40
            _box(
                m,
                COPPER,
                (xa, py - 8.0, pz - 1.0),
                (xb, py - 3.0, pz + 1.0),
                bevel=0.06,
                label="busbar",
            )
            xa2 = in_x + 0.25 if -su > 0 else in_x - 0.88
            xb2 = in_x + 0.88 if -su > 0 else in_x - 0.25
            _box(
                m,
                ENERGY,
                (xa2, py - 7.0, pz - 0.38),
                (xb2, py - 4.0, pz + 0.38),
                bevel=0.04,
                label="conduit",
            )

    # 3. Four Quad Outrigger Feet (leaving the mid-side .... bays completely open!)
    feet = (
        (-1, -1, 0.04, 0.35, 0.01, 0.13),
        (+1, -1, 0.65, 0.96, 0.01, 0.13),
        (-1, +1, 0.04, 0.35, 0.87, 0.99),
        (+1, +1, 0.65, 0.96, 0.87, 0.99),
    )
    for su, sv, u0, u1, v0, v1 in feet:
        fx0, fx1 = x0 + u0 * sx, x0 + u1 * sx
        fz0, fz1 = z0 + v0 * sz, z0 + v1 * sz
        # Sloped armored foot cowl
        _sloped_panel_x(
            m,
            g,
            fx0 + 1.2,
            fx1 - 1.2,
            fz0 + 0.8,
            fz1 - 0.8,
            mat=PLATE,
            out=0.56,
            taper=0.8,
            bevel=0.12,
            max_z_var=1.8,
            label="foot",
        )
        # Outer rubber shock bumper + hazard marker on the lateral face
        bf = _find_band_y_z(g, sv, fx0 + 1.5, fx1 - 1.5, y0 + 0.5, y0 + 11.0, max_var=1.5)
        if bf is not None:
            by0, by1 = bf
            _armor_panel_z(
                m,
                g,
                sv,
                fx0 + 1.5,
                fx1 - 1.5,
                by0 + 0.2,
                min(by1, by0 + 3.2),
                mat=RUBBER,
                out=0.62,
                cut=0.35,
                bevel=0.08,
                max_var=1.5,
                label="bumper",
            )
            _armor_panel_z(
                m,
                g,
                sv,
                fx0 + 3.0,
                fx1 - 3.0,
                min(by1 - 1.6, by0 + 3.3),
                by1,
                mat=SLATE,
                out=0.50,
                cut=0.30,
                bevel=0.07,
                max_var=1.5,
                label="fender",
            )
            _armor_panel_z(
                m,
                g,
                sv,
                (fx1 - 4.2 if su > 0 else fx0 + 1.8),
                (fx1 - 1.8 if su > 0 else fx0 + 4.2),
                by0 + 0.5,
                min(by1 - 0.3, by0 + 3.8),
                mat=ORANGE,
                out=0.78,
                bevel=0.05,
                max_var=1.5,
                label="marker",
            )
        # Twin hydraulic stabilizer struts linking the foot up into the inner skirt wall
        for dx_frac in (0.30, 0.70):
            sx_p = fx0 + dx_frac * (fx1 - fx0)
            sz_foot = fz0 + 0.5 * (fz1 - fz0)
            y_ft = g.top(sx_p, sz_foot)
            sz_wall = z0 + (0.17 if sv < 0 else 0.83) * sz
            y_wl = g.top(sx_p, sz_wall)
            if y_ft is not None and y_wl is not None and float(y_wl) > float(y_ft) + 3.0:
                y_tgt = min(float(y_wl) - 1.5, float(y_ft) + 8.0)
                ez_wl = _local_edge_z(g, sx_p, y_tgt, sz_wall, sv, max_step=12, air_clear=1)
                if ez_wl is not None:
                    _hydraulic_strut(
                        m,
                        (sx_p, float(y_ft) - 0.2, sz_foot),
                        (sx_p, y_tgt, ez_wl - sv * 0.25),
                        r=0.42,
                        rod_mat=STEEL,
                        sleeve_mat=GRAPHITE,
                    )

    # 4. Lateral Recessed Mid-Hull Radiators & Basin Rim Grates
    for side in (-1, 1):
        # Outer recessed wall in the gap between the front and rear outrigger feet
        mid_x0, mid_x1 = x0 + 0.39 * sx, x0 + 0.61 * sx
        bm = _find_band_y_z(g, side, mid_x0, mid_x1, y0 + 0.16 * sy, y0 + 0.66 * sy, max_var=1.5)
        if bm is not None:
            _louver_bay_z(
                m,
                g,
                side,
                mid_x0 + 0.6,
                mid_x1 - 0.6,
                bm[0] + 0.4,
                min(bm[1] - 0.4, bm[0] + 10.5),
                n_slats=4,
                frame_mat=GRAPHITE,
                slat_mat=STEEL,
                trim_mat=ALLOY,
                out=0.68,
            )
        # Basin rim dorsal thermal radiator grate (7777 / 8888 recessed shelf)
        rz0 = z0 + (0.28 if side < 0 else 0.61) * sz
        rz1 = z0 + (0.39 if side < 0 else 0.72) * sz
        _louver_bay_top(
            m,
            g,
            mid_x0 + 0.8,
            mid_x1 - 0.8,
            rz0,
            rz1,
            n_slats=4,
            frame_mat=GRAPHITE,
            slat_mat=COPPER,
            trim_mat=STEEL,
            out=0.58,
            slats_along_z=True,
        )

    # 5. Armored +X Front Bastion & Recessed Combat Emitter Embrasure
    bf_c = _find_band_y_x(g, +1, y0 + 0.18 * sy, y0 + 0.72 * sy, zm - 7.5, zm + 7.5, max_var=1.8)
    if bf_c is not None:
        fym = 0.5 * (bf_c[0] + bf_c[1])
        _emitter_housing_x(
            m,
            g,
            +1,
            fym,
            zm,
            ry=min(4.2, 0.40 * (bf_c[1] - bf_c[0])),
            rz=5.2,
            shroud_mat=PLATE,
            cheek_mat=SLATE,
            collar_mat=COPPER,
            core_mat=ENERGY,
        )
    for zv0, zv1 in ((0.14, 0.32), (0.68, 0.86)):
        # Front cheek bastion armor & targeting optic clusters
        bf_s = _find_band_y_x(
            g, +1, y0 + 0.14 * sy, y0 + 0.66 * sy, z0 + zv0 * sz, z0 + zv1 * sz, max_var=1.8
        )
        if bf_s is not None:
            by0, by1 = bf_s
            bm_y = 0.5 * (by0 + by1)
            _armor_panel_x(
                m,
                g,
                +1,
                by0 + 0.4,
                bm_y - 0.4,
                z0 + zv0 * sz,
                z0 + zv1 * sz,
                mat=PLATE,
                out=0.66,
                cut=0.7,
                bevel=0.12,
                max_var=1.8,
                label="glacis",
            )
            _optic_cluster_x(
                m,
                g,
                +1,
                min(by1 - 1.8, bm_y + 2.4),
                z0 + 0.5 * (zv0 + zv1) * sz,
                hy=1.6,
                hz=3.0,
                hood_mat=SLATE,
                lens_mat=OPTIC,
                accent_mat=IVORY,
            )
        # Dorsal front apron armor panels
        _sloped_panel_x(
            m,
            g,
            x0 + 0.78 * sx,
            x1 - 2.0,
            z0 + zv0 * sz,
            z0 + zv1 * sz,
            mat=PLATE,
            out=0.56,
            taper=0.7,
            bevel=0.12,
            max_z_var=1.8,
            label="apron",
        )

    # 6. Rear -X Reactor Bulkhead & Exhaust Stacks
    for zv0, zv1 in ((0.18, 0.38), (0.62, 0.82)):
        br = _find_band_y_x(
            g, -1, y0 + 0.18 * sy, y0 + 0.68 * sy, z0 + zv0 * sz, z0 + zv1 * sz, max_var=1.8
        )
        if br is not None and (br[1] - br[0]) >= 3.2:
            _louver_bay_x(
                m,
                g,
                -1,
                br[0] + 0.5,
                min(br[1] - 0.5, br[0] + 10.5),
                z0 + zv0 * sz,
                z0 + zv1 * sz,
                n_slats=4,
                frame_mat=GRAPHITE,
                slat_mat=STEEL,
                trim_mat=SLATE,
                out=0.66,
            )
    br_c = _find_band_y_x(g, -1, y0 + 0.22 * sy, y0 + 0.70 * sy, zm - 5.5, zm + 5.5, max_var=1.8)
    if br_c is not None:
        _armor_panel_x(
            m,
            g,
            -1,
            br_c[0] + 0.4,
            min(br_c[1] - 0.4, br_c[0] + 11.0),
            zm - 5.2,
            zm + 5.2,
            mat=SLATE,
            out=0.62,
            cut=0.75,
            bevel=0.10,
            max_var=1.8,
            label="bulkhead",
        )
        ex_c = g.edge(0, -1, 0.5 * (br_c[0] + br_c[1]), zm)
        if ex_c is not None:
            for dz_p in (-2.4, 2.4):
                _tube(
                    m,
                    COPPER,
                    (float(ex_c) - 0.72, br_c[0] + 1.2, zm + dz_p),
                    (float(ex_c) - 0.72, min(br_c[1] - 1.2, br_c[0] + 9.5), zm + dz_p),
                    radius=0.38,
                    sides=8,
                )


def _build_kupel_turret(m, g):
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    sx, sy, sz = float(x1 - x0), float(y1 - y0), float(z1 - z0)
    xm, ym, zm = 0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * (z0 + z1)
    _oct_ring_top(
        m,
        g,
        xm,
        zm,
        min(0.30 * sx, 0.30 * sz, 4.8),
        ring_mat=STEEL,
        inner_mat=COPPER,
        core_mat=ENERGY,
        cap_mat=CORE,
        lugs=4,
    )
    _emitter_housing_x(
        m,
        g,
        +1,
        ym,
        zm,
        ry=min(0.32 * sy, 3.6),
        rz=min(0.28 * sz, 4.0),
        shroud_mat=PLATE,
        cheek_mat=SLATE,
    )
    for side in (-1, 1):
        _armor_panel_z(
            m,
            g,
            side,
            x0 + 0.16 * sx,
            x0 + 0.80 * sx,
            y0 + 0.22 * sy,
            y0 + 0.76 * sy,
            mat=PLATE,
            out=0.58,
            cut=0.6,
            bevel=0.10,
        )
    _louver_bay_x(
        m,
        g,
        -1,
        y0 + 0.24 * sy,
        y0 + 0.74 * sy,
        z0 + 0.24 * sz,
        z0 + 0.76 * sz,
        n_slats=3,
        trim_mat=COPPER,
        out=0.60,
    )


# ---------------------------------------------------------------------------
# Unit 3: Crawler (Heavy Noncombat Industrial Excavator / Mobile Harvester)
# ---------------------------------------------------------------------------


def _build_crawler_hull(m, g):
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    sx, sy, sz = float(x1 - x0), float(y1 - y0), float(z1 - z0)
    zm = 0.5 * (z0 + z1)

    # 1. Twin Heavy Side Track Sponsons, Road-Wheel Hubs & Forward Fender Guards
    for side in (-1, 1):
        # Lower road-wheel / track bogie hubs along the main track span
        y_hub = y0 + 0.17 * sy
        for u_w in (0.11, 0.26, 0.41, 0.56, 0.70):
            xw = x0 + u_w * sx
            ew = g.edge(2, side, xw, y_hub)
            if ew is not None:
                if side > 0:
                    _cyl(
                        m,
                        RUBBER,
                        2,
                        float(ew) - 0.35,
                        float(ew) + 0.52,
                        xw,
                        y_hub,
                        0.0,
                        2.35,
                        sides=12,
                        bevel=0.08,
                        label="wheel",
                    )
                    _cyl(
                        m,
                        STEEL,
                        2,
                        float(ew) + 0.10,
                        float(ew) + 0.86,
                        xw,
                        y_hub,
                        0.0,
                        1.18,
                        sides=10,
                        bevel=0.07,
                        label="hub",
                    )
                else:
                    _cyl(
                        m,
                        RUBBER,
                        2,
                        float(ew) - 0.52,
                        float(ew) + 0.35,
                        xw,
                        y_hub,
                        0.0,
                        2.35,
                        sides=12,
                        bevel=0.08,
                        label="wheel",
                    )
                    _cyl(
                        m,
                        STEEL,
                        2,
                        float(ew) - 0.86,
                        float(ew) - 0.10,
                        xw,
                        y_hub,
                        0.0,
                        1.18,
                        sides=10,
                        bevel=0.07,
                        label="hub",
                    )

        # Three segmented track-skirt armor mudguards + orange industrial hazard stripe
        for u_a, u_b in ((0.05, 0.27), (0.30, 0.52), (0.55, 0.74)):
            ax0, ax1 = x0 + u_a * sx, x0 + u_b * sx
            bm = _find_band_y_z(g, side, ax0, ax1, y0 + 0.22 * sy, y0 + 0.46 * sy, max_var=1.4)
            if bm is not None:
                by0, by1 = bm
                _armor_panel_z(
                    m,
                    g,
                    side,
                    ax0 + 0.4,
                    ax1 - 0.4,
                    by0 + 0.2,
                    by1,
                    mat=PLATE,
                    out=0.62,
                    cut=0.55,
                    bevel=0.10,
                    max_var=1.5,
                    label="skirt",
                )
                _armor_panel_z(
                    m,
                    g,
                    side,
                    ax0 + 1.6,
                    ax1 - 1.6,
                    by0 + 0.4,
                    min(by1 - 0.3, by0 + 2.1),
                    mat=ORANGE,
                    out=0.84,
                    bevel=0.05,
                    max_var=1.5,
                    label="hazard",
                )

        # Forward elevated excavator fender & drive-sprocket guard (bbaa9 front arms)
        fx0, fx1 = x0 + 0.77 * sx, x0 + 0.95 * sx
        bf_f = _find_band_y_z(g, side, fx0, fx1, y0 + 0.26 * sy, y0 + 0.76 * sy, max_var=1.8)
        if bf_f is not None:
            _armor_panel_z(
                m,
                g,
                side,
                fx0 + 0.8,
                fx1 - 0.8,
                bf_f[0] + 0.4,
                min(bf_f[1] - 0.4, bf_f[0] + 10.0),
                mat=SLATE,
                out=0.64,
                cut=0.8,
                bevel=0.12,
                max_var=1.8,
                label="fender",
            )
            _armor_panel_z(
                m,
                g,
                side,
                fx1 - 5.5,
                fx1 - 1.2,
                bf_f[0] + 1.0,
                min(bf_f[1] - 0.8, bf_f[0] + 6.5),
                mat=ORANGE,
                out=0.88,
                bevel=0.06,
                max_var=1.8,
                label="hazard",
            )
        # Forward fender sloped dorsal cowl
        fz0 = z0 + (0.02 if side < 0 else 0.84) * sz
        fz1 = z0 + (0.16 if side < 0 else 0.98) * sz
        _sloped_panel_x(
            m,
            g,
            fx0,
            fx1 - 0.5,
            fz0,
            fz1,
            mat=PLATE,
            out=0.58,
            taper=0.9,
            bevel=0.12,
            max_z_var=2.0,
            label="fender",
        )

        # Side catwalk tread grates on the lower outer track shelf (r0 / r9)
        sz_sh0 = z0 + (0.02 if side < 0 else 0.91) * sz
        sz_sh1 = z0 + (0.09 if side < 0 else 0.98) * sz
        for u_c0, u_c1 in ((0.10, 0.36), (0.42, 0.68)):
            _armor_panel_top(
                m,
                g,
                x0 + u_c0 * sx,
                x0 + u_c1 * sx,
                sz_sh0,
                sz_sh1,
                mat=GRAPHITE,
                out=0.46,
                bevel=0.08,
                max_var=1.6,
                label="catwalk",
            )

        # Upper main hull flank louvers above the tracks (r1 / r8 tall wall!)
        ux0, ux1 = x0 + 0.16 * sx, x0 + 0.68 * sx
        bu = _find_band_y_z(g, side, ux0, ux1, y0 + 0.56 * sy, y0 + 0.88 * sy, max_var=1.6)
        if bu is not None and (bu[1] - bu[0]) >= 3.2:
            _louver_bay_z(
                m,
                g,
                side,
                x0 + 0.22 * sx,
                x0 + 0.44 * sx,
                bu[0] + 0.3,
                min(bu[1] - 0.3, bu[0] + 8.5),
                n_slats=3,
                frame_mat=GRAPHITE,
                slat_mat=STEEL,
                trim_mat=ALLOY,
                out=0.64,
            )
            _armor_panel_z(
                m,
                g,
                side,
                x0 + 0.48 * sx,
                x0 + 0.68 * sx,
                bu[0] + 0.3,
                min(bu[1] - 0.3, bu[0] + 8.5),
                mat=IVORY,
                out=0.58,
                cut=0.5,
                bevel=0.10,
                max_var=1.6,
                label="hull",
            )

    # 2. Rear Dorsal Processor Deck & Dust-Baffled Intake Louvers (rear ffee bay)
    rx0, rx1 = x0 + 0.14 * sx, x0 + 0.41 * sx
    for zv0, zv1 in ((0.24, 0.45), (0.55, 0.76)):
        _louver_bay_top(
            m,
            g,
            rx0 + 1.5,
            rx1 - 1.5,
            z0 + zv0 * sz,
            z0 + zv1 * sz,
            n_slats=5,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            trim_mat=ALLOY,
            out=0.66,
            slats_along_z=True,
        )
    # Central longitudinal copper thermal pipes & clamps between rear louver banks
    for dz_p in (-2.0, 2.0):
        yp0 = g.top(rx0 + 2.0, zm + dz_p)
        yp1 = g.top(rx1 - 2.0, zm + dz_p)
        if yp0 is not None and yp1 is not None and abs(float(yp1) - float(yp0)) <= 1.2:
            ym_p = max(float(yp0), float(yp1)) + 0.48
            _tube(
                m,
                COPPER,
                (rx0 + 1.2, ym_p, zm + dz_p),
                (rx1 - 1.2, ym_p, zm + dz_p),
                radius=0.45,
                sides=8,
            )
    for u_cl in (0.19, 0.28, 0.36):
        xc = x0 + u_cl * sx
        _armor_panel_top(
            m,
            g,
            xc - 1.1,
            xc + 1.1,
            zm - 3.6,
            zm + 3.6,
            mat=STEEL,
            out=0.88,
            bevel=0.06,
            max_var=1.4,
            label="clamp",
        )
    # Outer rear deck IVORY inspection hatches (r1..r2 & r7..r8 ledges)
    for zv0, zv1 in ((0.11, 0.21), (0.79, 0.89)):
        for u_h0, u_h1 in ((0.14, 0.28), (0.31, 0.43)):
            _armor_panel_top(
                m,
                g,
                x0 + u_h0 * sx,
                x0 + u_h1 * sx,
                z0 + zv0 * sz,
                z0 + zv1 * sz,
                mat=IVORY,
                out=0.54,
                cut=0.5,
                bevel=0.09,
                max_var=1.6,
                label="hatch",
            )

    # 3. Mid-Deck Transverse Service Channel & Safety Handrails
    mx0, mx1 = x0 + 0.44 * sx, x0 + 0.51 * sx
    for zv0, zv1 in ((0.18, 0.44), (0.56, 0.82)):
        _armor_panel_top(
            m,
            g,
            mx0,
            mx1,
            z0 + zv0 * sz,
            z0 + zv1 * sz,
            mat=GRAPHITE,
            out=0.42,
            bevel=0.06,
            max_var=1.8,
            label="walkway",
        )
    ym_w = g.top(0.5 * (mx0 + mx1), zm)
    if ym_w is not None:
        yw = float(ym_w)
        if (
            g.top(mx0 + 0.5, z0 + 0.22 * sz) is not None
            and g.top(mx0 + 0.5, z0 + 0.78 * sz) is not None
        ):
            _tube(
                m,
                STEEL,
                (mx0 + 0.6, yw + 0.82, z0 + 0.22 * sz),
                (mx0 + 0.6, yw + 0.82, z0 + 0.78 * sz),
                radius=0.22,
                sides=8,
            )
            _tube(
                m,
                STEEL,
                (mx1 - 0.6, yw + 0.82, z0 + 0.22 * sz),
                (mx1 - 0.6, yw + 0.82, z0 + 0.78 * sz),
                radius=0.22,
                sides=8,
            )

    # 4. Forward Cab / Ore-Separator Crown & Survey Suite (front ffee bay)
    cx0, cx1 = x0 + 0.54 * sx, x0 + 0.74 * sx
    cpk = _find_peak_top(g, cx0, cx1, zm - 14.0, zm + 14.0, nx=10, nz=10)
    if cpk is not None:
        cpx, _cpz, cpy, _ = cpk
        # Armored roof canopy & outer cheek fairings
        _armor_panel_top(
            m,
            g,
            cx0 + 2.0,
            cx1 - 2.0,
            zm - 13.0,
            zm + 13.0,
            mat=PLATE,
            out=0.58,
            cut=1.2,
            bevel=0.14,
            max_var=2.0,
            label="cab",
        )
        _armor_panel_top(
            m,
            g,
            cx0 + 5.0,
            cx1 - 4.0,
            zm - 8.5,
            zm + 8.5,
            mat=SLATE,
            out=0.82,
            cut=0.9,
            bevel=0.10,
            max_var=2.0,
            label="cab",
        )
        # Industrial survey lidar drum + twin orange safety beacons on cab roof
        _cyl(
            m,
            IVORY,
            1,
            cpy - 0.2,
            cpy + 0.52,
            cpx - 2.0,
            0.0,
            zm,
            2.8,
            sides=12,
            bevel=0.08,
            label="sensor",
        )
        _cyl(
            m,
            OPTIC,
            1,
            cpy + 0.35,
            cpy + 0.96,
            cpx - 2.0,
            0.0,
            zm,
            1.8,
            sides=12,
            bevel=0.06,
            label="lidar",
        )
        for dz_b in (-10.2, 10.2):
            yb = g.top(cx1 - 4.5, zm + dz_b)
            if yb is not None:
                _cyl(
                    m,
                    GRAPHITE,
                    1,
                    float(yb) - 0.3,
                    float(yb) + 0.45,
                    cx1 - 4.5,
                    0.0,
                    zm + dz_b,
                    1.1,
                    sides=10,
                    bevel=0.05,
                    label="beacon",
                )
                _cyl(
                    m,
                    ORANGE,
                    1,
                    float(yb) + 0.35,
                    float(yb) + 1.02,
                    cx1 - 4.5,
                    0.0,
                    zm + dz_b,
                    0.72,
                    sides=10,
                    bevel=0.05,
                    label="beacon",
                )

        # Forward-facing panoramic GLASS cab windshield on front step of cab crown
        fx_cab = _local_edge_x(g, cpx + 4.0, cpy - 3.5, zm, +1, max_step=24, air_clear=2)
        if fx_cab is not None:
            _box(
                m,
                GRAPHITE,
                (fx_cab - 0.45, cpy - 5.6, zm - 10.5),
                (fx_cab + 0.42, cpy - 1.2, zm + 10.5),
                bevel=0.06,
                label="canopy",
            )
            _box(
                m,
                GLASS,
                (fx_cab - 0.15, cpy - 5.0, zm - 9.6),
                (fx_cab + 0.68, cpy - 1.8, zm + 9.6),
                bevel=0.05,
                label="canopy",
            )
            _box(
                m,
                PLATE,
                (fx_cab - 0.45, cpy - 1.6, zm - 11.2),
                (fx_cab + 0.96, cpy - 0.4, zm + 11.2),
                bevel=0.08,
                label="visor",
            )
            for dz_m in (-4.8, 0.0, 4.8):
                _box(
                    m,
                    STEEL,
                    (fx_cab + 0.15, cpy - 5.2, zm + dz_m - 0.32),
                    (fx_cab + 0.80, cpy - 1.5, zm + dz_m + 0.32),
                    bevel=0.03,
                    label="mullion",
                )
            _box(
                m,
                DISPLAY,
                (fx_cab + 0.10, cpy - 5.3, zm - 3.6),
                (fx_cab + 0.74, cpy - 4.4, zm + 3.6),
                bevel=0.02,
                label="display",
            )

        # Exterior steel roll-cage brush-guard bars flanking the cab roof
        for side in (-1, 1):
            z_rc = zm + side * 12.2
            y_r0 = g.top(cx0 + 3.0, z_rc)
            y_r1 = g.top(cx1 - 2.5, z_rc)
            if y_r0 is not None and y_r1 is not None:
                _tube(
                    m,
                    STEEL,
                    (cx0 + 3.0, float(y_r0) + 0.78, z_rc),
                    (cx1 - 2.5, float(y_r1) + 0.78, z_rc),
                    radius=0.34,
                    sides=8,
                )

    # 5. Forward +X Conveyor Gantry, Ripper Wear-Teeth & Floodlight Mandibles
    # Central ore-conveyor bridge (r4..r5, x ~ 0.76..0.96)
    gx0, gx1 = x0 + 0.76 * sx, x0 + 0.95 * sx
    for side in (-1, 1):
        _sloped_panel_x(
            m,
            g,
            gx0,
            gx1,
            zm + side * 5.2 - 1.3,
            zm + side * 5.2 + 1.3,
            mat=GRAPHITE,
            out=0.64,
            taper=0.5,
            bevel=0.08,
            max_z_var=1.6,
            label="gantry",
        )
    for u_r in (0.79, 0.84, 0.89, 0.94):
        xr = x0 + u_r * sx
        yr = g.top(xr, zm)
        if yr is not None and g.top(xr, zm - 3.5) is not None and g.top(xr, zm + 3.5) is not None:
            _cyl(
                m,
                RUBBER,
                2,
                zm - 4.0,
                zm + 4.0,
                xr,
                float(yr) + 0.25,
                0.0,
                0.72,
                sides=10,
                bevel=0.06,
                label="roller",
            )

    # Central +X heavy industrial excavation cutter / ripper teeth
    bf_nose = _find_band_y_x(g, +1, y0 + 0.15 * sy, y0 + 0.78 * sy, zm - 8.0, zm + 8.0, max_var=2.0)
    if bf_nose is not None:
        ny0, ny1 = bf_nose
        _armor_panel_x(
            m,
            g,
            +1,
            max(ny0, ny1 - 4.2),
            ny1,
            zm - 8.5,
            zm + 8.5,
            mat=IVORY,
            out=0.62,
            cut=0.6,
            bevel=0.10,
            max_var=2.0,
            label="brow",
        )
        # Four heavy steel ripper teeth along the lower front cutter face
        for dz_t in (-6.0, -2.0, 2.0, 6.0):
            ex_t = g.edge(0, +1, ny0 + 2.5, zm + dz_t)
            if ex_t is not None:
                _box(
                    m,
                    STEEL,
                    (float(ex_t) - 0.50, ny0 + 0.4, zm + dz_t - 1.15),
                    (float(ex_t) + 0.98, min(ny1 - 2.0, ny0 + 6.8), zm + dz_t + 1.15),
                    bevel=0.12,
                    cut=0.35,
                    axis=2,
                    label="tooth",
                )
                _box(
                    m,
                    ALLOY,
                    (float(ex_t) - 0.20, ny0 + 1.2, zm + dz_t - 0.55),
                    (float(ex_t) + 1.08, min(ny1 - 2.6, ny0 + 5.6), zm + dz_t + 0.55),
                    bevel=0.08,
                    label="tooth",
                )

    # Port & starboard forward mandible heads (cc/ee, respecting the open .. bay gaps!)
    for zv0, zv1 in ((0.18, 0.30), (0.70, 0.82)):
        bf_m = _find_band_y_x(
            g, +1, y0 + 0.16 * sy, y0 + 0.74 * sy, z0 + zv0 * sz, z0 + zv1 * sz, max_var=2.0
        )
        if bf_m is not None:
            my0, my1 = bf_m
            mm_y = 0.5 * (my0 + my1)
            # Heavy wear-shoe guard + recessed work floodlight pod
            _armor_panel_x(
                m,
                g,
                +1,
                my0 + 0.3,
                mm_y - 0.4,
                z0 + zv0 * sz,
                z0 + zv1 * sz,
                mat=STEEL,
                out=0.72,
                cut=0.5,
                bevel=0.10,
                max_var=2.0,
                label="blade",
            )
            _optic_cluster_x(
                m,
                g,
                +1,
                min(my1 - 1.8, mm_y + 2.2),
                z0 + 0.5 * (zv0 + zv1) * sz,
                hy=1.5,
                hz=2.8,
                hood_mat=ORANGE,
                lens_mat=GLASS,
                accent_mat=GRAPHITE,
            )

    # 6. Rear -X Engine Bulkhead, Radiator Grilles & Vertical Exhaust Silencers
    for zv0, zv1 in ((0.18, 0.43), (0.57, 0.82)):
        br = _find_band_y_x(
            g, -1, y0 + 0.22 * sy, y0 + 0.74 * sy, z0 + zv0 * sz, z0 + zv1 * sz, max_var=1.8
        )
        if br is not None and (br[1] - br[0]) >= 3.5:
            _louver_bay_x(
                m,
                g,
                -1,
                br[0] + 0.5,
                min(br[1] - 0.5, br[0] + 12.0),
                z0 + zv0 * sz,
                z0 + zv1 * sz,
                n_slats=4,
                frame_mat=GRAPHITE,
                slat_mat=STEEL,
                trim_mat=SLATE,
                out=0.68,
            )
        # Rear lower heavy rubber docking bumper
        br_lo = _find_band_y_x(
            g, -1, y0 + 0.06 * sy, y0 + 0.22 * sy, z0 + zv0 * sz, z0 + zv1 * sz, max_var=1.8
        )
        if br_lo is not None:
            _armor_panel_x(
                m,
                g,
                -1,
                br_lo[0] + 0.2,
                min(br_lo[1], br_lo[0] + 4.0),
                z0 + (zv0 + 0.02) * sz,
                z0 + (zv1 - 0.02) * sz,
                mat=RUBBER,
                out=0.78,
                bevel=0.10,
                max_var=1.8,
                label="bumper",
            )

    # Twin vertical exhaust silencer stacks on the rear bulkhead shoulders
    for dz_ex in (-6.5, 6.5):
        ex_r = g.edge(0, -1, y0 + 0.52 * sy, zm + dz_ex)
        if ex_r is not None:
            xe = float(ex_r) - 0.52
            _cyl(
                m,
                STEEL,
                1,
                y0 + 0.24 * sy,
                y0 + 0.78 * sy,
                xe,
                0.0,
                zm + dz_ex,
                0.92,
                sides=10,
                bevel=0.06,
                label="exhaust",
            )
            _cyl(
                m,
                GRAPHITE,
                1,
                y0 + 0.34 * sy,
                y0 + 0.42 * sy,
                xe,
                0.0,
                zm + dz_ex,
                1.08,
                sides=10,
                bevel=0.04,
                label="clamp",
            )
            _cyl(
                m,
                GRAPHITE,
                1,
                y0 + 0.62 * sy,
                y0 + 0.70 * sy,
                xe,
                0.0,
                zm + dz_ex,
                1.08,
                sides=10,
                bevel=0.04,
                label="clamp",
            )
            _cyl(
                m,
                ALLOY,
                1,
                y0 + 0.76 * sy,
                y0 + 0.82 * sy,
                xe,
                0.0,
                zm + dz_ex,
                1.04,
                sides=10,
                bevel=0.04,
                label="exhaust",
            )


def _build_crawler_turret(m, g):
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    sx, sy, sz = float(x1 - x0), float(y1 - y0), float(z1 - z0)
    _xm, ym, zm = 0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * (z0 + z1)
    # Industrial upper excavator crane / operator housing (noncombat)
    _armor_panel_top(
        m,
        g,
        x0 + 0.16 * sx,
        x0 + 0.82 * sx,
        z0 + 0.18 * sz,
        z0 + 0.82 * sz,
        mat=PLATE,
        out=0.56,
        cut=0.7,
        bevel=0.10,
    )
    _louver_bay_top(
        m,
        g,
        x0 + 0.20 * sx,
        x0 + 0.50 * sx,
        z0 + 0.26 * sz,
        z0 + 0.74 * sz,
        n_slats=3,
        trim_mat=ALLOY,
        out=0.62,
    )
    _optic_cluster_x(
        m,
        g,
        +1,
        ym,
        zm,
        hy=min(0.28 * sy, 2.6),
        hz=min(0.32 * sz, 4.0),
        hood_mat=ORANGE,
        lens_mat=GLASS,
        accent_mat=IVORY,
    )
    for side in (-1, 1):
        _armor_panel_z(
            m,
            g,
            side,
            x0 + 0.16 * sx,
            x0 + 0.80 * sx,
            y0 + 0.22 * sy,
            y0 + 0.74 * sy,
            mat=SLATE,
            out=0.56,
            cut=0.5,
            bevel=0.08,
        )
    _louver_bay_x(
        m,
        g,
        -1,
        y0 + 0.24 * sy,
        y0 + 0.74 * sy,
        z0 + 0.24 * sz,
        z0 + 0.76 * sz,
        n_slats=3,
        trim_mat=ORANGE,
        out=0.60,
    )


# ---------------------------------------------------------------------------
# Unit 4: SkobaDrone (Noncombat U-Clamp Autonomous Service & Repair Drone)
# ---------------------------------------------------------------------------


def _build_skoba_hull(m, g):
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    sx, sy, sz = float(x1 - x0), float(y1 - y0), float(z1 - z0)
    ym, zm = 0.5 * (y0 + y1), 0.5 * (z0 + z1)

    # 1. Forward Central Avionics & Utility Pod (x ~ 0.84..1.00, z ~ 0.40..0.60)
    px0, px1 = x0 + 0.85 * sx, x1 - 1.2
    pz0, pz1 = zm - 5.2, zm + 5.2
    top_pod = _armor_panel_top(
        m, g, px0, px1, pz0, pz1, mat=PLATE, out=0.46, cut=1.1, bevel=0.10, max_var=1.4, label="pod"
    )
    if top_pod is not None:
        _armor_panel_top(
            m,
            g,
            px0 + 3.0,
            px1 - 2.0,
            zm - 3.4,
            zm + 3.4,
            mat=IVORY,
            out=0.72,
            cut=0.7,
            bevel=0.08,
            max_var=1.4,
            label="pod",
        )
        y_p = g.top(0.5 * (px0 + px1), zm)
        if y_p is not None:
            yp = float(y_p)
            _box(
                m,
                DISPLAY,
                (px0 + 4.8, yp + 0.30, zm - 2.4),
                (px0 + 8.6, yp + 0.86, zm + 2.4),
                bevel=0.04,
                label="display",
            )
            _cyl(
                m,
                ORANGE,
                1,
                yp + 0.40,
                yp + 0.96,
                px1 - 3.6,
                0.0,
                zm,
                0.85,
                sides=10,
                bevel=0.05,
                label="beacon",
            )

    # Forward +X optical inspection & alignment array
    _optic_cluster_x(
        m,
        g,
        +1,
        ym,
        zm,
        hy=min(3.2, 0.32 * sy),
        hz=4.4,
        hood_mat=SLATE,
        lens_mat=OPTIC,
        accent_mat=ORANGE,
    )

    # Inward -X U-bay docking & inductive service interface (facing into open bay!)
    ex_in = _local_edge_x(g, x1 - 4.0, ym, zm, -1, max_step=30, air_clear=3)
    if ex_in is not None:
        _box(
            m,
            GRAPHITE,
            (ex_in - 0.36, ym - 3.2, zm - 4.2),
            (ex_in + 0.42, ym + 3.2, zm + 4.2),
            bevel=0.06,
            label="dock",
        )
        _cyl(
            m,
            COPPER,
            0,
            ex_in - 0.72,
            ex_in + 0.12,
            0.0,
            ym,
            zm,
            2.35,
            sides=12,
            bevel=0.07,
            label="coil",
        )
        _cyl(
            m,
            STEEL,
            0,
            ex_in - 0.92,
            ex_in - 0.25,
            0.0,
            ym,
            zm,
            1.05,
            sides=10,
            bevel=0.05,
            label="probe",
        )
        for dz_b in (-3.2, 3.2):
            _box(
                m,
                RUBBER,
                (ex_in - 0.68, ym - 2.1, zm + dz_b - 0.75),
                (ex_in + 0.10, ym + 2.1, zm + dz_b + 0.75),
                bevel=0.06,
                label="bumper",
            )

    # 2. Front Cross-Bridge Spine (connecting central pod to port & starboard booms)
    for side in (-1, 1):
        bz0 = zm + side * 6.0 if side > 0 else z0 + 0.21 * sz
        bz1 = z0 + 0.79 * sz if side > 0 else zm - 6.0
        if bz1 - bz0 > 3.0:
            _bx0, _bx1 = x1 - 6.8, x1 - 0.9
            _armor_panel_x(
                m,
                g,
                +1,
                ym - 3.2,
                ym + 3.2,
                bz0 + 0.4,
                bz1 - 0.4,
                mat=PLATE,
                out=0.58,
                cut=0.4,
                bevel=0.08,
                max_var=1.6,
                label="bridge",
            )
            _armor_panel_x(
                m,
                g,
                +1,
                ym - 1.4,
                ym + 1.4,
                bz0 + 1.6,
                bz1 - 1.6,
                mat=ORANGE,
                out=0.80,
                bevel=0.05,
                max_var=1.6,
                label="bumper",
            )
            # Dorsal copper power-bus conduit along the front bridge
            yb0 = g.top(x1 - 3.5, bz0 + 1.0)
            yb1 = g.top(x1 - 3.5, bz1 - 1.0)
            if yb0 is not None and yb1 is not None and abs(float(yb1) - float(yb0)) <= 1.2:
                yb = max(float(yb0), float(yb1))
                _tube(
                    m,
                    COPPER,
                    (x1 - 3.6, yb + 0.44, bz0 + 0.6),
                    (x1 - 3.6, yb + 0.44, bz1 - 0.6),
                    radius=0.38,
                    sides=8,
                )
                _box(
                    m,
                    STEEL,
                    (x1 - 5.2, yb - 0.30, 0.5 * (bz0 + bz1) - 1.6),
                    (x1 - 2.0, yb + 0.78, 0.5 * (bz0 + bz1) + 1.6),
                    bevel=0.06,
                    label="clamp",
                )

    # 3. Twin Long Parallel Clamp Booms (port z ~ 0..12, starboard z ~ 50..62)
    for side, zv0, zv1 in ((-1, 0.02, 0.18), (1, 0.82, 0.98)):
        bz0, bz1 = z0 + zv0 * sz, z0 + zv1 * sz
        bzm = 0.5 * (bz0 + bz1)

        # Three cleanly spaced dorsal service cowls along each boom
        # Rear: Ivory battery pack cowl + display telemetry bar + latch rib
        _armor_panel_top(
            m,
            g,
            x0 + 0.08 * sx,
            x0 + 0.31 * sx,
            bz0 + 0.5,
            bz1 - 0.5,
            mat=IVORY,
            out=0.48,
            cut=0.7,
            bevel=0.09,
            max_var=1.4,
            label="battery",
        )
        _armor_panel_top(
            m,
            g,
            x0 + 0.13 * sx,
            x0 + 0.25 * sx,
            bzm - 1.4,
            bzm + 1.4,
            mat=DISPLAY,
            out=0.72,
            bevel=0.04,
            max_var=1.4,
            label="display",
        )
        _armor_panel_top(
            m,
            g,
            x0 + 0.27 * sx,
            x0 + 0.295 * sx,
            bz0 + 0.8,
            bz1 - 0.8,
            mat=GRAPHITE,
            out=0.76,
            bevel=0.05,
            max_var=1.4,
            label="latch",
        )

        # Mid: Team PLATE cowl + real micro-louver bay
        _armor_panel_top(
            m,
            g,
            x0 + 0.36 * sx,
            x0 + 0.63 * sx,
            bz0 + 0.4,
            bz1 - 0.4,
            mat=PLATE,
            out=0.46,
            cut=0.8,
            bevel=0.09,
            max_var=1.4,
            label="boom",
        )
        _louver_bay_top(
            m,
            g,
            x0 + 0.41 * sx,
            x0 + 0.58 * sx,
            bz0 + 1.5,
            bz1 - 1.5,
            n_slats=3,
            frame_mat=GRAPHITE,
            slat_mat=STEEL,
            trim_mat=ALLOY,
            out=0.78,
            slats_along_z=True,
        )

        # Front: Team PLATE forward fairing + orange service stripe
        _armor_panel_top(
            m,
            g,
            x0 + 0.68 * sx,
            x0 + 0.92 * sx,
            bz0 + 0.5,
            bz1 - 0.5,
            mat=PLATE,
            out=0.50,
            cut=0.75,
            bevel=0.09,
            max_var=1.4,
            label="boom",
        )
        _armor_panel_top(
            m,
            g,
            x0 + 0.78 * sx,
            x0 + 0.86 * sx,
            bz0 + 1.0,
            bz1 - 1.0,
            mat=ORANGE,
            out=0.76,
            bevel=0.05,
            max_var=1.4,
            label="stripe",
        )

        # Outer lateral rub-rail + front & rear vectoring micro-thruster pods
        _armor_panel_z(
            m,
            g,
            side,
            x0 + 0.26 * sx,
            x0 + 0.74 * sx,
            ym - 1.5,
            ym + 1.5,
            mat=SLATE,
            out=0.46,
            cut=0.4,
            bevel=0.06,
            max_var=1.4,
            label="rail",
        )
        for u_th in (0.15, 0.82):
            xt = x0 + u_th * sx
            et = g.edge(2, side, xt, ym)
            if et is not None:
                if side > 0:
                    _box(
                        m,
                        GRAPHITE,
                        (xt - 4.2, ym - 2.6, float(et) - 0.35),
                        (xt + 4.2, ym + 2.6, float(et) + 0.48),
                        bevel=0.08,
                        cut=0.6,
                        axis=2,
                        label="thruster",
                    )
                    _cyl(
                        m,
                        COPPER,
                        2,
                        float(et) + 0.12,
                        float(et) + 0.76,
                        xt,
                        ym,
                        0.0,
                        1.65,
                        sides=10,
                        bevel=0.06,
                        label="thruster",
                    )
                    _cyl(
                        m,
                        STEEL,
                        2,
                        float(et) + 0.42,
                        float(et) + 0.96,
                        xt,
                        ym,
                        0.0,
                        1.05,
                        sides=10,
                        bevel=0.05,
                        label="nozzle",
                    )
                else:
                    _box(
                        m,
                        GRAPHITE,
                        (xt - 4.2, ym - 2.6, float(et) - 0.48),
                        (xt + 4.2, ym + 2.6, float(et) + 0.35),
                        bevel=0.08,
                        cut=0.6,
                        axis=2,
                        label="thruster",
                    )
                    _cyl(
                        m,
                        COPPER,
                        2,
                        float(et) - 0.76,
                        float(et) - 0.12,
                        xt,
                        ym,
                        0.0,
                        1.65,
                        sides=10,
                        bevel=0.06,
                        label="thruster",
                    )
                    _cyl(
                        m,
                        STEEL,
                        2,
                        float(et) - 0.96,
                        float(et) - 0.42,
                        xt,
                        ym,
                        0.0,
                        1.05,
                        sides=10,
                        bevel=0.05,
                        label="nozzle",
                    )

        # Inner U-bay linear clamp guide rail & 3 inductive magnetic clamp shoes
        in_dir = -side
        ez_in = _local_edge_z(g, x0 + 0.50 * sx, ym, bzm, in_dir, max_step=14, air_clear=4)
        if ez_in is not None:
            # Verify rail endpoints also align with the inner boom wall
            ez_a = _local_edge_z(g, x0 + 0.16 * sx, ym, bzm, in_dir, max_step=14, air_clear=4)
            ez_b = _local_edge_z(g, x0 + 0.80 * sx, ym, bzm, in_dir, max_step=14, air_clear=4)
            if (
                ez_a is not None
                and ez_b is not None
                and abs(ez_a - ez_in) <= 1.2
                and abs(ez_b - ez_in) <= 1.2
            ):
                za = ez_in - 0.35 if in_dir > 0 else ez_in - 0.52
                zb = ez_in + 0.52 if in_dir > 0 else ez_in + 0.35
                _box(
                    m,
                    STEEL,
                    (x0 + 0.14 * sx, ym - 1.1, za),
                    (x0 + 0.82 * sx, ym + 1.1, zb),
                    bevel=0.05,
                    label="clamp_rail",
                )
                for u_cl in (0.22, 0.50, 0.76):
                    xc = x0 + u_cl * sx
                    ezc = _local_edge_z(g, xc, ym, bzm, in_dir, max_step=14, air_clear=4)
                    if ezc is not None:
                        if in_dir > 0:
                            _box(
                                m,
                                COPPER,
                                (xc - 3.2, ym - 2.3, ezc - 0.30),
                                (xc + 3.2, ym + 2.3, ezc + 0.68),
                                bevel=0.06,
                                label="clamp",
                            )
                            _box(
                                m,
                                RUBBER,
                                (xc - 2.2, ym - 1.6, ezc + 0.45),
                                (xc + 2.2, ym + 1.6, ezc + 0.94),
                                bevel=0.06,
                                label="pad",
                            )
                        else:
                            _box(
                                m,
                                COPPER,
                                (xc - 3.2, ym - 2.3, ezc - 0.68),
                                (xc + 3.2, ym + 2.3, ezc + 0.30),
                                bevel=0.06,
                                label="clamp",
                            )
                            _box(
                                m,
                                RUBBER,
                                (xc - 2.2, ym - 1.6, ezc - 0.94),
                                (xc + 2.2, ym + 1.6, ezc - 0.45),
                                bevel=0.06,
                                label="pad",
                            )

        # Rear -X boom tail thruster shroud & navigation pip
        er_x = g.edge(0, -1, ym, bzm)
        if er_x is not None:
            xr = float(er_x)
            _box(
                m,
                GRAPHITE,
                (xr - 0.54, ym - 2.8, bz0 + 1.2),
                (xr + 0.40, ym + 2.8, bz1 - 1.2),
                bevel=0.08,
                label="tail",
            )
            _cyl(
                m,
                STEEL,
                0,
                xr - 0.88,
                xr - 0.15,
                0.0,
                ym,
                bzm,
                1.65,
                sides=10,
                bevel=0.06,
                label="nozzle",
            )
            _box(
                m,
                ORANGE,
                (xr - 0.72, ym + 1.5, bzm - 1.2),
                (xr + 0.10, ym + 2.4, bzm + 1.2),
                bevel=0.04,
                label="beacon",
            )

        # Underside ventral landing skid runner (anchored cleanly via g.edge(1, -1, ...))
        bot_info = _bot_patch(g, x0 + 0.14 * sx, x0 + 0.84 * sx, bzm - 2.2, bzm + 2.2)
        if bot_info is not None and (bot_info[2] - bot_info[0]) <= 1.4:
            yb_min = bot_info[0]
            _box(
                m,
                RUBBER,
                (x0 + 0.16 * sx, yb_min - 0.78, bzm - 1.4),
                (x0 + 0.82 * sx, yb_min + 0.35, bzm + 1.4),
                bevel=0.07,
                label="skid",
            )


def _build_skoba_turret(m, g):
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    sx, sy, sz = float(x1 - x0), float(y1 - y0), float(z1 - z0)
    ym, zm = 0.5 * (y0 + y1), 0.5 * (z0 + z1)
    _armor_panel_top(
        m,
        g,
        x0 + 0.14 * sx,
        x0 + 0.86 * sx,
        z0 + 0.16 * sz,
        z0 + 0.84 * sz,
        mat=IVORY,
        out=0.45,
        cut=0.5,
        bevel=0.08,
    )
    _optic_cluster_x(
        m,
        g,
        +1,
        ym,
        zm,
        hy=min(0.32 * sy, 2.2),
        hz=min(0.32 * sz, 2.8),
        hood_mat=PLATE,
        lens_mat=OPTIC,
        accent_mat=ORANGE,
    )
    for side in (-1, 1):
        _armor_panel_z(
            m,
            g,
            side,
            x0 + 0.20 * sx,
            x0 + 0.78 * sx,
            y0 + 0.22 * sy,
            y0 + 0.78 * sy,
            mat=SLATE,
            out=0.42,
            bevel=0.06,
        )


# ---------------------------------------------------------------------------
# Adaptive moving segment builder (legs, arms, scoops, clamps, rotors, etc.)
# ---------------------------------------------------------------------------


def _build_moving_segment(m, kind, g):
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    sx, sy, sz = float(x1 - x0), float(y1 - y0), float(z1 - z0)
    if sx < 1.2 or sy < 1.2 or sz < 1.2:
        return
    xm, ym, zm = 0.5 * (x0 + x1), 0.5 * (y0 + y1), 0.5 * (z0 + z1)
    combat = kind in ("PryahaT4", "KupelT4")
    accent = ENERGY if combat else (ORANGE if kind == "Crawler" else COPPER)
    trim = COPPER if combat else (STEEL if kind == "Crawler" else IVORY)
    secondary = SLATE if kind != "SkobaDrone" else IVORY
    out_s = min(0.56, 0.22 * min(sx, sy, sz))
    out_s = max(0.24, out_s)

    if sx >= 1.45 * max(sy, sz):
        # Elongated along X: boom, arm, emitter rail, clamp jaw
        _armor_panel_top(
            m,
            g,
            x0 + 0.12 * sx,
            x0 + 0.86 * sx,
            z0 + 0.16 * sz,
            z0 + 0.84 * sz,
            mat=PLATE,
            out=out_s,
            cut=0.35,
            bevel=0.08,
        )
        for side in (-1, 1):
            _armor_panel_z(
                m,
                g,
                side,
                x0 + 0.18 * sx,
                x0 + 0.76 * sx,
                y0 + 0.22 * sy,
                y0 + 0.78 * sy,
                mat=secondary,
                out=out_s,
                bevel=0.06,
            )
        if combat:
            _emitter_housing_x(
                m,
                g,
                +1,
                ym,
                zm,
                ry=min(0.34 * sy, 2.2),
                rz=min(0.34 * sz, 2.2),
                shroud_mat=PLATE,
                cheek_mat=SLATE,
            )
        else:
            _armor_panel_x(
                m,
                g,
                +1,
                y0 + 0.18 * sy,
                y0 + 0.82 * sy,
                z0 + 0.18 * sz,
                z0 + 0.82 * sz,
                mat=trim,
                out=out_s * 1.15,
                bevel=0.08,
            )
            _armor_panel_x(
                m,
                g,
                -1,
                y0 + 0.22 * sy,
                y0 + 0.78 * sy,
                z0 + 0.22 * sz,
                z0 + 0.78 * sz,
                mat=GRAPHITE,
                out=out_s,
                bevel=0.06,
            )
        # Pivot collar near rear -X
        ex_p = g.top(x0 + 0.20 * sx, zm)
        if ex_p is not None:
            _box(
                m,
                accent,
                (x0 + 0.16 * sx, float(ex_p) - 0.25, z0 + 0.24 * sz),
                (x0 + 0.28 * sx, float(ex_p) + min(0.82, out_s + 0.28), z0 + 0.76 * sz),
                bevel=0.05,
            )

    elif sy >= 1.35 * max(sx, sz):
        # Tall along Y: articulated leg, stabilizer strut, pylon
        _armor_panel_x(
            m,
            g,
            +1,
            y0 + 0.18 * sy,
            y0 + 0.84 * sy,
            z0 + 0.18 * sz,
            z0 + 0.82 * sz,
            mat=PLATE,
            out=out_s,
            cut=0.35,
            bevel=0.08,
        )
        _armor_panel_x(
            m,
            g,
            -1,
            y0 + 0.22 * sy,
            y0 + 0.76 * sy,
            z0 + 0.22 * sz,
            z0 + 0.78 * sz,
            mat=GRAPHITE,
            out=out_s,
            bevel=0.06,
        )
        for side in (-1, 1):
            _armor_panel_z(
                m,
                g,
                side,
                x0 + 0.20 * sx,
                x0 + 0.80 * sx,
                y0 + 0.22 * sy,
                y0 + 0.78 * sy,
                mat=secondary,
                out=out_s,
                bevel=0.06,
            )
            e_lo = g.edge(2, side, xm, y0 + 0.25 * sy)
            e_hi = g.edge(2, side, xm, y0 + 0.75 * sy)
            if e_lo is not None and e_hi is not None and abs(e_hi - e_lo) < 1.5:
                _hydraulic_strut(
                    m,
                    (xm, y0 + 0.22 * sy, float(e_lo) + side * (out_s * 0.85)),
                    (xm, y0 + 0.78 * sy, float(e_hi) + side * (out_s * 0.85)),
                    r=min(0.32, 0.14 * min(sx, sz)),
                    rod_mat=STEEL,
                    sleeve_mat=trim,
                )
        _armor_panel_top(
            m,
            g,
            x0 + 0.18 * sx,
            x0 + 0.82 * sx,
            z0 + 0.18 * sz,
            z0 + 0.82 * sz,
            mat=accent,
            out=out_s,
            bevel=0.06,
        )

    elif sz >= 1.35 * max(sx, sy):
        # Wide along Z: cutter drum, excavator blade, wide stabilizer bar
        _armor_panel_top(
            m,
            g,
            x0 + 0.18 * sx,
            x0 + 0.82 * sx,
            z0 + 0.10 * sz,
            z0 + 0.90 * sz,
            mat=PLATE,
            out=out_s,
            bevel=0.08,
        )
        for side in (-1, 1):
            ez = g.edge(2, side, xm, ym)
            if ez is not None:
                r_cap = min(0.36 * sx, 0.36 * sy, 2.2)
                if side > 0:
                    _cyl(
                        m,
                        STEEL,
                        2,
                        float(ez) - 0.30,
                        float(ez) + out_s * 1.1,
                        xm,
                        ym,
                        0.0,
                        r_cap,
                        sides=10,
                        bevel=0.05,
                    )
                else:
                    _cyl(
                        m,
                        STEEL,
                        2,
                        float(ez) - out_s * 1.1,
                        float(ez) + 0.30,
                        xm,
                        ym,
                        0.0,
                        r_cap,
                        sides=10,
                        bevel=0.05,
                    )
        for fz in (0.24, 0.50, 0.76):
            zc = z0 + fz * sz
            ex = g.edge(0, +1, ym, zc)
            if ex is not None:
                _box(
                    m,
                    trim,
                    (float(ex) - 0.35, y0 + 0.22 * sy, zc - 0.07 * sz),
                    (float(ex) + out_s * 1.15, y0 + 0.78 * sy, zc + 0.07 * sz),
                    bevel=0.06,
                )

    else:
        # Compact block/pod segment
        _armor_panel_top(
            m,
            g,
            x0 + 0.16 * sx,
            x0 + 0.84 * sx,
            z0 + 0.16 * sz,
            z0 + 0.84 * sz,
            mat=PLATE,
            out=out_s,
            cut=0.35,
            bevel=0.08,
        )
        _armor_panel_x(
            m,
            g,
            +1,
            y0 + 0.20 * sy,
            y0 + 0.80 * sy,
            z0 + 0.20 * sz,
            z0 + 0.80 * sz,
            mat=accent,
            out=out_s,
            bevel=0.06,
        )
        for side in (-1, 1):
            _armor_panel_z(
                m,
                g,
                side,
                x0 + 0.20 * sx,
                x0 + 0.80 * sx,
                y0 + 0.22 * sy,
                y0 + 0.78 * sy,
                mat=secondary,
                out=out_s,
                bevel=0.06,
            )


# ---------------------------------------------------------------------------
# Public entry point
# ---------------------------------------------------------------------------


def build(m, kind, g):
    if kind not in _KINDS:
        return
    if not g.cells:
        return
    x0, y0, z0 = g.lo
    x1, y1, z1 = g.hi
    if x1 <= x0 or y1 <= y0 or z1 <= z0:
        return

    seg = g.segment
    if seg is None:
        if kind == "PryahaT4":
            _build_pryaha_hull(m, g)
        elif kind == "KupelT4":
            _build_kupel_hull(m, g)
        elif kind == "Crawler":
            _build_crawler_hull(m, g)
        elif kind == "SkobaDrone":
            _build_skoba_hull(m, g)
    elif seg == 255:
        if kind == "PryahaT4":
            _build_pryaha_turret(m, g)
        elif kind == "KupelT4":
            _build_kupel_turret(m, g)
        elif kind == "Crawler":
            _build_crawler_turret(m, g)
        elif kind == "SkobaDrone":
            _build_skoba_turret(m, g)
    else:
        _build_moving_segment(m, kind, g)

    return
