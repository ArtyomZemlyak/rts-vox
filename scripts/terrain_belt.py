"""Vertex elevations for four widening strips just outside a surveyed map.

One additional RGBA8 plane. Texels at both ends of each row refer to the
corners. The vertex shader takes bilinear samples along the row. The same
coordinates address the CPU surface used to plant trees on a triangle.
"""
import numpy as np
from scipy.ndimage import map_coordinates


def rings(nz):
    """Last fine ring. The final row in each strip joins the outer atlas."""
    return nz//4-1 if nz//4>=12 else 0


def coordinates(z,x,nz,nx):
    """Atlas pixel indices to normalised (unclipped) map coordinates."""
    rows = nz//4
    side = z//rows
    r = (z%rows)/max(nx,nz)
    along = x/(nx-1)*(1.+2.*r)-r
    across = np.where(side%2,1.+r,-r)
    return np.where(side<2,along,across),np.where(side<2,across,along)


def encode(height, shape, pitch, sculpt=None):
    """Pack height in dm and world normal X,Z, including the side seams."""
    nz,nx = shape
    k = rings(nz)
    out = np.zeros((nz,nx,4),dtype="f")
    if height is None or k==0:
        return out
    n = max(nx,nz)
    rows = k+1
    z,x = np.indices((4*rows,nx))
    u,v = coordinates(z,x,nz,nx)
    a = nx*(.4+.2*u)-.5
    b = nz*(.4+.2*v)-.5
    coarse = map_coordinates(np.rint(height).astype("f"),(b,a),mode="nearest",order=1)
    y = coarse
    if sculpt is not None:
        fine = sculpt(a.astype("f"),b.astype("f"))
        if (fine.shape!=a.shape or not np.isfinite(fine).all()
                or fine.min()<0. or fine.max()>65535.):
            raise ValueError("Invalid height in exterior detail strips")
        # At the outermost ring the vertex shader reads plane 11 directly.
        t = np.clip((k-z%rows)/min(18.,k*.25),0.,1.)
        y = coarse+(fine-coarse)*(t*t*(3.-2.*t))
    y = np.rint(y).astype("f").reshape(4,rows,nx)
    # A row spans more ground as r increases. Its columns drift sideways,
    # so a straight gradient of the unwrapped image would tilt every normal.
    top = out[:4*rows].reshape(4,rows,nx,4)
    for side in range(4):
        r = np.arange(rows)[:,None]/n
        dim,other = (nx,nz) if side<2 else (nz,nx)
        across,along = np.gradient(y[side])
        along *= (nx-1)/(pitch*dim*(1.+2.*r))
        shift = np.linspace(-1.,1.,nx)*pitch*dim/n
        across = (across-along*shift)*n/(pitch*other)
        if side%2==0:
            across = -across
        dx,dz = (along,across) if side<2 else (across,along)
        inv = .5/np.sqrt(1.+dx*dx+dz*dz)
        top[side] = np.stack([(y[side]%256)/255.,np.floor(y[side]/256.)/255.,
                              .5-dx*inv,.5-dz*inv],axis=2)
    for i,a,j,b in [(0,0,2,0),(0,-1,3,0),(1,0,2,-1),(1,-1,3,-1)]:
        src,dst = top[i,:,a],top[j,:,b]
        src[:,2:] = .5*(src[:,2:]+dst[:,2:])
        dst[:] = src
    return out


def preview(belt,inside):
    """Unfold the belt in map coordinates, with the play area as a reference.

    The preview samples the extended rectangle at the same total image size.
    Each side has its own radial pitch for non-square maps.
    """
    if not rings(inside.shape[0]) or not np.any(belt):
        return None
    return preview_field(belt[:,:,0].astype("f")+256.*belt[:,:,1], inside)


def preview_field(values, inside):
    """Unwrap a single strip channel using the same world coordinates as height."""
    nz,nx = inside.shape
    n = max(nx,nz)
    k = rings(nz)
    if values.shape != inside.shape or not k:
        raise ValueError("Invalid exterior strip dimensions")
    pad = k/n
    z,x = np.indices((nz,nx),dtype="f")
    u = (x+.5)/nx*(1.+2.*pad)-pad
    v = (z+.5)/nz*(1.+2.*pad)-pad
    sides = np.stack((-v,v-1.,-u,u-1.))
    side = sides.argmax(axis=0)
    r = np.maximum(0.,sides.max(axis=0))
    col = ((np.where(side<2,u,v)+r)/(1.+2.*r)).clip(0.,1.)
    result = map_coordinates(values,(side*(k+1)+r*n,col*(nx-1)),order=1,mode="nearest")
    centre = map_coordinates(inside.astype("f"),(v*nz-.5,u*nx-.5),order=1,mode="nearest")
    return np.where(r>0.,result,centre)
