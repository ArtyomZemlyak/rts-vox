"""Offline bedrock weathering for a Voxel Studio sample grid in dm.

Call after grading and before root placement. All returned arrays are new.
The caller owns built works, waterways, materials and vegetation policy.
"""
from dataclasses import dataclass
from math import cos, sin, hypot
import json
import re
import numpy as np
from scipy import ndimage as ndi


@dataclass(frozen=True)
class Weathering:
    heights: np.ndarray
    incision: np.ndarray
    channels: np.ndarray
    locked: np.ndarray
    stats: dict


def ramp(lo, hi, x):
    u = np.clip((x-lo)/(hi-lo), 0., 1.)
    return u*u*(3.-2.*u)


def _noise(x, z, seed):
    """Continuous value field in geological coordinates, independent of crop."""
    i, j = np.floor(x).astype(np.int64), np.floor(z).astype(np.int64)
    a, b = ramp(0., 1., x-i), ramp(0., 1., z-j)

    def sample(u, v):
        h = ((i+u)*1597334677 ^ (j+v)*3812015801 ^ seed) & 0xffffffff
        h = ((h ^ (h >> 16))*0x45d9f3b) & 0xffffffff
        h = ((h ^ (h >> 16))*0x45d9f3b) & 0xffffffff
        return ((h ^ (h >> 16)) & 65535) / 32767.5-1.

    p = sample(0, 0)*(1.-a) + sample(1, 0)*a
    q = sample(0, 1)*(1.-a) + sample(1, 1)*a
    return p*(1.-b)+q*b


def _pairs(shape):
    m, n = shape
    for z in (-1, 0, 1):
        for x in (-1, 0, 1):
            if x or z:
                a = (slice(max(0,-z), min(m,m-z)), slice(max(0,-x), min(n,n-x)))
                b = (slice(max(0,z), min(m,m+z)), slice(max(0,x), min(n,n+x)))
                yield a, b, z*n+x, hypot(z, x)


def drainage(h):
    """Steepest strictly descending D8 edge, then contributing sample count."""
    dest = np.zeros(h.shape, np.int32)
    slope = np.zeros(h.shape)
    for a, b, step, length in _pairs(h.shape):
        rate = (h[a]-h[b])/length
        dest[a][rate > slope[a]] = step
        np.maximum(rate, slope[a], out=slope[a])
    mass = np.ones(h.size, np.int32)
    flat = dest.ravel()
    for i in np.argsort(-h.ravel(), kind="stable"):
        step = flat[i]
        if step:
            mass[i+step] += mass[i]
    return dest, mass.reshape(h.shape)


def _gentle(h, cell):
    # Preserve the edge budget of connected low-gradient benches. This
    # criterion describes the sample lattice, not a vehicle's pathfinder.
    gentle = np.ones(h.shape, bool)
    for a,b,_,length in _pairs(h.shape):
        gentle[a] &= np.abs(h[a]-h[b]) <= .30*cell*length
    return gentle


def _constrain(cut, h, coarse, cell, dest):
    """Shrink cuts, never fill. Keep all old D8 outlets and the cliff budget.

    cut[a] <= cut[b] + h[a]-h[b]-1 on every descending receiver edge.
    cut[a] <= cut[b] + max(0, limit+h[a]-h[b]) bounds a new reverse cliff.
    All slack values are nonnegative, so lowering a cut cannot change a lock.
    """
    edges = []
    gentle = _gentle(h, cell)
    for a, b, step, length in _pairs(h.shape):
        limit = np.where(gentle[a] | gentle[b], int(.30*cell*length),
                         cell*(4 if length == 1. else 6)).astype(np.int32)
        diff = h[a]-h[b]
        slack = np.maximum(0, limit + np.minimum(diff, coarse[a]-coarse[b]))
        edges.append((a, b, np.where(dest[a] == step, np.minimum(slack, diff-1), slack)))
    # Integer cuts decrease monotonically. A long flat chain must never
    # silently escape validation if an unusual input exhausts the guard.
    for _ in range(128):
        before = cut.copy()
        for a, b, slack in edges:
            np.minimum(cut[a], cut[b]+slack, out=cut[a])
        if np.array_equal(before, cut):
            return
    raise ValueError("Upland gradient constraints did not converge")


def weather(heights, materials, cell, *, datum, protected, seed, depth=62,
            origin=(0, 0), eligible=(0, 6), relief=None, ceiling=1024):
    """Cut tilted ledges, fractured ribs and downhill channels into old massifs.

    heights int32 / materials uint8 / protected bool use Studio [z,x] samples.
    Optional signed relief samples must already be evaluated at the same centres.
    No changes to the input palette. The result can be fed to studio_land.apply.
    """
    if any(type(v) is not int for v in (cell, datum, seed, depth, ceiling)) or not (
            2 <= cell <= 64 and 1 <= datum < ceiling <= 4096
            and 0 <= seed <= 0xffffffff and 1 <= depth <= 96):
        raise ValueError("Invalid weathering scale, datum, ceiling or seed")
    if not isinstance(origin, (tuple,list)) or len(origin) != 2 or any(
            type(v) is not int or abs(v) > 2**31-1 for v in origin):
        raise ValueError("Expected origin in integer dm")
    if not isinstance(eligible, (tuple,list)) or not eligible or any(
            type(v) is not int or v not in range(16) or v == 11 for v in eligible):
        raise ValueError("Expected dry eligible material codes")
    for a, dtype in ((heights,np.int32), (materials,np.uint8), (protected,bool)):
        if (not isinstance(a,np.ndarray) or a.ndim != 2 or a.dtype != dtype
                or a.shape != heights.shape or min(a.shape) < 3 or a.size > 2_000_000):
            raise ValueError("Invalid Studio height, material or protection grid")
    h = heights.copy()
    if relief is not None:
        if (not isinstance(relief,np.ndarray) or relief.shape != h.shape
                or relief.dtype != np.int32 or np.any((relief < -128) | (relief > 127))):
            raise ValueError("Expected signed relief offsets at coarse centres")
        h += relief
    if (min(h.min(), heights.min()) < 1 or max(h.max(), heights.max()) >= ceiling
            or materials.max() > 15):
        raise ValueError("Invalid authored elevation or material")
    keep = protected | ~np.isin(materials, eligible) | (h <= datum+55)
    keep[[0,-1],:] = True
    keep[:,[0,-1]] = True
    buffer = ndi.distance_transform_edt(~keep)*cell
    # One unedited interpolation collar, then a soft apron. Preserve flat
    # basins, routes and raised platforms even when they use the rock palette.
    free = ramp(cell*1.5, max(cell*5,108), buffer)
    blur = ndi.gaussian_filter(h.astype(float), max(0.75,21./cell), mode="nearest")
    dz, dx = np.gradient(blur, cell)
    slope = np.hypot(dx,dz)
    span = 2*max(2,round(134/cell))+1
    prominence = (ndi.maximum_filter(h, size=span, mode="nearest")-
                  ndi.minimum_filter(h, size=span, mode="nearest"))
    body = ramp(55., 155., h-datum)*ramp(49., 142., prominence)
    exposure = np.maximum(ramp(.12,.39,slope), .7*ramp(94.,195.,prominence))
    amount = free*body*exposure
    dest, mass = drainage(h)
    # Width and contributing area in world units. Deepen existing washes
    # only on exposed rock, never across a divide from a noise texture.
    runoff = ramp(600., 21000., mass.astype(float)*cell**2)
    channel = ndi.gaussian_filter(runoff, max(.6,16./cell))
    channel = np.minimum(1., .62*runoff+1.15*channel)
    del runoff, mass, dx, dz, blur, buffer, body, exposure, prominence
    z, x = np.indices(h.shape, dtype=float)*cell+cell//2
    x += origin[0]
    z += origin[1]
    theta = (seed % 313)/100.
    u, v = cos(theta)*x+sin(theta)*z, cos(theta)*z-sin(theta)*x
    del x, z
    fold = _noise(u/530., v/405., seed+1)
    shift = _noise(u/245., v/347., seed+2)
    strike = u + 108.*fold + 39.*shift
    cross = v - 59.*shift + 96.*_noise(u/621.,v/430.,seed+3)
    joint = _noise(strike/102., cross/226., seed+4)
    seam = _noise((strike+.49*cross)/276., (cross-.39*strike)/123., seed+5)
    # Oblique bedding truncated at joints, with a different dip in each
    # long fold. A bounded sawtooth flattens benches and retreats the lip.
    phase = (h-datum + .18*strike - .13*cross + 39.*fold + 17.*seam)/62.
    q = phase-np.floor(phase)
    ledge = q-ramp(.40,.62,q)
    plate = .44 + .82*ledge + .12*seam
    # Broken joints fade in and out along strike, avoiding a uniform net.
    fissure = (1.-ramp(.025,.265,np.abs(joint)))*ramp(-.62,.36,seam)
    split = .16*ramp(-.08,.12,joint) + .36*fissure
    cut = np.rint(depth*amount*np.clip(.94*plate + split + .52*channel,0.,1.)).astype(np.int32)
    cut = np.minimum(cut, np.maximum(0, np.minimum(h, heights)-max(1,datum+44)))
    del u, v, fold, shift, strike, cross, joint, seam, phase, q, ledge, plate, fissure, split
    # Existing local sinks remain as authored, including flat-topped plateaux.
    cut[dest == 0] = 0
    _constrain(cut, h, heights, cell, dest)
    after = h-cut
    locks = free == 0
    if np.any(cut[locks]) or np.any(cut < 0) or cut.max() > depth:
        raise ValueError("Invalid bedrock cut")
    gentle = _gentle(h, cell)
    if np.any(gentle & ~_gentle(after, cell)):
        raise ValueError("An existing low-gradient crossing was steepened")
    stats = dict(gentle_samples=int(gentle.sum()), changed=int(np.count_nonzero(cut)), sample_cut_dm3=int(cut.sum())*cell**2,
                 max_cut_dm=int(cut.max()), protected=int(locks.sum()), old_outlets=int((dest!=0).sum()))
    for a,b,step,length in _pairs(h.shape):
        if np.any((dest[a]==step) & (after[a] <= after[b])):
            raise ValueError("Existing drainage route was blocked")
        limit = (4 if length == 1. else 6)*cell
        for old in (h,heights):
            if np.any(old[a]-old[b]-cut[a]+cut[b] > np.maximum(limit, old[a]-old[b])):
                raise ValueError("Unstable bedrock face")
    return Weathering(heights-cut, cut, np.where(cut > 0, channel, 0.).astype('f'), locks, stats)

def compile_plan(plan, project, rows, cells, mats, mask, *, seed, depth=62):
    """Opt-in Voxel Studio compiler using the unchanged studio-world/1 plan.

    Pass *studio_map.prepare(data, source, owners) after the plan. A protected
    sample mask from Studio keeps existing supports and planted trees locked.
    Later brushes and placements go through the original validator and compiler.
    """
    studio_map = _maps()
    studio_map.validate(plan,project)
    result = prepare(project, cells, mats, mask, seed=seed, depth=depth)
    return studio_map.compile_plan(plan,project,rows,result.heights,mats,mask)


def _maps():
    if __package__:
        from . import studio_map
    else:
        import studio_map
    return studio_map


def prepare(project, cells, mats, mask, *, seed, depth=62):
    """Extract the physical field once for the editor, layout and build paths."""
    studio_map = _maps()
    if not project["interpolated"] or cells.shape != (project["rows"],project["cols"]):
        raise ValueError("Upland requires a continuous Voxel Studio heightfield")
    c = project["cell"]
    ox,oz = project["origin"]
    fine = np.zeros_like(cells)
    offset = studio_map.residual(project)
    if offset:
        for patch in project["relief"]:
            x,z = patch["origin"]
            nx,nz = patch["size"]
            end_x = x+(nx-1)*patch["cell"]
            end_z = z+(nz-1)*patch["cell"]
            for j in range(max(0,(z-oz)//c),min(cells.shape[0],(end_z-oz)//c+1)):
                for i in range(max(0,(x-ox)//c),min(cells.shape[1],(end_x-ox)//c+1)):
                    fine[j,i] = offset(i*c+c//2,j*c+c//2)
    result = weather(cells,mats,c,datum=project["level"],seed=seed,depth=depth,
                     protected=mask,origin=project["origin"],relief=fine,
                     ceiling=min(4096,project["size"][1]))
    # Old fine offsets must still fit over the new coarse interpolation.
    for patch in project["relief"]:
        x,z = patch["origin"]
        w,d = patch["size"]
        right = (x-ox+(w-1)*patch["cell"])//c+2
        bottom = (z-oz+(d-1)*patch["cell"])//c+2
        window = result.heights[max(0,(z-oz)//c-1):bottom,max(0,(x-ox)//c-1):right]
        low = int(np.frombuffer(bytes.fromhex(patch["offsets"]),dtype=np.int8).min())
        if window.min()+low <= 0:
            raise ValueError("Upland would undermine a relief patch")
    return result


def signature(profile):
    """Bind plans to source, seed and actual pre-brush heights, even for flat maps."""
    if (not isinstance(profile, dict) or set(profile) != {"schema", "base", "seed", "grid"}
            or profile["schema"] != "studio-upland/1"
            or type(profile["seed"]) is not int or not 0 <= profile["seed"] <= 0xffffffff
            or not all(isinstance(profile[key], str) and re.fullmatch("[0-9a-f]{64}", profile[key])
                       for key in ("grid", "base"))):
        raise ValueError("Invalid Studio upland recipe")
    return _maps().digest(json.dumps(profile, sort_keys=True, separators=(",", ":")).encode())


def read_profile(folder, source):
    path = folder / "source/upland.json"
    if path.stat().st_size > 1024:
        raise ValueError("Oversized Studio upland recipe")
    profile = json.loads(path.read_bytes())
    if signature(profile) != source:
        raise ValueError("Upland recipe does not match this plan")
    return profile


def layers_for(layers, previous=None, selection=None):
    """Start from the original RON. None inherits the package, 'off' clears it."""
    project, rows, cells, mats, mask = layers
    base = project["source"]
    if previous is not None and previous["base"] != base:
        raise ValueError("The original Studio source or model library has changed")
    if selection == "off":
        return dict(project, uplandDisabled=True), rows, cells, mats, mask
    if selection is None and previous is None:
        return layers
    seed = previous["seed"] if selection is None else selection
    result = prepare(project, cells, mats, mask, seed=seed)
    profile = dict(schema="studio-upland/1", base=base, seed=seed,
                   grid=_maps().digest(result.heights.astype("<i4", copy=False).tobytes()))
    if previous is not None and seed == previous["seed"] and profile != previous:
        raise ValueError("Upland grid changed. Reopen with the original Studio version or "
                         "choose a different --upland SEED or --no-upland.")
    selected = dict(project, source=signature(profile), upland=profile, uplandStats=result.stats)
    return selected, rows, result.heights, mats, mask
