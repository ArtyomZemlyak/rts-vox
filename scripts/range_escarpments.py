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


def breakwalls(x,z,side,relief,run):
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
    for u,v,shapes in [(x,z,WEST),(side-x,side-z,EAST)]:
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
    return relief+(result-relief)*ramp(83.,325.,run)
