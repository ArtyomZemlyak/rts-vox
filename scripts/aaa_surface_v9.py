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
             behemoth=(.11,.26,.29,.41), nimbus=(.48,.105,.555,.166))
CLOUDS = ((.18,.23,.42,.45), (.50,.55,.78,.79), (.48,.02,.66,.16))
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

    def cloud(a):
        y,x = np.indices(a.shape, dtype="f")
        plane = np.stack((x.ravel(),y.ravel(),np.ones(a.size,dtype="f")), 1)
        flat = a.ravel() - plane @ np.linalg.lstsq(plane,a.ravel(),rcond=None)[0]
        f = nd.gaussian_filter(flat.reshape(a.shape), 1.15)
        return np.clip(f/max(f.std(),1e-6), -2.6, 2.6)

    def cells(a, n):
        return [crop(a, ((i%n+.015)/n,(i//n+.015)/n,(i%n+.985)/n,(i//n+.985)/n))
                for i in range(n*n)]

    q = recipe["quadrant"]
    clean = cells(read("07_clean_finish_fields",True),2)[q]
    dye = crop(read(recipe["pigment"]+"_albedo",True),CROPS[recipe["pigment"]])
    breakup = read("roughness_breakup")
    relief = cells(read("09_mechanical_relief"),3)
    relief = [nd.gaussian_filter(a-np.median(a[:6,:6]), 1.8) for a in relief]
    # The score pair is a pit, independent of the illustrated bevel's bright side.
    score = crop(read("armor_height"),(.56,.115,.645,.19))
    relief.append(-nd.gaussian_filter(sat((np.median(score)-score)*2),.9))
    return dict(clean=cloud(np.log2(clean+.004)), dye=cloud(np.log2(dye+.004)),
                clouds=[cloud(crop(breakup,b)) for b in CLOUDS],
                deposits=cells(read("08_deposit_masks"),3), relief=relief,
                serial=stencil(recipe["serial"]))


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
                         ("plume","exhaust|outlet|cooler|gill"), ("oil","race|bearing|collar|hatch|seal")):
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
        # The repaired cassette, impact warnings and service hatch belong to
        # three distinct pods, even when the geometric areas are identical.
        options = [next(i for i in options if pod in rows[i]["name"])
                   for pod in ("pod_fl_", "pod_fr_", "pod_rr_")]
    return center,scale,frame,sources,options


def weather(p, n, frame, sources, sheets):
    rain,soot,oil = np.zeros((3,len(p)),dtype="f")
    for (kind,turret),tree in sources.items():
        pick = np.flatnonzero(frame==turret)
        d,idx = tree.query(p[pick],distance_upper_bound=.55 if kind!="oil" else 1.08)
        valid = np.isfinite(d)
        i = pick[valid]
        if not len(i):
            continue
        origin = tree.data[idx[valid]].astype("f")
        x,y,z = (p[i]-origin).T
        if kind=="drip":
            u,v,gate = runoff(p[i],n[i],origin)
            rain[i] = gate*np.maximum(lookup(sheets[0],u,v),lookup(sheets[1],u+.08,v*1.22))
        elif kind=="plume":
            # Aft emission along -X. Project the fan on the return behind the mouth.
            soot[i] = lookup(sheets[2],.14-x/.55,.91-(z+.16*abs(y))/.44)*sat(1-abs(y)/.31)
        else:
            oil[i] = lookup(sheets[5],.5+x/1.6,.5+y/1.6)*sat(1-abs(z)/.24)
    return rain,soot,oil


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
    from vxm2_compile import load_glb_merged
    spec = MODELS[surface["model"]]
    p,_,u,_,f,*_ = load_glb_merged(Path(folder)/spec.glb)
    scale = 1 if spec.physics.scale=="authored_metres" else spec.physics.mm*round(
        spec.physics.bearing[1]*1000/spec.physics.mm)/1000/spec.physics.bearing[1]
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
        dst = 255*np.array([.18,.255,.365])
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
    meta = dict(serial=rows[options[0]]["id"], other=[rows[i]["id"] for i in options[1:3]],
                sources={str(k):v.n for k,v in sources.items()}, marks=0, runoff=0, grease=0,
                relief=0, panels=len(rows), crops=CROPS, clouds=CLOUDS)
    print("V9 panel plan",meta,flush=True)
    # Choose the broadest upward-facing triangle cluster on the actual receiver.
    # Area-weighting follows the top skin even on swept or chamfered armor.
    anchor = {}
    for i in options[:3]:
        keep = (panel==i)&paint&(normals[:,2]>.35)
        tri = xyz[keep]
        area = np.linalg.norm(np.cross(tri[:,1]-tri[:,0],tri[:,2]-tri[:,0]),axis=1)
        anchor[i] = np.average(tri.mean(1),axis=0,weights=area)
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
        cloud = lookup(data["clouds"][0],.72*h+.27*d,.70*s+.29*a)
        wipe = lookup(data["clouds"][1],.78*s+.21*b,.72*h+.27*c)
        grit = lookup(data["clouds"][2],.80*h+.19*c,.70*s+.29*d)
        broad = .74*cloud+.55*wipe+.39*coat+.25*grit
        broad = np.clip(broad,-2.35,2.35)
        iscoat,ismetal,isrubber = paint[f],steel[f],rubber[f]
        eligible = iscoat|ismetal|isrubber
        face = n[:,2]>.42
        wide,near,inside = (raw["contact"][y,x].astype("f")/255).T
        control = raw["ao"][y,x].astype("f")/255
        band = np.exp(-np.maximum(0,bary*altitude[f])/.014)
        signed = band*curve[f]
        edge = np.maximum(0,signed.max(1))
        seat = np.maximum(0,-signed.min(1))
        exposure = edge*(.7+.3*(1-inside))*near
        rain,soot,oil = weather(p,n,frame[idx],sources,data["deposits"])
        dust = recipe["dust"]*sat((.34-(pz-zmin)/span)/.29)*sat(.82+.21*cloud+.13*grit)
        dust *= eligible
        rain *= eligible
        soot *= eligible
        oil *= eligible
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
            # Read looking from starboard: +X goes right, +Y goes up.
            length = min(.68,scale[i,0]*.54,scale[i,1]*1.3)
            X,Y = (p[take]-anchor[i])[:,:2].T/length
            if k==0:
                mark[take] = lookup(data["serial"],X+.5,.5-Y*len(recipe["serial"])*.83)
            elif k==1:
                if q==1:
                    hazard[take] = sat(30*(.052-abs(X+.57*abs(Y))))*(abs(Y)<.23)*(abs(Y)>.021)
                else:
                    for offset in (-.14,0,.14):
                        hazard[take] += sat(45*(.038-abs(X+.38*Y-offset)))*(abs(Y)<.15)
            else:
                height[take] += .005*lookup(data["relief"][5],X+.5,.5-Y*1.35)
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
                    height[pick] += .004*lookup(data["relief"][stamp],X,Y)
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
        pit = sat(-height*520)
        cavity = sat((1-near)*(.72+.28*seat)+.34*seat+.48*pit)
        # Mix alternative visibility estimates once, never multiply two AO bakes.
        ao = np.clip((.76*control+.24*wide)**1.39*(1-.76*cavity),.105,1)
        ao = np.where(eligible,ao,control)
        wear = exposure*sat((grit+.54*coat+.23)*1.08)*(1-cavity)*iscoat
        if fluid:
            wear *= .14
        exposed = sat((wear-.34)*1.42)
        r = raw["rough"][y,x].astype("f")/255
        metal = raw["metal"][y,x].astype("f")/255
        # Color and roughness have partly independent manufacturing and service histories.
        service = (phase-.5)*1.72
        rough = recipe["roughness"]+recipe["spread"]*((.287 if q==2 else .243)*broad+.52*service)+bias*.59
        if fluid:
            path = abs(v+.30*u*u-.055)
            rough += .067*sat((.72-n[:,2])*2)-.048*np.exp(-((path-.21)/.091)**2)
        rough += .12*cavity+.20*dust+.19*soot-.22*oil-.17*rain-.16*boot-.145*wear
        r = np.where(iscoat,rough,r)
        r = np.where(ismetal,.35+.093*broad+.22*cavity-.07*machined[idx]-.18*oil+.24*dust+.17*soot,r)
        r = np.where(isrubber,.835+.032*broad,r)
        metal = np.where(iscoat,(.905 if fluid else .077)+hue*.56,metal)
        metal += exposed*(.84-metal)
        metal *= 1-sat(.86*dust+.37*soot+.24*rain)
        rgb = raw["albedo"][y,x].astype("f")/255
        base = np.maximum(.016,rgb@np.float32([.2126,.7152,.0722]))
        light = recipe["lightness"] + (4,6,7,5)[q]*(service+ev*1.7)
        light += (2.05,3.0,3.6,1.9)[q]*(.77*coat+.45*dye+.32*cloud)
        light += repaired[idx]*(1.5+2.6*(py>0)) + .82*wear - 1.8*cavity
        if q==1:
            light = 68.7+1.50*(light-71)
        elif q==2:
            light = 36+1.07*(light-35)
        elif fluid:
            # Separate the lighter hull casting from the swept turret. Avoid
            # creating a fixed white fan across either curved reflection.
            light = 72+2.04*(light-71.85)+np.where(frame[idx],-3.85,3.55)
        target = 1.055*(np.maximum(10,light+16)/116)**1.25-.055
        # Retain undertone and authored secondary values, remove old mark contrast.
        tone = np.where(primary[f],target,base*(1+ev*.45+.064*coat+.035*dye))
        pigment = np.clip(rgb/base[:,None],.65,1.35)*tone[:,None]
        if q==0:
            pigment[primary[f]] = tone[primary[f],None]*np.float32([.93,.995,1.075])
        pigment[:,0] += hue*.55
        pigment[:,2] -= hue*.63
        rgb = np.where(iscoat[:,None],pigment,rgb)
        rgb += ((.052*wear+.15*exposed)-(.092*pit))[:,None]
        rgb *= (1-.32*rain-.43*soot-.26*oil-.14*boot)[:,None]
        rgb += dust[:,None]*(np.float32([.52,.417,.303])-rgb)
        ink = (.44,.46,.48) if q==0 else (.77,.74,.62) if q==2 else (.16,.195,.21)
        mark *= sat(.95+.22*grit)
        hazard *= sat(.89+.24*coat)
        rgb += mark[:,None]*(np.float32(ink)-rgb)
        rgb += hazard[:,None]*(np.float32((.71,.465,.17) if q in (1,2) else ink)-rgb)
        decal = np.maximum(mark,hazard)
        r += decal*(.52-r)
        metal *= 1-.86*decal
        # Work at supersample frequency and differentiate signed metric relief only.
        ht = np.zeros_like(block,dtype="f")
        ht[j,x] = height+.00052*iscoat*(coat+.57*grit)
        pxm = np.zeros((*block.shape,2),dtype="f")
        pxm[j,x] = pitch[f]
        tangent = raw["normal"][top:bottom].astype("f")/127.5-1
        tangent[:,:,2] = np.maximum(.38,tangent[:,:,2])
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
        layer[j,x] = np.stack((ao,np.clip(r,.135,.94)**4,sat(metal)),1)
        orm = reduce_tile(layer[sl],count)
        orm[:,:,1] = (orm[:,:,1]+.35*sat(1-length))**.25
        layer[j,x] = np.where(rgb<.04045,rgb/12.92,((np.maximum(rgb,0)+.055)/1.055)**2.4)
        linear = reduce_tile(layer[sl],count)
        albedo = np.where(linear<.0031308,12.92*linear,1.055*linear**(1/2.4)-.055)
        for k,val in (("normal",N*.5+.5),("orm",orm),("albedo",albedo)):
            maps[k][out] = np.uint8(sat(val)*255+.5)
    balance(maps,uv,names,recipe,folder,surface,meta)
    (Path(folder)/"story.json").write_text(json.dumps(meta,indent=2),encoding="utf8")
    print("V9 coverage",meta,flush=True)
    return publish_maps(folder,maps,uv,size,emission,colors,prefilter=condition_blocks)
