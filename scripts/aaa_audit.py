"""Read back VXM2 v1 QOI and v2/v3 BC packages and check the Blender/Studio export."""
from io import BytesIO
import hashlib
import json
import math
from pathlib import Path
import re
import struct

import numpy as np
from PIL import Image
from scipy import ndimage

from vxm2_compile import ALLOWED_MM, MAX_VOLUME
from aaa_recipe import MAPS, SCENES, fingerprint
from aaa_uv import island_ids, mip_bleed, raster


def require(ok, message):
    if not ok:
        raise ValueError(message)


def basis(normals, tangents):
    for vectors in (normals, tangents[:, :3]):
        require(np.isfinite(vectors).all() and np.allclose(np.linalg.norm(vectors, axis=1), 1, atol=.0101),
                "Non-unit tangent basis")
    error = np.abs((normals*tangents[:, :3]).sum(1)).max()
    require(error < .01 and (np.abs(tangents[:, 3]) == 1).all(), "Bad tangent or handedness")
    return float(error)


def decode_qoi(raw):
    require(raw.startswith(b"qoif") and raw.endswith(b"\0"*7+b"\1") and len(raw) >= 23, "Bad QOI")
    w, h, channels, space = struct.unpack_from(">IIBB", raw, 4)
    require(16 <= w == h <= 4096 and not w & (w-1) and channels in (3, 4) and space <= 1, "QOI dimensions")
    at, pixels = 14, 0
    while at < len(raw)-8:
        op = raw[at]
        at += {254: 4, 255: 5}.get(op, 1 + int(op >> 6 == 2))
        pixels += 1 + (op & 63 if 192 <= op <= 253 else 0)
    require(at == len(raw)-8 and pixels == w*h, "Malformed QOI payload")
    with Image.open(BytesIO(raw)) as im:
        return np.array(im.convert("RGBA"))


def surface_samples(v, t, cells, grid, maps, split, reference=None):
    """Track fixed material points on clipped VXM triangles, in cell units.

    The world probe follows the reference owner. Recover barycentrics on the
    transformed candidate and compare its stored attributes, never shaded RGB.
    """
    pivot = np.array([grid.shape[2]/2, split, grid.shape[0]/2])
    if reference is None:
        indices = []
        xyz = v[t["v"], :3].astype(float)
        area = np.linalg.norm(np.cross(xyz[:,1]-xyz[:,0], xyz[:,2]-xyz[:,0]), axis=1)
        for layer in (0, 1):
            use = np.flatnonzero((t["l"] == layer) & (v[t["v"],7].min(1) > 1/16))
            if not len(use):
                continue
            indices.extend(use[np.argsort(-area[use], kind="stable")[:4]])
        reference = [dict(triangle=int(i), bary=[.21,.32,.47]) for i in indices]
    samples, worst = [], 0.
    for ref in reference:
        face = t[ref["triangle"]]
        tri = v[face["v"]].astype(float)
        owner = cells[face["o"]]
        bary = np.array(ref["bary"])
        point = bary @ tri
        uv = point[6:8]
        def channels(at):
            return {k:im[tuple(np.floor(at[::-1]*im.shape[:2]).astype(int) % im.shape[:2])].tolist()
                    for k, im in maps.items()}
        sample = dict(triangle=ref["triangle"], bary=ref["bary"], owner=owner.tolist(),
                      owner_id=int(face["o"]), layer=int(face["l"]), tint=int(face["f"] & 1),
                      code=int(grid[tuple(owner[::-1])]), local=(point[:3]-owner).tolist(),
                      uv=uv.tolist(), material=channels(uv))
        if "owner" in ref:
            require(sample == ref, "Surface registration changed")
        for yaw in (0, 90, 180, "fragment"):
            detached = yaw == "fragment"
            angle = math.radians(37 if detached else yaw*sample["layer"])
            c, s = math.cos(angle), math.sin(angle)
            rot = np.array([[c,0,s],[0,1,0],[-s,0,c]])
            center = owner + .5 if detached else pivot
            offset = np.array([4.25,2.1,-3.7]) if detached else center
            if detached:
                rot = rot @ np.array([[1,0,0],[0,.8,-.6],[0,.6,.8]])
            world = (tri[:,:3]-center) @ rot.T + offset
            # Independent quarter-turn oracle for the tracked rest point.
            relative = point[:3]-center
            if detached:
                x,y,z = relative
                yz = .6*y+.8*z
                probe = offset + [c*x+s*yz, .8*y-.6*z, c*yz-s*x]
            elif sample["layer"] and yaw:
                x,y,z = relative
                probe = offset + ([z,y,-x] if yaw == 90 else [-x,y,-z])
            else:
                probe = point[:3]
            weights = np.linalg.lstsq((world[1:]-world[0]).T, probe-world[0], rcond=None)[0]
            recovered = np.r_[1-weights.sum(), weights]
            local = rot.T @ (recovered @ world-offset) + center-owner
            tex = recovered @ tri[:,6:8]
            err = max(np.abs(recovered @ world-probe).max(),
                      np.abs(local-sample["local"]).max(), np.abs(tex-uv).max(),
                      np.abs(recovered-bary).max())
            worst = max(worst, float(err))
            require(err < 1e-8 and channels(np.round(tex, 12)) == channels(np.round(uv, 12)),
                    f"Surface drift at {yaw}")
        samples.append(sample)
    return dict(poses=[0,90,180,"fragment"], max_error=worst, samples=samples)


def read_vxm(path, *, include_mesh=False):
    raw = Path(path).read_bytes()
    require(len(raw) <= 64*1024**2, "Oversize VXM")
    f = BytesIO(raw)

    def take(n):
        block = f.read(n)
        require(len(block) == n, "Truncated VXM")
        return block

    def unpack(fmt):
        return struct.unpack("<"+fmt, take(struct.calcsize("<"+fmt)))

    magic, version, flags, mm, split, count, em, rough, metal = unpack("4sBBHBBfff")
    require(magic == b"VXM2" and version in (1,2,3) and flags <= 1 and count and mm in ALLOWED_MM, "Invalid header")
    require(0 <= em <= 24 and 0 <= rough <= 2 and 0 <= metal <= 2, "Bad material scale")
    labels = [take(unpack("B")[0]).decode() for _ in range(2)]
    require(all(s.strip() and s.isprintable() and len(s) <= 24 for s in labels), "Bad labels")
    maps, frames, sizes = {}, [], {}
    pixels = volume = vertices = triangles = 0
    for name in MAPS + (("burned_orm",) if version>=2 else ()):
        blob = take(unpack("I")[0])
        sizes[name] = len(blob)
        if version>=2 and name!="emissive":
            from aaa_bc import read_ktx, texture_profile
            if name == "albedo":
                spec = texture_profile(blob)
            maps[name] = read_ktx(name,blob,side=spec[name][1])
        elif blob:
            require(len(blob) >= 14, "Short QOI")
            pixels += math.prod(struct.unpack_from(">II", blob, 4))
            require(pixels <= 16777216, "Decoded pixel budget")
            maps[name] = decode_qoi(blob)
    require("albedo" in maps and bool(flags) == ("emissive" in maps), "Map flags")
    if version >= 2:
        require(flags and maps["emissive"].shape[:2] == (256,256), "Invalid BC emission palette")
    for frame in range(count):
        x, y, z, n = unpack("BBBH")
        split_y = 0 if frame else split
        volume += x*y*z
        require(0 < min(x,y,z) and max(x,y,z) <= 128 and volume <= MAX_VOLUME
                and split_y < y and 0 < n < 65535, "Invalid frame")
        grid = np.zeros((z,y,x), np.uint8)
        cells = np.empty((n,3), np.int32)
        for i in range(n):
            index, code = unpack("IB")
            require(index < grid.size and not grid.flat[index] and 1 <= code % 16 <= 5
                    and 1 <= code >> 4 <= 15, "Invalid owner record")
            grid.flat[index] = code
            cells[i] = index % x, index//x % y, index//(x*y)
        nv, = unpack("I")
        vertices += nv
        require(nv >= 3 and vertices <= 500000, "Vertex budget")
        v = np.frombuffer(take(nv*48), "<f4").reshape(nv,12)
        require(np.isfinite(v).all() and np.abs(v[:,6:8]).max() <= 65536, "Invalid attributes")
        error = basis(v[:,3:6], v[:,8:])
        nt, = unpack("I")
        triangles += nt
        require(nt and triangles <= 500000, "Triangle budget")
        t = np.frombuffer(take(nt*16), [("v","<u4",3),("o","<u2"),("l","u1"),("f","u1")])
        require(t["v"].max() < nv and t["o"].max() < n and t["f"].max() <= (3 if version >= 2 else 1),
                "Triangle flags or indices")
        owner = cells[t["o"]]
        tri = v[t["v"], :3].astype(float)
        local = tri-owner[:,None]
        require(local.min() >= -.001 and local.max() <= 1.001, "Outside owner")
        require(np.array_equal(t["l"], (owner[:,1] >= split_y) & bool(split_y)), "Wrong layer")
        area = np.linalg.norm(np.cross(tri[:,1]-tri[:,0], tri[:,2]-tri[:,0]), axis=1)
        require(area.min() >= 2e-8, "Degenerate triangle")
        # Owner bounds and layer identity above prove these failure counts are zero.
        metrics = dict(max_tri_span=float(np.ptp(tri, axis=1).max()),
                       max_outside_owner_cells=float(max(0., -local.min(), local.max()-1)),
                       outside_owner_tris=0, wrong_layer_tris=0, cross_turret_y_tris=0, degenerate_tris=0,
                       max_abs_nt=error, team_tint_tris=int((t["f"] & 1).sum()),
                       energy_shield_tris=int(np.count_nonzero(t["f"] & 2)),
                       min_n_len=float(np.linalg.norm(v[:,3:6],axis=1).min()),
                       min_t_len=float(np.linalg.norm(v[:,8:11],axis=1).min()))
        # UV splits may reorder vertices. Hash the ordered clipped positions,
        # owner cells, tint and motion layers without vertex or material indices.
        signature = hashlib.sha256(v[t["v"],:3].tobytes())
        signature.update(owner.tobytes())
        signature.update(t["l"].tobytes())
        signature.update(t["f"].tobytes())
        frames.append(dict(grid=grid, vertices=nv, triangles=nt, team=int((t["f"] & 1).sum()),
                           clipped_sha=signature.hexdigest(),
                           surface=surface_samples(v,t,cells,grid,maps,split_y),
                           geometry=metrics, span_m=(np.ptp(v[:,:3].astype(float),axis=0)*mm/1000).tolist(),
                           used=len(np.unique(t["v"])), max_nt=error,
                           mixed_w=int((np.ptp(v[t["v"],11], axis=1)>0).sum())))
        if include_mesh:
            frames[-1].update(mesh_vertices=v, mesh_triangles=t)
    if version == 3:
        from vxm2_compile import read_intact
        for i, frame in enumerate(frames):
            v, t, end = read_intact(raw, f.tell(), frame["grid"].shape[::-1], 0 if i else split)
            f.seek(end)
            frame.update(intact_verts=len(v), intact_tris=len(t))
            if include_mesh:
                frame.update(intact_vertices=v, intact_triangles=t)
    require(not f.read(), "Trailing VXM data")
    return dict(version=version, mm=mm, split=split, frames=frames, maps=maps, qoi_bytes=sizes, labels=labels, scales=(em, rough, metal))


def glb_chunks(path):
    raw = Path(path).read_bytes()
    require(len(raw) >= 28 and struct.unpack_from("<4sII", raw) == (b"glTF",2,len(raw)), "Bad GLB")
    n, tag = struct.unpack_from("<I4s", raw, 12)
    require(tag == b"JSON" and n % 4 == 0 and n+28 <= len(raw), "Bad GLB JSON")
    doc = json.loads(raw[20:20+n])
    size, tag = struct.unpack_from("<I4s", raw, 20+n)
    require(tag == b"BIN\0" and size+n+28 == len(raw), "Bad GLB BIN")
    return doc, raw[n+28:]


def view_bytes(doc, buf, idx):
    v = doc["bufferViews"][idx]
    start, size = v.get("byteOffset",0), v["byteLength"]
    require(v["buffer"] == 0 and 0 <= start <= start+size <= len(buf), "Invalid GLB buffer range")
    return memoryview(buf)[start:start+size]


def read_glb(path, pngs):
    doc, buf = glb_chunks(path)
    def accessor(idx, width):
        a = doc["accessors"][idx]
        vi = a["bufferView"]
        dt = np.dtype({5121:"u1",5123:"<u2",5125:"<u4",5126:"<f4"}[a["componentType"]])
        require(a["type"] == ("SCALAR" if width == 1 else f"VEC{width}") and "sparse" not in a,
                "Invalid GLB accessor")
        stride = doc["bufferViews"][vi].get("byteStride", width*dt.itemsize)
        return np.ndarray((a["count"],width), dtype=dt, buffer=view_bytes(doc,buf,vi),
                          offset=a.get("byteOffset",0), strides=(stride,dt.itemsize))

    for mat in doc["materials"]:
        pbr = mat["pbrMetallicRoughness"]
        for name, binding in zip((*MAPS,"orm"), (pbr["baseColorTexture"], mat["normalTexture"],
                                  pbr["metallicRoughnessTexture"], mat["emissiveTexture"], mat["occlusionTexture"])):
            img = doc["images"][doc["textures"][binding["index"]]["source"]]
            require(img["mimeType"] == "image/png" and view_bytes(doc,buf,img["bufferView"]) == pngs[name],
                    f"Stale embedded {name}")
    uv, areas = [], []
    for mesh in doc["meshes"]:
        for p in mesh["primitives"]:
            attrs = p["attributes"]
            require("TANGENT" in attrs and p.get("mode", 4) == 4, "Missing GLB triangle tangents")
            basis(accessor(attrs["NORMAL"], 3), accessor(attrs["TANGENT"], 4))
            indices = accessor(p["indices"],1).reshape(-1,3)
            uv.append(accessor(attrs["TEXCOORD_0"],2)[indices])
            a,b,c = accessor(attrs["POSITION"],3)[indices].transpose(1,0,2)
            areas.append(.5*np.linalg.norm(np.cross(b-a,c-a),axis=1))
    pivots = [n.get("translation",[0,0,0]) for n in doc["nodes"] if n.get("name") == "turret_body"]
    # Kit exports baked transforms and exactly two root nodes. A nested,
    # scaled or rotated bearing would invalidate the local translation check.
    roots = doc["scenes"][doc.get("scene",0)]["nodes"]
    require(all(i in roots and not ({"matrix","rotation","scale"} & node.keys())
                for i,node in enumerate(doc["nodes"]) if "mesh" in node), "Unexpected GLB transform")
    require(len(pivots) == 1, "Missing or ambiguous measured GLB bearing")
    return np.concatenate(uv), np.concatenate(areas), pivots[0]


def check_scenes(studio, grid, mm, split, stats=None):
    """Read the generated Studio RON subset. Validate even same-size role swaps."""
    signatures = {}
    for scene in SCENES:
        text = re.sub(r"\s+", "", (Path(studio)/(scene+".ron")).read_text(encoding="utf8"))
        def field(pattern):
            matches = re.findall(pattern, text)
            require(len(matches) == 1, f"{scene} missing or ambiguous {pattern}")
            return matches[0]
        body = bytes.fromhex(field(r'voxels:Some\("([0-9a-fA-F]+)"\)'))
        dims = tuple(map(int,field(r"size:\((\d+,\d+,\d+)\),core_size:").split(",")))
        pitch = int(field(r"cell_mm:Some\((\d+)\)"))
        bearing = int(field(r"rotating_at:Some\((\d+)\)")) if "rotating_at:" in text else 0
        require((dims,pitch,bearing,body) == (grid.shape[::-1],mm,split,grid.tobytes()), f"Stale {scene} body")
        size = int(field(r"core_size:(\d+)"))
        fuel = tuple(map(int,field(r"fuel:Some\(\((\d+,\d+,\d+)\)\)").split(",")))
        roles = grid % 16
        core = np.argwhere(roles == 2)
        require(len(core) == size**3 and (np.ptp(core,axis=0)==size-1).all(), "Invalid core")
        require(roles[fuel[::-1]] == 3 and ndimage.label(roles == 3)[1] == 1, "Invalid fuel or drive")
        lane = None
        if split:
            lane = tuple(map(int,field(r"barrel:Some\(\(\((\d+),(\d+),(\d+)\),\((\d+),(\d+),(\d+)\),(\d+)\)\)")))
            x,y,z,end,top,far,axis = lane
            require(axis == 0 and y >= split and top == y+1 and far == z+1 and x < end <= dims[0]
                    and (roles[z,y,x:end] == 4).all() and ndimage.label(roles == 4)[1] == 1, "Broken barrel")
        if stats is not None:
            expected_core = [*map(int, core.min(axis=0)[::-1]), size]
            barrels = [[list(lane[:3]), list(lane[3:6]), lane[6]]] if lane else []
            require(stats["core"] == expected_core and stats["fuel"] == list(fuel)
                    and stats["barrels"] == barrels, f"{scene} metadata does not match stats")
        signatures[scene] = fingerprint([dims,pitch,bearing,size,fuel,lane,hashlib.sha256(body).hexdigest()])
    require(len(set(signatures.values())) == 1, "Scene physical signatures disagree")
    return signatures


def check_matched(log, expected):
    counts = re.findall(r"\bSTUDIO matched=(\d+)\b", log)
    require(counts and all(int(n) == expected for n in counts), f"STUDIO matched {counts}, expected {expected}")


def check_survival(replay, capture, cells, core):
    """Require a living breach, retained core and actual native PBR bindings."""
    check_matched(capture, 1)
    states = {}
    for name in ("before", "survival", "end"):
        rows = re.findall(rf"\b{name} tick=(\d+) alive=(\w+) cells=(\d+) detached=(\d+)"
                          r" revision=\d+ hash=([0-9a-f]{16})\b", replay)
        require(len(rows) == 1 and rows[0][1] == "true", f"Missing live {name} snapshot")
        tick, _, count, detached, digest = rows[0]
        states[name] = dict(tick=int(tick), cells=int(count), detached=int(detached), hash=digest)
    require(states["before"]["cells"] == cells and states["before"]["detached"] == 0
            and 0 < states["survival"]["tick"] < states["end"]["tick"], "Invalid survival sequence")
    for state in (states["survival"], states["end"]):
        require(0 < state["cells"] * 100 <= cells * 95 and 0 < state["detached"] <= cells-state["cells"],
                "Expected at least 5% loss and detached cells")
    require(core > 0 and re.findall(r"\bintact core=(\d+)\b", replay) == [str(core)], "Damaged core")
    bindings = re.findall(r"\bSTUDIO (shell|pbr_cut) state=(\w+) lit=(\w+)\b", capture)
    expected = {("shell", "Powered", "true"), ("shell", "Unpowered", "false"),
                ("pbr_cut", "Powered", "false")}
    require(expected <= set(bindings) <= expected | {("pbr_cut", "Unpowered", "false")},
            "Missing or inconsistent survival PBR bindings")
    return dict(states=states, intact_core=core, bindings={" ".join(k):bindings.count(k) for k in sorted(set(bindings))})


def tangent_response(p,n,u,t,f):
    """Test unit tangent-space lights against +U and +V (image rows run down)."""
    uv = u[f]
    use = (uv[:,:,1].min(1) > .209) & (uv[:,:,1].max(1) < .937)
    tr = p[f]
    edges = tr[:,1:]-tr[:,:1]
    face = np.cross(edges[:,0],edges[:,1])
    area = np.linalg.norm(face,axis=1)
    d = uv[:,1:]-uv[:,:1]
    det = np.linalg.det(d)
    use &= (np.abs(det)>1e-14) & (area>1e-10)
    normal = n[f].mean(1)
    tangent = t[f,:3].mean(1)
    bitangent = np.cross(normal,tangent)*t[f[:,0],3,None]
    du,dv = (np.linalg.pinv(d) @ edges).transpose(1,0,2)
    expected = -np.sign(det*(face*normal).sum(1))
    bad = (expected!=t[f[:,0],3]) | (np.ptp(t[f,3],axis=1)>0)
    light_u = (tangent*du).sum(1)
    light_v = -(bitangent*dv).sum(1)
    return {str(w):dict(samples=int(mask.sum()),wrong_sign=int((mask&bad).sum()),
                        inverted_u=int((mask&(light_u<=0)).sum()),
                        inverted_v=int((mask&(light_v<=0)).sum()))
            for w in (-1,1) for mask in [use & (t[f[:,0],3]==w)]}


def audit_layout(glb, side, glow):
    """Prove shared samples are reflections of the same UV/position corners."""
    from scipy.spatial import cKDTree
    from vxm2_compile import load_glb_merged
    p,n,u,t,f,*_ = load_glb_merged(glb)
    tr,uv = p[f],u[f]
    ordinary = uv[:,:,1].min(1) > .209
    emitter = uv[:,:,1].max(1) < .125
    # Bilinear tap footprint at mip 5, including Repeat across V=1.
    guard = 16/len(glow)
    require(not glow[len(glow)//8:,:,:3].any() and
            uv[~emitter,:,1].min() >= .125+guard and uv[~emitter,:,1].max() <= 1-guard,
            "Emission taps on an ordinary surface")
    right = ordinary & (tr[:,:,2].max(1) <= 1e-5)
    left = ordinary & (tr[:,:,2].min(1) >= -1e-5) & ~right
    def corners(which,reflect):
        return np.concatenate([tr[which]*[1,1,reflect],uv[which]],2).reshape(-1,5)
    tree = cKDTree(corners(right,1))
    dist = tree.query(corners(left,-1),workers=2)[0].reshape(-1,3)
    mirror = np.zeros(len(f),bool)
    mirror[left] = dist.max(1)<2e-5
    unique = ordinary & ~mirror
    mask,hits = raster(uv[unique],side)
    shared = raster(uv[mirror],side)[0]
    require(not ((shared>0)&(mask==0)).any(), "Mirror outside source coverage")
    require(mask.max()==1 and shared.max()<=1, "Unrelated UV overlap")
    light = tangent_response(p,n,u,t,f)
    require(all(row["wrong_sign"]==row["inverted_u"]==row["inverted_v"]==0 for row in light.values()),
            "Tangent response inverted on exported mesh")
    return mask,dict(mirror_triangles=int(mirror.sum()),shared_texels=int(shared.sum()),
                     missed_unique=int((hits==0).sum()),emission_bleed_0_5=0,
                     tangent_light=light)


def audit_package(root, spec):
    root = Path(root)
    baked, studio = root/"baked", root/"studio"
    stats = json.loads((studio/"stats.json").read_text(encoding="utf8"))
    vx = read_vxm(studio/"model.vxm")
    require(len(vx["frames"]) == 1, "V5 tank recipes require one body frame")
    frame = vx["frames"][0]
    if vx["version"] == 3:
        require(frame["intact_verts"] == stats["intact_verts"] and
                frame["intact_tris"] == stats["intact_tris"], "Stale intact counts")
    grid = frame.pop("grid")
    require({s["layer"] for s in frame["surface"]["samples"]} == {0,1}, "Missing surface layer")
    roles = grid % 16
    require(all(ndimage.label(mask)[1] == 1 for mask in (grid, grid[:,:vx["split"]], grid[:,vx["split"]:])),
            "Disconnected hull or turret")
    for role, name in enumerate(("armour","core","engine","weapon","sensor"),1):
        require(np.count_nonzero(roles == role) == stats["roles"][name] > 0, f"Invalid {name} count")
    require(frame["team"] > 0 and frame["geometry"]["max_tri_span"] <= 1.001, "Missing paint or oversize triangle")
    require(grid[:,0,:].astype(bool).sum() >= spec.physics.min_contacts, "Insufficient support")
    require(list(grid.shape[::-1]) == stats["dims"] and np.count_nonzero(grid) == stats["cells"]
            and frame["triangles"] == stats["sliced_tris"] and frame["vertices"] == stats["sliced_verts"]
            and frame["team"] == stats["audit"]["team_tint_tris"]
            and vx["labels"] == [spec.title,spec.callsign] and vx["mm"] == spec.physics.mm, "Stats mismatch")
    require(frame["used"] == frame["vertices"] and frame["mixed_w"] == 0, "Unused or mixed-handed vertices")
    require(vx["qoi_bytes"] == stats["texture_bytes" if vx["version"]>=2 else "qoi_bytes"] and stats["turret_y"] == vx["split"] and stats["mm"] == vx["mm"]
            and stats["tex_size"] == len(vx["maps"]["albedo"])
            and stats["map_sizes"] == {k: len(v) for k,v in vx["maps"].items()}
            and stats["vxm_bytes"] == sum(stats["sections"].values()) == (studio/"model.vxm").stat().st_size
            and np.allclose(vx["scales"], [spec.emission, stats["roughness_scale"], stats["metallic_scale"]])
            and math.isclose(stats["emissive_strength"], spec.emission), "Stale package metadata")
    signatures = check_scenes(studio, grid, vx["mm"], vx["split"], stats)
    pngs = {k:(baked/(k+".png")).read_bytes() for k in MAPS}
    uv, area, pivot = read_glb(baked/spec.glb, pngs)
    require(math.dist(pivot,spec.physics.bearing) < .0001 and len(uv) == stats["input_tris"], "GLB geometry mismatch")
    error = math.hypot((pivot[1]-stats["ground_y"])*stats["scale_m"]-vx["split"]*vx["mm"]/1000,
                       (pivot[0]-stats["turret_pivot_glb"][0])*stats["scale_m"],
                       (pivot[2]-stats["turret_pivot_glb"][2])*stats["scale_m"])
    require(error < .01 and stats["pivot_error_m"] is not None
            and math.dist(pivot, stats["measured_pivot_glb"]) < 1e-5
            and abs(error-stats["pivot_error_m"]) < 1e-5, "Unverified pivot")
    quality = {}
    for key in MAPS:
        decoded = vx["maps"][key]
        with Image.open(BytesIO(pngs[key])) as im:
            require(im.format == "PNG" and im.size == (len(decoded),)*2, f"{key} resolution mismatch")
            if vx["version"]>=2 and key!="emissive":
                delta = np.asarray(im.convert("RGB"),dtype="f")-decoded
                rms = float(np.sqrt(np.mean(delta**2)))
                require(rms < 6, f"High BC error in {key}: {rms}")
                quality[key] = dict(rms=rms,peak=int(abs(delta).max()))
                continue
            channels = 4 if key == "albedo" else 3
            require(np.array_equal(np.asarray(im.convert("RGBA"))[:,:,:channels],decoded[:,:,:channels]),
                    f"QOI differs from {key} PNG")
    side = len(vx["maps"]["albedo"])
    mask, hits = raster(uv, side)
    mask[:side//16] = 0
    detail = {}
    if (baked/"layout.json").is_file():
        mask,detail = audit_layout(baked/spec.glb,side,vx["maps"]["emissive"])
    a,b,c = uv.transpose(1,0,2)
    du,dv = b-a,c-a
    pixels = .5*side**2*np.abs(du[:,0]*dv[:,1]-du[:,1]*dv[:,0])
    valid = (area > 1e-10) & (uv[:,:,1].max(1) >= (.209 if detail else 1/16))
    density = np.sqrt(pixels[valid]/area[valid])
    order = np.argsort(density)
    weights = area[valid][order].cumsum()
    return dict(frame=frame, layout=detail, compression=quality, physical_sha=hashlib.sha256(grid.tobytes()).hexdigest(),
                templates=signatures, pivot_error_m=error, coverage=float((mask>0).mean()),
                overlap=int((mask>1).sum()), missed=int((hits[valid]==0).sum()),
                density=np.interp([.1,.5,.9], weights/weights[-1], density[order]).tolist(),
                bleed=mip_bleed(island_ids(mask), vx["maps"]["albedo"]))
