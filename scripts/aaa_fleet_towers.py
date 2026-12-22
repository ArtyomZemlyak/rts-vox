"""Kestrel autocannon and Bastion rail battery."""
import numpy as np
from aaa_fleet_mesh import SIGNS, TAU
from aaa_fleet_citadel import rotate
from aaa_fleet_fittings import cap, chevron, plaque, rail, turn

UP = (0,0,1)


def plinth(m,heavy):
    n,r,h = (8,8.35,9) if heavy else (6,6.42,7)
    a = np.pi/n
    # Tapered polygon, with individual cast buttresses on the flats.
    start = len(m.extra)
    turn(m,(0,0,0),UP,[(0,0,None),(0,r-.31,"dark"),(.32,r,"steel"),
         (1.14,r,"dark"),(1.45,r-.26,"plate"),(1.46,r-.8,"gun"),
         (h-1.42,.61*r,"slab"),(h-1.21,.61*r,"steel"),(h-1.21,0,"gun")],n)
    rotate(m,start,a)
    for i in range(n):
        start = len(m.extra)
        w = 2*r*np.sin(a)
        x = r*np.cos(a)
        m.box(x-.08,0,.81,.56,w*.84,.84,"gun")
        for d in SIGNS:
            y = d*w*.355
            m.beam((x-.07,y,1.1),(x*.59,y*.73,h-1.28),.93,1.08,"dark",.18)
            m.beam((x+.36,y,1.34),(x*.62+.39,y*.73,h-1.47),.61,.42,"plate",.11)
            m.box(x+.26,y,.94,.62,1.25,1.14,"steel",.22)
            for e in SIGNS:
                m.bolt((x+.54,y+.32*e,.93),(x+.65,y+.32*e,.93),.142,"gun")
            m.bolt((x-.12,y*.93,2.1),(x+.32,y*.93,2.24),.176)
        m.beam((x-.06,0,1.45),(x*.62,0,h-1.54),w*.47,.39,"slab",.09)
        m.box(x-.09,0,2.05,.48,2.38,.94,"dark")
        for j in range(5):
            m.box(x+.155,(j-2)*.395,2.06,.14,.196,.62,"well",.036)
        m.box(x+.257,0,.84,.105,1.42,.18,"hot" if i%2==0 else "steel")
        rotate(m,start,TAU*i/n)
    m.bearing(h,.54*r)
    m.tube((0,0,h-1.48),(0,0,h-.78),.67*r,"gun",segments=32)
    m.tube((0,0,h-.92),(0,0,h-.73),.665*r,"bronze",.57*r,32)
    for i in range(24):
        start = len(m.extra)
        m.box(.62*r,0,h-.52,.4,.69,.36,"steel" if i%3 else "dark",.065)
        m.bolt((.625*r,0,h-.39),(.625*r,0,h-.26),.113,"gun")
        rotate(m,start,TAU*i/24)


def autocannon(m,y):
    # Slotted heat shield. Open spaces between ribs reveal the blued inner barrel.
    z = 11
    def sleeve(a,b,r,mat,inner=0):
        m.tube((a,y,z),(b,y,z),r,mat,inner,segments=20)
    sleeve(2.42,4.52,.88,"gun")
    sleeve(3.61,4.18,.92,"plate")
    sleeve(4.14,4.48,.81,"steel")
    sleeve(4.39,8.98,.342,"well",.245)
    for x in np.linspace(4.55,7.77,6):
        sleeve(x-.084,x+.084,.563,"steel" if x<5 else "gun",.39)
    for t in np.arange(10)*TAU/10:
        v,w = np.cos(t),np.sin(t)
        m.beam((4.48,y+.467*v,z+.467*w),(7.88,y+.467*v,z+.467*w),
               .154,.119,"gun",.028,up=(0,v,w))
    sleeve(7.84,8.15,.504,"bronze",.32)
    sleeve(8.13,8.85,.61,"gun",.34)
    sleeve(8.82,8.99,.558,"steel",.327)
    sleeve(8.92,8.94,.309,"well",.247)


def kestrel(m):
    m.deck([(7.34,-3.6,3.7,3.3,1.33),(8.2,-4.47,3.98,3.97,1.28),
            (10.91,-4.24,3.69,3.82,1.4),(12.47,-3.5,2.62,2.82,.85),
            (12.68,-3.15,2.42,2.59,.78)],"plate",{0:"dark",1:"gun",3:"steel"})
    for s in SIGNS:
        autocannon(m,.94*s)
        m.beam((-3.9,3.35*s,9.82),(2.63,3.35*s,9.82),1.44,2.48,"plate",.45)
        m.beam((-2.54,3.37*s,11.38),(2.19,3.37*s,11.38),1.04,.93,"slab",.25)
        m.box(.98,4.04*s,9.85,2.51,.35,1.84,"dark")
        chevron(m,1,4.23*s,9.85,1.13)
        m.box(-2.01,1.77*s,12.66,2.33,1.05,.25,"gun")
        for i in range(6):
            m.box(-2.84+.33*i,s*1.77,12.81,.17,.94,.13,"steel",.039)
        for x in (-3.15,-.72,2.29):
            m.bolt((x,3.84*s,10.56),(x,4.13*s,10.56),.124)
    for a,b,r,mat in [(3.68,4.53,1.91,"gun"),(4.49,5.51,1.68,"bronze"),
                      (5.42,5.84,1.87,"dark"),(5.83,6.03,1.46,"steel"),
                      (6,6.15,1.29,"plate"),(6.11,6.27,.62,"gun")]:
        m.tube((-1.87,-a,9.99),(-1.87,-b,9.99),r,mat,segments=20)
    for t in np.arange(16)*TAU/16:
        x,z = -1.87+1.67*np.cos(t),9.99+1.67*np.sin(t)
        m.tube((x,-4.49,z),(x,-5.51,z),.125,"gun",segments=6)
        m.bolt((-1.87+1.04*np.cos(t),-6.1,9.99+1.04*np.sin(t)),
               (-1.87+1.04*np.cos(t),-6.23,9.99+1.04*np.sin(t)),.1)
    plaque(m,-1.92,4.09,9.8,2.14,1.42,1)
    for s in SIGNS:
        for i in range(4):
            x = -2.35+.59*i
            m.tube((x,2.54*s,11.44),(x,2.99*s,12.28),.206,"gun",segments=10)
            m.tube((x,2.97*s,12.24),(x,3.04*s,12.39),.225,"steel",.149,10)
    m.box(-4.27,0,9.73,.44,4.23,2.53,"dark")
    # Hinged mantlet and the three stepped deflectors below the recoil doors.
    m.box(3.66,0,9.94,.76,4.78,2.93,"dark",.29)
    for j in range(3):
        m.box(4.06,0,8.85+j*.41,.32,4.18,.27,"plate",.07)
    for s in SIGNS:
        m.box(3.87,s*2.17,10.12,.52,.52,3.04,"steel")
        for z in (9.21,10.05,10.89):
            m.bolt((4.08,2.17*s,z),(4.24,2.17*s,z),.14,"gun")
        m.beam((-3.26,s*3.68,8.23),(2.64,s*3.68,8.23),.64,.52,"steel")
        m.beam((-3.14,s*3.81,8.57),(2.55,s*3.81,8.57),.47,.31,"dark")
    for j in range(7):
        m.box(-4.53,0,8.89+j*.284,.26,3.49,.136,"gun",.045)
    # Independent binocular rangefinder on the roof.
    m.tube((.72,0,12.51),(.72,0,13.07),1.39,"gun",segments=20)
    m.box(.85,0,13.78,2.84,3.15,1.8,"dark",.37)
    m.box(.91,0,14.61,2.78,2.73,.47,"plate",.13)
    for y,r in ((-.54,.637),(.69,.373)):
        for a,b,k,mat in [(2.13,2.45,1.16,"gun"),(2.42,2.57,1,"steel"),
                          (2.54,2.6,.79,"blue"),(2.6,2.64,.52,"ice")]:
            m.tube((a,y,13.74),(b,y,13.74),k*r,mat,segments=16)


def radar(m):
    # Dished antenna tilted forward on an elevation yoke, with a central feed horn.
    m.tube((-2.6,0,16.3),(-2.6,0,18.42),.72,"gun")
    for s in SIGNS:
        m.beam((-2.62,s*.51,17.1),(-2.84,s*1.31,18.95),.29,.34,"steel")
    origin = np.array([-2.77,0,18.79])
    axis = np.array([.8,0,.6])
    turn(m,origin,axis,[(0,0,None),(0,.57,"dark"),(.16,1.37,"plate"),(.54,2.07,"plate"),
         (.65,2.08,"steel"),(.71,2.01,"steel"),(.31,1.36,"inset"),(.17,.61,"inset"),
         (.17,0,"gun")],32)
    m.tube(origin,origin+axis*1.46,.126,"steel",segments=10)
    m.tube(origin+axis*1.35,origin+axis*1.62,.231,"blue",segments=12)
    for t in np.arange(4)*TAU/4:
        rim = np.array([-.6,0,.8])*np.cos(t)+np.array([0,1,0])*np.sin(t)
        m.beam(origin+.52*axis+1.89*rim,origin+axis*1.39,.057,.061,"gun")


def bastion(m):
    m.deck([(9.34,-5.57,4.26,4.62,1.5),(10.7,-7.42,5.46,5.36,1.74),
            (13.81,-7.46,5.3,5.34,1.89),(16.44,-5.8,3.6,3.87,1.32),
            (16.88,-4.89,3.16,3.52,1.08)],"plate",{0:"gun",1:"dark",3:"steel"})
    for s in SIGNS:
        rail(m,2.73,11.99,1.52*s,15.22,1.07)
        m.box(.32,4.32*s,13.45,7.67,2.67,4.63,"plate",.68)
        m.beam((3.91,s*4.29,11.43),(4.16,s*3.86,14.98),1.83,1.26,"slab",.3)
        m.box(.49,s*5.64,13.54,5.84,.44,3.33,"gun",.14)
        m.box(.49,s*5.88,13.54,5.36,.17,2.91,"plate")
        chevron(m,1.77,s*5.99,13.63,1.55)
        plaque(m,-.84,s*5.98,13.53,2.01,1.86,s)
        for x in (-2.32,3.29):
            for z in (12.2,14.93):
                m.bolt((x,s*5.7,z),(x,s*6,z),.16)
        # Three exposed capacitor cans per cheek, protected by a sloping spine.
        for j in range(3):
            x,y = -6.86+j*1.56,5.81*s
            for z,h,r,mat in [(10.29,11.72,.87,"gun"),(11.62,15.42,.67,"blue"),
                              (15.27,16.11,.84,"steel"),(16,16.52,.66,"dark")]:
                m.tube((x,y,z),(x,y,h),r,mat,segments=12)
            for z in (12.06,13.28,14.5):
                m.tube((x,y,z),(x,y,z+.74),.74,"bronze",segments=12)
        m.box(-5.41,5.91*s,11.03,5.31,2.39,1.84,"dark",.29)
        m.box(-5.41,5.79*s,16.68,5.61,2.09,.77,"plate",.23)
        m.box(-5.43,6.77*s,13.69,5.35,.27,.39,"steel")
        for x in (-7.92,-2.96):
            m.box(x,6.52*s,13.8,.39,.83,5.18,"dark")
            for z in (12.02,13.69,15.46):
                m.bolt((x,6.84*s,z),(x,7.04*s,z),.14)
        m.beam((-3.85,s*3.81,16.17),(2.44,s*3.81,16.17),1.58,.81,"dark",.23)
        for j in range(8):
            m.box(-3.17+.63*j,s*3.82,16.62,.39,1.31,.24,"steel",.055)
        m.box(-7.48,2.31*s,12.37,.52,3.33,3.28,"gun")
        for j in range(6):
            m.box(-7.78,2.31*s,11.18+.45*j,.23,2.63,.18,"steel")
        m.box(-7.81,s*2.41,13.92,.17,2.43,.21,"red")
    m.tube((0,0,9.27),(0,0,9.62),5.87,"steel",4.87,32)
    m.tube((0,0,9.6),(0,0,9.73),5.81,"blue",5.53,32)
    cap(m,0,0,9.7,5.85,1.76,6)
    for s in SIGNS:
        m.box(-5.36,5.82*s,17.13,4.65,1.46,.21,"gun")
        for i in range(6):
            x = -7.18+.73*i
            m.tube((x,5.82*s,17.18),(x,5.82*s,17.36),.31,"steel",.21,12)
            m.bolt((x,5.82*s,17.2),(x,5.82*s,17.32),.183,"blue",10)
    m.box(.96,0,16.9,3.54,4.52,.38,"dark")
    for s in SIGNS:
        m.box(.96,1.08*s,17.13,3.31,1.95,.26,"plate")
        for j in range(5):
            m.box(.19+.45*j,1.08*s,17.29,.21,1.54,.12,"gun")
    radar(m)


def tower(m,heavy):
    plinth(m,heavy)
    if heavy:
        for i in range(8):
            start = len(m.extra)
            m.box(6.88,0,3.92,1.48,5.61,1.26,"dark",.29)
            m.box(7.46,0,3.98,.63,5.19,.81,"plate",.14)
            rotate(m,start,i*TAU/8)
    (bastion if heavy else kestrel)(m)
