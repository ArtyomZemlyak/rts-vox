"""Phase 6 material library. Registered colour, tangent relief, ORM and emission."""
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont
from scipy.ndimage import gaussian_filter

LIBRARY = Path("C:/Users/artyo/.gemini/antigravity/brain/ed0dd395-b016-43b4-a5a8-53bd835f355f")
# sRGB, roughness, metallic. The first row is reserved for self-lit optics.
FINISH = {
    "blue": (21,120,166,55,112), "ice": (85,211,243,48,91),
    "hot": (238,82,18,59,96), "red": (150,24,14,55,92),
    "well": (21,26,32,158,91), "gun": (61,67,72,113,184),
    "steel": (143,151,154,91,209), "rubber": (32,33,32,198,12),
    "plate": (109,111,85,138,122), "slab": (150,143,113,137,123),
    "dark": (74,78,66,156,109), "bronze": (186,121,54,112,171),
    "iff": (217,215,193,124,70), "inset": (85,91,88,133,145),
    "vent": (43,49,53,156,122), "mark": (88,92,76,151,87),
}
LIGHT = [(4,143,210),(67,222,250),(246,124,23),(230,26,8)]
TILE = 512


def uv_tile(mat, coords):
    i = list(FINISH).index(mat)
    return (np.asarray(coords)*.84+.08+[i%4,i//4])*.25


def source(path, n, index):
    with Image.open(path) as im:
        w, h = im.size
        x, y = index%n, index//n
        box = (int((x+.035)*w/n), int((y+.035)*h/n),
               int((x+.965)*w/n), int((y+.965)*h/n))
        return np.asarray(im.crop(box).convert("L").resize((TILE,TILE),Image.Resampling.LANCZOS),"f")/255


def materials(kind, library=LIBRARY, *, finish=None, code=None, seed=None, trim=None):
    colors = FINISH.copy()
    if finish is not None:
        colors.update(finish)
    elif kind == "EidolonTank":
        colors.update(plate=(133,147,169,78,206), slab=(170,178,192,89,201),
                      dark=(74,85,111,86,202), inset=(95,111,139,92,195))
    elif kind == "Artillery":
        colors.update(plate=(126,111,93,154,123), slab=(174,150,112,149,110),
                      dark=(78,75,68,155,132))
    elif kind == "Base":
        colors.update(plate=(150,155,155,140,111), slab=(155,150,137,199,22),
                      dark=(69,82,93,125,155))
    coat = [source(library/"armor_coating_swatch_grid_1797893709319.jpg",2,i) for i in range(4)]
    grime = [source(library/"weathering_opacity_masks_3x3_1797893723399.jpg",3,i) for i in (3,6,7,8)]
    relief = library/"pbr_heightmap_spritesheet_3x3_v3_1797893785011.jpg"
    bolt, vents = [source(relief,3,i) for i in (2,6)]
    maps = {k:np.empty((2048,2048,3),"u1") for k in ("albedo","normal","orm")}
    glow = np.zeros((256,256,3),"u1")
    rng = np.random.default_rng(seed if seed is not None else 600+list(("Tank","Base","Artillery","EidolonTank")).index(kind))
    y,x = np.indices((TILE,TILE),dtype="f")
    rim = np.minimum.reduce([x-43,y-43,468-x,468-y])
    for i,(name,(*rgb,r,m)) in enumerate(colors.items()):
        row,col = divmod(i,4)
        section = np.s_[row*TILE:(row+1)*TILE,col*TILE:(col+1)*TILE]
        if i < 4:
            glow[:64,64*i:64*(i+1)] = LIGHT[i]
        swatch = coat[3 if name=="steel" or kind=="EidolonTank" else (2,1,0,3)[col]]
        dust = np.rot90(grime[i%4],i//4)
        grain = rng.standard_normal(x.shape,dtype="f")
        variation = 180*(swatch-swatch.mean())+grain*3-32*dust
        wear = np.zeros_like(x)
        h = grain*.085+variation*.013
        if name in ("inset","mark","vent"):
            # Recessed gasket, narrow abraded raised lip and four countersunk fasteners.
            h += 1.7*np.tanh((rim-10)/2)-2.4*np.exp(-((rim-14)/2)**2)
            wear += np.exp(-((rim-19)/2.3)**2)
            for a in (74,437):
                for b in (74,437):
                    stamp = np.asarray(Image.fromarray(bolt).resize((48,48)))
                    h[a-24:a+24,b-24:b+24] += (stamp-.5)*8
            if name=="vent":
                h += (vents-.5)*9
                variation += (vents-.5)*145
            if name=="mark":
                label = Image.new("L",(512,512))
                draw = ImageDraw.Draw(label)
                font = ImageFont.truetype("C:/Windows/Fonts/arialbd.ttf",146)
                draw.text((256,237),code or dict(Tank="07",Artillery="36",Base="01",EidolonTank="H")[kind],
                          fill=255,anchor="mm",font=font)
                for j in range(5):
                    draw.rectangle((148+j*45,338,176+j*45,350),fill=240)
                wear += np.asarray(label,"f")/255
        if trim is not None and name in ("inset","gun","bronze"):
            strip = trim[name]
            variation += (strip-strip.mean())*65
            h += (strip-strip.mean())*2.7
        if kind=="EidolonTank" or i < 4:
            variation *= .46
            h *= .54
        patina = (wear*np.clip(1-grain*.19-dust,0,1))[...,None]
        color = np.asarray(rgb)+(variation[...,None])
        color += (np.array([215,210,191])-color)*patina
        dy,dx = np.gradient(gaussian_filter(h,.65))
        n = np.stack((-dx,dy,np.ones_like(h)),2)
        n /= np.linalg.norm(n,axis=2,keepdims=True)
        ao = np.clip(239-30*dust+31*(h-gaussian_filter(h,4)),62,255)
        orm = np.stack((ao,r+grain*5-variation*.48+19*dust,m+variation*.4-21*dust),2)
        for key,data in zip(maps,(color,(n+1)*127.5,orm)):
            maps[key][section] = np.clip(data+.5,0,255)
    maps["emissive"] = glow
    return maps
