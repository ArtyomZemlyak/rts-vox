"""Author former traffic and gravel hardstands without grading the map.

Coordinates are decimetres in the western deployment. The other end of the
valley has the same access geometry, rotated 180 degrees. A mask never adds a
road to pathfinding, moves the ground, or reserves a future building site.
"""
import numpy as np


# The haul road ends at the eastern sentry. A worn track diverges near
# the factory and passes behind the parked vehicles to the northern post.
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


# These tracks are shared between the two bases. Spur ends fade *along*
# the road so a circular cap is never painted next to a parked machine.
SERVICE = (
    (((1672, 1688), (1580, 1774), (1470, 1825), (1330, 1850),
      (1264, 1925), (1301, 2020), (1394, 2118), (1401, 2203)), 96, 82),
    (((2164, 1426), (2103, 1547), (2072, 1690), (1991, 1870),
      (1973, 2016), (2014, 2149)), 103, 158),
    (((952, 1473), (1025, 1595), (1070, 1756), (1093, 1906)), 136, 126),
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
    # The surface under a vehicle outlives the vehicle. Keep clearance at
    # fixtures but merge the shoulders into the surrounding wheel paths.
    if __package__:
        from .range_escarpments import weather
    else:
        from range_escarpments import weather
    _, drift, gravel, grit, _ = weather(x, z)
    wash = np.clip(10.*drift + 9.*gravel + 6.*grit, -23., 23.)
    result = np.zeros_like(x, dtype=np.float64)
    for cx,cz,sx,sz,radius in (
        (900,1032,220,181,64), (1900,1032,217,201,57),
        (1450,1450,107,115,41), (1900,1700,107,82,32),
        (1100,1900,114,92,28), (1593,1893,183,78,32),
        (1910,2100,172,78,34), (2200,1400,57,51,19), (1400,2200,49,56,19),
    ):
        dx, dz = abs(x-cx)-sx+radius, abs(z-cz)-sz+radius
        d = np.hypot(np.maximum(dx,0.),np.maximum(dz,0.)) - radius
        d += np.minimum(0., np.maximum(dx,dz))
        # Weather only the fringe. The centre remains free of growth.
        ragged = wash*ease(-56.,-18.,d)
        result = np.maximum(result, 1.-ease(-32.,47.,d + ragged))

    # Rubble spreads along the edge of two loading areas. A long tail of
    # worn ground joins the departure apron and the service tracks.
    for path, weight, end in (
        (((1133,1910),(1336,1888),(1507,1856),(1699,1880),
          (1806,1965),(1896,2081),(2051,2133)), .92, 161),
        (((1793,1138),(1835,1228),(1794,1321),(1634,1488),
          (1645,1658),(1601,1898)), .80, 146),
        (((1884,1520),(2028,1506),(2141,1440),(2198,1401)), .83, 55),
        (((1276,1903),(1310,2024),(1390,2130),(1400,2200)), .76, 64),
    ):
        d, fade = sweep(x,z,path,(100,end))
        packed = ease(0.,.66,d + wash*.006*d)*fade
        result = np.maximum(result, weight*packed)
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
        for path,front,back in spurs + SERVICE:
            value, fade = sweep(a,b,path,(front,back))
            # The end of a worn spur must not punch a hole through its neighbour.
            closer = value*fade > turnout*reach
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
