"""Spatial index of the actual camera poses in a paired terrain review.

Everything needed for the map travels in the offline gallery. The two relief
charts use the signed-off 'after' survey, not a rescaled overhead screenshot.
Footprints show the frustum on the heightfield, not occlusion or mesh bounds.
"""
from hashlib import sha256
from io import BytesIO
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

if __package__:
    from . import terrain_repeats, terrain_horizon, world_files, world_survey
else:
    import terrain_repeats, terrain_horizon, world_files, world_survey


def clip(a):
    return np.clip(a, 0., 1.)


def altitude(pair):
    return pair[..., 0].astype('f') + 256.*pair[..., 1]


def chart(y, cell, planes=None):
    """Metres on paper. Fine map shows litter, turf, gravel, roads and water."""
    z, x = np.gradient(gaussian_filter(y, .76), cell)
    length = np.sqrt(1.+x*x+z*z)
    light = ((.56*x-.46*z+.69)/length)[..., None]
    ink = np.array([59, 71, 74], dtype='f')
    stone = np.array([184, 159, 126], dtype='f')
    paper = np.array([235, 231, 210], dtype='f')
    sage = np.array([114, 139, 102], dtype='f')
    base = np.broadcast_to(stone, (*y.shape, 3)).copy()
    if planes is not None:
        turf, rock = (planes[2,...,i]/255. for i in [0,1])
        forest = planes[4,...,0]/255.
        base += (sage-stone)*(turf*(1.-rock))[...,None]
        base -= (forest[...,None]**.66)*np.array([52.,35.,21.])
        base += (paper-stone)*(.43*rock)[...,None]
        step = 100.
    else:
        base += (sage-stone)*clip(1.13-y[...,None]/1870.)
        base += (paper-stone)*clip((y[...,None]-1740.)/3360.)
        step = 500.
    # Place contour ink only where a level crosses a non-flat cell.
    high = y + .5*cell*(np.abs(x)+np.abs(z))
    low = 2.*y - high
    contours = clip(np.floor(high/step)-np.floor(low/step))
    shade = base*(.69+.45*light)
    shade += (ink-shade)*(.26*contours[...,None])
    if planes is not None:
        road = clip((119.-planes[1,...,0].astype('f'))/13.)
        shade += (paper-shade)*(.78*road[...,None])
        shore = planes[4,...,2]/255.
        water = np.array([57.,131.,150.])
        shade += (water-shade)*clip((shore[...,None]-.57)/.43)
    buf = BytesIO()
    Image.fromarray(np.rint(shade[::-1]).clip(0,255).astype('u1')).save(
        buf, "JPEG", quality=94, subsampling=0)
    return buf.getvalue()


def spans(mask):
    """One clockwise subpath for each horizontal run. +Z points up the page."""
    edges = np.diff(np.pad(mask[::-1].astype("i1"), ((0,0), (1,1))), axis=1)
    rows, starts = np.nonzero(edges==1)
    lengths = np.nonzero(edges==-1)[1]-starts
    return "".join(f"M{x} {z}h{n}v1h-{n}z" for z,x,n in zip(rows,starts,lengths))


def clip_tiles(terrain):
    """Conservative elevation bounds for the 1.6 m field and its 5 km backdrop.

    A sloping projection can meet the side of a cliff even when its summit
    is outside the frame. Include the interpolation and triangle footprint.
    """
    if terrain.ridge is None:
        return None
    n, pitch = terrain.n, world_survey.PITCH
    span = n*pitch
    pieces = []

    def tiles(h, step, origin, apron, side=None):
        j,i = [np.arange(0,v,8) for v in h.shape]
        top = np.maximum.reduceat(np.maximum.reduceat(h,j,axis=0),i,axis=1)
        u,v = np.meshgrid(i,j)
        a,b = np.minimum(i+7,h.shape[1]-1),np.minimum(j+7,h.shape[0]-1)
        u1,v1 = np.meshgrid(a,b)
        if side is None:
            x0,x1 = origin+u*step,origin+u1*step
            z0,z1 = origin+v*step,origin+v1*step
        else:
            def at(x,r):
                along = x*(span+2.*r*pitch)/(n-1.) - r*pitch
                edge = span+r*pitch if side&1 else -r*pitch
                return (along,edge) if side<2 else (edge,along)
            xx,zz = zip(*(at(q,r) for q in (u,u1) for r in (v,v1)))
            x0,x1,z0,z1 = np.min(xx,0),np.max(xx,0),np.min(zz,0),np.max(zz,0)
        px,pz = (x0+x1)*.5,(z0+z1)*.5
        sx,sz = (x1-x0)*.5+apron,(z1-z0)*.5+apron
        keep = np.ones(top.shape,bool)
        if origin<0:
            keep = np.maximum(abs(px-span*.5)+sx,abs(pz-span*.5)+sz) >= span*.5+terrain.rings*pitch
        pieces.append(np.stack([px[keep],pz[keep],sx[keep],sz[keep],top[keep]],axis=0))

    tiles(terrain.inside,pitch,.5*pitch,72.)
    rows = terrain.rings+1
    for side in range(4):
        tiles(terrain.belt[rows*side:rows*(side+1)],0.,0.,72.,side)
    tiles(terrain.ridge,2.5*pitch,-2.*span+2.5*pitch,160.)
    return np.concatenate(pieces,axis=1)


def framed_camera(camera):
    """Match the axial pullback in blast::world_bindings::parse_cameras (dm)."""
    axis = np.subtract(camera[:3], camera[3:6]).astype(float)
    if camera[6] <= 0. or axis[1] <= 0.:
        return tuple(camera)
    length = np.linalg.norm(axis)
    up_y = np.hypot(axis[0], axis[2])/length
    clearance = camera[6]*.5*up_y + 24.
    if clearance <= axis[1]:
        return tuple(camera)
    pullback = min(clearance/axis[1]-1., max(0., 18000./length-1.))
    return (*map(float, camera[:3]+axis*pullback), *camera[3:])


def local_near(camera, boxes, aspect=16./9.):
    """Furthest point behind the eye inside both terrain bounds and the view."""
    v = np.subtract(camera[:3],camera[3:6]).astype(float)
    v /= np.linalg.norm(v)
    level,down = np.hypot(v[0],v[2]),v[1]
    if down<=.46 or not camera[6]:
        return 1.
    half = .5*camera[6]
    px,pz,sx,sz,top = boxes
    if level<1.e-6:
        return float(min(1.,camera[1]-top.max()-16.))
    nx,nz = v[0]/level,v[2]/level
    x,z = px-camera[0],pz-camera[2]
    h = x*nx+z*nz
    r = sx*abs(nx)+sz*abs(nz)
    many = top+16.-camera[1]
    cross = abs(x*nz-z*nx)-sx*abs(nz)-sz*abs(nx)-half*aspect
    low = (h-r)*down-many*level-half
    upper = np.minimum(np.minimum((many+half*level)/down,(h+r+half*down)/level),
                       (h+r)*level+many*down)
    distance = np.maximum(cross,low)
    weight = clip(1.-distance/132.)
    pitch = clip((down-.46)/.055)
    extension = np.maximum(0.,1.+upper)*weight*weight*(3.-2.*weight)
    return float(1.-pitch*pitch*(3.-2.*pitch)*extension.max(initial=0.))


def clip_near(camera, top, extent, bounds=None, aspect=16./9.):
    """Mirror blast::landscape_clip, including the artist-authored horizon (dm)."""
    height = camera[6]
    v = np.subtract(camera[3:6], camera[:3]).astype("d")
    down = -v[1]/np.linalg.norm(v)
    if not height or down <= 0. or top <= 0.:
        return 1.
    if bounds is not None:
        return local_near(camera,bounds,aspect)
    zoom = clip((height/extent-.19)/.27)
    delta = camera[1] - .5*height*np.sqrt(max(0.,1.-down*down)) - top - 16.
    extra = np.clip(1.-delta/max(.25,down),0.,1.65*height)
    return float(1.-zoom*zoom*(3.-2.*zoom)*extra)


def footprint(camera, size, grid, near):
    x, y, z = grid
    row, col, distance = terrain_repeats.projected_pixels(camera, size, x, y, z)
    inside = ((distance >= near) & (row >= -.5) & (col >= -.5)
              & (row < size[1]-.5) & (col < size[0]-.5))
    return spans(inside)


def read_relief(raw):
    """Validate the survey before any camera projection or horizon test."""
    planes = terrain_repeats.unpack(raw)
    fine, outer, belt = (altitude(layer) for layer in (planes[0,...,2:], planes[11], planes[13]))
    if fine.shape != (625,625):
        raise ValueError("This spatial review requires the 1 km proving ground")
    ridge = world_survey.terrain_crags.decode(planes[18:22], outer) if len(planes) >= 22 else None
    relief = terrain_horizon.Relief(fine, outer, belt, ridge)
    top = float(max(outer.max() if ridge is None else ridge.max(), belt.max(), fine.max()))
    return planes, relief, top


def build(path, batches):
    """Match the exact packed fields, camera, size and layout verified by the viewer."""
    raw = Path(path).read_bytes()
    stamp = sha256(raw).hexdigest()
    for batch in batches:
        for key, (_, b) in batch.items():
            if b["survey"] != stamp or b["source"] != "scene" or b["camera"] is None:
                raise ValueError(f"Unverified atlas terrain or camera for {key}")
    planes, relief, top = read_relief(raw)
    bounds = clip_tiles(relief)
    fine, outer = relief.inside, relief.outer
    cell = world_survey.PITCH
    field = cell*len(fine)
    width = 250
    files, maps, grids = {}, [], []
    for scale, layer, title in ((1,fine,"Полигон"),(5,outer,"С хребтом")):
        size = scale*field
        origin = (field-size)/2.
        axis = (np.arange(width, dtype="f")+.5)*(size/width) + origin
        x, z = np.meshgrid(axis,axis)
        grids.append((x, relief.at(x/cell,z/cell), z))
        raw_image = chart(layer, scale*cell, planes if scale==1 else None)
        digest = sha256(raw_image).hexdigest()
        name = "map-"+digest[:24]+".jpg"
        files[name] = raw_image
        maps.append(dict(title=title, image=name, sha256=digest, origin=origin, size=size))

    poses, lookup, indices = [], {}, []
    for batch in batches:
        row = []
        for _, b in batch.values():
            camera = framed_camera(b["camera"])
            size = tuple(map(int, b["dimensions"].split(",")))
            key = (tuple(camera),size)
            if key not in lookup:
                near = clip_near(camera,top,field,bounds,size[0]/size[1])
                regions = [footprint(camera,size,g,near) for g in grids]
                view = np.subtract(camera[3:6],camera[:3])
                pitch = np.degrees(np.arctan2(-view[1],np.hypot(view[0],view[2])))
                lookup[key] = len(poses)
                poses.append(dict(x=camera[3], z=camera[5], pitch=round(float(pitch),1),
                                  regions=regions))
            row.append(lookup[key])
        indices.append(row)
    data = dict(survey=stamp, grid=width, maps=maps, poses=poses, indices=indices)
    return data, files


def publish(out, files):
    for name, data in files.items():
        world_files.publish(out/name,data)
