"""Compile the two sandstone divides in the playable kilometre.

The plain map generator consumes an integer grid. Only this offline compiler
requires the original 1 m USGS tile and the independent elevation studies.
See range_massif.py for the verified source window and axis conventions.
"""
from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
import zlib

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter as blur, map_coordinates

if __package__:
    from . import range_alpine as alpine, range_massif as measured, terrain_relief_v6 as relief, proving_ground as pg
else:
    import range_alpine as alpine, range_massif as measured, terrain_relief_v6 as relief, proving_ground as pg


SOURCE = measured.DEST.parent / "range-sources/mesas.jpg"
DIGEST = "01a51ba7e015924cda46ca1370dce1a337ae80f0a02c1035687807233e913520"
DEST = measured.DEST.parent / "range-highlands.bin"
ramp = alpine.grade


JOINTS = SOURCE.with_name("joints.jpg")
JOINTS_DIGEST = "2b21d7eabedfe8b418fb68166d691088ebd993812420281721901c2cd2e892b7"


WALL = SOURCE.with_name("wall.jpg")
STRATA_DIGEST = "c8d4c436a63e61ae5d442069e845849dcec7d26a04d8b389c322256c72f81d77"


BENCHES = SOURCE.with_name("benches.jpg")
BENCHES_DIGEST = "c9efdf387df7a6a3b8acb4d6686175660bb1bff7c449de311315301803623647"


def outcrops(path=BENCHES):
    """Height of the weathered shelves above the two dry washes."""
    if sha256(path.read_bytes()).hexdigest() != BENCHES_DIGEST:
        raise ValueError(f"Check the spur study for {path.name}")
    with Image.open(path) as src:
        if src.size != (1024,1024):
            raise ValueError("Invalid outcrop extent")
        raw = np.asarray(src.convert("L"))
    # The guide is an artist's relief, not a measured elevation. Smooth in
    # source space before the two independent registrations below.
    return blur(relief.dequantise_projected(raw)/255.,1.84)


def face_depth(path=WALL):
    """Read an original wall study, white standing proud of the face."""
    if sha256(path.read_bytes()).hexdigest() != STRATA_DIGEST:
        raise ValueError(f"Check the displacement study for {path.name}")
    with Image.open(path) as src:
        if src.size != (1024,1024):
            raise ValueError("Invalid wall extent")
        raw = np.asarray(src.convert("L"))
    # Remove the low band. Leave valley profiles to the elevation survey.
    height = relief.dequantise_projected(raw)/255.
    stone = blur(height,3.8)
    fine = stone-blur(height,13.4)
    broad = stone-blur(height,84.)
    detail = np.tanh(5.4*broad+4.1*fine).astype('f')
    # A steep wall covers a much larger vertical footprint per grid cell.
    # Integrate the displacement in the vertical direction before fitting.
    return detail, blur(detail,(19.,4.))


def strata(x,z,base,grade,wall,u0,v0,tangent,dip,extent=(2260.,968.),span=1630.):
    """Sample upright strata in a local geologic section.

    Displacement normal to a steep contact moves its upper surface by
    the local grade times the lateral displacement. Cap this correction
    at 4.6 m and taper it at ledges, the toe and the study perimeter.
    """
    east,north = x-u0,z-v0
    along = tangent[0]*east+tangent[1]*north
    cross = tangent[0]*north-tangent[1]*east
    relief = base-dip[0]*along-dip[1]*cross
    u = .5 + along/extent[0]
    v = .83 - relief/extent[1]
    gate = ramp(.31,1.31,grade)*ramp(52.,117.,base)
    gate *= ramp(span,.46*span,np.abs(cross))
    gate *= ramp(0.,.143,np.minimum.reduce((u,1.-u,v,1.-v)))
    use = gate>0.
    out = np.zeros_like(base)
    if np.any(use):
        t = grade[use]
        full, low = wall
        uv = v[use]*len(full)-.5, u[use]*len(full)-.5
        a = map_coordinates(full,uv,order=1,mode="nearest")
        b = map_coordinates(low,uv,order=1,mode="nearest")
        mask = a+ramp(.84,3.4,t)*(b-a)
        out[use] = 46.*np.tanh(.426*t)*gate[use]*mask
    return out


def slickrock(path=JOINTS):
    """Two separate catchments in a single overhead study of jointed stone."""
    if sha256(path.read_bytes()).hexdigest() != JOINTS_DIGEST:
        raise ValueError(f"Check the source elevation for {path.name}")
    with Image.open(path) as src:
        if src.size != (1024, 1024):
            raise ValueError("Invalid sandstone extent")
        raw = np.asarray(src.convert("L"))
    # Here a terrain cell spans five to six source pixels. Use the same
    # filtered elevation for the rim, chute and patches of resistant rock.
    return blur(relief.dequantise_projected(raw)/255., 1.94)


def joint_faces(x,z,mass,wall):
    """Fit the vertical sections of the three most exposed escarpments.

    The bedding planes cross the upper joints at different strikes. Only
    the flanks are affected: keep the toe, tops and intervening saddles.
    Register every section on the undisturbed height before adding any.
    """
    plane = blur(mass,1.05)
    grade = np.hypot(*np.gradient(plane,16.))
    west = strata(x,z,mass,grade,wall,1150.,8570.,
                  (.81,.586),(.018,-.028), (2480.,957.),1470.)
    bench = strata(x,z,mass,grade,wall,1010.,5860.,
                   (-.302,-.953),(-.038,-.05),(2680.,860.),1190.)
    east = strata(x,z,mass,grade,wall,9150.,1990.,
                  (-.594,.804),(.048,.011),(2980.,796.),1360.)
    return mass+west+.97*bench+.91*east


def spill_depth(bed, mask):
    """Least ascent to an open outlet on a source study, in source units.

    Priority-Flood (Barnes, Lehman and Mulla, 2014). An edge or an
    unpainted cell is an outlet. No flow is routed through an obstacle.
    """
    from heapq import heappop, heappush
    from scipy.ndimage import binary_erosion

    pending = []
    interior = binary_erosion(mask, np.ones((3,3), bool))
    for j,i in zip(*np.nonzero(mask & ~interior)):
        heappush(pending, (float(bed[j,i]), int(j), int(i)))
    surface = np.array(bed, dtype=float)
    m,n = surface.shape
    while pending:
        h,j,i = heappop(pending)
        for z in range(max(j-1,0),min(j+2,m)):
            for x in range(max(i-1,0),min(i+2,n)):
                if not interior[z,x]:
                    continue
                q = max(h, surface[z,x])
                surface[z,x] = q
                interior[z,x] = False
                heappush(pending, (q,z,x))
    return surface-bed


def rock_roof(stone, weight):
    """Damp small closed pits before expanding the elevation into beds.

    A dark fleck on a generated slab should not cut through three layers
    of sandstone. Protect open, even one-cell-wide, gullies and large
    hollows. Only used on the two dry catchments of the control map.
    """
    from scipy.ndimage import label

    depth = spill_depth(stone,weight>.01)
    ids,_ = label(depth>.006,np.ones((3,3)))
    area = np.bincount(ids.ravel())[ids]
    fills = ramp(.004,.016,depth)*(1.-ramp(96.,266.,area))
    return stone+.955*depth*fills


def headwaters(x, z, surface, stone):
    """Register the two lobes of the study along different bedding planes.

    In the west a broken platform descends to the artillery pass. In the
    east the other branching cut crosses the exposed end of the orange seam.
    Heights and dip are in map units. Feather on the shelves, not on the lip.
    """
    def contact(u,v,reach):
        weight = ramp(.005,.096,np.minimum.reduce((u,1.-u,v,1.-v)))
        weight *= reach
        sample = map_coordinates(stone, (v*len(stone)-.5,u*len(stone)-.5),
                                 order=1, mode="nearest")
        sample = rock_roof(sample,weight)
        detail = sample - blur(sample,1.58)
        return sample, weight, 19.*np.tanh(detail*18.)

    u = .894-.000312*x+.000011*(z-8150.)
    v = .106+(10000.-z)/3460.-.000019*(x-1260.)
    h,w,tooth = contact(u,v,ramp(.267,.479,u)*ramp(6630.,7524.,z))
    lower = ramp(.404,.557,h)
    cliff = ramp(.497,.652,h)
    plane = 333.+.042*(z-8140.)-.035*(x-1060.)+121.*(h-.55)
    crest = plane+130.*lower+127.*cliff-83.*ramp(.394,.229,h)+.72*tooth
    first = surface+.95*w*(crest-surface)

    u = .226+.000246*(x-9290.)+.000126*(z-1180.)
    v = .207+.000274*(z-1180.)-.000123*(x-9290.)
    h,w,tooth = contact(u,v,(1.-ramp(.314,.458,u))*(1.-ramp(.431,.66,v)))
    floor = 174.+.023*(x-9040.)-.038*(z-1290.)+94.*(h-.46)
    platform = 111.*ramp(.326,.474,h)+127.*ramp(.491,.596,h)
    crest = floor+platform+92.*ramp(.625,.705,h)-73.*ramp(.29,.144,h)+.76*tooth
    return first+.96*w*(crest-first)


def north_fork(x, z, surface, lidar):
    """Fit the Zion outlet and its two hanging valleys to the high bank.

    Keep the scanned bluff intact up to the tree line. The foreground
    meets the braided floor on the existing contour. Distances are in dm,
    the oblique registration addresses the 625 by 625 survey in samples.
    """
    dx, dz = x-3114., z-8110.
    along = 283.+.053*dx-.023*dz
    above = 411.+.061*dz+.038*dx
    measured = map_coordinates(lidar, (above,along), order=1, mode="nearest")
    apron = blur(measured,8.3)
    bench = blur(measured,2.4)
    cleft = .60*(measured-bench)+.29*(bench-apron)
    # Breaks of slope in the scan align the upper ledge with its own
    # runout. Bound the vertical accents at the mouth of a narrow cleft.
    block = 162.+.011*dz+.018*dx+.528*(measured-1432.)
    block += 52.*np.tanh(cleft/67.)
    # The low channel opens south-west. Preserve the hanging terrace
    # directly above the haul road on its opposite bank.
    block += 117.*ramp(265.,1400.,dx-.66*dz)*ramp(515.,-651.,dz)
    bank = x+.097*dz+.31*(apron-1660.)
    shelf = z-.082*dx+.45*(apron-1490.)
    w = ramp(1670.,2370.,bank)*ramp(5620.,4590.,bank)
    w *= ramp(6630.,7680.,shelf)*ramp(613.,589.,above)
    return surface+w*(np.maximum(0.,block)-surface)


def counterforts(x, z, surface, lidar):
    """Two upper sandstone shoulders above opposite ends of the haul road.

    The upper bench runs out into a point to the east. A longer exposed
    cliff on the west turns into a boulder fan. Each is a different cut
    through the survey. Keep the wide strip beside the access road intact.
    """
    def cliff(u,v):
        h = map_coordinates(lidar, (v,u), order=1, mode="nearest")
        front = blur(h,1.56)
        apron = blur(h,6.8)
        fold = .46*(h-front)+.20*(front-apron)
        return h,apron,46.*np.tanh(fold/61.)

    dx,dz = x-5550.,z-9080.
    h,apron,wear = cliff(195.+.064*dx-.013*dz,253.+.069*dz+.015*dx)
    spur = 117.+.58*(h-1370.)+.028*dz-.011*dx+wear
    west = x+.15*dz+.14*(apron-1710.)
    foot = z+.29*dx+.18*(apron-1430.)
    w = ramp(4520.,5420.,west)*ramp(7450.,8430.,foot)
    w *= ramp(7630.,6940.,x)
    north = surface+w*(np.maximum(11.,spur)-surface)

    dx,dz = x-1220.,z-5720.
    u,v = 370.+.028*dx+.052*dz, 453.-.093*dx-.012*dz
    h,apron,wear = cliff(u,v)
    face = 160.+.55*(h-1526.)+.011*dz-.029*dx+wear
    edge = x-.24*dz+.18*(apron-1740.)
    rise = z+.12*dx-.18*(apron-1810.)
    w = ramp(2430.,1720.,edge)*ramp(3970.,5070.,rise)*ramp(7660.,6790.,rise)
    margin = np.minimum.reduce((u,v,624.-u,624.-v))
    w *= ramp(5.,29.,margin)
    return north+w*(np.maximum(13.,face)-north)


def haul_bank(x, z, surface, lidar):
    """Lower outcrop on the far side of the northern switchback.

    A natural opening between buttresses lets the apron run down to
    the road. Keep it continuous up the slope instead of projecting
    the profile of the engineered bend out onto the high cliffs.
    """
    dx,dz = x-5230.,z-7400.
    along = 222.+.076*dx+.009*dz
    above = 479.+.105*dz-.041*dx
    measured = map_coordinates(lidar, (along,above), order=1, mode="nearest")
    apron = blur(measured,6.)
    bench = blur(measured,1.52)
    detail = .72*(measured-bench)+.29*(bench-apron)
    rise = 29.+.68*(measured-1328.)+.013*dz-.019*dx
    rise += 47.*np.tanh(detail/52.)
    floor = z-.29*dx+.11*(apron-1620.)
    w = ramp(3010.,3800.,x)*ramp(7310.,6590.,x)
    w *= ramp(7030.,7330.,floor)*ramp(8430.,7850.,floor)
    return surface+w*(np.maximum(8.,rise)-surface)


def design(x, z, path=SOURCE):
    if sha256(path.read_bytes()).hexdigest() != DIGEST:
        raise ValueError(f"Check the source elevation for {path.name}")
    with Image.open(path) as src:
        if src.size != (1024, 1024):
            raise ValueError("Invalid plateau extent")
        raw = np.asarray(src.convert("L"))
    h = relief.dequantise_projected(raw)/255.
    # Register the right-hand scarps with the eastern approach. The tilted
    # benches end west of the tank road. The western river fork is steeper.
    v = z/10000.
    u = x/10000.
    eastern = ramp(.39,.66,u)
    u = u+.079*(1.-eastern)*ramp(.38,.57,v)-.054*eastern*ramp(.09,.34,v)
    v = v-.063*(1.-eastern)*ramp(.50,.83,v)+.048*eastern*(1.-ramp(.0,.43,v))
    return map_coordinates(blur(h,.68), (v*len(h)-.5,u*len(h)-.5), order=1, mode='nearest')


def protected(x, z):
    """Fixed approaches, occupied foundations, pond and quarry shoreline."""
    def rectangle(cx,cz,rx,rz,rim):
        return ramp(0.,rim,np.maximum(abs(x-cx)-rx,abs(z-cz)-rz))
    mask = rectangle(5510.,3675.,1265.,1185.,464.)
    mask *= rectangle(3320.,4320.,795.,835.,289.)
    mask *= ramp(1010.,1410.,np.hypot(x-3380.,z-5540.))
    mask *= ramp(2620.,3160.,np.minimum(np.maximum(x,z),np.maximum(10000.-x,10000.-z)))
    return mask*ramp(470.,1300.,abs(x-z))


# Control sections (x,z,half-width,thalweg) in decimetres above the range.
# These are side valleys, not roads. Join branches at the lower elevation
# rather than adding their depths and punching a pit at each confluence.
DRAWS = (
    # North fork, descending from the high shelf into the artillery pass.
    ((112,9744,88,505),(928,9440,114,437),(1280,9200,162,405),
     (1675,9188,194,365),(1860,8860,215,333),(2182,8690,250,311),
     (2570,8726,282,284),(2750,8520,295,250),(3114,8290,331,212),
     (3112,7950,375,183),(3284,7670,375,167),(3200,7400,278,167)),
    ((5098,9640,81,510),(4640,9490,105,436),(4530,9320,146,413),
     (4170,9265,166,382),(3990,8850,171,345),(3780,8680,191,305),
     (3500,8690,166,287),(3388,8470,182,251),(3114,8290,215,212)),
    ((2104,9900,78,498),(2171,9660,94,455),(2034,9458,88,422),
     (2000,9240,108,375),(1860,8860,120,333)),
    # A shorter inlet that breaks the western cap, aligned with the notch.
    ((124,7020,103,508),(367,6830,133,461),(448,6560,139,420),
     (865,6380,171,379),(1030,5940,196,328),(1500,5758,205,269),
     (1695,5475,235,243),(2018,5380,206,195),*pg.WEST_WASH[2:]),
    ((136,5260,71,510),(362,5510,97,440),(732,5560,137,383),
     (1015,5840,110,341),(1030,5940,120,328)),
    # Headcut across a band of orange sandstone on the eastern overlook.
    ((9846,108,89,405),(9652,608,88,330),(9460,703,112,298),
     (9330,990,142,250),(9200,1220,165,220),(8910,1310,148,185),
     (8790,1540,170,155),(8630,1880,195,131),(8338,1903,175,122)),
    # A hanging valley below the west crest and its rockfall basin.
    ((246,7600,42,516),(458,7731,81,475),(819,7688,142,446),
     (1184,7584,156,433),(1431,7580,194,365),(1693,7327,221,297),
     (1891,7220,191,257),(2124,7180,115,219)),
    ((786,8259,31,555),(1076,8211,64,509),(1254,8111,102,484),
     (1551,7978,154,437),(1759,7781,126,359),(1908,7703,101,331)),
    # Breach the main eastern seam. The two tributaries empty north.
    ((7672,2822,25,196),(7651,2958,41,151),(7722,3065,50,136),
     (7652,3307,72,112),(7739,3418,119,89),(7684,3671,116,77),
     (7544,3832,145,54),(7568,4040,191,36)),
    ((7808,3393,52,184),(8010,3298,51,138),(8168,3416,82,96),
     (8180,3718,137,71),(8031,3945,183,45)),
)


def ravine(x, z, points):
    """Signed ground level and normalised distance to a piecewise grade."""
    d = np.full(x.shape, np.inf)
    floor = np.zeros_like(d)
    reach = np.zeros_like(d)
    for (x0,z0,w0,h0), (x1,z1,w1,h1) in zip(points, points[1:]):
        dx, dz = x1-x0, z1-z0
        along = np.clip(((x-x0)*dx + (z-z0)*dz)/(dx*dx + dz*dz), 0., 1.)
        width = w0 + along*(w1-w0)
        dist = ((x-x0-dx*along)**2 + (z-z0-dz*along)**2)/(width*width)
        reach = np.where(dist<d,width,reach)
        floor = np.where(dist<d,h0+(h1-h0)*along,floor)
        d = np.minimum(d,dist)
    return np.sqrt(d), floor, reach


def ledges(x, z, outline):
    """A wedge bounded by joint planes, positive on its exposed top."""
    edge = np.full(x.shape, np.inf)
    for (ax,az),(bx,bz) in zip(outline,outline[1:]+outline[:1]):
        nx, nz = az-bz, bx-ax
        edge = np.minimum(edge,((x-ax)*nx+(z-az)*nz)/np.hypot(nx,nz))
    return edge


# Caps left standing between the ravines. Order clockwise for the x,z map.
CAPS = (
    (104., ((171,7930),(1280,7280),(1827,7421),(1944,7977),
            (1492,8600),(727,9023),(242,8811))),
    (119., ((3325,9340),(3590,9070),(3809,9108),(3924,9344),
            (3895,9690),(3693,9907),(3270,9815))),
    (86., ((4319,7870),(4755,7815),(5006,8138),(4837,8562),
           (4342,8653),(4210,8345))),
    (102., ((768,4852),(1100,4770),(1672,4955),(1587,5287),
            (1300,5496),(856,5372))),
    (123., ((9392,1305),(9762,1220),(9984,1506),(9900,1905),
            (9685,2148),(9160,2204),(9021,1912),(9160,1594))),
    (90., ((8086,605),(8366,226),(8870,165),(9108,566),
           (8848,932),(8504,1336),(8287,1190))),
    (82., ((6750,1825),(7316,1044),(7478,1108),(7664,1352),
           (7568,1650),(7000,2037),(6820,2002))),
)


# Outcrops of the same inclined seam above the eastern wash. Coordinates
# follow the top edge of the exposed rock. The last two sections are the
# broken western rim. Last columns are half-width and height above the bed
# in dm. Only the toe is symmetric. The southern face is freshly broken.
SCARPS = (
    ((7205,3334,49,12),(7292,3265,77,64),(7456,3261,137,109),
     (7676,3022,144,130),(7847,2942,123,76),(8002,2772,39,9)),
    ((7655,3348,28,5),(7798,3226,87,68),(7936,3181,64,78),
     (8060,3076,58,14)),
    ((7371,3695,26,4),(7454,3640,78,56),(7478,3587,62,69),
     (7580,3562,52,43),(7706,3449,48,3)),
    ((7917,3890,33,3),(7960,3822,53,29),(8099,3748,94,58),
     (8393,3460,108,76),(8512,3375,53,41),(8658,3178,23,4)),
    ((369,8279,35,3),(553,8070,107,55),(847,7967,142,88),
     (930,7902,127,81),(1070,7882,81,69),(1240,7794,74,7)),
    ((726,8690,20,7),(879,8613,61,64),(966,8515,82,72),
     (1354,8417,128,89),(1601,8176,90,64),(1733,8097,23,8)),
)


def exposed_seams(u, v, stone, joint, spur):
    """Asymmetric scarp, rubble scree and a taper at both ends.

    The windward side reads as a single tilted slab even where a tributary
    cuts into it. Take the higher top at a split instead of double uplift.
    """
    lift = np.zeros_like(stone)
    for path in SCARPS:
        pts = np.asarray(path)
        a,b = pts[:,:2].min(axis=0)
        c,d = pts[:,:2].max(axis=0)
        skirt = 2.45*pts[:,2].max()
        roi = (u>a-skirt)&(u<c+skirt)&(v>b-skirt)&(v<d+skirt)
        x,z = u[roi],v[roi]
        d2 = np.full(x.shape,np.inf)
        side = np.zeros_like(x)
        top = np.zeros_like(x)
        for (x0,z0,w0,h0), (x1,z1,w1,h1) in zip(path,path[1:]):
            dx, dz = x1-x0,z1-z0
            length = np.hypot(dx,dz)
            t = np.clip(((x-x0)*dx+(z-z0)*dz)/(length*length),0.,1.)
            width = w0+t*(w1-w0)
            r2 = ((x-x0-t*dx)**2 + (z-z0-t*dz)**2) / width**2
            across = (dx*(z-z0)-dz*(x-x0))/(length*width)
            side = np.where(r2<d2,across,side)
            top = np.where(r2<d2,h0+t*(h1-h0),top)
            d2 = np.minimum(d2,r2)
        down = ramp(-.38,.49,side)
        front = np.sqrt(d2) - .55*down
        face = 1.-ramp(.68,.92+.31*down,front+.075*spur[roi])
        step = 1.-ramp(.97,1.34+.16*down,front-.10*joint[roi])
        apron = 1.-ramp(.22,1.86,front)
        thickness = ((.56-.106*side)*face+.15*step+.29*apron)
        lip = top*thickness*(1.+.081*joint[roi])
        lift[roi] = np.maximum(lift[roi],lip)
    return lift*ramp(39.,109.,stone)


def carved_beds(x, z, stone, mapped, control):
    """Continue joints into recessed lower layers, with an apron of rubble.

    One displaced domain for the cliff and its foot. The cut shares that
    coordinate system so runoff follows the joints in the upper surface.
    """
    base = blur(mapped,6.2)
    offsets = np.tanh((mapped-base)/39.)
    joint = np.tanh((blur(mapped,1.9)-blur(mapped,15.))/105.)
    spur = np.tanh((control-blur(control,12.))*15.)
    u = x + 41.*joint + 7.*offsets + 16.*spur
    v = z - 26.*joint + 9.*offsets - 22.*spur
    support = ramp(95.,284.,stone)
    cap = np.zeros_like(stone)
    for height, outline in CAPS:
        pts = np.asarray(outline)
        (a,b),(c,d) = pts.min(axis=0), pts.max(axis=0)
        roi = (u>a-290)&(u<c+290)&(v>b-290)&(v<d+290)
        edge = ledges(u[roi],v[roi],outline)
        lower = ramp(-238.,-52.,edge)*.26 + ramp(-94.,-65.,edge)*.27
        upper = ramp(-14.,13.,edge+12.*spur[roi])
        lid = .47*upper + .09*ramp(18.,195.,edge)
        cap[roi] = np.maximum(cap[roi],height*(lower+lid))
    ceiling = stone+cap*support+exposed_seams(u, v, stone, joint, spur)
    out = ceiling.copy()
    for path in DRAWS:
        pts = np.asarray(path)
        a,b = pts[:,:2].min(axis=0)
        c,d = pts[:,:2].max(axis=0)
        radius = 1.31*pts[:,2].max()
        roi = (u>a-radius)&(u<c+radius)&(v>b-radius)&(v<d+radius)
        distance, level, width = ravine(u[roi],v[roi],path)
        depth = np.maximum(0.,ceiling[roi]-(level+6.*offsets[roi]))
        # Keep each riser at least two cells wide even at a narrow headcut.
        # Both shelves share the same dip, so two rows of identical sockets
        # cannot open where the displaced rim crosses just one grid sample.
        band = np.minimum(.51,np.maximum(.17,(33.+.038*depth)/width))
        seam = distance+.055*joint[roi]+.017*offsets[roi]
        grade = .09*ramp(.04,.31,distance)+.17*ramp(.31,.52,distance)
        step = .27*ramp(.494-.50*band,.494+.50*band,seam)
        lip = .36*ramp(.768-.55*band,.768+.55*band,seam+.033*spur[roi])
        flare = .11*ramp(.81,1.24,distance)
        out[roi] = np.minimum(out[roi], ceiling[roi]-depth*(1.-grade-step-lip-flare))
    return out


def stepped_fans(x,z,study):
    """Fall line from the plateau into the western approach and the north ramp.

    Fit the ravines to the high side of the road. Its centre is used only
    for clearance. The escarpment follows catchments in the source field.
    """
    def shelf(u,v,extent,rise,dip):
        q = np.minimum.reduce((u,v,1.-u,1.-v))
        w = extent*ramp(.002,.047,q)
        h = map_coordinates(study,(v*len(study)-.5,u*len(study)-.5),order=1,mode="nearest")
        # Reconstruct the step over several cells. Keep coherent edges
        # without treating every grey fleck as a separate stone pillar.
        h = .46*h + .54*blur(h,1.18)
        crown = ramp(.39,.75,h)
        # A soft layer below the top ledge retreats and breaks into blocks
        # on the old erosion apron. The small and broad forms must line up.
        seat = blur(h,2.1)
        breakage = 12.*np.tanh(9.*(h-seat))
        elevation = rise*(15.+287.*h+65.*crown+breakage)+dip
        return np.maximum(8.,elevation), w

    _,route = pg.ROADS[2]
    xp,zp = np.array(route).T
    dx,dz = x-2120.,z-5500.
    bank = np.interp(z,zp,xp)-x
    high = ramp(730.,1520.,x-.20*dz)
    high *= ramp(2480.,3300.,z)*ramp(7690.,6770.,z)
    high *= ramp(48.,214.,bank)
    u = .483+.000228*dx+.000089*dz
    v = .530+.000093*dx-.000188*dz
    west,w = shelf(u,v,high,1.120,.012*dz-.082*dx)

    # The upper sandstone bench dips towards the switchback. Register the
    # shorter, separate branch of the catchment here. Do not copy the fork
    # that opens onto the western road.
    dx,dz = x-5580.,z-8220.
    bank = z-.32*dx
    brink = z-.19*dx
    high = ramp(3870.,4660.,x)*ramp(7400.,6500.,x)
    high *= ramp(7210.,7630.,bank)*ramp(9470.,8650.,brink)
    u = .408-.000078*dx-.000263*dz
    v = .447+.000170*dx-.000062*dz
    north,q = shelf(u,v,high,1.14,.068*dz-.023*dx)
    return west*w+north*q, w+q


def sandstone(x, z, lidar, control, old):
    """Blend two drainage networks before the roads are cut.

    Control is the eroded plateau mask in [0,1]. Lidar is in metres above
    sea level. The output is uplift in decimetres and signed local relief.
    """
    # Let the drainage of the designed escarpments remain continuous.
    # Mixing high-pass ridges from independent basins at full strength
    # leaves isolated, rounded knobs on the roofs of the mesas.
    bulk = blur(control,2.1)
    plateau = blur(control,9.3)
    broad = blur(lidar,16.)
    bench = blur(lidar,3.8)
    upland = ramp(1190.,2340.,broad)
    block = .42*(bench-broad)+.86*(lidar-bench)
    offset = np.tanh(block/74.)
    east = ramp(5200.,7820.,x)
    height = .79*control+.13*bulk+.08*upland
    # A raking north-east fault breaks only the eastern escarpment.
    # A second, sub-parallel weakness splays from the first at its toe.
    reach = ramp(4880.,7200.,x)*ramp(4180.,3110.,z)
    joint = x-.734*z-7230.+.19*(broad-1690.)
    foot = z+.29*x-3620.
    fault = (ramp(-96.,45.,joint)-.37)*reach*ramp(320.,1370.,z)
    step = (ramp(-49.,56.,foot)-.63)*ramp(-620.,80.,-joint)*reach
    # Contact planes have independent dip and terminate in the valley.
    # Weak sandstone retreats on a broad talus apron. Two thin, resistant
    # beds stand proud of the slope. Accented edges follow the same flow.
    mass = 12.+425.*height+.034*(broad-1410.)
    dip = .007*x-.008*z+36.*(upland-.5)+17.*offset
    cut = mass-dip+55.*fault+24.*step
    cap = ramp(254.,292.,cut)
    ledge = ramp(112.,149.,cut)
    rim = ramp(333.,369.,mass+.003*z+.018*(x-8400.)-24.*step)
    mass += (38.+11.*east)*ledge+58.*cap+(60.-28.*east)*rim
    mass += (67.*fault+28.*step)*ramp(.12,.48,height)
    shoulder = ramp(.035,.22,abs(bulk-plateau))
    exposure = np.maximum(shoulder, 4.*np.maximum(cap*(1.-cap),ledge*(1.-ledge)))
    mass += (10.+24.*exposure)*offset
    # Narrow channels cut the ledge. Avoid sharpening the JPEG edges into
    # entire walls. Weathering at a fork lowers the less supported side.
    channel = np.maximum(0.,blur(control,4.6)-control)
    mass -= (32.+34.*exposure)*ramp(.011,.108,channel)
    mass = carved_beds(x,z,mass,lidar,control)
    mass = north_fork(x,z,mass,lidar)
    mass = counterforts(x,z,mass,lidar)
    mass = haul_bank(x,z,mass,lidar)
    mass = headwaters(x,z,mass,slickrock())
    mass = joint_faces(x,z,mass,face_depth())
    mass = np.maximum(0.,mass)
    mass = np.minimum(mass,601.)+91.*np.tanh(np.maximum(0.,mass-601.)/91.)
    weight = protected(x,z)
    # Reserve the complete grading footprint before cutting roads. Distance
    # is measured from the verge, accounting for the width of every route.
    clearance = np.full(x.shape, 460.)
    for road in pg.ROADS:
        for i,j,distance in pg.road_distances(road, 520):
            clearance[j,i] = min(clearance[j,i], distance)
    # A gentle approach all the way to 46 m would mix the old high
    # plateau into the scanned riverbed. That creates a second artificial
    # ridge parallel to the road. Keep the same protected 9.6 m verge
    # while letting the new bank descend right to the cut.
    bank = ramp(3010.,3590.,x)*ramp(7310.,6880.,x)
    bank *= ramp(7110.,7350.,z-.29*(x-5230.))
    # Keep one height surface through the shared road margin. Cross-cut
    # washes can erode the old shoulder, but never the protected approach.
    fan, extent = stepped_fans(x,z,outcrops())
    fit = ramp(.024,.55,weight)*ramp(98.,293.,clearance)
    weight *= (1.-bank)*ramp(145.,460.,clearance) + bank*ramp(99.,174.,clearance)
    mixed = old+(mass-old)*weight
    mixed += fit*(fan-extent*mixed)
    weight += (1.-weight)*fit*extent
    residual = mixed-blur(mixed,7.1)
    joint = .50*residual + .36*(mixed-blur(mixed,1.3))
    return mixed, 123.*np.tanh(joint/62.), weight


def bake(field, path=SOURCE):
    old = zlib.decompress(measured.DEST.read_bytes())
    n = 625
    if len(old) != n*n*3:
        raise ValueError("Bad reference footprint")
    base = np.frombuffer(old,'>u2',n*n).reshape(n,n).astype(float)
    ref = np.frombuffer(old,'i1',n*n,n*n*2).reshape(n,n).astype(float)
    j,i = np.indices((n,n),dtype=float)
    x,z = (i+.5)*16.,(j+.5)*16.
    current = measured.sample(field)
    high, ridges, weight = sandstone(x,z,current,design(x,z,path),base)
    height = np.rint(high).astype('>u2')
    spur = np.rint(ref+(ridges-ref)*weight).astype("i1")
    if not np.all((0. <= high) & (high <= 697.)):
        raise ValueError("Invalid elevation bounds")
    print("New / old uplift, dm",np.percentile(height, (10,50,90,99,100)),
          np.percentile(base, (10,50,90,99,100)))
    return zlib.compress(height.tobytes()+spur.tobytes(),9)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--fetch", action="store_true")
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    buf = bake(measured.source(args.cache, args.fetch))
    if args.verify:
        if zlib.decompress(buf) != zlib.decompress(DEST.read_bytes()):
            raise ValueError("Rebuild range-highlands.bin")
    else:
        DEST.write_bytes(buf)
