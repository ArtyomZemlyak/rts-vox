"""Bake Полигон v2 and its external world kit with the Python standard library.

python -B scripts/proving_ground.py --verify
blast --scene out/proving-ground-v2/solo.ron --world-kit out/proving-ground-v2/manifest.json --zone 1
blast --scene data/range-proving-ground-v2.ron --world-kit out/proving-ground-v2/manifest.json --start-battle --ai-vs-ai
"""
import argparse
from hashlib import sha256
import json
from math import cos, hypot, isqrt, sin
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import zlib

if __package__:
    from . import world_kit as kit, range_cliffs as cliffs, range_foreland as foreland, range_headland as headland
else:
    import world_kit as kit
    import range_cliffs as cliffs
    import range_foreland as foreland
    import range_headland as headland


SLUG = "proving-ground-v2"
DATA = kit.ROOT / "data"
HOME = DATA / "asset-studio/world"
MAP = DATA / f"range-{SLUG}.ron"
EROSION = HOME / "range-erosion.bin"
MASSIF = HOME / "range-massif.bin"
HIGHLANDS = HOME / "range-highlands.bin"
RECIPE = HOME / f"{SLUG}-kit.json"
BINDINGS = HOME / f"{SLUG}.bin"
OUTPUT = kit.ROOT / "out" / SLUG
GROUND, SIDE, CELL = 272, 10000, 16

# Heights relative to the waterline, at 1.6 m sample spacing. The shallow
# eastern tongue separates the two lobes. Keep the whole wet contour inside
# one seed box, including after the engine rounds the bilinear surface.
POND_X, POND_Z, WATERLINE = 4968, 3800, -5
POND_BED = (
    (4,  4,   4,   4,   4,  4, 4),
    (4,  2,  -1,  -2,   1,  3, 4),
    (3, -3,  -9, -13,  -9, -4, 4),
    (3, -5, -18, -24, -10,  1, 4),
    (3, -6, -20, -27, -11,  4, 4),
    (4, -3, -14, -24, -17, -4, 3),
    (4,  1,  -6, -13, -12, -6, 3),
    (4,  4,   1,  -2,  -3, -1, 3),
    (4,  4,   4,   4,   4,  4, 4),
)

# Small overlapping rock mounds, independent of the architectural owners.
# Centre offsets, horizontal radii and crest above grade, in 100 mm units.
SHORE_ROCKS = (
    (-52,-24, 10,14,7), (-47,-37, 7,8,4), (-56,-14, 6,5,3),
    (38,-5, 7,9,5), (44,2, 6,7,3),
    (-26,56, 12,9,8), (-37,49, 7,6,3), (48,38, 6,8,4),
)

# Backstop outcrops in dm. Crest X/Z, widths on either side of the
# fracture, horizontal drift towards the toe, and uplift above the bank.
RIDGE_SPURS = (
    (5240,4504, 124,72, -56,48),
    (5512,4616,  74,98,  64,102),
    (5784,4520,  62,62, -32,29),
    (5960,4600,  80,115, 72,135),
)

# Gullies descend diagonally from saddles between the surviving rock ribs.
# Head X/Z, drift to the toe, half-width and incision depth in dm.
GULLIES = (
    (5136,4540, -68,46,22), (5408,4624, -62,58,43),
    (5628,4592,  76,60,55), (5880,4576, -32,39,32),
    (6096,4632, 104,86,44), (6336,4496, -56,62,29),
)

BERMS = ((5304,45,4280), (5480,28,4100), (5640,32,4180), (5816,49,4300))

# Road centre lines are graded by the engine. A broad central advance,
# two flanking routes and a return loop through the acceleration straight.
VALLEY_ROAD = (56, [(2900,6160), (3270,5740), (3540,5340), (3860,4960), (4430,4430)])
ROADS = (
    (96, [(1480,1480), (3040,3040), (4600,4600), (5700,5700), (8520,8520)]),
    (80, [(2040,1680), (2860,1900), (3720,2490), (4490,2970), (4860,3160),
          (5130,3230), (5460,3240), (6190,3240), (6510,3280), (6780,3420),
          (6970,3640), (7080,3940), (7120,4500), (7290,5560), (7560,6770), (8420,8290)]),
    (80, [(1680,2040), (1930,3120), (2420,4080), (2670,5020), (2900,6160),
          (3220,6630), (3760,6890), (4680,6930), (5780,7180), (6830,7650), (8290,8420)]),
    (64, [(3690,3690), (4040,3400), (4480,3230), (4860,3160)]),
    (64, [(6150,6150), (5690,6480), (5200,6700), (4680,6930)]),
    (56, [(5460,3240), (5540,3340), (5560,3460), (5560,3520)]),
    (56, [(6140,3240), (6090,3350), (6080,3520), (6080,3660)]),
    (64, [(7120,4500), (6990,4820), (6740,5100), (6390,5320),
          (5850,5460), (5650,5650)]),
    VALLEY_ROAD,
)

# Feathered ellipses leave gaps for the tank route and both deployment squares.
# Share one density grid for the west slope and the northern catchment.
# WEST_LIMIT preserves the original, smaller ellipse on the west.
WEST_LIMIT = 5370
WEST_WOOD = (1350,6000,WEST_LIMIT,9590,70)
NORTH_WOOD = (600,5800,7600,9800,70)
WOODS = (
    (320,2490,2660,6440,78), NORTH_WOOD,
    (2650,160,5300,2190,76), (5360,540,9290,2720,81),
    (7670,3040,9730,7450,71),
    # Quarry. The basin itself is open to the sky. Pines follow the
    # terraces on the west wall, the broken rim and an isolated south spur.
    (2070,3470,3440,5470,99), (2470,4200,4560,5390,99),
    (2890,3610,3560,4210,99), (3450,4180,4130,4970,94),
    # Slopes of the range. Leave gaps down the faces of the buttresses.
    (6060,3890,7190,5450,96), (3780,3140,4910,4010,93),
    (4750,3850,5370,4700,96), (3450,4470,6910,6760,91),
    (5300,4310,6250,4880,96), (6210,3290,6830,4090,93),
    (5490,2850,6200,3230,83),
)


smooth = cliffs.smooth


# Fault blocks behind the firing range. The road and base grading masks
# still take precedence. Each block has a distinct strike and erosion fan.
OUTCROPS = (
    (6970, 5050, 1000, 740, 466, .38),
    (6350, 4940, 520, 670, 315, -.29),
    (8070, 4870, 860, 1140, 342, .62),
    (4390, 4930, 820, 560, 353, -.55),
    (3710, 4120, 590, 990, 272, .14),
    (5250, 5930, 1080, 660, 342, .57),
)


def fault_blocks(x, z):
    if not (2700 < x < 9300 and 2800 < z < 6900):
        return 0
    peak = 0
    for cx, cz, width, length, lift, strike in OUTCROPS:
        dx, dz = x - cx, z - cz
        u = (dx + strike*dz) / width
        v = (dz - strike*dx) / length
        if abs(u) >= 1 or abs(v) >= 1:
            continue
        crest = .084*sin(4*u+strike) + .045*sin(11*u + .8)
        flank = abs(v - crest) * (1.19 if v < crest else .95)
        # Eroded fault blocks retain broad asymmetric shoulders. High
        # frequency cuts start beneath the cap and widen into the fan.
        fold = u + .18*v + .027*sin(v*15+u*7)
        cracks = abs(sin(fold*13.4 + .44*sin(30*u)))
        joint = abs(sin(49*u - 9*v + cos(16*v)))
        boundary = max(abs(u+.09*v), flank) + .24*min(abs(u),flank)
        bench = smooth((1-boundary)/.85)
        crown = smooth((.81-boundary-.072*cracks)/.27)
        skirt = smooth((1-max(abs(u),abs(v)))*4)
        gullies = smooth((.44-cracks)/.40) * smooth(flank*4)
        plate = (.78*bench+.22*crown)*(1.05-.12*cracks-.042*joint-.17*gullies-.11*u)
        peak = max(peak, lift * skirt * plate)
    return peak


def terrace(h, reference, thickness, strength):
    """Project a weathered slope onto harder beds with a tilted datum."""
    t = ((h-reference) % thickness) / thickness
    sill = .18*t + .82*smooth((t-.36)/.27)
    return h + strength*(sill-t)*thickness


def rock_scarp(x, z, grain):
    """Stepped sedimentary escarpment behind the firing lanes, in dm."""
    # The long wall is a series of benches set back from the target line.
    # Its axes are skewed relative to the shooting lanes. The stone cap
    # continues between ribs, so the four high points are not four cones.
    strike = x - .24*(z-4460)
    joint = abs(sin(strike/66 + .53*sin(z/48) + .27*sin(x/31)))
    split = abs(sin((x+.62*z)/29 + .48*cos(strike/72)))
    face = 4320 + 29*sin(x/113) + 22*cos(x/57) + 19*sin(strike/41) + grain*9
    front = z-face
    footing = smooth((z-4298)/81)
    width = smooth((x-4780)/543) * smooth((6720-x)/610)
    reverse = smooth((5150-z)/(415+50*cos(x/145)))
    cap = 168 + 21*sin(x/131) + 13*cos(x/68) + 7*grain
    cut = 32*smooth((.44-joint)/.44)+11*(1-split)
    bank = .17*smooth((front+42)/198)
    bank += .32*smooth((front-21-cut)/28) + .28*smooth((front-89-.68*cut)/24)
    bank += .23*smooth((front-173+40*grain-cut)/48)
    ridge = (cap - .65*cut) * bank * width * reverse
    # Each spur is bounded by two near-vertical joint families and by
    # a shallow bedding plane. Their offsets are in dm in a skew frame.
    # The crests have distinct width, lean and inclination. The fractured
    # cap is allowed to retreat independently of the two lower shelves.
    for index, (cx, cz, left, right, drift, lift) in enumerate(RIDGE_SPURS):
        dz = z-cz
        reach = cz-4310 if dz < 0 else 218 + right*.8
        dx = x-cx + drift*dz/reach
        span = left if dx < 0 else right
        if abs(dx)>span+110 or abs(dz)>reach:
            continue
        along = (.26, -.18, .38, -.35)[index]
        across = (-.11, .26, -.16, .21)[index]
        # Three oblique cuts bound the silhouette. Short fractures turn
        # across the bedding rather than producing a repeated radial crown.
        v = dz - across*dx
        u = dx + along*dz
        top = 170 + lift
        dent = smooth((.29-joint)/.28)*smooth(abs(x-cx)/43)
        lip = max(abs(u)-.73*span, -v-(.32+.065*index)*reach,
                  v-.54*reach, abs(.79*dx-.60*dz)-span*.81)
        lip += 18*dent + 4*grain + 3*split
        steep = smooth((20-lip)/24)
        second = smooth((57-lip-11*grain)/21)
        bed = smooth((92-lip+14*grain)/47)
        base = (top-46)*(steep*.32 + second*.32 + bed*.36)
        # A split cap with a broad face and tilted top, near-vertical
        # on one side and gradually disintegrating toward the reverse.
        nib = (1.,-1.,-1.,1.)[index]
        tip = max(abs(u+5*nib)-.38*span, -.23*reach-v, v-.34*reach,
                  abs(.72*dx+.39*dz)-36)
        cap = smooth((9-tip-7*dent-4*grain)/15)
        block = base + (top-base)*cap*steep
        # Wind-cut slots expose the next resistant bed on both flanks.
        cut_x = abs(dx -.41*dz - (.57*right if nib>0 else -.54*left))
        slot = smooth((21-cut_x)/16)*smooth(abs(dx)/35)
        top_bias = .11*abs(dx) + .064*abs(dz) + .037*dx*nib
        broken = (9*split+17*dent+4*grain)*smooth((abs(dx)+abs(dz))/49)
        block -= min(block, (top_bias + broken + 39*slot) * (.41+.59*second))
        toe = smooth((span+111-abs(dx))/51) * smooth((reach-abs(dz))/(reach*.33))
        ridge = max(ridge, block*toe)
    return ridge*footing


# A flooded cut in the western sandstone. The drainage channel and the
# abandoned haul road meet on the low eastern side. All dimensions in dm.
LAKE_X, LAKE_Z, LAKE_Y = 3448, 4328, 313


def quarry(x, z, ground, material):
    a, b = x-LAKE_X, z-LAKE_Z
    edge = smooth((x-2480)/345)*smooth((4080-x)/402)
    edge *= smooth((z-3490)/392)*smooth((5140-z)/494)
    edge *= smooth((z-x-130)/215)
    if edge < 1e-6:
        return ground, material
    small = sin(.066*x+.032*z) * cos(.043*z-.007*x)
    fold = 22*sin(x/66+z/124) + 10*sin(z/48-.027*x) + 6*small
    chute = 26*sin(z/125-x/180)+14*cos(z/74+x/80) + 7*cos(x/24)
    # The north face is stepped by extraction. The surviving west side
    # curves south into a series of shorter outcrops and drainage cuts.
    north = b - 196 - .00068*a*a + .24*a + fold
    west = -a - 244 - .00062*b*b - .29*b + chute
    spur = 137 - hypot(.86*(a+214),1.25*(b+349))+.46*fold
    bench = max(north, west, spur)
    relief = 48 + 4*sin(x/125+z/92) + 3*cos(x/52+.004*z) + 1.65*small
    relief += 22*smooth((bench+118)/171)
    fissure = smooth((.38-abs(sin((x+.42*z+fold*.39)/54)))/.4)
    crest = .76+.06*cos(.009*x-.004*z)+.05*sin(.018*z+.012*x)
    for level, lift, width in ((0,51,23), (93,58,21), (158,64,28), (285,69,39)):
        run = bench - level + .37*fold*sin(level+1) - 25*fissure
        relief += lift*smooth(run/width)*crest
    relief += smooth(bench/62)*(5*small+.32*fold+.22*chute)
    # One surviving buttress cuts across the excavation. A collapsed
    # return wall forms the narrow saddle behind it.
    notch = abs(b+135+.48*a+fold*.54)
    relief -= 62*smooth((71-notch)/52)*smooth((-a-240)/92)
    # A joint set breaks the long upper rib into dipping blocks. The
    # stepped tip also exposes the lower, softer unit below the cap.
    joint = abs(a + 269 - .72*b + 4*small)
    joint_cut = smooth((29-joint)/23)*smooth((b+104)/71)
    finger = min(-a-182+.23*b + 7*small, 87-abs(b+110+.36*a+chute*.31))
    toe = 33*smooth((finger+3)/18) + 10*smooth((finger-15)/13)
    crown = 39*smooth((finger-46+13*sin(.051*a-.073*b))/14)
    if finger > 0:
        relief = max(relief, 54 + toe + (1.-.86*joint_cut)*crown + 4.7*small)
        relief -= 17*joint_cut*smooth(finger/34)
        # Retreat the fractured lip into a bench. Leave a talus apron
        # across the gully instead of a one-sample horn.
        tip = smooth(1-hypot((a+245)/47,(b+28)/53))
        relief -= 38*tip
        rubble = smooth(1-hypot((a+216)/64,(b-35)/58))
        relief = max(relief, 62 + 20*rubble)
    # A second fault steps the cut on the far side of the water.
    fracture = smooth((152-abs(a-12))/58)*smooth((b-135)/30)*smooth((320-b)/60)
    if fracture:
        run = b - 192 + .31*a + 16*sin(.053*a) + 11*small
        relief += fracture*(22*smooth(run/14) - 13*smooth((run-30)/25)
                            - 17*smooth(1-abs(a-33-.23*run)/34) + 4*small)
    tilt = 70-.029*b+.032*a+3.1*small
    relief = terrace(relief,tilt,48.,.86*smooth((relief-63)/45))
    # A spoil tip and two fans of pebbles soften the toe of the old quarry.
    relief += 43*smooth(1-hypot((a-233)/133,(b-161)/168))
    relief += 16*smooth(1-hypot((a+162)/112,(b+102)/151))
    if bench > -11 + 12*small or finger > -8 or (fracture and relief > 65):
        material = 6
    elif bench < -55:
        material = 7 if small+.6*sin(.011*x-.018*z) > .27 else 0
    else:
        material = 10
    # Low ground follows the spillway from the bay to a chain of puddles.
    drain = b + .53*a + 18*sin(a/37)
    marsh = smooth((88-abs(drain))/65)*smooth(a/128)*smooth((382-a)/110)
    relief += (44+small-relief)*marsh
    # The notches in the rim produce small bays. Maintain a dry lip, even
    # after integer bilinear resampling, to keep water in a closed basin.
    u = a + 12*sin(b/42)+.21*b
    r = hypot(u/129, b/83) + .073*sin(a/26+b/17) + .052*cos(.08*a-.04*b)
    # Two spits with a quiet backwater between them, gravel islands and
    # a rough-edged outflow. Keep the deeper pocket well inside the shelf.
    r += .62*smooth(1-hypot((a-52+.41*b)/48,(b+63)/61))
    r += .53*smooth(1-hypot((a+59+.29*b)/43,(b-70)/50))
    r += .33*smooth(1-hypot((a+118)/56,(b+37)/38))
    r -= .33*smooth(1-hypot((a-77)/54,(b-54)/34))
    r -= .23*smooth(1-hypot((a+69)/43,(b+62)/37))
    r += .072*sin(.14*b+.051*a)*cos(.15*a-.039*b)
    if r < 1.79:
        shelf = LAKE_Y-GROUND + (r-.98)*8.4
        bed = max(-9., min(-1., -9.6+10.4*r+.54*small))
        shore = LAKE_Y-GROUND+bed if r<.98 else shelf
        relief = shore + (relief-shore)*smooth((r-1.11)/.68)
        if r < 1.27+.11*small:
            material = 10
    return ground + (relief-ground)*edge, material


def spillway(x, z, h, mat):
    """A shallow oxbow and two rain pools on the low side of the lake."""
    a, b = x-3664, z-4224
    if abs(a)>92 or not -132<=b<=76:
        return h, mat
    edge = 2.7*sin(x/9+z/19)-2.5*cos(z/14-x/29)
    r = hypot((a+.61*b+.006*b*b+edge)/29,b/40)
    r = min(r, hypot((a-29+.35*b)/19,(b+2)/26)+.25)
    r += .47*smooth(1-hypot((a-15)/16,(b-18)/20))
    for cx, cz, width, length in ((3720,4160,23,19),(3688,4118,25,19)):
        r = min(r,hypot((x-cx-.67*(z-cz)+edge)/width, (z-cz)/length))
    if r<1.78:
        clay = LAKE_Y-1 + max(-2, (r-.98)*3.9)
        h = round(clay + (h-clay)*smooth((r-1.10)/.68))
        if r < 1.22:
            mat = 10
    return h,mat


def sample(x, z):
    # Crossed wavelengths break up the skyline. Fade to exact level at
    # both bases, across the firing compound, and along the main axis.
    folds = sin(x / 516 + cos(z / 733)) + cos(z / 367 - x / 815)
    grain = sin(x / 83 + z / 127) * cos(z / 62) + .4 * sin(x / 33 - z / 51)
    edge = smooth((abs(x-z) - 420) / 2700)
    base = min(max(x,z), max(SIDE-x,SIDE-z))
    yard = max(abs(x-5700)-646, abs(z-3700)-580)
    relief = (40 + 64 * edge + 120 * edge**2) * (1.2 + .48*folds + .09*grain)
    rise = relief * smooth((base-2570)/590) * smooth(yard/490) * smooth((abs(x-z)-240)/540)
    uplift = fault_blocks(x, z)
    if uplift:
        margin = smooth((yard-44)/235) * smooth((abs(x-z)-250)/450)
        margin *= smooth((hypot(x-3380,z-5540)-680)/320)
        rise = max(rise, uplift * margin)
    mat = 6 if rise > 275 + 55*grain else 0

    # Range fan. A scalloped rock face behind an earthen catch bank,
    # with four tapered berms isolating the three different target distances.
    if 4800 < x < 6730 and 3380 < z < 5160:
        crown = rock_scarp(x, z, grain)
        debris = 0.
        for cx, cz, drift, width, depth in GULLIES:
            t = (cz-z) / (cz-4290)
            if 0 < t < 1:
                dx = x - cx - drift*t - 9*sin(7*t)
                channel = smooth(1-abs(dx)/(width*(.37 + .88*t)))
                crown -= 1.52 * depth * channel * smooth(t/.24) * smooth((1-t)/.48)
                # The apron spreads beyond the cut, biased to its outside bank.
                fan = smooth(1-abs(dx-.31*drift)/(width*(.31+1.57*t)))
                debris += .72 * depth * fan * smooth((t-.29)/.42) * smooth((1-t)/.27)
        beds = 89 - .025*(x-5490) - .046*(z-4370) + 4*grain
        tip = max(smooth(1-hypot(x-cx,z-cz)/84) for cx,cz,*_ in RIDGE_SPURS)
        crown = terrace(crown,beds,51,.90*smooth((crown-16)/65)*(1-tip)) + debris
        # A low tongue of sediment under the lone willow at the mouth.
        crown += 5*smooth(1.-hypot((x-5656)/73,(z-4328)/29))
        if crown > 0:
            rise = max(rise, crown)
            if crown > 89 + 43*grain + .9*debris:
                mat = 6
            elif debris > 6 + 3*grain:
                mat = 8
        for axis, height, end in BERMS:
            if abs(x-axis) >= 64 or not 3690 < z < end+90:
                continue
            phase = axis / 53
            lean = 6*sin(z/72+phase) + 2*cos(z/31-phase)
            dx = x - axis - lean
            shoulder = 54 + (1 if dx < 0 else -1) * (4*sin(z/48+phase)+lean)
            # A broad, nearly straight batter keeps the shoulder out of
            # the steep rock blend. Round off only the crest and toe.
            cap = 8 if height < 35 else 0
            batter = min(1., max(0., (shoulder-abs(dx))/(shoulder-cap)))
            cross = .76*batter + .24*smooth(batter)
            nick = smooth((cos(z/29+phase) + .43*sin(z/17-phase) - .56)/.79)
            profile = (1 + .058*sin(z/62-phase) - .14*nick)
            lift = height * profile * cross * smooth((z-3690)/145) * smooth((end+90-z)/135)
            rise += lift
            if lift > 1:
                mat = 7
        if 3690 < z < 4250 and min(abs(x-c) for c in (5400,5560,5720)) < 20 + 6*grain:
            mat = 8

    # Keep the winding swale above the waterline on both sides of the pond.
    if 4500 < x < 5160 and 3170 < z < 4250:
        channel = 4976 + 75*sin((z-3800)/155)
        cut = smooth((105-abs(x-channel))/95) * smooth((z-3220)/400) * smooth((4230-z)/360)
        dx, dz = x-POND_X, z-POND_Z
        shore = hypot(dx - 12*sin(dz/37), dz*.78)
        bank = max(cut, smooth((166-shore)/92))
        rise = rise*(1-bank) - 2*bank
        # Restrict silt to the actual shoreline and broken deposits along
        # the swale. Leave turf between them instead of a concentric rock ring.
        deposit = .54*sin(dx/17 + dz/29) + .37*cos(dz/13) + .31*grain
        if bank > .24:
            mat = 7
            if shore < 52 + 16*deposit or (cut > .84 and deposit > .62):
                mat = 10
            elif bank > .54 and deposit < -.72:
                mat = 6
        if abs(dx) <= 3*CELL and abs(dz) <= 4*CELL:
            bed = POND_BED[4 + dz//CELL][3 + dx//CELL]
            rise = WATERLINE + bed
            # Only the wet shelf needs a continuous mineral rim. Let the
            # surrounding bank reach into dry corners of the bed stencil.
            if bed <= 1 or (dx > 0 and bed == 3):
                mat = 6 if bed <= -17 else 10
    if 2480 < x < 4080 and 3490 < z < 5140:
        rise, mat = cliffs.quarry_cut(x, z, *quarry(x, z, rise, mat))
    # Sandstone exposed in the road cut across from the quarry. The
    # saddle routes runoff between two sills, leaving flanking fans.
    if 3660<x<4680 and 2930<z<4180 and rise>14:
        erode = 0.
        for cx, cz, width, length, angle in (
            (3876,3338,88,174,.6), (4238,3496,127,245,-.71),
            (4379,3680,88,237,-.36), (4058,3075,150,123,.37)
        ):
            dx, dz = x-cx, z-cz
            side = dx*cos(angle)+dz*sin(angle)
            run = dz*cos(angle)-dx*sin(angle)
            cut = abs(side+12*sin(run/38)+6*grain)
            fall = smooth(1-abs(run/length))
            nick = smooth((29-abs(side+15+.51*run))/18)
            erode += fall*(18*smooth((width-cut)/62)
                           + 19*smooth((width*.52-cut)/21)
                           - 23*nick + 3.7*grain)
        approach = smooth((x-3660)/95)*smooth((4680-x)/103)
        approach *= smooth((z-2930)/104)*smooth((4180-z)/95)
        approach *= smooth((rise-14)/41)*smooth((x-z-178)/127)
        rise += erode*approach
        if erode*approach>16 and rise>53:
            mat = 6
    return GROUND + round(rise), mat


def road_distances(road, margin):
    """Yield signed distances from each nearby sample to each segment's verge."""
    width, points = road
    axis = range(CELL // 2, SIDE, CELL)
    for (x,z), (u,w) in zip(points, points[1:]):
        dx, dz = u-x, w-z
        for j in range(max(0,(min(z,w)-margin)//CELL), min(len(axis),(max(z,w)+margin)//CELL)):
            for i in range(max(0,(min(x,u)-margin)//CELL), min(len(axis),(max(x,u)+margin)//CELL)):
                a, b = axis[i]-x, axis[j]-z
                t = min(1., max(0., (a*dx+b*dz)/(dx*dx+dz*dz)))
                yield i, j, hypot(a-t*dx, b-t*dz) - width/2


def erosion_payload():
    raw = zlib.decompress(EROSION.read_bytes())
    if len(raw) != 32+4*(SIDE//CELL)**2+headland.RECORD:
        raise ValueError("Surface record changed. Rebuild with scripts/range_survey.py --erode")
    return raw


def erosion_fields(packed):
    """Erosion, wear and the seasonal soil atlas, with no numerical runtime."""
    raw = erosion_payload()
    count = (SIDE//CELL)**2
    if raw[:32] != sha256(packed).digest():
        raise ValueError("Surface changed. Rebuild with scripts/range_survey.py --erode")
    return (memoryview(raw)[32:32+count].cast("b"),
            raw[32+count:32+3*count], raw[32+3*count:32+4*count])


def erosion_for(packed):
    return erosion_fields(packed)[:2]


def graded_terrain(packed):
    data = bytes.fromhex(packed)
    residual, _, soil = erosion_fields(data)
    ground = "".join(f"{(a<<8|b)+(dh<<4):04x}"
                     for a,b,dh in zip(data[::2],data[1::2],residual,strict=True))
    return ground,soil


def hinterland(x, z, value, uplift, spur):
    """Keep authored approaches open, let the measured ridges form the skyline."""
    h, m = value
    village = max(abs(x-5600)-875, abs(z-3700)-690)
    firing = max(abs(x-5620)-835, abs(z-4400)-371)
    pit = max(abs(x-LAKE_X)-453, abs(z-LAKE_Z)-426)
    preserve = min(village, firing, pit)
    home = min(max(x,z),max(SIDE-x,SIDE-z))
    west = hypot(x-3380,z-5540)
    # Let the measured spurs advance over the talus while the gullies
    # reach further back into the massif. The play area remains intact.
    spread = .99-.00135*spur+.105*sin(x/277+z/374)
    w = smooth((home-2570)/(940*spread))*smooth((abs(x-z)-285)/(1020*spread))
    w *= smooth((preserve-10)/(552*spread))*smooth((west-685)/(533*spread))
    if not w:
        return value
    # Keep a share of the designed hills. The high ridges shed weathered
    # rock down the slope. Vegetation suitability is computed separately.
    h += round((GROUND+uplift-h)*.92*w)
    # Fluted headlands beyond the range. Follow the debris channels
    # only above the approaches, keeping the central tank route open.
    if 3230<x<6810 and 4660<z<6960 and h>GROUND+48:
        cover = smooth((x-3230)/705)*smooth((6810-x)/602)
        cover *= smooth((z-4660)/468)*smooth((6960-z)/590)
        cover *= smooth((h-GROUND-48)/94)*smooth((west-642)/244)
        fissure = abs(sin(x/51+z/129+.83*cos(z/71+x/117)))
        strata = 8*sin(x/74+z/105)+.068*(x-4710)-.044*(z-5600)
        split = smooth((.37-fissure)/.37)
        y = min(h-GROUND, 277+.23*max(0,h-GROUND-277))
        y += 0.41*spur-29*split+9*sin(z/47-x/39)
        h += round(cover*(terrace(y,strata,68,.93)-(h-GROUND)))
    if h>GROUND+234 and w>.4:
        m = 6
    return h,m


def weather_faces(grid):
    """Erode isolated needles and over-steepened breaks along the outer cuts.

    The DEM and the approach grade can both rise in one sample. Restrict
    the resulting rise to 6:1 across each diagonal and 4:1 along an axis.
    This only retreats exposed rock. A road, shelf or pond is never filled.
    """
    n = len(grid)
    steps = ((-1,0,64),(1,0,64),(0,-1,64),(0,1,64),
             (-1,-1,96),(1,-1,96),(-1,1,96),(1,1,96))
    # Work outwards from the few unstable points after the initial pass.
    active = ((i,j) for j in range(1,n-1) for i in range(1,n-1))
    for _ in range(12):
        cuts = {}
        for i,j in active:
            h, mat = grid[j][i]
            if h <= GROUND+69 or (293 < i < 422 and 206 < j < 309):
                continue
            ceiling = min(grid[j+v][i+u][0]+d for u,v,d in steps)
            if h>ceiling:
                cuts[i,j] = max(GROUND+69,ceiling), mat
        if not cuts:
            break
        for (i,j), value in cuts.items():
            grid[j][i] = value
        active = {(i+u,j+v) for i,j in cuts for u,v,_ in steps
                  if 0<i+u<n-1 and 0<j+v<n-1}


def settle_verge(grid, cuts):
    """Fair the fill between the locked roadbed and the scanned outcrop.

    The old survey tapers out over a much higher ridge than the new
    wash. Blending their *ungraded* elevations leaves a narrow dam at
    the foot of the wash. Relax only that join between the two fixed
    profiles. The rim and the open road stay exactly where they are.
    """
    strip = []
    level = {}
    around = ((-1,0),(1,0),(0,-1),(0,1))
    for (i,j), d in cuts.items():
        x, z = (i+.5)*CELL, (j+.5)*CELL
        if not (96 < d < 378 and 3140 < x < 7220 and z > 6490):
            continue
        w = smooth((x-3140)/580)*smooth((7220-x)/438)
        w *= smooth((z-.29*(x-5230)-7160)/139)*smooth((378-d)/142)
        if w > 0:
            level[i,j] = float(grid[j][i][0])
            strip.append((i,j,w))
    for _ in range(38):
        following = {}
        for i,j,w in strip:
            mid = level[i,j]
            mean = .25*sum(level.get((i+a,j+b),grid[j+b][i+a][0]) for a,b in around)
            following[i,j] = mid+.84*w*(mean-mid)
        level = following
    for (i,j),h in level.items():
        grid[j][i] = round(h),grid[j][i][1]


# (x, z, half-width, height above the plain), in decimetres. The main
# channel also sets the tail of the upstream cut in range_highlands.
WEST_WASH = (
    (1960, 5360, 26, 123), (2056, 5392, 34, 107), (2144, 5450, 39, 96),
    (2200, 5443, 33, 86), (2272, 5384, 28, 78), (2336, 5352, 48, 67),
)
WEST_FORK = (
    (2188, 5858, 29, 152), (2222, 5896, 35, 136), (2296, 5940, 26, 121),
    (2368, 5928, 35, 97), (2384, 5898, 44, 89),
)


def open_west_wash(grid):
    """Continue two dry draws across the join between surveys.

    The legacy uplift is high in a narrow strip where the new shelf fades
    back to the protected lowland. Work on the graded surface and only
    remove material. Stop before the protected approach and road shoulder.
    """
    segments = [(a, b) for line in (WEST_WASH, WEST_FORK) for a, b in zip(line, line[1:])]
    for j in range(4960//CELL, 6144//CELL):
        z = j*CELL + CELL//2
        for i in range(1920//CELL, 2512//CELL):
            x = i*CELL + CELL//2
            edge = hypot(x-3380, z-5540)-1010
            if edge <= 0:
                continue
            h, m = grid[j][i]
            roof = h-GROUND
            bend = sin(x/57.+z/92.) + .57*cos(x/31.-z/58.)
            for (x0, z0, r0, y0), (x1, z1, r1, y1) in segments:
                dx, dz = x1-x0, z1-z0
                t = max(0., min(1., ((x-x0)*dx+(z-z0)*dz)/(dx*dx+dz*dz)))
                y, r = y0+(y1-y0)*t, r0+(r1-r0)*t
                d = hypot(x-x0-dx*t, z-z0-dz*t)
                k = max(0., d-r+8.*bend)
                alluvium = .17*d + .29*k
                scarp = 26.*smooth((k+6.*bend-27)/24) + 35.*smooth((k-96)/45)
                roof = min(roof, y+alluvium+scarp)
            # The remnant between the two outlets is a dipping ledge.
            a, b = x-2230, z-5660
            bedding = 153. + .06*a + .097*b + 5.*sin(a/53.+b/99.)
            joint = abs(b-62.-.72*a+18.*cos(a/44.+b/74.))
            limit = bedding + 38.*smooth((joint-27)/52)
            limit += max(0., abs(b+20)-158)*.72 + max(0., abs(a-8)-57)*.62
            trim = smooth(edge/35)*smooth((x-1930)/85)*smooth((6144-z)/84)
            cut = round((h-GROUND-min(roof, limit))*trim)
            if cut > 0:
                h -= cut
                grid[j][i] = h, 0 if m == 6 and h <= GROUND+92 else m


def heightfield(apply_erosion=True, *, source=None):
    """Preserve the historical road cut on the base survey used by erosion."""
    axis = range(CELL // 2, SIDE, CELL)
    survey = source or HIGHLANDS
    cut_bank = survey != MASSIF
    topo = zlib.decompress(survey.read_bytes())
    count = len(axis)**2
    if len(topo) != 3*count:
        raise ValueError(f"{source or HIGHLANDS} should contain 625 × 625 surveyed samples")
    ridges = memoryview(topo)[2*count:].cast("b")
    values = iter((hi<<8)+lo for hi,lo in zip(topo[:2*count:2],topo[1:2*count:2]))
    grid = [[hinterland(x,z,sample(x,z),next(values),ridges[i+j*len(axis)])
             for i,x in enumerate(axis)] for j,z in enumerate(axis)]
    # Only the closest segment cuts the hills. Applying every segment at
    # a bend used to erase entire spurs and left parallel retaining walls.
    cuts = {}
    for road in ROADS[1:3]:
        for i,j,d in road_distances(road, 1472):
            cuts[i,j] = min(d, cuts.get((i,j), 1472))
    for (i,j), d in cuts.items():
        h, m = grid[j][i]
        x, z = axis[i], axis[j]
        rise = h-GROUND
        # The range and the engineered quarry have their own faces.
        # Maintain the 8 m shoulders and the existing grade near those.
        bluff = smooth((rise-72)/146)
        bluff *= smooth((hypot(x-LAKE_X,z-LAKE_Z)-744)/278)
        # The two western routes share a narrow, traversable saddle.
        bluff *= smooth((hypot(x-3380,z-5540)-665)/336)
        bluff *= smooth((max(abs(x-5600)-875,abs(z-3880)-832)-10)/384)
        fold = ridges[i+j*len(axis)]
        tilt = sin(x/183+z/427) + .47*cos(z/95-x/289)
        span = 306 + bluff * (.97*rise+82*tilt-1.6*fold)
        t = (d-34)/max(266,span)
        if t>=1:
            continue
        shoulder = smooth(t)
        lens = smooth(t*5)*smooth((1-t)*4)*bluff
        # Two hard beds separated by a slumped slope, then talus. The
        # signed DEM residual opens gullies with lateral tributaries.
        ledges = .22*smooth((t-.12)/.12)+.37*smooth((t-.33)/.24)+.41*smooth((t-.64)/.30)
        shoulder += (ledges-shoulder)*bluff*.49
        uplift = max(0.,rise*shoulder + lens*(.33*fold + 8.5*tilt))
        uplift = terrace(uplift, .043*x-.051*z+5*tilt, 76, lens*.69)
        # On the upper bank of the switchback, the scanned outcrop
        # reaches almost to the verge. Grade only its foot. Following
        # the road all the way up would cut concentric ledges into it.
        if cut_bank and 3010 < x < 7310 and z > 6510 and d > 96:
            far_bank = smooth((x-3010)/790)*smooth((7310-x)/720)
            far_bank *= smooth((z-.29*(x-5230)-7200)/187)
            far_bank *= smooth((d-96)/136)
            width = max(216.,245.+.34*rise-1.11*fold)
            heel = smooth((d-68)/width)
            bank = rise*heel + .49*fold*heel*(1-heel)
            uplift += far_bank*(max(0.,bank)-uplift)
        h = GROUND + round(uplift)
        grid[j][i] = h, 10 if d < 28+6*sin(i+j) else (0 if d < 150 or h < 345 else m)

    if cut_bank:
        settle_verge(grid, cuts)

    # The western spur crosses a ridge almost 30 m above the road. Give
    # it a broad, varying valley beyond the engine's 8 m grading shoulder.
    # Use the nearest segment there so bends don't get cut several times.
    valley = {}
    for i, j, d in road_distances(VALLEY_ROAD, 900):
        valley[i,j] = min(d, valley.get((i,j), 900))
    for (i,j), d in valley.items():
        span = 620 + 80*sin(axis[i]/243) + 60*cos(axis[j]/319)
        if d < 80 + span:
            h, m = grid[j][i]
            bank = hypot((axis[i]-LAKE_X)/184, (axis[j]-LAKE_Z)/140)
            protection = 1-smooth((bank-1.10)/.75)
            h = GROUND + round((h-GROUND)*max(protection,smooth((d-80)/span)))
            # Only the graded alluvium buries bedrock. The quarry rim
            # used to lose its mineral layer far above the road grade.
            silt = d < 145 or h <= GROUND+52
            grid[j][i] = h, 0 if m == 6 and silt else m
    if cut_bank:
        open_west_wash(grid)
    weather_faces(grid)
    # Cut the apron after road grading. There is a dry perimeter, including
    # the bilinear footprint, separating each pool from the haul road.
    for i,x in enumerate(axis):
        if abs(x-3664) <= 92:
            for j,z in enumerate(axis):
                if 4092<=z<=4300:
                    grid[j][i] = spillway(x,z,*grid[j][i])
    packed = "".join(f"{h << 4 | m:04x}" for row in grid for h, m in row)
    if not apply_erosion:
        return packed
    return graded_terrain(packed)[0]


# Mature trees in small groups along the drainage course, at the ends of
# the service roads and behind the target emplacements. X, Z and height
# in dm. These stems and tapered crowns are real destructible material.
GROVES = (
    (4824,3626,56), (4840,3835,58), (4892,3852,52), (4926,3904,68),
    (4966,3958,61), (5006,3916,50), (5070,3888,57), (5112,3940,63),
    (5088,3756,49), (5044,3668,62), (5084,3658,61), (5116,3618,53),
    (4906,3588,65), (4980,3560,47), (5038,3518,61), (5116,3478,67),
    (5170,3432,51), (5232,3388,65), (5272,3424,47), (5310,3344,55),
    (5152,3898,55), (5222,3914,68), (5246,3968,49), (5202,4022,63),
    (5180,4122,58), (5240,4182,68), (5286,4254,49), (5336,4282,61),
    (5478,4258,53), (5522,4294,60), (5606,4298,51), (5654,4324,68),
    (5806,4292,64), (5852,4236,68), (5920,4184,55), (5976,4226,58),
    (3308,4356,49), (3290,4407,63), (3546,4435,51), (3490,4456,65),
    (3276,4246,47), (3200,4262,55), (3312,4094,55), (3366,4068,50),
    (3408,4116,59), (3664,4276,54), (3618,4248,63), (3244,4426,52),
    (6304,3530,68), (6252,3502,56), (6200,3452,49), (6188,3382,61),
    (6130,3350,53), (6018,3412,49), (5978,3464,64), (5932,3420,52),
    (5892,3354,55), (5818,3400,50), (5754,3366,59), (5660,3352,54),
    (5660,3148,55), (5582,3116,57), (5484,3110,63), (5380,3130,52),
)


def surface_y(field, x, z):
    # The published valley before the runtime cut on the last 8 m of
    # each shoulder. Use forest_y for the supporting ground of a pine.
    detail = 0
    if isinstance(field, cliffs.Surface):
        detail = field.offset(x, z)
        field = field.packed
    u, du = divmod(x - CELL//2, CELL)
    v, dv = divmod(z - CELL//2, CELL)
    def row(j):
        i = 4*(j*(SIDE//CELL)+u)
        a,b = int(field[i:i+4],16)>>4, int(field[i+4:i+8],16)>>4
        return a*(CELL-du)+b*du
    return (row(v)*(CELL-dv)+row(v+1)*dv+CELL*CELL//2)//(CELL*CELL) + detail


POND_BOX = (POND_X-44, POND_Z-55, POND_X+44, POND_Z+55)
LAKE_BOX = (3308, 4236, 3592, 4424)
BASINS = (
    (POND_BOX, GROUND+WATERLINE, (2,4,7,10,14,18,21,24,27)),
    (LAKE_BOX, LAKE_Y, tuple(range(1,10))),
    ((3632,4192,3708,4253), LAKE_Y-1, (1,2)),
    ((3701,4144,3745,4177), LAKE_Y-1, (1,2)),
    ((3664,4102,3708,4129), LAKE_Y-1, (1,2)),
)


def water_boxes(field, basin):
    """Keep dry corners out of the seed budget as the basin narrows."""
    (x,z,u,w), level, cuts = basin
    wet = [(a,b,level-surface_y(field,a,b)) for a in range(x,u) for b in range(z,w)]
    start = 0
    for end in cuts:
        # The dry perimeter belongs to the terrain, even on the first
        # layer. Budget only the smallest box containing each wet set.
        wet = [(a,b,d) for a,b,d in wet if d > start]
        xs, zs, _ = zip(*wet)
        x,z,u,w = min(xs),min(zs),max(xs)+1,max(zs)+1
        yield x,level-end,z,u,level-start,w,11
        start = end
    assert max(d for _,_,d in wet) == start


def structures(field):
    blocks, owners = [], {}

    def add(kind, material, x, y, z, u, v, w):
        if kind:
            owners.setdefault(kind, []).append(len(blocks))
        blocks.append([x, GROUND+y, z, u, GROUND+v, w, material])

    # Flush concrete pours with 100 mm joints and one painted guide per bay.
    # Individual slabs keep damage local. Leave a transverse service aisle.
    for x in (5400, 5560, 5720):
        for z in range(3460, 3688, 76):
            add("stone", 2, x-72,-5,z, x-19,0,z+75)
            add("deck", 2, x-18,-5,z, x+18,0,z+75)
            add("stone", 2, x+19,-5,z, x+72,0,z+75)
    for x in (5320,5480,5640,5800):
        add("wall_plain", 2, x-6,0,3578, x+6,23,3688)
        add("frame", 3, x-7,23,3577, x+7,26,3689)

    # Armoured faceplates over hollow casemates with a stepped concrete cap.
    for x, z in ((5400,4030), (5560,4140), (5720,4210)):
        add("wall_plain", 2, x-48,0,z, x+48,38,z+66)
        add("", 0, x-38,4,z+10, x+38,38,z+56)
        add("door", 3, x-24,4,z-5, x+24,32,z)
        add("frame", 3, x-33,32,z-7, x+33,36,z)
        add("stone", 2, x-53,38,z-6, x+53,47,z+70)
        add("stone", 2, x-45,47,z+2, x+45,51,z+62)
        for dx in (-55,47):
            add("pier", 2, x+dx,0,z-18, x+dx+8,27,z+4)

    # West observation depot, glazed lantern, roof equipment and aerial.
    add("masonry", 2, 5150,0,3690, 5250,65,3820)
    add("", 0, 5157,4,3697, 5243,62,3813)
    add("door", 3, 5178,0,3687, 5206,36,3690)
    add("zinc", 3, 5144,65,3684, 5256,71,3826)
    add("wall_plain", 2, 5166,71,3740, 5234,106,3808)
    add("frame", 3, 5156,106,3730, 5244,111,3818)
    add("window", 4, 5160,111,3734, 5240,135,3814)
    add("zinc", 3, 5152,135,3726, 5248,141,3822)
    add("rail", 3, 5170,141,3800, 5174,182,3804)
    add("frame", 3, 5160,170,3799, 5184,173,3805)

    # Staggered sheds, open south portals, standing-seam roofs and clerestories.
    for x, z, h in ((5900,3750,72), (6120,3830,58)):
        add("deck", 2, x-6,-4,z-124, x+174,0,z+154)
        add("hangar", 3, x,0,z, x+168,h,z+148)
        add("", 0, x+6,0,z+6, x+162,h,z+142)
        add("", 0, x+42,0,z, x+126,46,z+6)
        add("frame", 3, x+36,46,z-4, x+132,52,z)
        for dx in (36,126):
            add("frame", 3, x+dx,0,z-4, x+dx+6,46,z)
        add("window", 4, x+12,h-6,z-2, x+156,h-1,z)
        for i in range(3):
            add("zinc", 3, x-5+24*i,h+6*i,z-6, x+173-24*i,h+6*i+6,z+154)
    for x, z in ((5860,3570), (6180,3580), (6290,3660)):
        add("wall_plain", 2, x,0,z, x+72,25,z+10)
        add("rail", 3, x,25,z, x+72,28,z+10)

    for basin in BASINS:
        blocks.extend(list(box) for box in water_boxes(field, basin))
    for x, z, h in GROVES:
        foot = surface_y(field, x, z) - GROUND
        stem = foot + h*4//10
        radius = h*27//100
        add("pine", 5, x-2,foot,z-2, x+2,stem,z+2)
        for low, high, r in ((stem,foot+h*7//10,radius),
                             (foot+h*7//10,foot+h*9//10,radius*4//5),
                             (foot+h*9//10,foot+h,radius//2)):
            add("pine", 4, x-r,low,z-r, x+r,high,z+r)
    return blocks, owners


def solo_scene(battle):
    # Battle mode parks the emitter. Drop the roster and its economy while
    # preserving the exact same physical blocks, zones and heightfield.
    prefix, marker, _ = battle.partition(b"    battle: true,")
    if not marker:
        raise ValueError("Missing battle section")
    return prefix + b"    battle: false,\n    units: [],\n)\n"


def frontline_scene(battle):
    """Keep the entire playable scene, advancing two mixed squads for visual QA."""
    header, marker, roster = battle.partition(b"    units: [")
    if not marker:
        raise ValueError("Missing range roster")
    # Stock T1 to T4 bodies on the same road, within engagement range.
    # A revision to the opening formation must be reviewed before reusing it.
    kinds = ("EclipseT1", "AegisVortexT1", "BehemothT3", "NimbusT4")
    for team, starts, targets in (
        ("true", ((1500,1900), (1600,1900), (1700,1900), (1800,2100)),
         ((3610,3580), (3640,3480), (3500,3500), (3380,3380))),
        ("false", ((8500,8100), (8400,8100), (8300,8100), (8200,7900)),
         ((3890,3905), (4050,3880), (4010,4010), (4120,4120))),
    ):
        for src, dst, kind, old in zip(starts, targets, kinds, ("Tank",)*3 + ("Strider",), strict=True):
            def unit(name, pos):
                x, z = pos
                return f"(kind: {name}, allied: {team}, at: ({x},{GROUND},{z}))".encode()
            seed = unit(old, src)
            if roster.count(seed) != 1:
                raise ValueError(f"Expected a unique opening unit {old} at {src}")
            roster = roster.replace(seed, unit(kind, dst))
    return header + marker + roster


def tree_position(cx, cz):
    """Match TreeSite::position for the scattered forest. One root per bin."""
    def mix(x):
        x = ((x ^ (x >> 16))*0x7feb352d) & 0xffffffff
        x = ((x ^ (x >> 15))*0x846ca68b) & 0xffffffff
        return x ^ (x >> 16)
    seed = (cx*73856093 ^ cz*19349663) & 0xffffffff
    return cx*28+mix(seed^0x2ccc6f21)%28, cz*28+mix(seed^0x5d23d40b)%28


# Mirror the engine's *last* 8 m of road grading at the physical root.
# The kilometre grid already contains the broader graded valley. Planting
# on that grid alone puts trees on near-vertical walls of the actual cut.
SHOULDER = 80


def road_bins():
    """Index the segments once per bake, including round ends at bends."""
    bins = {}
    for width, points in ROADS:
        half = width//2
        pad = half + SHOULDER
        for (x,z), (u,v) in zip(points, points[1:]):
            dx, dz = u-x, v-z
            length2 = dx*dx + dz*dz
            if not length2:
                continue
            entry = x, z, dx, dz, length2, half
            for j in range((min(z,v)-pad)//128, (max(z,v)+pad)//128+1):
                for i in range((min(x,u)-pad)//128, (max(x,u)+pad)//128+1):
                    bins.setdefault((i,j), []).append(entry)
    return bins


VERGES = road_bins()


def roadbed_y(x, z, natural):
    """Integer equivalent of sim-core road_ground_bin and road_grade."""
    if natural <= GROUND:
        return natural
    h = natural - GROUND
    grade = h
    for a,b,dx,dz,length2,half in VERGES.get((x//128,z//128), ()):
        u,v = x-a, z-b
        along = u*dx + v*dz
        if along <= 0:
            num, den = u*u + v*v, 1
        elif along >= length2:
            num, den = (u-dx)**2 + (v-dz)**2, 1
        else:
            num, den = (u*dz-v*dx)**2, length2
        if num <= half*half*den:
            return GROUND
        if num < (half+SHOULDER)**2*den:
            # floor(2*h*distance) suffices for exact half-up rounding.
            twice = isqrt(4*h*h*num//den)
            grade = min(grade,(twice-2*h*half+SHOULDER)//(2*SHOULDER))
    return GROUND + grade


def forest_y(field, x, z):
    return roadbed_y(x,z,surface_y(field,x,z))


def west_cell(u, v):
    """RangeForest::contains on the original western ellipse (Q10)."""
    x,z,_,end_z,_ = WEST_WOOD
    dx = abs(2*u-x-WEST_LIMIT)*1024//(WEST_LIMIT-x)
    dz = abs(2*v-z-end_z)*1024//(end_z-z)
    return dx*dx+dz*dz < 1024**2


def validate_headland_revision(before, after):
    """Prove the two allowed edits in a before/after gallery of this map.

    Restore the old layout for comparison only. The published frames always
    retain the exact hashes of their own source scenes.
    """
    import re
    packed = re.findall(rb'\bpacked: "([0-9a-f]+)"', after)
    if len(packed)!=1 or len(packed[0])!=4*(SIDE//CELL)**2:
        raise ValueError("Expected a complete proving ground heightfield")
    field = bytes.fromhex(packed[0].decode("ascii"))
    patch = headland.read(field, erosion_payload()[-headland.RECORD:])
    token = patch.ron().encode("ascii") + b", "
    if token in before or after.count(token)!=1:
        raise ValueError("Expected one new published north relief patch")
    restored = after.replace(token,b"")

    def forest(layout, rect):
        x,z,u,v,d = rect
        prefix = (f'        (min: ({x},{z}), max: ({u},{v}), density: {d}, '
                  'fade_at_edge: false, tree_height: Some((27, 65)), habitat: "').encode()
        matches = re.findall(re.escape(prefix)+rb'([0-9a-f]+)"\),\n', layout)
        width = (u+27)//28-x//28
        if len(matches)!=1 or len(matches[0])!=width*((v+27)//28-z//28):
            raise ValueError("Invalid northern forest extent or density")
        return prefix+matches[0], matches[0], width

    old, legacy, w = forest(before, WEST_WOOD)
    new, mask, n = forest(restored, NORTH_WOOD)
    if restored.replace(new, old, 1) != before:
        raise ValueError("Only the northern patch and its forest may change")
    # The outer ellipse grew. Preserve the previous multipliers at every
    # original candidate, including the zeroes which kept clearings open.
    for i, density in enumerate(mask):
        cx = NORTH_WOOD[0]//28 + i%n
        cz = NORTH_WOOD[1]//28 + i//n
        x,z = tree_position(cx,cz)
        if west_cell(x,z):
            j = (cz-WEST_WOOD[1]//28)*w + cx-WEST_WOOD[0]//28
            if density != legacy[j]:
                raise ValueError("A western forest site changed")
        elif density != ord("0") and not (5400<x<7232 and 7748<z<9560):
            raise ValueError("New trees outside the northern headland")


def woodland(field, rect, soil_atlas):
    """Test the actual candidate under the tree, not the centre of its bin.

    The same optional map field feeds the authoritative tree predicate and
    the far renderer. No visual-only trees are introduced by this mask.
    """
    outer = rect in WOODS[:5]
    x, z, end_x, end_z, _ = rect
    data = []
    for cz in range(z//28, (end_z+27)//28):
        for cx in range(x//28, (end_x+27)//28):
            u, v = tree_position(cx,cz)
            west = rect == NORTH_WOOD and u < WEST_LIMIT
            if west and not west_cell(u, v):
                data.append("0")
                continue
            coords = ((u+10,v),(u-10,v),(u,v+10),(u,v-10))
            heights = [surface_y(field,a,b) for a,b in coords]
            dx,dz = heights[0]-heights[1], heights[2]-heights[3]
            cut = [roadbed_y(a,b,h) for (a,b),h in zip(coords,heights)]
            grade = max(hypot(dx,dz),hypot(cut[0]-cut[1],cut[2]-cut[3]))/20
            if grade >= .84:
                data.append("0")
                continue
            here = forest_y(field,u,v)
            # A narrow crest can have zero central slope above an abrupt
            # drop. Check for a root plate on every shoulder of every road.
            near = [forest_y(field,u+a,v+b)-here for a,b in
                    ((11,0),(-11,0),(0,11),(0,-11),(8,8),(-8,8),(8,-8),(-8,-8))]
            soil = 1-smooth((grade-.30)/.54)
            soil *= (1.-smooth((-min(near)-6.)/6.))*(1.-smooth((max(near)-9.)/9.))
            if soil <= 0.:
                data.append("0")
                continue
            # Patches of pine, clearings on the crests and short bands
            # of growth along the contour. Break up both ellipse axes.
            k = .50 + .21*sin(u/97+v/71) + .21*cos(v/87-u/44)
            k += .20*sin(v/56+.54*cos(u/35)) + .11*cos(u/23+v/42)
            bowl = sum(forest_y(field,u+a,v+b) for a,b in
                       ((41,0),(-41,0),(0,41),(0,-41)))*.25 - here
            # Keep full patches of canopy together. Thin only at the rim
            # with a broken outer margin, as well as over exposed ridges.
            a,b,c,d,_ = WEST_WOOD if west else rect
            radial = hypot((2*u-a-c)/(c-a),(2*v-b-d)/(d-b))
            clump = .11*cos(u/114-v/156)+.12*sin(u/173+v/87)
            canopy = smooth((k+.007*bowl+clump-.20)/.33)
            canopy *= smooth((1.0-radial+clump*.34)/.29)
            if rect == NORTH_WOOD and not west:
                canopy = headland.canopy(u, v, here-GROUND, bowl, k)
            elif outer:
                # The same rainwater that leaves the grass on a low bench
                # feeds the trees above it. Preserve all painted quarry and
                # gun-range shelves, deployment corners and main sight line.
                home = min(max(u,v),max(SIDE-u,SIDE-v))
                amount = smooth((home-2670.)/590.)*smooth((abs(u-v)-563.)/741.)
                amount *= smooth((hypot(u-3380.,v-5540.)-1010.)/400.)
                if amount:
                    i, j = u//CELL, v//CELL
                    retained = soil_atlas[j*(SIDE//CELL)+i]/255.
                    growth = smooth((retained+.005*bowl-.204)/.396)
                    fade = smooth((1.02-radial+.31*(retained-.50))/.34)
                    canopy += amount*(growth*fade-canopy)
            if z>=4400 and v>5160:
                canopy *= .18+.82*smooth((here-GROUND-38)/61)
            # Highland forest needs a ledge with soil at the roots. A
            # summit can have zero central slope even above a sheer drop.
            hills = 4690 < u < 6520 and 4260 < v < 5080
            pit = 2460 < u < 4110 and 3500 < v < 5020
            if hills or pit:
                # Blend the edge of the painted area into existing stands.
                x0,z0,x1,z1 = (4690,4260,6520,5080) if hills else (2460,3500,4110,5020)
                region = smooth(min(u-x0, v-z0, x1-u, z1-v)/94.)
                initial = canopy
                bare = smooth((here-GROUND-149)/69)
                exposed = smooth((-bowl-4.)/21.)
                # Low wet benches can carry dense groves, a bare mesa
                # with a thin cap carries only the occasional older pine.
                soil *= 1.-bare*(.32+.68*exposed)
                if hills:
                    soil *= 1.-smooth((here-GROUND-202)/33)*(1.-smooth((bowl-9)/15))
                shelter = smooth((bowl+3)/18) * smooth((grade-.04)/.28)
                pockets = .46+.29*sin(u/42+v/61)+.25*sin(v/25-u/49)
                margin = smooth((1.04-radial+clump*.34)/.22)
                bench = smooth((here-GROUND-28)/34)*(1.-smooth((here-GROUND-159)/42))
                groove = smooth((bowl+12.)/23.)*bench
                outcrop = smooth((pockets-.01)/.62)
                shelter = max(shelter, groove)
                canopy = max(canopy, margin*.93*shelter*outcrop)
                if hills:
                    # Small, irregular fir stands trace the talus cones
                    # and the mouth of the ravine, below the high rock cap.
                    low = min(hypot((u-5382+.41*(v-4486))/96,(v-4486)/106),
                              hypot((u-5610-.32*(v-4520))/67,(v-4520)/108),
                              hypot((u-5670+.31*(v-4474))/73,(v-4474)/91),
                              hypot((u-5835+.59*(v-4468))/106,(v-4468)/89),
                              hypot((u-6145+.39*(v-4461))/84,(v-4461)/108))
                    cluster = smooth((1.24-low+.44*(pockets-.39))/.53)
                    canopy = max(canopy,cluster*bench*(.47+.53*outcrop))
                if pit and v<4200 and u<3360:
                    # A diagonal seam of scrub opening into the marsh.
                    draw = abs(u-3038 + .46*(v-3950) + 32*sin(v/54))
                    gap = smooth((102-draw)/68)
                    canopy *= 1.-.91*gap
                    canopy *= .31+.69*smooth((pockets+.09)/.47)
                # The broadleaf grove has a closed crown and a shaded margin.
                # It may lose pines on exposed slopes, but a new fir stand
                # shouldn't grow into it. Exclude overlapping roots altogether.
                dist = min((hypot(u-xg, v-zg) for xg,zg,h in GROVES
                            if abs(xg-u)<107 and abs(zg-v)<107), default=107.)
                growth = region*smooth((dist-72)/35) if canopy > initial else region
                canopy = initial + growth*(canopy-initial)
                soil *= smooth((dist-24)/11)
            if (3220<u<3770 and 4070<v<4520 and here <= LAKE_Y+1):
                soil = 0.
            # The integer distance test removes competing roots. Let a
            # few more saplings survive in the light along woodland edges.
            canopy = min(1., canopy*(1.16 if outer else 1.))
            data.append(format(round(15*soil*canopy),'x'))
    return "".join(data)


def finished_terrain(packed):
    def rise(x, z):
        return surface_y(packed, x, z) - GROUND
    return cliffs.Surface(packed, (
        cliffs.quarry_patch(rise),
        cliffs.ridge_patch(rise, RIDGE_SPURS),
        cliffs.bank_patch(rise, BERMS, GROVES),
        headland.read(bytes.fromhex(packed), erosion_payload()[-headland.RECORD:]),
        *foreland.patches(SIDE),
    ))


def scenes():
    # Share the proven 26-unit opening and production balance at the same
    # datum. The distributed RON remains self-contained.
    alpine = (DATA / "range-alpine-pass.ron").read_text("utf8")
    roster = alpine[alpine.index("    units: ["):alpine.index("    roads: [")]
    economy = alpine[alpine.index("    ready:"):alpine.index("    shields:")]
    heights, soil_atlas = graded_terrain(heightfield(apply_erosion=False))
    field = finished_terrain(heights)
    blocks, owners = structures(field)
    spec = dict(schema="world-kit/1", world_mm=100, map=MAP.relative_to(kit.ROOT).as_posix(),
                blocks_sha256=sha256(json.dumps(blocks).encode()).hexdigest(), owners=owners)
    rows = [f"        (min: ({x},{y},{z}), max: ({u},{v},{w}), material: {m}),"
            for x,y,z,u,v,w,m in blocks]
    roads = [f"        (width: {width}, points: {points})," for width, points in ROADS]
    rocks = [f"        (min: ({POND_X+dx-rx},{GROUND+WATERLINE},{POND_Z+dz-rz}), "
             f"max: ({POND_X+dx+rx},{GROUND+h},{POND_Z+dz+rz})),"
             for dx,dz,rx,rz,h in SHORE_ROCKS]
    woods = [f'        (min: ({x},{z}), max: ({u},{w}), density: {d}, fade_at_edge: false, '
             f'tree_height: Some({(29,64) if z>2800 and 2100<x<7000 else (27,65)}), '
             f'habitat: "{woodland(field,(x,z,u,w,d),soil_atlas)}"),' for x,z,u,w,d in WOODS]
    n = SIDE // CELL
    lines = "\n".join
    common = f"""// Полигон v2 · 1 км² · 100 мм. Generated by scripts/proving_ground.py.
(
    size: ({SIDE},1024,{SIDE}),
    ground_level: {GROUND},
    subsoil_material: 1,
    procedural_relief: false,
    authored_surface: true,
    gun_point: true,
    gun: (5560,290,3570),
    target: (5560,290,4136),
    auto_attack_range: "acquisition",
    airburst_on_target: false,
    clear_min: (5110,3420),
    clear_max: (5830,3910),
    zones: [
        (name: "Полигон · Броневой щит", min: (5480,3420), max: (5640,4260), spawn: (5560,290,3570), target: (5560,290,4136),
            scenario: Some((title: "Сталь и бетон", description: "Два попадания в броневой щит центрального каземата.", weapon: Kinetic, power_milli: 1000, shots: [(5560,290,4136),(5560,290,4136)]))),
        (name: "Ближний рубеж", min: (5300,3420), max: (5480,4160), spawn: (5400,290,3570), target: (5400,290,4026)),
        (name: "Дальний рубеж", min: (5640,3420), max: (5820,4340), spawn: (5720,290,3570), target: (5720,290,4206)),
        (name: "Ангары хранения", min: (5850,3390), max: (6360,4020), spawn: (5984,290,3510), target: (5984,321,3748), level: Some(272)),
        (name: "Южная база", min: (550,550), max: (2370,2300), spawn: (1200,272,1500), target: (2120,272,2140), level: Some(272)),
        (name: "Северная база", min: (7630,7700), max: (9450,9450), spawn: (8800,272,8500), target: (7880,272,7860), level: Some(272)),
        (name: "Затопленный карьер", min: (3300,4170), max: (3560,4460), spawn: (3460,346,4216), target: (3370,314,4412)),
    ],
    roads: [
{lines(roads)}
    ],
    mounds: [
{lines(rocks)}
    ],
    rock_mounds: {list(range(len(rocks)))},
    scattered_forest: true,
    forest_regions: Some([
{lines(woods)}
    ]),
    blocks: [
{lines(rows)}
    ],
    heightfield: Some((
        origin: (0,0), cell: {CELL}, size: ({n},{n}),
        packed: "{field.packed}",
        relief: [{field.relief()}],
    )),
    shields: [],
    power_milli: [500,1000,2000,4000],
    unit_resistance: 180,
"""
    battle = (common + "    battle: true,\n" + roster + economy + ")\n").encode()
    return battle, solo_scene(battle), spec


def external_kit(folder):
    kit.build(RECIPE, folder, 1, False)
    if (folder / "owners.bin").read_bytes() != BINDINGS.read_bytes():
        raise ValueError("Rebuild proving-ground-v2.bin before capture")
    (folder / "solo.ron").write_bytes(solo_scene((folder / "scene.ron").read_bytes()))


def build(verify=False):
    scene, solo, spec = scenes()
    parts = kit.compile_kit(spec, scene, 1)
    if parts["mesh.bin"] != (HOME / "mesh.bin").read_bytes():
        raise ValueError("Generated WKM3 library differs from the published kit")
    recipe = (json.dumps(spec, indent=2) + "\n").encode()
    if verify:
        # A check must detect a stale publication before writing anything.
        # A fresh checkout may lack out/. Validate a disposable kit as well.
        for path, expected in ((MAP, scene), (RECIPE, recipe), (BINDINGS, parts["owners.bin"])):
            if expected != path.read_bytes():
                raise ValueError(f"{path}: stale publication. Rebuild with scripts/proving_ground.py")
        target = Path(os.environ.get("CARGO_TARGET_DIR", kit.ROOT / "target")).resolve()
        checker = target / "sim-test" / ("asset-studio-check.exe" if os.name == "nt" else "asset-studio-check")
        with TemporaryDirectory() as tmp:
            stage = Path(tmp)
            kit.build(RECIPE, stage, 1, True)
            if (stage / "owners.bin").read_bytes() != parts["owners.bin"]:
                raise ValueError("External kit and map owners differ")
            (stage / "solo.ron").write_bytes(solo)
            (stage / "frontline.ron").write_bytes(frontline_scene(scene))
            for path in (MAP, stage / "solo.ron", stage / "frontline.ron"):
                subprocess.run([checker, path], cwd=kit.ROOT, check=True, timeout=300,
                               env=dict(os.environ, RAYON_NUM_THREADS="1"))
        return
    kit.publish(MAP, scene)
    kit.publish(RECIPE, recipe)
    kit.build(RECIPE, OUTPUT, 1, False)
    kit.verify(OUTPUT)
    if (OUTPUT / "owners.bin").read_bytes() != parts["owners.bin"]:
        raise ValueError("External kit and map owners differ")
    kit.publish(BINDINGS, parts["owners.bin"])
    kit.publish(OUTPUT / "solo.ron", solo)
    kit.publish(OUTPUT / "frontline.ron", frontline_scene(scene))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", action="store_true", help="repeat compilation and run the native scene checker")
    build(parser.parse_args().verify)
