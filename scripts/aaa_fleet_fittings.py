"""Machined fittings in cell coordinates. Local axes are nose, port, up."""
import numpy as np
from aaa_fleet_mesh import SIGNS, QUAD, UV, TAU
from aaa_hero_mesh import unit
from vxm2_compile import ENERGY_SHIELD_FLAG


def turn(m,origin,axis,profile,segments=32):
    """Surface of revolution. Each finish covers the interval ending at that station."""
    w = unit(np.array(axis,float))
    u = unit(np.cross(np.eye(3)[np.argmin(abs(w))],w))
    v = np.cross(w,u)
    a = TAU*np.arange(segments+1)[:,None]/segments
    radial = np.cos(a)*u+np.sin(a)*v
    for (z,r,_),(h,s,mat) in zip(profile,profile[1:]):
        if not mat:
            continue
        lo,hi = origin+w*z+r*radial,origin+w*h+s*radial
        quad = np.stack((lo[:-1],lo[1:],hi[1:],hi[:-1]),1)
        ix = QUAD if min(r,s)>0 else QUAD[[int(r==0)]]
        m.faces(quad[:,ix],mat)


def plaque(m,x,y,z,w,h,side):
    p = [(x+dx*side*w/2,y,z+dz*h/2) for dx,dz in ((1,-1),(-1,-1),(-1,1),(1,1))]
    m.faces(np.array(p)[QUAD],"mark",uv=(UV*[1,-1]+[0,1])[QUAD])


def chevron(m,x,y,z,size):
    for d in SIGNS:
        m.beam((x-.46*size,y,z+.48*d*size),(x+.35*size,y,z),.05*size,.19*size,"iff",.015)


def cap(m,x,y,z,r,h,rows=9,n=36):
    """Hex-field HFX1 surface with continuous, pole-safe azimuthal coordinates."""
    a = TAU*np.arange(n+1)/n
    b = np.linspace(0,np.pi/2,rows+1)[:,None]
    radial = np.stack((np.cos(a),np.sin(a)),1)
    sphere = np.dstack((np.sin(b)[...,None]*radial,np.broadcast_to(np.cos(b),(rows+1,n+1))))
    st = .5+.49*(b*2/np.pi)[...,None]*radial
    def triangulate(arr):
        q = np.stack((arr[:-1,:-1],arr[1:,:-1],arr[1:,1:],arr[:-1,1:]),2)
        return np.concatenate((q[0,:,QUAD[0],:].transpose(1,0,2),
                               q[1:,:,QUAD,:].reshape(-1,3,arr.shape[-1])))
    scale = np.array([r,r,h])
    m.faces(triangulate(sphere*scale+[x,y,z]),"shield_dome",triangulate(unit(sphere/scale)),
            triangulate(st),ENERGY_SHIELD_FLAG)


def rail(m,x,end,y,z,r):
    """Paired insulated jaws enclosing a suspended, luminous accelerator spine."""
    m.tube((x,y,z),(x+1.35*r,y,z),1.32*r,"gun",segments=20)
    m.tube((x+.85*r,y,z),(x+1.46*r,y,z),1.18*r,"steel",.74*r,20)
    m.tube((x+1.3*r,y,z),(end-.47*r,y,z),.19*r,"ice",segments=10)
    for d in SIGNS:
        def bar(a,b,dz,width,height,mat):
            m.beam((a,y,z+d*dz*r),(b,y,z+d*dz*r),width*r,height*r,mat,.09*r)
        bar(x+.92*r,end,.66,1.08,.56,"gun")
        bar(x+1.22*r,end-.07*r,.38,.97,.115,"blue")
        bar(x+1.36*r,end-.1*r,.325,.69,.072,"ice")
        bar(end-1.42*r,end-.06*r,.86,1.34,.52,"plate")
        bar(end-.33*r,end,.83,1.39,.62,"steel")
        for a in np.linspace(x+1.56*r,end-1.78*r,4):
            bar(a-.12*r,a+.12*r,.78,1.23,.57,"bronze")
            for s in SIGNS:
                m.bolt((a,y+s*.58*r,z+d*.77*r),(a,y+s*.68*r,z+d*.77*r),.098*r)
        bar(x+1.05*r,end-1.65*r,1.01,.54,.15,"dark")
    for s in SIGNS:
        m.box(end-.84*r,y+s*.62*r,z,.67*r,.15*r,1.58*r,"gun")
        m.box(end-.84*r,y+s*.71*r,z,.26*r,.053*r,1.02*r,"blue")
