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
    from . import proving_ground as pg, terrain_relief_v6 as relief, world_survey as world, range_yard as yard, range_escarpments as rock
else:
    import proving_ground as pg, terrain_relief_v6 as relief, world_survey as world, range_yard as yard, range_escarpments as rock

DEST = pg.HOME / 'range-ground.bin'
N = pg.SIDE // pg.CELL


def clip(a):
    return np.clip(a,0.,1.)


def erode():
    """Bake a bounded physical residual and two masks from the dry layout."""
    from hashlib import sha256
    import zlib

    source = bytes.fromhex(pg.heightfield(apply_erosion=False))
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
    payload = sha256(source).digest()+diff.tobytes()+np.rint(mask*255).astype('u1').tobytes()
    print('V6 residual:', np.count_nonzero(diff), 'samples, range', int(diff.min()),
          int(diff.max()), 'dm,', stats['droplets'], 'droplets')
    return zlib.compress(payload, 9)


def forest_floor(x,z,verge):
    """Old needle beds follow stand history, not the current trunk count."""
    layer = np.zeros_like(x)
    masks = re.findall(rb'habitat: "([0-9a-f]+)"', pg.MAP.read_bytes())
    for (u,v,u1,v1,d), mask in zip(pg.WOODS,masks,strict=True):
        x0,z0 = u//28, v//28
        w = (u1+27)//28-x0
        m = np.frombuffer(mask,dtype='u1').reshape(-1,w).astype('f')
        cover = np.where(m>=97,m-87,m-48)/15
        roi = np.s_[v//pg.CELL:(v1+15)//pg.CELL,u//pg.CELL:(u1+15)//pg.CELL]
        a,b = x[roi],z[roi]
        radial = ((2*a-u-u1)/(u1-u))**2 + ((2*b-v-v1)/(v1-v))**2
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


def hinterland(ground,x=None,z=None):
    """Continue the Zion relief outside the operational map.

    One 8 m sample per texel over a 5 km square. Heights stay in absolute
    decimetres and the inner kilometre is used only to join the edges.
    """
    import zlib
    from scipy.ndimage import map_coordinates

    raw = zlib.decompress(pg.MASSIF.read_bytes())
    if len(raw) != N*N*3 or ground.shape != (N,N):
        raise ValueError("Invalid terrain extent for the open horizon")
    uplift = np.frombuffer(raw,'>u2',N*N).reshape(N,N).astype('f')
    ledges = np.frombuffer(raw,'i1',N*N,2*N*N).reshape(N,N).astype('f')
    def at(grid,x,z):
        return map_coordinates(grid,(z,x),mode='reflect',order=1)
    if x is None:
        z,x = np.indices((N,N),dtype='f')
    # Wedge the branches of the same drainage network into a series of
    # staggered mesas. Use independent rotations for the different scales.
    u,v = x-312.,z-312.
    a,b = 307.+.81*u+.56*v, 292.-.56*u+.81*v
    high = at(uplift,a,b)
    spurs = at(ledges,a,b)
    mid = at(uplift,198.-1.59*u+.93*v,318.-.93*u-1.59*v)
    toes = at(uplift,512.+2.65*u-3.52*v,98.+3.52*u+2.65*v)
    toe = at(ledges,512.+2.65*u-3.52*v,98.+3.52*u+2.65*v)
    micro = at(ledges,106.-1.89*v+4.82*u,286.-1.89*u-4.82*v)
    pitch = pg.CELL*5
    i,j = 312.+5.*u,312.+5.*v
    # Blend back to the real edge, including the flat deployment zones.
    dx = np.maximum(0.,np.abs(u)*pitch-pg.SIDE/2)
    dz = np.maximum(0.,np.abs(v)*pitch-pg.SIDE/2)
    run = np.hypot(dx,dz)
    edge = rock.continue_edge(ground,i,j,run,pg.CELL)-pg.GROUND
    land = run*(1.+.17*np.sin(u*.031+v*.025)+.13*np.cos(v*.033-u*.014))
    wall = np.maximum(.25*edge, .63*toes+.35*mid+.48*toe+.85*micro)
    wall *= (.54+.82*ease(1800.,4770.,land))
    valley = .76+.19*np.sin(u*.084-v*.029)+.18*np.cos(u*.019+v*.059)
    terrace = wall*(.42+.59*valley)
    crest = .84*mid+.66*high+1.67*spurs+.90*micro+.53*toes
    alpine = 3.64*high+.96*mid+2.13*spurs+1.26*toe
    # The low break behind each base leaves a band of open plain before
    # the first headland. The far silhouette rises into cooler high rock.
    relief = edge + (terrace-edge)*ease(255.,1870.,land)
    relief += (np.maximum(crest,relief)-relief)*ease(2280.,7300.,land)
    relief += (np.maximum(alpine,relief)-relief)*ease(7800.,15500.,land)
    # Secondary watersheds inset stair-stepped rock into the broad shoulders.
    cut = at(uplift,316.+4.02*u-2.81*v,124.-2.81*u-4.02*v)
    cap = at(ledges,316.+4.02*u-2.81*v,124.-2.81*u-4.02*v)
    skirt = at(uplift,190.+7.11*u+1.77*v,291.-1.77*u+7.11*v)
    scarp = .78*cut+1.54*cap+.31*skirt+.65*micro
    # Retain low, broken shelves near the plain and a few clear valleys
    # in the distance. The rock beds rise gradually with the local dome.
    envelope = .26+.32*ease(2400.,7130.,land)
    apron = ease(420.,2490.,land)
    fingers = np.maximum(0.,skirt-115.)*.31+.42*micro
    knolls = np.maximum(relief,scarp*envelope)
    relief += (knolls-relief)*apron
    relief += (np.minimum(80.,fingers)*.23+.46*cap+.25*toe)*ease(190.,1210.,run)
    # Cohesive upper beds protrude over the eroded talus below. Dip and
    # resistance come from the secondary watershed, avoiding level contours.
    dip = 119.+.13*mid+22.*np.sin(.041*v+.032*u)
    strength = ease(55.,228.,cut+.25*skirt+cap)
    bedding = 70.*ease(-50.,43.,relief-dip)+53.*ease(-64.,85.,relief-dip-169.)
    relief += apron*strength*bedding*(1.-.84*ease(3200.,6380.,land))
    relief = rock.breakwalls((i+.5)*pg.CELL,(j+.5)*pg.CELL,pg.SIDE,relief,run)
    return pg.GROUND+np.clip(relief,0.,4250.)


def art_fields(terrain, x, z, verge):
    height = terrain.height
    _, masks = pg.erosion_for(bytes.fromhex(pg.heightfield(apply_erosion=False)))
    wear, deposit = np.frombuffer(masks, 'u1').reshape(N,N,2).astype('f').transpose(2,0,1)/255.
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
    regrowth *= 1.-caprock
    clearing = np.maximum(clearing,caprock)
    # Let true centre lines run into the yard. world_survey already stops
    # their marks before the dead ends, where the service spurs take over.
    traffic = ease(1480,1670,pads)*ease(32,84,ramp)
    # A shallow flooded excavation carries more fines than the east pond.
    # Feather between basins on land so overspill has no hard optical seam.
    mineral = (1.-ease(3875.,4460.,x))*ease(3690.,3990.,z)*(1.-ease(4680.,5120.,z))
    extinction = [a + (b-a)*mineral for a,b in zip((2.18,1.33,1.09),(6.9,5.1,3.6))]
    return dict(hinterland=hinterland(height),
                exterior_detail=lambda a,b: hinterland(height,a,b),
                service=service, regrowth=regrowth, clearing=clearing, caprock=caprock,
                extinction_r=extinction[0], extinction_g=extinction[1], extinction_b=extinction[2],
                mineral=mineral, shore=np.maximum(shore, base["shore"]), wash=wash, wear=wear, deposit=deposit,
                litter=forest_floor(x,z,verge), traffic=traffic, embankment=bank, apron=aisle,
                oxidation=.31+.69*(1-ease(3950,4580,x)))


def recipe():
    pg.kit.check_bindings(pg.MAP.read_bytes(), pg.BINDINGS.read_bytes())
    return dict(suns=((.448, -1.18), (.245, -.75)), recipe=art_fields, apron=APRON,
                inputs=(Path(__file__), Path(pg.__file__), Path(pg.cliffs.__file__),
                        Path(pg.foreland.__file__), Path(yard.__file__), Path(rock.__file__),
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
