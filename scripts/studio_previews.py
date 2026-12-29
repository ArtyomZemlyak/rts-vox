"""CPU previews for the stock Voxel Studio assets. No simulation state or GPU.

Import only for --previews. Uses numpy and Pillow with WebP, as does the asset
pipeline. The public interface is attach_previews(), and --only warms the same
cache one asset at a time. All assets are local published files.
"""
import argparse
import base64
import hashlib
from io import BytesIO
import json
import os
from pathlib import Path
import re
import struct
import sys
import tempfile

import numpy as np
from PIL import Image, ImageFilter, features

# Existing rail scripts use sibling imports even when Studio is a package.
if __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
try:
    import rail_finish
    import rail_review
    import rail_sculpt
    import vxm2_compile as vxm
finally:
    if __package__:
        sys.path.pop(0)


SIZE = (640, 384)
WIDTH, HEIGHT = (n * 3 // 2 for n in SIZE)
SUN_SIZE = 448
FAMILIES = {"foundry", "rail"}


def _foundry(path):
    """Stock GLBs from aaa_hero_export.glb, never the collision proxy or Damage scene."""
    raw = path.read_bytes()
    magic, version, size, length, tag = struct.unpack_from("<4sIII4s", raw)
    if (magic, version, size, tag) != (b"glTF", 2, len(raw), b"JSON"):
        raise ValueError(f"Invalid GLB header in {path}")
    offset = 20 + length
    doc = json.loads(raw[20:offset])
    buf = memoryview(raw)[offset + 8:]
    if struct.unpack_from("<I4s", raw, offset) != (len(buf), b"BIN\0"):
        raise ValueError(f"Invalid GLB binary chunk in {path}")

    def atlas(index):
        item = doc["images"][index]
        view = doc["bufferViews"][item["bufferView"]]
        start = view.get("byteOffset", 0)
        with Image.open(BytesIO(buf[start:start + view["byteLength"]])) as image:
            return np.array(image.convert("RGBA" if index == 4 else "RGB"))

    def read(index):
        return vxm._glb_read_accessor(doc, buf, index)

    scene = doc["scenes"][doc.get("scene", 0)]
    if scene.get("name", "Intact") != "Intact":
        raise ValueError(f"Expected stock rest pose in {path}")
    parts, indices, surfaces = [], [], []
    count = 0
    for node_id in scene["nodes"]:
        node = doc["nodes"][node_id]
        if any(k in node for k in ("matrix", "rotation", "scale", "children")):
            raise ValueError(f"Unsupported node transform in stock GLB {path}")
        mesh = doc["meshes"][node["mesh"]]
        for prim in mesh["primitives"]:
            attrs = prim["attributes"]
            mat = doc["materials"][prim["material"]]
            data = np.column_stack([read(attrs[k]) for k in
                                    ("POSITION", "NORMAL", "TEXCOORD_0", "TANGENT")]).astype("f")
            data[:, :3] += np.array(node.get("translation", (0, 0, 0)), "f")
            face = read(prim["indices"]).reshape(-1, 3).astype("i")
            if face.min() < 0 or face.max() >= len(data) or not np.isfinite(data).all():
                raise ValueError(f"Bad stock primitive in {path}")
            parts.append(data)
            indices.append(face + count)
            surfaces.append(np.full(len(face), vxm.surface_flags(node, mesh, mat), "u1"))
            count += len(data)
    # The exporter stores the same four maps for all armour primitives. The
    # separate shield uses two more images (RGBA veil and emission).
    flags = np.concatenate(surfaces)
    maps = [atlas(i) for i in range(6 if (flags & vxm.ENERGY_SHIELD_FLAG).any() else 4)]
    return np.concatenate(parts), np.concatenate(indices), flags, maps


def _rail(kind, paths):
    vertices, faces = rail_sculpt.read(paths[0].read_bytes())
    if kind == "Bogie":
        data = np.column_stack((vertices["position"].astype("f") / rail_sculpt.SCALE,
                                vertices["normal"].astype("f") / 127,
                                vertices["uv"].astype("f") / 65535,
                                vertices["ao"].astype("f") / 255,
                                vertices["team"].astype("f") / 255))
    else:
        # Includes both trucks at the correct axle heights and both RailDeck slots.
        trucks = rail_sculpt.read(paths[1].read_bytes())
        data, faces = rail_review.assembly(kind, (vertices, faces), trucks)
    return data, faces.astype("i"), np.zeros(len(faces), "u1"), None


def _unit(v):
    return v / np.maximum(np.sqrt(np.sum(v*v, axis=-1, keepdims=True)), 1e-8)


def _dot(a, b):
    return np.einsum("...i,i->...", a, b)


def _camera(direction):
    eye = _unit(np.array(direction, "f"))
    right = _unit(np.cross(np.array((0, 1, 0), "f"), eye))
    return np.array([right, np.cross(right, eye), eye], "f")


def _project(p, camera, size, margin):
    q = np.einsum("ij,kj->ik", p, camera)
    lo, hi = q[:, :2].min(0), q[:, :2].max(0)
    scale = np.float32(np.min((np.array(size, "f") * margin) / np.maximum(hi-lo, 1e-6)))
    shift = np.array(size, "f") * .5 - (lo+hi) * (.5*scale)
    q *= scale
    q[:, :2] += shift
    return q, scale, shift


def _runs(lengths, starts):
    """Expand variable-length integer runs into owner IDs and coordinates."""
    end = np.cumsum(lengths)
    owner = np.repeat(np.arange(len(lengths), dtype="i"), lengths)
    coord = np.arange(len(owner), dtype="i") + (starts + lengths - end.astype("i"))[owner]
    return owner, coord


def _raster(q, faces, width, height):
    """Scanline spans as in aaa_measure.front_faces, with bounded depth batches.

    Depth grows toward the viewer. The two barycentric gradients also serve
    attribute interpolation. A pixel on a shared edge belongs to one span.
    """
    a, b, c = np.moveaxis(q[faces], 1, 0)
    u, v = b-a, c-a
    det = u[:, 0]*v[:, 1] - u[:, 1]*v[:, 0]
    ids = np.flatnonzero(det < -1e-6)
    grad = np.column_stack((v[:, 1], -v[:, 0], -u[:, 1], u[:, 0]))
    grad /= np.where(det == 0, 1, det)[:, None]
    z = np.full(width*height, -1e8, "f")
    winner = np.full(width*height, -1, "i")

    def bound(x, limit):
        return np.ceil(np.clip(x-.5, 0, limit)).astype("i")

    low = bound(np.minimum(np.minimum(a[:, 1], b[:, 1]), c[:, 1]), height)
    high = bound(np.maximum(np.maximum(a[:, 1], b[:, 1]), c[:, 1]), height)
    lengths = high[ids]-low[ids]
    cuts = np.cumsum(lengths)
    begin = 0
    while begin < len(ids):
        stop = np.searchsorted(cuts, cuts[begin]+100_000, side="right")
        group = ids[begin:stop]
        which, y = _runs(lengths[begin:stop], low[group])
        begin = stop
        tri = group[which]
        centre = y.astype("f")+.5
        left = np.full(len(y), width, "f")
        right = np.zeros(len(y), "f")
        for p, r in ((a, b), (b, c), (c, a)):
            yy, end = p[tri, 1], r[tri, 1]
            active = (yy <= centre) != (end <= centre)
            x = p[tri, 0] + (centre-yy) * (r[tri, 0]-p[tri, 0]) / np.where(active, end-yy, 1)
            np.minimum(left, x, out=left, where=active)
            np.maximum(right, x, out=right, where=active)
        x0 = bound(left, width)
        spans = np.maximum(bound(right, width)-x0, 0)
        total = np.cumsum(spans)
        start = 0
        while start < len(spans):
            last = np.searchsorted(total, total[start]+240_000, side="right")
            rows, x = _runs(spans[start:last], x0[start:last])
            rows += start
            start = last
            f = tri[rows]
            px = y[rows]*width+x
            dx = x.astype("f")+.5-a[f, 0]
            dy = centre[rows]-a[f, 1]
            l = grad[f, 0]*dx + grad[f, 1]*dy
            r = grad[f, 2]*dx + grad[f, 3]*dy
            depth = a[f, 2]+l*u[f, 2]+r*v[f, 2]
            np.maximum.at(z, px, depth)
            hit = depth == z[px]
            # Defined tie break for exact overlaps, including across batches.
            np.put(winner, px[hit], f[hit])
    return z, winner, grad

def _sample(texture, uv):
    x, y = (uv * np.array(texture.shape[1::-1], "f")).astype("i").T
    return texture[y, x].astype("f") / 255


def _coating(data, flags, maps):
    """Return the normal, linear base colour, ORM and linear emission per sample."""
    uv = np.clip(data[:, 6:8], 0, .999999)
    normal = data[:, 3:6]
    if maps is None:
        # Same UV islands, paint, lamps and badges as rail_review.project.
        # No runtime BC7 decoder, regenerated procedural atlas or SciPy required.
        cells = (uv*4).astype("i")
        ix = cells[:, 1]*4 + cells[:, 0]
        paint = np.array(list(rail_finish.PALETTE.values()), "f")[ix] / 255
        emit = np.array([rail_finish.EMIT.get(k, (0, 0, 0))
                         for k in rail_finish.PALETTE], "f")[ix] / 255
        colour = paint[:, :3]
        mark = ix == list(rail_finish.PALETTE).index("sign")
        if mark.any():
            x, y = ((uv[mark]*4-cells[mark])*rail_finish.N).astype("i").T
            colour[mark] += rail_finish.decals()[y, x, None]*.7
        orm = np.column_stack((data[:, 8], paint[:, 3:5]))
        team = data[:, 9:10]
    else:
        colour, bump, orm, emit = (_sample(t, uv) for t in maps[:4])
        tangent = data[:, 8:11]
        bitangent = np.cross(normal, tangent)*data[:, 11:12]
        bump = bump*2-1
        normal = tangent*bump[:, :1] + bitangent*bump[:, 1:2] + normal*bump[:, 2:]
        team = (flags[:, None] & vxm.TEAM_TINT_FLAG).astype("f")
    colour = colour**2.2 * (1-team*np.array([.86, .52, .04], "f"))
    return _unit(normal), colour, orm, emit**2.2


def _lighting(data, flags, maps, eye, sun, light_depth, ambient):
    """Key, broad sky and grazing reflections, following aaa_hero_export.render."""
    normal, colour, orm, emit = _coating(data, flags, maps)
    ao, rough, metal = orm.T
    facing = np.clip(_dot(normal, eye), 0, 1)
    direct = np.maximum(_dot(normal, sun), 0)
    # The light-space coordinates are appended after the original attributes.
    x, y, z = data[:, -3:].T
    shadow = np.zeros_like(z)
    for i, j in ((0, 0), (-1, 0), (1, 0), (0, 1), (0, -1)):
        f = (y.astype("i")+j)*SUN_SIZE + (x.astype("i")+i)
        shadow += .2 * np.clip((light_depth[f]-z-1.7)*.32, 0, 1)
    light = (1-.74*shadow)
    half = _unit(sun+eye)
    spec = np.maximum(_dot(normal, half), 0)**(6+64*(1-rough))
    fresnel = (1-facing)**4
    reflection = 2*normal[:, 1]*facing-eye[1]
    sky = np.clip(.38+.58*reflection, .08, .92)
    strip = np.exp(-((reflection-.40)/.13)**2)
    env = (sky + strip*(1-rough)**2)[:, None]*np.array((.68, .84, 1.), "f")
    diffuse = .52+.31*normal[:, 1]+1.24*light*direct
    rgb = colour*(diffuse*(1-.56*metal))[:, None]
    rgb += (.039+metal[:, None]*colour)*((spec*light*1.75)[:, None]+env)
    rgb += fresnel[:, None]*np.array((.086, .14, .21), "f")
    return rgb*(ambient*ao)[:, None] + emit*3.4


def _cavity(z):
    """Screen-space contact shading. Reject the backdrop and distant surfaces."""
    z = z.reshape(HEIGHT, WIDTH)
    occ = np.zeros_like(z)
    for step in (3, 10, 24):
        for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)):
            gap = (np.roll(z, (step*dy, step*dx), axis=(0, 1))-z)/step
            occ += np.clip(gap-.58, 0, 1)*np.clip(1.8-gap*.20, 0, 1)
    return np.exp(occ.ravel()*-.057)


def _ground(light_depth, sun, scale, shift, camera, view_scale, view_shift):
    """Project the light's silhouette onto the plane through the lowest vertex."""
    # Invert the orthographic camera on y=0 and map into light space.
    right, down, eye = camera
    x = (np.arange(WIDTH, dtype="f")+.5-view_shift[0]) / view_scale
    y = (np.arange(HEIGHT, dtype="f")+.5-view_shift[1]) / view_scale
    slope = down-eye*(down[1]/eye[1])

    def project(axis, delta):
        a = _dot(right, axis)*scale
        b = _dot(slope, axis)*scale
        return (x*a + y[:, None]*b + delta).astype("i").clip(0, SUN_SIZE-1)

    sx, sy = project(sun[0], shift[0]), project(sun[1], shift[1])
    mask = Image.fromarray((light_depth[sy*SUN_SIZE+sx] > -1e7).astype("u1")*154)
    shadow = Image.new("RGBA", (WIDTH, HEIGHT), (2, 7, 14, 0))
    shadow.putalpha(Image.blend(mask.filter(ImageFilter.GaussianBlur(4)),
                                mask.filter(ImageFilter.GaussianBlur(18)), .60))
    return shadow


def _render(mesh, kind):
    vertices, faces, flags, maps = mesh
    # Unused vertices include the bridge and hidden deck end plates.
    used = np.zeros(len(vertices), bool)
    used[faces.ravel()] = True
    vertices = vertices[used]
    faces = (np.cumsum(used, dtype="i")-1)[faces]
    pos = vertices[:, :3]
    pos -= pos.min(0)
    eye = (.82, .50, 1.) if maps is not None else (.86, .45, 1.)
    if kind in {"RailDeck", "RailWagon"}:
        eye = (1.05, .54, 1.)
    camera = _camera(eye)
    sun = _camera((.16, 1., .62))
    screen, view_scale, view_shift = _project(pos, camera, (WIDTH, HEIGHT), (.90, .83))
    light, scale, shift = _project(pos, sun, (SUN_SIZE, SUN_SIZE), (.96, .96))
    shield = (flags & vxm.ENERGY_SHIELD_FLAG) != 0
    shadow = _raster(light, faces[~shield], SUN_SIZE, SUN_SIZE)[0]
    base = _ground(shadow, sun, scale, shift, camera, view_scale, view_shift)
    attrs = np.column_stack((vertices, light))
    for transparent in (False, True):
        subset = shield == transparent
        if not subset.any():
            continue
        group, surfaces = faces[subset], flags[subset]
        z, winners, grad = _raster(screen, group, WIDTH, HEIGHT)
        if not transparent:
            depth = z
            ambient = _cavity(z)
        visible = np.flatnonzero((winners >= 0) & (z >= depth))
        if not transparent and not len(visible):
            raise ValueError(f"No visible geometry for {kind}")
        layer = np.zeros((HEIGHT*WIDTH, 4), "u1")
        for start in range(0, len(visible), 120_000):
            px = visible[start:start+120_000]
            f = winners[px]
            tri = group[f]
            a = screen[tri[:, 0]]
            dx = (px % WIDTH).astype("f")+.5-a[:, 0]
            dy = (px // WIDTH).astype("f")+.5-a[:, 1]
            l = grad[f, 0]*dx + grad[f, 1]*dy
            r = grad[f, 2]*dx + grad[f, 3]*dy
            bary = np.column_stack((1-l-r, l, r))
            data = np.einsum("ij,ijk->ik", bary, attrs[tri])
            if transparent:
                uv = np.clip(data[:, 6:8], 0, .999999)
                veil = _sample(maps[4], uv)
                rgb = veil[:, :3]**2.2 + _sample(maps[5], uv)**2.2*2
                layer[px, 3] = np.rint(veil[:, 3]*255)
            else:
                rgb = _lighting(data, surfaces[f], maps, camera[2], sun[2], shadow, ambient[px])
                layer[px, 3] = 255
            rgb = rgb*1.25
            layer[px, :3] = np.clip((rgb/(1+.70*rgb))**(1/2.2)*255+.5, 0, 255)
        base = Image.alpha_composite(base, Image.fromarray(layer.reshape(HEIGHT, WIDTH, 4)))
    return base.resize(SIZE, Image.Resampling.LANCZOS)

def _sources(root, family, kind):
    if not re.fullmatch(r"[A-Za-z0-9]{1,48}", kind) or family not in FAMILIES:
        raise ValueError(f"Invalid preview name {family}:{kind}")
    assets = root / "data" / "asset-studio"
    if family == "foundry":
        paths = [assets / "foundry" / kind / "model.glb"]
    else:
        names = [kind] if kind == "Bogie" else [kind, "Bogie"]
        paths = [assets / "rail-pbr" / f"{n}.rsh" for n in names]
    for path in paths:
        if not path.resolve().is_relative_to(root):
            raise ValueError(f"Preview source outside root: {path}")
    return paths


def _key(paths, family):
    # A timestamp is insufficient after a checkout or an in-place republish.
    digest = hashlib.sha256(f"{np.__version__}/{Image.__version__}/{features.version('webp')}".encode())
    modules = [Path(__file__), Path(vxm.__file__)]
    if family == "rail":
        modules += [Path(m.__file__) for m in (rail_finish, rail_sculpt, rail_review)]
    for path in modules + paths:
        digest.update(struct.pack("<Q", path.stat().st_size))
        with path.open("rb") as source:
            for block in iter(lambda: source.read(1 << 20), b""):
                digest.update(block)
    return digest.hexdigest()


def _preview(root, directory, family, kind):
    paths = _sources(root, family, kind)
    target = directory / f"{family}-{kind}-{_key(paths, family)}.webp"
    if not target.resolve().is_relative_to(directory):
        raise ValueError(f"Preview cache entry outside cache: {target}")
    if target.is_file():
        try:
            raw = target.read_bytes()
            with Image.open(BytesIO(raw), formats=("WEBP",)) as im:
                if im.size == SIZE and im.mode == "RGBA":
                    im.load()
                    return raw
        except (OSError, ValueError):
            pass  # A damaged cache entry can be rebuilt from the published asset.

    mesh = _foundry(paths[0]) if family == "foundry" else _rail(kind, paths)
    image = _render(mesh, kind)
    buf = BytesIO()
    image.save(buf, format="WEBP", quality=93, method=4)
    raw = buf.getvalue()
    directory.mkdir(exist_ok=True, parents=True)
    out = tempfile.NamedTemporaryFile(dir=directory, delete=False)
    tmp = Path(out.name)
    try:
        with out:
            out.write(raw)
        os.replace(tmp, target)
    finally:
        tmp.unlink(missing_ok=True)
    return raw


def attach_previews(resources, *, root, cache_dir, only=None):
    """Add preview data URLs in place and return the number attached.

    Pass resources() from studio_library. only selects exact 'family:id' keys.
    World kits and unselected rows remain unchanged. The input names are IDs,
    never file paths. Rendering is serial and a completed image survives a
    later model's failure, so a run can be resumed with the same cache_dir.
    """
    root = Path(root).resolve()
    directory = Path(cache_dir).resolve()
    rows = {f"{r['family']}:{r['id']}": r for r in resources if r["family"] in FAMILIES}
    keys = set(rows) if only is None else set(only)
    if unknown := keys.difference(rows):
        raise ValueError(f"Unknown preview keys: {sorted(unknown)}")
    for key, row in rows.items():
        if key in keys:
            image = _preview(root, directory, row["family"], row["id"])
            row["preview"] = "data:image/webp;base64," + base64.b64encode(image).decode("ascii")
    return len(keys)


def main(argv=None):
    if __package__:
        from . import studio_library
    else:
        import studio_library
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache-dir", type=Path, default=Path("out/studio-previews"))
    parser.add_argument("--only", action="append", metavar="FAMILY:ID",
                        help="Warm only this preview. Repeat for several models.")
    args = parser.parse_args(argv)
    count = attach_previews(studio_library.resources(), root=studio_library.ROOT,
                            cache_dir=args.cache_dir, only=args.only)
    print(f"{count} previews ready in {args.cache_dir}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
