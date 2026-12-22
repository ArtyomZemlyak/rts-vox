"""Centred +X forward, +Z up. Dimensions are in authored cells."""
import numpy as np
from aaa_hero_mesh import Sculpt, convert, unit
from aaa_fleet_surface import uv_tile
import vxm2_compile as vx

TAU = np.pi*2
SIGNS = (-1,1)
QUAD = np.array([[0,1,2],[0,2,3]])
UV = np.array([[0,0],[1,0],[1,1],[0,1]],float)


def fracture_liner(occ, grid, p, f, uv, flags, split, vertices, triangles, *, compact=False):
    """Close clipped hollow shells with recessed, chamfered armour.

    Only the damage path needs these faces. Limit them to exposed solid cells
    whose centres lie inside all three orthographic silhouettes of the sculpt.
    """
    from aaa_measure import front_faces
    # Transparent energy is not an enclosed volume to fill with armour.
    solid = (flags & vx.ENERGY_SHIELD_FLAG)==0
    f,flags = f[solid],flags[solid]
    inside = np.ones(grid.shape,bool)
    projection = {}
    for axis in range(3):
        i,j = (axis+1)%3,(axis+2)%3
        w,h = grid.shape[i],grid.shape[j]
        xy = p[f][:,:,[i,j]]
        for sign in SIGNS:
            depth = grid.shape[axis]+1+sign*p[f,axis]
            pix,face,inv = front_faces(xy,depth,w,h)
            delta = np.stack((pix%w,pix//w),1)+.5-xy[face,0]
            bc = np.einsum("ij,ijk->ik",delta,inv[face])
            limit = np.zeros(w*h)
            limit[pix] = np.einsum("ij,ij->i",np.c_[1-bc.sum(1),bc],depth[face])
            # Transfer the finish seen from this direction to the cut face. A cut
            # cannot inherit an active emitter, shield, IFF or service stencil.
            atlas = np.zeros((w*h,2))
            st = np.einsum("ij,ijk->ik",np.c_[1-bc.sum(1),bc],uv[f[face]])
            tile = np.floor(st*4)
            neutral = (flags[face]!=0) | (tile[:,1]==0) | (tile[:,1]==3)
            st[neutral] = uv_tile("plate",[.5,.5])
            atlas[pix] = st
            index = occ[:,i]+w*occ[:,j]
            remaining = limit[index]-(grid.shape[axis]+1)-sign*(occ[:,axis]+.5)
            inside[tuple(occ.T)] &= remaining>=0
            projection[axis,sign] = atlas[index],remaining
    chunks = [vertices]
    # A corner can be rounded only toward the common intersection of all
    # incident cells. Shared coordinates stay on the exact integer plane.
    padded = np.pad((grid!=0)&inside,1)
    node_shape = tuple(np.add(grid.shape,1))
    low,high = [np.zeros((*node_shape,3),bool) for _ in range(2)]
    for d in np.ndindex(2,2,2):
        used = padded[tuple(slice(k,k+s) for k,s in zip(d,node_shape))]
        for axis,k in enumerate(d):
            (low,high)[k][...,axis] |= used
    shift = (high.astype(float)-low)*.27
    offset = len(vertices)
    for axis in range(3):
        for sign in SIGNS:
            normal = np.eye(3)[axis]*sign
            u = np.eye(3)[(axis+1)%3]
            v = np.cross(normal,u)
            neighbor = np.roll(grid,-sign,axis=axis)
            neighbor.swapaxes(0,axis)[-1 if sign>0 else 0] = 0
            ids = np.flatnonzero((inside & (neighbor==0))[tuple(occ.T)])
            if not len(ids):
                continue
            centers = occ[ids]+.5
            # Centre plate and four sloped facets. The outer skirt meets adjacent panels.
            corners = (UV-.5)@np.stack((u,v))
            corner = centers[:,None,:]+corners+.5*normal
            outer = corner+shift[tuple(corner.astype(int).transpose(2,0,1))]
            atlas,distance = projection[axis,sign]
            # Keep the liner behind the original skin and its inset lights.
            inset = np.clip(distance[ids]-.28,.05,.35)
            inner = .82*outer+.18*(centers+inset[:,None]*normal)[:,None,:]
            inner -= np.maximum(0,(inner-centers[:,None,:])@normal-inset[:,None])[:,:,None]*normal
            st = atlas[ids]
            tile = np.floor(st*4)
            st = (tile+np.clip(st*4-tile,.22,.78))*.25
            # Wide industrial shells use a single recessed face per exposed cell.
            for k in ((4,) if compact else range(5)):
                ring = inner if k==4 else np.stack((outer[:,k-1],outer[:,k],inner[:,k],inner[:,k-1]),1)
                if compact:
                    ring = outer
                a,b = ring[:,1]-ring[:,0],ring[:,3]-ring[:,0]
                attr = np.zeros((len(ids),4,12),"<f4")
                attr[:,:,:3] = ring
                attr[:,:,3:6] = unit(np.cross(a,b))[:,None,:]
                attr[:,:,6:8] = st[:,None,:]+(UV-.5)*[.058,.058 if k==4 else .003]
                attr[:,:,8:11] = unit(a)[:,None,:]
                attr[:,:,11] = -1
                chunks.append(attr.reshape(-1,12))
                for j,owner in enumerate(ids):
                    start = offset+4*j
                    layer = int(split>0 and occ[owner,1]>=split)
                    triangles.extend([(start,start+1,start+2,int(owner),layer,0),
                                      (start,start+2,start+3,int(owner),layer,0)])
                offset += len(ids)*4
    return np.concatenate(chunks),triangles


class FleetMesh(Sculpt):
    def __init__(self):
        self.extra = []
        self.center = np.empty((0,3))
        self.mat = np.array([],str)
        self.keep = np.empty(0,bool)

    @staticmethod
    def texcoords(name, coords):
        return uv_tile(name,coords)

    def faces(self, points, material, normals=None, uv=None, flags=0):
        p = np.asarray(points,float).reshape(-1,3,3)
        if uv is None:
            # Rigid face-local projection preserves aspect on machined facets.
            a,b = p[:,1]-p[:,0],p[:,2]-p[:,0]
            x = unit(a)
            y = unit(np.cross(np.cross(a,b),x))
            local = np.einsum("ijk,ilk->ijl",p-p[:,:1],np.stack((x,y),1))
            uv = .5+(local-(local.max(1)+local.min(1))[:,None]*.5)/np.maximum(
                3,np.ptp(local,axis=1).max(1))[:,None,None]
        super().faces(p,material,normals,uv,flags | (vx.TEAM_TINT_FLAG if material=="iff" else 0))

    def quad(self, p, mat, flags=0):
        p = np.asarray(p)
        coords = UV
        if mat not in ("mark","vent","inset"):
            a,b = np.linalg.norm(p[[1,3]]-p[0],axis=1)
            coords = .5+(UV-.5)*[a,b]/max(3,a,b)
        self.faces(p[QUAD],mat,uv=coords[QUAD],flags=flags)

    def box(self,x,y,z,l,w,h,mat="plate",k=.1):
        self.beam((x-l/2,y,z),(x+l/2,y,z),w,h,mat,k)

    def bolt(self,a,b,r=.105,mat="steel",segments=6):
        """Short hex fastener, with its hidden back omitted."""
        a,b = np.array(a),np.array(b)
        w = unit(b-a)
        u = unit(np.cross(np.eye(3)[np.argmin(abs(w))], w))
        v = np.cross(w,u)
        t = np.arange(segments)[:,None]*TAU/segments
        ray = r*(np.cos(t)*u+np.sin(t)*v)
        ring = np.stack((a+ray,a+np.roll(ray,-1,0),b+np.roll(ray,-1,0),b+ray),1)
        self.faces(ring[:,QUAD],mat)
        self.faces(np.stack((b+ray,b+np.roll(ray,-1,0),np.broadcast_to(b,ray.shape)),1),mat)

    def tube(self,a,b,radius,mat,inner=0,segments=16):
        # Base class bevels are in metres. Convert once, keeping the ring radii exact.
        start = len(self.extra)
        super().tube(np.array(a)*.2,np.array(b)*.2,radius*.2,mat,inner*.2,segments)
        for p,*_ in self.extra[start:]:
            p *= 5

    def deck(self,levels,mat,trim=None):
        """Tapered chamfered octagon, with independent fore/aft overhang per tier."""
        rings = []
        for z,lo,hi,w,k in levels:
            rings.append(np.array([(lo+k,-w,z),(hi-k,-w,z),(hi,-w+k,z),(hi,w-k,z),
                                   (hi-k,w,z),(lo+k,w,z),(lo,w-k,z),(lo,-w+k,z)]))
        for j,(a,b) in enumerate(zip(rings,rings[1:])):
            for i in range(8):
                self.quad([a[i-1],a[i],b[i],b[i-1]],trim.get(j,mat) if trim else mat)
        for ring in (rings[0][::-1],rings[-1]):
            xy = ring[:,:2]
            uv = .5+(xy-(xy.max(0)+xy.min(0))/2)/np.ptp(xy,axis=0).max()
            ix = [[0,j-1,j] for j in range(2,8)]
            self.faces(ring[ix],mat,uv=uv[ix])

    def bearing(self,z,r):
        for a,b,scale,mat in [(-.9,-.33,1.08,"dark"),(-.34,-.1,1.02,"steel"),
                                (-.1,0,1,"well"),(0,.27,1,"gun"),(.26,.43,1.04,"steel")]:
            self.tube((0,0,z+a),(0,0,z+b),scale*r,mat,segments=32)

    def arrays(self,dims,split):
        t,n,uv = [np.concatenate([a[i] for a in self.extra]) for i in range(3)]
        flags = np.concatenate([np.full(len(a[0]),a[3],"u1") for a in self.extra])
        p = convert(t).reshape(-1,3)+[dims[0]/2,0,dims[2]/2]
        p[np.abs(p-np.rint(p))<1e-7] = np.rint(p[np.abs(p-np.rint(p))<1e-7])
        if (p < 0).any() or (p > dims).any():
            raise ValueError(f"Outside {dims}: {p.min(0)}, {p.max(0)}")
        n,uv = convert(n).reshape(-1,3),uv.reshape(-1,2)
        f = np.arange(len(p)).reshape(-1,3)
        layers = ((p[f,1].mean(1)>=split)&bool(split)).astype("u1")
        tangent = vx.compute_tangents(p,n,uv,f)
        return p,n,uv,tangent,f,layers,flags


def exterior_skin(p,f,v,t,dims,recesses):
    """Discard buried cuts under overlapping panels.

    Measure depth against the six outer elevations. Preserve deep recesses and
    flagged surfaces independently of the depth mask.
    The damage liner adds the new faces exposed by the physical cell mask.
    """
    from aaa_measure import front_faces
    records = np.asarray(t)
    centre = v[records[:,:3],:3].mean(1)
    normal = v[records[:,:3],3:6].mean(1)
    keep = (records[:,5]!=0) | recesses(centre.T)
    scale = 5
    for axis in range(3):
        ij = [(axis+1)%3,(axis+2)%3]
        w,h = np.array(dims)[ij]*scale
        xy = p[f][:,:,ij]*scale
        u,b = np.clip((centre[:,ij]*scale).astype(int),0,[w-1,h-1]).T
        for sign in SIGNS:
            pix,face,inv = front_faces(xy,100+sign*p[f,axis],w,h)
            delta = np.stack((pix%w,pix//w),1)+.5-xy[face,0]
            bc = np.einsum("ij,ijk->ik",delta,inv[face])
            depth = np.full(w*h,-np.inf)
            depth[pix] = np.einsum("ij,ij->i",np.c_[1-bc.sum(1),bc],sign*p[f[face],axis])
            keep |= (sign*normal[:,axis]>.08)&(depth[b*w+u]-sign*centre[:,axis]<.55)
    return vx.compact_vertices(v,[tri for tri,visible in zip(t,keep) if visible])
