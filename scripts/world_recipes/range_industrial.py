"""Additional WKM3 architecture and tree modules for the proving ground.

Run python -B -m scripts.world_recipes.range_industrial to refresh the pack.
All geometry is owner-local. Foliage atlases are made in range_foliage.py.
"""
from math import cos, sin, hypot, tau
from pathlib import Path
from random import Random
import struct

from .geometry import box, quad, shade, sub, triangle, weld_normals
from . import branches, conifers

DEST = Path(__file__).resolve().parents[2] / "data/asset-studio/world/range-industrial.bin"
STEEL, SLATE, PALE = 0x7B8A8D, 0x39464E, 0xE5ECEA
ORANGE, INK, MARK = 0xFF7428, 0x1C272A, 0xFFCC51


def part(out, a, b, color, ao=.82, scale=(1., 1.)):
    box(out, a, b, color, uv_scale=scale, ao_bottom=ao)


def wall(hangar, plain):
    out = []
    # Drip edge, reinforced plinth, rebate at the lintel and base flashing.
    part(out, (0, 0, 0), (1, 1, .95), 0xADB3AF, .44)
    part(out, (0, 0, .95), (1, .155, 1.03), 0x979A93, .41)
    part(out, (0, .155, .95), (1, .175, 1.04), SLATE)
    part(out, (0, .175, .95), (1, .963, 1), 0xA6B6BE if hangar else PALE, .63)
    part(out, (0, .963, .95), (1, 1, 1.07), SLATE)
    if plain:
        return out
    if hangar:
        # Standing seams, inset service grille and columns bolted to foot plates.
        for i in range(1, 15):
            x = i / 15
            part(out, (x-.004, .175, 1), (x+.004, .957, 1.053), 0xC1CED1)
        for x in (.018, .964):
            part(out, (x, .04, 1), (x+.018, .95, 1.23), SLATE)
            part(out, (x-.01, .04, 1.23), (x+.028, .95, 1.27), STEEL)
            part(out, (x-.014, 0, 1.035), (x+.032, .17, 1.33), 0x6E7678, .45)
        part(out, (.06, .69, 1.06), (.94, .72, 1.08), ORANGE)
        part(out, (.06, .72, 1.061), (.94, .73, 1.08), PALE)
        part(out, (.29, .75, 1.02), (.71, .90, 1.10), INK)
        for i in range(5):
            y = .76+i*.028
            part(out, (.30, y, 1.10), (.70, y+.009, 1.17), STEEL)
        part(out, (.27, .90, 1), (.73, .916, 1.35), PALE)
    else:
        # Horizontal strip glazing sits in a deep reveal above the service door.
        for i in range(5):
            x = i*.2
            part(out, (x+.003, .178, 1), (x+.197, .566, 1.045), 0xDAE0DF)
        part(out, (0, .566, 1), (1, .602, 1.09), ORANGE)
        part(out, (.067, .628, 1), (.933, .864, 1.06), INK)
        for x in (.067, .279, .491, .703, .915):
            part(out, (x, .628, 1.06), (x+.018, .864, 1.16), SLATE)
        for y in (.60, .864):
            part(out, (.04, y, 1), (.96, y+.028, 1.32 if y > .8 else 1.18), SLATE)
        # Exposed rainwater leader with stand-off clamps.
        part(out, (.016, .014, 1.04), (.035, .96, 1.20), STEEL)
        for y in (.09, .43, .81):
            part(out, (.012, y, 1), (.04, y+.014, 1.23), SLATE)
    return out


def glazing(variant):
    out = []
    for i in range(4):
        x = .085 + i*.212
        cell = (variant*3+i) % 8
        u, v = (cell % 4)*.25, (cell//4)*.25
        color = (0x4F6F7F, 0x577D8D, 0x344D56, 0x86A2AE)[(i+variant) % 4]
        quad(out, (x, .636, 1.07), (x+.194, .636, 1.07),
             (x+.194, .856, 1.07), (x, .856, 1.07), color,
             uvs=((u+.024,v+.18),(u+.226,v+.18),(u+.226,v+.04),(u+.024,v+.04)))
    return out


def cabin():
    out = []
    # The control room is a complete four-sided bay. Raked glass, folded
    # steel parapet and mullions are all removed with the glass owner.
    for side in range(4):
        face = []
        part(face, (0, 0, .94), (1, .14, 1), SLATE)
        part(face, (0, .14, .96), (1, .18, 1.008), ORANGE)
        part(face, (0, .94, .955), (1, 1, 1.027), INK)
        for i in range(6):
            x = i/6
            col = (0x274251, 0x1F3743, 0x233541, 0x314858)[(i+side) % 4]
            quad(face, (x,.18,.97), (x+1/6,.18,.97), (x+1/6,.94,1.012),
                 (x,.94,1.012), col, colors=(shade(col,.52),shade(col,.52),col,col))
        for i in range(7):
            x = min(.988, i/6)
            part(face, (x, .18, .967), (x+.012, .94, 1.019), SLATE)
        for x,y,z,nx,ny,nz,u,v,color in face:
            for _ in range(side):
                x,z,nx,nz = z,1-x,nz,-nx
            out.append((x,y,z,nx,ny,nz,u,v,color))
    return out


def gallery():
    out = []
    # Parapet, safety rails, crossover ladder and paired condenser boxes.
    # This entire mesh belongs to the lower roof, with 0.6 m of slab.
    part(out, (0, 0, 0), (1, .78, 1), SLATE, .56)
    part(out, (0, .78, 0), (1, 1, 1), STEEL)
    for x in (.015, .98):
        for i in range(10):
            z = .02 + i*.106
            part(out, (x, 1, z), (x+.004, 1.99, z+.004), INK)
        for y in (1.47, 1.93):
            part(out, (x, y, .02), (x+.004, y+.06, .98), MARK if y > 1.8 else INK)
    for z in (.02, .976):
        for i in range(8):
            x = .017 + i*.137
            part(out, (x, 1, z), (x+.004, 1.99, z+.004), INK)
        for y in (1.47, 1.93):
            part(out, (.015, y, z), (.984, y+.06, z+.004), MARK if y > 1.8 else INK)
    for x in (.10, .27):
        part(out, (x, 1, .115), (x+.14, 1.87, .225), 0xBAC3C2)
        part(out, (x+.012, 1.87, .13), (x+.128, 1.91, .21), INK)
        for i in range(7):
            z = .13 + .012*i
            part(out, (x+.012, 1.91, z), (x+.128, 1.95, z+.004), STEEL)
    return out


def door():
    out = []
    part(out, (0, 0, 0), (1, 1, 1), INK)
    for i in range(2):
        x = .027+i*.48
        for j in range(6):
            y = .024+j*.154
            part(out, (x, y, -.04), (x+.466, y+.146, 0), 0x677D83, .67)
        for dx in (.018, .43):
            part(out, (x+dx, .024, -.115), (x+dx+.022, .94, -.04), SLATE)
        part(out, (x+.041, .54, -.068), (x+.429, .583, -.04), MARK)
    part(out, (0, .946, -.14), (1, 1, 0), 0x758588)
    return out


def concrete(cap):
    out = []
    part(out, (0, 0, 0), (1, 1, 1), 0xBDC3C5 if cap else 0xCACFCE, .64 if cap else .52)
    if not cap:
        # Form-tie recesses in the casting. Paired at both exposed faces.
        for i in range(4):
            x = .09 + .27*i
            for y in (.21, .77):
                for z in (-.003, 1):
                    part(out, (x, y, z), (x+.012, y+.018, z+.003), 0x4B4C47)
    return out


def roof():
    out = []
    part(out, (0, 0, 0), (1, .185, 1), SLATE, .56)
    # Plain pitched industrial roof with longitudinal clerestory. No dormer.
    for z, nz in ((0, -1), (1, 1)):
        pts = [(0,.185,z), (1,.185,z), (.5,1,z)]
        if nz < 0:
            pts.reverse()
        triangle(out, *pts, 0x87979A, uv_scale=(4., .6))
    for sign in (-1, 1):
        def p(t,z,h=0):
            return (.5 + sign*t*.5, 1-.815*t+h, z)
        def sheet(a,b,z0,z1,h,col):
            pts = [p(a,z0,h),p(a,z1,h),p(b,z1,h),p(b,z0,h)]
            if sign < 0:
                pts.reverse()
            quad(out, *pts, col, uv_scale=(5., 5.))
        sheet(0, 1, 0, 1, 0, 0xADBDC3)
        for i in range(1, 16):
            t = i/16
            sheet(t, t+.006, 0, 1, .015, 0x53626C)
        for z in (.12, .39, .66):
            sheet(.23, .42, z, z+.208, .026, INK)
            for i in range(4):
                v = z+.006+.05*i
                sheet(.24, .41, v, v+.045, .031, 0x91ABB2)
        x = .5 + .498*sign
        part(out, (x-.004, .09, 0), (x+.004, .22, 1), STEEL)
    # The upper fascia and folded capping are visible at grazing angles.
    part(out, (.486, .965, -.004), (.514, 1.03, 1.004), STEEL)
    for z in (.27,.69):
        part(out, (.451, .91, z), (.549, 1.13, z+.094), SLATE)
        part(out, (.445, 1.13, z-.004), (.555, 1.17, z+.098), PALE)
    return out


def girder():
    out = []
    part(out, (0, 0, 0), (1, 1, 1), SLATE)
    for y in (.02,.87):
        part(out, (0,y,-.035), (1,y+.11,1.035), STEEL)
    part(out, (0,.42,-.01), (1,.59,1.01), 0x6C8088)
    return out


def mast():
    out = []
    for i in range(6):
        w = .34-i*.034
        part(out, (.5-w,i/6,.5-w), (.5+w,(i+1)/6,.5+w), PALE if i%2 else ORANGE)
    part(out, (.445, 1, .445), (.555, 1.23, .555), SLATE)
    part(out, (.36, 1.22, .36), (.64, 1.27, .64), 0xF33117)
    return out


def deciduous(seed, weeping):
    """Split real branch forks from leaf sprays for opaque and cutout passes.

    The trunk is rooted at the origin. Branch direction, card orientation and
    the soft normal of the leaf clump are independent to avoid flat dark fans.
    """
    rng = Random(seed)
    bark, leaves = [], []

    def offset(p, axis, distance):
        return tuple(v + a*distance for v, a in zip(p, axis))

    def normalized(v):
        scale = 1/hypot(*v)
        return tuple(k*scale for k in v)

    # Keep bark and canopy random streams separate so adding a twig does
    # not accidentally move all subsequent leaf sprays.
    stem_rng = Random(seed ^ 0x3271D)
    def cross(a, b):
        x,y,z = a
        u,v,w = b
        return y*w-z*v, z*u-x*w, x*v-y*u

    def along(a, b, t):
        return tuple(v + (w-v)*t for v,w in zip(a,b))

    stem = []
    seam = None

    def branch(a, b, ra, rb, sides, trunk=False, leader=False):
        nonlocal seam
        # Bend in two planes and transport a common radial frame along
        # the local tangents. Arc length keeps bark off the UV singularity
        # that a horizontal branch would have with world-height mapping.
        step = tuple(t-s for s,t in zip(a,b))
        length = hypot(*step)
        tangent = normalized(step)
        side = normalized(cross(tangent, (0,0,1) if abs(tangent[2]) < .88 else (1,0,0)))
        back = cross(tangent, side)
        secondary = sides < 7 or ra < .029
        n = 2 if length < .1 else 4 if secondary else 3
        bias = length * (.13 if secondary else .051)
        q = stem_rng.uniform(-1,1)*bias
        r = stem_rng.uniform(-1,1)*bias
        phase = stem_rng.uniform(0,tau)
        points = [a]
        for j in range(1,n):
            t = j/n
            arc = sin(t*tau*.5)
            p = offset(along(a,b,t), side, arc*(q+stem_rng.uniform(-.31,.31)*bias))
            p = offset(p, back, arc*r)
            # Uneven droop, recovery and scars on the longer branches.
            p = offset(p, (0,1,0), (.7 if weeping else -.64)*arc*bias if secondary else 0)
            points.append(p)
        points.append(b)
        rings = []
        distance = -seam[1]/7 if trunk and seam else a[1]
        cols = []
        base = 0xDDD9CF if weeping else 0xB49F92
        for j, p in enumerate(points):
            t = j/n
            l, h = points[max(0,j-1)], points[min(n,j+1)]
            axis = normalized(tuple(v-u for u,v in zip(l,h)))
            back = normalized(cross(axis,side))
            side = cross(back,axis)
            radius = (ra + (rb-ra)*t) * (1.11 if j==0 else stem_rng.uniform(.95,1.04))
            if j:
                distance += hypot(*(v-u for u,v in zip(points[j-1],p)))
            ring = []
            # 12 -> 10 -> 8 -> 7 -> 7 -> apex. One transitional side
            # pays for the change from open pipes to one continuous stem.
            count = sides + int(leader and j == 1)
            for i in range(count):
                angle = tau*i/count
                swell = 1+.115*cos(angle*3+phase)+.055*cos(angle*5+phase*.6+t*.8)
                limb = offset(p,side,radius*swell*cos(angle))
                ring.append(offset(limb,back,radius*swell*sin(angle)))
            tone = .65 if p[1] < .05 else (.81 if j == 0 else .98)
            cols.append(shade(base,tone*stem_rng.uniform(.94,1.04)))
            rings.append((ring, -distance*7))
        if trunk:
            stem.extend(points[1:] if stem else points)
            if seam:
                rings[0], cols[0] = seam[:2], seam[2]
            seam = (*rings[-1], cols[-1])
        for j, ((one, v0), (two, v1)) in enumerate(zip(rings, rings[1:])):
            lo, hi = cols[j], cols[j+1]
            if leader and j == n-1:
                for i in range(len(one)):
                    u = i/len(one)
                    w = (i+1)/len(one)
                    triangle(bark, one[i], one[(i+1)%len(one)], b, hi,
                             uvs=((u,v0),(w,v0),((u+w)*.5,v1)), colors=(lo,lo,hi))
                continue
            if len(one) != len(two):
                # Advance the side whose next azimuth comes first. Each
                # shared rim edge is used exactly once in each direction.
                m, k = len(one), len(two)
                x = z = 0
                while x < m or z < k:
                    edge = ((x/m, v0), (z/k, v1))
                    if (x+1)*k <= (z+1)*m:
                        triangle(bark, one[x%m], one[(x+1)%m], two[z%k], hi,
                                 uvs=(edge[0], ((x+1)/m,v0), edge[1]), colors=(lo,lo,hi))
                        x += 1
                    else:
                        triangle(bark, one[x%m], two[(z+1)%k], two[z%k], hi,
                                 uvs=(edge[0], ((z+1)/k,v1), edge[1]), colors=(lo,hi,hi))
                        z += 1
                continue
            for i in range(sides):
                k = (i+1)%sides
                u0,u1 = i/sides,(i+1)/sides
                quad(bark, one[i], one[k], two[k], two[i], hi,
                     uvs=((u0,v0),(u1,v0),(u1,v1),(u0,v1)), colors=(lo,lo,hi,hi))

    # Published local envelope. A long shoot may thin a cluster on the
    # exposed side, but may not move the branch tip or expand the bounds.
    bounds = (((-.77361947, .72985864), (.24207404, 1.11673760), (-.65505129, .62885064))
              if weeping else
              ((-.70169055, .81100661), (.26416358, 1.10001457), (-.78704453, .77446246)))

    def corymb(center, span, nod):
        """Five arched sprays and nine terminal shoots cost 38 triangles.

        All five midribs meet the solid fork. The younger stems branch
        from the raised vertices, sharing their parent's arch and aspect.
        """
        # Retain the existing stream position for later woody branches.
        # Each original crown consumed 19 cards of seven scalars each.
        samples = [tuple(rng.random() for _ in range(7)) for _ in range(19)]
        cluster = len(leaves)
        elbows = []
        ribs = []
        for j, (spin, pitch, travel, size, bank, spread, tone) in enumerate(samples[:14]):
            primary = j < 5
            if primary:
                start = center
                a = tau * (j * .38197 + spin * .12) + samples[14 + j][0] * .24
                tilt = -.27 + 1.22 * pitch - nod * .63
                length = span * (1.02 + .42 * size)
            else:
                start, heading = elbows[(j - 5) % 5]
                a = heading + (1 if j < 10 else -1) * (.48 + .98 * spin)
                # The outermost birch shoots hang below their supporting
                # fork. An ash keeps a mix of lateral and ascending tips.
                tilt = -.94 + 1.48 * pitch - nod * 1.46
                length = span * (.67 + .40 * size)
            dx, dz = cos(a), sin(a)
            spray = (cos(tilt)*dx, sin(tilt), cos(tilt)*dz)
            end = offset(start, spray, length)
            roll = (bank - .5) * 2.36
            width = span * (.66 + .46 * spread) * (1.06 if primary else .91)

            def edge(p, angle, radius):
                across = (cos(angle)*dz - sin(angle)*sin(tilt)*dx,
                          sin(angle)*cos(tilt), -cos(angle)*dx - sin(angle)*sin(tilt)*dz)
                return offset(p, across, radius)

            turn = (travel - .5) * .93
            # The blade narrows toward its petiole. Keep both ends
            # centred on the stem through the final cluster fit.
            neck = 0.62 * width
            corners = (edge(start, roll, -neck), edge(start, roll, neck),
                       edge(end, roll + turn, width), edge(end, roll + turn, -width))
            uv = ((0,1), (1,1), (1,0), (0,0))
            tint = (.90 + .24 * tone) * (.8 + .23 * center[1])
            col = shade(0xC4C9C4 if weeping else 0x9ABAC5, tint)
            root = shade(col, .64 if primary else .79)
            colors = (root, root, col, col)
            first = len(leaves)
            if primary:
                mid = along(start, end, .53)
                elbow = offset(mid, (0, 1, 0), span * (.11 + .13 * travel + .11 * nod))
                elbows.append((elbow, a))
                for i in range(4):
                    k = (i + 1) % 4
                    triangle(leaves, corners[i], corners[k], elbow, col,
                             uvs=(uv[i], uv[k], (.5, .47)),
                             colors=(colors[i], colors[k], shade(col, .94)))
            else:
                quad(leaves, *corners, col, uvs=uv, colors=colors)
            ribs.extend((start, end) for _ in range(first, len(leaves)))
        # The same affine contraction applies to all branches in the
        # cluster. Thus every child midline stays on its parent's elbow.
        scale = []
        for axis, (low, high) in enumerate(bounds):
            anchor = center[axis]
            extent = [v[axis] - anchor for v in leaves[cluster:]]
            scale.append(min(1., (low-anchor)/min(extent), (high-anchor)/max(extent)))
        for idx in range(cluster, len(leaves)):
            v = leaves[idx]
            x, y, z = (p + (q - p) * s for p, q, s in zip(center, v, scale))
            # Transfer the local curvature of the spray onto the broader
            # cluster normal, continuously across the shared diagonal.
            rib = along(*ribs[idx-cluster], 1. - v[7])
            dx, dy, dz = ((p-q)*s for p, q, s in zip(v, rib, scale))
            n = normalized((.62*(x-center[0]) + .26*x + 0.28*dx,
                            .15 + (y-center[1])*.81 + 0.28*dy,
                            .62*(z-center[2]) + .26*z + 0.28*dz))
            leaves[idx] = (x, y, z) + n + v[6:]

    foot, fork = (0, -.075, 0), (.018,.276,-.027)
    middle, top = (-.03,.524,.048), (.06,.851,-.005)
    knee = (-.006,.082,.009)
    butt = (.003, .021, -.003)
    branch(foot, butt, .082, .061, 12, trunk=True)
    branch(butt, knee, .062, .043, 12, trunk=True)
    branch(knee, fork, .044, .034, 12, trunk=True)
    branch(fork, middle, .036, .026, 10, trunk=True)
    branch(middle, top, .027, .009, 7, trunk=True, leader=True)
    # The first roots support the stem above the soil line. Each bends
    # once over the ground before diving beneath the heightfield.
    for i in range(7):
        a = i*tau/7 + rng.uniform(-.26,.26)
        end = rng.uniform(.13,.21)
        shoulder = (end*.46*cos(a), rng.uniform(-.002,.021), end*.46*sin(a))
        start = (0,rng.uniform(.042,.077),0)
        branch(start, shoulder, .031, .016, 7)
        b = a + rng.uniform(-.26,.26)
        branch(shoulder, (end*cos(b),-.044,end*sin(b)), .018, .003, 7)

    # Evaluate attachments on the actual swept trunk, including its lean.
    # A chord between control points can miss a bowed stem entirely.
    def stem_at(y):
        for a, b in zip(stem, stem[1:]):
            if a[1] <= y <= b[1]:
                return along(a, b, (y-a[1])/(b[1]-a[1]))
        raise ValueError("attachment outside trunk")

    def crown_limb(index, base, fork, tips, radius, angle):
        # A continuous leader through the fork, a smaller lateral rooted
        # inside it and two or three tapered twigs. This replaces the old
        # three open pipes and their short, blunt offshoots.
        minor, leader = tips
        extra = index % 3 != 1
        short = hypot(*sub(minor, fork)) < .10
        rng = Random(seed * 9701 + 419 * index)

        def heading(a, b):
            return normalized(sub(b, a))

        def curve(a, b, first, last, n):
            return list(branches.growth(a, b, first, last, n,
                        rng.uniform(-.054, .054), rng.uniform(-.045, .019)))

        def shoot(path, widths, sides, wrap):
            pigment = 0xDCD9D0 if weeping else 0xB49F92
            branches.sweep(bark, path, widths, sides, shade(pigment, rng.uniform(.9, 1.03)),
                           rng.uniform(0., tau), .53, 7., wrap)

        def twig(path, j, turn, width, n=3):
            p = path[j]
            direction = heading(path[j-1], path[j+1])
            az = angle + turn * rng.uniform(.48, 1.41)
            reach = min(radius*.22, hypot(*sub(path[0], path[-1]))*.44)
            end = offset(p, (cos(az), rng.uniform(-.12, .88), sin(az)), reach)
            axis = heading(p, end)
            points = curve(p, end, normalized(offset(axis, direction, .58)),
                           normalized(offset(axis, (0,1,0), .27)), n)
            shoot(points, [width*(1-i/n) for i in range(n+1)], 3, .085)

        # Shared bisector at the fork. The side branch follows the parent
        # briefly before diverging. A short side shoot releases two spans.
        axis, stemward = heading(base, fork), heading(fork, leader)
        bisector = normalized(offset(axis, stemward, 1.))
        start = normalized(offset(axis, (0,1,0), rng.uniform(-.25, .32)))
        lower = curve(base, fork, start, bisector, 5)
        n = 4 if short and extra else 5
        upwards = normalized(offset(stemward, (0,1,0), .40))
        higher = curve(fork, leader, bisector, upwards, n)
        root = .0138 - .0051*index/17
        widths = [root*(1.15, .92, .81, .72, .64)[i] for i in range(5)]
        widths += [root*.56*(1-i/n)**.81 for i in range(n+1)]
        shoot(lower[:-1]+higher, widths, 5, .25)
        side = heading(fork, minor)
        m = (3 if extra else 2) if short else (5 if extra else 4)
        lateral = curve(fork, minor, normalized(offset(side, bisector, .54)),
                        normalized(offset(side, (0,1,0), .21)), m)
        shoot(lateral, [root*.35*(1-i/m)**.86 for i in range(m+1)],
              4 if extra else 5, .153)
        # Leader + lateral + offshoots cost 160 triangles, +16 with
        # a lower twig and -20 for a short lateral in the old budget.
        if extra:
            twig(lower, 2, 1, root*.28, 4 if short else 3)
        twig(lateral, m//2, -1, root*.115)
        twig(higher, n//2, 1, root*.16)

    weld_normals(bark, crease_cos=.68)
    # Preserve the crown stream. The separate wood stream no longer
    # determines any leaf position, atlas coordinate or instance bound.
    for i in range(17):
        t = i/17
        a = i*2.39996 + rng.uniform(-.32,.32)
        radius = (.47 if weeping else .56)*(1.-.53*t*t)*rng.uniform(.82,1.09)
        start = .16+.45*t+rng.uniform(-.035,.035)
        direction = a+rng.uniform(-.35,.24)
        node = (.54*radius*cos(direction), start+rng.uniform(.106,.212), .54*radius*sin(direction))
        tips = []
        for sign in (-1,1):
            direction = a+sign*rng.uniform(.09,.39)
            length = radius*(1. if sign>0 else .71)
            height = .53+.35*t+rng.uniform(-.07,.04)
            tip = (length*cos(direction),height,length*sin(direction))
            tips.append(tip)
            corymb(tip, rng.uniform(.125,.218), .42 if weeping and sign>0 else 0.)
        crown_limb(i, stem_at(start), node, tips, radius, a)
    corymb(top, .185, -.34)
    return bark, leaves


def tree_modules():
    """Yield tree-only records for cheap validation of the published pack."""
    yield from conifers.modules()
    for name, seed, weeping in (("range_ash", 594, False), ("range_birch", 714, True)):
        bark, leaves = deciduous(seed, weeping)
        yield name + "_bark", .88, 0, 5, 0, bark
        yield name, .82, 0, 6, 1, leaves


def build():
    # Key, perceptual roughness, metallic factor, SurfaceKind, flags, vertices.
    parts = [
        ("masonry", .84, 0, 12, 0, wall(False, False)),
        ("masonry_plain", .84, 0, 12, 0, wall(False, True)),
        ("hangar", .72, .46, 3, 0, wall(True, False)),
        ("hangar_plain", .72, .46, 3, 0, wall(True, True)),
        ("gable_zinc", .69, .65, 3, 0, roof()),
        ("door", .66, .52, 3, 0, door()),
        ("frame", .63, .49, 3, 0, girder()),
        ("stone", .91, 0, 12, 0, concrete(True)),
        ("wall_plain", .88, 0, 12, 0, concrete(False)),
        ("range_gallery", .79, .32, 3, 0, gallery()),
        ("range_cabin", .16, .64, 3, 0, cabin()),
        ("range_mast", .57, .38, 3, 0, mast()),
    ]
    for i in range(4):
        key = "masonry_windows" + (f"_{i}" if i else "")
        parts.append((key, .3, .25, 8, 2, glazing(i)))
    parts.extend(tree_modules())
    data = bytearray(b"WKM3")
    for name, rough, metal, surface, flags, verts in parts:
        data.extend(struct.pack("<H", len(name)) + name.encode("ascii"))
        data.extend(struct.pack("<ffBBI", rough, metal, surface, flags, len(verts)))
        for v in verts:
            data.extend(struct.pack("<8fI", *v))
    return bytes(data)


if __name__ == "__main__":
    DEST.write_bytes(build())
