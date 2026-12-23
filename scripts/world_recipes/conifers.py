"""An open, wind-sculpted conifer. Reuse the same main limbs at all distances."""
from math import cos, sin, tau
from random import Random

from . import nature
from .geometry import quad, shade


# Spruces in sheltered stands carry long skirts of drooping sprays.
# An older pine has an open lower bole, with most of its weight to leeward.
FIR = (
    (.132, .36, 4, .094), (.208, .45, 6, .128), (.319, .50, 7, .116),
    (.395, .475, 6, .092), (.488, .435, 7, .096), (.574, .39, 5, .078),
    (.653, .335, 6, .075), (.736, .243, 5, .056), (.822, .186, 5, .039),
    (.898, .113, 4, .011), (.947, .069, 3, -.012),
)
VETERAN = (
    (.189, .25, 2, .024), (.327, .22, 3, .04), (.383, .355, 4, .015),
    (.482, .391, 4, .029), (.568, .51, 6, -.026), (.619, .44, 4, -.032),
    (.72, .39, 5, -.029), (.799, .348, 5, -.035), (.84, .27, 4, -.045),
    (.895, .188, 3, -.039), (.927, .16, 3, -.038), (.956, .12, 3, -.024),
)


def pine(lod, form=0):
    if lod not in (0, 1, 2) or form not in (0, 1, 2):
        raise ValueError("Unknown conifer or LOD")
    # A few broken limbs under the crown, heavy lower boughs, an asymmetric
    # gap on the lee side, short ascending tips. Coordinates are owner-local.
    whorls = (
        (.156, .26, 3, .044), (.264, .41, 5, .067),
        (.355, .49, 7, .082), (.427, .45, 6, .052),
        (.526, .46, 7, .052), (.590, .36, 5, .041),
        (.665, .395, 6, .031), (.747, .31, 6, .022),
        (.805, .235, 5, .012), (.873, .207, 5, -.008),
        (.922, .123, 4, -.015), (.964, .076, 3, -.012),
    )
    whorls = (whorls, FIR, VETERAN)[form]
    out = []
    for tier, (height, radius, count, dip) in enumerate(whorls):
        for i in range(count):
            # Local seeds keep branch directions consistent across LODs.
            rng = Random(4003 + 5791*form + tier*371 + i)
            angle = 2.4*tier + tau*(i + rng.uniform(-.14, .14))/count
            exposure = cos(angle - .4 + tier*.21)
            if (form == 0 and tier in (2, 3, 5, 6) and exposure < -.75) or (
                    form == 2 and 1 < tier < 9 and exposure < -.61):
                continue
            if lod == 2 and (tier in (0, 3, 5, 8, 11) or i%2 == 1):
                continue
            y = height + rng.uniform(-.021, .021)
            reach = radius * rng.uniform(.72, 1.18) * (1. + (.11, .066, .21)[form]*exposure)
            drop = dip * rng.uniform(.32, 1.25)
            roll = rng.uniform(-.21, .21)
            dry = (tier < (1, 0, 3)[form] or (tier < 5 and i%5 == 0 and form != 1))
            cell = 3 if dry else int(form == 1)
            tint = (0xE3F0F6, 0xCEDFD7, 0xFFE6BB)[form]
            colour = shade(tint, rng.uniform(.76, 1.) * (.72 + height*.35))
            nature._branch(out, cell, y, reach, drop, angle, (3, 2, 1)[lod], colour, roll)
            if dry or lod == 2:
                continue
            # Forked secondary side shoots, crossing the main spray in space
            # so the branches retain volume when seen from near the ground.
            for j in range((3, 1)[lod]):
                t = (.52, .33, .71)[j]
                side = (1 if (tier+i+j)%2 else -1)
                root = (t-.035)*reach
                off = .13*reach*t*t*sin(3*angle + y)
                x = root*cos(angle) - off*sin(angle)
                z = root*sin(angle) + off*cos(angle)
                b = y + .115*reach*sin(t*tau/2) - drop*t**1.55
                length = reach*rng.uniform(.36, .55)*(1.13-.45*t)
                a = angle + side*rng.uniform(.45, 1.34)
                da, dz = cos(a), sin(a)
                w = length * (.5 if lod == 0 else .7)
                bank = side*rng.uniform(.22, .39)
                slope = (-.17, -.41, -.07)[form] + .39*y + rng.uniform(-.21, .19)
                def point(u, v):
                    d = (u-.5)*2*w
                    r = length*v
                    return (x + da*r - dz*d, b + d*bank + r*slope, z + dz*r + da*d)
                corners = ((0,0), (1,0), (1,1), (0,1))
                # A consistently coloured flush along each limb. Let short
                # twigs turn up on old growth, and hang down on spruces.
                uv = cell if (i+tier+j) % 7 else 1-cell
                base, tip = shade(colour,.65), shade(colour,1.08)
                quad(out, *(point(*q) for q in corners), colour,
                     uvs=[nature._uv(uv,*q) for q in corners], colors=(base,base,tip,tip))
    # A narrow, upright leader. Its lateral tips leave gaps around the trunk.
    for i in range(3):
        nature._tuft(out, i*tau/6, 0, (.051, .043, .063)[form], .924,
                     (.122, .131, .088)[form]-.012*i, .017, int(form == 1), 0xDDE6CE)
    bounds = nature.PINE_BOUNDS[lod]
    if form:
        # Keep X=Z=0 anchored while changing the crown-to-bole ratio.
        x, y, z = bounds
        size = (.91, .97)[form-1]
        bounds = (tuple(size*v for v in x), ((.035, .224)[form-1], y[1]), tuple(size*v for v in z))
    return nature._crown(out, bounds, (.266, .326, .47)[form], .56)
