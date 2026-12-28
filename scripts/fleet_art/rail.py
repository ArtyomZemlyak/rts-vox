"""Original rolling-stock equipment for the Studio volume exports at 100 mm.

Every surface is a closed convex solid, clipped to its real owners by stock_fleet.
The repeating deck bay is 60 dm and the track pitch 40 dm. Coordinates are XYZ
from the low corner, nose at +X. The artist works on a single rigid chassis.
"""

from math import cos, sin, tau

from meridian import (
    ALLOY, COPPER, CORE, DISPLAY, GLASS, GRAPHITE, IVORY, Model,
    ORANGE, PLATE, RUBBER, SLATE, STEEL, rect,
)


def sweep(m, finish, base, delta):
    """Prismatic glass and armour ramps. The end planes stay parallel."""
    top = [tuple(a + b for a, b in zip(p, delta)) for p in base]
    m.add(finish, [base, top] + [
        [base[i-1], base[i], top[i], top[i-1]] for i in range(len(base))
    ], "swept fairing")


def band(m, finish, x0, x1, centre, inner, outer, count, gap=0):
    """Circular collar built of separate annular sectors, axis along the train."""
    y, z = centre
    for i in range(count):
        a = (i - 0.5) * tau / count + gap
        b = (i + 0.5) * tau / count - gap
        loop = [(y + cos(t)*r, z + sin(t)*r)
                for t, r in [(a, inner), (a, outer), (b, outer), (b, inner)]]
        m.extrusion(finish, 0, x0, x1, loop)


class Flank:
    """Port and starboard tools. Distances measure inwards from the box edge."""

    def __init__(self, m, width, port):
        self.m = m
        self.width = width
        self.port = port

    def z(self, depth):
        return depth if self.port else self.width - depth

    def span(self, a, b):
        return sorted([self.z(a), self.z(b)])

    def plate(self, mat, d, back, outline, bevel=.12):
        self.m.extrusion(mat, 2, *self.span(d, back), outline, bevel)

    def strip(self, mat, d, back, x0, y0, x1, y1, cut=.18, bevel=.1):
        self.plate(mat, d, back, rect(x0, y0, x1, y1, cut), bevel)

    def boss(self, mat, d, back, x, y, radius, sides=8):
        self.m.cylinder(mat, 2, *self.span(d, back), x, y, radius, sides, .06)

    def rail(self, mat, d, p, q, radius):
        self.m.tube(mat, (*p, self.z(d)), (*q, self.z(d)), radius, 8)


def cab(m, side):
    # A raked wraparound windshield. The lateral windows lean in at the roof.
    z = side.z
    for mat, y, height, d0, d1 in [
        (GRAPHITE, 23.45, 7.65, 3.13, 4.65),
        (GLASS, 24.05, 6.43, 2.98, 3.65),
        (DISPLAY, 27.91, .57, 2.84, 3.25),
    ]:
        def corner(t, d):
            return t, z(d + (t - 23.45)*.34)
        m.extrusion(mat, 0, 101.9, 116.12, [
            corner(y, d0), corner(y, d1),
            corner(y + height, d1), corner(y + height, d0)
        ])
    # Wedge between side and front glass, with continuous converging sightline.
    for mat, t0, t1, edge in [
        (GRAPHITE, 0., 1., 0.), (GLASS, .075, .92, .17), (DISPLAY, .575, .65, .31)
    ]:
        loop = [
            (115.35, 3.25-edge), (118.7, 3.25-edge), (123.58+edge, 7.74-edge),
            (123.58+edge, 9.41), (121.77, 9.41), (115.35, 4.72)
        ]
        # Keep the diagonal corner convex and coplanar as the pilot narrows.
        v = (-3.82, 7.65, 2.6 if side.port else -2.6)
        base = [(x+v[0]*t0, 23.45+v[1]*t0, z(d)+v[2]*t0) for x,d in loop]
        sweep(m, mat, base, [c*(t1-t0) for c in v])

    side.plate(PLATE, 3.24, 4.18, [
        (97, 16.0), (100, 14.5), (118, 14.5), (120.25, 16.8),
        (120.25, 20.25), (117.42, 23.47), (101, 23.47), (97, 20.3)
    ], .29)
    side.plate(IVORY, 3.06, 4.45, [
        (83.5, 18.2), (86.1, 15.6), (96.5, 15.6), (101.8, 24),
        (101.8, 27.2), (86.2, 27.2), (83.5, 24.4)
    ], .25)
    side.plate(ORANGE, 2.87, 3.28, [(86,16.3),(88,16.3),(90.6,26.8),(88.6,26.8)])
    side.strip(GRAPHITE, 2.91, 3.2, 92, 22.15, 98, 25.85, .55)
    side.strip(GLASS, 2.78, 3.12, 92.4, 22.5, 97.6, 25.5, .45)
    side.strip(SLATE, 2.9, 3.4, 91.25, 17.45, 96.35, 20.3)
    side.strip(ALLOY, 3.02, 3.6, 105, 19.8, 119.55, 20.68)
    side.strip(GRAPHITE, 3.02, 3.85, 100, 15.35, 114, 16.03)
    for x in [101.4, 112.6]:
        side.boss(STEEL, 2.87, 3.55, x, 17.25, .48)

    # The pilot has an angled wear shoe below an inset amber band.
    for mat, y0, y1, off in [
        (STEEL, 3.15, 5.29, .21), (GRAPHITE, 5.21, 10.1, .0),
        (ORANGE, 8.22, 9.43, .23),
    ]:
        loop = [(z(k-off),x) for k,x in [
            (3.15,122.25), (3.15,124), (8.97,135.17),
            (10.4,135.17), (10.4,133.15), (4.8,122.25)
        ]]
        m.extrusion(mat, 1, y0, y1, loop, .1)
    # Armoured glazing for the twin recessed headlamps.
    k = z(11)
    for mat, x0, x1, w, h in [
        (SLATE,124.15,125.44,3.54,2.52), (RUBBER,125.33,125.82,3.08,1.94),
        (CORE,125.64,126.05,2.18,1.12)
    ]:
        m.extrusion(mat,0,x0,x1,rect(18.14-h,k-w,18.14+h,k+w,.53),.12)


def locomotive(m, g):
    for port in [False, True]:
        side = Flank(m, 36, port)
        cab(m, side)
        # Recessed radiator louvers and two pairs of insulated power lines.
        side.strip(SLATE, 3.36, 4.46, 9.4, 16.25, 31.52, 29.09, 1.24, .24)
        side.strip(RUBBER, 3.19, 3.74, 11.07, 17.59, 29.8, 27.62, .68)
        for y in [18.1,20.23,22.36,24.49,26.62]:
            side.strip(STEEL, 2.61, 3.42, 11.35, y, 29.45, y+.68, .18)
        for x in [33.3,54.3,75.3]:
            side.strip(ALLOY, 3.13, 4.13, x, 16.28, x+4.41, 30.69, .65, .22)
            side.strip(SLATE, 2.93, 3.46, x+.51, 17.02, x+3.9, 19.48, .29)
            for y in [20, 28]:
                side.boss(GRAPHITE, 2.91, 3.35, x+2.2, y, .49)
        for x in [37.6,58.6]:
            for y in [20, 25]:
                side.rail(COPPER, 4.04, (x, y), (x+16.9, y), 1.08)
                for a in [x, x+15.48]:
                    side.rail(STEEL, 4.04, (a, y), (a+1.43,y), 1.26)
        for x in [16,82]:
            side.strip(GRAPHITE, 2.72, 4.1, x, 10.14, x+29.65, 14.67, .92)
            side.strip(STEEL, 2.51, 3.14, x+1.1, 12.22, x+28.6, 13.41)
        side.strip(PLATE, 5.93, 7.51, 29.66, 31.55, 84.28, 35.72, .87)
        side.strip(ALLOY, 5.78, 6.56, 32, 32.57, 82.02, 33.35)

    # Front windscreen and protected centre rib.
    for mat, start, end, extra, low, high in [
        (GRAPHITE,23.45,31.12,0.,8.42,27.58), (GLASS,24,30.52,.17,9.3,26.7),
        (DISPLAY,27.85,28.46,.32,10.03,25.97), (GRAPHITE,23.84,31.14,.45,17.57,18.43)
    ]:
        def nose(y, d):
            return 123.6 + extra - .5*(y-23.45) - d, y
        m.extrusion(mat,2,low,high,[nose(start,0),nose(end,0),nose(end,.68),nose(start,.68)])
    m.box(IVORY, (91.13,31.1,5.63), (120.63,33.44,30.37), .34, 2.29)
    m.box(IVORY, (87.72,32.86,7.56), (115.96,37.31,28.44), .53, 2.64)
    m.box(PLATE, (90.84,37.17,9.55), (113.6,39.16,26.45), .32, 2.21)
    m.box(SLATE, (94.33,39.04,12.41), (109.84,39.42,23.59), .1, .79)
    for x in [96.4,99.4,102.4,105.4]:
        for z in [13.21,19.32]:
            m.box(RUBBER,(x,39.33,z),(x+1.39,39.61,z+3.42),.07,.21)
    # Bellmouth and dark soot screen at the in-game exhaust point.
    m.cylinder(GRAPHITE,1,39.4,40.31,18.5,19.5,5.75,20,.14)
    m.cylinder(STEEL,1,40.13,40.51,18.5,19.5,4.92,20,.08)
    m.cylinder(RUBBER,1,40.37,40.58,18.5,19.5,4.21,20,.05)
    for x in [17.42,19.5,21.58]:
        m.box(SLATE,(x-.18,40.44,15.32),(x+.18,40.74,21.68),.05)


    # Two smooth pilot cheeks terminate either side of the coupler mouth.
    for z in [10.33, 22.1]:
        m.extrusion(GRAPHITE, 2, z, z+3.57,
                    [(123.4,14.4),(133.45,9.37),(134.5,10.94),(124.3,16.04)], .14)
    m.extrusion(SLATE, 2, 14.14, 21.86,
                [(123.6,14.23),(128.4,11.83),(129.05,13.88),(124.22,16.31)], .11)
    m.box(STEEL, (129.5,9.56,13.83),(135.21,13.26,22.17),.16,.5,axis=0)
    m.box(RUBBER,(135.12,10.12,15.48),(135.44,12.37,20.52),.08,.24,axis=0)
    # Rear high-voltage cabinet, replaceable brake louvers and reflectors.
    m.box(SLATE,(7.47,16.22,5.25),(8.64,29.52,30.75),.18,1.9,axis=0)
    for k in [6.8, 24.5]:
        m.box(PLATE,(7.07,17.42,k),(7.81,28.24,k+4.7),.12,.42,axis=0)
        m.box(ORANGE,(6.88,24.07,k+.31),(7.23,25.69,k+4.39),.08,.24,axis=0)
    m.box(RUBBER,(7.27,18.1,12.62),(7.88,27.3,23.38),.1,.42,axis=0)
    for y in [19.25,21.22,23.19,25.16]:
        m.box(STEEL,(6.97,y,13.13),(7.64,y+.85,22.87),.12,.17,axis=0)


def borer(m, g):
    # The orange shield is a set of removable curved wear shoes, separated
    # by narrow graphite expansion gaps. Pitch-matched centre of the spindle.
    head = (23.5, 19.5)
    band(m, GRAPHITE, 73.47, 84.29, head, 15.38, 17.12, 24)
    band(m, ORANGE, 74.16, 83.53, head, 16.97, 17.42, 16, .011)
    band(m, STEEL, 83.77, 85.13, head, 14.73, 16.72, 24)
    band(m, PLATE, 85.42, 96.39, head, 14.7, 16.08, 24)
    band(m, STEEL, 96.41, 98.39, head, 14.33, 16.26, 24)
    # Continuous drums behind the cutter teeth, with the working faces
    # coming from the same turned-metal tool used for the running gear.
    band(m, GRAPHITE, 111.65, 123.27, head, 15.73, 17.14, 24)
    band(m, ORANGE, 113.52, 121.26, head, 17.02, 17.46, 24, .009)
    band(m, ALLOY, 121.41, 122.71, head, 17.02, 17.34, 24)
    for i in range(16):
        d = i*tau/16
        y,z = (head[0]+15.98*cos(d),head[1]+15.98*sin(d))
        # Alignment lugs are sunk into the ring, the socket bolts are neutral.
        m.cylinder(GRAPHITE,0,83.37,84.44,y,z,.71,8,.13)
        m.bolt(0,84.42,1,y,z,.39,ALLOY)
    for y in [15.5,31.5]:
        for z in [10.5,28.5]:
            m.cylinder(GRAPHITE,0,96.67,103.72,y,z,4.81,16,.22)
            m.cylinder(STEEL,0,98.47,102.79,y,z,4.99,16,.21)
            m.cylinder(COPPER,0,103.54,104.98,y,z,4.16,16,.2)
            m.cylinder(ALLOY,0,104.84,112.62,y,z,3.05,16,.28)
            m.cylinder(SLATE,0,110.3,112.86,y,z,3.64,16,.17)
    m.box(SLATE,(85.72,34.4,12.58),(103.63,39.18,25.42),.34,1.03)
    m.box(RUBBER,(103.27,35.04,13.91),(103.99,38.69,24.09),.12,.49,0)
    m.box(DISPLAY,(103.81,36.16,14.72),(104.15,37.61,23.28),.07,.26,0)
    for port in [True,False]:
        side = Flank(m,38,port)
        # Armoured compressor, deep-filter cassette and clipped hatch corners.
        side.plate(PLATE,4.55,5.29,[(9.93,19.24),(13.28,15.74),(34.5,15.74),
                   (39.65,20.82),(39.65,28.14),(38.34,29.53),(9.93,29.53)])
        side.strip(RUBBER,4.32,4.97,11.42,17.64,37.9,27.52,.8)
        for x in [12.73,17.75,22.77,27.79,32.81]:
            side.plate(STEEL,4.05,4.84,[(x,18.28),(x+2.01,18.28),
                       (x+3.46,26.92),(x+1.45,26.92)])
        side.strip(ALLOY,3.91,5.16,10.56,27.18,38.96,29.28,.6)
        for y in [20.5,26.5]:
            side.rail(COPPER,5.34,(43.87,y),(68.32,y),1.69)
            for x in [44.34,54.86,64.57]:
                side.rail(GRAPHITE,5.34,(x,y),(x+1.42,y),1.87)
        for x in [41.3,66.34]:
            side.strip(SLATE,4.26,5.14,x,15.81,x+4.68,31.97,.92,.19)
            for y in [17.36,30.32]:
                side.boss(ALLOY,4.01,4.65,x+2.34,y,.6)
        side.plate(GRAPHITE,3.04,4.35,
                   [(85.25,19.39),(87.55,17.02),(94.72,17.02),
                    (97.92,20.13),(97.92,26.42),(95.81,28.47),(85.25,28.47)],.29)
        side.strip(STEEL,2.46,3.06,86.05,20.11,96.55,26.17,.71)
        side.strip(IVORY,2.22,2.75,88.36,22.56,94.36,23.96)
        side.strip(SLATE,3.35,4.17,10.72,12.36,69.01,15.12,.59)
        for x in [13.23,61.87]:
            side.strip(ORANGE,3.14,3.6,x,12.74,x+4.5,14.6)
    # Longitudinal conveyor, two quiet vent recesses framed by ribs.
    for x in [22.17,44.17]:
        m.box(GRAPHITE,(x,38.79,13.31),(x+16.66,39.27,24.69),.09,1.)
        for t in range(5):
            p=x+1.06+3.07*t
            m.box(STEEL,(p,39.16,14.32),(p+1.29,39.62,23.68),.15,.31)
    for x in [16.87,38.87,60.87]:
        m.box(ALLOY,(x,38.66,9.82),(x+5.23,40.31,28.18),.24,.79)
        for k in [12.04,25.96]:
            m.bolt(1,40.3,1,k,x+2.62,.61,GRAPHITE)
    for k in [10.49,24.23]:
        m.box(ORANGE,(12.21,36.04,k),(72.68,39.22,k+3.28),.31,.76)


def hopper(m, g):
    # The sealed pressure doors remain below the ore. Preserve the entire
    # dynamic fill volume [14,106] x [16,30] x [7,29].
    for port in [True,False]:
        s = Flank(m,36,port)
        # Thin wear strip on the rim; safety catches on the end gussets.
        s.strip(ALLOY, 2.67, 6.93, 10.1, 28.09, 109.9, 30.27, .47, .28)
        s.strip(GRAPHITE, 3.36, 4.26, 10.33, 25.95, 109.67, 28.12, .39)
        for x in [11.77,99.77]:
            s.strip(ORANGE,2.2,6.31,x,26.8,x+8.46,31.43,.68,.26)
            s.strip(GRAPHITE,1.98,2.55,x+1.49,28.27,x+6.97,29.89,.31)
            s.boss(ALLOY,1.75,2.34,x+4.23,29.08,.46)
        # Replace the pixel staircase over the braces with pressed channels.
        for x, slope in [(17,-4.91),(31,4.91),(84,-4.91),(98,4.91)]:
            s.plate(STEEL,2.53,4.06,[(x-.31,13.07),(x+5.25,13.07),
                    (x+slope+5.32,28.38),(x+slope-.25,28.38)], .19)
            s.plate(SLATE,2.38,2.83,[(x+1,14.01),(x+3.82,14.01),
                    (x+slope+3.82,27.1),(x+slope+1,27.1)], .1)
            for x1,y1 in [(x+2.35,15.11),(x+slope+2.51,25.9)]:
                s.boss(ALLOY,2.12,2.71,x1,y1,.51)
        s.strip(SLATE,2.48,4.05,56.67,12.85,63.33,28.86,.97)
        s.strip(IVORY,2.23,2.72,57.22,21.92,62.78,26.26,.4)
        for x in [24.19,40.13,64.12,92.88]:
            width = 3.15 if x < 30 or x > 90 else 15.75
            s.strip(PLATE,3.65,5.25,x,16.63,x+width,25.82,.9,.16)
        # Gate actuator, protected brake line, and two inspection ports.
        for x in [42.44,63.44]:
            s.strip(SLATE,4.63,5.62,x,6.12,x+14.12,8.85,.64)
            s.rail(ORANGE,4.51,(x+2,7.53),(x+12.15,7.53),.5)
            s.strip(STEEL,5.21,7.18,x+3.16,8.81,x+10.98,12.23,.54)
        for x in [12.4,81.89]:
            s.strip(GRAPHITE,4.18,5.24,x,9.21,x+25.67,13.42,.97)
            s.strip(STEEL,3.93,4.51,x+1.6,11.44,x+24.07,12.35)
        s.rail(STEEL,4.73,(20.15,15.3),(99.85,15.3),.39)

    for x in [10.33,106.24]:
        m.box(ALLOY,(x,28.28,5.63),(x+3.43,30.22,30.37),.24,.63)
    for x0,x1 in [(9.62,10.53),(109.47,110.38)]:
        for z in [8.14,23.91]:
            m.box(PLATE,(x0,17.41,z),(x1,27.34,z+3.95),.11,.61,axis=0)
    # Folded brake-end ladder with real rungs.
    for z in [14.5,21.5]:
        m.tube(STEEL,(7.87,13.47,z),(7.87,29.48,z),.61)
    for y in [14.45,17.45,20.45,23.45,26.45]:
        m.cylinder(ALLOY,2,14.41,21.59,7.83,y,.49,8)


def deck(m,g):
    # One GLB contains the canonical two slots. Keep every solid within
    # one module: the renderer repeats seats on the 40 x 60 dm grid, sills
    # only along exposed sides and headstocks only across the two ends.
    for x in (0,60):
        # The central 1.6 m mounting plane remains clear. Only edge rails
        # and their captive fasteners stand proud of the deck.
        for z in (5.62,26.38):
            m.box(SLATE,(x+8.14,15.67,z),(x+51.86,16.13,z+4),.12,.62)
            m.box(GRAPHITE,(x+9.36,16.01,z+.9),(x+50.64,16.23,z+3.1),.06,.43)
            for i in [9.58,43.58]:
                m.box(ALLOY,(x+i,15.94,z+.24),(x+i+6.84,16.39,z+3.76),.12,.5)
                for k in [1.73,5.11]:
                    m.bolt(1,16.39,1,z+2,x+i+k,.63,GRAPHITE)
        for port in [True,False]:
            s = Flank(m,36,port)
            for i in [7.42,33.42]:
                p = x+i
                s.strip(GRAPHITE,.87,2.25,p,8.18,p+18.96,14.12,1.18,.19)
                s.strip(PLATE,.62,1.04,p+.61,9.28,p+18.35,13.56,.98)
                s.strip(STEEL,.39,.83,p+2.16,10.92,p+16.8,11.82)
                for a in [p+1.5,p+17.46]:
                    s.boss(ALLOY,.36,.91,a,11.38,.49)
            s.strip(SLATE,.32,1.29,x+25.64,7.71,x+34.36,15.51,1.09,.17)
            s.strip(ORANGE,.19,1.23,x+26.12,13.26,x+33.88,15.83,.41)
            s.boss(GRAPHITE,.17,.62,x+30,10.75,1.97,12)
            s.boss(STEEL,.08,.51,x+30,10.75,1.21,10)
            s.strip(ALLOY,.67,2.24,x+6.66,14.72,x+25.25,15.76,.29)
            s.strip(ALLOY,.67,2.24,x+34.75,14.72,x+53.34,15.76,.29)
    for end in (False,True):
        def face(a,b):
            return (120-b,120-a) if end else (a,b)
        for z in [4.51,25.51]:
            for mat,a,b,dy0,dy1,w in [
                (STEEL,1.61,2.41,7.71,15.87,6.98),
                (ORANGE,1.28,1.95,8.24,15.46,6.06),
                (GRAPHITE,.94,1.58,9.74,13.68,4.13),
                (ALLOY,.71,1.17,11.17,12.25,2.83)
            ]:
                a,b=face(a,b)
                m.box(mat,(a,dy0,z+3-w/2),(b,dy1,z+3+w/2),.11,.48,axis=0)


BUILD = {"RailLoco":locomotive, "RailBorer":borer, "RailDeck":deck, "RailWagon":hopper}


def sculpt(kind, group):
    if group.mm != 100 or group.segment is not None:
        raise ValueError(f"{kind}: expected the root volume at 100 mm")
    model = Model()
    BUILD[kind](model,group)
    return model
