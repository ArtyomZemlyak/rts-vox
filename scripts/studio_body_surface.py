"""Registered Studio coatings. Four 512px tiles per row, the 4x4 layout
of FleetMesh. All channels share the same masks, including worn primer.
"""
import numpy as np
from scipy.ndimage import gaussian_filter
from aaa_fleet_surface import FINISH, LIGHT, TILE

# Primary paint, ceramic cheeks, sunken panels, measured in sRGB.
LIVERIES = {
    "ranger": ((91,110,119), (197,203,190), (58,74,80)),
    "scout": ((95,124,114), (210,192,149), (56,72,65)),
    "bastion": ((105,120,136), (196,191,169), (54,68,88)),
    "stack": ((66,98,102), (176,187,176), (60,74,73)),
}


def tile(key, name):
    index = tuple(FINISH).index(name)
    # Explicit per-tile seeds keep a trim edit local to its own tile.
    rng = np.random.default_rng(713 + index + 32*tuple(LIVERIES).index(key))
    y, x = np.indices((TILE,TILE), dtype=np.float32)
    edge = np.minimum.reduce([x,y,TILE-1-x,TILE-1-y]) - .08*TILE

    def field(sigma):
        f = gaussian_filter(rng.standard_normal(x.shape, dtype=np.float32), sigma, mode="reflect")
        return (f-f.mean())/max(float(f.std()), 1.e-6)

    rgb = dict(zip(("plate","slab","dark"), LIVERIES[key])).get(name, FINISH[name][:3])
    rough, metal = FINISH[name][-2:]
    grain = field(.51)
    broad = field(13)
    powder = field(3.5)
    scour = field((.67, 8.9))
    scale = 0.075
    dirt = np.clip(.22 + .17*broad + .135*powder, 0, .95)
    wear = np.zeros_like(x)
    exposed = np.zeros_like(x)
    relief = grain*scale
    metallic = np.full_like(x, metal)
    cavity = np.zeros_like(x)

    if index < 4:
        # Only these four swatches are lit in the emission palette.
        rough = 43
        metallic.fill(0)
        dirt *= .09
        grain *= .22
        relief *= .25
    elif name == "rubber":
        rough = 202
        metallic.fill(0)
        relief += powder*.093 + scour*.081
        cavity += np.clip(-1.4-grain, 0, 1)*.21
    elif name in ("gun", "steel", "bronze", "well"):
        # Brushed metal is visible along the lands, oxide follows the pockets.
        metallic.fill(224 if name != "well" else 91)
        relief += .053*scour + .038*broad
        wear = np.clip(.41*scour-.32*broad-.51,0,1)
        metallic -= 34*dirt
        cavity += .19*dirt
    else:
        # Coating breaks at contact edges in two steps, enamel then primer.
        # IFF remains dielectric and never assigns bare metal the team's tint.
        metallic.fill(9)
        chipped = np.exp(-np.maximum(edge,0)/14) * (.86+.23*powder+.215*grain)
        wear = np.clip(2.28*(chipped-.41),0,1)
        if name != "iff":
            exposed = np.clip(4.82*(chipped-.793),0,1)
        metallic += 213*exposed
        relief += .039*powder-.166*wear-.11*exposed
        if name in ("vent","inset","mark"):
            groove = np.exp(-((edge-16)/3.6)**2)
            cavity += groove*.62
            relief -= groove*2.73
        if name == "vent":
            fins = np.maximum(np.cos(y*np.pi/16),0)**4
            relief -= 1.96*fins
            cavity += fins*.53
        if name == "mark":
            # Non-emissive paired service slashes in the plate coordinates.
            stamp = ((np.abs(x-y*.35-103)<21)|(np.abs(x-y*.35-171)<21)) & (abs(y-256)<127)
            wear = np.maximum(wear, .85*stamp)

    runoff = np.clip(field((31.,2.17))-1.21, 0, 1)*dirt
    dirt = np.clip(dirt+.238*runoff,0,1)
    cavity = np.clip(cavity+.18*dirt,0,.88)
    tone = 1+.024*grain+.041*broad+.018*powder-.224*dirt-.24*cavity
    color = tone[...,None]*np.asarray(rgb, np.float32)
    color += dirt[...,None]*np.array([8,4,0], np.float32)
    color += wear[...,None]*np.array([21,16,10], np.float32)
    color += exposed[...,None]*(np.array([148,149,145])-color)
    r = rough+13*powder+7*grain+27*dirt-38*wear-25*exposed
    orm = np.stack([255*(1-cavity),np.clip(r,28,248),metallic], 2)
    dy, dx = np.gradient(relief)
    normal = np.stack([-dx,dy,np.ones_like(x)], 2)
    normal /= np.linalg.norm(normal,axis=2,keepdims=True)
    return tuple(np.clip(a+.5,0,255).astype("u1") for a in (color, (normal+1)*127.5, orm))


def surfaces(key):
    side = TILE*4
    maps = {k:np.empty((side,side,3),"u1") for k in ("albedo","normal","orm")}
    glow = np.zeros((256,256,3),"u1")
    for i, name in enumerate(FINISH):
        row, col = divmod(i,4)
        area = np.s_[row*TILE:(row+1)*TILE,col*TILE:(col+1)*TILE]
        for channel, pixels in zip(maps.values(), tile(key,name), strict=True):
            channel[area] = pixels
        if not row:
            glow[:64,col*64:(col+1)*64] = LIGHT[i]
    maps["emissive"] = glow
    return maps
