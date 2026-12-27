"""Orthographic clay study of the survey, independent of the game renderer.

All lengths are in decimetres and +Z is north. Read one vertical section
per screen column from front to back. Increasing projected heights expose
a slope. Where a hidden valley reappears, interpolate along the *current*
segment instead of stretching the front crest over the valley.
"""
from argparse import ArgumentParser
from pathlib import Path

import numpy as np
from PIL import Image

if __package__:
    from . import range_atlas, range_views
else:
    import range_atlas, range_views


def first_crossing(profile, target):
    """Fractional index where a profile first reaches each screen row."""
    skyline = np.maximum.accumulate(profile)
    end = np.searchsorted(skyline,target)
    before = np.maximum(end-1,0)
    height = profile[np.minimum(end,len(profile)-1)]-profile[before]
    ratio = (target-profile[before])/np.maximum(1.e-6,height)
    # A column leaving the reserve has no silhouette beyond its last
    # sample. In particular, never extrude a wall down to the sentinel.
    hit = (end>0) & (end<len(profile)) & (profile[before]>-1.e5)
    return np.where(hit,before+np.clip(ratio,0.,1.),np.nan)


def surface(terrain, bounds, pose, width):
    """Return world xyz at the first ground crossing. NaN denotes sky."""
    if len(pose)<7 or len(bounds)!=2:
        raise ValueError("Incomplete pose or elevation bounds")
    delta = np.subtract(pose[3:6],pose[:3]).astype("d")
    planar = np.hypot(delta[0],delta[2])
    if (pose[6]<=0. or planar<=0. or delta[1]>=0. or not np.isfinite(pose).all()
            or width<16 or width>1920 or not np.isfinite(bounds).all() or bounds[0]>bounds[1]):
        raise ValueError("Expected an oblique orthographic pose, terrain bounds and 16..1920 px")
    forward = delta[[0,2]]/planar
    right = np.array([-forward[1],forward[0]])
    down = -delta[1]/np.linalg.norm(delta)
    level = planar/np.linalg.norm(delta)
    cx,cy,cz,span = pose[3:7]
    h = round(width*9/16)
    pixel = span/h
    lateral = (np.arange(width)+.5-.5*width)*pixel
    shift = (np.arange(h)[::-1]+.5-.5*h)*pixel
    lo = (-.5*span-(bounds[1]-cy)*level)/down
    hi = (.5*span-(bounds[0]-cy)*level)/down
    step = min(8.,max(2.,pixel))
    if (hi-lo)/step > 40000:
        raise ValueError("View is too shallow or too wide for a relief study")
    distance = lo+step*np.arange(-1.,np.ceil((hi-lo)/step)+2.)
    pitch = range_atlas.world_survey.PITCH
    along = np.empty((h,width),"d")
    x = cx+right[0]*lateral
    z = cz+right[1]*lateral
    for start in range(0,width,32):
        block = slice(start,start+32)
        px = x[block,None]+forward[0]*distance
        pz = z[block,None]+forward[1]*distance
        landscape = terrain.at(px/pitch,pz/pitch)
        projected = (landscape-cy)*level+distance*down
        projected[landscape < -1.e5] = -1.e6
        for column,profile in enumerate(projected,start):
            along[:,column] = lo+step*(first_crossing(profile,shift)-1.)
    y = cy+(shift[:,None]-along*down)/level
    return x+forward[0]*along, y, z+forward[1]*along


def clay(terrain, bounds, pose, width=640):
    x,y,z = surface(terrain,bounds,pose,width)
    sky = ~np.isfinite(y)
    x,y,z = (np.where(sky,0.,a) for a in (x,y,z))
    pitch = range_atlas.world_survey.PITCH

    def at(dx,dz):
        height = terrain.at((x+dx)/pitch,(z+dz)/pitch)
        return np.where(height < -1.e5,y,height)

    r = max(11.,.7*pose[6]/len(y))
    dx = (at(r,0.)-at(-r,0.))/(2.*r)
    dz = (at(0.,r)-at(0.,-r))/(2.*r)
    norm = np.sqrt(1.+dx*dx+dz*dz)
    exposure = np.clip((.47-.43*dx+.77*dz)/norm,0.,1.)
    occlusion = np.zeros_like(y)
    for weight,radius in ((.57,2.*r),(.43,7.*r)):
        for ax,az in ((1,0),(-1,0),(0,1),(0,-1)):
            slope = (at(radius*ax,radius*az)-y)/radius
            occlusion += weight*.25*np.clip(slope/np.hypot(1.,slope),0.,1.)
    base = np.array((144.,155.,172.))
    sun = np.array((134.,112.,81.))
    rgb = base*(.78-occlusion[...,None]) + sun*exposure[...,None]
    rgb[sky] = (51.,61.,79.)
    return Image.fromarray(rgb.clip(0,255).astype("u1"))


def publish(source, out, names, width):
    _, terrain, top = range_atlas.read_relief(source.read_bytes())
    views = range_views.STUDY_VIEWS
    if not names or any(k not in views or views[k][1][6]<=0 for k in names):
        raise ValueError("Choose named orthographic views from range_views")
    out.mkdir(parents=True,exist_ok=True)
    for name in dict.fromkeys(names):
        image = clay(terrain,(0.,top),views[name][1],width)
        image.save(out/(name+".jpg"),quality=94,subsampling=0)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("survey",type=Path)
    parser.add_argument("--out",type=Path,required=True)
    parser.add_argument("--width",type=int,default=640)
    choices = parser.add_mutually_exclusive_group(required=True)
    choices.add_argument("--route",choices=("sectors","gameplay","landmarks","ravines","cuts","headland"))
    choices.add_argument("--view",nargs="+")
    args = parser.parse_args()
    publish(args.survey,args.out,args.view or range_views.ROUTES[args.route],args.width)
