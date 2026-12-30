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
                spine = np.maximum(top-grade*along,saddle+back*(along-low))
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
    shift += weather*_ramp(570.,65.,shift)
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
    gate = _ramp(2700.,4360.,reach)*_ramp(900.,1770.,edge)*_ramp(530.,1560.,h)
    return _shape(h,pitch,z,x,gate)
