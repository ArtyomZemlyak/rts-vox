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

# Joint stations, lean, and saddle height. Keep mating surfaces broad and
# approximately concentric. Only exposed crowns have a split skyline.
_STRATA = {
    "bed": ((2, 10), (.34, -.60), 1.),
    "blade": ((5, 13), (.28, -.70), 1.),
    "cap": ((2, 10), (.35, -.55), .82),
    "chip": ((5, 13), (-.57, .43), .78),
}

_FRACTURE = (.23, .18, .94, .12, .36, .87, .31, .46,
             .14, .42, .73, .31, .26, .91, .23, .52)

_GRANITE = 0xC8C5C2


def _core(y, strike):
    dx, dz = strike
    return .5 + .105*dx*(y-.36), y, .5 + .105*dz*(y-.36)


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


def _rib(profile, x, z, crest, joint, strike, f):
    # The outermost point migrates up the wall along strike. A fracture
    # cuts several faces vertically instead of wrapping a ledge around
    # the entire owner. Keep every rib strictly ordered in its radial plane.
    dx, dz = strike
    along = .5 + dx*(x-.5) + dz*(z-.5)
    edge = x in (0, 1) or z in (0, 1)
    if profile in ("bed", "blade"):
        foot = (.972 if profile == "bed" else .836) - .035*f - .039*joint
        toe = .997 - .115*along - .106*joint
        face = .901 + .089*along - .21*joint - .048*f
        ridge = .816 + .163*along + .018*crest - .21*joint
        if edge:
            if along < .45:
                toe = 1.
            else:
                ridge = 1.
        # A short bevel terminates the wall at a nearly full bearing.
        # Its height varies independently on either side of the joint.
        rings = ((0., foot, .935),
                 (.045 + .17*f, toe, .96),
                 (.29 + .19*along + .085*crest, face, .985),
                 (.59 + .25*crest - .09*joint, ridge, .995),
                 (.955 + .033*crest - .12*joint, .824 + .077*along - .068*joint, .99),
                 (1., .765 + .047*crest - .035*joint, .98))
    else:
        # A low toe gives way to a slanted scarp and two uneven crests.
        # The upper section recedes on all sides, including the cleft.
        peak = .672 + .328*crest - .164*joint
        foot = (.88 if profile == "cap" else .944) - .032*f - .025*joint
        toe = 1. if edge else .89 + .062*crest - .055*joint
        rings = ((0., foot, .935),
                 (peak*(.07 + .11*f), toe, .958),
                 (peak*(.23 + .16*along), .874 + .088*crest - .08*joint, .973),
                 (peak*(.53 + .17*f), .84 + .114*crest - .105*joint, .99),
                 (peak*(.79 + .14*along), .743 + .17*crest - .15*joint, .98),
                 (peak, .451 + .22*crest - .13*joint, 1.))
    return [(_point(x, z, y, radius, strike), value*(1-.115*joint))
            for y, radius, value in rings]


def vertices(name):
    """Return Y-up WKM3 triangle vertices already rotated in the unit box."""
    if name not in NAMES:
        raise ValueError(f"unknown crag profile {name}")
    _, profile, turn = name.split("_")
    outline = _PROFILES[profile]
    cuts, strike, saddle = _STRATA[profile]
    ribs = [_rib(profile, u/100, v/100, crest/100, i in cuts, strike, _FRACTURE[i])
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
        tint = shade(_GRANITE, 1-.05*f, .27*(.46-f))
        for k in range(len(left)-1):
            face = (left[k], left[k+1], right[k+1], right[k])
            tex = tuple((uv[j], dip[j]-.81*p[1]) for j, (p, _) in zip(
                (i, i, i+1, i+1), face, strict=True))
            quad(out, *(p for p, _ in face), tint, uvs=tex,
                 colors=tuple(shade(tint, v) for _, v in face))
        crown = (left[-1], (_core(saddle, strike), .98 if saddle == 1 else .91), right[-1])
        triangle(out, *(p for p, _ in crown), tint,
                 uvs=tuple(_top_uv(p, strike) for p, _ in crown),
                 colors=tuple(shade(_GRANITE, v) for _, v in crown))
        triangle(out, left[0][0], right[0][0], _core(0, strike), 0xADA9A6)
    weld_normals(out, crease_cos=.945)
    # Studio embeds q0 and rotates it at placement. Rotate the finished
    # shell here too, so the grain on the exposed summit turns with it.
    for i, (x, y, z, nx, ny, nz, u, v, c) in enumerate(out):
        for _ in range(int(turn[1])):
            x, z, nx, nz = 1-z, x, -nz, nx
        out[i] = (x, y, z, nx, ny, nz, u, v, c)
    return out
