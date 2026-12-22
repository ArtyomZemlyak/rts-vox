"""Import the four single-frame Studio tanks. Run the Rust foundry checks afterwards."""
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


def visual_stats(folder, data, *, require_binding=False):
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
    end = len(data)
    if data[4] == 3:
        end -= parts["intact_counts"]+parts["intact_vertices"]+parts["intact_triangles"]
        nv, nt = struct.unpack_from("<II", data, end)
        if (parts["intact_counts"] != 8 or not nt or nv != current["intact_verts"]
                or nt != current["intact_tris"] or 48*nv != parts["intact_vertices"]
                or 14*nt != parts["intact_triangles"]):
            raise ValueError("Stale VXM2 intact counts")
    start = end-parts["triangles"]-parts["vertices"]-8
    nv, = struct.unpack_from("<I",data,start)
    nt, = struct.unpack_from("<I",data,start+4+48*nv)
    if (nv != current["sliced_verts"] or 48*nv != parts["vertices"]
            or nt != current["sliced_tris"] or 16*nt != parts["triangles"]):
        raise ValueError("Stale VXM2 mesh counts")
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
        intact_flags = data[len(data)-parts["intact_triangles"]+13::14]
        if intact_counts != [intact_flags.count(i) for i in range(4)]:
            raise ValueError("GLB and intact material groups disagree")
    flags = data[end-16*nt+15:end:16]
    if (sum(counts) != nt or any(flags.count(i) != n for i,n in enumerate(counts))
            or current["audit"]["energy_shield_tris"] != counts[2]+counts[3]
            or current["audit"]["team_tint_tris"] != counts[1]+counts[3]):
        raise ValueError("GLB and VXM2 material groups disagree")
    return current


def read_cells(data, stats):
    magic, version, _, mm, split, frames = struct.unpack_from("<4sBBHBB", data)
    # Keep catalog verification usable without NumPy or the asset compiler.
    if (version not in (1, 2, 3) or mm not in (100, 200, 250, 300, 400, 500)
            or (magic, split, frames) != (b"VXM2", stats["turret_y"], 1)):
        raise ValueError("Expected a single-frame VXM2 at a supported pitch")
    offset = 22  # header and three material scales
    for _ in range(2):
        offset += 1 + data[offset]
    for _ in range(4 if version == 1 else 5):
        offset += 4 + struct.unpack_from("<I", data, offset)[0]
    nx, ny, nz, count = struct.unpack_from("<BBBH", data, offset)
    if (min(nx, ny, nz) < 1 or max(nx, ny, nz) > 128 or nx*ny*nz > 96**3
            or [nx, ny, nz] != stats["dims"] or count != stats["cells"] or mm != stats["mm"]):
        raise ValueError("Geometry differs from stats.json")
    cells = bytearray(nx * ny * nz)
    for i in range(count):
        index, code = struct.unpack_from("<IB", data, offset + 5 + 5 * i)
        if index >= len(cells) or cells[index] or not code:
            raise ValueError(f"Bad cell {index}")
        cells[index] = code
    return cells


def neighbours(p):
    for axis in range(3):
        for step in (-1, 1):
            q = list(p)
            q[axis] += step
            yield tuple(q)


def convert(kind, source, *, preserve_body=False, check_only=False):
    stats = json.loads((source / "stats.json").read_text("utf8"))
    data = (source / "model.vxm").read_bytes()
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
