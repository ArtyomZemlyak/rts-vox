"""Validate VXM2 fleet frames and import the four legacy single-scene Studio tanks."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import struct

MODELS = {
    "EclipseT1": "eclipse_t1",
    "AegisVortexT1": "aegis_vortex_t1",
    "BehemothT3": "behemoth",
    "NimbusT4": "nimbus",
}
FOUNDRY = Path(__file__).resolve().parents[1] / "data/asset-studio/foundry"


def visual_stats(folder, data, *, require_binding=False, frames=None):
    """Keep immutable physical control metadata separate from new shell measurements.

    Phase 4 GLBs carry the measurements of the sliced mesh, with a binding to
    each of the three exact input files. Older VXM2-only imports use stats.json.
    """
    baseline = (folder/"stats.json").read_bytes()
    control = json.loads(baseline)
    path = folder/"model.glb"
    if not path.exists() and not require_binding:
        return control
    with path.open("rb") as stream:
        magic, version, size, length, tag = struct.unpack("<4sIII4s", stream.read(20))
        if (magic, version, size, tag) != (b"glTF", 2, path.stat().st_size, b"JSON") or length > size-28:
            raise ValueError("Invalid hero GLB")
        doc = json.loads(stream.read(length))
    meta = doc.get("extras", {})
    if "vxm2" not in meta:
        if require_binding:
            raise ValueError("Missing GLB binding")
        return control
    for key, raw in (("control",baseline),("body",(folder/"body.json").read_bytes()),("vxm",data)):
        if meta[key+"_sha256"] != hashlib.sha256(raw).hexdigest():
            raise ValueError(f"Stale hero {key} digest")
    current = meta["vxm2"]
    if current["version"] != data[4] or (current["version"] != control["version"]
                                         and (control["version"], data[4]) != (2, 3)):
        raise ValueError("Unexpected hero format version")
    for key in ("format","mm","dims","cells","turret_y","turret_pivot_cells",
                "scale_m","core","fuel","roles","barrels"):
        if current[key] != control[key]:
            raise ValueError(f"Hero changed physical control field {key}")
    parts = current["sections"]
    if (sum(parts.values()) != len(data) or current["vxm_bytes"] != len(data)
            or current["pivot_error_m"] != 0 or current["audit"]["outside_owner_tris"]
            or current["audit"]["cross_turret_y_tris"] or current["audit"]["wrong_layer_tris"]
            or current["audit"]["degenerate_tris"]):
        raise ValueError("Invalid hero visual measurements")
    if frames is None:
        frames = read_frames(data)
    if (len(frames) != current.get("frame_count",1) or current["turret_y"] != data[8]
            or current["mm"] != struct.unpack_from("<H",data,6)[0]
            or current["dims"] != frames[0]["dims"] or current["cells"] != sum(f["cells"] for f in frames)):
        raise ValueError("Stale VXM2 frame metadata")
    if "frames" in current:
        if current["frames"] != control["frames"] or len(current["frames"]) != len(frames):
            raise ValueError("Stale frame controls")
        for frame, spec in zip(frames,current["frames"]):
            if any(frame[key]!=spec[key] for key in ("dims","cells","split","sliced_verts",
                    "sliced_tris","intact_verts","intact_tris")):
                raise ValueError("Stale per-frame counts")
    for key,section,stride in (("sliced_verts","vertices",48),("sliced_tris","triangles",16),
                               ("intact_verts","intact_vertices",48),("intact_tris","intact_triangles",14)):
        if key.startswith("intact") and data[4]!=3:
            continue
        total = sum(f[key] for f in frames)
        if total!=current[key] or parts[section]!=total*stride:
            raise ValueError("Stale VXM2 mesh counts")
    if data[4]==3 and parts["intact_counts"]!=8*len(frames):
        raise ValueError("Stale VXM2 intact counts")
    nt = current["sliced_tris"]
    counts = [0]*4
    intact_counts = [0]*4
    dual = meta.get("intact_scene") is True
    if dual:
        if data[4] != 3 or len(doc["scenes"]) != 2 or doc["scene"] != 0:
            raise ValueError("Invalid intact GLB scene")
        groups = [{doc["nodes"][i]["mesh"] for i in scene["nodes"]} for scene in doc["scenes"]]
        if groups[0] & groups[1] or groups[0] | groups[1] != set(range(len(doc["meshes"]))):
            raise ValueError("Invalid GLB scene partition")
    for i, mesh in enumerate(doc["meshes"]):
        target = intact_counts if dual and i in groups[0] else counts
        for prim in mesh["primitives"]:
            name = doc["materials"][prim["material"]]["name"]
            flag = int("team" in name) | (2 if "shield_dome" in name else 0)
            target[flag] += doc["accessors"][prim["indices"]]["count"]//3
    if dual:
        intact_flags = b"".join(f["intact_flags"] for f in frames)
        if intact_counts != [intact_flags.count(i) for i in range(4)]:
            raise ValueError("GLB and intact material groups disagree")
    flags = b"".join(f["flags"] for f in frames)
    if (sum(counts) != nt or any(flags.count(i) != n for i,n in enumerate(counts))
            or current["audit"]["energy_shield_tris"] != counts[2]+counts[3]
            or current["audit"]["team_tint_tris"] != counts[1]+counts[3]):
        raise ValueError("GLB and VXM2 material groups disagree")
    return current


def read_frames(data, *, expected_frames=None):
    """Walk both streams in Rust order. No image codecs or NumPy required."""
    if not 22 <= len(data) <= 64*1024**2:
        raise ValueError("Invalid VXM2 extent")
    view = memoryview(data)
    offset = 0

    def take(size):
        nonlocal offset
        offset += size
        if offset > len(view):
            raise ValueError("Truncated VXM2")
        return view[offset-size:offset]

    def read(fmt):
        return struct.unpack("<"+fmt, take(struct.calcsize("<"+fmt)))

    magic, version, flags, mm, split, count, em, rough, metal = read("4sBBHBBfff")
    if (magic != b"VXM2" or version not in (1,2,3) or mm not in (100,200,250,300,400,500)
            or not count or (expected_frames is not None and count != expected_frames)
            or flags > 1 or not (0 <= em <= 24 and 0 <= rough <= 2 and 0 <= metal <= 2)):
        raise ValueError("Invalid VXM2 header, pitch or frame count")
    for _ in range(2):
        label = bytes(take(read("B")[0])).decode()
        if not label.strip() or len(label)>24 or not label.isprintable():
            raise ValueError("Invalid VXM2 label")
    sizes = {}
    for name in ("albedo","normal","orm","emissive","burned_orm")[:4 if version==1 else 5]:
        size, = read("I")
        sizes[name] = size
        take(size)
    if not sizes["albedo"] or flags != bool(sizes["emissive"]) or (version>=2 and not all(sizes.values())):
        raise ValueError("Missing VXM2 texture")

    frames = []
    volume = vertices = triangles = 0
    for i in range(count):
        x,y,z,n = read("BBBH")
        volume += x*y*z
        bearing = 0 if i else split
        if (min(x,y,z)<1 or max(x,y,z)>128 or volume>96**3 or bearing>=y
                or not 0<n<65535 or n>x*y*z):
            raise ValueError("Invalid VXM2 frame")
        grid = bytearray(x*y*z)
        layers = bytearray(n)
        bounds = []
        for j,(index,code) in enumerate(struct.iter_unpack("<IB",take(5*n))):
            if index>=len(grid) or grid[index] or not code>>4 or not 1<=code&15<=5:
                raise ValueError("Invalid VXM2 owner")
            grid[index] = code
            layers[j] = bool(bearing) and index//x%y>=bearing
            a,b,c = index%x,index//x%y,index//(x*y)
            bounds.append((a-.001,a+1.001,b-.001,b+1.001,c-.001,c+1.001))
        nv, = read("I")
        vertices += nv
        if nv<3 or vertices>750_000:
            raise ValueError("Invalid VXM2 vertex count")
        positions = list(struct.iter_unpack("<3f36x",take(48*nv)))
        nt, = read("I")
        triangles += nt
        if not nt or triangles>750_000:
            raise ValueError("Invalid VXM2 mesh counts")
        records = take(16*nt)
        for a,b,c,owner,layer,flag in struct.iter_unpack("<IIIHBB",records):
            if (max(a,b,c)>=nv or owner>=n or layers[owner]!=layer or flag>3
                    or a==b or b==c or c==a):
                raise ValueError("Invalid sliced triangle")
            x0,x1,y0,y1,z0,z1 = bounds[owner]
            for u,v,w in (positions[a],positions[b],positions[c]):
                if not (x0<=u<=x1 and y0<=v<=y1 and z0<=w<=z1):
                    raise ValueError("VXM2 vertex outside owner")
        del positions
        frames.append(dict(grid=grid, dims=[x,y,z], cells=n, split=bearing,
                           sliced_verts=nv, sliced_tris=nt, flags=bytes(records[15::16])))
    if version==3:
        vertices = triangles = 0
        for frame in frames:
            nv,nt = read("II")
            vertices += nv
            triangles += nt
            if vertices>750_000 or triangles>750_000 or bool(nv)!=bool(nt) or (nt and nv<3):
                raise ValueError("Invalid intact frame counts")
            heights = [y for y, in struct.iter_unpack("<4xf40x", take(nv*48))]
            records = take(nt*14)
            bearing = frame["split"]
            for a,b,c,layer,flag in struct.iter_unpack("<IIIBB",records):
                if max(a,b,c)>=nv or a==b or b==c or c==a or flag>3:
                    raise ValueError("Invalid intact triangle")
                y = heights[a], heights[b], heights[c]
                if (layer != int(bool(bearing) and min(y)>=bearing)
                        or (bearing and not layer and max(y)>bearing)):
                    raise ValueError("Invalid intact turret split")
            frame.update(intact_verts=nv, intact_tris=nt, intact_flags=bytes(records[13::14]))
    if offset != len(data):
        raise ValueError("Trailing VXM2 bytes")
    return frames


def read_cells(data, stats, *, frame_index=0):
    """Return one local grid, defaulting to the original root-only API."""
    specs = stats.get("frames", [stats])
    frames = read_frames(data, expected_frames=len(specs))
    if (frames[0]["split"]!=stats["turret_y"] or struct.unpack_from("<H",data,6)[0]!=stats["mm"]
            or any(f["dims"]!=s["dims"] or f["cells"]!=s["cells"] for f,s in zip(frames,specs))):
        raise ValueError("Geometry differs from stats.json")
    return frames[frame_index]["grid"]


def neighbours(p):
    for axis in range(3):
        for step in (-1, 1):
            q = list(p)
            q[axis] += step
            yield tuple(q)


def convert(kind, source, *, preserve_body=False, check_only=False):
    stats = json.loads((source / "stats.json").read_text("utf8"))
    data = (source / "model.vxm").read_bytes()
    if data[9] != 1:
        raise ValueError("Legacy scene.ron import cannot derive articulated body controls")
    cells = read_cells(data, stats)
    scene = (source / "scene.ron").read_text("utf8")
    match = re.search(r'voxels:\s*Some\("([0-9a-fA-F]+)"\)', scene)
    if not match or bytes.fromhex(match[1]) != cells:
        raise ValueError("Studio scene and model cells differ")

    nx, ny, nz = stats["dims"]
    split = stats["turret_y"]
    barrels = stats["barrels"]
    if kind == "EclipseT1" and len(barrels) == 1:
        # Studio exports just the first bore. The opposite one is armoured
        # in the original cells. Keep those roles intact and test both paths.
        (x, y, z), (ex, ey, ez), axis = barrels[0]
        barrels.append([[x, y, nz - ez], [ex, ey, nz - z], axis])
    names = ["chassis", "turret"] + [f"cannon_{i}" for i in range(len(barrels))]
    owners = {}
    for i, code in enumerate(cells):
        if code:
            p = (i % nx, i // nx % ny, i // (nx * ny))
            owners[p] = int(p[1] >= split)
    for member, ((x, y, z), end, axis) in enumerate(barrels, 2):
        if axis or end != [nx, y + 1, z + 1] or y < split:
            raise ValueError("Expected a single-cell +X bore")
        for u in range(x, nx):
            if (u, y, z) not in owners:
                raise ValueError("Interrupted barrel")
        # Assign the muzzle cross-section back to the mantlet, staying above the split.
        for _, v, w in (p for p in owners if p[0] == nx - 1):
            if abs(v - y) > 3 or abs(w - z) > 2 or v < split:
                continue
            for u in reversed(range(x + 1, nx)):
                if (u, v, w) not in owners:
                    break
                owners[u, v, w] = member

    # Rings and muzzle brakes projecting outside the bore section stay with
    # their barrel. Flood the turret from the breech without crossing a bore.
    turret = {p for p, owner in owners.items() if owner == 1}
    queue = [tuple(barrels[0][0])]
    turret.remove(queue[0])
    for p in queue:
        for q in neighbours(p):
            if q in turret:
                turret.remove(q)
                queue.append(q)
    for p in sorted(turret):
        if p not in turret:
            continue
        component, mounts = [p], set()
        turret.remove(p)
        for cell in component:
            for q in neighbours(cell):
                if q in turret:
                    component.append(q)
                    turret.remove(q)
                elif owners.get(q, 0) >= 2:
                    mounts.add(owners[q])
        if len(mounts) != 1:
            raise ValueError(f"Ambiguous barrel attachment at {p}")
        member = mounts.pop()
        for cell in component:
            owners[cell] = member

    pins, retention = [], []
    for child in range(1, len(names)):
        parent = 0 if child == 1 else 1
        contacts = []
        for p, owner in owners.items():
            if owner != parent:
                continue
            axis = 1 if child == 1 else 0
            q = list(p)
            q[axis] += 1
            if owners.get(tuple(q)) == child:
                    contacts.append([list(p), axis])
        if not contacts:
            raise ValueError(f"No mount for {names[child]}")
        # Distribute a bounded number of pins symmetrically across each interface.
        count = min(24, len(contacts))
        pins.extend(contacts[(2 * i + 1) * len(contacts) // (2 * count)] for i in range(count))
        retention.append([names[parent], names[child], max(1, count // 2)])
    frame = dict(size=stats["dims"], cells=cells.hex(), owners=bytes(owners.values()).hex(),
                 names=names, pins=pins, retention=retention, drive=["chassis"],
                 release=True, barrels=barrels, attach=None)
    body = dict(kind=kind, mm=stats["mm"], core=stats["core"], split=split, fuel=stats["fuel"],
                wheel_radius=0, rear_trailer=False, frames=[frame], legs=[])
    dest = FOUNDRY / kind
    if preserve_body:
        if json.loads((dest/"body.json").read_text("utf8")) != body:
            raise ValueError(f"{kind} would change the physical body or attachments")
        if read_cells((dest/"model.vxm").read_bytes(), stats) != cells:
            raise ValueError(f"{kind} would change the playable cell grid")
    if check_only:
        return
    dest.mkdir(exist_ok=True)
    if not preserve_body:
        (dest / "body.json").write_text(json.dumps(body, separators=(",", ":")) + "\n",
                                        encoding="utf8", newline="\n")
    for filename in ("model.vxm", "stats.json"):
        temporary = dest / (filename+".tmp")
        if filename == "stats.json" and kind == "EclipseT1":
            # Publish the same two bores that passed the physical body check.
            temporary.write_text(json.dumps(stats, indent=2, ensure_ascii=False),
                                 encoding="utf8", newline="\n")
        else:
            shutil.copyfile(source / filename, temporary)
        temporary.replace(dest / filename)
    print(kind, len(owners), "cells", len(pins), "pins", len(barrels), "barrels")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="directory containing the four Studio projects")
    parser.add_argument("--preserve-body", action="store_true",
                        help="Require every existing physical body and cell code to match before replacing artwork")
    args = parser.parse_args()
    if args.preserve_body:
        for model, folder in MODELS.items():
            convert(model, args.root/folder/"studio", preserve_body=True, check_only=True)
    for model, folder in MODELS.items():
        convert(model, args.root / folder / "studio", preserve_body=args.preserve_body)
