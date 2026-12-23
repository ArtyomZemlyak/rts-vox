"""Lower sandstone tongues and dry washes at the two deployments, in dm.

The bases use a common profile after half a turn. A continuous level
platform remains under the buildings, forces, main routes and turnouts.
The cliffs stop short of the growing forest, which has its own supports.
"""
from math import cos, sin

if __package__:
    from .range_cliffs import Patch, smooth
else:
    from range_cliffs import Patch, smooth

# Centre (x, z), strike (radians), half length, half width, local elevation. The small shelves
# on the inside of a bend face the valley, giving way to two fans of gravel.
BEDS = (
    (286, 559,  .29, 428, 214, 75),
    (384, 736,  .22, 267, 100, 33),
    (555, 316, 1.23, 356, 158, 53),
    (808, 352, 1.37, 238, 120, 35),
    (337, 1491, -.28, 305, 146, 44),
    (365, 1747, -.31, 214, 135, 21),
    (1685, 355, 1.75, 384, 134, 61),
    (1420, 393, 2.16, 233, 110, 31),
    (1832, 277, 1.95, 270, 133, 34),
)
STRATA = tuple((x,z,cos(angle),sin(angle),u,v,height)
               for x,z,angle,u,v,height in BEDS)
ORIGIN, PITCH, COUNT = 104, 8, 249
END = ORIGIN + (COUNT - 1) * PITCH
# One full interval clear of the half-open, level deployment rectangles.
PLATFORM = 536


def bed(x, z):
    # The unmodified platform starts before any built or drivable area.
    outer = min(x - ORIGIN, z - ORIGIN, END - x, END - z)
    width = max(PLATFORM - x, PLATFORM - z)
    if outer <= 0 or width <= 0:
        return 0
    cover = smooth(outer/128.)*smooth(width/136.)
    fold = sin(.029*x+.016*z) + .55*cos(.047*z-.021*x)
    grain = sin(.055*x-.077*z) * cos(.104*x+.072*z)
    u = x + 9.*fold + 4.5*cos(z*.062+x*.043)
    v = z + 10.*sin(x*.061) + 6.*cos(x*.037-z*.019)
    high = 0.
    for cx, cz, c, s, along, across, h in STRATA:
        a, b = u-cx, v-cz
        strike, dip = (b*c+a*s)/along, (a*c-b*s)/across
        reach = 1.-max(abs(strike), abs(dip), abs(strike+.72*dip)*.78,
                       abs(dip-.56*strike)*.86)
        if reach < -.37:
            continue
        base = .29*smooth((reach+.37)/.72)
        lip = .42*smooth((reach-.14+.024*grain)/.107)
        core = .29*smooth((reach-.43+.059*fold)/.096)
        high = max(high, (base+lip+core)*h*(1.+.094*dip-.036*strike))
    # Detach thin teeth along the main joint family above the mobile toe.
    joint = abs(sin(x*.041+z*.014+.52*sin(.041*z)))
    chip = (1.-smooth(joint/.24))*smooth((high-15.)/32.)
    wall = high*(1.-.31*chip)+smooth(high/25.)*(2.1*fold+2.2*grain)

    # Dry stream splits around the first outcrop and cuts two lower shelves.
    a = z - (366.+103.*sin(x/158.)+24.*cos(x/63.)+9.*fold)
    b = x - (364.+78.*cos(z/180.)+32.*sin(z/88.)-11.*fold)
    run = min(abs(a),abs(b))
    wash = 1.-smooth(run/76.)
    gully = (1.-smooth(run/24.))*(1.-smooth(high/38.))
    bench = 3.8*sin(x/48.+z/85.)+2.6*cos(z/43.-x/27.)+.75*grain
    ridge = wall + bench*(1.-smooth(high/31.))
    return round(cover*(ridge*(1.-.56*wash) - 8.*wash - 2.*gully))


def patches(side):
    axis = range(ORIGIN, END + 1, PITCH)
    values = [bed(x, z) for z in axis for x in axis]
    opposite = side - END
    return (Patch.from_samples((ORIGIN, ORIGIN), PITCH, (COUNT, COUNT), values),
            Patch.from_samples((opposite, opposite), PITCH, (COUNT, COUNT), values[::-1]))
