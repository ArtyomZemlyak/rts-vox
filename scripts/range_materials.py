"""Bake eight local material layers for the proving ground, using the TPBR codec.

Run with the same cache as range_rocks.py. The optional DeepBump estimates
are stored with their source colours. No model or network needed at bake time.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path

import numpy as np
from PIL import Image

if __package__:
    from . import range_sources, terrain_relief_v6 as relief, world_files, world_pbr_pack as codec
else:
    import range_sources
    import terrain_relief_v6 as relief
    import world_files
    import world_pbr_pack as codec

DEST = codec.ROOT / 'data/asset-studio/world'
SOURCES = DEST / 'range-sources'
SCANS = ('aerial_grass_rock', 'rocky_terrain', 'cliff_side', 'marble_cliff_02',
         'withered_grass', 'dry_river_pebbles')
CHANNELS = ('color', 'normal', 'surface')
# Same layer order as gas_draw.wgsl. The TPBR on disk remains unmodified.
# Mean linear reflectance, colour balance, saturation, roughness, normal gain.
GRADES = {
    'ochre-soil': (.180, (1.39, .93, .61), .49, .81, 1.05),
    'sandstone-beds': (.194, (1.28, .94, .71), .78, .76, 1.32),
    'aerial_grass_rock': (.145, (1.02, 1.03, .61), .54, .87, .92),
    'rocky_terrain': (.153, (1.23, .95, .72), .79, .79, .90),
    'cliff_side': (.14, (1.22, .92, .72), .52, .83, 1.12),
    'marble_cliff_02': (.125, (1.21, .93, .74), .60, .79, 1.12),
    'withered_grass': (.176, (1.24, 1.04, .63), .61, .87, .87),
    'dry_river_pebbles': (.134, (1.23, .95, .72), .76, .78, 1.08),
}
SIDE = 1024


def read(path, mode='RGB', digest=None):
    if digest and sha256(path.read_bytes()).hexdigest() != digest:
        raise ValueError(f'Unexpected source: {path.name}')
    with Image.open(path) as im:
        if im.width != im.height:
            raise ValueError(f'Non-square surface: {path.name}')
        return np.asarray(im.convert(mode).resize((SIDE, SIDE), Image.Resampling.LANCZOS), 'f')/255.


def close_edges(a, width=48):
    """Wrap the outside strips through a common transition for colour and normals."""
    # The cut lies midway through the overlap. Smoothstep gives zero slope
    # at either end. Resample back to the fixed TPBR resolution.
    for axis in (0, 1):
        m = np.moveaxis(a, axis, 0)
        t = np.linspace(0, 1, width, dtype='f')[:, None, None]
        w = t*t*(3 - 2*t)
        blend = m[-width:]*(1-w) + m[:width]*w
        m = np.concatenate((blend[width//2:], m[width:-width], blend[:width//2]))
        a = np.moveaxis(m, 0, axis)
    planes = [Image.fromarray(channel).resize((SIDE, SIDE), Image.Resampling.BICUBIC)
              for channel in np.moveaxis(a, 2, 0)]
    return np.stack(planes, axis=-1).clip(0, 1)


def author_maps(info):
    rgb = read(SOURCES/info['image'], digest=info['image_sha256'])
    normal = read(SOURCES/(info['id']+'-normal.png'), digest=info['normal_sha256'])
    channels = close_edges(np.dstack((rgb, normal)))
    # DeepBump produces OpenGL normals. Remove the mean tilt left by
    # residual illumination before integrating slopes in periodic space.
    n = 2*channels[..., 3:] - 1
    slopes = n[..., :2]/np.maximum(.35, n[..., 2:])
    slopes -= slopes.mean((0, 1), dtype='d').astype('f')
    normal = codec.unit(np.dstack((slopes, np.ones_like(slopes[..., 0]))))
    h = relief.integrate_gradients_fft(-slopes[..., 0], slopes[..., 1], 'periodic').astype('f')
    h -= codec.lowpass(h, 59)
    lo, hi = np.percentile(h, [1, 99])
    h = ((h - lo) / max(hi-lo, 1e-6)).clip(0, 1).astype('f')
    cavity = (codec.lowpass(h, 9) - h).clip(0, .48)
    ao = 1 - .84*cavity
    rough = .80 + .32*cavity - .16*(h-.5)
    return channels[..., :3], normal*.5+.5, h, rough, ao


def materials(cache):
    sources = json.loads((SOURCES/'sources.json').read_bytes())['materials']
    if tuple(x['id'] for x in sources) + SCANS != tuple(GRADES):
        raise ValueError('Material layer ordering changed')
    for item in sources:
        yield item['id'], author_maps(item)
    range_sources.verify(cache, SCANS)
    for name in SCANS:
        planes = [read(cache/f'{name}_{channel}_1k.jpg', 'RGB' if i < 2 else 'L')
                  for i, channel in enumerate(('diff', 'nor_gl', 'disp', 'rough', 'ao'))]
        if name in ('cliff_side', 'marble_cliff_02'):
            # Feather the same physical seam in every PBR channel. The JPEG
            # borders of the original normal maps leave a visible discontinuity.
            wrap = close_edges(np.dstack(planes), 28)
        elif name in ('withered_grass', 'dry_river_pebbles'):
            wrap = np.dstack(planes)
        else:
            yield name, planes
            continue
        # The scanner frame can be tilted against the scanned surface.
        # Use the runtime slope for both ground and exposed walls.
        normals = 2*wrap[..., 3:6]-1
        normals[..., :2] -= normals[..., :2].mean((0, 1), dtype='d').astype('f')
        planes = [wrap[..., :3], codec.unit(normals)*.5+.5, wrap[..., 6],
                      wrap[..., 7], wrap[..., 8]]
        yield name, planes


def evaluate(name, original, decoded):
    albedo, n, surface = decoded
    y = (codec.linear(albedo[..., :3].astype('f')/255) @ codec.LUMA).mean()
    seams = [codec.seam_ratio(p) for p in (albedo[..., :3], albedo[..., 3], n, surface)]
    psnr = [codec.psnr(a, b) for a,b in zip(original, decoded)]
    height = np.ptp(np.percentile(albedo[..., 3], [5,95]))
    tilt = np.abs(n.mean((0,1), dtype='d')/127.5 - 1)
    print(f'{name} Y={y:.3f} seam={max(seams):.2f} H90={height:.0f} '
          f'normal bias={tilt.max():.4f} PSNR={np.round(psnr, 1)}', flush=True)
    if (not np.isfinite(y) or abs(y-GRADES[name][0]) > .006 or max(seams) > 2.2
            or height < 68 or min(psnr) < 22 or tilt.max() > .025):
        raise ValueError(f'Material verification failed: {name}, seam {seams}')
    return dict(reflectance=float(y), seam_ratio=[float(v) for v in seams],
                height_p95_p05=float(height), normal_bias=[float(v) for v in tilt],
                psnr_db=[float(v) if np.isfinite(v) else None for v in psnr])


def calibrate(name, maps):
    y, tint, chroma, rough, gain = GRADES[name]
    calibrated = codec.calibrate(maps, dict(
        reflectance=y, tint=tint, saturation=chroma, roughness=rough,
        normal_gain=gain, flatten=.22, height_percentiles=(1.,99.)))
    # Re-normalisation after gain is nonlinear. On straw with strongly
    # skewed relief this reintroduces an approximately 3% mean tilt.
    # Remove it in unit-vector space before computing any mip moments.
    albedo, n, surface = calibrated
    for _ in range(3):
        slope = n[..., :2].mean((0, 1), dtype='d').astype('f')
        if np.abs(slope).max() < .012:
            break
        n[..., :2] -= slope
        n = codec.unit(n)
    calibrated = albedo, n, surface
    if not all(np.isfinite(a).all() for a in calibrated):
        raise ValueError(f'Nonfinite map: {name}')
    return calibrated


def encode_layer(name, maps):
    # Candidate intake and the eight-layer bake must agree at every mip.
    calibrated = calibrate(name, maps)
    chains = [[] for _ in CHANNELS]
    for mip, images in enumerate(codec.terrain_mips(*calibrated)):
        decoded = []
        for slot, pixels in enumerate(images):
            fmt = codec.PROFILES[slot][0]
            block = codec.compress(pixels, fmt, opaque=slot==2, periodic=True)
            chains[slot].append(block)
            if mip == 0:
                decoded.append(codec.decode(block, SIDE, fmt))
        if mip == 0:
            rating = evaluate(name, images, decoded)
    return chains, rating


def bake(cache):
    chains = [[bytearray() for _ in range(SIDE.bit_length())] for _ in CHANNELS]
    for name, maps in materials(cache):
        layer, _ = encode_layer(name, maps)
        for channel, levels in zip(chains, layer, strict=True):
            for dst, src in zip(channel, levels, strict=True):
                dst.extend(src)
    return {DEST/f'range-earth-{key}.ktx2':
            codec.ktx((codec.PROFILES[i][0], SIDE, len(GRADES)), chains[i])
            for i, key in enumerate(CHANNELS)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('cache', type=Path)
    parser.add_argument('--verify', action='store_true')
    args = parser.parse_args()
    world_files.finish(bake(args.cache).items(), verify=args.verify)


if __name__ == '__main__':
    main()
