"""Generate or verify WFX1 v1. Use the asset tools venv, optionally with --swatches."""
import argparse
import hashlib
from itertools import product
from pathlib import Path
import struct
import subprocess
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFont
from scipy.ndimage import gaussian_filter, map_coordinates
from scipy.spatial import cKDTree

if __package__:
    from . import world_pbr_pack as codec
else:
    import world_pbr_pack as codec

OUTPUT = codec.OUTPUT.with_name("world_vfx.vpak")
PROOF = Path("D:/rts-vox-aaa-20261219/phase5-vxm3-vfx/world_vfx_swatches.png")
HEADER = struct.Struct("<4sIIIII8s")
ENTRY = struct.Struct("<II")
WATER, GAS = 512, 64
FIELDS = (b"WFX1", 1, WATER, GAS, 0, 0, bytes(8))


def perlin(rng, coords, cells):
    """Quintic gradient noise on an integer lattice with periodic corner indices."""
    dim = len(coords)
    grad = codec.unit(rng.standard_normal((cells,)*dim + (dim,)))
    u = coords*cells
    base = np.floor(u).astype(int)
    f = u-base
    fade = f**3*(f*(6*f-15)+10)
    out = np.zeros_like(f[0])
    for corner in product((0, 1), repeat=dim):
        g = grad[tuple((b+i) % cells for b, i in zip(base, corner))]
        dot = sum(g[..., a]*(f[a]-i) for a, i in enumerate(corner))
        weight = np.prod([fade[a] if i else 1-fade[a] for a, i in enumerate(corner)], axis=0)
        out += weight*dot
    return out


def worley(rng, coords, cells):
    """F1 and F2 in cell units. Both the sites and warped sample positions wrap."""
    sites = rng.random((cells**len(coords), len(coords)))
    tree = cKDTree(sites, boxsize=1.)
    dist, _ = tree.query(np.moveaxis(coords % 1., 0, -1), k=2, workers=1)
    return dist[..., 0]*cells, dist[..., 1]*cells


def waves():
    # Integer Fourier modes close exactly over the tile. Differentiate a directional
    # Phillips spectrum, damping sub-pixel waves before displacing the crests.
    rng = np.random.default_rng(501)
    k = np.fft.fftfreq(WATER)*WATER
    ky, kx = np.meshgrid(k, k, indexing="ij")
    r = np.maximum(1., np.hypot(kx, ky))
    wind = (.87*kx+.49*ky)/r
    power = (.16+wind**2)*np.exp(-(10/r)**2-(r/103)**2)/r**4
    power[WATER//2, :] = power[:, WATER//2] = 0
    h = np.fft.fft2(rng.standard_normal(r.shape))*np.sqrt(power)
    slope = np.array([np.fft.ifft2(1j*q*h).real for q in (ky, kx)])
    shift = np.array([np.fft.ifft2(1j*q*h/r).real for q in (ky, kx)])
    uv = np.indices(r.shape)+1.2*shift/shift.std()
    dy, dx = [map_coordinates(s, uv, order=3, mode="grid-wrap") for s in slope]
    return codec.unit(np.dstack((-dx, -dy, np.full_like(dx, slope.std()/.245))))


def foam():
    rng = np.random.default_rng(502)
    uv = np.indices((WATER, WATER))/WATER
    warp = np.array([.039*perlin(rng, uv, 6)+.009*perlin(rng, uv, 21) for _ in uv])
    a, b = worley(rng, uv+warp, 16)
    c, d = worley(rng, uv+warp*.74, 47)
    e, f = worley(rng, uv+warp*.48, 96)
    patches = np.clip(.45+1.6*perlin(rng, uv, 7)+.62*perlin(rng, uv, 24), 0, 1)
    web = np.exp(-((b-a)/(.095+.19*patches))**2)
    bubbles = np.exp(-((d-c)/.15)**2)
    mist = np.exp(-((f-e)/.22)**2)
    lace = web*(.38+.62*bubbles)+patches**2*(.68*bubbles+.29*mist)
    froth = (.19+.81*patches)*(.67*mist+.47*bubbles)+.2*web
    g, h = worley(rng, uv-warp*1.25, 10)
    caustic = .045+.44*np.exp(-((h-g)/.09)**2)+.13*np.exp(-((h-g)/.24)**2)
    return np.clip(np.dstack((lace, froth, caustic, np.ones_like(lace))), 0, 1)


def volume():
    rng = np.random.default_rng(503)
    grid = np.indices((GAS,)*3, dtype=float)  # Z, Y, X in texels
    k = np.fft.fftfreq(GAS)*GAS
    modes = np.meshgrid(k, k, k, indexing="ij", sparse=True)
    radius2 = sum(axis**2 for axis in modes)

    def noise(scale):
        # Integer modes tile exactly. A radial spectrum avoids a preferred lattice
        # direction, and the spherical cutoff excludes the Nyquist planes.
        spectrum = np.fft.fftn(rng.standard_normal(radius2.shape))
        return spectrum*np.exp(-.5*radius2/scale**2)*(radius2 < (GAS/2)**2)

    def eddies(scale):
        # Spectral curl of a random vector potential. The common derivative
        # factor cancels when setting the RMS displacement in texels.
        a = [noise(scale) for _ in modes]
        curl = np.array([np.fft.ifftn(1j*(modes[i]*a[j]-modes[j]*a[i])).real
                         for i, j in ((1, 2), (2, 0), (0, 1))])
        return curl/curl.std()

    flow = .80*eddies(2.4)+.19*eddies(5.2)

    def velocity(p):
        return np.array([map_coordinates(v, p, order=1, mode="grid-wrap") for v in flow])

    def advect(p, steps):
        # Midpoint tracing rolls the lobes around vortices without the folds
        # produced by a single large offset. Keep positions unwrapped throughout.
        for _ in range(steps):
            p = p+velocity(p+.5*velocity(p))
        return p

    def band(scale, p):
        field = np.fft.ifftn(noise(scale)).real
        return map_coordinates((field-field.mean())/field.std(), p, order=3, mode="grid-wrap")

    p = advect(grid, 3)
    crown, neighbor = worley(rng, p/GAS, 4)
    lobe, second = worley(rng, p/GAS, 8)
    bud, _ = worley(rng, p/GAS, 15)
    # Round the crowns, cutting narrow dark channels where adjacent lobes meet.
    cracks = np.exp(-((neighbor-crown)/.11)**2)+.55*np.exp(-((second-lobe)/.09)**2)
    fbm = band(2.6, p)+.48*band(5.5, p)+.22*band(11, p)
    density = -.54*crown-.29*lobe-.14*bud-.075*cracks+.068*fbm

    # Stretch thin sheets farther along the same flow. Vary their width and
    # strength so the soot breaks into wisps rather than outlining every cell.
    q = advect(p, 1)
    sheet = band(5.1, q)+.22*band(10, q)
    drift = band(3.5, q)
    filament = np.exp(-(sheet/(.52+.16*np.tanh(drift)))**2)
    # Soften isolated sub-texel flecks before expanding the contrast.
    soot = gaussian_filter(filament, .43, mode="wrap")+.16*drift+.10*band(9, p)

    # Preserve headroom at both ends of RG8. The shader mixes 72% R and 28% G
    # before smoothstep(.16, .84), so keep both distributions near mid-grey.
    def contrast(field, gain):
        return .5+.495*np.tanh(gain*(field-field.mean())/field.std())

    return codec.quant(np.stack((contrast(density, .96), contrast(soot, .94)), axis=-1))


def texture(image, fmt):
    levels = []
    while True:
        pixels = .5+.5*codec.unit(image)[..., :2] if fmt == 141 else image
        levels.append(codec.compress(codec.quant(pixels), fmt, opaque=True))
        if len(image) == 1:
            break
        image = codec.bc.reduce(image)
    blob = bytearray(codec.ktx((fmt, WATER, 1), levels))
    struct.pack_into("<I", blob, 32, 0)  # non-array KTX2
    return blob


def build():
    data = bytearray(HEADER.pack(*FIELDS)+bytes(3*ENTRY.size))
    for i, section in enumerate((texture(waves(), 141), texture(foam(), 145), volume().tobytes())):
        data.extend(bytes(-len(data) % 8))
        ENTRY.pack_into(data, HEADER.size+i*ENTRY.size, len(data), len(section))
        data.extend(section)
    return bytes(data)+hashlib.sha256(data).digest()


def unpack(data):
    end = HEADER.size+3*ENTRY.size
    if len(data) < end+32 or HEADER.unpack_from(data) != FIELDS:
        raise ValueError("Invalid WFX1 header")
    if hashlib.sha256(data[:-32]).digest() != data[-32:]:
        raise ValueError("WFX1 digest mismatch")
    sections = []
    for i in range(3):
        at, size = ENTRY.unpack_from(data, HEADER.size+i*ENTRY.size)
        if at != (end+7)&~7 or any(data[end:at]) or not size or at+size > len(data)-32:
            raise ValueError("Invalid WFX1 directory")
        end = at+size
        sections.append(data[at:end])
    if end != len(data)-32 or len(sections[2]) != GAS**3*2:
        raise ValueError("Invalid WFX1 extent")
    normal = codec.bc.read_ktx("normal", sections[0], side=WATER)
    lace = codec.bc.read_ktx("orm", sections[1], side=WATER)
    return normal, lace, np.frombuffer(sections[2], "u1").reshape(GAS, GAS, GAS, 2)


def swatches(images, out):
    normal, masks, gas = images
    sheet = Image.new("RGB", (2148, 2332), "#101922")
    draw = ImageDraw.Draw(sheet)
    title = ImageFont.truetype("arialbd.ttf", 33)
    label = ImageFont.truetype("arialbd.ttf", 24)
    draw.text((26, 19), "RTS VOX    /    WFX1     •     DECODED WATER AND GAS", "#c5edf5", font=title)

    def tile(col, row, name, pixels):
        x, y = 26+col*528, 82+row*560
        draw.text((x, y), name, "#a9d8e6", font=label)
        image = Image.fromarray(pixels)
        sheet.paste(image.resize((512, 512), Image.Resampling.LANCZOS if image.width > WATER
                                 else Image.Resampling.BILINEAR), (x, y+34))

    for col, (name, p) in enumerate((("BC5   /   Capillary normal", normal),
                                     ("BC7   /   Foam lace   •   R", masks[..., 0]))):
        tile(2*col, 0, name, p)
        tile(2*col+1, 0, "Wrap   /   2 × 2", np.tile(p, (2, 2)+(1,)*(p.ndim-2)))
    for col, name in enumerate(("Fine froth   •   G", "Caustics   •   B")):
        p = masks[..., col+1]
        tile(2*col, 1, "BC7   /   "+name, p)
        tile(2*col+1, 1, "Wrap   /   2 × 2", np.tile(p, (2, 2)))
    for col, z in enumerate((0, 16, 32, 48)):
        tile(col, 2, f"R   /   Soot lobes      Z {z:02}", gas[z, ..., 0])
        tile(col, 3, f"G   /   Curl filaments      Z {z:02}", gas[z, ..., 1])
    sheet.save(out)
    subprocess.run([sys.executable, "-B", str(Path(__file__).with_name("image-preview.py")),
                    str(out), "--max-dimension", "1440"], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--swatches", action="store_true")
    args = parser.parse_args()
    if not args.verify:
        payload = build()
        unpack(payload)
        OUTPUT.write_bytes(payload)
    data = OUTPUT.read_bytes()
    images = unpack(data)
    if args.swatches:
        swatches(images, PROOF)
    print(OUTPUT.name, len(data), hashlib.sha256(data).hexdigest())
