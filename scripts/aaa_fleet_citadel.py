"""Command citadel. Radial buttresses, observatory, flight apron and radar."""
import numpy as np
from aaa_fleet_mesh import SIGNS, TAU, QUAD, UV


def rotate(m,start,angle):
    c,s = np.cos(angle),np.sin(angle)
    rot = np.array([[c,s,0],[-s,c,0],[0,0,1]])
    for p,n,*_ in m.extra[start:]:
        p[:] = p@rot
        n[:] = n@rot


def octagon(m,levels,mat,trim=None):
    m.deck([(z,-w,w,w,w*.586) for z,w in levels],mat,trim)


def mast(m):
    # Offset telescoping tower, triangulated braces, rotating surveillance array.
    x,y = -10.37,5.4
    for a,b,r,mat in [(10.5,16.3,1.81,"gun"),(16.1,17.1,2.13,"steel"),
                      (17.1,21.6,1.03,"dark"),(21.3,22.2,1.42,"bronze"),
                      (22.2,26.4,.51,"steel"),(26.4,29.52,.12,"gun"),
                      (29.41,29.87,.21,"red")]:
        m.tube((x,y,a),(x,y,b),r,mat,segments=12)
    for s in SIGNS:
        m.beam((x+1.47*s,y,16.91),(x+.68*s,y,21.9),.43,.61,"plate")
        m.beam((x,y+s*1.52,16.96),(x,y+.32*s,22.4),.45,.42,"plate")
    m.box(x,y,25.61,1.22,8.52,2.04,"gun",.34)
    for j in range(8):
        d = j-3.5
        m.box(x+.64,y+d,25.69,.29,.88,1.64,"inset",.11)
        m.box(x+.81,y+d,25.73,.14,.67,.24,"blue" if j in (0,7) else "steel")
    for s in SIGNS:
        m.box(x,y+4.3*s,25.62,1.14,.36,1.51,"bronze")
    for y,h in ((-6.12,23.13),(-4.61,21.91)):
        m.tube((-10,y,11.31),(-10,y,17.02),.44,"gun",segments=10)
        m.tube((-10,y,16.93),(-10,y,h),.13,"steel",segments=8)
        m.tube((-10,y,h),(-10,y,h+.36),.17,"red",segments=8)


def apron(m):
    # Raised loading dock, blast doors and inset touchdown target.
    for s in SIGNS:
        m.box(12.81,s*4.8,5.42,3.54,1.52,6.41,"dark",.52)
        m.box(14.55,s*4.8,5.64,.52,1.21,5.43,"plate",.23)
        m.box(14.83,s*4.8,6.32,.19,.41,2.88,"ice")
        m.box(13.13,s*2.08,5.18,.5,4.03,5.31,"gun",.1)
        for j in range(6):
            m.box(13.41,s*2.14,3.14+j*.81,.38,3.77,.67,"inset")
    m.box(13.67,0,8.47,3.19,11.97,1.24,"plate",.36)
    m.box(15.27,0,8.43,.22,6.48,.57,"well")
    m.box(15.42,0,8.46,.11,5.62,.21,"ice")
    for j in range(5):
        m.box(15.41+j*.85,0,2.33-.198*j,.95,9.13,.37,"steel" if j==0 else "slab")
    x,y = 11.24,-11.24
    m.tube((x,y,1.98),(x,y,2.63),3.12,"dark",segments=24)
    m.tube((x,y,2.59),(x,y,2.78),3.01,"gun",segments=24)
    m.tube((x,y,2.77),(x,y,2.83),2.65,"slab",2.47,32)
    for s in SIGNS:
        m.box(x,y+.91*s,2.825,2.82,.42,.09,"slab")
        for t in SIGNS:
            m.box(x+1.97*s,y+1.97*t,2.85,.31,.31,.22,"hot")
    m.box(x,y,2.825,.39,1.88,.09,"slab")
    # Embarkation locks, safety rails and overhead floodlights.
    for s in SIGNS:
        for x in (14.84,16.75,18.75):
            m.tube((x,4.43*s,1.32),(x,4.43*s,3.8),.095,"bronze",segments=8)
        m.beam((14.66,4.43*s,3.81),(18.87,4.43*s,3.81),.19,.17,"steel")
        for y in (1.42,3.85):
            m.tube((14.81,s*y,8.94),(14.81,s*y,9.34),.41,"dark",segments=10)
            m.tube((14.81,s*y,9.34),(14.81,s*y,9.57),.27,"hot",segments=10)


def build(m):
    octagon(m,[(.03,18.64),(.32,19.74),(1.24,19.74),(1.56,19.31),
               (1.78,19.31),(2.21,18.97),(2.42,18.61)],"slab",{0:"dark",3:"gun",4:"steel"})
    octagon(m,[(2.35,13.43),(3.23,13.43),(8.64,12.05),(10.61,11.21),
               (11.36,11.21),(11.81,10.54)],"plate",{0:"gun",2:"dark",3:"steel"})
    octagon(m,[(11.61,9.6),(12.48,10.91),(13.02,10.91),(13.33,10.21),
               (15.63,10.31),(16.21,11.13),(16.79,11.13),(17.36,10.32)],
            "dark",{0:"gun",1:"plate",3:"well",4:"gun",5:"steel",6:"plate"})
    for i in range(8):
        start = len(m.extra)
        for s in SIGNS:
            # Bevelled blast deflectors on the plinth perimeter.
            m.box(19.62,s*3.86,.94,.71,7.36,1.1,"gun",.19)
            m.box(19.89,s*3.85,1.04,.19,5.27,.28,"bronze")
            m.box(19.93,s*6.79,1.02,.13,.61,.44,"ice")
        if i not in (0,7):
            # External heat exchangers with seven independent louvre blades.
            m.box(13.22,0,6.13,2.56,8.38,7.35,"dark",.65)
            m.box(14.57,0,6.31,.32,6.84,4.91,"well",.13)
            for k in range(7):
                m.beam((14.87,-3.23,4.29+.68*k),(14.87,3.23,4.29+.68*k),
                       .76,.35,"steel" if k in (0,6) else "gun",.11,up=(.42,0,1))
            for s in SIGNS:
                m.beam((16.67,4.41*s,2.58),(12.14,4.41*s,11.32),1.68,2.16,"slab",.43)
                m.beam((17.63,4.41*s,2.65),(14.21,4.41*s,9.23),.83,.58,"plate",.18)
                m.box(15.14,4.41*s,7.64,.44,1.38,.73,"iff")
                m.box(15.8,4.41*s,3.32,4.48,2.28,1.77,"dark",.42)
                m.box(17.91,4.41*s,3.29,.47,1.95,1.12,"inset")
                for d in SIGNS:
                    m.bolt((18.12,4.41*s+.63*d,3.32),(18.32,4.41*s+.63*d,3.32),.17)
                # Exposed service lines and collar clamps flanking the radiator.
                a = np.array([15.73,s*3.48,3.28])
                b = np.array([14.16,s*3.48,9.61])
                m.tube(a,b,.21,"gun",segments=10)
                for frac in (.09,.68,.89):
                    c = a+frac*(b-a)
                    m.tube(c,c+.052*(b-a),.28,"bronze" if frac==.68 else "steel",segments=8)
            m.box(13.34,0,9.81,3.42,8.44,.68,"plate",.22)
            for j in range(4):
                m.box(13.43,1.88*(j-1.5),10.18,2.85,1.71,.27,"vent")
        # Narrow recessed command glazing, shadowed by a projecting steel lintel.
        for j in range(4):
            y = (j-1.5)*1.99
            m.box(10.27,y,14.4,.38,1.85,1.91,"gun",.13)
            m.box(10.45,y,14.48,.13,1.59,1.39,"blue")
            m.box(10.54,y,14.98,.11,1.51,.17,"ice")
            m.box(10.59,y+.88,14.49,.53,.26,2.18,"steel")
        for s in SIGNS:
            m.beam((10.79,4.16*s,12.69),(10.97,4.23*s,16.44),.82,.8,"plate",.16)
            m.box(11.04,s*2.04,16.63,.37,3.83,.23,"bronze" if i%2 else "iff")
            m.box(9.11,s*1.99,17.54,2.68,3.75,.39,"inset",.12)
            m.bolt((9.88,s*3.47,17.68),(9.88,s*3.47,17.88),.17)
            # Service walk and edge beacons on each observation gallery.
            for d in (.62,3.63):
                m.tube((10.42,s*d,16.74),(10.42,s*d,18.36),.086,"gun",segments=8)
            m.beam((10.42,s*.6,18.36),(10.42,s*3.69,18.36),.15,.16,"steel",.035)
            m.box(10.43,s*2.08,17.93,.15,3.14,.11,"gun")
            m.box(10.42,s*3.69,18.41,.25,.25,.23,"hot")
        if i in (0,2,4,6):
            m.box(11.22,0,11.17,.54,3.24,2.37,"gun")
            panel = np.array([(11.52,-1.47,10.11),(11.52,1.47,10.11),
                              (11.52,1.47,12.24),(11.52,-1.47,12.24)])
            m.faces(panel[QUAD],"mark",uv=(UV*[1,-1]+[0,1])[QUAD])
        rotate(m,start,i*TAU/8)
    apron(m)
    mast(m)
    for a,b,r,inner,mat in [(17.22,17.93,8.11,0,"gun"),(17.89,18.32,7.74,0,"steel"),
                             (18.28,18.55,7.45,0,"dark"),(18.49,18.73,7.1,6.81,"ice")]:
        m.tube((0,0,a),(0,0,b),r,mat,inner,40)
    for i in range(12):
        start = len(m.extra)
        m.box(7.46,0,18.37,1.32,1.33,1.27,"plate",.27)
        m.box(7.41,0,19.02,.79,1.04,.19,"blue")
        rotate(m,start,i*TAU/12)
    m.dome(0,0,18.59,6.48,7.86)
    for a,b,r,mat in [(18.58,19.26,3.11,"dark"),(19.21,19.62,2.71,"blue"),
                      (19.57,21.91,1.54,"gun"),(21.87,22.41,1.61,"ice"),
                      (22.31,23.62,.84,"steel"),(23.55,24.31,.55,"ice")]:
        m.tube((0,0,a),(0,0,b),r,mat,segments=20)
