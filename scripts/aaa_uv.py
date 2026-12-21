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


def raster(uv, side, *, conflicts=False, owners=False):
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


# V7 uses one complete 32-pixel row of the 256px emission map. The half
# texel guards on both sides account for Repeat and bilinear taps at mip 5.
V_MIN, V_MAX = .064, .790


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
        # Occlusion probes change only sampling density. A missed probe never
        # removes a surface or substitutes a constant material.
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
        weight = 1. if normal[2] < -.48 else np.sqrt(2.)
        if exposed < .03*size:
            weight *= .19
        elif exposed < .25*size:
            weight *= .65
        if normal[2] < -.60:
            weight *= .65
        if size < .012:
            weight *= .58
        elif size < .045:
            weight *= .82
        if "team" in mat or face[priority] > 1:
            weight *= 1.08
        if mat in {"gun", "steel", "brushed_gunmetal", "steel_machined"} and obj.name.startswith("turret"):
            weight *= 1.15
        coords = np.rint(points[tr]*1e5).astype(np.int64)
        side = 1 if coords[:,:,1].min() >= 0 else -1 if coords[:,:,1].max() <= 0 else 0
        coords[:,:,1] *= side or 1
        keys = [tuple(p) for p in coords.reshape(-1,3)]
        signature = (mat,tuple(sorted(set(keys))),round(size,5))
        xy = (xy-xy.min((0,1))) * (weight*np.sqrt(size/projected))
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
        bpy.ops.uv.pack_islands(rotate=True, scale=True, margin_method="FRACTION",
                                margin=1.65/(side*(V_MAX-V_MIN)),shape_method="CONVEX")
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


def layout(objects, side, emitters):
    import bpy
    charts, copies, buried = [], [], {}
    for obj in objects:
        groups, buried[obj] = _charts(obj, emitters)
        partners = {g["signature"]:g for g in groups if g["side"] == 1}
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
    # Split reversed projections before the first packing pass.
    if side >= 4096:
        for chart in charts:
            xy = chart["xy"]
            det = np.linalg.det(xy[:,1:]-xy[:,:1])
            for i in np.flatnonzero(det * det[np.argmax(abs(det))] < 0):
                chart["tri"][i] = -np.arange(1,4)-3*i
    for attempt in range(12):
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
                break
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
            # Inside surfaces use a blackened alloy patch below the emission guard.
            arr[buried[obj]] = [[.498,.800],[.502,.800],[.50,.805]]
            for face in obj.data.polygons:
                mat = obj.data.materials[face.material_index]
                if mat in emitters:
                    u = (emitters.index(mat)+.5)/8
                    arr[face.index] = [[u-.002,.9374],[u+.002,.9374],[u,.9376]]
            if arr.min()<0:
                raise ValueError("Unassigned UV")
        assign()
    return arrays, restore, stats
