"""Bespoke exterior coats, in Blender body metres. Sample before atlas reduction."""
import json
from pathlib import Path
import re

import numpy as np
from PIL import Image, ImageDraw
from scipy import ndimage as nd
from scipy.spatial import cKDTree

from aaa_materials import PAINT, STEEL, RUBBER
from aaa_surface import publish_maps
from aaa_uv import raster

# Reviewed interiors in normalized, upper-left image coordinates. No baked legends.
CROPS = dict(eclipse=(.59,.18,.72,.28), aegis=(.38,.10,.55,.215),
             behemoth=(.11,.26,.29,.41), nimbus=(.48,.105,.532,.145))
FINISH_CROPS = ((.18,.23,.42,.45), (.50,.55,.78,.79), (.48,.02,.66,.16))
SILVER = {"carapace_silver", "carapace_slate", "smoked_titanium"}
GLYPHS = {
    "0": "10 40 51 56 47 17 06 01 10", "1": "02 20 27|07 47",
    "4": "40 05 55|40 47", "7": "00 50 17", "A": "07 01 10 40 51 57|04 54",
    "V": "00 04 27 54 50", "E": "50 00 07 57|03 43", "N": "07 00 57 50", "-": "03 43",
}


def stencil(text):
    canvas = Image.new("L", (len(text)*80, 96))
    pen = ImageDraw.Draw(canvas)
    for i, char in enumerate(text):
        for stroke in GLYPHS[char].split("|"):
            pen.line([(80*i+14+10*int(p[0]), 12+10*int(p[1])) for p in stroke.split()],
                     fill=255, width=12, joint="curve")
    return nd.gaussian_filter(np.asarray(canvas, dtype="f")/255, 1.5)


def sat(x):
    return np.clip(x, 0, 1)


def lookup(a, u, v):
    return nd.map_coordinates(a, (v*(len(a)-1), u*(a.shape[1]-1)), order=1, mode="constant")


def window_relief(a, raised=False):
    """Remove illustrated weld shadows, then bring height and slope to zero at the border."""
    def taper(n):
        t = np.linspace(0, 1, n, dtype="f")
        return .5-.5*np.cos(np.pi*sat(np.minimum(t, 1-t)/.06))
    h = nd.gaussian_filter(np.maximum(a, 0) if raised else a, .9)
    return h*taper(len(a))[:, None]*taper(a.shape[1])


def brushed_fields(seed):
    """Periodic cutting marks. The two passes have different pitches and run lengths."""
    rng = np.random.default_rng(seed)
    def grain(sigma):
        f = nd.gaussian_filter(rng.standard_normal((192,192), dtype="f"), sigma, mode="wrap")
        return np.clip(f / f.std(), -3, 3)
    return grain((1.35, 18)), grain((.78, 5)), grain((1.25, 1.25)), grain((2.3, 10))


def metric(tile, u, v):
    return nd.map_coordinates(tile, (v*len(tile), u*len(tile)), order=1, mode="grid-wrap")


def fields(root, recipe):
    def read(name, pigment=False):
        with Image.open(root/(name+".jpg")) as im:
            if not pigment:
                return np.array(im.convert("L"), dtype="f")/255
            c = np.array(im.convert("RGB"), dtype="f")/255
            return np.where(c < .04045, c/12.92, ((c+.055)/1.055)**2.4) @ np.float32([.2126,.7152,.0722])

    def crop(a, box):
        x,y,r,b = np.rint(np.array(box)*len(a)).astype(int)
        return a[y:b,x:r]

    def texture(a):
        y,x = np.indices(a.shape, dtype="f")
        plane = np.stack((x.ravel(),y.ravel(),np.ones(a.size,dtype="f")), 1)
        flat = a.ravel() - plane @ np.linalg.lstsq(plane,a.ravel(),rcond=None)[0]
        f = flat.reshape(a.shape)
        f -= nd.gaussian_filter(f, 3.2)
        return np.clip(f/max(f.std(),1e-6), -2.6, 2.6)

    def cells(a, n):
        return [crop(a, ((i%n+.015)/n,(i//n+.015)/n,(i%n+.985)/n,(i//n+.985)/n))
                for i in range(n*n)]

    q = recipe["quadrant"]
    clean = cells(read("07_clean_finish_fields",True),2)[q]
    dye = crop(read(recipe["pigment"]+"_albedo",True),CROPS[recipe["pigment"]])
    breakup = read("roughness_breakup")
    relief = cells(read("09_mechanical_relief"),3)
    relief = [window_relief(a-np.median(a[:6,:6]), i < 2) for i,a in enumerate(relief)]
    # The score pair is a pit, independent of the illustrated bevel's bright side.
    score = crop(read("armor_height"),(.56,.115,.645,.19))
    relief.append(window_relief(-sat((np.median(score)-score)*2)))
    return dict(clean=texture(np.log2(clean+.004)), dye=texture(np.log2(dye+.004)),
                grain=brushed_fields(recipe["seed"]), breakup=[texture(crop(breakup,b)) for b in FINISH_CROPS],
                deposits=cells(read("08_deposit_masks"),3), relief=relief,
                serial=stencil(recipe["serial"]) if recipe["serial"] else None)


def edges(xyz, normals, panel):
    """Signed manifold dihedral for each edge opposite a triangle corner."""
    a,b = np.roll(xyz,-1,1), np.roll(xyz,1,1)
    span = np.maximum(1e-9, np.linalg.norm(a-b,axis=2))
    altitude = np.linalg.norm(np.cross(a-xyz,b-xyz),axis=2)/span
    vertices = np.unique(xyz.reshape(-1,3), axis=0, return_inverse=True)[1].reshape(-1,3)
    ends = np.stack((np.roll(vertices,1,1),np.roll(vertices,-1,1)),2)
    keys = np.c_[np.repeat(panel,3),np.sort(ends.reshape(-1,2),1)]
    _, count = np.unique(keys, axis=0, return_counts=True)
    order = np.lexsort(keys.T[::-1])
    i = np.cumsum(count)[count==2]
    l,r = order[i-2],order[i-1]
    strength = np.zeros(3*len(xyz), dtype="f")
    dot = (normals[l//3]*normals[r//3]).sum(1)
    sign = np.sign(((xyz[l//3,l%3]-xyz[r//3,r%3])*normals[l//3]).sum(1))
    strength[l] = strength[r] = sign*sat((np.arccos(np.clip(dot,-1,1))-.14)/.70)
    return altitude, strength.reshape(-1,3)


def runoff(p, n, origin):
    """Transport a drop along the tangent projection of gravity, with a receiver depth gate."""
    g = np.float32([0,0,-1])
    down = g+n*n[:,2:3]
    slope = np.linalg.norm(down,axis=1)
    down /= np.maximum(.001,slope[:,None])
    delta = p-origin
    along = (delta*down).sum(1)
    across = (delta*np.cross(n,down)).sum(1)
    return .5+across/.16, along/.39, sat((slope-.16)*5)*sat(1-abs((delta*n).sum(1))/.095)


def prepare(rows, recipe, xyz, panel, names, normals):
    lo,hi = (np.float32([r[k] for r in rows]) for k in ("lo","hi"))
    center = (lo+hi)*.5
    scale = np.maximum(.025,hi-lo)
    frame = np.array([r["frame"]=="turret" for r in rows])
    sources = {}
    for kind,pattern in (("drip","fastener|stud|lock_head|bolt|hinge|hatch"),
                         ("plume","exhaust|outlet|cooler|gill"), ("oil","_race|bearing|collar|hatch|seal"),
                         ("bolt", "fastener|stud|lock_head|hatch_lock|flush_head")):
        for turret in (False,True):
            ids = [i for i,r in enumerate(rows) if frame[i]==turret and re.search(pattern,r["name"])]
            if ids:
                pos = center[ids].copy()
                if kind=="drip":
                    pos[:,2] = lo[ids,2]
                sources[kind,turret] = cKDTree(pos)
    area = np.linalg.norm(np.cross(xyz[:,1]-xyz[:,0],xyz[:,2]-xyz[:,0]),axis=1)*.5
    plate = np.isin(names,list(PAINT|SILVER))
    score = np.bincount(panel, area*plate*np.maximum(0,normals[:,2]), minlength=len(rows))
    options = [i for i,r in enumerate(rows) if score[i]>.035 and re.search(recipe["vehicle_panel"],r["name"])]
    if not options:
        raise ValueError("No suitable stencil receiver")
    q = recipe["quadrant"]
    def rank(i):
        x,y,z = center[i]
        bonus = (y<0, x<-1, x>0 and y>0, "cowl" in rows[i]["name"])[q]
        return score[i]*(1+5*bonus)
    options.sort(key=rank, reverse=True)
    if q==2:
        options.sort(key=lambda i: center[i,0], reverse=True)
        # The repaired cassette, impact warnings and service hatch belong to
        # three distinct pods, even when the geometric areas are identical.
        options = [next(i for i in options if pod in rows[i]["name"])
                   for pod in ("pod_fl_", "pod_fr_", "pod_rr_")]
    return center,scale,frame,sources,options


def fit_box(mask, pitch, aspect, limit):
    """Fit the entire printed rectangle on exposed paint, clear of cuts and hardware."""
    margin = .04 + pitch
    distance = nd.distance_transform_edt(np.pad(mask, 1))[1:-1,1:-1]*pitch
    inside = distance >= margin
    for width in np.arange(limit, .19, -.02):
        half = np.ceil(np.array([width/aspect, width])/(2*pitch)).astype(int)
        valid = nd.minimum_filter(inside, size=2*half+1, mode="constant")
        if valid.any():
            y,x = np.unravel_index(np.argmax(distance*valid), mask.shape)
            return np.array([x,y]), [float(width),float(width/aspect)]


def place_serial(recipe, xyz, panel, normals, options, center):
    from aaa_measure import front_faces
    pitch = .005
    origin = xyz[:,:,:2].min((0,1))
    xy = (xyz[:,:,:2]-origin)/pitch
    width,height = np.ceil(xy.max((0,1))).astype(int)
    pixels,faces,_ = front_faces(xy,xyz[:,:,2]+1,width,height)
    top = np.full(width*height,-1)
    top[pixels] = np.where(normals[faces,2]>.58,panel[faces],-1)
    top = top.reshape(height,width)
    q = recipe["quadrant"]
    candidates = []
    for i in options:
        if center[i,1] < 0:
            continue
        y,x = np.nonzero(top==i)
        if not len(x):
            continue
        offset = np.array([x.min(), y.min()])
        mask = top[y.min():y.max()+1,x.min():x.max()+1]==i
        fit = fit_box(mask,pitch,len(recipe["serial"])*.83,(.73,.72,.44)[q])
        if fit:
            pos,size = fit
            anchor = origin+(pos+offset+.5)*pitch
            candidates.append((size[0]+.025*anchor[0],i,anchor,size))
    if not candidates:
        raise ValueError("No unobstructed stencil rectangle with 40 mm clearance")
    _,i,anchor,size = max(candidates,key=lambda row:row[0])
    options.remove(i)
    options.insert(0,i)
    return anchor,size


def weather(p, n, frame, sources, sheets):
    rain,soot,oil,collar = np.zeros((4,len(p)),dtype="f")
    for (kind,turret),tree in sources.items():
        pick = np.flatnonzero(frame==turret)
        d,idx = tree.query(p[pick],distance_upper_bound={"bolt":.075,"oil":1.20}.get(kind,.55))
        valid = np.isfinite(d)
        i = pick[valid]
        if not len(i):
            continue
        origin = tree.data[idx[valid]].astype("f")
        x,y,z = (p[i]-origin).T
        if kind=="drip":
            u,v,gate = runoff(p[i],n[i],origin)
            rain[i] = gate*np.maximum(lookup(sheets[0],u,v),lookup(sheets[1],u+.08,v*1.22))
        elif kind=="bolt":
            depth = abs(((p[i]-origin)*n[i]).sum(1))
            radius = np.sqrt(np.maximum(0,d[valid]**2-depth**2))
            collar[i] = np.exp(-((radius-.029)/.015)**2)*sat(1-depth/.039)
        elif kind=="plume":
            # Aft emission along -X. Project the fan on the return behind the mouth.
            soot[i] = lookup(sheets[2],.14-x/.55,.91-(z+.16*abs(y))/.44)*sat(1-abs(y)/.31)
        else:
            oil[i] = lookup(sheets[5],.5+x/1.6,.5+y/1.6)*sat(1-abs(z)/.24)
    return rain,soot,oil,collar


def reduce_tile(values, count):
    """Average only samples belonging to the surface, before nearest-island padding."""
    h,w = values.shape[:2]
    return values.reshape(h//2,2,w//2,2,-1).sum((1,3))/count[:,:,None]


def condition_blocks(maps, ids):
    """Mode 6 shares indices. Low-pass only incompatible secondary gradients.

    On a material boundary preserve the dominant joint transition. Attenuate
    cross-axis sub-block variation, e.g. a tiny metal chip on a steep AO ramp.
    """
    from aaa_bc import bc7, decode, refine_bc7_blocks
    side = len(ids)//4
    occupied = ids.reshape(side,4,side,4).max((1,3))>0
    for key in ("orm","albedo"):
        blocks = maps[key].reshape(side,4,side,4,3).transpose(0,2,1,3,4)
        ranges = np.ptp(blocks,axis=(2,3))
        iy,ix = np.nonzero(occupied & ((ranges>48).sum(2)>=2))
        for start in range(0,len(ix),8192):
            y,x = iy[start:start+8192],ix[start:start+8192]
            a = blocks[y,x].reshape(-1,16,3).astype("f")
            delta = a-a.mean(1,keepdims=True)
            axis = np.linalg.eigh(delta.transpose(0,2,1)@delta)[1][:,:,-1:]
            residual = delta-(delta@axis)*axis.transpose(0,2,1)
            peak = abs(residual).max((1,2))
            a -= residual*sat(1-26/np.maximum(peak,1))[:,None,None]
            value = np.clip(np.rint(a),0,255).astype("u1")
            encoded = bc7(value)
            refine_bc7_blocks(value,encoded)
            if abs(decode(encoded,False).astype(int)-value).max()>64:
                raise ValueError(f"Unrepresentable {key} transition")
            blocks[y,x] = value.reshape(-1,4,4,3)


def balance(maps, samples, names, recipe, folder, surface, meta):
    """One finish-wide response curve. Meter it on the standard authoring view.

    No view term is stored on the model. The same transform covers every side.
    """
    from aaa_measure import visible
    from aaa_recipe import MODELS
    from vxm2_compile import load_glb_merged, model_scale
    spec = MODELS[surface["model"]]
    p,_,u,_,f,*_ = load_glb_merged(Path(folder)/spec.glb)
    physics = spec.physics
    scale,_ = model_scale(p.min(0),p.max(0),physics.length,physics.mm/1000,
                          physics.bearing[1],physics.scale=="authored_metres")
    side = len(maps["orm"])
    owner = raster(samples,side,owners=True)
    primary = np.r_[False,names==recipe["primary"]][owner]
    _,x,y = visible(p[f],u[f],scale,.49 if spec.id.endswith("t1") else .72,side)
    inside = nd.binary_erosion(primary,iterations=5)[y,x]
    R = maps["orm"][:,:,1]
    src = np.percentile(R[y[inside],x[inside]],[10,50,90])
    mid,span = recipe["roughness"],recipe["spread"]
    dst = 255*np.array([mid-span*.5,mid,mid+span*.5])
    if recipe["quadrant"]==3:
        dst = 255*np.array([.115,.175,.265])
    if np.min(np.diff(src))<4:
        raise ValueError("Flat primary finish")
    meta["roughness_curve"] = dict(input=src.tolist(),output=dst.tolist())
    lut = np.interp(np.arange(256),[0,*src,255],[26,*dst,245])
    R[primary] = np.rint(lut[R[primary]]).astype("u1")


def relief_normal(height, owner, pitch, normal):
    """Slopes in tangent +U/+V. Image rows point down. Never differentiate across a cut."""
    for axis,sign in ((1,-1),(0,1)):
        a,b = np.roll(height,1,axis),np.roll(height,-1,axis)
        same = (owner==np.roll(owner,1,axis)) & (owner==np.roll(owner,-1,axis))
        slope = (b-a)*sign*.5/np.maximum(pitch[:,:,1-axis],.0004)
        normal[:,:,1-axis] += np.where(same,np.clip(slope,-.42,.42),0)
    return normal/np.maximum(.001,np.linalg.norm(normal,axis=2,keepdims=True))


def hero_maps(folder, model, sheet):
    """Refinish the control in its registered UVs. Reuse its empty bottom 1/16 for trim."""
    from aaa_hero_mesh import TRIMS
    out = {}
    for key in ("albedo", "normal", "orm", "emissive"):
        with Image.open(folder/(key+".png")) as im:
            out[key] = np.array(im.convert("RGB"))
    albedo, orm, em = out["albedo"], out["orm"], out["emissive"]
    if model in ("behemoth", "eclipse_t1"):
        # The entire serial receiver is relaminated from its clean Cycles samples.
        serial = json.loads((folder/"story.json").read_text("utf8"))["serial"]
        plan = json.loads((folder/"surface-plan.json").read_text("utf8"))
        receiver = next(i for i, row in enumerate(plan) if row["id"] == serial)
        with np.load(folder/"samples/surface.npz") as samples:
            uv = samples["uv"][samples["panel"] == receiver]
        mask = nd.binary_dilation(raster(uv, 4096, owners=True) != 0, iterations=4)
        with Image.open(folder/"samples/albedo.png") as clean:
            base = np.asarray(clean.convert("RGB").resize((4096,4096), Image.Resampling.BOX))
        albedo[mask] = base[mask]
        orm[mask, 1] = 125
    for start in range(768, 3840, 256):
        block = albedo[start:start+256]
        surface = orm[start:start+256]
        level = (block.astype("f") @ np.float32([.265,.61,.125]))[..., None]
        if model == "nimbus":
            block[:] = np.clip(block*[.78,.84,.91],0,255)
        if model == "behemoth":
            block[:] = np.clip(.21*block+.79*level*[.88,.985,1.10],0,255)
            surface[...,1] = np.maximum(54,surface[...,1]*.92)
        if model == "aegis_vortex_t1":
            # Keep worn aluminium desaturated. Bias warm ochres toward olive drab.
            pigment = sat((block[..., :1].astype("f")-block[..., 2:])/35)
            block[:] = np.clip(.48*block + level*(.52 + pigment*[-.045,.025,-.105]),0,255)
        if model == "eclipse_t1":
            exposed = sat((surface[...,2].astype("f")-75)/105)
            surface[...,1] = np.maximum(45,surface[...,1]*(1-.27*exposed))
            block[:] = np.clip(.75*block+.25*level*[.86,.94,1.14],0,255)
    if model == "eclipse_t1":
        em[...,1:] = em[...,1:]//3
    # A single rectified 2K sheet feeds the baked VXM2 channels. Do not bind a
    # sixth texture or change the v2 4096/256/2048 profiles.
    sheet = sheet.resize((2048,2048),Image.Resampling.LANCZOS)
    colors = [(22,28,34),(68,80,93),(155,173,187),(184,193,201),(5,47,82),
              (15,91,117),(56,7,5),(85,108,124),(44,48,53),(95,111,125),
              (74,83,93),(166,158,121),(119,113,85),(52,56,66),(154,110,66),(110,119,123)]
    emission = {"blue":(0,115,234),"ice":(35,211,255),"hot":(201,9,2)}
    crops = {"bay":(2,1236,516,1631), "tread":(2,1742,272,1952),
             "hydraulic":(0,412,1024,815), "vent":(0,0,254,403)}
    for i, name in enumerate(TRIMS):
        rect = crops.get(name,(298,969,670,1135))
        lum = np.asarray(sheet.crop(rect).convert("L").resize((256,256)), "f")/255
        grain = lum-lum.mean()
        strength = 1.65 if name in crops else .42
        tone = np.float32(colors[i])*(1+strength*grain[...,None])
        if name == "iff":
            tone *= np.clip(.88+2.6*grain[...,None],.32,1.1)
        if name == "slab":
            tone *= 1+.17*np.exp(-np.abs(np.arange(256)[:,None,None]-21)/9)
        slot = np.s_[3840:, i*256:(i+1)*256]
        albedo[slot] = np.clip(tone,0,255)
        relief = nd.gaussian_filter(lum,.8)*strength
        dx, dy = nd.sobel(relief,axis=1), nd.sobel(relief,axis=0)
        n = np.stack((-dx,dy,np.ones_like(dx)),axis=-1)
        out["normal"][slot] = 127.5+127.5*n/np.linalg.norm(n,axis=-1,keepdims=True)
        orm[slot] = np.clip(np.stack((228+105*grain, (79 if name in ("steel","slab") else 132)-64*grain,
                                     np.full_like(grain, 64 if name in emission or name=="iff" else 198)),axis=-1),0,255)
        em[240:,16*i:16*(i+1)] = emission.get(name, (0,0,0))
    return out


def resolve(folder, size, emission, surface):
    work = Path(folder)/"samples"
    recipe = surface["finish"]
    q = recipe["quadrant"]
    fluid = q==3
    rows = json.loads((Path(folder)/"surface-plan.json").read_text(encoding="utf8"))
    data = fields(Path(surface["root"]),recipe)
    with np.load(work/"surface.npz") as samples:
        uv,xyz,names,normals,panel,colors = (samples[k] for k in
            ("uv","xyz","materials","normals","panel","colors"))
    if panel.min()<0 or panel.max()>=len(rows) or len({tuple(r["crop"]) for r in rows})!=len(rows):
        raise ValueError("Missing or repeated panel transform")
    center,scale,frame,sources,options = prepare(rows,recipe,xyz,panel,names,normals)
    attrs = np.float32([[*r["crop"],r["ev"],r["hue"],r["rough"],r["phase"]] for r in rows])
    altitude,curve = edges(xyz,normals,panel)
    inv = np.linalg.pinv(uv[:,1:]-uv[:,:1]).astype("f")
    pitch = np.linalg.norm(inv @ (xyz[:,1:]-xyz[:,:1]),axis=2)/(size*2)
    paint = np.isin(names,list(PAINT|SILVER))
    steel = np.isin(names,list(STEEL|{"titanium","tread_steel","graphite_mech","black_oxide"}))
    rubber = np.isin(names,list(RUBBER))
    primary = names==recipe["primary"]
    boxes = {}
    serial = None
    if recipe["serial"]:
        pos,extent = place_serial(recipe,xyz,panel,normals,options,center)
        serial = rows[options[0]]["id"]
        boxes[serial] = dict(center=pos.tolist(),size=extent)
    meta = dict(serial=serial, decal_boxes=boxes, other=[rows[i]["id"] for i in options[1:3]],
                sources={str(k):v.n for k,v in sources.items()}, marks=0, runoff=0, grease=0,
                relief=0, panels=len(rows), crops=CROPS, breakup=FINISH_CROPS)
    print("V9 panel plan",meta,flush=True)
    # Choose the broadest upward-facing triangle cluster on the actual receiver.
    # Area-weighting follows the top skin even on swept or chamfered armor.
    anchor = {}
    for i in options[:3]:
        keep = (panel==i)&paint&(normals[:,2]>.35)
        tri = xyz[keep]
        area = np.linalg.norm(np.cross(tri[:,1]-tri[:,0],tri[:,2]-tri[:,0]),axis=1)
        anchor[i] = np.average(tri.mean(1),axis=0,weights=area)
    if serial:
        anchor[options[0]] = pos
    zmin = xyz[:,:,2].min()
    span = np.percentile(xyz[:,:,2],98)-zmin
    side = size*2
    owner = raster(uv,side,owners=True)
    def read(key,mode):
        with Image.open(work/(key+".png")) as im:
            if im.size!=(side,side):
                raise ValueError("Unexpected Cycles sample size")
            return np.array(im.convert(mode))
    raw = {key:read(key,"L" if key in ("rough","metal","ao") else "RGB")
           for key in ("albedo","rough","metal","normal","ao","contact")}
    maps = {k:np.zeros((size,size,3),np.uint8) for k in ("albedo","normal","orm")}
    maps["normal"][:] = (128,128,255)
    def row_flags(pattern):
        return np.array([bool(re.search(pattern,r["name"])) for r in rows])
    repaired = row_flags(("chin|upper_glacis","scute","pod_fl_shield","_hatch")[q])
    machined = row_flags("barrel|mantlet|recoil|race|gill|guide")
    facets = row_flags("swept_cheek|swept_skirt|wing")
    lids = row_flags("pod_.*(shield|fender|cassette)")
    warning_plates = np.zeros(len(rows),bool)
    if q==2:
        warning_plates = lids & (center[:,0]>2.65) & (scale[:,0]>.40) & (scale[:,0]<.65)
        warning_plates[options[0]] = False
        for i in np.flatnonzero(warning_plates):
            boxes[rows[i]["id"]] = dict(center=[float(center[i,0]+.1325),float(center[i,1])],
                                        size=[.14,.335])
    # Render one packed strip at a time. Two extra rows on each side for height derivatives.
    for start in range(0,side,256):
        stop = min(side,start+256)
        top,bottom = max(0,start-2),min(side,stop+2)
        block = owner[top:bottom]
        j,x = np.nonzero(block)
        if not len(j):
            continue
        y = j+top
        f = block[j,x]-1
        idx = panel[f]
        delta = (np.stack((x,y),1)+.5)/side-uv[f,0]
        w = np.einsum("ij,ijk->ik",delta.astype("f"),inv[f])
        bary = np.c_[1-w.sum(1),w]
        p = np.einsum("ij,ijk->ik",bary,xyz[f])
        n = normals[f]
        px,py,pz = p.T
        local = (p-center[idx])/scale[idx]
        a,b,c,d,ev,hue,bias,phase = attrs[idx].T
        # Continuous across chart cuts. Project a skew basis through the solid so
        # vertical returns and round shoulders retain the same coating history.
        u,v,t = local.T
        s = sat(.50+.67*u+.20*v+.11*t)
        h = sat(.50+.58*v-.32*t+.08*u)
        U,V = .56*s+.43*a, .56*h+.43*b
        coat = lookup(data["clean"],U,V)
        dye = lookup(data["dye"],.58*s+.41*c,.58*h+.41*d)
        # Fixed metric pitches across UV cuts. Brush along the hull, with a
        # gentle sweep on titanium. Avoid locking either octave to a panel edge.
        along = px+.27*pz+.08*py
        across = py-.68*pz+(.025*px*px if fluid else .037*px)
        brush = metric(data["grain"][0],along/.49+a,across/.49+b)
        fine = metric(data["grain"][1],along/.37+c,across/.37+d)
        grit = metric(data["grain"][2],along/.63+b,across/.63+c)
        # Centimetre-scale tool passes survive the tactical mip chain. Offset
        # and cant each pass independently, including on mirrored hardware.
        stroke = metric(data["grain"][3],along/1.26+d,(across+(.21*b-.105)*along)/1.26+a)
        scuff = sat((stroke+.33*grit-1.10)*2.8)
        patina = lookup(data["breakup"][0],.72*h+.27*d,.70*s+.29*a)
        wipe = lookup(data["breakup"][1],.78*s+.21*b,.72*h+.27*c)
        mineral = lookup(data["breakup"][2],.80*h+.19*c,.70*s+.29*d)
        grain = .63*brush+.37*fine+(.46 if q==1 else .18)*grit
        broad = np.clip(grain+.42*stroke+.11*patina+.12*wipe+.09*mineral,-2.35,2.35)
        iscoat,ismetal,isrubber = paint[f],steel[f],rubber[f]
        eligible = iscoat|ismetal|isrubber
        face = n[:,2]>.42
        wide,near,inside = (raw["contact"][y,x].astype("f")/255).T
        control = raw["ao"][y,x].astype("f")/255
        band = np.exp(-np.maximum(0,bary*altitude[f])/(.028,.028,.035,.021)[q])
        signed = band*curve[f]
        edge = np.maximum(0,signed.max(1))
        seat = np.maximum(0,-signed.min(1))
        exposure = edge*(.7+.3*(1-inside))*near
        rain,soot,oil,collar = weather(p,n,frame[idx],sources,data["deposits"])
        dust = recipe["dust"]*sat((.22-(pz-zmin)/span)/.18)*sat(.82+.13*patina+.13*grit)
        dust *= eligible
        rain *= eligible
        soot *= eligible
        oil *= eligible
        collar *= eligible*sat(.89+.14*grit)
        if q==2:
            soot = sat(soot*(1.55+.25*brush))
            oil = sat(oil*1.35)
        # Local top-surface details. Suppress on IFF, optical and unpowered swatches.
        cap = iscoat & face & (scale[idx,0]>.40) & (scale[idx,1]>.22)
        dx,dy = (p-center[idx])[:,:2].T
        height = np.zeros(len(x),dtype="f")
        mark = np.zeros_like(height)
        hazard = np.zeros_like(height)
        boot = np.zeros_like(height)
        for k,i in enumerate(options[:3]):
            take = np.flatnonzero((idx==i)&face&iscoat)
            if not len(take):
                continue
            # The native front three-quarter view looks across the port deck.
            length = min(.68,scale[i,0]*.54,scale[i,1]*1.3)
            X,Y = (p[take,:2]-anchor[i][:2]).T/length
            if k==0:
                if serial:
                    X,Y = ((p[take,:2]-anchor[i])/extent).T
                    mark[take] = lookup(data["serial"],.5-X,.5+Y)*(n[take,2]>.58)
            elif k==1:
                if fluid or q==2:
                    continue
                if q==1:
                    hazard[take] = sat(30*(.052-abs(X+.57*abs(Y))))*(abs(Y)<.23)*(abs(Y)>.021)
                else:
                    for offset in (-.14,0,.14):
                        hazard[take] += sat(45*(.038-abs(X+.38*Y-offset)))*(abs(Y)<.15)
            else:
                height[take] += .008*lookup(data["relief"][5],X+.5,.5-Y*1.35)
        subset = np.flatnonzero(cap)
        if len(subset):
            i = subset
            U = .5+dx[i]/np.minimum(1.05,scale[idx[i],0]*.85)
            V = .5-dy[i]/np.minimum(.63,scale[idx[i],1]*.83)
            boot[i] = lookup(data["deposits"][6],U,V)*sat((phase[i]-.33)*3)
            boot[i] += .43*lookup(data["deposits"][7],1-U,V)*repaired[idx[i]]
            dust[i] += .08*lookup(data["deposits"][4],U,V)*seat[i]
            if not fluid:
                # One interrupted bead or a recessed service detail on selected plates.
                for k,stamp in enumerate((0,1,2,3,6,9)):
                    pick = i[(phase[i]>.54+k*.075)&(phase[i]<=.615+k*.075)]
                    if not len(pick):
                        continue
                    length = (.34,.42,.095,.135,.30,.23)[k]
                    X = .5+(dx[pick]-.19*scale[idx[pick],0])/length
                    Y = .5-(dy[pick]+.18*scale[idx[pick],1])/length
                    height[pick] += .008*lookup(data["relief"][stamp],X,Y)
        if q==2:
            # Front fender warning band, inset from the lip of both cassettes.
            warning = cap & warning_plates[idx] & (dx>.075) & (dx<.19) & (abs(dy)<.155)
            hazard[warning] = ((dx[warning]+.57*abs(dy[warning]))%.135 < .072)
        mud = lookup(data["deposits"][8],s,1-sat(.5+t))
        dust *= 1+.57*mud
        if fluid:
            oil *= .42
            rain *= .27
            soot *= .21
        meta["marks"] += int((mark>.35).sum())
        meta["runoff"] += int((rain>.05).sum())
        meta["grease"] += int((oil>.08).sum())
        meta["relief"] += int((abs(height)>.0001).sum())
        pit = sat(-height*750)
        crest = sat(height*570)
        cavity = sat((1-near)*(.91+.09*seat)+.54*seat+.62*pit+.34*collar)
        # Mix alternative visibility estimates once, never multiply two AO bakes.
        ao = np.clip((.76*control+.24*wide)**1.52*(1-.82*cavity),.105,1)
        ao = np.where(eligible,ao,control)
        chips = sat((grit+.45*mineral-.15)*2.2)
        wear = (exposure*(.74+.26*chips)+.25*crest)*(1-cavity)*iscoat
        wear = sat(wear*1.35)
        if q==0:
            # Interrupt long straight rims with independently worn sections.
            wear *= np.where(facets[idx],.43+.57*sat(.63+stroke*.8),1.)
        if fluid:
            wear *= .14
        exposed = sat((wear-.29)*1.62)*chips
        r = raw["rough"][y,x].astype("f")/255
        metal = raw["metal"][y,x].astype("f")/255
        # Color and roughness have partly independent manufacturing and service histories.
        service = (phase-.5)*1.72
        rough = recipe["roughness"]+recipe["spread"]*(.145*broad+.38*service)+bias*.38
        if fluid:
            path = abs(v+.30*u*u-.055+.14*(a-.5))
            ribbon = .067*sat((.72-n[:,2])*2)-.048*np.exp(-((path-.21)/.091)**2)
            # Only the main casting carries the full curved polish ribbon.
            # Slate fins and splitter plates have their own linear tooling.
            rough += np.where(primary[f],ribbon,.28*ribbon+.029*stroke+.028)
        rough -= (.018 if fluid else .05)*scuff
        rough += .18*cavity+.20*dust+.22*soot-.22*oil-.17*rain-.13*boot-.24*wear-.052*crest
        if q==0:
            rough = np.minimum(rough,.50-.24*wear+.17*cavity+.06*broad)
        if q==2:
            lid = lids[idx] & face & (exposed<.1) & (oil<.08)
            rough = np.where(lid,np.maximum(.39,.55+.036*broad+.07*service+.12*cavity-.11*wear),rough)
        r = np.where(iscoat,rough,r)
        r = np.where(ismetal,.35+.038*broad+.22*cavity-.07*machined[idx]-.18*oil+.24*dust+.17*soot,r)
        r = np.where(isrubber,.835+.032*broad,r)
        r -= .24*collar
        metal = np.where(iscoat,(.905 if fluid else .077)+hue*.56,metal)
        metal += exposed*(.84-metal)
        metal *= 1-sat(.86*dust+.37*soot+.24*rain)
        rgb = raw["albedo"][y,x].astype("f")/255
        base = np.maximum(.016,rgb@np.float32([.2126,.7152,.0722]))
        light = recipe["lightness"] + (4,7,7,3.8)[q]*(service+ev*1.7)
        light += (1.45,2.4,2.35,1.05)[q]*(.36*coat+.21*dye+.62*grain+.16*patina)
        abrasion = np.clip(1.75*stroke+1.6*scuff,-4,5)
        light += (.95,1.30,1.38,.42)[q]*abrasion
        if q==0:
            light += facets[idx]*(.42*abrasion+1.1*scuff)
        light += repaired[idx]*(1.5+2.6*(py>0)) + .82*wear - 3.2*cavity
        target = 1.055*(np.maximum(10,light+16)/116)**1.25-.055
        # Retain undertone and authored secondary values, remove old mark contrast.
        tone = np.where(primary[f],target,base*(1+ev*.35+.025*grain+.014*dye+.018*abrasion))
        pigment = rgb*(tone/base)[:,None]
        pigment[:,0] += hue*.45*tone
        pigment[:,2] -= hue*.50*tone
        if q==0 or fluid:
            tint = (.90,.99,1.13) if q==0 else (.94,.99,1.06)
            cold = iscoat if q==0 else primary[f]
            pigment[cold] = tone[cold,None]*np.float32(tint)
        if q==2:
            light_steel = names[f]=="armor_light"
            pigment[light_steel] = (target[light_steel,None]+.045)*np.float32([.98,1.,1.035])
        if q==1:
            orange = names[f]=="ochre"
            pigment[orange] = np.float32([.91,.355,.067])*(.96+.054*grain[orange,None]+.05*service[orange,None])
        rgb = np.where(iscoat[:,None],pigment,rgb)
        rgb += (.16*wear+.24*exposed+.037*crest-.092*pit)[:,None]
        rgb *= (1-.32*rain-.53*soot-.31*oil-.13*boot-.28*collar)[:,None]
        rgb *= (1-.23*cavity*eligible)[:,None]
        dust_color = [.32,.345,.39] if q==0 else [.52,.417,.303]
        rgb += dust[:,None]*(np.float32(dust_color)-rgb)
        ink = (.66,.73,.79) if q==0 else (.94,.91,.77) if q==2 else (.105,.12,.115)
        mark *= sat(.99+.09*grit)
        hazard *= sat(.96+.12*grit)
        if q==2:
            rgb[warning] = [.085,.09,.10]
        rgb += mark[:,None]*(np.float32(ink)-rgb)
        rgb += hazard[:,None]*(np.float32((.96,.68,.14) if q==2 else (.76,.47,.12) if q==1 else ink)-rgb)
        decal = np.maximum(mark,hazard)
        r += decal*(.52-r)
        metal *= 1-.86*decal
        # Work at supersample frequency and differentiate signed metric relief only.
        ht = np.zeros_like(block,dtype="f")
        mill = (.000032 if fluid else .00019)*grain
        if q==0:
            mill += facets[idx]*(.00034*stroke-.00021*scuff)
        ht[j,x] = height+iscoat*mill
        pxm = np.zeros((*block.shape,2),dtype="f")
        pxm[j,x] = pitch[f]
        tangent = raw["normal"][top:bottom].astype("f")/127.5-1
        tangent[:,:,2] = np.maximum(.38,tangent[:,:,2])
        if fluid:
            # Polished titanium magnifies inherited substrate slopes under a
            # moving key. Keep the independent relief and socket edges intact.
            tangent[j[iscoat],x[iscoat],:2] *= .48
        island = np.r_[0,panel+1][block]
        tangent = relief_normal(ht,island,pxm,tangent)
        sl = slice(start-top,stop-top)
        out = slice(start//2,stop//2)
        occupied = block[sl]>0
        count = np.maximum(1,occupied.reshape(len(occupied)//2,2,size,2).sum((1,3))).astype("f")
        N = reduce_tile(tangent[sl]*occupied[:,:,None],count)
        length = np.linalg.norm(N,axis=2)
        # Leave space for independent BC4 endpoint selection at sharp bevels.
        # Neutral uncovered samples must also stay +Z through mip reduction.
        N[:,:,2] = np.maximum(N[:,:,2],.54*np.linalg.norm(N[:,:,:2],axis=2))
        N[length<.001] = (0,0,1)
        N /= np.linalg.norm(N,axis=2,keepdims=True)
        layer = np.zeros_like(tangent)
        layer[j,x] = np.stack((ao,np.clip(r,.105,.94)**4,sat(metal)),1)
        orm = reduce_tile(layer[sl],count)
        orm[:,:,1] = (orm[:,:,1]+.35*sat(1-length))**.25
        layer[j,x] = np.where(rgb<.04045,rgb/12.92,((np.maximum(rgb,0)+.055)/1.055)**2.4)
        linear = reduce_tile(layer[sl],count)
        # NumPy evaluates both branches, even for below-black pits.
        albedo = np.where(linear<.0031308,12.92*linear,1.055*np.maximum(linear,0)**(1/2.4)-.055)
        for k,val in (("normal",N*.5+.5),("orm",orm),("albedo",albedo)):
            maps[k][out] = np.uint8(sat(val)*255+.5)
    balance(maps,uv,names,recipe,folder,surface,meta)
    (Path(folder)/"story.json").write_text(json.dumps(meta,indent=2),encoding="utf8")
    print("V9 coverage",meta,flush=True)
    return publish_maps(folder,maps,uv,size,emission,colors,prefilter=condition_blocks)
