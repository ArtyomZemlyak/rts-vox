"""Four independent crawler trucks, vertical drill and transverse milling head."""
import numpy as np
from aaa_fleet_mesh import SIGNS, TAU
from aaa_fleet_fittings import turn, plaque


def truck(m,x,s):
    y = 15.58*s
    m.box(x,y,5,18.3,6.42,7.88,"rubber",.72)
    for d in SIGNS:
        cx = x+9*d
        turn(m,(cx,0,5),(0,s,0),[(12,0,None),(12,4.12,"gun"),(18.9,4.12,"rubber"),
            (19.15,3.8,"steel"),(19.15,3.38,"gun"),(19.35,3.21,"plate"),
            (19.35,2.52,"dark"),(19.14,2.34,"gun"),(19.14,1.56,"well"),
            (19.64,1.41,"steel"),(19.64,0,"gun")],20)
        m.bolt((cx,s*19.56,5),(cx,s*19.94,5),.87,"bronze",8)
        for a in TAU*np.arange(10)/10:
            xx,z = cx+2.94*np.cos(a),5+2.94*np.sin(a)
            m.bolt((xx,s*19.28,z),(xx,s*19.57,z),.23,"steel")
    for j in (-1,0,1):
        cx = x+4.71*j
        m.bolt((cx,s*18.62,3.61),(cx,s*19.16,3.61),2.27,"gun",14)
        m.bolt((cx,s*19.11,3.61),(cx,s*19.34,3.61),1.58,"steel",12)
        m.bolt((cx,s*19.29,3.61),(cx,s*19.51,3.61),.86,"dark")
        m.beam((cx,s*19.19,3.6),(cx-1.42,s*19.19,6.8),.54,.73,"dark",.14)
    m.box(x,18.89*s,7.26,12.88,1.27,2.14,"plate",.23)
    m.box(x,19.61*s,7.32,10.81,.26,.81,"well")
    for k in range(5):
        m.box(x+2.06*(k-2),19.79*s,7.32,1.44,.14,.41,"iff" if k<3 else "bronze")
    def shoe(cx,z,u,v):
        for off,width,h,mat in ((0,1.81,.59,"gun"),(.37,.54,.32,"steel")):
            a,b = cx+u*off,z+v*off
            m.beam((a,y-3.74,b),(a,y+3.74,b),width,h,mat,.11,up=(u,0,v))
    for d in SIGNS:
        for i in range(9):
            shoe(x+2*(i-4),5+d*4.47,0,d)
        for a in (np.arange(8)+.5)*np.pi/8:
            u,v = d*np.sin(a),np.cos(a)
            shoe(x+9*d+4.47*u,5+4.47*v,u,v)


def cutter(m):
    # Variable-pitch, handed chevron rows push spoil towards the central scoop.
    m.tube((32,-12.49,6.5),(32,12.49,6.5),4.09,"gun",segments=28)
    for j in range(10):
        y = (j-4.5)*2.37
        m.tube((32,y-.66,6.5),(32,y+.66,6.5),4.38,"dark",segments=16)
        for a in (np.arange(8)+.19*abs(j-4.5))*TAU/8:
            u,v = np.cos(a),np.sin(a)
            def point(r,t):
                return (32+r*u-t*v,y,6.5+r*v+t*u)
            m.beam(point(4,-.54),point(5.17,.23),1.33,1.28,"bronze",.21,up=(0,1,0))
            m.beam(point(4.98,0),point(5.39,.86),.83,1.37,"steel",.13,up=(0,1,0))
    m.box(33.55,0,1.15,8.29,24,.87,"plate",.19)
    for s in SIGNS:
        y = s*10
        m.beam((14,y,9.23),(31.91,y,6.51),3.11,3.16,"plate",.43)
        m.beam((15.71,y,10.32),(27.67,y,8.56),3.31,.84,"dark",.14)
        m.box(14,8.7*s,12.86,3.54,2.52,3.49,"dark",.36)
        m.bolt((14,9.82*s,13.93),(14,10.31*s,13.93),.87,"steel",10)
        m.tube((14,8.7*s,13.93),(24,8.7*s,10.32),.92,"gun",segments=12)
        m.tube((23,8.7*s,10.68),(30.61,8.7*s,7.94),.51,"steel",segments=12)
        m.bolt((32,12.13*s,6.5),(32,13.31*s,6.5),2.42,"plate",14)
        m.bolt((32,13.28*s,6.5),(32,13.67*s,6.5),1.31,"steel",8)
    # Downhole spindle and concentric carbide pilot, visible between track pods.
    turn(m,(5,0,0),(0,0,1),[(1.18,0,None),(3.1,2.89,"steel"),(3.62,2.89,"gun"),
         (3.68,1.08,"bronze"),(22.84,1.08,"steel"),(23,0,"gun")],20)
    for z in (4.11,6.12,8.16,11,14,18,21):
        m.tube((5,0,z),(5,0,z+.62),2.74 if z<10 else 1.36,"gun" if z<10 else "bronze",segments=12)
    for d in SIGNS:
        m.box(5+3*d,0,16.49,1.48,4.69,13.83,"dark")
        for s in SIGNS:
            m.tube((5+3*d,2.61*s,10.45),(5+3*d,2.61*s,23.33),.47,"steel",segments=10)
    m.box(5,0,23.62,7.73,6.71,1.77,"plate",.39)
    m.bolt((5,0,24.45),(5,0,24.94),1.67,"gun",12)


def cabin(m):
    # Offset pressure cab and raked, recessed wrap-around glazing.
    start = len(m.extra)
    m.deck([(11.81,13,24,5.63,1),(13.1,12,26,7.42,1.27),
            (16.88,12,26.44,7.42,1.19),(17.19,12.4,26.25,7.3,1),
            (22.81,12.69,22.58,7.29,1.06)],"plate",{0:"gun",2:"steel",3:"well"})
    m.box(18,0,23.39,10.69,15.78,1.43,"slab",.39)
    m.box(18.4,0,24.16,7.88,11.61,.62,"plate")
    for s in SIGNS:
        m.beam((26.16,6.81*s,16.91),(22.41,6.81*s,22.95),1.17,.87,"plate",.15)
        m.box(13.71,s*7.23,19.76,1.61,.81,6.56,"plate")
        m.box(17.86,s*7.36,20.67,6.19,.25,.57,"blue")
        for j in range(4):
            m.beam((25.73,1.65*j*s,18.21),(23.16,1.65*j*s,22.25),.19,.29,"gun")
        m.box(25.97,4.85*s,15.31,1.26,2.64,1.44,"gun")
        m.box(26.63,4.85*s,15.31,.25,2.13,.62,"ice")
    m.beam((24.42,0,20.31),(23.78,0,21.32),12.41,.4,"blue",.14)
    m.box(24.18,0,20.94,.37,9.57,.31,"ice")
    m.tube((17,4.5,23.96),(17,4.5,25.9),1.17,"gun")
    m.bolt((17,4.5,25.78),(17,4.5,26.34),1.44,"blue",14)
    for p,*_ in m.extra[start:]:
        p[:,:,1] -= 7.5
    for j in range(5):
        m.box(14.98,-15.86,10.53+j*1.52,3.03,1.92,.34,"steel")
    for x in (13.47,16.47):
        m.tube((x,-16.53,10.37),(x,-16.53,17.42),.24,"bronze",segments=8)


def crawler(m):
    for s in SIGNS:
        for x in (-21,18):
            truck(m,x,s)
            for d in SIGNS:
                m.box(x+d*8,10*s,7.69,4.33,8.11,3.24,"steel",.36)
        m.box(-.55,7*s,8.13,60.87,4.41,3.88,"gun",.39)
        m.box(-3.9,9.71*s,14.31,30.19,2.53,7.49,"dark",.38)
        m.box(-3.9,10.41*s,17.58,30.18,2.33,1.12,"plate",.3)
        for j in range(4):
            x = -15.18+7.43*j
            m.box(x,11.04*s,14.17,7.09,.86,5.33,"plate",.23)
            if j==1:
                plaque(m,x,11.49*s,14.17,6.34,5.14,s)
            else:
                m.box(x,11.51*s,14.18,5.66,.25,3.86,"inset")
            for d in SIGNS:
                m.bolt((x+3*d,11.31*s,16.23),(x+3*d,11.67*s,16.23),.24)
        m.tube((-16,10.92*s,19.71),(9,10.92*s,19.71),.18,"steel",segments=8)
        for x in range(-16,10,5):
            m.box(x,10.92*s,18.81,.34,.34,2.14,"bronze")
    m.box(-7,0,10.24,49,20.29,1.8,"gun")
    m.box(19,0,10.91,17.88,18.26,2.83,"dark",.58)
    m.box(-19.42,0,14.16,2.63,21.89,7.56,"plate",.37)
    m.box(10.47,0,13.38,2.43,19.96,5.13,"plate")
    for j in range(6):
        m.box(-16.42+3.11*j,0,11.38,2.77,16.87,.59,"rubber")
    for y in (-7.36,0,7.36):
        m.tube((-30,y,14.5),(-21.41,y,14.5),3.11,"gun")
        for x in (-29.25,-26,-22.67):
            m.tube((x,y,14.5),(x+.6,y,14.5),3.31,"bronze" if x!=-26 else "steel")
    m.beam((-30.28,0,10.21),(-35.19,0,19.32),20.03,3.78,"dark",.57)
    for j in range(9):
        m.box(-32.61-.49*j,0,11.23+.98*j,1.54,19.69,.55,"steel")
    m.box(-34.48,0,19.67,5.52,20.41,1.17,"plate",.24)
    for s in SIGNS:
        for i in range(5):
            m.beam((-36.72,s*(1.17+i*1.72),20.29),(-32.48,s*(2.5+i*1.72),20.29),.91,.12,"rubber")
    m.tube((-26,-9.41,16.13),(-26,-9.41,22.74),.54,"gun")
    m.box(-26,-9.41,22.96,4.21,3.18,1.53,"slab")
    m.box(-23.81,-9.41,22.96,.29,2.11,.61,"hot")
    cutter(m)
    cabin(m)
