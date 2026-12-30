"""Terrain-following divides. Height, pitch and setbacks are in decimetres.

The returned field is a displacement. Apply it once to the common survey,
before unsupported-tip rejection and spill correction. No scene coordinates,
image assets, global random sequence or camera projection enter the relief.
"""
import numpy as np
from scipy.ndimage import gaussian_filter, maximum_filter


def _ramp(lo, hi, a):
    t = np.clip((a-lo)/(hi-lo), 0., 1.)
    return t*t*(3.-2.*t)


def _divide(h, prior, pitch, gate):
    """Grow asymmetric spurs on existing rock, sharing their junctions.

    Sample rock support around each summit on two concentric rings. The
    longest arm follows a high shoulder. Other arms occupy distinct sectors.
    Max of the pitched roof planes keeps angles where buttresses intersect.
    """
    near = gaussian_filter(h, 89./pitch)
    broad = gaussian_filter(h, 960./pitch)
    spacing = max(4, round(920./pitch))
    summits = (near == maximum_filter(near, 2*spacing+1))
    summits &= (gate > .28) & (near-broad > 225.)
    occupied = np.zeros_like(summits)
    dz, dx = np.indices(h.shape, dtype='f')
    angle = np.arange(24)*(np.pi/12)
    directions = np.stack((np.sin(angle), np.cos(angle)), axis=-1)
    # Stable height ordering with linear-index tie break, even for plateaus.
    peaks = np.flatnonzero(summits)
    for k in peaks[np.argsort(-near.ravel()[peaks], kind="stable")]:
        j, i = np.unravel_index(k, h.shape)
        if occupied[j, i]:
            continue
        prominence = float(near[j,i]-broad[j,i])
        radius = min(2640., 1320.+.91*prominence)
        cells = int(np.ceil(radius/pitch))
        roi = np.s_[max(0,j-cells):j+cells+1, max(0,i-cells):i+cells+1]
        z = (dz[roi]-j).astype('f')*pitch/radius
        x = (dx[roi]-i).astype('f')*pitch/radius
        r = np.hypot(x,z)
        occupied[roi] |= r < .58
        support = np.zeros(24)
        for reach in (.29,.58):
            a,b = np.rint(directions*reach*radius/pitch).astype(int).T
            support += near[np.clip(j+a,0,h.shape[0]-1),np.clip(i+b,0,h.shape[1]-1)]
        # A major and several subordinate wedges. Convex summits earn the
        # steepest roofs. Keep weathered hills much lower than glacial horns.
        shoulder = np.clip(prominence/1290., .19, 1.)
        lift = min(.243*h[j,i], radius*(.19+.44*shoulder))
        roof = 1.-3.72*r
        for arm in range(4):
            q = int(np.argmax(support))
            if not np.isfinite(support[q]):
                break
            v,u = directions[q]
            support[directions@directions[q] > .39] = -np.inf
            along = u*x+v*z
            across = u*z-v*x
            bend = (.16 if arm%2 else -.23)*np.maximum(0.,along-.25)
            across = across-bend
            length = (.99,.79,.87,.65)[arm]
            t = along/length
            # Broken knife-edge crest, then a neck and a second rock tooth.
            throat = _ramp(.18,.40,t)*_ramp(.65,.39,t)
            bevel = np.clip(5.*t,0.,1.)*_ramp(.54,.25,t)
            spine = 1.-t-.195*bevel-.155*throat-.07*_ramp(.59,.68,t)
            plane = spine-np.maximum(3.55*across,-4.47*across)
            plane = np.minimum(plane,1.+3.8*along)
            roof = np.maximum(roof,plane)
            # The side rib departs partway down the parent. A V-shaped
            # gully opens between the ribs instead of an isolated knoll.
            fork = t-.265
            splay = across-(.74 if arm%2 else -.71)*fork
            leg = np.minimum(.65+2.*fork, .65-1.72*fork)-4.6*abs(splay)
            roof = np.maximum(roof,leg)
        # Lower the hanging bowls between arms. A continuous apron keeps
        # the isolated crowns tied to the original valley walls.
        hollow = .19*_ramp(.07,.44,r)*_ramp(.96,.46,r)
        mass = np.maximum(roof,-hollow)*_ramp(1.,.80,r)
        # Positive roots from neighbouring summits share a saddle. Never
        # sum overlapping ribs, or add one depression for every nearby peak.
        old = prior[roi]
        shift = mass*lift
        old[:] = np.where(np.maximum(old,shift)>0., np.maximum(old,shift), np.minimum(old,shift))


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
    shift = np.zeros_like(h)
    if not gate.any():
        return shift
    _divide(h,shift,pitch,gate)
    # A paired throw across each resistant bed. The two beds dip in
    # different directions and disappear under scree at lower elevations.
    wall = gaussian_filter(h,205./pitch)
    foot = gaussian_filter(h,619./pitch)
    joint = h-wall
    crust = wall-foot
    slope = np.hypot(*np.gradient(wall,pitch))
    for level, sx, sz, throw in ((.84,.14,-.08,175.), (1.38,-.17,-.13,261.)):
        seam = h-level*foot-sx*x-sz*z-.43*joint
        lip = _ramp(-87.,93.,seam)-_ramp(-570.,680.,seam)
        shift += throw*lip*_ramp(.08,.56,slope)
    # Sharpen connected arêtes and recess concave channels. The scale
    # separation keeps the large crests distinct from the smaller flutes.
    grain = np.tanh((joint+.44*crust)/220.)
    shift += (63.+167.*_ramp(920.,3720.,h))*grain*_ramp(.04,.31,slope)
    return (np.clip(shift,-.27*np.maximum(0.,h),.31*np.maximum(0.,h))*gate).astype('f')
