"""Standard glTF roundtrip for an original chassis with a registered rig.

The reference hull in each mesh is the unmodified physical registration.
A tool can edit the convex assemblies beside it. The game regenerates that
hull from the volume on damage, so no intact mesh can cover an open hole.
"""

import hashlib
from collections import defaultdict

import meridian
import mesh_to_studio as mesh

# 50 mm in GLB node space. All frames (including large industrial buildings)
# fit the checked GLB codec. The matrix applies scale and articulated rest pose.
STEP = 0.05
PADDING = 4


def name(group):
    s = group.segment
    return "Hull" if s is None else "Upper" if s == 255 else f"Link-{s:02d}"


def descriptor(root, kind, groups):
    digest = hashlib.sha256()
    for ext in (".json", ".bin"):
        with (root / (kind + ext)).open("rb") as f:
            digest.update(f.read())
    meters = groups[0].mm * 0.001
    frames = {}
    for g in groups:
        matrix = []
        for axis in g.axes:
            matrix.extend([v * meters / STEP for v in axis] + [0.0])
        for a in range(3):
            offset = sum(axis[a] for axis in g.axes) * PADDING
            matrix.append((g.origin[a] - offset) * meters)
        frames[name(g)] = matrix + [1.0]
    return {"kind": kind, "version": 1, "template": digest.hexdigest(), "frames": frames}


def hull(group):
    """Emit maximal equal-colour quads, including all interior wall surfaces."""
    cells = group.cells
    for axis in range(3):
        a, b = (axis + 1) % 3, (axis + 2) % 3
        for sign in (-1, 1):
            planes = defaultdict(dict)
            for cell, mat in cells.items():
                x, y, z = cell
                if axis == 0:
                    neighbour = x + sign, y, z
                elif axis == 1:
                    neighbour = x, y + sign, z
                else:
                    neighbour = x, y, z + sign
                if neighbour not in cells:
                    planes[cell[axis] + int(sign > 0)][cell[a], cell[b]] = mat
            normal = tuple(sign if j == axis else 0 for j in range(3))
            for plane, flat in sorted(planes.items()):
                for u, v in sorted(flat, key=lambda p: p[::-1]):
                    mat = flat.get((u, v))
                    if not mat:
                        continue
                    end = u + 1
                    while flat.get((end, v)) == mat:
                        end += 1
                    bottom = v + 1
                    while all(flat.get((i, bottom)) == mat for i in range(u, end)):
                        bottom += 1
                    for j in range(v, bottom):
                        for i in range(u, end):
                            del flat[i, j]
                    pts = []
                    for x, y in [(u, v), (end, v), (end, bottom), (u, bottom)]:
                        coords = [0, 0, 0]
                        coords[axis], coords[a], coords[b] = plane, x, y
                        pts.append(tuple(coords))
                    yield mat, (pts if sign > 0 else pts[::-1], normal)


def to_local(face):
    points, normal = face
    return [tuple((c + PADDING) * STEP * 10 for c in p) for p in points], normal


def export(path, registration, items):
    model = meridian.Model()
    for g, pieces in items:
        node = name(g)
        # One locked reference surface per finish. Do not mix it with the
        # closed solids. A cut exposing this surface belongs to game physics.
        reference = defaultdict(list)
        for mat, face in hull(g):
            reference[mat].append(to_local(face))
        for mat, faces in sorted(reference.items()):
            model.parts[node, mat, 0].append(faces)
        for mat, faces, _ in pieces:
            solid = [to_local((p, meridian.normal(*p[:3]))) for _, p in faces]
            model.parts[node, mat, 1].append(solid)
    path.parent.mkdir(parents=True, exist_ok=True)
    meridian.glb(
        model,
        path,
        title=registration["kind"],
        callsign=registration["kind"],
        generator="RTS Vox / registered fleet",
        palette=meridian.PALETTE + [("Iris", "8797c9", 0.24, 0.42)],
        registration=registration,
    )


def read(path, registration):
    nodes = mesh.load_glb(path, registration=registration)
    for shapes in nodes:
        solids = meridian.Model()
        for mat, role, faces in shapes:
            mesh.require(
                1 <= mat <= 15 and role == 1, "registered assemblies do not change gameplay roles"
            )
            # GLB coordinates have already passed the closed convexity check.
            local = [[tuple(round(v / STEP - PADDING, 5) for v in p) for p in f] for f in faces]
            solids.parts["Deck", mat, 1].append([(f, meridian.normal(*f[:3])) for f in local])
        yield solids
