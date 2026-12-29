"""Cross-slope weathering for the measured divide outside Proving Ground.

All coordinates and elevations are decimetres. This module returns the
displacement at the samples shared by the coarse and detailed surveys.
"""
import numpy as np
from scipy.ndimage import gaussian_filter as blur, map_coordinates


def ramp(lo, hi, v):
    t = np.clip((v-lo)/(hi-lo), 0., 1.)
    return t*t*(3.-2.*t)


def flutes(h, pitch, radius):
    """Measure a rib across the grade, confirm its extent along the fall line.

    The centre has to rise from both sides of the spur or sit inside
    a draw. A locally planar face, even a steep one, has no signal.
    The second pass follows the slope at each tap. It rejects a linear
    step crossing the slope and avoids bridging disconnected channels.
    """
    coarse = blur(h, .49*radius/pitch)
    dz, dx = np.gradient(coarse, pitch)
    slope = np.hypot(dx, dz)
    span = radius/pitch / np.maximum(.11, slope)
    sx, sz = dx*span, dz*span
    z, x = np.indices(h.shape, dtype='f')

    def at(field, ix, iz):
        return map_coordinates(field, (z+iz, x+ix), order=1, mode='nearest')

    source = blur(h, max(.42, .143*radius/pitch))
    left = at(source, -sz, sx)
    right = at(source, sz, -sx)
    profile = source-.5*(left+right)
    above = at(profile, .62*sx, .62*sz)
    below = at(profile, -.62*sx, -.62*sz)
    coherent = .55*profile+.25*above+.20*below
    # Keep one-sided shoulders at the top and the foot of a face, but
    # do not propagate a single-point anomaly into the ledge above it.
    linked = np.maximum(0., np.sign(profile)*coherent)
    depth = np.minimum(np.abs(profile), linked)
    strength = ramp(.08, .5, slope)*(1.-.83*ramp(1.05, 2.4, slope))
    return np.sign(profile)*np.minimum(.42*radius, depth)*strength


def weather(height, pitch, side, datum):
    """Shape connected cuts and buttresses on the measured terrain."""
    if (height.ndim != 2 or min(height.shape) < 3 or pitch <= 0. or side <= 0.
            or not np.isfinite([pitch, side, datum]).all() or not np.isfinite(height).all()):
        raise ValueError("Invalid divide for directional weathering")
    h = np.asarray(height, dtype='f')-datum
    z, x = np.indices(h.shape, dtype='f')
    z = (z-(h.shape[0]-1)*.5)*pitch
    x = (x-(h.shape[1]-1)*.5)*pitch
    reach = np.maximum(np.abs(z), np.abs(x))-.5*side
    # Leave the inner 250 m belt and the common edge of both grids
    # untouched. Protect flats, the floor of a basin and vertical walls.
    outside = ramp(2660., 4420., reach)
    apron = blur(h, 183./pitch)
    grade = np.hypot(*np.gradient(apron, pitch))
    margin = np.minimum((h.shape[0]-1)*pitch*.5-np.abs(z),
                        (h.shape[1]-1)*pitch*.5-np.abs(x))
    mask = outside*ramp(880., 1330., margin)*ramp(160., 750., h)*ramp(.071, .31, grade)
    # This field is used for the ridge, lighting and silhouettes.
    # A second set of short notches follows the already bent larger spur.
    long = flutes(h, pitch, 452.)
    low = np.minimum(long, 0.)
    high = np.maximum(long, 0.)
    ledge = .98*low+.36*high
    short = flutes(h+ledge, pitch, 186.)
    cut = ledge+1.24*np.minimum(short, 0.)+.64*np.maximum(short, 0.)
    # Broad crests keep their mass. No isolated needles on a flat top.
    left = np.maximum(0., h-apron)
    cut = np.minimum(cut, np.minimum(.072*h, .74*left+22.))
    cut = np.maximum(cut, -.27*np.maximum(h, 0.))
    return (cut*mask).astype('f')

def outlet_allowance(previous, proposed, pitch, side):
    """Keep the former spill depth as an upper bound on the 8 m grid.

    First trim raised shoulders near a blocked outlet. Recompute the
    lowest pass after opening those sills. Supplied sediment can then
    lodge below the pass, up to the extra depth in the newly deepened
    draw. No cell rises above its least-cost exit surface. Hence this
    last fill cannot increase another cell's required ascent.
    """
    from scipy.ndimage import maximum_filter
    if __package__:
        from .range_highlands import spill_depth
    else:
        from range_highlands import spill_depth

    if (previous.shape != proposed.shape or previous.ndim != 2 or pitch <= 0.
            or not np.isfinite([pitch,side]).all() or side <= 0.
            or not np.isfinite(previous).all() or not np.isfinite(proposed).all()):
        raise ValueError("Invalid pair of ridge surfaces")
    z, x = np.indices(previous.shape, dtype='f')
    reach = np.maximum(abs(x-.5*(x.shape[1]-1)), abs(z-.5*(z.shape[0]-1)))*pitch-.5*side
    zone = (reach>2650.) & (reach<19100.)
    previous = np.rint(previous)
    trial = np.rint(proposed)
    if not np.any(zone) or np.array_equal(previous, trial):
        return np.zeros_like(proposed, dtype='f')
    prior = spill_depth(previous, zone)
    extra = np.maximum(0., spill_depth(trial, zone)-prior)
    # Work in whole vertical samples. A fractional outlet can round
    # closed when encoded in the visual survey.
    nearby = maximum_filter(extra, size=7, mode='constant')
    window = ramp(2650.,3070.,reach)*(1.-ramp(18650.,19100.,reach))
    shave = np.minimum(np.maximum(0., trial-previous), nearby)
    opened = trial - np.rint(shave*window)
    delta = np.maximum(0.,spill_depth(opened, zone)-prior)
    result = opened+delta
    return np.where((result != trial) & zone, result-proposed, 0.).astype('f')
