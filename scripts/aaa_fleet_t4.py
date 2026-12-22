"""Tier four. Coordinates in local cells, +X nose, +Y port, +Z vertical."""
import numpy as np

from aaa_fleet_mesh import SIGNS, TAU, QUAD, UV
from aaa_fleet_fittings import cap, plaque, turn
from aaa_fleet_works import bridge
from aaa_fleet_strategic import lens, ram, UP


def factory(m):
    # The approach is x < 16, |y| < 22, z < 32. Even the crane shoes and
    # downward-facing lamps must clear that prism.
    for s in SIGNS:
        def block(x,y,z,l,w,h,mat,k=.17):
            m.box(x,s*y,z,l,w,h,mat,k)
        block(1.47,25.91,1.18,74.9,7.78,2.36,"slab",.41)
        block(1.68,25.57,17.41,71.72,1.71,30.47,"dark")
        block(1.72,25.47,32.28,71.77,5.04,5.65,"gun",.39)
        block(.81,25.22,35.81,69.21,6.56,2,"plate")
        block(-8.66,22.64,32.99,51,1.28,1.78,"bronze")
        block(-34,25.16,17.47,7.78,6.21,34.94,"dark",.49)
        for j in range(6):
            block(-36.36,26.98,15.77+j*2.88,1.52,2.38,1.74,"steel")
            block(-37.16,26.98,15.77+j*2.88,.27,1.93,.77,"ice")
        for i,(lo,hi) in enumerate(((0,6),(6,10),(10,14),(14,24),(24,35))):
            a = -39.68+min(i,3)
            z = (lo+hi)/2
            block(a+2.42,24.78,z,4.84,5.43,hi-lo-.1,"plate",.31)
            block(a,24.78,z,.41,3.52,hi-lo-.71,"well")
            block(a-.19,24.78,z,.19,1.18,hi-lo-1.42,"hot")
            block(a+1.38,22.39,z,3.26,.71,hi-lo-.22,"bronze")
        for i in range(6):
            x = -27+i*12
            m.beam((x,s*28.04,2),(x,s*26.53,31),4.09,3.26,"plate",.57)
            block(x,28.16,4.83,5.31,3.47,5.48,"dark",.49)
            block(x,29.88,5.26,3.87,.22,1.64,"iff")
            block(x,23.66,16.18,4.74,3.03,29.64,"gun",.39)
            block(x,22.19,16.56,2.47,.36,24.07,"steel")
            block(x,22.08,16.53,.81,.15,21.73,"blue",.04)
            for z in (8,28):
                for d in SIGNS:
                    m.bolt((x+d*1.25,27*s,z),(x+d*1.25,(29.66 if z==8 else 28.57)*s,z),.38)
            if i==5:
                continue
            block(x+6,26.67,16.41,7.89,1.2,25.54,"plate",.4)
            if i in (0,3):
                plaque(m,x+6,27.34*s,19.3,7.51,8.48,s)
                block(x+6,27.31,10.22,6.48,.29,5.14,"inset")
            else:
                block(x+6,27.34,16.41,6.62,.38,21.84,"vent")
                for h in range(7,28,2):
                    block(x+6,27.83,h,6.59,.91,.69,"steel")
            for d in SIGNS:
                block(x+6+2.98*d,28,31.76,5.5,.42,1.13,"ice" if i%2 else "blue")
        # Angled entrance plates sit at either end of the lintel.
        block(-35.31,20,35.31,5.61,8.22,6.36,"steel",.52)
        p = [(-38.18,20*s+u*3.82,35.33+v*2.83) for u,v in ((1,-1),(-1,-1),(-1,1),(1,1))]
        m.faces(np.array(p)[QUAD],"mark",uv=(UV*[1,-1]+[0,1])[QUAD])
    m.box(-34.42,0,34.08,5.76,52,4.12,"gun",.37)
    m.box(-37.39,0,34.22,.63,31.69,3.52,"bronze")
    m.box(-37.78,0,34.22,.32,30.43,2.46,"well")
    for j in range(12):
        m.box(-37.96,(j-5.5)*2.46,34.22,.23,1.89,.81,"hot")
    # Two double-web trusses. The upper rail clears the vehicle roof.
    for x in (-27,9):
        bridge(m,x,22,32.34)
        for s in SIGNS:
            m.box(x,18.79*s,34.81,5.71,4.36,4.57,"gun",.34)
            for d in SIGNS:
                m.box(x+2.86*d,18.79*s,34.91,.37,3.71,3.47,"vent")
    for x in (-18,-9,0):
        m.box(x,0,36.73,8.87,48.32,2.43,"dark",.49)
        for s in SIGNS:
            m.box(x,11.98*s,38.17,8.56,23.66,1.57,"plate",.27)
            m.box(x,19.53*s,39.02,7.58,7.89,.38,"vent")
        m.box(x,0,39.16,8.12,1.39,.53,"iff")
    for x in (-17.95,.05):
        for y in (-8.4,8.4):
            turn(m,(x,y,0),UP,[(38.76,5.76,None),(39.51,5.76,"gun"),
                 (39.82,5.46,"steel"),(40.54,5.46,"blue"),(40.82,5.2,"gun"),
                 (40.82,4.62,"plate"),(40.82,4.03,"ice"),(40.61,3.82,"bronze"),
                 (39.32,3.82,"well"),(39.32,2.58,"blue"),(39.57,2.38,"gun"),
                 (39.57,0,"inset")],28)
            for a in np.arange(8)*TAU/8:
                u,v = np.cos(a),np.sin(a)
                m.beam((x+4.4*u,y+4.4*v,40.86),(x+5.88*u,y+5.88*v,40.86),
                       .99,.76,"steel",.16)
    # Reactor service hall and two open, hot furnace stacks.
    m.box(28,0,1.04,24,59.86,2.08,"slab",.36)
    m.box(27.84,0,17.33,23.63,49.57,32.73,"gun",.87)
    m.box(16.43,0,17.39,.81,26.15,27.86,"well")
    for j in range(9):
        m.box(16.17,0,5.81+j*2.76,.31,23.67,1.89,"inset")
    m.box(25.41,0,35.73,24.47,48.62,5.39,"plate",.71)
    m.box(28,0,41.01,16.61,35,6.14,"dark",.73)
    for i in range(9):
        m.box(19.52,3.71*(i-4),41.72,.59,3.34,1.93,"blue" if i%3 else "iff")
    for s in SIGNS:
        y = 11*s
        m.box(28,17.54*s,41.02,14.61,.56,4.71,"vent")
        for j in range(8):
            m.box(21.83+j*1.76,17.94*s,41.12,.73,.81,4.32,"steel")
        for d in SIGNS:
            m.beam((28+4.41*d,16.98*s,41.66),(28+4.41*d,15.81*s,50.69),
                   .98,1.11,"bronze",.21)
        for j in range(3):
            b = s*(4.04+8.07*j)
            m.box(39.6,b,17.26,.63,7.91,29.24,"plate")
            m.box(39.91,b,19.2,.15,6.71,18.43,"vent")
            m.box(39.92,b,7.15,.14,6.18,.79,"hot")
            for i in range(6):
                m.box(39.91,b,11.56+i*3.04,.18,6.97,.91,"steel",.06)
        turn(m,(28,y,0),UP,[(43.91,5.54,None),(45.49,5.54,"steel"),
             (45.96,4.71,"gun"),(51.34,4.71,"hot"),(51.66,5.22,"bronze"),
             (53.61,5.22,"plate"),(54.39,4.67,"steel"),(54.39,3.91,"gun"),
             (53.88,3.61,"bronze"),(52.23,3.61,"dark"),(52.23,0,"hot")],32)
        for a in np.arange(12)*TAU/12:
            u,v = np.cos(a),np.sin(a)
            m.box(28+4.81*u,y+4.81*v,48.77,1.34,1.34,7.12,"gun")
            m.bolt((28+4.32*u,y+4.32*v,54.29),(28+4.32*u,y+4.32*v,54.88),.29)
        for j in (-2,0,2):
            m.box(28,y+j,54.47,7.74,.56,.58,"steel")


def runner(m,x,y,length):
    s = np.sign(y)
    m.box(x,y,1.49,length,9.96,2.98,"rubber",.79)
    m.box(x,y,4.71,length-3.98,8.72,3.94,"gun",.52)
    for d in SIGNS:
        u = x+d*.22*length
        m.box(u,y,7.14,length*.39,8,1.72,"plate",.43)
        m.box(u,y,8.01,length*.32,5.9,.37,"vent")
        m.box(u,y+4.35*s,5.09,length*.34,.39,1.84,"inset")
        m.box(u,y+4.58*s,5.13,length*.28,.19,.55,"ice")
        m.box(u,y+4.91*s,2.12,length*.38,.17,.81,"iff")
        m.beam((u,y-2.51*s,5.22),(u,y-12.31*s,10.56),4.98,3.32,"plate",.57)
        ram(m,(u+2.39,y-2*s,5.21),(u+2.39,y-11.52*s,10.62),.82)
        for i in range(5):
            m.box(u+(i-2)*.059*length,y,8.25,.49,5.71,.56,"steel")


def turbine(m,x,y,z,r):
    # Rear-facing turbine. A ring of swept vanes surrounds the luminous shaft.
    turn(m,(x,y,z),(-1,0,0),[(-2.51*r,0,None),(-2.51*r,.72*r,"dark"),
         (-1.89*r,r,"plate"),(-.9*r,r,"dark"),(-.86*r,1.03*r,"bronze"),
         (-.67*r,1.03*r,"steel"),(-.61*r,.96*r,"plate"),(-.09*r,.96*r,"gun"),
         (0,.87*r,"steel"),(0,.71*r,"dark"),(-.25*r,.66*r,"blue"),
         (-.46*r,.63*r,"well"),(-.46*r,0,"gun")],24)
    for a in np.arange(12)*TAU/12:
        u,v = np.cos(a),np.sin(a)
        m.beam((x+.19*r,y+.2*r*u,z+.2*r*v),
               (x+.13*r,y+r*(.61*u-.19*v),z+r*(.61*v+.19*u)),
               .12*r,.1*r,"steel",.09)
    m.bolt((x+.55*r,y,z),(x+.07*r,y,z),.25*r,"bronze",12)
    m.bolt((x+.08*r,y,z),(x+.03*r,y,z),.16*r,"ice",12)


def chassis(m,large):
    w = 17 if large else 15
    a = 24 if large else 22
    m.deck([(5 if large else 6,-a*.52,a*.52,8.8,3),(8.98,-a*.52,a*.52,8.8,3),
            (9,-a,a,w,5),(12.98,-a,a,w,5),(14,-a+1,a-1,w-.91,4)],
           "dark",{1:"gun",2:"plate",3:"steel"})
    m.deck([(13,-5,5,5,1.41),(20,-5,5,5,1.41),(23,-4,4,4,1)],"plate",{0:"gun"})
    for s in SIGNS:
        m.box(0,5.04*s,17.41,8.87,.69,4.91,"vent")
        m.box(0,5.42*s,17.47,7.27,.28,.88,"blue")
        if large:
            for x in (-22,22):
                runner(m,x,26*s,26)
            turbine(m,-37.72,20*s,17.77,7.03)
            m.beam((-19,13*s,12),(-25,20*s,16),7.51,5.83,"dark",.61)
        else:
            runner(m,0,34*s,48)
            turbine(m,-27.69,7*s,19.36,5.08)
        for d in SIGNS:
            m.box(d*12,8*s,14.17,12.99,9.74,1.33,"plate",.46)
            m.box(d*12,8*s,14.97,10.39,7.88,.41,"inset")
            # Braided feed and a stepped radiator cassette below each shoulder.
            m.box(d*11.37,(w-.21)*s,11.84,10.43,1.22,4.44,"gun",.39)
            for i in range(7):
                m.box(d*(7.26+1.37*i),(w+.52)*s,11.86,.71,.99,3.89,"steel")
            for j in range(2):
                m.beam((d*5,(w-2.21+j)*s,14.13),(d*17.24,(w-2.21+j)*s,14.13),
                       .61,.67,"bronze" if j else "blue")
    nose = 37.75 if large else 27.77
    end = 26.57 if large else 23.61
    m.deck([(11 if large else 14,17,nose-4,5.26,2),(18,18,nose-1,5.92,1.6),
            (21,19,nose-1,5.59,1.31),(end,19.5,nose-5,4.31,1.06)],"plate",{1:"well"})
    for s in SIGNS:
        lens(m,nose-1.13,2.33*s,19.55,1.71)
        m.box(nose-6,5.57*s,18.21,7.41,.63,2.16,"iff")
    for j in range(5):
        m.box((nose+14.5)/2,(j-2)*1.51,end+.18,nose-25,.71,.52,"steel")


def bell(m,x,y):
    # The vaulted shell hangs free of the deck. Keep the 27.5-cell lip open.
    turn(m,(x,y,0),UP,[(27.58,6.86,None),(27.58,8.19,"bronze"),
         (28.33,8.23,"steel"),(28.89,8.09,"ice"),(29.59,7.89,"gun"),
         (38.72,6.91,"bronze"),(39.79,7.13,"steel"),(40.44,6.73,"dark"),
         (40.44,4.59,"blue"),(44.18,4.13,"gun"),(46.36,3.54,"ice"),
         (49.62,2.38,"bronze"),(49.62,1.46,"steel"),(52.43,1.46,"gun"),
         (52.43,0,"steel")],24)
    turn(m,(x,y,0),UP,[(40.37,0,None),(40.37,5.51,"well"),(29.39,6.51,"dark"),
         (27.58,6.86,"blue")],24)
    cap(m,x,y,40.46,6.72,9.24)
    for i in range(12):
        a = (i+.5)*TAU/12
        u,v = np.cos(a),np.sin(a)
        def at(r,h):
            return (x+u*r,y+v*r,h)
        m.beam(at(7.81,29.52),at(6.96,39.46),.94,.76,"plate",.19)
        m.beam(at(8.13,30.23),at(7.45,38.67),.39,.24,"ice" if i%3==0 else "gun",.08)
        if i%3==0:
            m.beam(at(6.74,40.41),at(2.59,49.51),.52,.62,"bronze",.09)
        if i%2:
            m.beam(at(7.85,29.88),at(7.01,39.58),2.37,1.08,"dark",.16)
            m.beam(at(8.27,30.36),at(7.44,38.94),1.87,.59,"plate")
    for s in SIGNS:
        xp = x+10.2*s
        m.box(xp,y,17.41,3.22,5.04,6.64,"dark",.49)
        m.beam((xp-1.42*s,y,15.31),(xp,y,24.14),4.34,2.77,"plate",.41)
        m.box(xp,y+2.52*np.sign(y),17.81,2.36,.27,3.29,"inset")
        ram(m,(xp,y,17.4),(xp,y,39.51),1.52)
        m.box(xp,y,31.54,2.81,2.38,15.77,"plate",.42)
        m.box(xp,y+1.23*np.sign(y),31.23,1.33,.47,13.47,"blue")
        path = [(xp,y,39),(x+8.2*s,y,47),(x+3.5*s,y,52),(x,y,52.5)]
        for a,b in zip(path,path[1:]):
            m.beam(a,b,2.53,2.49,"plate",.44)
            m.beam(np.add(a,[0,1.28,0]),np.add(b,[0,1.28,0]),.41,.63,"bronze")
        for u,v,h in path[:-1]:
            m.tube((u,v-1.42,h),(u,v+1.42,h),1.55,"gun",segments=8)
            m.bolt((u,v+1.41*np.sign(v),h),(u,v+1.74*np.sign(v),h),.86,"bronze")


def kupel(m):
    chassis(m,True)
    for x in (-13,12):
        for y in (9,-8):
            bell(m,x,y)
    turn(m,(0,0,0),UP,[(22.81,4.17,None),(35,2.44,"plate"),(38,3.17,"bronze"),
         (39.65,3.17,"steel"),(40,1.51,"blue"),(48.93,.89,"ice"),
         (50.36,2.54,"bronze"),(51.34,2.54,"gun"),(51.34,0,"blue")],20)
    for s in SIGNS:
        m.box(2.51*s,0,45.46,1.48,1.62,15.27,"dark")
        m.beam((2.51*s,0,52.5),(0,0,56.34),1.27,1.28,"steel",.23)
        for j in range(4):
            m.box(2.61*s,0,40.71+j*2.15,1.65,2.14,.43,"bronze")
        for i in range(7):
            m.box(26.58+i*1.12,5.52*s,22.64,.52,.62,3.63,"gun")
    m.tube((0,0,51.25),(0,0,56.82),.89,"ice",segments=12)
    cap(m,0,0,51.47,3.43,5.51)


def spool(m,s):
    y = 21.5*s
    # The open space between the axle and three staggered flux rims is visible
    # through both sides. The luminous spokes lie between the facing plates.
    turn(m,(0,y,22),(0,s,0),[(-5,0,None),(-5,5.88,"steel"),(-4.37,6.41,"bronze"),
         (-3.47,6.41,"gun"),(-3.34,5.63,"plate"),(3.35,5.63,"dark"),
         (3.63,6.36,"steel"),(4.79,6.36,"bronze"),(5,5.84,"gun"),
         (5,4.69,"plate"),(4.82,4.39,"ice"),(4.82,3.84,"blue"),
         (5.21,3.47,"dark"),(5.21,0,"inset")],32)
    for h,r,mat in ((-4.62,14.61,"plate"),(-1.43,15.56,"gun"),(2.69,14.96,"plate")):
        turn(m,(0,y,22),(0,s,0),[(h,11.16,None),(h,r-.42,"dark"),
             (h+.36,r,"steel"),(h+1.67,r,mat),(h+2,r-.34,"bronze"),
             (h+2,11.72,mat),(h+1.89,11.06,"blue"),(h,11.16,"gun")],40)
    for i in range(16):
        a = TAU*i/16
        def at(r,t=0,h=0):
            u,v = np.cos(a+t),np.sin(a+t)
            return (r*u,y+h*s,22+r*v)
        m.beam(at(5.4,.15),at(11.74),1.21,1.57,"blue",.23)
        m.beam(at(5.71,.15,.69),at(11.52,0,.69),.51,.64,"ice")
        m.beam(at(14.86,0,-3.48),at(14.86,0,3.48),1.86,2.32,"plate",.31)
        m.beam(at(13.81,.024,4.78),at(13.81,.31,4.78),.53,.61,
               "hot" if i%4==0 else "ice")
        m.bolt(at(12.37,0,4.61),at(12.37,0,5.11),.43,"steel")
        m.bolt(at(5.26,0,4.89),at(5.26,0,5.22),.29,"gun")
    # Two tall opposed tines held off the rim by a central crosshead.
    m.box(0,y,38.14,2.93,3.59,6.63,"steel",.43)
    m.tube((0,y-2.32,41),(0,y+2.32,41),1.86,"bronze",segments=12)
    for d in SIGNS:
        m.beam((0,y,41),(10*d,y,45),2.21,2.17,"gun",.42)
        m.beam((0,y+s,41.41),(10*d,y+s,45.41),.52,.59,"ice")
        m.beam((7*d,y,38),(11*d,y,47.26),4.37,4.68,"plate",.63)
        m.beam((4.67*d,y,40.31),(8.44*d,y,46.88),3.49,2.47,"dark",.49)
        m.beam((4.53*d,y+1.77*s,40.42),(8.57*d,y+1.77*s,46.92),.56,.84,"hot")
        m.beam((8.44*d,y,46.73),(11.81*d,y,47.63),4.14,2.46,"iff",.29)
        m.bolt((10*d,y+2.06*s,44.66),(10*d,y+2.57*s,44.66),1.05,"gun",10)
        m.bolt((10*d,y+2.51*s,44.66),(10*d,y+2.78*s,44.66),.61,"ice",10)


def pryaha(m):
    chassis(m,False)
    for s in SIGNS:
        spool(m,s)
        # Cantilevered arms start at the shoulder and turn outward past the spools.
        path = [(-16,s*12,12),(-19,s*29,23),(-15,s*34,36),(-5,s*34,43)]
        for a,b in zip(path,path[1:]):
            ram(m,a,b,1.24)
            for d in SIGNS:
                off = np.array([d*.91,0,.51])
                m.beam(a+off,b+off,.58,.67,"blue" if d<0 else "bronze")
        for x,y,z in path[1:]:
            m.tube((x,y-1.52,z),(x,y+1.52,z),1.72,"steel",segments=10)
            m.bolt((x,y+1.46*s,z),(x,y+1.91*s,z),1,"hot",10)
        m.beam((-16,34*s,37),(-7,34*s,43),1.79,6.31,"plate",.37)
        m.beam((-16,35*s,38),(-8,35*s,43),.36,1.27,"iff")
        for d in SIGNS:
            m.beam((16*d,12*s,13),(9*d,21.5*s,18),3.47,3.44,"plate",.53)
            m.beam((18*d,10*s,13),(17*d,19*s,16),1.27,1.37,"steel",.19)
            m.beam((17*d,16*s,14),(9*d,21*s,21),.89,.94,"bronze",.17)
            ram(m,(7*d,21.5*s,15.24),(5*d,21.5*s,21.26),.64)
        m.box(0,8.44*s,15.6,8.86,5.81,2.39,"dark",.37)
        for i in range(7):
            m.box(-3.37+i*1.12,8.44*s,17.01,.57,5.38,1.19,"steel")
        plaque(m,0,11.4*s,15.71,6.74,2.07,s)
