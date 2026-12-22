"""Build the WPK3 v1 world surface bank. Use the asset-tools venv, as for TPBR.

python -B scripts/world_props_pack.py --offline
python -B scripts/world_props_pack.py --swatches  # render the published binaries
"""
import argparse
from hashlib import sha256
import io
import json
from pathlib import Path
import struct
from zipfile import ZipFile

import numpy as np
from PIL import Image, ImageDraw, ImageFont
from scipy.ndimage import distance_transform_edt, gaussian_filter, sobel
import zstandard as zstd

if __package__:
    from . import world_pbr_pack as codec
else:
    import world_pbr_pack as codec


OUTPUT = codec.ROOT / "assets/packs/world_props_pbr.vpak"
ART = Path("D:/rts-vox-aaa-20261219/phase2-world-props")
NAMES = ("Stucco", "Masonry", "RoofTile", "MetalSeam", "AsphaltDeck", "Bark",
         "FoliageCards", "RockGranite", "WindowInterior", "Rubble", "HangarTrim")
FORMATS = (146, 141, 145, 146)
HEADER = struct.Struct("<4sIII16s")
ROW = struct.Struct("<6I")
CUTOFF = .42


def profile(i):
    return (1024, {6: 1, 8: 2}.get(i, 0))


def read_image(raw, side, mode):
    with Image.open(io.BytesIO(raw)) as im:
        im = im.convert(mode).resize((side, side), Image.Resampling.LANCZOS)
        return np.asarray(im, dtype="f") / 255


def scan(entry, cache, offline):
    files = {k: codec.source(v, cache, offline) for k, v in entry["files"].items()}
    side, _ = profile(entry["index"])
    if "zip" in files:
        with ZipFile(io.BytesIO(files["zip"])) as archive:
            prefix = entry["id"] + "_1K-JPG_"
            files = {k: archive.read(prefix + k + ".jpg")
                     for k in ("Color", "NormalGL", "AmbientOcclusion", "Roughness", "Metalness")
                     if prefix + k + ".jpg" in archive.namelist()}
    rgb = read_image(files["Color"], side, "RGB")
    normal = codec.unit(2 * read_image(files["NormalGL"], side, "RGB") - 1)
    ao = read_image(files["AmbientOcclusion"], side, "L")
    rough = read_image(files["Roughness"], side, "L")
    metal = read_image(files["Metalness"], side, "L") if "Metalness" in files else np.zeros_like(ao)
    return np.dstack((rgb, np.ones_like(ao))), normal, np.dstack((ao, rough, metal)), None


def relief(height, gain):
    # Image rows increase down, tangent-space +Y points up.
    dx = -sobel(height, axis=1, mode="nearest")
    dy = sobel(height, axis=0, mode="nearest")
    return codec.unit(np.dstack((dx * gain, dy * gain, np.ones_like(height))))


def foliage(rgb):
    luma = rgb @ codec.LUMA
    chroma = np.ptp(rgb, axis=2)
    matte = ((luma + .45 * chroma - .045) / .12).clip(0, 1)
    alpha = matte * matte * (3 - 2 * matte)
    # Copy the nearest solid needle into the JPEG fringe and all empty space.
    # Every quadrant gets its own bleed, including the sparse lower branch.
    color = rgb.copy()
    for part in quadrants(color):
        mask = part @ codec.LUMA + .45 * np.ptp(part, axis=2) < .165
        if mask.all():
            raise ValueError("Empty foliage quadrant")
        nearest = distance_transform_edt(mask, return_distances=False, return_indices=True)
        part[mask] = part[tuple(nearest[:, mask])]
    # Measure fine highlights against nearby needles, not the black matte.
    # Leave coverage and dilated RGB independent of the lighting adjustment.
    needle = color @ codec.LUMA
    detail = (needle - gaussian_filter(needle, 1.4)).clip(-.18, .18) * alpha
    color = (color * [1.19, 1.32, 1.24]).clip(0, 1).astype("f")
    mass = gaussian_filter(alpha, 4)
    height = .28 * gaussian_filter(alpha, .8) + .5 * mass + .22 * luma + .18 * detail
    ao = (1 - .26 * mass + .32 * detail).clip(.65, 1)
    rough = (.86 - .34 * needle - .06 * alpha - .4 * detail).clip(.49, .9)
    return np.dstack((color, alpha)), relief(height, .74), np.dstack((ao, rough, ao * 0)), None


def generated(i, rgb):
    if i == 6:
        return foliage(rgb)
    y = rgb @ codec.LUMA
    one = np.ones_like(y)
    if i == 8:
        # Keep plaster, floors and the entire ruined row dark. Let blue screens
        # through at a lower luminance than white fluorescent tubes or lamps.
        r, g, b = rgb.transpose(2, 0, 1)
        cyan = ((np.minimum(g, b) - r - .065) * 6).clip(0, 1)
        light = ((y - .44) * 4).clip(0, 1)
        # Raise amber lamp cores above their falloff without expanding the
        # lit footprint onto dim plaster or shifting the cooler screens.
        warm = ((r - b - .10) * 4).clip(0, 1) * ((r - .57) * 4).clip(0, 1)
        light += .85 * warm * light * (1 - light)
        mask = np.maximum(light, cyan * ((g - .23) * 3.8).clip(0, 1))
        mask[3 * len(y) // 4:] = 0
        emissive = rgb * mask[..., None]
        normal = np.dstack((one * 0, one * 0, one))
        orm = np.dstack((one, .29 + .09 * (1 - y), one * 0))
    else:
        # Broad relief for armor reveals, narrow relief for seams, bolts and rust.
        blur = gaussian_filter(y, 3)
        fine = gaussian_filter(y, .55)
        edge = (fine - blur).clip(-.25, .25)
        cavity = (blur - y).clip(0, .35)
        normal = relief(.76 * fine + .24 * blur + .16 * edge, 1.55)
        rust = ((rgb[..., 0] - rgb[..., 2]) * 6).clip(0, 1)
        metal = (.46 + .65 * y) * (1 - rust)
        metal[:len(y) // 5] = 0
        rough = .7 - .31 * metal + .22 * rust + .58 * cavity - .48 * metal * edge
        orm = np.dstack((1 - 1.65 * cavity, rough, metal)).clip(0, 1)
        emissive = None
    return np.dstack((rgb, one)), normal, orm, emissive


def material(entry, cache, sheets, offline):
    if "sheet" not in entry["files"]:
        return scan(entry, cache, offline)
    spec = entry["files"]["sheet"]
    raw = (sheets / spec["filename"]).read_bytes()
    if sha256(raw).hexdigest() != spec["sha256"]:
        raise ValueError("SHA-256 mismatch for " + spec["filename"])
    return generated(entry["index"], read_image(raw, profile(entry["index"])[0], "RGB"))


def quadrants(a):
    half = len(a) // 2
    for y in (0, half):
        for x in (0, half):
            yield a[y:y+half, x:x+half]


def preserve_coverage(alpha, target):
    """Fit whole texels with a BC7 guard band, retaining the last nonempty sample."""
    values = alpha.flatten()
    count = round(target * values.size)
    if values.size == 1 and target > 0:
        count = 1
    count = min(np.count_nonzero(values), count)
    margin = .05 if values.size <= 256 else 1 / 255
    if not count:
        np.minimum(alpha, CUTOFF - margin, out=alpha)
        return
    order = np.argsort(-values, kind="stable")
    solid, empty = order[:count], order[count:]
    threshold = values[solid[-1]]
    if empty.size:
        threshold = (threshold + values[empty[0]]) * .5
    else:
        threshold = min(threshold, CUTOFF)
    values *= CUTOFF / threshold
    values[solid] = np.maximum(values[solid], CUTOFF + margin)
    values[empty] = np.minimum(values[empty], CUTOFF - margin)
    alpha[:] = values.reshape(alpha.shape)


def mips(maps, cutout):
    albedo, normal, orm, emissive = maps
    rgb, alpha = codec.linear(albedo[..., :3]), albedo[..., 3:4]
    if cutout:
        coverage = [np.mean(q >= CUTOFF) for q in quadrants(alpha)]
    if emissive is not None:
        emissive = codec.linear(emissive)
    orm = orm.copy()
    orm[..., 1] **= 4
    while True:
        a = alpha.copy()
        if cutout and len(a) < len(albedo):
            if len(a) >= 4:
                for part, target in zip(quadrants(a), coverage):
                    preserve_coverage(part, target)
            else:
                preserve_coverage(a, np.mean(coverage))
        variance = np.maximum(0, 1 - np.linalg.norm(normal, axis=2))
        surface = orm.copy()
        surface[..., 1] = (surface[..., 1] + .35 * variance)**.25
        row = [codec.quant(np.dstack((codec.srgb(rgb), a))),
               codec.quant(.5 + .5 * codec.unit(normal)[..., :2]),
               codec.quant(np.dstack((surface, np.ones_like(a))))]
        if emissive is not None:
            row.append(codec.quant(np.dstack((codec.srgb(emissive), np.ones_like(a)))))
        yield row
        if len(a) == 1:
            break
        if cutout:
            # Premultiplied filtering with a straight-alpha result. Retain the
            # dilated RGB even where the entire footprint is transparent.
            weighted = codec.bc.reduce(rgb * alpha)
            alpha = codec.bc.reduce(alpha)
            rgb = np.divide(weighted, alpha, out=codec.bc.reduce(rgb), where=alpha > 0)
        else:
            rgb, alpha = map(codec.bc.reduce, (rgb, alpha))
        normal, orm = map(codec.bc.reduce, (normal, orm))
        if emissive is not None:
            emissive = codec.bc.reduce(emissive)


def encode(maps, cutout):
    side = len(maps[0])
    levels = [[] for _ in range(3 + (maps[3] is not None))]
    for row in mips(maps, cutout):
        for j, pixels in enumerate(row):
            # The TPBR sRGB fitter clamps dark endpoints for terrain. Use its
            # unrestricted RGB fit for emission so black stays dark.
            fmt = 145 if j == 3 else FORMATS[j]
            levels[j].append(codec.compress(pixels, fmt, opaque=not (cutout and j == 0)))
    blobs = []
    for fmt, chain in zip(FORMATS, levels):
        # TPBR computes byte extents for one layer. KTX2 represents a non-array
        # texture of that same size with layerCount=0.
        blob = bytearray(codec.ktx((fmt, side, 1), chain))
        struct.pack_into("<I", blob, 32, 0)
        blobs.append(bytes(blob))
    return blobs


def package(rows):
    if len(rows) != len(NAMES):
        raise ValueError("Expected 11 surfaces")
    table = bytearray(HEADER.pack(b"WPK3", 1, len(NAMES), 0, bytes(16)))
    payload = bytearray()
    for i, blobs in enumerate(rows):
        if len(blobs) != 3 + (i == 8) or not all(blobs):
            raise ValueError("Missing or unexpected texture")
        sizes = [len(b) for b in blobs]
        table.extend(ROW.pack(*profile(i), *sizes, *([0] if i != 8 else [])))
        payload.extend(b"".join(blobs))
    body = bytes(table + payload)
    return body + sha256(body).digest()


def unpack(data):
    at = HEADER.size + ROW.size * len(NAMES)
    if len(data) < at + 32 or HEADER.unpack_from(data) != (b"WPK3", 1, 11, 0, bytes(16)):
        raise ValueError("Invalid WPK3 header")
    if sha256(data[:-32]).digest() != data[-32:]:
        raise ValueError("Invalid WPK3 digest")
    rows = []
    for i in range(len(NAMES)):
        side, flags, *sizes = ROW.unpack_from(data, HEADER.size + i * ROW.size)
        if (side, flags) != profile(i) or not all(sizes[:3]) or bool(sizes[3]) != (i == 8):
            raise ValueError("Invalid WPK3 table")
        row = []
        for size in sizes:
            if size:
                if at + size > len(data) - 32:
                    raise ValueError("Truncated WPK3 payload")
                row.append(data[at:at+size])
                at += size
        rows.append(row)
    if at != len(data) - 32:
        raise ValueError("Trailing WPK3 bytes")
    return rows


def build(cache, sheets, offline):
    entries = json.loads(codec.LOCK.read_bytes())["world_props"]
    if [(e["index"], e["name"]) for e in entries] != list(enumerate(NAMES)):
        raise ValueError("Wrong WPK3 source order")
    rows = []
    for i, entry in enumerate(entries):
        print(i, entry["name"], entry["id"], flush=True)
        rows.append(encode(material(entry, cache, sheets, offline), i == 6))
    result = package(rows)
    unpack(result)
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    with OUTPUT.with_suffix(".vpak.tmp").open("wb") as f:
        f.write(result)
    Path(f.name).replace(OUTPUT)
    print(OUTPUT, len(result), sha256(result).hexdigest())

def decode_level(blob, level=0):
    fmt, _, side = struct.unpack_from("<3I", blob, 12)
    at, size, raw_size = struct.unpack_from("<QQQ", blob, 80 + level*24)
    raw = zstd.ZstdDecompressor().decompress(blob[at:at+size], max_output_size=raw_size)
    return codec.decode(raw, side >> level, fmt)

def render_mesh(library, textures, names, size, stretch=1., pitch=.43, yaw=.62, wire=False):
    """Orthographic CPU proof of the published triangles, UVs and mask threshold."""
    width, height = size
    c, s = np.cos(yaw), np.sin(yaw)
    up, fwd = np.cos(pitch), np.sin(pitch)
    basis = np.array([[c, 0, -s], [s*fwd, -up, c*fwd], [s*up, fwd, c*up]])
    drawlist = []
    for name, surface in names:
        vertices = np.asarray(library[name], dtype="f")
        screen = (vertices[:, :3] * [1, stretch, 1]) @ basis.T
        drawlist.append((screen, vertices, surface))
    coords = np.vstack([v[0] for v in drawlist])[:, :2]
    scale = .91 * min(np.array(size) / np.maximum(.001, np.ptp(coords, axis=0)))
    center = (coords.max(0) + coords.min(0)) * .5
    depth = np.full((height, width), -np.inf)
    bg = np.linspace([172, 190, 195], [235, 231, 211], height)
    rgb = np.repeat(bg[:, None], width, axis=1)
    if wire:
        canvas = Image.new("RGB", size, "#132731")
        pen = ImageDraw.Draw(canvas)
    for screen, vertices, surface in drawlist:
        screen[:, :2] = (screen[:, :2] - center) * scale + np.array(size) * .5
        maps = textures[surface]
        for i in range(0, len(screen), 3):
            tri, data = screen[i:i+3], vertices[i:i+3]
            if wire:
                pen.polygon([tuple(p[:2]) for p in tri], outline="#94c6bb")
                continue
            (x0, y0, _), (x1, y1, _), (x2, y2, _) = tri
            det = (x1-x0)*(y2-y0) - (x2-x0)*(y1-y0)
            if abs(det) < 1e-6 or (det > 0 and surface != 6):
                continue
            xs, ys = np.floor(tri[:, :2].min(0)).astype(int)
            xe, ye = np.ceil(tri[:, :2].max(0)).astype(int)
            y, x = np.mgrid[ys:ye, xs:xe]
            a = ((x-x0)*(y2-y0) - (y-y0)*(x2-x0)) / det
            b = ((x1-x0)*(y-y0) - (y1-y0)*(x-x0)) / det
            w = np.stack((1-a-b, a, b), axis=2)
            inside = np.all(w >= -1e-6, axis=2)
            x, y, w = x[inside], y[inside], w[inside]
            z = w @ tri[:, 2]
            uv = np.floor((w @ data[:, 6:8] % 1) * len(maps[0])).astype(int)
            u, v = uv.T
            texel = maps[0][v, u]
            keep = (z > depth[y, x]) & (texel[:, 3] >= 108)
            tint = (data[:, 8].astype("i")[:, None] >> [16, 8, 0] & 255) / 255
            n = codec.unit(w @ data[:, 3:6] / [1, stretch, 1])
            light = .61 + .55 * np.maximum(0, n @ [-.31, .81, .49])
            color = texel[:, :3] * (w @ tint) * light[:, None]
            if surface == 8:
                color += .45 * maps[3][v, u, :3]
            depth[y[keep], x[keep]] = z[keep]
            rgb[y[keep], x[keep]] = color[keep]
    return canvas if wire else Image.fromarray(rgb.clip(0, 255).astype("u1"))


def swatches(directory):
    if __package__:
        from . import world_kit
    else:
        import world_kit
    pack = OUTPUT.read_bytes()
    textures = [[decode_level(blob) for blob in row] for row in unpack(pack)]
    library = world_kit.read_meshes((codec.ROOT / "data/asset-studio/world/mesh.bin").read_bytes())
    canvas = Image.new("RGB", (2400, 2040), "#0b161d")
    draw = ImageDraw.Draw(canvas)

    def label(x, y, text, size=26, color="#e5eeec", bold=False):
        font = Path("C:/Windows/Fonts") / ("segoeuib.ttf" if bold else "segoeui.ttf")
        face = ImageFont.truetype(str(font), size) if font.exists() else ImageFont.load_default(size)
        draw.text((x, y), text, font=face, fill=color)

    def tile(image, x, y, size):
        canvas.paste(image.resize(size, Image.Resampling.LANCZOS), (x, y))

    label(48, 23, "WORLD PROPS    /    MATERIAL & MESH PROOFS", 46, bold=True)
    label(1660, 41, "WPK3   v1     +     WKM3     /     " + sha256(pack).hexdigest()[:12], 28, "#8ccfc4")
    for i, name in enumerate((*NAMES, "Interior emission")):
        x, y = 48 + (i % 6)*387, 112 + (i // 6)*435
        pixels = textures[i][0] if i < 11 else textures[8][3]
        image = Image.fromarray(pixels)
        if i == 6:
            bg = Image.new("RGB", image.size, "#c8cec5")
            bg.paste(image, mask=image.getchannel("A"))
            image = bg
        tile(image.convert("RGB"), x, y, (368, 368))
        label(x, y+374, f"{i:02}" if i < 11 else "08", 25, "#83c9bd", True)
        label(x+50, y+372, name, 27, bold=True)
        label(x+298, y+376, str(len(pixels)), 22, "#9cb2bd")

    draw.line((48, 979, 2350, 979), fill="#486370", width=2)
    label(48, 998, "CARD EDGES     /     MASK 0.42", 26, "#8ccfc4", True)
    label(823, 998, "MESHES     /     ORTHOGRAPHIC   /   SHADED & WIREFRAME", 26, "#8ccfc4", True)
    leaf = textures[6][0][106:412, 60:466]
    for i, bg in enumerate(("#ebe5d6", "#263846")):
        image = Image.new("RGB", (406, 306), bg)
        image.paste(Image.fromarray(leaf[..., :3]), mask=Image.fromarray((leaf[..., 3] >= 108).astype("u1") * 255))
        tile(image, 48+i*387, 1054, (368, 277))
    label(48, 1341, "Needle fringe on light and dark grounds", 25)
    pine = [("pine_trunk", 5), ("pine", 6)]
    tris = {name: len(v)//3 for name, v in library.items()}
    for i, (pitch, wire, caption) in enumerate(((.28, False, f"Pine   /   {tris['pine']} + {tris['pine_trunk']} tris"),
                                               (.28, True, "Branch cards & trunk"),
                                               (1.45, False, "Crown   /   overhead"),
                                               (.5, False, "Chiseled granite"))):
        names = [("boulder", 7)] if i == 3 else pine
        im = render_mesh(library, textures, names, (552, 585), 1 if i == 3 else 1.86, pitch, wire=wire)
        x = 822 + i*387
        tile(im, x, 1054, (368, 390))
        label(x, 1452, caption, 24)
    for i, (name, surface, caption) in enumerate((("hangar", 10, "Hangar bay"),
                                                 ("window", 8, "Inset room"))):
        im = render_mesh(library, textures, [(name, surface)], (552, 540), .81, .12, .16)
        tile(im, 48+i*387, 1413, (368, 360))
        label(48+i*387, 1783, caption, 25)
    for i in range(4):
        name = f"rubble_skirt_0{min(3, i+1)}"
        im = render_mesh(library, textures, [(name, 9)], (552, 365), pitch=.53, wire=i == 3)
        x = 822+i*387
        tile(im, x, 1530, (368, 243))
        label(x, 1783, f"Rubble   /   0{i+1}" if i < 3 else f"Skirt   /   {tris[name]} tris", 25)
    draw.line((48, 1862, 2350, 1862), fill="#486370", width=2)
    label(48, 1890, "11 surfaces     /     BC7 sRGB   +   BC5 OpenGL   +   BC7 ORM     /     Zstandard     /     34 KTX2 textures", 30, bold=True)
    lods = " / ".join(str(tris[k]) for k in ("pine", "pine_mid", "pine_far"))
    label(48, 1950, f"Decoded base levels and CPU mesh previews     /     8 CC0 materials     /     3 staged Nano Banana sheets     /     Pine LODs {lods} triangles", 25, "#9cb2bd")
    directory.mkdir(parents=True, exist_ok=True)
    canvas.save(directory / "world_props_swatches.png")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, default=codec.CACHE)
    parser.add_argument("--sheets", type=Path, default=ART / "nanobanana")
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--swatches", action="store_true", help="Render the existing pack and kit")
    parser.add_argument("--report-dir", type=Path, default=ART)
    args = parser.parse_args()
    if args.swatches:
        swatches(args.report_dir)
    else:
        build(args.cache, args.sheets, args.offline)
