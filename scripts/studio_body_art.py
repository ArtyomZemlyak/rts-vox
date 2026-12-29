"""Four Studio hull families, drawn in source cells. X from stern to nose,
port-positive transverse coordinate about the centreline, Z up from ground.
The single change of basis happens in FleetMesh.arrays. No voxel inference.
"""
from math import cos, hypot, pi, sin, tau
import numpy as np

from aaa_fleet_mesh import FleetMesh, QUAD, SIGNS
from aaa_hero_mesh import unit

X, Y, Z = np.eye(3)


def lathe(m, origin, axis, profile, count=28):
    """Turn a machined profile. Analytical normals on each land, sharp shoulders.
    A finish belongs to the interval ending at its station. Zero radii cap ends.
    """
    axis = unit(np.asarray(axis, float))
    u = unit(np.cross(np.eye(3)[np.argmin(abs(axis))], axis))
    v = np.cross(axis, u)
    angle = np.linspace(0, tau, count+1)[:, None]
    radial = u*np.cos(angle)+v*np.sin(angle)
    total = sum(hypot(h-a, r-b) for (a,b,_), (h,r,_) in zip(profile, profile[1:]))
    t = 0.
    for (h, r, _), (k, s, coat) in zip(profile, profile[1:]):
        step = hypot(k-h, s-r)
        if step == 0 or not max(r, s):
            raise ValueError("invalid turning profile")
        lo = np.asarray(origin) + h*axis + r*radial
        hi = np.asarray(origin) + k*axis + s*radial
        normals = (radial*(k-h) - axis*(s-r))/step
        points = np.stack([lo[:-1], lo[1:], hi[1:], hi[:-1]], axis=1)
        ns = np.stack([normals[:-1], normals[1:], normals[1:], normals[:-1]], axis=1)
        if h == k:
            local = radial @ np.stack((u, v), 1) * (.49/max(s, r))
            uv = .5 + np.stack([local[:-1]*r, local[1:]*r, local[1:]*s, local[:-1]*s], axis=1)
        else:
            st = np.stack([angle[:, 0]/tau, np.full(count+1, t/total)], axis=1)
            uv = np.stack([st[:-1], st[1:], st[1:]+[0, step/total], st[:-1]+[0, step/total]], axis=1)
        ids = QUAD if min(r, s) else QUAD[[int(r == 0)]]
        m.faces(points[:, ids], coat, normals=ns[:, ids].reshape(-1,3,3),
                uv=uv[:, ids].reshape(-1,3,2))
        t += step


def hull(m, levels, coat="plate", bands=None, y=0):
    """An offset laminated hull with a cut corner at each load-bearing edge."""
    start = len(m.extra)
    m.deck(levels, coat, bands)
    if y:
        for p, *_ in m.extra[start:]:
            p[:, :, 1] += y


def vent(m, x, y, z, length, width, height, blades, pitch=1):
    """Recessed cooling rack, rolled edges and individual overlapping vanes."""
    m.box(x, y, z+.12*height, length, width, .24*height, "well", .11)
    for side in SIGNS:
        m.box(x, y+side*.459*width, z+.46*height, length, .074*width,
              height*.92, "gun", .08)
    step = (length-.24)/blades
    for i in range(blades):
        px = x-length/2+.12+(i+.5)*step
        m.beam((px, y-.435*width, z+.56*height), (px, y+.435*width, z+.56*height),
               .83*step, height*.27, "steel", .052, up=(.48*pitch, 0, 1))


def lens(m, x, y, z, radius, length, material="ice"):
    # A dark inner stage between the retainer and convex optical glass.
    lathe(m, (x,y,z), X, [(h*length,r*radius,c) for h,r,c in (
        (0,0,None), (0,.89,"well"), (.2,1,"gun"), (.52,1,"dark"), (.65,.932,"steel"),
        (.65,.79,"steel"), (.59,.73,"well"), (.63,.624,"blue"), (.81,.529,material),
        (.95,.323,material), (1,0,material))], 24)


def fan(m, x, y, bottom, top, radius, reverse=False):
    """A recessed impeller with swept blades, spindle, shroud and motor spider."""
    h = top-bottom
    at = np.array((x,y,bottom))
    lathe(m, at, Z, [(a*h,b*radius,c) for a,b,c in (
        (0,0,None), (0,.94,"gun"), (.29,.995,"dark"), (.85,.995,"plate"),
        (.956,.97,"steel"), (.956,.896,"steel"), (.83,.873,"gun"), (.21,.873,"well"),
        (.21,0,"well"))], 44)
    handed = -1 if reverse else 1
    for j in range(11):
        a = j*tau/11
        ribs = []
        for rr, da, wd, lift in ((.164, 0, .115, .08), (.548,.208,.163,.107),
                                 (.842,.419,.137,.14)):
            b = a+handed*da
            radial = np.array([cos(b), sin(b), 0.])
            tangent = np.cross(Z, radial)
            p = at+radial*radius*rr+Z*h*(.494+.08*rr)
            wing = tangent*radius*wd+Z*h*lift*handed
            ribs.append((p-wing, p+wing))
        for (a0,a1),(b0,b1) in zip(ribs, ribs[1:]):
            m.quad([a0,b0,b1,a1], "steel")
            m.quad([a1,b1,b0,a0], "gun")
    for j in range(3):
        t = tau*j/3
        direction = np.array((cos(t), sin(t), 0.))
        origin = at+.835*h*Z
        m.beam(origin+.139*radius*direction, origin+.91*radius*direction,
               .086*radius, .119*h, "gun", .038)
    lathe(m, at, Z, [(a*h,b*radius,c) for a,b,c in (
        (.19,0,None), (.19,.21,"gun"), (.71,.206,"dark"), (.81,.249,"gun"),
        (.908,.235,"steel"), (.969,.21,"plate"), (1,.138,"plate"), (1,0,"bronze"))], 24)


def wheels(m, length, span, height, number):
    """Track guides carry a continuous carcass, reversible shoes and two hubs."""
    w = span/2
    # The lower run is shorter than the cap, matching the stepped footprint.
    path = np.array([(3.56,.284), (length-3.56,.284), (length-3.276,.59),
                     (length-3.262,1.74), (length-1.5,2.49), (length-1.35,height-1.18),
                     (length-2.05,height-.38), (2.05,height-.38), (1.35,height-1.18),
                     (1.5,2.49), (3.262,1.74), (3.276,.59)])
    for sign in SIGNS:
        y = sign*(w-2)
        m.box(length*.5, y, height*.55, length-6.24, 1.988, height*.743, "well", .45)
        for a, b in zip(path, np.roll(path, -1, axis=0)):
            run = b-a
            n = max(1, round(np.linalg.norm(run)/1.1))
            normal = unit(np.array((run[1],0,-run[0])))
            for j in range(n):
                x, z = a+run*(j+.5)/n
                centre = np.array((x,y,z))
                for offset, width, step, depth, coat in (
                    (-.153,3.25,1.036,.365,"rubber"),
                    (.059,3.826,.919,.146,"gun"),
                    (.19,3.333,.259,.146,"steel"),
                ):
                    middle = centre+offset*normal
                    m.beam(middle-Y*width*.5, middle+Y*width*.5,
                           step*np.linalg.norm(run)/n, depth, coat, .039, up=normal)
        for j, x in enumerate(np.linspace(5.15,length-5.15,number)):
            end = j in (0, number-1)
            r = min((length-10.3)/(number-1)*.487, height*.362)
            z = r+.586 + (.18 if end else 0.)
            # Axle, rolling tyre, stamped recess, bearing cover, grease cap.
            lathe(m, (x,y,z), sign*Y, [(d,rs*r,c) for d,rs,c in (
                (-1.192,0,None), (-1.192,.89,"well"), (-1.041,1,"rubber"),
                (1.013,1,"rubber"), (1.251,.927,"rubber"), (1.274,.853,"steel"),
                (1.194,.811,"gun"), (1.179,.66,"dark"), (1.341,.57,"plate"),
                (1.476,.429,"gun"), (1.62,.419,"steel"), (1.69,.311,"bronze" if end else "gun"),
                (1.728,0,"steel"))], 28)
            if end:
                for k in range(9):
                    theta = tau*k/9
                    spoke = np.array((cos(theta),0,sin(theta)))*r
                    a = np.array((x,y+sign*1.305,z))
                    m.beam(a+.425*spoke, a+.784*spoke, .198, .22, "steel", .042, up=Y)
        # Box-section mud shield bridging the idler and drive sprocket.
        hull(m, [(height,.17,length-.17,1.852,.51), (height+.47,.035,length-.035,1.96,.53),
                 (height+1.64,.287,length-.24,1.871,.663),
                 (height+1.945,1.1,length-.69,1.634,.46)], "plate", {0:"gun",2:"steel"}, y)
        for x in np.linspace(2.4, length-2.4, 5):
            m.box(x, y+sign*1.885, height+.972, 1.47, .206, .81, "dark", .063)
        for x in (1.45, length-1.57):
            m.box(x, y+sign*1.28, height+1.68, .763, .521, .372, "iff", .073)


def traverse(m, axis, split, radius, foot, crown, count):
    """Concentric fixed race and moving flange about damage::Frame.centre.

    Heights are absolute local cells. Keep the two seal faces on opposite
    sides of the bearing even after packing to f32. Both halves are capped.
    """
    lathe(m, (axis,0,0), Z, [
        (foot,0,None),(foot,radius*.938,"gun"),(foot+.129,radius,"plate"),
        (split-.177,radius,"gun"),(split-.094,radius*.968,"steel"),
        (split-.071,radius*.867,"dark"),(split-.008,radius*.859,"rubber"),
        (split-.008,0,"well")], count)
    lathe(m, (axis,0,0), Z, [
        (split+.008,0,None),(split+.008,radius*.854,"well"),
        (split+.052,radius*.862,"rubber"),(split+.079,radius*.948,"steel"),
        (split+.166,radius*.963,"gun"),(crown,radius*.927,"dark"),
        (crown,0,"well")], count)


def ranger_breech(m, variant):
    """Three different service doors and forward cradles above the same feed."""
    if variant == "energy":
        # A ribbed liquid cooling plate. Insulated busbars flank the blue
        # inspection slots and continue through the shoulders of the cradle.
        hull(m, [(16.385,20.877,23.957,3.815,.596),
                 (17.743,21.282,23.772,3.547,.567)], "gun", {0:"dark"})
        for s in SIGNS:
            m.box(22.59,3.019*s,17.702,2.331,.567,.48,"bronze",.107)
        for x in (21.896,22.628,23.36):
            m.box(x,0,17.777,.546,5.442,.249,"steel",.067)
            m.box(x,0,17.884,.313,4.771,.112,"blue",.04)
        lathe(m, (0,0,14), X, [(24.544,0,None),(24.544,1.508,"well"),
              (28.491,1.396,"gun"),(28.893,1.288,"bronze"),(28.893,0,"dark")], 32)
        for s in SIGNS:
            m.box(26.72,2.116*s,14,4.424,1.724,3.626,"dark",.28)
            m.box(26.917,2.058*s,15.767,3.869,.916,.328,"bronze",.102)
            m.box(26.99,2.058*s,15.924,3.122,.539,.113,"ice",.04)
        for x in (25.541,26.614,27.687):
            m.box(x,0,15.446,.601,2.896,.371,"gun",.072)
    elif variant == "kinetic":
        # A deep longitudinal slide between paired recoil accumulators.
        hull(m, [(16.356,20.769,23.935,3.816,.734),
                 (17.127,21.13,23.832,3.589,.709)], "gun")
        m.box(22.468,0,17.236,2.614,2.041,.446,"well",.129)
        for s in SIGNS:
            m.box(22.44,2.025*s,17.4,2.788,1.862,1.034,"steel",.229)
            m.box(22.44,2.025*s,17.883,2.156,.741,.15,"gun",.063)
            m.box(26.589,1.703*s,13.927,4.764,1.731,2.531,"gun",.24)
            lathe(m, (0,2.119*s,15.129), X, [
                (24.817,0,None),(24.817,.771,"well"),(25.254,.82,"steel"),
                (26.186,.82,"slab"),(26.339,.586,"gun"),(28.169,.582,"steel"),
                (28.212,.738,"gun"),(28.658,.738,"steel"),(28.845,.528,"gun"),
                (28.845,0,"well")], 20)
        lathe(m, (0,0,14), X, [(24.533,0,None),(24.533,1.356,"well"),
              (27.774,1.356,"dark"),(28.135,1.171,"gun"),(28.135,0,"well")], 28)
    else:
        # The short pressure sleeve is protected by a broad ceramic hood
        # with a rear hinge and a replaceable split heat shield.
        hull(m, [(16.348,20.833,23.947,3.835,.678),
                 (17.418,21.067,23.883,3.764,.718),
                 (17.917,21.588,23.396,3.377,.596)], "slab", {0:"gun"})
        for s in SIGNS:
            m.tube((21.648,s*.378,17.793),(21.648,s*2.782,17.793),.191,"gun")
        lathe(m, (0,0,14), X, [(24.639,0,None),(24.639,1.834,"well"),
              (25.89,1.97,"slab"),(27.93,1.834,"plate"),(28.289,1.716,"gun"),
              (28.83,1.438,"steel"),(28.915,.978,"dark"),(28.915,0,"well")], 32)
        for s in SIGNS:
            hull(m, [(12.635,24.818,28.758,1.337,.287),
                     (15.285,24.677,28.723,1.395,.31),
                     (15.921,25.307,28.133,1.134,.362)],
                 "slab", {0:"plate"}, s*1.583)


def ranger(m, variant):
    wheels(m, 32, 22, 6, 6)
    hull(m, [(3.04,3.3,26.54,5.4,1.32), (4.38,2.25,30.48,6.849,1.43),
             (6.883,2.087,30.907,6.947,1.985), (9.14,2.35,28.81,6.81,1.679),
             (9.877,3.49,27.918,6.12,1.687)], "plate", {0:"well",1:"dark",3:"slab"})
    hull(m, [(9.82,4.208,26.98,5.927,1.252),(10.78,4.265,26.73,5.893,1.463),
             (10.953,4.46,26.132,5.707,1.32)], "gun", {1:"steel"})
    vent(m, 6.62, 0, 10.89, 4.612, 7.833, 1.05, 9)
    for s in SIGNS:
        # Laminated skirts share a hinge line above the top return run.
        for j in range(5):
            x = 8.122+j*4.154
            hull(m, [(8.063,x-1.962,x+1.946,1.213,.446),
                     (8.404,x-2.038,x+1.992,1.463,.432),
                     (9.483,x-2.038,x+1.992,1.462,.553),
                     (9.916,x-1.683,x+1.749,1.27,.591)],
                 "iff" if j == 1 else "slab", {0:"gun",2:"slab"}, s*7.5)
            m.box(x, s*8.866, 8.438, 2.811, .258, .298, "gun", .044)
        for i in range(5):
            m.box(2.244,s*2.41,4.7+.625*i,.418,3.215,.347,"gun",.065)
        m.beam((28.28,s*3.89,8.847),(30.844,s*3.89,6.094),.618,.324,"iff",.087)
        lens(m, 29.97, s*4.438, 6.075, .489, .88, "ice")
    traverse(m, 20, 12, 4.951, 10.864, 12.365, 56)
    hull(m, [(12.195,12.65,24.596,5.23,1.259), (12.638,12.109,24.938,5.931,1.43),
             (13.633,12.13,24.877,5.929,1.617), (15.247,12.67,24.251,5.139,1.365),
             (15.914,13.948,23.713,4.375,1.18)], "slab", {0:"well",1:"plate",3:"steel"})
    hull(m, [(15.8,14.148,23.938,3.893,.762), (16.613,14.26,23.361,3.871,1.014),
             (17.91,15.227,21.604,3.292,1.268)], "plate", {0:"gun"})
    for s in SIGNS:
        for j in range(3):
            x = 14.699+j*2.633
            m.beam((x-.51,s*5.863,12.248), (x+.487,s*5.113,15.077),
                   .821,.32,"iff" if j == 1 else "gun",.087,up=Y)
    # Command hatch, forward-looking sight and recessed coaxial rangefinder.
    lathe(m, (17.66,-1.634,17.87), Z, [(0,0,None),(0,1.39,"well"),(.087,1.234,"gun"),
                                       (.105,1.113,"steel"),(.112,0,"dark")], 32)
    hull(m, [(17.843,18.193,21.571,1.416,.387), (19.336,18.159,21.575,1.379,.362),
             (19.916,18.846,21.155,1.17,.378)], "gun", {1:"slab"}, 1.5)
    lens(m, 21.23,1.876,19.044,.703,.758)
    lens(m, 21.25,.674,19.119,.355,.736,"blue")
    # Unbroken central tube touches the real muzzle plane at +X.
    lathe(m, (0,0,14), X, [(22.31,0,None),(22.31,.884,"well"),(24.864,.986,"gun"),
          (25.812,.939,"steel"),(28.724,.881,"gun"),(29.143,.936,"steel"),
          (29.63,.834,"gun"),(34.57,.834,"gun"),(34.854,.937,"steel"),(35.46,.943,"dark"),
          (35.76,.815,"gun"),(39.872,.82,"gun"),(40,.732,"steel"),(40,.513,"steel"),
          (38.731,.476,"well"),(38.731,0,"well")], 32)
    ranger_breech(m, variant)
    if variant == "energy":
        for x in (30,33,36):
            lathe(m, (x,0,14), X, [(0,.857,None),(0,1.659,"gun"),(.156,1.899,"steel"),
                  (.311,1.957,"bronze"),(.656,1.957,"ice"),(.863,1.91,"bronze"),
                  (.983,1.674,"gun"),(.983,.856,"dark"),(0,.857,"well")], 36)
            for s in SIGNS:
                m.box(x+.48,2.168*s,14,.886,1.49,2.931,"gun",.314)
                m.box(x+.515,2.911*s,14,.394,.133,1.77,"blue",.054)
    else:
        # Ported brake on Kinetic, annular thermal jacket on Blast.
        kinetic = variant == "kinetic"
        x = 35.17 if kinetic else 37.06
        lathe(m, (0,0,14), X, [(x,.833,None),(x,1.272,"dark"),(x+.396,1.724,"gun"),
              (x+.693,1.744,"steel"),(39.437,1.686,"dark"),(39.832,1.492,"steel"),
              (39.858,.84,"gun"),(x,.833,"well")], 32)
        for s in SIGNS:
            w = 3.91 if kinetic else 2.87
            m.box((x+39.831)/2, s*(w+1.113)/2,14,39.831-x,w-1.113,2.992,"plate",.483)
            for j in range(3 if kinetic else 2):
                m.box(x+.644+j*1.134,s*w,14,.676,.155,1.962,"well",.044)


def scout(m, variant):
    wheels(m, 22, 16, 5, 4)
    # A short, low hull with a separate rangefinding mast and offset gun.
    hull(m, [(2.08,3.36,17.07,3.224,.685),(3.05,2.129,20.741,3.929,1.029),
             (5.886,2.25,20.875,3.87,1.282),(7.908,3.081,18.44,3.24,1.052)],
         "plate", {0:"dark",1:"plate",2:"slab"})
    hull(m, [(8,4.278,16.968,4.837,1.141),(8.89,4.104,16.91,4.931,1.013),
             (9.512,5.541,16.25,4.491,1.555)], "slab", {0:"gun"})
    vent(m, 6.911,0,9.502,2.686,5.86,.464,6)
    for s in SIGNS:
        m.box(11.375,s*4.69,8.84,6.837,.471,.877,"iff",.13)
        m.beam((17.321,2.505*s,7.749),(20.719,2.463*s,5.742),.53,.339,"dark",.058)
        lens(m,19.94,s*1.987,5.676,.493,.93,"blue")
    hull(m, [(6.263,18.181,20.417,3.18,.686),(7.98,18.728,20.098,3.025,.425)],
         "plate")
    m.box(19.478,0,8.239,.934,5.93,.539,"gun",.124)
    m.box(19.473,0,8.646,.523,5.193,.311,"ice",.091)
    # The eccentric sensor pod rides a yoke. Its axis runs through x=14.
    # The fixed backing plate spans five cells. The upper boss has one
    # cell of clearance forward of the pivot before it hits the barrel.
    lathe(m, (14,0,0), Z, [(9.444,0,None),(9.444,2.533,"plate"),
          (9.618,2.506,"gun"),(9.781,2.276,"steel"),(9.781,0,"dark")], 40)
    traverse(m, 14, 10, .986, 9.611, 10.284, 32)
    hull(m, [(10.154,8.45,14.922,2.416,.823),(10.646,8.061,14.879,2.817,.93),
             (11.063,8.199,14.916,2.718,.831)], "gun", {0:"steel"})
    lathe(m, (11.422,0,9.93), Z, [(.68,0,None),(.68,2.913,"steel"),
          (1.197,2.805,"gun"),(2.641,2.571,"plate"),(3.023,2.427,"dark"),(3.023,0,"gun")], 36)
    hull(m, [(10.04,12,14.918,1.538,.422),(11.793,11.93,14.901,1.483,.494),
             (12.913,12.123,14.632,1.24,.412)], "slab", {0:"plate"}, 1.167)
    lathe(m, (0,1,11), X, [(13.365,0,None),(13.365,.944,"dark"),(15.657,.928,"gun"),
          (15.925,.795,"steel"),(17.37,.784,"plate"),(17.52,.649,"gun"),(25.421,.622,"steel"),
          (25.772,.759,"gun"),(27.727,.792,"dark"),(28,.637,"steel"),(28,.314,"gun"),
          (27.16,.29,"well"),(27.16,0,"well")], 28)
    h = 19 if variant == "mast" else 14
    hull(m, [(10.064,8.047,11.076,1.487,.592),(12.933,8.174,10.976,1.178,.524)],
         "gun")
    lathe(m, (9,0,12.89), Z, [(0,0,None),(0,.963,"well"),(.42,.969,"gun"),(.656,.844,"steel"),
          (h-13.12,.598,"steel"),(h-12.94,.842,"gun"),(h-12.84,0,"steel")], 24)
    if variant == "mast":
        for z in (14.1,16.83):
            lathe(m, (9,0,z), Z, [(0,.657,None),(0,.889,"gun"),(.466,.884,"iff"),
                  (.58,.777,"steel"),(.58,.602,"well")], 24)
    hull(m, [(h+.006,7.189,11.687,2.49,.684),(h+.322,7.056,11.789,2.898,.666),
             (h+1.673,7.16,11.68,2.92,.586),(h+1.981,7.519,11.464,2.685,.495)],
         "gun", {0:"dark",2:"slab"})
    for y, r, coat in ((1.411,.804,"ice"),(-.45,.681,"blue"),(-1.949,.439,"hot")):
        lens(m,11.477,y,h+.986,r,.523,coat)


def bastion(m, variant):
    # Cast foundation and four load-bearing armour towers around a recessed
    # control room. The projecting rear and forward faces never become a gate.
    hull(m, [(.012,2.09,37.93,13.927,1.372),(.938,2.05,37.97,13.948,1.496),
             (3.839,2.76,37.31,13.341,1.496),(3.99,3.21,36.847,12.743,1.813)],
         "gun", {1:"steel",2:"dark"})
    hull(m, [(3.858,5.04,34.93,10.913,1.627),(7.77,5.117,34.813,10.961,2.058),
             (13.839,5.638,34.379,10.348,1.986),(16.511,5.836,34.219,10.806,1.787),
             (17.037,5.049,34.941,10.983,1.573)], "plate", {0:"dark",2:"gun",3:"steel"})
    for x in (4,36):
        for s in SIGNS:
            y = s*12
            # Distinct worn impact face, layered toe and capped maintenance socket.
            hull(m, [(0,x-3.73,x+3.73,3.811,1.164),(.659,x-3.933,x+3.933,3.918,1.354),
                     (2.471,x-3.919,x+3.919,3.917,1.291),(2.811,x-3.502,x+3.502,3.686,1.202),
                     (11.929,x-3.436,x+3.436,3.349,1.131),(12.951,x-3.08,x+3.08,3.088,1.154)],
                 "slab", {0:"gun",1:"dark",2:"steel",4:"plate"}, y)
            lathe(m, (x,y,12.904), Z, [(0,0,None),(0,2.978,"well"),(.459,2.974,"steel"),
                  (.783,2.657,"gun"),(1.622,2.591,"plate"),(1.934,2.319,"steel"),
                  (1.971,1.988,"gun"),(1.919,1.744,"well"),(1.919,0,"dark")], 32)
            for j in range(3):
                m.box(x-1.038+j*1.035,y,14.863,.553,2.237,.222,"steel",.062)
            m.beam((x,y+3.603*s,3.587),(x,y+3.32*s,11.532),2.494,.291,"iff",.107,up=Y)
            m.box(x,y+3.482*s,10.224,3.461,.278,.558,"gun",.054)
    for s in SIGNS:
        for i in range(5):
            x = 10.433+i*4.769
            m.beam((x-1.11,s*10.859,4.119),(x+.827,s*10.314,13.442),.774,.363,
                   "steel",.097,up=Y)
            m.box(x,s*10.586,14.91,3.953,.426,.986,"dark",.127)
        m.box(35.394,s*2.855,8.55,1.113,5.419,8.749,"gun",.291)
        m.box(36.307,s*4.996,8.536,.747,1.892,6.766,"well",.259)
        for z in (6.568,8.548,10.528):
            m.box(36.762,s*4.996,z,.424,1.356,1.509,"blue",.126)
    for z in (5.61,7.39,9.17,10.95):
        m.box(35.977,0,z,.039,8.591,.317,"steel",.015)
    hull(m, [(17,3.363,36.698,12.632,2.089),(17.568,3.032,36.941,12.94,1.961),
             (18.964,3.624,36.442,12.681,2.322)], "gun", {0:"steel"})
    # Continuous optical gallery over a narrow sealing ledge, with individually
    # slanted mullions carrying the upper armoured eyebrows.
    hull(m, [(18.942,6.844,33.34,9.026,2.432),(19.388,6.567,33.561,9.149,2.354),
             (22.772,6.128,33.879,9.816,2.445),(23.075,6.074,33.942,9.916,2.514)],
         "well", {1:"gun",2:"bronze"})
    for s in SIGNS:
        for i in range(8):
            x = 8.919+i*3.162
            m.beam((x,s*9.085,19.026),(x-.429,s*9.806,22.973),
                   .437,.322,"steel",.095,up=Y)
        for i in range(7):
            x = 10.281+i*3.162
            m.beam((x,s*9.201,19.658),(x-.307,s*9.577,21.603),2.527,.248,"blue",.046,up=Y)
        for i in range(5):
            y = -5.692+i*2.846
            m.beam((20+13.536*s,y,19.397),(20+13.865*s,y,22.574),
                   .345,.215,"steel",.056,up=X)
            if i < 4:
                m.box(20+13.806*s,y+1.39,21.754,.254,2.226,.488,"ice",.068)
    hull(m, [(23.004,4.081,35.919,11.921,2.34),(23.601,4.038,35.932,11.898,2.256),
             (24.751,4.979,35.179,11.451,2.733),(24.969,5.216,34.822,11.184,2.841)],
         "slab", {0:"gun",2:"steel"})
    for s in SIGNS:
        m.box(28.756,s*5.201,24.959,7.695,1.391,.068,"iff",.02)
    if variant == "uplink":
        # Heel bearings and a double-sided receiver bus under five director vanes.
        for s in SIGNS:
            lathe(m, (15.514,s*5.5,24.974), Z, [(0,0,None),(0,1.458,"dark"),
                  (.853,1.471,"gun"),(1.178,1.215,"steel"),(6.133,.957,"plate"),
                  (6.686,1.316,"bronze"),(8.043,1.427,"gun"),(8.043,0,"steel")], 28)
        hull(m, [(33,10.561,20.643,10.627,1.612),(34.039,10.173,20.917,10.906,1.015),
                 (35.862,11.479,20.874,10.551,.88)], "steel", {0:"dark"})
        for i in range(5):
            y = 8-i*4
            hull(m, [(35.858,18.044,20.929,.958,.319),(36.611,18.083,20.952,.956,.315),
                     (39.691,18.738,20.844,.683,.254),(39.966,18.944,20.522,.582,.251)],
                 "slab", {0:"gun",2:"steel"}, y)
            m.box(20.862,y,38.092,.254,.638,2.101,"blue",.082)
            m.box(14.404,y,35.855,5.949,1.452,.193,"dark",.06)
    else:
        hull(m, [(24.958,8.427,22.644,7.639,2.432),(25.671,8.114,22.894,7.91,2.798),
                 (27.78,8.938,22.211,7.298,2.513)], "plate", {0:"gun"})
        # Sink the rack into its roof seat. Tilted vane corners rise
        # 1.2782 above this datum, a little higher than the straight lip.
        vent(m,16.31,0,27.666,12.956,11.921,1.238,5)


def stack(m, variant):
    hull(m, [(0,.138,31.819,13.849,1.535),(.71,.083,31.92,13.934,1.551),
             (2.771,.786,31.197,13.277,1.905),(2.997,.95,31.011,12.969,2.069)],
         "dark", {0:"gun",2:"steel"})
    hull(m, [(2.985,3.079,28.939,10.963,1.733),(5.802,3.196,28.721,10.716,1.694),
             (14.632,3.438,28.477,10.589,2.014),(15.981,4.158,27.848,9.682,1.879)],
         "plate", {0:"gun",2:"slab"})
    for s in SIGNS:
        # Repeated thermally isolated upright plates. The shield version raises
        # all twelve and adds a separate return channel on their shoulders.
        h = 20.98 if variant == "shield" else 12.98
        for i in range(6):
            x = 5+4*i
            hull(m, [(3,x-.949,x+.949,.96,.287),(4.838,x-.93,x+.93,.947,.281),
                     (h-2.082,x-.811,x+.83,.818,.275),(h-.4,x-.766,x+.809,.692,.294),
                     (h,x-.53,x+.479,.536,.171)], "slab",
                 {0:"gun",2:"iff",3:"steel"}, 12*s)
            for k in (-1,1):
                m.box(x+.36*k,12.816*s,(h+1.42)/2,.161,.237,h-7.87,"gun",.051)
            if variant == "shield":
                m.box(x,11.254*s,17.62,1.116,.486,3.521,"bronze",.155)
        for i in range(4):
            m.box(16+12.521*s,0,6.884+1.922*i,.592,14.631,.969,"dark",.115)
    for x in (9,23):
        # Each heat exchanger has a manifold skirt, a vertical packet of
        # corrugated fins, three copper rails and a pair of counter-rotating fans.
        hull(m, [(15.958,x-4.778,x+4.778,7.712,1.421),
                 (16.587,x-4.937,x+4.937,7.961,1.42),
                 (18.82,x-4.587,x+4.587,7.443,1.08),
                 (19,x-3.893,x+3.893,6.979,1.25)],"gun",{0:"steel",2:"bronze"})
        hull(m, [(18.943,x-3.591,x+3.591,6.416,1.224),
                 (19.987,x-3.679,x+3.679,6.572,1.066),
                 (31.798,x-3.664,x+3.664,6.592,1.118),
                 (32.062,x-3.881,x+3.881,6.928,1.257)],"well",{0:"steel",2:"gun"})
        for s in SIGNS:
            for i in range(14):
                y = -5.49+.847*i
                m.beam((x+s*3.67,y,19.212),(x+s*3.67,y+.289,31.81),.248,.608,
                       "steel" if i % 3 else "gun", .074, up=X)
            for d in SIGNS:
                lathe(m, (x+d*2.453,s*6.461,19.097), Z, [(0,0,None),(0,.455,"gun"),
                      (1.048,.472,"bronze"),(1.442,.332,"steel"),(12.426,.332,"bronze"),
                      (12.872,.476,"steel"),(12.892,0,"gun")], 16)
        for h in (21,25,29):
            hull(m, [(h,x-4.713,x+4.713,7.629,1.399),(h+.154,x-4.957,x+4.957,7.898,1.371),
                     (h+.732,x-4.945,x+4.945,7.877,1.38),(h+.982,x-4.54,x+4.54,7.482,1.321)],
                 "bronze", {0:"gun",2:"steel"})
            for s in SIGNS:
                m.box(x,7.89*s,h+.438,5.997,.154,.296,"hot",.044)
        hull(m, [(32,x-4.199,x+4.199,7.31,1.411),(32.648,x-4.967,x+4.967,7.953,1.433),
                 (33.164,x-4.963,x+4.963,7.953,1.448)],"slab",{0:"gun"})
        for s in SIGNS:
            fan(m,x,s*3.89,33.118,34.984,3.785,reverse=s < 0)
            m.box(x+s*4.453,0,33.746,.824,11.63,1.215,"iff",.22)


def sculpt(key, variant, dims):
    from studio_models import source
    mesh = FleetMesh()
    {"ranger": ranger, "scout": scout, "bastion": bastion, "stack": stack}[key](mesh, variant)
    # The recipes use the physical rear edge. FleetMesh adds both grid half-spans.
    for points, *_ in mesh.extra:
        points[...,0] -= dims[0]/2
    return mesh.arrays(dims, source(key, variant).get("rotating_at", 0))
