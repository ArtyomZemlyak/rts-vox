"""Double the sample frequency of the static outer relief without a new binding.

The existing 8 m survey remains the reference for light receivers. Four
quadrants at 4 m share their last row and column. Their samples coincide
with the old survey at every even index. The inner 1.6 m ring is unchanged.
"""
import numpy as np
from scipy.ndimage import map_coordinates

FIELDS = tuple(tuple(f"out_{side}_{k}" for k in ("low","high","normal_x","normal_z"))
               for side in ("x0z0","x1z0","x0z1","x1z1"))


def encode(outer, sculpt, pitch, rings):
    """Sample the original landscape at half steps. Heights stay in dm."""
    if (outer is None or outer.ndim != 2 or not callable(sculpt) or rings < 1
            or not np.isfinite(pitch) or pitch <= 0):
        raise ValueError("Missing ridge coverage")
    nz,nx = outer.shape
    if (min(nz,nx) < 2 or not np.isfinite(outer).all()
            or outer.min() < 0 or outer.max() > 65535):
        raise ValueError("Invalid exterior extent")
    coarse = np.rint(outer).astype("f")
    heights = np.empty((2*nz-1,2*nx-1),dtype="f")
    # Keep temporary arrays bounded even for the 1024 x 1024 atlas.
    row = np.arange(heights.shape[1],dtype="f")*.5
    for start in range(0,len(heights),128):
        chunk = heights[start:start+128]
        col = np.arange(start,start+len(chunk),dtype="f")*.5
        a,b = np.meshgrid(row,col)
        base = map_coordinates(coarse,(b,a),order=1,mode="nearest")
        fine = sculpt(a,b)
        if (fine.shape != base.shape or not np.isfinite(fine).all()
                or fine.min() < 0 or fine.max() > 65535):
            raise ValueError("Invalid ridge height")
        # On the last detailed strip the old and new grids must agree.
        # Blend the change in frequency over 24 m beyond the join.
        r = 5.*np.maximum(np.abs((a+.5)/nx-.5),np.abs((b+.5)/nz-.5))-.5
        t = np.clip((r*max(nx,nz)-rings-3.)/15.,0.,1.)
        chunk[:] = np.rint(base+(fine-base)*t*t*(3.-2.*t))
    heights[::2,::2] = coarse
    # Compute directions before cutting into quadrants to give the two
    # copies of the shared edge identical heights and lighting normals.
    gz,gx = np.gradient(heights,2.5*pitch)
    inv = .5/np.sqrt(1.+gx*gx+gz*gz)
    data = np.stack((heights%256,np.floor(heights/256.),
                     np.rint(255.*(.5-gx*inv)),np.rint(255.*(.5-gz*inv))),axis=-1).astype("u1")
    return np.stack([data[z:z+nz,x:x+nx] for z in (0,nz-1) for x in (0,nx-1)])


def decode(tiles, coarse):
    """Validate shared edges and reconstruct the height query for light rays."""
    nz,nx = coarse.shape
    if tiles.shape != (4,nz,nx,4) or tiles.dtype != np.uint8 or min(nz,nx) < 2:
        raise ValueError("Invalid ridge quadrants")
    for a,b in ((0,1),(2,3)):
        if not np.array_equal(tiles[a,:,-1],tiles[b,:,0]):
            raise ValueError("Split vertical ridge seam")
    for a,b in ((0,2),(1,3)):
        if not np.array_equal(tiles[a,-1],tiles[b,0]):
            raise ValueError("Split horizontal ridge seam")
    grid = np.empty((2*nz-1,2*nx-1),dtype="f")
    for tile,(x,z) in zip(tiles,((0,0),(nx-1,0),(0,nz-1),(nx-1,nz-1))):
        grid[z:z+nz,x:x+nx] = tile[...,0].astype("f")+256.*tile[...,1].astype("f")
    if not np.array_equal(grid[::2,::2],np.rint(coarse)):
        raise ValueError("Ridge shifts the horizon reference heights")
    return grid
