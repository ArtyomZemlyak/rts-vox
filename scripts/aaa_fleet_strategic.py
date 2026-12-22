"""Siege engines and strategic launch works. Centred X forward, Y port, Z up."""
import numpy as np

from aaa_fleet_citadel import rotate, octagon
from aaa_fleet_fittings import turn, plaque, rail
from aaa_fleet_mesh import SIGNS, TAU

UP = (0,0,1)
FORE = (1,0,0)


def ram(m,a,b,r):
    """Telescoping rod with a gland and a copper pressure seal."""
    a,b = np.array(a),np.array(b)
    length = np.linalg.norm(b-a)
    turn(m,a,b-a,[(0,0,None),(0,r,"steel"),(.48*length,r,"gun"),
         (.49*length,1.14*r,"steel"),(.56*length,1.14*r,"bronze"),
         (.59*length,r,"dark"),(.59*length,.62*r,"well"),
         (length,.62*r,"steel"),(length,0,"gun")],10)


def lens(m,x,y,z,r):
    turn(m,(x,y,z),FORE,[(0,r,None),(.48*r,r,"gun"),(.6*r,.85*r,"steel"),
         (.6*r,.68*r,"well"),(.44*r,.58*r,"blue"),(.55*r,.32*r,"ice"),
         (.56*r,0,"blue")],12)


def tracks(m):
    for s in SIGNS:
        y = 9.24*s
        # The end sprockets carry individual shoes around the return curve.
        m.box(0,y,2.85,36,4.62,4.72,"rubber",.6)
        for d in SIGNS:
            m.tube((18*d,y-2.27,2.85),(18*d,y+2.27,2.85),2.42,"rubber",segments=14)
            for i in range(5):
                a = (i+.5)*np.pi/5
                t = np.array([d*np.cos(a),0,-np.sin(a)])
                p = np.array([d*(18+2.56*np.sin(a)),y,2.92+2.56*np.cos(a)])
                m.beam(p-.78*t,p+.78*t,.46,5.08,"gun",.08,up=(0,1,0))
        for i in range(23):
            x = (i-11)*1.56
            m.box(x,y,.27,1.48,5.27,.54,"gun",.125)
            m.box(x,y,5.38,1.48,5.18,.44,"dark")
            m.box(x,y,.08,.56,5.42,.16,"steel")
        for i in range(9):
            x = 4.48*(i-4)
            turn(m,(x,11*s,2.77),(0,s,0),[(0,2.16,None),(.56,2.16,"rubber"),
                 (.64,1.88,"steel"),(.64,1.54,"plate"),(.49,1.29,"dark"),
                 (.49,.93,"well"),(.78,.87,"gun"),(.84,.69,"steel"),
                 (.84,0,"bronze" if i in (0,8) else "dark")],16)
            for a in np.arange(6)*TAU/6:
                q = (x+1.67*np.cos(a),s*11.62,2.77+1.67*np.sin(a))
                m.bolt(q,(q[0],s*11.78,q[2]),.12)
            if i<8:
                m.beam((x,s*11.84,2.78),(x+1.86,s*11.84,4.84),.21,.49,"steel",.06)
        for i in range(6):
            x = (i-2.5)*5.85
            m.box(x,s*11.67,4.97,5.69,.55,1.39,"plate",.23)
            m.box(x,s*11.96,5.06,4.48,.065,.37,"iff" if i in (0,5) else "inset",.02)


def howitzer(m):
    tracks(m)
    m.deck([(3,-19,18,6.1,1.6),(5,-20,20.36,7.63,2),(6,-20,20.36,7.63,2),
            (8.47,-18,16.75,7.23,1.55),(8.88,-13,11,6.15,1.4)],
           "plate",{0:"gun",1:"steel",3:"dark"})
    m.bearing(10,5.89)
    m.tube((0,0,8.48),(0,0,9.42),6.31,"gun",segments=24)
    m.box(15.85,0,8.51,3.63,3.16,.41,"gun")
    for s in SIGNS:
        m.beam((-19.68,4*s,7.2),(-20.58,4*s,3.8),4.6,.67,"steel",.15)
        m.box(-20.55,4*s,3.72,.8,4.85,.64,"gun")
        for i in range(4):
            y = s*(2.44+i*1.04)
            m.beam((-20.18,y,6.83),(-20.84,y,3.61),.38,.29,"gun",.07)
        for i in range(6):
            x = -14.6+i*5.77
            m.box(x,7.47*s,6.95,5.63,.67,2.24,"plate",.23)
            m.box(x,7.83*s,7.04,4.51,.19,1.43,"inset" if i%3 else "vent")
            for d in SIGNS:
                m.bolt((x+2.42*d,7.74*s,6.95),(x+2.42*d,8.07*s,6.95),.12)
        m.box(16.18,1.31*s,8.78,2.47,.37,.31,"steel")
        ram(m,(-15,4*s,8.3),(-20.3,4*s,5.4),.47)
        m.box(-14.86,3*s,8.62,6.61,4.2,.39,"vent")
        for i in range(8):
            m.box(-17.68+.8*i,3*s,8.91,.37,4.01,.31,"steel")
        m.beam((13.26,4*s,8.78),(19.95,4*s,6.44),3.83,.56,"slab",.16)
        m.box(20.24,4.78*s,5.81,.38,2.66,.94,"well")
        m.box(20.45,4.78*s,5.84,.13,1.91,.42,"ice")
    # Low rotating tray, aft ammunition carousel and arched breech.
    m.deck([(10.38,-15,11,5.44,1.66),(11.64,-17.8,14,6.65,2.13),
            (13.19,-17,13,6.33,2)],"gun",{1:"plate"})
    m.tube((-10.41,0,12.65),(-10.41,0,18.43),4.26,"dark",segments=20)
    m.tube((-10.41,0,18.31),(-10.41,0,19.37),4.12,"steel",3.42,20)
    m.bolt((-10.41,0,18.41),(-10.41,0,19.15),3.51,"inset",16)
    m.tube((-8.96,0,16),(-2.51,0,16),5.41,"plate",segments=20)
    for x in (-8.77,-7.97,-3.48):
        m.tube((x,0,16),(x+.42,0,16),5.61,"steel",5.21,20)
    m.box(-6,0,21.43,4.6,2.12,.49,"iff")
    for s in SIGNS:
        m.box(-15.53,4.31*s,14,4.9,3.45,5.14,"dark",.49)
        m.box(-15.53,6.14*s,14.47,4.32,.37,3.4,"vent")
        m.box(-18.05,4.31*s,14.27,.28,2.5,.57,"red")
        # Paired recuperators sit inside sloped segmented side shrouds.
        ram(m,(-3.34,4.49*s,17.44),(18.7,4.49*s,17.44),1.31)
        m.tube((-3.75,4.49*s,17.44),(-2.68,4.49*s,17.44),1.56,"bronze",segments=12)
        for j in range(4):
            x = -.73+5.22*j
            m.box(x,5.13*s,14.88,5.12,2.39,4.26,"dark",.46)
            m.box(x,6.23*s,15.87,4.96,.97,5.72-.65*j,"plate",.32)
            m.box(x,6.74*s,14.06,4.02,.16,.41,"iff" if j<2 else "bronze")
            m.box(x,4.51*s,18.82,1.04,3.47,.56,"steel")
            if j:
                m.box(x,6.75*s,16.18,4.01,.22,1.22,"inset")
                for d in SIGNS:
                    m.box(x+d*.91,6.89*s,16.18,1.37,.17,.34,"gun")
            for d in SIGNS:
                m.bolt((x+1.69*d,6.69*s,17),(x+1.69*d,6.93*s,17),.18)
        plaque(m,-.69,6.79*s,16.4,4.3,3.47,s)
        m.box(15.7,4.39*s,16.97,6.15,2.58,3.12,"gun",.49)
    m.box(8.7,-4.76,20.13,3.51,2.67,4.4,"dark",.38)
    m.box(8.7,-4.76,22.37,3.97,2.88,.51,"plate")
    lens(m,10.43,-4.76,21.13,1.04)
    # Frozen muzzle plane x=43 through the brake, with a projecting armour lip.
    turn(m,(0,0,16),FORE,[(-5,3.53,None),(1,3.53,"gun"),(1.7,2.61,"steel"),
         (16.9,2.48,"dark"),(17.6,3.13,"steel"),(18.64,3.17,"gun"),
         (19.15,3.86,"plate"),(21.83,3.86,"gun"),(22.5,4.1,"steel"),
         (22.5,2.46,"dark"),(22.21,2.23,"bronze"),(20,2.23,"gun"),(20,0,"well")],32)
    for a in np.arange(12)*TAU/12:
        start = len(m.extra)
        m.box(9.43,2.51,16,15.33,.34,.47,"steel")
        m.box(20.49,3.84,16,1.8,.24,1.26,"well")
        m.box(20.48,3.98,16,1.41,.11,.44,"bronze")
        # Rotate about the barrel axis.
        c,s = np.cos(a),np.sin(a)
        rot = np.array([[1,0,0],[0,c,s],[0,-s,c]])
        for p,n,*_ in m.extra[start:]:
            p[:] = (p-[0,0,16])@rot+[0,0,16]
            n[:] = n@rot
    for x in (2,8,15.96):
        m.tube((x,0,16),(x+.64,0,16),2.92,"gun",2.32,20)


def bastion(m):
    m.deck([(0,-15,15,8.74,4.2),(1.2,-16,16,9,4.3),(2.28,-16,16,9,4.3),
            (6.6,-12,12,8.15,3.38),(7.56,-11,11,7.93,3.25),
            (8.67,-9,9,7.54,3.26)],"slab",{0:"gun",1:"steel",3:"dark",4:"plate"})
    for s in SIGNS:
        for y in (-4.2,0,4.2):
            m.beam((16*s,y,2.22),(11.94*s,y,6.84),3.99,.64,"plate",.21)
            m.beam((16.13*s,y,2.72),(12.48*s,y,6.77),2.85,.31,"inset")
            m.bolt((14.31*s,y,4.75),(14.89*s,y,5.16),.37)
        for d in SIGNS:
            m.box(17.93*d,9.92*s,.56,7.92,7.04,1.12,"rubber",.34)
            m.box(17.93*d,9.92*s,1.39,7.64,6.66,.93,"slab",.27)
            m.beam((9*d,5*s,2.87),(18*d,10*s,2.04),5.62,2.18,"plate",.38)
            ram(m,(8*d,4*s,5.44),(18*d,10*s,2.8),.75)
            turn(m,(18*d,10*s,0),UP,[(1.94,1.81,None),(3.23,1.81,"gun"),
                 (3.53,1.54,"steel"),(3.53,1.14,"dark"),(3.76,.97,"bronze"),
                 (3.76,0,"inset")],16)
            for j in range(6):
                x,y = (11.4+j*1.04)*d,(6.4+j*.61)*s
                m.beam((x-.82*d,y+1.57*s,3.83-.11*j),
                       (x+.82*d,y-1.57*s,3.83-.11*j),.51,.41,"steel",.08)
            for x in (15.46,20.42):
                for y in (7.72,12.35):
                    m.bolt((x*d,y*s,1.81),(x*d,y*s,2.38),.53,"steel",8)
        for j in range(3):
            x = (j-1)*5.62
            m.box(x,s*8.53,4.26,5.38,.54,4.49,"dark",.2)
            m.box(x,s*8.81,4.24,4.65,.21,3.54,"well")
            for i in range(5):
                m.box(x,s*8.98,2.91+i*.68,4.49,.62,.27,"steel")
            m.box(x,s*8.72,6.65,5.1,.62,.57,"iff")
    m.bearing(9,8.07)
    for i in range(24):
        start = len(m.extra)
        m.box(8.81,0,8.39,.94,1.79,.93,"gun")
        m.box(9.33,0,8.45,.21,1.11,.48,"bronze" if i%4==0 else "steel")
        m.bolt((9.37,0,8.45),(9.61,0,8.45),.16)
        rotate(m,start,i*TAU/24)
    m.deck([(9.4,-9,9,8,2.7),(10.2,-11,11,9.71,3.1),(12,-11,11,9.71,3.1),
            (14.21,-9,12,7.32,2.64)],"plate",{0:"gun",1:"steel"})
    # Armoured magazine and periscope on the short end of the balance arm.
    m.box(-8.1,0,18.29,6.89,11.5,10.98,"gun",1.24)
    m.box(-8.16,0,24.38,6.14,9.85,1.56,"plate",.53)
    for i in range(7):
        y = (i-3)*1.45
        m.box(-11.49,y,18.4,.51,1.31,8.38,"plate")
        m.box(-11.79,y,18.5,.2,.9,5.69,"inset")
        m.box(-11.91,y,21.81,.21,.78,.46,"hot")
    m.box(-8.41,.5,25.79,4.87,7.42,1.71,"dark",.47)
    for y in (-1.35,.5,2.35):
        lens(m,-5.99,y,25.93,.77)
    for s in SIGNS:
        m.box(1,7.4*s,16.35,16.78,3.47,6.95,"dark",.99)
        m.box(-6.88,6.29*s,18.78,5.22,2.51,8.29,"plate",.72)
        plaque(m,-6.8,s*7.58,19.57,4.77,5.02,s)
        turn(m,(1,0,17.5),(0,s,0),[(7.9,4.55,None),(9,4.55,"gun"),
             (9.94,4.27,"steel"),(10.03,3.64,"plate"),(9.89,3.21,"well"),
             (10.61,2.78,"dark"),(10.73,2.38,"bronze"),(10.73,0,"inset")],24)
        for a in np.arange(12)*TAU/12:
            x,z = 1+3.89*np.cos(a),17.5+3.89*np.sin(a)
            m.bolt((x,9.91*s,z),(x,10.31*s,z),.23)
        m.box(1,10.77*s,17.5,3.21,.19,1.35,"steel")
        m.box(1,10.93*s,17.5,2.44,.19,.56,"iff")
        ram(m,(5,8*s,12.25),(13.28,7.09*s,19.89),.94)
        m.box(10.55,6.87*s,20.35,7.7,1.89,3.77,"plate",.46)
        for i in range(6):
            m.box(7.67+i*1.14,7.81*s,20.35,.51,.28,2.82,"vent")
        lens(m,14.32,6.89*s,20.31,.86)
        for i in range(8):
            x = -8.97+i*2.52
            m.box(x,9.52*s,11.31,2.32,.82,1.59,"plate")
            m.bolt((x,9.88*s,11.31),(x,10.17*s,11.31),.28)
        for h in (15.25,17.19,19.13,21.07):
            m.tube((-12.21,4.91*s,h),(-11.82,4.91*s,h),.83,"gun",.64,12)
            m.tube((-10.79,4.91*s,h),(-7.74,4.91*s,h),.81,"steel",segments=10)
            m.bolt((-10.71,4.91*s,h),(-11.98,4.91*s,h),.71,"bronze",10)
    # Stepped pressure vessel and an octagonal, deep-set siege bore.
    turn(m,(0,.5,18),FORE,[(-4.75,6.86,None),(1.93,6.86,"plate"),
         (2.31,6.14,"steel"),(8.82,6.14,"dark"),(9.42,5.79,"bronze"),
         (15.87,5.79,"gun"),(16.34,7.83,"steel"),(20.83,7.83,"dark"),
         (21.35,7.42,"plate"),(21.35,5.85,"steel"),(20.92,5.49,"well"),
         (20.92,4.58,"gun"),(22,4.46,"steel"),(22,3.64,"bronze"),
         (21.64,3.43,"dark"),(17.29,3.43,"gun"),(17.29,0,"well")],16)
    for j in range(3):
        x = -.92+6.78*j
        m.box(x,.5,24.79-.52*j,5.84,5.43,.93,"plate",.36)
        m.box(x,.5,25.29-.52*j,4.7,4.41,.27,"inset")
        m.box(x,.5,25.48-.52*j,.81,4.31,.16,"iff")
    for i in range(16):
        a = i*TAU/16
        y,z = np.cos(a),np.sin(a)
        m.bolt((21.28,.5+6.65*y,18+6.65*z),(21.64,.5+6.65*y,18+6.65*z),.32)
        for r in (4.94,5.37):
            m.bolt((20.88,.5+r*y,18+r*z),(21.13,.5+r*y,18+r*z),.16,"steel")
        m.tube((16.82,.5+6.11*y,18+6.11*z),(21.52,.5+6.11*y,18+6.11*z),
               .34,"gun",.21,8)
        m.beam((2.35,.5+6.07*y,18+6.07*z),(15.92,.5+5.8*y,18+5.8*z),
               .68,.62,"steel" if i%4 else "bronze",.12)
        m.beam((16.43,.5+7.82*y,18+7.82*z),(20.53,.5+7.82*y,18+7.82*z),
               1.01,.78,"gun",.15)


def silo(m):
    octagon(m,[(0,18.42),(1.2,19.92),(4.1,19.92),(10.9,17.58),
               (12,17.58),(14.6,16.22),(15.1,16.22)],"slab",
            {0:"gun",2:"slab",3:"steel",4:"dark",5:"gun"})
    turn(m,(0,0,0),UP,[(14.7,16,None),(15.78,16.47,"steel"),
         (17.91,16.47,"dark"),(18.86,15.92,"plate"),(18.86,12.41,"steel"),
         (18.26,11.8,"well"),(17.91,7.63,"gun"),(17.91,0,"well")],32)
    for i in range(8):
        start = len(m.extra)
        for d in SIGNS:
            m.beam((18.93,6.59*d,1.98),(16.18,5.28*d,14.57),1.85,1.53,"plate",.23)
            ram(m,(19.24,5.01*d,3.54),(16.29,4.12*d,14.11),.62)
            m.bolt((15.11,2.77*d,18.71),(15.11,2.77*d,19.29),.43)
        m.box(17.88,0,7.04,2.71,7.88,7.02,"gun",.6)
        m.box(19.3,0,7.02,.37,6.99,5.79,"well")
        for j in range(6):
            m.box(19.62,0,4.84+.87*j,.69,6.71,.42,"steel")
        m.box(18.87,0,10.48,1.21,6.62,.76,"iff")
        m.box(16.33,0,16.69,.55,11.97,2.48,"rubber")
        for j in range(5):
            for d in SIGNS:
                y = 2.26*(j-2)
                m.beam((16.65,y-.46,16.71+d*1.04),(16.65,y+.52,16.71),
                       .22,1.04,"bronze",.04)
        rotate(m,start,i*TAU/8)
    # The split doors are parked open. The central 6 x 32 x 6 launch column
    # continues up to the four locking teeth at the level-48 muzzle.
    for s in SIGNS:
        m.box(0,5*s,18.07,13.04,3.72,.69,"plate",.27)
        for j in range(3):
            xx,yy = -12.1+2.81*j,8.46*s
            turn(m,(xx,yy,0),UP,[(18,1.22,None),(21+j,1.22,"dark"),
                 (21.22+j,1.34,"bronze"),(21.79+j,1.34,"gun"),
                 (22+j,1.24,"steel"),(22+j,.91,"gun"),(20.8+j,.91,"well"),
                 (20.8+j,0,"hot")],16)
            for h in (19.15,20.13):
                m.tube((xx,yy,h),(xx,yy,h+.39),1.37,"steel",1.14,10)
        for j in range(5):
            m.box((j-2)*2.46,5*s,18.45,2.18,3.21,.23,"inset")
        x = -4 if s==1 else 4
        m.box(x,8.48*s,19.27,6.25,6.28,3.86,"dark",.49)
        for j in range(5):
            k = x+(j-2)*1.34
            m.tube((k-.64,8*s,21),(k+.64,8*s,21),1.82,
                   "steel" if j%2 else "gun",segments=12)
        path = [(8,21),(12,32),(16.34,43.53)] if s==1 else [(8,21),(16.19,35.28),(12,43.4)]
        for (u,z),(v,h) in zip(path,path[1:]):
            a,b = np.array([x,s*u,z]),np.array([x,s*v,h])
            m.beam(a,b,4.91,7.08,"dark",.62)
            for d in SIGNS:
                off = np.array([d*2.39,0,0])
                m.beam(a+off,b+off,.63,6.61,"plate",.19)
                m.beam(a+1.15*off,b+1.15*off,.22,1.21,"bronze",.06)
            for t in (.18,.5,.82):
                p = a+(b-a)*t
                m.beam(p-[2.83,0,0],p+[2.83,0,0],6.92,.58,"steel")
                m.bolt(p+[2.73,0,0],p+[3.12,0,0],.36)
        ram(m,(x+3.1,s*11,18.48),(x+3.1,s*path[1][0],path[1][1]),.78)
        # Cantilevered cooling vanes on the outboard faces.
        for j in range(6):
            a = 1.56*j
            m.beam((x,s*(15+.37*j),30+a*.48),(x-10*s,s*16.88,26+a*.46),
                   .73,1.35,"steel" if j%2 else "dark",.17)
    m.box(0,0,32.27,5.96,5.96,31.43,"well",.46)
    for i in range(4):
        start = len(m.extra)
        m.box(4,4,31.54,1.94,1.94,25.9,"steel",.36)
        m.box(4.99,4,32.24,.32,.82,22.94,"ice")
        m.box(3.12,0,31.8,.47,1.71,24.26,"blue")
        for j in range(7):
            m.box(3.46,0,21.5+3.4*j,.78,5.82,.81,"gun")
        for z in (24,36,44):
            m.box(4.17,0,z,2.11,10.28,1.24,"plate",.22)
            m.box(5.28,0,z,.34,5.62,.38,"hot")
        m.box(5,0,46.6,3.02,3.86,2.96,"gun",.39)
        m.box(3.34,0,48.09,1.21,2.86,1,"ice")
        rotate(m,start,i*TAU/4)
    m.tube((0,0,45),(0,0,47.12),7.68,"steel",4.92,24)
    m.tube((0,0,47.11),(0,0,47.46),7.31,"bronze",6.73,24)
    m.tube((0,0,47.76),(0,0,48.17),2.72,"gun",1.94,20)
    m.bolt((0,0,47.92),(0,0,48.07),2.09,"well",16)
    m.box(7,0,48.33,1.56,2,6.91,"gun")
    m.box(7,0,51.58,1.87,2.21,.74,"hot")
    m.beam((-13,0,17),(-9,0,37),5.87,4.54,"plate",.44)
    for s in SIGNS:
        ram(m,(-13,3.15*s,18),(-9,3.15*s,36),.79)
        m.box(-9,3.46*s,37.51,6.49,.33,2.73,"vent")
    for i in range(5):
        m.box(-12.31+i*.6,0,22+i*3,5.67,6.21,.54,"gun")
    m.box(-9,0,37.44,7.18,6.82,4.33,"gun",.48)
    lens(m,-5.51,0,37.85,1.54)
    m.box(14.55,10,8.59,12.63,10.4,10.37,"dark",.91)
    m.box(20.81,10,8.39,1.31,7.29,4.18,"well")
    for j in range(6):
        m.box(21.54,7.36+1.05*j,8.42,.37,.57,2.01,"hot" if j<2 else "ice")
        m.box(14.31,6.45+1.43*j,14.03,8.83,.74,.77,"steel")
    plaque(m,14.5,15.24,8.46,7.39,6.77,1)


def razlom(m):
    # A shallow elliptical raft and six grounded stabilisers.
    start = len(m.extra)
    turn(m,(-.5,0,0),UP,[(.42,0,None),(.42,15.31,"gun"),(1,15.57,"steel"),
         (1.51,14.87,"plate"),(1.51,0,"dark")],32)
    for p,n,*_ in m.extra[start:]:
        p[...,1] *= 1.28
        n[...,1] /= 1.28
        n[:] /= np.linalg.norm(n,axis=-1,keepdims=True)
    for x,y in [(-14.5,0),(14.5,0),(-5,19),(-5,-19),(7,18.5),(7,-18.5)]:
        m.box(x,y,.34,5.92,5.29,.68,"gun",.23)
        m.box(x,y,.83,5.68,5.08,.44,"plate",.21)
        for d in SIGNS:
            m.bolt((x+d*2,y,1.01),(x+d*2,y,1.43),.32)
        ram(m,(x,y,1.29),(x*.26,y*.19,4.61),.65)
        m.tube((x,y,.95),(x,y,1.62),1.12,"gun",.8,14)
    for i in range(16):
        a = TAU*(i+.5)/16
        x,y = np.cos(a),np.sin(a)
        m.beam((6*x,7*y,1.6),(13.69*x,17.74*y,1.6),2.32,.42,"plate",.11)
        m.beam((7*x,8*y,1.84),(13*x,16.58*y,1.84),.43,.16,"bronze",.045)
    m.box(-.5,.5,3.58,8.41,8.24,4.39,"dark",.53)
    for s in SIGNS:
        for i in range(8):
            m.box(-4+i,s*4.33,3.45,.42,.71,3.63,"steel" if i%3 else "bronze")
    m.bearing(6,5.08)
    m.deck([(6.39,-12.43,7.41,7.42,2.93),(6.92,-12.31,7,7.26,2.81)],"plate")
    m.tube((-7.5,0,6.78),(-7.5,0,7.28),4.22,"gun",2.44,24)
    for s in SIGNS:
        m.box(-2,6.24*s,7.05,13.43,1.29,.49,"gun")
        for j in range(8):
            m.box(-7.81+j*1.64,6.24*s,7.37,1.27,1.02,.37,"bronze" if j%3 else "iff")
    for i in range(8):
        a = TAU*i/7+.18
        x,y = (-7.5+3*np.cos(a),3.45*np.sin(a)) if i<7 else (-7.5,0)
        h = 11.14+i%4*.77 if i<7 else 16.56
        r = .69 if i<7 else 1.22
        turn(m,(x,y,0),UP,[(6.85,r,None),(7.67,r,"gun"),(7.84,.85*r,"bronze"),
             (h-1,.72*r,"blue"),(h-.84,r,"steel"),(h-.51,r,"dark"),
             (h,.61*r,"ice"),(h,0,"hot")],8)
    for s in SIGNS:
        m.beam((-2.52,3.19*s,7.25),(3.44,3.19*s,10.55),2.21,1.48,"plate",.34)
        ram(m,(-2.31,4.39*s,7.17),(4,2.57*s,11.41),.54)
        m.box(7.66,1.63*s,11.5,19.26,.68,2.93,"gun")
        for i in range(12):
            x = -.48+i*1.44
            m.box(x,1.47*s,13.31,.41,.69,1.48,"bronze" if i%3==0 else "steel")
            m.bolt((x,1.91*s,11.44),(x,2.24*s,11.44),.33,"blue",8)
    rail(m,-2.36,17.5,0,11.5,1.59)
    for s in SIGNS:
        m.box(17.64,2*s,11.5,.86,.61,4.28,"bronze")
        m.box(17.64,0,11.5+2*s,.86,4.53,.61,"steel")
        # Six separate raked waveguide sails with telescoping rear spars.
        for j,(x,lo,hi,b0,b1,t0,t1) in enumerate((
                (13.55,1.92,7.12,9.2,9,15.4,16.9),
                (10.59,7.4,12.4,9,10.2,16.9,19.74),
                (6.73,12.7,17.41,10.2,13,19.74,19))):
            a = np.array([x,lo*s,b0])
            b = np.array([x,hi*s,b1])
            c = np.array([x,(hi-.69*(j==2))*s,t1])
            d = np.array([x,lo*s,t0])
            center = (a+b+c+d)/4
            ram(m,(-.89,1.61*s,11.36),center-[.32,0,0],.39)
            for u,v in ((a,b),(b,c),(c,d),(d,a)):
                m.beam(u,v,.55,.44,"steel",.08)
            for i in range(7):
                t = (i+.5)/7
                p,q = (1-t)*a+t*d,(1-t)*b+t*c
                m.beam(p,q,.58,np.linalg.norm(d-a)/6.64,"plate" if i%2 else "dark",.1)
                m.beam(p+[.32,0,0],q+[.32,0,0],.13,.14,"bronze" if i%3 else "ice",.035)
            for u in (a,c):
                m.beam(u-[.37,0,0],center-[.37,0,0],.44,.37,"iff")
            for u in (a,b,c,d):
                p = .86*u+.14*center
                m.bolt(p+[.21,0,0],p+[.56,0,0],.19)
            turn(m,center,FORE,[(-1.11,0,None),(-1.11,.56,"bronze"),
                 (-.79,.82,"steel"),(-.32,1.18,"gun"),(.41,1.18,"dark"),
                 (.54,1.02,"steel"),(.54,.89,"bronze")],12)
            for t in (.23,.77):
                p = (a*(1-t)+b*t)-[.41,0,0]
                q = (d*(1-t)+c*t)-[.41,0,0]
                ram(m,p,q,.18)
            lens(m,center[0]+.31,center[1],center[2],.97)
