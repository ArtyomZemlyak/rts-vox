"""Optional WKM3 shore modules, fitted to one physical box after Studio yaw."""
from .geometry import quad, shade, triangle, weld_normals


# Raw block material -> profile names and (roughness, metal, WPK surface, flags).
# Sand borrows the fine grain of Stucco. The wood grain follows the long axis.
_GROUPS = (
    (10, "strand drift shoal berm", (.96, 0, 0, 0)),
    (2, "arm crown spall", (.9, 0, 12, 0)),
    (3, "bollard rim girder", (.65, .82, 3, 0)),
    (5, "log branch root stump snag pile fender boards", (.9, 0, 5, 0)),
)
OWNERS, MATERIALS = {}, {}
for _raw, _profiles, _surface in _GROUPS:
    for _name in _profiles.split():
        for _q in range(4):
            _key = f"shore_{_name}_q{_q}"
            OWNERS[_key], MATERIALS[_key] = _raw, _surface
NAMES = tuple(OWNERS)

# Counter-clockwise in the XZ plane. Include cardinal vertices for exact bounds.
_ROUND = ((.5, 0), (.75, .067), (.933, .25), (1, .5), (.933, .75), (.75, .933),
          (.5, 1), (.25, .933), (.067, .75), (0, .5), (.067, .25), (.25, .067))
_BARK = ((.48, 0), (.77, .055), (.91, .21), (1, .51), (.95, .78), (.72, .9),
         (.54, 1), (.29, .96), (.06, .74), (0, .52), (.09, .24), (.23, .095))
_SPLIT = (0, .66, .32, .73, .79, .08, .34, .69, 1, .55, .17, .6)


def _octagon(a):
    return ((a, 0), (1-a, 0), (1, a), (1, 1-a), (1-a, 1), (a, 1), (0, 1-a), (0, a))


def _loft(out, outline, sections, tint, *, end=None, grain=1, split=0, smooth=False):
    """Sweep sections of (height, diameter, exposure) with explicit UV seams."""
    n, start = len(outline), len(out)
    rings = []
    for t, scale, _ in sections:
        rings.append([(.5 + (x-.5)*scale, t - (split*_SPLIT[i] if t == 1 else 0),
                       .5 + (z-.5)*scale) for i, (x, z) in enumerate(outline)])
    for i in range(n):
        j = (i+1) % n
        tone = shade(tint, .89 + .14*_SPLIT[i]) if smooth else tint
        u, v = 2*i/n, 2*(i+1)/n
        for k, (a, b) in enumerate(zip(rings, rings[1:])):
            ca, cb = (shade(tone, section[2]) for section in sections[k:k+2])
            uv = ((u, a[i][1]*grain), (u, b[i][1]*grain),
                  (v, b[j][1]*grain), (v, a[j][1]*grain))
            quad(out, a[i], b[i], b[j], a[j], tint, colors=(ca, cb, cb, ca), uvs=uv)
    if smooth:
        weld_normals(out, start=start, crease_cos=.77)
    # The narrow sapwood ring and off-centre heart are part of the closed
    # broken face. Its edge follows the individual splinters of the stem.
    heart = (.53, 1-split*.61, .47)
    if end:
        inner = [tuple(.72*a + .28*b for a, b in zip(p, heart)) for p in rings[-1]]
    for i in range(n):
        j = (i+1) % n
        triangle(out, rings[0][i], rings[0][j], (.5, 0, .5), shade(tint, .64))
        if end:
            edge = shade(end, .66)
            quad(out, rings[-1][i], inner[i], inner[j], rings[-1][j], end,
                 colors=(edge, end, end, edge))
            triangle(out, inner[i], heart, inner[j], shade(end, .8 + .09*_SPLIT[i]))
        else:
            triangle(out, rings[-1][i], (.5, 1-split*.61, .5), rings[-1][j], tint)


def _timber(out, profile):
    if profile == "boards":
        # Twelve individually bevelled boards along X. Leave 8 mm of air at
        # each joint on the 3 m deck, with outer edges flush to the footprint.
        tones = (1, .86, .95, .9, .82, .98, .89, .94, .845, .97, .9, .96)
        for i, value in enumerate(tones):
            start = len(out)
            _loft(out, _octagon(.105), ((0, 1, .79), (1, 1, 1)), shade(0xFFFBED, value))
            left = (i + (.016 if i else 0))/12
            right = (i+1 - (.016 if i < 11 else 0))/12
            for k in range(start, len(out)):
                x, y, z, nx, ny, nz, u, v, c = out[k]
                # The section becomes non-square after mapping to this plank.
                nz /= right-left
                length = (nx*nx + ny*ny + nz*nz)**.5
                out[k] = (x, y, left+(right-left)*z, nx/length, ny/length, nz/length,
                          u*.26 + .17*i, v*1.8, shade(c, 1-.32*x))
    elif profile == "pile":
        _loft(out, _ROUND, ((0, .96, .47), (.29, .96, .57), (.38, .95, .86),
                            (.82, .92, 1), (.85, 1, .7), (.94, 1, .84), (1, .96, 1)),
              0xF2EBDB, grain=1.5, smooth=True)
    elif profile == "fender":
        _loft(out, _octagon(.15), ((0, .85, .58), (.045, 1, .74), (.89, 1, 1),
                                   (.97, .94, .84), (1, .78, 1)), 0xEFECDD)
    elif profile in ("branch", "root"):
        # Both roots grow away from the flat end. Branches expose splinters.
        root = profile == "root"
        _loft(out, _BARK, ((0, 1, .62), (.50, .91 if root else 1, .79), (.70, .79, .95),
                           (1, .61 if root else .8, 1)), 0xEEDCC4, end=0xFFF2BD,
              split=.10 if root else .23, smooth=True)
    else:
        # Wide rooted foot and fractured lip. A standing snag needs a flat
        # socket for the separate surviving trunk volume above it.
        log = profile == "log"
        layers = ((0, .93, .86), (.06, 1, .95), (7/31, 1, 1),
                  (22/31, 1, .89), (.86, .91, .96), (1, .84, 1.05)) if log else (
                  (0, 1, .58), (.22, 1, .75), (.43, .88, .89), (.71, .86, 1), (1, .83, .88))
        _loft(out, _BARK, layers, 0xF5EAD5, grain=2.6 if log else 1,
              end=0xFFF9D7, split={"log": .06, "stump": .23, "snag": 0}[profile], smooth=True)


def _armor(out, profile):
    # Independent castings. Each transverse member has two raked feet and
    # a broad flat socket for the next member. In arm space +X points down.
    # Stations are (length, diameter, centre X/Z, relative value).
    arm, broken = profile == "arm", profile == "spall"
    if arm:
        stations = ((0, .47, .68, .30, .83), (.024, .56, .68, .30, 1.05),
                    (.103, .60, .66, .35, .90), (.28, .86, .56, .46, .96),
                    (.36, 1, .5, .5, 1), (.64, 1, .5, .5, .93),
                    (.86, .66, .64, .64, .86), (.973, .57, .71, .70, 1.04),
                    (1, .45, .71, .70, .8))
    elif broken:
        stations = ((0, 1, .5, .5, .81), (.14, .98, .5, .5, .92),
                    (.32, .95, .51, .51, 1), (.42, .85, .52, .5, .73),
                    (1, .76, .55, .48, .93))
    else:
        stations = ((0, 1, .5, .5, .84), (.16, .90, .54, .47, .98),
                    (.78, .58, .68, .34, .89), (.945, .54, .72, .32, 1.06),
                    (1, .43, .72, .32, .93))
    outline = _octagon(.285)
    rings = []
    for t, d, cx, cz, _ in stations:
        ring = []
        for i, (x, z) in enumerate(outline):
            cut = .51*_SPLIT[i] if broken else .135*z if not arm else 0
            # Cant the entire bevel together with the cast face.
            y = t - (cut if t == 1 or (not broken and t == .945) else 0)
            ring.append((cx + d*(x-.5), y, cz + d*(z-.5)))
        rings.append(ring)
    body = 0xD6D3C7 if broken else 0xEAE7DD
    _, _, cx, cz, _ = stations[-1]
    top = (cx, 1-(.26 if broken else .0675 if not arm else 0), cz)
    root = (stations[0][2], 0, stations[0][3])
    for i in range(8):
        j = (i+1) % 8
        # Tidal stain follows the underside of the arms, never the yaw.
        a, b = (1-.27*outline[q][0]**3 if arm else 1 for q in (i, j))
        for k, (lo, hi) in enumerate(zip(rings, rings[1:])):
            s, t = stations[k][0], stations[k+1][0]
            v, w = stations[k][-1], stations[k+1][-1]
            u = i/5
            quad(out, lo[i], hi[i], hi[j], lo[j], body,
                 colors=tuple(shade(body, f) for f in (v*a, w*a, w*b, v*b)),
                 uvs=((u, s), (u, t), (u+.2, t), (u+.2, s)))
        triangle(out, rings[0][i], rings[0][j], root, shade(body, .79))
        triangle(out, rings[-1][i], top, rings[-1][j],
                 shade(body, .77+.24*_SPLIT[i]) if broken else 0xD5D1C3)
    weld_normals(out, crease_cos=.91)


def _hardware(out, profile):
    if profile in ("arm", "crown", "spall"):
        _armor(out, profile)
    elif profile == "girder":
        _loft(out, _octagon(.12), ((0, .89, .68), (.025, 1, .96), (.975, 1, .96),
                                   (1, .89, .68)), 0xB1C1D1)
    elif profile == "bollard":
        _loft(out, _ROUND, ((0, 1, .59), (.18, 1, .77), (.31, .82, .93),
                            (.76, .8, .8), (1, .97, 1)), 0x9DADB9, smooth=True)
    elif profile == "rim":
        _loft(out, _ROUND, ((0, .83, .51), (.25, 1, .86), (.76, 1, .92),
                            (1, .87, 1)), 0xF0C06C, smooth=True)


_WASH = {
    # The longer alternate drift brings its sides back to the adjacent
    # strand. The short upper bank breaks earlier at the left shoulder.
    # In order: high bench, lip, wet edge, lateral slide at the toe.
    "strand": ((.26, .21, .18, .195, .22, .27, .31),
               (.54, .59, .64, .65, .66, .59, .54),
               (.81, .87, .92, .97, 1, .96, .84),
               (0, .014, .048, .056, .027, .006, 0)),
    "drift": ((.31, .25, .24, .205, .18, .19, .26),
              (.48, .61, .67, .71, .69, .61, .48),
              (.69, .86, 1, .965, .87, .76, .67),
              (0, -.021, -.07, -.04, -.005, .02, 0)),
    "shoal": ((.29, .25, .195, .18, .22, .25, .29),
              (.52, .67, .88, .925, .87, .70, .52),
              (.72, .86, .97, 1, .96, .83, .72),
              (0, .023, 0, -.022, .01, -.027, 0)),
    "berm": ((.18, .14, .10, .12, .11, .16, .18),
             (.4, .53, .62, .69, .72, .54, .4),
             (.66, .81, .94, .98, 1, .88, .66),
             (0, -.027, -.055, -.03, .05, .035, 0)),
}


def _sand(out, profile):
    # 28 surface points and 19 on the sole. The high part of the beach
    # meets its neighbours flush. Only a thin skirt survives at the toe.
    bench, lip, toe, slide = _WASH[profile]
    berm = profile == "berm"
    rows, colors = [[], [], [], []], [[], [], [], []]
    for i, x in enumerate((0, .145, .31, .485, .68, .84, 1)):
        edge = i in (0, 6)
        f = _SPLIT[i+3 if profile == "drift" else i]
        # The lower bench carries the next owner all the way to z=0.
        # Only the exposed upper bank slopes down at the back.
        y = .61 if edge and berm else 1
        curl = .035*(1-2*x) if edge else 0
        back = (x+curl, .14+.14*f, bench[i]-.10, .77+.07*f) if berm else (x, 1, 0, .89)
        for k, (px, h, z, light) in enumerate((
                back,
                (x, 1, bench[i], .95+.03*f),
                (x+.32*slide[i], y, lip[i], .87+.09*f),
                (x+slide[i]+curl, .025+.034*f, toe[i], .60+.09*f))):
            rows[k].append((px, h, z))
            colors[k].append(shade(0xE8D5B5, light))
    for k in range(3):
        for i in range(6):
            ids = ((k, i), (k+1, i), (k+1, i+1), (k, i+1))
            points = [rows[r][c] for r, c in ids]
            quad(out, *points, 0, uvs=[(.83*x+.21*z, 1.73*z-.09*x) for x, _, z in points],
                 colors=tuple(colors[r][c] for r, c in ids))
    weld_normals(out, crease_cos=.23)
    border = rows[0] + [r[-1] for r in rows[1:3]] + rows[3][::-1] + [r[0] for r in rows[2:0:-1]]
    for a, b in zip(border, border[1:] + border[:1]):
        p, q = (a[0], 0, a[2]), (b[0], 0, b[2])
        quad(out, p, a, b, q, 0xAA9475)
        triangle(out, p, q, (.5, 0, .42), 0x877356)


def vertices(name):
    """Y-up (x,y,z,nx,ny,nz,u,v,rgb), one triangle per three entries."""
    if name not in OWNERS:
        raise ValueError(f"unknown shore module {name}")
    _, profile, turn = name.split("_")
    out = []
    if OWNERS[name] == 10:
        _sand(out, profile)
    elif OWNERS[name] == 5:
        _timber(out, profile)
    else:
        _hardware(out, profile)
    for i, (x, y, z, nx, ny, nz, u, v, c) in enumerate(out):
        if profile in ("log", "root", "arm", "boards", "girder"):
            x, y, nx, ny = y, 1-x, ny, -nx
        for _ in range(int(turn[1])):
            x, z, nx, nz = 1-z, x, -nz, nx
        out[i] = (x, y, z, nx, ny, nz, u, v, c)
    return out
