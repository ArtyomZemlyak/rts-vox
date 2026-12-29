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
    "blade": ((8, 7, 81), (37, 0, 100), (44, 3, 12), (49, 1, 95),
              (81, 4, 76), (98, 24, 65), (100, 46, 48), (95, 83, 23),
              (84, 97, 19), (65, 100, 48), (60, 96, 11), (54, 99, 86),
              (11, 92, 70), (0, 75, 38), (3, 48, 60), (4, 22, 74)),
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
    "blade": ((2, 10), (.28, -.70), 1.),
    "cap": ((2, 10), (.35, -.55), .82),
    "chip": ((5, 13), (-.57, .43), .78),
}

_FRACTURE = (.23, .18, .94, .12, .36, .87, .31, .46,
             .14, .42, .73, .31, .26, .91, .23, .52)

_GRANITE = 0xC8C5C2

_RAKE = {
    "bed": (.60, -.084, -.051),
    "blade": (.43, .103, .075),
    "cap": (.56, -.074, -.048),
    "chip": (.48, -.061, -.064),
}


def _core(y, strike):
    dx, dz = strike
    return .5 + .105*dx*(y-.36), y, .5 + .105*dz*(y-.36)


def _point(x, z, y, radius, strike):
    # Lay out the rib before raking the wall. Measure its reach in the
    # available box, preserving the bevel at the corners.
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


def _rake(profile, p):
    # Kink the fracture through the interior, leaving both bearing planes
    # and all four box limits fixed. Adjacent tiers lean in opposing directions.
    x, y, z = p
    hinge, dx, dz = _RAKE[profile]
    t = min(y/hinge, (1-y)/(1-hinge))
    return x + 4*x*(1-x)*t*dx, y, z + 4*z*(1-z)*t*dz


def _rib(profile, x, z, crest, joint, strike, f):
    # The long faces run from their bearing to an inclined break in the
    # body of the stone. No outward bevel immediately above a stack joint.
    dx, dz = strike
    along = .5 + dx*(x-.5) + dz*(z-.5)
    edge = x in (0, 1) or z in (0, 1)
    if profile in ("bed", "blade"):
        bed = profile == "bed"
        foot = (.972 if bed else .831) - .035*f - .039*joint
        seat = .772 + .047*crest - .035*joint
        # Two opposing fracture planes. The central cleft is deep in the
        # wall but dies out at the horizontal seat. The bed exposes most
        # of the low side and the blade most of the opposite high side.
        dip = along if bed else 1-along
        split = .24 + .38*dip + .09*crest
        rise = split + .17 + .08*(1-crest)
        front = (.975-.105*dip if bed else .864+.094*dip) - .29*joint
        back = (.828+.135*dip if bed else .965-.143*dip) - .235*joint
        if edge:
            if dip < .48:
                front = 1.
            else:
                back = 1.
        # Carry each long facet all the way into the join. Offset the
        # neighbours of the cleft to leave a chipped, diagonal shoulder.
        flank = foot + .38*(front-foot) - .043*(1-crest)
        brow = max(seat, back + .65*(seat-back) - .054*f)
        rings = ((0., foot, .96),
                 (.38*split, flank, .97),
                 (split, front, .995),
                 (rise, back, .973),
                 (rise + .65*(1-rise), brow, .99),
                 (1., seat, .98))
    else:
        # Split the crown along the same joint. A steep exposed edge
        # reaches the bounds inside the mass, not at a projecting toe.
        peak = .63 + .37*crest - .184*joint
        foot = (.88 if profile == "cap" else .944) - .032*f - .025*joint
        reach = 1. if edge else .933 + .053*crest - .145*joint
        scarp = .45 + .26*along
        rings = ((0., foot, .96),
                 (peak*scarp*.53, foot + .38*(reach-foot), .97),
                 (peak*scarp, reach, .995),
                 (peak*(.75 + .11*along), .80 + .15*crest - .16*joint, .99),
                 (peak*(.89 + .063*along), .604 + .24*crest - .21*joint, .984),
                 (peak, .376 + .29*crest - .11*joint, 1.))
    return [(_rake(profile, _point(x, z, y, radius, strike)), value*(1-.105*joint))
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
    summit = _rake(profile, _core(saddle, strike))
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
        crown = (left[-1], (summit, .98 if saddle == 1 else .91), right[-1])
        triangle(out, *(p for p, _ in crown), tint,
                 uvs=tuple(_top_uv(p, strike) for p, _ in crown),
                 colors=tuple(shade(_GRANITE, v) for _, v in crown))
        triangle(out, left[0][0], right[0][0], _core(0, strike), 0xADA9A6)
    weld_normals(out, crease_cos=.992)
    # Studio embeds q0 and rotates it at placement. Rotate the finished
    # shell here too, so the grain on the exposed summit turns with it.
    for i, (x, y, z, nx, ny, nz, u, v, c) in enumerate(out):
        for _ in range(int(turn[1])):
            x, z, nx, nz = 1-z, x, -nz, nx
        out[i] = (x, y, z, nx, ny, nz, u, v, c)
    return out
