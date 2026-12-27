"""Ecological succession and fluvial deposits on the Proving Ground.

The generated optical study is sampled once over the catchment, without
tiling. Only local variation, spectral differences and gradients enter
the bake. Pixel colours and projected tree shadows never reach the GPU.
"""

from hashlib import sha256
from io import BytesIO
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter as blur, map_coordinates


SOURCE = Path(__file__).resolve().parents[1] / "data/asset-studio/world/range-sources/floodplain.jpg"
DIGEST = "80ce317dc9f5636908cfcf7d78ceb6535ce76fc5dfe459191a10b9ee2ce13bbc"


def ramp(low, high, value):
    t = np.clip((value-low)/(high-low),0.,1.)
    return t*t*(3.-2.*t)


def deposits(path=SOURCE):
    raw = Path(path).read_bytes()
    if sha256(raw).hexdigest() != DIGEST:
        raise ValueError(f"Unexpected floodplain study {path}")
    with Image.open(BytesIO(raw)) as image:
        if image.mode != "RGB" or image.size != (1024,1024):
            raise ValueError("Expected a 1024 x 1024 ecological study")
        r,g,b = np.moveaxis(np.asarray(image, dtype='f'),2,0)
    light = .22*r+.66*g+.12*b
    lo = blur(light,3.8)
    fine = light - blur(light,2.4)
    detail = np.sqrt(np.maximum(0.,blur(fine*fine,4.7)))
    yellow = blur(g-b,2.45)
    chlorophyll = blur(2.*g-r-b,2.45)
    # Conifer needles are both deep green and locally variegated. A narrow
    # rill can be as dark as the forest without carrying any canopy.
    spruces = ramp(148.,81.,lo)*ramp(10.,23.,detail)*ramp(5.,29.,chlorophyll)
    cover = blur(spruces,6.9)
    # Fresh ground along damp fingers and the straw band on either side.
    shoots = ramp(22.,43.,chlorophyll)*ramp(26.,49.,yellow)
    meadow = blur(shoots*(1.-spruces),2.6)
    stone = ramp(152.,195.,lo)*ramp(33.,14.,yellow)
    bar = blur(stone,3.1)
    # The grain is not an elevation. Coarse scrub favours quiet parts of
    # the fan, but the calcite floor along the gutter stays exposed.
    sage = ramp(14.,25.,chlorophyll)*ramp(21.,13.,blur(r-g,2.2))
    sage *= ramp(106.,141.,lo)*(1.-ramp(155.,199.,lo))
    prairie = blur(sage,6.1)*(1.-bar)
    return np.stack((cover,meadow,bar,prairie)).astype('f')


def register(x,z,side,source=SOURCE):
    """Align the braid with the valley road. No copying over the axes."""
    a,b = x/side,z/side
    # In the photograph north is at the top. In the 1 km scene z grows
    # northwards. A small shear aligns the two gravel bars and the bend.
    u = .037 + .954*a-.028*b
    v = .996 - .956*b-.029*a
    data = deposits(source)
    coord = np.stack((v,u))*data.shape[1]-.5
    return np.stack([map_coordinates(field,coord,order=1,mode="nearest")
                     for field in data])


def nursery(value,field,grade,channels):
    """Seed density at ground level, still subject to the actual root test."""
    cover,meadow,shingle,sage = field
    forest = ramp(.024,.55,cover)
    wash = ramp(.035,.49,meadow)
    edge = ramp(.14,.46,sage)
    shelter = .39*blur(channels,4.2)+.61*channels
    shoulder = ramp(.85,.21,grade)
    clears = ramp(.03,.46,shingle)
    cohort = np.clip(.055+.83*forest+.29*wash+.13*edge+.23*shelter,0.,1.)
    blend = (.29+.44*forest+.13*wash)*shoulder
    return np.clip((value+(cohort-value)*blend)*(1.-.91*clears*shoulder),0.,1.)


def ground(field,height,base,pitch,verge,service,shore,wet,litter,pockets):
    """Drain the benches, retaining a mixture of substrata only on gentle ground."""
    forest,meadow,gravel,sage = field
    h = np.asarray(height,dtype='f')
    grade = np.hypot(*np.gradient(blur(h,.88),pitch))
    main,spur,route,pad = np.moveaxis(service,-1,0)
    operations = np.maximum.reduce((pad,ramp(.07,.59,main),ramp(.19,.62,spur)*route))
    # No replanting the hardstand, a surveyed water body or the haul road.
    room = ramp(.36,.03,operations)*ramp(6.,31.,verge)*(~wet)
    room *= ramp(.69,.21,grade)*ramp(.51,.08,shore)
    floor = ramp(119.,11.,h-base)
    hollow = np.clip(.47+.44*pockets+.26*np.tanh((blur(h,6.)-h)/14.),0.,1.)
    nursery = ramp(.004,.59,forest)
    woodland = np.maximum(.66*np.sqrt(litter),nursery*(.53+.47*hollow))
    seep = ramp(.012,.36,meadow)*hollow*(.28+.72*floor)
    bar = ramp(.012,.52,gravel)*floor*(1.-.89*woodland)
    shrub = ramp(.02,.53,sage)*(1.-.74*woodland)
    ribbons = np.stack((woodland,seep,bar,shrub),axis=2)*room[...,None]
    return np.clip(ribbons,0.,1.).astype('f')


def meadow(guides, turf, rock, moist, leeward):
    """Apply the same four masks to physical grass and the distant surface."""
    forest,wet,gravel,sage = np.moveaxis(guides,-1,0)
    room = 1.-ramp(.34,.82,rock)
    herbs = np.maximum(.93*wet,np.maximum(.49*sage,.38*forest))
    grass = turf + room*herbs*(.93-turf)
    grass *= 1.-.89*gravel
    stone = rock + room*gravel*(1.-rock)*.26
    damp = moist + (.85*wet+.26*forest)*room*(.82-moist)
    lee = leeward + .47*room*(herbs-.74*gravel)
    return tuple(np.clip(t,0.,1.) for t in (grass,stone,damp,lee))
