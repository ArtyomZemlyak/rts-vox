"""Common running gear, interchangeable glacis and two purpose-built gun assemblies."""
import numpy as np
from aaa_fleet_mesh import SIGNS, TAU, QUAD, UV


def tracks(m,s,spg):
    y = 6.14*s
    # Return and working run on a continuous, rounded racetrack.
    a,r,z = 11.6,2.14,2.42
    m.box(0,y,z,2*a,3.01,3.86,"rubber",.5)
    for end in SIGNS:
        m.tube((end*a,4.59*s,z),(end*a,7.58*s,z),2.02,"rubber",segments=16)
    for j,x in enumerate(np.linspace(-a,a,7)):
        end = j in (0,6)
        for lo,hi,radius,mat in [(7.12,7.65,1.88,"rubber"),(7.61,7.72,1.59,"steel"),
                                 (7.69,7.77,1.45,"dark"),(7.76,7.89,.77,"gun")]:
            m.tube((x,s*lo,z),(x,s*hi,z),radius,mat,segments=12 if radius<1 else 16)
        m.bolt((x,s*7.85,z),(x,s*7.98,z),.47,"bronze" if end else "steel",8)
        for t in np.arange(8)*TAU/8:
            u,v = np.cos(t),np.sin(t)
            c,h = x+1.12*u,z+1.12*v
            m.bolt((c,7.76*s,h),(c,7.86*s,h),.126,"steel" if end else "gun")
            if end:
                m.beam((x+1.43*u,s*7.72,z+1.43*v),(x+1.86*u,s*7.72,z+1.86*v),
                       .41,.21,"gun",.04,up=(0,1,0))
    def shoe(cx,cz,t):
        u,v = np.cos(t),np.sin(t)
        for h,w,d,mat in [(0,3.47,.34,"gun"),(.172,3.17,.142,"steel")]:
            x = cx-h*v
            zz = cz+h*u
            # The raised cross rib runs transverse to travel.
            m.beam((x,y-w/2,zz),(x,y+w/2,zz),.84 if not h else .23,d,mat,.045,up=(-v,0,u))
    for sign in SIGNS:
        for x in np.linspace(-11.15,11.15,25):
            shoe(x,z+r*sign,0 if sign==1 else np.pi)
        for angle in (np.arange(8)+.5)*np.pi/8:
            shoe(sign*(a+r*np.sin(angle)),z+r*np.cos(angle),-sign*angle)
    # Faceted side armour with recessed attachment rails, individual removable skirts.
    m.box(0,6*s,5.04,26.12,3.83,.77,"gun")
    for j in range(6):
        x = -10.83+j*4.32
        h = 2.03 if spg else 2.91
        m.box(x,6.17*s,5.93,4.18,3.48,1.27,"dark" if j%3==0 else "plate",.3)
        m.box(x,7.76*s,5.38,4.09,.43,h,"plate" if j!=4 else "slab",.16)
        edge = 5.38-h/2
        m.box(x,s*7.93,edge+.23,3.76,.12,.17,"gun",.046)
        for dx in (-1.6,1.6):
            m.bolt((x+dx,7.94*s,6.1),(x+dx,8*s,6.1),.115,"steel")
        if j==4:
            for d in SIGNS:
                m.beam((x-.59,7.98*s,5.38+d*.62),(x+.54,7.98*s,5.38),.035,.25,"iff")
        elif j==1:
            panel = np.array([(x+dx*s,s*7.992,5.45+dz) for dx,dz in
                              [(1,-.8),(-1,-.8),(-1,.8),(1,.8)]])
            m.faces(panel[QUAD],"mark",uv=(UV*[1,-1]+[0,1])[QUAD])
        if j in (0,1,5):
            m.box(x,6.09*s,6.6,3.72,2.75,.22,"inset",.08)
        else:
            for dx in (-1,1):
                m.box(x+dx,6.23*s,6.66,1.74,2.75,.31,"plate",.13)


def chassis(m,spg):
    split = 9 if spg else 10
    m.deck([(1.45,-11,11,4.8,1.5),(3.75,-13.5,13.3,5.32,1.9),
            (5.83,-13.4,14.4,6.22,1.59),(6.35,-13.05,14.32,6.13,1.44),
            (split-1.11,-11.6,7.14,4.73,1.55),(split-.89,-11.31,6.9,4.5,1.42)],
           "plate",{0:"dark",1:"gun",2:"steel",4:"dark"})
    for s in SIGNS:
        tracks(m,s,spg)
        # Sloped applique strip and latches along the hull shoulder.
        for i in range(6):
            x = -9.43+i*3.23
            a,b = (x,6.21*s,6.46),(x,4.76*s,split-1.11)
            m.beam(a,b,3.10,.36,"dark" if i in (0,1) else "plate",.11)
            for dx in (-1.24,1.24):
                m.bolt((x+dx,5.56*s,(split+5.35)*.5),
                       (x+dx,5.75*s,(split+5.35)*.5+.13),.112)
            if i<2:
                for dy in (.28,.55,.82):
                    c = (1-dy)*np.array(a)+dy*np.array(b)+[0,.13*s,.145]
                    m.box(*c,2.52,.23,.22,"gun",.07)
        # Banked glacis, with irregular stagger between the ERA rows.
        for j in range(3):
            for i in range(3):
                x = 8.19+2.18*i
                y = s*(.81+1.58*j)
                rise = (split-7.46)/7.18
                z = 6.47+(14.32-x)*rise
                m.beam((x-.99,y,z+rise),(x+.99,y,z-rise),1.48,.46,
                       "slab" if i==0 and j==2 else "plate",.15)
                for k in SIGNS:
                    a = x+.69*k
                    h = z+.206-.69*k*rise
                    m.bolt((a,y+.43*s,h),(a+.03,y+.43*s,h+.11),.105)
        m.box(12.54,s*5.96,6.76,1.58,2.47,.93,"gun",.24)
        m.box(13.35,s*5.96,6.77,.16,1.88,.42,"well")
        m.box(13.46,s*5.96,6.76,.1,1.51,.18,"ice")
        m.box(-13.14,4.27*s,5.74,.65,1.46,.75,"gun")
        m.box(-13.5,4.27*s,5.8,.12,1.02,.27,"red")
        # Engine exhaust, fan shutters, clamps and lift eyes.
        for i in range(7):
            x = -11.15+i*.74
            m.box(x,s*2.52,split-.84,.64,3.62,.29,"gun")
            m.box(x-.08,s*2.52,split-.66,.24,3.51,.15,"steel")
        for j in range(6):
            m.box(-13.44,s*1.95,4.14+j*.34,.45,3.64,.18,"gun")
        m.tube((13.26,3.64*s,4.61),(13.26,4.14*s,4.61),.65,"steel",.36,12)
        if spg:
            m.beam((-9.35,s*4.06,5.59),(-14.69,s*4.06,1.61),1.05,1.02,"gun",.16)
            m.tube((-10,s*4.06,6.45),(-14.7,s*4.06,2.71),.37,"steel",segments=12)
            m.beam((-14.4,s*4.06,3.3),(-15.53,s*4.06,.53),4.34,.66,"dark",.18)
            for d in (-1,0,1):
                m.beam((-14.74,s*4.06+1.6*d,3.26),(-15.74,s*4.06+1.6*d,.54),.24,.32,"steel")
            m.box(-15.56,s*4.06,.48,.76,4.71,.59,"bronze",.16)
    m.bearing(split,4.42 if not spg else 3.78)


def gun(m,spg):
    # Shared breech axis, separate thermal sleeve and hydraulic recovery hardware.
    def at(x,y=0,z=0):
        return (x,y,(10.65+.188*x if spg else 12.59+.027*x)+z)
    def shaft(lo,hi,r,mat,inner=0):
        m.tube(at(lo),at(hi),r,mat,inner,20)
    start = -.54 if spg else 4.12
    shaft(start,6.17,1.13 if spg else .92,"gun")
    shaft(5.89,13.45,.71 if spg else .51,"steel")
    for lo,hi,r,mat in [(6.13,6.54,.88,"dark"),(6.51,9.12,.716,"plate"),
                         (9.17,10.77,.854,"gun"),(9.27,9.48,.88,"steel"),
                         (10.51,10.73,.88,"steel"),(10.82,13.22,.642,"dark")]:
        shaft(lo,hi,r*(1.15 if spg else 1),mat)
    for x in (7.35,8.52,11.21,12.58):
        shaft(x,x+.112,.83 if spg else .73,"gun")
    r = 1.03 if spg else .84
    # Actual open lateral slots between annular baffles and longitudinal bridges.
    for x in (13.16,13.93,14.7,15.47):
        shaft(x,x+.28,r,"gun" if x<15 else "steel",.44)
    for s in SIGNS:
        m.beam(at(13.19,0,s*r*.84),at(15.69,0,s*r*.84),r*1.28,r*.34,"dark",.08)
        if spg:
            for lo,hi,d,mat in [(-2,3.37,.58,"gun"),(3.28,7.47,.39,"steel"),
                                (6.83,7.71,.56,"dark"),(2.84,3.3,.62,"bronze")]:
                m.tube(at(lo,s*1.33),at(hi,s*1.33),d,mat,segments=14)
            m.beam(at(-1,s*1.13,-1),at(7.46,s*1.13,-.72),.73,.54,"plate",.13)
            m.beam(at(7.21,s*1.52,-.65),at(7.21,s*.44,-.65),.61,.62,"gun",.1)


def build(m,spg):
    chassis(m,spg)
    if spg:
        m.deck([(9.03,-9.6,4.21,3.69,1.38),(10.12,-10.65,4.93,4.26,1.42),
                (11.94,-10.51,3.43,4.17,1.64),(12.97,-9.87,.56,3.36,1.12)],
               "plate",{0:"gun",2:"slab"})
        m.box(-3.67,0,12.84,6.62,4.1,1.51,"dark",.48)
        for i in range(5):
            m.box(-6.43+i*1.3,0,13.61,1.18,3.71,.38,"inset",.14)
        for s in SIGNS:
            m.tube((.5,2.54*s,10.97),(.5,4.63*s,10.97),1.44,"gun",segments=18)
            m.tube((.5,4.55*s,10.97),(.5,4.82*s,10.97),1.09,"steel",.64,16)
            for i in range(4):
                x = -9.32+1.72*i
                m.box(x,4.13*s,11.56,1.63,1.46,3.47,"dark",.26)
                m.box(x,4.74*s,11.59,1.49,.43,2.91,"plate",.16)
                m.box(x,4.89*s,12.59,1.43,.2,.29,"bronze")
                m.box(x,4.97*s,11.3,.81,.11,.44,"iff" if i==1 else "gun")
            for h in (10.41,11.35,12.29):
                m.box(-10.59,1.79*s,h,1.11,3.19,.82,"inset")
    else:
        m.deck([(10.04,-6.85,5.61,4.31,1.7),(10.84,-7.26,6.73,5.05,1.94),
                (12.51,-7.04,6.33,5.17,2.03),(14.21,-6.12,4.51,4.12,1.73),
                (14.44,-5.87,4.25,3.93,1.61)],"plate",{0:"dark",3:"slab"})
        m.box(-6.71,0,12.34,2.44,8.22,3.46,"dark",.42)
        for j in range(6):
            m.box(-7.93,(j-2.5)*1.3,12.28,.6,1.19,2.74,"plate",.14)
            m.box(-8.27,(j-2.5)*1.3,12.74,.18,.76,.41,"steel")
        for s in SIGNS:
            for j in range(4):
                x = -4.43+2.26*j
                m.beam((x,5.09*s,11.12),(x,4.52*s,13.92),2.12,.65,
                       "slab" if j==3 else "dark",.19)
                m.box(x,s*5.39,11.69,1.94,.17,.23,"iff" if j==2 else "steel")
            m.beam((3.91,s*3.93,13.39),(6.13,s*1.66,12.26),1.44,1.33,"plate",.3)
            m.box(4.54,2.17*s,13.83,.61,1.31,.42,"gun")
            m.box(4.86,2.17*s,13.84,.12,.87,.17,"blue")
        for lo,hi,r,mat in [(14.38,14.74,1.68,"gun"),(14.71,15.25,1.39,"dark"),
                             (15.22,15.5,1.48,"plate"),(15.5,15.63,1.12,"inset")]:
            m.tube((-1.87,-1.86,lo),(-1.87,-1.86,hi),r,mat,segments=20)
        for t in np.arange(10)*TAU/10:
            x,y = np.cos(t),np.sin(t)
            m.beam((-1.87+x*1.37-y*.29,-1.86+y*1.37+x*.29,14.98),
                   (-1.87+x*1.37+y*.29,-1.86+y*1.37-x*.29,14.98),.16,.22,"blue")
        m.box(.55,1.83,14.66,3.71,2.58,.55,"inset",.21)
        m.box(1.81,1.83,15.13,1.41,2.32,.93,"dark",.2)
        m.box(2.54,1.83,15.14,.11,1.71,.51,"well")
        m.box(2.61,1.83,15.14,.07,1.51,.29,"ice")
        m.tube((-5.4,3.92,13.41),(-5.4,3.92,14.46),.29,"gun",segments=10)
        m.beam((-5.4,3.92,14.41),(-7.34,4.29,15.91),.089,.091,"steel")
    gun(m,spg)
