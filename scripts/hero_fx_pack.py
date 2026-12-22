"""Build the HFX1 interior and shield textures using the world BC encoder."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFont
from scipy import ndimage as nd
import zstandard as zstd

if __package__:
    from . import world_pbr_pack as codec
else:
    import world_pbr_pack as codec

PROOF = Path("D:/rts-vox-aaa-20261219/phase4-heroes-breach")
OUTPUT = codec.OUTPUT.with_name("hero_fx_pbr.vpak")
HEADER = struct.Struct("<4sIIIII8s")
ENTRY = struct.Struct("<II")
FIELDS = (b"HFX1", 1, 1024, 512, 0, 0, bytes(8))
FORMATS = (146, 141, 145, 146, 146, 146)
SIDES = (1024,)*4 + (512,)*2


def source(folder, name):
    path = folder / name
    hashes = json.loads(codec.LOCK.read_text("utf8"))["hero_fx"]["sha256"]
    if hashlib.sha256(path.read_bytes()).hexdigest() != hashes[name]:
        raise ValueError(f"Unverified hero input {path}")
    with Image.open(path) as im:
        return im.convert("RGB")


def sat(x):
    return np.clip(x, 0, 1)


def cut_maps(im, role):
    """Filter one quadrant in isolation. No kernel can sample a neighbouring bay."""
    c = np.asarray(im.resize((512, 512), Image.Resampling.LANCZOS), "f") / 255
    l = c @ codec.LUMA
    fine = nd.gaussian_filter(l, .7)
    broad = nd.gaussian_filter(l, 4)
    high = fine - broad
    edge = sat(5.5*high + 1.8*(l-fine))
    alloy = sat((l-.09)*2.1 + .52*edge)
    soot = (1-alloy)*(.22, .15, .26, .86)[role]
    shadow = sat(.63 + .48*l + 1.45*high - .29*sat((.16-l)*7))
    rough = sat((.58, .50, .54, .69)[role] + .28*soot - .32*alloy)
    metal = sat(.46 + .50*alloy - .48*soot)
    orm = np.stack((shadow, rough, metal), -1)
    # Retain copper and cyan on the coils while removing baked amber light from steel.
    albedo = sat(c * [0.96, 1.0, 1.055] + .035 + .08*high[..., None])
    height = .6*l + .95*fine + 1.8*broad
    dx, dy = [nd.sobel(height, axis=i)*.65 for i in (1, 0)]
    normal = codec.unit(np.stack((-dx, dy, np.ones_like(l)), -1))
    blue = sat((c[..., 2]-c[..., 0]-.10)*3.1)
    spark = sat((c[..., 0]-c[..., 2]-.16)*4)*sat((l-.21)*3)
    heat = sat(edge**1.55 * (.95, .63, .73, 1.15)[role] + spark)
    rim = np.stack((heat, .73*heat**1.9, .27*heat**4), -1)
    rim = np.maximum(rim, blue[..., None]*[.21, .85, 1.])
    return albedo, normal, orm, rim


def maps(folder):
    cut = source(folder, "interior_cut_2x2.jpg")
    w, h = cut.width//2, cut.height//2
    quadrants = [cut_maps(cut.crop((x*w+2, y*h+2, (x+1)*w-2, (y+1)*h-2)), 2*y+x)
                 for y in range(2) for x in range(2)]
    atlas = [np.vstack((np.hstack(q[:2]), np.hstack(q[2:]))) for q in zip(*quadrants)]
    lattice = source(folder, "hex_shield_lattice.jpg")
    # Average the ten vertical periods to suppress JPEG noise and uneven line weight.
    c = np.asarray(lattice.resize((512, 520), Image.Resampling.LANCZOS), "f") / 255
    line = np.tile(c.reshape(10, 52, 512, 3).mean(0), (10, 1, 1))
    line = np.asarray(Image.fromarray(codec.quant(line)).resize((512, 512), Image.Resampling.LANCZOS), "f")/255
    energy = sat((line[..., 1]-.135)*1.24)
    vertex = sat((nd.gaussian_filter(energy, 2.2)-.36)*6)
    alpha = .14 + .86*energy
    color = sat([.025, .32, .55] + energy[..., None]*[.38, .62, .45] + vertex[..., None]*.37)
    glow = sat(energy[..., None]**1.65*[.32, .93, 1.12] + (energy*vertex)[..., None]*.74)
    return [*atlas, np.dstack((color, alpha)), glow]


def texture(index, pixels):
    fmt, side = FORMATS[index], SIDES[index]
    levels = []
    a = pixels.astype("f")
    while True:
        if fmt == 141:
            raw = codec.quant(.5+.5*codec.unit(a)[..., :2])
        else:
            raw = codec.quant(a if index == 4 else np.dstack((a, np.ones(a.shape[:2], "f"))))
        # Skip the terrain albedo floor on radiance. Mode 6 permits a true zero endpoint.
        emissive = index in (3, 5)
        levels.append(codec.compress(raw, 145 if emissive else fmt, opaque=index in (0, 2)))
        if len(a) == 1:
            break
        # Power-of-two box footprints stay inside each quadrant down to 2x2.
        # Only the required final 1x1 level integrates the whole atlas.
        if fmt == 146:
            rgb = codec.linear(a[..., :3])
            if index == 4:
                alpha = codec.bc.reduce(a[..., 3:])
                rgb = codec.bc.reduce(rgb*a[..., 3:])/np.maximum(alpha, 1e-6)
                a = np.dstack((codec.srgb(rgb), alpha))
            else:
                a = codec.srgb(codec.bc.reduce(rgb))
        else:
            a = codec.bc.reduce(a)
    k = bytearray(codec.ktx((fmt, side, 1), levels))
    struct.pack_into("<I", k, 32, 0)  # KTX2 non-array 2D
    return bytes(k)


def package(blobs):
    if len(blobs) != 6:
        raise ValueError("Expected six HFX1 sections")
    data = bytearray(HEADER.pack(*FIELDS) + bytes(6*ENTRY.size))
    for i, blob in enumerate(blobs):
        data.extend(bytes(-len(data) % 8))
        ENTRY.pack_into(data, HEADER.size+i*ENTRY.size, len(data), len(blob))
        data.extend(blob)
    return bytes(data) + hashlib.sha256(data).digest()


def unpack(data):
    if len(data) < 112 or HEADER.unpack_from(data) != FIELDS:
        raise ValueError("Bad HFX1 header")
    if hashlib.sha256(data[:-32]).digest() != data[-32:]:
        raise ValueError("HFX1 digest mismatch")
    end, decoded = 80, []
    for i, (fmt, side) in enumerate(zip(FORMATS, SIDES)):
        at, size = ENTRY.unpack_from(data, 32+i*8)
        if at != (end+7)&~7 or any(data[end:at]) or at+size > len(data)-32:
            raise ValueError("Invalid HFX1 directory")
        end = at + size
        k = data[at:end]
        n = side.bit_length()
        dfd = codec.bc._expected_dfd(fmt, fmt == 141)
        header = (fmt, 1, side, side, 0, 0, 1, n, 2, 80+n*24, len(dfd), 0, 0, 0, 0)
        if k[:12] != codec.bc.MAGIC or struct.unpack_from("<13I2Q", k, 12) != header:
            raise ValueError("Wrong KTX2 profile")
        if k[80+n*24:80+n*24+len(dfd)] != dfd:
            raise ValueError("Wrong DFD")
        cursor = 80+n*24+len(dfd)
        for level in reversed(range(n)):
            offset, length, raw = struct.unpack_from("<3Q", k, 80+24*level)
            if offset != cursor or raw != max(4, side >> level)**2:
                raise ValueError("Bad level index")
            cursor += length
            blocks = zstd.ZstdDecompressor().decompress(k[offset:cursor], max_output_size=raw,
                                                         allow_extra_data=False)
            if len(blocks) != raw:
                raise ValueError("Truncated mip")
            image = codec.decode(blocks, side >> level, fmt)
            if level == 0:
                decoded.append(image)
        if cursor != len(k):
            raise ValueError("Unexpected trailing mip data")
    if end != len(data)-32:
        raise ValueError("Trailing HFX1 data")
    return decoded


def swatches(images, out):
    sheet = Image.new("RGB", (1632, 1216), "#101720")
    draw = ImageDraw.Draw(sheet)
    font = ImageFont.truetype("arialbd.ttf", 22)
    draw.text((24, 20), "RTS VOX    /    HFX1     +     DECODED MATERIALS", "#a9e3f2", font=font)
    titles = ["01   Interior   /   Albedo", "02   Tangent normal   /   BC5", "03   AO   ·   Roughness   ·   Metal",
              "04   Fracture heat", "05   Shield   /   Alpha over steel", "06   Lattice emission"]
    for i, p in enumerate(images):
        x, y = 24+536*(i%3), 68+572*(i//3)
        if i == 1:
            xy = p.astype("f")/127.5-1
            p = codec.quant(.5+.5*np.dstack((xy, np.sqrt(sat(1-(xy**2).sum(-1))))))
        if i == 4:
            steel = images[0][:512, :512, :3].astype("f")*.62
            p = np.uint8(steel + (p[..., :3]-steel)*(p[..., 3:]/255))
        sheet.paste(Image.fromarray(p[..., :3]).resize((512, 512), Image.Resampling.LANCZOS), (x, y))
        draw.text((x, y+523), titles[i], "#dfebf1", font=font)
    sheet.save(out)
    subprocess.run([sys.executable, "-B", str(Path(__file__).with_name("image-preview.py")),
                    str(out), "--max-dimension", "1320"], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sources", type=Path, default=PROOF/"nanobanana")
    parser.add_argument("--swatches", action="store_true")
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    if not args.verify:
        payload = package([texture(i, m) for i, m in enumerate(maps(args.sources))])
        unpack(payload)
        OUTPUT.write_bytes(payload)
    data = OUTPUT.read_bytes()
    images = unpack(data)
    if args.swatches:
        swatches(images, PROOF/"hero_fx_swatches.png")
    print(OUTPUT.name, len(data), hashlib.sha256(data).hexdigest())
