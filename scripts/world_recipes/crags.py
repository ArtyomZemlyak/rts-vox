"""Closed WKM3 outcrops in the physical owner's half-open unit box."""
from math import dist

from .geometry import quad, shade, triangle, weld_normals


# X,Z percentages in matching order around both clefts. Each bearing
# follows the neighbour's joint stations in its own physical box.
# Only the exposed summits must be widest at their base.
_TALUS = ((6, 19), (24, 6), (34, 0), (41, 9), (49, 3), (80, 5), (94, 19), (100, 34),
          (93, 74), (85, 84), (63, 97), (58, 89), (51, 100), (19, 94), (7, 83), (0, 46))
_LOWER_SEAT = ((18, 19), (26, 10), (37, 3), (43, 10), (54, 8), (77, 12), (86, 20), (90, 42),
               (84, 66), (79, 78), (62, 90), (54, 88), (45, 94), (32, 84), (16, 78), (6, 59))
_NECK = ((17, 17), (30, 10), (40, 3), (44, 13), (55, 10), (73, 11), (84, 18), (96, 45),
         (86, 71), (78, 83), (68, 92), (59, 83), (48, 100), (34, 89), (18, 80), (4, 61))
_SPUR = ((8, 21), (21, 5), (39, 0), (45, 9), (56, 4), (78, 9), (92, 17), (100, 51),
         (94, 76), (80, 89), (64, 96), (57, 82), (49, 100), (28, 94), (12, 83), (0, 58))
_SPLINTER = ((12, 11), (27, 4), (36, 0), (42, 9), (48, 3), (83, 8), (95, 23), (100, 43),
             (94, 79), (72, 91), (65, 95), (51, 85), (39, 100), (20, 94), (5, 76), (0, 38))
_PROFILES = {"bed": _TALUS, "blade": _NECK, "cap": _SPUR, "chip": _SPLINTER}
NAMES = tuple(f"crag_{kind}_q{turn}" for kind in _PROFILES for turn in range(4))

# The tilted break dies out at both ends of a flake. Its trace and the
# deep oblique joint cross at different heights in the two lower strata.
_BREAKS = {
    "bed": ((13, 18), (22, 9), (33, 6), (45, 29), (53, 10), (79, 6), (88, 24), (95, 34),
            (91, 74), (81, 88), (66, 91), (57, 75), (48, 95), (25, 90), (13, 83), (7, 54)),
    "blade": ((13, 24), (31, 10), (41, 0), (51, 20), (57, 8), (81, 12), (89, 21), (100, 52),
              (90, 75), (84, 86), (73, 91), (67, 73), (59, 96), (35, 94), (12, 76), (0, 54)),
}
_FLAKES = (2, 0, -3, -7, -2, 0, 1, 3, 0, -1, -4, -8, -3, 0, 2, 4)
_GRANITE = 0xC8C5C2


def _wall(kind, i, x, z):
    bed = kind == "bed"
    if bed:
        tx, tz = (q/100 for q in _LOWER_SEAT[i])
    else:
        px, pz = _SPUR[i]
        tx = .485 + .88*(px/100-.5)
        tz = .474 + .833*(pz/100-.5)
    u, v = _BREAKS[kind][i]
    hinge = .24 + .52*(.68*x + .32*z if bed else .78*(1-x) + .22*z)
    flake = _FLAKES[i if bed else (i+2) % 16] / 100
    lower = hinge - .036
    upper = hinge + .05
    # Split the outward scar at its two lips, never at the mating plane.
    a = (u/100, lower, v/100)
    b = (a[0] + flake*(a[0]-.5), upper, a[2] + flake*(a[2]-.5))
    # Short secondary breaks stop on the intact planes. Their traces
    # move in the direction of the joint instead of forming a full belt.
    def spur(p, q, depth):
        k = .45 - depth*.8
        u, h, v = (s + k*(t-s) for s, t in zip(p, q))
        return u + depth*(.5-u), h, v + depth*(.5-v)

    foot, seat = (x, 0., z), (tx, 1., tz)
    low = max(0., -_FLAKES[(i+5) % 16]*.012)
    high = max(0., -_FLAKES[(i+9) % 16]*.011)
    return [foot, spur(foot, a, low), a, b, spur(b, seat, high), seat]


# A broken ridge, specified from left to right in X,Y,Z. The elevated
# arris wanders across the summit. Its steep face and longer dip slope
# descend to different elevations on each side.
_RIDGES = {
    "cap": ((15, 81, 55), (22, 87, 49), (34, 92, 44), (45, 85, 45), (51, 76, 51),
            (62, 88, 59), (73, 100, 60), (81, 89, 56), (88, 78, 53)),
    "chip": ((13, 76, 47), (20, 91, 43), (31, 100, 51), (41, 89, 54), (46, 76, 54),
             (59, 82, 47), (67, 92, 41), (79, 95, 35), (87, 74, 42)),
}
_ESCARPMENT = {
    "cap": (64, 79, 80, 57, 73, 82, 74, 55, 68, 82, 77, 43, 73, 81, 65, 43),
    "chip": (73, 79, 73, 59, 68, 81, 73, 55, 52, 62, 59, 48, 75, 81, 65, 45),
}


def _crest(kind, i, x, z):
    h = _ESCARPMENT[kind][i] / 100
    inset = (.12, .056, .045, .14, .07, .05, .064, .13,
             .067, .052, .042, .13, .078, .04, .10, .128)[i]
    # The sharpest edge is the summit, not a lip above the bottom face.
    return [(x + (.5-x)*s, h*y, z + (.5-z)*s)
            for s, y in ((0, 0), (inset*.08, .32), (inset*.22, .57),
                         (inset*.56, .82), (inset, 1.))]


def _summit(out, kind, rim):
    def face(a, b, c):
        triangle(out, a, b, c, _GRANITE, uvs=tuple((x, z) for x, _, z in (a, b, c)))

    if kind in _BREAKS:
        for a, b in zip(rim, rim[1:] + rim[:1]):
            face(a, (.5, 1., .5), b)
        return
    ridge = [tuple(q/100 for q in p) for p in _RIDGES[kind]]
    for i, (l, r) in enumerate(zip(ridge, ridge[1:])):
        a, b = rim[i-1], rim[i]
        face(a, l, r)
        face(a, r, b)
        c, d = rim[15-i], rim[14-i]
        # Break the opposite slope into skewed plates with their own
        # exposed high points. Leave the saddle between summits open.
        panel = (c, d, r, l)
        x, y, z = (sum(values)/4 for values in zip(*panel))
        p = (x, y + (.095, .109, .059, -.025, .045, .085, .096, .075)[i], z)
        for e, f in zip(panel, panel[1:] + panel[:1]):
            face(e, f, p)


def vertices(name):
    """Return Y-up WKM3 triangle vertices already rotated in the unit box."""
    if name not in NAMES:
        raise ValueError(f"unknown crag profile {name}")
    _, kind, turn = name.split("_")
    shape = _wall if kind in _BREAKS else _crest
    ribs = [shape(kind, i, x/100, z/100) for i, (x, z) in enumerate(_PROFILES[kind])]
    uv = [0.]
    for left, right in zip(ribs, ribs[1:] + ribs[:1]):
        uv.append(uv[-1] + sum(dist(a, b) for a, b in zip(left, right)))
    uv = [3*u/uv[-1] for u in uv]
    out = []
    for i, (left, right) in enumerate(zip(ribs, ribs[1:] + ribs[:1])):
        tint = shade(_GRANITE, .984 + .003*_FLAKES[i])
        for k in range(len(left)-1):
            points = (left[k], left[k+1], right[k+1], right[k])
            tex = tuple((u, .11*x-.13*z-.81*y) for u, (x, y, z) in
                        zip((uv[i], uv[i], uv[i+1], uv[i+1]), points, strict=True))
            quad(out, *points, tint, uvs=tex)
        triangle(out, left[0], right[0], (.5, 0., .5), 0xB1ADA9)
    _summit(out, kind, [rib[-1] for rib in ribs])
    weld_normals(out, crease_cos=.997)
    for i, (x, y, z, nx, ny, nz, u, v, c) in enumerate(out):
        for _ in range(int(turn[1])):
            x, z, nx, nz = 1-z, x, -nz, nx
        out[i] = (x, y, z, nx, ny, nz, u, v, c)
    return out
