"""Matched V6/V7/V8 close-view measurements, using the sharpness lab depth raster."""
import argparse
import json
from pathlib import Path
import numpy as np
from PIL import Image
from scipy import ndimage as nd

from aaa_recipe import MODELS
from vxm2_compile import load_glb_merged


def emission_leaks(uv, image, side=2048):
    """Fraction of occupied ordinary texel centres touching a luminous texel.

    Positive support survives a box mip in linear light. Model the four
    bilinear taps with repeat addressing separately at every integer LOD.
    """
    from aaa_uv import raster
    y,x = np.nonzero(raster(uv,side)[0])
    lit = image[:,:,:3].max(2)>0
    result = []
    for level in range(6):
        size = len(lit)
        i = np.floor((x+.5)*size/side-.5).astype(int)
        j = np.floor((y+.5)*size/side-.5).astype(int)
        hit = np.zeros(len(x),bool)
        for dx in (0,1):
            for dy in (0,1):
                hit |= lit[(j+dy)%size,(i+dx)%size]
        result.append(float(hit.mean()))
        lit = lit.reshape(size//2,2,size//2,2).any((1,3))
    return result


def visible(tr,uv,scale,zoom,side=2048):
    width,height=1600,900
    lo,hi=tr.min((0,1)),tr.max((0,1))
    center=(lo+hi)/2
    center[1]=lo[1]+.44*(hi[1]-lo[1])
    eye=center+np.array([190.,170.,-245.])
    front=center-eye
    front/=np.linalg.norm(front)
    right=np.cross(front,[0,1,0])
    right/=np.linalg.norm(right)
    up=np.cross(right,front)
    v=(tr-eye)@np.stack([right,-up,front]).T
    xy=v[:,:,:2]*(height/(zoom*10))*scale+[width/2,height/2]
    depth_weights=900-v[:,:,2]
    r,idx,inv=front_faces(xy,depth_weights,width,height)
    w=np.einsum('ij,ijk->ik',np.stack([r%width+.5,r//width+.5],axis=1)-xy[idx,0],inv[idx])
    weights=np.c_[1-w.sum(1),w]*depth_weights[idx]
    coords=np.einsum('ij,ijk->ik',weights/weights.sum(1,keepdims=True),uv[idx])
    us,vs=np.clip((coords*side).astype(int),0,side-1).T
    return idx,us,vs


def front_faces(xy, depth_weights, width, height):
    """Rasterize projected triangles with the largest interpolated weight nearest."""
    # Span rasterizer at actual pixel centres. Keep nearest visible surface, two-sided.
    x,y=xy.transpose(2,0,1)
    lo,hi=[np.clip(np.ceil(op(y,axis=1)-.5).astype(int),0,height) for op in (np.min,np.max)]
    ids=np.repeat(np.arange(len(xy)),hi-lo)
    ys=np.arange(len(ids))-(np.cumsum(hi-lo)-hi)[ids]
    left=np.full(len(ids),np.inf);right=-left
    for i in range(3):
        j=(i+1)%3;a,b=y[ids,i],y[ids,j]
        use=(a<=ys+.5)!=(b<=ys+.5)
        z=x[ids,i]+(ys+.5-a)/np.where(a!=b,b-a,1.)*(x[ids,j]-x[ids,i])
        left=np.where(use,np.minimum(left,z),left);right=np.where(use,np.maximum(right,z),right)
    a,b=[np.ceil(np.clip(z-.5,0,width)).astype(int) for z in (left,right)]
    rows=np.repeat(np.arange(len(ids)),b-a)
    px=np.arange(len(rows))-(np.cumsum(b-a)-b)[rows]
    py=ys[rows];ii=ids[rows]
    lin=py*width+px
    del rows
    basis=xy[:,1:]-xy[:,:1]
    inv=np.linalg.pinv(basis)
    out=np.zeros(width*height);pick=np.zeros(width*height,int)-1
    for start in range(0,len(ii),350000):
        sl=slice(start,start+350000)
        idx=ii[sl]
        w=np.einsum('ij,ijk->ik',np.stack([px[sl]+.5,py[sl]+.5],axis=1)-xy[idx,0],inv[idx])
        weights=np.c_[1-w.sum(1),w]*depth_weights[idx]
        depth=weights.sum(1)
        np.maximum.at(out,lin[sl],depth)
        hit=depth==out[lin[sl]]
        pick[lin[sl][hit]]=idx[hit]
    r=np.where(pick>=0)[0];idx=pick[r]
    return r,idx,inv


def measure(root, model, shot=None):
    baked=Path(root)/"baked"
    stats=json.loads((Path(root)/"studio/stats.json").read_text(encoding="utf8"))
    scale=stats["scale_m"]
    side=int(stats.get("tex_size", 2048))
    p,_,u,_,f,*_=load_glb_merged(baked/MODELS[model].glb)
    tr,uv=p[f],u[f]
    idx,us,vs=visible(tr,uv,scale,.49 if model.endswith("t1") else .72,side=side)
    delta=uv[:,1:]-uv[:,:1]
    d=np.linalg.det(delta)
    e=tr[:,1:]-tr[:,:1]
    area=np.linalg.norm(np.cross(e[:,0],e[:,1]),axis=1)
    density=side*np.sqrt(abs(d)/np.maximum(area,1e-14))/scale
    # Ignore the optical swatches. Keep all other visible surfaces, even
    # hidden-alloy samples if they accidentally appear on the exterior.
    v7=(baked/"layout.json").is_file()
    ordinary=vs>=(int(round(.125*side)) if v7 else int(round(.0625*side)))
    with Image.open(baked/"normal.png") as im:
        if im.size!=(side,side):
            raise ValueError(f"Expected {side}x{side} normal.png, got {im.size}")
        N=np.asarray(im.convert("RGB"))[vs,us][ordinary].astype("f")/127.5-1
    slopes=np.rad2deg(np.arctan2(np.linalg.norm(N[:,:2],axis=1),N[:,2]))
    buried_lo,buried_hi=int(round(.188*side)),int(round(.209*side))
    result=dict(tex_size=side,
                p10_median_p90=np.percentile(density[idx[ordinary]],[10,50,90]).tolist(),
                p10_median=np.percentile(density[idx[ordinary]],[10,50]).tolist(),
                visible_samples=int(ordinary.sum()),
                buried_visible=int(((vs>=buried_lo)&(vs<buried_hi)).sum()) if v7 else 0,
                slope_p50_p90=np.percentile(slopes,[50,90]).tolist(),
                xy_variance=float(N[:,:2].var(axis=0).sum()))
    if shot is not None and Path(shot).is_file():
        with Image.open(shot) as im:
            image=np.array(im.convert("L"),dtype="f")
        def lap(x,y):
            return round(float(nd.laplace(image[y:y+236,x:x+480]).var()),2)
        result.update(laplace=[lap(551,209),lap(764,467)],
                      mean=float(image[209:445,551:1031].mean()))
    return result


def measure_v9(maps, samples, tr, uv, scale, zoom, primary, original):
    """Decoded mip-zero comparator. Preserve the Phase 1 screen-hit weighting."""
    from aaa_uv import raster
    side = len(maps["orm"])
    owner = raster(samples["uv"],side,owners=True)
    surface = owner>0
    primary_mask = np.r_[False,samples["materials"]==primary][owner]
    primary_mask[:round(side*920/4096)] = False
    labels,_ = nd.label(primary_mask,np.ones((3,3)))
    labels[~nd.binary_erosion(primary_mask,iterations=5)] = 0
    labels[np.bincount(labels.ravel())[labels]<512] = 0
    _,x,y = visible(tr,uv,scale,zoom,side)
    selected = labels[y,x]>0
    result = dict(buried_visible=int(((y>=.188*side)&(y<.209*side)).sum()),
                  emission_leaks=emission_leaks(uv[uv[:,:,1].min(1)>.125],maps["emissive"],side))
    result["visible"] = int(selected.sum())
    sx,sy = x[selected],y[selected]
    rgb = maps["albedo"][sy,sx,:3].astype(float)/255
    linear = np.where(rgb<=.04045,rgb/12.92,((rgb+.055)/1.055)**2.4)
    Y = linear @ [.2126,.7152,.0722]
    L = np.where(Y>(6/29)**3,116*np.cbrt(Y)-16,903.2963*Y)
    A,R,M = maps["orm"][sy,sx,:3].T.astype(float)/255
    components = labels[sy,sx]
    def spans(ids,a):
        return [np.ptp(np.percentile(a[ids==i],[10,90])) for i in np.flatnonzero(np.bincount(ids)>=512)]
    for key,a in (("L",L),("rough",R),("ao",A),("metal",M)):
        result[key] = np.percentile(a,[10,50,90]).tolist()
        ranges = spans(components,a)
        if not ranges:
            raise ValueError("No visible primary regions")
        result["regions"] = len(ranges)
        result[key+"_span"] = float(np.median(ranges))
    if "panel" in samples:
        ids = samples["panel"][owner[sy,sx]-1]
        result["panels"] = {str(i):dict(hits=int((ids==i).sum()),
                            rough=np.percentile(R[ids==i],[10,50,90]).tolist(),
                            light=np.percentile(L[ids==i],[10,50,90]).tolist())
                            for i in np.flatnonzero(np.bincount(ids)>=512)}
    for key in ("albedo","orm","normal"):
        src = original[key][surface,:3].astype("f")
        dst = maps[key][surface,:3].astype("f")
        err = abs(src-dst)
        rms = float(np.sqrt(np.mean(err**2,dtype=float)))
        result[key] = dict(rms=rms,psnr=float(20*np.log10(255/max(rms,1e-10))),
                           peak=int(err.max()),over64=int((err.max(1)>64).sum()))
        if key=="normal":
            result[key]["nonflat"] = float((np.linalg.norm(dst[:,:2]-127.5,axis=1)>2).mean())
            def unit(a):
                n = a/127.5-1
                return n/np.maximum(np.linalg.norm(n,axis=1,keepdims=True),.001)
            dot = (unit(src)*unit(dst)).sum(1)
            result[key]["angle99"] = float(np.percentile(np.degrees(np.arccos(np.clip(dot,-1,1))),99))
    return result


def validate_v9(result, audit):
    if (result["layout"]["mirror_charts"] or audit["layout"]["shared_texels"]
            or audit["overlap"] or result["buried_visible"] or any(result["emission_leaks"])):
        raise ValueError("V9 exterior visibility or UV ownership violation")
    if not result["panel_ncc"]["passed"]:
        raise ValueError(f"V9 duplicate or insufficient panel coverage: {result['panel_ncc']}")
    for key in ("albedo","orm"):
        if result[key]["over64"]:
            raise ValueError(f"V9 occupied {key} error above 64 levels")


def compare_package(root, model):
    from aaa_audit import read_vxm
    from aaa_recipe import FINISHES,sha
    root = Path(root)
    baked = root/"baked"
    vx = root/"studio/model.vxm"
    stats = json.loads((root/"studio/stats.json").read_text(encoding="utf8"))
    maps = read_vxm(vx)["maps"]
    p,_,u,_,f,*_ = load_glb_merged(baked/MODELS[model].glb)
    original = {}
    for key in ("normal","orm","albedo"):
        with Image.open(baked/(key+".png")) as im:
            original[key] = np.asarray(im.convert("RGB"))
    with np.load(baked/"samples/surface.npz") as samples:
        result = measure_v9(maps,samples,p[f],u[f],stats["scale_m"],.49 if model.endswith("t1") else .72,
                            FINISHES[model].primary,original)
    # Build readback and collection both re-evaluate the decoded panel gate.
    from aaa_panel_check import compare, patches
    result["panel_ncc"] = compare(patches(root, model, maps))
    return dict(result, sha=sha(vx), size=vx.stat().st_size, cells=stats["cells"],
                vertices=stats["sliced_verts"],triangles=stats["sliced_tris"],
                layout=json.loads((baked/"layout.json").read_text()))


def _measure_one(model, package, shot=None):
    metrics = measure(package, model, shot)
    baked = Path(package)/"baked"
    side = metrics["tex_size"]
    _,_,coords,_,faces,*_ = load_glb_merged(baked/MODELS[model].glb)
    uv = coords[faces]
    strip = .125 if (baked/"layout.json").is_file() else .0625
    with Image.open(baked/"emissive.png") as im:
        metrics["emission_leaks"] = emission_leaks(uv[uv[:,:,1].min(1)>strip],np.asarray(im.convert("RGB")),side=side)
    return metrics


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model",nargs="?",choices=MODELS)
    parser.add_argument("package",nargs="?",type=Path,help="Directory containing baked and studio")
    parser.add_argument("shot",nargs="?",type=Path,help="Original 1600x900 exposed-view capture")
    parser.add_argument("--v9",action="store_true",help="Measure decoded v2 maps against archived Cycles ownership")
    parser.add_argument("--root",type=Path,default=Path("D:/rts-vox-aaa-20261219/v8-macro-crisp"),
                        help="V8 workspace root when measuring all four flagship models")
    args = parser.parse_args()
    if args.model is None:
        summary = {}
        for m in MODELS:
            pkg = args.root/m
            candidate_shots = [
                args.root/"phase2-shots"/m/"clean/0000.png",
                pkg/"captures/showcase/0000.png",
                args.root/"clean/0000.png",
            ]
            shot = next((s for s in candidate_shots if s.is_file()), None)
            if shot is not None:
                with Image.open(shot) as capture:
                    if capture.size != (1600, 900):
                        shot = None
            summary[m] = _measure_one(m, pkg, shot)
        print(json.dumps(summary, indent=2))
    else:
        if args.package is None:
            parser.error("package is required when model is specified")
        if args.shot is not None:
            with Image.open(args.shot) as capture:
                if capture.size!=(1600,900):
                    parser.error("Use a native 1600x900 capture")
        report = compare_package(args.package,args.model) if args.v9 else _measure_one(args.model,args.package,args.shot)
        print(json.dumps(report, indent=2))
