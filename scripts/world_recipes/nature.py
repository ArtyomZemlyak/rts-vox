"""Y-up tree cards, fractured stone and breach debris. All roots are centered on XZ."""
import math
import random

from .geometry import canopy_normals, quad, shade, triangle, weld_normals


def pine_trunk():
    out = []
    sides = 9
    rings = []
    for y, radius, lean in ((-.045, .066, 0), (.11, .047, .004), (.56, .029, -.005)):
        points = []
        for i in range(sides):
            a = math.tau * i / sides
            r = radius * (1 + (.17 if y < 0 else .04) * math.cos(3*a))
            points.append((r * math.cos(a) + lean, y, r * math.sin(a)))
        rings.append(points)
    for i in range(sides):
        j = (i + 1) % sides
        u, v = i / sides, (i + 1) / sides
        for low, high in zip(rings, rings[1:]):
            a, b = -low[i][1] * 4, -high[i][1] * 4
            c = 0x938776 if a > 0 else 0xF5EFE8
            quad(out, low[i], high[i], high[j], low[j], 0xFFFFFF,
                 uvs=((u, a), (u, b), (v, b), (v, a)), colors=(c, 0xF5EFE8, 0xF5EFE8, c))
        triangle(out, rings[-1][i], (0, .98, 0), rings[-1][j], 0xDBD4C7,
                 uvs=((u, -2.24), ((u+v)/2, -3.92), (v, -2.24)))
        triangle(out, rings[0][i], rings[0][j], (0, -.045, 0), 0x988A76)
    weld_normals(out, crease_cos=.55)
    return out


def _uv(cell, u, v):
    # The green boughs and sparse twig grow down the sheet from the cut stem.
    # Inset a few texels to protect the atlas gutter at distance.
    return (.5 * (cell % 2) + .008 + .484*u, .5 * (cell // 2) + .008 + .484*v)


def _branch(out, cell, y, radius, drop, angle, segments, tint, roll=0):
    dx, dz = math.cos(angle), math.sin(angle)
    # Card width is tangent to the trunk. Arch the spine, curl the ends and
    # alternate bank angle to expose needles to both horizon and overhead views.
    def point(t, edge):
        w = radius * .53 * edge
        r = radius * (t - .05)
        h = y + .045 * math.sin(t * math.pi) - drop * t**1.45 + w * roll
        return (r*dx - w*dz, h, r*dz + w*dx)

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


def _tuft(out, angle, radius, width, bottom, height, lean, cell, tint):
    dx, dz = math.cos(angle), math.sin(angle)
    def p(edge, top):
        r = radius + lean * top
        return (dx*r - dz*width*edge, bottom + height*top, dz*r + dx*width*edge)
    root = shade(tint, .62)
    quad(out, p(-1, 0), p(1, 0), p(1, 1), p(-1, 1), tint,
         uvs=tuple(_uv(cell, u, v) for u, v in ((0, 0), (1, 0), (1, 1), (0, 1))),
         colors=(root, root, tint, tint))


def pine(lod):
    out = []
    counts = ((9, 9, 8, 7, 6, 5), (8, 8, 7, 6, 5), (3, 3, 3, 3))[lod]
    for layer, count in enumerate(counts):
        t = layer / (len(counts) - 1)
        radius = .51 - .37*t
        y = .415 + .535*t
        phase = layer * 2.4
        for i in range(count):
            angle = phase + math.tau * i / count + .09*math.sin(i*12.3)
            cell = 3 if layer == 0 and i % 3 == 0 else (i + layer) % 2
            _branch(out, cell, y + .018*math.sin(angle*5), radius*(1 + .095*math.cos(3*angle)),
                    .235 - .128*t, angle, (4, 2, 1)[lod], shade(0xF5FFF9, .88 + .12*t),
                    .38 * math.cos(i*2.7 + layer))
        _star(out, y + .019, radius * .89, phase, lod == 0)
    # Crossed vertical leader, visible above the last whorl from the side.
    for a in (0, math.pi / 2):
        _tuft(out, a, 0, .098, .82, .217, .008, 0, 0xFFFFFF)
    canopy_normals(out, 0, .35, .76)
    return out


def shrub():
    out = []
    for i in range(11):
        _tuft(out, i*2.4, .11, .27, -.07, .64 + .13*math.cos(i*3), .21, i % 2, 0xF1FFBD)
    _star(out, .57, .41, .47, True)
    _star(out, .71, .29, 1.65, True)
    canopy_normals(out, 0, .15, .85)
    return out


def grass():
    out = []
    for i in range(5):
        _tuft(out, i*2.4, .032, .22, -.12, .91 - .058*i, .16 + .065*i, i % 2, 0xFFF9A2)
    canopy_normals(out, 0, -.22, .58)
    return out


def _rock(seed, rx, height, rz):
    """Fracture a skewed outcrop along persistent radial faults and tilted strata."""
    rng = random.Random(seed)
    out, rings = [], []
    n = 13
    faults = [(math.tau*(i + rng.uniform(-.24, .24))/n, rng.uniform(.78, 1.09))
              for i in range(n)]
    for level, scale, drift in ((-.19, .84, 0), (.09, 1, -.06), (.54, .93, .05),
                                (.83, .74, .17), (.96, .51, .28)):
        points = []
        for a, fault in faults:
            r = scale * fault * rng.uniform(.9, 1.08)
            x, z = math.cos(a)*r, math.sin(a)*r
            y = level + .105*x - .095*z + rng.uniform(-.046, .046)
            points.append((rx*(x + drift), height*y, rz*(z - drift*.28)))
        rings.append(points)
    for k, (low, high) in enumerate(zip(rings, rings[1:])):
        for i in range(n):
            j = (i+1) % n
            base = shade(0xF4F2ED, rng.uniform(.9, 1.04))
            a, b = (shade(base, f) for f in (.48, .71, .91, .99, 1.04)[k:k+2])
            quad(out, low[i], high[i], high[j], low[j], base, colors=(a, b, b, a),
                 uv_scale=(1.35, 1.35))
    for i in range(n):
        j = (i+1) % n
        triangle(out, rings[-1][i], (.24*rx, height, -.09*rz), rings[-1][j],
                 0xFFFDF6, uv_scale=(1.35, 1.35))
        triangle(out, rings[0][i], rings[0][j], (0, -.26*height, 0), 0x756D67)
    weld_normals(out, crease_cos=.91)
    return out


def boulder():
    return _rock(157, .51, .83, .48)


def boulder_tall():
    return _rock(232, .42, 1.08, .39)


def boulder_flat():
    return _rock(407, .57, .48, .41)


# Preserve the existing scatter vocabulary while the runtime migrates.
boulder_slab = boulder_flat
boulder_angular = boulder_tall


def rubble(variant):
    """Split slabs at the breach, rolled brick ends and a trail of spalled chips."""
    rng = random.Random(901 + variant)
    out = []
    for i in range(11):
        a = i * 2.4 + variant * .79
        distance = 0 if not i else .15 + .035*i
        cx, cz = distance * math.cos(a), .69*distance * math.sin(a)
        # The long axes of the two larger slabs intersect obliquely.
        yaw = rng.uniform(-.6, .6) + .43*variant + 1.28*i
        n = 5 if i == 0 else 4 if i < 4 else 3
        w = (.38, .29, .205, .17, .15, .12, .13, .08, .11, .073, .09)[i]
        h = (.23, .18, .16, .127)[i] if i < 4 else w * rng.uniform(.72, 1.28)
        tint = rng.choice((0xFAECDC, 0xC58161, 0xD4D5CF)) if i else 0xE8E6DF
        low, high = [], []
        for j in range(n):
            theta = math.tau * (j+.5)/n + rng.uniform(-.29, .29)
            x, z = w * math.cos(theta), w * .62 * math.sin(theta)
            dx = x * math.cos(yaw) - z * math.sin(yaw)
            dz = x * math.sin(yaw) + z * math.cos(yaw)
            low.append((cx+dx, -.043, cz+dz))
            bevel = rng.uniform(.59, .93)
            high.append((cx+bevel*dx-.14*w, h + .38*x - .19*z, cz+bevel*dz))
        dark = shade(tint, .45)
        for j in range(n):
            k = (j+1) % n
            if n == 3:
                triangle(out, low[j], (cx+.18*w, h, cz-.24*w), low[k], tint,
                         colors=(dark, tint, dark), uv_scale=(2.7, 2.7))
            else:
                quad(out, low[j], high[j], high[k], low[k], tint,
                     colors=(dark, tint, tint, dark), uv_scale=(2.7, 2.7))
        if n > 3:
            for j in range(1, n-1):
                triangle(out, high[0], high[j+1], high[j], tint, uv_scale=(2.7, 2.7))
    return out
