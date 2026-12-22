"""Build FPBR v1 with the world asset tools, or use --swatches for packed readback."""
import argparse
from hashlib import sha256
import io
import json
from pathlib import Path
import struct
from zipfile import ZipFile

import numpy as np
from PIL import Image, ImageDraw, ImageFont
from scipy.ndimage import gaussian_filter, sobel, uniform_filter, zoom
import zstandard as zstd

if __package__:
    from . import world_pbr_pack as codec, world_props_pack as props
else:
    import world_pbr_pack as codec
    import world_props_pack as props

OUTPUT = codec.ROOT / "assets/packs/faction_pbr.vpak"
ART = Path("D:/rts-vox-aaa-20261219/phase3-fleet-pbr")
SHEETS = Path.home() / ".gemini/antigravity/brain/ed0dd395-b016-43b4-a5a8-53bd835f355f"
SIDE = 1024
HEADER = struct.Struct("<4sIIIII8s")
SECTION = struct.Struct("<II")
FORMATS = (146, 141, 145, 145)
NAMES = ("MilitaryPaint", "GunSteel", "BrushedTitanium", "AnodizedObsidian",
         "CeramicComposite", "IndustrialEnamel", "VulcanizedRubber", "OxidizedCopper",
         "ArmoredGlass", "IndustrialConcreteScorched")
# sRGB under neutral light, value contrast, tangent slope RMS, roughness and metal limits.
FINISHES = (
    ((.807, .802, .786), .066, .068, (.42, .62), (.38, .55)),
    ((.245, .272, .299), .060, .055, (.26, .42), (.85, .96)),
    ((.622, .659, .698), .091, .070, (.24, .40), (.86, .96)),
    ((.179, .191, .246), .049, .062, (.28, .46), (.55, .78)),
    ((.786, .742, .642), .092, .137, (.48, .66), (.08, .18)),
    ((.740, .411, .151), .083, .113, (.38, .58), (.15, .30)),
    ((.160, .168, .174), .043, .172, (.78, .94), (0., .04)),
    ((.819, .492, .302), .080, .073, (.25, .45), (.88, .98)),
    ((.075, .134, .173), .021, .009, (.08, .16), (0., 0.)),
    ((.313, .303, .284), .125, .255, (.78, .95), (.05, .20)),
)


def sources():
    lock = json.loads(codec.LOCK.read_bytes())
    entries = lock["faction_pbr"]
    if [(e["index"], e["name"]) for e in entries] != list(enumerate(NAMES)):
        raise ValueError("Invalid faction layer order")
    if any(e["license"] != "CC0-1.0" or e["provider"] != "ambientCG" for e in entries):
        raise ValueError("Expected locked CC0 ambientCG inputs")
    return entries, lock["faction_grime"]


def scan(entry, cache, offline):
    raw = codec.source(entry["files"]["zip"], cache, offline)
    maps = {}
    with ZipFile(io.BytesIO(raw)) as archive:
        for key in ("Color", "NormalGL", "Displacement", "Roughness", "AmbientOcclusion",
                    "Metalness", "Opacity"):
            name = f"{entry['id']}_1K-JPG_{key}.jpg"
            if name not in archive.namelist():
                continue
            with Image.open(io.BytesIO(archive.read(name))) as im:
                mode = "RGB" if key in ("Color", "NormalGL") else "L"
                a = np.asarray(im.convert(mode), "f") / 255
            if a.shape[:2] == (512, 1024):
                a = np.tile(a, (2, 1) + (1,) * (a.ndim-2))
            if a.shape[:2] != (SIDE, SIDE):
                raise ValueError(f"Unexpected size for {name}")
            maps[key] = a
    return maps


def signal(a):
    """Bound outliers without flattening the grain between them."""
    return np.tanh((a-a.mean()) / max(1e-5, 1.65*a.std()))


def detail(a, width):
    return a - uniform_filter(a, width, mode="wrap")


def scratches(rng):
    # Fine, scattered score marks. Draw on the torus to preserve crossing strokes.
    field = np.zeros((SIDE, SIDE), "f")
    for _ in range(430):
        x, y = rng.uniform(0, SIDE, 2)
        angle = rng.normal(.16, .63)
        t = np.arange(rng.integers(6, 105), dtype="f")
        xx = (x + t*np.cos(angle)).astype(int) % SIDE
        yy = (y + t*np.sin(angle)).astype(int) % SIDE
        field[yy, xx] += np.sin(t*np.pi/len(t))*rng.uniform(.25, 1)
    return gaussian_filter(field, .56, mode="wrap")


def slope(height):
    return np.stack((-sobel(height, axis=1, mode="wrap"),
                     sobel(height, axis=0, mode="wrap")), axis=2)


def material(entry, maps, secondary=None):
    i = entry["index"]
    tint, contrast, relief, rough_range, metal_range = FINISHES[i]
    rgb = maps["Color"]
    lum = (rgb * codec.LUMA).sum(2)
    h = maps.get("Displacement", maps.get("Opacity"))
    normal = maps["NormalGL"][..., :2]*2-1
    grain = signal(detail(lum, 19))
    tone = .64*signal(lum) + .58*grain
    rough = signal(maps.get("Roughness", h))
    metal = signal(maps.get("Metalness", lum))
    cavity = signal(detail(h, 35))
    ao = .97 - .10*np.maximum(-cavity, 0)
    if "AmbientOcclusion" in maps:
        ao *= .38 + .62*maps["AmbientOcclusion"]
    rng = np.random.default_rng(7300+i)
    if secondary is not None:
        # The approximated color sets get measured micro-relief from a second scan.
        # A horizontal high pass removes the steel scan's transverse ribs.
        fine = signal(detail(secondary["Displacement"], (1, 7) if i != 8 else 5))
        normal = normal + .045*slope(fine)
        tone += .27*fine
    if i in (0, 1, 2, 7):
        marks = scratches(rng)
        tone += marks*1.27
        rough -= marks
        metal += marks
        normal += .12*slope(-marks)
    if i in (2, 7):
        # Isolate steel grain from the corrugation, then stretch along the mill axis.
        steel = maps if i == 2 else secondary
        micro = detail(steel["Color"][..., 0], (1, 9))
        brush = signal(uniform_filter(micro, (1, 41), mode="wrap"))
        brush += .63*signal(uniform_filter(rng.standard_normal(h.shape, dtype="f"),
                                          (1, 87), mode="wrap"))
        if i == 2:
            tone = .89*brush + .39*signal(micro) + marks
            normal = .18*slope(brush) + .08*slope(signal(micro)-marks)
            rough, metal = -brush, signal(micro)
            ao = .98 + .02*signal(micro)
        else:
            normal += .05*slope(brush)
            tone += .45*brush
            rough -= .34*brush
    if i == 6:
        # Recessed, rounded gasket grooves with a narrow raised shoulder.
        y = np.arange(SIDE, dtype="f")[:, None] + .5
        d = abs((y + 3) % 64 - 32)
        rib = np.tanh((d-6)/2.6) + .24*np.exp(-((d-11)/2.4)**2)
        tone = .55*tone + .94*rib - .47
        ao *= .79 + .21*rib
        normal = .55*normal + .16*slope(rib)
        rough -= .34*rib
    if i == 8:
        dust = maps["Opacity"]
        tone = .17*fine + 2.4*dust
        normal = .02*slope(dust) + .004*slope(fine)
        rough = 2.5*dust - .35
        ao = 1 - .043*dust

    color = np.asarray(tint, "f") + contrast*tone[..., None]
    if i == 5:
        # Exposed substrate follows the photographed boundaries of flaking paint.
        chip = np.clip((.19 - (rgb[..., 0]-rgb[..., 2]))*7, 0, 1)
        color += chip[..., None] * np.array([-.31, .035, .29], "f")
        metal, rough = 2*chip-1, .6*rough + .6*chip
    if i == 7:
        tarnish = np.clip((rgb[..., 2]-rgb[..., 0]+.12)*4, 0, 1)
        color += tarnish[..., None]*np.array([-.44, -.094, .046], "f")
        rough += tarnish
        metal -= tarnish
    if i == 9:
        soot = np.maximum(0, -signal(codec.lowpass(lum, 55)))
        color -= soot[..., None]*.087
        rough += soot*.5
    normal *= relief / max(1e-6, np.sqrt(np.mean((normal**2).sum(2))))
    normal = codec.unit(np.dstack((normal, np.ones_like(h))))

    def calibrate(field, limits):
        lo, hi = limits
        return (lo+hi)*.5 + (hi-lo)*.43*np.tanh(field*1.4)

    orm = np.dstack((ao.clip(0, 1), calibrate(rough, rough_range), calibrate(metal, metal_range)))
    return np.dstack((color.clip(.045, .96), np.ones_like(h))), normal, orm, None


def grime(spec, sheet):
    rng = np.random.default_rng(spec["seed"])
    cells = []
    if sheet.is_file():
        raw = sheet.read_bytes()
        if sha256(raw).hexdigest() != spec["sha256"]:
            raise ValueError("Deposit sheet SHA-256 mismatch")
        with Image.open(io.BytesIO(raw)) as im:
            for i in range(9):
                x, y = i % 3, i // 3
                cells.append(im.convert("L").crop((x*im.width//3+6, y*im.height//3+6,
                                                   (x+1)*im.width//3-6, (y+1)*im.height//3-6)))
    else:
        print("Deposit sheet missing, using seeded periodic fallback", flush=True)

    def noise(h, w):
        return zoom(rng.standard_normal((h, w), dtype="f"), (SIDE/h, SIDE/w),
                    mode="grid-wrap", grid_mode=True)

    def stamps(indices, count, widths, heights, scatter=False):
        out = np.zeros((SIDE, SIDE), "f")
        if cells:
            for _ in range(count):
                w, h = rng.integers(*widths), rng.integers(*heights)
                tile = cells[rng.choice(indices)]
                if scatter:
                    # Vary silhouettes as well as scale. A repeated whole spatter
                    # reads as a stencil even when its placement is random.
                    tile = tile.rotate(rng.uniform(0, 360), Image.Resampling.BILINEAR)
                    left, top = rng.integers(0, tile.width//3, 2)
                    tile = tile.crop((left, top, left+tile.width//2, top+tile.height//2))
                tile = tile.resize((w, h), Image.Resampling.BICUBIC)
                field = np.asarray(tile, "f")/255
                # Fade crop boundaries, then splat with modular coordinates.
                for axis, n in enumerate((h, w)):
                    fade = np.minimum(1, np.sin(np.linspace(0, np.pi, n))*5)
                    field *= fade[:, None] if axis == 0 else fade
                x, y = rng.integers(SIDE, size=2)
                out[np.ix_((y+np.arange(h)) % SIDE, (x+np.arange(w)) % SIDE)] += field
        return out

    dirt = stamps([2, 3, 6], 62, (95, 490), (90, 460), scatter=True)
    rain = stamps([0, 1], 100, (28, 165), (190, 810))
    chips = stamps([8], 340, (24, 126), (25, 117), scatter=True)
    beads = stamps([4], 105, (75, 235), (14, 43))
    y, x = np.indices(dirt.shape, dtype="f") + .5
    dx, dy = abs((x+71) % 512-256), abs((y+43) % 256-128)
    seam = np.minimum(dx, dy)
    rivet = np.hypot(abs(dx-12), abs((y+11) % 64-32))
    weld = np.exp(-.32*seam**2)
    edge = np.exp(-.45*(seam-4)**2)
    grit = noise(512, 512)
    red = .50 + .39*signal(dirt + .28*noise(7, 7) + .095*noise(41, 41)) + .024*grit
    green = .31 + .34*signal(rain + .087*noise(6, 174) + .031*noise(19, 390))
    blue = (.035 + 1.48*chips*(.47 + np.exp(-seam/29)) + .56*edge*np.maximum(0, grit)
            + .22*np.maximum(grit-1.14, 0))
    alpha = (.5 - .27*weld + .093*edge + .24*np.exp(-.22*rivet**2) + .11*beads
             - .16*np.exp(-.74*(rivet-4)**2) + .046*noise(11, 12) + .018*grit)
    return np.dstack((red, green, blue, alpha)).clip(0, 1)


def package(blobs):
    if len(blobs) != 4 or not all(blobs):
        raise ValueError("Expected four FPBR sections")
    data = bytearray(HEADER.pack(b"FPBR", 1, 10, SIDE, SIDE, 0, bytes(8)))
    data.extend(bytes(SECTION.size*4))
    for i, blob in enumerate(blobs):
        data.extend(bytes(-len(data) % 8))
        SECTION.pack_into(data, HEADER.size + i*SECTION.size, len(data), len(blob))
        data.extend(blob)
    data.extend(sha256(data).digest())
    return bytes(data)


def unpack(data):
    if len(data) < 96 or HEADER.unpack_from(data) != (b"FPBR", 1, 10, SIDE, SIDE, 0, bytes(8)):
        raise ValueError("Bad FPBR header")
    if sha256(data[:-32]).digest() != data[-32:]:
        raise ValueError("Bad FPBR checksum")
    blobs = []
    end = 64
    for start, size in SECTION.iter_unpack(data[32:64]):
        if start != end + (-end % 8) or any(data[end:start]) or not size:
            raise ValueError("Invalid section alignment or size")
        end = start+size
        if end > len(data)-32:
            raise ValueError("Truncated section")
        blobs.append(data[start:end])
    if end != len(data)-32:
        raise ValueError("Trailing bytes")
    return blobs


def orm_blocks(pixels, i):
    """Constrain fitted BC7 endpoints, including variance-corrected lower mips."""
    raw = codec.compress(pixels, 145, opaque=True)
    words = np.frombuffer(raw, "<u8").copy().reshape(-1, 2)
    lo = words[:, 0]
    for channel, (a, b) in enumerate(FINISHES[i][-2:], 1):
        # With opaque Mode 6 both P-bits are 1. The lowest representable
        # metallic for dielectric glass is therefore 1/255.
        lower = max(0, int(np.ceil((255*a-1)/2)))
        upper = max(0, int(np.floor((255*b-1)/2)))
        for shift in (7+14*channel, 14+14*channel):
            endpoint = ((lo >> shift) & 127).clip(lower, upper)
            lo &= ~np.uint64(127 << shift)
            lo |= endpoint << shift
    return words.tobytes()


def build(cache, offline, sheets):
    entries, spec = sources()
    by_id = {e["id"]: e for e in entries}
    chains = [[bytearray() for _ in range(SIDE.bit_length())] for _ in FORMATS]
    for i, entry in enumerate(entries):
        print(i, entry["name"], entry["id"], flush=True)
        extra = scan(by_id[entry["detailScan"]], cache, offline) if "detailScan" in entry else None
        maps = material(entry, scan(entry, cache, offline), extra)
        for level, row in enumerate(props.mips(maps, False)):
            for j, pixels in enumerate(row):
                raw = orm_blocks(pixels, i) if j == 2 else codec.compress(pixels, FORMATS[j], opaque=True)
                chains[j][level].extend(raw)
    mask = grime(spec, sheets / spec["filename"])
    for level in chains[3]:
        level.extend(codec.compress(codec.quant(mask), 145))
        if len(mask) > 1:
            mask = codec.bc.reduce(mask)
    blobs = [codec.ktx((fmt, SIDE, 10), chain) for fmt, chain in zip(FORMATS[:3], chains[:3])]
    # KTX2 layerCount=0 denotes one ordinary 2D texture.
    single = bytearray(codec.ktx((145, SIDE, 1), chains[3]))
    struct.pack_into("<I", single, 32, 0)
    data = package([*blobs, single])
    unpack(data)
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    tmp = OUTPUT.with_suffix(".vpak.tmp")
    tmp.write_bytes(data)
    tmp.replace(OUTPUT)
    print(OUTPUT, len(data), "bytes", sha256(data).hexdigest())


def read_level(blob, level=0):
    fmt, _, side, _, _, layers = struct.unpack_from("<6I", blob, 12)
    at, size, expected = struct.unpack_from("<QQQ", blob, 80 + level*24)
    n = side >> level
    stride = max(n, 4)**2
    if expected != max(1, layers)*stride:
        raise ValueError("Invalid mip extent")
    raw = zstd.ZstdDecompressor().decompress(blob[at:at+size], max_output_size=expected)
    return [codec.decode(raw[k:k+stride], n, fmt) for k in range(0, expected, stride)]


def light(a, n, orm):
    """Neutral studio strip reflected in a gently curved coupon. GGX, fixed exposure."""
    base = codec.linear(a[..., :3].astype("f")/255)
    xy = n.astype("f")/127.5 - 1
    z = np.sqrt(np.maximum(0, 1-(xy**2).sum(2)))
    angle = np.linspace(-.85, .58, len(a), dtype="f")
    nx = xy[..., 0]*np.cos(angle) + z*np.sin(angle)
    nz = z*np.cos(angle) - xy[..., 0]*np.sin(angle)
    ao, rough, metal = np.moveaxis(orm[..., :3].astype("f")/255, 2, 0)
    f0 = .04 + metal[..., None]*(base-.04)
    result = (.24*base + .085*f0)*ao[..., None]
    nv = np.maximum(nz, .001)
    for theta, power in ((-.76, 2.45), (.94, .94)):
        nl = np.maximum(nx*np.sin(theta) + nz*np.cos(theta), 0)
        nh = np.clip(nx*np.sin(theta/2) + nz*np.cos(theta/2), 0, 1)
        alpha2 = rough**4 + .004
        d = alpha2 / (np.pi*(1+(alpha2-1)*nh**2)**2)
        k = (rough+1)**2 / 8
        vis = .25/((nv*(1-k)+k)*(nl*(1-k)+k))
        spec = f0*(vis*d)[..., None]
        diffuse = base*(1-metal[..., None])/np.pi
        result += (diffuse + spec)*(power*nl*ao)[..., None]
    return codec.quant(codec.srgb(result/(1+.58*result)))


def swatches(directory):
    entries, _ = sources()
    albedo, normals, orm, grime_maps = map(read_level, unpack(OUTPUT.read_bytes()))
    image = Image.new("RGB", (3264, 2390), "#11171d")
    draw = ImageDraw.Draw(image)

    def label(x, y, text, size, color="#e9f1f3"):
        try:
            font = ImageFont.truetype("arialbd.ttf", size)
        except OSError:
            font = ImageFont.load_default(size=size)
        draw.text((x, y), text, font=font, fill=color)

    def tile(x, y, array, width, repeat=False):
        im = Image.fromarray(array).convert("RGB")
        # Crop rectangular windows at native aspect, keeping the middle wrap visible.
        height = 278
        if repeat:
            im = im.resize((height//2, height//2), Image.Resampling.LANCZOS)
            for dx in range(0, width, im.width):
                for dy in (0, im.height):
                    image.paste(im.crop((0, 0, min(im.width, width-dx), im.height)), (x+dx, y+dy))
        else:
            h = round(im.width*height/width)
            im = im.crop((0, (im.height-h)//2, im.width, (im.height+h)//2))
            image.paste(im.resize((width, height), Image.Resampling.LANCZOS), (x, y))

    accent = "#83d3c7"
    muted = "#a3b4c3"
    label(44, 25, "RTS VOX     /     FLEET MATERIALS", 54)
    label(2104, 47, "FPBR v1     /     1024 px     /     BC7 + BC5     /     MIP 00", 34, accent)
    for x in (44, 1650):
        for dx, name in zip((0, 413, 703, 993, 1283),
                            ("STUDIO   /   GGX", "BASE COLOR", "NORMAL   +Y", "AO   /   R   /   M", "2 x 2   WRAP")):
            label(x+dx, 121, name, 25, muted)
    for i, (a, n, o) in enumerate(zip(albedo, normals, orm)):
        x, y = 44+(i//5)*1606, 175+(i%5)*358
        label(x, y, f"{i:02}    {NAMES[i]}", 32)
        rough, metal = o[..., 1:3].mean((0, 1))/255
        label(x+718, y+4, entries[i]["id"], 26, muted)
        label(x+1168, y+4, f"R  {rough:.3f}     M  {metal:.3f}", 27, accent)
        tile(x, y+48, light(a, n, o), 401)
        for j, pixels in enumerate((a[..., :3], codec.normal_rgb(n), o[..., :3], a[..., :3])):
            tile(x+413+290*j, y+48, pixels, 278, j == 3)
    label(44, 1972, "DEPOSIT MASKS     /     LINEAR RGBA", 34)
    label(2485, 1978, "SINGLE TILE    +    REPEAT CHECK", 27, accent)
    for i, name in enumerate(("R     OIL AND DUST", "G     RAIN AND EXHAUST",
                              "B     PRIMER CHIPS", "A     WELDS AND RIVETS")):
        x = 44+803*i
        mask = grime_maps[0][..., i]
        label(x, 2034, name, 26, muted)
        tile(x, 2078, mask, 473)
        tile(x+485, 2078, mask, 278, True)
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / "faction_10layer_swatches.png"
    image.save(path)
    print(path)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, default=codec.CACHE)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--sheets", type=Path, default=SHEETS)
    parser.add_argument("--swatches", action="store_true", help="Render the installed FPBR without rebuilding")
    parser.add_argument("--report-dir", type=Path, default=ART)
    args = parser.parse_args()
    if args.swatches:
        swatches(args.report_dir)
    else:
        build(args.cache, args.offline, args.sheets)
