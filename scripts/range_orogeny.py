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


def _divide(h, prior, pitch, gate, *, coordinates=None, links=None, walls=None):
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
        if links is not None and link is not None:
            links.append((j,i,*link))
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
        if walls is not None and link is None:
            walls.append((j,i,*directions[strongest],radius,prominence,skew))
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


def _massifs(h, shift, links, pitch, z, x, *, rugged=True):
    """Carve supported summit pairs into a shared, tilted rock formation.

    A mapped high pass supplies strike, length, relief and the weaker end
    of the ridge. Keep the pass open and let the unsupported flank break
    away below the hanging snowfield. No regular ridgeline lattice.
    """
    if not links:
        return set()
    surface = h+shift
    change = np.zeros_like(h)
    used = set()
    # Highest viable partner first. Avoid stacking a ring of equal
    # satellites at a junction or bridging across a deep valley.
    for j,i,v,u,length,depth in links:
        a,b = j+round(v*length/pitch),i+round(u*length/pitch)
        if (a,b) in used or (j,i) in used:
            continue
        low,high = float(surface[j,i]),float(surface[a,b])
        height = min(low,high)
        fit = (_ramp(2800.,4500.,height)*_ramp(1250.,2390.,length)
               *_ramp(.35,.24,depth/height)*_ramp(.48,.15,abs(low-high)/height))
        if fit < .03:
            continue
        used.update(((j,i),(a,b)))
        # Measure the actual pass. A notch near a lower summit leaves
        # a long terrace on the higher side, and vice versa.
        steps = max(9,round(length/pitch)+1)
        axis = np.linspace(0.,1.,steps)
        line = map_coordinates(h,(j+(a-j)*axis,i+(b-i)*axis),order=1)
        saddle = float(np.clip(axis[np.argmin(line)],.31,.67))
        burial = float(_ramp(.046,.26,depth/height))
        relief = min(length*.36,.22*height,462.+.51*depth)
        reach = int(np.ceil(.83*length/pitch))
        roi = np.s_[max(0,min(j,a)-reach):max(j,a)+reach+1,
                    max(0,min(i,b)-reach):max(i,b)+reach+1]
        south = z[roi]-z[j,i]
        east = x[roi]-x[j,i]
        t = (south*v+east*u)/length
        cross = south*u-east*v
        # The scarp hangs over the more deeply eroded side. The other
        # side carries a broad pitched bed with two breaks in slope.
        span = .24*length/pitch
        zs = j+(a-j)*axis
        xs = i+(b-i)*axis
        flank = [map_coordinates(h,(zs+q*u*span,xs-q*v*span),
                                 order=1,mode='nearest').mean() for q in (1.,-1.)]
        if flank[0]>flank[1]:
            cross = -cross
        contrast = _ramp(.01,.24,abs(flank[0]-flank[1])/height)
        # Two overlapping strata meet at the pass. Recess one summit
        # into an oblique ledge. Extend the other along the strike,
        # exposing an offset cliff below the higher snow terrace.
        trough = height-relief*(.32+.51*burial)
        knots = [-.64,-.27,-.08,.09,.68*saddle,saddle,
                 saddle+.35*(1.-saddle),.94,1.14,1.29,1.55]
        levels = [low-2.4*relief,low-.75*relief,low-.52*relief,
                  low-.54*relief,low-.44*relief,trough,
                  high-.16*relief,high-.08*relief,high+.048*relief,
                  high-.18*relief,high-2.1*relief]
        offset = [.0,-.071,.013,.037,.014,-.04,-.053,.051,.064,-.017,-.09]
        if rugged:
            # The lower cornice fails along the high side of the pass.
            # A shallow pass leaves a slanted spur and a short, sharp
            # scarp. In deeper saddles the spur has less underlying rock.
            tilt = (1.-burial)*(.38+.47*contrast)
            knots[1:5] = [-.32,-.08,.17*saddle,.71*saddle]
            levels[1:6] = [low-1.63*relief,low-.85*relief,
                           low+(.07+.62*tilt)*relief,low-(.77+.16*tilt)*relief,
                           trough-.85*tilt*relief]
            offset[1:5] = [-.14,-.036,.058,-.079]
        ridge = np.interp(t,knots,levels).astype('f')
        across = cross-length*np.interp(t,knots,offset).astype('f')*(.65+.47*contrast)
        depth_face = np.abs(across)
        bench = length*(.085+.082*contrast)
        slope = .36+.22*burial
        back = slope*depth_face+1.05*np.maximum(0.,depth_face-bench)
        ledge = length*(.11+.055*burial)+.14*relief*np.clip(t,-.2,1.2)
        step = np.clip(depth_face-ledge,0.,.094*length)
        front = (1.74+.46*contrast)*depth_face-1.56*step
        wall = ridge-np.where(across>0.,front,back)
        # Buttresses emerge where the upper slab changes direction.
        # Keep the failure planes inclined across the adjoining beds.
        for seam,grade in ((.68*saddle,.64),(.94,1.06)):
            rib = length*(t-seam)+(.39-.55*seam)*across
            apron = ridge-118.-grade*across-np.maximum(2.1*rib,-1.38*rib)
            wall = np.where(across>0.,np.maximum(wall,apron),wall)
        patch = surface[roi]
        weight = (_ramp(-.56,-.15,t)*_ramp(1.51,1.21,t)
                  *_ramp(.52,.20,depth_face/length)*fit)
        weight *= _ramp(.41,.72,h[roi]/height)
        # A lower shoulder must never recut the crown of a dominant
        # detached summit. Constrain the work to the subordinate end.
        dominance = _ramp(.16,.31,abs(high-low)/height)
        weight *= 1.-dominance*_ramp(.44,.86,t if high>low else 1.-t)
        correction = weight*np.clip(wall-patch,-.65*relief,.89*relief)
        old = change[roi]
        old[:] = np.where(abs(correction)>abs(old),correction,old)
    shift += change
    return used


def _headwalls(h, shift, peaks, pitch, z, x):
    """Follow the dip of two resistant beds across an isolated high wall."""
    if not peaks:
        return
    surface = h+shift
    change = np.zeros_like(h)
    for j,i,v,u,radius,prominence,skew in peaks:
        top = surface[j,i]
        strength = _ramp(3150.,4800.,top)*_ramp(310.,840.,prominence)
        if strength<.04:
            continue
        cells = int(np.ceil(radius/pitch))
        roi = np.s_[max(0,j-cells):j+cells+1,max(0,i-cells):i+cells+1]
        south = z[roi]-z[j,i]
        east = x[roi]-x[j,i]
        along = south*v+east*u
        across = south*u-east*v
        dist = np.hypot(south,east)/radius
        # A tilted bed crops out in the headwall. A steeper fault displaces
        # one end of the bed. Expose the shelf above the resistant stratum
        # and shorten the weak rock below it. No repeated contour bands.
        edge = across+.35*along
        fault = _ramp(-.16,.07,edge/radius)
        dip = (.27+.24*skew)*across-.22*along
        span = min(565.,.46*prominence)
        cap = top-(1.04+.51*skew)*prominence+dip+span*(fault-.5)
        face = surface[roi]
        depth = face-cap
        def outcrop(d,width):
            return (2.*_ramp(-.34,.18,d/width)-1.)*width-np.clip(d,-width,width)
        seat = outcrop(depth,span)
        apron = top-2.16*prominence-.29*across-.16*along
        second = outcrop(face-apron,.76*span)
        seat += second*_ramp(.07,.81,-edge/radius)
        mask = (strength*_ramp(.08,.31,dist)*_ramp(1.,.64,dist)
                *_ramp(.09,.40,(top-face)/prominence)*_ramp(.39,.62,face/top))
        correction = .68*mask*seat
        old = change[roi]
        old[:] = np.where(abs(correction)>abs(old),correction,old)
    shift += change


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


def _gorges(rock, pitch, gate):
    """Open unequal shoulders above entrenched notches, before routing runoff."""
    cut = np.zeros_like(rock)
    if pitch > 180. or not gate.any():
        return cut
    # Relative depth selects a gorge even along an open mountain flank.
    # Compare the local floor with its enclosing drainage basin.
    local = gaussian_filter(rock,141./pitch)
    relief = gaussian_filter(rock,761./pitch)-local
    radius = max(3,round(516./pitch))
    candidates = ((relief > 241.) & (gate>.27) & (rock>820.) & (rock<3440.)
                  & (relief == maximum_filter(relief,2*radius+1)))
    if not candidates.any():
        return cut
    gz,gx = np.gradient(local,pitch)
    for j,i in zip(*np.nonzero(candidates)):
        if not candidates[j,i]:
            continue
        z0,x0 = max(0,j-radius),max(0,i-radius)
        sample = np.s_[z0:j+radius+1,x0:i+radius+1]
        candidates[sample] = False
        # The dominant gradient direction crosses opposite walls. Its
        # perpendicular follows the slot. Reject bowls and one-sided banks.
        a,b = gz[sample],gx[sample]
        xx,zz,zx = (b*b).sum(),(a*a).sum(),(a*b).sum()
        angle = .5*np.arctan2(2.*zx,xx-zz)
        v,u = -np.cos(angle),np.sin(angle)
        coherence = np.hypot(xx-zz,2.*zx)/max(1.,xx+zz)
        depth = float(relief[j,i])
        span = np.clip(690.+.88*depth,940.,1730.)
        run = span/pitch
        def pair(v,u):
            dz,dx = .42*run*v,.42*run*u
            return map_coordinates(local,([j+dz,j-dz],[i+dx,i-dx]),order=1,mode='nearest')
        front,back = pair(v,u)
        if front>back:
            v,u = -v,-u
        left,right = pair(u,-v)
        contrast = min(left,right)-local[j,i]
        strength = (_ramp(.17,.52,coherence)*_ramp(131.,419.,contrast)
                    *_ramp(241.,673.,depth)*_ramp(3440.,2470.,rock[j,i]))
        if strength<.04:
            continue
        # A canted bed fails on the weak side. An axial bend below the
        # lip exposes a second, narrower tread on the buttressed side.
        sign = 1. if left<right else -1.
        bias = _ramp(.04,.93,abs(left-right)/depth)
        cells = int(np.ceil(1.8*run))
        z0,x0 = max(0,j-cells),max(0,i-cells)
        roi = np.s_[z0:j+cells+1,x0:i+cells+1]
        z,x = np.ogrid[z0:min(j+cells+1,rock.shape[0]),x0:min(i+cells+1,rock.shape[1])]
        z,x = (z-j).astype('f')*pitch,(x-i).astype('f')*pitch
        down = z*v+x*u
        cross = sign*(z*u-x*v)
        runout = np.clip(down,-.35*span,.96*span)
        edge = cross-(.18+.23*bias)*runout+.51*np.maximum(0.,runout-.39*span)
        seat = local[j,i]-.12*depth-.34*down+1.6*np.maximum(0.,-down-.17*span)
        weak = .63*edge+2.03*np.clip(edge-.19*span-.21*down,0.,.17*span)
        strong = -2.49*edge-2.14*np.clip(-edge-.19*span+.18*down,0.,.20*span)
        plane = seat+np.maximum(weak,strong)
        weight = (_ramp(-.83,-.33,down/span)*_ramp(1.41,.69,down/span)
                  *_ramp(.91,.54,abs(cross)/span)*strength)
        erosion = np.clip(rock[roi]-plane,0.,min(734.,.76*depth))
        cut[roi] = np.maximum(cut[roi],erosion*weight)
    return gaussian_filter(cut,76./pitch)*gate


def _shape(h, pitch, z, x, gate, *, rugged=True):
    shift = np.zeros_like(h)
    if not gate.any():
        return shift
    links,walls = [],[]
    _divide(h,shift,pitch,gate,coordinates=(z,x),links=links,walls=walls)
    original = shift.copy()
    used = _massifs(h,shift,links,pitch,z,x,rugged=rugged)
    _headwalls(h,shift,walls,pitch,z,x)
    if links or walls:
        # Filter the displacement only. Exposed structural edges in the
        # underlying survey retain their pitch and location. High isolated
        # tops are fixed survey points even when a second massif approaches.
        cap = np.minimum(.14*np.maximum(h,0.),723.)
        delta = np.clip(shift-original,-cap,cap)
        field = gaussian_filter(delta,94./pitch)
        restore = _ramp(.05,.62,abs(delta)/np.maximum(1.,cap))
        shift = original+field*(.86+.14*restore)
        for j,i,*_ in walls:
            if (j,i) not in used:
                shift[j,i] = original[j,i]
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
    shift = (np.clip(shift,-.27*np.maximum(0.,h),.31*np.maximum(0.,h))*gate).astype('f')
    if rugged:
        floor = -.27*np.maximum(0.,h)*gate
        shift = np.maximum(floor,shift-_gorges(h+shift,pitch,gate))
    return shift


# Minimum descent per grid hop, sufficient for 5% on a diagonal.
_FALL = .071


def _bed_budget(rock, gate, foothills):
    return np.minimum(171.,(.17 if foothills else .080)*rock)*gate


def _catchments(rock, pitch, gate, room=None, *, upper=None):
    """Trace a few connected headwaters to low outlets on the final divide.

    Work backwards from the toes. The least permitted elevation for a
    channel floor increases by a positive fall per hop, including on
    flats. Never fill a sink or step through a pass that needs a deep cut.
    Distances in dm, contributing areas in square dm.
    """
    from heapq import heapify, heappop, heappush
    work = gate > .13
    if pitch > 180. or not work.any():
        return
    high = float(np.percentile(rock[work],98.))
    if high < 2040.:
        return
    toe = np.clip(.24*high,915.,1460.)
    head = min(3610.,max(toe+1030.,.61*high))
    foothills = upper is not None
    if foothills:
        # A lower valley can sit behind a broad shoulder. Follow the
        # actual pass to a second outlet above the protected base belt.
        toe = 790.
        head = 1610.
        work &= rock < 2610.
        work &= ~upper
    active = work & (rock>toe)
    active[[0,-1],:] = False
    active[:,[0,-1]] = False
    sources = active & (rock>=head)
    if not sources.any():
        return
    mouths = work & (rock<=toe) & maximum_filter(active,3)
    mouths[[0,-1],:] = False
    mouths[:,[0,-1]] = False
    if not mouths.any():
        return
    # A smooth plane has no concentrated source, even at the snow line.
    # Collect from concave headwalls and high shelves. Count each
    # upstream cell once in the winning basin.
    relief = gaussian_filter(rock,644./pitch)-rock
    catch = _ramp(toe+.25*(head-toe),head,rock)
    catch *= _ramp(26.,191.,relief)*pitch*pitch
    area = catch.ravel()
    nx = rock.shape[1]
    level = rock.ravel().tolist()
    free = bytearray(active.tobytes())
    budget = _bed_budget(rock,gate,foothills)
    if room is not None:
        budget = np.minimum(budget,room)
    allowance = budget.ravel().tolist()
    roots = np.flatnonzero(mouths).tolist()
    queue = [(level[k],k) for k in roots]
    heapify(queue)
    edges = (-nx,-1,1,nx,-nx-1,-nx+1,nx-1,nx+1)
    # All steps use the fall for a diagonal. A cell can thus be
    # settled once, by its lowest reachable neighbour. This also
    # keeps predecessors strictly acyclic in the presence of ties.
    step = _FALL*pitch
    order = []
    while queue:
        y,q = heappop(queue)
        limit = y+step
        for off in edges:
            k = q+off
            if not free[k]:
                continue
            free[k] = 0
            if limit>level[k]:
                continue
            order.append((k,q))
            heappush(queue,(max(limit,level[k]-allowance[k]),k))
    branch = {}
    for k,q in reversed(order):
        if area[k]<=0.:
            continue
        area[q] += area[k]
        if q not in branch or area[k]>area[branch[q]]:
            branch[q] = k

    if foothills:
        radius = max(1,round(308./pitch))
        overlap = maximum_filter(upper,2*radius+1)
    used = []
    for k in sorted(roots,key=lambda k:-area[k]):
        if area[k] < (243000. if foothills else 455000.):
            break
        nodes = [k]
        while nodes[-1] in branch:
            nodes.append(branch[nodes[-1]])
            if level[nodes[-1]]>head+.14*high:
                break
        if len(nodes)<7 or max(level[q] for q in nodes)<.92*head:
            continue
        path = np.column_stack(np.unravel_index(nodes[::-1],rock.shape))
        # Below a shared bend retain only the independent reach.
        # This avoids two parallel trenches in the same narrow slot.
        if foothills:
            common = np.flatnonzero(overlap[tuple(path.T)])
            if common.size:
                path = path[common[-1]:]
                if len(path)<7:
                    continue
        span = np.linalg.norm(path[-1]-path[0])*pitch
        if span<1270.:
            continue
        # Let the larger basin own the shared apron. The number of
        # major troughs depends on their physical separation.
        spacing = 953. if foothills else 1710.
        if any(np.linalg.norm(path[-1]-q)*pitch<spacing for q in used):
            continue
        used.append(path[-1])
        yield path,float(area[k])


def _routes(rock, pitch, gate, room, rugged):
    """Leave the upper bed intact when a lower outlet drains the same valley."""
    occupied = np.zeros_like(gate,dtype=bool) if rugged else None
    for path,area in _catchments(rock,pitch,gate,room):
        if rugged:
            occupied[tuple(path.T)] = True
        yield path,area,False
    if rugged:
        for path,area in _catchments(rock,pitch,gate,room,upper=occupied):
            yield path,area,True


def _troughs(rock,pitch,gate,room=None,*,rugged=False):
    """Connected headwall, trunk and spreading colluvium on one height grid."""
    from scipy.ndimage import gaussian_filter1d
    cuts = np.zeros_like(rock)
    fans = np.zeros_like(rock)
    terrain = None
    axes = []
    if room is None:
        room = .27*np.maximum(rock,0.)*gate
    for path,area,lower_belt in _routes(rock,pitch,gate,room,rugged):
        if terrain is None:
            terrain = gaussian_filter(rock,330./pitch)
            gz,gx = np.gradient(terrain,pitch)
            slope = np.hypot(gz,gx)
        scale = float(_ramp(415000.,4620000.,area))
        # Each trunk bends with the grade. Smooth the survey steps before
        # fitting cross sections to avoid axis lines and stair-step grooves.
        centre = gaussian_filter1d(path.astype('f'),153./pitch,axis=0,mode='nearest')
        arc = np.r_[0.,np.cumsum(np.linalg.norm(np.diff(centre,axis=0),axis=1))]*pitch
        if arc[-1]<1250.:
            continue
        axes.append(path)
        run = arc/arc[-1]
        rows,cols = path.T
        level = rock[rows,cols]
        width = (248.+157.*scale)*(.72+.50*run)
        if lower_belt:
            width *= .77
        # Lower the lip of a hanging basin, preserving the divide and
        # the discharge level. A shallow, broad start favours snow retention.
        taper = _ramp(0.,.21,run)*_ramp(1.,.72,run)
        depth = (189.+177.*scale)*taper
        want = np.minimum(.21*level,depth)*gate[rows,cols]
        fall = np.arange(len(path))*_FALL*pitch
        lower = level-np.maximum(want,_bed_budget(level,gate[rows,cols],lower_belt))
        lower[-1] = level[-1]
        floor = np.maximum.accumulate((lower+fall)[::-1])[::-1]
        profile = np.maximum(level-want+fall,floor)
        depth = level-(np.minimum.accumulate(profile)-fall)
        broad = gaussian_filter1d(depth,119./pitch,mode='nearest')
        # Maximum of overlapping cuts, never additive excavation where
        # two catchments approach one another. Follow the existing groove
        # and cut farther into its convex flanks than into the bed.
        volume = 0.
        for (j,i),w,amount in zip(centre,width,broad):
            if amount<=1.:
                continue
            pad = int(np.ceil(1.49*w/pitch))
            z0,x0 = max(0,int(j)-pad),max(0,int(i)-pad)
            roi = np.s_[z0:int(j)+pad+1,x0:int(i)+pad+1]
            z,x = np.ogrid[z0:min(int(j)+pad+1,rock.shape[0]),
                           x0:min(int(i)+pad+1,rock.shape[1])]
            d = np.hypot(z-j,x-i)*pitch/w
            cross = .66*_ramp(.99,.27,d)+.34*_ramp(1.47,.05,d)
            lip = np.clip((rock[roi]-terrain[roi])/287.,-.44,.89)
            notch = amount*cross*(1.+.46*lip)*gate[roi]
            volume += np.maximum(0.,notch-cuts[roi]).sum()
            cuts[roi] = np.maximum(cuts[roi],notch)

        # Wind loads one shoulder of a hanging basin. Cut a shallow,
        # inclined seat beside the upper trunk. Its actual normal, aspect
        # and horizon feed the existing snow and ground-cover samplers.
        cold = _ramp(2910.,3530.,level)*_ramp(.47,.23,run)*_ramp(.04,.18,run)
        seats = cold*_ramp(1.95,.54,slope[rows,cols])
        k = int(np.argmax(seats))
        if seats[k]>.15:
            along = centre[min(k+4,len(path)-1)]-centre[max(0,k-4)]
            v,u = along/max(.01,np.linalg.norm(along))
            side = 1. if -.73*v-.68*u>0. else -1.
            radius = 506.+249.*scale
            cj,ci = centre[k]+side*np.array([u,-v])*(.67*radius/pitch)
            pad = int(np.ceil(1.65*radius/pitch))
            z0,x0 = max(0,int(cj)-pad),max(0,int(ci)-pad)
            roi = np.s_[z0:int(cj)+pad+1,x0:int(ci)+pad+1]
            z,x = np.ogrid[z0:min(int(cj)+pad+1,rock.shape[0]),
                           x0:min(int(ci)+pad+1,rock.shape[1])]
            z,x = (z-cj)*pitch,(x-ci)*pitch
            down = z*v+x*u
            across = side*(z*u-x*v)
            seat = level[k]-depth[k]-.32*down+.16*across
            lip = np.clip(rock[roi]-seat,0.,397.+127.*scale)
            bowl = np.hypot(down/1.26,across+.27*down)/radius
            fit = _ramp(1.16,.38,bowl)*_ramp(.1,.82,seats[k])*gate[roi]
            fit *= _ramp(-.45,-.03,across/radius)*_ramp(5300.,4350.,rock[roi])
            lip = gaussian_filter(lip,72./pitch)
            cuts[roi] += fit*(lip-cuts[roi])

        # Carry a fraction of the excavated rock beyond the mouth in
        # the direction of the receiving slope. Keep the thalweg open.
        j,i = path[-1]
        tail = centre[-1]-centre[np.searchsorted(arc,arc[-1]-643.)]
        tail /= max(.01,np.linalg.norm(tail))
        toward = -np.array([gz[j,i],gx[j,i]])/max(.13,slope[j,i])
        axis = .43*tail+.57*toward
        if np.linalg.norm(axis)<.18 or volume<=0.:
            continue
        v,u = axis/np.linalg.norm(axis)
        length = 1490.+872.*scale
        pad = int(np.ceil(1.31*length/pitch))
        z0,x0 = max(0,j-pad),max(0,i-pad)
        roi = np.s_[z0:j+pad+1,x0:i+pad+1]
        z,x = np.ogrid[z0:min(j+pad+1,rock.shape[0]),x0:min(i+pad+1,rock.shape[1])]
        z,x = (z-j)*pitch,(x-i)*pitch
        down = z*v+x*u
        side = z*u-x*v
        fraction = down/length
        breadth = 310.+.68*np.maximum(0.,down)
        # A displaced lobe on the bar leaves the active draw below
        # the old floor. No annular deposit and no change in flat water.
        drift = np.clip(tail[0]*u-tail[1]*v,-.40,.40)
        transverse = side/breadth
        lobe = _ramp(1.,.18,abs(transverse-drift))*_ramp(-.1,.24,fraction)*_ramp(1.,.52,fraction)
        land = _ramp(.045,.36,abs(transverse)) * _ramp(1.17,.61,slope[roi])
        apron = level[-1]+162.-.175*down-.13*abs(side)-rock[roi]
        mound = np.clip(apron,0.,156.+109.*scale)*lobe*land*gate[roi]
        mound *= min(1.,.45*volume/max(1.,mound.sum()))
        fans[roi] = np.maximum(fans[roi],mound)
    if not axes:
        return cuts
    # A smooth flank may restore a short sill in the thalweg. Project
    # just the measured centreline back into the feasible descent range.
    # Spread the correction across the bed, then pin the samples so the
    # section is continuous even on a steep or sparsely sampled bend.
    cuts = gaussian_filter(cuts,59./pitch)*gate
    apron = gaussian_filter(fans,47./pitch)*gate*_ramp(48.,0.,cuts)
    result = apron-np.minimum(cuts,room)
    change = np.zeros_like(result)
    centres = np.zeros_like(result)
    for path in axes:
        at = tuple(path.T)
        base = rock[at]
        fall = np.arange(len(path))*_FALL*pitch
        target = base+np.minimum(0.,result[at])
        lower = base-room[at]
        target[-1] = lower[-1] = base[-1]
        floor = np.maximum.accumulate((lower+fall)[::-1])[::-1]
        bed = np.minimum.accumulate(np.maximum(target+fall,floor))-fall
        change[at] = bed-base-result[at]
        centres[at] = 1.
    sigma = min(3.,109./pitch)
    spread = gaussian_filter(change,sigma)
    weight = gaussian_filter(centres,sigma)
    broad = spread / np.maximum(.18,weight)
    correction = np.where(centres>0.,change,broad*gate)
    # Keep deposits within the fan, even where a centreline was
    # raised to remove an overshoot. Respect the final excavation budget.
    result = np.clip(result+correction,-room,apron)
    deposits = result>0.
    excavated = -result[~deposits].sum()
    result[deposits] *= min(1.,.45*excavated/max(1.,result[deposits].sum()))
    return result.astype('f')



def uplift(height, pitch, side, datum, *, rugged=True):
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
    shift = _shape(h,pitch,z,x,gate,rugged=rugged)
    room = np.maximum(0.,shift+.27*np.maximum(h,0.)*gate)
    shift += _troughs(h+shift,pitch,gate,room,rugged=rugged)
    return np.clip(shift,-.27*np.maximum(h,0.)*gate,.31*np.maximum(h,0.)*gate).astype('f')
