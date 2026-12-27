"""Broken sandstone headlands beyond the two starting areas.

Map coordinates and elevations in decimetres. Nothing is written to terrain
or the movement grid. Used at both the far and near exterior sample pitches.
"""
import numpy as np
from scipy.ndimage import map_coordinates


# x, z, azimuth in radians, half length, half width, height above the plain,
# signed dip along the strike. Adjacent beds overlap. The gap between the
# western spurs follows the same wash as the road at the foot of the pass.
WEST = (
    (-1370, -1170, -.40, 780, 409, 564, -.064),
    (-913, -897, -.54, 479, 283, 362, -.033),
    (-681, -802, -.81, 268, 118, 276, .065),
    (-607, -592, -.21, 182, 91, 157, -.10),
    (-916, -285, 1.18, 455, 226, 209, -.143),
    (-662, -81, 1.22, 185, 108, 108, -.075),
    (-1448, 894, 1.01, 588, 335, 369, .14),
    (-1166, 1262, .85, 312, 211, 294, .064),
    (-837, 1472, .43, 252, 123, 164, -.17),
    (-1070, 2374, -.67, 453, 186, 233, .098),
    (777, -1251, -.21, 634, 310, 278, .08),
    (1136, -891, -.48, 364, 176, 171, .038),
    (1813, -1079, .42, 475, 170, 135, -.034),
    (2520, -1256, .48, 532, 264, 342, .17),
)
# Cross-cut the long continuation of the southern plateau. A headland
# and two broken toes stand west of a wash, a lower shelf to the east.
# Use the same signed distances as the other outcrops at both resolutions.
SOUTH = (
    (6022, -668, -.46, 432, 217, 526, .107),
    (5928, -404, -.31, 321, 128, 446, .135),
    (5627, -525, -.75, 181, 102, 331, .164),
    (5402, -397, -.39, 144, 83, 241, -.073),
    (5543, -211, -.86, 107, 71, 213, .077),
    (6194, -253, .04, 135, 82, 471, -.081),
    (6558, -551, .86, 227, 122, 458, .124),
    (7052, -451, -.57, 348, 168, 441, .104),
    (7355, -660, -.22, 185, 97, 376, -.098),
    (7729, -352, .28, 237, 114, 364, -.132),
    (7855, -573, .12, 151, 92, 288, -.066),
)
# A different silhouette across the map. Survey in coordinates measured
# inward from the opposite corner, including an isolated detached stack.
EAST = (
    (-1825, 624, .83, 768, 431, 437, .116),
    (-1300, 952, .31, 384, 208, 271, -.16),
    (-976, 1094, .77, 247, 96, 123, .04),
    (-1346, -842, -.60, 381, 192, 335, .11),
    (-1145, -656, -.53, 269, 128, 224, .11),
    (-308, -753, .47, 134, 101, 156, -.14),
    (1006, -1048, -.60, 584, 215, 308, .079),
    (696, -890, -.22, 490, 170, 222, .04),
    (335, -745, -.11, 225, 85, 139, .04),
    (1424, -1120, .04, 375, 194, 237, -.09),
    (1546, -842, .39, 434, 141, 146, -.06),
    (1932, -1626, .24, 605, 321, 386, -.12),
    (2745, -1689, -.88, 470, 195, 414, -.051),
)


# Breaches along four large scarps as seen from the pass and the two
# approaches to the firing line. Distances are local to the bed, in dm.
# Each slot has a strike position, a half width, a visible depth and a
# lateral drift per unit setback. Nearby shallow breaks split a spur.
BREACHES = {
    (-1370, -1170): ((-574, 112, 72, -.37), (-271, 57, 48, .25),
                     (-67, 137, 147, -.30), (37, 61, 43, .47),
                     (214, 55, 59, .54), (386, 87, 96, -.31)),
    (-913, -897): ((-351, 86, 74, -.47), (-142, 41, 28, .12),
                   (75, 96, 93, .26), (309, 54, 46, -.41)),
    (-1825, 624): ((-521, 73, 56, .31), (-344, 153, 113, -.23),
                   (-39, 67, 37, .21), (278, 108, 104, -.42), (454, 70, 59, -.29)),
    (1006, -1048): ((-482, 71, 74, -.29), (-248, 77, 68, -.42),
                    (52, 124, 129, .18), (133, 53, 56, .66), (370, 114, 94, -.25)),
}


def recessed_beds(along, across, span, width, cap, dip, faults, weathering):
    """Separate an eroding lower bed, a resistant lip and a rubble fan.

    Coherent joints cross the bench. Let small cracks chip the surface
    vertically instead of sweeping the full face sideways by their depth.
    The same argument tuple describes both map pitches, including corners.
    """
    broad, face, fine, grain, crack = weathering
    a = along + 49.*broad + 14.*face - 3.*grain
    b = across + 32.*broad + 18.*face + 5.*fine
    ma, mi = abs(a)/span, abs(b)/width
    shape = np.maximum(np.maximum(ma, mi), .669*ma + .672*mi)
    setback = (1.-shape)*width
    cut = np.zeros_like(along)
    for position, half, depth, lean in faults:
        # A wider mouth at the base. Both sides of the headland use the
        # same fracture plane, rather than a new pattern on each slope.
        q = along-position+lean*across+13.*broad+7.*face
        mouth = half*(1.15-.39*ramp(-73., 126., setback))
        gap = 1.-ramp(.07, 1., abs(q)/mouth)
        cut = np.maximum(cut, depth*gap)
    split = cut*ramp(-214., -26., setback)*(1.-ramp(.23*width, .79*width, setback))
    top = cap + a*dip - .052*b + 19.*broad + 10.*face + 5.*fine
    upper = top-split-10.*crack+2.7*grain
    # The upper and lower bands do not retreat at equal speed. The foot
    # of the wall keeps rubble even where a notch interrupts the lip.
    coarse = setback+8.*fine-15.*crack
    recess = coarse-.23*split+14.*face
    toe = np.maximum(0., .45*top+.50*coarse+5.*grain+6.*face-5.*crack)
    hard = ramp(-.64, .48, .54*broad+.61*face+.23*fine-.32*crack)
    ledge = ramp(-60.+20.*hard, 5.-9.*hard, recess)
    shelf = ramp(11.+10.*hard, 58.-7.*hard, coarse-.45*split-12.*broad+2.4*grain)
    slab = ramp(48., 89., coarse-.21*split+5.*face)
    relief = toe+(.258*ledge+.219*shelf+.122*slab)*top
    return np.minimum(relief, upper)


def ramp(a,b,x):
    t = np.clip((x-a)/(b-a),0.,1.)
    return t*t*(3.-2.*t)


def continue_edge(ground,i,j,run,pitch):
    """Continue the interior ridges with a bend and a broader footing.

    Repeating the last valid column straight outward turns gullies into long
    straight stripes. Follow a shallow, laterally offset section through the
    ridge instead. At the perimeter use the exact source sample.
    """
    from scipy.ndimage import gaussian_filter
    nz,nx = ground.shape
    z,x = np.clip(j,0.,nz-1), np.clip(i,0.,nx-1)
    amount = np.minimum(100.,run/pitch)
    weight = ramp(0.,275.,run)
    def curve(u,delta,angle,along):
        inward = delta*(.12+.46*ramp(18.,990.,run)+.071*np.sin(.048*along))
        bend = amount*weight*(.144*np.sin(.035*u+.013*along+angle)+.112*np.sin(.026*u+angle))
        return u+inward+bend
    a = curve(x,x-i,1.52,z)
    b = curve(z,z-j,5.75,x)
    src = ground.astype('f')
    def at(grid):
        return map_coordinates(grid,(b,a),mode='nearest',order=1)
    edge = at(src)
    soft = at(gaussian_filter(src,2.4,mode='nearest'))
    broad = at(gaussian_filter(src,9.3,mode='nearest'))
    edge += (soft-edge)*ramp(0.,305.,run)
    edge += (broad-edge)*ramp(268.,1470.,run)
    return edge

def weather(x,z):
    # The same continuous fields address both atlases in world space.
    # No state is read from the game or consumed by a call to this function.
    samples = np.random.default_rng(0x97e415ea).standard_normal((256,256),dtype=np.float32)
    def noise(u,v):
        return map_coordinates(samples,(v,u),order=1,mode="grid-wrap")
    p,q = .78*x-.626*z,.626*x+.78*z
    valley = noise(p/514.,q/352.)
    joint = noise((p+38.*valley)/176.,(q-17.*valley)/73.)
    seam = noise((x+15.*joint)/65.,(z+9.*joint)/54.)
    wear = noise((p+8.*seam)/21.,(q-7.*seam)/36.)
    split = np.maximum(0.,1.-np.abs(joint)*3.)
    cross = np.maximum(0.,1.-np.abs(seam+.4)*2.1)
    notch = .83*split+.42*cross
    return valley, joint, seam, wear, notch


def unsupported_tips(height, pitch, side):
    """Erode isolated tips on the coarse horizon without rounding ridges.

    A point can follow a crest through two opposite neighbours, including
    diagonals, or belong to any of four adjacent 2x2 ledges. Keep the
    highest supported formation plus a small fractured lip. Read one
    unmodified DEM for all decisions. The inner belt is always untouched.
    """
    padded = np.pad(height, 1, mode="edge")
    n, s = padded[:-2,1:-1], padded[2:,1:-1]
    w, e = padded[1:-1,:-2], padded[1:-1,2:]
    nw, ne = padded[:-2,:-2], padded[:-2,2:]
    sw, se = padded[2:,:-2], padded[2:,2:]
    support = np.maximum.reduce([
        np.minimum(n, s), np.minimum(w, e),
        np.minimum(nw, se), np.minimum(ne, sw),
        np.minimum(np.minimum(n, w), nw), np.minimum(np.minimum(n, e), ne),
        np.minimum(np.minimum(s, w), sw), np.minimum(np.minimum(s, e), se),
    ])
    dx = np.maximum(0., np.abs(np.arange(height.shape[1], dtype='f')
                               - (height.shape[1]-1)*.5)*pitch - side*.5)
    dz = np.maximum(0., np.abs(np.arange(height.shape[0], dtype='f')
                               - (height.shape[0]-1)*.5)*pitch - side*.5)
    distance = np.hypot(dz[:,None], dx[None,:])
    return np.maximum(0., height-support-.47*pitch)*ramp(3640., 3890., distance)


def eastern_basin(x, z, run, height, uplift, ledges):
    """Expose one continuous reach of the USGS valley on the high skyline.

    In the near field multiple overlapping levels of detail still supply
    the smaller mesas. A single rotated watershed here keeps its drainage
    divide, sheer breaks and satellite ridges in the original order.
    """
    dx, dz = x - 5000., z - 5000.
    along = .754*dx + .657*dz
    across = .754*dz - .657*dx
    weight = ramp(4980.,10820.,run)*ramp(6600.,14100.,along)
    weight *= 1.-ramp(8200.,14600.,np.abs(across))
    if not np.any(weight):
        return height
    # Anchor the actual watercourse between two ridges. Never tile or
    # mirror the end of the source across the high sky.
    i = 370. + .004*along + .019*across
    j = 121. + .0148*along - .00094*across
    margin = np.minimum(np.minimum(i, uplift.shape[1]-1-i),
                        np.minimum(j, uplift.shape[0]-1-j))
    weight *= .98*ramp(0.,33.,margin)
    mask = weight > 0.
    ij = (j[mask],i[mask])
    backbone = map_coordinates(uplift,ij,order=1,mode='nearest')
    spur = map_coordinates(ledges,ij,order=1,mode='nearest')
    face = np.maximum(0.,4.8*(backbone-55.)+1.4*spur)
    result = height.copy()
    result[mask] += weight[mask]*(face-height[mask])
    return result


def divide(x, z, height, run):
    """Continue the eastern drainage between two offset, dipping ridges.

    The dry valley widens into a fork in the far field. One branch cuts a
    notch across the high block and the other disappears behind a nearer
    spur. Sculpt before routing water. This operation is outside the fine
    belt and changes neither the last coarse/fine blend nor the playable map.
    """
    gate = ramp(3680., 8310., run)*ramp(82., 521., height)
    if not np.any(gate):
        return height
    # Strike along the valley, then a short, offset relay to the north.
    dx, dz = x-18400., z-17060.
    along = .754*dx + .657*dz
    cross = .754*dz - .657*dx
    offset = 535.*np.sin(along/2190.-.4) + 145.*np.sin(.0031*along+.8)
    fault = 160.*np.sin(.0019*cross-.0026*along) + 46.*np.sin(.0051*along+.0046*cross)
    cut = cross - offset - fault
    split = ramp(-1130., 3000., along)
    trunk = cut + 1980.*ramp(-460., 9500., along)
    arm = cut - 3180.*ramp(-1480., 7410., along)
    span = 2010. + 1930.*ramp(-7510., 12400., along)
    bed = 1.-ramp(100., span, abs(trunk))
    branch = split*(1.-ramp(164., span*.74, abs(arm)))
    valley = np.maximum(bed, .86*branch)
    # Taper the anticlinal crests across the wash. Their exposed slopes
    # retain the broken DEM profile instead of being vertical displacements.
    rib = (1.-ramp(280., 2370., abs(cut+3210.+.19*along)))
    rib *= 1.-ramp(1850., 5740., abs(along-1570.))
    fore = 1.-ramp(0., 2130., abs(cut-3020.+.11*along))
    fore *= 1.-ramp(980., 5440., abs(along+1840.))
    back = 1.-ramp(67., 3420., abs(cut-6220.-.22*along))
    back *= 1.-ramp(1410., 5080., abs(along-2760.))
    relief = height*(1.+gate*(.39*rib+.52*fore+.29*back))
    return relief*(1.-.68*gate*valley)


def weather_rim(x, z, run, height, valley, joint, seam, wear, notch):
    """Cut transverse benches through the stretched last row of relief.

    Every term is evaluated in world space. Keep the terrain join, the
    low deployment flats and the remote end of the detail strip fixed.
    """
    rock = ramp(52., 203., height)
    depth = ramp(9., 159., run)*(1.-ramp(865., 1770., run))
    rim = rock*depth
    # Soft layers recede below hard caps. Discontinuous cross joints form
    # notches in the caps with lingering raised plates between gullies.
    bed = height + 24.*valley - .052*x + .046*z + 12.*joint
    breach = ramp(.36, 1.14, notch+.21*seam-.17*joint)
    terrace = (ramp(-47., -9., bed)-ramp(62., 109., bed))*24.
    terrace += (ramp(137., 161., bed)-ramp(211., 249., bed))*19.
    cut = 12.*joint + 5.2*seam + 3.8*wear + terrace - (30.+terrace)*breach
    # The southern wash forks upstream of the saddle. The main gully
    # leaves a low shoulder on its eastern side.
    t = (-z-320.)*.001
    axis = 6830. + 193.*t + 24.*valley - 15.*joint + 11.*seam
    limb = axis - 46. - 439.*t
    fork = ramp(0., .41, t)
    width = 64.+74.*ramp(-.32, .44, t)
    main = 1.-ramp(16., width, np.abs(x-axis))
    feeder = (1.-ramp(5., 83., np.abs(x-limb)))*fork
    mouth = ramp(0., 231., -z)*(1.-ramp(733., 1410., -z))
    score = np.maximum(90.*main, 59.*feeder)*mouth
    return height + rim*np.clip(cut-score, -.42*height, 63.)


def breakwalls(x,z,side,relief,run, *, headland=None):
    """Cemented, tilted cap rock above talus with intermittent cuts.

    Two contour transitions follow regional layers. Each headland nearer
    the bases has its own end profile, dip and height. The rubble apron is
    an angle-limited envelope, not another hard step or a simulation.
    """
    valley,joint,seam,wear,notch = weather(x,z)
    mass = ramp(240.,1390.,run)
    far = ramp(3040.,9070.,run)
    breakage = joint*13.+seam*6.4+wear*3.3-15.*notch
    datum = 124.+valley*49.+breakage
    zone = ramp(-.79,.93,valley-.58*joint)
    edge = relief-datum
    bench = 83.*ramp(-24.,23.,edge)+112.*ramp(148.,208.,edge)
    # A terrace has a gentle lip and a steep face. The ridges taper back
    # to the drainage network of the underlying heightfield.
    result = relief+mass*(.20+.80*zone)*(
        bench*(1.-ramp(438.,888.,edge))+breakage*(.37+.49*ramp(18.,143.,relief)))
    result += far*zone*(104.*ramp(410.,516.,edge)+68.*ramp(952.,1091.,edge))
    for u,v,shapes in [(x,z,WEST+SOUTH),(side-x,side-z,EAST)]:
        for cx,cz,angle,span,width,cap,dip in shapes:
            lim = span+width+.94*cap+152.
            take = (abs(u-cx)<lim)&(abs(v-cz)<lim)&(run>0.)
            if not np.any(take):
                continue
            a,b = np.cos(angle),np.sin(angle)
            along = (u[take]-cx)*a+(v[take]-cz)*b
            across = (v[take]-cz)*a-(u[take]-cx)*b
            scale = min(1.,width*.006)
            broad,face,fine,grain,crack = (f[take] for f in (valley,joint,seam,wear,notch))
            faults = BREACHES.get((cx, cz))
            if faults:
                crown = recessed_beds(along, across, span, width, cap, dip, faults,
                                      (broad, face, fine, grain, crack))
                result[take] = np.maximum(result[take], crown)
                continue
            along += scale*(56.*broad+22.*face-9.*grain)
            across += scale*(39.*broad+31.*face+14.*fine+5.*grain)
            # Faceted, eroded planform with several intersecting joints.
            ma,mi = abs(along)/span,abs(across)/width
            shape = np.maximum(np.maximum(ma,mi),.669*ma+.672*mi)
            dist = (1.-shape)*width+scale*(15.*fine+8.*grain-42.*crack)
            top = cap+along*dip-.052*across+12.*broad+6.*face+2.2*grain
            # Deposits run farther downhill than the rock face.
            debris = np.maximum(0.,top*.48+.48*dist+8.*face-5.*crack)
            ledge = ramp(-22.,26.,dist+16.*face)
            lip = ramp(37.,64.,dist-11.*fine)
            solid = np.minimum(top,debris)+(.40*top-4.*crack)*ledge+.17*top*lip
            crown = np.minimum(solid,top-5.*crack)
            result[take] = np.maximum(result[take],crown)
    base = relief+(result-relief)*ramp(83.,325.,run)
    # Register any local outcrop before cutting the two tributaries.
    if headland is not None:
        base = headland(x, z, base)
    shaped = weather_rim(x, z, run, base, valley, joint, seam, wear, notch)
    return divide(x, z, shaped, run)
