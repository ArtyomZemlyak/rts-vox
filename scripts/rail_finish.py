"""Original glazed ceramics, sheet alloys and signal glass for modular trains.

The fourteen coatings, two lamps and six inspection marks share a single
2048px texture set. The same mill marks, paint loss, oil, abrasion and edges
affect color, roughness, metal exposure, occlusion and tangent relief.
"""
from pathlib import Path
import math

import numpy as np
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[1] / "data/asset-studio/rail-pbr"
N = 512
# Base sRGB, roughness, metallic, emission. Keep lamp islands adjacent and
# generous enough to survive the runtime half-size emission upload.
PALETTE = {
    "frost": (97, 97, 99, 126, 117),
    "ink": (68, 75, 85, 119, 137),
    "red": (87, 77, 70, 124, 122),
    "team": (103, 110, 117, 123, 104),
    "iron": (68, 68, 71, 119, 178),
    "rim": (129, 131, 136, 94, 197),
    "gold": (141, 92, 52, 122, 146),
    "seal": (24, 23, 25, 187, 27),
    "dark": (47, 47, 51, 135, 125),
    "glass": (29, 36, 45, 62, 108),
    "fin": (44, 46, 50, 155, 177),
    "sign": (67, 72, 79, 112, 130),
    "ice": (39, 90, 131, 57, 62),
    "sun": (141, 163, 180, 60, 44),
    "hot": (189, 71, 26, 68, 71),
    "tail": (127, 15, 12, 72, 63),
}
EMIT = {"ice": (20, 93, 154), "sun": (103, 142, 167), "hot": (135, 48, 9), "tail": (151, 10, 3)}
MARKS = ("74", "28", "51", "08", "warning", "jack")


def bounds(name):
    """UV islands with 40-pixel gutters, including inside the inspection sheet."""
    m = MARKS.index(name) if name in MARKS else None
    i = list(PALETTE).index("sign" if m is not None else name)
    x, y = N*(i % 4), N*(i // 4)
    if m is None:
        return x+40, y+40, N-80, N-80
    return x+24+248*(m % 2), y+24+164*(m//2), 216, 138


def decals():
    """A slotted numeral alphabet and stripes. No font or OS raster dependency."""
    field = Image.new("L", (N, N))
    draw = ImageDraw.Draw(field)
    strokes = [
        ((6, 0), (50, 0)), ((56, 6), (56, 45)), ((56, 55), (56, 94)),
        ((50, 100), (6, 100)), ((0, 94), (0, 55)), ((0, 45), (0, 6)),
        ((6, 50), (50, 50)),
    ]
    for i, label in enumerate(MARKS):
        x, y, w, h = bounds(label)
        x, y = x % N, y % N
        if label == "warning":
            for j in range(0, 180, 51):
                draw.polygon([(x+j, y+105), (x+j+24, y+105),
                              (x+j+61, y+30), (x+j+37, y+30)], 255)
        elif label == "jack":
            for k in (0, 23, 46):
                draw.line([(x+35, y+63+k), (x+107, y+21+k), (x+178, y+63+k)], 255, 12)
        else:
            for j, char in enumerate(label):
                for seg in ("012345", "12", "01643", "01236", "5612",
                            "05623", "056234", "012", "0123456", "012356")[int(char)]:
                    draw.line([(x+39+83*j+u-v*.10, y+19+v)
                               for u, v in strokes[int(seg)]], 255, 16)
    return np.array(field, "f")/255


def materials():
    from scipy.ndimage import gaussian_filter

    rng = np.random.default_rng(328041)
    maps = {key: np.empty((2048, 2048, 3), "u1") for key in ("albedo", "normal", "orm")}
    glow = np.zeros((256, 256, 3), "u1")
    y, x = np.indices((N, N), dtype="f")
    rim = np.minimum.reduce([x-40, y-40, 471-x, 471-y])
    marks = decals()
    clamp = lambda a: np.clip(a, 0, 1)
    for i, (name, (*rgb, rough, metallic)) in enumerate(PALETTE.items()):
        r, c = divmod(i, 4)
        section = np.s_[r*N:(r+1)*N, c*N:(c+1)*N]
        lit = name in EMIT
        if lit:
            glow[r*64:(r+1)*64, c*64:(c+1)*64] = EMIT[name]
        # Independent spectra keep a readable large shape after mip filtering.
        def cloud(s):
            noise = rng.standard_normal((s, s), dtype="f")
            return np.array(Image.fromarray(noise).resize((N, N), Image.Resampling.BICUBIC))
        coarse, rolling, grit = cloud(8), cloud(48), cloud(N)
        ao = np.full((N, N), 249., "f")
        fade = clamp(1-rim/49)
        stain = clamp(.24+.09*coarse+.11*rolling+fade*.29)*(.43+y/N*.60)
        brush = (np.sin(2.4*y+.001*x)*.68 + np.sin(y*.73+.002*x)*.42
                 + rng.standard_normal((N, 1), dtype="f")*.45)
        patina = 2.6*coarse+2.1*rolling+1.9*grit
        if name in ("rim", "iron", "gold", "dark"):
            patina += 5.2*brush
        h = patina*.016
        albedo = rgb+patina[..., None]-stain[..., None]*[13, 14, 14]
        rm = rough+stain*43-2.0*patina
        met = metallic-21*stain
        if lit:
            # Fine horizontal bus lines under the glass.
            band = .91+.09*np.cos(2*math.pi*y/8)
            h *= .15
            albedo, rm, met = rgb*band[..., None], 0*y+rough, 0*x+metallic
        elif name == "glass":
            gradient = (.58+clamp(1-y/435)*.69+.02*np.sin(.18*x))
            albedo = rgb*gradient[..., None]
            rm, met, h = rough+stain*11, metallic+coarse*4, h*.07
        elif name == "sign":
            albedo = albedo*(1-marks[..., None]) + (120+patina[..., None])*marks[..., None]
            rm += marks*8
            met *= 1-marks*.75
            h += marks*.26
        elif name == "fin":
            groove = clamp((np.abs(y%24-11.5)-3.4)/6)
            h -= 3.9*groove
            ao -= groove*104
            albedo *= (1-.42*groove)[..., None]
            rm += groove*31
        else:
            cuts = Image.new("L", (N, N))
            pen = ImageDraw.Draw(cuts)
            for _ in range(115 if name != "seal" else 24):
                u, v = rng.integers(10, N-10, size=2)
                pen.line([(int(u), int(v)), (int(u+rng.uniform(-24, 24)), int(v+rng.uniform(-9, 9)))],
                         int(rng.uniform(40, 245)), int(rng.choice((1, 1, 1, 2))))
            scoring = np.array(cuts, "f")/255
            chip = clamp((rolling+coarse*.35+grit*.17+fade*1.8-2.60)*1.45)
            loss = np.maximum(chip, scoring*.72)
            if name in ("seal", "team"):
                loss *= .2
            # Clearcoat over primer and finally brushed substrate.
            bare = clamp((loss-.39)*2)
            primer = clamp(loss*3)-bare
            albedo = albedo*(1-primer[..., None]*.62)+primer[..., None]*[60, 62, 64]
            albedo = albedo*(1-bare[..., None])+bare[..., None]*[149, 146, 143]
            # Fine polished leading edge catches the sun on impacted panels.
            lip = clamp(1-abs(rim-3)/4)*clamp(.59+rolling*.33+grit*.18)
            albedo += lip[..., None]*35
            rm -= lip*21
            h -= .8*loss
            rm += 21*primer-36*bare
            met += (225-met)*bare-20*primer
            ao -= 18*stain+27*loss
            # Gentle roll-off at exposed registered edges. No baked light source.
            h += 2.4*clamp((rim+3)/10)
        dy, dx = np.gradient(gaussian_filter(h, .85))
        vec = np.stack([-dx, -dy, np.ones_like(dx)], -1)
        vec /= np.linalg.norm(vec, axis=-1)[..., None]
        maps["albedo"][section] = np.clip(np.rint(albedo), 0, 255)
        maps["orm"][section] = np.clip(np.rint(np.stack([ao, rm, met], -1)), 0, 255)
        maps["normal"][section] = np.rint(127.5+127.5*vec)
    return maps, glow


def bake(directory):
    import aaa_bc
    from vxm2_compile import encode_qoi
    directory.mkdir(parents=True, exist_ok=True)
    maps, emission = materials()
    print("Encoding 2048 BC7/BC5 and 1024 burned ORM", flush=True)
    encoded = aaa_bc.encode(maps)
    for name, blob in encoded.items():
        decoded = aaa_bc.read_ktx(name, blob)
        print(name, decoded.shape, len(blob), flush=True)
        (directory/f"{name}.ktx2").write_bytes(blob)
    (directory/"signal.qoi").write_bytes(encode_qoi(Image.fromarray(emission), 256, channels=3))


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT)
    bake(parser.parse_args().out)
