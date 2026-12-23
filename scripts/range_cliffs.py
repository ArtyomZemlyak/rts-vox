"""Local rock beds of Proving Ground. World coordinates and offsets are dm.

All shapes are added to the same heightfield that the simulation uses.
Visual stone scans are optional and have no part in this bake.
"""
from dataclasses import dataclass
from math import cos, hypot, sin


def smooth(t):
    t = min(1., max(0., t))
    return t * t * (3 - 2 * t)


@dataclass(frozen=True)
class Patch:
    origin: tuple
    cell: int
    size: tuple
    offsets: bytes

    @classmethod
    def from_samples(cls, origin, cell, size, samples):
        w, d = size
        if (min(origin) < 0 or cell not in (1, 2, 4, 8) or min(w, d) < 3
                or len(samples) != w*d or len(samples) > 2_000_000):
            raise ValueError("Invalid relief patch dimensions")
        if not -128 <= min(samples) <= max(samples) <= 127:
            raise ValueError("Relief offsets exceed a signed byte")
        if any(samples[:w]) or any(samples[-w:]) or any(samples[::w]) or any(samples[w-1::w]):
            raise ValueError("Relief must meet the unmodified terrain at its outer ring")
        return cls(origin, cell, size, bytes(n & 255 for n in samples))

    def ron(self):
        x, z = self.origin
        w, d = self.size
        return (f'(origin: ({x},{z}), cell: {self.cell}, size: ({w},{d}), '
                f'offsets: "{self.offsets.hex()}")')

    def at(self, x, z):
        x -= self.origin[0]
        z -= self.origin[1]
        w, d = self.size
        cell = self.cell
        if not 0 < x < (w-1)*cell or not 0 < z < (d-1)*cell:
            return 0
        i, dx = divmod(x, cell)
        j, dz = divmod(z, cell)
        k = j*w + i
        def row(index):
            a, b = self.offsets[index:index+2]
            return ((a ^ 128) - 128)*(cell-dx) + ((b ^ 128) - 128)*dx
        value = row(k)*(cell-dz) + row(k+w)*dz
        # The signed residual rounds independently of the coarse height.
        area = cell*cell
        return (-1 if value < 0 else 1)*((abs(value) + area//2)//area)


@dataclass(frozen=True)
class Surface:
    packed: str
    patches: tuple

    def offset(self, x, z):
        return sum(p.at(x, z) for p in self.patches)

    def relief(self):
        return ", ".join(p.ron() for p in self.patches)


def quarry_cut(x, z, height, material):
    """Weathered return of the quarry between the road and the low pools.

    Work along strike and across slope in decimetres. Keep the 9.6 m road,
    both shoulders and the dry perimeter of the pools at their exact grades.
    Two ribs flank a wash. The shorter downstream ledge splits at a joint.
    """
    s = (x + z - 7520)*.7071067812
    t = (z - x)*.7071067812
    if not -498 < s < 396 or not 112 < t < 340:
        return height, material
    keep = smooth((t-112)/43)*smooth((340-t)/72)
    keep *= smooth((s+498)/91)*smooth((396-s)/87)
    keep *= smooth((hypot(x-3677, z-4154)-108)/75)
    if keep < .001:
        return height, material
    debris = .57*sin(s/14 + t/43) + .43*cos(t/17-s/23)
    offset = 12*cos(s/47) - 6*sin(s/18 + t/39) + 4*debris
    # Lower the old constant grade. The tips of the firmer bedding planes
    # and fans of scree build it back up at different distances from the road.
    toe = 33*sin((s+170)/76) + 12*cos(s/34) + offset
    source = height
    grade = min(height, 2 + 46*smooth((t-145-toe)/148))
    cut = 0.
    for left, right, nose, dip, top, setback, tilt in (
        (-452, -273, 212, -.49, 61, 38,  .079),
        (-357, -135, 147,  .32, 45, 28, -.092),
        (-210,  -76, 182, -.32, 75, 38,  .092),
        (-188,  -69, 156, -.41, 46, 22, -.053),
        (-114,  -35, 217, -.32, 57, 55,  .052),
        ( -61,   39, 204,  .27, 68, 32, -.154),
        (  48,  100, 237,  .42, 42, 21, -.018),
        ( 135,  231, 153, -.23, 55, 21, -.089),
        ( 220,  370, 178,  .39, 61, 36,  .094),
    ):
        along = s - (left+right)*.5
        bank = t - nose - dip*along - offset
        # The two ends recede on different strikes. Break the upper bed
        # at the cross joints, preserving a skirt below the vertical step.
        room = min(bank, (s-left)+.22*bank+9*debris,
                   (right-s)+.14*bank-7*debris)
        if room < -46:
            continue
        joint = min(abs(s+124-.48*(t-196)), abs(s+256+.2*(t-164)),
                    abs(s+34+.63*(t-180)), abs(s-274+.31*(t-206)))
        crack = smooth((29-joint)/23)
        slab = room - setback + .42*offset - 21*crack
        back = smooth((326+offset-t)/62)
        crown = top+tilt*along+.082*(t-212)+2.8*debris
        bite = 11*crack+8*smooth((45-abs(along+27-.21*bank))/40)
        wall = .29*smooth((room+49)/47) + .36*smooth((room+4)/16)
        wall += .35*smooth((slab+6)/17)
        runout = .8+.2*smooth((room+9)/27)
        cut = max(cut, back*wall*(runout*crown-bite))
    grade = max(grade, cut)
    # Detach the outer rib from the central tongue. Truncate the lower
    # bed where it meets the ramp, leaving a separate pile of fragments.
    seam = abs(s+91+.37*(t-190)+8*sin(t/31))
    grade -= 24*smooth((31-seam)/25)*smooth((272-t)/55)*smooth((t-145)/32)
    grade += 11*smooth(1-hypot((s+59)/48,(t-161-.12*s)/31))
    # A shallow V runs downslope to a gravel fan. Its route deflects
    # around a low sandstone toe instead of crossing the next bench.
    rill = s - 87 - .34*(t-196) - 11*sin(t/31)
    wash = smooth((58-abs(rill))/48)*smooth((t-129)/62)*smooth((340-t)/91)
    grade -= wash * (13+5*debris)
    grade += 12*smooth(1-hypot((rill+46)/57,(t-174+.25*rill)/39))
    fan = smooth(1-hypot((rill+28)/94,(t-161)/65))
    grade = max(0., grade+9*fan+1.6*debris)
    height = source+(grade-source)*keep
    if keep > .42:
        if cut > 35 and grade > 32:
            material = 6
        elif wash > .36 or fan > .37 or cut > 13:
            material = 10
    return height, material


def quarry_detail(elevation, x, z):
    """The exposed edge of the road cut, measured from the road centre."""
    s = (x + z - 7520)*.7071067812
    t = (z - x)*.7071067812
    if not -489 < s < 396 or not 112 < t < 340:
        return 0
    weight = smooth((s+489)/68)*smooth((396-s)/83)
    weight *= smooth((t-112)/40)*smooth((340-t)/55)
    weight *= smooth((hypot(x-3677, z-4154)-108)/75)
    if not weight:
        return 0
    h = elevation(x,z)
    # Weathering planes lean into the basin. Bedding lines are offset at
    # open joints, and the weaker bottom layer is undercut in a few places.
    rock = .5+.27*cos(.044*s+.023*t)-.22*sin(.071*s-.048*t)
    line = sin(.186*s+.051*t)+.57*cos(.27*t-.12*s)
    grit = .41*sin(.61*s+.17*t)+.35*sin(.75*t-.22*s)
    warp = 3.2*sin(s/15-t/23)+2.4*sin(t/8+s/26)+.74*line+.54*grit
    cuts = min(abs(s - a - b*(t-c) + .57*warp)
               for a,b,c in ((-378,.38,195),(-342,-.37,188),(-307,.27,193),
                (-260,-.32,166),(-191,-.24,182),(-158,.46,174),
                (-125,-.33,169),(-73,.31,211),(-43,.47,226),(-12,-.29,226),
                (27,.31,207),(156,-.43,168),(189,.19,208),(221,.37,211),
                (267,-.31,195),(292,.24,221),(338,-.28,247)))
    cleft = smooth((9-cuts)/7)
    fissure = smooth((4.1-cuts)/3.4)
    rib = smooth((36-abs(s+289+.22*(t-196)))/20)
    tooth = smooth((73-abs(s+144-.29*(t-180)))/23)
    shoulder = smooth((62-abs(s-198+.17*(t-209)))/33)
    erode = 1-smooth((88-abs(s-78+.41*(t-210)))/62)
    wear = (.45+.44*rock+.19*tooth)*erode
    # A shallow taper down to the road carries loose fragments over the
    # lower step. Joint gaps persist across beds but widen upslope.
    lift = h + .64*warp + 1.15*line + .51*grit - 3.2*cleft
    lift += tooth*(1.7+2.7*rock) + 3.9*shoulder - 6.8*rib
    dip = .075*(t-196)+1.86*sin(s*.041+t*.034)+.38*line
    slab = lift-dip
    target = dip + min(12.,slab)*.72
    target += .129*max(0.,slab-12)
    for i, thickness in ((17,10), (29,17), (49,14), (64,10)):
        toe = i+1.44*sin(s*.047+t*.067+.17*i)+.57*line+.54*grit
        edge = slab-toe
        target += thickness*(.14*smooth((edge+9)/12)+.86*smooth((edge+2.4)/5.5))
    target += .51*line+.57*grit-fissure*(5.8+3.1*rock)
    shape = (.23+.75*erode)*smooth((h-5)/10)
    cheek = max(tooth,shoulder,smooth((84-abs(s+3))/53))
    # A few broken plates at the foot of the cut have a separate strike.
    toe = 0.
    for a,b,u,v,turn,height in (
        (-352,156,25,11,-.18,12),(-326,145,21,17,.36,9),
        (-252,158,24,16,.22,10),(-196,161,22,17,.13,7),
        (-165,150,20,10,-.44,12),(-143,158,13,16,-.48,14),
        (-83,162,28,12,-.36,9),(-60,161,11,13,-.37,8),
        (-39,182,17,14,.32,13),(3,198,21,15,.53,11),
        (158,136,18,8,-.52,10),(201,139,25,11,.17,12),
        (228,159,15,12,.32,9),(274,185,23,10,.53,12),(306,187,17,11,-.2,9)):
        du,dv = s-a,t-b
        dx,dz = abs(du+turn*dv),abs(dv-turn*du)
        edge = min(u-dx,v-dz,.84*(u+v)-dx-dz)+line+grit+.18*warp
        toe = max(toe,(height+.14*du+.23*dv)*smooth((edge+4.)/6.))
    # Surviving harder slabs terminate at a joint. Keep long, oblique
    # bedding planes planar and stagger the chipped edges on each side.
    for a,b,u,v,turn,height,slope in (
        (-352,207,54,24,-.26,47,.081), (-332,239,38,27,-.28,62,.064),
        (-293,212,42,19,.14,39,-.084), (-227,193,43,21,.29,41,.047),
        (-170,187,45,21,-.41,47,-.063),(-136,231,53,24,-.31,60,.072),
        ( -84,217,27,19,-.21,39,.033), ( -60,232,36,22,.013,46,.066),
        ( -25,239,51,21,.31,55,-.075), ( 27,248,14,18,.29,38,-.085),
        ( 174,186,37,29,-.23,46,-.043), (223,224,43,35,.28,42,.031),
        ( 281,239,54,26,.36,41,.011), (296,256,31,34,.24,47,-.049)):
        du,dv = s-a,t-b
        dx,dz = abs(du+turn*dv),abs(dv-turn*du)
        edge = min(u-dx,v-dz,.84*(u+v)-dx-dz)+1.53*line+grit+.78*warp
        edge -= 7*cleft+2*fissure
        plane = height+slope*du+.094*dv+.54*line+.52*grit-2.7*cleft
        depth = max(0.,plane-target)
        apron = min(9.,depth)
        edge_step = apron*smooth((edge+12.)/11.)+(depth-apron)*smooth((edge+4.)/7.)
        target += edge_step
    detail = shape*(target-h) + toe*(1.-.53*cleft)*.79
    detail += wear*cheek*(.86*line+.42*grit)
    return round(max(-h,detail)*weight)


def settle_scree(rise, samples, origin, cell, size):
    """Redistribute loose material below the intact cap in whole decimetres."""
    nx, nz = size
    x0, z0 = origin
    surface, bed = {}, {}
    for j in range(1, nz - 1):
        for i in range(1, nx - 1):
            x, z = x0+i*cell, z0+j*cell
            s, t = (x+z-7520)*.7071067812, (z-x)*.7071067812
            if not (-474 < s < 380 and 120 < t < 285 and hypot(x-3677, z-4154) > 118):
                continue
            k = j*nx + i
            h = rise(x,z) + samples[k]
            if not 0 <= h < 36:
                continue
            # Keep a rock core at the main steps. Fines taper to a thin
            # veneer at their upper limit, secondary shelves retain chips.
            mobile = round(min(h, 15*smooth((36-h)/14)*smooth((t-120)/18)))
            surface[k], bed[k] = h, h-mobile
    order = list(surface)
    around = [(-nx, 100), (1, 100), (nx, 100), (-1, 100),
              (-nx-1, 71), (-nx+1, 71), (nx+1, 71), (nx-1, 71)]
    for turn in range(30):
        moved = 0
        order.reverse()
        for k in order:
            h = surface[k]
            if h <= bed[k]:
                continue
            best, target = 65*cell+50, k
            for delta, weight in around:
                grade = (h-surface.get(k+delta, h))*weight
                if grade > best:
                    best, target = grade, k+delta
            if target != k:
                surface[k] -= 1
                samples[k] -= 1
                surface[target] += 1
                samples[target] += 1
                moved += 1
        if not moved:
            break


def quarry_patch(rise):
    x0,z0,cell = 3160,3480,2
    nx,nz = 401,409
    samples = [quarry_detail(rise, x0+i*cell, z0+j*cell) for j in range(nz) for i in range(nx)]
    settle_scree(rise, samples, (x0, z0), cell, (nx, nz))
    return Patch.from_samples((x0, z0), cell, (nx, nz), samples)

# Dipping cap and its staggered lower beds above the firing line.
# centre, local half widths, yaw (tangent), elevation and dip along X and Z.
# All lengths in decimetres relative to the main datum.
RIDGE_BEDS = (
    (5102,4507,51,43, .28,119, .06, .12),
    (5167,4519,63,51, .21,155, .07, .16),
    (5192,4462,42,37, .25,154, .22, .09),
    (5178,4470,19,18,-.34,169, .13, .18),
    (5209,4494,45,33,-.28,199, .16, .11),
    (5242,4512,26,37,-.31,215,-.04, .06),
    (5309,4556,79,31,-.36,180,-.17, .08),
    (5312,4459,46,22, .16,143,-.07, .26),
    (5347,4443,16,16, .19,131,-.33, .21),
    (5402,4579,38,44, .31,159, .25, .13),
    # North-west face and collapsed cap of the middle buttress.
    (5404,4465,45,33,-.22,118,-.09, .12),
    (5460,4502,43,52,-.23,187, .17, .14),
    (5444,4536,27,42,-.19,213, .19, .05),
    (5479,4549,78,43,-.21,232, .12, .16),
    (5459,4555,39,25, .39,254, .09, .14),
    (5510,4596,27,62,-.22,269,-.05, .06),
    (5543,4562,23,48,-.31,245,-.10, .12),
    (5557,4504,41,20,-.26,191,-.24, .26),
    (5602,4549,34,32, .20,168,-.25, .09),
    (5583,4654,51,36,-.28,207,-.21, .08),
    (5640,4636,31,44, .18,171,-.19, .11),
    # Dry ravine and twin bluffs east of the wash.
    (5682,4436,41,18, .19,108, .08, .14),
    (5722,4480,43,26, .21,137, .13, .11),
    (5749,4508,31,28, .26,168, .18, .17),
    (5799,4515,37,60, .29,191, .04, .07),
    (5829,4501,24,44, .28,184,-.14, .12),
    (5825,4441,31,24,-.26,129,-.15, .16),
    (5864,4554,40,65,-.43,203, .18, .19),
    (5917,4482,32,48,-.26,208, .21, .10),
    (5932,4451,79,24,-.29,186, .16, .15),
    (5988,4462,36,33,-.21,218,-.16, .13),
    (6021,4443,61,24, .47,149,-.25, .13),
    (5895,4532,21,28,-.38,238,-.25, .20),
    (5928,4492,37,35, .29,236, .09, .12),
    (5989,4507,28,33, .39,268, .03, .11),
    (6019,4541,32,41, .26,254,-.14, .09),
    (5434,4487,30,22,-.26,190,-.15, .16),
    (5554,4514,34,32, .24,234, .15, .17),
    (5589,4556,27,42,-.19,221,-.22, .29),
    (5276,4501,18,37, .23,186, .04, .20),
    (5910,4587,34,51, .49,267, .11, .13),
    (5940,4536,48,69,-.27,273, .14, .12),
    (5964,4564,31,45,-.29,293, .01, .22),
    (6005,4509,37,26,-.37,245, .09, .12),
    (6026,4576,60,57, .33,251,-.16, .07),
    (6043,4569,25,28, .31,271,-.15, .02),
    (6038,4654,44,29, .15,226,-.15, .15),
    (6086,4516,40,25, .23,186,-.21, .26),
    (6149,4497,80,40, .25,141, .11, .07),
    (6192,4561,39,51, .11,167, .15, .19),
)


def ridge_detail(x, z, h, beds, spurs):
    if h < 22 or z <= 4352 or abs(x-z) < 198:
        return 0
    mask = smooth((z-4352)/62)*smooth((4850-z)/105)*smooth((x-4920)/98)*smooth((6330-x)/93)
    mask *= smooth((h-22)/68)*smooth((x-z-198)/115)
    if not mask:
        return 0
    u, v = x-5520, z-4550
    ripple = .8*sin(.27*x+.16*z)+.61*sin(.38*z-.11*x)+.33*cos(.72*x-.43*z)
    curl = 2.2*sin(x*.049+z*.127)+1.4*cos(z*.074-x*.121)+1.3*ripple
    shoulder = sin(.025*x+.044*z)+.62*cos(.071*x-.046*z)
    # Oblique joints cut through adjacent beds, with a much sparser second family.
    joint = abs((u + .31*v + 5.2*shoulder + 17*sin(.023*v+.003*u) + .36*curl + 41)%78 - 39)
    crack = abs((v - .45*u + 10*sin(.028*u-.006*v) + .42*curl + 27)%108 - 54)
    seam = max(smooth((8-joint)/6), .8*smooth((7-crack)/5))
    dip = -.082*u+.13*v+3.1*shoulder+.84*ripple
    # Lower sandstone steps and broad weathering on the old scarp.
    level = h - dip + .82*curl
    phase = (level+4.)%41/41.
    slab = .32*phase+.68*smooth((phase-.33)/.31)
    target = h+(slab-phase)*41 + 1.4*curl + 2.9*shoulder
    for cx, cz, du, dv, turn, top, sx, sz in beds:
        a, b = x-cx, z-cz
        ax, az = abs(a+turn*b), abs(b-turn*a)
        edge = min(du-ax, dv-az, .82*(du+dv)-ax-az, .87*(du+dv)-abs(.79*a-.83*b))
        edge += .77*curl + 1.7*shoulder - 6.4*seam
        if edge < -27:
            continue
        plane = top + sx*a + sz*b + .51*curl + 1.3*ripple
        extra = min(max(0., plane-target), 78.)
        skirt = min(24., extra)
        target += skirt*smooth((edge+27)/23) + (extra-skirt)*smooth((edge+6)/11)
    target -= seam*(9.5+3.8*shoulder)
    # Two discontinuous fault sets break the exposed crowns into larger
    # tilted blocks. Cracks widen toward a free face, then die in the talus.
    incision = 0.
    for a,b,du,dv,tilt,depth in (
            (5908,4541,16,73, .24,31), (5978,4513,11,45,-.18,26),
            (6013,4546,26,72,-.25,34), (6043,4500,10,52, .31,25),
            (5918,4585,12,39,-.17,27), (5950,4513, 8,40, .16,16),
            (5468,4526,16,66,-.16,28), (5531,4523,13,48,-.29,29),
            (5558,4531,12,40,-.42,19), (5514,4593,11,93, .44,19),
            (5200,4516,16,64, .29,33), (5267,4463,14,39,-.41,19),
            (5240,4565,11,49,-.31,23), (5796,4457,18,55, .28,22)):
        dy = z-b
        if abs(dy) >= dv:
            continue
        dx = x-a-tilt*dy+1.6*shoulder+.43*curl
        cross = smooth((du-abs(dx)) / (.61*du))
        along = smooth((dv-abs(dy)) / (.48*dv))
        incision = max(incision, depth*cross*along)
    # Inclined erosion channels cross several bedding planes.
    target -= incision*(.86+.15*shoulder)
    wind = smooth((h-144)/76)*smooth((4728-z)/166)
    phase = (target - .13*u + .37*v + 3.2*shoulder + curl + 12)%38/38.
    target += wind*((smooth((phase-.30)/.36)-phase)*34 - 4.5*seam)
    for cx,cz,_,_,_,lift in spurs:
        d = hypot(x-cx,z-cz)
        mask *= smooth((d-25)/27)
        limit = 170 + lift - min(25., .45*abs(x-cx)) + .40*max(d-54,0.)
        target -= smooth((168-d)/62)*max(0., target-limit)
    return round(max(-48., min(78., target-h))*mask)


def bound_faces(base, offsets, width, cell):
    """Limit a sharp new break without filling a natural ravine or disturbing the rim.

    Shrink only added relief, keeping all zero anchors and legacy slopes. Each
    adjustment strictly reduces total absolute offset, even where signs differ.
    """
    if len(base) != len(offsets) or not offsets or width < 1 or len(base) % width or cell < 1:
        raise ValueError("Invalid slope constraint")
    # The far projection samples four-dm columns. Limit diagonal rise
    # to its eight-width reconstruction budget at *each* relief node.
    axial, diagonal = cell*5, cell*8
    neighbours = ((1,0,axial), (0,1,axial), (1,1,diagonal), (-1,1,diagonal))
    dirty = range(len(offsets))
    while dirty:
        more = set()
        for k in dirty:
            for di, dj, reach in neighbours:
                if not 0 <= k%width+di < width:
                    continue
                other = k+di+dj*width
                if other >= len(base):
                    continue
                original = base[k]-base[other]
                diff = original+offsets[k]-offsets[other]
                excess = abs(diff)-max(reach, abs(original))
                if excess <= 0:
                    continue
                upper, lower = (k, other) if diff > 0 else (other, k)
                trim = min(max(0, offsets[upper]), excess)
                offsets[upper] -= trim
                offsets[lower] += excess-trim
                for i in (upper, lower):
                    more.add(i)
                    if i % width:
                        more.add(i-1)
                    if i >= width:
                        more.add(i-width)
                        if i%width > 0:
                            more.add(i-width-1)
                        if i%width+1 < width:
                            more.add(i-width+1)
        dirty = sorted(more)


def ridge_patch(rise, spurs):
    x0,z0,cell = 4912,4344,2
    nx,nz = 717,257
    samples, base = [], []
    for z in range(z0, z0+nz*cell, cell):
        beds = [p for p in RIDGE_BEDS if abs(z-p[1]) <= p[3]+.5*p[2]+46]
        for x in range(x0, x0+nx*cell, cell):
            base.append(rise(x,z))
            samples.append(ridge_detail(x,z,base[-1],beds,spurs))
    bound_faces(base, samples, nx, cell)
    return Patch.from_samples((x0,z0), cell, (nx,nz), samples)

# Cross-slope surface runoff on the existing earthworks, in decimetres.
# Work on 20 cm nodes. No paint-only cuts through the shooting lanes.
def bank_footprint(x, z):
    # Keep a flat 6.4 m strip in each bay and a wider apron under the targets.
    clear = 1.
    for cx, cz in ((5400,4030),(5560,4140),(5720,4210)):
        gap = max(abs(x-cx)-58, cz-22-z, z-cz-73)
        clear = min(clear, smooth(gap/14.), smooth((abs(x-cx)-34)/11.))
    depot = max(x-5258, z-3829)
    # The hangar level is imposed by the simulation AFTER relief.
    # No material may be transported into the levelled rectangle.
    clear *= smooth(max(5848-x, z-4022)/10.)
    return clear*smooth(depot/16.)*smooth((z-3712)/44)*smooth((4330-z)/38)


def deposit_row(pairs):
    """Balanced midpoints on a cross-section with no net material change."""
    carry = 0
    values = []
    for a,b in pairs:
        midpoint, carry = divmod(a+b+carry, 2)
        values.append(midpoint)
    if carry:
        raise ValueError('Unbalanced cross-section in a bank')
    return values


def bank_patch(rise, banks, roots):
    x0,z0,cell = 5236,3700,2
    w,d = 323,321
    roots = [(x,z) for x,z,_ in roots if 5190<x<5940 and 3660<z<4370]
    samples = [0]*(w*d)
    for axis, height, end in banks:
        phase = axis/53
        for sign in (-1, 1):
            # Each slope catches its own runnels. Their narrowing heads
            # and widening fans are offset as they cross the batter.
            gullies = []
            for n in range(24):
                k = n + axis*.1823 + sign*.693
                head = 3736 + n*24 + 8.7*sin(k*2.37)
                width = 8.3 + 3.5*sin(k*.381) + 2.8*cos(k*1.72)
                strength = 3.75 + 2.85*sin(k*1.83) + 1.2*cos(k*2.74)
                gullies.append((head,width,strength,13*cos(k*3.13)+5*sin(k*.453)))
            for z in range(z0+cell,min(end+44,z0+(d-1)*cell),cell):
                if z <= 3712:
                    continue
                lean = 6*sin(z/72+phase)+2*cos(z/31-phase)
                layers = [g for g in gullies if abs(z-g[0])<43.]
                worn, fans = [], []
                for i in range(0 if sign==1 else cell,66,cell):
                    x = axis+i*sign
                    active = bank_footprint(x,z)*smooth((end+44-z)/57)
                    for rx,rz in roots:
                        if abs(x-rx)<45 and abs(z-rz)<45:
                            active *= smooth((hypot(x-rx,z-rz)-33)/12.)
                    if not active:
                        continue
                    u = i-sign*lean
                    high = rise(x,z)
                    # Taper before the original crest and foot. Some fine
                    # crumbling falls from the crest, even between rills.
                    down = min(1.,max(0.,u/49.))
                    wave = sin(.239*z+phase+i*.17) + .61*cos(z*.381+i*.091)
                    t = smooth((high-3)/12.)*smooth((44.-u)/14.)*smooth((u+2)/12.)
                    cut = 0.
                    for head, width, depth, span in layers:
                        v = (z-head-span*down+wave*1.65)/(width*(.69+.66*down))
                        ch = smooth(1.-abs(v))
                        cut = max(cut,depth*ch)
                    cut = max(0.,cut+.52+.64*wave+.63*sin(z/9.3+phase+down*2.34))
                    index = (z-z0)//cell*w+(x-x0)//cell
                    limit = min(high-2, round(active*cut*t))
                    if limit > 0:
                        worn.append((index,limit))
                    basin = smooth((u-27)/12.)*smooth((65-i)/15.)*smooth((18-high)/11.)
                    room = round(active*basin*(4.4+.68*wave))
                    if room>0:
                        fans.append((index,room))
                # Scale to the smaller mass. Cumulative rounding preserves the
                # signed amount in each cross-section, even beside concrete.
                total = [sum(v for _,v in half) for half in (worn,fans)]
                capacity = min(total)
                if capacity:
                    for side,amount,polarity in zip((worn,fans),total,(-1,1)):
                        full = placed = 0
                        for j, units in side:
                            full += units
                            new = (full*capacity+amount//2)//amount
                            samples[j] += polarity*(new-placed)
                            placed = new
    # The usual nearest-dm bilinear interpolation can remove more
    # sediment than it adds. Refine both axes here with error carry,
    # including the ends of the rows, before publishing real columns.
    grid = []
    for j in range(0,len(samples),w):
        line = samples[j:j+w]
        row = [0]*(2*w-1)
        row[::2] = line
        row[1::2] = deposit_row(zip(line, line[1:]))
        if grid:
            grid.extend(deposit_row(zip(grid[-len(row):],row)))
        grid.extend(row)
    return Patch.from_samples((x0,z0),1,(2*w-1,2*d-1),grid)
