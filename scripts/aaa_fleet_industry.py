"""Induction plant and drive-through assembly works."""
import numpy as np
from aaa_fleet_mesh import SIGNS, TAU
from aaa_fleet_fittings import cap, plaque, turn
from aaa_fleet_citadel import rotate


def stator(m,x):
    up = (0,0,1)
    turn(m,(x,0,0),up,[(4,0,None),(4,6.32,"dark"),(6.6,6.32,"dark"),
         (7.4,5.75,"plate"),(8.76,5.75,"gun"),(9.26,5.34,"steel"),
         (10.51,5.34,"dark"),(11.04,4.35,"steel"),(23.61,4.35,"gun"),
         (24.35,5.47,"steel"),(25.38,5.47,"dark"),(25.63,4.28,"plate"),
         (29.12,4.28,"blue"),(29.5,5.14,"steel"),(30.35,5.14,"dark"),
         (30.63,4.68,"steel"),(30.66,3.8,"blue"),(30.66,0,"gun")],40)
    # A continuous helix with an elliptical, machined copper cross section.
    a = np.linspace(0,TAU*7,7*40+1)
    b = np.arange(9)*TAU/8
    rr = 4.86+.61*np.cos(b)
    coil = np.stack((x+np.cos(a[:,None])*rr,np.sin(a[:,None])*rr,
                     10.77+1.91*a[:,None]/TAU+.735*np.sin(b)),2)
    q = np.stack((coil[:-1,:-1],coil[1:,:-1],coil[1:,1:],coil[:-1,1:]),2)
    m.faces(q[:,:,[0,1,2,0,2,3]],"bronze")
    for j in range(12):
        start = len(m.extra)
        m.box(5.52,0,8.14,1.31,1.54,4.51,"plate",.23)
        m.box(6.21,0,8.27,.14,.56,2.4,"gun")
        m.box(6.31,0,8.75,.11,.26,1.15,"blue")
        m.box(4.44,0,27.34,.88,.86,4.26,"steel",.19)
        m.box(4.87,0,27.29,.21,.47,3.99,"dark")
        m.bolt((4.29,0,30.59),(4.29,0,30.98),.22,"gun")
        if j%3==0:
            m.box(5.47,0,17.4,.62,.75,15.23,"dark",.14)
            for z in (11.01,17.46,23.72):
                m.box(5.79,0,z,.54,1.07,1.08,"steel",.17)
                m.bolt((6.01,0,z),(6.19,0,z),.22,"gun")
        rotate(m,start,j*TAU/12)
        for p,*_ in m.extra[start:]:
            p[:,:,0] += x
    for z,h,r,mat in [(30.64,31.28,3.16,"steel"),(31.21,31.52,2.92,"ice"),
                      (31.46,32.23,1.78,"gun"),(32.18,33.29,1.26,"blue")]:
        m.tube((x,0,z),(x,0,h),r,mat,segments=24)
    cap(m,x,0,30.63,4.38,4.14,10,40)


def plant(m):
    m.deck([(0,-31.45,31.45,7.92,1.86),(1.72,-31.45,31.45,7.92,1.86),
            (2.34,-30.82,30.82,7.29,1.8),(3.1,-30.82,30.82,7.29,1.8),
            (3.66,-30.2,30.2,6.76,1.58)],"slab",{1:"steel",2:"dark"})
    m.deck([(3.57,-29,29,5.86,1.54),(5.09,-28.31,28.31,5.83,1.54),
            (5.47,-27.9,27.9,5.49,1.5)],"plate",{0:"dark"})
    for s in SIGNS:
        stator(m,6.62*s)
        x = 24.12*s
        # Terminal cooler and its plenum, with separate impellers.
        m.box(x,0,7.99,9.21,10.43,7.8,"dark",.74)
        m.box(x,0,11.89,9.69,10.94,1.03,"plate",.31)
        for side in SIGNS:
            y = side*5.26
            m.box(x,y,8.16,7.97,.56,5.78,"well")
            for j in range(9):
                m.box(x,side*5.63,5.89+j*.58,7.56,.69,.27,"steel",.072)
            for dx in (-4.2,0,4.2):
                m.box(x+dx,5.62*side,7.84,.49,.95,7.49,"plate")
            m.box(x,side*5.61,11.56,6.39,.31,.31,"hot")
            m.tube((x,2.58*side,12.31),(x,2.58*side,12.94),2.37,"steel",1.94,20)
            m.bolt((x,2.58*side,12.21),(x,2.58*side,12.48),1.99,"well",20)
            for j in range(8):
                t = TAU*j/8
                a,b = np.cos(t),np.sin(t)
                m.beam((x-.21*b,side*2.58+.21*a,12.63),
                       (x+1.82*a-.43*b,side*2.58+1.82*b+.43*a,12.63),.56,.19,"gun")
            m.bolt((x,side*2.58,12.51),(x,side*2.58,13),.56,"bronze",10)
            # Armoured coolant pipes kink upward into the turbine foot.
            for j in range(2):
                y = side*(2.49+j*1.83)
                z = 6.28+j*1.69
                m.tube((10.61*s,y,z),(20.11*s,y,z),.72,"gun",segments=12)
                for d in (13.11,15.24,17.37,19.5):
                    m.tube((d*s,y,z),((d+.44)*s,y,z),.86,"bronze" if j else "steel",segments=12)
        for side in SIGNS:
            m.box(28.89*s,side*2.48,8.24,.44,4.09,5.13,"plate")
            m.box(29.16*s,side*2.42,8.67,.31,2.82,2.97,"inset")
            m.box(29.38*s,side*2.47,6.27,.16,2.41,.4,"iff")
        for a in np.linspace(-26,26,9):
            m.box(a,7.47*s,1.42,5.87,.94,2.21,"slab",.16)
            for d in SIGNS:
                m.bolt((a+d*2.18,s*7.82,1.34),(a+d*2.18,s*7.99,1.34),.211,"gun")
        for a in (-16.45,16.45):
            m.box(a,6.53*s,4.17,6.21,.56,1.6,"well")
            for j in range(6):
                x = a-2.67+.94*j
                m.beam((x,6.85*s,3.48),(x+.54,6.85*s,4.87),.12,.51,"bronze")
        m.box(0,5.23*s,6.5,4.3,1.87,5.91,"plate",.41)
        plaque(m,0,s*6.19,6.65,3.46,3.53,s)
        m.box(0,6.2*s,4.42,3.51,.19,.38,"iff")
    m.box(0,0,20.55,3.49,5.47,17.34,"dark",.76)
    for s in SIGNS:
        m.box(0,s*2.83,21.5,2.83,.54,13.43,"gun")
        for j in range(8):
            m.box(0,s*3.13,16.14+j*1.46,2.11,.22,.52,"iff" if j in (2,4,6) else "blue")


def louvre(m,x,y,z,s):
    m.box(x,y,z,11.86,1.04,8.24,"well",.23)
    for j in range(9):
        m.box(x,y+.67*s,z-3.46+.86*j,11.35,.96,.46,"gun",.1)
    for d in SIGNS:
        m.box(x+d*5.7,y+.73*s,z,.34,.91,8.61,"steel")


def crane(m,x):
    # Open triangular web on a travelling overhead bridge.
    for z in (18.38,22.58):
        m.box(x,0,z,2.14,50.34,.68,"dark",.18)
    for i in range(12):
        y = -24+4*i
        a,b = (18.49,22.5) if i%2 else (22.5,18.49)
        m.beam((x,y,a),(x,y+4,b),.76,.7,"plate",.11)
        m.box(x,y,20.46,.69,.48,4.35,"steel")
        for d in SIGNS:
            m.bolt((x+.36*d,y,a),(x+.68*d,y,a),.31,"bronze")
    for d in SIGNS:
        m.box(x,24.46*d,20.51,4.16,4.77,5.18,"dark",.54)
        m.box(x,24.46*d,23.08,3.91,4.44,.55,"plate")
        m.box(x,24.46*d,23.46,2.16,.54,.27,"hot")
    # Twin welding heads above the clear lane. Hoses return to the crossbeam.
    for d in SIGNS:
        y = 6.77*d
        m.box(x,y,17.55,3.68,6.45,2.13,"bronze",.41)
        m.box(x,y,16.42,3.94,5.21,.68,"gun",.19)
        m.box(x-1.91,y,17.64,.21,4.38,.47,"hot")
        for s in SIGNS:
            m.tube((x,y+s*1.67,16.41),(x,y+s*1.67,14.57),.65,"steel",segments=10)
            m.tube((x,y+s*1.67,14.68),(x,y+s*1.67,13.93),.48,"gun",segments=10)
            m.bolt((x,y+s*1.67,14.01),(x,y+s*1.67,13.5),.31,"ice",10)


def factory(m):
    # The long axis is the drive lane. Keep both portals and the floor centre open.
    for s in SIGNS:
        def block(x,y,z,l,w,h,mat="plate",k=.24):
            m.box(x,s*y,z,l,w,h,mat,k)
        block(0,20.46,1.21,79.48,18.89,2.42,"slab",.51)
        block(0,11.76,2.49,78.93,1.46,.31,"dark")
        block(0,11.64,2.69,78.44,.36,.15,"bronze")
        for j in range(13):
            x = -36.84+6.14*j
            block(x,10.96,2.48,3.81,.42,.18,"ice" if j%3==0 else "steel")
            block(x,29.3,1.74,5.88,1.33,1.8,"slab")
        # Broad shoulders enclose flanking machinery. Pier breaks reveal interior light.
        block(.41,25.12,10.45,71.41,2.78,16.32,"dark",.53)
        block(.22,19.36,18.56,72.54,16.41,3.47,"plate",.68)
        block(.22,12.24,16.67,72.47,1.35,1.13,"gun")
        block(.22,12.02,16.05,71.64,.68,.23,"blue")
        block(.25,26.98,18.25,74.62,1.35,3.81,"dark")
        block(.25,27.75,18.25,72.63,.37,.67,"steel")
        block(.28,20.14,20.49,72.4,1.34,.83,"gun")
        for j,x in enumerate((-34,-19,-4,11,26)):
            block(x,19.61,9.24,4.71,14.01,14.04,"gun",.78)
            block(x,27.26,9.65,4.49,2.33,15.46,"plate",.56)
            block(x,28.61,8.34,2.72,.56,10.94,"dark")
            block(x,28.97,10.07,1.12,.34,6.73,"iff" if j in (0,4) else "steel")
            block(x,27.63,3.77,5.93,3.48,3.81,"slab",.58)
            block(x,12.4,9.81,3.22,.84,10.71,"plate")
            block(x,11.94,10.24,1.12,.22,7.89,"hot")
            m.beam((x,13*s,12.53),(x,8.29*s,17.42),1.53,1.48,"steel",.21)
            for d in SIGNS:
                for z in (4.38,14.65):
                    m.bolt((x+d*1.38,s*28.23,z),(x+d*1.38,s*28.65,z),.3)
                # Stainless risers with crimped ferrules flanking the cast piers.
                a = x+1.79*d
                m.tube((a,s*28.64,5.46),(a,s*28.64,16.35),.24,"steel",segments=10)
                for z in (5.66,9.25,12.58,15.77):
                    m.tube((a,s*28.64,z),(a,s*28.64,z+.48),.36,"gun",segments=10)
                    block(a,28.28,z+.21,.76,.61,.87,"plate")
            if j<4:
                mid = x+7.5
                if j in (1,3):
                    louvre(m,mid,26.49*s,10.03,s)
                else:
                    block(mid,26.82,9.71,10.84,1.14,12.82,"plate",.48)
                    block(mid,27.57,11.27,8.78,.53,7.44,"dark")
                    plaque(m,mid,s*27.86,11.27,8.61,7.28,s)
                    block(mid,27.44,5.58,8.62,.26,.56,"bronze")
                block(mid,27.38,15.5,9.49,.54,.57,"blue")
                block(mid,18.89,20.47,10.59,11.83,.56,"dark")
                for i in range(8):
                    block(mid+1.23*(i-3.5),18.84,20.95,.71,10.82,.64,"gun",.14)
        # Clear-span door frames and hazard paint on the portal faces.
        for d in SIGNS:
            x = 36.88*d
            block(x,19.37,10.11,4.79,14.39,15.63,"plate",.94)
            block(x+d*2.39,18.41,10.16,.78,9.77,11.94,"dark")
            block(x+d*2.84,18.41,10.18,.38,6.76,10.5,"gun")
            block(x+d*3.06,18.41,11.18,.11,3.91,7.68,"iff")
            block(x+d*3.06,18.41,6.47,.11,3.91,.54,"iff")
            block(x+d*2.76,13.7,10.21,.41,.81,12.89,"blue")
            for i in range(3):
                a = 24.36+1.01*i
                m.tube((39.36*d,a*s,3.54),(39.36*d,a*s,16.21),.39,"gun",segments=12)
                for z in (3.77,9.39,15.33):
                    m.tube((39.36*d,a*s,z),(39.36*d,a*s,z+.63),.49,"steel",segments=10)
            for z in (4.27,9.68,15.78):
                block(39.77*d,25.17,z,.32,3.92,.51,"plate")
                for offset in SIGNS:
                    m.bolt((39.86*d,(25.17+1.55*offset)*s,z),
                           (39.99*d,(25.17+1.55*offset)*s,z),.18,"gun")
            block(x,24.66,18.69,4.13,4.68,6.85,"dark",.54)
            block(x,24.66,22.37,3.53,4.07,.64,"steel")
            m.tube((x,24.66*s,22.51),(x,24.66*s,24.83),.39,"gun",segments=10)
            m.bolt((x,24.66*s,24.8),(x,24.66*s,25.37),.42,"red",12)
            for i in range(6):
                a = 14.11+1.69*i
                m.beam((39.41*d,a*s,2.83),(39.41*d,(a+1.01)*s,4.57),.28,.84,"bronze")
    for d in SIGNS:
        m.box(36.73*d,0,18.96,4.88,47.41,4.44,"dark",.72)
        m.box(39.19*d,0,19.13,.77,27.21,2.98,"plate")
        m.box(39.61*d,0,19.13,.38,18.42,1.21,"well")
        for i in range(11):
            m.box(39.86*d,(i-5)*1.6,19.15,.22,1.19,.43,"hot")
    for x in (-27,-10,7,24):
        crane(m,x)
    # Segmented roof with transverse skylights exposing the truss and weld heads.
    for x in (-18.5,-1.5,15.5):
        m.box(x,0,19.92,10.72,22.62,1.34,"plate",.21)
        m.box(x,0,20.63,8.87,19.37,.32,"inset")
        for d in SIGNS:
            m.box(x+4.96*d,0,20.73,.54,21.88,.42,"steel")
    # Offset filter house on the service end of the hall.
    m.box(29.72,0,22.07,12.93,31.01,4.57,"dark",.84)
    m.box(29.72,0,24.33,12.04,29.66,.77,"plate")
    for y in (-10,0,10):
        m.tube((29.7,y,24.61),(29.7,y,25.83),4.47,"steel",3.9,24)
        m.bolt((29.7,y,24.73),(29.7,y,24.93),4.02,"well",24)
        for t in np.arange(12)*TAU/12:
            a,b = np.cos(t),np.sin(t)
            m.beam((29.7-b*.38,y+a*.38,25.16),(29.7+a*3.65-b*.72,y+b*3.65+a*.72,25.16),
                   1.05,.34,"gun",.13)
        m.bolt((29.7,y,25.07),(29.7,y,25.68),.96,"bronze",12)
