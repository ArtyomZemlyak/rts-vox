"""Lightning T2. Broad tracked hull, capacitor bustle and elevated arc weapon."""
import numpy as np
from aaa_fleet_mesh import SIGNS, TAU
from aaa_fleet_fittings import cap, rail, turn, chevron
from aaa_fleet_tracked import chassis
from aaa_hero_mesh import unit


def pylon(m,s):
    x,y = 3.65,7.88*s
    m.box(x,6.14*s,21.03,6.94,7.46,4.14,"dark",.91)
    m.box(x,7.89*s,21.17,6.38,4.82,3.83,"plate",.65)
    m.box(x,10.28*s,21.1,4.92,.41,2.38,"gun")
    for j in range(6):
        m.box(x-1.91+.76*j,10.52*s,21.11,.36,.15,1.57,"blue")
    turn(m,(x,y,0),(0,0,1),[(22.68,0,None),(22.68,2.91,"gun"),(23.32,2.91,"steel"),
         (23.64,2.46,"dark"),(23.83,1.54,"gun"),(28.71,1.54,"blue"),
         (28.86,2.18,"steel"),(29.42,2.18,"slab"),(29.74,1.66,"gun"),
         (29.74,1.15,"ice"),(30.41,.84,"steel"),(30.41,0,"gun")],24)
    for i in range(5):
        h = 24.13+i*.94
        turn(m,(x,y,0),(0,0,1),[(h,1.47,None),(h,2.13,"bronze"),(h+.14,2.31,"bronze"),
             (h+.42,2.31,"bronze"),(h+.58,2.12,"bronze"),(h+.58,1.47,"bronze")],24)
    for a in np.arange(4)*TAU/4+TAU/8:
        u,v = np.cos(a),np.sin(a)
        m.beam((x+2.56*u,y+2.56*v,23.23),(x+2.21*u,y+2.21*v,29.24),
               .34,.35,"steel",.06)
        m.bolt((x+1.91*u,y+1.91*v,29.39),(x+1.91*u,y+1.91*v,29.69),.15,"gun")


def applique(m,s):
    # Longitudinal bus covers over the upper track run, with service latches.
    for i in range(3):
        x = -6.94+6.99*i
        m.box(x,s*12.23,12.25,6.52,2.77,.84,"dark",.27)
        m.box(x,s*12.23,12.73,5.97,2.23,.33,"plate")
        for d in SIGNS:
            m.box(x+d*2.39,s*12.31,12.99,.64,2.52,.23,"steel")
            m.bolt((x+d*2.39,s*13.04,13.07),(x+d*2.39,s*13.04,13.27),.17,"gun")
    for x in (-3.54,3.46):
        m.box(x,s*13.92,9.42,5.82,.14,2.11,"dark")
        for j in range(4):
            a = x-2.21+j*1.29
            m.beam((a,13.96*s,8.52),(a+.81,13.96*s,10.26),.072,.65,"gun",.02)
    # Tow hardpoints and split armour lip beneath the sloped glacis.
    m.box(22.53,4.46*s,9.76,1.68,8.61,2.48,"dark",.37)
    m.box(23.41,4.46*s,9.84,.37,7.99,1.65,"plate",.11)
    for i in range(3):
        m.box(23.64,3.01*s,9.33+.52*i,.23,4.36,.21,"gun")
    m.tube((23.42,6.87*s,9.86),(23.95,6.87*s,9.86),.92,"steel",.52,16)
    # Rear cooling pipes follow the slope of the engine cover.
    for j in range(3):
        y = (2.31+j*1.76)*s
        a = np.array([-21.91,y,11.31])
        b = np.array([-18.62,y,16.33])
        m.tube(a,b,.61,"gun",segments=12)
        for t in (.08,.68):
            m.tube(a+t*(b-a),a+(t+.11)*(b-a),.73,"bronze" if j==1 else "steel",segments=10)
        m.tube(b,b+[.82,0,0],.67,"dark",segments=12)


def lightning(m):
    # Reuse the family suspension, expanding the track gauge and restoring
    # unit normals by inverse transpose before computing the new tangents.
    chassis(m,False)
    scale = np.array([1.62,1.74,1.8])
    for p,n,*_ in m.extra:
        p *= scale
        n[:] = unit(n/scale)
    m.deck([(18.61,-8.23,7.16,6.58,2.32),(19.77,-11.63,9.82,7.22,2.55),
            (23.69,-11.52,10.48,6.98,2.18),(26.53,-9.41,8.07,5.08,1.9),
            (27.18,-8.88,7.62,4.47,1.49)],"plate",{0:"gun",1:"dark",3:"steel"})
    for s in SIGNS:
        applique(m,s)
        pylon(m,s)
        # Angled capacitor bustle with a recessed five-slot heat exchanger.
        m.box(-5.09,6.34*s,22.94,10.72,3.44,6.02,"plate",.83)
        m.box(-6.19,7.99*s,23.24,7.03,.59,3.73,"gun",.23)
        for j in range(5):
            x = -8.61+1.18*j
            m.beam((x,8.32*s,21.82),(x+.89,8.32*s,24.51),.21,.56,"blue")
            m.beam((x-.23,8.52*s,21.76),(x+.66,8.52*s,24.53),.33,.33,"steel")
        chevron(m,-1.56,8.09*s,23.31,1.91)
        m.box(-5.03,6.43*s,26.01,9.04,2.79,.54,"dark")
        for j in range(8):
            m.box(-8.68+j*1.04,s*6.4,26.38,.67,2.54,.34,"steel")
        m.box(-11.41,s*2.99,22.27,1.11,4.71,4.09,"gun",.31)
        for j in range(6):
            m.box(-12.02,s*2.99,20.79+j*.53,.41,4.12,.28,"steel")
        m.box(-11.99,s*2.99,24.02,.37,4.19,.42,"red")
        # Return bus from each induction stack into the reinforced gun cradle.
        m.beam((4.08,6.52*s,21.04),(10.47,3.43*s,23.48),1.57,1.77,"slab",.29)
        m.tube((7.01,3.02*s,24.29),(11.58,3.02*s,24.29),1.12,"gun",segments=16)
        m.tube((10.61,3.02*s,24.29),(11.75,3.02*s,24.29),1.17,"steel",segments=16)
        m.bolt((11.67,3.02*s,24.29),(11.91,3.02*s,24.29),.72,"ice",12)
    m.tube((-2.64,0,27.04),(-2.64,0,27.69),4.59,"gun",segments=32)
    m.tube((-2.64,0,27.63),(-2.64,0,27.91),4.43,"steel",3.9,32)
    m.tube((-2.64,0,27.65),(-2.64,0,27.99),3.84,"blue",3.21,32)
    m.tube((-2.64,0,27.64),(-2.64,0,28.86),2.21,"plate",segments=20)
    cap(m,-2.64,0,27.89,4.16,2.97)
    rail(m,7.44,23.98,0,25.39,2.14)
    for s in SIGNS:
        m.beam((8.11,1.79*s,25.47),(13.14,1.79*s,25.47),.78,4.19,"plate",.29)
        m.box(10.61,s*2.21,25.48,3.83,.21,.53,"blue")
        m.box(21.54,s*1.65,25.37,2.42,.51,5.32,"dark",.19)
        m.box(21.65,s*1.93,25.38,.79,.17,3.74,"ice")
