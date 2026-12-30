"""Terrain-following divides. Height, pitch and setbacks are in decimetres.

The returned field is a displacement. Apply it once to the common survey,
before unsupported-tip rejection and spill correction. No scene coordinates,
image assets, global random sequence or camera projection enter the relief.
"""
import numpy as np
from scipy.ndimage import gaussian_filter, maximum_filter, map_coordinates


def _ramp(lo, hi, a):
    t = np.clip((a-lo)/(hi-lo), 0., 1.)
    return t*t*(3.-2.*t)


def _saddle(near, peaks, j, i, pitch):
    """Find the best supported pass to a higher neighbour, if one exists."""
    cells = min(int(5100./pitch), sum(near.shape))
    z0, x0 = max(0,j-cells), max(0,i-cells)
    z,x = np.nonzero(peaks[z0:j+cells+1, x0:i+cells+1])
    z = z+z0-j
    x = x+x0-i
    length = np.hypot(z,x)*pitch
    level = near[j,i]
    valid = (length <= 5100.) & (near[j+z,i+x] > level)
    if not valid.any():
        return None
    z, x, length = z[valid], x[valid], length[valid]
    # Do not bridge an open valley. Sample the smoothed section at
    # least once per survey cell to estimate the depth of the pass.
    t = np.linspace(0.,1.,cells+1)[:,None]
    section = map_coordinates(near,(j+t*z,i+t*x),order=1)
    depth = level-section.min(axis=0)
    score = depth+.134*length
    score[depth > .32*level] = np.inf
    k = np.argmin(score)
    if not np.isfinite(score[k]):
        return None
    return z[k]*pitch/length[k], x[k]*pitch/length[k], length[k], depth[k]


def _divide(h, prior, pitch, gate, *, coordinates=None):
    """Pitch absolute roof planes over the survey, retaining fluted toes."""
    near = gaussian_filter(h, 89./pitch)
    broad = gaussian_filter(h, 960./pitch)
    spacing = max(4, round(920./pitch))
    summits = (near == maximum_filter(near, 2*spacing+1))
    summits &= (gate > .28) & (near-broad > 225.)
    occupied = np.zeros_like(summits)
    dz, dx = np.indices(h.shape, dtype='f')
    angle = np.arange(24)*(np.pi/12)
    directions = np.stack((np.sin(angle), np.cos(angle)), axis=-1)
    peaks = np.flatnonzero(summits)
    # Process higher summits first. Equal peaks break ties by linear index.
    for k in peaks[np.argsort(-near.ravel()[peaks], kind="stable")]:
        j, i = np.unravel_index(k, h.shape)
        if occupied[j,i]:
            summits[j,i] = False
            continue
        if coordinates is None:
            south,east = j-h.shape[0]*.5,i-h.shape[1]*.5
        else:
            south,east = coordinates[0][j,i],coordinates[1][j,i]
        level = float(near[j,i])
        prominence = level-float(broad[j,i])
        radius = min(3200., 1250.+1.4*prominence)
        link = _saddle(near,summits,j,i,pitch)
        reach = radius if link is None else max(radius,1.12*link[2])
        cells = int(np.ceil(reach/pitch))
        roi = np.s_[max(0,j-cells):j+cells+1, max(0,i-cells):i+cells+1]
        z = (dz[roi]-j).astype('f')*pitch
        x = (dx[roi]-i).astype('f')*pitch
        r = np.hypot(x,z)
        occupied[roi] |= r < .48*radius
        support = np.zeros(24)
        for span in (.32,.63,.91):
            a,b = np.rint(directions*span*radius/pitch).astype(int).T
            support += near[np.clip(j+a,0,h.shape[0]-1),np.clip(i+b,0,h.shape[1]-1)]/3.
        # A nearly round isolated dome can sustain several comparable
        # buttresses. A long existing ridge receives a single principal
        # shoulder and a shorter back slope. Satellite peaks rise less.
        anisotropy = _ramp(.11,.50,np.ptp(support)/level)
        strongest = int(np.argmax(support))
        contrast = support[strongest] - support[(strongest+12)%24]
        skew = _ramp(.02,.29,contrast/level)
        lift = min(.18*level, (.62+.08*(1.-anisotropy))*prominence, 1070.-235.*anisotropy)
        if link is not None:
            lift *= .57
        top = level+lift
        roof = top-3.72*r
        channels = np.zeros_like(roof)
        for arm in range(3 if anisotropy > .65 else 4):
            if arm == 0 and link is not None:
                v,u,length,depth = link
                # Project the two halves to the same lowered saddle.
                # Neighbour height comes from the survey, not its uplift.
                jj,ii = j+round(v*length/pitch), i+round(u*length/pitch)
                saddle = level-.52*depth
                low = np.clip(.48+.13*depth/level,.46,.58)*length
                grade = (top-saddle)/low
                back = (near[jj,ii]-saddle)/(length-low)
            else:
                q = int(np.argmax(support))
                if not np.isfinite(support[q]):
                    break
                v,u = directions[q]
                length = radius*(1.-(.06+.13*anisotropy)*arm)
                # Follow the measured shoulder, with a broken slope where
                # the crest meets the more deeply incised lower headwall.
                grade = np.clip((top-support[q])/(.94*length),.33,1.29)
            support[directions@np.array([v,u]) > .40] = -np.inf
            along = u*x+v*z
            across = u*z-v*x
            if arm == 0 and link is not None:
                # A lesser summit ends in a long tilted cornice, with
                # a sharper descent from its lip to the same measured pass.
                brow = low*(.30+.23*skew)
                drop = .28*along+.72*low/(low-brow)*np.maximum(0.,along-brow)
                spine = np.maximum(top-grade*drop,saddle+back*(along-low))
            else:
                spine = top-grade*along-.48*np.maximum(0.,along-.44*length)
                if arm == 0:
                    # An oblique break into a gently pitched bench. The
                    # difference in support across the ridge determines
                    # whether the long shoulder is high or deeply offset.
                    t = along/length
                    break_at = .23+.18*skew
                    tread = np.clip(t/break_at,0.,1.)*_ramp(break_at+.26,break_at,t)
                    spine -= (.14+.13*skew)*min(grade*length,1450.)*tread
                across -= (.19 if arm%2 else -.23)*np.maximum(0.,along-.32*length)
            # Dip the ice-bearing side towards the basin. Adjacent wedges
            # get progressively narrower as they turn into rock spurs.
            if u*south-v*east > 0.:
                across = -across
            bed = .70+.22*arm+.28*(1.-anisotropy)
            if arm == 0 and link is not None:
                bed *= .72
            plane = np.minimum(spine,top+2.65*along)-np.maximum(bed*across,-2.21*across)
            plane -= 3.*np.maximum(0.,along-length)
            roof = np.maximum(roof,plane)
            width = .42 if arm==0 else .33
            channels = np.maximum(channels, _ramp(width+.18,width-.13,
                                        abs(across)/np.maximum(.10*radius,along)))
            if arm == 0:
                # One subsidiary rib beneath the shoulder splits a snow
                # field. It starts below the skyline, not at the summit.
                branch = along-.34*length
                rib = top-.34*grade*length-1.15*np.abs(branch)
                roof = np.maximum(roof, rib-2.67*abs(across-.81*branch))
        # At coalescing divides keep the highest supported surface, never
        # add one spike per summit. Incise only shallow hanging bowls.
        rock = h[roi]
        floor = -.13*prominence*_ramp(.08,.39,r/radius)*_ramp(.98,.52,r/radius)
        rim = _ramp(.06,.41,r/radius)*(1.-channels)
        mix = rim*(1.-.81*anisotropy)
        # Even a free spur must stop at the foot of an entrenched valley.
        root = _ramp(.24*level,.10*level,broad[roi]-rock)
        mass = (np.maximum(roof-rock,floor)*(1.-mix)+mix*floor)*_ramp(1.,.73,r/reach)
        mass = np.minimum(mass,root*mass)
        old = prior[roi]
        old[:] = np.where(np.maximum(old,mass)>0., np.maximum(old,mass), np.minimum(old,mass))


def _spurs(h, wall, foot, pitch, gate):
    """Re-cut projecting noses along the descent of their parent slope.

    On a continuously rising flank a knuckle is a maximum of *local relief*.
    It need not be a summit. Fit an inclined backbone through such outcrops
    and retain the higher face where neighbouring buttresses overlap.
    """
    broad = gaussian_filter(h, 1130./pitch)
    rise = wall-broad
    dz, dx = np.gradient(broad,pitch)
    grade = np.hypot(dz,dx)
    spacing = max(2,round(435./pitch))
    noses = (rise == maximum_filter(rise,2*spacing+1))
    noses &= (rise > 79.) & (grade > .17) & (gate > .05) & (wall < 5450.)
    # Strip only proud rock. Valley floors and planar slopes cannot
    # develop new ribs from a neighbouring outcrop.
    proud = np.maximum(0.,h-.48*foot-.52*broad)
    bed = h-.86*proud
    faces = bed.copy()
    for j,i in zip(*np.nonzero(noses)):
        if not noses[j,i]:
            continue
        # A long level brow can tie over many samples. Use the first
        # representative inside each support window in row-major order.
        noses[j:j+spacing+1,max(0,i-spacing):i+spacing+1] = False
        g = grade[j,i]
        v,u = -dz[j,i]/g,-dx[j,i]/g
        length = min(2390.,970.+2.07*rise[j,i])
        reach = int(np.ceil(1.25*length/pitch))
        z0,x0 = max(0,j-reach),max(0,i-reach)
        roi = np.s_[z0:j+reach+1,x0:i+reach+1]
        z,x = np.ogrid[z0:min(j+reach+1,h.shape[0]),x0:min(i+reach+1,h.shape[1])]
        z,x = (z-j).astype('f')*pitch,(x-i).astype('f')*pitch
        down = z*v+x*u
        across = z*u-x*v
        # Dip towards the better-supported side. The two shoulders differ
        # in width and the steeper scarp meets a sloping talus apron.
        a,b = np.rint(np.array([u,-v])*.39*length/pitch).astype(int)
        zz,xx = np.array([[j+a,j-a],[i+b,i-b]])
        left,right = foot[zz.clip(0,h.shape[0]-1),xx.clip(0,h.shape[1]-1)]
        side = 1 if left >= right else -1
        across *= side
        across -= .28*np.maximum(0.,down-.19*length)
        level = wall[j,i]+.28*rise[j,i]
        slope = np.clip(g,.32,1.58)
        tread = np.clip(down,-.27*length,.18*length)
        spine = level-slope*(down-.59*tread)
        spine -= .92*np.clip(down-.18*length,0.,.21*length)
        spine -= 2.35*np.maximum(0.,np.maximum(-.50*length-down,down-.80*length))
        face = spine-np.maximum((.57+.35*slope)*across,-(1.05+.69*slope)*across)
        fade = _ramp(1.25,.82,np.hypot(z,x)/length)
        faces[roi] = np.maximum(faces[roi],bed[roi]+fade*(face-bed[roi]))
    # The roof may extend a little beyond the original brow, but must
    # lose its support before reaching a draw or a neighbouring platform.
    hold = _ramp(-28.,106.,wall-broad)*_ramp(.12,.43,grade)
    cap = np.minimum(faces, h+.49*proud)
    return (cap-h)*hold*_ramp(5400.,4150.,h)


def _shape(h, pitch, z, x, gate):
    shift = np.zeros_like(h)
    if not gate.any():
        return shift
    _divide(h,shift,pitch,gate,coordinates=(z,x))
    wall = gaussian_filter(h,205./pitch)
    foot = gaussian_filter(h,619./pitch)
    joint = h-wall
    crust = wall-foot
    slope = np.hypot(*np.gradient(wall,pitch))
    # Successive inclined beds expose a steep lip and a long sloping
    # tread. A second dip takes over beyond a broad fold. Protect low
    # flat ground and the planar snow faces from contour striping.
    fold = _ramp(-1.,1.,np.sin(.0012*x-.00059*z)+.54*np.sin(.00063*z))
    shelf = np.zeros_like(h)
    for offset, thickness, blend in ((.14*x-.19*z,526.,fold),(-.16*x-.08*z,747.,1.-fold)):
        phase = ((h-offset-.31*joint)/thickness+.5)%1.-.5
        shelf += blend*thickness*(_ramp(-.13,.13,phase)-.5-phase)
    bench = _ramp(.10,.49,slope)*_ramp(2.06,.88,slope)*_ramp(4190.,2370.,h)
    grain = np.tanh((joint+.37*crust)/202.)
    weather = .59*shelf*bench+136.*grain*_ramp(.04,.31,slope)
    # In the lower belt a pair of resistant beds outcrops through
    # wooded slopes. The beds converge across the fold and have no
    # further repeats higher up the mountain. Keep drainage flats.
    low = np.zeros_like(h)
    for level, width in ((733.+153.*fold,212.), (1540.-187.*fold,325.)):
        step = h-level-.27*joint
        low += width*(2.*_ramp(-.22*width,.22*width,step)-1.)-np.clip(step,-width,width)
    exposed = _ramp(.08,.32,slope)*_ramp(1.84,.83,slope)
    bench_low = _ramp(2450.,1810.,h)*exposed
    weather = weather*(1.-bench_low)+.625*low*bench_low
    spur = _spurs(h,wall,foot,pitch,gate)
    shift += (weather*_ramp(435.,0.,abs(spur)) + spur)*_ramp(570.,65.,shift)
    return (np.clip(shift,-.27*np.maximum(0.,h),.31*np.maximum(0.,h))*gate).astype('f')


def uplift(height, pitch, side, datum):
    """Sculpt the outer highland. Protect the common inner belt and border."""
    if (height.ndim != 2 or min(height.shape)<3 or not np.isfinite(height).all()
            or not np.isfinite([pitch, side, datum]).all() or pitch <= 0. or side <= 0.):
        raise ValueError("Expected finite relief and positive pitch and extent")
    h = np.asarray(height, dtype='f')-datum
    z,x = np.indices(h.shape,dtype='f')
    z = (z-.5*(h.shape[0]-1))*pitch
    x = (x-.5*(h.shape[1]-1))*pitch
    reach = np.maximum(abs(z),abs(x))-.5*side
    edge = np.minimum((h.shape[0]-1)*.5*pitch-abs(z),(h.shape[1]-1)*.5*pitch-abs(x))
    gate = _ramp(2700.,4360.,reach)*_ramp(900.,1770.,edge)*_ramp(530.,875.,h)
    return _shape(h,pitch,z,x,gate)
