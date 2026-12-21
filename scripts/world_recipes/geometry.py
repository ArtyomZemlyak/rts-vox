"""Right-handed, Y-up UV-mapped triangles with creased smooth normal welding."""
import math


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def shade(rgb, factor, warm=0.0):
    r = ((rgb >> 16) & 255) * (factor + warm * 0.04)
    g = ((rgb >> 8) & 255) * factor
    b = (rgb & 255) * (factor - warm * 0.03)
    ri = min(255, max(0, int(round(r))))
    gi = min(255, max(0, int(round(g))))
    bi = min(255, max(0, int(round(b))))
    return (ri << 16) | (gi << 8) | bi


def _planar_uv(p, fn, uv_scale):
    ax, ay, az = abs(fn[0]), abs(fn[1]), abs(fn[2])
    if ay >= ax and ay >= az:
        u, v = p[0], p[2]
    elif ax >= az:
        u, v = p[2] * (-1.0 if fn[0] < 0.0 else 1.0), p[1]
    else:
        u, v = p[0] * (1.0 if fn[2] >= 0.0 else -1.0), p[1]
    return (u * uv_scale[0], v * uv_scale[1])


def triangle(out, a, b, c, tint, uvs=None, colors=None, uv_scale=(2.0, 2.0)):
    u, v = sub(b, a), sub(c, a)
    nx = u[1] * v[2] - u[2] * v[1]
    ny = u[2] * v[0] - u[0] * v[2]
    nz = u[0] * v[1] - u[1] * v[0]
    length = math.hypot(nx, ny, nz)
    if length <= 1e-12:
        return
    fn = (nx / length, ny / length, nz / length)
    pts = (a, b, c)
    if uvs is None:
        uvs = tuple(_planar_uv(p, fn, uv_scale) for p in pts)
    if colors is None:
        colors = (tint, tint, tint)
    for p, uv, col in zip(pts, uvs, colors):
        out.append((
            float(p[0]), float(p[1]), float(p[2]),
            fn[0], fn[1], fn[2],
            float(uv[0]), float(uv[1]),
            int(col),
        ))


def quad(out, p0, p1, p2, p3, tint, uvs=None, colors=None, uv_scale=(2.0, 2.0)):
    uv0 = None if uvs is None else (uvs[0], uvs[1], uvs[2])
    uv1 = None if uvs is None else (uvs[2], uvs[3], uvs[0])
    c0 = None if colors is None else (colors[0], colors[1], colors[2])
    c1 = None if colors is None else (colors[2], colors[3], colors[0])
    triangle(out, p0, p1, p2, tint, uvs=uv0, colors=c0, uv_scale=uv_scale)
    triangle(out, p2, p3, p0, tint, uvs=uv1, colors=c1, uv_scale=uv_scale)


def box(out, lo, hi, tint, uv_scale=(2.0, 2.0), ao_bottom=1.0, ao_top=1.0, skip_faces=()):
    for axis in range(3):
        for side in range(2):
            if (axis, side) in skip_faces:
                continue
            pts = []
            for u, v in [(0, 0), (1, 0), (1, 1), (0, 1)]:
                bits = [side, u, v]
                pts.append(tuple((lo, hi)[bits[(i - axis) % 3]][i] for i in range(3)))
            if not side:
                pts.reverse()
            if axis == 1:
                f = ao_top if side else ao_bottom * 0.86
                cols = (shade(tint, f),) * 4
            else:
                span_y = max(hi[1] - lo[1], 1e-5)
                cols = tuple(
                    shade(tint, ao_bottom + (ao_top - ao_bottom) * ((p[1] - lo[1]) / span_y))
                    for p in pts
                )
            quad(out, *pts, tint, colors=cols, uv_scale=uv_scale)


def weld_normals(vertices, start=0, end=None, crease_cos=0.45):
    """Smooth normals across shared vertex positions within crease angle while preserving winding."""
    stop = len(vertices) if end is None else end
    count = stop - start
    if count <= 0 or count % 3 != 0:
        return
    face_normals = []
    buckets = {}
    for ti in range(count // 3):
        base = start + ti * 3
        v0 = vertices[base]
        fn = (v0[3], v0[4], v0[5])
        face_normals.append(fn)
        for j in range(3):
            v = vertices[base + j]
            key = (round(v[0] * 4096), round(v[1] * 4096), round(v[2] * 4096))
            buckets.setdefault(key, []).append((ti, base + j))
    for entries in buckets.values():
        if len(entries) <= 1:
            continue
        for ti_a, idx_a in entries:
            fn_a = face_normals[ti_a]
            sx, sy, sz = 0.0, 0.0, 0.0
            for ti_b, _ in entries:
                fn_b = face_normals[ti_b]
                if fn_a[0] * fn_b[0] + fn_a[1] * fn_b[1] + fn_a[2] * fn_b[2] >= crease_cos:
                    sx += fn_b[0]
                    sy += fn_b[1]
                    sz += fn_b[2]
            ln = math.hypot(sx, sy, sz)
            if ln > 1e-6:
                nx, ny, nz = sx / ln, sy / ln, sz / ln
                # Maintain strictly positive agreement with face normal for silhouette & readback safety.
                if nx * fn_a[0] + ny * fn_a[1] + nz * fn_a[2] > 0.12:
                    v = vertices[idx_a]
                    vertices[idx_a] = (v[0], v[1], v[2], nx, ny, nz, v[6], v[7], v[8])


def ring(x, y, z, radius, count, angle=0.0, ragged=0.0, droop=0.0):
    for i in range(count):
        a = angle + math.tau * i / count
        # Smooth organic harmonic modulation that closes cleanly on any ring count (odd or even).
        wave = 0.5 * (1.0 - math.cos(math.tau * ((i * 3) % count) / count))
        r = radius * (1.0 - ragged * 0.65 * wave)
        dy = ragged * 0.24 * radius * wave - droop * radius * (1.0 - 0.35 * wave)
        yield (x + r * math.cos(a), y + dy, z + r * math.sin(a))


def cone(out, points, tip, tint, close=True, uv_range=(0.52, 0.98), ao_inner=0.72, smooth=True):
    start = len(out)
    n = len(points)
    cx = tip[0]
    cz = tip[2]
    base_y = sum(p[1] for p in points) / max(n, 1)
    col_tip = shade(tint, 1.08, warm=0.3)
    col_rim = shade(tint, 0.96)
    col_under = shade(tint, ao_inner)
    u_lo, u_hi = uv_range
    u_mid = 0.5 * (u_lo + u_hi)
    for i in range(n):
        a = points[i]
        b = points[(i + 1) % n]
        u0 = u_lo + (u_hi - u_lo) * (i / n)
        u1 = u_lo + (u_hi - u_lo) * ((i + 1) / n)
        triangle(
            out, b, a, tip, tint,
            uvs=((u1, 0.08), (u0, 0.08), (u_mid, 0.95)),
            colors=(col_rim, col_rim, col_tip),
        )
        if close:
            triangle(
                out, a, b, (cx, base_y, cz), tint,
                uvs=((u0, 0.08), (u1, 0.08), (u_mid, 0.5)),
                colors=(col_under, col_under, shade(tint, ao_inner * 0.85)),
            )
    if smooth:
        weld_normals(out, start, len(out), crease_cos=0.30)
