"""V7 surface resolve. Work on 2x Cycles samples before filtering any channel."""
from pathlib import Path
import numpy as np
from PIL import Image
from scipy import ndimage as nd

from aaa_materials import PAINT, RUBBER, STEEL
from aaa_uv import dilate, island_ids, raster


def bell(x, center, width):
    return np.exp(-.5*((x-center)/width)**2)


def down(field, size):
    return np.asarray(Image.fromarray(field.astype(np.float32)).resize(
        (size,size),Image.Resampling.LANCZOS))


def down_box(field, size):
    """Average disjoint 2x2 footprints without negative filter weights."""
    a = np.asarray(field, dtype=np.float32)
    if a.shape != (2*size, 2*size):
        raise ValueError("Expected a square 2x data channel")
    return a.reshape(size, 2, size, 2).mean((1, 3))


def fittings(plate):
    """Inset gasket, bevel, and recessed fasteners on broad hard plates."""
    ids, count = nd.label(plate)
    d = nd.gaussian_filter(nd.distance_transform_edt(plate).astype('f'),1.25)
    radii = nd.maximum(d,ids,np.arange(count+1))
    wide = (radii[ids] > 28) & plate
    seal = bell(d,6.8,1.12)*wide
    lip = bell(d,9.3,1.04)*wide
    y,x = np.mgrid[-9:10,-9:10]
    r = np.hypot(y,x)
    socket = bell(r,5.1,1.1)+.72*bell(r,0,1.6)
    head = bell(r,2.95,1.1)
    for i,sl in enumerate(nd.find_objects(ids),1):
        if radii[i] < 44:
            continue
        yy,xx = np.where((ids[sl]==i)&(d[sl]>19))
        targets = []
        for a,b in [(1,1),(-1,1),(1,-1),(-1,-1)]:
            k = np.argmax(a*xx+b*yy)
            v,u = yy[k]+sl[0].start,xx[k]+sl[1].start
            if any(np.hypot(v-h,u-w)<65 for h,w in targets):
                continue
            if not (9 <= v < plate.shape[0]-9 and 9 <= u < plate.shape[1]-9):
                continue
            targets.append((v,u))
            patch = np.s_[v-9:v+10,u-9:u+10]
            seal[patch] += socket
            lip[patch] += head
    return seal,lip


def positions(owner, uv, xyz):
    """Interpolate world space in chunks, so weather follows real height and station."""
    inv = np.linalg.pinv(uv[:,1:]-uv[:,:1])
    out = np.zeros((*owner.shape,3),np.float32)
    for start in range(0,len(owner),64):
        y,x = np.nonzero(owner[start:start+64])
        y += start
        f = owner[y,x]-1
        v = (np.stack((x,y),1)+.5)/len(owner)-uv[f,0]
        w = np.einsum("ij,ijk->ik",v,inv[f])
        out[y,x] = np.einsum("ij,ijk->ik",np.c_[1-w.sum(1),w],xyz[f])
    return out


def resolve(folder, size=2048, emission=256):
    work = Path(folder)/"samples"
    with np.load(work/"surface.npz") as data:
        uv, xyz, names, colors = (data[k] for k in ("uv","xyz","materials","colors"))
    def read(name, mode):
        with Image.open(work/(name+".png")) as im:
            if im.size != (size*2,size*2):
                raise ValueError("Expected 2x bake")
            return np.array(im.convert(mode),dtype='f')/255
    owner = raster(uv,2*size,owners=True)
    mask = owner>0
    def select(group):
        return np.r_[False,np.isin(names,list(group))][owner]
    plate = select(PAINT)
    steel = select(STEEL)
    rubber = select(RUBBER)
    liquid = select({"carapace_silver","carapace_slate","smoked_titanium"})
    carbon = select({"obsidian","satin_graphite","titanium","black_oxide"})
    seal,lip = fittings(plate)
    p = positions(owner,uv,xyz)
    x,y,z = p.transpose(2,0,1)
    rng = np.random.default_rng(705)
    grain = nd.gaussian_filter(rng.standard_normal(mask.shape,dtype='f'),.82)
    # Dust stays on skirts and treads. Flow bands follow the hull axes.
    earth = .32 if "armor_primary" in names else .16
    streak = .5+.26*np.sin(78*y+2.1*x)+.24*np.sin(36*y-3.4*x+z)
    dust = np.clip((.97-z)*1.45,0,1)*earth*(.42+.68*streak+.26*grain)
    rear = np.clip((-x-1.42)*1.45,0,1)*np.clip(2.4-z,0,1)
    soot = rear*(.06+.20*streak)
    oil = rear*np.clip((streak-.7)*3,0,1)*steel
    heat = np.clip((x-2.67)*1.7,0,1)*select({"brushed_gunmetal","machinery"})
    ao,rough,metal = (read(k,"L") for k in ("ao","rough","metal"))
    # Convexity / exposure is baked by Cycles, not inferred from UV borders.
    chip = np.clip((metal-.40)*2.1,0,1)*plate
    rough[rubber] = .84+.055*grain[rubber]
    metal[rubber] = 0
    rgb = read("albedo","RGB")
    normal = read("normal","RGB")*2-1
    if liquid.any():
        # Follow the existing etched joints across the curved shell, never the
        # borders of the unwrap. Keep the broad highlight of brushed titanium.
        luma = rgb.mean(2)
        engraving = np.clip((nd.gaussian_filter(luma,3)-luma-.025)*5,0,1)*liquid
        seal += .70*engraving
        lip += .25*np.maximum(0,nd.gaussian_filter(engraving,2)-engraving)*liquid
    # Narrow edge response registered to the same gasket in all channels.
    dy,dx = np.gradient(-1.36*seal+.47*lip)
    scale = 1.02+.27*plate+.36*liquid-.32*steel
    normal[:,:,0] = normal[:,:,0]*scale-dx
    normal[:,:,1] = normal[:,:,1]*scale+dy
    normal[:,:,2] = np.maximum(.38,normal[:,:,2])
    normal /= np.linalg.norm(normal,axis=2,keepdims=True)
    peel = grain*(.033*plate+.012*liquid)
    brush = steel*np.sin(213*x+1.8*np.sin(12*y)+grain)
    rough += peel+.037*brush+.12*seal-.10*lip-.16*oil+.15*dust+.19*soot
    metal *= (1-.84*dust-.66*soot-.22*seal)
    metal += .19*lip
    ao = .45*ao+.55*nd.gaussian_filter(ao,1.25)
    ao = np.clip((.113+.887*ao**.8)*(1-.54*seal),.113,1.)
    for c in range(3):
        value = rgb[:,:,c]
        value += np.clip(.31*(value-nd.gaussian_filter(value,1.25)),-.035,.035)
        value *= 1-.38*seal+.075*lip+.018*grain*plate+.026*brush-soot-.14*oil
        value += .035*lip+.052*chip
        value *= 1+heat*(-.19,-.10,.15)[c]
        value += carbon*(.038,.042,.049)[c]*(1-.6*seal)
        value += dust*((.54,.425,.30)[c]-value)
    # Extend nearest samples before filtering so clear pixels do not darken rims.
    # A second Voronoi pass at target resolution supplies the mip guard.
    nearest = nd.distance_transform_edt(~mask,return_distances=False,return_indices=True)
    def reduce_data(a):
        return down_box(a[tuple(nearest)],size)
    n = np.stack([reduce_data(c) for c in normal.transpose(2,0,1)],2)
    length = np.maximum(.001,np.linalg.norm(n,axis=2))
    n /= length[:,:,None]
    # GGX alpha = perceptual roughness squared. Add unresolved normal variance.
    r = (np.clip(reduce_data(rough**4),0,1)+.35*np.maximum(0,1-length))**.25
    orm = np.stack([np.maximum(.113,reduce_data(ao)),np.clip(r,.10,.95),np.clip(reduce_data(metal),0,1)],2)
    def srgb(c):
        linear = np.where(c<=.04045,c/12.92,((np.maximum(c,0)+.055)/1.055)**2.4)
        l = np.maximum(0,down(linear[tuple(nearest)],size))
        return np.where(l<=.0031308,12.92*l,1.055*l**(1/2.4)-.055)
    albedo = np.stack([srgb(c) for c in rgb.transpose(2,0,1)],2)
    def encode(a):
        return np.uint8(np.clip(a*255+.5,0,255))
    maps = dict(albedo=encode(albedo),normal=encode(.5+.5*n),orm=encode(orm))
    ids = island_ids(raster(uv,size)[0]>0)
    dilate(ids,maps,32)
    for key,base,dark in (("normal",(128,128,255),(128,128,255)),
                          ("albedo",(8,15,26),(44,46,49)),("orm",(255,31,13),(42,156,165))):
        maps[key][:size//8] = base
        maps[key][int(.19*size):int(.209*size)] = dark
    maps["emissive"] = glow = np.zeros((emission,emission,3),np.uint8)
    for slot,color in enumerate(colors):
        glow[:emission//8,slot*emission//8:(slot+1)*emission//8] = color
    paths = {}
    for key,array in maps.items():
        paths[key] = Path(folder)/(key+".png")
        Image.fromarray(array).save(paths[key])
    return paths
