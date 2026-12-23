r"""Compile locked CC0 scans into TPBR v1. Run with the asset tools venv.

python -B scripts/world_pbr_pack.py [--offline] [--cache D:\rts-vox-asset-cache]
Add --report-dir PATH for the contact sheet and measured readback report.
Reference build: numpy 1.26.4, scipy 1.17.1, Pillow 13.0.0, zstandard 0.26.0.
"""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
from typing import NamedTuple
from urllib.request import Request, urlopen
from zipfile import ZipFile

import numpy as np
from PIL import Image, ImageDraw, ImageFont
from scipy.ndimage import uniform_filter, zoom
import zstandard as zstd

if __package__:
    from . import aaa_bc as bc
else:
    import aaa_bc as bc

ROOT = Path(__file__).resolve().parents[1]
LOCK = ROOT / "data/pbr-sources.lock.json"
OUTPUT = ROOT / "assets/packs/terrain_pbr.vpak"
CACHE = Path(os.environ.get("RTS_VOX_ASSET_CACHE", r"D:\rts-vox-asset-cache"))
HEADER = struct.Struct("<4s9IQ")
MACRO_SIDE = 1024
PROFILES = ((146, 1024, 12), (141, 1024, 12), (145, 1024, 12), (145, MACRO_SIDE, 2))
TPBR_PREFIX = (b"TPBR", 1, 12, 1024, MACRO_SIDE, 0)
LUMA = np.array([.2126, .7152, .0722], "f")
W = bc.WEIGHTS


class Grade(NamedTuple):
    reflectance: float   # Mean linear Y. Individual stones can be much brighter.
    flatten: float       # Fraction of the slow log-exposure field removed.
    contrast: float      # Gain on local log-luminance detail.
    relief: float        # High-frequency XY and displacement gain.


# Art direction, separate from the immutable CC0 source calibration.
# Insertion order is the TPBR layer order, checked against the lock at build time.
GRADES = {
    "steppe_loam":       Grade(.094, .36, .13, .17),
    "meadow_turf":       Grade(.127, .41, .19, .13),
    "forest_floor":      Grade(.085, .38, .14, .12),
    "dry_sand":          Grade(.249, .34, .22, .06),
    "road_gravel":       Grade(.157, .36, .18, .18),
    "weathered_road":    Grade(.092, .44, .22, .14),
    "sedimentary_cliff": Grade(.207, .35, .18, .22),
    "quarry_basalt":     Grade(.098, .36, .19, .21),
    "wet_mud":           Grade(.078, .40, .10, .08),
    "charred_ash":       Grade(.042, .44, .12, .09),
    "concrete_rubble":   Grade(.221, .38, .15, .14),
    "cooled_slag":       Grade(.061, .39, .16, .15),
}
NAMES = tuple(GRADES)


def source(entry, cache, offline):
    url = entry["url"]
    name = url.split("=")[-1].split("/")[-1]
    path = cache / "cc0" / name
    if path.exists() or offline:
        raw = path.read_bytes()
    else:
        request = Request(url, headers={"User-Agent": "rts-vox terrain asset authoring/1.0"})
        with urlopen(request, timeout=90) as response:
            raw = response.read()
    if hashlib.sha256(raw).hexdigest() != entry["sha256"]:
        raise ValueError(f"SHA-256 mismatch for {name}")
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(raw)
    return raw


def load_maps(layer, cache, offline):
    files = {k: source(v, cache, offline) for k, v in layer["files"].items()}
    keys = ("Color", "NormalGL", "Displacement", "Roughness", "AmbientOcclusion")
    if "zip" in files:
        with ZipFile(io.BytesIO(files["zip"])) as archive:
            files = {k: archive.read(f"{layer['id']}_1K-JPG_{k}.jpg") for k in keys}
    maps = []
    for key in keys:
        with Image.open(io.BytesIO(files[key])) as im:
            channels = "RGB" if key in keys[:2] else "L"
            a = np.asarray(im.convert(channels), dtype="f") / 255
            if im.size == (1024, 512):  # panoramic Rock041, interpolate across the wrap
                a = zoom(a, (2, 1) + (1,) * (a.ndim-2), mode="grid-wrap", grid_mode=True)
                a = a.clip(0, 1)
            elif im.size != (1024, 1024):
                raise ValueError(f"Unexpected dimensions for {key}")
            maps.append(a)
    return maps


def linear(rgb):
    return np.where(rgb <= .04045, rgb / 12.92, ((rgb + .055) / 1.055)**2.4)


def srgb(rgb):
    return np.where(rgb <= .0031308, rgb * 12.92, 1.055 * rgb**(1/2.4) - .055)


def quant(a):
    return np.rint(a.clip(0, 1) * 255).astype("u1")


def unit(v):
    return v / np.maximum(1e-8, np.linalg.norm(v, axis=-1, keepdims=True))


def lowpass(a, width=129):
    for _ in range(3):
        a = uniform_filter(a, width, mode="wrap")
    return a


def calibrate(maps, c, layer_name=None):
    rgb, norm, height, rough, ao = maps
    # An unnamed scan is the original lockfile reference for A/B checks.
    grade = (GRADES[layer_name] if layer_name is not None else
             Grade(c["reflectance"], c["flatten"], 0, 0))
    # Separate scan colour from illumination. Limit grass chroma relative to
    # local brightness so even strong yellow highlights stay muted olive.
    rgb = linear(rgb)
    rgb /= np.maximum(.001, rgb.mean((0, 1), dtype="d")).astype("f")
    lum = (rgb * LUMA).sum(2)
    chroma = c["saturation"] * (rgb - lum[..., None])
    tint = c["tint"]
    if layer_name == "steppe_loam":
        tint = (1.16, .97, .81)
    if layer_name == "meadow_turf":
        limit = .18 * np.maximum(.001, lum[..., None])
        chroma = limit * np.tanh(chroma / limit)
        tint = (.88, 1.10, .56)
    rgb = (lum[..., None] + chroma) * np.asarray(tint, "f")
    # Recover the scan's fine grain without baking AO or displacement into RGB.
    log_y = np.log(.03 + lum)
    exposure = lowpass(log_y)
    grain = log_y - uniform_filter(log_y, 7, mode="wrap")
    correction = grade.flatten * (exposure.mean() - exposure) + grade.contrast * grain
    rgb *= np.exp(correction)[..., None]
    albedo = expose(rgb, grade.reflectance)

    normal = 2 * norm - 1
    detail = grade.relief
    if detail:
        # A periodic 5-texel unsharp mask, never filtering between X and Y.
        xy = normal[..., :2]
        xy += detail * (xy - uniform_filter(xy, (5, 5, 1), mode="wrap"))
    normal[..., :2] *= c["normal_gain"]
    normal[..., 2] = np.maximum(.03, normal[..., 2])
    normal = unit(normal)
    # Displacement is white-high. Suppress scanned tilt without losing ledges.
    h = height - .52 * lowpass(height)
    if detail:
        h += detail * (height - uniform_filter(height, 5, mode="wrap"))
    lo, hi = np.percentile(h, c["height_percentiles"])
    if hi <= lo:
        raise ValueError("Flat displacement")
    h = ((h - lo) / (hi - lo)).clip(0, 1)
    ao = .24 + .76 * ao
    wet = (.62 * (1 - h) + .38 * (1 - ao)).clip(0, 1)
    # Retain polished aggregate and coarse chips in the two compacted surfaces.
    if layer_name in ("road_gravel", "weathered_road"):
        rough = rough + .28 * (rough - uniform_filter(rough, 7, mode="wrap"))
    rough = (c["roughness"] + .72 * (rough - rough.mean()) - .07 * (wet - wet.mean())).clip(.18, .98)
    return np.dstack((albedo, h)), normal, np.dstack((rough**4, ao, wet))


def expose(rgb, target):
    # Solve for the mean *after* the soft shoulder. Leave headroom for BC7.
    gain = target / (rgb * LUMA).sum(2).mean()
    for _ in range(12):
        albedo = .006 + .84 * np.tanh(rgb * (gain / .84))
        mean = (albedo * LUMA).sum(2).mean(dtype="d")
        if abs(mean - target) < .00001:
            break
        gain *= target / mean
    return albedo


def synthesize(name, calibrated):
    """Author periodic material features in texture space, before Toksvig filtering."""
    if name in ("forest_floor", "weathered_road", "wet_mud"):
        return calibrated
    a, n, s = calibrated
    rgb, h = a[..., :3], a[..., 3]
    rough, ao = s[..., 0]**.25, s[..., 1]
    target = .82 if name == "cooled_slag" else rough.mean()
    side = len(h)
    rng = np.random.default_rng(23000 + NAMES.index(name))

    def field(cols, rows=None):
        rows = rows or cols
        samples = rng.standard_normal((rows, cols), dtype="f")
        return zoom(samples, (side/rows, side/cols), mode="grid-wrap", grid_mode=True)

    def ramp(x):
        t = x.clip(0, 1)
        return t*t*(3 - 2*t)

    def tone(value, tint):
        return value[..., None] * np.array(tint, "f")

    def cracks(count):
        # Domain-warped distance to cell boundaries. Break the network into
        # individual splits so it never reads as a complete polygon lattice.
        from scipy.spatial import cKDTree
        sites = rng.uniform(0, side, (count, 2))
        coords = np.indices(h.shape, dtype="f")
        for axis in coords:
            axis += 6 * field(19) + 1.65 * field(74) + .56 * field(195)
        d, _ = cKDTree(sites, boxsize=side).query(coords.transpose(1, 2, 0), k=2, workers=1)
        gap = (d[..., 1] - d[..., 0]).astype("f")
        return ramp(1 - gap/5) * ramp(.65 + .67 * field(14) + .23 * field(87))

    patch = .74 * field(8) + .41 * field(19) + .22 * field(49)
    grit = field(235)
    # Delta in height texels drives only the added tangent slopes. None of
    # these masks use a light vector or the sign of a surface normal.
    slope = n[..., :2] / np.maximum(.25, n[..., 2:])
    if name == "dry_sand":
        # Keep only scan micrograin. Ground055S has wind ridges even in its
        # AO and XY channels, so rebuild all four relief/finish signals.
        grain = rgb @ LUMA
        grain -= uniform_filter(grain, 3, mode="wrap")
        grain = (grain / max(.0001, grain.std())).clip(-3, 3)
        drift = .58 * field(9, 21) + .3 * field(33, 54) + .14 * grit
        compact = ramp(.32 + .75 * patch + .31 * drift)
        pebbles = ramp(1.7 * (field(124) + .19 * grit - 1.26))
        specks = ramp(2 * (field(334) + .34 * patch - 1.46))
        value = (1 + .091 * drift - .16 * compact + .047 * grain + .038 * grit
                 - .31 * pebbles - .48 * specks)
        rgb = tone(value, [1.13, 1, .79]) + tone(pebbles, [-.08, 0, .068])
        h = .46 + .12 * drift - .14 * compact + .4 * pebbles - .11 * specks + .04 * grain
        relief = .91 * pebbles + .52 * drift - .22 * specks + .067 * grain
        slope = 0
        rough = .82 - .104 * compact + .031 * grit - .12 * specks - .05 * pebbles
        ao = .966 - .14 * specks - .17 * (uniform_filter(pebbles, 7, mode="wrap") - pebbles).clip(0, 1)
    elif name == "road_gravel":
        # Prepared firing zones and quarry benches also use this layer.
        # Fines collect between stones, muting the pale crushed aggregate.
        fines = ramp(.31 + .74 * patch + .42 * (1 - h) + .11 * grit)
        rgb = rgb * (1 - tone(fines, [.19, .29, .39]))
        relief = .32 * fines * (1 - h)
        h = h + .42 * relief
        rough = rough + .074 * fines
        ao = ao + .18 * fines * (1 - ao)
        slope *= 1 - .29 * fines[..., None]
    elif name in ("steppe_loam", "meadow_turf"):
        dry = ramp(.26 + patch + .14 * grit)
        clods = ramp(.36 + .64 * field(68) + .18 * grit + .86 * (h - .5))
        tint = [.31, .12, .04] if name == "meadow_turf" else [.22, .2, .17]
        rgb = rgb * (tone(.82 + .25 * clods + .12 * patch, [1, 1, 1]) + tone(dry, tint))
        relief = .56 * clods - .19 * dry
        h = h + .23 * relief
        rough = rough + .06 * dry + .046 * clods
        ao = ao - .085 * (1 - clods) * (1 - dry)
    elif name == "concrete_rubble":
        y, x = np.indices(h.shape, dtype="f")
        u, v = (x + 73) * 3 / side, (y + 139) * 3 / side
        slab = rng.uniform(-1, 1, (3, 3)).astype("f")[v.astype(int) % 3, u.astype(int) % 3]
        dist = np.minimum(abs(u - np.rint(u)), abs(v - np.rint(v))) * (side / 3)
        joint = ramp((3.3 - dist + .67 * grit) / 2)
        dust = ramp(1 - dist/17) * ramp(.64 + .57 * field(43) + .19 * grit)
        oil = ramp(1.6 * (patch + .26 * field(52) - .85))
        path = abs(x - .53 * side + 45 * np.sin(y * (2*np.pi / side)))
        wear = ramp((37 - abs(path - 168))/14) * ramp(.36 + field(13, 19))
        wear *= .83 + .17 * np.cos(.73 * path)
        aggregate = ramp(.25 + .64 * field(37) + .23 * grit)
        value = (.221 + .018 * slab + .019 * patch + .009 * grit
                 - .11 * joint - .048 * dust - .079 * oil - .063 * wear)
        rgb = tone(value, [1.012, 1, .968]) + (rgb - .221) * (.28 + .56 * aggregate[..., None])
        relief = -1.32 * joint - .29 * dust + .14 * aggregate
        h = .31 + .45 * h + .34 * relief - .055 * wear
        slope *= (.31 + .54 * aggregate[..., None])
        rough = rough + .084 * dust - .16 * oil - .106 * wear
        ao = ao - .46 * joint - .12 * dust
    else:
        carbon = name in ("cooled_slag", "charred_ash")
        split = ramp(3.5 * (uniform_filter(h, 23, mode="wrap") - h - .09))
        if name != "sedimentary_cliff":
            split = np.maximum(split, cracks(320 if carbon else 118))
        if carbon:
            rgb = tone((rgb @ LUMA) * (1 + .12 * patch - .57 * split), [.992, 1, 1.017])
            rough = .82 + .24 * (rough - rough.mean()) + .039 * patch + .07 * split
        else:
            beds = field(7, 45) if name == "sedimentary_cliff" else field(17)
            rgb = rgb * (tone(1 + .11 * patch - .53 * split, [1, 1, 1])
                         + tone(np.tanh(beds), [.205, .116, .026]))
            rough = rough + .05 * patch + .094 * split
        relief = -.95 * split + .13 * grit
        h = h + .21 * relief
        ao = ao - .29 * split

    dx = np.roll(relief, 1, 1) - np.roll(relief, -1, 1)
    dy = np.roll(relief, -1, 0) - np.roll(relief, 1, 0)
    normals = unit(np.dstack((slope + .5 * np.dstack((dx, dy)), np.ones_like(h))))
    lo, hi = np.percentile(h, [.5, 99.5])
    h = ((h - lo) / max(.001, hi - lo)).clip(0, 1)
    ao = ao.clip(.24, 1)
    wet = .62 * (1 - h) + .38 * (1 - ao)
    rough = (rough + target - rough.mean()).clip(.18, .98)
    rgb = expose(rgb.clip(.001, None), GRADES[name].reflectance)
    return np.dstack((rgb, h)), normals, np.dstack((rough**4, ao, wet))


def terrain_mips(albedo, normals, surface):
    # Carry the unnormalized first moment and E[roughness^4] separately.
    # This includes the full footprint exactly once, even in the final 1x1.
    while True:
        length = np.linalg.norm(normals, axis=2)
        variance = np.maximum(0, 1 - length) / np.maximum(length, 1e-6)
        rough = np.minimum(1, surface[..., 0] + .35 * variance)**.25
        yield (quant(np.dstack((srgb(albedo[..., :3]), albedo[..., 3]))),
               quant(.5 + .5 * unit(normals)[..., :2]),
               quant(np.dstack((rough, surface[..., 1:], np.ones_like(rough)))))
        if len(normals) == 1:
            break
        albedo, normals, surface = map(bc.reduce, (albedo, normals, surface))


def macro_tread(seed):
    rng = np.random.default_rng(seed)
    side = MACRO_SIDE

    def field(size):
        samples = rng.standard_normal((size, size), dtype="f")
        return zoom(samples, side / size, mode="grid-wrap", grid_mode=True)

    def noise():
        a = np.zeros((side, side), "f")
        for size, gain in ((4, 1), (9, .58), (19, .32), (41, .18), (97, .09)):
            a += gain * field(size)
        return np.tanh((a - a.mean()) / (1.7 * a.std()))

    # Draw the original low octaves first so the locked seed keeps its landmarks.
    tint, luma, grain = noise(), noise(), noise()
    flecks = np.tanh(.65 * field(193) + .32 * field(389))
    macro = np.dstack((.5 + .39*tint + .020*flecks, .5 + .40*luma + .036*flecks,
                       .5 + .26*grain - .09*luma - .042*flecks, np.ones_like(tint)))

    # Four pitches along V, U across the track. Distances in mip-0 texels.
    # Keep the centre joint, split outer lugs and staggered shoulder pads.
    y, x = np.indices((side, side), dtype="f") + .5
    x = abs(x - side/2)
    pitch = side // 4
    rib = abs((y - .43*x + pitch/2) % pitch - pitch/2) - 50
    lug = np.maximum.reduce((rib, x - 368, 20 - x, 12 - abs(x - 224)))
    pad = np.maximum(abs(x - 432) - 42, abs((y + 44) % pitch - pitch/2) - 72)
    grit = np.tanh(.72*field(151) + .42*field(367))
    distance = np.minimum(lug, pad) + 1.25*grit
    ramp = np.clip(.5 - distance/14, 0, 1)
    stamp = ramp*ramp*(3 - 2*ramp)
    # Compacted faces are smoother than the broken soil between them.
    h = stamp * (.99 + .01*grit) + (1 - stamp) * (.02 + .02*grit)
    dx, dy = [np.roll(h, -1, k) - np.roll(h, 1, k) for k in (1, 0)]
    n = unit(np.dstack((-8*dx, 8*dy, np.ones_like(h))))
    while True:
        # Alpha is a signed roughness offset about .5. Fade the sheen towards
        # neutral as opposing lug normals cancel within the mip footprint.
        coherence = np.linalg.norm(n, axis=2)
        delta = .5 - .32*h*coherence
        yield quant(macro), quant(np.dstack((.5 + .5*unit(n)[..., :2], h, delta)))
        if len(h) == 1:
            break
        macro, n = bc.reduce(macro), bc.reduce(n)
        h = bc.reduce(h[..., None])[..., 0]


def bc5(pixels):
    # The Rust validator bounds the entire rectangle spanned by the four
    # endpoints, even if no selector pair reaches a corner of that rectangle.
    xy = pixels.astype("f") - 127.5
    radius = np.linalg.norm(abs(xy).max(1), axis=1)
    scale = np.where(radius > 127.5, 126.75 / np.maximum(1, radius), 1)
    safe = np.rint(xy * scale[:, None, None] + 127.5)
    return np.stack([bc.bc4(safe[..., k]) for k in (0, 1)], axis=1).astype("<u8")


def pack_mode6(ends, idx):
    # Each endpoint has a shared parity bit. The anchor omits its high bit.
    reverse = idx[:, 0] >= 8
    ends = ends.astype("<u8")
    ends[reverse] = ends[reverse, ::-1]
    idx = idx.astype("<u8")
    idx[reverse] = 15 - idx[reverse]
    lo = np.full(len(ends), 64, "<u8")
    for ch in range(4):
        for i in range(2):
            lo |= (ends[:, i, ch] >> 1) << (7 + 14*ch + 7*i)
    lo |= (ends[:, 0, 0] & 1) << 63
    hi = (idx << np.arange(0, 64, 4, dtype="<u8")).sum(1)
    hi += idx[:, 0] + (ends[:, 1, 0] & 1)
    return np.stack((lo, hi), 1).astype("<u8")


def bc7(pixels, opaque=False, albedo=False):
    """Weighted RGBA principal axis, least-squares refit, then test P0/P1 pairs."""
    p = pixels.astype("f")
    scale = np.array([1, 1, 1, 1.55 if albedo else 1], "f")
    mean = p.mean(1, keepdims=True)
    d = (p - mean) * scale
    axis = d[np.arange(len(p)), np.argmax((d*d).sum(2), axis=1)]
    cov = np.einsum("nic,nid->ncd", d, d)
    for _ in range(5):
        axis = unit(np.einsum("ncd,nd->nc", cov, axis))
    proj = np.einsum("nic,nc->ni", d, axis)
    span = np.stack((proj.min(1), proj.max(1)), 1)
    ends = mean + span[..., None] * axis[:, None] / scale

    def selectors(e):
        v = (e[:, 1] - e[:, 0]) * scale**2
        denom = np.maximum(1, ((e[:, 1] - e[:, 0])*v).sum(1))
        t = np.einsum("nic,nc->ni", p - e[:, :1], v) / denom[:, None]
        return np.rint(15*t).clip(0, 15).astype("i")

    for _ in range(2):
        w = W[selectors(ends)].astype("f") / 64
        avg = w.mean(1, keepdims=True)
        w -= avg
        slope = np.einsum("ni,nic->nc", w, p - mean) / np.maximum(1e-6, (w*w).sum(1, keepdims=True))
        a = mean[:, 0] - avg * slope
        ends = np.stack((a, a + slope), 1).clip(0, 255)

    if albedo:
        ends[..., :3] = ends[..., :3].clip(10, 248)
    if opaque:
        ends[..., 3] = 255
    best = np.full(len(p), np.inf)
    out = np.empty((len(p), 2), "<u8")
    for parity in ([(1, 1)] if opaque else [(0, 0), (0, 1), (1, 0), (1, 1)]):
        bits = np.array(parity, "f")[None, :, None]
        e = 2 * np.rint((ends - bits) * .5).clip(0, 127) + bits
        idx = selectors(e)
        # Score the actual rounded interpolation, including both P-bits.
        rec = e[:, :1] + np.floor((W[idx][..., None] * (e[:, 1:] - e[:, :1]) + 32) / 64)
        diff = (rec - p) * scale
        error = np.einsum("nic,nic->n", diff, diff)
        take = error < best
        out[take] = pack_mode6(e[take], idx[take])
        best[take] = error[take]
    return out


def compress(image, fmt, opaque=False, *, periodic=False):
    n, _, channels = image.shape
    if n < 4:
        # Give all four texels of a 2x2 tile equal weight in the final block.
        # Non-terrain atlas callers retain their existing edge padding.
        mode = "wrap" if periodic else "edge"
        image = np.pad(image, ((0, 4-n), (0, 4-n), (0, 0)), mode=mode)
    tiles = image.reshape(-1, 4, max(1, n//4), 4, channels).transpose(0, 2, 1, 3, 4)
    pixels = tiles.reshape(-1, 16, channels)
    result = bytearray()
    for start in range(0, len(pixels), 8192):
        p = pixels[start:start+8192]
        blocks = bc5(p) if fmt == 141 else bc7(p, opaque, fmt == 146)
        result.extend(blocks.tobytes())
    return bytes(result)


def decode(raw, side, fmt):
    blocks = np.frombuffer(raw, "<u8").reshape(-1, 2)
    if fmt == 141:
        pixels = bc.decode(blocks, True)[..., :2]
    else:
        lo, hi = blocks.T
        if np.any(lo & 127 != 64):
            raise ValueError("Expected BC7 mode 6")
        idx = hi[:, None] >> np.arange(0, 64, 4, dtype="<u8") & 15
        idx[:, 0] = hi >> 1 & 7
        w = W[idx][..., None]
        pairs = (lo[:, None] >> np.arange(7, 63, 7, dtype="<u8") & 127).astype("i")
        a = 2*pairs[:, ::2] + (lo >> 63).astype("i")[:, None]
        b = 2*pairs[:, 1::2] + (hi & 1).astype("i")[:, None]
        pixels = ((a[:, None]*(64-w) + b[:, None]*w + 32) >> 6).astype("u1")
    n = max(4, side)
    grid = pixels.reshape(n//4, n//4, 4, 4, -1).transpose(0, 2, 1, 3, 4)
    return grid.reshape(n, n, -1)[:side, :side]


def ktx(profile, levels):
    fmt, side, layers = profile
    count = side.bit_length()
    if len(levels) != count:
        raise ValueError("Incomplete chain")
    # bc.rs requires one 44-byte BC7 DFD or a 60-byte two-sample BC5 DFD.
    dfd = bc._expected_dfd(fmt, fmt == 141)
    offset = 80 + 24*count
    header = bc.MAGIC + struct.pack("<13I2Q", fmt, 1, side, side, 0, layers, 1, count,
                                    2, offset, len(dfd), 0, 0, 0, 0)
    compressor = zstd.ZstdCompressor(level=12, write_checksum=True, write_content_size=True)
    data = bytearray(dfd)
    index = []
    for m in reversed(range(count)):
        raw = levels[m]
        if len(raw) != layers * max(4, side >> m)**2:
            raise ValueError(f"Incorrect mip {m} extent")
        frame = compressor.compress(raw)
        index.append(struct.pack("<QQQ", offset + len(data), len(frame), len(raw)))
        data.extend(frame)
    return header + b"".join(reversed(index)) + data


def package(blobs):
    header = HEADER.pack(*TPBR_PREFIX, *map(len, blobs), 0)
    body = header + b"".join(blobs)
    return body + hashlib.sha256(body).digest()


def unpack(data):
    fields = HEADER.unpack_from(data)
    if fields[:6] != TPBR_PREFIX or fields[-1] != 0:
        raise ValueError("Invalid TPBR header")
    lengths = fields[6:10]
    if len(data) != 80 + sum(lengths) or hashlib.sha256(data[:-32]).digest() != data[-32:]:
        raise ValueError("Invalid TPBR length or SHA-256")
    at = HEADER.size
    blobs = []
    for size in lengths:
        blobs.append(data[at:at+size])
        at += size
    return blobs


def psnr(a, b):
    mse = np.mean((a.astype("f") - b)**2, dtype="d")
    return 10*np.log10(255**2 / mse) if mse else float("inf")


def seam_ratio(p):
    """Compare like boundaries. Every wrap crosses independently fitted BC blocks."""
    p = p.astype("f")
    ratios = []
    for axis in (0, 1):
        rows = np.moveaxis(p, axis, 0)
        interior = abs(rows[4::4] - rows[3:-1:4]).mean()
        ratios.append(abs(rows[0] - rows[-1]).mean() / max(.05, interior))
    return max(ratios)


def measure(layer, originals, decoded):
    a, n, s = decoded
    name = layer["name"]
    rgb = a[..., :3].astype("f")
    luma = (linear(rgb / 255) * LUMA).sum(2)
    y = luma.mean(dtype="d")
    dark, light = np.percentile(luma, (5, 95))
    h = a[..., 3]
    lo, hi = np.percentile(h, (5, 95))
    seam = max(map(seam_ratio, (a[..., :3], h, n, s)))
    # Fine, nearly uniform sand has a much narrower distribution than rock.
    min_span = .05 if name == "dry_sand" else .45
    if (abs(y - GRADES[name].reflectance) > .003 or light - dark < min_span*y
            or rgb.min() == 0 or rgb.max() == 255 or hi - lo < 75 or seam > 2.2):
        raise ValueError(f"{name} out of spec: Y={y} ({dark}..{light}) H={lo}..{hi} wrap={seam}")
    if name == "meadow_turf":
        r, g, b = rgb.mean((0, 1), dtype="d")
        if not b < r < g or np.any(rgb.min(2) < .45 * rgb.max(2)):
            raise ValueError(f"Out-of-palette meadow turf: mean sRGB={r}, {g}, {b}")
    scores = [psnr(src, result) for src, result in zip(originals, decoded)]
    return (f"| {layer['index']:02} {layer['name']} | {layer['id']} | {y:.5f} | "
            f"{dark:.4f}–{light:.4f} | "
            f"{s[..., 0].mean()/255:.4f} | {h.min()}–{h.max()} | {lo:.0f}–{hi:.0f} | "
            f"{scores[0]:.2f} | {psnr(originals[0][..., 3], h):.2f} | "
            f"{scores[1]:.2f} | {scores[2]:.2f} | {seam:.2f} |")


def normal_rgb(n):
    xy = n[..., :2].astype("f") / 127.5 - 1
    z = np.sqrt(np.maximum(0, 1 - (xy*xy).sum(2)))
    return np.dstack((n[..., :2], quant(.5 + .5*z)))


class Sheet:
    """Preview actual block reconstruction. All materials share one light."""
    def __init__(self):
        self.image = Image.new("RGB", (3520, 2950), "#141a20")
        self.draw = ImageDraw.Draw(self.image)
        self.label(42, 24, "TERRAIN   /   01      SCANNED SURFACES", 52)
        self.label(2330, 42, "TPBR v1     /     BC7 + BC5     /     MIP 00", 30, "#82c9bf")
        for x in (42, 1786):
            for j, title in enumerate(("ALBEDO", "NORMAL  +Y", "HEIGHT", "ROUGH / AO / WET", "2 × 2   LIT")):
                self.label(x + 340*j, 115, title, 26, "#9faeba")

    def label(self, x, y, text, size, fill="#ecf1f3"):
        try:
            font = ImageFont.truetype("arialbd.ttf", size)
        except OSError:
            font = ImageFont.load_default(size=size)
        self.draw.text((x, y), text, font=font, fill=fill)

    def tile(self, x, y, array, repeat=False):
        side = 164 if repeat else 328
        view = Image.fromarray(array).convert("RGB").resize((side, side), Image.Resampling.LANCZOS)
        for i in range(1 + repeat):
            for j in range(1 + repeat):
                self.image.paste(view, (x + side*i, y + side*j))

    def terrain(self, layer, maps):
        a, n, s = maps
        i = layer["index"]
        x, y = 42 + (i % 2)*1744, 168 + (i//2)*398
        self.label(x, y, f"{i:02}    {layer['name'].replace('_', ' ').upper()}", 31)
        self.label(x+1050, y, f"{layer['provider']}   /   {layer['id']}", 28, "#82c9bf")
        normal = normal_rgb(n)
        light = ((normal.astype("f")/127.5-1) * [-.58, .38, .72]).sum(2)
        lit = linear(a[..., :3]/255) * ((.42 + np.maximum(light, 0)) * (.5 + s[..., 1]/510))[..., None]
        for j, tile in enumerate((a[..., :3], normal, a[..., 3], s[..., :3], quant(srgb(lit)))):
            self.tile(x + 340*j, y + 44, tile, j == 4)

    def extras(self, macro, tread):
        for j, (name, view) in enumerate((
                ("MACRO  RGB", macro[..., :3]), ("WARM / COOL", macro[..., 0]),
                ("LUMA", macro[..., 1]), ("ROUGH OFFSET", macro[..., 2]), ("2 × 2   MACRO", macro[..., :3]),
                ("CHEVRON  +Y", normal_rgb(tread)), ("STAMP HEIGHT", tread[..., 2]),
                ("ROUGH DELTA", tread[..., 3]), ("2 × 2   NORMAL", normal_rgb(tread)),
                ("2 × 2   HEIGHT", tread[..., 2]))):
            x = 42 + 340*j + (44 if j >= 5 else 0)
            self.label(x, 2555, name, 26, "#82c9bf")
            self.tile(x, 2598, view, j in (4, 8, 9))


def report(directory, sheet, rows, pack, extra_scores):
    directory.mkdir(parents=True, exist_ok=True)
    png = directory / "terrain_12layer_swatches.png"
    sheet.image.save(png)
    subprocess.run([sys.executable, str(ROOT / "scripts/image-preview.py"), str(png)], check=True)
    summary = f"""# Phase 15 terrain visuals

The pack contains {len(pack):,} bytes. Its complete SHA-256 is `{hashlib.sha256(pack).hexdigest()}`.
The embedded SHA-256 over the header and payload is `{pack[-32:].hex()}`.

[Swatch preview]({png.with_suffix('.preview.jpg').name}) · [Full sheet]({png.name})

The table measures mip 0 after decoding. Y is mean linear Rec.709 reflectance.
R is mean perceptual roughness. H is 8-bit height. PSNR uses a 255 peak and the calibrated
uncompressed maps. The last column compares the worst mean wrap step with interior BC block boundaries.

| Layer | Scan | Y | Y p05–95 | R | H range | H p05–95 | BC7 RGBA dB | H dB | BC5 XY dB | BC7 surface dB | Wrap |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
{chr(10).join(rows)}

The two authored {MACRO_SIDE}² tiles score {extra_scores[0]:.2f} dB for macro variation and
{extra_scores[1]:.2f} dB for the chevron stamp in BC7 RGBA.

[ambientCG](https://docs.ambientcg.com/license/) supplies the capitalized IDs.
[Poly Haven](https://polyhaven.com/license) supplies sparse_grass and asphalt_04.
All sources are CC0-1.0. The lockfile records each URL, SHA-256 and base calibration.
The packer's GRADES table sets exposure, contrast and relief before the authored material pass.
The selections replace procedural or mismatched suggestions with soil, turf, pine litter,
sand, crushed gravel, cracked asphalt, layered stone, wet clay and construction debris.
Rock041 uses periodic vertical resampling from 1024×512. The 2×2 views use diffuse
lighting for inspection. In-engine lighting and blending are outside this asset pass.

Rebuild with the asset tools venv and `python -B scripts/world_pbr_pack.py --offline`.
Pass `--report-dir` to regenerate the sheet and report. The KTX2 arrays use the engine's
44-byte BC7 and 60-byte two-channel BC5 descriptors. All levels have checksummed Zstd frames.
"""
    (directory / "ASTRA_PHASE15_VISUALS_REPORT.md").write_text(summary, encoding="utf-8")


def build(cache, offline, report_dir, verify=False):
    lock = json.loads(LOCK.read_text(encoding="utf-8"))
    layers = lock["layers"]
    if lock["version"] != 1 or [(l["index"], l["name"]) for l in layers] != list(enumerate(NAMES)):
        raise ValueError("Unexpected terrain layer order")
    levels = [[bytearray() for _ in range(side.bit_length())] for _, side, _ in PROFILES]
    sheet = Sheet() if report_dir else None
    rows = []
    for layer in layers:
        maps = load_maps(layer, cache, offline)
        calibrated = calibrate(maps, layer["calibration"], layer["name"])
        calibrated = synthesize(layer["name"], calibrated)
        for m, images in enumerate(terrain_mips(*calibrated)):
            decoded = []
            for j, image in enumerate(images):
                fmt = PROFILES[j][0]
                raw = compress(image, fmt, opaque=j == 2, periodic=True)
                levels[j][m].extend(raw)
                if m == 0:
                    decoded.append(decode(raw, len(image), fmt))
            if m == 0:
                rows.append(measure(layer, images, decoded))
                print(rows[-1], flush=True)
                if sheet:
                    sheet.terrain(layer, decoded)

    extra_scores = []
    for m, images in enumerate(macro_tread(lock["macro_seed"])):
        decoded = []
        for j, image in enumerate(images):
            raw = compress(image, 145, opaque=j == 0, periodic=True)
            levels[3][m].extend(raw)
            if m == 0:
                decoded.append(decode(raw, len(image), 145))
                extra_scores.append(psnr(image, decoded[-1]))
        if m == 0:
            if max(map(seam_ratio, decoded)) > 2.2:
                raise ValueError("Macro or chevron wrap exceeds interior BC7 boundaries")
            if sheet:
                sheet.extras(*decoded)

    pack = package([ktx(p, chain) for p, chain in zip(PROFILES, levels)])
    unpack(pack)
    if verify:
        if pack != OUTPUT.read_bytes():
            raise ValueError("Published TPBR differs from the locked source rebuild")
        print("Verified byte-identical TPBR rebuild")
    else:
        OUTPUT.parent.mkdir(parents=True, exist_ok=True)
        tmp = OUTPUT.with_suffix(".tmp.vpak")
        tmp.write_bytes(pack)
        tmp.replace(OUTPUT)
    print(f"{OUTPUT}  {len(pack)} bytes  sha256={hashlib.sha256(pack).hexdigest()}", flush=True)
    if report_dir:
        report(report_dir, sheet, rows, pack, extra_scores)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, default=CACHE)
    parser.add_argument("--offline", action="store_true", help="Require all locked inputs in cache")
    parser.add_argument("--verify", action="store_true", help="Rebuild in memory and compare to the published pack")
    parser.add_argument("--report-dir", type=Path)
    args = parser.parse_args()
    build(args.cache, args.offline or args.verify, args.report_dir, args.verify)
