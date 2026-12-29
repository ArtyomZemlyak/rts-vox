"""Optional WKM3 stone owners. One closed shell per half-open physical box."""
from math import dist

from .geometry import quad, shade, triangle, weld_normals


# Clockwise on the plan: x, z and how much of the crest survives at each
# station (%). Closely spaced stations on opposite walls bound a through
# fracture across the summit. Broad faces between them catch raking light.
_PROFILES = {
    "bed": ((13, 2, 37), (31, 0, 69), (38, 3, 16), (43, 1, 77),
            (85, 5, 96), (100, 21, 100), (96, 47, 72), (94, 80, 80),
            (78, 100, 55), (59, 98, 63), (54, 96, 12), (49, 99, 46),
            (11, 94, 21), (0, 76, 32), (2, 43, 3), (5, 14, 56)),
    "blade": ((7, 12, 81), (27, 0, 100), (66, 3, 89), (93, 10, 71),
              (100, 38, 67), (96, 44, 14), (98, 49, 80), (97, 79, 52),
              (81, 98, 37), (47, 100, 4), (13, 93, 45), (1, 78, 31),
              (0, 65, 75), (4, 58, 9), (2, 54, 93), (3, 30, 63)),
    "cap": ((9, 6, 40), (33, 0, 76), (39, 3, 4), (44, 1, 89),
            (79, 7, 100), (98, 19, 91), (100, 45, 72), (92, 82, 50),
            (76, 100, 49), (66, 97, 68), (59, 95, 16), (54, 98, 85),
            (21, 98, 65), (0, 80, 37), (3, 38, 54), (2, 24, 26)),
    "chip": ((6, 16, 83), (31, 0, 92), (70, 3, 74), (91, 12, 51),
             (99, 24, 70), (96, 32, 8), (100, 39, 85), (95, 75, 50),
             (79, 94, 33), (38, 100, 77), (18, 96, 100), (5, 89, 81),
             (0, 71, 68), (4, 63, 2), (3, 54, 65), (1, 28, 38)),
}
NAMES = tuple(f"crag_{kind}_q{turn}" for kind in _PROFILES for turn in range(4))

# Main joint stations, bedding direction, and height of the saddle. Lower
# members retain a real horizontal bearing under the next physical block.
_STRATA = {
    "bed": ((2, 10), (.68, .32), 1.),
    "blade": ((5, 13), (.31, -.69), 1.),
    "cap": ((2, 10), (.65, .35), .73),
    "chip": ((5, 13), (-.57, .43), .58),
}

_FRACTURE = (.23, .18, .94, .12, .36, .87, .31, .46,
             .14, .42, .73, .31, .26, .91, .23, .52)


def _core(y, strike):
    dx, dz = strike
    return .5 + .21*dx*(y-.36), y, .5 + .21*dz*(y-.36)


def _point(x, z, y, radius, strike):
    # A straight, leaning core and fixed radial planes keep the two sides
    # of even a deep cleft in distinct sectors. Measure each radius against
    # the available box in that direction, preserving the bevel at corners.
    cx, _, cz = _core(y, strike)
    a, b = 2*x-1, 2*z-1
    rx = (1-cx if a > 0 else cx)/abs(a) if a else float("inf")
    rz = (1-cz if b > 0 else cz)/abs(b) if b else float("inf")
    length = radius * max(abs(a), abs(b)) * min(rx, rz)
    return cx + a*length, y, cz + b*length


def _top_uv(point, strike):
    x, y, z = point
    cx, _, cz = _core(y, strike)
    return .87*(x-cx), .87*(z-cz)


def _rib(x, z, crest, joint, strike, saddle, f):
    # The bedding plane dips independently of the broken skyline. An incised
    # seam at its lower edge, a projecting lip, then the steep scarp. Each wall
    # reaches its physical extent at either the toe or lip, never by clipping.
    dx, dz = strike
    along = .5 + dx*(x-.5) + dz*(z-.5)
    shoulder = .51 + .35*crest + .05*f - .135*joint
    lip = shoulder*(.38 + .42*along)
    seam = lip - .035 - .055*f
    if saddle == 1:
        peak, width = 1., .44 + .44*crest
    else:
        peak, width = .60 + .40*crest - .13*joint, .41 + .31*crest
    # Elevation, distance from core, ambient value. The toe recedes on
    # the tall side, reversing the lean at the chipped edge of the crest.
    rings = ((0., .96-.12*crest-.06*joint, .79),
             (seam*(.32+.19*f), 1-.11*max(0, 2*crest-1)-.07*joint, .91),
             (seam, .95-.045*f-.19*joint, .79-.08*f),
             (lip, 1-.135*max(0, 1-2*crest)-.16*joint, .98),
             (shoulder, .80+.19*crest-.30*joint, 1.),
             (peak, width-.19*joint, 1.))
    return [(_point(x, z, y, radius, strike), value*(1-.24*joint))
            for y, radius, value in rings]


def vertices(name):
    """Return Y-up WKM3 triangle vertices already rotated in the unit box."""
    if name not in NAMES:
        raise ValueError(f"unknown crag profile {name}")
    _, profile, turn = name.split("_")
    outline = _PROFILES[profile]
    cuts, strike, saddle = _STRATA[profile]
    ribs = [_rib(u/100, v/100, crest/100, i in cuts, strike, saddle, _FRACTURE[i])
            for i, (u, v, crest) in enumerate(outline)]
    # Three full texture wraps. Measure the broken faces at several heights
    # so the stone grain continues into the fissures and closes at the seam.
    uv = [0.]
    for i, left in enumerate(ribs):
        right = ribs[(i+1) % len(ribs)]
        uv.append(uv[-1]+sum(dist(left[k][0], right[k][0]) for k in (1, 3, 4)))
    uv = [3*u/uv[-1] for u in uv]
    dip = [.002*(strike[0]*u + strike[1]*v) for u, v, _ in outline]
    dip.append(dip[0])

    out = []
    for i, left in enumerate(ribs):
        right = ribs[(i+1) % len(ribs)]
        f = _FRACTURE[i]
        tint = shade(0xE4E0D9, 1-.11*f, .46-f)
        for k in range(len(left)-1):
            face = (left[k], left[k+1], right[k+1], right[k])
            tex = tuple((uv[j], dip[j]-.81*p[1]) for j, (p, _) in zip(
                (i, i, i+1, i+1), face, strict=True))
            quad(out, *(p for p, _ in face), tint, uvs=tex,
                 colors=tuple(shade(tint, v) for _, v in face))
        crown = (left[-1], (_core(saddle, strike), .96 if saddle == 1 else .77), right[-1])
        triangle(out, *(p for p, _ in crown), tint,
                 uvs=tuple(_top_uv(p, strike) for p, _ in crown),
                 colors=tuple(shade(0xEAE6DA, v) for _, v in crown))
        triangle(out, left[0][0], right[0][0], _core(0, strike), 0x877D74)
    weld_normals(out, crease_cos=.945)
    # Studio embeds q0 and rotates it at placement. Rotate the finished
    # shell here too, so the grain on the exposed summit turns with it.
    for i, (x, y, z, nx, ny, nz, u, v, c) in enumerate(out):
        for _ in range(int(turn[1])):
            x, z, nx, nz = 1-z, x, -nz, nx
        out[i] = (x, y, z, nx, ny, nz, u, v, c)
    return out
