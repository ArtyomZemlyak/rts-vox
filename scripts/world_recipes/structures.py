"""Optional WKM3 architectural profiles. Design in decimetres, emit unit owners.

A profile works on one existing destructible block. The small component
library below is shared by the seven Studio buildings. Never add collision
volume or borrow a neighbour's footprint to fit a detail.
"""
from math import cos, hypot, sin, tau

from .geometry import quad, shade, triangle, weld_normals


# Base-colour multipliers for the existing WPK3 surfaces. Keep dark recesses
# distinct from surfaces facing away from the sun.
CORE, JOINT, SLATE = 0x3D4A56, 0x586573, 0x8494A1
ALLOY, ENAMEL, CHALK = 0xC3D0D3, 0xE7E8DA, 0xF2EEDF
AMBER, COPPER, LENS = 0xFFBF57, 0xDB8247, 0xA7E5F1
UV = (.095, .095)


def _oct(w, d, r):
    r = min(r, w*.43, d*.43)
    return ((r, 0), (w-r, 0), (w, r), (w, d-r), (w-r, d), (r, d), (0, d-r), (0, r))


def _loft(out, rings, tints, smooth=False, uv=UV, roll=False):
    """Closed Y-up loft. Each XZ section is convex and has the same winding."""
    start, n = len(out), len(rings[0])
    for k, (low, high) in enumerate(zip(rings, rings[1:])):
        for i in range(n):
            j = (i+1) % n
            a, b = tints[k:k+2]
            quad(out, low[i], high[i], high[j], low[j], a, colors=(a, b, b, a), uv_scale=uv)
    if smooth:
        weld_normals(out, start, crease_cos=.79)
    if roll:
        # At the two bevels favour the adjacent broad face. Keep the flat
        # panel perfectly flat and retain a crisp crease at vertical corners.
        for v in range(start, len(out)):
            x, y, z, nx, ny, nz, u, t, color = out[v]
            if abs(ny) < .001:
                continue
            if y in (rings[0][0][1], rings[-1][0][1]):
                nx *= .18
                nz *= .18
            else:
                ny *= .18
            length = hypot(nx, ny, nz)
            out[v] = (x, y, z, nx/length, ny/length, nz/length, u, t, color)
    for ring, tone, top in ((rings[0], tints[0], False), (rings[-1], tints[-1], True)):
        center = tuple(sum(axis)/n for axis in zip(*ring))
        for i, a in enumerate(ring):
            b = ring[(i+1) % n]
            triangle(out, a, center if top else b, b if top else center, tone, uv_scale=uv)


def _plate(out, lo, hi, tone, cut=.35, lip=0, *, uv=UV):
    """Eight-sided plate with a rolled return. No separate decals."""
    x, y, z = lo
    w, h, d = (b-a for a, b in zip(lo, hi))
    if min(w, h, d) <= 0:
        raise ValueError(f"empty component: {lo}, {hi}")
    lip = min(lip, .32*h, .22*w, .22*d)
    steps = [(0, lip, .64), (h, lip, 1)]
    if lip:
        steps[1:1] = [(lip, 0, .82), (h-lip, 0, .96)]
    rings = [[(x+s+u, y+t, z+s+v) for u, v in _oct(w-2*s, d-2*s, cut)]
             for t, s, _ in steps]
    _loft(out, rings, [shade(tone, f) for _, _, f in steps], uv=uv, roll=bool(lip))


def _stack(out, w, d, sections, cut=.18, *, uv=UV):
    """Tapered plinth, bearing, or cabin. Diameters are fractions of the footprint."""
    rings = [[(u+(1-a)*w/2, y, v+(1-b)*d/2) for u, v in _oct(w*a, d*b, cut*min(w, d))]
             for y, a, b, _ in sections]
    _loft(out, rings, [t[-1] for t in sections], uv=uv)


def _lathe(out, x, z, sections, n=12, *, uv=UV):
    rings = [[(x+r*cos(i*tau/n), t, z+r*sin(i*tau/n)) for i in range(n)]
             for t, r, _ in sections]
    _loft(out, rings, [s[2] for s in sections], smooth=True, uv=uv)


def _bar(out, lo, hi, tone, cut=.28):
    """Low-complexity extrusion for ribs and machined inserts."""
    _plate(out, lo, hi, tone, cut)


def _fan(out, x, z, bottom, top, r):
    """Recessed axial cooler with a machined rim and skewed blade crowns."""
    h = top-bottom
    _lathe(out, x, z, ((bottom, r, JOINT), (bottom+h*.68, r, SLATE),
                       (top, r*.94, ALLOY), (top-h*.12, r*.82, SLATE),
                       (bottom+h*.38, r*.79, CORE)), 16)
    y = bottom+h*.36
    for i in range(8):
        a = tau*i/8
        outline = [(x+r*s*cos(a+b), z+r*s*sin(a+b))
                   for s, b in ((.23, 0), (.77, .27), (.77, .63), (.23, .49))]
        rings = [[(u, t, v) for u, v in outline] for t in (y, top-h*.26)]
        _loft(out, rings, (CORE, SLATE))
    _lathe(out, x, z, ((y, r*.26, JOINT), (top-h*.1, r*.2, AMBER)), 8)


def _slab(out, w, h, d, style):
    # Flush or overhung bearings. The upper step is wide enough for the
    # next block, even when an adjoining collar or fin is independently lost.
    seat = h*.93 if style == "base" else h
    _stack(out, w, d, ((0, .96, .93, JOINT), (.14*h, 1, 1, SLATE),
                        (.32*h, 1, 1, ALLOY), (.4*h, .955, .89, JOINT),
                        (.81*h, .955, .89, ENAMEL), (seat, .91, .82, CHALK)), .115)
    if style == "base":
        _plate(out, (.18*w, h*.87, .26*d), (.82*w, h, .74*d), ALLOY, .92, .09)
        for x in (.18*w, .82*w):
            for z in (.17*d, .83*d):
                _lathe(out, x, z, ((h*.89, .87, JOINT), (h, .76, SLATE)), 8)
    if style == "cantilever":
        for z in (0, .90*d):
            for x in (.13*w, .67*w):
                _bar(out, (x, h*.54, z), (x+.19*w, h*.85, z+.10*d), AMBER)


def _pier(out, w, h, d, style):
    _stack(out, w, d, ((0, 1, 1, SLATE), (h*.11, 1, 1, ALLOY),
                        (h*.19, .82, .81, ENAMEL), (h*.23, .72, .76, JOINT),
                        (h*.72, .72, .76, ALLOY), (h*.86, .94, .94, CHALK),
                        (h*.92, .94, .94, SLATE), (h, 1, 1, ENAMEL)), .16)
    # Deep vertical reveals, a service hatch and recessed locking shoulders.
    for z in (.05*d, .84*d):
        _plate(out, (.32*w, h*.20, z), (.68*w, h*.79, z+.11*d), CORE, .29, .1)
        _bar(out, (.39*w, h*.26, z-.03*d), (.61*w, h*.71, z+.14*d), SLATE)
    for x in (.03*w, .8*w):
        _plate(out, (x, h*.14, .33*d), (x+.17*w, h*.83, .67*d), ENAMEL, .46, .2)
    if style in ("gate", "corner"):
        _bar(out, (.17*w, h*.74, .02*d), (.83*w, h*.8, .98*d), AMBER)
    if style == "gate":
        _plate(out, (.075*w, 20.5, .84*d), (.925*w, 24.6, d), CORE, .25, .16)
    elif style == "corner":
        _plate(out, (9, 2.8, 3.7), (12, 21, 8.3), SLATE, .38, .18)
        _plate(out, (3.7, 2.8, 9), (8.3, 21, 12), SLATE, .38, .18)
    if style == "tower":
        for j in range(4):
            _bar(out, (3, 8+2*j, .35), (13, 8.63+2*j, 2), ALLOY)


def _column(out, w, h, d, style):
    if style == "mast":
        _lathe(out, w/2, d/2, ((0, w*.5, JOINT), (.16*h, w*.5, SLATE),
                              (.29*h, w*.32, ALLOY), (.76*h, w*.32, ENAMEL),
                              (.82*h, w*.46, JOINT), (h, w*.46, AMBER)))
        return
    _stack(out, w, d, ((0, 1, 1, SLATE), (.12*h, 1, 1, ALLOY),
                        (.26*h, .72, .8, JOINT), (.77*h, .72, .8, SLATE),
                        (.89*h, 1, 1, ENAMEL), (h, .91, .91, ALLOY)), .15)
    if style == "post":
        return
    _plate(out, (.26*w, .15*h, .035*d), (.74*w, .87*h, .24*d), ALLOY, .22, .12)
    _bar(out, (.35*w, .57*h, 0), (.65*w, .72*h, .29*d), AMBER)
    if style == "yoke":
        for x in (.04*w, .75*w):
            _plate(out, (x, .09*h, d*.23), (x+.21*w, .94*h, d*.77), ENAMEL, .4, .25)


def _beam(out, w, h, d, style):
    if style == "rail":
        _plate(out, (0, 0, .08), (w, h, d-.08), ALLOY, .25, .22)
        for x in (3, 23, 43):
            _bar(out, (x, .35, 0), (x+2, 1.7, d), AMBER)
        return
    _plate(out, (0, 0, 0), (w, .23*h, d), SLATE, .4, .14)
    _plate(out, (.01*w, .20*h, .12*d), (.99*w, .82*h, .88*d), CORE, .38, .18)
    _plate(out, (0, .8*h, 0), (w, h, d), ALLOY, .45, .14)
    n = 6 if w > 44 else 3
    for i in range(n):
        a = w*(i+.075)/n
        b = w*(i+.925)/n
        _plate(out, (a, h*.26, .04*d), (b, h*.74, .96*d),
               AMBER if i in (0, n-1) else SLATE, .38, .17)
    if style == "portal":
        for i in range(4):
            _bar(out, (25+i*3.7, 2, .05), (27+i*3.7, 4, 1), ENAMEL)


def _facade(out, w, h, d, style):
    # Slab seams are recessed into a common dark structural web.
    _plate(out, (0, 0, .16*d), (w, h, .84*d), JOINT, .32, .15)
    n = {"hangar": 3, "door": 2, "gate": 2, "wall": 3, "strip": 4}[style]
    for i in range(n):
        a, b = (i+.022)*w/n, (i+.978)*w/n
        front = 0 if style in ("wall", "strip") else .07*d
        _plate(out, (a, .05*h, front), (b, .94*h, d), ALLOY if i % 2 else ENAMEL, .45, .21)
    if style in ("wall", "strip"):
        return
    for i in range(n):
        a, b = (i+.11)*w/n, (i+.89)*w/n
        for j in range(4 if style == "hangar" else 2):
            y = h*(.56 + j*.09)
            _bar(out, (a, y, 0), (b, y+.04*h, d*.17), JOINT)
        if style == "hangar":
            _plate(out, (a, .11*h, .04*d), (b, .43*h, .15*d), SLATE, .3, .12)
            _bar(out, (a+.6, .14*h, 0), (a+1.5, .4*h, .12*d), AMBER)
        else:
            _bar(out, (a, .13*h, .015*d), (b, .19*h, d*.2), AMBER)
            x = b-1.5 if i == 0 else a
            _bar(out, (x, .29*h, 0), (x+1.5, .53*h, d*.18), CORE)


def _roof(out, w, h, d, style):
    if style == "road":
        # A through slab with full-height X ends keeps repeated spans flush.
        _plate(out, (0, 0, 0), (w, h*.83, d), JOINT, .25)
        for i in range(4):
            _bar(out, (12*i+.08, h*.79, 1.5), (12*i+11.92, h, d-1.5), SLATE, .1)
        for z in (0, d-1.46):
            _bar(out, (0, h*.77, z), (w, h, z+1.46), CHALK, .14)
        return
    # Wing cladding, a central hatch or a louvred cooling enclosure.
    _stack(out, w, d, ((0, .92, .83, JOINT), (.22*h, 1, 1, SLATE),
                        (.51*h, .99, .97, ALLOY), (.62*h, .92, .87, CORE)), .10)
    if style == "wing":
        for i in range(5):
            a, b = 12*i+.52, 12*i+11.48
            _plate(out, (a, h*.52, 1.6), (b, h*.94, d-1.1),
                   CHALK if i % 2 else ENAMEL, .64, .25)
        for i in range(4):
            x = 12*(i+1)
            _bar(out, (x-.32, h*.56, 1.2), (x+.32, h, d-.92), SLATE)
    elif style == "ridge":
        for z in (2, 10):
            _plate(out, (3, h*.56, z), (w-3, h, z+4), ENAMEL, .74, .18)
        for x in range(5, 49, 4):
            _bar(out, (x, h*.58, 6.35), (x+1.7, h*.92, 9.65), SLATE)
    elif style == "cabin":
        _plate(out, (3, h*.55, 3), (25.5, h, d-3), CHALK, 2.5, .33)
        for z in (4, 20):
            _plate(out, (26, h*.57, z), (39, h, z+12), ALLOY, 1.4, .34)
        _bar(out, (28, h*.54, 16.6), (37, h*.95, 19.4), AMBER)
    else:
        _fan(out, 11.5, 11, h*.56, h, 5.8)
        for z in (2.25, 16.25):
            _plate(out, (3.2, .54*h, z), (7.8, h, z+4.5), ENAMEL, .64, .23)
        for z in (2.5, d-4.1):
            _bar(out, (9, .56*h, z), (w-3, .87*h, z+1.6), ALLOY)


def _glass(out, w, h, d, style):
    if style in ("lamp", "sensor"):
        # A short optical barrel and its annular seal.
        if style == "lamp":
            _lathe(out, w/2, d/2, ((0, .48*w, CORE), (.14*h, .5*w, JOINT),
                                   (.21*h, .42*w, AMBER), (.78*h, .42*w, AMBER),
                                   (.88*h, .5*w, SLATE), (h, .39*w, JOINT)), uv=(.044, .044))
        else:
            _stack(out, w, d, ((0, .72, .72, CORE), (.15*h, 1, 1, SLATE),
                               (.25*h, .98, .98, LENS), (.74*h, .98, .98, LENS),
                               (.89*h, 1, 1, SLATE), (h, .69, .69, CORE)), .29, uv=(.035, .03))
        return
    # Broad pilot-house facets tilt out towards a dark drip edge.
    _stack(out, w, d, ((0, .93, .89, CORE), (.10*h, .93, .91, SLATE),
                        (.16*h, .92, .90, 0x6C97AC), (.80*h, .98, .98, LENS),
                        (.89*h, 1, 1, JOINT), (h, .98, .98, CORE)),
           .19 if style == "cabin" else .095, uv=(.041, .034))
    if style in ("cabin", "lantern"):
        for x in (w*.27, w*.5, w*.73):
            for z in (0, d*.92):
                _bar(out, (x-.18, h*.1, z), (x+.18, h*.855, z+.08*d), CORE, .07)


def _mechanism(out, w, h, d, style):
    if style == "azimuth":
        _plate(out, (0, 0, 0), (w, .24*h, d), SLATE, 1.7, .28)
        _lathe(out, w/2, d/2, ((h*.2, w*.48, CORE), (h*.41, w*.48, ALLOY),
                              (h*.51, w*.43, JOINT), (h*.62, w*.43, AMBER),
                              (h*.67, w*.5, SLATE), (h, w*.47, ENAMEL)), 16)
        for z in (.8, d-4.7):
            _plate(out, (0, .88, z), (w-3, h, z+3.9), ALLOY, .59, .35)
        return
    if style == "vane":
        _stack(out, w, d, ((0, 1, 1, CORE), (.12*h, .88, .99, SLATE),
                            (.86*h, .63, .8, ALLOY), (h, .52, .7, ENAMEL)))
        return
    if style == "feed":
        _plate(out, (0, .32, .32), (w, h-.32, d-.32), ALLOY, .2, .14)
        for x in (1, 14):
            _plate(out, (x, 0, 0), (x+2, h, d), SLATE, .24, .23)
        return
    if style == "rim":
        _plate(out, (0, .06, .03), (w, h-.06, d-.03), ENAMEL, .28, .13)
        for x in (.15*w, .75*w):
            _bar(out, (x, 0, 0), (x+.1*w, h, d), COPPER, .14)
        return
    # Tower's ventilated skirt. Alternate pale outer shields and deep slots.
    _stack(out, w, d, ((0, .69, .68, CORE), (.32*h, .88, .8, SLATE),
                        (.81*h, 1, 1, ALLOY), (h, .97, .92, JOINT)))
    for x in (.23*w, .43*w, .63*w):
        for z in (.07*d, .79*d):
            _plate(out, (x, h*.16, z), (x+w*.14, h*.76, z+.14*d), ENAMEL, .42, .13)


def _reflector(out, w, h, d, style):
    """Five individually closed slices of a +X collector. The lips end at
    x=5 for the physical rim. The two yokes seat on the central backing."""
    center = style == "focus"
    wing = style.startswith("wing")
    # Paired narrow columns are physical rebates between reflector tiles.
    columns = (0, .21, .24, .48, .52, .76, .79, 1) if center else (0, .46, .54, 1)
    rows = (0, .09, .32, .35, .65, .68, .89, .945, 1)
    front, back = [], []
    for j, y in enumerate(rows):
        a, b = [], []
        for i, z in enumerate(columns):
            s = abs(2*z-1) if center else (z if style.endswith("r") else 1-z)
            if center:
                if i in (3, 4):
                    s = 0
                face, rear = 3.25+1.75*s*s, 1.64*s*s
            elif wing:
                face, rear = 1.48+3.52*s, 2.44*s
            else:
                face, rear = 2.35+2.65*s, 3.74*s
            # Preserve the top bearing surface while raking back the lower
            # outside corners. Give the rear a rib under each tile joint.
            if j >= 7:
                face = w
            elif j in (2, 3, 4, 5):
                face -= .13
            t = y*h + (1-y)*(2.35 if wing else .82)*s*s
            a.append((face, t, z*d))
            b.append((rear, t, z*d))
        front.append(a)
        back.append(b)
    for j in range(len(rows)-1):
        for i in range(len(columns)-1):
            seam = j in (2, 4) or i % 2 == 1
            tone = SLATE if seam else (CHALK if (i+j) % 3 else ENAMEL)
            quad(out, front[j][i], front[j+1][i], front[j+1][i+1], front[j][i+1],
                 tone, uv_scale=UV)
            quad(out, back[j][i], back[j][i+1], back[j+1][i+1], back[j+1][i],
                 ALLOY if seam else SLATE, uv_scale=UV)
        quad(out, back[j][0], back[j+1][0], front[j+1][0], front[j][0], SLATE, uv_scale=UV)
        quad(out, back[j][-1], front[j][-1], front[j+1][-1], back[j+1][-1], SLATE, uv_scale=UV)
    for i in range(len(columns)-1):
        quad(out, back[0][i], front[0][i], front[0][i+1], back[0][i+1], JOINT, uv_scale=UV)
        quad(out, back[-1][i], back[-1][i+1], front[-1][i+1], front[-1][i], ALLOY, uv_scale=UV)
    if center:
        _plate(out, (0, 10, 3), (1.4, 16, 15), SLATE, .62, .25)
        _plate(out, (2.8, 13.7, 1), (4.68, 18.3, 17), JOINT, .55, .28)
        for z in (3, 8, 13):
            _bar(out, (4, 14.7, z-.34), (5, 17.3, z+2.34), COPPER)


# The dimensions describe yaw zero, including the reference aspect for UVs
# and bevels. A repeated module may stretch to the owner's exact dimensions.
_FORMS = {
    "c_base": (_slab, 32, 4, 26, "base"),
    "c_sill": (_slab, 58, 5, 5, "sill"),
    "c_cap": (_slab, 32, 2, 8, "cap"),
    "c_foot": (_slab, 4, 5, 4, "foot"),
    "c_apron": (_slab, 40, 4, 32, "cantilever"),
    "c_riser": (_pier, 16, 26, 14, "tower"),
    "c_pylon": (_pier, 8, 28, 12, "gate"),
    "c_corner": (_pier, 12, 24, 12, "corner"),
    "c_pier": (_pier, 8, 18, 8, "bridge"),
    "c_keel": (_slab, 58, 3, 26, "cantilever"),
    "c_wall": (_facade, 32, 10, 5, "wall"),
    "c_strip": (_facade, 32, 5, 4, "strip"),
    "c_road": (_roof, 48, 3, 40, "road"),
    "c_cooler": (_roof, 19, 4, 22, "cooler"),
    "c_focus": (_reflector, 5, 31, 18, "focus"),
    "c_panel_l": (_reflector, 5, 26, 7, "panel_l"),
    "c_panel_r": (_reflector, 5, 26, 7, "panel_r"),
    "c_wing_l": (_reflector, 5, 17, 7, "wing_l"),
    "c_wing_r": (_reflector, 5, 17, 7, "wing_r"),
    "s_hangar": (_facade, 58, 25, 5, "hangar"),
    "s_door": (_facade, 36, 30, 4, "door"),
    "s_gate": (_facade, 24, 28, 3, "gate"),
    "s_fin": (_column, 5, 30, 2, "fin"),
    "s_stay": (_column, 4, 10, 3, "fin"),
    "s_yoke": (_column, 7, 23, 5, "yoke"),
    "s_mast": (_column, 3, 9, 3, "mast"),
    "s_post": (_column, 2, 7, 2, "post"),
    "s_beam": (_beam, 32, 4, 6, "beam"),
    "s_portal": (_beam, 64, 6, 12, "portal"),
    "s_rail": (_beam, 48, 2, 2, "rail"),
    "s_roof": (_roof, 60, 4, 14, "wing"),
    "s_ridge": (_roof, 52, 2, 16, "ridge"),
    "s_canopy": (_roof, 42, 3, 36, "cabin"),
    "s_hub": (_mechanism, 18, 6, 26, "azimuth"),
    "s_vane": (_mechanism, 2, 8, 18, "vane"),
    "s_feed": (_mechanism, 18, 2, 2, "feed"),
    "s_rim": (_mechanism, 7, 2, 1, "rim"),
    "s_skirt": (_mechanism, 31, 4, 24, "skirt"),
    "g_cabin": (_glass, 34, 8, 28, "cabin"),
    "g_lantern": (_glass, 48, 4, 12, "lantern"),
    "g_band": (_glass, 32, 5, 4, "band"),
    "g_lamp": (_glass, 3, 2, 3, "lamp"),
    "g_sensor": (_glass, 4, 6, 6, "sensor"),
}
_FINISH = {
    "c": (2, (.84, 0, 12, 0)),
    "s": (3, (.52, .72, 3, 0)),
    "g": (12, (.08, 0, 8, 2)),
}
NAMES = tuple(f"arc_{p}_q{q}" for p in _FORMS for q in range(4))
OWNERS = {k: _FINISH[k[4]][0] for k in NAMES}
MATERIALS = {k: _FINISH[k[4]][1] for k in NAMES}


def vertices(name):
    """Return closed CCW triangles in the rotated unit box, with Y up."""
    if name not in OWNERS:
        raise ValueError(f"unknown structure module {name}")
    build, w, h, d, style = _FORMS[name[4:-3]]
    out = []
    build(out, w, h, d, style)
    # Apply inverse-transpose while moving from decimetres to unit space.
    # The renderer maps back to the actual box and rotates no further.
    for i, (x, y, z, nx, ny, nz, u, v, color) in enumerate(out):
        x, y, z = x/w, y/h, z/d
        if min(x, y, z) < -1e-8 or max(x, y, z) > 1+1e-8:
            raise ValueError(f"outside {name}: {(x, y, z)}")
        x, y, z = (min(1., max(0., a)) for a in (x, y, z))
        nx, ny, nz = nx*w, ny*h, nz*d
        length = hypot(nx, ny, nz)
        for _ in range(int(name[-1])):
            x, z, nx, nz = 1-z, x, -nz, nx
        out[i] = (x, y, z, nx/length, ny/length, nz/length, u, v, color)
    return out
