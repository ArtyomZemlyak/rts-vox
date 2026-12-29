"""Ground processes shared by authored and sampled worlds. All lengths are dm."""
import numpy as np
from scipy.ndimage import gaussian_filter as blur

if "." in __package__:
    from .. import terrain_runoff as drainage, terrain_relief_v6 as relief
else:
    import terrain_runoff as drainage
    import terrain_relief_v6 as relief


def clip(a):
    return np.clip(a,0.,1.)


def ease(a, b, x):
    t = clip((x-a)/(b-a))
    return t*t*(3-2*t)


def surface_water(h, gentle):
    """One seasonal drainage pattern for tree roots and meadow plants."""
    rng = np.random.default_rng(0x24fe35a1)

    def soil(width):
        return blur(rng.standard_normal(h.shape, dtype=np.float32), width) * (3.5449*width)

    broad, small = soil(10.6), soil(2.9)
    # Use the measured rills. Only a genuinely flat bed needs extra
    # relief to separate its pockets. Keep a little short-range variation
    # in the soil even on slopes where the channels are already explicit.
    flat = 1.-ease(.01,.13,gentle)
    swale = blur(h,1.18)+(2.1*small+3.3*broad)*(.22+.78*flat)
    flow = drainage.contributing_area(swale,.932)
    catchment = np.log2(flow).astype('f')
    body = blur(catchment,1.83)
    run = clip((.55*blur(catchment,.62)+.45*body)/5.78)
    hollow = np.tanh((blur(h,8.4)-blur(h,2.4))/(14.+70.*gentle))
    fine = .084*small+.061*broad
    pockets = clip(.234+.696*run+.263*hollow-fine*(1.+.69*flat))
    return pockets, run


def steppe_fields(zone, turf, rock, moist, leeward):
    strength, pocket, runoff = zone
    # A thin, rocky pioneer patch alternates with connected meadow. Maintain
    # the underlying rock mask on talus and let a hard floor show through.
    share = strength*(1.-ease(.22, .76, rock))*ease(.03, .14, turf)
    grass = turf*(1.-.84*share)+share*clip(.085+.71*ease(.24,.91,pocket))*.84
    stone = rock + strength*(1.-rock)*.26*(1.-ease(.04,.37,pocket))
    moisture = moist + share*(.025+.29*runoff+.16*pocket-moist)*.78
    shelter = leeward + share*(.32+.25*pocket+.30*runoff-leeward)*.73
    return tuple(clip(a) for a in (grass, stone, moisture, shelter))


def apply_shelf_soil(shelf, grass, stone, moisture, shelter):
    """Join turf before filtering the cover along the cliff, keeping bare lips."""
    hold, loess, humus = shelf
    grit = hold*(.18+.82*loess)
    soil = np.maximum(grit,.87*humus)*ease(.36,.79,stone)
    turf = np.maximum(grass,soil*(.22+.61*loess)*(1.-.72*humus))
    rock = stone*(1.-.92*soil)
    damp = np.maximum(moisture,soil*(.11+.42*loess+.14*humus))
    shade = np.maximum(shelter,soil*(.29+.48*loess))
    return tuple(clip(a) for a in (turf,rock,damp,shade))


def shelf_soil(height, zone, litter, deposit, *, pitch, datum):
    """Thin, retained soil on gently sloping shelves above the valley.

    Apply only to the material survey. The exposed rock under the soil must
    remain the same solid surface for digging, damage and vehicle support.
    """
    strength, pocket, runoff = zone
    h = height.astype('f')
    grade = np.hypot(*np.gradient(h,pitch))
    hollow = blur(h,4.7)-blur(h,1.3)
    # Lower benches receive fines washed off the summit.
    # Its physical sandstone is still solid, but the basal, gentler
    # benches receive more sediment than the windswept high shelves.
    apron = ease(70.,136.,h-datum)
    toe = 1.-ease(144.,282.,h-datum)
    from scipy.ndimage import minimum_filter
    drop = h-minimum_filter(h,size=5,mode="nearest")
    stable = (1.-ease(.245,.565,grade))*(1.-ease(2.,21.,-hollow))
    stable *= (1.-ease(12.,32.,drop))
    hold = strength*stable*apron
    loess = ease(.31,.77,.54*pocket+.29*runoff+.34*blur(deposit,2.1)
                 +.14*ease(-6.,15.,hollow)+.066*toe)
    humus = stable*apron*ease(.08,.51,litter)
    return hold, loess, humus


def road_cut(height, verge, wet, embankment, *, pitch, datum):
    """Expose bedrock on steep, raised road cuts outside the running surface.

    Measure the final slope at the same scale as the material survey. Do
    not repaint the foot of the cut, the firing lanes or a water cell.
    """
    gz,gx = np.gradient(blur(height,.62),pitch)
    cut = ease(.56,1.28,np.hypot(gx,gz))*ease(5.,29.,height-datum)
    cut *= ease(0.,19.,verge)*(1.-ease(68.,120.,verge))
    return np.where(wet,0.,cut*(1.-embankment))


def drainage_sculpt(height, pitch, side, datum):
    """Branching cuts in decimetres, restricted to the distant scenery.

    Route water on the whole massif before splitting the four fine strips.
    Demand both an upstream catchment and a concave valley. A planar slope
    must not turn into a comb of aligned D8 channels. A second, wider scale
    connects the mouths and tapers the exposed headlands into the basin.
    """
    width, depth = (side, side) if np.isscalar(side) else side
    if (height.ndim != 2 or min(height.shape) < 3 or pitch <= 0 or min(width, depth) <= 0
            or not np.isfinite([pitch,width,depth,datum]).all() or not np.isfinite(height).all()):
        raise ValueError("Invalid backdrop for drainage")
    z, x = np.indices(height.shape, dtype='f')
    dx = np.maximum(0., np.abs((x+.5-height.shape[1]/2)*pitch)-width/2)
    dz = np.maximum(0., np.abs((z+.5-height.shape[0]/2)*pitch)-depth/2)
    distance = np.hypot(dx, dz)
    above = np.maximum(0., height.astype('f')-datum)
    # The playable field, the terrain join and its first apron are fixed.
    fade = ease(160., 1240., distance)*ease(32., 206., above)
    far = ease(1100., 6860., distance)
    h = blur(above, .78)
    catchment = np.log2(relief.flow_accumulation(h)).astype('f')
    trace = blur(ease(2.1, 6.8, catchment), .68)
    trunk = blur(ease(3.4, 8.9, catchment), 1.68)
    near = blur(h, 2.45)
    wide = blur(h, 8.4)
    grade = np.hypot(*np.gradient(near, pitch))
    # Curvature relative to the local grade avoids amplifying every cliff.
    concave = ease(.024, .79, (near-h)/(pitch*(.35+grade)))
    basin = ease(.24, 3.35, (wide-near)/(pitch*(.46+grade)))
    gully = concave*np.minimum(1., 1.82*trace+.14*basin)
    valley = basin*np.minimum(1., 2.6*trunk+.31*concave)
    incision = (gully*(46.+122.*far) + valley*(61.+238.*far))
    incision *= .50+.50*ease(.035, .51, grade)
    # Ground reappears as fans at lower concave toes. Do not lift ridges
    # or fill a flat lake. Keep some carriers below the shoulders intact.
    fan = blur(incision, 2.45)*concave*(1.-ease(.12, .43, grade))
    cut = np.minimum(.34*above, incision)
    delta = (np.minimum(22., .42*fan)-cut)*fade
    return delta.astype('f')
