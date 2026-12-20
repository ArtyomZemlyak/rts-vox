"""Offline terrain authoring. Array axes are (z, x), slopes are (dx, dz) per pixel."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFont, __version__ as pillow_version
import scipy
from scipy import fft, ndimage as ndi, signal

DRY = {0: (139, 112, 82), 6: (113, 127, 141), 7: (83, 128, 79),
       8: (242, 122, 42), 10: (225, 199, 144)}
MASKS = ("wear", "deposit", "flow", "openness")
WATER_BUDGET = 262144  # data/range-water.ron max_cells


def _field(a, shape=None):
    a = np.asarray(a, dtype=np.float64)
    if a.ndim != 2 or min(a.shape) < 2 or (shape is not None and a.shape != shape):
        raise ValueError("expected registered 2D fields, at least 2 by 2")
    if not np.isfinite(a).all():
        raise ValueError("nonfinite samples")
    return a


def _smoothstep(a):
    t = np.clip(a, 0, 1)
    return t*t*(3 - 2*t)


def dequantise_projected(code, iters=12, sigma=2.0):
    """Iterate in units of one original quantisation interval."""
    c = _field(code)
    lo, hi = c - .5, c + .5
    h = c.copy()
    for _ in range(iters):
        h = np.clip(ndi.gaussian_filter(h, sigma), lo, hi)
    return h


def _corr(a, b):
    a = a - a.mean()
    b = b - b.mean()
    scale = math.sqrt(np.mean(a*a) * np.mean(b*b))
    return float(np.clip(np.mean(a*b) / scale, -1, 1)) if scale > 1e-20 else 0.


def _smooth_slopes(p, q, sigma):
    # The derivative normal to each reflecting boundary is odd.
    def odd_blur(a, axis):
        r = int(4*sigma + .5)
        widths = [(0, 0), (0, 0)]
        widths[axis] = (r, r)
        a = np.pad(a, widths, mode="symmetric")
        indices = np.arange(-r, a.shape[axis]-r)
        sign = 1 - 2*((indices // (a.shape[axis]-2*r)) % 2)
        a *= sign[:, None] if axis == 0 else sign
        return ndi.gaussian_filter(a, sigma).take(np.arange(r, len(indices)-r), axis)
    return odd_blur(p, 1), odd_blur(q, 0)


def normal_slopes_calibrated(normal_rgb, ref_depth, max_slope=4.0):
    """Decode front-facing RGB normals. Return p, q and signed pre-correction metrics."""
    d = _field(ref_depth)
    rgb = np.asarray(normal_rgb)
    if rgb.shape != d.shape + (3,) or not np.isfinite(rgb).all() or max_slope <= 0:
        raise ValueError("expected finite registered RGB normals and positive slope bound")
    limit = 255 if rgb.dtype.kind in "ui" or rgb.max() > 1 else 1
    if rgb.min() < 0 or rgb.max() > limit:
        raise ValueError("normal RGB must be in [0,1] or [0,255]")
    x, y, z = np.moveaxis(rgb.astype(float) * (2/limit) - 1, -1, 0)
    front = float(np.mean(z > 0))
    p, q = (np.clip(-a / np.maximum(z, .05), -max_slope, max_slope) for a in (x, y))
    sigma = min(6., min(d.shape)/16)
    dy, dx = np.gradient(ndi.gaussian_filter(d, sigma))
    px, qy = _smooth_slopes(p, q, sigma)
    # A constant RGB 128 channel decodes slightly off zero. Odd reflection
    # alone would manufacture apparent slope variation at both edges.
    cx = _corr(px, dx) if np.ptp(p) > 1e-12 else 0.
    cy = _corr(qy, dy) if np.ptp(q) > 1e-12 else 0.
    sx, sy = (-1 if c < 0 else 1 for c in (cx, cy))
    # A simultaneous XY reversal is indistinguishable from reversing the relief.
    inverted = front < .95 or (sx == sy == -1)
    confidence = 0. if inverted else min(abs(cx), abs(cy))
    return sx*p, sy*q, dict(corr_x=cx, corr_y=cy, sign_x=sx, sign_y=sy,
                           front_fraction=front, inverted=inverted, confidence=confidence,
                           low_confidence=confidence < .25)


def calibrate_transfer_monotone(u, p, q, bins=48, sigma=10.0):
    """Return f(u) in the original depth range, and evidence before slope repair."""
    u = _field(u)
    p, q = _field(p, u.shape), _field(q, u.shape)
    if bins < 1 or sigma < 0:
        raise ValueError("invalid transfer parameters")
    edges = np.unique(np.quantile(u, np.linspace(0, 1, bins+1)))
    if edges.size == 1:
        return u.copy(), dict(positive_bands=0., bands=0, knots=edges.tolist(), values=edges.tolist())
    ids = np.searchsorted(edges[1:-1], u).ravel()
    dy, dx = np.gradient(ndi.gaussian_filter(u, sigma))
    sp, sq = _smooth_slopes(p, q, sigma)
    def sums(values):
        return np.bincount(ids, values.ravel(), minlength=len(edges)-1)
    energy = sums(dx*dx + dy*dy)
    rate = sums(dx*sp + dy*sq) / np.maximum(energy, 1e-20)
    good = rate > 0
    floor = .05 * np.median(rate[good]) if good.any() else 1.
    rate = ndi.convolve1d(np.maximum(rate, floor), [.25, .5, .25], mode="nearest")
    values = np.r_[0., np.cumsum(rate * np.diff(edges))]
    values = edges[0] + np.ptp(edges) * values / values[-1]
    return np.interp(u, edges, values), dict(positive_bands=float(good.mean()),
        bands=len(rate), knots=edges.tolist(), values=values.tolist())


def integrate_gradients_fft(p, q, boundary="mirror"):
    """Frankot–Chellappa projection, zero mean, gradients in original pixel units."""
    p = _field(p)
    q = _field(q, p.shape)
    h, w = p.shape
    if boundary not in ("mirror", "periodic"):
        raise ValueError("boundary must be mirror or periodic")
    if boundary == "mirror":
        def reflect(a, odd):
            for axis in (1, 0):
                b = np.flip(a, axis)
                a = np.concatenate((a, -b if axis == odd else b), axis=axis)
            return a
        p, q = reflect(p, 1), reflect(q, 0)
    period = p.shape
    # Resample the *closed* reflection, never pad an open edge with zeros.
    # Preserve the physical period (in original pixels) in the wavenumbers.
    work = tuple(1 << (n-1).bit_length() for n in period) if boundary == "mirror" else period
    def resize(a, size):
        for axis, n in enumerate(size):
            if a.shape[axis] != n:
                a = signal.resample(a, n, axis=axis)
        return a
    ky = 2*np.pi*fft.fftfreq(work[0], period[0]/work[0])[:, None]
    kx = 2*np.pi*fft.rfftfreq(work[1], period[1]/work[1])[None, :]
    spectrum = fft.rfft2(resize(p, work)) * kx
    spectrum += fft.rfft2(resize(q, work)) * ky
    denom = kx*kx + ky*ky
    denom[0, 0] = 1
    spectrum *= -1j / denom
    field = resize(fft.irfft2(spectrum, s=work), period)[:h, :w]
    return field - field.mean()


def fuse_depth_and_normals(depth, normal_rgb, sigma=24.0, min_corr=0.25, min_pos_bands=0.6):
    """Return fused height and diagnostics. Rejection preserves depth exactly."""
    d = _field(depth)
    if sigma <= 0 or not 0 <= min_corr <= 1 or not 0 <= min_pos_bands <= 1:
        raise ValueError("invalid fusion thresholds")
    p, q, info = normal_slopes_calibrated(normal_rgb, d)
    info.update(fallback=True, amplitude=0., mid_band_corr=0., positive_bands=0.)
    if info["inverted"] or info["confidence"] <= 0 or info["confidence"] < min_corr:
        info["reason"] = "inverted" if info["inverted"] else "axis confidence"
        return d.copy(), info
    mapped, curve = calibrate_transfer_monotone(d, p, q)
    info.update(curve)
    if info["positive_bands"] < min_pos_bands:
        info["reason"] = "transfer"
        return d.copy(), info
    z = integrate_gradients_fft(p, q)
    def bands(a):
        low = ndi.gaussian_filter(a, sigma)
        return low, low - ndi.gaussian_filter(a, 4*sigma)
    base, bm = bands(mapped)
    smooth, bz = bands(z)
    amplitude = float(np.mean(bz*bm) / max(np.mean(bz*bz), 1e-20))
    info.update(amplitude=amplitude, mid_band_corr=_corr(bz, bm))
    if amplitude <= 0 or info["mid_band_corr"] < min_corr:
        info["reason"] = "mid band"
        return d.copy(), info
    info.update(fallback=False, reason="accepted")
    return base + amplitude*(z - smooth), info


def _protection(mask, shape):
    if mask is None:
        return np.ones(shape)
    mask = _field(mask, shape) > 0
    if not mask.any():
        return np.ones(shape)
    # Reserve the full bilinear footprint before starting the feather.
    return _smoothstep((ndi.distance_transform_edt(~mask) - math.sqrt(2))/5)


def local_trust_blend(base_height, candidate_height, protected_mask=None,
                      mismatch_lo=2.0, mismatch_hi=4.0):
    """Gate a registered residual in world cells by worst local low-pass mismatch."""
    base = _field(base_height)
    delta = _field(candidate_height, base.shape) - base
    if not 0 <= mismatch_lo < mismatch_hi:
        raise ValueError("invalid mismatch thresholds")
    mismatch = ndi.maximum_filter(np.abs(ndi.gaussian_filter(delta, 2)), size=7)
    trust = 1 - _smoothstep((mismatch - mismatch_lo)/(mismatch_hi - mismatch_lo))
    return base + delta * trust * _protection(protected_mask, base.shape)


def flow_accumulation(height):
    """D8 drainage. Strict descent, lower row-major index wins equal slopes."""
    h = _field(height)
    w = h.shape[1]
    core = h[1:-1, 1:-1]
    best = np.zeros_like(core)
    dest = np.zeros(h.shape, dtype=np.int64)
    offsets = dest[1:-1, 1:-1]
    for dz in (-1, 0, 1):
        for dx in (-1, 0, 1):
            if not (dx or dz):
                continue
            other = h[1+dz:h.shape[0]-1+dz, 1+dx:w-1+dx]
            slope = (core - other) / math.hypot(dx, dz)
            better = slope > best
            offsets[better] = dz*w + dx
            np.maximum(best, slope, out=best)
    acc = np.ones(h.size, dtype=np.int64)
    offsets = dest.ravel()
    # Stable descending sort preserves ascending idx on equal heights.
    for i in np.argsort(-h.ravel(), kind="stable"):
        if offsets[i]:
            acc[i + offsets[i]] += acc[i]
    return acc.reshape(h.shape)


def _environment(h, scale):
    flow = np.log(flow_accumulation(h)) / math.log(max(2, h.size*.02))
    closed = np.zeros_like(h)
    for radius, weight in ((3, .45), (12, .33), (48, .22)):
        bowl = ndi.gaussian_filter(h, radius) - h
        closed += weight * np.clip(bowl * (scale/radius), 0, 1)
    return dict(flow=np.minimum(flow, 1), openness=np.maximum(0, 1 - 1.6*closed))


def _droplets(h, count, rng, wear, deposit):
    """One synchronous batch. Heights and sediment are in horizontal pixel units."""
    bounds = np.array(h.shape)[:, None] - 1
    pos = rng.random((2, count)) * bounds
    direction = np.zeros_like(pos)
    load = np.zeros(count)
    speed = np.ones(count)
    for step in range(48):
        y, x = pos.astype(np.intp)
        v, u = pos - (y, x)
        a, b = h[y, x], h[y, x+1]
        c, d = h[y+1, x], h[y+1, x+1]
        dy = (1-u)*(c-a) + u*(d-b)
        dx = (1-v)*(b-a) + v*(d-c)
        direction = .22*direction - np.array([dy, dx])
        norm = np.hypot(*direction)
        direction /= np.maximum(norm, 1e-12)
        new = pos + direction
        valid = (norm > 1e-10) & np.all((new >= 0) & (new < bounds), axis=0)
        if not valid.any():
            break
        drop = (a + u*(b-a) + v*dy) - ndi.map_coordinates(h, new, order=1, mode="nearest")
        capacity = .65 * np.maximum(drop, 0) * speed * (.965**step)
        exchange = np.where(load < capacity, np.minimum(.2*(capacity-load), .25*drop),
                            -.4*(load-capacity))
        exchange[~valid] = 0
        for index, weight in (((y, x), (1-u)*(1-v)), ((y, x+1), u*(1-v)),
                              ((y+1, x), (1-u)*v), ((y+1, x+1), u*v)):
            amount = exchange*weight
            np.add.at(h, index, -amount)
            np.add.at(wear, index, np.maximum(amount, 0))
            np.add.at(deposit, index, np.maximum(-amount, 0))
        pos, direction = new[:, valid], direction[:, valid]
        load = (load + exchange)[valid]
        speed = np.sqrt(np.clip(speed**2 + 2*drop, .01, 9))[valid]
    # Sediment remaining when a path ends leaves this offline model.


def erode_offline_delta(height, vertical_ratio, seed=42, droplets=35000,
                        thermal_iters=16, talus_deg=38.0):
    """Return (normalised-height delta, four visual masks, mass diagnostics)."""
    height = _field(height)
    if not (math.isfinite(vertical_ratio) and vertical_ratio > 0 and
            0 <= talus_deg < 90 and droplets >= 0 and thermal_iters >= 0):
        raise ValueError("invalid erosion parameters")
    scale = vertical_ratio * height.shape[1]
    h = height * scale
    wear, deposit = np.zeros_like(h), np.zeros_like(h)
    rng = np.random.default_rng(seed)
    for start in range(0, droplets, 4096):
        _droplets(h, min(4096, droplets-start), rng, wear, deposit)
    talus = math.tan(math.radians(talus_deg))
    for _ in range(thermal_iters):
        # Jacobi flux over each undirected face once. Closed boundaries.
        change = np.zeros_like(h)
        for axis in (0, 1):
            diff = np.diff(h, axis=axis)
            flux = .12*np.sign(diff)*np.maximum(0, np.abs(diff) - talus)
            view = np.moveaxis(change, axis, 0)
            flux = np.moveaxis(flux, axis, 0)
            view[:-1] += flux
            view[1:] -= flux
        h += change
        wear += np.maximum(-change, 0)
        deposit += np.maximum(change, 0)

    def intensity(a):
        smoothed = ndi.gaussian_filter(a, 1.)
        high = np.quantile(smoothed, .995)
        return np.minimum(smoothed / max(high, 1e-15), 1)
    masks = dict(wear=intensity(wear), deposit=intensity(deposit), **_environment(h, 1.))
    delta = (h - height*scale) / scale
    return delta, masks, dict(total_mass_delta=float(delta.sum()), mass_unit="sum of height01",
                              removed=float(wear.sum()/scale), deposited=float(deposit.sum()/scale),
                              droplets=droplets, seed=seed, thermal_iters=thermal_iters,
                              talus_deg=talus_deg, vertical_ratio=vertical_ratio)


def _resize(a, n, discrete=False):
    """Pixel-centred linear interpolation with a Gaussian prefilter for reduction."""
    if a.shape == (n, n):
        return a
    if not discrete:
        sigmas = [.5*math.sqrt(max(0., (s/n)**2-1)) for s in a.shape]
        a = ndi.gaussian_filter(a, sigmas)
    return ndi.zoom(a, tuple(n/s for s in a.shape), order=0 if discrete else 1,
                    mode="nearest", grid_mode=True)


def _protected_grid(mask, n):
    # Conservative footprint for thin paths that nearest sampling could miss.
    size = tuple(max(1, math.ceil(s/n)*2-1) for s in mask.shape)
    return _resize(ndi.maximum_filter(mask, size=size), n, True)


def _sha(data):
    return hashlib.sha256(data).hexdigest()


def _array_hash(a):
    a = np.asarray(a)
    return _sha(f"{a.shape}:{a.dtype.str}:".encode() + a.tobytes())


def _json(obj):
    return (json.dumps(obj, sort_keys=True, indent=2, allow_nan=False) + "\n").encode()


def _validate_grid(samples, cell, ground, ceiling, subsoil, focus):
    if any(type(x) is not int for x in (samples, cell, ground, ceiling)):
        raise ValueError("grid parameters must be integers")
    side = samples*cell
    if not (8 <= samples <= 1414 and 2 <= cell <= 64 and 512 <= side <= 16384
            and 128 <= ceiling <= 4096 and 80 <= ground <= 272 and ground < ceiling
            and not (side % 16 or ceiling % 16 or ground % 16) and subsoil in ("soil", "rock")):
        raise ValueError("grid outside Asset Studio v2 limits")
    if focus is None:
        focus = [side//2]*2
    if len(focus) != 2 or any(type(i) is not int or not 32 <= i <= side-33 for i in focus):
        raise ValueError("focus outside map")
    return list(focus)


def _materials(a):
    a = np.asarray(a)
    if a.ndim != 2 or a.dtype.kind not in "iu" or not np.isin(a, list(DRY)).all():
        raise ValueError("dry material IDs must be integers in {0,6,7,8,10}")
    return a.astype(np.uint8)


def _elevation(h, low, high):
    if not (type(low) is type(high) is int and -(2**31) <= low < high < 2**31):
        raise ValueError("expected ordered integer elevation limits")
    u16 = np.floor(np.clip(h, 0, 1)*65535 + .5).astype(np.int64)
    return low + (u16*(high-low) + 32767)//65535


def export_water_blocks(elevation_cells, water_mask, water_level_cells, *,
                        max_budget=WATER_BUDGET, max_blocks=384):
    """Pack a world-cell mask into half-open RangeLayout cuboids in XYZ order.

    Elevations are integer first-free Y, after interpolation and solid grading.
    A missing submerged neighbour is an open spill, even inside a mask hole.
    """
    ground, mask = np.asarray(elevation_cells), np.asarray(water_mask)
    if (ground.ndim != 2 or not ground.size or ground.dtype.kind not in "iu"
            or ground.min() < 0 or ground.max() > 4096 or mask.shape != ground.shape
            or mask.dtype.kind not in "biu" or not np.isin(mask, (0, 1, 255)).all()):
        raise ValueError("expected registered integer ground and binary water mask")
    if (any(type(v) is not int for v in (water_level_cells, max_budget, max_blocks))
            or not 1 <= water_level_cells <= 4096 or min(max_budget, max_blocks) < 0):
        raise ValueError("invalid water level or budget")
    wet = mask.astype(bool)
    bottom = ground[wet].astype(np.int64)
    if np.any(bottom >= water_level_cells):
        raise ValueError("water mask includes dry columns at or above the water level")
    volume = int((water_level_cells-bottom).sum())
    budget = min(max_budget, WATER_BUDGET)
    if volume > budget:
        raise ValueError(f"water volume {volume} cells exceeds budget {budget}")
    if (bottom == 0).any() or wet[[0, -1]].any() or wet[:, [0, -1]].any():
        raise ValueError("water touches the world boundary")
    # Water moves through faces. Testing the whole cardinal rim covers every
    # connected component, including internal islands, without a flood fill.
    if (ndi.binary_dilation(wet) & ~wet & (ground < water_level_cells)).any():
        raise ValueError("water spill into an unmasked column below the level")

    blocks, previous = [], {}
    for z, row in enumerate(wet):
        current = {}
        xs = np.flatnonzero(row)
        if xs.size:
            heights = ground[z, xs]
            starts = np.r_[0, 1 + np.flatnonzero((np.diff(xs) != 1) | (heights[1:] != heights[:-1]))]
            for start, stop in zip(starts, np.r_[starts[1:], xs.size]):
                x, right, y = int(xs[start]), int(xs[stop-1])+1, int(heights[start])
                key = (x, right, y)
                block = previous.get(key)
                if block is None:
                    block = dict(min=[x, y, z], max=[right, water_level_cells, z+1], material=11)
                    blocks.append(block)
                else:
                    block["max"][2] = z+1
                current[key] = block
        previous = current
    limit = min(384, max_blocks)
    if len(blocks) > limit:
        raise ValueError(f"water needs {len(blocks)} blocks for {volume} cells, limit {limit}")
    return blocks


def water_ground(cells, cell):
    """Expand packed v2 samples with RangeHeightfield integer centre interpolation."""
    n = len(cells)
    if np.shape(cells) != (n, n) or type(cell) is not int or not 2 <= cell <= 64:
        raise ValueError("expected square v2 samples and integer cell spacing")
    lo, t = np.divmod(np.clip(np.arange(n*cell)-cell//2, 0, (n-1)*cell), cell)
    hi = np.minimum(lo+1, n-1)
    heights = np.asarray(cells, dtype=np.int32)
    out = np.empty((n*cell, n*cell), dtype=np.uint16)
    # Keep intermediate products on two rows, even for a kilometre-scale map.
    for z, (a, b, dz) in enumerate(zip(lo, hi, t)):
        row = heights[a]*(cell-int(dz)) + heights[b]*int(dz)
        out[z] = (row[lo]*(cell-t) + row[hi]*t + cell*cell//2)//(cell*cell)
    return out


def export_asset_studio_v2(height01, materials_u8, out_dir, *, samples, cell, ground,
                           ceiling, hmin_cells, hmax_cells, subsoil="rock", focus=None,
                           visual_masks=None, meta=None, protected_mask=None,
                           water_mask=None, water_level_cells=None):
    """Write dry layers and optional water blocks. Return the manifest."""
    focus = _validate_grid(samples, cell, ground, ceiling, subsoil, focus)
    h = _field(height01)
    mat = _materials(materials_u8)
    if mat.shape != h.shape:
        raise ValueError("material and height registration mismatch")
    protected = np.zeros(h.shape, bool) if protected_mask is None else _field(protected_mask, h.shape) > 0
    def clipped(a, cells):
        return (a < 0) | (a > 1) | (cells < 1) | (cells >= ceiling)
    source_clip = clipped(h, _elevation(h, hmin_cells, hmax_cells))
    if (source_clip & protected).any():
        raise ValueError("protected source would clip")
    raw = _resize(h, samples)
    cells = _elevation(raw, hmin_cells, hmax_cells)
    protected_out = _protected_grid(protected, samples)
    if (clipped(raw, cells) & protected_out).any():
        raise ValueError("protected output would clip")
    stats = dict(floor_clip=float(((cells < 1) | (raw < 0)).mean()),
                 ceiling_clip=float(((cells >= ceiling) | (raw > 1)).mean()),
                 protected=int(protected_out.sum()), source_clip=float(source_clip.mean()))
    cells = cells.clip(1, ceiling-1).astype("<u2")
    ids = _resize(mat, samples, True)
    stats.update(min_cells=int(cells.min()), max_cells=int(cells.max()),
                 materials={str(i): int((ids == i).sum()) for i in DRY})
    recipe = dict(version=2, focus=focus, subsoil=subsoil, ground=ground, ceiling=ceiling,
                  terrain=dict(cell=cell, samples=samples, elevation="elevation.r16",
                               materials="material-ids.u8"))
    inputs = dict(height01=_array_hash(height01), materials=_array_hash(materials_u8),
                  generator=_sha(Path(__file__).read_bytes()))
    if protected_mask is not None:
        inputs["protected"] = _array_hash(protected_mask)
    if water_mask is not None or water_level_cells is not None:
        if (type(water_level_cells) is not int or water_level_cells > ceiling
                or np.shape(water_mask) != (samples*cell, samples*cell)):
            raise ValueError("water requires a world-cell mask and level within the ceiling")
        blocks = export_water_blocks(water_ground(cells, cell), water_mask, water_level_cells)
        recipe["blocks"] = [dict(block, material="water") for block in blocks]
        inputs["water_mask"] = _array_hash(water_mask)
        volume = sum(math.prod(b-a for a,b in zip(p["min"], p["max"])) for p in blocks)
        stats["water"] = dict(level=water_level_cells, cells=volume, budget=WATER_BUDGET,
                              remaining=WATER_BUDGET-volume, blocks=len(blocks))
    files = {"recipe.json": _json(recipe), "elevation.r16": cells.tobytes(),
             "material-ids.u8": ids.tobytes()}
    masks = {}
    for key, a in sorted((visual_masks or {}).items()):
        if key not in MASKS:
            raise ValueError("unknown visual mask")
        plane = _field(a, h.shape)
        if plane.min() < 0 or plane.max() > 1:
            raise ValueError("expected normalised mask")
        inputs[key] = _array_hash(a)
        masks[key] = _resize(plane, samples).astype("<f4")
    params = dict(recipe=recipe, hmin_cells=hmin_cells, hmax_cells=hmax_cells,
                  resampling="gaussian + pixel-centre linear, nearest IDs",
                  quantisation="floor(65535*u+0.5), int64 half-up cells", meta=meta)
    inputs["parameters"] = _sha(_json(params))
    out = Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)
    for name, data in files.items():
        (out/name).write_bytes(data)
    names = list(files)
    if masks:
        np.savez_compressed(out/"visual-masks.npz", **masks)
        names.append("visual-masks.npz")
        for key, plane in masks.items():
            names.append(key+".png")
            Image.fromarray(np.rint(plane*255).astype("u1")).save(out/names[-1])
    manifest = dict(parameters=params, stats=stats, inputs_sha256=inputs,
                    outputs_sha256={k: _sha((out/k).read_bytes()) for k in names},
                    versions=dict(python=sys.version.split()[0], numpy=np.__version__,
                                  scipy=scipy.__version__, pillow=pillow_version))
    (out/"manifest.json").write_bytes(_json(manifest))
    return manifest


def _demo(seed, vertical_ratio):
    """Synthesize registered master codes, normals, dry classes and protected footprints."""
    n = 1024
    rng = np.random.default_rng(seed)
    z, x = (np.indices((n, n)) + .5)/n
    def noise(k):
        a = ndi.zoom(rng.normal(size=(k, k)), n/k, order=3)
        return a / a.std()
    def road(t):
        return .5 + .11*np.sin(2*np.pi*(t-.055)) - .037*np.sin(4*np.pi*t)
    def disk(cx, cz, radius):
        return np.hypot(x-cx, z-cz)-radius

    channel = np.abs(z-road(x))
    pads = np.minimum(disk(.145, road(.145), .050), disk(.855, road(.855), .050))
    ore = disk(.51, .389, .026)
    spur = np.hypot(x-.51, z-np.clip(z, .389, road(.51))) - .006
    lane = np.minimum(channel-.008, spur)
    edge = np.minimum.reduce([lane, pads, ore])
    protected = edge <= .003
    # Warp the two escarpments independently of the engineered valley floor.
    warp = .028*noise(7) + .008*noise(28)
    distance = channel + warp
    cliff = _smoothstep((distance-.082)/.061)
    high = _smoothstep((distance-.09)/.34)
    ridges = sum((.49**i)*(1-np.abs(noise(8*2**i))*.59) for i in range(7))
    mountains = .11 + .16*cliff + (.23+.25*ridges)*high + .05*cliff*ridges
    foothills = .031*noise(12) + .008*noise(42) + .003*noise(115)
    raw = mountains + foothills + .006*noise(180)*cliff
    h = 1/9 + (np.clip(raw, .025, .975)-1/9)*_smoothstep((edge-.008)/.065)
    # The measured depth lacks some detail present in the normals.
    depth = ndi.gaussian_filter(h, 1.65)
    depth[protected] = 1/9
    dy, dx = np.gradient(h * n*vertical_ratio)
    v = np.stack((-dx, -dy, np.ones_like(dx)), axis=-1)
    rgb = np.rint(127.5*(1 + v/np.linalg.norm(v, axis=2, keepdims=True))).astype("u1")
    m = np.full(h.shape, 7, "u1")
    m[(h > .39) | (np.hypot(dx, dy) > .53)] = 6
    m[(h < .067) | (lane < 0)] = 10
    # Natural has no surface override in the game. Connect both road ends
    # around each level foundation with a visible sand apron.
    m[pads < 0] = 10
    m[pads < -.009] = 0
    m[ore < 0] = 8
    return dict(depth=np.rint(depth*65535).astype("<u2"), normal=rgb, layout=m,
                protected=protected.astype("u1")*255)


def _read_image(path, role):
    with Image.open(path) as im:
        if role == "depth":
            if im.mode in ("I;16", "I;16B", "I"):
                return np.asarray(im, dtype="<u2")
            rgb = np.asarray(im.convert("RGB"))
            if np.ptp(rgb, axis=2).max() > 3:
                raise ValueError("depth must be grayscale, white high")
            return np.asarray(im.convert("L"))
        if role == "protected":
            return np.asarray(im.convert("L"))
        if role == "normal":
            return np.asarray(im.convert("RGB"))
        if im.mode in ("L", "I;16", "I", "P"):
            return _materials(np.asarray(im))
        # Colour-coded layouts tolerate JPEG error only near a known swatch.
        rgb = np.asarray(im.convert("RGB"), np.int32)
        ids = np.zeros(rgb.shape[:2], "u1")
        best = np.full(ids.shape, np.inf)
        for key, swatch in DRY.items():
            error = np.sum((rgb-swatch)**2, axis=2)
            ids[error < best] = key
            best = np.minimum(best, error)
        if best.max() > 55**2:
            raise ValueError("unrecognised layout colour, use a lossless L dry-ID PNG")
        return ids


def _sheet(out, samples, cell):
    """Inspect actual exported bytes, including any resampling and quantisation."""
    def read(name, dtype):
        return np.fromfile(out/name, dtype).reshape(samples, samples)
    h = read("elevation.r16", "<u2").astype(float)
    mat = read("material-ids.u8", "u1")
    dy, dx = np.gradient(h / cell)
    slope = np.degrees(np.arctan(np.hypot(dx, dy)))
    light = (.79 + .42*dx + .45*dy)/np.sqrt(1 + dx*dx + dy*dy)
    palette = np.zeros((11, 3), "u1")
    for key, color in DRY.items():
        palette[key] = color
    def ramp(a, colors):
        return np.stack([np.interp(a, np.linspace(0, 1, len(c)), c)
                         for c in zip(*colors)], axis=2)
    rel = ramp((h-h.min())/max(1., np.ptp(h)), [(72,103,87), (158,161,116),
              (175,152,123), (142,144,148), (234,238,238)])
    rel = rel * (.47 + .76*light.clip(-.35, 1.1))[:, :, None]
    heat = [(26,35,46), (57,106,108), (227,185,97), (225,88,52), (254,245,200)]
    cold = [(20,33,45), (34,94,115), (75,175,179), (216,246,227)]
    with np.load(out/"visual-masks.npz") as masks:
        panels = [("01   RELIEF", f"{h.min()/10:.1f} - {h.max()/10:.1f} m", rel),
                  ("02   SLOPE", "0 - 60 deg", ramp(slope/60, heat)),
                  ("03   MATERIALS", "0 / 6 / 7 / 8 / 10", palette[mat]),
                  ("04   WEAR", "0 - P99.5", ramp(masks["wear"], heat)),
                  ("05   FLOW", "log drainage", ramp(masks["flow"], cold)),
                  ("06   OPENNESS", "concave - open", ramp(masks["openness"], cold))]
    size, gutter = 560, 20
    sheet = Image.new("RGB", (3*(size+gutter)+gutter, 2*(size+66)+gutter), "#101922")
    draw = ImageDraw.Draw(sheet)
    font, small = ImageFont.load_default(size=22), ImageFont.load_default(size=17)
    for i, (name, units, plane) in enumerate(panels):
        x, y = gutter + i%3*(size+gutter), gutter + i//3*(size+66)
        draw.text((x, y), name, fill="#ecf1ee", font=font)
        draw.text((x+size, y+4), units, fill="#9ebdc5", font=small, anchor="ra")
        tile = Image.fromarray(plane.clip(0, 255).astype("u1"))
        sheet.paste(tile.resize((size, size), Image.Resampling.LANCZOS), (x, y+36))
    sheet.save(out/"pilot-sheet.png")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--demo", action="store_true", help="generate and freeze a canyon benchmark")
    source.add_argument("--depth", type=Path, help="8/16-bit grayscale, white high")
    parser.add_argument("--normal", type=Path, help="registered RGB, +Z facing")
    parser.add_argument("--layout", type=Path, help="registered dry IDs or RGB palette")
    parser.add_argument("--protected", type=Path, help="white on pads and routes")
    parser.add_argument("--out", type=Path, required=True)
    for key, default in (("samples", 1250), ("cell", 8), ("ground", 256), ("ceiling", 1024),
                         ("hmin-cells", 170), ("hmax-cells", 944), ("seed", 42),
                         ("droplets", 35000), ("thermal-iters", 16)):
        parser.add_argument("--"+key, type=int, default=default)
    parser.add_argument("--subsoil", choices=("rock", "soil"), default="rock")
    parser.add_argument("--focus", nargs=2, type=int, metavar=("X", "Z"))
    parser.add_argument("--sigma", type=float, default=24.)
    args = parser.parse_args(argv)
    out, n = args.out, args.samples
    _validate_grid(n, args.cell, args.ground, args.ceiling, args.subsoil, args.focus)
    span = args.hmax_cells - args.hmin_cells
    if span <= 0:
        parser.error("hmax-cells must exceed hmin-cells")
    ratio = span/(n*args.cell)
    paths = {k: getattr(args, k) for k in ("depth", "normal", "layout", "protected")
             if getattr(args, k) is not None}
    if args.demo and paths:
        parser.error("--demo generates all four inputs")
    if args.demo:
        fields = _demo(args.seed, ratio)
        (out/"inputs").mkdir(parents=True, exist_ok=True)
        for key, a in fields.items():
            paths[key] = out/"inputs"/(key+".png")
            Image.fromarray(a).save(paths[key])
    else:
        fields = {k: _read_image(path, k) for k, path in paths.items()}
    codes = fields["depth"]
    if any(a.shape[:2] != codes.shape for a in fields.values()):
        parser.error("all inputs must have the same pixel registration")
    original = codes.astype(float)/np.iinfo(codes.dtype).max
    depth = dequantise_projected(codes) / np.iinfo(codes.dtype).max
    if "normal" in fields:
        candidate, fusion = fuse_depth_and_normals(depth, fields["normal"], args.sigma)
    else:
        candidate, fusion = depth, dict(fallback=True, reason="no normal")
    # Keep authored elevations in protected areas, including the interpolation halo.
    mask = _protected_grid(fields.get("protected", np.zeros_like(codes)) >= 128, n)
    master = _resize(original, n)
    fused = local_trust_blend(master*span, _resize(candidate, n)*span, mask) / span
    delta, masks, erosion = erode_offline_delta(fused, ratio, args.seed, args.droplets, args.thermal_iters)
    weight = _protection(mask, master.shape)
    height = fused + weight*delta
    height[weight == 0] = master[weight == 0]
    cells = _elevation(height, args.hmin_cells, args.hmax_cells).clip(1, args.ceiling-1)
    for key in ("wear", "deposit"):
        masks[key] *= weight
    masks.update(_environment(cells.astype(float), 1/args.cell))
    ids = _resize(fields.get("layout", np.zeros_like(codes, dtype="u1")), n, True)
    base_cells = _elevation(master, args.hmin_cells, args.hmax_cells)
    fused_cells = _elevation(fused, args.hmin_cells, args.hmax_cells)
    info = dict(seed=args.seed, sigma=args.sigma, fusion=fusion, erosion=erosion,
                applied_mass_delta=float(np.sum(height-fused)), shape=list(codes.shape),
                fusion_changed=int((fused_cells != base_cells).sum()),
                erosion_changed=int((cells != fused_cells).sum()),
                protected_changed=int(((cells != base_cells) & mask).sum()),
                sources_sha256={k: _sha(path.read_bytes()) for k, path in paths.items()})
    manifest = export_asset_studio_v2(height, ids, out, samples=n, cell=args.cell,
        ground=args.ground, ceiling=args.ceiling, hmin_cells=args.hmin_cells,
        hmax_cells=args.hmax_cells, subsoil=args.subsoil, focus=args.focus,
        visual_masks=masks, meta=info, protected_mask=mask)
    _sheet(out, n, args.cell)
    manifest["outputs_sha256"]["pilot-sheet.png"] = _sha((out/"pilot-sheet.png").read_bytes())
    (out/"manifest.json").write_bytes(_json(manifest))
    print(json.dumps(dict(stats=manifest["stats"], fusion=fusion["reason"],
                          mid_band_corr=fusion.get("mid_band_corr"), positive_bands=fusion.get("positive_bands"),
                          mass_delta=erosion["total_mass_delta"], protected_changed=info["protected_changed"])))
    return manifest


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError) as exc:
        sys.exit(f"terrain error: {exc}")
