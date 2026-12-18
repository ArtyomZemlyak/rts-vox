"""Compile Foundry models and GLB geometry into portable body.json and VXM1 packs."""

from collections import defaultdict, deque
from itertools import pairwise
from math import isfinite, sqrt
import struct

from foundry import bonds, source
from mesh_to_studio import (
    EPS,
    MAX_PACK_BYTES,
    bind_group,
    cell_id,
    cross,
    cut_group,
    dot,
    encode_group,
    largest_component,
    minus,
    neighbor,
    partition,
    select,
    volume,
)

VXM_MAGIC = b"VXM1"
VXM_QUANT = 64
MAX_WEAPON_PATHS = 8
MAX_FRAMES = 255
MAX_DIM = 254
MIN_CORE_CELL_VOLUME = 0.95
EXPOSURE_PLANE_TOL = 1e-4
EXPOSURE_AREA_EPS = 1e-6
FALLBACK_THRESHOLDS = (0.12, 0.08, 0.05, 0.03, 0.015)
ROLE_NAMES = {
    1: "armour",
    2: "core",
    3: "engine",
    4: "weapon",
    5: "sensor",
}


class _RecoverableBakeError(ValueError):
    """Internal marker for coverage-threshold failures eligible for fallback."""


def _is_int(val):
    return isinstance(val, int) and not isinstance(val, bool)


def _check_int(val, lo, hi, label):
    if not _is_int(val) or val < lo or val > hi:
        raise ValueError(f"{label} must be an integer in [{lo}, {hi}], got {val!r}")
    return int(val)


def _check_vec(vec, length, lo, hi, label):
    if not isinstance(vec, (tuple, list)) or len(vec) != length:
        raise ValueError(f"{label} must have length {length}, got {vec!r}")
    return [_check_int(v, lo, hi, f"{label}[{i}]") for i, v in enumerate(vec)]


def _frame_label(f):
    return f"frame {f.index} ({f.base})"


def _validate_model(m):
    try:
        m.validate()
    except ValueError:
        raise
    except AssertionError as exc:
        raise ValueError(str(exc) or "model validation failed") from exc

    if not isinstance(getattr(m, "kind", None), str) or not m.kind:
        raise ValueError("model kind must be a non-empty string")
    _check_int(m.mm, 1, 65535, "mm")

    frames = getattr(m, "frames", None)
    if not isinstance(frames, (list, tuple)) or not (1 <= len(frames) <= MAX_FRAMES):
        raise ValueError(f"model {m.kind}: frame count must be in [1, {MAX_FRAMES}]")
    if frames[0] is not m:
        raise ValueError(f"model {m.kind}: frames[0] must be the root model")

    frame_count = len(frames)
    for idx, f in enumerate(frames):
        if f.index != idx:
            raise ValueError(f"model {m.kind}: frame index mismatch at {idx} (got {f.index})")
        flabel = _frame_label(f)
        size = _check_vec(f.size, 3, 1, MAX_DIM, f"{flabel} size")
        if f.mm != m.mm:
            raise ValueError(f"{flabel}: pitch {f.mm} differs from root pitch {m.mm}")
        if idx == 0:
            _check_int(f.split, 0, size[1] - 1, f"{flabel} split")
        elif f.split != 0:
            raise ValueError(f"{flabel}: moving segment must have split=0, got {f.split}")
        if not isinstance(f.names, (list, tuple)) or not f.names or f.names[0] != f.base:
            raise ValueError(f"{flabel}: names must start with base '{f.base}'")
        if len(f.names) > 255 or len(set(f.names)) != len(f.names):
            raise ValueError(f"{flabel}: names must be unique and at most 255 entries")
        if len(f.barrels) > MAX_WEAPON_PATHS:
            raise ValueError(f"{flabel}: too many barrels ({len(f.barrels)} > {MAX_WEAPON_PATHS})")
        for b_idx, barrel in enumerate(f.barrels):
            if not isinstance(barrel, (tuple, list)) or len(barrel) != 3:
                raise ValueError(f"{flabel}: barrel {b_idx} must be (lo, hi, axis)")
            lo, hi, axis = barrel
            lo_v = _check_vec(lo, 3, 0, MAX_DIM, f"{flabel} barrel {b_idx} lo")
            hi_v = _check_vec(hi, 3, 1, MAX_DIM, f"{flabel} barrel {b_idx} hi")
            _check_int(axis, 0, 2, f"{flabel} barrel {b_idx} axis")
            for k in range(3):
                if not (0 <= lo_v[k] < hi_v[k] <= size[k]):
                    raise ValueError(
                        f"{flabel}: barrel {b_idx} bounds {lo_v}..{hi_v} invalid for size {size}"
                    )
            if f.split and lo_v[1] < f.split:
                raise ValueError(
                    f"{flabel}: barrel {b_idx} lo.y={lo_v[1]} is below split plane y={f.split}"
                )
        if idx == 0:
            if f.attach is not None:
                raise ValueError(f"{flabel}: root frame must have attach=None")
        else:
            _format_attach(f.attach, frame_count, idx, flabel)

    root_size = m.size
    cx, cy, cz, side = _check_vec(m.core, 4, 0, MAX_DIM, f"{_frame_label(m)} core")
    if side < 1:
        raise ValueError(f"{_frame_label(m)}: core side must be >= 1, got {side}")
    if cx + side > root_size[0] or cy + side > root_size[1] or cz + side > root_size[2]:
        raise ValueError(
            f"{_frame_label(m)}: core {list(m.core)} exceeds root size {list(root_size)}"
        )
    if m.split and cy + side > m.split:
        raise ValueError(
            f"{_frame_label(m)}: core top y={cy + side} exceeds split plane y={m.split}"
        )

    if m.fuel is not None:
        fuel = _check_vec(m.fuel, 3, 0, MAX_DIM, f"{_frame_label(m)} fuel")
        for k in range(3):
            if fuel[k] >= root_size[k]:
                raise ValueError(
                    f"{_frame_label(m)}: fuel {fuel} outside root size {list(root_size)}"
                )

    _check_int(m.wheel_radius, 0, 255, "wheel_radius")
    if not isinstance(m.rear_trailer, bool):
        raise ValueError(f"rear_trailer must be bool, got {m.rear_trailer!r}")

    for leg_idx, leg in enumerate(m.legs):
        _format_leg(leg, frame_count, leg_idx)


def _format_attach(attach, frame_count, frame_index, flabel):
    if not isinstance(attach, dict):
        raise ValueError(f"{flabel}: segment attach must be a dict")
    parent = _check_int(attach.get("parent"), 0, frame_count - 1, f"{flabel} attach.parent")
    carrier = _check_int(attach.get("carrier"), 0, frame_count - 1, f"{flabel} attach.carrier")
    if parent == frame_index or carrier == frame_index:
        raise ValueError(f"{flabel}: attach cannot reference itself")
    turret = attach.get("turret")
    if not isinstance(turret, bool):
        raise ValueError(f"{flabel}: attach.turret must be bool")
    hold = attach.get("hold")
    if hold is not None:
        hold = _check_int(hold, 0, 65535, f"{flabel} attach.hold")
    return {
        "at": _check_vec(attach.get("at"), 3, -32768, 32767, f"{flabel} attach.at"),
        "pivot": _check_vec(attach.get("pivot"), 3, 0, 255, f"{flabel} attach.pivot"),
        "parent": parent,
        "rot": _check_vec(
            attach.get("rot"), 3, -2147483648, 2147483647, f"{flabel} attach.rot"
        ),
        "turret": turret,
        "carrier": carrier,
        "pads": _check_int(attach.get("pads"), 1, 255, f"{flabel} attach.pads"),
        "faces": _check_int(attach.get("faces"), 1, 255, f"{flabel} attach.faces"),
        "hold": hold,
    }


def _format_leg(leg, frame_count, leg_idx):
    if not isinstance(leg, dict):
        raise ValueError(f"leg {leg_idx}: entry must be a dict")
    label = f"leg {leg_idx}"

    def opt_frame(key):
        val = leg.get(key)
        if val is None:
            return None
        return _check_int(val, 1, frame_count - 1, f"{label}.{key}")

    return {
        "hip": _check_vec(leg.get("hip"), 3, -32768, 32767, f"{label}.hip"),
        "knee": _check_vec(leg.get("knee"), 3, -32768, 32767, f"{label}.knee"),
        "ankle": _check_vec(leg.get("ankle"), 3, -32768, 32767, f"{label}.ankle"),
        "thigh": _check_int(leg.get("thigh"), 1, frame_count - 1, f"{label}.thigh"),
        "shin": _check_int(leg.get("shin"), 1, frame_count - 1, f"{label}.shin"),
        "foot": opt_frame("foot"),
        "support": _check_int(leg.get("support"), 0, 3, f"{label}.support"),
        "knee_ball": opt_frame("knee_ball"),
        "ankle_ball": opt_frame("ankle_ball"),
        "phase": _check_int(leg.get("phase"), 0, 99, f"{label}.phase"),
    }


def _snap_coord(meters, factor):
    cell = meters * factor
    nearest = round(cell)
    tol = max(1e-6, 5e-7 * max(1.0, abs(nearest)))
    if abs(cell - nearest) <= tol:
        return nearest / factor
    return meters


def _prepare_frame_solids(f, entries):
    flabel = _frame_label(f)
    if not entries:
        raise ValueError(f"{flabel}: no geometry in GLB")
    valid_names = set(f.names)
    factor = 1000.0 / f.mm
    prepared = []

    for solid_idx, item in enumerate(entries):
        if not isinstance(item, (tuple, list)) or len(item) != 4:
            raise ValueError(f"{flabel}: solid {solid_idx} has malformed record")
        name, mat, role, faces = item
        if name not in valid_names:
            raise ValueError(f"{flabel}: unknown member '{name}' in GLB")
        if not _is_int(role) or not (1 <= role <= 5):
            raise ValueError(f"{flabel}: member '{name}' solid {solid_idx} has invalid role {role}")
        if not _is_int(mat) or mat < 1 or not (1 <= (mat & 15) <= 14):
            raise ValueError(
                f"{flabel}: member '{name}' role={role} solid {solid_idx} "
                f"has invalid material {mat}"
            )
        if not faces:
            raise ValueError(f"{flabel}: member '{name}' role={role} solid {solid_idx} has no faces")

        snapped_faces = []
        mins = [float("inf"), float("inf"), float("inf")]
        maxs = [float("-inf"), float("-inf"), float("-inf")]

        for face in faces:
            if len(face) < 3:
                raise ValueError(
                    f"{flabel}: member '{name}' role={role} solid {solid_idx} has degenerate face"
                )
            snapped_face = []
            for pt in face:
                if len(pt) != 3 or not all(isfinite(v) for v in pt):
                    raise ValueError(
                        f"{flabel}: member '{name}' role={role} solid {solid_idx} "
                        f"has non-finite vertex {pt!r}"
                    )
                sp = tuple(_snap_coord(float(v), factor) for v in pt)
                snapped_face.append(sp)
                for axis in range(3):
                    c = sp[axis] * factor
                    if c < mins[axis]:
                        mins[axis] = c
                    if c > maxs[axis]:
                        maxs[axis] = c
            snapped_faces.append(snapped_face)

        for axis in range(3):
            if mins[axis] < -EPS or maxs[axis] > f.size[axis] + EPS:
                raise ValueError(
                    f"{flabel}: member '{name}' role={role} solid {solid_idx} out of bounds "
                    f"on axis {axis} [{mins[axis]:.4f}, {maxs[axis]:.4f}] "
                    f"outside [0, {f.size[axis]}]"
                )

        if f.split:
            if mins[1] < f.split - EPS and maxs[1] > f.split + EPS:
                raise ValueError(
                    f"{flabel}: member '{name}' role={role} solid {solid_idx} crosses "
                    f"split plane y={f.split} (y in [{mins[1]:.4f}, {maxs[1]:.4f}])"
                )
            if role in (2, 3) and maxs[1] > f.split + EPS:
                raise ValueError(
                    f"{flabel}: member '{name}' role={role} solid {solid_idx} "
                    f"extends above split plane y={f.split} (max_y={maxs[1]:.4f})"
                )
            if role == 4 and mins[1] < f.split - EPS:
                raise ValueError(
                    f"{flabel}: member '{name}' role={role} solid {solid_idx} "
                    f"extends below split plane y={f.split} (min_y={mins[1]:.4f})"
                )

        prepared.append((name, int(mat), int(role), snapped_faces))

    return prepared


def _diagnose_detached(frame_solids, size, mm, threshold):
    factor = 1000.0 / mm
    buckets = defaultdict(list)
    by_cell = defaultdict(lambda: defaultdict(float))
    for name, mat, role, original in frame_solids:
        faces = [(None, [tuple(v * factor for v in p) for p in face]) for face in original]
        code = (mat & 15) * 16 + role
        for p, cut in partition(faces):
            val = max(0.0, volume(cut))
            buckets[p].append((code, val, cut))
            by_cell[p][(name, role)] += val
    selected = {p: c for p, v in buckets.items() if (c := select(v, threshold))}
    live = largest_component(selected)
    detached = [
        (p, code & 15)
        for p, code in sorted(selected.items())
        if p not in live and (code & 15) != 1
    ]
    if not detached:
        return None
    p, role = detached[0]
    member = max(
        ((vol, name) for (name, r), vol in by_cell[p].items() if r == role),
        default=(0.0, "unknown"),
    )[1]
    return p, member, role, len(detached)


def _collect_contributions(frame_solids, pieces):
    exact_vol = defaultdict(lambda: defaultdict(float))
    role_vol = defaultdict(lambda: defaultdict(float))
    total_vol = defaultdict(lambda: defaultdict(float))
    bucket_role_vol = defaultdict(lambda: defaultdict(float))
    core_vol = defaultdict(float)

    for (name, mat, role, _), (_, _, chunks) in zip(frame_solids, pieces):
        code = (mat & 15) * 16 + role
        for p, cut in chunks.items():
            val = max(0.0, volume(cut))
            exact_vol[p][(name, code)] += val
            role_vol[p][(name, role)] += val
            total_vol[p][name] += val
            bucket_role_vol[p][role] += val
            if role == 2:
                core_vol[p] += val

    return exact_vol, role_vol, total_vol, core_vol, bucket_role_vol


def _choose_labels(f, cells, exact_vol, role_vol, total_vol):
    name_rank = {name: i for i, name in enumerate(f.names)}
    labels = {}
    for p, code in cells.items():
        win_role = code & 15
        candidates = list(total_vol[p].keys())
        if not candidates:
            raise ValueError(f"{_frame_label(f)}: live cell {p} has no solid contribution")
        best = max(
            candidates,
            key=lambda name: (
                exact_vol[p].get((name, code), 0.0),
                role_vol[p].get((name, win_role), 0.0),
                total_vol[p].get(name, 0.0),
                -name_rank[name],
            ),
        )
        labels[p] = best
    return labels


def _primary_member_role(f, p, total_vol, bucket_role_vol):
    name_rank = {name: i for i, name in enumerate(f.names)}
    members = total_vol.get(p)
    if members:
        member = max(members, key=lambda n: (members[n], -name_rank[n]))
    else:
        member = f.base
    roles = bucket_role_vol.get(p)
    if roles:
        role = max(roles, key=lambda r: (roles[r], r))
    else:
        role = 1
    return member, role


def _find_floating_cells(buckets, live, split):
    visited = set(live)
    queue = deque(live)
    while queue:
        x, y, z = queue.popleft()
        above = y >= split
        for dx in (-1, 0, 1):
            nx = x + dx
            for dy in (-1, 0, 1):
                ny = y + dy
                if split and (ny >= split) != above:
                    continue
                for dz in (-1, 0, 1):
                    if dx == 0 and dy == 0 and dz == 0:
                        continue
                    q = (nx, ny, z + dz)
                    if q in buckets and q not in visited:
                        visited.add(q)
                        queue.append(q)
    return sorted(p for p in buckets if p not in visited)


def _validate_core(m, f, cells, labels, core_vol):
    flabel = _frame_label(f)
    if f.index != 0:
        for p, code in cells.items():
            if (code & 15) == 2:
                raise ValueError(
                    f"{flabel}: unexpected core (role=2) cell {p} owned by '{labels[p]}' "
                    f"on moving segment"
                )
        return 0

    cx, cy, cz, side = m.core
    core_cells = {
        (x, y, z)
        for x in range(cx, cx + side)
        for y in range(cy, cy + side)
        for z in range(cz, cz + side)
    }
    for p in sorted(core_cells):
        vol = core_vol.get(p, 0.0)
        if vol < MIN_CORE_CELL_VOLUME:
            raise ValueError(
                f"{flabel}: core cell {p} inside core {list(m.core)} has insufficient "
                f"role=2 volume ({vol:.4f} < {MIN_CORE_CELL_VOLUME})"
            )
        if p not in cells:
            raise _RecoverableBakeError(
                f"{flabel}: core cell {p} inside core {list(m.core)} is not live"
            )
        code = cells[p]
        if (code & 15) != 2:
            raise ValueError(
                f"{flabel}: core cell {p} inside core {list(m.core)} has role={code & 15} "
                f"instead of role=2"
            )
        if labels[p] != m.base:
            raise ValueError(
                f"{flabel}: core cell {p} inside core {list(m.core)} owned by '{labels[p]}' "
                f"instead of base '{m.base}'"
            )

    for p, code in cells.items():
        if (code & 15) == 2 and p not in core_cells:
            raise ValueError(
                f"{flabel}: unexpected core (role=2) cell {p} owned by '{labels[p]}' "
                f"outside core {list(m.core)}"
            )

    exposed = 0
    for p in core_cells:
        for d in range(6):
            q = neighbor(p, d)
            if q not in cells or not _same_split_side(p, q, f.split):
                exposed += 1
    return exposed


def _validate_barrels(f, cells, bucket_role_vol):
    flabel = _frame_label(f)
    for b_idx, (lo, hi, axis) in enumerate(f.barrels):
        for x in range(lo[0], hi[0]):
            for y in range(lo[1], hi[1]):
                for z in range(lo[2], hi[2]):
                    p = (x, y, z)
                    code = cells.get(p)
                    if code is not None and (code & 15) == 4:
                        continue
                    weapon_vol = bucket_role_vol.get(p, {}).get(4, 0.0)
                    if code is None:
                        status = "empty" if weapon_vol <= 0.0 else f"below threshold (role=4 vol={weapon_vol:.4f})"
                    else:
                        status = f"role={code & 15} ({ROLE_NAMES.get(code & 15, 'unknown')})"
                    msg = (
                        f"{flabel}: barrel {b_idx} (axis={axis}) cell {p} is {status}, "
                        f"expected live weapon (role=4)"
                    )
                    if weapon_vol > 0.0:
                        raise _RecoverableBakeError(msg)
                    raise ValueError(msg)


def _rebind_non_live_owners(f, cells, buckets, vxm_owners, labels, total_vol):
    cell_list = list(cells)
    ids = {p: i for i, p in enumerate(cell_list)}
    name_rank = {name: i for i, name in enumerate(f.names)}

    parent_of = {}
    for parent_name, child_name, *_ in f.links:
        parent_of.setdefault(child_name, parent_name)

    def ancestor_ranks(name):
        ranks = {}
        cur = name
        depth = 0
        while cur is not None and cur not in ranks:
            ranks[cur] = depth
            cur = parent_of.get(cur)
            depth += 1
        return ranks

    updated = dict(vxm_owners)
    worst_sq = 0

    for p in buckets:
        if p in ids:
            continue
        q0 = cell_list[updated[p]]
        d0 = (p[0] - q0[0], p[1] - q0[1], p[2] - q0[2])
        min_cheb = max(abs(d0[0]), abs(d0[1]), abs(d0[2]))
        search_radius = min(4, max(2, min_cheb + 1))

        members = total_vol.get(p)
        member_p = max(members, key=lambda n: (members[n], -name_rank[n])) if members else f.base
        ranks = ancestor_ranks(member_p)

        best = None
        for dx in range(-search_radius, search_radius + 1):
            qx = p[0] + dx
            for dy in range(-search_radius, search_radius + 1):
                qy = p[1] + dy
                if f.split and (p[1] >= f.split) != (qy >= f.split):
                    continue
                for dz in range(-search_radius, search_radius + 1):
                    q = (qx, qy, p[2] + dz)
                    qid = ids.get(q)
                    if qid is None:
                        continue
                    rank = ranks.get(labels[q])
                    if rank is None:
                        continue
                    dist_sq = dx * dx + dy * dy + dz * dz
                    cand = (rank, dist_sq, qid)
                    if best is None or cand < best:
                        best = cand

        if best is not None:
            updated[p] = best[2]
            dist_sq = best[1]
        else:
            dist_sq = d0[0] * d0[0] + d0[1] * d0[1] + d0[2] * d0[2]

        if dist_sq > worst_sq:
            worst_sq = dist_sq

    return updated, round(sqrt(worst_sq), 3)


def _same_split_side(p, q, split):
    return not split or (p[1] >= split) == (q[1] >= split)


def _poly_unit_normal(poly):
    if len(poly) < 3:
        return None
    a = poly[0]
    best = max(
        (cross(minus(b, a), minus(c, a)) for b, c in pairwise(poly[1:])),
        key=lambda v: dot(v, v),
    )
    length = sqrt(dot(best, best))
    if length <= 1e-12:
        return None
    return (best[0] / length, best[1] / length, best[2] / length)


def _poly_area(poly):
    if len(poly) < 3:
        return 0.0
    a = poly[0]
    ax = 0.0
    ay = 0.0
    az = 0.0
    for b, c in pairwise(poly[1:]):
        cx, cy, cz = cross(minus(b, a), minus(c, a))
        ax += cx
        ay += cy
        az += cz
    return 0.5 * sqrt(ax * ax + ay * ay + az * az)


def _poly_bounds(poly):
    xs = [p[0] for p in poly]
    ys = [p[1] for p in poly]
    zs = [p[2] for p in poly]
    return (min(xs), min(ys), min(zs)), (max(xs), max(ys), max(zs))


def _split_poly_by_plane(poly, plane, tol):
    nx, ny, nz, d = plane
    dists = [nx * x + ny * y + nz * z - d for x, y, z in poly]
    inside = []
    outside = []
    n = len(poly)
    for i in range(n):
        p0 = poly[i]
        p1 = poly[(i + 1) % n]
        s0 = dists[i]
        s1 = dists[(i + 1) % n]
        if s0 <= tol:
            inside.append(p0)
        if s0 >= -tol:
            outside.append(p0)
        if (s0 < -tol and s1 > tol) or (s0 > tol and s1 < -tol):
            t = s0 / (s0 - s1)
            mid = (
                p0[0] + t * (p1[0] - p0[0]),
                p0[1] + t * (p1[1] - p0[1]),
                p0[2] + t * (p1[2] - p0[2]),
            )
            inside.append(mid)
            outside.append(mid)
    return inside, outside


def _subtract_solid_from_poly(poly, qn, solid_planes, tol, area_eps):
    """Return a convex partition of poly excluding the half-space intersection."""
    cutting = []
    for plane in solid_planes:
        nx, ny, nz, d = plane
        d_min = float("inf")
        d_max = float("-inf")
        for x, y, z in poly:
            s = nx * x + ny * y + nz * z - d
            if s < d_min:
                d_min = s
            if s > d_max:
                d_max = s
        if d_min >= -tol:
            if d_max <= tol:
                align = nx * qn[0] + ny * qn[1] + nz * qn[2]
                if align < -0.999:
                    continue
                if align <= 0.999 and d_min + d_max < 0.0:
                    continue
                return [poly]
            return [poly]
        if d_max <= tol:
            continue
        cutting.append(plane)

    if not cutting:
        return []

    outside_pieces = []
    inside = poly
    for plane in cutting:
        in_part, out_part = _split_poly_by_plane(inside, plane, tol)
        if _poly_area(out_part) > area_eps:
            outside_pieces.append(out_part)
        if _poly_area(in_part) <= area_eps:
            return [poly]
        inside = in_part
    return outside_pieces


def _poly_is_exposed(poly, qn, near_solids, tol, area_eps):
    plo, phi = _poly_bounds(poly)
    rem = [poly]
    for slo, shi, planes in near_solids:
        if any(phi[k] + tol < slo[k] or plo[k] - tol > shi[k] for k in range(3)):
            continue
        next_rem = []
        for piece_poly in rem:
            next_rem.extend(
                _subtract_solid_from_poly(piece_poly, qn, planes, tol, area_eps)
            )
        rem = next_rem
        if not rem:
            return False
    return any(_poly_area(p) > area_eps for p in rem)


def _count_exposure_mismatch(cells, vxm_owners, pieces, split):
    """Compare same-side voxel physics exposure against clipped-surface geometry exposure.

    Physics exposure marks a live cell exposed when at least one of its 6 face
    neighbors is absent or lies across the rotating split plane.

    Geometry exposure marks a live cell exposed when at least one cell-clipped
    original surface polygon (side is None) owned by that live cell via
    vxm_owners retains positive uncovered area after subtracting all other
    convex solids on the same side of split.
    """
    tol = EXPOSURE_PLANE_TOL
    area_eps = EXPOSURE_AREA_EPS
    cell_list = list(cells)

    solid_info = []
    for _, faces, _ in pieces:
        verts = []
        planes = []
        for _, poly in faces:
            verts.extend(poly)
            n = _poly_unit_normal(poly)
            if n is not None:
                planes.append((n[0], n[1], n[2], dot(n, poly[0])))
        if not verts or not planes:
            solid_info.append(None)
            continue
        dims = list(zip(*verts))
        lo = tuple(map(min, dims))
        hi = tuple(map(max, dims))
        above_split = bool(split) and (lo[1] + hi[1]) * 0.5 >= split
        solid_info.append((lo, hi, planes, above_split))

    mesh_exposed = set()
    for i, (_, _, chunks) in enumerate(pieces):
        info_i = solid_info[i]
        if info_i is None:
            continue
        lo_i, hi_i, _, above_i = info_i
        near = []
        for j, info_j in enumerate(solid_info):
            if j == i or info_j is None:
                continue
            lo_j, hi_j, planes_j, above_j = info_j
            if above_j != above_i:
                continue
            if all(lo_i[k] - tol <= hi_j[k] and hi_i[k] + tol >= lo_j[k] for k in range(3)):
                near.append((lo_j, hi_j, planes_j))

        for p, cut in chunks.items():
            owner_cell = cell_list[vxm_owners[p]]
            if owner_cell in mesh_exposed:
                continue
            for side, poly in cut:
                if side is not None:
                    continue
                if _poly_area(poly) <= area_eps:
                    continue
                qn = _poly_unit_normal(poly)
                if qn is None:
                    continue
                if _poly_is_exposed(poly, qn, near, tol, area_eps):
                    mesh_exposed.add(owner_cell)
                    break

    voxel_only_cells = []
    mesh_only_cells = []
    for p in sorted(cells):
        v_exp = any(
            (q := neighbor(p, d)) not in cells or not _same_split_side(p, q, split)
            for d in range(6)
        )
        m_exp = p in mesh_exposed
        if v_exp and not m_exp:
            voxel_only_cells.append([p[0], p[1], p[2]])
        elif m_exp and not v_exp:
            mesh_only_cells.append([p[0], p[1], p[2]])

    voxel_only = len(voxel_only_cells)
    mesh_only = len(mesh_only_cells)
    return (
        voxel_only + mesh_only,
        voxel_only,
        mesh_only,
        voxel_only_cells,
        mesh_only_cells,
    )


def _normalize_bonds(f, cells, bound):
    flabel = _frame_label(f)
    required = ("owners", "names", "pins", "retention", "drive", "release")
    if not isinstance(bound, dict) or not all(k in bound for k in required):
        raise ValueError(f"{flabel}: bonds.bind returned incomplete result")

    owners_hex = bound["owners"]
    if not isinstance(owners_hex, str):
        raise ValueError(f"{flabel}: bonds.bind owners must be hex string")
    try:
        owner_bytes = bytes.fromhex(owners_hex)
    except ValueError as exc:
        raise ValueError(f"{flabel}: invalid owners hex string from bonds.bind") from exc
    if len(owner_bytes) != len(cells):
        raise ValueError(
            f"{flabel}: owners byte count {len(owner_bytes)} does not match live cells {len(cells)}"
        )

    names = [str(n) for n in bound["names"]]
    if not names or len(names) > 255:
        raise ValueError(f"{flabel}: invalid member names list from bonds.bind")
    if any(b >= len(names) for b in owner_bytes):
        raise ValueError(f"{flabel}: owner index out of range for member list of size {len(names)}")

    pins = [
        [[int(p[0]), int(p[1]), int(p[2])], int(axis)]
        for p, axis in bound["pins"]
    ]
    retention = [
        [str(parent), str(child), int(min_hold)]
        for parent, child, min_hold in bound["retention"]
    ]
    drive = [str(n) for n in bound["drive"]]
    release = bool(bound["release"]) and f.index == 0 and len(names) > 1

    return {
        "owners": owner_bytes.hex(),
        "names": names,
        "pins": pins,
        "retention": retention,
        "drive": drive,
        "release": release,
    }


def _encode_cells_hex(size, cells):
    nx, ny, nz = size
    buf = bytearray(nx * ny * nz)
    for p, code in cells.items():
        if not (1 <= (code >> 4) <= 14 and 1 <= (code & 15) <= 5):
            raise ValueError(f"invalid cell code 0x{code:02x} at {p}")
        buf[cell_id(p, size)] = code
    return buf.hex()


def _attempt_frame(m, f, frame_solids, solids, threshold):
    flabel = _frame_label(f)
    try:
        buckets, pieces, live, disconnected, error = cut_group(
            solids, f.size, f.mm, threshold, split=f.split
        )
    except ValueError as exc:
        msg = str(exc)
        if "detached core, engine or sensor" in msg:
            info = _diagnose_detached(frame_solids, f.size, f.mm, threshold)
            if info is not None:
                p, member, role, count = info
                rname = ROLE_NAMES.get(role, str(role))
                raise _RecoverableBakeError(
                    f"{flabel}: detached {rname} (role={role}) member '{member}' "
                    f"at cell {p} ({count} detached functional cell(s))"
                ) from exc
            raise _RecoverableBakeError(f"{flabel}: {msg}") from exc
        if "empty component" in msg:
            raise _RecoverableBakeError(f"{flabel}: no live cells at threshold {threshold}") from exc
        raise ValueError(f"{flabel}: {msg}") from exc

    exact_vol, role_vol, total_vol, core_vol, bucket_role_vol = _collect_contributions(
        frame_solids, pieces
    )

    if f.split:
        has_below = any(p[1] < f.split for p in live)
        has_above = any(p[1] >= f.split for p in live)
        if not has_below or not has_above:
            side_desc = "above" if not has_above else "below"
            raise _RecoverableBakeError(
                f"{flabel}: rotating plane y={f.split} has no connected live cells {side_desc} split"
            )

    floating = _find_floating_cells(buckets, live, f.split)
    if floating:
        p = floating[0]
        member, role = _primary_member_role(f, p, total_vol, bucket_role_vol)
        rname = ROLE_NAMES.get(role, str(role))
        raise ValueError(
            f"{flabel}: floating geometry for member '{member}' {rname} (role={role}) "
            f"at cell {p} ({len(floating)} floating cell(s))"
        )

    try:
        cells, vxm_owners, pieces, bind_stats = bind_group(
            f.size, buckets, pieces, live, disconnected, error, split=f.split
        )
    except ValueError as exc:
        msg = str(exc)
        if "unbound geometry" in msg:
            unbound = [p for p in sorted(buckets) if p not in live]
            if unbound:
                p = unbound[0]
                member, role = _primary_member_role(f, p, total_vol, bucket_role_vol)
                raise _RecoverableBakeError(
                    f"{flabel}: unbound geometry for member '{member}' role={role} at cell {p}"
                ) from exc
            raise _RecoverableBakeError(f"{flabel}: {msg}") from exc
        raise ValueError(f"{flabel}: {msg}") from exc

    labels = _choose_labels(f, cells, exact_vol, role_vol, total_vol)
    core_exposed_faces = _validate_core(m, f, cells, labels, core_vol)
    _validate_barrels(f, cells, bucket_role_vol)

    vxm_owners, max_offset_cells = _rebind_non_live_owners(
        f, cells, buckets, vxm_owners, labels, total_vol
    )

    try:
        bound_raw = bonds.bind(f, cells, labels)
    except (ValueError, AssertionError) as exc:
        raise _RecoverableBakeError(f"{flabel}: {exc}") from exc

    bound = _normalize_bonds(f, cells, bound_raw)
    (
        exposure_mismatch,
        voxel_only,
        mesh_only,
        voxel_only_cells,
        mesh_only_cells,
    ) = _count_exposure_mismatch(cells, vxm_owners, pieces, f.split)

    return {
        "frame": f,
        "cells": cells,
        "vxm_owners": vxm_owners,
        "pieces": pieces,
        "bound": bound,
        "bind_stats": bind_stats,
        "max_offset_cells": max_offset_cells,
        "core_exposed_faces": core_exposed_faces,
        "exposure_mismatch": exposure_mismatch,
        "voxel_only_exposed": voxel_only,
        "mesh_only_exposed": mesh_only,
        "voxel_only_cells": voxel_only_cells,
        "mesh_only_cells": mesh_only_cells,
    }


def _compile_frame(m, f, frame_solids, threshold):
    solids = [(mat, role, faces) for _, mat, role, faces in frame_solids]
    try:
        result = _attempt_frame(m, f, frame_solids, solids, threshold)
        result["effective_threshold"] = threshold
        result["fallback"] = False
        result["fallback_reason"] = None
        return result
    except _RecoverableBakeError as primary_err:
        fallbacks = [t for t in FALLBACK_THRESHOLDS if t < threshold]
        for cand in fallbacks:
            try:
                result = _attempt_frame(m, f, frame_solids, solids, cand)
                result["effective_threshold"] = cand
                result["fallback"] = True
                result["fallback_reason"] = str(primary_err)
                return result
            except _RecoverableBakeError:
                continue
        raise ValueError(str(primary_err)) from primary_err


def _encode_vxm1(m, compiled_frames):
    stream = bytearray(VXM_MAGIC)
    stream.extend(struct.pack("<HBB", int(m.mm), int(m.split), len(compiled_frames)))
    triangles_per_frame = []
    for item in compiled_frames:
        f = item["frame"]
        stream.extend(struct.pack("<3B", int(f.size[0]), int(f.size[1]), int(f.size[2])))
        try:
            tris = encode_group(
                stream,
                item["cells"],
                item["vxm_owners"],
                item["pieces"],
                f.size,
                VXM_QUANT,
                split=f.split,
            )
        except (ValueError, struct.error) as exc:
            raise ValueError(f"{_frame_label(f)}: VXM1 encode failed: {exc}") from exc
        triangles_per_frame.append(int(tris))
    if len(stream) > MAX_PACK_BYTES:
        raise ValueError(
            f"model {m.kind}: VXM1 pack size {len(stream)} exceeds limit {MAX_PACK_BYTES}"
        )
    return bytes(stream), triangles_per_frame


def _resolve_fuel(m, root_frame, root_cells):
    """Validate explicit root fuel or choose a well-enclosed root engine cell."""
    if m.fuel is not None:
        if not isinstance(m.fuel, (tuple, list)) or len(m.fuel) != 3:
            raise ValueError(
                f"model {m.kind}: fuel must be a 3-tuple of ints, got {m.fuel!r}"
            )
        if any(isinstance(v, bool) or not isinstance(v, int) for v in m.fuel):
            raise ValueError(
                f"model {m.kind}: fuel coordinates must be ints, got {m.fuel!r}"
            )
        pos = (int(m.fuel[0]), int(m.fuel[1]), int(m.fuel[2]))
        nx, ny, nz = root_frame.size
        if not (0 <= pos[0] < nx and 0 <= pos[1] < ny and 0 <= pos[2] < nz):
            raise ValueError(
                f"model {m.kind}: explicit fuel {pos} out of root bounds {root_frame.size}"
            )
        code = root_cells.get(pos)
        if code is None:
            raise ValueError(
                f"model {m.kind}: explicit fuel {pos} is not a live root cell"
            )
        role = code & 15
        if role != 3:
            rname = ROLE_NAMES.get(role, str(role))
            raise ValueError(
                f"model {m.kind}: explicit fuel {pos} has role {rname} ({role}), expected engine (3)"
            )
        return [pos[0], pos[1], pos[2]]

    engine_cells = [p for p, code in root_cells.items() if (code & 15) == 3]
    if not engine_cells:
        return None

    split = int(root_frame.split)
    candidates = engine_cells
    if split > 0:
        hull_engines = [p for p in engine_cells if p[1] < split]
        if hull_engines:
            candidates = hull_engines

    engine_set = set(engine_cells)
    n = len(candidates)
    sx = sum(p[0] for p in candidates)
    sy = sum(p[1] for p in candidates)
    sz = sum(p[2] for p in candidates)
    dirs = ((-1, 0, 0), (1, 0, 0), (0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1))

    def _fuel_key(p):
        x, y, z = p
        above_split = split > 0 and y >= split
        live_nbrs = 0
        eng_nbrs = 0
        for dx, dy, dz in dirs:
            nb = (x + dx, y + dy, z + dz)
            if split > 0 and (nb[1] >= split) != above_split:
                continue
            if nb in root_cells:
                live_nbrs += 1
                if nb in engine_set:
                    eng_nbrs += 1
        rx = x * n - sx
        ry = y * n - sy
        rz = z * n - sz
        dist2 = rx * rx + ry * ry + rz * rz
        return (-live_nbrs, -eng_nbrs, dist2, x, y, z)

    chosen = min(candidates, key=_fuel_key)
    return [int(chosen[0]), int(chosen[1]), int(chosen[2])]


def compile_model(m, raw, threshold=0.18):
    """Compile a Foundry model and its GLB bytes into (body_json, vxm_bytes, stats)."""
    if not isinstance(raw, (bytes, bytearray, memoryview)) or len(raw) == 0:
        raise ValueError("raw GLB input must be non-empty bytes")
    if isinstance(threshold, bool) or not isinstance(threshold, (int, float)):
        raise ValueError(f"threshold must be a number in (0, 1], got {threshold!r}")
    threshold = float(threshold)
    if not isfinite(threshold) or not (0.0 < threshold <= 1.0):
        raise ValueError(f"threshold must be in (0, 1], got {threshold!r}")

    _validate_model(m)

    try:
        frame_groups = source.read(m, bytes(raw))
    except ValueError:
        raise
    except Exception as exc:
        raise ValueError(f"malformed GLB for {m.kind}: {exc}") from exc

    if not isinstance(frame_groups, (list, tuple)) or len(frame_groups) != len(m.frames):
        got = len(frame_groups) if isinstance(frame_groups, (list, tuple)) else type(frame_groups).__name__
        raise ValueError(
            f"model {m.kind}: expected {len(m.frames)} GLB frame(s), got {got}"
        )

    compiled_frames = []
    for f, entries in zip(m.frames, frame_groups):
        frame_solids = _prepare_frame_solids(f, entries)
        compiled_frames.append(_compile_frame(m, f, frame_solids, threshold))

    fuel = _resolve_fuel(m, compiled_frames[0]["frame"], compiled_frames[0]["cells"])
    vxm_bytes, triangles_per_frame = _encode_vxm1(m, compiled_frames)

    frame_count = len(m.frames)
    body_frames = []
    frame_stats = []

    for item, tris in zip(compiled_frames, triangles_per_frame):
        f = item["frame"]
        bound = item["bound"]
        bind_stats = item["bind_stats"]
        flabel = _frame_label(f)
        barrels_json = [
            [[int(lo[0]), int(lo[1]), int(lo[2])], [int(hi[0]), int(hi[1]), int(hi[2])], int(axis)]
            for lo, hi, axis in f.barrels
        ]
        attach_json = (
            None
            if f.index == 0
            else _format_attach(f.attach, frame_count, f.index, flabel)
        )
        frame_body = {
            "size": [int(f.size[0]), int(f.size[1]), int(f.size[2])],
            "cells": _encode_cells_hex(f.size, item["cells"]),
            "owners": bound["owners"],
            "names": bound["names"],
            "pins": bound["pins"],
            "retention": bound["retention"],
            "drive": bound["drive"],
            "release": bound["release"],
            "barrels": barrels_json,
            "attach": attach_json,
        }
        body_frames.append(frame_body)

        frame_stats.append(
            {
                "index": int(f.index),
                "base": str(f.base),
                "size": [int(f.size[0]), int(f.size[1]), int(f.size[2])],
                "cells": int(bind_stats["cells"]),
                "evaluated": int(bind_stats["evaluated"]),
                "non_live": int(bind_stats["evaluated"] - bind_stats["cells"]),
                "disconnected": int(bind_stats["disconnected"]),
                "solids": int(len(item["pieces"])),
                "triangles": int(tris),
                "members": int(len(bound["names"])),
                "pins": int(len(bound["pins"])),
                "barrels": int(len(barrels_json)),
                "max_offset_cells": float(item["max_offset_cells"]),
                "max_volume_error": float(bind_stats["max_volume_error"]),
                "exposure_mismatch": int(item["exposure_mismatch"]),
                "voxel_only_exposed": int(item["voxel_only_exposed"]),
                "mesh_only_exposed": int(item["mesh_only_exposed"]),
                "voxel_only_cells": item["voxel_only_cells"],
                "mesh_only_cells": item["mesh_only_cells"],
                "core_exposed_faces": int(item["core_exposed_faces"]),
                "threshold": threshold,
                "effective_threshold": float(item["effective_threshold"]),
                "fallback": bool(item["fallback"]),
                "fallback_reason": item["fallback_reason"],
            }
        )

    body_json = {
        "kind": str(m.kind),
        "mm": int(m.mm),
        "core": [int(v) for v in m.core],
        "split": int(m.split),
        "fuel": fuel,
        "wheel_radius": int(m.wheel_radius),
        "rear_trailer": bool(m.rear_trailer),
        "frames": body_frames,
        "legs": [_format_leg(leg, frame_count, i) for i, leg in enumerate(m.legs)],
    }

    stats = {
        "kind": str(m.kind),
        "frame_count": frame_count,
        "vxm_bytes": len(vxm_bytes),
        "total_cells": sum(s["cells"] for s in frame_stats),
        "total_evaluated": sum(s["evaluated"] for s in frame_stats),
        "total_non_live": sum(s["non_live"] for s in frame_stats),
        "total_disconnected": sum(s["disconnected"] for s in frame_stats),
        "total_solids": sum(s["solids"] for s in frame_stats),
        "total_triangles": sum(s["triangles"] for s in frame_stats),
        "exposure_mismatch": sum(s["exposure_mismatch"] for s in frame_stats),
        "voxel_only_exposed": sum(s["voxel_only_exposed"] for s in frame_stats),
        "mesh_only_exposed": sum(s["mesh_only_exposed"] for s in frame_stats),
        "core_exposed_faces": frame_stats[0]["core_exposed_faces"],
        "fallback_frames": sum(1 for s in frame_stats if s["fallback"]),
        "max_offset_cells": max(s["max_offset_cells"] for s in frame_stats),
        "max_volume_error": max(s["max_volume_error"] for s in frame_stats),
        "frames": frame_stats,
    }

    return body_json, vxm_bytes, stats
