"""Broken northern sandstone and fir stands above the switchback, in dm.

The shipped scene reads only the signed relief and the habitat mask.
The offline survey compiler imports the numerical tools for baking.
"""
from hashlib import sha256
from math import cos, hypot, sin, sqrt

if __package__:
    from .range_cliffs import Patch, smooth, bound_faces
else:
    from range_cliffs import Patch, smooth, bound_faces

ORIGIN = (5432,7712)
CELL = 4
SIZE = (459,485)
# Last record in range-erosion.bin. Tie the signed offsets to the final
# graded field, including the material and grade beneath the new relief.
RECORD = 32 + SIZE[0]*SIZE[1]


def pack(graded, rise):
    offsets = north_patch(rise).offsets
    return sha256(graded+offsets).digest()+offsets


def read(graded, data):
    if len(data)!=RECORD or sha256(graded+data[32:]).digest()!=data[:32]:
        raise ValueError("North relief mismatch. Rebuild with scripts/range_survey.py --erode")
    return Patch.from_samples(ORIGIN, CELL, SIZE, memoryview(data)[32:].cast('b'))


# Shelter on the inside of a turn, the shaly ramp to the east and the
# hanging valley. Longitudinal and transverse radii follow the strike.
# The eroded surface decides which roots can actually stand here.
COPSES = (
    (5525,8490, 98,211, .47),
    (5685,8310, 75,162,-.69),
    (5842,8366, 94, 88, .16),
    (6020,8202, 55, 96, .23),
    (5928,7910,111, 63,-.44),
    (5783,7972, 73, 56, .54),
    (6302,8416, 62,105, .52),
    (6528,8840, 78,168,-.22),
    (5848,9162,134,193, .38),
    (6068,8688,112, 62,-.52),
    (6744,8475, 96,114, .74),
    (6928,8610,106,237, .53),
    (6876,8190,100,182, .36),
    (6973,8185,130, 77,-.32),
)


def canopy(x, z, rise, bowl, patchiness):
    # The sunny crest, the sight line to the opposing base and the
    # shoulder of the approach stay exposed.
    if not (5400<x<7232 and 7748<z<9560 and rise>32):
        return 0.
    verge = z-.4476*(x-5780)-7180
    edge = smooth((verge-240.)/105.)*smooth((rise-32.)/57.)
    if edge==0.:
        return 0.
    d = min(hypot((x-u-(z-v)*tilt)/across,(z-v)/along)
            for u,v,across,along,tilt in COPSES)
    held = smooth((bowl+10.)/17.)
    edge *= smooth((bowl+27.)/17.)
    margin = smooth((1.02-d+.37*(patchiness-.44)+.28*(held-.5))/.46)
    high = smooth((rise-278.)/152.)
    return margin*edge*(.66+.34*held)*(1.-high*(1.-.86*held))


# Roof (beds of 76 dm above the inclined datum), local relief, corners
# ordered along the exposed rim and then back into the hillside.
PLATES = (
    (8, 12, ((5975,9042),(6060,8874),(6214,8810),(6246,8634),(6322,8548),
            (6466,8624),(6450,8702),(6376,8792),(6460,8872),(6522,8860),
            (6533,8976),(6458,9109),(6364,9258),(6025,9268))),
    (7,-13, ((6402,8503),(6440,8459),(6602,8532),(6582,8654),(6652,8726),
            (6760,8758),(6744,8880),(6794,8952),(6761,9141),(6456,9236),
            (6391,8880),(6458,8706))),
    (6, 12, ((6612,8404),(6680,8454),(6668,8522),(6799,8576),(6835,8762),
            (6977,8860),(6932,9052),(7026,9210),(6976,9398),(6692,9395),
            (6678,9143),(6544,8652))),
    (5, 1, ((6914,8788),(6990,8750),(7066,8783),(7062,8860),(7027,8957),
            (7022,9050),(7113,9331),(7059,9444),(6892,9446),(6856,9114))),
    # Forward point and the return facing the gully.
    (6,-7, ((5900,8471),(6072,8401),(6177,8250),(6246,8276),(6349,8145),
            (6460,8178),(6497,8292),(6406,8360),(6478,8490),(6401,8673),
            (6164,8788),(6072,8692),(6010,8585))),
    (5,10, ((6143,8140),(6200,8115),(6277,8027),(6349,8056),(6433,7926),
            (6542,7947),(6523,8019),(6579,8000),(6562,8060),(6671,8114),(6680,8276),(6684,8350),
            (6452,8370),(6222,8308),(6080,8321))),
    (4,-5, ((6496,7904),(6576,7858),(6657,7914),(6644,7955),(6697,8001),
            (6820,8044),(6814,8179),(6684,8254),(6450,8098))),
    (6, 1, ((5557,8692),(5752,8552),(5788,8434),(5860,8412),(5886,8507),
            (5938,8570),(5997,8602),(5994,8808),(6068,8977),(5836,8990),
            (5638,8922))),
)
# Fractures are open on the downhill side, tapering into the same strata.
# (start x,z, end x,z, top and toe heights, half width, depth in the rock)
GULLIES = (
    (6290,9022, 6554,8704, 467,278, 17, 74),
    (6070,8540, 5984,8248, 305,129, 10, 58),
    (6485,8410, 6822,8458, 319,154, 18, 88),
    (6614,8655, 7062,8753, 372,127, 13, 69),
    (6450,8160, 6252,7891, 268, 78, 15, 75),
    (5746,8827, 5634,8502, 358,123, 10, 68),
)


def plane(vertices):
    return [(x,z,u-x,v-z,1./((u-x)**2+(v-z)**2))
            for (x,z),(u,v) in zip(vertices,vertices[1:]+vertices[:1])]


def rim(x, z, edges):
    near = 1.e15
    inside = False
    for ax,az,u,v,scale in edges:
        a,b = x-ax,z-az
        if (b>0.)!=(b>v) and (a*v < u*b if v>0. else a*v>u*b):
            inside = not inside
        t = min(1.,max(0.,(a*u+b*v)*scale))
        d,e = a-u*t,b-v*t
        near = min(near, d*d+e*e)
    r = sqrt(near)
    return r if inside else -r


def datum(x,z):
    return .043*x-.051*z+5.*(sin(x/183.+z/427.)+.47*cos(z/95.-x/289.))


def weather_map(nx, nz):
    if __package__:
        from . import range_highlands as high
    else:
        import range_highlands as high
    from scipy.ndimage import map_coordinates, gaussian_filter
    import numpy as np
    dx,dz = np.meshgrid((np.arange(nx)+.5)/nx-.5, (np.arange(nz)+.5)/nz-.5)
    def sample(b,u,v):
        return map_coordinates(b, (v*b.shape[0]-.5,u*b.shape[1]-.5), order=1, mode="reflect")
    a=sample(high.slickrock(),.495-.698*dx-.222*dz,.506-.236*dx+.746*dz)
    b=sample(high.outcrops(),.504-.44*dx+.519*dz,.496+.504*dx+.427*dz)
    def band(y,s,t,r):
        q=gaussian_filter(y,s)-gaussian_filter(y,t)
        return np.tanh(q/r)
    # Erosion channels in the joint study break up the retreat of the
    # steeper walls. Sample the gently sloping shelves along a second strike.
    stress=band(a,1.,19.,.094)
    split=np.clip((gaussian_filter(a,7.5)-a)/.16,-.8,1.3)
    shelf=band(b,.76,9.5,.067)
    fissure=band(a,.23,1.95,.016)
    cross=band(b,.26,2.7,.015)
    # Horizontal retreat on the joint faces, relief of the roof, amount of cut.
    return (np.round(np.stack((26*stress+15*shelf+5*cross,-13*stress+28*shelf-5*fissure,
                                  12*stress+11*shelf+2*fissure+3*cross,36*np.maximum(0.,split)),axis=2))
             .astype('i1').reshape(-1,4).tolist())


def shelf(x, z, h, beds, cuts, texture):
    # The road climbs SW of the source. Never lift even the outer bank.
    if not (5460<x<7232 and 7748<z<9616):
        return 0
    verge=z-.4476*(x-5780)-7180
    mask=smooth((verge-222)/124)*smooth((h-58)/53)
    if mask==0.:
        return 0
    dx,dz,wear,fissure=texture
    u,v=x+dx*.81,z+dz*.81
    drop = .61*wear - .19*fissure
    hard = datum(x,z)+drop
    y=h
    for k,offset,lo,hi,edges in beds:
        if not lo < u < hi:
            continue
        cap = k*76.+hard+offset
        if cap+9.<h:
            continue
        d = rim(u,v,edges)
        if d < -123.:
            continue
        face=max(0.,-d)
        # Softer foot below the hard ledge.
        length=min(139.,max(0.,d))
        lip = cap-.34*max(0.,29.-d)-1.96*min(27.,face)-.34*max(0.,face-27.)
        lip += .117*length + (.21+.33*smooth(length/93.))*(h-cap)
        lip -= .22*fissure
        # Preserve part of the old plate on top. Never extend the
        # lower slope by more than can be carried on the survey grid.
        depth = max(0.,lip-h)
        space = (88.+21.*smooth((dz+24.)/48.))*smooth((d+104.)/84.)
        y = max(y,h+min(depth,space))
    y = min(h+106., y)
    y -= fissure*smooth((y-h)/42.)*.48
    for x0,z0,x1,z1,top,toe,width,deepen in cuts:
        dx,dz=x1-x0,z1-z0
        t=((u-x0)*dx+(v-z0)*dz)/(dx*dx+dz*dz)
        if not 0.<t<1.:
            continue
        dist=abs((u-x0)*dz-(v-z0)*dx)/sqrt(dx*dx+dz*dz)
        run=max(0.,dist-width*(.32+.78*t))
        height=top+(toe-top)*t+2.28*run+drop*.5
        w=smooth(t/.22)*smooth((1.-t)/.23)
        loss=min(deepen, max(0.,y-height), max(0.,y-h+43.))
        y -= loss*w
    return round(max(-116.,min(118.,(y-h)*mask)))


def outlet(rock, spill, start, level, allowed, cell):
    """Trace a short exit over weak low saddles. No path across a road."""
    from heapq import heappop, heappush

    cost = {start: 0.}
    back = {}
    queue = [(0., start)]
    nz, nx = rock.shape
    while queue:
        charge, here = heappop(queue)
        if charge != cost[here]:
            continue
        if spill[here] < level-2:
            path = [here]
            while here in back:
                here = back[here]
                path.append(here)
            return path
        j,i = here
        for z in range(max(j-1,0),min(j+2,nz)):
            for x in range(max(i-1,0),min(i+2,nx)):
                k = z,x
                if not allowed[k] or max(abs(z-start[0]),abs(x-start[1]))*cell>180:
                    continue
                cut = max(0, int(rock[k])-level)
                distance = 1.4142 if z!=j and x!=i else 1.
                step = charge + (1.+(cut/7.)**2)*distance
                if step < cost.get(k, 1.e30):
                    cost[k] = step
                    back[k] = here
                    heappush(queue, (step,k))
    return []


def ravines(base, offsets, x0, z0, nx, cell):
    """Short spillways first, sediment second. Only work near a changed ledge.

    A route ends on a cell with a verified escape below the new floor.
    Limit each incision to an 18 m search around the source. When there
    is no such path the pocket silts up instead of cutting through a wall.
    """
    if __package__:
        from . import range_highlands as high
    else:
        import range_highlands as high
    from scipy.ndimage import distance_transform_edt, label, find_objects
    import numpy as np

    earth = np.array(base).reshape(-1,nx)
    rock = earth + np.array(offsets).reshape(-1,nx)
    z,x = np.indices(rock.shape)*cell
    z += z0
    x += x0
    near = distance_transform_edt(rock==earth)*cell
    allowed = (near<96) & (high.protected(x,z)>0) & (z-.4476*(x-5780)>7402)
    allowed[:3,:] = allowed[-3:,:] = False
    allowed[:,:3] = allowed[:,-3:] = False
    depth = high.spill_depth(rock,np.ones_like(rock,bool))
    spill = rock+depth
    ids,_ = label(depth>=4,np.ones((3,3)))
    for k,roi in enumerate(find_objects(ids),1):
        pool = ids[roi]==k
        if pool.sum()<8 or not np.any(pool & (near[roi]<16)):
            continue
        j,i = np.unravel_index((depth[roi]*pool).argmax(),pool.shape)
        start = roi[0].start+j,roi[1].start+i
        if not allowed[start] or depth[start]<10:
            continue
        floor = int(rock[start])+round(depth[start]*.23)
        path = outlet(rock, spill, start, floor, allowed, cell)
        # A narrow bed giving way to two sloping banks.
        for n,(j,i) in enumerate(path):
            q = np.s_[max(j-9,0):j+10,max(0,i-9):i+10]
            r = np.hypot(z[q]-z[j,i],x[q]-x[j,i])
            bank = .20*r+1.53*np.maximum(0.,r-9.)
            cap = np.rint(floor-4.+4.*n/len(path)+bank).astype('i')
            rock[q] = np.where(allowed[q],np.minimum(rock[q],cap),rock[q])
    # Small basins accumulate sediment. Keep a little surface structure.
    depth = high.spill_depth(rock,np.ones_like(rock,bool))
    rock += np.where(allowed & (near<=24),np.maximum(0,depth-3.).astype('i'),0)
    return np.clip(rock-earth,-115,115).ravel().tolist()


def north_patch(rise):
    x0,z0 = ORIGIN
    nx,nz = SIZE
    cell = CELL
    ranges=[]
    for k,o,p in PLATES:
        xs,zs=zip(*p)
        ranges.append((min(zs)-141,max(zs)+141,(k,o,min(xs)-130,max(xs)+130,plane(p))))
    field=iter(weather_map(nx, nz))
    base,offsets=[],[]
    for z in range(z0,z0+nz*cell,cell):
        row=[b for low,high,b in ranges if low<z<high]
        cuts=[g for g in GULLIES if min(g[1],g[3])-120<z<max(g[1],g[3])+120]
        for x in range(x0,x0+nx*cell,cell):
            h=rise(x,z)
            base.append(h)
            offsets.append(shelf(x,z,h,row,cuts,next(field)))
    offsets=ravines(base, offsets, x0, z0, nx, cell)
    bound_faces(base, offsets, nx, cell)
    return Patch.from_samples((x0,z0),cell,(nx,nz),offsets)
