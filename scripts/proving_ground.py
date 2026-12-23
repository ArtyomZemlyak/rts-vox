"""Bake Полигон v2 and its external world kit with the Python standard library.

python -B scripts/proving_ground.py --verify
blast --scene out/proving-ground-v2/solo.ron --world-kit out/proving-ground-v2/manifest.json --zone 1
blast --scene data/range-proving-ground-v2.ron --world-kit out/proving-ground-v2/manifest.json --start-battle --ai-vs-ai
"""
import argparse
from hashlib import sha256
import json
from math import cos, hypot, sin
import os
import subprocess
from uuid import uuid4

if __package__:
    from . import world_kit as kit
else:
    import world_kit as kit


SLUG = "proving-ground-v2"
DATA = kit.ROOT / "data"
HOME = DATA / "asset-studio/world"
MAP = DATA / f"range-{SLUG}.ron"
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
    (5240,4504, 80,48, -56,66),
    (5512,4616,  48,80,  64,39),
    (5784,4520,  64,40, -32,68),
    (5960,4600,  40,96,  72,43),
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
WOODS = (
    (220,2870,1790,5020,78), (620,4880,2220,6770,62), (1260,6890,3180,9250,80),
    (3220,7380,5400,9720,68), (5240,8070,7080,9580,54), (3240,5830,3910,6490,67),
    (2800,160,4520,1580,72), (4600,740,6390,2500,66), (6560,320,9060,2680,78),
    (7610,3200,9780,5100,73), (8030,5160,9740,7100,58), (6080,3990,6840,4890,94),
    (4530,3440,4870,4200,89), (4780,3860,5310,4510,96),
    (5830,3910,6120,4480,97), (6300,3400,6710,4090,88),
)


def smooth(t):
    t = min(1., max(0., t))
    return t * t * (3 - 2 * t)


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
        crest = .14*sin(5*u) + .065*sin(17*u + .8)
        flank = abs(v - crest) * (1.35 if v < crest else .94)
        ribs = abs(sin(16*u + 3*v + .48*sin(33*u - 5*v)))
        ribs += .4*abs(sin(37*u - 9*v + cos(28*v)))
        lobe = 1 - max(abs(u), flank) - .32*min(abs(u), flank)
        taper = smooth((1-max(abs(u),abs(v)))*4)
        peak = max(peak, lift * taper * max(0, lobe) * (1.16-.24*ribs))
    return peak


def rock_scarp(x, z, bank, crown):
    # Jointed shelves on the exposed front. Keep the four buttresses
    # dominant in silhouette while breaking the straight fall to the yard.
    toe = smooth((z-4310)/105) * smooth((4640-z)/155)
    slip = x + .32*z + 12*sin(z/51) + 4*sin(x/19)
    split = abs(sin(slip/32 + .6*sin(slip/69)))
    cuts = abs(sin((x-.27*z)/16.5 + .52*cos(z/19)))
    ledge = smooth((sin((crown+.24*x-.13*z)/19)+.34)*1.45)
    flank = .45 + .55*smooth((x-5250)/380)
    return bank * (toe*(26*ledge - 45*split - 16*cuts)
                   + flank*(17-14*split-8*cuts))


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
        crest = 4560 + 46*sin(x/108) + 22*sin(x/51)
        bank = smooth((z-4290)/(crest-4290)) * smooth((5140-z)/(5140-crest))
        bank *= smooth((x-4860)/490) * smooth((6720-x)/720)
        crown = bank * (209 + 29*grain + 52*sin(x/170) + 32*sin(x/93))
        crown += rock_scarp(x, z, bank, crown)
        # A long, slanting talus fan faces the bays. The shorter reverse
        # slope rejoins the existing skyline just behind each broken rib.
        for cx, cz, left, right, drift, lift in RIDGE_SPURS:
            t = (cz-z) / (cz-4344 if z < cz else 96)
            if -1 < t < 1:
                dx = x - cx - drift*t
                flank = abs(dx) / (left if dx < 0 else right)
                crown += (lift+13) * (1-abs(t)) * max(0, 1-flank)
        debris = 0.
        for cx, cz, drift, width, depth in GULLIES:
            t = (cz-z) / (cz-4290)
            if 0 < t < 1:
                dx = x - cx - drift*t - 9*sin(7*t)
                channel = smooth(1-abs(dx)/(width*(.62 + .64*t)))
                crown -= depth * channel * smooth(t/.32) * smooth((1-t)/.55)
                # The apron spreads beyond the cut, biased to its outside bank.
                fan = smooth(1-abs(dx-.32*drift)/(width*1.74))
                debris += .49 * depth * fan * smooth((t-.42)/.4) * smooth((1-t)/.22)
        crown += debris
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


def heightfield():
    axis = range(CELL // 2, SIDE, CELL)
    grid = [[sample(x, z) for x in axis] for z in axis]
    # Blend the acceleration loop into the hills outside the engine's
    # short road grade. Sample only the neighbourhood of each segment.
    for road in ROADS[1:3]:
        for i, j, d in road_distances(road, 400):
            if d < 340:
                h, m = grid[j][i]
                h = GROUND + round((h-GROUND)*smooth((d-34)/306))
                grid[j][i] = h, 10 if d < 28+6*sin(i+j) else (0 if d < 150 else m)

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
            h = GROUND + round((h-GROUND)*smooth((d-80)/span))
            grid[j][i] = h, 0 if m == 6 and h < GROUND+180 else m
    return "".join(f"{h << 4 | m:04x}" for row in grid for h, m in row)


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
    (5902,4094,67), (5905,4026,58), (5926,3970,52), (5994,3964,66),
    (6068,4036,60), (6120,4076,57), (6216,4052,67), (6318,3998,57),
    (6344,3890,58), (6380,3830,68), (6366,3768,63), (6336,3606,52),
    (6304,3530,68), (6252,3502,56), (6200,3452,49), (6188,3382,61),
    (6130,3350,53), (6018,3412,49), (5978,3464,64), (5932,3420,52),
    (5892,3354,55), (5818,3400,50), (5754,3366,59), (5660,3352,54),
    (5660,3148,55), (5582,3116,57), (5484,3110,63), (5380,3130,52),
)


def tree_root(field, x, z):
    # Sample the final field, including road grading. The raw sample()
    # can be one or more voxels higher on the sloping road shoulder.
    u, du = divmod(x - CELL//2, CELL)
    v, dv = divmod(z - CELL//2, CELL)
    def row(j):
        i = 4*(j*(SIDE//CELL)+u)
        a,b = int(field[i:i+4],16)>>4, int(field[i+4:i+8],16)>>4
        return a*(CELL-du)+b*du
    return (row(v)*(CELL-dv)+row(v+1)*dv+CELL*CELL//2)//(CELL*CELL) - GROUND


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

    # Solid terrain clips the fill at seed time. The loader budgets the
    # entire bounding box (88 x 110 x 27), including its dry corners.
    add("", 11, POND_X-44,WATERLINE-27,POND_Z-55, POND_X+44,WATERLINE,POND_Z+55)
    for x, z, h in GROVES:
        foot = tree_root(field, x, z)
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


def scenes():
    # Share the proven 26-unit opening and production balance at the same
    # datum. The distributed RON remains self-contained.
    alpine = (DATA / "range-alpine-pass.ron").read_text("utf8")
    roster = alpine[alpine.index("    units: ["):alpine.index("    roads: [")]
    economy = alpine[alpine.index("    ready:"):alpine.index("    shields:")]
    field = heightfield()
    blocks, owners = structures(field)
    spec = dict(schema="world-kit/1", world_mm=100, map=MAP.relative_to(kit.ROOT).as_posix(),
                blocks_sha256=sha256(json.dumps(blocks).encode()).hexdigest(), owners=owners)
    rows = [f"        (min: ({x},{y},{z}), max: ({u},{v},{w}), material: {m}),"
            for x,y,z,u,v,w,m in blocks]
    roads = [f"        (width: {width}, points: {points})," for width, points in ROADS]
    rocks = [f"        (min: ({POND_X+dx-rx},{GROUND+WATERLINE},{POND_Z+dz-rz}), "
             f"max: ({POND_X+dx+rx},{GROUND+h},{POND_Z+dz+rz})),"
             for dx,dz,rx,rz,h in SHORE_ROCKS]
    woods = [f"        (min: ({x},{z}), max: ({u},{w}), density: {d}, fade_at_edge: true),"
             for x,z,u,w,d in WOODS]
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
    ],
    roads: [
{lines(roads)}
    ],
    mounds: [
{lines(rocks)}
    ],
    rock_mounds: {list(range(len(rocks)))},
    forest_regions: Some([
{lines(woods)}
    ]),
    blocks: [
{lines(rows)}
    ],
    heightfield: Some((
        origin: (0,0), cell: {CELL}, size: ({n},{n}),
        packed: "{field}",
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


def publish(path, raw):
    """Replace a complete artifact atomically, inheriting its parent's ACL."""
    pending = path.with_name(f".{path.name}.{uuid4().hex}")
    try:
        pending.write_bytes(raw)
        pending.replace(path)
    finally:
        pending.unlink(missing_ok=True)


def build(verify=False):
    scene, solo, spec = scenes()
    parts = kit.compile_kit(spec, scene, 1)
    if parts["mesh.bin"] != (HOME / "mesh.bin").read_bytes():
        raise ValueError("Generated WKM3 library differs from the published kit")
    publish(MAP, scene)
    publish(RECIPE, (json.dumps(spec, indent=2) + "\n").encode())
    kit.build(RECIPE, OUTPUT, 1, verify)
    kit.verify(OUTPUT)
    if (OUTPUT / "owners.bin").read_bytes() != parts["owners.bin"]:
        raise ValueError("External kit and map owners differ")
    publish(BINDINGS, parts["owners.bin"])
    publish(OUTPUT / "solo.ron", solo)
    if verify:
        checker = kit.ROOT / "target/sim-test/asset-studio-check.exe"
        for path in (MAP, OUTPUT / "solo.ron"):
            subprocess.run([checker, path], cwd=kit.ROOT, check=True, timeout=300,
                           env=dict(os.environ, RAYON_NUM_THREADS="2"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify", action="store_true", help="repeat compilation and run the native scene checker")
    build(parser.parse_args().verify)
