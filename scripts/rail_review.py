"""Small orthographic shape proofs from the encoded rail stream.

No game shader, cast shadows or post-processing. The proof checks winding,
category boundaries, UV islands, body placement and the two wheel envelopes.
"""
import numpy as np
from PIL import Image

from rail_finish import PALETTE, EMIT, decals
from rail_sculpt import SCALE, BRIDGE, INNER_REAR, INNER_FRONT, REAR, FRONT, TREAD_A, TREAD_B


def mounted_bogie(vertices, axle, *, registration=False):
    """Mounted coordinates or native-grid lookup. Mirrors rolling::Module.

    The cut faces already lift the rows below the solebar to the rail head.
    Only the renderer needs the projected tangent frame.
    """
    p = vertices["position"].astype("f")/SCALE
    n = vertices["normal"].astype("f")/127
    k = 1-2/axle
    for journal, tread, axis in ((REAR, TREAD_A, -6), (FRONT, TREAD_B, 6)):
        mounted = (vertices["group"] == journal) | (vertices["group"] == tread)
        p[mounted, 0] = axis+(p[mounted, 0]-axis)*k
        n[mounted, 0] /= k
    lifted = 2+p[:, 1]*k
    if registration:
        return np.where((p[:, 1] < axle)[:, None], p,
                        np.column_stack((p[:, 0], lifted, p[:, 2])))
    p[:, 1] = lifted
    n[:, 1] /= k
    return p, n/np.linalg.norm(n, axis=1, keepdims=True)


def assembly(kind, encoded, trucks, slots=2):
    points, triangles = [], []
    count = 0
    def insert(data, x, z=0, yscale=None, keep=None):
        nonlocal count
        v, f = data
        if yscale:
            p, normals = mounted_bogie(v, yscale)
        else:
            p = v["position"].astype("f")/SCALE
            normals = v["normal"].astype("f")/127
        p += [x, 0, z]
        info = np.hstack([p, normals, v["uv"].astype("f")/65535,
                          v["ao"][:, None].astype("f")/255, v["team"][:, None].astype("f")/255])
        points.append(info)
        if keep is not None:
            f = f[keep(v["group"][f[:, 0]])]
        triangles.append(f+count)
        count += len(v)
    if kind == "RailDeck":
        for i in range(slots):
            def keep(g):
                return ((g != BRIDGE) & ((g != REAR) | (i == 0))
                        & ((g != FRONT) | (i == slots-1))
                        & ((g != INNER_REAR) | (i > 0)) & ((g != INNER_FRONT) | (i+1 < slots)))
            insert(encoded, i*60, keep=keep)
    else:
        insert(encoded, 0, keep=lambda g: g != BRIDGE)
    stations = {"RailLoco": (31.5, 97.5), "RailDeck": (17.5, slots*60-16.5),
                "RailBorer": (27.5, 87.5), "RailWagon": (26.5, 94.5)}
    for x in stations[kind]:
        insert(trucks, x, yscale=7 if kind == "RailDeck" else 8)
    return np.concatenate(points), np.concatenate(triangles)


def project(mesh, eye, width=1040, paint=(.29, .47, .76), maps=None):
    pts, f = mesh
    def normalize(v):
        return v/np.linalg.norm(v, axis=-1, keepdims=True)
    forward = normalize(np.array(eye, "f"))
    right = normalize(np.cross([0, 1, 0], forward))
    rot = np.stack([right, np.cross(forward, right), forward], 1)
    p = (pts[:, :3] @ rot).astype("f")
    p[:, 1] *= -1
    p -= p.min(0)
    p *= (width-20)/p[:, 0].max()
    p += 10
    height = int(p[:, 1].max()+11)
    z = np.full(height*width, -1000., "f")
    ids = np.full(height*width, -1, np.int32)
    a, b, c = np.moveaxis(p[f], 1, 0)
    u, v = b-a, c-a
    area = (u[:, 0]*v[:, 1]-u[:, 1]*v[:, 0])
    visible = np.flatnonzero(area < -.0001)
    lo = np.floor(np.minimum.reduce([a, b, c])[:, :2]).astype("i")
    hi = np.ceil(np.maximum.reduce([a, b, c])[:, :2]).astype("i")
    d = hi-lo+1
    samples = np.prod(d[visible], 1, dtype=np.int32)
    offsets = np.cumsum(samples)
    start = 0
    while start < len(visible):
        end = max(start+1, np.searchsorted(offsets, offsets[start]+235000))
        ix = np.repeat(visible[start:end], samples[start:end])
        j = np.arange(len(ix), dtype=np.int32)-np.repeat(
            (offsets[start:end]-samples[start:end])-(offsets[start]-samples[start]), samples[start:end])
        col, row = j % d[ix, 0]+lo[ix, 0], j//d[ix, 0]+lo[ix, 1]
        dx, dy = col.astype("f")+.5-a[ix, 0], row.astype("f")+.5-a[ix, 1]
        l = (v[ix, 1]*dx-v[ix, 0]*dy)/area[ix]
        r = (u[ix, 0]*dy-u[ix, 1]*dx)/area[ix]
        hit = (l >= 0) & (r >= 0) & (l+r <= 1)
        ix = ix[hit]
        pixel = row[hit]*width+col[hit]
        depth = a[ix, 2]+l[hit]*u[ix, 2]+r[hit]*v[ix, 2]
        np.maximum.at(z, pixel, depth)
        front = depth >= z[pixel]
        ids[pixel[front]] = ix[front]
        start = end
    img = np.zeros((height*width, 3), "u1")
    img[:] = (62, 71, 83)
    used = np.flatnonzero(ids >= 0)
    ix = ids[used]
    dx, dy = (used % width).astype("f")+.5-a[ix, 0], (used//width).astype("f")+.5-a[ix, 1]
    l = (v[ix, 1]*dx-v[ix, 0]*dy)/area[ix]
    r = (u[ix, 0]*dy-u[ix, 1]*dx)/area[ix]
    values = np.einsum("ijk,ij->ik", pts[f[ix]], np.stack([1-l-r, l, r], 1))
    n = normalize(values[:, 3:6])
    if maps is None:
        mapped = values[:, 6:8]*4
        index = mapped[:, 0].astype(int)+4*mapped[:, 1].astype(int)
        rgb = np.array([p[:3] for p in PALETTE.values()], "f")[index]
        mark = index == 11
        xy = ((mapped[mark] % 1)*512).astype(int)
        rgb[mark] += decals()[xy[:, 1], xy[:, 0], None]*180
        glow = np.array([EMIT.get(p, (0, 0, 0)) for p in PALETTE], "f")[index]
        gloss = np.array([p[3] for p in PALETTE.values()], "f")[index]
        metal = np.array([p[4] for p in PALETTE.values()], "f")[index]/255
        ao = values[:, 8]
    else:
        def sample(tex):
            uv = (values[:, 6:8]*tex.shape[0]).astype(int)%tex.shape[0]
            return tex[uv[:, 1], uv[:, 0], :3].astype("f")
        rgb, orm, glow = (sample(maps[k]) for k in ("albedo", "orm", "emissive"))
        gloss = orm[:, 1]
        metal = orm[:, 2]/255
        ao = values[:, 8]*np.clip(orm[:, 0]/255, .25, 1)
    rgb *= 1-values[:, 9:10]*(1-np.array(paint))
    source = normalize(np.array([.65, 1., -.35]))
    f0 = .055+metal*.7
    dot = lambda vec: np.clip(np.einsum("ij,j->i", n, vec), 0, 1)
    shine = dot(normalize(source+forward))**(120*(1.05-gloss/256)**2)
    fres = (1-dot(forward))**4
    brightness = (.5+.46*np.maximum(0, n[:, 1])+.37*dot(source))*ao
    rgb *= brightness[:, None]
    rgb += ((.6+f0)*136*shine+(fres*73))[:, None]
    rgb += glow*1.68
    img[used] = np.clip(rgb, 0, 255)
    return Image.fromarray(img.reshape(height, width, 3))


def proof(kind, encoded, trucks, path, width=990):
    mesh = assembly(kind, encoded, trucks)
    views = [project(mesh, eye, width) for eye in ((.92, .66, 1.), (0., 1., .024), (-.35, .27, -1.))]
    sheet = Image.new("RGB", (width, sum(v.height for v in views)))
    y = 0
    for view in views:
        sheet.paste(view, (0, y))
        y += view.height
    sheet.save(path, quality=93)


def reference(gltf):
    """Load the persisted intact GLB, including its actual albedo, ORM and light."""
    from aaa_audit import glb_chunks, view_bytes
    from vxm2_compile import _glb_read_accessor
    from io import BytesIO
    doc, buf = glb_chunks(gltf)
    def colors(idx):
        item = doc["images"][idx]
        with Image.open(BytesIO(view_bytes(doc, buf, item["bufferView"]))) as im:
            return np.array(im.convert("RGB"))
    maps = {key: colors(k) for key, k in (("albedo", 0), ("orm", 2), ("emissive", 3))}
    pts, tri = [], []
    n = 0
    def read(index):
        return _glb_read_accessor(doc, buf, index)
    for node_id in doc["scenes"][0]["nodes"]:
        node = doc["nodes"][node_id]
        for prim in doc["meshes"][node["mesh"]]["primitives"]:
            a = prim["attributes"]
            pos = read(a["POSITION"])+np.array(node.get("translation", [0]*3), "f")
            paint = "team" in doc["materials"][prim["material"]]["name"]
            weights = np.tile(np.array([1., float(paint)], "f"), (len(pos), 1))
            pts.append(np.hstack([pos, read(a["NORMAL"]), read(a["TEXCOORD_0"]), weights]))
            tri.append(read(prim["indices"]).astype(np.int32).reshape(-1, 3)+n)
            n += len(pos)
    return (np.concatenate(pts), np.concatenate(tri)), maps


def compare(path, kind, encoded, trucks, master, atlas, width=710):
    """Side-by-side review of the actual meshes at the same camera and lights."""
    mesh = assembly(kind, encoded, trucks)
    hero, maps = reference(master)
    plates = []
    for eye in ((1.07, .58, 1.), (.18, 1., .66)):
        left = project(hero, eye, width, maps=maps)
        right = project(mesh, eye, width, maps=atlas)
        row = Image.new("RGB", (2*width, max(left.height, right.height)), (62, 71, 83))
        for i, frame in enumerate([left, right]):
            row.paste(frame, (width*i, (row.height-frame.height)//2))
        plates.append(row)
    page = Image.new("RGB", (2*width, sum(p.height for p in plates)))
    page.paste(plates[0], (0, 0))
    page.paste(plates[1], (0, plates[0].height))
    page.save(path, quality=94)


if __name__ == "__main__":
    from argparse import ArgumentParser
    from pathlib import Path
    from rail_finish import ROOT, materials
    from rail_sculpt import read

    parser = ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=("RailBorer", "RailLoco", "RailWagon", "RailDeck"))
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--out", type=Path, default=Path("out/rail"))
    parser.add_argument("--reference", type=Path, help="Foundry hero GLB with embedded textures")
    parser.add_argument("--width", type=int, default=800)
    opt = parser.parse_args()
    if not 320 <= opt.width <= 1600:
        parser.error("width must be in 320..1600")
    encoded = read((opt.root/(opt.kind+".rsh")).read_bytes())
    trucks = read((opt.root/"Bogie.rsh").read_bytes())
    opt.out.mkdir(exist_ok=True, parents=True)
    if opt.reference:
        atlas, glow = materials()
        atlas["emissive"] = glow
        compare(opt.out/(opt.kind+"-compare.preview.jpg"), opt.kind, encoded, trucks,
                opt.reference, atlas, opt.width)
    else:
        proof(opt.kind, encoded, trucks, opt.out/(opt.kind+".preview.jpg"), opt.width)
