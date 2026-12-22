"""Kil gantries and Greben's split-level, eight-berth loading apron."""
import numpy as np
from aaa_fleet_mesh import SIGNS, TAU
from aaa_fleet_fittings import plaque, turn


def bridge(m,x,w,h):
    # Two independent open-web girders with a trolley riding between them.
    for d in SIGNS:
        a = x+d*1.78
        for z in (h+.43,h+6.78):
            m.box(a,0,z,1.32,2*w+5,1.17,"steel",.23)
            m.box(a+d*.67,0,z,.17,2*w+4,.56,"bronze")
        for i in range(10):
            y = (w+2)*(i/5-1)
            lo,hi = (h+.75,h+6.5) if i%2 else (h+6.5,h+.75)
            m.beam((a,y,lo),(a,y+(w+2)/5,hi),.85,.85,"plate",.14)
            m.bolt((a+d*.53,y,lo),(a+d*.82,y,lo),.36,"gun")
        m.box(x,d*(w+1),h+3.33,5.6,3.98,7.23,"dark",.49)
        m.box(x,d*(w+1),h+7.13,4.76,3.12,.64,"iff")
    y = -w*.3 if x<0 else w*.3
    m.box(x,y,h+4.4,6.53,7.92,4.26,"bronze",.66)
    m.box(x,y,h+6.77,5.84,7.25,.78,"gun",.3)
    m.box(x,y,h+7.29,4.76,5.78,.41,"vent")
    m.tube((x,y,h+.12),(x,y,h+2.6),2.1,"gun",segments=16)
    m.bolt((x,y,h+.33),(x,y,h-.05),1.69,"hot",16)


def portal(m,w,h):
    for s in SIGNS:
        y = s*(w+2.7)
        m.box(-34,s*(w+26)/2,(h+2)/2,7.63,26-w,h+2,"dark",.86)
        for i,(lo,hi) in enumerate(((0,6),(6,10),(10,14),(14,h+3))):
            a = -39.69+i
            mid = (lo+hi)/2
            m.box(a+2.64,y,mid,5.28,5.34,hi-lo-.1,"plate",.39)
            m.box(a+.06,y,mid,.39,3.34,hi-lo-.79,"well")
            m.box(a-.01,y,mid,.49,.69,hi-lo-1.11,"ice")
            m.box(a+1.48,y-2.27*s,mid,3.02,.68,hi-lo-.16,"bronze")
        m.beam((-35,s*(w+2),h-4),(-35,s*(w-3),h+1),3.29,2.38,"gun",.38)
        m.box(-34,26.24*s,h*.5,4.83,3,h-.31,"plate",.4)
        for j in range(6):
            z = 2+j*1.64
            m.beam((-36.51,25.24*s,z),(-36.51,27.28*s,z+1.25),.32,.82,"bronze")
    m.box(-34.51,0,h+1.96,5.39,53,4.04,"gun",.53)
    m.box(-37.32,0,h+2.17,.71,w*2+6,3.27,"plate",.3)
    m.box(-37.72,0,h+2.14,.24,w*2-1,1.89,"well")
    for y in np.linspace(-w+2,w-2,13):
        m.box(-37.91,y,h+2.19,.25,w*.107,.61,"hot")
    for d in SIGNS:
        m.box(-34.81,d*(w+1),h+4.41,4.18,5.39,1.17,"iff")


def service_house(m,h,large):
    # The rear equipment bay lies beyond the vehicle approach.
    m.box(28,0,1.09,24,59.88,2.18,"slab",.47)
    m.box(37.74,0,h/2+1,3.87,49.94,h+2,"gun",.72)
    m.box(27.29,0,h+.84,20.46,49,3.28,"dark",.69)
    for s in SIGNS:
        m.box(27.1,s*23.63,h/2,19.94,3.32,h,"dark",.49)
        m.box(17.65,s*19.15,h/2,3.16,12.15,h,"gun",.51)
        m.box(15.91,s*19.15,h/2,.61,6.81,h-6,"vent")
        m.box(15.49,s*14.53,h/2,.28,.84,h-5,"hot")
        for j in range(3):
            y = s*(4.08+8.13*j)
            m.box(39.66,y,h/2+1,.63,7.89,h-1,"plate",.2)
            m.box(39.93,y,h*.66,.14,6.12,h*.43,"vent")
            m.box(39.94,y,h*.31,.11,6.52,.62,"hot")
    m.box(22,0,h/2+1,3.77,12,h-2,"dark",.46)
    m.box(19.94,0,h*.53,.63,10,h*.71,"well")
    for j in range(7):
        m.box(19.59,0,4.6+j*(h-7)/7,.2,9.12,.65,"hot")
    m.box(28,0,h+5.81,15.87,35,7.14,"gun",.9)
    m.box(28,0,h+9.32,15.66,35.37,1.07,"plate",.34)
    for j in range(9):
        m.box(19.92,3.61*(j-4),h+7.24,.51,3.31,1.64,"blue" if j%4 else "dark")
    for s in SIGNS:
        y = 11*s
        m.box(28,s*17.53,h+6.19,12,.43,4.37,"inset")
        m.box(28,s*17.88,h+6.21,8.7,.34,.68,"ice")
        if large:
            m.box(28,y,39.17,10.64,11.44,4.24,"dark",.71)
            turn(m,(28,y,0),(0,0,1),[(40,5.41,None),(41.53,5.41,"steel"),
                (41.89,4.78,"bronze"),(43.19,4.78,"hot"),(43.33,5.13,"gun"),
                (44.46,5.13,"plate"),(44.91,4.71,"steel"),(44.91,3.66,"gun"),
                (42.54,3.34,"bronze"),(42.54,0,"hot")],32)
            for i in range(12):
                a = i*TAU/12
                x,b = 28+4.82*np.cos(a),y+4.82*np.sin(a)
                m.box(x,b,42.4,.91,.91,2.63,"gun")
        else:
            m.tube((28,y,29.52),(28,y,30.96),5.64,"steel",4.94,28)
            m.bolt((28,y,29.53),(28,y,30.11),5.03,"well",24)
            for a in np.arange(12)*TAU/12:
                u,v = np.cos(a),np.sin(a)
                m.beam((28+u,y+v,30.48),(28+4.2*u-v,y+4.2*v+u,30.48),1.43,.56,"gun",.21)
            m.bolt((28,y,30.07),(28,y,30.87),1.32,"bronze",12)


def factory(m,large):
    w,h = (21,28) if large else (14,20)
    portal(m,w,h)
    service_house(m,h,large)
    for s in SIGNS:
        def block(x,y,z,l,b,t,mat,k=.17):
            m.box(x,y*s,z,l,b,t,mat,k)
        block(1.47,(29+w)/2,1.14,74.9,29-w,2.28,"slab",.48)
        block(.6,w+.78,2.58,73.43,1.47,.74,"gun")
        block(1,25.32,h/2+1,71.69,1.63,h-1,"dark")
        block(2,26,h,73,3.48,4.93,"gun",.4)
        block(1,26.34,h+3.65,72,3.65,2.18,"plate")
        block(-8,w+1,h+.65,52,1.75,1.46,"bronze")
        for j in range(12):
            x = -32+j*5.99
            block(x,w+.67,2.97,4.66,.47,.23,"ice" if j%2 else "steel")
            block(x,27.84,h-.65,5.52,.27,1.44,"blue" if j%3 else "iff")
            block(x,29.07,1.42,5.71,1.08,1.68,"slab")
        for j,x in enumerate((-27,-15,-3,9,21,33)):
            block(x,(w+25)/2,h/2,4.01,25-w,h,"gun",.44)
            block(x,w+.53,h*.49,2.97,1.04,h*.69,"plate")
            block(x,w+.09,h*.49,1.16,.41,h*.56,"hot")
            m.beam((x,s*28.17,2),(x,s*26.55,h-1),3.82,3.19,"plate",.45)
            block(x,28.24,4.28,5.17,3.42,4.26,"dark",.53)
            block(x,29.88,4.44,3.38,.21,1.59,"iff")
            for z in (7,h-3):
                for d in SIGNS:
                    m.bolt((x+d*1.16,27.45*s,z),(x+d*1.16,(29.4 if z==7 else 28.36)*s,z),.32)
            if j<5:
                mid = x+6
                block(mid,26.36,h*.5,7.92,.88,h-5,"gun")
                if j%2:
                    block(mid,26.93,h*.49,7.83,.77,h-7,"plate")
                    plaque(m,mid,s*27.34,h*.51,7.33,8,s)
                else:
                    block(mid,26.96,h*.51,7.46,.57,h-8,"vent")
                    for z in np.linspace(5,h-5,8):
                        block(mid,27.5,z,7.04,.99,.63,"steel")
                block(mid,26.95,3.41,6.63,.88,.48,"bronze")
        for j in range(4):
            x = -24+j*12
            block(x,21,h+4.12,11.85,10.15,1.62,"plate")
            block(x,21,h+5.01,10.63,8.74,.61,"vent")
            for k in range(6):
                block(x+1.58*(k-2.5),21,h+5.59,.77,8.09,.73,"steel")
    for x in (-27,9):
        bridge(m,x,w,h)
    for x in (-17.87,-8.99,.11,16.54):
        length = 8.67 if x<5 else 6.37
        m.box(x,0,h+4.27,length,32,1.55,"dark",.34)
        for s in SIGNS:
            m.box(x,s*8,h+5.33,length-.54,15.38,1.11,"plate",.25)
            m.box(x,s*8,h+5.97,length-1.61,12.18,.32,"inset")
        m.box(x,0,h+5.91,length-.57,1.22,.56,"iff")
    if large:
        for x in (-17.87,.11):
            for y in (-7.77,7.77):
                m.tube((x,y,h+6),(x,y,h+7.17),3.97,"gun",2.84,24)
                m.tube((x,y,h+7.14),(x,y,h+7.4),3.69,"ice",3.17,24)
                m.bolt((x,y,h+6),(x,y,h+6.75),2.23,"blue",16)
        for s in SIGNS:
            m.box(-8,s*24.4,h-6.46,47,2.35,1.63,"steel",.36)
            for j in range(10):
                m.box(-29+j*4.68,s*23.43,h-5.22,.29,.29,2.12,"bronze")
            m.box(-8,s*23.43,h-4.2,43.32,.31,.31,"bronze")


def landing(m,x,y,h):
    m.box(x,y,h-.98,16,8,1.24,"gun",.29)
    m.box(x,y,h-.39,15.42,7.54,.41,"inset")
    for s in SIGNS:
        m.box(x,s*3.59+y,h-.19,15.79,.65,.38,"steel")
        m.box(x+s*7.41,y,h-.17,1.16,6.67,.34,"bronze")
        m.box(x,y+s*1.21,h-.14,9.51,.39,.28,"iff")
        for d in SIGNS:
            m.box(x+d*5.83,y+s*3.52,h-.13,1.49,.77,.26,"hot")
        for j in range(4):
            m.beam((x+s*6.92,y-2.87+j*1.48,h-.05),(x+s*7.9,y-2.14+j*1.48,h-.05),.58,.1,"rubber")


def greben(m):
    m.deck([(0,-44,44,20,1),(2.56,-44,44,20,1),(3,-43.58,43.6,19.81,1)],"slab",{1:"steel"})
    m.box(10,0,4,65,37,2.28,"dark",.48)
    m.box(-33,0,11.19,4,39.82,.81,"gun")
    m.box(-14,0,50.02,4,39.82,.82,"gun")
    for y in (-15,-5,5,15):
        landing(m,-33,y,13)
        landing(m,-14,y,52)
        for x in (-39,-27):
            m.box(x,y,7.18,2.22,2.21,8.38,"steel",.38)
            m.box(x,y,8.36,2.77,2.71,1.63,"bronze")
            m.box(x,y,4.07,3.21,2.97,2.37,"gun")
    for s in SIGNS:
        y = s*10
        m.box(10,y,26.88,63.84,15.94,45.91,"dark",.56)
        m.box(10,y,49.71,64,15.67,1.02,"gun",.35)
        for i in range(7):
            x = -2+i*7
            m.box(x,y,50.81,2.35,15.73,1.89,"gun",.37)
            m.box(x,y,51.57,1.73,14.61,.86,"steel",.23)
            for d in SIGNS:
                m.box(x,y+d*5.32,51.58,2.15,2.64,.82,"plate")
                m.bolt((x,y+d*5.32,51.87),(x,y+d*5.32,52),.41,"gun")
            if i<6:
                m.box(x+3.5,y,50.29,4.42,13.91,.54,"vent")
                for k in range(5):
                    m.box(x+1.76+.86*k,y,50.74,.41,12.19,.62,"steel")
                m.box(x+3.5,y+s*6.79,50.64,3.98,.49,.34,"hot")
        for d in SIGNS:
            # Load shutters on the vertical end walls, clear of the pad footprints.
            end = 10+32*d
            for z in (11,26,41):
                m.box(end,y,z,.77,14.67,14.61,"plate",.31)
                m.box(end+d*.41,y,z,.45,11.98,11.71,"well")
                for j in range(7):
                    m.box(end+d*.73,y,z-4.61+1.54*j,.55,10.84,1.31,"gun" if j%3 else "inset")
                for k in SIGNS:
                    m.box(end+d*.72,y+k*6.6,z,.74,.71,13.54,"steel")
                    m.box(end+d*1.14,y+k*6.6,z+3.41,.2,.44,4.3,"hot")
        for j in range(6):
            x = -16.57+j*10.61
            m.box(x,18.05*s,5.72,10.4,2.87,5.37,"slab",.39)
            for k,z in enumerate((14.51,28.39,42.22)):
                m.box(x,s*18.15,z,10.35,.93,13.35,"plate",.38)
                m.box(x,s*18.72,z,8.22,.39,10.43,"dark")
                if (j+k)%4==0:
                    plaque(m,x,s*18.94,z,8.04,9.61,s)
                else:
                    m.box(x,s*18.97,z+.97,7.52,.44,7.92,"inset" if k else "vent")
                    for i in range(3):
                        m.box(x+1.72*i-1.72,s*19.26,z-3.98,1.19,.22,.52,"hot" if k==0 else "steel")
                for dx in SIGNS:
                    for dz in SIGNS:
                        m.bolt((x+4.41*dx,s*18.51,z+5.73*dz),(x+4.41*dx,s*18.96,z+5.73*dz),.24)
            m.box(x-5.11,s*19.04,27.55,1.02,1.63,44.82,"steel",.29)
            for z in (9,23,37,48):
                m.box(x-5.11,s*19.18,z,1.72,1.57,1.92,"gun")
            m.box(x-5.11,s*19.9,31,.54,.19,7.39,"iff")
            m.box(x,s*19.05,6.46,7.97,.94,1.49,"gun")
            for i in range(5):
                a = x-3.39+1.49*i
                m.beam((a,s*19.59,5.89),(a+.95,s*19.59,7.04),.19,.78,"bronze")
        for z in (21.39,35.32,49.08):
            m.tube((-21.74,18.93*s,z),(41.57,18.93*s,z),.39,"bronze",segments=10)
        # Low intake rollers connect the loading apron to the two vaults.
        m.tube((-43.62,y,6.84),(-39.79,y,6.84),4.49,"gun",3.48,24)
        m.tube((-43.83,y,6.84),(-43.61,y,6.84),3.95,"hot",3.56,24)
        m.box(-40,y,6.72,.44,7.54,7.44,"vent")
    m.box(-21.96,0,46.6,2.6,4.93,4.12,"gun")
    m.box(-23.31,0,46.61,.37,3.88,1.28,"ice")
    m.box(41.47,0,49.51,2.59,6.7,1.71,"gun")
    m.tube((41.5,0,49.44),(41.5,0,51.55),1.38,"steel")
    m.bolt((41.5,0,51.5),(41.5,0,52),.94,"hot",12)
