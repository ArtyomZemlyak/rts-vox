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
from scipy.ndimage import distance_transform_edt, gaussian_filter, label, sobel
import zstandard as zstd

if __package__:
    from . import world_pbr_pack as codec
else:
    import world_pbr_pack as codec


OUTPUT = codec.ROOT / "assets/packs/world_props_pbr.vpak"
ART = Path("D:/rts-vox-aaa-20261219/phase2-world-props")
LOCKED_NAMES = ("Stucco", "Masonry", "RoofTile", "MetalSeam", "AsphaltDeck", "Bark",
                "FoliageCards", "RockGranite", "WindowInterior", "Rubble", "HangarTrim")
NAMES = LOCKED_NAMES + ("PavingCobble", "ConcretePad")
GROUND_SCANS = {"Rock063", "Plaster007", "Ground111", "Asphalt033"}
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


def ground_detail(maps):
    """Keep the mineral grain and GL slopes, discarding the scan's colour cast."""
    albedo, normal, orm, _ = maps

    def contrast(a):
        return ((a - a.mean()) / max(.015, a.std())).clip(-3, 3)

    tone = contrast(np.log(.03 + codec.linear(albedo[..., :3]) @ codec.LUMA))
    return np.dstack((tone, contrast(orm[..., 1]), -contrast(orm[..., 0]), normal[..., :2]))


def smooth(t):
    t = t.clip(0, 1)
    return t * t * (3 - 2 * t)


def field(rng, side, columns, rows=None):
    """Smooth value noise, interpolating across the last/first lattice nodes."""
    rows = rows or columns
    lattice = rng.uniform(-1, 1, (rows, columns)).astype("f")

    def axis(count):
        u = np.arange(side, dtype="f") * (count / side)
        i = u.astype("i")
        return i, (i + 1) % count, smooth(u % 1)

    x, x1, fx = axis(columns)
    y, y1, fy = axis(rows)
    along = lattice[:, x] * (1 - fx) + lattice[:, x1] * fx
    return along[y] * (1 - fy[:, None]) + along[y1] * fy[:, None]


def weather_architecture(name, maps):
    """Weather the finish in linear light, retaining the scan's GL relief."""
    albedo, normal, orm, emissive = maps
    rgb = codec.linear(albedo[..., :3])
    ao, rough, metal = orm.transpose(2, 0, 1)
    side = len(ao)
    rng = np.random.default_rng(2300 + NAMES.index(name))

    def noise(cols, rows=None):
        return field(rng, side, cols, rows)

    def tint(color):
        return np.array(color, "f")

    deposits = noise(7) + .43 * noise(23) + .16 * noise(83)
    streaks = smooth(.85 * noise(71, 5) + .46 * noise(187, 11) + .42 * deposits)
    pores = smooth(3 * (1 - ao))
    if name in ("Stucco", "Masonry"):
        # Dissolved minerals migrate down the wall and settle in mortar.
        stain = smooth(.32 + deposits + .32 * pores)
        runoff = (.24 if name == "Stucco" else .18) * streaks
        rgb *= 1 - stain[..., None] * tint([.17, .205, .26]) - runoff[..., None]
        rgb += smooth(-deposits - .35)[..., None] * tint([.028, .031, .034])
        rough = rough + .085 * stain - .11 * runoff
        ao = ao * (1 - .055 * stain * pores)
    elif name == "RoofTile":
        # Fired clay varies by piece. Use the actual scanned contact lines to
        # separate tile cores, extending each firing colour to its nearest edge.
        labels, count = label(gaussian_filter(ao, 2, mode="wrap") > .85)
        values = rng.uniform(-.17, .18, count + 1).astype("f")
        # A core cut by the wrap belongs to one tile on both sides.
        values[labels[[0, -1]]] = values[labels[:, [0, -1]]] = 0
        labels = np.pad(labels, 64, mode="wrap")
        nearest = distance_transform_edt(labels == 0, return_distances=False, return_indices=True)
        firing = values[labels[tuple(nearest)]][64:-64, 64:-64]
        moss = smooth(deposits + .65 * pores + .28 * noise(145) - .53)
        rgb *= (1 + firing * (1 - pores) + .085 * noise(24, 13))[..., None]
        rgb = rgb * (1 - .54 * moss[..., None]) + moss[..., None] * tint([.017, .021, .007])
        rough = rough + .042 * moss - .07 * firing
    else:
        # Patina starts at fasteners and recessed seams. Keep the painted
        # warnings and the non-metal trim strip intact.
        pits = gaussian_filter(pores, 2.8, mode="wrap")
        rust = smooth(.87 * deposits + .94 * pits + .36 * noise(111) - .46) * metal
        bleed = smooth(.65 * noise(97, 8) + .55 * deposits) * metal
        oxide = rust * .64 + bleed * .18
        rgb = rgb * (1 - oxide[..., None]) + oxide[..., None] * tint([.163, .069, .027])
        rough = rough + .34 * oxide
        metal = metal * (1 - oxide)
    color = np.dstack((codec.srgb(rgb.clip(0, 1)), albedo[..., 3]))
    return color, normal, np.dstack((ao, rough.clip(.18, .99), metal)), emissive


def ground_maps(rgb, height, slopes, ao, rough):
    # Height in texels. Central differences cross the tile boundary and follow
    # OpenGL's +Y up convention. Keep the scan's sub-texel normal detail.
    dx = .5 * (np.roll(height, 1, 1) - np.roll(height, -1, 1)) + slopes[..., 0]
    dy = .5 * (np.roll(height, -1, 0) - np.roll(height, 1, 0)) + slopes[..., 1]
    one = np.ones_like(height)
    normal = codec.unit(np.dstack((dx, dy, one)))
    orm = np.dstack((ao.clip(0, 1), rough, np.zeros_like(height)))
    return np.dstack((codec.srgb(rgb), one)), normal, orm, None


def paving_cobble(scans):
    detail = .55 * scans["Rock063"] + .27 * scans["Ground111"] + .18 * scans["Asphalt033"]
    grain, finish, cavity = detail[..., :3].transpose(2, 0, 1)
    side = len(grain)
    rng = np.random.default_rng(1911)
    y, x = np.indices(grain.shape, dtype="f")
    # Even courses close the half-sett stagger. Jitter shared boundaries, then
    # use the signed distance to the nearest one to identify the owning stone.
    rows, cols = 16, 12
    v = (y + 23 + 4 * field(rng, side, 11) + 1.4 * field(rng, side, 49)) * (rows / side)
    row = np.floor(v).astype("i") % rows
    u = (x + 29 + 4 * field(rng, side, 13) + 1.6 * field(rng, side, 52)) * (cols / side)
    u += .5 * (row % 2)
    jitter = rng.uniform(-.15, .15, (rows, cols)).astype("f")
    edge = np.rint(u).astype("i")
    offset = u - np.rint(u)
    left = offset < jitter[row, edge % cols]
    col = (edge - left) % cols

    def stone():
        return rng.uniform(-1, 1, (rows, cols)).astype("f")[row, col]

    local = offset + left - jitter[row, col]
    width = 1 + jitter[row, (col + 1) % cols] - jitter[row, col]
    dx = np.minimum(local, width - local) * (side / cols)
    dy = (.5 - abs(v % 1 - .5)) * (side / rows)
    radius = 8 + 3 * stone()
    dist = np.maximum(radius, np.minimum(dx, dy)) - np.hypot(
        np.maximum(0, radius - dx), np.maximum(0, radius - dy))
    chips = field(rng, side, 160)
    dist += 1.5 * chips + .38 * grain - .58 * np.maximum(0, cavity)
    face = smooth((dist - 1.1) / 2.4)
    bevel = smooth((dist - .6) / 6.5)
    joint = 1 - face
    moss = joint * smooth(1.7 * field(rng, side, 9) + .4 * chips)
    pits = smooth((rng.random(grain.shape, dtype="f") - .957) * 32)
    # Grey granite through buff limestone. Mortar carries grit, dust and lichen.
    warmth = stone()
    value = .211 + .056 * stone() + .026 * grain + .015 * chips - .042 * pits
    value = face * value + joint * (.069 + .014 * grain + .019 * chips)
    tint = (face * warmth)[..., None] * np.array([.094, .012, -.105], "f")
    tint += moss[..., None] * np.array([-.05, .095, -.19], "f")
    rgb = value.clip(.025, .39)[..., None] * (1 + tint)
    height = (4.1 + .68 * stone()) * bevel + .24 * grain + .23 * chips - .47 * pits
    ao = .956 - .41 * (1 - bevel) - .053 * cavity - .13 * pits
    rough = .717 + .045 * stone() + .067 * finish + .11 * joint + .055 * pits
    return ground_maps(rgb, height, .58 * detail[..., 3:], ao, rough.clip(.58, .88))


def concrete_pad(scans):
    detail = .52 * scans["Plaster007"] + .21 * scans["Ground111"] + .27 * scans["Asphalt033"]
    grain, finish, cavity = detail[..., :3].transpose(2, 0, 1)
    side = len(grain)
    rng = np.random.default_rng(1912)
    y, x = np.indices(grain.shape, dtype="f")
    # Offset the saw cuts so the repeat passes through the middle of a slab.
    pitch = side / 4
    u, v = (x + 89) / pitch, (y + 117) / pitch
    slab = rng.uniform(-1, 1, (4, 4)).astype("f")[v.astype("i") % 4, u.astype("i") % 4]
    dist = pitch * np.minimum(abs(u - np.rint(u)), abs(v - np.rint(v)))
    joint = 1 - smooth((dist - 1.3) / 1.5)
    bevel = ((dist - 1.5) / 4).clip(0, 1)
    clouds = field(rng, side, 9)
    rain = smooth(field(rng, side, 147, 6) + .47 * clouds)
    # A broken pair of wheel paths with longitudinal ribs and oily patches.
    path = abs(x - .48 * side + 32 * np.sin(y * (2 * np.pi / side)))
    tread = smooth((36 - abs(path - 151)) / 9) * (.8 + .2 * np.cos(path * .77))
    wear = tread * smooth(.59 + field(rng, side, 8, 15) + .22 * grain)
    oil = smooth(3 * (clouds + .32 * field(rng, side, 35) - .69))
    # Faded turning scuff and capillary staining along chipped cuts.
    arc = np.hypot(x - .29 * side, y - .57 * side)
    turn = smooth((24 - abs(arc - 242)) / 13) * smooth(field(rng, side, 17) + .23)
    wear = np.maximum(wear, turn)
    grime = smooth(1 - dist / 19) * smooth(.63 + field(rng, side, 41) + .2 * cavity)
    grit = rng.standard_normal(grain.shape, dtype="f")
    value = (.24 + .018 * slab + .019 * grain + .009 * grit + .019 * clouds
             - .019 * rain - .049 * wear - .056 * oil - .066 * joint - .032 * grime)
    tint = np.array([1.019, 1., .967], "f") + grime[..., None] * np.array([.054, 0, -.063], "f")
    rgb = (value[..., None] * tint).clip(.18, .30)
    height = 2.3 * bevel - .6 * joint + .15 * grain + .064 * grit + .24 * slab * bevel
    ao = .966 - .39 * joint - .12 * (1 - bevel) - .049 * cavity
    rough = .763 + .061 * finish + .022 * grit + .08 * joint + .04 * grime - .096 * wear - .14 * oil
    return ground_maps(rgb, height, .41 * detail[..., 3:], ao, rough.clip(.64, .88))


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


def limit_bc7(raw, channels, low, high):
    """Keep the least-squares fit inside the material range, including at coarse LODs."""
    # Opaque mode 6 stores two 7-bit endpoints per channel with both P-bits
    # set. Every decoded byte interpolates between odd values 2*q + 1.
    lo = int(np.ceil((255 * low - 1) / 2))
    hi = int(np.floor((255 * high - 1) / 2))
    words = np.frombuffer(raw, "<u8").reshape(-1, 2).copy()
    for channel in channels:
        for shift in (7 + 14 * channel, 14 + 14 * channel):
            q = (words[:, 0] >> shift) & 127
            words[:, 0] ^= (q ^ q.clip(lo, hi)) << shift
    return words.tobytes()


def encode(maps, cutout, *, ground=None):
    side = len(maps[0])
    levels = [[] for _ in range(3 + (maps[3] is not None))]
    for row in mips(maps, cutout):
        for j, pixels in enumerate(row):
            # The TPBR sRGB fitter clamps dark endpoints for terrain. Use its
            # unrestricted RGB fit for emission so black stays dark.
            fmt = 145 if j == 3 else FORMATS[j]
            raw = codec.compress(pixels, fmt, opaque=not (cutout and j == 0),
                                 periodic=ground is not None)
            if ground is not None and j == 2:
                raw = limit_bc7(raw, (1,), .58 if ground == "PavingCobble" else .64, .88)
            if ground == "ConcretePad" and j == 0:
                raw = limit_bc7(raw, (0, 1, 2), *codec.srgb(np.array([.18, .30])))
            levels[j].append(raw)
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
        raise ValueError(f"Expected {len(NAMES)} surfaces")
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
    if len(data) < at + 32 or HEADER.unpack_from(data) != (b"WPK3", 1, len(NAMES), 0, bytes(16)):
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
    if [(e["index"], e["name"]) for e in entries] != list(enumerate(LOCKED_NAMES)):
        raise ValueError("Wrong WPK3 source order")
    rows = []
    scans = {}
    for i, entry in enumerate(entries):
        print(i, entry["name"], entry["id"], flush=True)
        maps = material(entry, cache, sheets, offline)
        if entry["id"] in GROUND_SCANS:
            scans[entry["id"]] = ground_detail(maps)
        if entry["name"] in ("Stucco", "Masonry", "RoofTile", "MetalSeam", "HangarTrim"):
            maps = weather_architecture(entry["name"], maps)
        rows.append(encode(maps, i == 6))
    # Derived rows consume only the hash-checked scans already in memory.
    for generate in (paving_cobble, concrete_pad):
        name = NAMES[len(rows)]
        print(len(rows), name, flush=True)
        rows.append(encode(generate(scans), False, ground=name))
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
        x, y = 48 + (i % 7)*331, 136 + (i // 7)*416
        pixels = textures[i][0] if i < len(NAMES) else textures[8][3]
        image = Image.fromarray(pixels)
        if i == 6:
            bg = Image.new("RGB", image.size, "#c8cec5")
            bg.paste(image, mask=image.getchannel("A"))
            image = bg
        tile(image.convert("RGB"), x, y, (312, 312))
        label(x, y+318, f"{i:02}" if i < len(NAMES) else "08", 23, "#83c9bd", True)
        label(x+41, y+316, name, 24, bold=True)
        label(x+258, y+320, str(len(pixels)), 20, "#9cb2bd")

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
    label(48, 1890, f"{len(NAMES)} surfaces     /     BC7 sRGB   +   BC5 OpenGL   +   BC7 ORM     /     Zstandard     /     {sum(map(len, textures))} KTX2 textures", 30, bold=True)
    lods = " / ".join(str(tris[k]) for k in ("pine", "pine_mid", "pine_far"))
    label(48, 1950, f"Decoded base levels and CPU mesh previews     /     8 CC0 scans + 2 blends     /     3 staged Nano Banana sheets     /     Pine LODs {lods} triangles", 25, "#9cb2bd")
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
