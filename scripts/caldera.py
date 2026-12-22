"""Bake Caldera into a regular, editable RangeLayout. Python standard library only."""
import argparse
from pathlib import Path

OUT = Path(__file__).resolve().parents[1] / "data/range-caldera.ron"
SIDE = 10_000
AIR, CONCRETE, STEEL, WOOD, ROCK, SAND, WATER = 0, 2, 3, 5, 6, 10, 11


def mirror(path):
    return [(SIDE - x, z) for x, z in path]


def across(west):
    """Continue through the centre line to the opposite side."""
    assert west[-1][0] == SIDE // 2
    return west + mirror(west[-2::-1])


# Three main routes share an apron just in front of each base. The central
# road splits around the kiln. Both halves of the ring connect to both flanks.
hub = (1450, 5000)
fork = (4370, 5000)
trunk = [hub, (2010, 5000), (2430, 4810), (3000, 4810), (3530, 5000), fork]
north = [hub, (1450, 3980), (1870, 3220), (2380, 2480), (3140, 1820),
         (3890, 1820), (4450, 1580), (5000, 1580)]
south = [hub, (1690, 5930), (2260, 6620), (2540, 7540), (3190, 8240),
         (4000, 8240), (4480, 8500), (5000, 8500)]
ring = [(5000, 4320), (4670, 4390), (4440, 4640), fork,
        (4440, 5360), (4670, 5610), (5000, 5680)]
cross = [(3140, 1820), (2730, 2760), (2630, 3740), (3000, 4810),
         (2830, 5740), (3080, 6700), (3190, 8240)]
roads = [
    (96, across(trunk + [(4670, 4730), (5000, 4730)])),
    (88, across([fork, (4670, 5270), (5000, 5270)])),
    (80, across(north)), (96, across(south)),
    (72, ring + mirror(ring[-2::-1])),
    (76, [(5000, 1580), (5000, 2230), (4880, 2740), (4880, 3520), (5000, 4320)]),
    (76, [(5000, 5680), (5150, 6490), (5150, 7220), (5000, 7800), (5000, 8500)]),
    (64, cross), (64, mirror(cross)),
]
# Outer logging trails join the flanks behind the forward positions.
trail = [(3890, 1820), (3400, 960), (2240, 790), (1150, 1460), (720, 2580),
         (720, 3980), (1450, 3980), (2010, 5000), (1690, 5930), (990, 6500),
         (760, 8030), (1680, 9140), (3000, 9300), (4000, 8240)]
roads += [(60, trail), (60, mirror(trail))]
# Rear service loops leave the base and the defensive emplacements off the road.
apron = [(1450, 3980), (1450, 4460), (750, 4460), (580, 4750),
         (580, 5250), (750, 5540), (1450, 5540), (1690, 5930)]
roads += [(72, apron), (72, mirror(apron))]

# (centre x, centre z, radii, summit). Overlapping slopes form a broken rim.
peaks = [
    (3790, 3610, 1060, 990, 362), (3430, 3980, 790, 710, 240),
    (4200, 2960, 670, 930, 282), (3820, 6440, 960, 1020, 388),
    (4210, 6960, 790, 830, 246), (3520, 6080, 810, 760, 202),
    (1670, 2010, 1190, 1090, 213), (1510, 7680, 1370, 1210, 255),
]

# The rim already uses all 16 mounds. Canyon ramps give us tapered rock
# sections with a gravel skin. At a junction the higher section wins.
# West bank control points: x, z, half-width, absolute surface height (dm).
QUARRY = (
    # Broken crown. Stagger the joints across the strike of the face.
    ((4310,8916,36,39), (4376,8902,118,86), (4412,8934,107,146),
     (4474,8910,123,166), (4503,8948,101,193), (4550,8926,109,158),
     (4608,8908,129,174), (4636,8943,113,204), (4661,8935,104,197),
     (4694,8917,119,166), (4750,8947,97,157), (4792,8924,112,152),
     (4842,8903,127,116), (4880,8939,96,125), (4918,8952,72,86),
     (4916,8866,67,84)),
    # Buttresses project towards the haul road, with a notch below the
    # highest joint and a lower shelf at the zone's basalt target.
    ((4288,8802,24,29), (4368,8798,119,67), (4424,8762,93,105),
     (4460,8786,108,136), (4505,8740,81,91), (4558,8762,111,118),
     (4584,8712,51,72), (4610,8790,72,148), (4656,8782,117,96),
     (4704,8768,79,123), (4710,8712,43,78), (4766,8792,118,97),
     (4820,8758,91,88), (4874,8780,103,114), (4908,8762,76,88),
     (4923,8744,66,51)),
    # Talus fans taper down to the working floor. Low saddles separate
    # the smaller boulders at the western end.
    ((4370,8658,21,24), (4414,8630,26,47), (4442,8642,18,17),
     (4487,8676,48,54), (4506,8612,16,19), (4530,8610,19,32),
     (4562,8600,16,16), (4603,8612,24,37), (4642,8652,73,71),
     (4681,8590,17,30), (4704,8627,19,27), (4764,8686,80,54),
     (4802,8596,22,25), (4840,8661,60,66), (4878,8649,32,43),
     (4912,8604,17,17)),
    # Shorter return face across the road, clear of the crane apron.
    ((4264,8138,28,30), (4312,8124,94,66), (4354,8098,108,93),
     (4394,8106,121,125), (4434,8080,106,147), (4464,8106,119,116),
     (4504,8088,117,132), (4544,8114,125,110), (4586,8092,101,99),
     (4628,8116,107,87), (4666,8156,50,64), (4700,8172,18,24),
     (4672,8232,19,17), (4618,8256,34,46), (4586,8252,17,19),
     (4566,8276,19,32)),
)

# Each zone makes a clearing, preserving the authored hills where they overlap.
zones = [
    ("Кальдера", (4160, 4210), (5840, 5790), (4370, 5000), (5000, 116, 5000)),
    ("Верхние шлюзы", (4220, 1080), (5780, 2130), (4450, 1580), (4740, 44, 1293)),
    ("Базальтовый карьер", (4190, 7960), (5810, 9070), (4480, 8500), (4770, 68, 8790)),
]
pads = [
    ("Порт", (400, 4330), (1820, 5660), (1450, 5000), (1050, 44, 5000)),
    ("Перевал", (2580, 4530), (3270, 5190), (2800, 4810), (3170, 39, 5010)),
    ("Водозабор", (2960, 1460), (3700, 2150), (3140, 1820), (3490, 43, 1600)),
    ("Разъезд", (2960, 7930), (3700, 8620), (3190, 8240), (3420, 45, 8450)),
]
# Starting roster, west to east mirrored. The first unit is the camera focus.
company = [
    ("Tank", 4290, 5000), ("Strider", 4230, 4890), ("Tank", 4230, 5110),
    ("Base", 1050, 5000), ("Tank", 1340, 4860), ("Tank", 1340, 5140),
    ("Strider", 1130, 4710), ("Spider", 1130, 5290), ("Artillery", 830, 4850),
    ("TurretT1", 1570, 4620), ("TurretT1", 1670, 5370),
    ("Tank", 2900, 4810), ("Artillery", 2760, 5010), ("TurretT2", 3150, 4680),
    ("Tank", 3450, 1820), ("Spider", 3290, 1980), ("TurretT1", 3130, 1650),
    ("Tank", 3460, 8240), ("Strider", 3290, 8110), ("Artillery", 3100, 8400),
]


def architecture():
    blocks = []

    def box(mat, x, z, w, d, top, y=0, pair=True):
        """Half-open bounds from a centre and footprint. All dimensions in dm."""
        x0, z0 = x - w // 2, z - d // 2
        for left in ([x0, SIDE - x0 - w] if pair else [x0]):
            blocks.append(((left, y, z0), (left + w, top, z0 + d), mat))

    # A ruptured octagonal kiln. Horizontal chords build the shell, then a
    # single bore and two breaches expose the ribs and the sunken core.
    for y, h, r in [(0, 47, 184), (47, 92, 163), (92, 148, 143), (148, 166, 152)]:
        for i, width in enumerate([2*r, 2*r-36, 2*r-82, 2*r-136]):
            box(STEEL if y == 148 else CONCRETE, 5000, 5000, width,
                [2*r-136, 2*r-82, 2*r-36, 2*r][i], h, y, False)
    box(AIR, 5000, 5000, 192, 192, 180, 16, False)
    box(AIR, 5000, 5000, 400, 86, 85, 16, False)
    box(AIR, 5000, 5110, 140, 180, 180, 66, False)
    box(AIR, 5000, 5150, 82, 98, 80, 16, False)
    box(STEEL, 5000, 5000, 70, 70, 120, pair=False)
    box(CONCRETE, 5000, 5000, 92, 92, 134, 120, False)
    for z in [4934, 5066]:
        box(STEEL, 4868, z, 22, 18, 194)
        box(STEEL, 4868, z, 36, 30, 200, 194)
    for z in [4520, 5480]:
        # Cooling fins, broken perimeter walls and two chimney stacks.
        box(CONCRETE, 4770, z, 148, 72, 49)
        box(STEEL, 4770, z, 158, 80, 56, 49)
        for x in [4720, 4760, 4800]:
            box(CONCRETE, x, z, 20, 72, 78, 56)
        box(CONCRETE, 4880, z, 54, 54, 100)
        box(STEEL, 4880, z, 34, 34, 245 if z < 5000 else 164, 100)
        if z < 5000:
            box(CONCRETE, 4880, z, 42, 42, 255, 245)
        box(ROCK, 4570, z + (130 if z < 5000 else -130), 68, 46, 38)
    # North. Four lined settling ponds below grade and two pump houses.
    for z in [1350, 1810]:
        box(CONCRETE, 4740, z, 346, 138, 25)
        box(AIR, 4740, z, 310, 96, 26, 10)
        box(WATER, 4740, z, 310, 96, 12, 10)
        for x in [4580, 4900]:
            box(STEEL, x, z, 14, 122, 39, 22)
        box(CONCRETE, 4740, z-57, 48, 16, 66)
        box(STEEL, 4740, z-57, 66, 22, 73, 66)
    box(CONCRETE, 4400, 1900, 156, 142, 82)
    box(AIR, 4400, 1900, 132, 118, 72, 16)
    box(AIR, 4400, 1834, 80, 24, 62, 16)
    box(STEEL, 4400, 1900, 170, 154, 90, 82)
    box(STEEL, 4440, 1930, 24, 24, 145, 90)
    # Buried rock and sand cores retain the world kit's block identities.
    # QUARRY defines the exposed face and scree above them.
    for i in range(4):
        box(ROCK, 4670-i*22, 8850+i*32, 584-i*92, 314-i*64, 46+i*34)
        box(ROCK, 4490-i*12, 8110-i*14, 300-i*54, 184-i*28, 44+i*22)
    for x, z, w in [(4840, 8660, 104), (4760, 8660, 62), (4640, 8620, 78)]:
        box(SAND, x, z, w, 46, 27)
        box(SAND, x, z, w-24, 28, 36, 27)
    # Loading cranes.
    box(CONCRETE, 4800, 8240, 112, 112, 54)
    box(STEEL, 4800, 8240, 32, 32, 212, 54)
    box(STEEL, 4800, 8280, 24, 304, 195, 181)
    box(CONCRETE, 4800, 8150, 54, 54, 206, 166)
    box(STEEL, 4800, 8410, 6, 6, 181, 109)
    box(STEEL, 4800, 8410, 22, 24, 114, 100)
    # Fortified docks, staggered revetments and the relay mast.
    for z in [4590, 5410]:
        box(CONCRETE, 920, z, 230, 105, 74)
        box(AIR, 920, z, 190, 81, 64, 16)
        box(AIR, 1030, z, 42, 64, 60, 16)
        box(STEEL, 920, z, 244, 115, 82, 74)
        for x in [830, 910, 990]:
            box(STEEL, x, z, 18, 116, 92, 82)
    for x, z in [(1280, 4610), (1320, 5380), (1720, 4800), (1740, 5210),
                 (3170, 5010), (2770, 4630), (3500, 2000), (3520, 8050)]:
        box(CONCRETE, x, z, 28, 142, 44)
        box(STEEL, x, z, 34, 154, 49, 44)
        box(CONCRETE, x-36, z+60, 50, 22, 34)
    for x, z in [(730, 5180), (3090, 5060)]:
        box(CONCRETE, x, z, 72, 72, 58)
        box(STEEL, x, z, 24, 24, 177, 58)
        box(CONCRETE, x, z, 76, 44, 159, 141)
        box(STEEL, x, z, 10, 10, 233, 177)
    # Water intake and logging sidings.
    for x in [3380, 3490, 3600]:
        box(CONCRETE, x, 1600, 78, 90, 74)
        box(STEEL, x, 1600, 86, 96, 85, 74)
        box(STEEL, x, 1600, 16, 20, 104, 85)
        box(WOOD, x, 8450, 90, 114, 45)
        box(WOOD, x, 8450, 70, 92, 56, 45)
        for z in [8420, 8480]:
            box(STEEL, x, z, 72, 6, 59, 56)
    return blocks


def bake():
    lines = [
        "// Кальдера · 1 km² · generated by scripts/caldera.py",
        "(", "    size: (10000, 512, 10000), battle: true,",
        "    gun: (4370, 16, 5000), target: (5000, 116, 5000),",
        "    clear_min: (4650, 4650), clear_max: (5350, 5350),",
        "    airburst_on_target: true, unit_resistance: 180,",
        "    power_milli: [500, 1000, 2000, 4000],",
        "    course: Some((",
        "        min: (4650, 4650), max: (5350, 5350), ramps: [], patrols: [],",
        "        tank_speed: 40, walker_speed: 84, step_height: 5, walker_step_height: 8,",
        "        walker_terrain_tilt_pct: 70, tank_terrain_tilt_pct: 88,",
        "        tank_terrain_approach_pct: 70, walker_terrain_approach_pct: 90,",
        "        arrival: 4, reload_ticks: 40, turn_alignment_pct: 97, replan_ticks: 60,",
        "    )),", "    zones: [",
    ]
    areas = zones + [(name + " · запад", a, b, p, q) for name, a, b, p, q in pads]
    for name, (x, z), (u, v), (px, pz), (qx, y, qz) in pads:
        areas.append((name + " · восток", (SIDE-u, z), (SIDE-x, v),
                      (SIDE-px, pz), (SIDE-qx, y, qz)))
    for name, a, b, (x, z), target in areas:
        lines.append(f'        (name: "{name}", min: {a}, max: {b}, spawn: ({x}, 16, {z}), target: {target}),')
    lines += ["    ],", "    roads: ["]
    for width, path in roads:
        lines.append(f"        (width: {width}, points: {path}),")
    lines += ["    ],", "    mounds: ["]
    for x, z, rx, rz, h in peaks:
        for cx in [x, SIDE-x]:
            lines.append(f"        (min: {(cx-rx, 16, z-rz)}, max: {(cx+rx, h, z+rz)}),")
    lines += ["    ],", "    canyon_ramps: ["]
    for spine in QUARRY:
        for points in (list(spine), [(SIDE-x, z, r, h) for x,z,r,h in spine]):
            lines.append(f"        (points: {points}),")
    lines += ["    ],", "    units: ["]
    for west in [True, False]:
        for kind, x, z in company:
            at = (x if west else SIDE-x, 16, z)
            lines.append(f"        (kind: {kind}, allied: {str(west).lower()}, at: {at}),")
    lines += ["    ],", "    blocks: ["]
    for a, b, mat in architecture():
        lines.append(f"        (min: {a}, max: {b}, material: {mat}),")
    return "\n".join(lines + ["    ],", ")", ""])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail if the baked scene differs")
    if parser.parse_args().check:
        if OUT.read_text(encoding="utf-8") != bake():
            raise SystemExit("Scene differs from generator output")
    else:
        OUT.write_text(bake(), encoding="utf-8", newline="\n")
    print(f"{OUT.name}: {len(architecture())} blocks, {len(roads)} roads, {2*len(company)} units")
