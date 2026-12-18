"""Compile an existing metre-scale rigid GLB to a Studio range and a render pack.

The input profile is deliberately narrow. Each primitive is a closed convex
solid (or several solids separated by extras.ends, in index units). Identity
node transforms, positions in a shared +Y-up rest frame, indexed triangles.
The first node is the root. Optional nodes are either one articulated rear,
four wheels or twelve leg links (thigh, shin, foot per quadrant). Quadrants
run rear-left, front-left, rear-right, front-right. No voxel stamps or
post-process geometry smoothing are inputs.
"""

import argparse
import hashlib
import json
import struct
from collections import Counter, defaultdict
from itertools import pairwise, product
from math import ceil, floor, isfinite, sqrt
from pathlib import Path

# Intersections are registered to ten decimal places in cell coordinates.
# A wider margin can fold two distinct bevel vertices into one cut.
EPS = 1e-9
OUTSIDE = 65535
DEFAULT_COVERAGE = 0.38
MAX_PACK_BYTES = 32 * 1024 * 1024
MAX_GLB_BYTES = 64 * 1024 * 1024
MAX_SAMPLES = 2_000_000
LEGACY_MAX_METERS = 16.383
MAX_DOMAIN_METERS = 128.0


def require(ok, why):
    if not ok:
        raise ValueError(why)


def minus(p, q):
    return p[0] - q[0], p[1] - q[1], p[2] - q[2]


def dot(p, q):
    return p[0] * q[0] + p[1] * q[1] + p[2] * q[2]


def cross(p, q):
    a, b, c = p
    x, y, z = q
    return b * z - c * y, c * x - a * z, a * y - b * x


def load_glb(path, metadata=None, *, registration=None):
    try:
        require(path.stat().st_size <= MAX_GLB_BYTES, "GLB exceeds 64 MiB")
        with path.open("rb") as stream:
            return parse_glb(stream.read(MAX_GLB_BYTES + 1), metadata, registration=registration)
    except (KeyError, TypeError, IndexError, AttributeError, struct.error, RecursionError) as error:
        raise ValueError(f"invalid GLB structure in {path.name}: {error}") from error


def _validate_domain_bounds(domain_bounds, expected_count):
    require(
        isinstance(domain_bounds, (tuple, list)) and len(domain_bounds) == expected_count,
        "domain_bounds must match registered node count",
    )
    validated = []
    for entry in domain_bounds:
        require(
            isinstance(entry, (tuple, list)) and len(entry) == 3,
            "each domain bound must be a 3-axis metric limit",
        )
        axes = []
        for lim in entry:
            require(
                not isinstance(lim, bool)
                and isinstance(lim, (int, float))
                and isfinite(lim)
                and 0.0 < lim <= MAX_DOMAIN_METERS,
                f"domain bound must be finite and in (0, {MAX_DOMAIN_METERS:g}] m",
            )
            axes.append(float(lim))
        validated.append(tuple(axes))
    return tuple(validated)


def parse_glb(raw, metadata=None, *, registration=None, domain_bounds=None):
    """Read the plain Studio contract, or the exact rig supplied by the compiler.

    Only stock_fleet and foundry pass registration. A file cannot opt into this
    dialect by itself. In it role 0 is the visible, locked old chassis for
    reference. Legacy callers stay within the 16.383 m domain; foundry passes
    explicit per-node domain_bounds capped at 128 m.
    """
    node_bounds = None
    if domain_bounds is not None:
        require(
            isinstance(registration, dict) and isinstance(registration.get("frames"), dict),
            "explicit large-metric domain requires registration",
        )
        node_bounds = _validate_domain_bounds(domain_bounds, len(registration["frames"]))
    require(len(raw) <= MAX_GLB_BYTES, "GLB exceeds 64 MiB")
    require(
        len(raw) >= 28 and struct.unpack_from("<4sII", raw) == (b"glTF", 2, len(raw)),
        "expected a binary glTF 2.0",
    )
    offset, kind = struct.unpack_from("<I4s", raw, 12)
    require(kind == b"JSON" and offset % 4 == 0 and offset <= len(raw) - 28, "missing GLB JSON")
    doc = json.loads(raw[20 : 20 + offset])
    require(
        doc["asset"]["version"] == "2.0" and not doc.get("extensionsRequired"),
        "expected a self-contained glTF 2.0 without required extensions",
    )
    size, kind = struct.unpack_from("<I4s", raw, 20 + offset)
    data = memoryview(raw)[28 + offset :]
    require(
        kind == b"BIN\0"
        and size == len(data)
        and size % 4 == 0
        and len(doc["buffers"]) == 1
        and "uri" not in doc["buffers"][0]
        and 0 <= size - doc["buffers"][0]["byteLength"] < 4,
        "only one embedded binary buffer is accepted",
    )

    def item(items, i):
        require(type(i) is int and 0 <= i < len(items), "out of range glTF index")
        return items[i]

    decoded = {}
    checked_bounds = set()
    remaining = MAX_SAMPLES

    def arrays(i, index=False, bounds=None):
        nonlocal remaining
        a = item(doc["accessors"], i)
        if (i, index) in decoded:
            result = decoded[i, index]
        else:
            v = item(doc["bufferViews"], a["bufferView"])
            ct = a["componentType"]
            require(
                v["buffer"] == 0
                and "sparse" not in a
                and not a.get("normalized")
                and (
                    (a["type"] == "SCALAR" and ct in (5121, 5123, 5125))
                    if index
                    else (a["type"] == "VEC3" and ct == 5126)
                ),
                "unsupported accessor",
            )
            unpack = struct.Struct({5121: "<B", 5123: "<H", 5125: "<I", 5126: "<3f"}[ct])
            step = v.get("byteStride", unpack.size)
            start = a.get("byteOffset", 0)
            origin = v.get("byteOffset", 0)
            alignment = unpack.size if index else 4
            require(
                type(a["count"]) is int
                and 0 < a["count"] <= remaining
                and unpack.size <= step <= 252
                and origin >= 0
                and start >= 0
                and (origin + start) % alignment == 0
                and step % alignment == 0
                and (not index or "byteStride" not in v)
                and start + (a["count"] - 1) * step + unpack.size <= v["byteLength"]
                and origin + v["byteLength"] <= doc["buffers"][0]["byteLength"],
                "out of bounds accessor",
            )
            remaining -= a["count"]
            rows = (
                unpack.unpack_from(data, origin + start + j * step)
                for j in range(a["count"])
            )
            if index:
                result = [value for (value,) in rows]
            else:
                result = []
                limit = MAX_DOMAIN_METERS if bounds is not None else LEGACY_MAX_METERS
                msg = (
                    f"model outside positive {MAX_DOMAIN_METERS:g} m domain"
                    if bounds is not None
                    else f"model outside positive {LEGACY_MAX_METERS:g} m domain"
                )
                for pt in rows:
                    require(all(isfinite(c) and -0.000001 <= c <= limit for c in pt), msg)
                    # Weld duplicate face vertices and absorb float noise at the origin.
                    result.append(tuple(max(0.0, round(x, 6)) for x in pt))
            decoded[i, index] = result
        if not index and bounds is not None and (i, bounds) not in checked_bounds:
            bx, by, bz = bounds
            for pt in result:
                require(
                    pt[0] <= bx and pt[1] <= by and pt[2] <= bz,
                    "model outside registered node domain",
                )
            checked_bounds.add((i, bounds))
        return result

    if metadata is not None:
        metadata.update(doc["asset"].get("extras", {}))
    nodes = item(doc["scenes"], doc.get("scene", 0))["nodes"]
    require(
        (
            len(nodes) in DRIVES
            if registration is None
            else len(nodes) == len(registration["frames"])
        )
        and len(set(nodes)) == len(nodes)
        and not doc.get("animations")
        and not doc.get("skins"),
        "unsupported rigid node tree",
    )
    groups = []
    index_budget = MAX_SAMPLES
    plane_budget = 20_000_000
    locked = ()
    if registration is not None:
        require(
            registration == doc["asset"].get("extras", {}).get("registration"),
            "this GLB belongs to a different physical template",
        )
        locked = tuple(registration["frames"].items())
    for slot, node in enumerate(nodes):
        desc = item(doc["nodes"], node)
        if locked:
            name, matrix = locked[slot]
            require(
                desc.get("name") == name and desc.get("matrix") == matrix,
                "rest transform does not match registered group",
            )
            desc = dict(desc)
            del desc["matrix"]
        require(
            not set(desc).intersection(
                ("scale", "translation", "rotation", "matrix", "children", "skin")
            ),
            "apply object transforms before export",
        )
        solids = []
        model = item(doc["meshes"], desc["mesh"])
        require(
            "weights" not in model and "weights" not in desc, "bake morph targets before export"
        )
        bounds = None if node_bounds is None else node_bounds[slot]
        for p in model["primitives"]:
            require(p.get("mode", 4) == 4 and not p.get("targets"), "expected indexed triangles")
            v = arrays(p["attributes"]["POSITION"], bounds=bounds)
            ix = arrays(p["indices"], True)
            index_budget -= len(ix)
            require(index_budget >= 0, "GLB repeats too many triangles")
            mat = item(doc["materials"], p["material"])["extras"]["finish"]
            role = p.get("extras", {}).get("role", 1)
            require(
                type(mat) is int
                and 1 <= mat <= 15
                and type(role) is int
                and (role in (1, 2, 3, 4, 5) or (locked and role == 0))
                and max(ix) < len(v),
                "bad finish, role or vertex index",
            )
            if role == 0:
                # The engine renders this surface from the live volume (with
                # its original authored paint), including the newly cut faces.
                continue
            stamp = p.get("extras", {}).get("stamp", 0)
            require(
                type(stamp) is int
                and 0 <= stamp <= 38
                and (not stamp or doc["asset"].get("extras", {}).get("paint") is not None),
                "bad painted panel stamp",
            )
            mat |= stamp << 4
            begin = 0
            for end in p.get("extras", {}).get("ends", [len(ix)]):
                require(
                    type(end) is int
                    and begin < end <= len(ix)
                    and end % 3 == 0
                    and 12 <= end - begin <= 12_288,
                    "bad solid index boundary",
                )
                plane_budget -= len(set(ix[begin:end])) * ((end - begin) // 3)
                require(plane_budget >= 0, "excessive convexity checks, split large solids")
                faces = solid_faces(
                    [(v[ix[i]], v[ix[i + 1]], v[ix[i + 2]]) for i in range(begin, end, 3)]
                )
                solids.append((mat, role, faces))
                begin = end
            require(begin == len(ix), "some triangles are not assigned to a solid")
        require(solids or locked, "empty rigid group")
        groups.append(solids)
    return groups


def solid_faces(triangles):
    """Check a closed, consistently wound convex solid and undo planar fan splits."""
    points = {p for tri in triangles for p in tri}
    edges = Counter()
    faces = []
    for a, b, c in triangles:
        n = cross(minus(b, a), minus(c, a))
        length = sqrt(dot(n, n))
        require(length > 1e-11, "degenerate triangle")
        n = tuple(x / length for x in n)
        require(
            all(dot(n, minus(p, a)) < 0.00004 for p in points),
            "solid is concave, inward-facing or non-planar",
        )
        edges.update([(a, b), (b, c), (c, a)])
        if (
            faces
            and faces[-1][0] == a
            and faces[-1][-1] == b
            and c not in faces[-1]
            and len(points) > 4
        ):
            r, s, t = faces[-1][:3]
            v = cross(minus(s, r), minus(t, r))
            norm = sqrt(dot(v, v))
            if dot(n, v) > 0.999999 * norm and abs(dot(minus(c, r), v)) <= 0.000004 * norm:
                faces[-1].append(c)
                continue
        faces.append([a, b, c])
    require(
        all(n == 1 and edges[b, a] == 1 for (a, b), n in edges.items()),
        "open or non-manifold solid",
    )
    require(len(faces) >= 4, "flat or incomplete solid")
    return faces


def volume(faces):
    offset = faces[0][1][0]
    s = 0.0
    for _, poly in faces:
        a = minus(poly[0], offset)
        for k in range(2, len(poly)):
            s += dot(a, cross(minus(poly[k - 1], offset), minus(poly[k], offset)))
    return s / 6.0


def cap(points, axis):
    # Convex hull in cyclic coordinates. Every neighbouring cut receives
    # precisely this vertex loop with opposite winding.
    x, y = (axis + 1) % 3, (axis + 2) % 3
    points = sorted(set(points), key=lambda p: (p[x], p[y]))
    require(len(points) >= 3, "empty cross section")
    span2 = sum((max(p[i] for p in points) - min(p[i] for p in points)) ** 2 for i in (x, y))
    tolerance = 1e-12 * min(1.0, span2)

    def chain(pts):
        part = []
        for p in pts:
            while len(part) >= 2:
                a, b = part[-2:]
                if (b[x] - a[x]) * (p[y] - a[y]) - (b[y] - a[y]) * (p[x] - a[x]) > tolerance:
                    break
                part.pop()
            part.append(p)
        return part[:-1]

    loop = chain(points) + chain(reversed(points))
    require(len(loop) >= 3, "empty cross section")
    return loop


def bisect(faces, axis, k, *, exact=False):
    lo, hi, border = [], [], []
    for side, poly in faces:
        a, b = [], []
        p = poly[-1]
        s = p[axis] - k
        for q in poly:
            t = q[axis] - k
            if (s < -EPS and t > EPS) or (s > EPS and t < -EPS):
                if exact:
                    # Twin faces traverse this edge in opposite directions.
                    # Fix the order so both compute exactly the same point.
                    start, end, ds, dt = (p, q, s, t) if s < t else (q, p, t, s)
                    u = ds / (ds - dt)
                    mid = tuple(
                        k if i == axis else start[i] + u * (end[i] - start[i]) for i in range(3)
                    )
                else:
                    # Keep published coverage, finish tiebreaks and pack hashes stable.
                    u = s / (s - t)
                    mid = tuple(
                        k if i == axis else round(p[i] + u * (q[i] - p[i]), 10) for i in range(3)
                    )
                a.append(mid)
                b.append(mid)
                border.append(mid)
            if t <= EPS:
                a.append(q)
            if t >= -EPS:
                b.append(q)
            if abs(t) <= EPS:
                border.append(q)
            p, s = q, t
        if len(a) > 2 and any(p[axis] < k - EPS for p in a):
            lo.append((side, a))
        if len(b) > 2 and any(p[axis] > k + EPS for p in b):
            hi.append((side, b))
    try:
        cut = cap(border, axis)
    except ValueError:
        # A previous cut can leave a tip narrower than the 1e-10 lattice.
        # Retry this plane at full precision once. Never drop half a solid.
        if exact:
            raise
        return bisect(faces, axis, k, exact=True)
    lo.append((2 * axis, cut))
    hi.append((2 * axis + 1, cut[::-1]))
    return lo, hi


def partition(faces, axis=0, coord=()):
    if axis == 3:
        yield coord, faces
        return
    vals = [p[axis] for _, face in faces for p in face]
    a = floor(min(vals) + EPS)
    b = max(a + 1, ceil(max(vals) - EPS))
    for k in range(a + 1, b):
        left, faces = bisect(faces, axis, k)
        yield from partition(left, axis + 1, coord + (k - 1,))
    yield from partition(faces, axis + 1, coord + (b - 1,))


def neighbor(p, side):
    q = list(p)
    q[side // 2] += 1 if side % 2 == 0 else -1
    return tuple(q)


def largest_component(occupied):
    unseen = set(occupied)
    biggest = []
    while unseen:
        todo = [min(unseen)]
        unseen.remove(todo[0])
        for p in todo:
            for d in range(6):
                q = neighbor(p, d)
                if q in unseen:
                    unseen.remove(q)
                    todo.append(q)
        if len(todo) > len(biggest):
            biggest = todo
    return set(biggest)


def cell_id(p, size):
    return p[0] + size[0] * (p[1] + p[2] * size[1])


def select(parts, threshold):
    # Accumulated solid coverage is an upper bound where parts overlap.
    # Only ambiguous cells need a union test, which avoids turning stacked
    # paint and fasteners into a wall. Real cavities remain empty.
    scores = defaultdict(float)
    for code, vol, faces in parts:
        scores[code] += vol
    total = sum(scores.values())
    if total < threshold:
        return 0
    if len(parts) > 1 and max(v for _, v, _ in parts) < threshold:

        def planes(faces):
            result = []
            for side, f in faces:
                if side is None:
                    a = f[0]
                    # A near-corner slice can start with three nearly collinear
                    # points. Apply a length tolerance, not an area-dependent one.
                    n = max(
                        (cross(minus(b, a), minus(c, a)) for b, c in pairwise(f[1:])),
                        key=lambda v: dot(v, v),
                    )
                    length = sqrt(dot(n, n))
                    if length:
                        n = tuple(v / length for v in n)
                        result.append((*n, dot(n, a)))
            return result

        tests = [planes(faces) for _, _, faces in parts]
        origin = [
            floor(min(p[i] for _, _, faces in parts for _, poly in faces for p in poly) + EPS)
            for i in range(3)
        ]
        n = 5
        steps = [[p + (i + 0.5) / n for i in range(n)] for p in origin]
        count = sum(
            any(all(x * a + y * b + z * c <= d + 1e-10 for a, b, c, d in solid) for solid in tests)
            for x, y, z in product(*steps)
        )
        if count < threshold * n**3:
            return 0
    # Overlapping trim must not vote away the axial path where the tagged
    # solid alone meets the coverage gate. Do not accumulate repeated thin
    # layers to claim a functional cell. VXP2/3 have no rotating emitter.
    path = {c for c, v, _ in parts if c % 16 == 4 and v >= threshold}
    return max(scores, key=lambda c: (c % 16 == 2, c in path, scores[c], c))


def cut_group(solids, size, mm, threshold, *, split=0):
    factor = 1000 / mm
    buckets = defaultdict(list)
    pieces = []
    error = 0.0
    for mat, role, original in solids:
        faces = [(None, [tuple(v * factor for v in p) for p in face]) for face in original]
        if split:
            ys = [p[1] for _, face in faces for p in face]
            require(
                not (min(ys) < split - EPS and max(ys) > split + EPS),
                "solid crosses the bearing; split it into two rigid parts",
            )
            require(
                role not in (2, 3) or max(ys) <= split + EPS,
                "core and drive must be below the bearing",
            )
            require(role != 4 or min(ys) >= split - EPS, "emitter below the bearing")
        full = volume(faces)
        require(full > 0, "non-positive source volume")
        chunks = dict(partition(faces))
        actual = 0.0
        for p, cut in chunks.items():
            value = volume(cut)
            require(
                -0.00001 <= value <= 1.00001 and all(0 <= i < n for i, n in zip(p, size)),
                "invalid clipped solid",
            )
            buckets[p].append(((mat & 15) * 16 + role, max(0, value), cut))
            actual += value
        diff = abs(actual - full)
        error = max(error, diff)
        require(diff < 0.00001 * max(1, full), "clipping changed volume")
        pieces.append((mat, faces, chunks))
    selected = {p: c for p, v in buckets.items() if (c := select(v, threshold))}
    live = largest_component(selected)
    require(live, "empty component")
    require(
        all(p in live or code % 16 == 1 for p, code in selected.items()),
        "detached core, engine or sensor",
    )
    return buckets, pieces, {p: selected[p] for p in live}, len(selected) - len(live), error


def compile_group(solids, size, mm, threshold, *, split=0):
    return bind_group(size, *cut_group(solids, size, mm, threshold, split=split), split=split)


def bind_group(size, buckets, pieces, live, disconnected, error, *, split=0):
    cells = {p: live[p] for p in sorted(live, key=lambda p: cell_id(p, size))}
    # Tiny parts inherit the closest structural owner within this rigid
    # node. A spoke can never bind to a different wheel or to the chassis.
    ids = {p: i for i, p in enumerate(cells)}
    require(len(ids) < OUTSIDE, "too many owners in a rigid group")
    owners = dict(ids)
    worst = 0
    for p in buckets:
        if p in live:
            continue

        def nearest(p=p):
            best = None
            for radius in range(1, 5):
                if best and radius * radius > best[0]:
                    break
                for d in product(range(-radius, radius + 1), repeat=3):
                    if max(map(abs, d)) != radius:
                        continue
                    q = p[0] + d[0], p[1] + d[1], p[2] + d[2]
                    # The aimed group shares a GLB node with the hull, but
                    # contact should never drag its trim across the bearing.
                    if q in ids and (p[1] >= split) == (q[1] >= split):
                        candidate = (dot(d, d), ids[q])
                        if best is None or candidate < best:
                            best = candidate
            require(best is not None, f"unbound geometry at {p}")
            return best

        gap, owners[p] = nearest()
        worst = max(worst, gap)
    return (
        cells,
        owners,
        pieces,
        {
            "cells": len(live),
            "evaluated": len(buckets),
            "disconnected": disconnected,
            "max_offset_cells": round(sqrt(worst), 3),
            "max_volume_error": round(error, 10),
        },
    )


def hidden_faces(pieces, mm, *, split=0):
    """Cull only full convex faces inside another solid in the *same* node.

    An armoured plate may become visible after damage. Keep the polygon in
    the pack and use this bit only while every cell of the node is intact.
    """
    boxes = []
    for _, faces, _ in pieces:
        planes = []
        vertices = []
        for _, poly in faces:
            vertices.extend(poly)
            a, b, c = poly[:3]
            n = cross(minus(b, a), minus(c, a))
            norm = sqrt(dot(n, n))
            n = tuple(v / norm for v in n)
            planes.append((*n, dot(n, a)))
        dims = list(zip(*vertices))
        boxes.append((tuple(map(min, dims)), tuple(map(max, dims)), planes))
    # Positive displacement distinguishes facing interfaces from overlapping
    # exterior paint on the same plane. Tolerance covers input precision only.
    delta = 0.5 / mm
    tolerance = 0.004 / mm
    for i, (_, faces, _) in enumerate(pieces):
        lo, hi, planes = boxes[i]
        near = [
            (a, b, tests)
            for j, (a, b, tests) in enumerate(boxes)
            if i != j
            and (not split or (lo[1] < split - EPS) == (a[1] < split - EPS))
            and all(lo[k] - delta <= b[k] and hi[k] + delta >= a[k] for k in range(3))
        ]
        mask = []
        for (_, poly), (x, y, z, _) in zip(faces, planes):
            points = [(p + x * delta, q + y * delta, r + z * delta) for p, q, r in poly]
            dims = list(zip(*points))
            left, right = tuple(map(min, dims)), tuple(map(max, dims))
            covered = False
            for a, b, tests in near:
                if any(left[k] + tolerance < a[k] or right[k] - tolerance > b[k] for k in range(3)):
                    continue
                if all(
                    i * p + j * q + k * r <= t + tolerance
                    for i, j, k, t in tests
                    for p, q, r in points
                ):
                    covered = True
                    break
            mask.append(covered)
        yield mask


def encode_group(stream, cells, owners, pieces, size, mm, *, split=0):
    # Positions are packed in quarter millimetres, independent of body pitch.
    # Reuse the same vertices on either side of every cut.
    def add(fmt, *values):
        stream.extend(struct.pack("<" + fmt, *values))

    add("H", len(cells))
    for p, code in cells.items():
        add("IB", cell_id(p, size), code)
    require(0 < len(pieces) < 65536, "too many solids in one rigid group")
    add("I", len(pieces))
    triangles = 0
    for (mat, faces, chunks), hidden in zip(pieces, hidden_faces(pieces, mm, split=split)):
        local = {}

        def encode(poly, local=local):
            ids = []
            for p in poly:
                pos = tuple(round(v * mm * 4) for v in p)
                i = local.setdefault(pos, len(local))
                if i not in ids:
                    ids.append(i)
            require(len(ids) < 256, "too many vertices on one face")
            return ids

        original = [encode(poly) for _, poly in faces]
        clips = {owners[p]: [] for p in chunks}
        if len(clips) > 1:
            for p, cut in chunks.items():
                source = owners[p]
                for side, poly in cut:
                    across = OUTSIDE if side is None else owners.get(neighbor(p, side))
                    if across == source:
                        continue
                    vertices = encode(poly)
                    if len(vertices) >= 3:
                        require(across is not None, "cut face has no adjacent owner")
                        clips[source].append((across, vertices))
        require(
            len(local) < 65536 and all(len(f) >= 3 for f in original),
            "solid exceeds render precision or local index budget",
        )
        # The low nibble always names a physical finish. Compact neutral
        # panels use one nibble. Colour tiles carry their own atlas index.
        stamp = mat >> 4
        if stamp in (37, 38):
            # Two additional depth-registered plates face the rear (X).
            add("BBH", (mat & 15) | 0xF0, stamp - 29, len(local))
        elif stamp <= 12:
            add("BH", mat, len(local))
        else:
            axis, patch = divmod(stamp - 13, 8)
            add("BBH", (mat & 15) | ((13 + axis) << 4), patch, len(local))
        for p in local:
            add("3H", *p)
        require(len(original) < 65536, "too many source faces")
        add("H", len(original))
        for f, cull in zip(original, hidden):
            require(len(f) < 128, "original polygon exceeds the index limit")
            if not cull:
                triangles += len(f) - 2
            add("B" + "H" * len(f), len(f) + 128 * cull, *f)
        add("H", len(clips))
        for owner, cut in sorted(clips.items()):
            require(len(cut) < 65536, "too many cut surfaces on one cell")
            add("HH", owner, len(cut))
            for across, f in cut:
                add("HB" + "H" * len(f), across, len(f), *f)

    return triangles


DRIVES = {1: None, 2: "Joint", 5: "Wheels", 13: "Walk"}


def validate_rig(size, parts, rotating_at=0):
    """Match the rest-grid partition in sim-core/studio_rig.rs before publishing."""
    if rotating_at:
        for upper in (False, True):
            layer = {p for p in parts[0] if (p[1] >= rotating_at) == upper}
            require(
                layer and len(largest_component(layer)) == len(layer),
                "empty or disconnected layer at the bearing",
            )
    if len(parts) == 1:
        return
    nx, ny, nz = size
    mx, mz = nx // 2, nz // 2
    require(min(size) >= 12, "mobility requires a larger grid")
    if len(parts) == 2:
        fore, aft = parts
        require(
            all(x >= mx or (rotating_at and y >= rotating_at) for x, y, _ in fore)
            and all(x < mx and (not rotating_at or y < rotating_at) for x, y, _ in aft),
            "hinge must split the rear from the front at the longitudinal midpoint",
        )
        neck = [(y, z) for x, y, z in aft if x == mx - 1 and (mx, y, z) in fore]
        require(neck and all(abs(z - mz) <= nz // 4 for _, z in neck), "missing or wide hinge")
        for half in parts:
            feet = [(x, z) for x, y, z in half if y == 0]
            require(
                {z >= mz for _, z in feet} == {True, False}
                and all(abs(x - mx) >= 2 and abs(z - mz) >= 2 for x, z in feet),
                "need four distinct track contacts",
            )
        return
    if len(parts) == 5:
        for i, cells in enumerate(parts[1:]):
            require(any(y == 0 for _, y, _ in cells), "a wheel must touch the ground")
            require(
                all((x >= mx) + 2 * (z >= mz) == i for x, _, z in cells),
                "wheels must be in rear-left, front-left, rear-right, front-right order",
            )
        return
    require(len(parts) == 13, "unsupported articulated rig")
    deck = min(
        (y for p in parts for (x, y, z), c in p.items() if x == mx or z == mz or c % 16 != 1),
        default=ny,
    )
    require(
        6 <= deck < ny and all(y >= deck for _, y, _ in parts[0]),
        "walker hull crosses the hip plane",
    )
    ankle = deck // 5
    knee = (deck + ankle) // 2
    for i, cells in enumerate(parts[1:]):
        q, link = divmod(i, 3)
        low, high = [(knee, deck), (ankle, knee), (0, ankle)][link]
        require(
            all(low <= y < high and (x >= mx) + 2 * (z >= mz) == q for x, y, z in cells),
            f"walker group {i + 1} crosses the rig cut at {low}..{high}",
        )
        require(
            min(y for _, y, _ in cells) == low and max(y for _, y, _ in cells) == high - 1,
            f"walker group {i + 1} does not reach both pins",
        )
        parent = parts[i] if link else parts[0]
        require(
            any((x, high, z) in parent for x, y, z in cells if y == high - 1),
            f"walker group {i + 1} does not touch its parent",
        )


def fit_shell(groups, size, mm, threshold, *, rotating_at=0):
    """Refine the external surface before assigning one owner to each cut piece."""
    from studio_contact import calibrate

    require(threshold == DEFAULT_COVERAGE, "contact fit requires the standard coverage gate")
    pending = [
        cut_group(group, size, mm, threshold, split=0 if i else rotating_at)
        for i, group in enumerate(groups)
    ]
    choices = {}
    shared = set()
    for i, (buckets, _, cells, disconnected, _) in enumerate(pending):
        require(not disconnected, "contact fitting requires connected source groups")
        # Keep rolling components physically identical at every angle.
        if len(groups) == 5 and i:
            continue
        for p, items in buckets.items():
            if any(code % 16 != 1 for code, _, _ in items):
                continue
            if (code := select(items, 0.16)) and not select(items, 0.70):
                if p in choices:
                    shared.add(p)
                choices[p] = (i, code)
    for p in shared:
        del choices[p]
    masks = [g[2] for g in pending]
    old = [set(m) for m in masks]
    if rotating_at:
        # The mesh root holds two independent frames. Give them different
        # mask IDs for both pin protection and the local connectivity test.
        upper = {p: c for p, c in masks[0].items() if p[1] >= rotating_at}
        lower = {p: c for p, c in masks[0].items() if p[1] < rotating_at}
        framed = {
            p: (len(masks) if i == 0 and p[1] >= rotating_at else i, code)
            for p, (i, code) in choices.items()
        }
        calibrate(groups, size, mm, [lower, *masks[1:], upper], framed)
        masks[0].clear()
        masks[0].update(lower)
        masks[0].update(upper)
    else:
        calibrate(groups, size, mm, masks, choices)
    for index, (mask, original, g) in enumerate(zip(masks, old, pending)):
        require(
            mask and len(largest_component(mask)) == len(mask), "surface fit broke connectivity"
        )
        cells, owners, pieces, metrics = bind_group(size, *g, split=0 if index else rotating_at)
        metrics["surface_added"] = len(mask.keys() - original)
        metrics["surface_removed"] = len(original - mask.keys())
        yield cells, owners, pieces, metrics


def bake_options(metadata, mm, *, bearing_mm=None, fit_shell=None):
    """Resolve the same Studio flags in the importer and its accuracy audit."""
    studio = metadata.get("studio", {})
    require(isinstance(studio, dict), "invalid Studio metadata")
    bearing = studio.get("bearing_mm", 0) if bearing_mm is None else bearing_mm
    require(
        type(bearing) is int and bearing >= 0 and bearing % mm == 0,
        "bearing must align with the physical grid",
    )
    fit = studio.get("fit_shell", False) if fit_shell is None else fit_shell
    require(type(fit) is bool, "fit_shell must be boolean")
    return {"fit": fit, "rotating_at": bearing // mm}


def bake(groups, mm, threshold, metadata=None, *, fit=False, rotating_at=0, rig_out=None):
    require(mm in (100, 200) and 0 < threshold < 1, "invalid pitch or coverage")
    require(len(groups) in DRIVES and all(groups), "unsupported rigid node tree")
    size = tuple(
        ceil(
            max(p[i] for g in groups for _, _, faces in g for f in faces for p in f) * 1000 / mm
            - EPS
        )
        for i in range(3)
    )
    count = size[0] * size[1] * size[2]
    # The dense physical body caps the entire box, including air. A finer
    # pitch is an explicit simulation change. Never downgrade it silently.
    if not all(0 < s <= 128 for s in size) or count > 64**3:
        coarser = tuple((n + 1) // 2 for n in size)
        hint = ""
        if (
            mm == 100
            and all(0 < n <= 128 for n in coarser)
            and (coarser[0] * coarser[1] * coarser[2] <= 64**3)
        ):
            hint = " Try --mm 200."
        raise ValueError(
            f"{mm} mm grid {size} ({count} slots) exceeds Studio dimensions "
            f"(1..128 per axis, {64**3} slots including air).{hint}"
        )
    paint = (metadata or {}).get("paint")
    tag = b"VXP2" if paint is None else b"VXP3"
    require(0 <= rotating_at < size[1], "aim bearing outside the physical grid")
    studio = (metadata or {}).get("studio", {})
    require(isinstance(studio, dict), "invalid Studio metadata")
    team = studio.get("team_paint")
    if team is not None:
        require(
            isinstance(team, list)
            and len(team) == 15
            and all(type(value) is int and 0 <= value <= 255 for value in team),
            "team_paint must be 15 unsigned bytes",
        )
        tag = b"VXP5"
    elif rotating_at:
        tag = b"VXP4"
    stream = bytearray(struct.pack("<4s3BBH", tag, *size, len(groups), mm))
    if rotating_at or team is not None:
        stream.extend((rotating_at, int(paint is not None)))
    if team is not None:
        stream.extend(team)
    if paint is not None:
        require(
            isinstance(paint, list)
            and len(paint) == 15
            and all(
                isinstance(c, str) and len(c) == 6 and set(c) <= set("0123456789abcdefABCDEF")
                for c in paint
            ),
            "bad paint palette",
        )
        stream.extend(bytes.fromhex("".join(paint)))
    physical = bytearray(count)
    summary = []
    rig = []
    compiled = (
        fit_shell(groups, size, mm, threshold, rotating_at=rotating_at)
        if fit
        else (
            compile_group(group, size, mm, threshold, split=0 if i else rotating_at)
            for i, group in enumerate(groups)
        )
    )
    for index, (cells, owners, pieces, metrics) in enumerate(compiled):
        if index:
            require(
                all(code % 16 == 1 for code in cells.values()),
                "functional roles must be on the chassis",
            )
        else:
            core_cells = [p for p, code in cells.items() if code % 16 == 2]
        rig.append(cells)
        summary.append(metrics)
        metrics["pristine_triangles"] = encode_group(
            stream, cells, owners, pieces, size, mm, split=0 if index else rotating_at
        )
        for p, code in cells.items():
            i = cell_id(p, size)
            require(not physical[i], f"overlapping rigid bodies at {p}")
            physical[i] = code
    validate_rig(size, rig, rotating_at)
    emitters = [p for p, code in rig[0].items() if code % 16 == 4]
    require(
        bool(emitters) == bool(rotating_at) and all(p[1] >= rotating_at for p in emitters),
        "a combat module needs an occupied rotating emitter above the bearing",
    )
    roles = Counter(code % 16 for code in physical)
    core = round(roles[2] ** (1 / 3))
    require(
        core and core <= 8 and core**3 == roles[2] and roles[3] and roles[5],
        f"expected a core, drive and sensor, got {roles}",
    )
    require(
        all(max(axis) - min(axis) + 1 == core for axis in zip(*core_cells)),
        "the core cells do not form a filled cube",
    )
    for field, fallback in [("title", "Ровер"), ("callsign", "РВР")]:
        label = (metadata or {}).get(field, fallback)
        require(
            isinstance(label, str) and label.strip() and len(label) <= 24 and label.isprintable(),
            "invalid display name",
        )
        raw = label.encode("utf-8")
        stream.extend(bytes([len(raw)]) + raw)
    require(len(stream) <= MAX_PACK_BYTES, "model pack exceeds the game budget of 32 MiB")
    if rig_out is not None:
        rig_out.extend(rig)
    return size, core, bytes(physical), bytes(stream), summary


def body_definition(size, core, physical, mm, mobility, rotating_at=0, *, assembly=None):
    """Single gameplay registration used by both scene and built-in chassis."""
    nx, ny, _ = size

    def where(role):
        return [
            (i % nx, i // nx % ny, i // (nx * ny)) for i, c in enumerate(physical) if c % 16 == role
        ]

    drive = where(3)
    mean = tuple(sum(axis) / len(axis) for axis in zip(*drive))
    fuel = min(drive, key=lambda p: dot(minus(p, mean), minus(p, mean)))
    mount, path = "", ""
    if rotating_at:
        emit = where(4)
        require(emit and all(p[1] >= rotating_at for p in emit), "emitter below the rotating group")
        start, end = min(p[0] for p in emit), max(p[0] for p in emit) + 1
        spans = Counter((y, z) for _, y, z in emit)
        lanes = [p for p, count in spans.items() if count == end - start]
        require(lanes, "no continuous emitter through the rotating group")
        # Prefer the nearest occupied lane. At an even-width centre line
        # both lanes are equally close. Use the same origin as the sim pivot.
        sy, sz = sum(p[1] for p in emit), sum(p[2] for p in emit)

        def distance(p):
            y, z = p
            return (
                (len(emit) * y - sy) ** 2 + (len(emit) * z - sz) ** 2,
                abs(z - size[2] // 2),
                y,
                z,
            )

        y, z = min(lanes, key=distance)
        mount = f"rotating_at:Some({rotating_at}),"
        path = f"barrel:Some((({start},{y},{z}),({end},{y + 1},{z + 1}),0)),"
    return (
        ("(assembly:Some(" + assembly + ")," if assembly else "(")
        + f"{mount}size:{size},core_size:{core},cell_mm:Some({mm}),fuel:Some({fuel}),"
        + (f"mobility:Some({mobility})," if mobility else "")
        + f'{path}voxels:Some("{physical.hex()}"))'
    )


def scene(
    size,
    core,
    physical,
    mm,
    rolling,
    units,
    *,
    rotating_at=0,
    battle=False,
    stock_peers=(),
    assembly=None,
):
    mobility = ("Wheels" if rolling else None) if isinstance(rolling, bool) else rolling
    require(mobility in DRIVES.values(), "unknown mobility")
    kind = "Strider" if mobility == "Walk" else "Tank"
    if rotating_at:
        kind = {"Wheels": "Meridian", "Walk": "Iris", "Joint": "Fumarole"}.get(mobility, kind)
    body = body_definition(size, core, physical, mm, mobility, rotating_at, assembly=assembly)
    field = ",".join(["80"] * 256)
    colors = ",".join(["10"] * 256)
    # Only imported units share the external body. Peers of the same kind
    # without references use the game's own registered template.
    population = (*units, *stock_peers)
    entries = ",\n       ".join(
        f"(kind:{kind}, at:({x},80,{z}), allied:{str(a).lower()})" for x, z, a, _ in population
    )
    yaws = ",".join(str(y) for *_, y in population)
    bindings = f"0:{body}"
    refs = ",".join(f"{i}:0" for i in range(1, len(units)))
    shared = f"\n    unit_body_refs:{{{refs}}}," if refs else ""
    return f"""(
    size:(512,320,512),ground_level:80,
    battle:true,endless_battle:true,idle_enemies:{str(not battle).lower()},
    gun_point:true,gun:(128,80,170),target:(208,80,256),
    airburst_on_target:false,clear_min:(32,32),clear_max:(80,80),
    procedural_relief:false,authored_surface:true,forest_regions:Some([]),
    heightfield:Some((origin:(0,0),cell:32,size:(16,16),heights:[{field}],materials:[{colors}])),
    units:[{entries}],
    unit_yaws:[{yaws}],
    unit_bodies:{{{bindings}}},{shared}
    blocks:[],power_milli:[1000],unit_resistance:180,
)
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("glb", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--mm", type=int, choices=(100, 200), default=200)
    parser.add_argument("--threshold", type=float, default=DEFAULT_COVERAGE)
    parser.add_argument("--fleet", action="store_true")
    parser.add_argument(
        "--assembly",
        help="JSON recipe, auto (rig + bearing), or legacy for a comparison without joints",
    )
    parser.add_argument(
        "--bearing-mm",
        type=int,
        help="Height of the rotating assembly above the rig origin",
    )
    parser.add_argument(
        "--fit-shell",
        action=argparse.BooleanOptionalAction,
        default=None,
        help="override the GLB setting for six-view surface fitting",
    )
    build_pack(**vars(parser.parse_args()))


def build_pack(
    glb,
    out,
    *,
    mm=200,
    threshold=DEFAULT_COVERAGE,
    fleet=False,
    bearing_mm=None,
    fit_shell=None,
    stock_peers=(),
    assembly=None,
):
    metadata = {}
    groups = load_glb(glb, metadata)
    options = bake_options(metadata, mm, bearing_mm=bearing_mm, fit_shell=fit_shell)
    rig = []
    size, core, physical, pack, metrics = bake(
        groups, mm, threshold, metadata, rig_out=rig, **options
    )
    rotating_at = options["rotating_at"]
    spec = metadata.get("studio", {}).get("assembly")
    pack_hash = hashlib.sha256(pack).hexdigest()
    if assembly == "legacy":
        spec = None
    elif assembly is not None:
        spec = "auto" if assembly == "auto" else json.loads(Path(assembly).read_bytes())
        require(spec is not None, "expected assembly recipe")
    elif spec is None and mm >= 200 and (len(rig) > 1 or rotating_at):
        import assembly_catalog

        spec = assembly_catalog.registration(pack_hash) or "auto"
    graph = None
    if spec is not None:
        import assembly_bake

        definition, structural = assembly_bake.from_studio(size, mm, rig, rotating_at, spec)
        graph = assembly_bake.ron(definition)

    # Generate every dependent document before touching a previous good pack.
    def layout(units, *, battle=False, peers=()):
        return scene(
            size,
            core,
            physical,
            mm,
            DRIVES[len(groups)],
            units,
            rotating_at=rotating_at,
            battle=battle,
            stock_peers=peers,
            assembly=graph,
        )

    outputs = {"scene.ron": layout([(208, 256, True, 2)], peers=stock_peers)}
    if fleet:
        outputs["fleet.ron"] = layout(
            # The opening game camera follows the first allied unit.
            # Show all four sides around it, leaving the bottom dock clear.
            [
                (256, 256, True, 2),
                (384, 256, True, 0),
                (128, 256, True, 3),
                (256, 128, True, 1),
                (256, 384, True, 3),
                (384, 384, True, 2),
                (128, 128, True, 1),
                (384, 128, True, 0),
            ]
        )
        if rotating_at:
            # One registration, two independent instances with opposing teams.
            outputs["duel.ron"] = layout([(208, 192, True, 1), (179, 358, False, 3)], battle=True)
    report = {
        "source_hash": hashlib.sha256(glb.read_bytes()).hexdigest(),
        "pitch_mm": mm,
        "size": size,
        "coverage": threshold,
        "cells": sum(map(bool, physical)),
        "groups": metrics,
        "pack_hash": pack_hash,
    }
    if graph is not None:
        report["assembly"] = structural
        report["assembly_source"] = spec
        report["assembly_hash"] = hashlib.sha256(graph.encode()).hexdigest()
    if rotating_at:
        report["rotating_at"] = rotating_at
    if options["fit"]:
        report["surface_fit"] = "six-views-v1"
    outputs["binding.json"] = json.dumps(report, indent=2) + "\n"
    path = out
    # A CLI rebuild may reuse a hand-edited pack. Never leave a launcher
    # addressing an older role or delete an old scene on the user's behalf.
    for name, launcher in (("fleet.ron", "02-Group.cmd"), ("duel.ron", "03-Duel.cmd")):
        if name in outputs:
            continue
        for stale in (name, launcher):
            if (path / stale).exists():
                raise ValueError(f"{stale} belongs to a previous build, choose a fresh --out")
    path.mkdir(parents=True, exist_ok=True)
    (path / "model.vxp").write_bytes(pack)
    for name, value in outputs.items():
        (path / name).write_text(value, encoding="utf-8", newline="\n")
    print(f"{mm} mm: {size}, {report['cells']} cells in {len(groups)} groups, {len(pack)} bytes")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as exc:
        raise SystemExit(f"Studio import failed: {exc}") from None
