"""Build the same tree for bark, crown, cut silhouette and distance bands.

All geometry lives under the existing physical root. The path of each bough
is shared between its tapered wood, needle sprays and daughter shoots.
"""

from functools import lru_cache, partial
from math import cos, sin, tau, hypot, pi
from random import Random

from . import branches, habitat, nature
from .geometry import quad, shade, triangle, weld_normals


# Spruces in sheltered stands carry long skirts of drooping sprays.
# An older pine has an open lower bole, with most of its weight to leeward.
FIR = (
    (0.132, 0.36, 4, 0.094),
    (0.208, 0.45, 6, 0.128),
    (0.319, 0.50, 7, 0.116),
    (0.395, 0.475, 6, 0.092),
    (0.488, 0.435, 7, 0.096),
    (0.574, 0.39, 5, 0.078),
    (0.653, 0.335, 6, 0.075),
    (0.736, 0.243, 5, 0.056),
    (0.822, 0.186, 5, 0.039),
    (0.898, 0.113, 4, 0.011),
    (0.947, 0.069, 3, -0.012),
)
VETERAN = (
    (0.189, 0.25, 2, 0.024),
    (0.327, 0.22, 3, 0.04),
    (0.383, 0.355, 4, 0.015),
    (0.482, 0.391, 4, 0.029),
    (0.568, 0.51, 6, -0.026),
    (0.619, 0.44, 4, -0.032),
    (0.72, 0.39, 5, -0.029),
    (0.799, 0.348, 5, -0.035),
    (0.84, 0.27, 4, -0.045),
    (0.895, 0.188, 3, -0.039),
    (0.927, 0.16, 3, -0.038),
    (0.956, 0.12, 3, -0.024),
)

PINE = (
    (0.156, 0.26, 3, 0.044),
    (0.264, 0.41, 5, 0.067),
    (0.355, 0.49, 7, 0.082),
    (0.427, 0.45, 6, 0.052),
    (0.526, 0.46, 7, 0.052),
    (0.590, 0.36, 5, 0.041),
    (0.665, 0.395, 6, 0.031),
    (0.747, 0.31, 6, 0.022),
    (0.805, 0.235, 5, 0.012),
    (0.873, 0.207, 5, -0.008),
    (0.922, 0.123, 4, -0.015),
    (0.964, 0.076, 3, -0.012),
)

SUFFIX = ("", "_mid", "_far")


def _arms(form, variant):
    """Emit attachments in whorls, omitting limbs only on the exposed side."""
    recipe = habitat.library()[0][form]
    tiers = (PINE, FIR, VETERAN)[form]
    phase = variant * 1.41 + recipe.seed * 0.017
    for tier, (height, radius, count, dip) in enumerate(tiers):
        for i in range(count):
            key = recipe.seed + 125543 * variant + tier * 371 + i
            rng = Random(key)
            theta = 2.4 * tier + tau * (i + rng.uniform(-0.165, 0.165)) / count
            exposure = cos(theta - 0.4 + tier * 0.21 - phase)
            if 1 < tier < len(tiers) - 2 and exposure < -1 + recipe.opening * (
                0.5 + 0.54 * variant + 0.41 * sin(tier * 1.6)
            ):
                continue
            y = height + rng.uniform(-0.022, 0.022)
            reach = radius * rng.uniform(0.72, 1.18) * (1.0 + recipe.bend * exposure)
            if variant:
                reach *= 1 + 0.26 * sin(tier * 1.65 + phase)
            drop = dip * rng.uniform(0.32, 1.25) + 0.038 * variant * (0.58 - y)
            roll = rng.uniform(-0.26, 0.26)
            dry = tier < (1, 0, 3)[form] or (tier < 5 and i % 5 == 0 and form != 1)
            cell = 3 if dry else int(form == 1)
            tone = shade(int(recipe.needle, 16), rng.uniform(0.80, 1.0) * (0.75 + height * 0.30))
            yield tier, i, key, cell, y, theta, reach, drop, roll, tone


def _joint(y, reach, drop, angle, t):
    turn = 0.13 * reach * t * t * sin(3 * angle + y)
    r = reach * t
    return (
        r * cos(angle) - turn * sin(angle),
        y + 0.086 * reach * sin(pi * t) - drop * t**1.5 + 0.042 * reach * t**5,
        r * sin(angle) + turn * cos(angle),
    )


def _spray(out, point, spans, cell, color, side, *, lift, shade_root, folded=False, smooth=True, daughter=False):
    """Transfer the normal of this tuft, retaining the fold across its spine."""
    dx, dz = side
    a = len(out)
    if folded:
        nature.folded_spray(out, point, cell, color,
                            lambda t: shade(color, shade_root + t * (1.09 - shade_root), t),
                            two_joints=True)
        spans = ()
    for start, stop in zip(spans, spans[1:]):
        corners = ((0, start), (1, start), (1, stop), (0, stop))
        quad(
            out,
            *(point(2 * u - 1, t) for u, t in corners),
            color,
            uvs=[nature._uv(cell, u, t) for u, t in corners],
            colors=[shade(color, shade_root + t * (1.09 - shade_root), t) for u, t in corners],
        )
    # Share the inclination at a node across both triangles of a
    # twisted quad. Otherwise the diagonal shows up as a shading seam
    # and doubles its vertices in the runtime's indexed mesh.
    fan_normals = {}
    if smooth or daughter:
        for vtx in out[a:]:
            fan_normals.setdefault(vtx[6:8], []).append(vtx[3:6])
    for i in range(a, len(out)):
        x, y, z, nx, ny, nz, u, v, tint = out[i]
        if smooth:
            slopes = fan_normals[(u, v)]
            ny = sum(abs(n[1]) for n in slopes) / len(slopes)
        # Smooth normals about a bough, not one sphere around the entire
        # tree. The two sides of a card must both look like lit needles.
        edge = 2 * ((u - 0.5 * (cell % 2) - 0.008) / 0.484) - 1
        t = (v - 0.5 * (cell // 2) - 0.008) / 0.484
        outward = 0.18 + 0.32 * t
        up = lift + 0.28 * y + 0.17 * t
        if folded:
            up += (.09 - .19*abs(edge)) * sin(pi*t)
        nx, ny, nz = (
            dx * outward - dz * 0.43 * edge + 0.50 * x,
            up + 0.15 * abs(ny),
            dz * outward + dx * 0.43 * edge + 0.50 * z,
        )
        if folded or daughter:
            # A leaning face is lit differently from its opposite fringe.
            # This varies only with the geometry of this one chart.
            tilt = .13 * edge * (dx*z - dz*x + .42*sin(3.*y + dx - dz))
            ny += tilt
            nx += tilt*dz
            nz -= tilt*dx
        if daughter:
            # The flexible young needles follow a little of the local bank.
            # Average the two triangles at the joint before bending the soft
            # normal, so the long diagonal remains invisible on either face.
            fan = fan_normals[(u, v)]
            nx, ny, nz = (n + 0.17 * sum(angles) / len(fan)
                          for n, angles in zip((nx, ny, nz), zip(*fan)))
        r = 1.0 / max(1e-8, hypot(nx, ny, nz))
        out[i] = x, y, z, nx * r, ny * r, nz * r, u, v, tint


def _shoot_point(base, axes, length, bank, droop, rise, width, twist, close, edge, f):
    """A tapering shoulder turns into a spray. The wood follows the midrib."""
    x, h, z = base
    ax, az = axes
    # Keep the root tangent on its parent. At the distal joint turn
    # and bank together, including on shoots with just one quad.
    a = width * length * edge * (0.86 + 0.23 * f + 0.21 * sin(pi * f))
    b = bank + twist * f
    slope = sin(b)
    across = cos(b)
    if close:
        # Narrow tree instances stretch Y relative to XZ. A steep bank
        # then projects the two sides of a spray as long vertical strips.
        # Retain a shoulder across the rib and ease the outer twist.
        # Both adjustments vanish on the woody centre line (edge zero).
        # Keep most of the projected area at the shoulder. Unlike
        # scaling an entire card this clears the lane between new shoots.
        a *= 1.14 - .53*f*f + .196*sin(pi*f)
        tilt = slope * slope
        across = 0.87 + 0.11 * tilt
        slope *= 1.015 - 0.30 * f - 0.25 * tilt
    w = a * across + length * twist * 0.32 * f * f
    r = length * f * (1.0 - 0.18 * droop) - a * twist * 0.24 * f
    return (
        x + ax * r - az * w,
        h + a * slope + length * (f * rise - droop * f**1.8),
        z + az * r + ax * w,
    )


def _folded_point(recipe, arm, edge, t):
    _, _, key, _, y, angle, reach, drop, roll, _ = arm
    x, h, z = _joint(y, reach, drop, angle, t)
    d, k = cos(angle), sin(angle)
    w = (.365 + .19*sin(pi*t)) * edge * reach
    w *= .854 + .13*sin(2*angle + t*4 + edge*t) - .415*t*t
    w *= 1. + .08*sin(key + 3.8*t + 1.4*edge*t)
    fringe = (.12 + .37*recipe.hang) * (.93 + .27*sin(key))
    h -= abs(w)*fringe*(.34*t + .82*sin(pi*t))*(1 + .35*edge*cos(angle))
    sweep = w*.38*sin(key + 2.6*t)*t
    return x + d*sweep - k*w, h + w*roll*(.4 + .6*t), z + k*sweep + d*w


def _anchor(key, j):
    if not j:
        return .31
    # Alternate sides with no two daughters sharing a stem socket.
    return (.31, .47, .56, .20, .81, .718, .68, .35)[j] + .045*sin(key*1.37 + j*2.31)


def _between(a, b, f=.5):
    return tuple(x + f*(y-x) for x, y in zip(a[:3], b[:3]))


def _spans(lod, recipe, j):
    # The first split anchors the solid daughter in every detailed tree.
    return (0., .54, 1.) if lod == 0 and j < min(recipe.forks, 3)-1 else (0., 1.)


def _seat(rows, start, arm, recipe, transform, bounds):
    """Repair chart centre lines after the asymmetric crown fit.

    Scaling the two sides of X or Z independently need not preserve a
    midpoint. Re-centre just the root edge, including its duplicate corners.
    Return the first shoot spine so solid bark uses these exact vertices.
    """
    def align(i, repeats, target):
        lo, hi = rows[i], rows[i+1]
        half = []
        for l, h, x, (lower, upper) in zip(lo, hi, target, bounds):
            radius = min(x-lower, upper-x)
            half.append(min(radius, max(-radius, .5*(h-l))))
        rows[i] = (*branches.add(target, half, -1.), *lo[3:])
        rows[i+1] = (*branches.add(target, half, 1.), *hi[3:])
        for duplicate, original in repeats:
            rows[i+duplicate] = rows[i+original]

    # Folded chart in nature.folded_spray. Two internal vertices are
    # actual rib joints, the base and terminal edge use UV midpoints.
    root = transform(0., arm[4], 0.)
    align(start, ((3, 1), (7, 0)), root)
    fork, end = rows[start+2][:3], rows[start+11][:3]
    tip = _between(rows[start+12], rows[start+13])
    offset = start+24
    daughter = None
    for j in range(recipe.forks):
        spans = _spans(0, recipe, j)
        t = _anchor(arm[2], j)
        p = (_between(root, fork, t/.31) if t < .31 else
             _between(fork, end, (t-.31)/.39) if t < .70 else
             _between(end, tip, (t-.70)/.30))
        # Quads in geometry.quad are (a,b,c), (c,d,a).
        align(offset, ((5, 0),), p)
        if j == 0:
            elbow = _between(rows[offset+2], rows[offset+4])
            outer = _between(rows[offset+8], rows[offset+10])
            f = (.88-spans[1])/(1.-spans[1])
            daughter = (p, elbow, _between(elbow, outer, f))
        offset += 6*(len(spans)-1)
    return daughter


def _shoots(recipe, arm, lod):
    """Root the primary daughter on the elbow shared by wood and needles."""
    tier, i, key, cell, y, angle, reach, drop, _, tint = arm
    if cell == 3 or lod == 2:
        return
    rng = Random(key + 91)
    for j in range(recipe.forks if lod == 0 else 1):
        t = _anchor(key, j) if lod == 0 else .47
        wave = sin(key*1.37 + j*2.31)
        base = _joint(y, reach, drop, angle, t)
        side = 1 if (tier + i + j) % 2 else -1
        turn = angle + side * rng.uniform(0.51, 1.37)
        if lod == 0 and j:
            # Lower shoots spread sideways, leaving the tip a clear path.
            # Keep the first fork direction shared with the intermediate LOD.
            turn += .68 * (angle + side * (1.70 - 1.30 * t) - turn)
            turn += side*.14*wave
        axes = cos(turn), sin(turn)
        length = reach * recipe.reach * rng.uniform(0.80, 1.26) * (1.16 - 0.46 * t)
        # Inner forks carry hanging secondary growth. The short outer
        # fans turn up towards the light. Keep the first fork heading in both
        # detailed levels, with no new random draws in the branch stream.
        bank = side * rng.uniform(0.26, 0.87)
        weight = (1. - y) * (1. - 0.54 * t)
        curl = sin(key * 1.91 + j * 2.41)
        twist = side * (0.09 + 0.36 * curl)
        droop = recipe.hang * (0.20 + weight * (1.30 + 0.64 * curl))
        droop += rng.uniform(-0.14, 0.19) + 0.11 * curl
        rise = 0.15 * y + rng.uniform(0.04, 0.19) + 0.19 * (t - 0.50)
        if lod == 0:
            # Fan the sprays above the main fold, still following the elbow.
            # _seat fits the accompanying wood to its final centre line.
            rise += .215 * (1.14 - .55 * t) + .075*wave
            bank *= .795
            length *= 1.095 + .094*wave
            twist += .12*wave
        tip = partial(
            _shoot_point, base, axes, length, bank, droop, rise,
            (.448 + .069*curl) if lod == 0 else .7, twist, lod == 0,
        )
        uv = 2 if (i + tier + 3 * j) % 7 == 0 else cell
        color = shade(tint, rng.uniform(0.86, 1.12))
        if lod == 0 and uv == 2:
            # The fresh chart has 1.36x the mean linear luma of pine and
            # 1.69x that of fir at the cutout threshold. These tints are
            # packed in sRGB. Keep some contrast on the terminal needles.
            color = shade(color, .92 if cell == 0 else .84, -.48)
        yield tip, axes, uv, color, _spans(lod, recipe, j)


def _bough(out, lod, recipe, arm):
    _, _, key, cell, y, angle, reach, drop, roll, tint = arm
    d, k = cos(angle), sin(angle)
    folded = lod == 0 and cell != 3
    # Coarse sprays stand in for both the primary rib and the folded
    # underside. Roll them around the live branch axis, retaining its
    # attachment, daughter joint and direction of roll.
    bank = 0.
    if lod and cell != 3:
        side = 1 if roll > 0 else -1
        bank = side * (0.13 if lod == 1 else 0.28) * (0.91 + 0.18 * y + 0.16 * sin(key))

    def main(edge, t):
        if folded:
            return _folded_point(recipe, arm, edge, t)
        x, h, z = _joint(y, reach, drop, angle, t)
        w = (0.365 + 0.19 * sin(pi * t)) * (1, 1.13, 1.26)[lod] * edge * reach
        h += w * bank
        return (x - k * w, h + w * roll * (0.4 + 0.6 * t), z + d * w)

    spans = ((0.0, 0.31, 0.70, 1.0), (0.0, 0.47, 1.0), (0.0, 1.0))[lod]
    _spray(out, main, spans, cell, tint, (d, k), lift=recipe.normal_lift, shade_root=0.63,
           folded=folded, smooth=lod != 2)
    for tip, axes, uv, color, cuts in _shoots(recipe, arm, lod):
        shade_root = .60 if lod == 0 and uv == 2 else .66
        _spray(out, tip, cuts, uv, color, axes, lift=recipe.normal_lift - .16,
               shade_root=shade_root, daughter=lod == 0)


def _limb(out, points, radius, tint, rings=4):
    """Two tapered sections with a closed growing tip. The root enters the bole."""
    start, mid, tip = points
    vx, vy, vz = (tip[i] - start[i] for i in range(3))
    length = hypot(vx, vy, vz)
    along = vx / length, vy / length, vz / length
    flat = hypot(vx, vz)
    side = -vz / flat, 0.0, vx / flat
    down = (along[1] * side[2], along[2] * side[0] - along[0] * side[2], -along[1] * side[0])

    def ring(p, width):
        result = []
        for i in range(rings):
            angle = tau * i / rings
            result.append(
                tuple(
                    p[j] + width * axis * (cos(angle) * side[j] + sin(angle) * down[j])
                    for j, axis in enumerate((1.0, 0.48, 1.0))
                )
            )
        return result

    root, fork = ring(start, radius), ring(mid, 0.58 * radius)
    for i in range(rings):
        j = (i + 1) % rings
        lo, hi = i * 0.22 / rings, (i + 1) * 0.22 / rings
        v0, v1, end = -4 * start[1], -4 * start[1] - length, -4 * start[1] - length * 2
        quad(
            out,
            root[i],
            root[j],
            fork[j],
            fork[i],
            tint,
            uvs=((lo, v0), (hi, v0), (hi, v1), (lo, v1)),
        )
        triangle(out, fork[i], fork[j], tip, tint, uvs=((lo, v1), (hi, v1), ((lo + hi) / 2, end)))


def _base_growth(seed, variant, form):
    """Short collar roots, one fork and the scar of a shed lower branch.

    As on the ash/birch, start inside the wood, turn on the soil line and
    terminate under it. Stay attached to the original moving stem mesh.
    """
    rng = Random(seed + 83177*variant)
    split = rng.randrange(4)
    for i in range(4):
        a = .25*tau*i + rng.uniform(-.16, .16)
        b = a + rng.uniform(-.32, .32)
        reach = rng.uniform(.144, .214)
        neck = (.020*cos(a), rng.uniform(.073, .110), .020*sin(a))
        radius = rng.uniform(.027, .034)
        knee = (.54*reach*cos(a), rng.uniform(.009, .023), .54*reach*sin(a))
        end = (reach*cos(b), -.043, reach*sin(b))
        yield (neck, knee, end), radius, 0xA9B0A8, 4
        if i == split:
            heading = a + (.86 if b < a else -.86)
            x, y, z = knee
            fork = (x + .045*cos(heading), y*.39, z + .045*sin(heading))
            foot = (x + .103*cos(heading+.24), -.031, z + .103*sin(heading+.24))
            yield (knee, fork, foot), .48*radius, 0x959F99, 3
    a = rng.uniform(0., tau)
    y = (.145, .111, .188)[form] + rng.uniform(-.014, .018)
    collar = ((0., y, 0.), (.05*cos(a), y+.010, .05*sin(a)),
              (.082*cos(a+.10), y+.017, .082*sin(a+.10)))
    yield collar, .020, 0xCAC6BB, 4


def _radius(arm):
    return min(.018, .009 + .016*arm[6]) * (1 - .34*arm[4])


def _allocation(arms, growth):
    """Trade two fourth facets for one extra bend on a long exposed arm."""
    def priority(a):
        _, _, key, dry, y, _, reach, drop, *_ = a
        weight = 1.18 if dry == 3 else 1.
        visibility = (.55 + .45*(1-y)) * weight
        return ((reach + .82*abs(drop))*visibility, key)

    order = sorted((priority(a) for a in arms if a[6] >= .14), reverse=True)
    # A three-sided path with two intervals costs nine triangles, a
    # third interval costs six. Reserve the original collar and roots.
    available = max(0, len(order) - sum(sides for _, _, _, sides in growth))
    return {key: (5 if i < available//2 else 4 if i*2 < available else 3)
            for i, (_, key) in enumerate(order)}


def _frame(bark, arm, transform, daughter, cost):
    _, _, key, cell, y, angle, reach, drop, *_ = arm

    def joint(t):
        return transform(*_joint(y, reach, drop, angle, t))

    radius = .81 * _radius(arm)
    path = [joint(0.), joint(.31), joint(.70)]
    widths = [radius, .63*radius, 0.]
    if cost == 5:
        # Resample the curved path between the two attachment sites.
        path.insert(2, joint(.49 + .054*sin(key)))
        widths.insert(2, .35*radius)
    branches.sweep(bark, path, widths, 4 if cost == 4 else 3, 0xCEC8BD,
                   angle + .71*sin(key), .46, 5.6, .22)
    if reach > 0.25 and cell != 3 and (key % 3 != 0):
        branches.sweep(bark, daughter, [.255*radius, .15*radius, 0.], 3,
                       0xBCB7AB, angle, .46, 5.6, .11)


def _scale(out, envelope):
    xs, ys, zs = zip(*(v[:3] for v in out))
    (a, b), (c, d), (e, f) = envelope
    sx, sz = (a / min(xs), b / max(xs)), (e / min(zs), f / max(zs))
    bottom = min(ys)
    sy = (d - c) / (max(ys) - bottom)
    return lambda x, y, z: (x * sx[x > 0], c + sy * (y - bottom), z * sz[z > 0])


@lru_cache(maxsize=18)
def _parts(lod, form, variant):
    if lod not in (0, 1, 2) or form not in (0, 1, 2) or variant not in (0, 1):
        raise ValueError("Unknown conifer or LOD")
    recipe = habitat.library()[0][form]
    out = []
    arms = list(_arms(form, variant))
    starts = {}
    for arm in arms:
        tier, i = arm[:2]
        if lod == 2 and (tier in (0, 3, 5, 8, 11) or i % 2 == 1):
            continue
        if lod == 0 and arm[3] != 3:
            starts[arm[2]] = len(out)
        _bough(out, lod, recipe, arm)

    leader = len(out)
    for i in range(3):
        nature._tuft(
            out,
            i * tau / 6 + 0.27 * variant,
            0,
            (0.051, 0.043, 0.063)[form],
            0.924,
            (0.122, 0.131, 0.088)[form] - 0.012 * i,
            0.017,
            int(form == 1),
            0xDFE8D0,
        )
    nature.canopy_normals(out, leader, 0.57, 0.6)
    if lod == 2:
        # Trim only the outside fringe of live sprays. Share the same UV
        # corners with the leader so the cutout cache keeps one chart
        # per side. Keep the dry lower twigs sparse.
        for i, vertex in enumerate(out):
            u, v = vertex[6:8]
            if v < 0.5:
                centre = 0.25 if u < 0.5 else 0.75
                out[i] = (*vertex[:6], centre + (u - centre) * 0.90, v, vertex[8])
    x, y, z = nature.PINE_BOUNDS[lod]
    width = recipe.crown_scale
    bounds = (
        tuple(width * v for v in x),
        (recipe.skirt if form else y[0], y[1]),
        tuple(width * v for v in z),
    )
    transform = _scale(out, bounds)
    leaves = [(*transform(*v[:3]), *v[3:]) for v in out]
    wood = []
    if lod == 0:
        wood = nature.pine_trunk()
        growth = list(_base_growth(recipe.seed, variant, form))
        costs = _allocation(arms, growth)
        first = len(wood)
        for points, radius, tint, sides in growth:
            _limb(wood, points, radius, tint, sides)
        weld_normals(wood, start=first, crease_cos=-.10)
        for arm in arms:
            key = arm[2]
            daughter = (_seat(leaves, starts[key], arm, recipe, transform, bounds)
                        if key in starts else None)
            if key in costs:
                _frame(wood, arm, transform, daughter, costs[key])
    return tuple(leaves), tuple(wood)


def pine(lod, form=0, variant=0):
    return list(_parts(lod, form, variant)[0])


def stems(form, variant=0):
    return list(_parts(0, form, variant)[1])


def modules():
    """Names match the planted-tree fall, motion and shadow paths."""
    for form, species in enumerate(habitat.library()[0]):
        for variant in (0, 1):
            name = species.family + ("_edge" if variant else "")
            for lod, suffix in enumerate(SUFFIX):
                yield name + suffix, 0.93, 0, 6, 1, pine(lod, form, variant)
            yield name + "_limbs", 0.91, 0, 5, 0, stems(form, variant)
