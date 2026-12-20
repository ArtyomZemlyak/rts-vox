"""UV layout and texel-centre measurements shared by Cycles and readback."""
import numpy as np
from scipy import ndimage

PRIORITY = {"roof": 1.25, "cheek": 1.25, "iff": 1.25, "underside": .65, "micro": .5}


def mark_faces(objects):
    """Preserve author priorities across Blender's object join."""
    for i, obj in enumerate(objects, 1):
        mesh = obj.data
        priority = float(obj.get("uv_priority", PRIORITY.get(obj.get("visibility"), 1.)))
        if not 0 < priority <= 4:
            raise ValueError(f"Invalid UV priority on {obj.name}")
        for key, typ, value in (("aaa_part", "INT", i), ("aaa_priority", "FLOAT", priority)):
            attr = mesh.attributes.get(key) or mesh.attributes.new(key, typ, "FACE")
            for f in attr.data:
                f.value = value


def prioritize(objects):
    """Merge touching coplanar UVs by projection, without dissolving geometry."""
    import bmesh
    for obj in objects:
        bm = bmesh.new()
        try:
            bm.from_mesh(obj.data)
            uv = bm.loops.layers.uv.active
            priorities = bm.faces.layers.float.get("aaa_priority")
            seen = set()
            for face in bm.faces:
                if face in seen:
                    continue
                group, stack = [], [face]
                while stack:
                    f = stack.pop()
                    if f in seen:
                        continue
                    seen.add(f)
                    group.append(f)
                    for e in f.edges:
                        if e.seam or not e.is_manifold:
                            continue
                        for g in e.link_faces:
                            if g in seen or f.material_index != g.material_index:
                                continue
                            # Keep original smooth chart connectivity even on curved surfaces.
                            a, b = [{l.vert: l[uv].uv for l in p.loops} for p in (f, g)]
                            if all((a[v]-b[v]).length < 1e-6 for v in e.verts):
                                stack.append(g)
                            elif g.normal.dot(face.normal) > .999999 and f.normal.dot(face.normal) > .999999:
                                stack.append(g)
                mat = obj.data.materials[face.material_index]
                weight = face[priorities] if priorities else 1.
                if mat and "team" in mat.name.lower():
                    weight = max(weight, 1.85)
                elif mat and "em_rgb" in mat:
                    weight = .15
                elif weight == 1.:
                    area = sum(f.calc_area() for f in group)
                    if area < .02:
                        weight = .55
                    elif all(f.normal.z < -.75 for f in group):
                        weight = PRIORITY["underside"]
                planar = len(group) > 1 and all(f.normal.dot(face.normal) > .999999 for f in group)
                if planar:
                    # Preserve the unwrap's global scale when stitching a flat patch.
                    loops = list(face.loops)
                    first, second = loops[:2]
                    length = (first.vert.co-second.vert.co).length
                    if length > 1e-8:
                        weight *= (first[uv].uv-second[uv].uv).length/length
                    # Use an orthogonal local frame, preserving metric area.
                    a = face.normal.orthogonal().normalized()
                    b = face.normal.cross(a)
                for f in group:
                    for loop in f.loops:
                        if planar:
                            p = loop.vert.co
                            loop[uv].uv = (a.dot(p), b.dot(p))
                        loop[uv].uv *= weight
            bm.to_mesh(obj.data)
        finally:
            bm.free()
        obj.data.update()


def pack(side, padding=3):
    import bpy
    bpy.ops.uv.pack_islands(rotate=True, scale=True, margin_method="FRACTION",
                            margin=padding/(side*.906), shape_method="CONVEX")


def raster(uv, side, *, conflicts=False):
    """Half-open edge rule. Return overlap counts and per-triangle sample counts."""
    tr = np.asarray(uv, dtype=np.float64).reshape(-1, 3, 2)
    if not np.isfinite(tr).all() or (tr < -1e-5).any() or (tr > 1.00001).any():
        raise ValueError("UV outside atlas")
    x, y = (np.clip(tr, 0, 1)*side).transpose(2, 0, 1)
    lo, hi = [np.ceil(op(y, axis=1)-.5).astype(int) for op in (np.min, np.max)]
    ids = np.repeat(np.arange(len(tr)), hi-lo)
    ys = np.arange(len(ids))-(np.cumsum(hi-lo)-hi)[ids]
    left = np.full(len(ids), np.inf)
    right = -left
    for i in range(3):
        j = (i+1) % 3
        a, b = y[ids, i], y[ids, j]
        use = (a <= ys+.5) != (b <= ys+.5)
        t = (ys+.5-a)/np.where(a != b, b-a, 1.)
        z = x[ids, i]+t*(x[ids, j]-x[ids, i])
        left = np.where(use, np.minimum(left, z), left)
        right = np.where(use, np.maximum(right, z), right)
    a, b = [np.ceil(v-.5).astype(int) for v in (left, right)]
    img = np.zeros((side, side+1), np.int32)
    np.add.at(img, (ys, a), 1)
    np.add.at(img, (ys, b), -1)
    counts = img[:, :side].cumsum(axis=1, dtype=np.int32)
    if conflicts:
        # A prefix sum tests the whole scanline span without expanding triangles
        # into individual samples. Shared half-open edges never count twice.
        img[:, 0] = 0
        np.cumsum(counts > 1, axis=1, dtype=np.int32, out=img[:, 1:])
        return np.unique(ids[img[ys, b] > img[ys, a]])
    return counts, np.bincount(ids, b-a, minlength=len(tr))


def repair_folds(objects, side, emitters):
    """Split folded Smart Project charts after final triangulation, UV only."""
    import bpy
    faces = [(obj.data, f) for obj in objects for f in obj.data.polygons
             if obj.data.materials[f.material_index] not in emitters]
    for attempt in range(5):
        triangles = np.array([[(l.uv.x, 1-l.uv.y) for l in
                              (mesh.uv_layers.active.data[i] for i in f.loop_indices)]
                             for mesh, f in faces], dtype=np.float32)
        bad = raster(triangles, side, conflicts=True)
        if len(bad) and attempt == 0:
            # Include subtexel folds that might land on centres after repacking.
            bad = np.union1d(bad, raster(triangles, side*2, conflicts=True))
        if not len(bad):
            return
        if attempt == 4:
            raise ValueError(f"Unresolved UV folds on {len(bad)} triangles")
        # Offset each offending triangle to detach its UV edges. Packing
        # restores the domain. Do not edit positions, normals or topology.
        for k, index in enumerate(bad):
            mesh, face = faces[index]
            for i in face.loop_indices:
                mesh.uv_layers.active.data[i].uv.x += 1.1 + k*.001
        if emitters:
            for obj in objects:
                for loop in obj.data.uv_layers.active.data:
                    loop.uv.y = (loop.uv.y-.016)/.906
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_all(action="SELECT")
        pack(side)
        bpy.ops.object.mode_set(mode="OBJECT")
        if emitters:
            for obj in objects:
                for loop in obj.data.uv_layers.active.data:
                    loop.uv.y = .016 + loop.uv.y*.906
        # Edit-mode transitions invalidate polygon references.
        faces = [(obj.data, f) for obj in objects for f in obj.data.polygons
                 if obj.data.materials[f.material_index] not in emitters]


def island_ids(mask):
    return ndimage.label(mask, np.ones((3, 3)))[0]


def dilate(ids, maps, radius, strip=0):
    """Bounded Voronoi ownership. True black is a valid seed, never a sentinel."""
    ids = ids.copy()
    ids[:strip] = 0
    if not ids.any():
        raise ValueError("Atlas contains no ordinary samples")
    dist, nearest = ndimage.distance_transform_edt(ids == 0, return_indices=True)
    mask = (ids == 0) & (dist <= radius)
    mask[:strip] = False
    source = tuple(nearest[:, mask])
    ids[mask] = ids[source]
    for name, pixels in maps.items():
        samples = pixels[source].copy()
        if name == "normal":
            n = samples[:, :3].astype(np.float32)/127.5-1
            n /= np.maximum(1e-6, np.linalg.norm(n, axis=1, keepdims=True))
            samples[:, :3] = np.rint((n+1)*127.5)
        pixels[mask] = samples
    return ids


def mip_bleed(ids, albedo):
    """Area-weighted foreign-island and unfilled black fractions per occupied mip block."""
    side = len(ids)
    black = (ids == 0) & (albedo[..., :3].max(axis=2) == 0)
    result = {}
    for level in range(2, 6):
        w = 1 << level
        if side < w:
            continue
        def blocks(arr):
            return arr.reshape(side//w, w, side//w, w)
        weights = blocks(ids != 0).sum((1, 3))
        if not weights.any():
            raise ValueError("Empty UV mask")
        mixed = blocks(ids).max((1, 3)) > blocks(np.where(ids, ids, ids.max()+1)).min((1, 3))
        result[level] = dict(mixed=float(np.average(mixed, weights=weights)),
                             black=float(np.average(blocks(black).mean((1, 3)), weights=weights)))
    return result
