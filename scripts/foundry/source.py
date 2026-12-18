"""Metric glTF 2.0 export and validation for foundry models."""

import json
import struct
from math import cos, isfinite, pi, sin

import meridian
import mesh_to_studio as mesh

VERSION = 1
TURN = 1 << 16
MAX_METERS = mesh.MAX_DOMAIN_METERS
MAX_METERS_MM = 128_000
MAX_FINISH = 14
MAX_ROLE = 5
MIN_SOLID_INDICES = 12
MAX_SOLID_INDICES = 12_288
PLANE_BUDGET = 20_000_000
BOUND_EPS_CELLS = 1e-6
BOUND_EPS_METERS = 1e-5


class _Sink:
    """In-memory bytes target for meridian.glb."""

    def __init__(self):
        self.data = b""

    def write_bytes(self, data):
        self.data = bytes(data)
        return len(self.data)


def node_name(frame_index, name):
    return f"F{frame_index:02}_{name}"


def _clean(value):
    rounded = round(float(value), 8)
    return 0.0 if rounded == 0.0 else rounded


def _check_int(value, lo, hi, label):
    if type(value) is not int or not (lo <= value <= hi):
        raise ValueError(f"invalid {label}: {value!r}")


def _check_int3(values, lo, hi, label):
    if not isinstance(values, (tuple, list)) or len(values) != 3:
        raise ValueError(f"invalid {label}: expected 3 integers")
    for item in values:
        _check_int(item, lo, hi, label)


def _validate_model(m):
    kind = getattr(m, "kind", None)
    if not isinstance(kind, str) or not kind:
        raise ValueError("model kind must be a non-empty string")
    mm = getattr(m, "mm", None)
    _check_int(mm, 1, 65535, "mm")
    frames = getattr(m, "frames", None)
    if not isinstance(frames, (list, tuple)) or not (1 <= len(frames) <= 255):
        raise ValueError("model must define 1..255 frames")
    count = len(frames)
    for idx, f in enumerate(frames):
        if type(getattr(f, "index", None)) is not int or f.index != idx:
            raise ValueError(f"frame at slot {idx} has mismatched index {getattr(f, 'index', None)!r}")
        if getattr(f, "mm", None) != mm:
            raise ValueError(f"frame {idx} pitch does not match root mm={mm}")
        _check_int3(getattr(f, "size", None), 1, 254, f"frame {idx} size")
        for axis, dim in enumerate(f.size):
            if dim * mm > MAX_METERS_MM:
                raise ValueError(
                    f"frame {idx} axis {axis} extent {dim * mm / 1000.0:g} m "
                    f"exceeds {MAX_METERS:g} m domain"
                )
        base = getattr(f, "base", None)
        if not isinstance(base, str) or not base:
            raise ValueError(f"frame {idx} base name must be a non-empty string")
        names = getattr(f, "names", None)
        if not isinstance(names, (list, tuple)) or not names:
            raise ValueError(f"frame {idx} must declare at least one member name")
        if names[0] != base:
            raise ValueError(f"frame {idx} names must start with base {base!r}")
        seen = set()
        for name in names:
            if not isinstance(name, str) or not name:
                raise ValueError(f"frame {idx} contains an empty member name")
            if name in seen:
                raise ValueError(f"frame {idx} contains duplicate member name {name!r}")
            seen.add(name)
        attach = getattr(f, "attach", None)
        if idx == 0:
            if attach is not None:
                raise ValueError("root frame must have attach=None")
        else:
            if not isinstance(attach, dict):
                raise ValueError(f"segment frame {idx} must have an attach dict")
            parent = attach.get("parent")
            _check_int(parent, 0, count - 1, f"frame {idx} attach.parent")
            if parent == idx:
                raise ValueError(f"frame {idx} cannot attach to itself")
            _check_int3(attach.get("at"), -32768, 32767, f"frame {idx} attach.at")
            _check_int3(attach.get("pivot"), 0, 255, f"frame {idx} attach.pivot")
            _check_int3(attach.get("rot"), -(1 << 31), (1 << 31) - 1, f"frame {idx} attach.rot")


def _mat_mul(a, b):
    return [
        [sum(a[r][k] * b[k][c] for k in range(4)) for c in range(4)]
        for r in range(4)
    ]


def _rot_matrix(rot):
    # Binary angle order matches UnitBody Attach: roll (X), pitch (Z), yaw (Y).
    step = 2.0 * pi / TURN
    roll, yaw, pitch = rot[0] * step, rot[1] * step, rot[2] * step
    cr, sr = cos(roll), sin(roll)
    cy, sy = cos(yaw), sin(yaw)
    cp, sp = cos(pitch), sin(pitch)
    return (
        (cy * cp, -cy * sp * cr + sy * sr, cy * sp * sr + sy * cr),
        (sp, cp * cr, -cp * sr),
        (-sy * cp, sy * sp * cr + cy * sr, -sy * sp * sr + cy * cr),
    )


def _attach_matrix(attach, scale):
    rot = _rot_matrix(attach["rot"])
    at = tuple(c * scale for c in attach["at"])
    pivot = tuple(c * scale for c in attach["pivot"])
    tx = at[0] - (rot[0][0] * pivot[0] + rot[0][1] * pivot[1] + rot[0][2] * pivot[2])
    ty = at[1] - (rot[1][0] * pivot[0] + rot[1][1] * pivot[1] + rot[1][2] * pivot[2])
    tz = at[2] - (rot[2][0] * pivot[0] + rot[2][1] * pivot[1] + rot[2][2] * pivot[2])
    return [
        [rot[0][0], rot[0][1], rot[0][2], tx],
        [rot[1][0], rot[1][1], rot[1][2], ty],
        [rot[2][0], rot[2][1], rot[2][2], tz],
        [0.0, 0.0, 0.0, 1.0],
    ]


def _to_gltf_matrix(mat):
    # Column-major 4x4 float array required by glTF 2.0.
    return [_clean(mat[r][c]) for c in range(4) for r in range(4)]


def frame_matrices(m):
    """Compute column-major glTF 2.0 bind-pose matrices in meters for each frame."""
    _validate_model(m)
    scale = m.mm / 1000.0
    nx, _, nz = m.frames[0].size
    world = [None] * len(m.frames)
    world[0] = [
        [1.0, 0.0, 0.0, -nx * scale * 0.5],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, -nz * scale * 0.5],
        [0.0, 0.0, 0.0, 1.0],
    ]
    visiting = set()

    def resolve(idx):
        if world[idx] is not None:
            return world[idx]
        if idx in visiting:
            raise ValueError(f"cyclic frame attachment at frame {idx}")
        visiting.add(idx)
        attach = m.frames[idx].attach
        parent_mat = resolve(attach["parent"])
        world[idx] = _mat_mul(parent_mat, _attach_matrix(attach, scale))
        visiting.remove(idx)
        return world[idx]

    for idx in range(1, len(m.frames)):
        resolve(idx)
    return [_to_gltf_matrix(mat) for mat in world]


def registration(m):
    """Build deterministic GLB registration metadata for a foundry model."""
    matrices = frame_matrices(m)
    frames = {}
    for f, mat in zip(m.frames, matrices):
        for name in f.names:
            frames[node_name(f.index, name)] = list(mat)
    return {
        "kind": m.kind,
        "version": VERSION,
        "mm": m.mm,
        "sizes": [list(f.size) for f in m.frames],
        "frames": frames,
    }


def _frame_bounds_meters(frame, mm):
    scale_m = mm / 1000.0
    return tuple(
        min(dim * scale_m + BOUND_EPS_METERS, MAX_METERS)
        for dim in frame.size
    )


def export(m):
    """Export a foundry model to a self-contained metric glTF 2.0 binary."""
    reg = registration(m)
    # meridian.glb scales coordinates by 0.1 (decimetres to metres).
    scale_dm = m.mm / 100.0
    out = meridian.Model()
    sample_budget = mesh.MAX_SAMPLES
    index_budget = mesh.MAX_SAMPLES
    plane_budget = PLANE_BUDGET

    for f in m.frames:
        allowed = set(f.names)
        by_member = {name: [] for name in f.names}
        for (rigid, mat, role), pieces in f.parts.items():
            if not pieces:
                continue
            if rigid not in allowed:
                raise ValueError(f"unknown member {rigid!r} in frame {f.index}")
            _check_int(mat, 1, MAX_FINISH, f"finish in frame {f.index} member {rigid}")
            _check_int(role, 1, MAX_ROLE, f"role in frame {f.index} member {rigid}")
            by_member[rigid].append((mat, role, pieces))

        for name in f.names:
            group = node_name(f.index, name)
            entries = sorted(by_member[name], key=lambda item: (item[0], item[1]))
            if not entries:
                raise ValueError(f"member {group} has no solids")
            for mat, role, pieces in entries:
                prim_verts = 0
                prim_indices = 0
                for piece in pieces:
                    if len(piece) < 4:
                        raise ValueError(f"incomplete solid in {group}")
                    solid_verts = 0
                    solid_tris = 0
                    scaled_piece = []
                    for points, n in piece:
                        if len(points) < 3:
                            raise ValueError(f"degenerate face in {group}")
                        if len(n) != 3 or not all(isfinite(v) for v in n):
                            raise ValueError(f"non-finite normal in {group}")
                        scaled_pts = []
                        for pt in points:
                            if len(pt) != 3 or not all(isfinite(c) for c in pt):
                                raise ValueError(f"non-finite vertex in {group}")
                            coords = []
                            for axis, c in enumerate(pt):
                                lim = f.size[axis]
                                if c < -BOUND_EPS_CELLS or c > lim + BOUND_EPS_CELLS:
                                    raise ValueError(
                                        f"vertex in {group} clips outside [0, {lim}] on axis {axis}"
                                    )
                                clamped = 0.0 if c < 0.0 else (float(lim) if c > lim else float(c))
                                if clamped * m.mm > MAX_METERS_MM:
                                    raise ValueError(
                                        f"vertex in {group} exceeds {MAX_METERS:g} m parser domain"
                                    )
                                coords.append(clamped * scale_dm)
                            scaled_pts.append(tuple(coords))
                        scaled_piece.append((scaled_pts, tuple(float(v) for v in n)))
                        solid_verts += len(points)
                        solid_tris += len(points) - 2
                    solid_indices = solid_tris * 3
                    if not (MIN_SOLID_INDICES <= solid_indices <= MAX_SOLID_INDICES):
                        raise ValueError(
                            f"solid index count {solid_indices} outside "
                            f"{MIN_SOLID_INDICES}..{MAX_SOLID_INDICES} in {group}"
                        )
                    plane_budget -= solid_verts * solid_tris
                    if plane_budget < 0:
                        raise ValueError("model exceeds parser convexity check budget")
                    prim_verts += solid_verts
                    prim_indices += solid_indices
                    out.parts[group, mat, role].append(scaled_piece)
                sample_budget -= prim_verts + prim_indices
                index_budget -= prim_indices
                if sample_budget < 0 or index_budget < 0:
                    raise ValueError("model exceeds parser vertex/index sample budget")

    sink = _Sink()
    meridian.glb(
        out,
        sink,
        title=m.kind,
        callsign=m.kind,
        generator="RTS Vox / Foundry",
        palette=meridian.PALETTE,
        registration=reg,
    )
    if len(sink.data) > mesh.MAX_GLB_BYTES:
        raise ValueError("exported GLB exceeds 64 MiB parser limit")
    return sink.data


def _validate_glb_primitives(raw, expected_count):
    json_len = struct.unpack_from("<I", raw, 12)[0]
    doc = json.loads(raw[20 : 20 + json_len])
    nodes = doc["scenes"][doc.get("scene", 0)]["nodes"]
    mesh.require(len(nodes) == expected_count, "GLB node count does not match model")
    for node_idx in nodes:
        node = doc["nodes"][node_idx]
        name = node.get("name", str(node_idx))
        primitives = doc["meshes"][node["mesh"]]["primitives"]
        mesh.require(bool(primitives), f"empty rigid group {name}")
        for prim in primitives:
            extras = prim.get("extras")
            if extras is None:
                role = 1
                stamp = 0
            else:
                mesh.require(isinstance(extras, dict), f"bad primitive extras in {name}")
                role = extras.get("role", 1)
                stamp = extras.get("stamp", 0)
            mesh.require(
                type(role) is int and 1 <= role <= MAX_ROLE,
                f"invalid gameplay role {role!r} in {name}; expected 1..{MAX_ROLE}",
            )
            mesh.require(
                type(stamp) is int and stamp == 0,
                f"panel stamp {stamp!r} is not allowed in foundry GLB",
            )
            mat = doc["materials"][prim["material"]]["extras"]["finish"]
            mesh.require(
                type(mat) is int and 1 <= mat <= MAX_FINISH,
                f"invalid material finish {mat!r} in {name}; expected 1..{MAX_FINISH}",
            )


def read(m, raw):
    """Validate and read a metric foundry GLB into frame-local metric solids."""
    reg = registration(m)
    layout = [(f.index, name) for f in m.frames for name in f.names]
    frame_limits = [_frame_bounds_meters(f, m.mm) for f in m.frames]
    node_bounds = [frame_limits[frame_idx] for frame_idx, _ in layout]
    if isinstance(raw, (bytearray, memoryview)):
        raw = bytes(raw)
    elif not isinstance(raw, bytes):
        raise ValueError("GLB payload must be bytes")

    metadata = {}
    try:
        groups = mesh.parse_glb(
            raw,
            metadata,
            registration=reg,
            domain_bounds=node_bounds,
        )
    except ValueError:
        raise
    except (
        KeyError,
        TypeError,
        IndexError,
        AttributeError,
        struct.error,
        RecursionError,
        UnicodeDecodeError,
        json.JSONDecodeError,
    ) as error:
        raise ValueError(f"invalid GLB structure: {error}") from error

    _validate_glb_primitives(raw, len(layout))
    mesh.require(len(groups) == len(layout), "GLB group count does not match model")

    frames_out = [[] for _ in m.frames]
    for (frame_idx, name), solids in zip(layout, groups):
        group = node_name(frame_idx, name)
        mesh.require(bool(solids), f"empty rigid group {group}")
        limits = frame_limits[frame_idx]
        for mat, role, faces in solids:
            mesh.require(
                type(mat) is int and 1 <= mat <= MAX_FINISH,
                f"invalid material finish {mat!r} in {group}",
            )
            mesh.require(
                type(role) is int and 1 <= role <= MAX_ROLE,
                f"invalid gameplay role {role!r} in {group}",
            )
            for face in faces:
                for pt in face:
                    if (
                        pt[0] < -BOUND_EPS_METERS
                        or pt[1] < -BOUND_EPS_METERS
                        or pt[2] < -BOUND_EPS_METERS
                        or pt[0] > limits[0]
                        or pt[1] > limits[1]
                        or pt[2] > limits[2]
                    ):
                        raise ValueError(f"solid in {group} outside frame volume")
            frames_out[frame_idx].append((name, mat, role, faces))
    return frames_out
