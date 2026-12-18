"""Clean-sheet art authoring API for voxel-rasterized RTS models.

This module defines continuous 3D surface frames, mechanical member trees,
redundant structural links, articulated motion segments, weapon barrel paths,
and walker leg rigs. All geometry lives in local cell units (X forward, Y up,
Z lateral) and stays closed, convex, and within each frame's integer volume.
"""

from __future__ import annotations

import itertools
from math import atan2, cos, hypot, isfinite, pi, sin, sqrt

import meridian

_UINT8_MIN = 0
_UINT8_MAX = 255
_SIZE_MAX = 254
_I16_MIN = -32768
_I16_MAX = 32767
_I32_MIN = -(1 << 31)
_I32_MAX = (1 << 31) - 1
_TURN = 65536
_MAX_FRAMES = 64
_SUPPORT_MAX = 3
_PHASE_MAX = 99
_MAT_MIN = 1
_MAT_MAX = len(meridian.PALETTE)
_ROLE_MIN = 1
_ROLE_MAX = 5
_BOUNDS_EPS = 1e-6
_CELL_EPS = 1e-4
_TOUCH_TOL = 1e-3

_ATTACH_KEYS = frozenset(
    {"at", "pivot", "parent", "rot", "turret", "carrier", "pads", "faces", "hold"}
)
_LEG_KEYS = frozenset(
    {
        "hip",
        "knee",
        "ankle",
        "thigh",
        "shin",
        "foot",
        "support",
        "knee_ball",
        "ankle_ball",
        "phase",
    }
)


def _check_int(value: object, label: str, lo: int | None = None, hi: int | None = None) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{label} must be an int, got {type(value).__name__}")
    if lo is not None and value < lo:
        raise ValueError(f"{label} must be >= {lo}, got {value}")
    if hi is not None and value > hi:
        raise ValueError(f"{label} must be <= {hi}, got {value}")
    return value


def _check_bool(value: object, label: str) -> bool:
    if not isinstance(value, bool):
        raise TypeError(f"{label} must be a bool, got {type(value).__name__}")
    return value


def _check_name(value: object, label: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ValueError(f"{label} must be a non-empty string")
    return value


def _check_int_vec(
    value: object,
    length: int,
    label: str,
    lo: int | None = None,
    hi: int | None = None,
    *,
    require_tuple: bool = False,
) -> tuple[int, ...]:
    allowed = tuple if require_tuple else (tuple, list)
    if not isinstance(value, allowed) or len(value) != length:
        kind = "tuple" if require_tuple else "sequence"
        raise ValueError(f"{label} must be a {length}-element {kind} of ints")
    return tuple(_check_int(v, f"{label}[{i}]", lo, hi) for i, v in enumerate(value))


def _check_float(value: object, label: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not isfinite(value):
        raise ValueError(f"{label} must be a finite number")
    return float(value)


def _check_point3(value: object, label: str) -> tuple[float, float, float]:
    if not isinstance(value, (tuple, list)) or len(value) != 3:
        raise ValueError(f"{label} must be a 3D point")
    return (
        _check_float(value[0], f"{label}[0]"),
        _check_float(value[1], f"{label}[1]"),
        _check_float(value[2], f"{label}[2]"),
    )


def _check_joint(
    pads: object, faces: object, hold: object, label: str
) -> tuple[int, int, int | None]:
    p = _check_int(pads, f"{label}.pads", 1)
    f = _check_int(faces, f"{label}.faces", 1)
    if hold is None:
        return p, f, None
    h = _check_int(hold, f"{label}.hold", 1, p * f)
    return p, f, h


def _cross(
    a: tuple[float, float, float], b: tuple[float, float, float]
) -> tuple[float, float, float]:
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def _face_normal(
    face: list[tuple[float, float, float]], label: str
) -> tuple[float, float, float]:
    p0 = face[0]
    best_n: tuple[float, float, float] | None = None
    best_d = 0.0
    for i in range(1, len(face) - 1):
        c = _cross(meridian.sub(face[i], p0), meridian.sub(face[i + 1], p0))
        d = sqrt(meridian.dot(c, c))
        if d > best_d:
            best_d = d
            best_n = c
    if best_n is None or best_d <= 1e-8:
        raise ValueError(f"degenerate face in {label}")
    return (best_n[0] / best_d, best_n[1] / best_d, best_n[2] / best_d)


def _validate_solid(
    faces_in: object,
    size: tuple[int, int, int],
    label: str,
) -> list[tuple[list[tuple[float, float, float]], tuple[float, float, float]]]:
    if not isinstance(faces_in, (list, tuple)) or len(faces_in) < 4:
        raise ValueError(f"{label} must have at least 4 faces to form a closed solid")

    raw_faces: list[list[tuple[float, float, float]]] = []
    all_points: list[tuple[float, float, float]] = []
    for fi, face in enumerate(faces_in):
        if not isinstance(face, (list, tuple)) or len(face) < 3:
            raise ValueError(f"{label} face {fi} must have at least 3 vertices")
        pts = [_check_point3(p, f"{label}.face[{fi}][{pi}]") for pi, p in enumerate(face)]
        for p in pts:
            for k in range(3):
                if p[k] < -_BOUNDS_EPS or p[k] > size[k] + _BOUNDS_EPS:
                    raise ValueError(
                        f"{label} clips outside volume [0, {size}] at {p}"
                    )
        raw_faces.append(pts)
        all_points.extend(pts)

    n_pts = len(all_points)
    mid = (
        sum(p[0] for p in all_points) / n_pts,
        sum(p[1] for p in all_points) / n_pts,
        sum(p[2] for p in all_points) / n_pts,
    )

    ordered: list[tuple[list[tuple[float, float, float]], tuple[float, float, float]]] = []
    for fi, face in enumerate(raw_faces):
        n = _face_normal(face, f"{label}[{fi}]")
        signed_mid = meridian.dot(n, meridian.sub(mid, face[0]))
        if abs(signed_mid) <= 1e-7:
            raise ValueError(f"zero-volume or degenerate solid in {label}")
        if signed_mid > 0:
            face = list(reversed(face))
            n = (-n[0], -n[1], -n[2])
        origin = face[0]
        for p in face:
            if abs(meridian.dot(n, meridian.sub(p, origin))) > 1e-4:
                raise ValueError(f"non-planar face {fi} in {label}")
        m = len(face)
        for i in range(m):
            e1 = meridian.sub(face[(i + 1) % m], face[i])
            if sqrt(meridian.dot(e1, e1)) <= 1e-6:
                raise ValueError(f"degenerate edge in {label}")
            e2 = meridian.sub(face[(i + 2) % m], face[(i + 1) % m])
            if meridian.dot(_cross(e1, e2), n) < -1e-6:
                raise ValueError(f"non-convex face {fi} in {label}")
        for p in all_points:
            if meridian.dot(n, meridian.sub(p, origin)) > 1e-5:
                raise ValueError(f"non-convex solid in {label}")
        ordered.append((face, n))

    # Verify the polyhedron is a closed outward manifold via directed edge pairing.
    grid: dict[tuple[int, int, int], list[int]] = {}
    unique: list[tuple[float, float, float]] = []

    def vertex_id(p: tuple[float, float, float]) -> int:
        gx = int(round(p[0] * 1e4))
        gy = int(round(p[1] * 1e4))
        gz = int(round(p[2] * 1e4))
        for dx in (-1, 0, 1):
            for dy in (-1, 0, 1):
                for dz in (-1, 0, 1):
                    for idx in grid.get((gx + dx, gy + dy, gz + dz), ()):
                        q = unique[idx]
                        if (
                            abs(p[0] - q[0]) < 1e-5
                            and abs(p[1] - q[1]) < 1e-5
                            and abs(p[2] - q[2]) < 1e-5
                        ):
                            return idx
        idx = len(unique)
        unique.append(p)
        grid.setdefault((gx, gy, gz), []).append(idx)
        return idx

    edges: dict[tuple[int, int], int] = {}
    for face, _ in ordered:
        ids = [vertex_id(p) for p in face]
        if len(set(ids)) != len(ids):
            raise ValueError(f"duplicate vertex in face of {label}")
        m = len(ids)
        for i in range(m):
            edge = (ids[i], ids[(i + 1) % m])
            edges[edge] = edges.get(edge, 0) + 1

    for (u, v), count in edges.items():
        if count != 1 or edges.get((v, u), 0) != 1:
            raise ValueError(f"solid is not a closed manifold in {label}")

    return ordered


def _prepare_outline(
    outline: object, label: str
) -> tuple[list[tuple[float, float]], list[tuple[float, float]], float]:
    if not isinstance(outline, (list, tuple)) or len(outline) < 3:
        raise ValueError(f"outline in {label} must have at least 3 2D points")
    pts: list[tuple[float, float]] = []
    for i, pt in enumerate(outline):
        if not isinstance(pt, (list, tuple)) or len(pt) != 2:
            raise ValueError(f"outline[{i}] in {label} must be a 2D point")
        pts.append((_check_float(pt[0], f"{label}.outline[{i}][0]"), _check_float(pt[1], f"{label}.outline[{i}][1]")))

    area2 = sum(a[0] * b[1] - a[1] * b[0] for a, b in zip(pts, pts[1:] + pts[:1]))
    if abs(area2) <= 1e-8:
        raise ValueError(f"degenerate zero-area outline in {label}")
    if area2 < 0:
        pts.reverse()

    n = len(pts)
    tangents: list[tuple[float, float]] = []
    normals: list[tuple[float, float]] = []
    lengths: list[float] = []
    for i in range(n):
        a = pts[i]
        b = pts[(i + 1) % n]
        u, v = b[0] - a[0], b[1] - a[1]
        length = hypot(u, v)
        if length <= 1e-6:
            raise ValueError(f"degenerate edge in outline of {label}")
        tangents.append((u / length, v / length))
        normals.append((-v / length, u / length))
        lengths.append(length)

    offsets: list[tuple[float, float]] = []
    for i in range(n):
        prev_t = tangents[i - 1]
        curr_t = tangents[i]
        turn = prev_t[0] * curr_t[1] - prev_t[1] * curr_t[0]
        if turn < -1e-6:
            raise ValueError(f"outline must be convex in {label}")
        a = normals[i - 1]
        b = normals[i]
        denom = 1.0 + a[0] * b[0] + a[1] * b[1]
        if denom <= 1e-6:
            raise ValueError(f"degenerate corner in outline of {label}")
        offsets.append(((a[0] + b[0]) / denom, (a[1] + b[1]) / denom))

    s_max = float("inf")
    for i in range(n):
        tx, ty = tangents[i]
        d0 = offsets[i]
        d1 = offsets[(i + 1) % n]
        rate = (tx * d0[0] + ty * d0[1]) - (tx * d1[0] + ty * d1[1])
        if rate > 1e-12:
            s_max = min(s_max, lengths[i] / rate)
    return pts, offsets, s_max


def _solid_aabb(
    solid: list[tuple[list[tuple[float, float, float]], tuple[float, float, float]]]
) -> tuple[tuple[float, float, float], tuple[float, float, float]]:
    xs = [p[0] for face, _ in solid for p in face]
    ys = [p[1] for face, _ in solid for p in face]
    zs = [p[2] for face, _ in solid for p in face]
    return (min(xs), min(ys), min(zs)), (max(xs), max(ys), max(zs))


def _box_faces(
    lo: tuple[float, float, float], hi: tuple[float, float, float]
) -> list[list[tuple[float, float, float]]]:
    x0, y0, z0 = lo
    x1, y1, z1 = hi
    return [
        [(x0, y0, z0), (x0, y0, z1), (x0, y1, z1), (x0, y1, z0)],
        [(x1, y0, z0), (x1, y1, z0), (x1, y1, z1), (x1, y0, z1)],
        [(x0, y0, z0), (x1, y0, z0), (x1, y0, z1), (x0, y0, z1)],
        [(x0, y1, z0), (x0, y1, z1), (x1, y1, z1), (x1, y1, z0)],
        [(x0, y0, z0), (x0, y1, z0), (x1, y1, z0), (x1, y0, z0)],
        [(x0, y0, z1), (x1, y0, z1), (x1, y1, z1), (x0, y1, z1)],
    ]


def _clip_polyhedron(
    faces: list[list[tuple[float, float, float]]],
    plane_point: tuple[float, float, float],
    plane_normal: tuple[float, float, float],
    tol: float = 0.0,
) -> list[list[tuple[float, float, float]]]:
    def signed_dist(p: tuple[float, float, float]) -> float:
        return meridian.dot(plane_normal, meridian.sub(p, plane_point)) - tol

    all_d = [signed_dist(p) for face in faces for p in face]
    if all(d <= 1e-9 for d in all_d):
        return faces
    if all(d > 1e-9 for d in all_d):
        return []

    new_faces: list[list[tuple[float, float, float]]] = []
    cap_raw: list[tuple[float, float, float]] = []

    for face in faces:
        clipped: list[tuple[float, float, float]] = []
        n_verts = len(face)
        for i in range(n_verts):
            a = face[i]
            b = face[(i + 1) % n_verts]
            da = signed_dist(a)
            db = signed_dist(b)
            in_a = da <= 1e-9
            in_b = db <= 1e-9
            if in_a:
                clipped.append(a)
            if in_a != in_b:
                t = da / (da - db)
                hit = (
                    a[0] + t * (b[0] - a[0]),
                    a[1] + t * (b[1] - a[1]),
                    a[2] + t * (b[2] - a[2]),
                )
                clipped.append(hit)

        dedup: list[tuple[float, float, float]] = []
        for p in clipped:
            if not dedup or (
                abs(p[0] - dedup[-1][0]) > 1e-8
                or abs(p[1] - dedup[-1][1]) > 1e-8
                or abs(p[2] - dedup[-1][2]) > 1e-8
            ):
                dedup.append(p)
        if len(dedup) > 1 and (
            abs(dedup[0][0] - dedup[-1][0]) <= 1e-8
            and abs(dedup[0][1] - dedup[-1][1]) <= 1e-8
            and abs(dedup[0][2] - dedup[-1][2]) <= 1e-8
        ):
            dedup.pop()

        for p in dedup:
            if abs(signed_dist(p)) <= 1e-6:
                cap_raw.append(p)
        if len(dedup) >= 3:
            new_faces.append(dedup)

    cap_pts: list[tuple[float, float, float]] = []
    for p in cap_raw:
        if all(
            abs(p[0] - q[0]) > 1e-7 or abs(p[1] - q[1]) > 1e-7 or abs(p[2] - q[2]) > 1e-7
            for q in cap_pts
        ):
            cap_pts.append(p)

    if len(cap_pts) >= 3:
        m = len(cap_pts)
        cx = sum(p[0] for p in cap_pts) / m
        cy = sum(p[1] for p in cap_pts) / m
        cz = sum(p[2] for p in cap_pts) / m
        center = (cx, cy, cz)
        axis_idx = min(range(3), key=lambda k: abs(plane_normal[k]))
        ref = (
            1.0 if axis_idx == 0 else 0.0,
            1.0 if axis_idx == 1 else 0.0,
            1.0 if axis_idx == 2 else 0.0,
        )
        u_raw = _cross(plane_normal, ref)
        u_len = sqrt(meridian.dot(u_raw, u_raw))
        u = (u_raw[0] / u_len, u_raw[1] / u_len, u_raw[2] / u_len)
        v = _cross(plane_normal, u)
        cap_pts.sort(
            key=lambda p: atan2(
                meridian.dot(meridian.sub(p, center), v),
                meridian.dot(meridian.sub(p, center), u),
            )
        )
        new_faces.append(cap_pts)

    return new_faces if len(new_faces) >= 4 else []


def _polyhedron_center(
    faces: list[list[tuple[float, float, float]]]
) -> tuple[float, float, float]:
    pts = [p for face in faces for p in face]
    n = len(pts)
    return (
        sum(p[0] for p in pts) / n,
        sum(p[1] for p in pts) / n,
        sum(p[2] for p in pts) / n,
    )


def _clip_solid_to_box(
    solid: list[tuple[list[tuple[float, float, float]], tuple[float, float, float]]],
    aabb: tuple[tuple[float, float, float], tuple[float, float, float]],
    lo: tuple[float, float, float],
    hi: tuple[float, float, float],
) -> list[list[tuple[float, float, float]]]:
    for k in range(3):
        if aabb[1][k] <= lo[k] or aabb[0][k] >= hi[k]:
            return []
    faces = _box_faces(lo, hi)
    for face, n in solid:
        faces = _clip_polyhedron(faces, face[0], n, tol=0.0)
        if not faces:
            return []
    mid = _polyhedron_center(faces)
    for k in range(3):
        if mid[k] <= lo[k] + 1e-9 or mid[k] >= hi[k] - 1e-9:
            return []
    if not all(meridian.dot(n, meridian.sub(mid, face[0])) < -1e-9 for face, n in solid):
        return []
    return faces


def _solid_intersects_box(
    solid: list[tuple[list[tuple[float, float, float]], tuple[float, float, float]]],
    aabb: tuple[tuple[float, float, float], tuple[float, float, float]],
    lo: tuple[float, float, float],
    hi: tuple[float, float, float],
) -> bool:
    for k in range(3):
        if aabb[1][k] <= lo[k] or aabb[0][k] >= hi[k]:
            return False
    center = ((lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5)
    if all(meridian.dot(n, meridian.sub(center, face[0])) < -1e-9 for face, n in solid):
        return True
    for face, _ in solid:
        for p in face:
            if (
                lo[0] + 1e-9 < p[0] < hi[0] - 1e-9
                and lo[1] + 1e-9 < p[1] < hi[1] - 1e-9
                and lo[2] + 1e-9 < p[2] < hi[2] - 1e-9
            ):
                return True
    return bool(_clip_solid_to_box(solid, aabb, lo, hi))


def _solids_touch(
    s1: list[tuple[list[tuple[float, float, float]], tuple[float, float, float]]],
    aabb1: tuple[tuple[float, float, float], tuple[float, float, float]],
    s2: list[tuple[list[tuple[float, float, float]], tuple[float, float, float]]],
    aabb2: tuple[tuple[float, float, float], tuple[float, float, float]],
    tol: float = _TOUCH_TOL,
) -> bool:
    lo = (
        max(aabb1[0][0], aabb2[0][0]) - tol,
        max(aabb1[0][1], aabb2[0][1]) - tol,
        max(aabb1[0][2], aabb2[0][2]) - tol,
    )
    hi = (
        min(aabb1[1][0], aabb2[1][0]) + tol,
        min(aabb1[1][1], aabb2[1][1]) + tol,
        min(aabb1[1][2], aabb2[1][2]) + tol,
    )
    for k in range(3):
        if hi[k] <= lo[k] + 1e-7:
            return False
    faces = _box_faces(lo, hi)
    for face, n in s1:
        faces = _clip_polyhedron(faces, face[0], n, tol=tol)
        if not faces:
            return False
    for face, n in s2:
        faces = _clip_polyhedron(faces, face[0], n, tol=tol)
        if not faces:
            return False
    mid = _polyhedron_center(faces)
    return all(
        meridian.dot(n, meridian.sub(mid, face[0])) < tol - 1e-9 for face, n in s1
    ) and all(
        meridian.dot(n, meridian.sub(mid, face[0])) < tol - 1e-9 for face, n in s2
    )


class Frame(meridian.Model):
    """Single rigid coordinate frame holding continuous convex 3D solids."""

    def __init__(
        self,
        size: tuple[int, int, int],
        *,
        index: int = 0,
        mm: int = 200,
        split: int = 0,
        base: str = "chassis",
        release: bool = True,
        attach: dict[str, object] | None = None,
        drive_base: bool = False,
    ) -> None:
        super().__init__()
        self.size = _check_int_vec(size, 3, "size", 1, _SIZE_MAX)
        self.index = _check_int(index, "index", 0)
        self.mm = _check_int(mm, "mm", 1)
        self.split = _check_int(split, "split", 0, self.size[1] - 1)
        if self.index > 0 and self.split != 0:
            raise ValueError("segment split must always be 0")
        self.base = _check_name(base, "base")
        self.release = _check_bool(release, "release")
        if self.index > 0 and not self.release:
            raise ValueError("segment release must always be True")
        self.names: list[str] = [self.base]
        self.drive: list[str] = [self.base] if _check_bool(drive_base, "drive") else []
        self.links: list[tuple[str, str, int, int, int | None]] = []
        self.barrels: list[tuple[tuple[int, int, int], tuple[int, int, int], int]] = []
        self.attach: dict[str, object] | None = attach
        self.rigid = self.base
        self.role = 1

    def member(
        self,
        name: str,
        parent: str | None = None,
        *,
        pads: int = 2,
        faces: int = 4,
        hold: int | None = None,
        drive: bool = False,
    ) -> None:
        """Select a mechanical member and reset role to 1.

        Registers a structural link to ``parent`` (or ``self.base``) on first
        introduction. Existing members (including ``self.base``) may be
        reselected without registering a duplicate link.
        """
        member_name = _check_name(name, "name")
        is_drive = _check_bool(drive, "drive")
        if member_name in self.names:
            if parent is not None:
                raise ValueError(
                    f"member {member_name!r} already registered; use link() for extra connections"
                )
            if is_drive and member_name not in self.drive:
                self.drive.append(member_name)
        else:
            parent_name = self.base if parent is None else _check_name(parent, "parent")
            if parent_name == member_name:
                raise ValueError(f"member {member_name!r} cannot be its own parent")
            p, f, h = _check_joint(pads, faces, hold, f"member({member_name!r})")
            self.names.append(member_name)
            self.links.append((parent_name, member_name, p, f, h))
            if is_drive:
                self.drive.append(member_name)
        self.rigid = member_name
        self.role = 1

    def link(
        self,
        parent: str,
        child: str,
        pads: int = 2,
        faces: int = 4,
        hold: int | None = None,
    ) -> None:
        """Register an additional structural connection between two members."""
        parent_name = _check_name(parent, "parent")
        child_name = _check_name(child, "child")
        if parent_name == child_name:
            raise ValueError(f"self-link is not allowed for {parent_name!r}")
        p, f, h = _check_joint(pads, faces, hold, f"link({parent_name!r}, {child_name!r})")
        pair = {parent_name, child_name}
        for existing_parent, existing_child, _, _, _ in self.links:
            if {existing_parent, existing_child} == pair:
                raise ValueError(
                    f"duplicate structural link between {parent_name!r} and {child_name!r}"
                )
        self.links.append((parent_name, child_name, p, f, h))

    def barrel(
        self,
        lo: tuple[int, int, int],
        hi: tuple[int, int, int],
        axis: int = 0,
    ) -> None:
        """Append a functional weapon barrel path in local integer cell bounds."""
        lo_t = _check_int_vec(lo, 3, "barrel.lo", _UINT8_MIN, _SIZE_MAX)
        hi_t = _check_int_vec(hi, 3, "barrel.hi", 1, _SIZE_MAX)
        ax = _check_int(axis, "barrel.axis", 0, 2)
        for k in range(3):
            if lo_t[k] >= hi_t[k]:
                raise ValueError(f"barrel.lo[{k}] ({lo_t[k]}) must be < barrel.hi[{k}] ({hi_t[k]})")
            if hi_t[k] > self.size[k]:
                raise ValueError(
                    f"barrel.hi[{k}] ({hi_t[k]}) exceeds frame size[{k}] ({self.size[k]})"
                )
        self.barrels.append((lo_t, hi_t, ax))

    def add(self, mat: int, faces: list[list[tuple[float, float, float]]], label: str) -> None:
        """Add a closed convex polyhedron within [0, size] to the active member."""
        mat_id = _check_int(mat, "mat", _MAT_MIN, _MAT_MAX)
        role_id = _check_int(self.role, "role", _ROLE_MIN, _ROLE_MAX)
        lbl = _check_name(label, "label")
        if self.rigid not in self.names:
            raise ValueError(f"active rigid member {self.rigid!r} is not registered in frame")
        ordered = _validate_solid(faces, self.size, lbl)
        self.parts[self.rigid, mat_id, role_id].append(ordered)

    def extrusion(
        self,
        mat: int,
        axis: int,
        low: float,
        high: float,
        outline: list[tuple[float, float]],
        bevel: float = 0,
        label: str = "panel",
    ) -> None:
        """Extrude a convex 2D profile in cyclic coordinates along ``axis``."""
        ax = _check_int(axis, "axis", 0, 2)
        lo_v = _check_float(low, "low")
        hi_v = _check_float(high, "high")
        if hi_v <= lo_v + 1e-6:
            raise ValueError(f"extrusion high ({hi_v}) must be > low ({lo_v}) in {label}")
        bev = _check_float(bevel, "bevel")
        if bev < 0:
            raise ValueError(f"bevel must be >= 0, got {bev}")
        lbl = _check_name(label, "label")

        pts, offsets, s_max = _prepare_outline(outline, lbl)
        mx = sum(x for x, _ in pts) / len(pts)
        my = sum(y for _, y in pts) / len(pts)
        wx = max(abs(x - mx) for x, _ in pts)
        wy = max(abs(y - my) for _, y in pts)

        c = min(bev, (hi_v - lo_v) * 0.38, wx * 0.32, wy * 0.32, s_max * 0.38)
        if c <= 1e-6:
            c = 0.0

        def ring(depth: float, shrink: float) -> list[tuple[float, float, float]]:
            verts: list[tuple[float, float, float]] = []
            for (x, y), (dx, dy) in zip(pts, offsets):
                v = (depth, x + dx * shrink, y + dy * shrink)
                if ax == 0:
                    verts.append(v)
                elif ax == 1:
                    verts.append((v[2], v[0], v[1]))
                else:
                    verts.append((v[1], v[2], v[0]))
            return verts

        sections = (
            [(lo_v, c), (lo_v + c, 0.0), (hi_v - c, 0.0), (hi_v, c)]
            if c > 0.0
            else [(lo_v, 0.0), (hi_v, 0.0)]
        )
        rings = [ring(depth, shrink) for depth, shrink in sections]
        faces: list[list[tuple[float, float, float]]] = [rings[0], rings[-1]]
        for r, s in itertools.pairwise(rings):
            for i in range(len(r)):
                faces.append([r[i - 1], r[i], s[i], s[i - 1]])
        self.add(mat, faces, lbl)

    def box(
        self,
        mat: int,
        lo: tuple[float, float, float],
        hi: tuple[float, float, float],
        bevel: float = 0,
        cut: float = 0,
        axis: int = 1,
        label: str = "panel",
    ) -> None:
        """Add an axis-aligned box with optional chamfered corners and bevel."""
        lo_p = _check_point3(lo, "box.lo")
        hi_p = _check_point3(hi, "box.hi")
        for k in range(3):
            if hi_p[k] <= lo_p[k] + 1e-6:
                raise ValueError(f"box.hi[{k}] ({hi_p[k]}) must be > box.lo[{k}] ({lo_p[k]})")
        ax = _check_int(axis, "box.axis", 0, 2)
        c = _check_float(cut, "box.cut")
        if c < 0:
            raise ValueError(f"cut must be >= 0, got {c}")
        a, b = (ax + 1) % 3, (ax + 2) % 3
        self.extrusion(
            mat,
            ax,
            lo_p[ax],
            hi_p[ax],
            meridian.rect(lo_p[a], lo_p[b], hi_p[a], hi_p[b], c),
            bevel,
            label,
        )

    def cylinder(
        self,
        mat: int,
        axis: int,
        lo: float,
        hi: float,
        x: float,
        y: float,
        r: float,
        sides: int = 12,
        bevel: float = 0,
        label: str = "rotor",
    ) -> None:
        """Add a regular polygonal cylinder extruded along ``axis``."""
        ax = _check_int(axis, "cylinder.axis", 0, 2)
        cx = _check_float(x, "cylinder.x")
        cy = _check_float(y, "cylinder.y")
        rad = _check_float(r, "cylinder.r")
        if rad <= 1e-6:
            raise ValueError(f"cylinder radius must be > 0, got {rad}")
        n_sides = _check_int(sides, "cylinder.sides", 3)
        outline = [
            (
                cx + rad * cos((i + 0.5) * 2.0 * pi / n_sides),
                cy + rad * sin((i + 0.5) * 2.0 * pi / n_sides),
            )
            for i in range(n_sides)
        ]
        self.extrusion(mat, ax, lo, hi, outline, bevel, label)

    def arc(
        self,
        mat: int,
        x: float,
        y: float,
        z0: float,
        z1: float,
        inner: float,
        outer: float,
        a: float,
        b: float,
        bevel: float = 0,
    ) -> None:
        """Add a convex Z-extruded annular sector between angles ``a`` and ``b``."""
        cx = _check_float(x, "arc.x")
        cy = _check_float(y, "arc.y")
        r_in = _check_float(inner, "arc.inner")
        r_out = _check_float(outer, "arc.outer")
        ang_a = _check_float(a, "arc.a")
        ang_b = _check_float(b, "arc.b")
        if r_in <= 1e-6:
            raise ValueError(f"arc inner radius must be > 0, got {r_in}")
        if r_out <= r_in + 1e-6:
            raise ValueError(f"arc outer ({r_out}) must be > inner ({r_in})")
        span = abs(ang_b - ang_a)
        if span <= 1e-5 or span >= pi - 1e-5:
            raise ValueError(f"arc angular span must be in (0, pi), got {span}")
        outline = [
            (cx + r * cos(t), cy + r * sin(t))
            for t, r in ((ang_a, r_in), (ang_a, r_out), (ang_b, r_out), (ang_b, r_in))
        ]
        self.extrusion(mat, 2, z0, z1, outline, bevel, "arc")

    def tube(
        self,
        mat: int,
        p: tuple[float, float, float],
        q: tuple[float, float, float],
        radius: float,
        sides: int = 8,
    ) -> None:
        """Add a closed cylindrical tube connecting 3D points ``p`` and ``q``."""
        p0 = _check_point3(p, "tube.p")
        q0 = _check_point3(q, "tube.q")
        rad = _check_float(radius, "tube.radius")
        if rad <= 1e-6:
            raise ValueError(f"tube radius must be > 0, got {rad}")
        n_sides = _check_int(sides, "tube.sides", 3)
        d = meridian.sub(q0, p0)
        if sqrt(meridian.dot(d, d)) <= 1e-6:
            raise ValueError("tube endpoints must be distinct")
        super().tube(mat, p0, q0, rad, n_sides)

    def _validate_barrels(self) -> None:
        if not self.barrels:
            return
        weapon_solids: list[
            tuple[
                list[tuple[list[tuple[float, float, float]], tuple[float, float, float]]],
                tuple[tuple[float, float, float], tuple[float, float, float]],
            ]
        ] = []
        for (_, _, role), solids in self.parts.items():
            if role == 4:
                for solid in solids:
                    weapon_solids.append((solid, _solid_aabb(solid)))

        n_ws = len(weapon_solids)
        adj: list[list[int]] = [[] for _ in range(n_ws)]
        for i in range(n_ws):
            s1, aabb1 = weapon_solids[i]
            for j in range(i + 1, n_ws):
                s2, aabb2 = weapon_solids[j]
                if _solids_touch(s1, aabb1, s2, aabb2):
                    adj[i].append(j)
                    adj[j].append(i)

        comp_id = [-1] * n_ws
        next_comp = 0
        for i in range(n_ws):
            if comp_id[i] != -1:
                continue
            stack = [i]
            comp_id[i] = next_comp
            while stack:
                cur = stack.pop()
                for nxt in adj[cur]:
                    if comp_id[nxt] == -1:
                        comp_id[nxt] = next_comp
                        stack.append(nxt)
            next_comp += 1

        for bi, entry in enumerate(self.barrels):
            if not isinstance(entry, tuple) or len(entry) != 3:
                raise ValueError(f"barrel[{bi}] must be a (lo, hi, axis) tuple")
            lo_raw, hi_raw, axis_raw = entry
            lo = _check_int_vec(lo_raw, 3, f"barrel[{bi}].lo", _UINT8_MIN, _SIZE_MAX)
            hi = _check_int_vec(hi_raw, 3, f"barrel[{bi}].hi", 1, _SIZE_MAX)
            ax = _check_int(axis_raw, f"barrel[{bi}].axis", 0, 2)
            for k in range(3):
                if lo[k] >= hi[k]:
                    raise ValueError(f"barrel[{bi}] has empty bounds along axis {k}")
                if hi[k] > self.size[k]:
                    raise ValueError(f"barrel[{bi}] exceeds frame size along axis {k}")

            if not weapon_solids:
                raise ValueError(f"barrel[{bi}] requires role=4 weapon geometry")

            barrel_lo = (float(lo[0]), float(lo[1]), float(lo[2]))
            barrel_hi = (float(hi[0]), float(hi[1]), float(hi[2]))

            overlapping: list[int] = []
            intervals: list[tuple[float, float]] = []
            for idx, (solid, aabb) in enumerate(weapon_solids):
                clipped = _clip_solid_to_box(solid, aabb, barrel_lo, barrel_hi)
                if clipped:
                    overlapping.append(idx)
                    coords = [p[ax] for face in clipped for p in face]
                    intervals.append((min(coords), max(coords)))

            if not overlapping:
                raise ValueError(f"barrel[{bi}] has no overlapping role=4 weapon geometry")

            # Every integer cell in the barrel volume must intersect role=4 geometry.
            for ix in range(lo[0], hi[0]):
                for iy in range(lo[1], hi[1]):
                    for iz in range(lo[2], hi[2]):
                        c_lo = (ix + _CELL_EPS, iy + _CELL_EPS, iz + _CELL_EPS)
                        c_hi = (ix + 1.0 - _CELL_EPS, iy + 1.0 - _CELL_EPS, iz + 1.0 - _CELL_EPS)
                        if not any(
                            _solid_intersects_box(
                                weapon_solids[idx][0], weapon_solids[idx][1], c_lo, c_hi
                            )
                            for idx in overlapping
                        ):
                            raise ValueError(
                                f"barrel[{bi}] cell ({ix}, {iy}, {iz}) lacks role=4 support"
                            )

            # All role=4 solids supporting the barrel must belong to one connected cluster.
            comps = {comp_id[idx] for idx in overlapping}
            if len(comps) > 1:
                raise ValueError(
                    f"barrel[{bi}] role=4 geometry is disconnected across {len(comps)} parts"
                )

            # Longitudinal coverage along the barrel axis must have no internal air gap.
            intervals.sort()
            merged: list[tuple[float, float]] = [intervals[0]]
            for start, end in intervals[1:]:
                prev_start, prev_end = merged[-1]
                if start <= prev_end + _TOUCH_TOL:
                    merged[-1] = (prev_start, max(prev_end, end))
                else:
                    merged.append((start, end))
            if len(merged) != 1:
                raise ValueError(f"barrel[{bi}] has a longitudinal gap in role=4 geometry")
            span_lo, span_hi = merged[0]
            for plane in range(lo[ax] + 1, hi[ax]):
                if not (span_lo <= plane - _CELL_EPS and span_hi >= plane + _CELL_EPS):
                    raise ValueError(
                        f"barrel[{bi}] role=4 geometry does not bridge slice plane {plane}"
                    )

    def validate(self) -> Frame:
        """Validate frame bounds, member links, solids, and barrel geometry."""
        self.size = _check_int_vec(self.size, 3, "size", 1, _SIZE_MAX, require_tuple=True)
        _check_int(self.index, "index", 0)
        _check_int(self.mm, "mm", 1)
        _check_int(self.split, "split", 0, self.size[1] - 1)
        if self.index > 0 and self.split != 0:
            raise ValueError(f"frame {self.index} segment split must be 0, got {self.split}")
        _check_name(self.base, "base")
        _check_bool(self.release, "release")
        if self.index > 0 and not self.release:
            raise ValueError(f"frame {self.index} segment release must be True")

        if not isinstance(self.names, list) or not self.names or self.names[0] != self.base:
            raise ValueError("names must be a list starting with base")
        name_set: set[str] = set()
        for nm in self.names:
            _check_name(nm, "names entry")
            if nm in name_set:
                raise ValueError(f"duplicate member name {nm!r}")
            name_set.add(nm)

        if self.rigid not in name_set:
            raise ValueError(f"active rigid member {self.rigid!r} is not in names")
        _check_int(self.role, "role", _ROLE_MIN, _ROLE_MAX)

        if not isinstance(self.drive, list):
            raise TypeError("drive must be a list of member names")
        seen_drive: set[str] = set()
        for nm in self.drive:
            if nm not in name_set:
                raise ValueError(f"drive member {nm!r} is not registered in frame")
            if nm in seen_drive:
                raise ValueError(f"duplicate drive member {nm!r}")
            seen_drive.add(nm)

        if not isinstance(self.links, list):
            raise TypeError("links must be a list")
        adj: dict[str, set[str]] = {nm: set() for nm in self.names}
        seen_pairs: set[frozenset[str]] = set()
        for li, link in enumerate(self.links):
            if not isinstance(link, tuple) or len(link) != 5:
                raise ValueError(f"links[{li}] must be a 5-tuple")
            parent_name, child_name, pads, faces, hold = link
            _check_name(parent_name, f"links[{li}].parent")
            _check_name(child_name, f"links[{li}].child")
            if parent_name == child_name:
                raise ValueError(f"links[{li}] cannot self-link {parent_name!r}")
            if parent_name not in name_set:
                raise ValueError(f"links[{li}] unknown parent member {parent_name!r}")
            if child_name not in name_set:
                raise ValueError(f"links[{li}] unknown child member {child_name!r}")
            _check_joint(pads, faces, hold, f"links[{li}]")
            pair = frozenset((parent_name, child_name))
            if pair in seen_pairs:
                raise ValueError(f"duplicate link between {parent_name!r} and {child_name!r}")
            seen_pairs.add(pair)
            adj[parent_name].add(child_name)
            adj[child_name].add(parent_name)

        visited: set[str] = {self.base}
        stack = [self.base]
        while stack:
            cur = stack.pop()
            for nxt in adj[cur]:
                if nxt not in visited:
                    visited.add(nxt)
                    stack.append(nxt)
        unreached = [nm for nm in self.names if nm not in visited]
        if unreached:
            raise ValueError(f"members disconnected from base {self.base!r}: {unreached}")

        for key, solids in self.parts.items():
            if not isinstance(key, tuple) or len(key) != 3:
                raise ValueError(f"parts key must be (rigid, mat, role), got {key!r}")
            rigid, mat, role = key
            if rigid not in name_set:
                raise ValueError(f"parts references unknown member {rigid!r}")
            _check_int(mat, "parts mat", _MAT_MIN, _MAT_MAX)
            _check_int(role, "parts role", _ROLE_MIN, _ROLE_MAX)
            if not isinstance(solids, list):
                raise TypeError(f"parts[{key!r}] must be a list of solids")
            for si, solid in enumerate(solids):
                if not isinstance(solid, list) or len(solid) < 4:
                    raise ValueError(f"parts[{key!r}][{si}] is not a closed solid")
                _validate_solid([face for face, _ in solid], self.size, f"parts[{key!r}][{si}]")

        self._validate_barrels()
        return self


class Model(Frame):
    """Root art model holding the primary chassis, core, segments, and legs."""

    def __init__(
        self,
        kind: str,
        size: tuple[int, int, int],
        mm: int = 200,
        core: tuple[int, int, int, int] | None = None,
        split: int = 0,
        base: str = "chassis",
        release: bool = True,
    ) -> None:
        self.kind = _check_name(kind, "kind")
        super().__init__(
            size,
            index=0,
            mm=mm,
            split=split,
            base=base,
            release=release,
            attach=None,
            drive_base=False,
        )
        if core is None:
            raise ValueError("core is required as (x, y, z, side)")
        cx, cy, cz, side = _check_int_vec(core, 4, "core", _UINT8_MIN, _SIZE_MAX)
        if side < 1:
            raise ValueError(f"core side must be >= 1, got {side}")
        if cx + side > self.size[0] or cy + side > self.size[1] or cz + side > self.size[2]:
            raise ValueError(
                f"core ({cx}, {cy}, {cz}, {side}) exceeds root volume {self.size}"
            )
        if self.split > 0 and cy < self.split < cy + side:
            raise ValueError(
                f"core Y span [{cy}, {cy + side}] must not straddle split={self.split}"
            )

        self.core: tuple[int, int, int, int] = (cx, cy, cz, side)
        self.frames: list[Frame] = [self]
        self.wheel_radius: int = 0
        self.rear_trailer: bool = False
        self.fuel: tuple[int, int, int] | None = None
        self.legs: list[dict[str, object]] = []

        # Auto-add the core cube to base with role 2 CORE, then restore role 1.
        self.rigid = self.base
        self.role = 2
        self.box(
            meridian.CORE,
            (cx, cy, cz),
            (cx + side, cy + side, cz + side),
            bevel=0,
            cut=0,
            axis=1,
            label="core",
        )
        self.role = 1

    def _resolve_frame_id(
        self, ref: int | Frame, label: str, *, min_id: int = 0, max_id: int | None = None
    ) -> int:
        upper = len(self.frames) - 1 if max_id is None else max_id
        if isinstance(ref, Frame):
            idx = ref.index
            if idx < 0 or idx >= len(self.frames) or self.frames[idx] is not ref:
                raise ValueError(f"{label} references a Frame outside this Model")
            if idx < min_id or idx > upper:
                raise ValueError(f"{label} frame index {idx} out of range [{min_id}, {upper}]")
            return idx
        return _check_int(ref, label, min_id, upper)

    def segment(
        self,
        name: str,
        size: tuple[int, int, int],
        at: tuple[int, int, int],
        pivot: tuple[int, int, int],
        parent: int | Frame = 0,
        rot: tuple[int, int, int] = (0, 0, 0),
        turret: bool = False,
        drive: bool = False,
        carrier: int | Frame | None = None,
        pads: int = 2,
        faces: int = 4,
        hold: int | None = None,
    ) -> Frame:
        """Create and register a 1-based motion segment frame attached to this model."""
        if len(self.frames) >= _MAX_FRAMES:
            raise ValueError(f"model cannot exceed {_MAX_FRAMES} frames")
        seg_name = _check_name(name, "segment.name")
        seg_size = _check_int_vec(size, 3, "segment.size", 1, _SIZE_MAX)
        seg_at = _check_int_vec(at, 3, "segment.at", _I16_MIN, _I16_MAX)
        seg_pivot = _check_int_vec(pivot, 3, "segment.pivot", _UINT8_MIN, _SIZE_MAX)
        for k in range(3):
            if seg_pivot[k] > seg_size[k]:
                raise ValueError(
                    f"segment.pivot[{k}] ({seg_pivot[k]}) exceeds segment size[{k}] ({seg_size[k]})"
                )
        parent_id = self._resolve_frame_id(parent, "segment.parent", min_id=0)
        carrier_id = (
            parent_id
            if carrier is None
            else self._resolve_frame_id(carrier, "segment.carrier", min_id=0)
        )
        seg_rot = _check_int_vec(rot, 3, "segment.rot", -_TURN, _TURN)
        seg_turret = _check_bool(turret, "segment.turret")
        seg_drive = _check_bool(drive, "segment.drive")
        p, f, h = _check_joint(pads, faces, hold, f"segment({seg_name!r})")

        attach = {
            "at": seg_at,
            "pivot": seg_pivot,
            "parent": parent_id,
            "rot": seg_rot,
            "turret": seg_turret,
            "carrier": carrier_id,
            "pads": p,
            "faces": f,
            "hold": h,
        }
        frame = Frame(
            seg_size,
            index=len(self.frames),
            mm=self.mm,
            split=0,
            base=seg_name,
            release=True,
            attach=attach,
            drive_base=seg_drive,
        )
        self.frames.append(frame)
        return frame

    def carry(self, child: int | Frame, parent: int | Frame) -> None:
        """Bind a segment's physical carrier frame (including forward frame IDs)."""
        child_id = self._resolve_frame_id(child, "carry.child", min_id=1)
        carrier_id = self._resolve_frame_id(parent, "carry.parent", min_id=0)
        if carrier_id == child_id:
            raise ValueError(f"carry cannot bind frame {child_id} to itself")
        n_frames = len(self.frames)
        seen: set[int] = {child_id}
        cur = carrier_id
        while cur != 0:
            if cur in seen:
                raise ValueError(
                    f"carry({child_id}, {carrier_id}) creates a carrier cycle at frame {cur}"
                )
            seen.add(cur)
            attach = self.frames[cur].attach
            if attach is None:
                raise ValueError(f"frame {cur} is missing attach metadata")
            nxt = attach["carrier"]
            if not isinstance(nxt, int) or isinstance(nxt, bool):
                raise TypeError(f"frame {cur} attach.carrier must be an int")
            if nxt < 0 or nxt >= n_frames:
                raise ValueError(f"frame {cur} attach.carrier={nxt} out of range")
            cur = nxt
        child_attach = self.frames[child_id].attach
        if child_attach is None:
            raise ValueError(f"frame {child_id} is missing attach metadata")
        child_attach["carrier"] = carrier_id

    def leg(
        self,
        hip: tuple[int, int, int],
        knee: tuple[int, int, int],
        ankle: tuple[int, int, int],
        thigh: int | Frame,
        shin: int | Frame,
        foot: int | Frame,
        support: int,
        knee_ball: int | Frame | None = None,
        ankle_ball: int | Frame | None = None,
        phase: int = 0,
    ) -> None:
        """Register an articulated leg chain using signed i16 root rest anchors."""
        hip_t = _check_int_vec(hip, 3, "leg.hip", _I16_MIN, _I16_MAX)
        knee_t = _check_int_vec(knee, 3, "leg.knee", _I16_MIN, _I16_MAX)
        ankle_t = _check_int_vec(ankle, 3, "leg.ankle", _I16_MIN, _I16_MAX)
        if hip_t == knee_t:
            raise ValueError("leg.hip and leg.knee must be distinct")
        if knee_t == ankle_t:
            raise ValueError("leg.knee and leg.ankle must be distinct")
        if hip_t == ankle_t:
            raise ValueError("leg.hip and leg.ankle must be distinct")

        thigh_id = self._resolve_frame_id(thigh, "leg.thigh", min_id=1)
        shin_id = self._resolve_frame_id(shin, "leg.shin", min_id=1)
        foot_id = self._resolve_frame_id(foot, "leg.foot", min_id=1)
        knee_ball_id = (
            None
            if knee_ball is None
            else self._resolve_frame_id(knee_ball, "leg.knee_ball", min_id=1)
        )
        ankle_ball_id = (
            None
            if ankle_ball is None
            else self._resolve_frame_id(ankle_ball, "leg.ankle_ball", min_id=1)
        )

        ids = [
            seg_id
            for seg_id in (thigh_id, shin_id, foot_id, knee_ball_id, ankle_ball_id)
            if seg_id is not None
        ]
        if len(set(ids)) != len(ids):
            raise ValueError(f"leg segment IDs must be distinct, got {ids}")

        used = {
            seg_id
            for existing in self.legs
            for seg_id in (
                existing["thigh"],
                existing["shin"],
                existing["foot"],
                existing["knee_ball"],
                existing["ankle_ball"],
            )
            if seg_id is not None
        }
        overlap = used.intersection(ids)
        if overlap:
            raise ValueError(f"leg reuses segment IDs already assigned to another leg: {sorted(overlap)}")

        sup = _check_int(support, "leg.support", 0, _SUPPORT_MAX)
        ph = _check_int(phase, "leg.phase", 0, _PHASE_MAX)

        self.legs.append(
            {
                "hip": hip_t,
                "knee": knee_t,
                "ankle": ankle_t,
                "thigh": thigh_id,
                "shin": shin_id,
                "foot": foot_id,
                "support": sup,
                "knee_ball": knee_ball_id,
                "ankle_ball": ankle_ball_id,
                "phase": ph,
            }
        )

    def _validate_hierarchy(self, key: str, *, strict_earlier: bool = True) -> None:
        n_frames = len(self.frames)
        for idx in range(1, n_frames):
            seen: set[int] = {idx}
            cur = idx
            while cur != 0:
                attach = self.frames[cur].attach
                assert attach is not None
                nxt = attach[key]
                if not isinstance(nxt, int) or isinstance(nxt, bool):
                    raise TypeError(f"frame {cur} attach.{key} must be an int")
                if nxt < 0 or nxt >= n_frames:
                    raise ValueError(f"frame {cur} attach.{key}={nxt} out of range")
                if nxt == cur:
                    raise ValueError(
                        f"frame {cur} attach.{key}={nxt} cannot reference itself"
                    )
                if nxt in seen:
                    raise ValueError(f"cycle detected in attach.{key} chain at frame {nxt}")
                if strict_earlier and nxt >= cur:
                    raise ValueError(
                        f"frame {cur} attach.{key}={nxt} must reference an earlier frame (< {cur})"
                    )
                seen.add(nxt)
                cur = nxt

    def validate(self) -> Model:
        """Validate the complete model, all frames, attachments, core, fuel, and legs."""
        _check_name(self.kind, "kind")
        if self.index != 0:
            raise ValueError(f"root model index must be 0, got {self.index}")
        if self.attach is not None:
            raise ValueError("root model attach must be None")

        super().validate()

        cx, cy, cz, side = _check_int_vec(
            self.core, 4, "core", _UINT8_MIN, _SIZE_MAX, require_tuple=True
        )
        if side < 1:
            raise ValueError(f"core side must be >= 1, got {side}")
        if cx + side > self.size[0] or cy + side > self.size[1] or cz + side > self.size[2]:
            raise ValueError(f"core {self.core} exceeds root volume {self.size}")
        if self.split > 0 and cy < self.split < cy + side:
            raise ValueError(
                f"core Y span [{cy}, {cy + side}] must not straddle split={self.split}"
            )
        if not any(solids for (_, _, role), solids in self.parts.items() if role == 2):
            raise ValueError("root model must retain role=2 core geometry")

        _check_int(self.wheel_radius, "wheel_radius", _UINT8_MIN, _UINT8_MAX)
        _check_bool(self.rear_trailer, "rear_trailer")

        if self.fuel is not None:
            fx, fy, fz = _check_int_vec(
                self.fuel, 3, "fuel", _UINT8_MIN, _SIZE_MAX, require_tuple=True
            )
            if fx >= self.size[0] or fy >= self.size[1] or fz >= self.size[2]:
                raise ValueError(f"fuel {self.fuel} must lie inside root cells {self.size}")

        if not isinstance(self.frames, list) or not self.frames or self.frames[0] is not self:
            raise ValueError("frames must be a list starting with the root Model")

        n_frames = len(self.frames)
        if n_frames > _MAX_FRAMES:
            raise ValueError(f"model has {n_frames} frames, exceeding limit {_MAX_FRAMES}")
        for idx, frame in enumerate(self.frames):
            if not isinstance(frame, Frame):
                raise TypeError(f"frames[{idx}] must be a Frame")
            if frame.index != idx:
                raise ValueError(f"frames[{idx}].index must be {idx}, got {frame.index}")
            if frame.mm != self.mm:
                raise ValueError(
                    f"frames[{idx}].mm ({frame.mm}) must match root mm ({self.mm})"
                )
            if idx == 0:
                continue
            frame.validate()
            attach = frame.attach
            if not isinstance(attach, dict) or set(attach.keys()) != _ATTACH_KEYS:
                raise ValueError(f"frames[{idx}].attach must have keys {sorted(_ATTACH_KEYS)}")
            _check_int_vec(attach["at"], 3, f"frames[{idx}].attach.at", _I16_MIN, _I16_MAX, require_tuple=True)
            piv = _check_int_vec(
                attach["pivot"], 3, f"frames[{idx}].attach.pivot", _UINT8_MIN, _SIZE_MAX, require_tuple=True
            )
            for k in range(3):
                if piv[k] > frame.size[k]:
                    raise ValueError(
                        f"frames[{idx}].attach.pivot[{k}] ({piv[k]}) exceeds frame size[{k}] ({frame.size[k]})"
                    )
            parent_id = _check_int(attach["parent"], f"frames[{idx}].attach.parent", 0, n_frames - 1)
            carrier_id = _check_int(attach["carrier"], f"frames[{idx}].attach.carrier", 0, n_frames - 1)
            if parent_id >= idx:
                raise ValueError(
                    f"frames[{idx}].attach.parent ({parent_id}) must reference an earlier frame (< {idx})"
                )
            if carrier_id == idx:
                raise ValueError(
                    f"frames[{idx}].attach.carrier ({carrier_id}) cannot reference itself"
                )
            _check_int_vec(attach["rot"], 3, f"frames[{idx}].attach.rot", -_TURN, _TURN, require_tuple=True)
            _check_bool(attach["turret"], f"frames[{idx}].attach.turret")
            _check_joint(attach["pads"], attach["faces"], attach["hold"], f"frames[{idx}].attach")

        self._validate_hierarchy("parent", strict_earlier=True)
        self._validate_hierarchy("carrier", strict_earlier=False)

        if not isinstance(self.legs, list):
            raise TypeError("legs must be a list")
        used_leg_frames: set[int] = set()
        for li, leg in enumerate(self.legs):
            if not isinstance(leg, dict) or set(leg.keys()) != _LEG_KEYS:
                raise ValueError(f"legs[{li}] must have keys {sorted(_LEG_KEYS)}")
            hip = _check_int_vec(leg["hip"], 3, f"legs[{li}].hip", _I16_MIN, _I16_MAX, require_tuple=True)
            knee = _check_int_vec(leg["knee"], 3, f"legs[{li}].knee", _I16_MIN, _I16_MAX, require_tuple=True)
            ankle = _check_int_vec(leg["ankle"], 3, f"legs[{li}].ankle", _I16_MIN, _I16_MAX, require_tuple=True)
            if hip == knee or knee == ankle or hip == ankle:
                raise ValueError(f"legs[{li}] anchors hip, knee, ankle must be pairwise distinct")
            seg_ids: list[int] = []
            for field in ("thigh", "shin", "foot"):
                seg_ids.append(_check_int(leg[field], f"legs[{li}].{field}", 1, n_frames - 1))
            for field in ("knee_ball", "ankle_ball"):
                val = leg[field]
                if val is not None:
                    seg_ids.append(_check_int(val, f"legs[{li}].{field}", 1, n_frames - 1))
            if len(set(seg_ids)) != len(seg_ids):
                raise ValueError(f"legs[{li}] repeats a segment ID: {seg_ids}")
            overlap = used_leg_frames.intersection(seg_ids)
            if overlap:
                raise ValueError(f"legs[{li}] reuses segment IDs {sorted(overlap)}")
            used_leg_frames.update(seg_ids)
            _check_int(leg["support"], f"legs[{li}].support", 0, _SUPPORT_MAX)
            _check_int(leg["phase"], f"legs[{li}].phase", 0, _PHASE_MAX)

        return self
