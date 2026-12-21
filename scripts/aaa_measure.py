"""Matched V6/V7 close-view measurements, using the sharpness lab depth raster."""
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


def visible(tr,uv,scale,zoom):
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
    v[:,:,2]=1/(900-v[:,:,2])
    # Span rasterizer at actual pixel centres. Keep nearest visible surface, two-sided.
    x,y=xy.transpose(2,0,1)
    lo,hi=[np.clip(np.ceil(op(y,axis=1)-.5).astype(int),0,height) for op in (np.min,np.max)]
    ids=np.repeat(np.arange(len(tr)),hi-lo)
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
        weights=np.c_[1-w.sum(1),w]/v[idx,:,2]
        depth=weights.sum(1)
        np.maximum.at(out,lin[sl],depth)
        hit=depth==out[lin[sl]]
        pick[lin[sl][hit]]=idx[hit]
    r=np.where(pick>=0)[0];idx=pick[r]
    w=np.einsum('ij,ijk->ik',np.stack([r%width+.5,r//width+.5],axis=1)-xy[idx,0],inv[idx])
    weights=np.c_[1-w.sum(1),w]/v[idx,:,2]
    coords=np.einsum('ij,ijk->ik',weights/weights.sum(1,keepdims=True),uv[idx])
    us,vs=np.clip((coords*2048).astype(int),0,2047).T
    return idx,us,vs


def measure(root, model, shot):
    baked=Path(root)/"baked"
    stats=json.loads((Path(root)/"studio/stats.json").read_text())
    scale=stats["scale_m"]
    p,_,u,_,f,*_=load_glb_merged(baked/MODELS[model].glb)
    tr,uv=p[f],u[f]
    idx,us,vs=visible(tr,uv,scale,.49 if model.endswith("t1") else .72)
    delta=uv[:,1:]-uv[:,:1]
    d=np.linalg.det(delta)
    e=tr[:,1:]-tr[:,:1]
    area=np.linalg.norm(np.cross(e[:,0],e[:,1]),axis=1)
    density=2048*np.sqrt(abs(d)/np.maximum(area,1e-14))/scale
    # Ignore the optical swatches. Keep all other visible surfaces, even
    # hidden-alloy samples if they accidentally appear on the exterior.
    v7=(baked/"layout.json").is_file()
    ordinary=vs>=(256 if v7 else 128)
    with Image.open(baked/"normal.png") as im:
        N=np.asarray(im.convert("RGB"))[vs,us][ordinary].astype("f")/127.5-1
    slopes=np.rad2deg(np.arctan2(np.linalg.norm(N[:,:2],axis=1),N[:,2]))
    with Image.open(shot) as im:
        image=np.array(im.convert("L"),dtype="f")
    def lap(x,y):
        return round(float(nd.laplace(image[y:y+236,x:x+480]).var()),2)
    return dict(p10_median=np.percentile(density[idx[ordinary]],[10,50]).tolist(),
                visible_samples=int(ordinary.sum()), buried_visible=int(((vs>=390)&(vs<420)).sum()) if v7 else 0,
                slope_p50_p90=np.percentile(slopes,[50,90]).tolist(),
                xy_variance=float(N[:,:2].var(axis=0).sum()),
                laplace=[lap(551,209),lap(764,467)],mean=float(image[209:445,551:1031].mean()))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model",choices=MODELS)
    parser.add_argument("package",type=Path,help="Directory containing baked and studio")
    parser.add_argument("shot",type=Path,help="Original 1600x900 exposed-view capture")
    args = parser.parse_args()
    with Image.open(args.shot) as capture:
        if capture.size!=(1600,900):
            parser.error("Use a native 1600x900 capture")
    metrics = measure(args.package,args.model,args.shot)
    baked = args.package/"baked"
    _,_,coords,_,faces,*_ = load_glb_merged(baked/MODELS[args.model].glb)
    uv = coords[faces]
    strip = .125 if (baked/"layout.json").is_file() else .0625
    with Image.open(baked/"emissive.png") as im:
        metrics["emission_leaks"] = emission_leaks(uv[uv[:,:,1].min(1)>strip],np.asarray(im.convert("RGB")))
    print(json.dumps(metrics,indent=2))
