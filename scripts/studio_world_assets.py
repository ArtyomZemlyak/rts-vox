"""Standalone local World Studio visual pack and CPU contact sheets.

No map paths, web requests, file writes or external rendering services. The same
WKM3 triangles, vertex colours and WPK3 textures feed the cards and the map.
"""
import base64
from functools import lru_cache
from io import BytesIO
import os
from pathlib import Path
import re
import struct

import numpy as np
from PIL import Image, ImageFilter, features
import zstandard as zstd

if __package__:
    from . import studio_conifers as trees, world_kit as kit, world_props_pack as props
else:
    import studio_conifers as trees
    import world_kit as kit
    import world_props_pack as props


_TAGS = ("sand", "masonry", "roof", "metal", "deck", "bark", "pine", "stone",
         "windows", "rubble", "sheet", "cobble", "concrete")
# The WPK tag "sand" historically means stucco. Soil hues use TPBR instead.
_TERRAIN = {0: "steppe_loam", 1: "steppe_loam", 2: "concrete_rubble",
            6: "sedimentary_cliff", 7: "meadow_turf", 8: "quarry_basalt", 10: "dry_sand"}
_BASE = {"grass", "pine", "pine_close", "pine_far", "pine_trunk", "frame",
         "deck_center", "gable_roof", "gable_zinc", "hip_roof", "hip_zinc",
         "wall_plain", "hangar_plain", "masonry_plain", "stone", "window", "door"}
_ALIAS = {"pine": "pine_mid", "pine_close": "pine"}
_VERT = np.dtype([("attrs", "<f4", 8), ("tint", "<u4")])


def _b64(data):
    return base64.b64encode(data).decode("ascii")


def _root(surfaces):
    return Path(surfaces or os.environ.get("RTS_STUDIO_SURFACES") or props.OUTPUT).resolve()


def _id(name):
    return re.sub(r"_q[0-3]$", "_q0", name)


def _finish(name):
    if name in trees.PARTS:
        return kit.MATERIALS["pine_trunk" if name.endswith("_limbs") else "pine"]
    rough, metal, surface, flags = kit._ALL_MATERIALS[_ALIAS.get(name, name)]
    # Match render/world_props/pack.rs::remap_legacy_surface. Legacy stone and
    # piers are not vertical brick façades. Keep every explicit modern slot.
    if name == "stone" and surface == 1:
        surface = 11
    elif ((name == "pier" and surface == 1) or
          (name in ("deck", "deck_center", "deck_line", "deck_edge") and surface == 4)):
        surface = 12
    return rough, metal, surface, flags


def _granite(rgba):
    # studio_editor/viewport.js, sRGB before vertex tint, direct lighting and AO.
    # The 1.15 opaque factor is applied in each renderer after sampling.
    lifted = rgba.copy()
    rgb = rgba[..., :3].astype("f")
    luma = np.sum(rgb * np.array([.2126, .7152, .0722], "f"), axis=-1, keepdims=True)
    result = .14*rgb + np.array([.84, .86, .96], "f")*luma
    lifted[..., :3] = np.rint(result).clip(0, 255).astype("u1")
    return lifted


@lru_cache(maxsize=256)
def _stream(name):
    """Only the 36-byte WKM3 vertex stream crosses the JSON boundary."""
    if name in trees.PARTS:
        return b"".join(struct.pack("<8fI", *v) for v in trees.vertices(name))
    actual = _ALIAS.get(name, name)
    raw = kit.mesh(actual)
    at = 2 + len(actual.encode("utf8"))
    count = struct.unpack_from("<I", raw, at + 10)[0]
    data = raw[at + 14:]
    if len(data) != count * 36 or not count or count % 3:
        raise ValueError(f"Incomplete triangles in {actual}")
    return data


def _needed(blocks, models):
    result = set(_BASE)
    for rows in [blocks, *(m["items"] for m in models.values())]:
        for i, row in enumerate(rows):
            name = row[7] if len(row) > 7 else None
            if name:
                result.add(_id(name))
            if name == "pine" and row[6] == 5 and (tree := trees.match(rows, i)):
                result.update((tree, tree+"_mid", tree+"_far", tree+"_limbs"))
    return sorted(result)


@lru_cache(maxsize=1)
def _surfaces(path):
    if not path.is_file():
        raise FileNotFoundError(f"Set RTS_STUDIO_SURFACES to world_props_pbr.vpak ({path})")
    records = props.unpack(path.read_bytes())
    colors, detail = {}, {}
    for i, tag in enumerate(_TAGS):
        side = props.profile(i)[0]
        mip = (side // 128).bit_length() - 1
        colors[tag] = props.decode_level(records[i][0], mip)
        if colors[tag].shape != (128, 128, 4):
            raise ValueError(f"Wrong WPK3 colour profile for {tag}")
        if tag == "stone":
            colors[tag] = _granite(colors[tag])
        if i not in (6, 8):
            xy = props.decode_level(records[i][1], mip)
            orm = props.decode_level(records[i][2], mip)
            detail[tag] = np.concatenate([xy, orm[..., :3]], axis=2)
            if detail[tag].shape != (128, 128, 5):
                raise ValueError(f"Wrong WPK3 finish profile for {tag}")
    terrain = path.with_name("terrain_pbr.vpak")
    if terrain.is_file():
        codec = props.codec
        data = codec.unpack(memoryview(terrain.read_bytes()))[0]
        fmt, side, layers = codec.PROFILES[0]
        mip = (side // 128).bit_length() - 1
        start, amount, raw_size = struct.unpack_from("<QQQ", data, 80 + 24*mip)
        if raw_size != layers * 128 * 128:
            raise ValueError("Wrong TPBR array extent")
        level = zstd.ZstdDecompressor().decompress(data[start:start+amount], max_output_size=raw_size)
        for layer in sorted(set(_TERRAIN.values()) | {"weathered_road", "road_gravel"}):
            at = codec.NAMES.index(layer)*128*128
            colors[layer] = codec.decode(level[at:at+128*128], 128, fmt)
    return colors, detail


def bundle(blocks, models, *, surfaces=None):
    """Return a JSON-ready pack for all placed objects and all placeable parts."""
    ids = _needed(blocks, models)
    colors, detail = _surfaces(_root(surfaces))
    used = {_TAGS[_finish(key)[2]] for key in ids} | {"sand", "stone"}
    used.update(_TERRAIN.values())
    used.update(("road_gravel", "weathered_road"))
    textures = {}
    for tag, rgba in colors.items():
        if tag in used:
            tex = {"side": len(rgba), "rgba": _b64(rgba.tobytes())}
            if tag in detail:
                tex["detail"] = {"maps": [_b64(detail[tag].tobytes())]}
            textures[tag] = tex
    # Optional, editor-only matching data. The source catalogue, physical
    # blocks, owner names and the schema of the saved plan remain untouched.
    profiles = {name: rows for name, rows in trees.templates().items() if name in ids}
    if profiles:
        textures["pine"]["profiles"] = profiles
    return dict(shapes={key: _b64(_stream(key)) for key in ids}, textures=textures,
                finish={key: list(_finish(key)) for key in ids})


def _subtract(row, air):
    if any(row[i] >= air[i+3] or row[i+3] <= air[i] for i in range(3)):
        return [row]
    # The same slab order as view.js. Preserve full-width exterior panels.
    pieces, rest = [], list(row)
    for i in (1, 2, 0):
        if rest[i] < air[i]:
            piece = rest[:]
            piece[i+3] = rest[i] = air[i]
            pieces.append(piece)
        if rest[i+3] > air[i+3]:
            piece = rest[:]
            piece[i] = rest[i+3] = air[i+3]
            pieces.append(piece)
    return pieces


def _pieces(rows):
    i = 0
    while i < len(rows):
        r = rows[i]
        i += 1
        if not r[6]:
            continue
        name = r[7] or "stone"
        if name == "pine" and r[6] == 5 and i < len(rows):
            tree = trees.match(rows, i-1)
            first = rows[i]
            last = r
            while i < len(rows) and rows[i][6:8] == [4, "pine"] and rows[i][1] == last[4]:
                last = rows[i]
                i += 1
            if last is not r:
                b = [first[0], r[1], first[2], first[3], last[4], first[5]]
                for key in ((tree + "_limbs", tree) if tree else ("pine_trunk", "pine_close")):
                    yield key, b, 0, True
                continue
        if name in ("roof", "zinc"):
            last = r
            j = i
            while j < len(rows) and rows[j][7] == name and rows[j][1] == last[4]:
                b = rows[j]
                if not (b[0] >= last[0] and b[2] >= last[2] and
                        b[3] <= last[3] and b[5] <= last[5]):
                    break
                last = b
                j += 1
            dx, dz = (r[k+3]-r[k]-last[k+3]+last[k] for k in (0, 2))
            if max(dx, dz) >= 14:
                hip = min(dx, dz) >= 16
                depth = r[5]-r[2] > r[3]-r[0]
                yield ("hip_" if hip else "gable_")+name, [*r[:4], last[4], r[5]], int(depth if hip else dz > dx), False
                i = j
                continue
        if re.search(r"_q[0-3]$", name):
            yield _id(name), r, int(name[-1]), False
            continue
        slabs = [r]
        for air in rows[i:]:
            if not air[6]:
                slabs = [u for s in slabs for u in _subtract(s, air)]
        for b in slabs:
            w, h, d = (b[k+3]-b[k] for k in range(3))
            key = name
            yaw = int(d > w and name not in ("stone", "roof", "zinc", "chimney"))
            if name == "deck":
                key, yaw = "deck_center", int(w > d)
            if name in ("wall", "wall_plain", "hangar", "masonry", "brick"):
                if h < 10 and min(w, d) >= 16:
                    key, yaw = "frame", 0
                else:
                    yaw = ((3 if b[3] == r[3] and b[0] > r[0] else 1) if d > w
                           else (2 if b[2] == r[2] and b[5] < r[5] else 0))
                    if name in ("hangar", "masonry", "wall") and (b[1] > r[1]+4 or h < 26 or max(w, d) < 30):
                        key += "_plain"
            yield key, b, yaw, False


def _unit(p):
    return p / np.sqrt(np.maximum(np.sum(p*p, axis=-1, keepdims=True), 1e-14))


def _geometry(model):
    streams = []
    for key, b, yaw, rooted in _pieces(model["items"]):
        src = np.frombuffer(_stream(key), dtype=_VERT)
        out = np.empty((len(src), 12), "f")
        out[:, :8] = src["attrs"]
        out[:, 8:11] = ((src["tint"][:, None] >> [16, 8, 0]) & 255) / 255
        out[:, 11] = _finish(key)[2]
        delta = np.array(b[3:6], "f") - b[:3]
        if not rooted:
            out[:, (0, 2)] -= .5
        for _ in range(yaw):
            out[:, (0, 2, 3, 5)] = out[:, (2, 0, 5, 3)] * [-1, 1, -1, 1]
        out[:, :3] = out[:, :3]*delta + b[:3] + delta*[.5, 0., .5]
        out[:, 3:6] = _unit(out[:, 3:6]/delta)
        streams.append(out)
    return np.vstack(streams)


def _raster(screen, data, albedo, size):
    """Bound work arrays by the sum of triangle pixel bounds per batch."""
    width, height = size
    tri = screen.reshape(-1, 3, 3)
    a, b, c = tri.transpose(1, 0, 2)
    u, v = b-a, c-a
    det = u[:, 0]*v[:, 1]-u[:, 1]*v[:, 0]
    layer = data[::3, 11].astype("i")
    low = np.floor(tri[:, :, :2].min(1)).astype("i").clip(0, size)
    high = np.ceil(tri[:, :, :2].max(1)).astype("i").clip(0, size)
    w, h = (high-low).T
    active = np.flatnonzero(((det < -1e-6) | ((det > 1e-6) & (layer == 6))) & (w*h > 0))
    area = (w*h)[active]
    end = np.cumsum(area)
    z = np.full(width*height, -1e9, "f")
    rgb = np.zeros((width*height, 4), "u1")
    normals = data[:, 3:6]
    sun = _unit(np.array([.24, .86, -.49], "f"))
    lighting = np.maximum(0, np.einsum("ij,j->i", normals, sun))
    tint = data[:, 8:11] * (np.array([.54, .61, .68], "f") +
                           np.array([.93, .84, .67], "f") * lighting[:, None])
    i = 0
    tint[data[:, 11] == 7] *= 1.15
    while i < len(active):
        stop = np.searchsorted(end, end[i]+112_000, side="right")
        lengths = area[i:stop]
        local = np.repeat(np.arange(len(lengths), dtype="i"), lengths)
        offsets = np.arange(len(local)) - (np.cumsum(lengths)-lengths)[local]
        ids = active[local+i]
        i = stop
        x = low[ids, 0] + offsets % w[ids]
        y = low[ids, 1] + offsets // w[ids]
        dx, dy = x+.5-a[ids, 0], y+.5-a[ids, 1]
        s = (dx*v[ids, 1]-dy*v[ids, 0])/det[ids]
        t = (dy*u[ids, 0]-dx*u[ids, 1])/det[ids]
        px = y*width+x
        depth = a[ids, 2] + u[ids, 2]*s+v[ids, 2]*t
        mask = (s >= -1e-6) & (t >= -1e-6) & (s+t <= 1.000001) & (depth > z[px])
        if not np.any(mask):
            continue
        px, ids, depth = px[mask], ids[mask], depth[mask].astype("f")
        face = ids[:, None]*3+np.arange(3)
        bary = np.column_stack([1-s[mask]-t[mask], s[mask], t[mask]]).astype("f")
        uv = np.einsum("ij,ijk->ik", bary, data[face, 6:8])
        tx, ty = np.floor(uv*128).astype("i").T % 128
        texel = albedo[layer[ids], ty, tx]
        valid = (layer[ids] != 6) | (texel[:, 3] >= 92)
        np.maximum.at(z, px[valid], depth[valid])
        keep = valid & (depth == z[px])
        light = np.einsum("ij,ijk->ik", bary[keep], tint[face[keep]])
        rgb[px[keep], :3] = np.clip(texel[keep, :3]*light, 0, 255).astype("u1")
        rgb[px[keep], 3] = 255
    # Short-range ambient contact in thumbnail pixels. Never shade the backdrop.
    grid = z.reshape(height, width)
    occlusion = np.zeros_like(grid)
    for step in (2, 6):
        for axis in (0, 1):
            for direction in (-1, 1):
                jump = (np.roll(grid, direction*step, axis=axis)-grid)/step
                occlusion += np.clip(jump-.55, 0, 1)*np.clip(1.7-jump*.16, 0, 1)
    rgb[:, :3] = (rgb[:, :3]*np.exp(-.078*occlusion.reshape(-1, 1))).astype("u1")
    return Image.fromarray(rgb.reshape(height, width, 4))


def _icon(model, albedo):
    data = _geometry(model)
    size = (240, 180)
    # Look into the negative-Z doorway of architectural shells. Turn long
    # narrow sections across the card rather than pointing them down its axis.
    w, h, d = model["size"]
    eye = _unit(np.array([1.6 if d > w*1.6 else .58, .72 if h < max(w,d) else .4, -1.], "f"))
    right = _unit(np.cross([0, 1, 0], eye))
    view = np.array([right, np.cross(right, eye), eye], "f")
    screen = np.einsum("ij,kj->ik", data[:, :3], view)
    scale = np.min(np.array(size)*[.89, .88]/np.maximum(.01, np.ptp(screen[:, :2], axis=0)))
    screen *= scale
    screen[:, :2] += np.array(size)*.5-(screen[:, :2].min(0)+screen[:, :2].max(0))*.5
    image = _raster(screen, data, albedo, size)
    shadow = Image.new("RGBA", size, (3, 14, 21, 0))
    blur = image.getchannel("A").filter(ImageFilter.GaussianBlur(4.2))
    shadow.paste((3, 14, 21, 128), (1, 5, size[0]+1, size[1]+5), blur)
    return Image.alpha_composite(shadow, image).resize((144, 108), Image.Resampling.LANCZOS)


def _uri(image):
    stream = BytesIO()
    if features.check("webp"):
        image.save(stream, format="WEBP", quality=88, method=3)
        mime = "webp"
    else:
        image.save(stream, format="PNG", compress_level=4)
        mime = "png"
    return "data:image/"+mime+";base64,"+_b64(stream.getvalue())


def decorate(models, materials, *, surfaces=None):
    """Attach transparent mesh portraits and measured terrain samples in place."""
    colors, _ = _surfaces(_root(surfaces))
    albedo = np.stack([colors[key] for key in _TAGS])
    for model in models.values():
        if not model.get("thumb"):
            model["thumb"] = _uri(_icon(model, albedo))
    for mat in materials:
        if mat.get("thumb"):
            continue
        kind = mat["id"]
        source = colors.get(_TERRAIN[kind], colors["stone" if kind in (6, 8) else "sand"])
        tile = source[:, :, :3].astype("f")
        if _TERRAIN[kind] not in colors or kind == 8:
            rgb = {0: [107,119,74], 1: [131,114,81], 2: [154,149,139], 6: [118,121,121],
                   7: [93,117,65], 8: [147,115,88], 10: [200,174,127]}[kind]
            tile *= np.array(rgb)/np.maximum(tile.mean((0,1)), 16)
        mat["thumb"] = _uri(Image.fromarray(tile.clip(0,255).astype("u1")).resize((96,96), Image.Resampling.LANCZOS))
