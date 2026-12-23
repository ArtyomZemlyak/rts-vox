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
    from . import proving_ground as pg, terrain_relief_v6 as relief, world_survey as world
else:
    import proving_ground as pg, terrain_relief_v6 as relief, world_survey as world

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
    traffic = ease(2080,2400,pads)*ease(32,84,ramp)
    # A shallow flooded excavation carries more fines than the east pond.
    # Feather between basins on land so overspill has no hard optical seam.
    mineral = (1.-ease(3875.,4460.,x))*ease(3690.,3990.,z)*(1.-ease(4680.,5120.,z))
    extinction = [a + (b-a)*mineral for a,b in zip((2.18,1.33,1.09),(6.9,5.1,3.6))]
    return dict(extinction_r=extinction[0], extinction_g=extinction[1], extinction_b=extinction[2],
                mineral=mineral, shore=np.maximum(shore, base["shore"]), wash=wash, wear=wear, deposit=deposit,
                litter=forest_floor(x,z,verge), traffic=traffic, embankment=bank, apron=aisle,
                oxidation=.31+.69*(1-ease(3950,4580,x)))


def recipe():
    pg.kit.check_bindings(pg.MAP.read_bytes(), pg.BINDINGS.read_bytes())
    return dict(suns=((.448, -1.18), (.245, -.75)), recipe=art_fields, apron=APRON,
                inputs=(Path(__file__), Path(pg.__file__), pg.EROSION, pg.MASSIF, pg.BINDINGS))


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
