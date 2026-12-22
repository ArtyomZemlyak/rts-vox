"""Nimbus-H. Fair a pair of variable-section shells through the concept's chines."""
import numpy as np
from scipy.interpolate import PchipInterpolator

from aaa_fleet_mesh import SIGNS, QUAD, unit


def shell(m, stations, count, turret=False):
    """Split at the sheer line. The narrow, inset light guides follow the shoulder."""
    stations = np.asarray(stations)
    profile = PchipInterpolator(stations[:,0],stations[:,1:])
    xs = np.linspace(stations[0][0],stations[-1][0],count)
    xs = np.unique(np.r_[xs, [s[0] for s in stations[1:-1]]])
    def point(x,a):
        w,z,h,d = np.moveaxis(profile(x),-1,0)
        c = np.cos(a)
        y = np.sin(a)*w
        z = z+np.sign(c)*abs(c)**.86*np.where(c>=0,h,d)
        return np.stack((x,y,z),-1)
    def roof(x,y):
        return point(x,np.arcsin(y/profile(x)[0]))[2]
    for side in SIGNS:
        # Longitudinal UV along the fairing, transverse UV along its curved section.
        for bottom in (False,True):
            t = np.linspace(0,np.pi/2,12 if bottom else 17)
            angles = np.repeat(t[None,:],len(xs),axis=0)
            if not bottom:
                g = (.68 if turret else .56)+.19*np.sin(xs*.33+.7)
                g -= .24*np.exp(-((xs-(4 if turret else 10))/3.5)**2)
                g += .55*np.exp(-((xs-(5.7 if turret else 12.9))/1.3)**2)
                gap = (.055 if turret else .032)
                angles = np.column_stack(((g-gap)[:,None]*np.linspace(0,.85,7),
                                          g-gap,g,g+gap,g+gap*2,
                                          (g+gap*2)[:,None]+(np.pi/2-g-gap*2)[:,None]*np.linspace(.1,1,8)))
            x = np.broadcast_to(xs[:,None],angles.shape)
            a = side*(np.pi-angles if bottom else angles)
            p = point(x,a)
            dx = point(x+.0005,a)-point(x-.0005,a)
            da = point(x,a+.0001)-point(x,a-.0001)
            n = unit(np.cross(dx,da))
            n[:,-1] = unit(n[:,-2]+[0,side*.4,0])
            u = (x-xs[0])/(xs[-1]-xs[0])
            uv = np.stack((u, .5+side*.30*angles),-1)
            def band(data,j):
                q = np.stack((data[:-1,j],data[1:,j],data[1:,j+1],data[:-1,j+1]),1)
                if (side<0) != bottom:
                    q = q[:,::-1]
                return q[:,QUAD].reshape(-1,3,data.shape[-1])
            for j in range(a.shape[1]-1):
                mat = ("dark" if j>=9 else "gun") if bottom else {
                    7:"well",8:"blue",9:"dark",17:"dark"}.get(j,"plate")
                m.faces(band(p,j),mat,band(n,j),band(uv,j))
    # Close the blunt afterbody and the beaked nose.
    for x,s in ((xs[0],-1),(xs[-1],1)):
        a = np.arange(64)*np.pi/32
        r = point(np.full_like(a,x),a)
        center = np.broadcast_to([x,0,profile(x)[1]],r.shape)
        if s>0:
            r = r[::-1]
        m.faces(np.stack((center,r,np.roll(r,-1,0)),1),"dark")
    return roof


def build(m):
    roof = shell(m,[(-16.8,.66,5.15,.36,.52),(-15.9,1.96,5.05,.65,.82),
                    (-12,3.54,4.35,1.08,1.42),(-9,6.1,3.95,1.98,2.1),
                    (-5,10.18,3.77,3.06,2.8),(.55,11.98,3.74,3.92,3.36),
                    (5.8,11.35,3.66,3.56,3.24),(10,8.48,3.6,2.57,2.7),
                    (12.7,5.12,3.63,1.67,1.91),(13.85,2.77,3.6,1.02,1.22),
                    (14.3,.23,3.61,.18,.21)],40)
    m.bearing(8,3.84)
    cap = shell(m,[(-6.8,.34,9.21,.2,.16),(-5.65,2.84,9.38,.69,.64),
                   (-2,5.24,9.56,1.12,1.16),(1,5.38,9.46,1.14,1.23),
                   (4.1,3.93,9.18,1.14,1.01),(5.5,2.3,9.16,.83,.68),
                   (5.94,.76,9.16,.52,.45)],24,True)
    # Recessed transom, dark throat and paired flush gravitic drive pods.
    for a,b,r,inner,mat in [(-16.95,-15.52,.88,.64,"gun"),(-16.93,-16.71,.69,.54,"blue"),
                            (-16.86,-16.61,.53,0,"ice")]:
        m.tube((a,0,5.02),(b,0,5.02),r,mat,inner,32)
    for s in SIGNS:
        for x,y,z in [(4.6,6.5,1.0),(-4.2,5.55,1.31)]:
            for a,b,r,inner,mat in [(-.6,.57,1.91,0,"dark"),(-.68,-.54,1.78,1.4,"steel"),
                                   (-.71,-.58,1.43,1.07,"ice"),(-.67,-.54,1.08,0,"blue")]:
                m.tube((x,s*y,z+a),(x,s*y,z+b),r,mat,inner,14)
        # Flush four-cell shoulder array. Project each constant-width hatch onto the deck.
        def patch(x0,x1,y0,y1,lift,mat):
            xy = [(x0,y0),(x1,y0),(x1,y1),(x0,y1)][::s]
            m.quad([(x,s*y,roof(x,y)+lift) for x,y in xy],mat)
        for i in range(4):
            x = -3.64+i*.97
            patch(x,x+.97,4.1,6.31,.14,"well")
            patch(x+.083,x+.89,4.22,6.17,.179,"inset")
            patch(x+.16,x+.81,4.36,5.99,.212,"slab")
            patch(x+.24,x+.72,5.87,5.95,.233,"iff")
        for i in range(8):
            x = -11.9+i*.42
            patch(x,x+.31,.8,1.78,.036,"gun")
            patch(x+.05,x+.13,.93,1.66,.063,"steel")
        # Narrow character lines and service joints.
        for x,l in ((-6.3,7.5),(7.7,9.5),(11.3,6.7)):
            for y in np.linspace(.08,l,15)[:-1]:
                d = (l-.08)/14
                patch(x,x+.049,y,y+d,.024,"dark")
        for x,y in ((5.1,2.5),(4.65,3.06)):
            z = cap(x,y)
            m.tube((x-.29,s*y,z-.22),(x+.36,s*y,z-.22),.27,"gun",segments=12)
            m.tube((x+.36,s*y,z-.22),(x+.41,s*y,z-.22),.18,"ice",segments=12)
        m.beam((3.1,s*1.72,10.13),(6.1,s*.84,9.31),.57,.82,"dark",.18)
    # Quantum bore, split ceramic rails, illuminated core and three floating collars.
    z = 9.46
    def bore(a,b,r,mat,inner=0):
        m.tube((a,0,z),(b,0,z),r,mat,inner,20)
    for a,b,r,mat,inner in [(3.2,6.5,1.04,"gun",0),(5.93,8.16,.82,"plate",0),
                            (8.05,8.38,.88,"steel",0),(8.2,14.63,.515,"gun",0),
                            (14.3,16.75,.78,"dark",.45),(16.65,16.94,.76,"steel",.45),
                            (15.82,16.74,.45,"blue",.39),(15.8,15.88,.42,"ice",0)]:
        bore(a,b,r,mat,inner)
    for x in (10.02,11.69,13.36):
        bore(x-.074,x+.074,1.07,"ice",.922)
        bore(x-.091,x+.091,1.11,"blue",1.059)
    for s in SIGNS:
        m.beam((8.4,.51*s,z),(14.6,.51*s,z),.045,.14,"blue")
        m.beam((14.73,.77*s,z),(16.51,.77*s,z),.08,.12,"ice")
        m.beam((14.22,0,z+.73*s),(16.78,0,z+.73*s),.61,.14,"plate",.04)
    m.tube((-.88,0,10.39),(-.88,0,10.81),1.81,"gun",segments=24)
    m.tube((-.88,0,10.77),(-.88,0,10.87),1.62,"steel",segments=24)
    m.dome(-.88,0,10.86,1.48,1.74)
    for s in SIGNS:
        m.beam((-2.35,s*1.81,10.31),(-2.87,s*1.94,12.43),.07,.08,"steel")
        m.tube((-2.35,s*1.81,10.27),(-2.43,s*1.83,10.91),.175,"gun",segments=10)
