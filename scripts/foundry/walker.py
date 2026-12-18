from math import cos, pi, sin

from foundry.form import Model
from meridian import (
    PLATE,
    GRAPHITE,
    OPTIC,
    RUBBER,
    CORE,
    STEEL,
    ENERGY,
    IVORY,
    ORANGE,
    COPPER,
    GLASS,
    DISPLAY,
    ALLOY,
    SLATE,
)

DECK_Y = (36, 46, 56, 66)
DECK_Z = (22, 58, 22, 58)


def stud_ring(f, axis, low, high, a, b, radius, count=6, mat=ALLOY):
    for i in range(count):
        angle = 2 * pi * i / count
        f.cylinder(
            mat,
            axis,
            low,
            high,
            a + radius * cos(angle),
            b + radius * sin(angle),
            0.17,
            6,
            label="locking bolt",
        )


def joint(f):
    f.cylinder(GRAPHITE, 2, 0.5, 7.5, 4, 4, 3.05, 12, 0.15)
    f.cylinder(STEEL, 2, 0, 8, 4, 4, 1.9, 12, 0.12)
    f.cylinder(PLATE, 2, 0.7, 1.55, 4, 4, 3.3, 8, 0.12)
    f.cylinder(PLATE, 2, 6.45, 7.3, 4, 4, 3.3, 8, 0.12)
    f.cylinder(IVORY, 2, 0.08, 0.72, 4, 4, 2.65, 12, 0.08)
    f.cylinder(IVORY, 2, 7.28, 7.92, 4, 4, 2.65, 12, 0.08)
    f.cylinder(OPTIC, 2, 0, 0.12, 4, 4, 1.15, 12)
    f.cylinder(OPTIC, 2, 7.88, 8, 4, 4, 1.15, 12)
    stud_ring(f, 2, 0.02, 0.22, 4, 4, 2.15, 4)
    stud_ring(f, 2, 7.78, 7.98, 4, 4, 2.15, 4)


def hydraulic_sleeve(f, p, q, radius):
    a = tuple(p[i] * 0.9 + q[i] * 0.1 for i in range(3))
    b = tuple(p[i] * 0.66 + q[i] * 0.34 for i in range(3))
    c = tuple(p[i] * 0.32 + q[i] * 0.68 for i in range(3))
    d = tuple(p[i] * 0.12 + q[i] * 0.88 for i in range(3))
    e = tuple(p[i] * 0.69 + q[i] * 0.31 for i in range(3))
    g = tuple(p[i] * 0.62 + q[i] * 0.38 for i in range(3))
    f.tube(GRAPHITE, a, b, radius + 0.28, 8)
    f.tube(PLATE, b, c, radius + 0.4, 8)
    f.tube(IVORY, c, d, radius + 0.3, 8)
    f.tube(COPPER, e, g, radius + 0.48, 8)


def thigh(f, side):
    knee_z = 7 + 2 * side
    f.tube(GRAPHITE, (9, 9, 7), (3, 4, knee_z), 2.2, 10)
    f.tube(STEEL, (9.4, 9.2, 7.7), (3.4, 4.2, knee_z + 0.7), 1.25, 10)
    f.tube(PLATE, (8.4, 8.5, 7), (4.0, 5.0, knee_z), 2.75, 6)
    f.tube(IVORY, (7.7, 8.0, 7 - side * 0.5), (4.8, 5.6, knee_z - side * 0.4), 2.8, 6)
    f.tube(GRAPHITE, (9, 9, 7), (8.1, 8.1, 7 - side * 0.3), 2.5, 10)
    f.tube(GRAPHITE, (4.1, 5.1, knee_z), (3, 4, knee_z), 2.45, 10)
    piston_lines = (
        ((9.8, 9.8, 7 + 2.5 * side), (3.8, 4.8, 7 + 2.5 * side), 0.5),
        ((9.4, 7.4, 7 - 2.0 * side), (3.6, 3.5, knee_z - 1.5 * side), 0.48),
        ((8.8, 10.5, 6.2), (3.4, 5.5, knee_z - 0.8), 0.44),
    )
    for p, q, radius in piston_lines:
        f.tube(ALLOY, p, q, radius, 8)
    for p, q, radius in piston_lines:
        a = tuple(p[i] * 0.65 + q[i] * 0.35 for i in range(3))
        b = tuple(p[i] * 0.48 + q[i] * 0.52 for i in range(3))
        f.tube(COPPER, a, b, radius + 0.18, 8)
    f.tube(ENERGY, (9.7, 8.7, 7 - 1.7 * side), (3.7, 4.2, knee_z - 1.1 * side), 0.24, 8)
    f.tube(ORANGE, (8.7, 10.1, 7.8), (4.0, 5.4, knee_z + 0.6), 0.2, 6)
    for p, q, radius in piston_lines:
        hydraulic_sleeve(f, p, q, radius)
    outer_profile = [(8.0, 10.5), (10.5, 8.8), (4.0, 3.2), (2.0, 5.2)]
    tier_profile = [(8.1, 9.8), (9.5, 8.9), (4.1, 4.4), (3.0, 5.3)]
    if side < 0:
        outer_z = (3.7, 4.5)
        tier_z = (3.05, 3.75)
        skin_z = 2.95
        lock_z = (2.75, 3.15)
    else:
        outer_z = (9.5, 10.3)
        tier_z = (10.25, 10.95)
        skin_z = 11.05
        lock_z = (10.85, 11.25)
    f.extrusion(IVORY, 2, outer_z[0], outer_z[1], outer_profile, 0.12, "thigh shield")
    f.extrusion(PLATE, 2, tier_z[0], tier_z[1], tier_profile, 0.1, "thigh tier")
    f.tube(COPPER, (8.4, 9.2, skin_z), (3.8, 5.0, skin_z), 0.22, 6)
    f.tube(DISPLAY, (8.0, 8.8, skin_z - 0.12 * side), (4.0, 5.2, skin_z - 0.12 * side), 0.16, 6)
    f.cylinder(ALLOY, 2, lock_z[0], lock_z[1], 8.7, 9.1, 0.3, 6, 0.04, "thigh lock")


def shin(f, side):
    f.tube(GRAPHITE, (4, 11, 6), (10, 4, 6), 2.15, 10)
    f.tube(STEEL, (4.4, 11, 6.7), (10.4, 4, 6.7), 1.2, 10)
    f.tube(PLATE, (4.8, 10.2, 6), (9.1, 5.0, 6), 2.7, 6)
    f.tube(IVORY, (5.5, 9.5, 6 - 0.45 * side), (9.5, 4.8, 6 - 0.45 * side), 2.72, 6)
    f.tube(GRAPHITE, (4, 11, 6), (4.9, 10, 6), 2.45, 10)
    f.tube(GRAPHITE, (9.1, 5, 6), (10, 4, 6), 2.4, 10)
    piston_lines = (
        ((2.8, 10.5, 8.1), (8.8, 3.5, 8.1), 0.5),
        ((5.3, 10.4, 3.8), (11.3, 3.4, 3.8), 0.48),
        ((3.0, 10.0, 6.0 + side), (9.0, 3.0, 6.0 + side), 0.42),
    )
    for p, q, radius in piston_lines:
        f.tube(ALLOY, p, q, radius, 8)
    for p, q, radius in piston_lines:
        a = tuple(p[i] * 0.7 + q[i] * 0.3 for i in range(3))
        b = tuple(p[i] * 0.5 + q[i] * 0.5 for i in range(3))
        f.tube(COPPER, a, b, radius + 0.17, 8)
    f.tube(ENERGY, (3.0, 10.7, 7.6), (9.1, 4.0, 7.6), 0.24, 8)
    f.tube(SLATE, (5.0, 10.8, 4.4), (10.8, 4.1, 4.4), 0.3, 8)
    for p, q, radius in piston_lines:
        hydraulic_sleeve(f, p, q, radius)
    outer_profile = [(2.8, 10.0), (4.0, 12.2), (11.4, 4.8), (10.0, 2.8)]
    tier_profile = [(3.7, 10.2), (4.5, 11.4), (10.5, 5.0), (9.8, 3.9)]
    if side < 0:
        outer_z = (2.65, 3.45)
        tier_z = (2.0, 2.7)
        skin_z = 1.9
        lock_z = (1.65, 2.1)
    else:
        outer_z = (8.55, 9.35)
        tier_z = (9.3, 10.0)
        skin_z = 10.1
        lock_z = (9.9, 10.35)
    f.extrusion(IVORY, 2, outer_z[0], outer_z[1], outer_profile, 0.12, "shin shield")
    f.extrusion(PLATE, 2, tier_z[0], tier_z[1], tier_profile, 0.1, "shin tier")
    f.tube(COPPER, (4.1, 10.8, skin_z), (10.0, 4.2, skin_z), 0.22, 6)
    f.tube(DISPLAY, (4.5, 10.4, skin_z - 0.12 * side), (9.8, 4.7, skin_z - 0.12 * side), 0.16, 6)
    f.cylinder(ALLOY, 2, lock_z[0], lock_z[1], 4.5, 10.5, 0.3, 6, 0.04, "shin lock")


def foot(f, side):
    lower_profile = [
        (0, 1),
        (2, 0),
        (25, 0),
        (30, 2),
        (30, 3),
        (18, 5),
        (6, 5),
        (0, 3),
    ]
    toe_profile = [
        (15, 0.6),
        (28, 0.6),
        (30, 1.6),
        (30, 3),
        (24, 4),
        (17, 3.6),
    ]
    f.extrusion(GRAPHITE, 2, 1, 15, lower_profile, 0.25, "load bearing foot")
    f.box(RUBBER, (1, 0, 1), (28, 0.8, 15), 0.18, 1.5, 1, "continuous sole")
    f.extrusion(PLATE, 2, 0.5, 15.5, toe_profile, 0.2, "heraldic toe")
    f.box(IVORY, (0, 0.8, 3), (10, 4.8, 13), 0.3, 1.6, 1, "heel armour")
    f.cylinder(GRAPHITE, 1, 2.8, 5, 8, 10, 3, 12, 0.15, "ankle socket")
    f.cylinder(STEEL, 1, 3.8, 5, 8, 10, 2, 12, 0.1, "ankle trunnion")
    f.box(ENERGY, (18, 1.3, 0), (27, 2.3, 0.65), 0.08, 0.25, 0, "toe light")
    f.box(ENERGY, (18, 1.3, 15.35), (27, 2.3, 16), 0.08, 0.25, 0, "toe light")
    for z in (2, 7, 12):
        f.box(SLATE, (23, 2.0, z), (29, 2.8, z + 1.2), 0.1, 0.25, 0, "toe inset")
    for x in (3, 8, 13, 18, 23):
        f.box(RUBBER, (x, 0, 0.5), (x + 2.2, 0.65, 15.5), 0.1, 0.35, 1, "ground tread")
    f.tube(COPPER, (3, 3.0, 4), (9, 4.1, 6), 0.48, 8)
    f.tube(COPPER, (3, 3.0, 12), (9, 4.1, 10), 0.48, 8)
    for z in (4.2, 11.8):
        for x in (3.0, 7.5):
            f.cylinder(ALLOY, 1, 4.65, 5, z, x, 0.22, 6, label="heel lock")
    claw_profile = [(16, 2.9), (24, 4.1), (29.7, 2.7), (27, 2.1)]
    ridge_profile = [(23, 3.75), (25, 4.35), (29.6, 2.75), (28.4, 2.55)]
    for z in (0.8, 5.9, 11.0):
        f.extrusion(IVORY, 2, z, z + 4.0, claw_profile, 0.1, "toe claw plate")
        f.extrusion(COPPER, 2, z + 0.35, z + 3.65, ridge_profile, 0.08, "toe claw ridge")
    stabilizer_profile = [(2, 0.55), (9, 4.6), (18, 3.7), (22, 0.55)]
    f.extrusion(PLATE, 2, 0, 0.8, stabilizer_profile, 0.12, "lateral stabilizer")
    f.extrusion(PLATE, 2, 15.2, 16, stabilizer_profile, 0.12, "lateral stabilizer")
    f.box(PLATE, (1, 4.55, 4), (8.5, 5, 12), 0.1, 0.5, 1, "heel tier")
    f.box(COPPER, (2, 4.85, 6), (7.5, 5, 10), 0.06, 0.35, 1, "heel crest")
    f.tube(DISPLAY, (9, 3.8, 2), (20, 2.8, 2), 0.18, 6)
    f.tube(DISPLAY, (9, 3.8, 14), (20, 2.8, 14), 0.18, 6)
    f.box(ENERGY, (28.8, 1.5, 0.15), (30, 2.1, 0.65), 0.05, 0.12, 0, "claw tip")
    f.box(ENERGY, (28.8, 1.5, 15.35), (30, 2.1, 15.85), 0.05, 0.12, 0, "claw tip")


def make_leg(m, hip, knee, ankle, support, side, suffix):
    thigh_frame = m.segment(
        f"thigh_{suffix}",
        (16, 12, 14),
        hip,
        (9, 9, 7),
        parent=0,
        rot=(0, 0, 0),
        pads=4,
        faces=6,
    )
    thigh(thigh_frame, side)
    knee_ball = m.segment(
        f"knee_{suffix}",
        (8, 8, 8),
        knee,
        (4, 4, 4),
        parent=0,
        rot=(0, 0, 0),
        carrier=thigh_frame.index,
        pads=4,
        faces=6,
    )
    joint(knee_ball)
    shin_frame = m.segment(
        f"shin_{suffix}",
        (16, 14, 12),
        knee,
        (4, 11, 6),
        parent=0,
        rot=(0, 0, 0),
        carrier=thigh_frame.index,
        pads=4,
        faces=6,
    )
    shin(shin_frame, side)
    ankle_ball = m.segment(
        f"ankle_{suffix}",
        (8, 8, 8),
        ankle,
        (4, 4, 4),
        parent=0,
        rot=(0, 0, 0),
        carrier=shin_frame.index,
        pads=4,
        faces=6,
    )
    joint(ankle_ball)
    foot_frame = m.segment(
        f"foot_{suffix}",
        (30, 5, 16),
        ankle,
        (10, 4, 8),
        parent=0,
        rot=(0, 0, 0),
        carrier=shin_frame.index,
        pads=4,
        faces=8,
    )
    foot(foot_frame, side)
    m.leg(
        hip,
        knee,
        ankle,
        thigh_frame.index,
        shin_frame.index,
        foot_frame.index,
        support,
        knee_ball=knee_ball.index,
        ankle_ball=ankle_ball.index,
        phase=0,
    )


def chassis(m):
    m.box(GRAPHITE, (33, 12, 33), (47, 22, 47), 0.4, 3, 1, "pelvis")
    m.box(PLATE, (31, 14, 35), (49, 20, 45), 0.35, 2.5, 0, "hip cuirass")
    m.box(COPPER, (48.6, 15.2, 38.8), (49.6, 18.8, 41.2), 0.12, 0.45, 0, "command keel")
    m.box(IVORY, (35, 11, 35), (45, 14, 45), 0.25, 1.5, 1, "ventral keel")
    for z in (32, 48):
        m.cylinder(GRAPHITE, 2, z - 4, z + 4, 40, 16, 4.4, 12, 0.2, "hip bearing")
        m.cylinder(STEEL, 2, z - 4.6, z + 4.6, 40, 16, 3.1, 12, 0.12, "hip axle")
        m.cylinder(PLATE, 2, z - 4.8, z - 3.6, 40, 16, 3.8, 8, 0.12, "hip armour")
        m.cylinder(PLATE, 2, z + 3.6, z + 4.8, 40, 16, 3.8, 8, 0.12, "hip armour")
        m.cylinder(OPTIC, 2, z - 4.9, z - 4.75, 40, 16, 1.25, 12, label="hip telltale")
        m.cylinder(OPTIC, 2, z + 4.75, z + 4.9, 40, 16, 1.25, 12, label="hip telltale")
    m.box(GRAPHITE, (34, 22, 34), (46, 33, 46), 0.5, 2.5, 1, "core citadel")
    m.box(IVORY, (45.5, 23, 36), (47, 32, 44), 0.2, 1.2, 0, "core breastplate")
    m.box(IVORY, (33, 23, 36), (34.5, 32, 44), 0.2, 1.2, 0, "core backplate")
    m.box(PLATE, (36, 24, 33), (44, 31, 35), 0.18, 1, 1, "core flank")
    m.box(PLATE, (36, 24, 45), (44, 31, 47), 0.18, 1, 1, "core flank")
    m.box(DISPLAY, (46.8, 26, 38), (47.2, 29, 42), 0.06, 0.5, 0, "core status slit")
    columns = (
        ((37.5, 30, 37.5), (36.8, 70, 36.8)),
        ((37.5, 30, 42.5), (36.8, 70, 43.2)),
        ((42.5, 30, 37.5), (43.2, 70, 36.8)),
        ((42.5, 30, 42.5), (43.2, 70, 43.2)),
    )
    for p, q in columns:
        m.tube(GRAPHITE, p, q, 1.35, 8)
    for p, q in columns:
        a = (p[0] + 0.45, p[1] + 1, p[2] - 0.45)
        b = (q[0] + 0.45, q[1] - 1, q[2] - 0.45)
        m.tube(COPPER, a, b, 0.32, 8)
    for y in (32, 42, 52, 62):
        m.tube(STEEL, (37, y, 37), (43, y + 7, 43), 0.55, 8)
        m.tube(COPPER, (43, y, 37), (37, y + 7, 43), 0.45, 8)


def engine(m):
    m.role = 3
    m.cylinder(GRAPHITE, 0, 42.5, 53, 28, 40, 3.4, 16, 0.2, "engine")
    m.cylinder(COPPER, 0, 43, 44, 28, 40, 3.7, 12, 0.12, "engine collar")
    m.cylinder(COPPER, 0, 50, 51, 28, 40, 3.7, 12, 0.12, "engine collar")
    m.cylinder(ENERGY, 0, 46, 47, 28, 40, 3.55, 16, 0.1, "reactor band")
    m.cylinder(OPTIC, 0, 53, 53.6, 28, 40, 2.2, 12, 0.08, "reactor inspection")
    for z in (36.5, 43.5):
        for x in (47, 50, 53):
            m.cylinder(COPPER, 1, 24, 32, z, x, 0.75, 10, 0.1, "capacitor")
    for p, q in (
        ((43, 27, 37), (37, 24, 35)),
        ((43, 29, 43), (37, 31, 45)),
        ((48, 25, 38), (45, 22.5, 36)),
        ((48, 31, 42), (45, 32.5, 44)),
    ):
        m.tube(ENERGY, p, q, 0.48, 8)
    m.role = 1
    m.box(GRAPHITE, (44, 23, 35.6), (54, 24.2, 36.6), 0.12, 0.4, 0, "engine cradle")
    m.box(GRAPHITE, (44, 23, 43.4), (54, 24.2, 44.4), 0.12, 0.4, 0, "engine cradle")
    m.box(IVORY, (44, 31.8, 35.6), (54, 33, 36.6), 0.12, 0.4, 0, "engine guard")
    m.box(IVORY, (44, 31.8, 43.4), (54, 33, 44.4), 0.12, 0.4, 0, "engine guard")


def laser_spine(m):
    for y in DECK_Y:
        m.role = 4
        m.cylinder(GRAPHITE, 0, 34.5, 45.5, y + 0.5, 40.5, 3.25, 16, 0.18, "rotor hub")
        m.cylinder(STEEL, 0, 33.5, 34.5, y + 0.5, 40.5, 2.8, 12, 0.1, "rotor collar")
        m.cylinder(STEEL, 0, 45.5, 46.5, y + 0.5, 40.5, 2.8, 12, 0.1, "rotor collar")
        m.cylinder(OPTIC, 0, 46.5, 47, y + 0.5, 40.5, 1.8, 12, label="hub aperture")
        m.cylinder(ENERGY, 0, 33, 33.5, y + 0.5, 40.5, 1.6, 12, label="hub aperture")
        m.box(PLATE, (36, y + 3, 39), (44, y + 3.8, 42), 0.12, 0.4, 0, "rotor rib")
        m.box(PLATE, (36, y - 2.8, 39), (44, y - 2, 42), 0.12, 0.4, 0, "rotor rib")
        m.box(IVORY, (37, y - 1, 36.8), (43, y + 2, 37.6), 0.1, 0.4, 0, "rotor rib")
        m.box(IVORY, (37, y - 1, 43.4), (43, y + 2, 44.2), 0.1, 0.4, 0, "rotor rib")
        m.barrel((39, y - 1, 39), (42, y + 2, 42), axis=0)
        m.role = 1
        m.cylinder(STEEL, 1, y - 3, y - 2.2, 40.5, 40.5, 5, 16, 0.12, "slew bearing")
        m.cylinder(STEEL, 1, y + 2.2, y + 3, 40.5, 40.5, 5, 16, 0.12, "slew bearing")
        if y < DECK_Y[-1]:
            m.box(IVORY, (42.7, y + 3.2, 37), (44.2, y + 8.2, 43), 0.2, 0.8, 0, "spire breast")
            m.box(PLATE, (35.8, y + 3.2, 37), (37.3, y + 8.2, 43), 0.2, 0.8, 0, "spire back")
            for z in (36.0, 44.1):
                m.box(COPPER, (38, y + 2.8, z), (39, y + 7.8, z + 0.9), 0.08, 0.2, 1, "heat fin")
                m.box(COPPER, (41, y + 2.8, z), (42, y + 7.8, z + 0.9), 0.08, 0.2, 1, "heat fin")
            m.box(DISPLAY, (44, y + 4.2, 38.5), (44.35, y + 6.8, 41.5), 0.05, 0.3, 0, "deck indicator")
            m.box(ENERGY, (35.65, y + 4.2, 38.5), (36, y + 6.8, 41.5), 0.05, 0.3, 0, "deck indicator")
        m.box(IVORY, (45.2, y - 1.8, 38.2), (46.2, y - 0.9, 42.8), 0.08, 0.35, 0, "rotor brow")
        m.box(COPPER, (45.9, y - 1.5, 38.6), (46.5, y - 1.1, 39.4), 0.05, 0.16, 0, "rotor vent")
        m.box(DISPLAY, (45.9, y - 1.5, 41.6), (46.5, y - 1.1, 42.4), 0.05, 0.16, 0, "rotor telemetry")
        m.role = 1


def crown(m):
    m.cylinder(GRAPHITE, 1, 67.5, 70, 40, 40, 6.4, 12, 0.25, "crown neck")
    m.cylinder(PLATE, 1, 69, 72, 40, 40, 5.6, 8, 0.3, "crown armour")
    m.cylinder(IVORY, 1, 72, 73.4, 40, 40, 4.4, 8, 0.22, "crown lantern")
    m.cylinder(GRAPHITE, 1, 73.4, 74.2, 40, 40, 3.2, 8, 0.15, "crown cap")
    m.cylinder(PLATE, 1, 74.2, 75, 40, 40, 1.8, 8, 0.12, "spire finial")
    m.cylinder(ENERGY, 1, 71.8, 72.1, 40, 40, 5.65, 12, 0.05, "crown light band")
    m.role = 5
    m.box(OPTIC, (44.8, 70.3, 38.5), (45.4, 71.8, 41.5), 0.08, 0.35, 0, "sensor window")
    m.box(OPTIC, (34.6, 70.3, 38.5), (35.2, 71.8, 41.5), 0.08, 0.35, 0, "sensor window")
    m.box(GLASS, (38.5, 70.3, 44.8), (41.5, 71.8, 45.4), 0.08, 0.35, 1, "sensor window")
    m.box(GLASS, (38.5, 70.3, 34.6), (41.5, 71.8, 35.2), 0.08, 0.35, 1, "sensor window")
    m.role = 1
    ffront = [(43, 69), (49, 70), (47, 72), (43, 73)]
    frear = [(37, 69), (31, 70), (33, 72), (37, 73)]
    m.extrusion(IVORY, 2, 38, 42, ffront, 0.15, "crown prow")
    m.extrusion(PLATE, 2, 38, 42, frear, 0.15, "crown tail")
    m.extrusion(IVORY, 0, 38, 42, [(69, 43), (70, 49), (72, 47), (73, 43)], 0.15, "crown fin")
    m.extrusion(PLATE, 0, 38, 42, [(69, 37), (70, 31), (72, 33), (73, 37)], 0.15, "crown fin")
    stud_ring(m, 1, 71.95, 72.25, 40, 40, 4.3, 8)
    m.role = 5
    m.box(GRAPHITE, (47.4, 69.8, 37.2), (50.4, 72.2, 42.8), 0.12, 0.45, 0, "detection array")
    for z in (37.7, 39.0, 40.3, 41.6):
        m.box(OPTIC, (50.3, 70.35, z), (50.85, 71.65, z + 0.75), 0.05, 0.16, 0, "sight lens")
    m.box(GRAPHITE, (38.5, 70.1, 30.4), (41.5, 71.9, 32.6), 0.08, 0.25, 1, "side detector")
    m.box(GRAPHITE, (38.5, 70.1, 47.4), (41.5, 71.9, 49.6), 0.08, 0.25, 1, "side detector")
    m.box(OPTIC, (39.2, 70.5, 30.05), (40.8, 71.4, 30.55), 0.04, 0.16, 1, "side sight lens")
    m.box(OPTIC, (39.2, 70.5, 49.45), (40.8, 71.4, 49.95), 0.04, 0.16, 1, "side sight lens")
    m.role = 1
    m.box(IVORY, (47.6, 71.9, 37.1), (50.1, 72.5, 42.9), 0.08, 0.25, 0, "sensor brow")
    m.box(PLATE, (47.6, 69.5, 37.4), (50.0, 70.0, 42.6), 0.06, 0.2, 0, "sensor cheek")
    m.box(IVORY, (37, 73.8, 37), (43, 74.4, 43), 0.12, 0.8, 1, "crown dais")
    m.box(PLATE, (38, 74.35, 38), (42, 74.95, 42), 0.1, 0.6, 1, "crown upper tier")
    m.box(COPPER, (39.35, 74.8, 36.5), (40.65, 75.35, 43.5), 0.08, 0.25, 1, "crown longitudinal crest")
    m.box(IVORY, (36.5, 74.65, 39.4), (43.5, 75.15, 40.6), 0.08, 0.25, 1, "crown transverse crest")
    for lo, hi in (
        ((34.9, 72.4, 39.3), (36.8, 73.8, 40.7)),
        ((43.2, 72.4, 39.3), (45.1, 73.8, 40.7)),
        ((39.3, 72.4, 34.9), (40.7, 73.8, 36.8)),
        ((39.3, 72.4, 43.2), (40.7, 73.8, 45.1)),
    ):
        m.box(COPPER, lo, hi, 0.08, 0.25, 1, "crown radial fin")
    m.box(DISPLAY, (39.65, 75.25, 39.65), (40.35, 75.6, 40.35), 0.04, 0.12, 1, "crown zenith")
    for z in (37, 42):
        m.box(DISPLAY, (39, 73.1, z), (41, 74, z + 1), 0.05, 0.25, 1, "spire telemetry")


def laser_upper(f):
    f.box(GRAPHITE, (0, 0, 0.4), (11.5, 2.2, 3.6), 0.18, 0.45, 0, "upper chassis")
    f.box(PLATE, (1, 0.35, 0.15), (9.5, 3.85, 3.85), 0.18, 0.65, 0, "upper armour")
    f.cylinder(STEEL, 0, 9, 12, 2, 2, 1.8, 12, 0.12, "elbow trunnion")
    f.cylinder(IVORY, 0, 10.8, 12, 2, 2, 1.45, 12, 0.08, "elbow cap")
    f.box(IVORY, (2, 3.3, 0.8), (8, 4, 3.2), 0.1, 0.5, 0, "upper crest")
    f.tube(ENERGY, (1, 3.45, 2), (9, 3.45, 2), 0.24, 8)
    f.box(SLATE, (1.5, 0.5, 0), (8.5, 1.4, 0.45), 0.08, 0.25, 0, "arm rail")
    f.box(SLATE, (1.5, 0.5, 3.55), (8.5, 1.4, 4), 0.08, 0.25, 0, "arm rail")
    for x in (2.5, 5, 7.5):
        f.cylinder(COPPER, 1, 3.6, 4, 1.1, x, 0.22, 8, label="arm lock")
        f.cylinder(COPPER, 1, 3.6, 4, 2.9, x, 0.22, 8, label="arm lock")
    f.box(ORANGE, (0.4, 2.1, 0.25), (2.2, 2.8, 0.5), 0.05, 0.2, 0, "arm warning")


def laser_elbow(f):
    f.cylinder(GRAPHITE, 0, 0.4, 7.6, 4, 4, 3.2, 12, 0.2, "elbow gearbox")
    f.cylinder(STEEL, 0, 0, 8, 4, 4, 1.9, 12, 0.1, "elbow shaft")
    f.cylinder(PLATE, 0, 0.8, 2.1, 4, 4, 3.45, 8, 0.15, "elbow armour")
    f.cylinder(PLATE, 0, 5.9, 7.2, 4, 4, 3.45, 8, 0.15, "elbow armour")
    f.cylinder(IVORY, 0, 0, 0.65, 4, 4, 2.6, 12, 0.08, "elbow cover")
    f.cylinder(IVORY, 0, 7.35, 8, 4, 4, 2.6, 12, 0.08, "elbow cover")
    f.cylinder(OPTIC, 0, 7.85, 8, 4, 4, 1.1, 12, label="elbow encoder")
    f.box(GRAPHITE, (2, 3.1, 0), (6, 5.2, 1), 0.12, 0.4, 0, "elbow lug")
    f.box(GRAPHITE, (2, 3.1, 7), (6, 5.2, 8), 0.12, 0.4, 0, "elbow lug")
    f.tube(COPPER, (1, 6.3, 4), (7, 6.3, 4), 0.34, 8)
    f.tube(ENERGY, (1, 4, 6.3), (7, 4, 6.3), 0.25, 8)
    stud_ring(f, 0, 7.7, 7.95, 4, 4, 2.1, 6)


def laser_lower(f):
    f.box(GRAPHITE, (0, 0.45, 0.4), (11, 3.7, 4.6), 0.2, 0.6, 0, "forearm chassis")
    f.box(IVORY, (0.8, 0.2, 0.15), (8.8, 3.9, 4.85), 0.2, 0.75, 0, "forearm armour")
    f.box(PLATE, (2, 3.1, 0.5), (9.8, 4, 4.5), 0.15, 0.65, 0, "forearm crest")
    f.cylinder(STEEL, 0, 0, 1.4, 2, 2.5, 1.8, 12, 0.1, "wrist bearing")
    f.box(GRAPHITE, (9.5, 0, 0), (11, 4, 5), 0.15, 0.7, 0, "muzzle socket")
    f.tube(COPPER, (1, 1, 0.35), (9.5, 1, 0.35), 0.32, 8)
    f.tube(COPPER, (1, 1, 4.65), (9.5, 1, 4.65), 0.32, 8)
    f.tube(ENERGY, (1, 3.5, 2.5), (10.5, 3.5, 2.5), 0.26, 8)
    for x in (2.5, 4.5, 6.5, 8.5):
        f.box(SLATE, (x, 1.1, 0), (x + 0.65, 2.8, 0.35), 0.06, 0.15, 0, "forearm vent")
        f.box(SLATE, (x, 1.1, 4.65), (x + 0.65, 2.8, 5), 0.06, 0.15, 0, "forearm vent")
    f.box(ORANGE, (7.8, 3.75, 1.2), (9.2, 4, 3.8), 0.05, 0.3, 0, "laser caution")


def laser_tip(f):
    f.role = 4
    f.box(GRAPHITE, (0, 0, 0), (3.4, 4, 4), 0.18, 0.65, 0, "laser breech")
    f.cylinder(STEEL, 0, 0, 1.1, 2, 2, 1.75, 12, 0.1, "tip socket")
    f.cylinder(ENERGY, 0, 2.5, 3.8, 2, 2, 1.35, 12, 0.1, "laser focusing jewel")
    f.cylinder(OPTIC, 0, 3.75, 4, 2, 2, 0.95, 12, 0.05, "laser aperture")
    f.role = 1
    f.box(PLATE, (0.7, 3.1, 0.4), (2.9, 4, 3.6), 0.12, 0.45, 0, "tip guard")
    f.box(IVORY, (0.7, 0, 0.4), (2.9, 0.9, 3.6), 0.12, 0.45, 0, "tip guard")
    f.box(IVORY, (0.7, 0.8, 0), (2.9, 3.2, 0.7), 0.1, 0.3, 0, "tip guard")
    f.box(PLATE, (0.7, 0.8, 3.3), (2.9, 3.2, 4), 0.1, 0.3, 0, "tip guard")
    for z in (0.8, 3.2):
        f.cylinder(COPPER, 1, 3.75, 4, z, 1.5, 0.18, 6, label="muzzle lock")
        f.cylinder(COPPER, 1, 0, 0.25, z, 1.5, 0.18, 6, label="muzzle lock")
    f.role = 4
    f.cylinder(DISPLAY, 0, 3.9, 4, 2, 2, 0.55, 12, 0.03, "focusing corona")
    f.cylinder(OPTIC, 0, 3.96, 4, 2, 2, 0.22, 8, label="focusing pin")
    f.role = 1


def carrier(f, side):
    arm_z = 4 if side < 0 else 40
    opposite_z = 40 if side < 0 else 4
    f.cylinder(GRAPHITE, 1, 0, 6, 22, 22, 5.3, 16, 0.2, "carrier bearing")
    f.cylinder(STEEL, 1, 0.5, 5.5, 22, 22, 4.1, 16, 0.15, "bearing race")
    f.cylinder(ENERGY, 1, 2.6, 3.4, 22, 22, 5.45, 16, 0.08, "slew encoder")
    f.cylinder(PLATE, 1, 0, 0.7, 22, 22, 6, 12, 0.12, "carrier lower ring")
    f.cylinder(IVORY, 1, 5.3, 6, 22, 22, 6, 12, 0.12, "carrier upper ring")
    f.tube(STEEL, (22, 2, 22), (28, 2, arm_z), 1.35, 8)
    f.tube(GRAPHITE, (22, 2, 22), (27, 2, opposite_z), 1.35, 8)
    f.tube(STEEL, (22, 2.4, 22), (35, 2.4, 22), 1.1, 8)
    f.tube(STEEL, (22, 2.4, 22), (10, 2.4, 22), 1.1, 8)
    if side < 0:
        mount_lo, mount_hi = (24, 0, 2), (30, 2.4, 6)
        seat_lo, seat_hi = (22, 0, 2), (34, 1, 6)
        weight_lo, weight_hi = (23, 0.8, 38), (31, 4.8, 42)
        fin_lo, fin_hi = (25, 1.5, 1), (31, 3.5, 2.2)
        rear_fin_lo, rear_fin_hi = (24, 1.4, 41.8), (30, 3.6, 43)
    else:
        mount_lo, mount_hi = (24, 0, 38), (30, 2.4, 42)
        seat_lo, seat_hi = (22, 0, 38), (34, 1, 42)
        weight_lo, weight_hi = (23, 0.8, 2), (31, 4.8, 6)
        fin_lo, fin_hi = (25, 1.5, 41.8), (31, 3.5, 43)
        rear_fin_lo, rear_fin_hi = (24, 1.4, 1), (30, 3.6, 2.2)
    f.box(GRAPHITE, mount_lo, mount_hi, 0.15, 0.6, 1, "arm mount")
    f.box(IVORY, seat_lo, seat_hi, 0.08, 0.35, 1, "upper arm seat")
    f.box(GRAPHITE, weight_lo, weight_hi, 0.2, 0.8, 1, "counterweight core")
    if side < 0:
        cap_lo, cap_hi = (24, 4.1, 38.4), (30, 5.25, 42.4)
        face_lo, face_hi = (24.4, 1.3, 41.6), (29.6, 4.15, 43)
        bands = (
            ((23.2, 4.75, 38.4), (30.8, 5.35, 39.1)),
            ((23.2, 4.75, 40.5), (30.8, 5.35, 41.2)),
        )
        vent_lo, vent_hi = (25, 1.8, 42.85), (29, 3.5, 43.2)
        top_lo, top_hi = (25.2, 5.2, 39.5), (28.8, 5.55, 40.3)
    else:
        cap_lo, cap_hi = (24, 4.1, 1.6), (30, 5.25, 5.6)
        face_lo, face_hi = (24.4, 1.3, 1), (29.6, 4.15, 2.4)
        bands = (
            ((23.2, 4.75, 4.9), (30.8, 5.35, 5.6)),
            ((23.2, 4.75, 2.8), (30.8, 5.35, 3.5)),
        )
        vent_lo, vent_hi = (25, 1.8, 0.8), (29, 3.5, 1.15)
        top_lo, top_hi = (25.2, 5.2, 3.7), (28.8, 5.55, 4.5)
    f.box(PLATE, cap_lo, cap_hi, 0.12, 0.45, 1, "counterweight tier")
    f.box(IVORY, face_lo, face_hi, 0.1, 0.4, 1, "counterweight face")
    for lo, hi in bands:
        f.box(COPPER, lo, hi, 0.06, 0.18, 1, "counterweight band")
    f.box(DISPLAY, vent_lo, vent_hi, 0.04, 0.12, 1, "counterweight status")
    f.box(SLATE, top_lo, top_hi, 0.05, 0.18, 1, "counterweight vent")
    f.box(GRAPHITE, (32, 1, 19), (37, 4, 25), 0.18, 0.9, 1, "outrigger")
    f.box(IVORY, (32.2, 3.6, 19.4), (36.8, 4.6, 24.6), 0.12, 0.55, 1, "outrigger armour")
    f.box(COPPER, (32.4, 4.45, 19.8), (33.1, 5.15, 23.8), 0.08, 0.2, 1, "outrigger rail")
    f.box(DISPLAY, (36.6, 4.0, 20.4), (37, 4.5, 23.6), 0.04, 0.16, 0, "outrigger tip")
    f.box(GRAPHITE, (10, 1, 19), (15, 4, 25), 0.18, 0.9, 1, "outrigger")
    f.box(PLATE, (10.2, 3.6, 19.4), (14.8, 4.6, 24.6), 0.12, 0.55, 1, "outrigger armour")
    f.box(COPPER, (13.9, 4.45, 20.2), (14.6, 5.15, 24.2), 0.08, 0.2, 1, "outrigger rail")
    f.box(DISPLAY, (10, 4.0, 20.4), (10.4, 4.5, 23.6), 0.04, 0.16, 0, "outrigger tip")
    f.box(PLATE, fin_lo, fin_hi, 0.1, 0.35, 1, "deck fin")
    f.box(IVORY, rear_fin_lo, rear_fin_hi, 0.1, 0.35, 1, "deck fin")
    for x in (11, 14, 33, 36):
        f.box(COPPER, (x, 3.5, 20), (x + 0.65, 4.4, 24), 0.08, 0.2, 1, "carrier exchanger")
    f.tube(ENERGY, (22, 3.8, 22), (33.5, 3.8, 22), 0.28, 8)
    f.tube(DISPLAY, (22, 3.8, 22), (11.5, 3.8, 22), 0.22, 8)
    stud_ring(f, 1, 5.75, 6, 22, 22, 4.55, 8)


def build():
    m = Model(
        "Walker04",
        size=(80, 76, 80),
        mm=500,
        core=(38, 25, 38, 4),
        split=0,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = (50, 28, 40)

    chassis(m)
    m.member("engine", parent=m.base, pads=4, faces=6)
    engine(m)
    m.member("laser_spine", parent=m.base, pads=4, faces=8)
    laser_spine(m)
    m.member("crown", parent=m.base, pads=4, faces=6)
    crown(m)
    m.member(m.base)

    make_leg(m, (40, 16, 32), (34, 11, 30), (40, 4, 30), 0, -1, "l")
    make_leg(m, (40, 16, 48), (34, 11, 50), (40, 4, 50), 1, 1, "r")

    for i, (y, z) in enumerate(zip(DECK_Y, DECK_Z)):
        upper = m.segment(
            f"laser_{i + 1}_upper",
            (12, 4, 4),
            (40, y, z),
            (0, 2, 2),
            parent=0,
            rot=(0, 0, 0),
            pads=4,
            faces=6,
        )
        laser_upper(upper)
        elbow = m.segment(
            f"laser_{i + 1}_elbow",
            (8, 8, 8),
            (10, 2, 2),
            (4, 4, 4),
            parent=upper.index,
            rot=(0, 0, 0),
            pads=4,
            faces=6,
        )
        laser_elbow(elbow)
        lower = m.segment(
            f"laser_{i + 1}_lower",
            (11, 4, 5),
            (4, 4, 4),
            (0, 2, 2),
            parent=elbow.index,
            rot=(0, 0, 0),
            pads=4,
            faces=6,
        )
        laser_lower(lower)
        tip = m.segment(
            f"laser_{i + 1}_tip",
            (4, 4, 4),
            (11, 2, 2),
            (0, 2, 2),
            parent=lower.index,
            rot=(0, 0, 0),
            pads=4,
            faces=4,
        )
        laser_tip(tip)

    for i, y in enumerate(DECK_Y):
        deck = m.segment(
            f"carrier_{i + 1}",
            (44, 6, 44),
            (40, y, 40),
            (22, 3, 22),
            parent=0,
            rot=(0, 0, 0),
            turret=False,
            pads=4,
            faces=8,
        )
        carrier(deck, -1 if DECK_Z[i] < 40 else 1)

    for i in range(4):
        m.carry(11 + 4 * i, 27 + i)

    m.member(m.base)
    m.role = 1
    m.validate()
    return m
