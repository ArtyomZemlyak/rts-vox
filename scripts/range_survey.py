"""Generate the proving ground's erosion and local art layers.

The shared world_survey compiler samples the authoritative terrain.
Use --erode before generating the RON layout, then run without it to bake.
"""
from pathlib import Path
from argparse import ArgumentParser
import re
import numpy as np
from scipy.ndimage import gaussian_filter as blur, map_coordinates

if __package__:
    from . import terrain_runoff as drainage, range_floodplain as flood, range_buttresses as buttresses
    from . import proving_ground as pg, terrain_relief_v6 as relief, world_survey as world, range_yard as yard, range_escarpments as rock, range_alpine as alpine, range_highlands as highlands, range_fan as fan
else:
    import terrain_runoff as drainage, range_floodplain as flood, range_buttresses as buttresses
    import proving_ground as pg, terrain_relief_v6 as relief, world_survey as world, range_yard as yard, range_escarpments as rock, range_alpine as alpine, range_highlands as highlands, range_fan as fan

DEST = pg.HOME / 'range-ground.bin'
N = pg.SIDE // pg.CELL


def clip(a):
    return np.clip(a,0.,1.)


def weather(source):
    """Erode one dry heightfield before grading protected regions."""
    h = (np.frombuffer(source, '>u2').reshape(N, N) >> 4).astype(float)
    span = h.max() - h.min()
    z, x = np.indices(h.shape) * pg.CELL + pg.CELL//2
    # Preserve both spawn plateaux, firing lanes, all road grades and
    # the complete (wet + dry) perimeter of each registered water body.
    keep = h < pg.GROUND+9
    keep |= (x>4490) & (x<6410) & (z>2840) & (z<4330)
    keep |= (x>3200) & (x<3770) & (z>4070) & (z<4490)
    keep |= np.hypot(x-3380,z-5540)<715
    for road in pg.ROADS:
        for i,j,d in pg.road_distances(road, 96):
            keep[j,i] = True
    for cx, cz, *_ in pg.RIDGE_SPURS:
        keep |= np.hypot(x-cx,z-cz) <= 24
    delta, masks, stats = relief.erode_offline_delta(
        (h - h.min())/span, span / pg.SIDE, seed=8317, droplets=102400,
        thermal_iters=5, talus_deg=53)
    # Valleys catch rubble while the compact sandstone remains intact.
    # Limit the physical change to 1.4 m. Attenuate the thermal smoothing
    # of the highest crags. Gate the entire bilinear footprint near cover.
    eroded = h + 14*np.tanh(delta*span/19)
    final = relief.local_trust_blend(h, eroded, keep, mismatch_lo=6., mismatch_hi=15.)
    diff = np.rint(final - h).astype('i1')
    assert not np.any(diff[keep])
    mask = np.stack((masks['wear'],masks['deposit']), axis=2)
    mask[keep] = 0
    return diff, np.rint(mask*255).astype('u1'), stats


def erode():
    """Lock the original lowland erosion when the divides are reshaped."""
    from hashlib import sha256
    import zlib

    source = bytes.fromhex(pg.heightfield(apply_erosion=False))
    reference = bytes.fromhex(pg.heightfield(apply_erosion=False, source=pg.MASSIF))
    diff, mask, stats = weather(source)
    old_diff, old_mask, _ = weather(reference)
    z, x = np.indices((N,N))*pg.CELL+pg.CELL//2
    keep = highlands.protected(x,z)==0
    before = np.frombuffer(reference, '>u2').reshape(N,N)
    now = np.frombuffer(source, '>u2').reshape(N,N)
    if np.any(now[keep]!=before[keep]):
        raise ValueError("The ridge cut crosses a protected approach")
    diff[keep] = old_diff[keep]
    mask[keep] = old_mask[keep]
    seedbed = stand_history((now >> 4).astype('i')+diff, mask)
    payload = sha256(source).digest()+diff.tobytes()+mask.tobytes()+seedbed.tobytes()
    # Keep one signed, 40 cm relief for both voxel occupancy and the survey.
    graded = (now.astype('i')+16*diff.astype('i')).astype('>u2').tobytes()
    field = graded.hex()
    payload += pg.headland.pack(graded, lambda u,v: pg.surface_y(field,u,v)-pg.GROUND)
    print('V6 residual:', np.count_nonzero(diff), 'samples, range', int(diff.min()),
          int(diff.max()), 'dm,', stats['droplets'], 'droplets')
    return zlib.compress(payload, 9)


def forest_floor(x,z,verge, *, scene=None):
    """Old needle beds follow stand history, not the current trunk count."""
    layer = np.zeros_like(x)
    masks = re.findall(rb'habitat: "([0-9a-f]+)"', pg.MAP.read_bytes() if scene is None else scene)
    for (u,v,u1,v1,d), mask in zip(pg.WOODS,masks,strict=True):
        x0,z0 = u//28, v//28
        w = (u1+27)//28-x0
        m = np.frombuffer(mask,dtype='u1').reshape(-1,w).astype('f')
        cover = np.where(m>=97,m-87,m-48)/15
        roi = np.s_[v//pg.CELL:(v1+15)//pg.CELL,u//pg.CELL:(u1+15)//pg.CELL]
        a,b = x[roi],z[roi]
        radial = ((2*a-u-u1)/(u1-u))**2 + ((2*b-v-v1)/(v1-v))**2
        if (u,v,u1,v1,d) == pg.NORTH_WOOD:
            left,bottom,right,top,_ = pg.WEST_WOOD
            old = ((2*a-left-right)/(right-left))**2 + ((2*b-bottom-top)/(top-bottom))**2
            radial = np.where(a<pg.WEST_LIMIT,old,radial)
        shade = map_coordinates(cover, [b/28-z0-.5,a/28-x0-.5], order=1, mode="nearest")
        layer[roi] = np.maximum(layer[roi],shade*clip((1-radial)*1.76)*d*.01)
    for u,v,h in pg.GROVES:
        j,i = v//pg.CELL,u//pg.CELL
        roi = np.s_[j-3:j+4,i-3:i+4]
        radius = np.hypot(x[roi]-u,z[roi]-v)
        layer[roi] = np.maximum(layer[roi],clip(1.3-radius/(h*.51)))
    return blur(layer,1.14)*clip((verge-4)/31)


APRON = (5560., 3460., 160., 228.)


def ease(a, b, x):
    t = clip((x-a)/(b-a))
    return t*t*(3-2*t)


def canyon_reach(x, z, uplift, ledges):
    """Continue one surveyed channel through the entire deployment basin.

    Coordinates increase to the north. The approach follows the dry
    thalweg between the western cliffs and the split on the east bank.
    Do not repeat, mirror or stretch the outermost texels. Feather into
    the five-kilometre divide before the source ends.
    """
    dx, dz = x-5000., z-5000.
    a = 368. + .0216*dx + .0036*dz
    b = 244. - .0028*dx + .0214*dz
    margin = np.minimum.reduce((a, b, N-1-a, N-1-b))
    valid = ease(2.,64.,margin)
    bank = map_coordinates(uplift, (b,a), order=1, mode="nearest")
    spur = map_coordinates(ledges, (b,a), order=1, mode="nearest")
    # Resistance follows measured local concavity. Fallen rock spreads
    # under the cliff. The shallow stream bed stays comparatively flat.
    ledge = .37*spur + 37.*np.tanh(spur/55.)
    wall = np.maximum(0.,bank-49.)
    high = ease(84.,389.,wall)
    low = .54*wall+.28*ledge
    relief = low+high*(.59*wall+.83*ledge)
    return (np.maximum(0.,relief)*valid).astype('f')


def south_bench(x,z,surface,uplift,ledges,wall):
    """Continue the eroded headland along the southern wash.

    Register the ledges on a second spur of the Zion survey. This cut
    crosses the wall and the foot in one continuous height field. Both
    the 1.6 m strip and the distant grid follow these world coordinates.
    """
    take = (x>4490.)&(x<8420.)&(z<0.)&(z>-2210.)
    if not np.any(take):
        return surface
    east, north = x[take]-6500., z[take]+650.
    a = 290.+.101*east+.021*north
    b = 273.-.014*east+.074*north
    h = map_coordinates(uplift, (b,a), order=1, mode='nearest')
    joint = map_coordinates(ledges, (b,a), order=1, mode='nearest')
    fall = .031*north-.023*east
    relief = .70*h+.25*joint+fall
    bed = h-.071*north-.025*east+.35*joint
    relief += 42.*ease(244.,297.,bed)+25.*ease(414.,451.,bed)
    # Take derivatives in survey coordinates. The two grids and the
    # radial perimeter strips have different sample counts and pitch.
    def sample(i,j):
        return map_coordinates(uplift,(b+j,a+i),order=1,mode="nearest")
    da = .5*(sample(1.,0.)-sample(-1.,0.))
    db = .5*(sample(0.,1.)-sample(0.,-1.))
    grade = np.hypot(.101*da-.014*db,.021*da+.074*db)
    relief += 1.3*highlands.strata(x[take],z[take],relief,grade,wall,
                                 6300.,-720.,(-.942,.335),(-.097,-.086),(3430.,736.),2160.)
    relief = np.maximum(0.,relief)
    exposure = ease(4490.,5030.,x[take])*ease(8420.,7630.,x[take])
    exposure *= ease(-2210.,-1220.,z[take])*ease(-112.,-410.,z[take])
    out = surface.copy()
    out[take] += .81*exposure*(relief-out[take])
    return out


def hinterland(ground,x=None,z=None, *, mountain=None, section=None):
    """Join the near sandstone to a continuous highland beyond the playable square.

    The same metric coordinates address the 1.6 m perimeter strips and
    the 8 m horizon grid over the 5 km square. Heights are in decimetres.
    """
    import zlib
    raw = zlib.decompress(pg.MASSIF.read_bytes())
    if len(raw) != N*N*3 or ground.shape != (N,N):
        raise ValueError("Invalid terrain extent for the open horizon")
    uplift = np.frombuffer(raw,'>u2',N*N).reshape(N,N).astype('f')
    ledges = np.frombuffer(raw,'i1',N*N,2*N*N).reshape(N,N).astype('f')
    if x is None:
        z,x = np.indices((N,N),dtype='f')
    i,j = 312.+5.*(x-312.),312.+5.*(z-312.)
    wx,wz = (i+.5)*pg.CELL,(j+.5)*pg.CELL
    dx = np.maximum(0.,np.abs(wx-pg.SIDE/2)-pg.SIDE/2)
    dz = np.maximum(0.,np.abs(wz-pg.SIDE/2)-pg.SIDE/2)
    run = np.hypot(dx,dz)
    edge = rock.continue_edge(ground,i,j,run,pg.CELL)-pg.GROUND
    wall = canyon_reach(wx,wz,uplift,ledges)
    # A dipping shoulder protects the two open ends of the road.
    # Increase the reach of the shoulder at broad headlands and keep
    # gullies connected to the bottom of the valley.
    approach = ease(410.,2200.,wall+run)
    lip = ease(173.,1360.,run)
    bank = wall*(.42+.58*approach)
    basement = np.maximum(bank, edge*(1.-ease(220.,2540.,run)))
    relief = edge+lip*(basement-edge)
    if section is None:
        section = highlands.face_depth()
    def shoulder(x,z,base):
        return south_bench(x,z,base,uplift,ledges,section)

    relief = rock.breakwalls(wx,wz,pg.SIDE,relief,run,headland=shoulder)
    if mountain is None:
        relief = rock.eastern_basin(wx,wz,run,relief,uplift,ledges)
    relief = alpine.splice(wx,wz,run,relief,mountain)
    return pg.GROUND+np.maximum(0.,relief)


def drainage_sculpt(height, pitch, side, datum):
    """Branching cuts in decimetres, restricted to the distant scenery.

    Route water on the whole massif before splitting the four fine strips.
    Demand both an upstream catchment and a concave valley. A planar slope
    must not turn into a comb of aligned D8 channels. A second, wider scale
    connects the mouths and tapers the exposed headlands into the basin.
    """
    if (height.ndim != 2 or min(height.shape) < 3 or pitch <= 0 or side <= 0
            or not np.isfinite([pitch,side,datum]).all() or not np.isfinite(height).all()):
        raise ValueError("Invalid backdrop for drainage")
    z, x = np.indices(height.shape, dtype='f')
    dx = np.maximum(0., np.abs((x+.5-height.shape[1]/2)*pitch)-side/2)
    dz = np.maximum(0., np.abs((z+.5-height.shape[0]/2)*pitch)-side/2)
    distance = np.hypot(dx, dz)
    above = np.maximum(0., height.astype('f')-datum)
    # The playable kilometre, the terrain join and its first apron are fixed.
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


def weathered_backdrop(ground):
    """Address one continuous displacement from both survey resolutions."""
    divide = alpine.divide()
    section = highlands.face_depth()
    base = hinterland(ground, mountain=divide, section=section)
    sculpt = drainage_sculpt(base, pg.CELL*5, pg.SIDE, pg.GROUND)
    sculpt -= rock.unsupported_tips(base+sculpt, pg.CELL*5, pg.SIDE)
    # Both the 4 m quadrants and the 8 m horizon see the same displacements.
    # Limit formation of isolated pinnacles on already eroded spurs.
    former = np.clip(base+sculpt, pg.GROUND, pg.GROUND+9650.)
    sculpt += buttresses.weather(base+sculpt, pg.CELL*5, pg.SIDE, pg.GROUND)
    sculpt -= rock.unsupported_tips(base+sculpt, pg.CELL*5, pg.SIDE)
    proposed = np.clip(base+sculpt, pg.GROUND, pg.GROUND+9650.)
    sculpt += buttresses.outlet_allowance(former, proposed, pg.CELL*5, pg.SIDE)
    def detail(a, b):
        delta = map_coordinates(sculpt, (b, a), mode='nearest', order=1)
        fine = hinterland(ground, a, b, mountain=divide, section=section)
        return np.clip(fine+delta, pg.GROUND, pg.GROUND+9650.)
    return np.clip(base+sculpt, pg.GROUND, pg.GROUND+9650.), detail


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


def stand_history(height, mask):
    """Leave a record of seasonal deposition for the gameplay seed grid.

    The slow variations follow shade and broad draws. Storm water follows
    the smaller channels through these. The two sides of a flat meet on
    old sediment from the aerial guide. All terms are spatial fields.
    """
    h = height.astype('f')
    dz,dx = np.gradient(blur(h,1.15),pg.CELL)
    grade = np.hypot(dz,dx)
    pocket, flow = surface_water(h,grade)
    wear, fines = np.moveaxis(mask.astype('f')/255.,-1,0)
    broad = blur(h,15.)-blur(h,5.1)
    shade = (.72*dz-.58*dx)/np.sqrt(.27+grade**2)
    draw = np.tanh(broad/(28.+132.*grade))
    z,x = np.indices(h.shape,dtype='f')+.5
    pattern = fan.deposits()
    # Read the study once diagonally across the map, never modulo a tile.
    uv = np.stack((.82*z-.148*x,.148*z+.82*x))*(pattern.shape[1]/N)
    uv += np.array([.158,.016],dtype='f')[:,None,None]*pattern.shape[1]-.5
    soil,seed = (map_coordinates(a,uv,order=1,mode="nearest") for a in pattern[1:])
    colony = blur(soil+.83*seed,3.8)
    dapple = .67*pocket+.29*flow+.39*blur(fines-wear,2.4)
    home = .425+.55*(colony-.45)+.20*shade+.22*draw
    value = home+.63*(blur(dapple,4.1)-.42)+.47*(dapple-.46)
    stands = flood.register(x*pg.CELL,z*pg.CELL,pg.SIDE)
    value = flood.nursery(clip(value),stands,grade,pocket)
    return np.rint(clip(value)*255.).astype('u1')


def grassland(height, verge, shore, wash, litter, service, wet):
    """Dry colluvium and runoff pockets on gentle, open foothills.

    Height, roads, water and the steep rock habitat remain authoritative.
    Moisture for the growing season follows catchments at a longer wavelength
    than the wet micro-depressions used for puddles.
    """
    h = height.astype('f')
    p = float(pg.CELL)
    gentle = np.hypot(*np.gradient(blur(h, 1.15), p))
    keep = np.maximum.reduce((shore, wash, litter, service[..., 3],
                              service[..., 0], service[..., 1]*service[..., 2]))
    blend = (1.-ease(.26, .62, gentle))*ease(19., 69., verge)
    blend *= (~wet)*ease(7., 35., h-pg.GROUND)*(1.-ease(.04, .46, keep))
    # Root-zone water can spread through a metre of loose sediment. Route
    # a separate seasonal field on the smoothed, permeable layer. The seed
    # is local to this map and has no effect on simulation randomness.
    pockets, run = surface_water(h,gentle)
    return blend, pockets, run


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


def shelf_soil(height, zone, litter, deposit):
    """Thin, retained soil on gently sloping shelves above the valley.

    Apply only to the material survey. The exposed rock under the soil must
    remain the same solid surface for digging, damage and vehicle support.
    """
    strength, pocket, runoff = zone
    h = height.astype('f')
    grade = np.hypot(*np.gradient(h,pg.CELL))
    hollow = blur(h,4.7)-blur(h,1.3)
    # The low bench behind the firing range was once under the summit.
    # Its physical sandstone is still solid, but the basal, gentler
    # benches receive more sediment than the windswept high shelves.
    apron = ease(70.,136.,h-pg.GROUND)
    toe = 1.-ease(144.,282.,h-pg.GROUND)
    from scipy.ndimage import minimum_filter
    drop = h-minimum_filter(h,size=5,mode="nearest")
    stable = (1.-ease(.245,.565,grade))*(1.-ease(2.,21.,-hollow))
    stable *= (1.-ease(12.,32.,drop))
    hold = strength*stable*apron
    loess = ease(.31,.77,.54*pocket+.29*runoff+.34*blur(deposit,2.1)
                 +.14*ease(-6.,15.,hollow)+.066*toe)
    humus = stable*apron*ease(.08,.51,litter)
    return hold, loess, humus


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


def road_cut(height, verge, wet, embankment):
    """Expose bedrock on steep, raised road cuts outside the running surface.

    Measure the final slope at the same scale as the material survey. Do
    not repaint the foot of the cut, the firing lanes or a water cell.
    """
    gz,gx = np.gradient(blur(height,.62),pg.CELL)
    cut = ease(.56,1.28,np.hypot(gx,gz))*ease(5.,29.,height-pg.GROUND)
    cut *= ease(0.,19.,verge)*(1.-ease(68.,120.,verge))
    return np.where(wet,0.,cut*(1.-embankment))


def art_fields(terrain, x, z, verge, *, scene=None, drainage_masks=None):
    height = terrain.height
    if drainage_masks is None:
        _, masks = pg.erosion_for(bytes.fromhex(pg.heightfield(apply_erosion=False)))
        wear, deposit = np.frombuffer(masks, 'u1').reshape(N,N,2).astype('f').transpose(2,0,1)/255.
    else:
        wear, deposit = drainage_masks
    # Grassed shoulders and the intermittent spring hollow feeding the lake.
    west = (x>2650)&(x<4000)&(z>3850)&(z<4610)
    shore = np.where(west,clip(1-abs(height-pg.LAKE_Y)/9),
                     clip(1-abs(height-(pg.GROUND+pg.WATERLINE))/8)*
                     clip(2.2-np.hypot(x-pg.POND_X,z-pg.POND_Z)/79))
    hollow = (z-pg.LAKE_Z)+.53*(x-pg.LAKE_X)+18*np.sin((x-pg.LAKE_X)/37)
    wash = clip(1.-abs(hollow)/76)*clip((x-3490)/70)*clip((3830-x)/110)*west
    base = world.ecological_fields(terrain, x, z, verge)
    # The arrangement of the three practice bays belongs to this landscape.
    # These broad masks are authored in dm, exact paint remains procedural.
    centre = APRON[0]
    aisle = ease(3170,3370,z)*(1-ease(3440,3475,z))*(1-ease(215,323,abs(x-centre)))
    bank = ease(3680,3810,z)*(1-ease(4200,4340,z))*(1-ease(241,327,abs(x-centre)))
    pads = np.minimum(np.maximum(x,z), pg.SIDE-np.minimum(x,z))
    ramp = np.minimum(np.hypot(x-centre,z-3520),np.hypot(x-6080,z-3660))
    service = yard.service_fields(x,z,pg.SIDE)
    regrowth, clearing = yard.ecology(x,z,pg.SIDE,service)
    # A thin soil skin remains only on gentler steps of the two outer
    # abutments. Material strength and plant growth share the same mask.
    gz, gx = np.gradient(height, pg.CELL)
    exposure = ease(7,35,height-pg.GROUND)*(1.-ease(2090.,2220.,pads))
    abrasion = .69 + .18*np.sin(.028*x-.037*z) + .09*np.cos(.031*x+.046*z)
    caprock = exposure*clip(abrasion+.38*np.hypot(gx,gz))
    cut = road_cut(height,verge,terrain.water>0,bank)
    caprock = np.maximum(caprock,cut)
    regrowth *= 1.-caprock
    clearing = np.maximum(clearing,caprock)
    # Let true centre lines run into the yard. world_survey already stops
    # their marks before the dead ends, where the service spurs take over.
    traffic = ease(1480,1670,pads)*ease(32,84,ramp)
    # A shallow flooded excavation carries more fines than the east pond.
    # Feather between basins on land so overspill has no hard optical seam.
    mineral = (1.-ease(3875.,4460.,x))*ease(3690.,3990.,z)*(1.-ease(4680.,5120.,z))
    extinction = [a + (b-a)*mineral for a,b in zip((2.18,1.33,1.09),(6.9,5.1,3.6))]
    outer, detail = weathered_backdrop(height)
    litter = forest_floor(x,z,verge,scene=scene)
    shore = np.maximum(shore, base["shore"])
    zone = grassland(height, verge, shore, wash, litter, service, terrain.water > 0)
    shelf = shelf_soil(height, zone, litter, deposit)
    basins = fan.guides(x, z, pg.SIDE, height, pg.GROUND, terrain.water>0, verge, service)

    field = flood.register(x,z,pg.SIDE)
    cover = flood.ground(field,height,pg.GROUND,pg.CELL,verge,service,shore,terrain.water>0,
                         litter,zone[1])

    def finish(*fields):
        grassland = steppe_fields(zone, *fields)
        shoulder = fan.mix(basins,*apply_shelf_soil(shelf,*grassland))
        turf,stone,wet,lee = flood.meadow(cover,*shoulder)
        # Later habitat passes can restore a turf layer over fresh cuts.
        return turf*(1.-cut),np.maximum(stone,cut),wet,lee

    return dict(hinterland=outer, bake_horizon=True, bake_return=True, exterior_detail=detail,
                surroundings=True, detailed_ridge=True, snow_line=pg.GROUND+3310.,
                finish_grassland=finish, floodplain=cover, scree_transport=True,
                service=service, regrowth=regrowth, clearing=clearing, caprock=caprock,
                extinction_r=extinction[0], extinction_g=extinction[1], extinction_b=extinction[2],
                mineral=mineral, shore=shore, wash=wash, wear=wear, deposit=deposit,
                litter=litter, traffic=traffic, embankment=bank, apron=aisle,
                oxidation=.31+.69*(1-ease(3950,4580,x)))


def recipe():
    pg.kit.check_bindings(pg.MAP.read_bytes(), pg.BINDINGS.read_bytes())
    return dict(suns=((.448, -1.18), (.245, -.75)), recipe=art_fields, apron=APRON,
                inputs=(Path(__file__), Path(world.terrain_horizon.__file__), Path(pg.__file__), Path(pg.cliffs.__file__),
                        Path(pg.foreland.__file__), Path(pg.headland.__file__), Path(yard.__file__), Path(rock.__file__), Path(drainage.__file__),
                        Path(world.terrain_crags.__file__), Path(world.terrain_belt.__file__),
                        Path(world.terrain_scree.__file__),
                        Path(fan.__file__), fan.SOURCE,
                        Path(alpine.__file__), Path(buttresses.__file__), Path(alpine.granite.__file__), alpine.granite.DEST,
                        Path(highlands.__file__), Path(highlands.measured.__file__), Path(relief.__file__),
                        alpine.SOURCE, highlands.SOURCE, highlands.JOINTS, highlands.WALL, highlands.BENCHES, pg.HIGHLANDS,
                        Path(flood.__file__), flood.SOURCE,
                        pg.EROSION, pg.MASSIF, pg.BINDINGS))


def bake(verify=False, report=None, exe=None):
    return world.build(pg.MAP, DEST, exe=exe, verify=verify, report=report, **recipe())


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--erode", action="store_true")
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--sampler", type=Path)
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    if args.erode:
        data = erode()
        if args.verify:
            if data != pg.EROSION.read_bytes():
                raise SystemExit(f"Out of date: {pg.EROSION.name}")
        else:
            pg.EROSION.write_bytes(data)
        print(pg.EROSION.name, len(data))
    else:
        bake(args.verify, args.report, args.sampler)
