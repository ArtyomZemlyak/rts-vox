"""Macro surface resolve. Work on 2x Cycles samples before filtering any channel."""
from pathlib import Path
import numpy as np
from PIL import Image
from scipy import ndimage as nd

from aaa_materials import PAINT, RUBBER, STEEL
from aaa_uv import dilate, island_ids, raster


def down(field, size):
    return np.asarray(Image.fromarray(field.astype(np.float32)).resize(
        (size,size),Image.Resampling.LANCZOS))


def down_box(field, size):
    """Average disjoint 2x2 footprints without negative filter weights."""
    a = np.asarray(field, dtype=np.float32)
    if a.shape != (2*size, 2*size):
        raise ValueError("Expected a square 2x data channel")
    return a.reshape(size, 2, size, 2).mean((1, 3))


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


def _enforce_bc7_block_purity(ids, padded_ids, maps, strip_row):
    """Keep 4x4 BC7 blocks free of cross-island Voronoi padding & gutter seams."""
    size = len(ids)
    if size < 64 or size % 4 != 0:
        return
    bh = size // 4
    b_live = ids.reshape(bh, 4, bh, 4)
    b_max = b_live.max((1, 3))
    b_min = np.where(b_live > 0, b_live, b_max[:, None, :, None] + 1).min((1, 3))
    pure_blk = (b_max > 0) & (b_max == b_min)
    b_pad = padded_ids.reshape(bh, 4, bh, 4)
    contaminated = pure_blk[:, None, :, None] & (b_live == 0) & (b_pad != b_max[:, None, :, None])
    contam_2d = contaminated.reshape(size, size)
    contam_2d[:strip_row] = False
    if contam_2d.any():
        by_idx, bx_idx = np.nonzero(pure_blk & contaminated.any((1, 3)))
        for by, bx in zip(by_idx, bx_idx):
            y0, x0 = int(by) * 4, int(bx) * 4
            if y0 < strip_row:
                continue
            sub_live = ids[y0:y0+4, x0:x0+4] > 0
            sub_fix = contam_2d[y0:y0+4, x0:x0+4]
            if not sub_fix.any() or not sub_live.any():
                continue
            ly, lx = np.nonzero(sub_live)
            fy, fx = np.nonzero(sub_fix)
            d2 = (fy[:, None] - ly[None, :])**2 + (fx[:, None] - lx[None, :])**2
            pick = np.argmin(d2, axis=1)
            sy_p, sx_p = y0 + ly[pick], x0 + lx[pick]
            ty_p, tx_p = y0 + fy, x0 + fx
            for arr in maps.values():
                arr[ty_p, tx_p] = arr[sy_p, sx_p]

    # Snap empty-gutter (b_max == 0) Voronoi boundaries to 4x4 BC7 block edges so
    # no unoccupied gutter block straddles a 2- or 3-island Voronoi junction.
    b_pad_max = b_pad.max((1, 3))
    b_pad_min = np.where(b_pad > 0, b_pad, b_pad_max[:, None, :, None] + 1).min((1, 3))
    mixed_gutter = (b_max == 0) & (b_pad_max > 0) & (b_pad_max != b_pad_min)
    gy_idx, gx_idx = np.nonzero(mixed_gutter)
    for by, bx in zip(gy_idx, gx_idx):
        y0, x0 = int(by) * 4, int(bx) * 4
        if y0 < strip_row:
            continue
        sub_pad = padded_ids[y0:y0+4, x0:x0+4]
        nz = sub_pad[sub_pad > 0]
        if nz.size <= 1:
            continue
        vals, counts = np.unique(nz, return_counts=True)
        if vals.size <= 1:
            continue
        dom = int(vals[int(np.argmax(counts))])
        sub_keep = sub_pad == dom
        sub_fix = ~sub_keep
        if not sub_fix.any() or not sub_keep.any():
            continue
        ly, lx = np.nonzero(sub_keep)
        fy, fx = np.nonzero(sub_fix)
        d2 = (fy[:, None] - ly[None, :])**2 + (fx[:, None] - lx[None, :])**2
        pick = np.argmin(d2, axis=1)
        sy_p, sx_p = y0 + ly[pick], x0 + lx[pick]
        ty_p, tx_p = y0 + fy, x0 + fx
        for arr in maps.values():
            arr[ty_p, tx_p] = arr[sy_p, sx_p]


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
    name_set = set(names.tolist())
    def select(group):
        return np.r_[False,np.isin(names,list(group))][owner]
    plate = select(PAINT)
    steel = select(STEEL)
    rubber = select(RUBBER)
    liquid = select({"carapace_silver","carapace_slate","smoked_titanium"})
    carbon = select({"obsidian","satin_graphite","titanium","black_oxide"})
    p = positions(owner,uv,xyz)
    x,y,z = p.transpose(2,0,1)
    rng = np.random.default_rng(705)
    grain = nd.gaussian_filter(rng.standard_normal(mask.shape,dtype='f'),.82)

    # Normalize weather stations to each vehicle's actual 3D physical envelope.
    x_lo, x_hi = float(xyz[:,:,0].min()), float(xyz[:,:,0].max())
    z_lo, z_hi = float(xyz[:,:,2].min()), float(xyz[:,:,2].max())
    span_x = max(1.0, x_hi - x_lo)
    span_z = max(0.5, z_hi - z_lo)

    if {"sand", "khaki"} & name_set:
        earth = .26  # Desert Aegis-Vortex
    elif "armor_primary" in name_set:
        earth = .28  # Heavy tracked Behemoth
    elif "carapace_silver" in name_set:
        earth = .11  # Elevated mag-lev Nimbus
    else:
        earth = .16  # Stealth tracked Eclipse

    streak = .5+.26*np.sin(24*y+1.4*x)+.24*np.sin(13*y-2.1*x+z)
    z_skirt = z_lo + .30*span_z
    dust = np.clip((z_skirt-z)/(.22*span_z),0,1)*earth*(.42+.62*streak+.24*grain)
    rear = (np.clip(((x_lo+.22*span_x)-x)/(.16*span_x),0,1)
            * np.clip(((z_lo+.68*span_z)-z)/(.22*span_z),0,1))
    soot = rear*(.06+.20*streak)
    oil = rear*np.clip((streak-.7)*3,0,1)*steel
    muzzle_metals = select({"brushed_gunmetal","machinery","gun","gunmetal",
                            "steel","steel_machined","carapace_slate"})
    heat = (np.clip((x-(x_hi-.16*span_x))/(.13*span_x),0,1)
            * np.clip((z-(z_lo+.44*span_z))/(.08*span_z),0,1) * muzzle_metals)

    ao,rough,metal = (read(k,"L") for k in ("ao","rough","metal"))
    # Convexity / exposure is baked by Cycles, not inferred from UV borders.
    chip = np.clip((metal-.40)*2.1,0,1)*plate
    rough[rubber] = .84+.055*grain[rubber]
    metal[rubber] = 0
    rgb = read("albedo","RGB")
    normal = read("normal","RGB")*2-1
    # No relief from stamps or UV borders. Keep the Cycles tangent frame.
    normal[:,:,2] = np.maximum(.38,normal[:,:,2])
    normal /= np.linalg.norm(normal,axis=2,keepdims=True)
    peel = grain*(.028*plate+.010*liquid)
    # Non-periodic anisotropic machined-steel micro-sheen (eliminates 29.5 mm sin(213*x) zebra bands).
    raw_mill = rng.standard_normal(mask.shape, dtype="f")
    mill = nd.gaussian_filter(raw_mill, (.65, 2.8)) - nd.gaussian_filter(raw_mill, 4.2)
    mill_std = float(mill[mask].std()) if mask.any() else 1.0
    brush = steel * np.clip(mill / max(1e-5, mill_std) * .42, -1.1, 1.1)

    rough += peel+.016*brush-.16*oil+.15*dust+.19*soot
    metal *= (1-.84*dust-.66*soot)
    ao = .45*ao+.55*nd.gaussian_filter(ao,1.25)
    ao = np.clip((.113+.887*ao**.8),.113,1.)
    for c in range(3):
        value = rgb[:,:,c]
        value += np.clip(.31*(value-nd.gaussian_filter(value,1.25)),-.035,.035)
        value *= 1+.018*grain*plate+.011*brush-soot-.14*oil
        value += .052*chip
        value *= 1+heat*(-.19,-.10,.15)[c]
        value += carbon*(.038,.042,.049)[c]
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
    return publish_maps(folder, maps, uv, size, emission, colors)


def publish_maps(folder, maps, uv, size, emission, colors, *, prefilter=None):
    """Shared V8/V9 guard bands, BC block isolation and optical palette."""
    ids = island_ids(raster(uv,size)[0]>0)
    strip_row = int(.206*size)
    padded_ids = dilate(ids,maps,36,strip=strip_row)
    _enforce_bc7_block_purity(ids,padded_ids,maps,strip_row)
    if prefilter:
        prefilter(maps,ids)
    for key,base,dark in (("normal",(128,128,255),(128,128,255)),
                          ("albedo",(8,15,26),(44,46,49)),("orm",(255,31,13),(42,156,165))):
        maps[key][:size//8] = base
        maps[key][int(.188*size):int(.204*size)] = dark
    maps["emissive"] = glow = np.zeros((emission,emission,3),np.uint8)
    for slot,color in enumerate(colors):
        glow[:emission//8,slot*emission//8:(slot+1)*emission//8] = color
    paths = {}
    for key,array in maps.items():
        paths[key] = Path(folder)/(key+".png")
        Image.fromarray(array).save(paths[key])
    return paths
