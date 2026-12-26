"""Deposits in the two deployment basins. Only the offline survey sees RGB.

Use the classified orthophoto as a guide to old channels, gravel shoals and
sage. Do not copy its colour, shadows or outlines onto moving or broken soil.
The game still samples the same calibrated PBR layers and ground survey.
"""
from hashlib import sha256
from io import BytesIO
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter as blur, map_coordinates

SOURCE = Path(__file__).resolve().parents[1] / "data/asset-studio/world/range-sources/fan.jpg"
DIGEST = "cccd96089d72abf0e3e7e8d08cac76cb55c335078227be219082b6bbaf469844"


def smooth(lo, hi, a):
    t = np.clip((a-lo)/(hi-lo), 0., 1.)
    return t*t*(3.-2.*t)


def deposits(source=SOURCE):
    """Classify a 280 m patch in linear distances, about one metre per sample."""
    raw = Path(source).read_bytes()
    if sha256(raw).hexdigest() != DIGEST:
        raise ValueError(f"Unexpected alluvial guide {source}")
    with Image.open(BytesIO(raw)) as image:
        if image.mode != "RGB" or image.size != (1024, 1024):
            raise ValueError("Expected the original RGB 1024² alluvial guide")
        rgb = np.asarray(image, dtype="f")
    r, g, b = np.moveaxis(rgb.reshape(256,4,256,4,3).mean(axis=(1,3)), 2, 0)
    # Work with both local colour differences and contrast. Dark speckles
    # in scrub are different from broad, smooth streaks of compacted silt.
    light = .23*r+.64*g+.13*b
    lo = blur(light, 1.24)
    spread = np.sqrt(np.maximum(0., blur(light*light, 1.24)-lo*lo))
    straw = smooth(16.,33.,blur(g-b, 1.12))
    grey = (1.-smooth(25.,45.,blur(r-b,.94))) * smooth(123.,158.,lo)
    shoots = smooth(9.,24.,spread)*smooth(8.,24.,blur(g-b,1.3))
    moss = smooth(10.,23.,blur(2.*g-r-b,1.37)) * (1.-smooth(114.,149.,lo))
    dry = (1.-smooth(96.,146.,lo))*(1.-smooth(10.,26.,spread))
    silt = np.maximum(.78*moss, dry)
    brush = np.clip(.82*shoots+.32*straw+.49*moss-.51*grey, 0., 1.)
    return np.stack((grey,silt,brush)).astype("f")


def guides(x, z, side, height, base, wet, verge, service, *, source=SOURCE):
    """Coordinates are in decimetres. Fade out before either cut face."""
    layer = deposits(source)
    up = np.minimum(np.maximum(x,z), side-np.minimum(x,z))
    strength = (1.-smooth(2230.,2760.,up))*(1.-smooth(6.,62.,np.asarray(height,'f')-base))
    strength *= (~np.asarray(wet, dtype=bool))*smooth(-4.,35.,verge)
    target = np.where(strength>0.)
    field = np.zeros((3, *x.shape), dtype="f")
    # Turn the deposit field across the valley at the opposite end.
    a, b = x[target], z[target]
    north = b > side*.5
    u, v = np.where(north,side-b,a), np.where(north,side-a,b)
    uv = np.stack((v,u))*(layer.shape[1]/2800.)-.5
    for i, grid in enumerate(layer):
        field[i][target] = map_coordinates(grid, uv, order=1, mode="nearest")
    lane, spur, fade, stand = np.moveaxis(service, -1, 0)
    compact = np.maximum(stand,np.maximum(smooth(.20,.69,lane), smooth(.27,.73,spur)*fade))
    return (strength, compact, *field)


def mix(fan, turf, rock, moist, leeward):
    strength, compact, gravel, silt, shoots = fan
    # Never replant a swept lane. The moisture and gravel survive below a
    # hardstand, so new tread scars cut across the underlying old stream.
    soil = strength*(1.-smooth(.32,.84,rock))
    room = soil*(1.-compact)
    barren = 1.-np.maximum(.94*gravel, .75*silt)
    bank = np.clip(.10+.88*shoots+.28*silt,0.,1.)*barren
    grass = turf + .86*room*(bank-turf)
    stone = rock + (1.-rock)*soil*(.38*gravel+.08*shoots)*(1.-silt)
    damp = moist + soil*(.61*silt+.15*shoots-.54*moist)
    lee = leeward + soil*(.34+.42*shoots+.18*silt-.19*gravel-leeward)
    return tuple(np.clip(t,0.,1.) for t in (grass,stone,damp,lee))
