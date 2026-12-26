"""Author former traffic and gravel hardstands without grading the map.

Coordinates are decimetres in the western deployment. The other end of the
valley has the same access geometry, rotated 180 degrees. A mask never adds a
road to pathfinding, moves the ground, or reserves a future building site.
"""
import numpy as np


# Cross the yard once, with both ends under loading aprons. The crew leaves
# two disconnected, worn approaches behind the collector. No continuous loop.
HAUL = (
    (888, 1142), (888, 1196), (914, 1330), (985, 1502), (1096, 1594),
    (1271, 1618), (1436, 1660), (1510, 1696), (1605, 1667), (1720, 1555),
    (1842, 1517), (1935, 1532), (2070, 1484), (2195, 1400),
)
# Centre line of each less travelled fork, fade length at its two ends.
# The roads carved by the sim have different terminal tangents at each end.
SOUTH = (
    (((1039, 1190), (1175, 1248), (1358, 1263), (1490, 1246),
      (1618, 1231)), 182, 232),
    (((1880, 1026), (1883, 1196), (1830, 1285), (1656, 1420),
      (1620, 1550), (1655, 1710), (1610, 1862)), 140, 180),
    (((1256, 1491), (1290, 1740), (1350, 1890), (1500, 1982),
      (1653, 2015), (1714, 2160), (1786, 2500)), 248, 330),
    (((1880, 1474), (1960, 1517), (2014, 1612), (2052, 1684),
      (2300, 1750), (2496, 1806)), 110, 340),
)
NORTH = SOUTH[:2] + (
    (((1440, 1630), (1579, 1710), (1743, 1998), (1900, 2276),
      (2034, 2512)), 137, 421),
    (((1644, 1491), (1710, 1580), (1860, 1640), (2103, 1786),
      (2498, 1996)), 92, 361),
)


def ease(a, b, x):
    t = np.clip((x-a)/(b-a), 0., 1.)
    return t*t*(3.-2.*t)


def curve(path):
    """Two cuts of each corner keep ruts parallel through sharp bends."""
    p = np.asarray(path, dtype=np.float64)
    for _ in range(2):
        d = np.diff(p, axis=0)*.25
        strips = np.stack((p[:-1]+d,p[1:]-d),axis=1).reshape(-1,2)
        p = np.vstack((p[0],strips,p[-1]))
    return p


def sweep(x, z, path, fades=None):
    """Closest point and run-out at that point. Avoid circular end marks.

    Store distances unsigned. Interpolating signed distances to *different*
    spurs would draw false tracks down the bisectors between them. The 1.6 m
    pitch resolves the 2.72 m spacing between the actual two tread centres.
    """
    p = curve(path)
    lengths = np.linalg.norm(np.diff(p, axis=0), axis=1)
    total = lengths.sum()
    best = np.full(x.shape, 64.**2)
    progress = np.zeros_like(best)
    start = 0.
    for a,b,n in zip(p,p[1:],lengths):
        if n <= 0.:
            continue
        take = ((x >= min(a[0],b[0])-64) & (x <= max(a[0],b[0])+64) &
                (z >= min(a[1],b[1])-64) & (z <= max(a[1],b[1])+64))
        if take.any():
            u, v = (b-a)/n
            dx, dz = x[take]-a[0], z[take]-a[1]
            t = np.clip(dx*u+dz*v, 0., n)
            d = (dx-u*t)**2 + (dz-v*t)**2
            progress[take] = np.where(d < best[take], start+t, progress[take])
            best[take] = np.minimum(best[take],d)
        start += n
    distance = np.sqrt(best)
    strength = 1.-ease(36.,62.,distance)
    if fades is not None:
        strength *= ease(0.,fades[0],progress)*ease(0.,fades[1],total-progress)
    return 1.-distance/64., strength


def hardstands(x,z):
    # Centre, half lengths and apron corner radius. Gravel continues under
    # a building and remains after its destruction. No new solid geometry.
    result = np.zeros_like(x, dtype=np.float64)
    for cx,cz,sx,sz,radius in (
        (900,1032,220,181,64), (1900,1032,217,201,57),
        (1450,1450,112,117,50), (1900,1700,117,79,32),
        (1100,1900,122,91,36), (1593,1893,181,64,28),
        (1910,2100,176,77,32), (2200,1400,68,71,30), (1400,2200,70,62,31),
    ):
        dx, dz = abs(x-cx)-sx+radius, abs(z-cz)-sz+radius
        d = np.hypot(np.maximum(dx,0.),np.maximum(dz,0.)) - radius
        d += np.minimum(0., np.maximum(dx,dz))
        result = np.maximum(result, 1.-ease(-21.,32.,d))
    return result


def service_fields(x, z, side):
    """A through route, a faint approach, its fade and a hardstand mask."""
    masks = np.zeros((*x.shape,4),dtype=np.float32)
    for far,spurs in ((False,SOUTH),(True,NORTH)):
        u, v = (side-x, side-z) if far else (x,z)
        hit = (u>515)&(v>565)&(u<2650)&(v<2650)
        if not hit.any():
            continue
        a, b = u[hit].astype('d'), v[hit].astype('d')
        lane, _ = sweep(a,b,HAUL)
        turnout = np.zeros_like(a)
        reach = np.zeros_like(a)
        for path,front,back in spurs:
            value, fade = sweep(a,b,path,(front,back))
            closer = value > turnout
            reach[closer] = fade[closer]
            turnout[closer] = value[closer]
        masks[hit] = np.stack((lane,turnout,reach,hardstands(a,b)),axis=-1)
    return masks


def ecology(x, z, side, service):
    """Dry strips and colonies share the weather field of the rocky basin."""
    if __package__:
        from .range_escarpments import weather
    else:
        from range_escarpments import weather

    extent = np.minimum(np.maximum(x,z), side-np.minimum(x,z))
    broad, drift, gravel, grit, split = weather(x, z)
    windrow = np.clip(86.*broad+59.*drift, -149., 149.)
    core = 1.-ease(2210.,2670.,extent+windrow)
    # No sinusoidal planting rows. Shapes are stationary in world space
    # and keep the same phase when sampling a subregion or changing LOD.
    field = .51*broad+.61*drift+.53*gravel+.22*grit-.28*split
    colony = ease(-.64,.78,field)
    regrowth = (.075+.91*colony)*core
    lane,spur,fade,apron = np.moveaxis(service,-1,0)
    rolled = np.maximum(ease(.22,.62,lane),ease(.25,.68,spur)*fade)
    desert = core*(1.-colony)*ease(-.31,.91,-.76*drift+.48*grit)
    clear = np.maximum(np.maximum(rolled,apron),.68*desert)
    return regrowth*(1.-clear),clear
