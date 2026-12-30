"""Round tapered shoots in the metric of an upright tree instance."""
from math import cos, sin, tau, hypot

from .geometry import shade, sub


def unit(v):
    n = hypot(*v)
    return tuple(x/n for x in v)


def cross(a, b):
    x, y, z = a
    u, v, w = b
    return y*w-z*v, z*u-x*w, x*v-y*u


def add(p, direction, amount):
    return tuple(x + amount*d for x, d in zip(p, direction))


def sweep(out, path, radii, sides, tint, phase, aspect, grain, wrap):
    """Transport sections along the spine. Only the buried root is open.

    Width is authored in XZ units. Construct an orthogonal section after
    allowing for instance height, pull positions and normals back separately.
    Rings share positions and normals even across the cylindrical UV seam.
    The pointed last interval costs just one triangle per radial side.
    """
    assert len(path) == len(radii) and radii[-1] == 0
    scaled = [(x, y/aspect, z) for x, y, z in path]
    segments = [sub(b, a) for a, b in zip(scaled, scaled[1:])]
    axes = [unit(s) for s in segments]
    radii = list(radii)
    # Short turns must not fold the inside of two adjacent rings over.
    for i, delta in enumerate(segments):
        limit = .34*hypot(*delta)
        radii[i] = min(radii[i], limit)
        radii[i+1] = min(radii[i+1], limit)

    side = (0., 1., 0.) if abs(axes[0][1]) < .85 else (1., 0., 0.)
    v = -path[0][1]*grain
    rings = []
    for j, axis in enumerate(axes):
        tangent = unit(add(axis, axes[max(0, j-1)], 1.))
        across = unit(cross(tangent, side))
        side = cross(across, tangent)
        before = max(0, j-1)
        slope = ((radii[before] - radii[j+1]) /
                 sum(hypot(*delta) for delta in segments[before:j+1]))
        ring = []
        for i in range(sides):
            a = tau*i/sides + phase
            radial = tuple(cos(a)*u + sin(a)*w for u, w in zip(side, across))
            x, y, z = add(scaled[j], radial, radii[j])
            nx, ny, nz = add(radial, tangent, slope)
            normal = unit((nx, ny/aspect, nz))
            # The shaded crotch opens into sunlit bark along the grain.
            factor = (.78 if j == 0 else .97) + .052*sin(2*a + phase + j*.38)
            ring.append((x, y*aspect, z, *normal, wrap*i/sides, v,
                         shade(tint, factor)))
        ring.append((*ring[0][:6], wrap, *ring[0][7:]))
        rings.append(ring)
        v -= hypot(*segments[j])*aspect*grain
    for lo, hi in zip(rings, rings[1:]):
        for i in range(sides):
            out.extend((lo[i], lo[i+1], hi[i+1], hi[i+1], hi[i], lo[i]))
    for i in range(sides):
        a, b = rings[-1][i:i+2]
        n = unit(add(a[3:6], b[3:6], 1.))
        out.extend((a, b, (*path[-1], *n, (a[6]+b[6])*.5, v, tint)))


def growth(a, b, start, end, steps, bend, fall):
    """Sample a smooth span with fixed ends and independent lateral sag."""
    chord = sub(b, a)
    length = hypot(*chord)
    side = unit(cross(chord, (0., 1., 0.))) if hypot(chord[0], chord[2]) > 1.e-9 else (1., 0., 0.)
    yield a
    for i in range(1, steps):
        t = i/steps
        q = 1. - t
        at = add(a, chord, t*t*(3.-2.*t))
        at = add(at, start, length*q*q*t)
        at = add(at, end, -length*q*t*t)
        bow = length*16*t*t*q*q
        at = add(at, side, bow*bend)
        yield add(at, (0., 1., 0.), bow*fall)
    yield b
