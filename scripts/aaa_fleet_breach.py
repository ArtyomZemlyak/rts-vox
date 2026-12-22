"""Studio demonstration of owner removal and the exposed torn metal rim.

All edits are on proof-only copies. In the game the renderer builds the wound
from live neighbours; neither the hole nor the debris belongs in the asset.
"""
import numpy as np
from aaa_fleet_mesh import SIGNS, QUAD, UV
from aaa_fleet_surface import uv_tile
from aaa_hero_mesh import unit


def impact(frame,hit):
    grid = frame["grid"].T
    cells = np.argwhere(frame["grid"])[:,::-1]
    center = np.array(hit[:3])
    rng = np.random.default_rng(814)
    removed = np.linalg.norm(cells+.5-center,axis=1) < hit[3]+rng.uniform(-.52,.52,len(cells))
    t = frame["mesh_triangles"]
    kept = t[~removed[t["o"]]]
    v = frame["mesh_vertices"]
    vertices, faces = [v], [kept]
    index = len(v)
    empty = np.zeros_like(grid,bool)
    empty[tuple(cells[removed].T)] = True
    # Close faces on surviving cells only. Crease each edge towards a jagged,
    # recessed centre, with a thin strip of exposed bright alloy at the fold.
    for axis in range(3):
        for sign in SIGNS:
            n = np.eye(3)[axis]*sign
            u = np.eye(3)[(axis+1)%3]
            b = np.cross(n,u)
            neighbor = np.roll(empty,-sign,axis=axis)
            neighbor.swapaxes(0,axis)[-1 if sign>0 else 0] = False
            ids = np.flatnonzero(~removed & neighbor[tuple(cells.T)])
            if not len(ids):
                continue
            origin = (cells[ids]+.5+.5*n)[:,None,:]
            xy = (UV-.5)@np.stack((u,b))
            outer = origin+xy
            fold = origin+.81*xy+rng.uniform(-.13,.28,(len(ids),4,1))*n
            inner = origin+.59*xy-rng.uniform(.14,.37,(len(ids),4,1))*n
            for k in range(9):
                if k==8:
                    ring,mat = inner,"hot" if rng.random()<.14 else "well"
                else:
                    a,c,mat = (outer,fold,"gun") if k<4 else (fold,inner,"bronze")
                    j = k%4
                    ring = np.stack((a[:,j-1],a[:,j],c[:,j],c[:,j-1]),1)
                buf = np.zeros((len(ids),4,12),"f")
                buf[:,:,:3] = ring
                tangent = unit(ring[:,1]-ring[:,0])
                buf[:,:,3:6] = unit(np.cross(tangent,ring[:,3]-ring[:,0]))[:,None]
                buf[:,:,6:8] = uv_tile(mat,UV)
                if k==8:
                    buf[rng.random(len(ids))<.09,:,6:8] = uv_tile("hot",UV)
                buf[:,:,8:11] = tangent[:,None]
                buf[:,:,11] = -1
                tris = np.zeros((len(ids),2),t.dtype)
                tris["v"] = index+4*np.arange(len(ids))[:,None,None]+QUAD
                tris["o"] = ids[:,None]
                faces.append(tris.ravel())
                vertices.append(buf.reshape(-1,12))
                index += 4*len(ids)
    if not removed.any() or len(faces)==1:
        raise ValueError("Impact missed the body")
    return np.concatenate(vertices),np.concatenate(faces)
