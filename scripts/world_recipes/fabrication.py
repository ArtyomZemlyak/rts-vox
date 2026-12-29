"""Static WKM3 industrial equipment. Y up, one local box per physical owner.

Profiles are authored once. The only transforms are positive dimensions and
proper rotations. Artwork includes no hidden owner, support, or animation.
"""
from math import cos, dist, hypot, pi, sin, tau

from .geometry import box, quad, shade, triangle


# Coated parts keep a dielectric finish. Use MetalSeam on exposed machinery,
# ConcretePad on cast parts, granite on the ore. The lamp faces are passive
# colored optics, not lit window interiors or live traffic indications.
_GROUPS = (
    (2, "pad plinth paving track liner brace", (.88, 0., 12, 0)),
    (2, "body cheek winch", (.73, 0., 0, 0)),
    (3, "tie dome hatch riser header pipe tail bend14 bend23", (.53, .78, 3, 0)),
    (3, "rope swivel hook ram buffer strap canopy", (.48, .88, 3, 0)),
    (3, "socket post bridge bearer apron visor crab block saddle", (.61, .05, 3, 0)),
    (3, "skip edge mast head hood stop tray throat gate", (.68, .07, 3, 0)),
    (5, "skid crate sling", (.84, 0., 5, 0)),
    (12, "cab skylight", (.29, 0., 3, 0)),
    (12, "red amber green", (.21, 0., 3, 0)),
    (17, "bed heap", (.92, 0., 7, 0)),
)
MATERIALS, OWNERS = {}, {}
for _raw, _group, _finish in _GROUPS:
    for _profile in _group.split():
        for _turn in range(4):
            _name = f"fab_{_profile}_q{_turn}"
            MATERIALS[_name] = _finish
            OWNERS[_name] = _raw
NAMES = tuple(OWNERS)

# Shipyard paint, weathered primer, galvanized trim and dark elastomer.
INK, SEAL, SLATE = 0x293542, 0x162229, 0x536778
BLUE, STEEL, ZINC = 0x427485, 0x93A5AF, 0xCDD5D3
SAFFRON, RUST, BONE = 0xFFC25A, 0xC86337, 0xEFEADD
CAST, BASE, JADE = 0xDDD9CC, 0x979D9C, 0x70BDCA
FULL = ((0, 0, 0), (1, 1, 1))


def _fit(out, start, axis, bounds):
    """Move a Y sweep into the specified axis, using inverse transpose for n."""
    lo, hi = bounds
    size = tuple(b-a for a, b in zip(lo, hi))
    k = (1-axis) % 3
    for i in range(start, len(out)):
        p = out[i]
        xyz = tuple(lo[j]+size[j]*p[(j+k) % 3] for j in range(3))
        n = tuple(p[3+(j+k) % 3]/size[j] for j in range(3))
        length = hypot(*n)
        out[i] = (*xyz, *(v/length for v in n), *p[6:])


def _skin(out, points, normals, colors, u0, u1, v0, v1):
    """One quad with explicit analytic normals, a cylindrical seam and two tints."""
    uv = ((u0, v0), (u0, v1), (u1, v1), (u1, v0))
    for j in (0, 1, 2, 2, 3, 0):
        out.append((*points[j], *normals[j], *uv[j], colors[j in (1, 2)]))


def _caps(out, bottom, top, c0, c1):
    for ring, tint, upper in ((bottom, c0, False), (top, c1, True)):
        if not ring:
            continue
        centre = tuple(sum(p[j] for p in ring)/len(ring) for j in range(3))
        for i, a in enumerate(ring):
            b = ring[(i+1) % len(ring)]
            triangle(out, a, centre if upper else b, b if upper else centre, tint)


def _lathe(out, layers, *, n=16, axis=1, bounds=FULL, repeat=1., open_end=False):
    """(station, radius, incoming finish). A repeated station cuts a square shoulder."""
    start = len(out)
    circle = [(cos(tau*i/n), sin(tau*i/n)) for i in range(n)]
    rings = [[(.5+r*x, h, .5+r*z) for x, z in circle] for h, r, _ in layers]
    v = 0.
    for k, (a, b) in enumerate(zip(rings, rings[1:])):
        h, r, _ = layers[k]
        y, radius, tint = layers[k+1]
        dy, dr = y-h, radius-r
        length = hypot(dy, dr)
        normals = [(dy*x/length, -dr/length, dy*z/length) for x, z in circle]
        end = v+repeat*length
        for i in range(n):
            j = (i+1) % n
            ni, nj = normals[i], normals[j]
            _skin(out, (a[i], b[i], b[j], a[j]), (ni, ni, nj, nj),
                  (tint, tint), i/n, (i+1)/n, v, end)
        v = end
    _caps(out, rings[0], None if open_end else rings[-1], layers[0][2], layers[-1][2])
    if axis != 1 or bounds != FULL:
        _fit(out, start, axis, bounds)
    return v


def _casting(out, layers, chamfer=.08, *, axis=1, bounds=FULL):
    """Chamfered formwork / brake-formed plate. Each layer sets height and inset."""
    start = len(out)
    a = chamfer
    rim = ((a, 0), (1-a, 0), (1, a), (1, 1-a), (1-a, 1), (a, 1), (0, 1-a), (0, a))
    rings = [[(d+x*(1-2*d), h, d+z*(1-2*d)) for x, z in rim] for h, d, _ in layers]
    for k, (a, b) in enumerate(zip(rings, rings[1:])):
        tint = layers[k+1][2]
        for i in range(8):
            j = (i+1) % 8
            quad(out, a[i], b[i], b[j], a[j], tint)
    _caps(out, rings[0], rings[-1], layers[0][2], layers[-1][2])
    if axis != 1 or bounds != FULL:
        _fit(out, start, axis, bounds)


def _plate(out, lo, hi, tint, cut=.05):
    _casting(out, ((0, 0, shade(tint, .72)), (1, 0, tint)), cut, bounds=(lo, hi))


def _web(out, x0, y0, x1, y1, width, z0, z1, color):
    """A solid diagonal gusset with vertical end cuts, in an XY elevation."""
    p = ((x0, y0, z0), (x0+width, y0, z0), (x1+width, y1, z0), (x1, y1, z0))
    q = [(x, y, z1) for x, y, _ in p]
    quad(out, *reversed(p), color)
    quad(out, *q, color)
    for j in range(4):
        quad(out, p[j-1], p[j], q[j], q[j-1], color)


def _vessel(out, cheek):
    """Round one quadrant at a time, touching the physical steps at the diagonals.

    In global diameter units, a tangent on the extremity of the tank and one
    at the 0.8/0.8 seam. Mirror the eighth arc and turn it by right angles.
    Normal components must be multiplied by each slice's own width/depth
    before the instance transform. UV repeats twice round the whole vessel.
    """
    arc = []
    steps = 8
    for i in range(steps+1):
        t = i/steps
        s = 1-t
        x = .5*s**3 + 1.5*s*s*t + 1.23*s*t*t + .3*t**3
        z = .36*s*s*t + .57*s*t*t + .3*t**3
        dx = -.18*s*t-.11*t*t
        dz = .12*s*s+.14*s*t+.11*t*t
        length = hypot(dx, dz)
        arc.append((x, z, dz/length, -dx/length))
    arc = [(x, -z, nx, -nz) for x, z, nx, nz in arc[:0:-1]] + arc
    # At each seam the body and end plate share every vertex of the skin.
    # Use two curved strips for the middle and one for each end plate.
    width, depth = (.2, .6) if cheek else (.6, 1.)
    loops = []
    for turn in ((0,) if cheek else (1, 3)):
        strip = []
        for i, (x, z, nx, nz) in enumerate(arc):
            for _ in range(turn):
                x, z, nx, nz = -z, x, -nz, nx
            u = .5*turn + (i-steps)/(4*steps)
            x = (x-.3)/width if cheek else .5+x/width
            z = .5+z/depth
            nx, nz = nx*width, nz*depth
            length = hypot(nx, nz)
            strip.append((x, z, (nx/length, 0., nz/length), u))
        loops.append(strip)
    # Broad painted waterline, narrow inspection stripe beneath the roof.
    bands = ((0, .043, 0x495661, 0x74828A), (.043, .128, BLUE, 0x639CA7),
             (.128, .156, STEEL, ZINC), (.156, .78, 0xCBCABF, BONE),
             (.78, .815, RUST, 0xDE8141), (.815, .94, BONE, CAST),
             (.94, .969, SLATE, STEEL), (.969, 1, STEEL, ZINC))
    for strip in loops:
        for a, b in zip(strip, strip[1:]):
            x, z, n, u = a
            xx, zz, nn, uu = b
            for h, y, c0, c1 in bands:
                _skin(out, ((x, h, z), (x, y, z), (xx, y, zz), (xx, h, zz)),
                      (n, n, nn, nn), (c0, c1), u, uu, 2*h, 2*y)
    outline = [(x, z) for strip in loops for x, z, _, _ in strip]
    # Close internal sections so a surviving neighbour has a visible end.
    for strip in loops:
        x, z = strip[-1][:2]
        xx, zz = (loops[1][0] if strip is loops[0] and not cheek else loops[0][0])[:2]
        quad(out, (x, 0, z), (x, 1, z), (xx, 1, zz), (xx, 0, zz), BASE)
    _caps(out, [(x, 0, z) for x, z in outline], [(x, 1, z) for x, z in outline],
          BASE, CAST)


def _tank(out, profile):
    if profile in ("body", "cheek"):
        _vessel(out, profile == "cheek")
    elif profile == "tie":
        # Tangent reinforcing channel. A deep welded shoe transfers load to the wall.
        _plate(out, (.415, 0, 0), (.585, 1, .72), INK)
        _plate(out, (0, .1, .4), (1, .9, .81), STEEL)
        for h in (0, .81):
            _plate(out, (0, h, .31), (1, h+.19, .93), ZINC)
        for x in (.035, .91):
            box(out, (x, .08, .29), (x+.055, .92, 1), SAFFRON)
    elif profile == "dome":
        _lathe(out, ((0, .485, SLATE), (.09, .5, STEEL), (.24, .5, ZINC),
                     (.29, .486, SLATE), (.42, .48, STEEL), (.68, .425, ZINC),
                     (.88, .334, ZINC), (1, .228, BONE)), n=32)
    elif profile == "hatch":
        _lathe(out, ((0, .425, SEAL), (.23, .405, SLATE), (.29, .5, STEEL),
                     (.45, .5, SAFFRON), (.51, .488, INK), (.64, .49, ZINC),
                     (.74, .465, STEEL), (.78, .345, STEEL), (.84, .315, INK),
                     (1, .31, SLATE)), n=24)
        # Four bridge clamps actually cross the lid joint.
        for x, z in ((.07, .5), (.93, .5), (.5, .07), (.5, .93)):
            _plate(out, (x-.06, .19, z-.06), (x+.06, .84, z+.06), SAFFRON, .22)
    elif profile == "riser":
        _lathe(out, ((0, .5, STEEL), (.11, .5, ZINC), (.14, .396, INK),
                     (.23, .373, STEEL), (.81, .373, STEEL), (.86, .42, SLATE),
                     (.89, .5, SAFFRON), (1, .5, STEEL)))
    else:
        _lathe(out, ((0, .33, SLATE), (.015, .447, ZINC), (.108, .447, STEEL),
                     (.12, .5, INK), (.145, .5, SAFFRON), (.15, .39, STEEL),
                     (.85, .39, ZINC), (.855, .5, STEEL), (.88, .5, SAFFRON),
                     (.892, .447, INK), (.985, .447, STEEL), (1, .33, ZINC)), axis=0, repeat=3)
        for x in (0, 28/31):
            _lathe(out, ((0, .49, STEEL), (.34, .434, STEEL), (1, .41, ZINC)),
                   bounds=((x, 0, 0), (x+3/31, .49, 1)))


def _pipe(out, profile):
    # Radius is measured in 0.5 m pipe diameters. The two physical bends
    # terminate exactly on the +Z faces, with identical outgoing tube radii.
    bend = profile.startswith("bend")
    run = int(profile[4:])/5 if bend else (6.4 if profile == "pipe" else 3.)
    end = run-1 if bend else run
    r = .436
    layers = [(0., r, SLATE)]
    for centre in ((.52, end-.52) if profile == "pipe" else (.52,)):
        # Split clamp housing with gasket reveal and a raised centre band.
        for offset, d, c in ((-.225, r, ZINC), (-.205, .46, INK), (-.16, .46, SLATE),
                             (-.125, .5, SAFFRON), (.125, .5, RUST),
                             (.16, .46, SAFFRON), (.205, .46, INK), (.225, r, STEEL)):
            layers.append(((centre+offset)/run, d, c))
    layers.append((end/run, r, ZINC))
    v0 = _lathe(out, layers, axis=0, repeat=run, open_end=bend)
    # Cradle shoes meet the cross-members at y=19. Their pitch is fixed by
    # the two support columns, not by a normalized fraction of the spool.
    if profile != "tail":
        for x in ((1.3,) if bend else (1.3, 5.1)):
            _casting(out, ((0, 0, INK), (.34, .032, STEEL), (1, .09, SLATE)),
                     bounds=(((x-.34)/run, 0, .23), ((x+.34)/run, .175, .77)))
    if not bend:
        return
    # Swept arc around a circular centreline. Keep the UV continuous
    # across the circumferential seam and use the true derivative normal.
    start = len(out)
    rings = []
    # The outside of the elbow has a forged wear allowance. Displace the
    # existing wall along X with a sin² lobe from 54° to 90°. Its crest
    # reaches the end plane at 72°. Both pipe seams stay round and tangent.
    for j in range(11):
        turn = pi*j/20
        s, c = sin(turn), cos(turn)
        phase = (j-6)*pi/4
        # Use a fraction of the remaining gap, so even the analytic
        # surface stays inside X=run and is tangent there at the crest.
        gap = 1-(.5+r)*s
        weight = sin(phase)**2 if 6 < j < 10 else 0.
        gain = gap*weight
        slope = 5*gap*sin(2*phase)-(.5+r)*c*weight if 6 < j < 10 else 0.
        ring = []
        for i in range(16):
            ca, sa = cos(i*tau/16), sin(i*tau/16)
            rr = .5-r*ca
            outer = max(-ca, 0.)
            point = end+rr*s+gain*outer**2, .5+r*sa, 1-rr*c
            # dP/dturn × dP/dazimuth, divided by the positive factor rr*r.
            delta = slope*outer**2/rr
            n = -s*ca, sa*(1+2*gain*outer*s/r-delta*c), (c+delta)*ca
            norm = hypot(*n)
            ring.append((point, tuple(x/norm for x in n)))
        rings.append(ring)
    for k, (a, b) in enumerate(zip(rings, rings[1:])):
        for i in range(16):
            j = (i+1) % 16
            refs = a[i], b[i], b[j], a[j]
            _skin(out, *zip(*refs), (ZINC, ZINC), i/16, (i+1)/16,
                  v0+k*pi/40, v0+(k+1)*pi/40)
    # Close this owner independently of the next spool, including when severed.
    for i, (a, _) in enumerate(rings[-1]):
        b = rings[-1][(i+1) % 16][0]
        triangle(out, a, (end+.5, .5, 1), b, SLATE)
    _fit(out, start, 1, ((0, 0, 0), (1/run, 1, 1)))


def _girder(out, profile):
    # Welded box girder. Flanges, vertical diaphragms and diagonal stiffeners
    # stand clear of the web on both sides. Keep a solid behind the bracing.
    bridge = profile == "bridge"
    paint = SAFFRON if bridge else BLUE
    box(out, (0, .1, .112), (1, .9, .888), shade(paint, .78), ao_bottom=.74)
    for h in (0, .855):
        _plate(out, (0, h, 0), (1, h+.145, 1), paint, .018)
    count = 8 if bridge else 4
    for i in range(count+1):
        x = .012+.976*i/count
        box(out, (x-.012, .11, .055), (x+.012, .89, .945), paint)
    if bridge:
        for i in range(count):
            a, b = .007+.122*i, .007+.122*(i+1)
            if i % 2:
                a, b = b, a
            for z in (.074, .86):
                _web(out, a, .144, b, .856, .01, z, z+.066, SAFFRON)
        for x in (.006, .964):
            box(out, (x, .17, .025), (x+.03, .83, .975), INK)
            box(out, (x+.006, .29, .019), (x+.024, .71, .981), BONE)
    elif profile == "saddle":
        for x in (.275, .725):
            box(out, (x-.089, .59, .021), (x+.089, .943, .979), INK)
            box(out, (x-.074, .68, .01), (x+.074, 1, .99), STEEL)
    elif profile == "stop":
        # Local -Z becomes world +X at q1. Leave the buffer pads unobstructed.
        for x in (.2, .8):
            _plate(out, (x-.075, .135, 0), (x+.075, .782, 1), SLATE, .04)
        # Pair width including the upper rake is .155. Equal .025 returns
        # keep both painted webs inside the cross-member through all turns.
        for x in (.025, .4225, .820):
            _web(out, x, .157, x+.048, .843, .062, .013, .124, RUST)
            _web(out, x+.062, .157, x+.11, .843, .045, .013, .124, BONE)


def _column(out, profile):
    if profile == "socket":
        _casting(out, ((0, 0, INK), (.09, 0, STEEL), (.115, .036, ZINC),
                       (.19, .04, INK), (.65, .12, BLUE), (.71, .1, STEEL),
                       (.91, .083, SAFFRON), (1, .105, SLATE)))
        for z in (.115, .79):
            for a, b in ((.005, .1), (.897, .814)):
                _web(out, a, .083, b, .8, .083, z, z+.095, STEEL)
        box(out, (0, .42, .311), (1, .814, .689), SLATE)
    else:
        _casting(out, ((0, 0, INK), (.023, 0, STEEL), (.038, .058, SLATE),
                       (.11, .061, BLUE), (.128, .061, SAFFRON), (.15, .07, INK),
                       (.875, .079, BLUE), (.955, .02, SLATE), (.97, 0, ZINC),
                       (1, 0, STEEL)), .065)
        for x in (.036, .87):
            box(out, (x, .026, .021), (x+.094, .96, .979), SLATE)
        for y in (.19, .805):
            _plate(out, (.015, y, .007), (.985, y+.025, .993), STEEL)


def _crane(out, profile):
    if profile == "track":
        _plate(out, (0, 0, 0), (1, .52, 1), CAST, .012)
        for z in (.126, .756):
            box(out, (0, .52, z), (1, .68, z+.103), SLATE)
        box(out, (0, .52, .34), (1, .79, .66), INK)
        box(out, (0, .79, .41), (1, 1, .59), STEEL)
    elif profile == "apron":
        _casting(out, ((0, .135, SLATE), (.15, .07, INK), (.64, .01, SAFFRON),
                       (.71, 0, RUST), (.87, 0, SAFFRON), (1, .018, INK)), .12)
    elif profile == "cab":
        _casting(out, ((0, .08, INK), (.115, .065, SLATE), (.93, .023, JADE),
                       (1, .032, INK)), .116)
        for x in (.01, .89):
            for z in (.099, .892):
                box(out, (x, 0, z-.03), (x+.1, 1, z+.03), INK)
            box(out, (x, 0, .469), (x+.1, 1, .53), SLATE)
        box(out, (.476, 0, .01), (.539, 1, .99), INK)
        for y in (0, .945):
            _plate(out, (0, y, 0), (1, y+.055, 1), INK, .129)
    elif profile == "visor":
        _casting(out, ((0, .013, INK), (.19, 0, STEEL), (.64, 0, SAFFRON),
                       (.77, .033, ZINC), (.93, .043, RUST), (1, .072, INK)), .105)
    elif profile == "crab":
        _casting(out, ((0, .09, INK), (.21, .067, SLATE), (.24, .016, STEEL),
                       (.75, 0, BLUE), (.86, .027, SAFFRON), (1, .034, SLATE)), .05)
        for z in (0, .82):
            for x in (0, .691):
                _plate(out, (x, 0, z), (x+.309, .76, z+.18), SLATE)
                # Travelling wheel covers on the two parallel crane ways.
                _lathe(out, ((0, .5, INK), (.86, .5, STEEL), (1, .37, INK)),
                       axis=2, n=12, bounds=((x+.041, .016, z), (x+.267, .67, z+.18)))
    elif profile == "winch":
        # Two bearings straddle an exposed, banded winding drum.
        _plate(out, (0, 0, 0), (1, .19, 1), SLATE)
        for z in (.014, .86):
            _casting(out, ((0, 0, INK), (.64, .025, SAFFRON), (1, .124, CAST)),
                     bounds=((.016, .18, z), (.984, .94, z+.126)))
        drum = [(0, .337, STEEL), (.13, .337, INK), (.14, .5, STEEL), (.18, .5, SLATE)]
        for i in range(8):
            drum.extend(((.19+.078*i, .39, INK), (.246+.078*i, .434, STEEL)))
        drum.extend(((.82, .5, STEEL), (.86, .5, SLATE), (.87, .337, ZINC), (1, .337, INK)))
        _lathe(out, drum, axis=2, bounds=((.339, .16, 0), (.661, 1, 1)))
    elif profile == "rope":
        # One 45 mm line per independent 100 mm solid with two swaged terminals.
        _lathe(out, ((0, .5, SLATE), (.027, .5, STEEL), (.041, .327, ZINC),
                     (.049, .327, SAFFRON), (.057, .225, INK), (.952, .225, STEEL),
                     (.964, .41, INK), (1, .418, SLATE)), n=12, repeat=12)
    elif profile == "block":
        _casting(out, ((0, .112, INK), (.16, .027, SLATE), (.27, 0, SAFFRON),
                       (.74, 0, SAFFRON), (.82, .037, RUST), (.92, .1, INK)))
        for z in (2.5/12, 9.5/12):
            _lathe(out, ((0, .49, STEEL), (.47, .5, SLATE), (1, .349, STEEL)), n=12,
                   bounds=((.393, .9, z-.105), (.607, 1, z+.105)))
        for x in (.14, .36, .58, .8):
            for z in (0, .96):
                _web(out, x, .24, x-.08, .73, .106, z, z+.04, INK)
    elif profile == "swivel":
        _lathe(out, ((0, .414, SLATE), (.1, .425, INK), (.35, .34, STEEL),
                     (.68, .34, SLATE), (.73, .5, INK), (.84, .5, SAFFRON),
                     (.92, .465, STEEL), (1, .43, INK)))
    else:
        # The two physical hook pieces form an L. Shape the bow and taper
        # up to the point without cutting a fictitious large through-hole.
        _lathe(out, ((0, .36, SLATE), (.077, .5, STEEL), (.32, .5, SLATE),
                     (.53, .433, STEEL), (.72, .334, STEEL), (.91, .21, SLATE),
                     (1, .095, ZINC)), axis=0)
        _lathe(out, ((0, .36, SLATE), (.58, .37, STEEL), (1, .198, ZINC)),
               bounds=((.736, .464, .224), (1, 1, .776)), n=12)


def _cargo(out, profile):
    if profile == "strap":
        _plate(out, (.115, 0, 0), (.885, 1, .486), SLATE, .12)
        _plate(out, (0, .255, .44), (1, .455, .77), INK, .15)
        box(out, (.082, .302, .67), (.918, .411, .923), SAFFRON)
        box(out, (.187, .335, .89), (.816, .381, 1), STEEL)
    elif profile == "skid":
        # Two longitudinal fork pockets, lower runners and closely laid boards.
        for z in (0, .427, .854):
            _plate(out, (0, 0, z), (1, .188, z+.146), 0xDBB680, .026)
            for x in (.015, .423, .831):
                _plate(out, (x, .188, z), (x+.154, .665, z+.146), 0x9A704C)
            box(out, (0, .665, z), (1, .784, z+.146), 0xB38B68)
        for i in range(9):
            _plate(out, (i/9, .784, 0), ((i+.976)/9, 1, 1),
                   shade(0xF0D2A2, (.86, .95, .9, 1)[i % 4]), .029)
    elif profile == "skip":
        _casting(out, ((0, .047, SLATE), (.103, 0, INK), (.175, .034, STEEL),
                       (.803, .024, BLUE), (.91, 0, STEEL), (.982, 0, SAFFRON),
                       (1, .017, INK)), .066)
        for x in (.07, .83):
            box(out, (x, .105, .005), (x+.1, .91, .995), STEEL)
    else:
        sling = profile == "sling"
        straps = ((4/19, 6/19), (12/19, 14/19)) if sling else ((.357, .532),)
        wood = 0xDFB476 if sling else 0xDBB989
        # Separate deck planks with recessed joints and diagonal case battens.
        _plate(out, (.022, 0, .031), (.978, .911, .969), shade(wood, .6))
        for i, tone in enumerate((1, .915, .864, .97, .9, .94)):
            a, b = .035+.155*i, .035+.155*i+.149
            _plate(out, (.023, .87, a), (.977, .976, b), shade(wood, tone), .025)
            for z in (.015, .937):
                box(out, (a, .082, z), (b, .874, z+.048), shade(wood, tone))
        for y in (.023, .813):
            _plate(out, (0, y, .006), (1, y+.109, .994), wood)
        for x in (.015, .862):
            box(out, (x, .119, 0), (x+.123, .825, 1), shade(wood, 1.1))
        for z in (0, .948):
            _web(out, .114, .123, .755, .812, .128, z, z+.052, shade(wood, 1.05))
        for a, b in straps:
            box(out, (a, .908, 0), (b, .991, 1), SLATE)
            box(out, (a, .959, .036), (a+.027, 1, .964), STEEL)
            if sling:
                box(out, (a, 0, .955), (b, .987, 1), SLATE)


def _ore(out, heap):
    # Staggered fracture facets form a single solid under the mineral crust.
    # The lower lift has a flat bearing for the upper physical owner.
    ore = (0xA35434, 0xDF8E54, 0x934C36, 0xF8AF66, 0xAA6046, 0x734234, 0xD87946)
    offsets = (0, .1, -.06, .04, .11, -.07, .06, -.015, -.08, .07, 0, .09)
    rim = ((.11, 0), (.36, .02), (.75, 0), (.948, .046), (1, .414), (.958, .788),
           (.907, .952), (.6, 1), (.226, .994), (.035, .846), (0, .535), (.01, .149))
    levels = ((0, 1), (.408, .941), (.735, .68), (.932, .297)) if heap else (
              (0, 1), (.584, .97), (1, .871))
    rings = []
    for k, (h, radius) in enumerate(levels):
        ring = []
        for i, (x, z) in enumerate(rim):
            f = offsets[(i+3*k) % len(rim)]
            r = radius*(1+.25*f) if k else radius
            y = h if h in (0, 1) else h+f*(.5 if k == 3 else 1)
            ring.append((.5+(x-.5)*r, y, .5+(z-.5)*r))
        rings.append(ring)
    for k, (a, b) in enumerate(zip(rings, rings[1:])):
        for i in range(len(rim)):
            j = (i+1) % len(rim)
            triangle(out, a[i], b[i], b[j], ore[(i+3*k) % 7])
            triangle(out, b[j], a[j], a[i], ore[(3*i+k+1) % 7])
    for i in range(len(rim)):
        j = (i+1) % len(rim)
        triangle(out, rings[0][i], rings[0][j], (.5, 0, .5), ore[5])
        triangle(out, rings[-1][i], (.482, 1, .529), rings[-1][j], ore[(i+2) % 7])


def _concrete(out, profile):
    if profile == "pad":
        _casting(out, ((0, .022, BASE), (.109, 0, SLATE), (.282, 0, BASE),
                       (.89, 0, CAST), (1, .026, BONE)), .052)
    elif profile == "brace":
        _casting(out, ((0, 0, BASE), (.086, 0, SLATE), (.93, .034, CAST), (1, .078, BONE)))
        # Batter the rear face toward the load.
        for i, (x, y, z, nx, ny, nz, u, v, c) in enumerate(out):
            nx /= 1-.39*y
            ny -= .39*(1-x)*nx
            length = hypot(nx, ny, nz)
            out[i] = (x*(1-.39*y)+.39*y, y, z, nx/length, ny/length, nz/length, u, v, c)
    elif profile == "liner":
        _casting(out, ((0, .016, BASE), (.116, .017, SLATE), (.84, .015, CAST),
                       (.886, 0, STEEL), (.952, 0, BASE), (1, .018, BONE)), .034)
        for x in (.16, .48, .8):
            _plate(out, (x, .066, 0), (x+.04, .858, 1), BASE)
    elif profile == "plinth":
        box(out, (0, 0, .015), (1, .9, .985), SLATE)
        for i in range(5):
            x = i/5
            _plate(out, (x+.001, .165, 0), (x+.199, .896, 1), CAST, .021)
        box(out, (0, .896, .009), (1, 1, .991), BASE)
    else:
        # Use full width at the extension joints to join 6 m station bays.
        box(out, (0, 0, 0), (1, .829, 1), BASE)
        for i in range(8):
            x = i/8
            for a, b, color in ((0, .487, CAST), (.492, .814, BONE), (.819, .966, SAFFRON)):
                _plate(out, (x+.001, .829, a), (x+.124, 1, b), shade(color, 1-.024*(i % 3)), .015)
        box(out, (0, .829, .972), (1, 1, 1), BONE)


def _rail(out, profile):
    if profile == "edge":
        box(out, (0, .1, .01), (1, .86, .793), SLATE)
        for y in (0, .808):
            box(out, (0, y, 0), (1, y+.192, 1), STEEL)
        for i in range(6):
            x = i/6
            box(out, (x+.009, .228, .78), (x+.159, .783, .874), BONE if i % 2 else RUST)
    elif profile == "canopy":
        _casting(out, ((0, .011, SLATE), (.145, 0, INK), (.443, 0, BLUE),
                       (.539, .006, ZINC), (.737, .006, STEEL)), .014)
        # Standing seams run across the roof, gutter along the station edge.
        for i in range(13):
            x = .004+.082*i
            box(out, (x, .727, .017), (x+.008, .867, .945), ZINC)
        for z in (0, .959):
            box(out, (0, .563, z), (1, 1, z+.041), SLATE)
        box(out, (.131, .722, .274), (.869, 1, .441), INK)
    elif profile == "skylight":
        _casting(out, ((0, .012, INK), (.127, 0, SLATE), (.872, .018, JADE),
                       (.931, .026, JADE)), .013)
        for i in range(9):
            x = .003+i*.123
            box(out, (x, .1, 0), (x+.009, 1, 1), STEEL)
    elif profile == "mast":
        _lathe(out, ((0, .5, INK), (.067, .5, STEEL), (.092, .423, ZINC),
                     (.17, .392, SLATE), (.192, .34, INK), (.213, .319, STEEL),
                     (.76, .319, ZINC), (.799, .356, INK), (.87, .356, STEEL),
                     (.88, .414, INK), (1, .414, SLATE)), repeat=3)
    elif profile == "head":
        _casting(out, ((0, .147, INK), (.164, .08, SLATE), (.68, .063, SLATE),
                       (.718, .052, STEEL), (.786, .052, INK), (.844, 0, STEEL),
                       (.958, 0, INK), (1, .019, SEAL)), .124, axis=0)
        _plate(out, (.039, 0, .25), (.793, .072, .75), SLATE)
        for i in range(3):
            y = i/3
            _plate(out, (0, y+.054, .115), (.172, y+.278, .885), SLATE)
            box(out, (.116, y+.079, .077), (.694, y+.103, .923), STEEL)
    elif profile in ("red", "amber", "green"):
        # One stop aspect, two unpowered lenses. The rim remains black.
        color = {"red": 0xFF5137, "amber": 0x9F6530, "green": 0x287B6C}[profile]
        start = len(out)
        _lathe(out, ((0, .5, SLATE), (.233, .5, INK), (.474, .451, SLATE),
                     (.5, .45, STEEL), (.583, .382, SEAL), (.686, .37, shade(color, .69)),
                     (.845, .315, color), (.957, .2, color), (1, .084, shade(color, 1.1))),
               n=20, axis=0)
        # The backing flange seats across the 400 mm housing. Ease its
        # width down to a round 300 mm optic, transforming normals with it.
        for i in range(start, len(out)):
            x, y, z, nx, ny, nz, u, v, tint = out[i]
            t = max(0., 1-x/.474)
            width = .75+.25*t*t
            nz /= width
            nx += (z-.5)*(.5*t/.474)*nz
            norm = hypot(nx, ny, nz)
            out[i] = (x, y, .5+(z-.5)*width, nx/norm, ny/norm, nz/norm, u, v, tint)
    elif profile == "hood":
        # A folded, arched sunshade with returned cheeks and a curved leading edge.
        rings = []
        for i in range(13):
            t = i/6-1
            low = .734*(1-t*t)
            z = i/12
            x = 1-.217*t*t
            rings.append(((0, low, z), (x, low, z), (x, low+.266, z), (0, low+.266, z)))
        for a, b in zip(rings, rings[1:]):
            for i in range(4):
                quad(out, a[i-1], a[i], b[i], b[i-1], INK if i == 1 else SLATE)
        quad(out, *reversed(rings[0]), INK)
        quad(out, *rings[-1], INK)
    elif profile == "ram":
        _lathe(out, ((0, .5, INK), (.137, .5, SAFFRON), (.168, .43, STEEL),
                     (.537, .43, SLATE), (.56, .469, INK), (.68, .469, RUST),
                     (.721, .394, STEEL), (.736, .301, INK), (1, .301, ZINC)), axis=0)
    elif profile == "buffer":
        _lathe(out, ((0, .254, STEEL), (.175, .35, INK), (.332, .457, SLATE),
                     (.479, .489, ZINC), (.654, .5, RUST), (.76, .5, SLATE),
                     (.901, .467, INK), (.976, .349, SLATE), (1, .231, STEEL)), n=24, axis=0)
    elif profile == "tray":
        _casting(out, ((0, .04, INK), (.34, .012, BLUE), (.48, 0, STEEL),
                       (.63, 0, SAFFRON), (.89, .013, BLUE), (.952, .022, SLATE)), .025)
        for z in (.026, .892):
            box(out, (.019, .94, z), (.981, 1, z+.082), INK)
        for x in (.019, .919):
            box(out, (x, .94, .108), (x+.062, 1, .892), INK)
        for i in range(6):
            x = .1+.158*i
            box(out, (x, .928, .115), (x+.008, .96, .885), INK)
        # Closed central slide exposed by the empty variant.
        for x in (.237, .493):
            _plate(out, (x, .954, .236), (x+.249, 1, .764), STEEL, .023)
    elif profile == "throat":
        _casting(out, ((0, .181, INK), (.123, .18, SAFFRON), (.232, .17, STEEL),
                       (.866, .04, BLUE), (.894, 0, INK), (1, 0, STEEL)), .142)
    elif profile == "gate":
        _casting(out, ((0, .09, INK), (.115, .068, STEEL), (.164, .053, SAFFRON),
                       (.651, .043, SLATE), (.72, 0, STEEL), (.942, 0, RUST),
                       (1, .022, SLATE)), .1)
        for z in (0, .875):
            _lathe(out, ((0, .472, INK), (.118, .5, STEEL), (.17, .354, INK),
                         (.842, .354, ZINC), (.896, .5, STEEL), (1, .461, INK)),
                   axis=0, n=12, bounds=((.014, .233, z), (.986, .682, z+.125)))


def vertices(name):
    """Return unindexed WKM3 triangles as (x,y,z,nx,ny,nz,u,v,rgb)."""
    if name not in OWNERS:
        raise ValueError(f"unknown fabrication module {name}")
    _, profile, turn = name.split("_")
    out = []
    if profile in ("body", "cheek", "tie", "hatch", "dome", "riser", "header"):
        _tank(out, profile)
    elif profile in ("pipe", "bend14", "bend23", "tail"):
        _pipe(out, profile)
    elif profile in ("socket", "post"):
        _column(out, profile)
    elif profile in ("bridge", "bearer", "saddle", "stop"):
        _girder(out, profile)
    elif profile in ("track", "apron", "cab", "visor", "crab", "winch", "rope",
                     "block", "swivel", "hook"):
        _crane(out, profile)
    elif profile in ("crate", "sling", "skid", "skip", "strap"):
        _cargo(out, profile)
    elif profile in ("bed", "heap"):
        _ore(out, profile == "heap")
    elif profile in ("pad", "plinth", "paving", "liner", "brace"):
        _concrete(out, profile)
    else:
        _rail(out, profile)
    if not out:
        raise ValueError(f"missing fabrication geometry for {name}")
    for i, (x, y, z, nx, ny, nz, u, v, c) in enumerate(out):
        for _ in range(int(turn[1])):
            x, z, nx, nz = 1-z, x, -nz, nx
        # Round only trig residue at the physical boundary.
        xyz = tuple(0. if abs(a) < 1e-12 else 1. if abs(a-1) < 1e-12 else float(a)
                    for a in (x, y, z))
        out[i] = (*xyz, nx, ny, nz, float(u), float(v), c)
    return out
