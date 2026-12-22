"""Induction towers. Local X runs along the turbine hall, Z is height."""
import numpy as np
from aaa_fleet_mesh import SIGNS, TAU
from aaa_fleet_fittings import turn, cap, plaque
from aaa_fleet_citadel import rotate

UP = (0,0,1)


def flux_ring(m,z):
    # Slotted annulus, suspended from a cruciform copper bus.
    turn(m,(0,0,z),UP,[(0,10,None),(0,14.7,"gun"),(.35,15,"steel"),
         (1.3,15,"dark"),(1.47,14.72,"bronze"),(2.4,14.72,"gun"),
         (2.78,14.35,"steel"),(2.78,12.41,"dark"),(2.82,11.8,"ice"),
         (3.08,11.32,"bronze"),(3.08,10,"blue"),(.4,10,"gun"),(0,10,"steel")],48)
    for i in range(24):
        start = len(m.extra)
        m.box(14.55,0,z+1.6,1.22,3.42,2.52,"plate" if i%3 else "iff",.28)
        m.box(15.21,0,z+1.68,.22,2.6,.62,"well")
        m.box(15.34,0,z+1.69,.09,1.87,.31,"ice")
        m.bolt((13.26,0,z+2.7),(13.26,0,z+3.09),.34)
        if i%6==0:
            m.box(7,0,z+1.29,11.84,2.24,2.05,"gun",.3)
            m.box(7,0,z+2.32,11.77,.76,.41,"bronze")
        rotate(m,start,i*TAU/24)


def reactor(m,large):
    r = 4 if large else 3
    top = 66 if large else 57
    m.deck([(3,-5,5,5,1),(10,-5,5,5,1),(12,-r,r,r,.6),(top,-r,r,r,.6)],"gun",{0:"plate",1:"steel"})
    for i in range(4):
        start = len(m.extra)
        m.box(r+.02,0,(top+12)/2,.4,3.7,top-12,"well")
        m.box(r+.28,0,(top+12)/2,.27,1.42,top-12,"blue")
        m.box(r+.46,0,(top+12)/2,.14,.49,top-12,"ice")
        for s in SIGNS:
            m.box(r-.3,s*(r-.55),(top+12)/2,.91,.94,top-12,"bronze")
        rotate(m,start,i*TAU/4)
    for z in ((12,26,32,47,55,62) if large else (13,18,28,33,47,52)):
        m.tube((0,0,z),(0,0,z+1.13),r*1.41,"steel",r+.2,24)
        m.tube((0,0,z+.31),(0,0,z+.82),r*1.43,"dark",r+.75,24)
    for z in ((19,38) if large else (22,41)):
        flux_ring(m,z)
    if large:
        turn(m,(0,0,0),UP,[(65,4,None),(66,4.2,"steel"),(67,3.6,"plate"),
            (67,1.4,"bronze"),(73.7,1.1,"ice"),(74.3,1.65,"blue"),(74.8,0,"steel")])
        # The field is optical. Its rim sits on the eight inclined vane heads.
        cap(m,0,0,56.15,17.2,19.5,rows=16,n=64)
    else:
        turn(m,(0,0,57),UP,[(0,3.8,None),(.69,3.8,"plate"),(1.4,2.73,"steel"),
            (1.45,1.92,"gun"),(2.16,1.57,"blue"),(2.26,0,"ice")])


def drum(m,x):
    turn(m,(x,0,0),UP,[(3.76,0,None),(3.76,5.32,"gun"),(5.1,5.32,"dark"),
        (5.6,4.87,"steel"),(8.38,4.87,"gun"),(8.74,5.1,"bronze"),(9.43,5.1,"plate"),
        (9.94,4.55,"steel"),(9.94,3.75,"dark"),(9.57,3.64,"ice"),
        (9.06,3.64,"well"),(9.06,0,"well")],40)
    for i in range(16):
        a = i*TAU/16
        c,s = np.cos(a),np.sin(a)
        m.beam((x+.48*c,.48*s,9.37),(x+3.3*c-.81*s,3.3*s+.81*c,9.37),.68,.31,"steel",.12)
        m.beam((x+4.96*c,4.96*s,5.41),(x+4.96*c,4.96*s,8.52),.68,.68,"plate",.15)
    m.bolt((x,0,9),(x,0,10.22),1.25,"bronze",14)
    for s in SIGNS:
        m.tube((x+s*2.35,0,9.29),(x+s*2.35,0,12.53),1.07,"gun",segments=16)
        for z in (10,11,12):
            m.tube((x+s*2.35,0,z),(x+s*2.35,0,z+.4),1.29,"bronze" if z!=12 else "blue",segments=12)


def hall(m):
    m.deck([(0,-38.9,38.9,17.96,2),(1.72,-38.9,38.9,17.96,2),
            (2.15,-37.4,37.4,16.3,1),(3.73,-37,37,16,1),(4,-36.6,36.6,15.7,1)],"slab",
           {1:"steel",2:"dark",3:"gun"})
    for x in range(-35,36,7):
        m.box(x,0,4.04,.59,25,.35,"steel")
        for s in SIGNS:
            m.box(x,s*17.91,1,6.6,.54,1.27,"inset")
            m.box(x,s*13.47,4.99,6.83,3,2.03,"plate",.34)
            m.box(x,s*15.05,5,5.73,.27,1.13,"dark")
            m.box(x,s*15.26,5,3.72,.17,.34,"ice" if x%2 else "iff")
    for s in SIGNS:
        drum(m,30*s)
        for y in (12.74,14.21):
            m.tube((-34,s*y,6.3),(34,s*y,6.3),.37,"bronze",segments=10)
        m.box(17*s,10*s,4.9,10.53,4.41,1.58,"well")
        for i in range(10):
            m.box((12.6+i)*s,10*s,7.23,.55,4.38,5.17,"steel",.15)
        for x in (18,22):
            m.tube((s*x,-8*s,4),(s*x,-8*s,8.79),1.22,"gun")
            for z in (5,6.7,8.27):
                m.tube((s*x,-8*s,z),(s*x,-8*s,z+.37),1.36,"blue" if z>8 else "bronze")
        for d in SIGNS:
            y = d*10.48
            def brace(z,dy=0,dx=0):
                return (s*(29-(z-5)*20/37+dx),y+d*dy,z)
            m.beam(brace(4.44),brace(42.08),3.12,4.35,"gun",.53)
            for i in range(5):
                z = 5+i*7.31
                m.beam(brace(z,.43),brace(z+6.97,.43),2.85,4.61,"plate",.46)
                m.beam(brace(z+.37,1.89),brace(z+6.46,1.89),.39,2.1,"dark",.11)
                m.beam(brace(z+.73,2.14),brace(z+5.93,2.14),.15,.62,"iff" if i==1 else "ice",.05)
                for k in (-1.52,1.52):
                    m.bolt(brace(z+1.15,1.69,k),brace(z+1.15,2.12,k),.23)
            m.tube(brace(5.5,0,-2.62),brace(41.8,0,-2.62),.44,"bronze",segments=12)
            m.box(28*s,y,5.81,7,5.14,3.57,"slab",.61)
            plaque(m,28*s,y+d*2.61,5.87,4.64,3.13,d)


def complex_base(m):
    turn(m,(0,0,0),UP,[(0,0,None),(0,37.4,"slab"),(.51,38,"slab"),
         (2.67,38,"slab"),(3.1,37.49,"steel"),(3.1,34.06,"dark"),
         (4.72,34.06,"gun"),(5,33.66,"steel"),(5,0,"dark")],64)
    for i in range(8):
        start = len(m.extra)
        # Separate locking shoes, sloped steel webs and four ceramic cassettes.
        def at(z,r=0,t=0):
            return (30-(z-4)*13/53+r,t,z)
        m.box(30,0,4.12,10,10,2.29,"slab",.48)
        m.beam(at(4.4),at(56.24),7.92,7.58,"gun",.77)
        for j,(lo,hi) in enumerate(((5,18),(22,30.77),(31.18,40),(44,56.45))):
            m.beam(at(lo,2.92),at(hi,2.92),7.64,2.41,"plate",.48)
            m.beam(at(lo+.35,4.02),at(hi-.35,4.02),2.61,.91,"well",.22)
            m.beam(at(lo+.76,4.46),at(hi-.76,4.46),.74,.34,"ice" if j!=2 else "iff",.08)
            for d in SIGNS:
                for z in (lo+1.32,hi-1.32):
                    m.bolt(at(z,4,2.68*d),at(z,4.51,2.68*d),.32,"gun")
        for z in (18,40):
            m.beam(at(z),at(z+4),8.83,8.41,"steel",.56)
            m.beam(at(z+.62),at(z+3.41),8.94,8.56,"dark",.56)
            m.beam(at(z+1.11,4.51),at(z+2.9,4.51),5.41,.4,"bronze",.13)
        for s in SIGNS:
            m.tube(at(5,-2.74,s*3.86),at(55,-2.74,s*3.86),.51,"bronze",segments=10)
            for k in range(8):
                z = 24+1.91*k
                m.box(*at(z,-.45,s*4.05),4.37,.81,.61,"steel")
        m.box(17,0,56.34,8.2,7.98,1.45,"steel",.3)
        m.box(17,0,57.12,6.55,6.49,.38,"inset")
        m.box(19.74,0,57.38,.54,4.68,.27,"blue")
        rotate(m,start,i*TAU/8)
        start = len(m.extra)
        m.box(30.7,0,5.08,7.22,8,.35,"inset")
        for s in SIGNS:
            m.box(36,2.32*s,3.19,3.82,1.57,.48,"plate")
            m.box(36,2.32*s,3.49,2.44,.52,.21,"iff")
        if i%2==0:
            for s in SIGNS:
                turn(m,(29,s*2.1,0),UP,[(5,1.66,None),(5.8,1.66,"steel"),(6.1,1.33,"bronze"),
                    (9.36,1.33,"gun"),(9.47,1.49,"ice"),(10.24,1.49,"plate"),
                    (10.59,1.1,"steel"),(10.59,0,"blue")],16)
        rotate(m,start,i*TAU/8+TAU/16)
    # The upper ring doubles as an inspection gallery.
    for i in range(24):
        a,b = np.array([i,i+1])*TAU/24
        def rail(t,z):
            return (14.33*np.cos(t),14.33*np.sin(t),z)
        m.beam(rail(a,40.5),rail(a,42.71),.19,.19,"steel")
        m.beam(rail(a,42.7),rail(b,42.7),.21,.2,"bronze")


def plant(m,large):
    (complex_base if large else hall)(m)
    reactor(m,large)
