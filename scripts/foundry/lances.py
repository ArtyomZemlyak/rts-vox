from math import cos, pi, sin

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE

TAU = 2 * pi


def _point(axis, depth, u, v):
    p = (depth, u, v)
    return tuple(p[-axis:] + p[:-axis]) if axis else p


def _loft(f, mat, axis, low, high, lower, upper, label="armour"):
    a = [_point(axis, low, u, v) for u, v in lower]
    b = [_point(axis, high, u, v) for u, v in upper]
    faces = [a, b]
    for i in range(len(a)):
        faces.append([a[i - 1], a[i], b[i], b[i - 1]])
    f.add(mat, faces, label)


def _annular(f, mat, axis, low, high, center, inner, outer, a, b, bevel=0):
    outer_angles = (a, (a + b) * 0.5, b)
    outline = [
        (center[0] + outer * cos(t), center[1] + outer * sin(t))
        for t in outer_angles
    ]
    outline += [
        (center[0] + inner * cos(t), center[1] + inner * sin(t))
        for t in (b, a)
    ]
    f.extrusion(mat, axis, low, high, outline, bevel, "annular_segment")


def _ring(f, mat, axis, low, high, center, inner, outer, count=8, gap=0.025, bevel=0):
    for i in range(count):
        material = mat[i % len(mat)] if isinstance(mat, (tuple, list)) else mat
        a = TAU * i / count + gap
        b = TAU * (i + 1) / count - gap
        _annular(f, material, axis, low, high, center, inner, outer, a, b, bevel)


def _mirror_z(outline, width):
    return [(width - z, x) for z, x in reversed(outline)]


def _lightning_track(m, name, z0, left):
    m.member(name, pads=4, faces=6, drive=True)
    m.box(GRAPHITE, (3.8, 2.8, z0 + 1.2), (44.2, 8.8, z0 + 4.8), 0.3, 0.8, 0, "track_spine")
    inner = (z0 + 4.35, z0 + 6.0) if left else (z0, z0 + 1.65)
    m.box(STEEL, (10.5, 5.8, inner[0]), (37.5, 8.8, inner[1]), 0.15, 0.35, 0, "hull_mount")
    outer = (z0 + 0.3, z0 + 0.95) if left else (z0 + 5.05, z0 + 5.7)
    for part in (
        [(3.2, 3.8), (6.2, 7.8), (13.0, 9.7), (13.0, 6.4)],
        [(12.5, 6.4), (13.0, 9.7), (37.0, 9.7), (34.5, 6.5)],
        [(34.0, 6.5), (37.0, 9.7), (44.8, 6.4), (42.0, 4.7)],
    ):
        m.extrusion(SLATE, 2, outer[0], outer[1], part, 0.12, "suspended_side_rail")
    for part in (
        [(8.0, 8.1), (13.0, 9.85), (14.5, 9.85), (14.0, 8.65)],
        [(13.0, 9.85), (36.0, 9.85), (35.0, 8.65), (14.0, 8.65)],
        [(34.5, 9.85), (36.0, 9.85), (40.0, 8.3), (35.0, 8.65)],
    ):
        m.extrusion(PLATE, 2, outer[0] - 0.03, outer[1] + 0.03, part, 0.06, "team_rail")

    for suffix, xa, xb, wheels in (
        ("FrontBogie", 6.8, 23.4, (9.0, 15.0, 21.0)),
        ("RearBogie", 24.6, 42.0, (27.0, 33.0, 39.0)),
    ):
        m.member(name + suffix, parent=name, pads=2, faces=4)
        arm = [(xa, 4.4), (xa + 1.8, 6.8), (xb - 3.0, 7.0), (xb, 4.8), (xb - 2.0, 2.1), (xa + 2.0, 2.4)]
        m.extrusion(GRAPHITE, 2, z0 + 1.35, z0 + 4.65, arm, 0.2, "long_bogie_arm")
        m.tube(COPPER, (xa + 2, 6.1, z0 + 2.0), (xb - 2, 5.7, z0 + 2.0), 0.22, 8)
        for x in wheels:
            m.cylinder(RUBBER, 2, z0 + 0.95, z0 + 5.05, x, 3.3, 2.45, 16, 0.12, "road_wheel")
            m.cylinder(STEEL, 2, z0 + 0.78, z0 + 5.22, x, 3.3, 1.28, 12, 0.1, "wheel_hub")
            hub = (z0 + 0.48, z0 + 0.9) if left else (z0 + 5.1, z0 + 5.52)
            m.cylinder(ALLOY, 2, hub[0], hub[1], x, 3.3, 0.83, 10, 0.06, "hub_cap")
            m.cylinder(ENERGY, 2, hub[0] - 0.03, hub[1] + 0.03, x, 3.3, 0.31, 8, label="hub_jewel")

    m.member(name + "Belt", parent=name, pads=6, faces=3)
    for i in range(14):
        x = 5.35 + i * 2.66
        for y0, y1 in ((0.35, 1.16), (8.42, 9.24)):
            m.box(RUBBER, (x, y0, z0 + 0.28), (x + 2.28, y1, z0 + 5.72), 0.07, 0.22, 1, "belt_link")
        if i % 2 == 0:
            m.box(STEEL, (x + 0.35, 9.2, z0 + 0.85), (x + 1.94, 9.53, z0 + 5.15), 0.05, 0.18, 1, "track_cleat")
            m.box(PLATE, (x + 0.62, 0.08, z0 + 1.25), (x + 1.68, 0.39, z0 + 4.75), 0.04, 0.15, 1, "lower_cleat")
    for center_x, start in ((42.5, -pi / 2), (5.5, pi / 2)):
        for i in range(6):
            a = start + i * pi / 6 + 0.025
            b = start + (i + 1) * pi / 6 - 0.025
            _annular(m, RUBBER, 2, z0 + 0.28, z0 + 5.72, (center_x, 4.75), 3.55, 4.25, a, b, 0.035)


def _lightning_base(m):
    m.extrusion(GRAPHITE, 0, 4.5, 39.5, [(2.5, 12), (2.5, 16), (4.0, 20), (7.0, 20), (8.0, 18), (8.0, 10), (7.0, 8), (4.0, 8)], 0.3, "keel")
    front = [(6.0, 10.0), (6.0, 18.0), (9.0, 21.0), (12.0, 21.0), (15.0, 18.0), (15.0, 10.0), (12.0, 7.0), (9.0, 7.0)]
    rear = [(5.0, 7.5), (5.0, 20.5), (7.0, 22.5), (14.0, 22.5), (17.0, 19.5), (17.0, 8.5), (14.0, 5.5), (7.0, 5.5)]
    _loft(m, GRAPHITE, 0, 3.0, 18.0, front, rear, "faceted_prow")
    _loft(
        m,
        PLATE,
        0,
        2.4,
        13.5,
        [(7.0, 10.5), (7.0, 17.5), (9.0, 19.5), (11.5, 19.5), (13.5, 17.5), (13.5, 10.5), (11.5, 8.5), (9.0, 8.5)],
        [(7.5, 8.5), (7.5, 19.5), (9.5, 21.5), (13.0, 21.5), (15.5, 19.0), (15.5, 9.0), (13.0, 6.5), (9.5, 6.5)],
        "prow_team_shell",
    )
    m.box(GRAPHITE, (14, 5, 8), (30, 8, 20), 0.25, 1.0, 1, "core_floor")
    m.box(STEEL, (14, 8, 8), (18, 16, 20), 0.25, 1.2, 0, "core_forward_wall")
    m.box(GRAPHITE, (26, 8, 8), (30, 16, 20), 0.25, 1.2, 0, "core_aft_wall")
    m.box(SLATE, (18, 8, 6), (26, 16, 10), 0.25, 0.8, 0, "core_port_wall")
    m.box(SLATE, (18, 8, 18), (26, 16, 22), 0.25, 0.8, 0, "core_starboard_wall")
    m.box(GRAPHITE, (14, 16, 6), (35, 17.88, 22), 0.35, 1.6, 1, "armoured_core_roof")
    left = [(6.2, 6), (8, 4.8), (14, 5.3), (16.4, 8), (15.2, 10), (8, 9.6)]
    right = [(y, 28 - z) for y, z in reversed(left)]
    for outline in (left, right):
        m.extrusion(GRAPHITE, 0, 8, 37, outline, 0.28, "shoulder_sponson")
    for z0 in (4.9, 18.5):
        m.box(PLATE, (10, 10.2, z0), (33, 14.9, z0 + 4.6), 0.32, 1.4, 0, "bold_shoulder_armour")
        for x in (12, 18, 24, 30):
            m.box(IVORY, (x, 14.75, z0 + 0.7), (x + 3.2, 15.12, z0 + 1.35), 0.04, 0.15, 1, "shoulder_index")
    m.cylinder(STEEL, 1, 17.15, 18.0, 14, 25, 8.7, 16, 0.12, "static_turret_race")
    for z in (7.2, 20.8):
        for x in (16, 22, 28, 33):
            m.bolt(1, 17.88, 1, z, x, 0.18, ALLOY)


def _lightning_engine(m):
    m.member("Engine", pads=4, faces=5)
    m.role = 3
    m.box(GRAPHITE, (30, 8.2, 9), (37, 15.3, 19), 0.4, 1.2, 0, "engine_crankcase")
    for z in (11.4, 16.6):
        m.cylinder(COPPER, 0, 33.5, 43.8, 11.5, z, 2.35, 16, 0.18, "generator_rotor")
        m.cylinder(STEEL, 0, 35.0, 44.4, 11.5, z, 1.35, 12, 0.12, "generator_shaft")
        m.cylinder(ENERGY, 0, 43.7, 44.6, 11.5, z, 0.72, 10, label="generator_indicator")
    for i in range(9):
        z = 8.0 + i * 1.45
        m.box(SLATE if i % 2 else COPPER, (32.0, 15.25, z), (43.7, 17.65, z + 0.43), 0.05, 0.1, 1, "heat_exchanger_fin")
    for z in (9.0, 14.0, 19.0):
        m.cylinder(GRAPHITE, 0, 41.5, 47.1, 10.5, z, 1.55, 12, 0.16, "rear_exhaust")
        m.cylinder(ORANGE, 0, 46.7, 47.3, 10.5, z, 0.79, 10, label="exhaust_throat")
    m.role = 1


def _lightning_turret(m):
    m.member("Turret", pads=4, faces=6)
    _ring(m, STEEL, 1, 18.0, 18.55, (14, 25), 6.7, 9.6, 12, 0.018, 0.04)
    m.cylinder(GRAPHITE, 1, 18.0, 20.0, 14, 25, 5.3, 16, 0.16, "rotation_pedestal")
    lower = [(7, 16), (7, 30), (10, 36), (18, 36), (21, 30), (21, 16), (18, 12), (10, 12)]
    upper = [(9, 15), (9, 29), (11.5, 34), (16.5, 34), (19, 29), (19, 15), (17.5, 13), (10.5, 13)]
    _loft(m, GRAPHITE, 1, 19.0, 25.0, lower, upper, "turret_monocoque")
    for z in (7.7, 17.3):
        m.box(PLATE, (27.5, 20.8, z), (36.5, 24.9, z + 3.0), 0.25, 0.8, 0, "turret_cheek")
        m.box(IVORY, (30.0, 24.75, z + 0.5), (35.5, 25.15, z + 1.05), 0.05, 0.1, 1, "cheek_stripe")
    for x in (14.0, 18.0):
        for z in (9.0, 19.0):
            m.cylinder(GRAPHITE, 1, 23.8, 28.7, z, x, 1.15, 12, 0.1, "vapor_vent")
            m.cylinder(COPPER, 1, 28.4, 29.25, z, x, 0.83, 10, 0.07, "vent_cap")
            m.cylinder(SLATE, 1, 29.1, 29.45, z, x, 0.45, 8, label="vent_mouth")
    for z0 in (8.3, 16.8):
        m.box(GRAPHITE, (17.8, 21.7, z0), (24.4, 27.3, z0 + 2.9), 0.25, 0.7, 0, "gimbal_fork")
        m.cylinder(ALLOY, 2, z0 - 0.15, z0 + 3.1, 20.2, 25.4, 2.35, 16, 0.12, "trunnion_bearing")
        m.cylinder(COPPER, 2, z0 - 0.22, z0 + 3.17, 20.2, 25.4, 1.32, 12, 0.06, "trunnion")
    for x in (14, 17, 30, 33):
        for z in (11.5, 16.5):
            m.bolt(1, 25.0, 1, z, x, 0.17, ALLOY)


def _lightning_projector(m):
    m.member("ArcProjector", parent="Turret", pads=2, faces=6)
    m.role = 4
    m.box(GRAPHITE, (18, 23, 11), (48, 28, 17), label="continuous_lightning_path")
    for low, high, outer in ((20.2, 22.0, 4.45), (27.4, 29.2, 4.85), (34.6, 36.4, 4.85), (43.0, 47.2, 5.05)):
        _ring(m, (COPPER, ENERGY), 0, low, high, (25.5, 14), 2.95, outer, 8, 0.035, 0.055)
    for z in (11.7, 15.3):
        m.box(COPPER, (22.5, 27.75, z), (46.8, 28.35, z + 1.0), 0.08, 0.18, 0, "upper_charge_rail")
        m.box(STEEL, (22.5, 22.65, z), (46.8, 23.22, z + 1.0), 0.08, 0.18, 0, "lower_charge_rail")
    for z in (10.55, 16.75):
        m.box(SLATE, (24.0, 24.0, z), (44.0, 27.0, z + 0.7), 0.1, 0.3, 0, "magnetic_guide")
    for x in (24, 31, 38):
        m.box(ORANGE, (x, 28.25, 12.15), (x + 1.5, 28.48, 15.85), 0.04, 0.15, 1, "charge_warning")
    m.barrel((18, 23, 11), (48, 28, 17), axis=0)
    m.role = 1


def _lightning_capacitors(m):
    m.member("CapacitorShoulders", parent="Turret", pads=4, faces=4)
    for z0 in (4.2, 19.2):
        m.box(GRAPHITE, (23.0, 19.8, z0 + 0.25), (33.0, 22.2, z0 + 4.35), 0.22, 0.8, 0, "capacitor_saddle")
        _ring(m, (PLATE, PLATE, COPPER), 2, z0, z0 + 4.6, (28.0, 24.8), 2.15, 4.1, 8, 0.025, 0.07)
        _ring(m, ENERGY, 2, z0 + 0.35, z0 + 4.25, (28.0, 24.8), 1.92, 2.48, 8, 0.04, 0.035)
        m.cylinder(GRAPHITE, 2, z0 - 0.15, z0 + 4.75, 28.0, 24.8, 1.82, 16, 0.1, "capacitor_axle")
        m.cylinder(ALLOY, 2, z0 - 0.24, z0 + 0.2, 28.0, 24.8, 1.13, 10, 0.06, "capacitor_lock")
        for i in range(4):
            a = i * pi / 2
            p = (28 + 1.45 * cos(a), 24.8 + 1.45 * sin(a), z0 + 2.3)
            q = (28 + 3.35 * cos(a), 24.8 + 3.35 * sin(a), z0 + 2.3)
            m.tube(COPPER, p, q, 0.22, 8)


def _lightning_sensors(m):
    m.member("FireControl", parent="Turret", pads=2, faces=3)
    m.box(GRAPHITE, (12.8, 24.8, 12.0), (17.5, 29.8, 16.0), 0.2, 0.6, 0, "sensor_hood")
    m.role = 5
    m.box(GLASS, (17.0, 27.6, 12.45), (17.75, 29.4, 15.55), 0.12, 0.35, 0, "sensor_glass")
    for z in (13.0, 15.0):
        m.cylinder(OPTIC, 0, 17.45, 17.92, 28.5, z, 0.54, 12, 0.05, "targeting_eye")
        m.cylinder(DISPLAY, 0, 17.82, 17.98, 28.5, z, 0.28, 10, label="eye_pupil")
    m.box(DISPLAY, (13.5, 29.72, 12.8), (16.8, 29.95, 15.2), 0.04, 0.2, 1, "fire_control_display")
    m.role = 1


def _lightning():
    m = Model("LightningTank", size=(48, 31, 28), mm=200, core=(18, 8, 10, 8), split=18, base="Chassis", release=True)
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None
    _lightning_base(m)
    _lightning_engine(m)
    _lightning_track(m, "PortTrack", 0.0, True)
    _lightning_track(m, "StarboardTrack", 22.0, False)
    _lightning_turret(m)
    _lightning_projector(m)
    _lightning_capacitors(m)
    _lightning_sensors(m)
    return m


def _eidolon_track(m, name, z0, left):
    m.member(name, pads=4, faces=4, drive=True)
    m.box(GRAPHITE, (2.8, 1.7, z0 + 0.7), (31.4, 5.2, z0 + 3.8), 0.22, 0.75, 0, "skimmer_track_spine")
    inner = (z0 + 3.35, z0 + 4.8) if left else (z0, z0 + 1.45)
    m.box(ALLOY, (8.0, 3.4, inner[0]), (27.0, 5.25, inner[1]), 0.12, 0.4, 0, "skimmer_mount")
    outer = (z0 + 0.12, z0 + 0.52) if left else (z0 + 3.98, z0 + 4.38)
    for part in (
        [(3.0, 3.8), (6.0, 5.9), (9.5, 5.97), (9.0, 4.65)],
        [(6.0, 5.9), (23.5, 6.25), (27.5, 4.9), (9.0, 4.65)],
        [(22.5, 6.23), (23.5, 6.25), (31.8, 4.4), (27.5, 4.9)],
    ):
        m.extrusion(PLATE, 2, outer[0], outer[1], part, 0.07, "swept_track_blade")
    for suffix, xa, xb, wheels in (
        ("FrontBogie", 4.8, 15.0, (7.0, 12.0)),
        ("RearBogie", 18.0, 30.0, (21.0, 27.0)),
    ):
        m.member(name + suffix, parent=name, pads=2, faces=3)
        arm = [(xa, 2.0), (xa + 1.2, 4.7), (xb - 2.0, 5.0), (xb, 3.1), (xb - 2.0, 1.45), (xa + 2.2, 1.25)]
        m.extrusion(SLATE, 2, z0 + 0.85, z0 + 3.65, arm, 0.14, "blade_bogie_arm")
        m.tube(COPPER, (xa + 1.6, 4.1, z0 + 1.4), (xb - 1.4, 3.7, z0 + 1.4), 0.16, 8)
        for x in wheels:
            m.cylinder(RUBBER, 2, z0 + 0.55, z0 + 3.95, x, 2.4, 1.85, 16, 0.1, "low_road_wheel")
            m.cylinder(ALLOY, 2, z0 + 0.42, z0 + 4.08, x, 2.4, 0.95, 12, 0.08, "wheel_hub")
            hub = (z0 + 0.2, z0 + 0.62) if left else (z0 + 3.88, z0 + 4.3)
            m.cylinder(GRAPHITE, 2, hub[0], hub[1], x, 2.4, 0.6, 10, 0.04, "hub_cover")
            m.cylinder(ENERGY, 2, hub[0] - 0.025, hub[1] + 0.025, x, 2.4, 0.22, 8, label="hub_jewel")
    m.member(name + "Belt", parent=name, pads=5, faces=2)
    for i in range(12):
        x = 4.0 + i * 2.22
        for y0, y1 in ((0.16, 0.82), (4.9, 5.58)):
            m.box(RUBBER, (x, y0, z0 + 0.14), (x + 1.88, y1, z0 + 4.36), 0.05, 0.18, 1, "skimmer_belt_link")
        if i % 2 == 1:
            m.box(IVORY, (x + 0.32, 5.54, z0 + 0.65), (x + 1.55, 5.78, z0 + 3.85), 0.035, 0.12, 1, "blade_track_cleat")
    for center_x, start in ((30.0, -pi / 2), (4.0, pi / 2)):
        for i in range(5):
            a = start + i * pi / 5 + 0.025
            b = start + (i + 1) * pi / 5 - 0.025
            _annular(m, RUBBER, 2, z0 + 0.14, z0 + 4.36, (center_x, 2.9), 2.3, 2.85, a, b, 0.025)


def _eidolon_base(m):
    _loft(
        m,
        GRAPHITE,
        0,
        2.0,
        30.5,
        [(1.5, 9.4), (1.5, 16.6), (2.2, 18.0), (3.0, 18.0), (3.0, 8.0), (2.2, 8.0)],
        [(1.2, 8.0), (1.2, 18.0), (2.2, 20.0), (3.0, 20.0), (3.0, 6.0), (2.2, 6.0)],
        "sharp_keel",
    )
    front = [(3.0, 11.0), (3.0, 15.0), (4.0, 16.0), (5.2, 16.0), (6.2, 14.0), (6.2, 12.0), (5.2, 10.0), (4.0, 10.0)]
    rear = [(2.0, 6.2), (2.0, 19.8), (3.2, 21.0), (5.0, 21.0), (7.0, 17.0), (7.0, 9.0), (5.0, 5.0), (3.2, 5.0)]
    _loft(m, GRAPHITE, 0, 2.0, 13.0, front, rear, "manta_prow")
    _loft(
        m,
        PLATE,
        0,
        1.6,
        11.5,
        [(4.1, 11.45), (4.1, 14.55), (5.0, 15.0), (5.7, 13.6), (5.7, 12.4), (5.0, 11.0)],
        [(5.4, 6.55), (5.4, 19.45), (6.5, 20.0), (7.2, 18.6), (7.2, 7.4), (6.5, 6.0)],
        "knife_nose_team",
    )
    m.box(GRAPHITE, (10.5, 2.0, 7), (20.5, 3.0, 15), 0.16, 0.7, 1, "core_floor")
    m.box(STEEL, (10, 3, 7), (13, 7, 15), 0.18, 0.7, 0, "core_front")
    m.box(GRAPHITE, (17, 3, 7), (20, 7, 15), 0.18, 0.7, 0, "core_rear")
    m.box(SLATE, (13, 3, 7), (17, 7, 9), 0.12, 0.35, 0, "core_port")
    m.box(SLATE, (13, 3, 13), (17, 7, 15), 0.12, 0.35, 0, "core_starboard")
    m.box(GRAPHITE, (9.5, 7.0, 6), (24.5, 7.9, 20), 0.22, 1.3, 1, "low_core_deck")
    wing = [(4.0, 7), (3.8, 18), (5.0, 27), (8.7, 23), (9.0, 12), (7.0, 5)]
    for outline in (wing, _mirror_z(wing, 26)):
        m.extrusion(GRAPHITE, 1, 4.7, 6.15, outline, 0.14, "swept_hull_wing")
    plate_wing = [(4.15, 9), (4.1, 17), (5.1, 24.5), (7.2, 21.5), (8.0, 13), (6.6, 8)]
    for outline in (plate_wing, _mirror_z(plate_wing, 26)):
        m.extrusion(PLATE, 1, 6.1, 6.72, outline, 0.08, "wing_team_blade")
    m.cylinder(STEEL, 1, 7.45, 8.0, 13, 17, 6.5, 16, 0.1, "static_skimmer_race")
    for z in (6.5, 19.5):
        for x in (11, 16, 21):
            m.bolt(1, 7.9, 1, z, x, 0.13, ALLOY)


def _eidolon_engine(m):
    m.member("Engine", pads=3, faces=4)
    m.role = 3
    m.box(GRAPHITE, (20, 3.0, 8), (29.5, 6.8, 18), 0.28, 1.0, 0, "skimmer_engine")
    for z in (9.4, 13.0, 16.6):
        m.cylinder(COPPER, 0, 21.0, 30.8, 4.8, z, 1.3, 12, 0.1, "turbine_core")
    for i in range(8):
        z = 8.1 + i * 1.4
        m.box(ALLOY if i % 2 else SLATE, (20.8, 6.65, z), (30.5, 7.72, z + 0.34), 0.035, 0.08, 1, "low_heat_fin")
    for z in (9.0, 17.0):
        m.cylinder(GRAPHITE, 0, 28.5, 33.3, 4.7, z, 1.12, 12, 0.1, "skimmer_exhaust")
        m.cylinder(ENERGY, 0, 32.9, 33.5, 4.7, z, 0.65, 10, label="exhaust_glow")
    m.role = 1


def _eidolon_turret(m):
    m.member("MantaTurret", pads=4, faces=4)
    _ring(m, STEEL, 1, 8.0, 8.48, (13, 17), 4.75, 7.35, 10, 0.02, 0.035)
    m.cylinder(GRAPHITE, 1, 8.0, 9.1, 13, 17, 4.4, 14, 0.12, "low_rotation_hub")
    lower = [(5, 10), (5, 22), (8, 28), (18, 28), (21, 22), (21, 10), (18, 7), (8, 7)]
    upper = [(7, 10), (7, 21), (9.5, 26), (16.5, 26), (19, 21), (19, 10), (17, 8), (9, 8)]
    _loft(m, GRAPHITE, 1, 8.4, 10.65, lower, upper, "manta_turret_shell")
    crown = [(8, 11), (8, 20), (10.5, 25), (15.5, 25), (18, 20), (18, 11), (15.5, 9), (10.5, 9)]
    m.extrusion(PLATE, 1, 10.55, 11.02, crown, 0.08, "manta_crown")
    for z in (8.0, 18.0):
        m.box(IVORY, (18.5, 10.95, z), (25.0, 11.18, z + 0.48), 0.035, 0.1, 1, "crown_flash")
    for x in (11, 15, 19, 22):
        for z in (10.0, 16.0):
            m.bolt(1, 11.02, 1, z, x, 0.12, ALLOY)


def _eidolon_blades(m):
    m.member("BladeShields", parent="MantaTurret", pads=4, faces=3)
    blade = [(1.1, 15), (2.4, 9), (4.8, 6), (6.7, 16), (5.2, 29), (2.4, 25)]
    flash = [(1.45, 15), (2.75, 9.8), (4.15, 8.2), (4.85, 15.5), (3.9, 23), (2.55, 21)]
    for outline, accent, zsign in ((blade, flash, 1), (_mirror_z(blade, 26), _mirror_z(flash, 26), -1)):
        m.extrusion(GRAPHITE, 1, 8.85, 9.38, outline, 0.07, "blade_underframe")
        m.extrusion(PLATE, 1, 9.32, 9.88, outline, 0.065, "thin_manta_blade")
        m.extrusion(IVORY, 1, 9.84, 10.02, accent, 0.025, "blade_leading_flash")
        z = 1.55 if zsign == 1 else 23.55
        m.box(ORANGE, (13.3, 9.84, z), (17.0, 10.08, z + 0.9), 0.025, 0.12, 1, "blade_warning")


def _eidolon_gun(m, name, z):
    m.member(name, parent="MantaTurret", pads=2, faces=5)
    m.box(SLATE, (10.5, 8.55, z - 0.35), (18.5, 10.8, z + 5.35), 0.18, 0.65, 0, "detachable_breech")
    m.role = 4
    m.box(GRAPHITE, (11, 9, z), (34, 12, z + 5), label="continuous_kinetic_path")
    for x in (16.0, 22.0, 28.0):
        m.box(COPPER, (x, 8.76, z - 0.24), (x + 0.68, 12.24, z + 5.24), 0.08, 0.16, 0, "kinetic_coil_band")
    for side in (z - 0.34, z + 4.66):
        m.box(ALLOY, (29.5, 9.3, side), (34.0, 11.7, side + 0.68), 0.07, 0.12, 0, "muzzle_side_prong")
    m.box(STEEL, (30.5, 8.55, z + 0.6), (34.0, 9.12, z + 4.4), 0.06, 0.2, 0, "lower_muzzle_blade")
    m.box(STEEL, (30.5, 11.88, z + 0.6), (34.0, 12.55, z + 4.4), 0.06, 0.2, 0, "upper_muzzle_blade")
    m.box(ALLOY, (33.4, 9.0, z), (34.0, 12.0, z + 5), label="kinetic_muzzle_face")
    m.box(GRAPHITE, (33.82, 9.75, z + 1.15), (34.0, 11.25, z + 3.85), label="dark_bore")
    m.barrel((11, 9, z), (34, 12, z + 5), axis=0)
    m.role = 1
    m.box(PLATE, (13.0, 12.0, z + 0.45), (29.2, 12.43, z + 4.55), 0.12, 0.65, 0, "gun_top_shroud")
    m.box(IVORY, (17.0, 12.38, z + 0.9), (25.5, 12.62, z + 1.35), 0.035, 0.08, 1, "kinetic_index")
    m.box(ORANGE, (27.0, 12.37, z + 3.45), (29.0, 12.62, z + 4.1), 0.025, 0.08, 1, "gun_warning")
    for x in (14.0, 18.5, 23.0):
        m.bolt(1, 12.43, 1, z + 3.9, x, 0.11, ALLOY)


def _eidolon_tail(m):
    m.member("LuminousTail", parent="MantaTurret", pads=2, faces=3)
    m.box(GRAPHITE, (5.0, 9.15, 10.0), (11.2, 10.85, 16.0), 0.16, 0.8, 0, "tail_spine")
    for i in range(5):
        z = 10.25 + i * 1.12
        m.box(ENERGY, (4.65, 9.45, z), (10.2, 10.45, z + 0.58), 0.06, 0.15, 0, "luminous_tail_vane")
        m.box(COPPER, (5.2, 10.42, z - 0.12), (10.8, 10.9, z + 0.18), 0.035, 0.08, 1, "tail_guard")
    m.box(DISPLAY, (4.45, 9.72, 11.1), (4.75, 10.18, 14.9), 0.035, 0.2, 0, "tail_afterglow")


def _eidolon_mast(m):
    m.member("AsymmetricTargetMast", parent="MantaTurret", pads=2, faces=2)
    m.cylinder(GRAPHITE, 1, 10.0, 10.8, 17.8, 9.6, 1.1, 12, 0.08, "mast_base")
    m.tube(ALLOY, (9.5, 10.45, 18.0), (9.2, 12.55, 18.4), 0.48, 10)
    m.box(GRAPHITE, (7.15, 11.7, 16.85), (10.55, 13.0, 19.85), 0.16, 0.55, 0, "offset_sensor_head")
    m.role = 5
    m.cylinder(GLASS, 0, 10.2, 10.75, 12.3, 18.35, 0.66, 12, 0.05, "mast_lens")
    m.cylinder(OPTIC, 0, 10.62, 10.95, 12.3, 18.35, 0.37, 10, label="mast_eye")
    m.box(DISPLAY, (7.55, 12.82, 17.25), (9.8, 13.0, 19.35), 0.035, 0.2, 1, "mast_display")
    m.role = 1
    m.box(ORANGE, (7.0, 11.95, 17.2), (7.3, 12.55, 18.1), 0.035, 0.1, 0, "mast_identifier")


def _eidolon_eye(m):
    m.member("AmbushEye", parent="MantaTurret", pads=2, faces=2)
    m.box(GRAPHITE, (24.0, 10.0, 11.7), (28.6, 11.55, 14.3), 0.14, 0.45, 0, "eye_recess")
    m.role = 5
    m.box(GLASS, (27.9, 10.25, 12.0), (28.9, 11.25, 14.0), 0.08, 0.3, 0, "eye_glass")
    for z in (12.45, 13.55):
        m.cylinder(DISPLAY, 0, 28.65, 29.25, 10.75, z, 0.32, 10, label="ambush_eye")
    m.role = 1


def _eidolon():
    m = Model("EidolonTank", size=(34, 13, 26), mm=200, core=(13, 3, 9, 4), split=8, base="Chassis", release=True)
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None
    _eidolon_base(m)
    _eidolon_engine(m)
    _eidolon_track(m, "PortTrack", 0.0, True)
    _eidolon_track(m, "StarboardTrack", 21.5, False)
    _eidolon_turret(m)
    _eidolon_blades(m)
    _eidolon_gun(m, "PortKinetic", 4)
    _eidolon_gun(m, "StarboardKinetic", 17)
    _eidolon_tail(m)
    _eidolon_mast(m)
    _eidolon_eye(m)
    return m


def build(kind):
    if kind == "LightningTank":
        return _lightning()
    if kind == "EidolonTank":
        return _eidolon()
    raise ValueError(kind)
