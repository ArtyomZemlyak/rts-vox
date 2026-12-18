from math import cos, pi, sin

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE


def _bolt(f, axis, surface, sign, x, y, r=0.16, mat=ALLOY, depth=0.22):
    if sign > 0:
        lo, hi = surface - 0.06, surface + depth
    else:
        lo, hi = surface - depth, surface + 0.06
    f.cylinder(mat, axis, lo, hi, x, y, r, 6, label="locking bolt")


def _cap_bolts(f, axis, surface, sign, x, y, radius, count=6, mat=ALLOY):
    for i in range(count):
        a = 2 * pi * i / count
        _bolt(
            f,
            axis,
            surface,
            sign,
            x + radius * cos(a),
            y + radius * sin(a),
            mat=mat,
        )


def _piston(f, p, q, radius=0.42):
    d = tuple(b - a for a, b in zip(p, q))

    def at(t):
        return tuple(a + t * b for a, b in zip(p, d))

    f.tube(GRAPHITE, p, q, radius, 8)
    f.tube(ALLOY, at(0.18), at(0.79), radius * 0.61, 8)
    f.tube(COPPER, at(0.08), at(0.22), radius * 1.18, 8)
    f.tube(STEEL, at(0.76), at(0.91), radius * 1.12, 8)


def _chassis(m):
    m.member("chassis")
    m.extrusion(
        GRAPHITE,
        1,
        13,
        22,
        [(25, 32), (29, 27), (43, 27), (47, 32), (47, 40), (43, 45), (29, 45), (25, 40)],
        0.7,
        "pelvic load frame",
    )
    m.box(SLATE, (32, 20.8, 32), (40, 22, 40), 0.25, 1.1, label="core saddle")
    m.box(GRAPHITE, (29, 22, 30), (32, 31, 42), 0.4, 1.0, label="rear core wall")
    m.box(PLATE, (40, 22, 31), (44, 30, 41), 0.4, 1.3, label="front core wall")
    m.box(SLATE, (32, 22, 29), (40, 30, 32), 0.35, 0.8, label="port core wall")
    m.box(SLATE, (32, 22, 40), (40, 30, 43), 0.35, 0.8, label="starboard core wall")
    m.box(GRAPHITE, (32, 30, 32), (40, 34, 40), 0.45, 1.0, label="upper core cradle")
    m.box(IVORY, (43.4, 15, 32.5), (46.2, 21, 39.5), 0.35, 1.4, label="codpiece")
    m.box(PLATE, (41.5, 20.5, 29.5), (45, 23, 42.5), 0.3, 1.4, label="pelvic brow")
    for z in (28.4, 43.6):
        m.tube(STEEL, (30, 20.5, z), (39.5, 29.5, z), 0.55, 8)
        m.tube(COPPER, (31, 22, z), (38.5, 28.5, z), 0.22, 8)
        m.box(ORANGE, (42.8, 17, z - 0.45), (44.2, 20, z + 0.45), 0.12, label="hip warning tab")

    for z, outer, sign in ((30, 24, -1), (42, 48, 1)):
        sock_lo, sock_hi = sorted((outer, z - sign * 4))
        arm_lo, arm_hi = sorted((outer, outer + sign * 2))
        m.cylinder(GRAPHITE, 2, sock_lo, sock_hi, 36, 16, 5.25, 16, 0.25, "hip socket")
        m.cylinder(PLATE, 2, arm_lo, arm_hi, 36, 16, 4.75, 12, 0.18, "hip armour")
        m.cylinder(STEEL, 2, outer - 0.35, outer + 0.35, 36, 16, 3.25, 12, 0.1, "hip bearing")
        m.cylinder(RUBBER, 2, z - 1.2, z + 1.2, 36, 16, 3.7, 12, 0.12, "hip gait seal")
        _cap_bolts(m, 2, outer, sign, 36, 16, 3.85, 6)
        m.box(IVORY, (32, 20.2, z - 2.7), (40, 22.2, z + 2.7), 0.25, 0.8, label="hip armoured eyebrow")

    m.role = 3
    m.cylinder(GRAPHITE, 0, 27, 32, 27, 36, 4.1, 16, 0.25, "main engine")
    m.role = 1
    m.cylinder(COPPER, 0, 27, 27.8, 27, 36, 3.75, 16, 0.12, "engine rear collar")
    m.cylinder(STEEL, 0, 27.1, 28.1, 27, 36, 2.75, 12, 0.1, "engine turbine")
    m.cylinder(ENERGY, 0, 27, 27.35, 27, 36, 1.55, 12, label="engine glow")
    for y, z, dy, dz in (
        (31.0, 36, 1.2, 2),
        (21.8, 36, 1.3, 2),
        (27, 31.0, 2, 1.2),
        (27, 39.8, 2, 1.2),
    ):
        m.box(SLATE, (27.4, y, z - dz / 2), (31.6, y + dy, z + dz / 2), 0.15, label="engine cooling vane")
    for y in (24.8, 29.2):
        for z in (33.2, 38.8):
            m.tube(COPPER, (27.3, y, z), (31.8, y, z), 0.24, 8)
    for z in (34.2, 37.8):
        _bolt(m, 0, 27.05, -1, 27, z, 0.2, ALLOY, 0.18)

    m.cylinder(GRAPHITE, 1, 32, 34, 36, 37, 9.0, 20, 0.2, "static traverse bearing")
    m.cylinder(STEEL, 1, 33.25, 34, 36, 37, 8.25, 20, 0.08, "static bearing race")
    m.cylinder(COPPER, 1, 33.72, 34, 36, 37, 7.35, 20, label="bearing contact")


def _crown(m):
    m.member("crown", parent="chassis", pads=4, faces=9)
    m.cylinder(GRAPHITE, 1, 34, 35.25, 36, 37, 9.0, 20, 0.18, "rotating traverse bearing")
    m.cylinder(ALLOY, 1, 34, 34.42, 36, 37, 8.25, 20, label="rotating bearing race")
    m.cylinder(SLATE, 1, 34.75, 35.65, 36, 37, 7.4, 16, 0.12, "traverse motor")
    m.box(GRAPHITE, (33, 35, 33), (40, 41, 39), 0.55, 1.1, label="torso kingpost")
    for z in (33.4, 38.6):
        m.tube(COPPER, (34, 35.1, z), (34, 40.5, z), 0.3, 8)
        m.tube(ENERGY, (38.5, 35.2, z), (38.5, 39.8, z), 0.22, 8)

    m.member("cuirass", parent="crown", pads=4, faces=9)
    m.box(GRAPHITE, (29, 35, 30), (34, 42.5, 42), 0.55, 1.6, label="dorsal cuirass")
    m.box(GRAPHITE, (39.5, 35.5, 28.5), (45, 42, 43.5), 0.55, 2.0, label="front cuirass")
    m.extrusion(
        PLATE,
        0,
        44.7,
        46,
        [(35.8, 31), (35.8, 41), (38.2, 44.5), (41.8, 41.5), (42.8, 36), (39.8, 30.5)],
        0.25,
        "monarch breastplate",
    )
    m.extrusion(
        IVORY,
        0,
        45.9,
        46.35,
        [(38.2, 33.2), (38.2, 38.8), (40.2, 40.5), (42.0, 37.8), (41.2, 34.2)],
        0.12,
        "ivory gorget",
    )
    for z in (28.7, 43.3):
        m.tube(STEEL, (32, 36, z), (41.5, 37, z), 0.72, 8)
        m.tube(STEEL, (32, 41, z), (41.5, 40, z), 0.72, 8)
        m.box(PLATE, (33, 40.6, z - 1.5), (43, 42.6, z + 1.5), 0.3, 0.8, label="clavicle wing")
    for y, z in ((36.6, 31), (40.2, 31), (36.6, 41), (40.2, 41)):
        _piston(m, (33, y, z), (40.2, y + 0.5, z), 0.38)
    for z in (30.5, 33.0, 39.0, 41.5):
        m.box(GRAPHITE, (45.75, 36.8, z - 0.55), (46.15, 39.2, z + 0.55), 0.08, label="breast vent recess")
        for y in (37.1, 37.75, 38.4):
            m.box(COPPER, (46.05, y, z - 0.48), (46.32, y + 0.18, z + 0.48), label="breast vent slat")
    m.role = 5
    m.cylinder(GLASS, 0, 46.1, 46.5, 39.7, 36, 1.15, 8, 0.08, "chest sensor bezel")
    m.cylinder(DISPLAY, 0, 46.42, 46.72, 39.7, 36, 0.67, 8, label="chest technical jewel")
    m.role = 1
    for z in (32.2, 39.8):
        _bolt(m, 0, 46.0, 1, 41.0, z, 0.18)
        _bolt(m, 0, 46.0, 1, 37.0, z, 0.18)

    m.extrusion(GRAPHITE, 1, 37, 40.5, [(22.8, 34.5), (23.5, 33.5), (31, 34), (32, 40), (29, 43), (22.8, 42.5)], 0.4, "port shoulder spar")
    m.extrusion(GRAPHITE, 1, 37, 40.5, [(16, 35), (18, 33.5), (23.5, 33.5), (23.5, 39.2), (17, 39.2)], 0.4, "port shoulder rear spar")
    m.extrusion(GRAPHITE, 1, 37, 40.5, [(40, 34), (41, 33.5), (49.5, 33.5), (50.2, 34.5), (50.2, 42.5), (43, 43)], 0.4, "starboard shoulder spar")
    m.extrusion(GRAPHITE, 1, 37, 40.5, [(49.5, 33.5), (54, 33.5), (56, 35), (55, 39.2), (49.5, 39.2)], 0.4, "starboard shoulder rear spar")
    m.box(PLATE, (34, 40.3, 17), (42.5, 41.5, 29), 0.25, 1.4, label="port spar armour")
    m.box(IVORY, (34, 40.3, 43), (42.5, 41.5, 55), 0.25, 1.4, label="starboard spar armour")
    for z in (20, 52):
        m.member("gun_hardpoint" if z == 20 else "tool_hardpoint", parent="cuirass", pads=4, faces=9)
        m.role = 4
        m.box(GRAPHITE, (39, 36, z - 2), (44, 41, z + 3), 0.35, 0.8, axis=0, label="load bearing weapon mount")
        m.role = 1
        m.barrel((40, 37, z - 1), (43, 40, z + 2), axis=0)


def _spaulders(m):
    m.member("gun_mantle", parent="gun_hardpoint", pads=3, faces=9)
    m.cylinder(GRAPHITE, 2, 12, 18.2, 41, 39, 4.65, 12, 0.2, "gun shoulder drum")
    m.cylinder(PLATE, 2, 9.8, 12.4, 41, 39, 4.8, 12, 0.18, "windcut shoulder escutcheon")
    m.cylinder(STEEL, 2, 9.5, 10.1, 41, 39, 2.85, 12, 0.08, "gun shoulder hub")
    _cap_bolts(m, 2, 9.8, -1, 41, 39, 3.75, 6)
    m.extrusion(
        PLATE,
        1,
        41.8,
        44.1,
        [(9.8, 36), (13, 32.5), (23.5, 32.5), (27, 37), (23.5, 44.5), (17, 45.7), (11, 43)],
        0.35,
        "swept gun spaulder",
    )
    m.extrusion(IVORY, 1, 42.7, 43.8, [(13, 40.5), (16, 38), (24, 38.5), (23, 43.5), (18, 45)], 0.18, "spaulder leading blade")
    m.box(GRAPHITE, (31.8, 40.4, 15), (35, 42.2, 25), 0.25, 1.0, label="spaulder rear hinge")
    for x in (34.5, 36.5, 38.5):
        m.box(COPPER, (x, 43.6, 13.5), (x + 0.65, 44.35, 20), 0.1, label="spaulder crest rib")
    m.tube(ENERGY, (33.5, 42.1, 12), (40.5, 43.6, 12), 0.22, 8)
    m.tube(STEEL, (32.8, 40.8, 23.5), (39, 44, 23.5), 0.38, 8)

    m.member("tool_mantle", parent="tool_hardpoint", pads=3, faces=9)
    m.cylinder(GRAPHITE, 2, 54.8, 60, 41, 39, 4.65, 12, 0.2, "tool shoulder drum")
    m.cylinder(IVORY, 2, 59.6, 62.2, 41, 39, 4.8, 12, 0.18, "tool shoulder escutcheon")
    m.cylinder(STEEL, 2, 61.9, 62.5, 41, 39, 2.85, 12, 0.08, "tool shoulder hub")
    _cap_bolts(m, 2, 62.2, 1, 41, 39, 3.75, 6)
    m.extrusion(
        PLATE,
        1,
        41.5,
        44.5,
        [(45, 37), (48, 33), (58.5, 33), (62.2, 36), (62.2, 42), (58, 45.5), (47, 45)],
        0.35,
        "tool spaulder",
    )
    m.box(IVORY, (36.5, 44.1, 49), (44.2, 44.9, 59.5), 0.2, 1.3, label="tool spaulder ivory crown")
    for x in (34, 36, 38, 40):
        m.box(GRAPHITE, (x, 42, 58.5), (x + 0.75, 44.2, 61.5), 0.12, label="tool shoulder radiator")
        m.box(COPPER, (x + 0.12, 43, 61.2), (x + 0.62, 43.5, 61.75), label="radiator end cap")
    m.tube(ENERGY, (35.0, 42.1, 60.5), (42.5, 43.6, 60.5), 0.22, 8)
    m.box(ORANGE, (40.5, 44.7, 51), (43.5, 45.05, 53), 0.08, label="builder identification")


def _reactor(m, left):
    name = "reactor_l" if left else "reactor_r"
    z = 28 if left else 44
    m.member(name, parent="cuirass", pads=3, faces=9)
    m.role = 1
    m.cylinder(GRAPHITE, 0, 27, 34, 38.5, z, 3.25, 16, 0.22, "back reactor")
    m.cylinder(COPPER, 0, 27.2, 28.1, 38.5, z, 3.65, 16, 0.12, "reactor containment ring")
    m.cylinder(STEEL, 0, 27, 27.65, 38.5, z, 2.85, 12, 0.08, "reactor turbine")
    m.cylinder(ENERGY, 0, 27, 27.3, 38.5, z, 1.7, 12, label="reactor jewel")
    for x in (28.2, 29.3, 30.4, 31.5, 32.6):
        m.box(SLATE, (x, 41.25, z - 1.25), (x + 0.48, 43.0, z + 1.25), 0.08, label="reactor heat fin")
        m.box(GRAPHITE, (x, 34.9, z - 1.0), (x + 0.48, 35.8, z + 1.0), 0.08, label="reactor lower fin")
    for dz in (-2.65, 2.65):
        m.tube(COPPER, (28, 38.5, z + dz), (33.5, 38.5, z + dz), 0.3, 8)
        m.tube(ENERGY, (29, 40.2, z + dz * 0.65), (33.5, 40.2, z + dz * 0.65), 0.18, 8)
    _cap_bolts(m, 0, 27.15, -1, 38.5, z, 2.35, 6)


def _helm(m):
    m.member("helm", parent="cuirass", pads=3, faces=9)
    m.cylinder(STEEL, 1, 41, 43.2, 36, 38, 2.65, 12, 0.15, "armoured neck")
    m.cylinder(RUBBER, 1, 41.4, 42.2, 36, 38, 3.0, 12, 0.1, "neck seal")
    m.box(GRAPHITE, (34, 42, 32), (44, 45.2, 40), 0.5, 2.0, label="faceted helm")
    m.box(IVORY, (42.1, 42.35, 33), (44.6, 44.75, 39), 0.28, 1.25, label="asymmetric face")
    m.box(PLATE, (34, 45.05, 33), (42, 45.85, 39), 0.18, 1.5, label="crown crest")
    m.extrusion(PLATE, 0, 43.8, 44.75, [(42.1, 32.8), (44.7, 34), (44.7, 38), (42.1, 39.2)], 0.12, "brow armour")
    m.role = 5
    m.cylinder(GRAPHITE, 0, 44.0, 44.45, 43.55, 34.45, 1.45, 12, 0.08, "primary optic guard")
    m.cylinder(GLASS, 0, 44.35, 44.85, 43.55, 34.45, 1.12, 12, 0.06, "primary optic")
    m.cylinder(DISPLAY, 0, 44.8, 45.05, 43.55, 34.45, 0.63, 8, label="primary optic jewel")
    m.cylinder(GRAPHITE, 0, 44.2, 44.55, 43.9, 38.0, 0.78, 8, label="secondary optic guard")
    m.cylinder(OPTIC, 0, 44.5, 44.85, 43.9, 38.0, 0.43, 8, label="secondary optic")
    m.role = 1
    for z in (32.5, 39.5):
        m.tube(COPPER, (35, 42.4, z), (41.8, 43, z), 0.3, 8)
        m.box(ORANGE, (38, 43.1, z - 0.25), (41, 43.55, z + 0.25), 0.08, label="helmet cheek mark")
    for i in range(5):
        z = 32.8 + i * 1.6
        end_x = 29.5 + abs(2 - i) * 0.8
        m.tube(GRAPHITE, (35.5, 44.4, z), (32.5, 45.05, z + (i - 2) * 0.2), 0.19, 8)
        m.tube(ENERGY, (32.5, 45.05, z + (i - 2) * 0.2), (end_x, 45.48, z + (i - 2) * 0.35), 0.13, 8)
        m.cylinder(OPTIC, 1, 45.38, 45.62, z + (i - 2) * 0.35, end_x, 0.16, 6, label="antenna tip")
    for z in (34, 38):
        _bolt(m, 0, 44.6, 1, 42.85, z, 0.13, COPPER, 0.16)


def _thigh(m, left):
    side = "l" if left else "r"
    hip = (36, 16, 30 if left else 42)
    knee = (30, 11, 29 if left else 43)
    f = m.segment(f"thigh_{side}", (22, 18, 12), hip, (11, 10, 6), parent=0)
    kz = 5 if left else 7
    f.tube(GRAPHITE, (11, 10, 6), (5, 5, kz), 2.35, 10)
    f.cylinder(GRAPHITE, 2, 2, 10, 11, 10, 3.7, 14, 0.18, "thigh hip bearing")
    f.cylinder(PLATE, 2, 1.2, 2.4, 11, 10, 3.3, 12, 0.12, "thigh upper armour")
    f.cylinder(STEEL, 2, 9.6, 10.8, 11, 10, 3.3, 12, 0.12, "thigh inner bearing")
    f.cylinder(GRAPHITE, 2, 2, 10, 5, 5, 2.7, 12, 0.15, "thigh knee carrier")
    f.cylinder(COPPER, 2, 1.5, 2.2, 5, 5, 2.3, 12, label="knee carrier collar")
    f.tube(PLATE, (9.4, 8.6, 6), (6.2, 6, kz), 3.0, 6)
    f.tube(IVORY, (9.2, 9.1, 5.1), (6.5, 6.7, kz - 0.6), 1.05, 6)
    _piston(f, (10, 9, 2), (5, 5, 2.8), 0.42)
    _piston(f, (10, 9, 10), (5, 5, 9.2), 0.42)
    f.tube(ENERGY, (9.2, 10.2, 3.3), (6, 6.8, 3.3), 0.18, 8)
    f.tube(COPPER, (9.2, 10.2, 8.7), (6, 6.8, 8.7), 0.2, 8)
    _cap_bolts(f, 2, 1.2, -1, 11, 10, 2.45, 6)
    return f, knee


def _knee(m, left, knee):
    side = "l" if left else "r"
    f = m.segment(f"knee_ball_{side}", (12, 12, 12), knee, (6, 6, 6), parent=0, carrier=m.frames[-1])
    f.cylinder(GRAPHITE, 2, 1.4, 10.6, 6, 6, 4.5, 16, 0.25, "knee ball")
    f.cylinder(PLATE, 2, 0.7, 1.8, 6, 6, 4.0, 12, 0.15, "knee outer shield")
    f.cylinder(PLATE, 2, 10.2, 11.3, 6, 6, 4.0, 12, 0.15, "knee inner shield")
    f.cylinder(STEEL, 2, 0.4, 0.95, 6, 6, 2.2, 12, 0.08, "knee outer hub")
    f.cylinder(STEEL, 2, 11.05, 11.6, 6, 6, 2.2, 12, 0.08, "knee inner hub")
    _cap_bolts(f, 2, 0.7, -1, 6, 6, 3.1, 6)
    _cap_bolts(f, 2, 11.3, 1, 6, 6, 3.1, 6)
    f.tube(COPPER, (3, 3, 2), (9, 9, 2), 0.32, 8)
    f.tube(ENERGY, (3, 9, 10), (9, 3, 10), 0.18, 8)
    return f


def _shin(m, left, knee, thigh):
    side = "l" if left else "r"
    ankle = (36, 5, 29 if left else 43)
    f = m.segment(f"shin_{side}", (22, 18, 14), knee, (10, 13, 7), parent=0, carrier=thigh)
    f.tube(GRAPHITE, (10, 13, 7), (16, 7, 7), 2.4, 10)
    f.cylinder(GRAPHITE, 2, 3, 11, 10, 13, 3.0, 12, 0.16, "shin upper bearing")
    f.cylinder(GRAPHITE, 2, 3, 11, 16, 7, 2.8, 12, 0.16, "shin ankle carrier")
    f.tube(PLATE, (11.2, 11.8, 7), (14.8, 8.2, 7), 3.15, 6)
    f.tube(IVORY, (12.1, 11.3, 5.9), (15.3, 8.4, 5.9), 1.1, 6)
    f.tube(SLATE, (10.7, 12.3, 8.8), (14.6, 8.5, 8.8), 1.0, 6)
    _piston(f, (9, 12, 3), (15, 7, 3.8), 0.45)
    _piston(f, (9, 12, 11), (15, 7, 10.2), 0.45)
    f.tube(COPPER, (10.5, 14.8, 4.5), (15.5, 9, 4.5), 0.22, 8)
    f.tube(ENERGY, (11.2, 13.8, 9.5), (15.8, 8.8, 9.5), 0.18, 8)
    f.cylinder(COPPER, 2, 2.6, 3.35, 16, 7, 2.35, 12, label="ankle carrier ring")
    _cap_bolts(f, 2, 3, -1, 16, 7, 1.85, 6)
    return f, ankle


def _ankle(m, left, ankle, shin):
    side = "l" if left else "r"
    f = m.segment(f"ankle_ball_{side}", (10, 10, 10), ankle, (5, 5, 5), parent=0, carrier=shin)
    f.cylinder(GRAPHITE, 2, 1, 9, 5, 5, 3.6, 14, 0.18, "ankle ball")
    f.cylinder(PLATE, 2, 0.4, 1.4, 5, 5, 3.25, 12, 0.12, "ankle outer guard")
    f.cylinder(STEEL, 2, 8.6, 9.6, 5, 5, 3.25, 12, 0.12, "ankle inner guard")
    f.cylinder(COPPER, 2, 0.25, 0.65, 5, 5, 1.8, 12, label="ankle hub")
    _cap_bolts(f, 2, 0.4, -1, 5, 5, 2.45, 6)
    _cap_bolts(f, 2, 9.6, 1, 5, 5, 2.45, 6)
    f.tube(ENERGY, (2.5, 5, 1.2), (7.5, 5, 1.2), 0.17, 8)
    return f


def _foot(m, left, ankle, shin):
    side = "l" if left else "r"
    f = m.segment(f"foot_{side}", (20, 6, 14), ankle, (9, 5, 7), parent=0, carrier=shin)
    f.box(RUBBER, (1, 0, 1), (19, 1.25, 13), 0.25, 1.2, label="ground sole")
    f.extrusion(
        PLATE,
        1,
        0.8,
        4.8,
        [(1, 4), (1, 15), (4, 19), (11, 19), (13, 16), (13, 3), (10, 1), (4, 1)],
        0.35,
        "monarch foot",
    )
    f.box(IVORY, (13, 2.4, 2.5), (19, 4.4, 11.5), 0.25, 1.0, label="toe armour")
    f.cylinder(GRAPHITE, 1, 3.6, 6, 7, 9, 3.2, 14, 0.18, "ankle cup")
    f.cylinder(STEEL, 1, 4.2, 5.0, 7, 9, 2.45, 12, 0.1, "ankle cup race")
    for z in (2.2, 5.7, 9.2):
        f.box(GRAPHITE, (17, 1.2, z), (19.8, 2.6, z + 2.0), 0.18, 0.35, label="toe claw")
        f.box(COPPER, (19.2, 1.45, z + 0.25), (19.9, 2.25, z + 1.75), 0.1, label="toe wear cap")
    for z in (3.5, 10.5):
        _bolt(f, 1, 4.4, 1, z, 16, 0.18)
        _bolt(f, 1, 4.8, 1, z, 6, 0.18)
        _bolt(f, 0, 19, 1, 3.1, z, 0.16, ALLOY, 0.18)
    for x in (3.5, 6, 8.5):
        f.box(SLATE, (x, 4.5, 2), (x + 0.65, 5.15, 12), 0.1, label="instep traction rib")
    f.tube(ENERGY, (2.5, 3.3, 3), (2.5, 3.3, 11), 0.18, 8)
    return f


def _leg(m, left):
    thigh, knee = _thigh(m, left)
    knee_ball = _knee(m, left, knee)
    shin, ankle = _shin(m, left, knee, thigh)
    ankle_ball = _ankle(m, left, ankle, shin)
    foot = _foot(m, left, ankle, shin)
    m.leg(
        hip=(36, 16, 30 if left else 42),
        knee=knee,
        ankle=ankle,
        thigh=thigh,
        knee_ball=knee_ball,
        shin=shin,
        ankle_ball=ankle_ball,
        foot=foot,
        support=0 if left else 1,
        phase=0,
    )


def _upper_arm(m, gun):
    name = "gun" if gun else "tool"
    upper = m.segment(
        f"{name}_upper",
        (10, 5, 5),
        (43, 38, 20 if gun else 52),
        (0, 2, 2),
        parent=0,
        rot=(0, 0, 0),
        turret=True,
    )
    upper.cylinder(STEEL, 0, 0, 1.5, 2, 2, 1.95, 12, 0.12, "shoulder pivot")
    upper.box(GRAPHITE, (0.8, 0.5, 0.45), (9.2, 4.5, 4.55), 0.3, 0.75, axis=0, label="upper arm frame")
    upper.box(PLATE if gun else IVORY, (2, 3.55, 0.45), (8.2, 4.9, 4.55), 0.22, 0.75, label="upper arm armour")
    upper.cylinder(GRAPHITE, 0, 8, 10, 2, 2, 1.8, 12, 0.12, "elbow carrier")
    _piston(upper, (1.5, 1.1, 1), (8.4, 1.4, 1), 0.32)
    _piston(upper, (1.5, 1.1, 4), (8.4, 1.4, 4), 0.32)
    upper.tube(ENERGY if gun else COPPER, (2.2, 4.35, 2), (7.5, 4.35, 2), 0.18, 8)
    _cap_bolts(upper, 0, 9.74, 1, 2, 2, 1.25, 4)
    upper.box(ORANGE, (4.2, 4.75, 1.1), (6.4, 4.98, 3.9), 0.06, label="arm identification")
    return upper


def _elbow(m, gun, upper):
    name = "gun" if gun else "tool"
    f = m.segment(
        f"{name}_elbow",
        (8, 8, 8),
        (8, 2, 2),
        (4, 4, 4),
        parent=upper,
        rot=(0, 0, 0),
        turret=True,
    )
    f.cylinder(GRAPHITE, 2, 0.8, 7.2, 4, 4, 3.55, 16, 0.2, "elbow main bearing")
    f.cylinder(PLATE if gun else IVORY, 2, 0.25, 1.2, 4, 4, 3.2, 12, 0.12, "elbow outer shield")
    f.cylinder(STEEL, 2, 6.8, 7.75, 4, 4, 3.2, 12, 0.12, "elbow inner shield")
    f.cylinder(COPPER, 2, 0.1, 0.5, 4, 4, 1.8, 12, label="elbow outer hub")
    f.cylinder(RUBBER, 2, 3.2, 4.8, 4, 4, 3.62, 16, 0.08, "elbow gaiter")
    _cap_bolts(f, 2, 0.25, -1, 4, 4, 2.45, 6)
    _cap_bolts(f, 2, 7.75, 1, 4, 4, 2.45, 6)
    _piston(f, (1.5, 1.5, 1.2), (6.5, 6.5, 1.2), 0.34)
    _piston(f, (1.5, 6.5, 6.8), (6.5, 1.5, 6.8), 0.34)
    return f


def _forearm(m, gun, elbow):
    name = "gun" if gun else "tool"
    f = m.segment(
        f"{name}_lower",
        (9, 5, 5),
        (4, 4, 4),
        (0, 2, 2),
        parent=elbow,
        rot=(0, 0, 0),
        turret=True,
    )
    f.cylinder(STEEL, 0, 0, 1.4, 2, 2, 1.9, 12, 0.12, "forearm rear pivot")
    f.box(GRAPHITE, (0.7, 0.45, 0.4), (9, 4.55, 4.6), 0.28, 0.75, axis=0, label="forearm load frame")
    f.box(PLATE if gun else IVORY, (2, 3.5, 0.35), (8.3, 4.9, 4.65), 0.22, 0.8, label="forearm top shell")
    f.cylinder(GRAPHITE, 0, 7.8, 9, 2, 2, 1.75, 12, 0.1, "wrist carrier")
    _piston(f, (1, 1, 1), (8, 1.2, 1), 0.3)
    _piston(f, (1, 1, 4), (8, 1.2, 4), 0.3)
    for x in (2.4, 3.7, 5.0, 6.3):
        f.box(COPPER if gun else SLATE, (x, 4.45, 1.25), (x + 0.45, 5.0, 3.75), 0.08, label="forearm cooling rib")
    f.tube(ENERGY, (1.8, 4.1, 0.65), (7.4, 4.1, 0.65), 0.17, 8)
    _cap_bolts(f, 0, 8.74, 1, 2, 2, 1.2, 4)
    return f


def _gauntlet(m, lower):
    f = m.segment(
        "gun_wrist",
        (11, 6, 9),
        (8, 2, 2),
        (0, 3, 4),
        parent=lower,
        rot=(0, 0, 0),
        turret=True,
    )
    f.cylinder(STEEL, 0, 0, 1.6, 3, 4, 2.35, 12, 0.15, "gun wrist bearing")
    f.box(GRAPHITE, (0.8, 0.8, 0.7), (4.0, 5.3, 8.3), 0.3, 1.0, axis=0, label="gauntlet receiver")
    f.role = 4
    f.box(GRAPHITE, (1.2, 1.4, 2.4), (11, 5.4, 6.6), 0.25, 0.6, axis=0, label="energy weapon breech")
    f.barrel((4, 2, 3), (11, 5, 6), axis=0)
    for x in (4.4, 6.2, 8.0):
        f.cylinder(COPPER, 0, x, x + 0.35, 3.5, 4.5, 2.25, 12, 0.06, "capacitor collar")
        f.cylinder(ENERGY, 0, x + 0.3, x + 0.72, 3.5, 4.5, 2.05, 12, 0.06, "luminous capacitor")
    f.cylinder(GRAPHITE, 0, 9.5, 11, 3.5, 4.5, 2.3, 12, 0.12, "muzzle cage")
    f.cylinder(DISPLAY, 0, 10.65, 11, 3.5, 4.5, 1.1, 12, label="muzzle jewel")
    f.role = 1
    for z in (1.2, 7.8):
        f.tube(STEEL, (3.5, 3.5, z), (10.55, 3.5, z), 0.43, 8)
        f.cylinder(COPPER, 0, 10.3, 11, 3.5, z, 0.55, 8, 0.06, "muzzle prong")
        f.tube(ENERGY, (3.6, 3.95, z), (9.6, 3.95, z), 0.16, 8)
    for x in (2.0, 3.2, 4.4, 5.6):
        f.box(SLATE, (x, 5.15, 3.6), (x + 0.5, 5.95, 5.4), 0.08, label="gauntlet heat fin")
        f.box(GRAPHITE, (x, 0.05, 3.8), (x + 0.5, 1.55, 5.2), 0.08, label="gauntlet lower fin")
    f.box(PLATE, (1.0, 4.7, 0.55), (5.0, 5.65, 2.0), 0.18, 0.45, label="gauntlet heraldic plate")
    f.box(ORANGE, (1.4, 5.5, 0.8), (3.8, 5.78, 1.5), 0.06, label="gauntlet warning stripe")
    _cap_bolts(f, 0, 1.0, -1, 3.05, 4.5, 1.85, 6)
    return f


def _construction_wrist(m, lower):
    f = m.segment(
        "tool_wrist",
        (11, 6, 9),
        (8, 2, 2),
        (0, 3, 4),
        parent=lower,
        rot=(0, 0, 0),
        turret=True,
    )
    f.cylinder(STEEL, 0, 0, 2, 3, 4, 2.4, 12, 0.15, "construction wrist bearing")
    f.box(GRAPHITE, (1.4, 0.75, 1), (6.5, 5.45, 8), 0.3, 1.0, axis=0, label="articulated palm")
    f.box(IVORY, (2.0, 4.65, 1.3), (6.1, 5.8, 7.7), 0.22, 0.9, label="palm armour")
    f.box(PLATE, (1.1, 1.0, 3.0), (4.0, 1.65, 6.0), 0.15, 0.6, label="palm team plate")
    for z, inward in ((1.6, 1), (7.0, -1)):
        f.tube(GRAPHITE, (4.8, 3, z), (7.2, 3, z), 0.72, 8)
        f.cylinder(COPPER, 2, z - 0.75, z + 0.75, 7.2, 3, 1.0, 12, 0.08, "claw knuckle")
        f.tube(ALLOY, (7.2, 3, z), (9.5, 2.1, z + inward * 0.8), 0.55, 8)
        f.extrusion(
            COPPER,
            0,
            9.3,
            11,
            [(1.55, z + inward * 0.45), (2.75, z + inward * 0.55), (2.0, z + inward * 1.55)],
            0.08,
            "opposing claw tip",
        )
        _bolt(f, 2, z - 0.75, -1, 7.2, 3, 0.24, ALLOY, 0.18)
        f.tube(ENERGY, (3.0, 3.8, z), (6.4, 3.8, z), 0.15, 8)
    f.tube(GRAPHITE, (5, 4.3, 4.5), (7.7, 4.7, 4.5), 0.65, 8)
    f.cylinder(STEEL, 2, 3.8, 5.2, 7.7, 4.7, 0.85, 12, 0.08, "central claw joint")
    f.tube(ALLOY, (7.7, 4.7, 4.5), (9.7, 4.1, 4.5), 0.48, 8)
    f.extrusion(COPPER, 0, 9.45, 11, [(3.55, 3.95), (4.95, 4.15), (4.0, 5.15)], 0.08, "central claw tip")
    f.role = 5
    f.box(GLASS, (6.15, 4.25, 3.65), (6.65, 5.15, 5.35), 0.12, 0.35, axis=0, label="construction scanner")
    f.box(DISPLAY, (6.6, 4.5, 4.05), (6.85, 4.95, 4.95), 0.06, label="scanner jewel")
    f.role = 1
    for z in (2.2, 6.8):
        _piston(f, (1.5, 1.3, z), (5.7, 1.6, z), 0.28)
        _bolt(f, 1, 5.8, 1, z, 4.0, 0.17, ALLOY, 0.18)
    f.box(ORANGE, (2.7, 5.7, 2), (5.4, 5.95, 3), 0.06, label="builder saffron stripe")
    return f


def _arm(m, gun):
    upper = _upper_arm(m, gun)
    elbow = _elbow(m, gun, upper)
    lower = _forearm(m, gun, elbow)
    if gun:
        return _gauntlet(m, lower)
    return _construction_wrist(m, lower)


def build():
    m = Model(
        kind="Commander",
        size=(72, 48, 72),
        mm=200,
        core=(32, 22, 32, 8),
        split=34,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    _chassis(m)
    _crown(m)
    _spaulders(m)
    _reactor(m, True)
    _reactor(m, False)
    _helm(m)

    _leg(m, True)
    _leg(m, False)
    _arm(m, True)
    _arm(m, False)
    return m
