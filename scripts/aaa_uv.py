"""UV layout and texel-centre measurements shared by Cycles and readback."""
import numpy as np
from scipy import ndimage

PRIORITY = {"roof": 1.25, "cheek": 1.25, "iff": 1.25, "underside": .82, "micro": .85}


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


def raster(uv, side, *, conflicts=False, owners=False, hits_only=False):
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
    if hits_only:
        return np.bincount(ids, b-a, minlength=len(tr))
    img = np.zeros((side, side+1), np.int32)
    np.add.at(img, (ys, a), 1)
    np.add.at(img, (ys, b), -1)
    counts = img[:, :side].cumsum(axis=1, dtype=np.int32)
    if owners:
        if counts.max() > 1:
            raise ValueError("Multiple material samples at a bake texel")
        img.fill(0)
        np.add.at(img, (ys,a), ids+1)
        np.add.at(img, (ys,b), -ids-1)
        return img[:, :side].cumsum(axis=1, dtype=np.int32)
    if conflicts:
        # A prefix sum tests the whole scanline span without expanding triangles
        # into individual samples. Shared half-open edges never count twice.
        img[:, 0] = 0
        np.cumsum(counts > 1, axis=1, dtype=np.int32, out=img[:, 1:])
        return np.unique(ids[img[ys, b] > img[ys, a]])
    return counts, np.bincount(ids, b-a, minlength=len(tr))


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


# V7/V8 uses one complete 32-pixel row of the 256px emission map. Lowering V_MAX
# to 0.776 (image row >= 0.224) leaves an 82-pixel guard below the buried strip (0.188..0.204).
V_MIN, V_MAX = .064, .776


def buried_faces(points, triangles, parts):
    """Only cull bake samples. Retain all faces for voxelization and cut caps.

    A closed, oriented convex shell is the intersection of its supporting
    halfspaces. All three corners must be strictly inside the SAME shell.
    """
    hidden = np.zeros(len(triangles), bool)
    xyz = points[triangles]
    low, high = xyz.min(1), xyz.max(1)
    for part in np.unique(parts):
        f = triangles[parts == part]
        v = points[np.unique(f)]
        if len(v) < 4:
            continue
        candidates = np.flatnonzero((parts != part) & ~hidden &
                                    (low > v.min(0)+.0005).all(1) &
                                    (high < v.max(0)-.0005).all(1))
        if not len(candidates):
            continue
        edges = np.vstack([f[:, [0,1]], f[:, [1,2]], f[:, [2,0]]])
        directed = set(map(tuple, edges))
        if len(directed) != len(edges) or any((b,a) not in directed for a,b in directed):
            continue
        a,b,c = points[f].transpose(1,0,2)
        n = np.cross(b-a,c-a)
        length = np.linalg.norm(n,axis=1)
        if length.min() < 1e-10:
            continue
        n /= length[:,None]
        d = (a*n).sum(1)
        if np.max(v @ n.T - d) > 2e-6:
            continue
        for start in range(0,len(candidates),256):
            row = candidates[start:start+256]
            hidden[row] = (xyz[row] @ n.T - d < -.0005).all((1,2))
    return hidden


def _orient_and_widen_chart(xy):
    """Align chart to its 2D principal axes and prevent sub-pixel collapse conformally (zero UV shear)."""
    pts = xy.reshape(-1, 2)
    ctr = pts.mean(0)
    centered = pts - ctr
    cov = centered.T @ centered
    _, vecs = np.linalg.eigh(cov)
    # Keep rotation proper (det = +1) so triangle winding never flips!
    basis = vecs[:, ::-1].copy()
    if np.linalg.det(basis) < 0:
        basis[:, 1] = -basis[:, 1]
    rot = centered @ basis
    lo, hi = rot.min(0), rot.max(0)
    span = hi - lo
    # Use conformal (isotropic) boost on tiny/thin charts so curved triangles never shear tangents!
    scale = 1.0
    if 1e-7 < span[1] < .024 and span[0] < .18:
        target_minor = min(.024, max(.016, span[1] * 2.2))
        scale = min(2.4, max(1.0, target_minor / span[1]))
    out = (rot - lo) * scale
    return out.reshape(-1, 3, 2)


def _charts(obj, emitters):
    import bmesh
    from mathutils.bvhtree import BVHTree
    from mathutils import Vector
    bm = bmesh.new()
    bm.from_mesh(obj.data)
    bm.faces.ensure_lookup_table()
    uv = bm.loops.layers.uv.active
    part = bm.faces.layers.int["aaa_part"]
    priority = bm.faces.layers.float["aaa_priority"]
    points = np.array([tuple(v.co) for v in bm.verts])
    indices = np.array([[v.index for v in f.verts] for f in bm.faces])
    hidden = buried_faces(points, indices, np.array([f[part] for f in bm.faces]))
    tree = BVHTree.FromBMesh(bm)
    seen, groups = set(), []
    for face in bm.faces:
        if face in seen or hidden[face.index] or obj.data.materials[face.material_index] in emitters:
            continue
        stack, group = [face], []
        while stack:
            f = stack.pop()
            if f in seen:
                continue
            seen.add(f)
            group.append(f)
            for loop in f.loops:
                if not loop.edge.is_manifold or loop.edge.seam:
                    continue
                other = loop.link_loop_radial_next
                g = other.face
                if g in seen or hidden[g.index] or f.material_index != g.material_index:
                    continue
                if (loop[uv].uv-other.link_loop_next[uv].uv).length < 1e-6 and (
                        loop.link_loop_next[uv].uv-other[uv].uv).length < 1e-6:
                    stack.append(g)
        ids = np.array([f.index for f in group])
        tr = indices[ids]
        xy = np.array([[tuple(l[uv].uv) for l in f.loops] for f in group])
        delta = xy[:,1:]-xy[:,:1]
        areas = np.array([f.calc_area() for f in group])
        size = areas.sum()
        projected = abs(np.linalg.det(delta)).sum()*.5
        if size == 0:
            # Collinear bevel remnants have no samples at any resolution.
            hidden[ids] = True
            continue
        if projected < 1e-15:
            n = max(group,key=lambda f:f.calc_area()).normal
            u = n.orthogonal().normalized()
            xy = points[tr] @ np.array([tuple(u),tuple(n.cross(u))]).T
            projected = abs(np.linalg.det(xy[:,1:]-xy[:,:1])).sum()*.5
        # Tightly bounded UV texel density (~2.5x spread instead of 11.5x) so RNM grain
        # and fastener/bevel crispness remain uniform across panels and small hardware.
        exposed = 0.
        for f,area in zip(group,areas):
            n = f.normal
            p = f.calc_center_median()+n*.00015
            if tree.ray_cast(p,n,6.)[0] is None:
                exposed += area
            elif any(tree.ray_cast(p,(n+Vector(offset)).normalized(),6.)[0] is None
                     for offset in ((.7,0,.8),(-.7,0,.8),(0,.7,.8),(0,-.7,.8))):
                exposed += .65*area
        normal = np.average([tuple(f.normal) for f in group], axis=0, weights=areas)
        mat = obj.data.materials[face.material_index].name
        weight = .94 if normal[2] < -.48 else 1.24
        if exposed < .03*size:
            weight *= .56
        elif exposed < .25*size:
            weight *= .80
        if normal[2] < -.60:
            weight *= .84
        if size < .012 and exposed >= .05*size:
            weight *= 1.12
        if "team" in mat or face[priority] > 1:
            weight *= 1.08
        if mat in {"gun", "steel", "brushed_gunmetal", "steel_machined"} and obj.name.startswith("turret"):
            weight *= 1.10
        weight = float(np.clip(weight, .56, 1.42))
        coords = np.rint(points[tr]*1e5).astype(np.int64)
        side = 1 if coords[:,:,1].min() >= 0 else -1 if coords[:,:,1].max() <= 0 else 0
        coords[:,:,1] *= side or 1
        keys = [tuple(p) for p in coords.reshape(-1,3)]
        signature = (mat,tuple(sorted(set(keys))),round(size,5))
        xy = (xy-xy.min((0,1))) * (weight*np.sqrt(size/projected))
        xy = _orient_and_widen_chart(xy)
        groups.append(dict(obj=obj, ids=ids, tri=tr, xy=xy, keys=keys, side=side,
                           signature=signature, planar=np.linalg.norm(normal) > .999999,
                           size=size))
    bm.free()
    return groups, hidden


def _pack_charts(charts, side):
    """Blender packs a disposable UV mesh. Never edit the original topology."""
    import bpy
    verts, faces, coords = [], [], []
    for chart in charts:
        local = {}
        for tri,xy in zip(chart["tri"],chart["xy"]):
            face = []
            for v,pt in zip(tri,xy):
                key = (v, *pt)
                if key not in local:
                    local[key] = len(verts)
                    verts.append((*pt,0.))
                face.append(local[key])
                coords.extend(pt)
            faces.append(face)
    mesh = bpy.data.meshes.new("V7 layout")
    mesh.from_pydata(verts,[],faces)
    layer = mesh.uv_layers.new()
    layer.data.foreach_set("uv", np.asarray(coords, np.float32))
    proxy = bpy.data.objects.new("V7 layout",mesh)
    bpy.context.collection.objects.link(proxy)
    bpy.ops.object.select_all(action="DESELECT")
    proxy.select_set(True)
    bpy.context.view_layer.objects.active = proxy
    try:
        bpy.ops.object.mode_set(mode="EDIT")
        bpy.ops.mesh.select_all(action="SELECT")
        # 4.25 px per-island margin => >= 8.5 px inter-island clearance in V (>= 11.9 px in U) at 4096^2.
        margin_px = 4.25 if side >= 4096 else 2.25
        bpy.ops.uv.pack_islands(rotate=True, scale=True, margin_method="FRACTION",
                                margin=margin_px/(side*(V_MAX-V_MIN)),shape_method="CONVEX")
        bpy.ops.object.mode_set(mode="OBJECT")
        arr = np.empty(len(coords),np.float32)
        mesh.uv_layers.active.data.foreach_get("uv",arr)
        arr = arr.reshape(-1,3,2)
        arr[:,:,1] = V_MIN + arr[:,:,1]*(V_MAX-V_MIN)
        pos = 0
        for chart in charts:
            end = pos+len(chart["ids"])
            chart["packed"] = arr[pos:end]
            pos = end
    finally:
        if proxy.mode == "EDIT":
            bpy.ops.object.mode_set(mode="OBJECT")
        bpy.data.objects.remove(proxy,do_unlink=True)
        bpy.data.meshes.remove(mesh)


def _snap_missed_charts(charts, side):
    """Nudge <= 0.5 px any tiny chart that slipped between texel centres, preserving 0 overlaps."""
    saved = []
    for idx, chart in enumerate(charts):
        img_uv = chart["packed"].copy()
        img_uv[:, :, 1] = 1.0 - img_uv[:, :, 1]
        h1 = raster(img_uv, side, hits_only=True)
        if h1.sum() > 0:
            continue
        det = np.abs(np.linalg.det(img_uv[:, 1:] - img_uv[:, :1]))
        best_t = int(np.argmax(det))
        cu, cv = img_uv[best_t].mean(0)
        # Offset (0.625, 0.625) inside pixel (ix, iy) sits strictly inside BOTH
        # 4096 texel (ix+0.5, iy+0.5) and 8192 sub-texel (2*ix+1.5, 2*iy+1.5)/2!
        tu = (np.floor(cu * side) + .5) / side
        tv = (np.floor(cv * side) + .5) / side
        du = float(tu - cu)
        dv_blender = float(cv - tv)
        shifted = chart["packed"] + np.array([du, dv_blender], dtype=np.float32)
        if (shifted[:, :, 0].min() < .001 or shifted[:, :, 0].max() > .999
                or shifted[:, :, 1].min() < V_MIN or shifted[:, :, 1].max() > V_MAX):
            continue
        test_img = shifted.copy()
        test_img[:, :, 1] = 1.0 - test_img[:, :, 1]
        if (raster(test_img, side, hits_only=True).sum() > 0
                and raster(test_img, side * 2, hits_only=True).sum() > 0):
            saved.append((idx, chart["packed"]))
            chart["packed"] = shifted
    if saved:
        packed = np.concatenate([g["packed"] for g in charts])
        packed[:, :, 1] = 1.0 - packed[:, :, 1]
        if len(raster(packed, side, conflicts=True)) or len(raster(packed, side * 2, conflicts=True)):
            for idx, orig in saved:
                charts[idx]["packed"] = orig


def layout(objects, side, emitters, *, share_mirrors=True):
    import bpy
    charts, copies, buried = [], [], {}
    for obj in objects:
        groups, buried[obj] = _charts(obj, emitters)
        partners = {g["signature"]:g for g in groups if share_mirrors and g["side"] == 1}
        for g in groups:
            src = partners.pop(g["signature"],None) if g["side"] == -1 else None
            if src and len(set(src["keys"])) == len(np.unique(src["tri"])) and (
                    (g["planar"] and src["planar"]) or
                    sorted(g["keys"]) == sorted(src["keys"])):
                copies.append((g,src))
            else:
                charts.append(g)
    # Detach folded triangles in the proxy, leaving source vertex order intact.
    # At high density even a subpixel fold can reappear after repacking.
    # Split reversed projections before packing (including any unmirrored retries).
    def _split_reversed(chart_list):
        for chart in chart_list:
            xy = chart["xy"]
            det = np.linalg.det(xy[:,1:]-xy[:,:1])
            for i in np.flatnonzero(det * det[np.argmax(abs(det))] < 0):
                chart["tri"][i] = -np.arange(1,4)-3*i

    _split_reversed(charts)
    for attempt in range(20):
        _pack_charts(charts,side)
        packed = np.concatenate([g["packed"] for g in charts])
        packed[:,:,1] = 1-packed[:,:,1]
        bad = np.union1d(raster(packed,side,conflicts=True), raster(packed,side*2,conflicts=True))
        print("UV packing pass", attempt+1, "conflicting triangles", len(bad), flush=True)
        if not len(bad):
            # A fold repair or a cylindrical seam can put the same physical
            # corner at several UV coordinates. Never mirror across that cut.
            retry = []
            accepted = []
            for g,src in copies:
                loc = src["packed"].reshape(-1,2)
                lookup = dict(zip(src["keys"],loc))
                if not np.array_equal(loc,[lookup[k] for k in src["keys"]]):
                    retry.append(g)
                    continue
                dest = np.array([lookup[k] for k in g["keys"]]).reshape(-1,3,2)
                # Require the same triangle boundaries or a different diagonal
                # on the very same polygon. Compare edges of odd multiplicity.
                def boundary(arr):
                    edges = set()
                    for a,b,c in arr:
                        for x,y in ((a,b),(b,c),(c,a)):
                            edge = tuple(sorted((tuple(x),tuple(y))))
                            if edge in edges:
                                edges.remove(edge)
                            else:
                                edges.add(edge)
                    return edges
                if boundary(dest)!=boundary(src["packed"]):
                    retry.append(g)
                    continue
                accepted.append((g,src))
            copies = accepted
            if not retry:
                _snap_missed_charts(charts, side)
                break
            _split_reversed(retry)
            charts.extend(retry)
            continue
        pos = 0
        for chart in charts:
            tri = chart["tri"].copy()
            for index in bad[(bad>=pos)&(bad<pos+len(tri))]:
                tri[index-pos] = -np.arange(1,4)-3*(index-pos)
            chart["tri"] = tri
            pos += len(tri)
    else:
        raise ValueError("V7 packing still contains overlapping samples")
    arrays = {o:np.full((len(o.data.polygons),3,2),-2.,np.float32) for o in objects}
    for chart in charts:
        arrays[chart["obj"]][chart["ids"]] = chart["packed"]
    def assign():
        for obj,arr in arrays.items():
            obj.data.uv_layers.active.data.foreach_set("uv",arr.ravel())
            obj.data.update()
            obj.select_set(True)
        bpy.context.view_layer.objects.active = objects[0]
    assign()
    stats = dict(charts=len(charts),mirror_charts=len(copies),
                 mirrored_m2=sum(g["size"] for g,_ in copies),
                 buried_triangles=sum(int(x.sum()) for x in buried.values()))
    print("V7 layout",stats,flush=True)
    def restore():
        for g,src in copies:
            lookup = dict(zip(src["keys"],src["packed"].reshape(-1,2)))
            arrays[g["obj"]][g["ids"]] = np.array([lookup[k] for k in g["keys"]]).reshape(-1,3,2)
        for obj,arr in arrays.items():
            # Inside surfaces use a blackened alloy patch below the emission guard (0.188..0.204).
            arr[buried[obj]] = [[.498,.803],[.502,.803],[.50,.806]]
            for face in obj.data.polygons:
                mat = obj.data.materials[face.material_index]
                if mat in emitters:
                    u = (emitters.index(mat)+.5)/8
                    arr[face.index] = [[u-.002,.9374],[u+.002,.9374],[u,.9376]]
            if arr.min()<0:
                raise ValueError("Unassigned UV")
        assign()
    return arrays, restore, stats
