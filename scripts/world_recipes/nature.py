"""Y-up tree cards, fractured stone and breach debris. All roots are centered on XZ."""
import math
import random

from .geometry import canopy_normals, quad, shade, triangle, weld_normals


# Published WKM3 local extents. Keep scatter anchors at X=Z=0 and fit each
# side independently so a longer branch cannot pull the stem off its trunk.
PINE_BOUNDS = (
    ((-.548245013, .548245013), (.0637000799, 1.037), (-.602282166, .605769753)),
    ((-.570772052, .530527472), (.0675281733, 1.037), (-.543061674, .585138679)),
    ((-.534839988, .530527472), (.063924, 1.037), (-.605902672, .607347786)),
)
SHRUB_BOUNDS = ((-.551226377, .551226377), (-.07, .71), (-.551226377, .551226377))
GRASS_BOUNDS = ((-.483430803, .410038888), (-.12, .79), (-.340014786, .440986753))


def _fit(points, bounds):
    """Map control points before computing normals and projected UVs."""
    xs, ys, zs = zip(*points)
    (x0, x1), (y0, y1), (z0, z1) = bounds
    sx = x0 / min(xs), x1 / max(xs)
    sz = z0 / min(zs), z1 / max(zs)
    bottom = min(ys)
    sy = (y1 - y0) / (max(ys) - bottom)
    return {(x, y, z): (x * sx[x > 0], y0 + (y - bottom) * sy, z * sz[z > 0])
            for x, y, z in points}


def _crown(out, bounds, center, vertical):
    positions = _fit({v[:3] for v in out}, bounds)
    out = [(*positions[v[:3]], *v[3:]) for v in out]
    canopy_normals(out, 0, center, vertical)
    return out


def pine_trunk():
    """Shared 96-triangle stem, including the original buried contact rim."""
    out = []
    sides = 12
    rings = []
    # Pull the flare into the visible collar and break the four equal planes.
    # Keep the planted pivot and the exact published bounds at every LOD.
    for y, radius, flare, lean, sway, turn in (
            (-.045, .050, .014, 0, 0, 0),
            (.016, .049, .014, .0015, -.001, .033),
            (.151, .042, .004, .004, .002, -.055),
            (.506, .031, .001, -.006, .004, .046)):
        points = []
        for i in range(sides):
            a = math.tau * i / sides + turn
            fin = (1., .88, .54, .96)[i // 3] if i % 3 == 0 else -.34
            r = radius * (1 + .043 * math.cos(5*a + y*6)) + flare * fin
            if y < 0 and i % 3 == 0:
                r = (.07722, .0668744817, .0567480363, .0668744817)[i // 3]
            points.append((r * math.cos(a) + lean, y, r * math.sin(a) + sway))
        rings.append(points)

    def bark(index, h):
        # Cool the reddish scan in the damp root zone. Continue the dark
        # grooves along the grain, including across the cylindrical UV seam.
        a = math.tau * index / sides
        light = .76 + .23 * min(1., max(0., (h+.045)/.19))
        grain = .97 + .055 * math.sin(5*a + h*4) + .036 * math.cos(3*a - .4)
        return shade(0xD0DAD5 if h < .05 else 0xD8D9D4, light * grain)

    # Finer longitudinal grain at the 2:1 planted height-to-width scale.
    repeats = 6.0
    for i in range(sides):
        j = (i + 1) % sides
        u, v = i / sides, (i + 1) / sides
        for low, high in zip(rings, rings[1:]):
            a, b = -low[i][1] * repeats, -high[i][1] * repeats
            quad(out, low[i], high[i], high[j], low[j], 0xFFFFFF,
                 uvs=((u, a), (u, b), (v, b), (v, a)),
                 colors=(bark(i, low[i][1]), bark(i, high[i][1]),
                         bark(j, high[j][1]), bark(j, low[j][1])))
        a = -rings[-1][i][1] * repeats
        triangle(out, rings[-1][i], (0, .98, 0), rings[-1][j], 0xDBD4C7,
                 uvs=((u, a), ((u+v)/2, -.98 * repeats), (v, a)),
                 colors=(bark(i, rings[-1][i][1]), 0xC9C6BD, bark(j, rings[-1][j][1])))
        triangle(out, rings[0][i], rings[0][j], (0, -.045, 0), 0x988A76)
    weld_normals(out, crease_cos=.52)
    return out


def pine_stump():
    """One closed shell in pine_trunk space, with a split rim and recessed end grain."""
    sides = 32
    roots = ((0, 1), (6, .76), (13, .64), (19, .9), (26, .8))
    splinters = {2: .031, 3: .012, 8: .019, 15: .048, 16: .022, 18: .033, 25: .026, 30: .014}
    checks = {5: .36, 12: .61, 21: .21, 28: .5}
    bark, wood = [], []
    for index in range(sides):
        offset = .72 * ((index + 1 in checks) - (index - 1 in checks))
        angle = math.tau * (index + offset) / sides
        dx, dz = math.cos(angle), math.sin(angle)
        root = max(strength * max(0, 1 - min(abs(index-axis), sides-abs(index-axis))/3.5)**2
                   for axis, strength in roots)
        furrow = math.sin(11*angle + .4) + .6*math.cos(7*angle)
        radius = .048 + .002*furrow + .002*math.cos(3*angle)
        moss = .5 + .3*math.sin(3*angle) - .2*dz
        cut = .102 + .011*dx - .006*dz
        tear = splinters.get(index, 0) + .006*furrow
        strip = []
        for height, flare, lean, tint in (
                (-.045, .048, 0, 0x645447),
                (.002, .041, .001, 0x93AB64 if moss > .25 else 0xAE9978),
                (.032 + .018*moss, .019, .002, 0xA7BE79 if moss > .54 else 0xD6C7AB),
                (.071, .006, .003, 0xE2D6C2),
                (cut + tear, 0, .003, 0xCAB79B)):
            width = radius + flare*(.18 + root)
            point = (lean + width*dx, height, width*dz)
            strip.append((point, shade(tint, .93 + .07*furrow + .08*root)))
        bark.append(strip)
        grain = [(strip[-1][0], 0xB68C62)]
        for fraction, lift, tint in ((.89, .93, 0xFFEFCA), (.78, .29, 0xFFF9E5),
                                     (.69, .08, 0xDBAD79), (.64, .06, 0xFFE8BF),
                                     (.47, .04, 0xFFDEA8), (.42, .03, 0xD5A16B),
                                     (.36, .02, 0xFFE8BC), (.18, 0, 0xEECA91)):
            split = fraction > checks.get(index, 1)
            width = radius * fraction
            height = .102 + (cut - .102)*fraction + tear*lift - (.006 if split else 0)
            point = (.003 + width*dx, height, width*dz)
            grain.append((point, 0x775033 if split else shade(tint, .98 + .04*furrow)))
        wood.append(grain)

    out = []
    for index, strip in enumerate(bark):
        other = bark[(index+1) % sides]
        for band in range(len(strip)-1):
            points, colors = zip(strip[band], strip[band+1], other[band+1], other[band])
            uvs = [((index + (corner >= 2))/sides, -4*point[1]) for corner, point in enumerate(points)]
            quad(out, *points, 0xFFFFFF, uvs=uvs, colors=colors)
        triangle(out, strip[0][0], other[0][0], (0, -.045, 0), 0x645447)
    weld_normals(out, crease_cos=.78)

    def cut_uv(point):
        """Project the pale exposed fibre patch of the locked 1K Bark scan."""
        return ((954 + 165*(point[0] - .003))/1024, (78 + 165*point[2])/1024)

    for index, grain in enumerate(wood):
        other = wood[(index+1) % sides]
        for band in range(len(grain)-1):
            points, colors = zip(grain[band], grain[band+1], other[band+1], other[band])
            quad(out, *points, 0xFFFFFF, uvs=list(map(cut_uv, points)), colors=colors)
        points, colors = zip(grain[-1], ((.003, .102, 0), 0xB88052), other[-1])
        triangle(out, *points, 0xFFFFFF, uvs=list(map(cut_uv, points)), colors=colors)
    return out


def _uv(cell, u, v):
    # The green boughs and sparse twig grow down the sheet from the cut stem.
    # Inset a few texels to protect the atlas gutter at distance.
    return (.5 * (cell % 2) + .008 + .484*u, .5 * (cell // 2) + .008 + .484*v)


def folded_spray(out, point, cell, tint, color, two_joints):
    """Six or eight triangles with a real rib, within one needle chart.

    The two inner vertices match the elbow and tip of a woody branch.
    Its sides can hang below the axis instead of rolling one rigid plane.
    """
    left, right = (0., 0.), (1., 0.)
    a, b = (0., .52), (1., .52)
    end_l, end_r = (0., 1.), (1., 1.)
    fork = (.5, .31 if two_joints else .52)
    tip = (.5, .70) if two_joints else fork
    faces = [(left, right, fork), (right, b, fork), (a, left, fork),
             (b, end_r, tip), (end_r, end_l, tip), (end_l, a, tip)]
    if two_joints:
        faces.extend(((fork, b, tip), (fork, tip, a)))
    for face in faces:
        triangle(out, *(point(2*u-1, t) for u, t in face), tint,
                 uvs=[_uv(cell, u, t) for u, t in face],
                 colors=[shade(color(t), 1 - .07*abs(2*u-1)*math.sin(math.pi*t))
                         for u, t in face])


def _branch(out, cell, y, radius, drop, angle, segments, tint, roll=0):
    dx, dz = math.cos(angle), math.sin(angle)
    # Card width is tangent to the trunk. Arch the spine, curl the ends and
    # alternate bank angle to expose needles to both horizon and overhead views.
    def point(t, edge):
        arch = math.sin(t * math.pi)
        w = radius * (.39 + .21*arch + .06*t) * edge
        r = radius * (t - .035)
        h = y + radius*.115*arch - drop*t**1.55 + w*roll*(.4 + .6*t)
        if segments >= 3:
            h -= abs(w) * (.11 + .20*arch) * (.84 + .19*math.cos(angle*3))
        sweep = w + .13*radius*t*t*math.sin(3*angle + y)
        return (r*dx - sweep*dz, h, r*dz + sweep*dx)

    if segments in (3, 4):
        folded_spray(out, lambda edge, t: point(t, edge), cell, tint,
                     lambda t: shade(tint, .69 + .33*t), segments == 4)
        return
    for j in range(segments):
        a, b = j / segments, (j+1) / segments
        ca, cb = (shade(tint, .69 + .33*t) for t in (a, b))
        quad(out, point(a, -1), point(a, 1), point(b, 1), point(b, -1), tint,
             uvs=tuple(_uv(cell, u, v) for u, v in ((0, a), (1, a), (1, b), (0, b))),
             colors=(ca, ca, cb, cb))


def _star(out, y, radius, angle, folded):
    def p(i, j):
        x, z = (2*i - 1)*radius, (2*j - 1)*radius
        return (x*math.cos(angle) - z*math.sin(angle), y - .17*(abs(x)+abs(z)),
                z*math.cos(angle) + x*math.sin(angle))
    n = 2 if folded else 1
    for i in range(n):
        for j in range(n):
            corners = [((i+u)/n, (j+v)/n) for u, v in ((0, 0), (0, 1), (1, 1), (1, 0))]
            quad(out, *(p(*q) for q in corners), 0xF4FFF1,
                 uvs=[_uv(2, *q) for q in corners])


def _tuft(out, angle, radius, width, bottom, height, lean, cell, tint, bank=0):
    dx, dz = math.cos(angle), math.sin(angle)
    def p(edge, top):
        r = radius + lean * top
        w = width*edge*(.76 + .24*top)
        return (dx*r - dz*w, bottom + top*(height + w*bank), dz*r + dx*w)
    root = shade(tint, .62)
    quad(out, p(-1, 0), p(1, 0), p(1, 1), p(-1, 1), tint,
         uvs=tuple(_uv(cell, u, v) for u, v in ((0, 0), (1, 0), (1, 1), (0, 1))),
         colors=(root, root, tint, tint))


def pine(lod):
    out = []
    counts = ((10, 10, 9, 9, 8, 7, 6, 5), (8, 8, 7, 6, 5, 4), (3, 3, 3, 3))[lod]
    for layer, count in enumerate(counts):
        t = layer / (len(counts) - 1)
        radius = .51 - .39*t**1.23 + .016*math.sin(layer*2.7)
        y = .397 + .551*t + .012*math.sin(layer*2)
        phase = layer * 2.4 + .16*math.cos(layer*3)
        segments = ((4 if layer < 2 else 3), 2, 1)[lod]
        for i in range(count):
            angle = phase + math.tau * i / count + .105*math.sin(i*4.3 + layer)
            cell = 3 if layer == 0 and i % 3 == 0 else (i + layer) % 2
            reach = radius*(1 + .12*math.cos(3*angle + layer) + .05*math.sin(angle))
            drop = (.237 - .149*t)*(1 + .16*math.sin(2*angle + layer))
            _branch(out, cell, y + .018*math.sin(angle*5), reach, drop, angle, segments,
                    shade(0xF5FFF9, .88 + .12*t), .34*math.cos(i*2.7 + layer))
        _star(out, y + .019, radius * .82, phase, lod == 0)
    leaders = 2 if lod == 2 else 3
    for i in range(leaders):
        _tuft(out, math.pi*i/leaders, 0, .088, .82, .217-.014*i, .016, i % 2, 0xFFFFFF, .12)
    return _crown(out, PINE_BOUNDS[lod], .35, .76)


def shrub():
    out = []
    # Low spreading fans, upright inner shoots and a broken canopy of sprays.
    for layer, (count, height, lean, width) in enumerate(((10, .45, .34, .24),
                                                          (7, .63, .19, .23),
                                                          (4, .73, .08, .18))):
        for i in range(count):
            a = math.tau*i/count + layer*2.4 + .14*math.sin(4*i)
            _tuft(out, a, .097-.03*layer, width, -.07, height + .068*math.cos(3*a),
                  lean + .04*math.sin(5*a), (i+layer) % 2, shade(0xF1FFBD, .86+.07*layer),
                  .36*math.sin(a*4))
    for i in range(7):
        _branch(out, i % 2, .54 + .08*math.sin(5*i), .43 + .06*math.cos(i*3),
                .18, i*2.4, 2, 0xE2F8B7, .32*math.sin(i*2))
    _star(out, .68, .26, 1.65, True)
    return _crown(out, SHRUB_BOUNDS, .15, .85)


def grass():
    out = []
    for i in range(9):
        spread = .5 + .5*math.cos(i*2.7)
        _tuft(out, i*2.4, .035, .14 + .07*spread, -.12, .89 - .39*spread,
              .058 + .34*spread, i % 2, shade(0xFFF9A2, 1-.17*spread), .45*math.sin(4*i))
    return _crown(out, GRASS_BOUNDS, -.22, .58)


CRAG = ((-.511745095, .44716081), (-.278844118, .85786432), (-.47356382, .420307428))
UPRIGHT = ((-.428558022, .39529106), (-.358251184, 1.12794244), (-.382543087, .33519581))
LOW = ((-.604237318, .477600843), (-.168877617, .509321809), (-.407968462, .414637119))


def _rock(seed, bounds, n, dip, shear, shelf):
    """Carry the same faults through two tilted beds and their chipped lips."""
    rng = random.Random(seed)
    out, rings = [], []
    faults = [(math.tau*(i + rng.uniform(-.22, .22))/n, rng.uniform(.80, 1.09),
               rng.uniform(-.038, .038), rng.uniform(.55, 1.25))
              for i in range(n)]
    # Height, radius, exposed shelf width, ambient light. The short reverse
    # step casts a dark seam under the next bed, with a bright edge above.
    beds = ((-.19, .84, 0, .48), (.08, 1, 0, .71), (.32, .98, 0, .90),
            (.37, .98, -shelf, .79), (.413, .98, -.52*shelf, .68),
            (.69, .88, -.34*shelf, .99), (.735, .88, -1.15*shelf, .83),
            (.89, .65, -.38*shelf, .96), (.97, .49, 0, 1.04))
    for level, scale, ledge, _ in beds:
        points = []
        for a, fault, split, depth in faults:
            r = (scale + ledge*depth) * fault + rng.uniform(-.022, .022)
            x, z = math.cos(a)*r, math.sin(a)*r
            y = level + dip*(x - .75*z) + split + rng.uniform(-.009, .009)
            points.append((x + shear*level, y, z - shear*level*.28))
        rings.append(points)
    top, base = (shear, 1, -.28*shear), (0, -.26, 0)
    fit = _fit([top, base] + [p for ring in rings for p in ring], bounds)
    rings = [[fit[p] for p in ring] for ring in rings]
    for k, (low, high) in enumerate(zip(rings, rings[1:])):
        for i in range(n):
            j = (i+1) % n
            tint = shade(0xF4F2ED, rng.uniform(.9, 1.04))
            a, b = (shade(tint, bed[3]) for bed in beds[k:k+2])
            quad(out, low[i], high[i], high[j], low[j], tint, colors=(a, b, b, a),
                 uv_scale=(1.35, 1.35))
    for i in range(n):
        j = (i+1) % n
        triangle(out, rings[-1][i], fit[top], rings[-1][j],
                 0xFFFDF6, uv_scale=(1.35, 1.35))
        triangle(out, rings[0][i], rings[0][j], fit[base], 0x756D67)
    weld_normals(out, crease_cos=.976)
    return out


def boulder():
    return _rock(157, CRAG, 13, .105, .21, .16)


def boulder_tall():
    return _rock(232, UPRIGHT, 12, .085, .32, .13)


def boulder_flat():
    return _rock(407, LOW, 13, .052, .13, .20)


def boulder_slab():
    return _rock(813, LOW, 10, -.135, -.19, .24)


def boulder_angular():
    return _rock(628, UPRIGHT, 9, -.16, -.26, .18)


SKIRT_BOUNDS = (
    ((-.497994572, .53484726), (-.043, .373478442), (-.333544075, .378866315)),
    ((-.409283876, .515546918), (-.043, .380402625), (-.340052903, .38229534)),
    ((-.480807245, .446873903), (-.043, .380975544), (-.366242677, .378405392)),
)


def rubble(variant):
    """Split slabs at the breach, rolled brick ends and a trail of spalled chips."""
    rng = random.Random(901 + variant)
    out, pieces = [], []
    for i, w in enumerate((.38, .29, .205, .17, .14, .09, .12, .075)):
        a = i * 2.4 + variant * .79
        distance = 0 if not i else .145 + .047*i
        cx, cz = distance * math.cos(a), .69*distance * math.sin(a)
        # The long axes of the two larger slabs intersect obliquely.
        yaw = rng.uniform(-.6, .6) + .43*variant + 1.28*i
        n = 5 if i == 0 else 4 if i < 4 else 3
        h = (.23, .18, .16, .127)[i] if i < 4 else w * rng.uniform(.72, 1.28)
        tint = (0xE8E6DF, 0xC58161, 0xABA9A2, 0xDBAD88)[i % 4]
        pitch = (.39, -.36, .51, -.42)[i % 4]
        low, high = [], []
        for j in range(n):
            theta = math.tau * (j+.5)/n + rng.uniform(-.29, .29)
            x, z = w * math.cos(theta), w * (.47 if i % 2 else .67) * math.sin(theta)
            dx = x * math.cos(yaw) - z * math.sin(yaw)
            dz = x * math.sin(yaw) + z * math.cos(yaw)
            low.append((cx+dx, -.043, cz+dz))
            bevel = rng.uniform(.59, .93)
            high.append((cx+bevel*dx-.14*w, h + pitch*x - .19*z, cz+bevel*dz))
        if n == 3:
            high = [(cx+.18*w, h, cz-.24*w)]
        pieces.append((low, high, tint))
        if i == 0:
            # Two rusty, snapped reinforcing rods embedded in the tilted slab.
            for side in (-1, 1):
                foot, tip = [], []
                for j in range(3):
                    theta = math.tau*j/3
                    x = -.05 + side*.074*math.sin(yaw) + .014*math.cos(theta)
                    z = -side*.074*math.cos(yaw) + .014*math.sin(theta)
                    foot.append((x, .11, z))
                    tip.append((x+.094*math.cos(yaw), .356+.036*side, z+.094*math.sin(yaw)))
                pieces.append((foot, tip, 0x80503B))

    fit = _fit([p for low, high, _ in pieces for p in low+high], SKIRT_BOUNDS[variant-1])
    for low, high, tint in pieces:
        low, high = [fit[p] for p in low], [fit[p] for p in high]
        n = len(low)
        dark = shade(tint, .45)
        for j in range(n):
            k = (j+1) % n
            if len(high) == 1:
                triangle(out, low[j], high[0], low[k], tint,
                         colors=(dark, tint, dark), uv_scale=(2.7, 2.7))
            else:
                quad(out, low[j], high[j], high[k], low[k], tint,
                     colors=(dark, tint, tint, dark), uv_scale=(2.7, 2.7))
        for j in range(1, len(high)-1):
            triangle(out, high[0], high[j+1], high[j], tint, uv_scale=(2.7, 2.7))
    return out
