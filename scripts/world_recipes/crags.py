"""Optional WKM3 stone owners. One closed shell per half-open physical box."""
from .geometry import quad, shade, triangle, weld_normals


# Sixteen rays about the centre. Each plan cuts at least two open joints
# through a long wall. The same joints run the full height of that owner.
_PROFILES = {
    "bed": ((12, 2), (38, 0), (45, 9), (50, 2), (84, 4), (100, 21),
            (95, 55), (98, 79), (83, 97), (56, 100), (39, 94), (14, 96),
            (2, 82), (0, 51), (9, 42), (3, 31)),
    "blade": ((6, 19), (30, 0), (74, 4), (94, 13), (100, 43), (89, 51),
              (97, 58), (93, 89), (77, 100), (43, 94), (14, 97), (3, 78),
              (0, 53), (8, 45), (2, 40), (4, 32)),
    "cap": ((18, 0), (39, 4), (47, 12), (53, 3), (82, 4), (100, 26),
            (93, 61), (96, 80), (77, 94), (45, 100), (32, 90), (20, 95),
            (0, 80), (4, 53), (1, 30), (8, 21)),
    "chip": ((20, 4), (58, 0), (67, 7), (76, 4), (91, 12), (100, 30),
             (96, 52), (89, 64), (90, 80), (64, 100), (36, 95), (11, 87),
             (0, 63), (4, 30), (8, 13), (14, 11)),
}
NAMES = tuple(f"crag_{kind}_q{turn}" for kind in _PROFILES for turn in range(4))

_FRACTURE = (.23, .18, .94, .12, .36, .87, .31, .46,
             .14, .42, .73, .31, .26, .91, .23, .52)


def _rib(profile, x, z, f):
    # Tilt the principal fracture across the whole face. Its opening fades
    # away along strike. Broad plates meet on the bed/blade, whereas a cap
    # exposes a sloping summit and the loose chips have a broken low edge.
    terminal = profile in ("cap", "chip")
    strike = .63*x + .37*z if profile in ("bed", "cap") else .67*(1-z) + .33*x
    if profile == "chip":
        strike = 1-strike
    dip = .24 + .39*strike + .05*f
    erosion = (1-strike)*(.12 + .14*f)
    shoulder = (.52 + .32*strike if terminal else .95 - .58*erosion) + .04*(1-f)
    peak = .76 + .23*strike if terminal else 1
    # (elevation, radial scale, relative value). Full extent at the foot
    # of the scarp. Keep the bearing light near adjoining strata.
    return ((0, 1-.045*f, .77 if profile in ("bed", "chip") else .9),
            (.105+.06*f, 1, .91),
            (dip, 1-.38*erosion-.026*f, .91-.16*f),
            (dip+.05+.048*f, 1-.55*erosion-.065*f, .96-.06*f),
            (shoulder, 1-erosion-.052*f, .99),
            (peak, (.71-.17*f if terminal else .91-.07*f)-.55*erosion, 1))


def vertices(name):
    """Return Y-up WKM3 triangle vertices already rotated in the unit box."""
    if name not in NAMES:
        raise ValueError(f"unknown crag profile {name}")
    _, profile, turn = name.split("_")
    outline = _PROFILES[profile]
    ribs, uv = [], [0.]
    for i, ((u, v), f) in enumerate(zip(outline, _FRACTURE, strict=True)):
        rib = []
        for y, radius, value in _rib(profile, .01*u, .01*v, f):
            x, z = .5 + .01*(u-50)*radius, .5 + .01*(v-50)*radius
            rib.append(((x, y, z), value))
        ribs.append(rib)
        # Unwrap the perimeter once. Planar projection on individual faces
        # restarts and stretches the grain across the vertical clefts.
        a, b = outline[(i+1) % len(outline)]
        uv.append(uv[-1]+.008*((a-u)**2 + (b-v)**2)**.5)

    out = []
    for i, left in enumerate(ribs):
        right = ribs[(i+1) % len(ribs)]
        f = _FRACTURE[i]
        tint = shade(0xE4E0D9, 1-.15*f, .46-f)
        for k in range(len(left)-1):
            face = (left[k], left[k+1], right[k+1], right[k])
            tex = tuple((s, -.81*p[1]+.17*s) for s, (p, _) in zip(
                (uv[i], uv[i], uv[i+1], uv[i+1]), face, strict=True))
            quad(out, *(p for p, _ in face), tint, uvs=tex,
                 colors=tuple(shade(tint, v) for _, v in face))
        triangle(out, left[-1][0], (.5, 1, .5), right[-1][0], 0xEAE6DA,
                 uv_scale=(.87, .87))
        triangle(out, left[0][0], right[0][0], (.5, 0, .5), 0x877D74)
    weld_normals(out, crease_cos=.945)
    # Studio embeds q0 and rotates it at placement. Rotate the finished
    # shell here too, so the grain on the exposed summit turns with it.
    for i, (x, y, z, nx, ny, nz, u, v, c) in enumerate(out):
        for _ in range(int(turn[1])):
            x, z, nx, nz = 1-z, x, -nz, nx
        out[i] = (x, y, z, nx, ny, nz, u, v, c)
    return out
