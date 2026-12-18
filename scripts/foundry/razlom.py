from math import cos, pi, sin

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE


def _ellipse(cz, cx, rz, rx, count=12):
    return [
        (cz + rz * sin(i * 2 * pi / count), cx + rx * cos(i * 2 * pi / count))
        for i in range(count)
    ]


def _sector(cz, cx, inner_z, inner_x, outer_z, outer_x, a, b):
    return [
        (cz + inner_z * sin(a), cx + inner_x * cos(a)),
        (cz + outer_z * sin(a), cx + outer_x * cos(a)),
        (cz + outer_z * sin(b), cx + outer_x * cos(b)),
        (cz + inner_z * sin(b), cx + inner_x * cos(b)),
    ]


def _scaled(outline, factor):
    cy = sum(p[0] for p in outline) / len(outline)
    cz = sum(p[1] for p in outline) / len(outline)
    return [(cy + (y - cy) * factor, cz + (z - cz) * factor) for y, z in outline]


def _band(outline, first, second, depth):
    cy = sum(p[0] for p in outline) / len(outline)
    cz = sum(p[1] for p in outline) / len(outline)
    a = outline[first]
    b = outline[second]
    return [
        a,
        b,
        (b[0] + (cy - b[0]) * depth, b[1] + (cz - b[1]) * depth),
        (a[0] + (cy - a[0]) * depth, a[1] + (cz - a[1]) * depth),
    ]


def _resonator(m, index):
    angle = index * 2 * pi / 7 + 0.18
    x = 11.0 + 3.0 * cos(angle)
    z = 22.5 + 3.45 * sin(angle)
    top = 10.9 + (index % 4) * 0.72 + (index // 4) * 0.35
    m.cylinder(GRAPHITE, 1, 6.65, 7.25, z, x, 0.63, 6, 0.06, "resonator_socket")
    m.cylinder(COPPER, 1, 7.25, 7.55, z, x, 0.69, 6, 0.04, "resonator_collar")
    m.role = 5
    m.cylinder(ENERGY if index % 2 else ORANGE, 1, 7.55, top, z, x, 0.54, 3, 0.055, "resonator_prism")
    m.cylinder(OPTIC, 1, top, top + 0.34, z, x, 0.35, 3, 0.025, "resonator_tip")
    m.tube(COPPER, (11.0, 8.15, 22.5), (x, 8.15, z), 0.1, 6)
    m.role = 1


def _sail(m, outline, x):
    center_y = sum(p[0] for p in outline) / 4
    center_z = sum(p[1] for p in outline) / 4
    m.extrusion(PLATE, 0, x, x + 0.48, outline, 0.06, "concentrator_sail")
    m.extrusion(GRAPHITE, 0, x - 0.18, x, _scaled(outline, 0.86), 0.03, "sail_backing")
    m.extrusion(GLASS, 0, x + 0.48, x + 0.60, _scaled(outline, 0.64), 0.02, "waveguide_inset")
    m.extrusion(COPPER, 0, x + 0.40, x + 0.51, _band(outline, 0, 1, 0.13), label="saffron_edge")
    m.extrusion(IVORY, 0, x + 0.43, x + 0.53, _band(outline, 2, 3, 0.15), label="ivory_edge")
    diamond = [
        (center_y - 0.58, center_z),
        (center_y, center_z - 0.76),
        (center_y + 0.58, center_z),
        (center_y, center_z + 0.76),
    ]
    m.extrusion(ENERGY, 0, x + 0.60, x + 0.78, diamond, 0.025, "cyan_jewel")
    m.extrusion(OPTIC, 0, x + 0.78, x + 0.86, _scaled(diamond, 0.48), label="jewel_cap")
    for p in (_scaled(outline, 0.78)[0], _scaled(outline, 0.78)[2]):
        m.cylinder(ALLOY, 0, x + 0.48, x + 0.64, p[0], p[1], 0.12, 6, label="sail_lock")
    m.tube(GRAPHITE, (x - 0.17, outline[0][0], outline[0][1]), (x - 0.17, outline[2][0], outline[2][1]), 0.12, 6)
    m.tube(COPPER, (x - 0.19, outline[1][0], outline[1][1]), (x - 0.19, outline[3][0], outline[3][1]), 0.085, 6)


def build():
    m = Model(
        "RazlomT3",
        size=(37, 22, 45),
        mm=300,
        core=(16, 1, 20, 4),
        split=6,
        base="chassis",
        release=True,
    )

    m.extrusion(GRAPHITE, 1, 0.45, 1.0, _ellipse(22.5, 18.0, 20.0, 15.5), 0.12, "foundation_keel")
    feet = [
        (1.0, 18.5, 7.0, 26.5),
        (30.0, 18.5, 36.0, 26.5),
        (10.0, 0.8, 17.0, 6.0),
        (10.0, 39.0, 17.0, 44.2),
        (22.0, 1.5, 29.0, 6.5),
        (22.0, 38.5, 29.0, 43.5),
    ]
    for index, (x0, z0, x1, z1) in enumerate(feet):
        m.box(GRAPHITE, (x0, 0.0, z0), (x1, 0.28, z1), 0.08, 0.72, label="ground_pad")
        m.box(PLATE if index % 2 else IVORY, (x0, 0.28, z0), (x1, 0.45, z1), 0.035, 0.62, label="pad_armour")
        for x in (x0 + 1.0, x1 - 1.0):
            m.cylinder(ALLOY, 1, 0.45, 0.60, (z0 + z1) * 0.5, x, 0.15, 6, label="anchor_bolt")

    for index in range(8):
        a = index * 2 * pi / 8 + 0.032
        b = (index + 1) * 2 * pi / 8 - 0.032
        outline = _sector(22.5, 18.0, 9.0, 8.5, 20.0, 15.5, a, b)
        m.extrusion(PLATE if index % 2 else IVORY, 1, 1.0, 1.50, outline, 0.055, "foundation_petal")
        raised = _sector(22.5, 18.0, 10.1, 9.4, 18.7, 14.4, a + 0.045, b - 0.045)
        m.extrusion(SLATE if index % 2 else GRAPHITE, 1, 1.50, 1.66, raised, 0.025, "petal_inset")
        middle = (a + b) * 0.5
        for offset in (-0.075, 0.075):
            angle = middle + offset
            z = 22.5 + 14.5 * sin(angle)
            x = 18.0 + 12.0 * cos(angle)
            m.cylinder(ALLOY, 1, 1.66, 1.82, z, x, 0.14, 6, label="petal_bolt")

    m.box(GRAPHITE, (14.0, 1.0, 18.0), (16.0, 5.0, 26.0), 0.06, 0.45, label="core_wall")
    m.box(GRAPHITE, (20.0, 1.0, 18.0), (22.0, 5.0, 26.0), 0.06, 0.45, label="core_wall")
    m.box(IVORY, (16.0, 1.0, 18.0), (20.0, 5.0, 20.0), 0.05, 0.35, label="core_wall")
    m.box(IVORY, (16.0, 1.0, 24.0), (20.0, 5.0, 26.0), 0.05, 0.35, label="core_wall")
    m.box(PLATE, (14.0, 5.0, 18.0), (22.0, 5.55, 26.0), 0.08, 0.8, label="core_cap")
    m.cylinder(GRAPHITE, 1, 5.55, 6.0, 22.0, 18.0, 5.4, 16, 0.06, "static_bearing")

    for side in (0, 1):
        z0, z1 = (17.62, 18.0) if side == 0 else (26.0, 26.38)
        for index in range(6):
            x = 14.45 + index * 1.25
            m.box(COPPER if index % 3 == 0 else STEEL, (x, 1.40, z0), (x + 0.22, 4.65, z1), 0.025, label="reactor_fin")

    m.role = 3
    for x in (8.0, 23.0):
        for z in (19.5, 25.5):
            m.box(GRAPHITE, (x, 1.0, z - 1.05), (x + 5.0, 1.52, z + 1.05), 0.04, 0.2, label="engine_cradle")
            m.cylinder(SLATE, 0, x, x + 5.0, 2.25, z, 0.75, 10, 0.06, "engine_accumulator")
            m.cylinder(COPPER, 0, x + 0.42, x + 0.72, 2.25, z, 0.82, 10, label="accumulator_band")
            m.cylinder(COPPER, 0, x + 3.85, x + 4.15, 2.25, z, 0.82, 10, label="accumulator_band")
    m.role = 1

    braces = [
        ((10.0, 1.68, 13.0), (15.0, 4.6, 18.2)),
        ((10.0, 1.68, 32.0), (15.0, 4.6, 25.8)),
        ((27.0, 1.68, 13.0), (21.0, 4.6, 18.2)),
        ((27.0, 1.68, 32.0), (21.0, 4.6, 25.8)),
    ]
    for p, q in braces:
        m.tube(GRAPHITE, p, q, 0.31, 4)
        m.tube(COPPER, (p[0], p[1] + 0.12, p[2] + 0.42), (q[0], q[1], q[2] + 0.42), 0.085, 6)

    m.member("crown", parent=m.base, pads=4, faces=16)
    m.box(PLATE, (6.0, 6.0, 15.0), (26.0, 6.65, 30.0), 0.14, 3.0, label="rotating_crown")
    for index in range(12):
        angle = index * 2 * pi / 12
        x = 18.0 + 4.65 * cos(angle)
        z = 22.5 + 4.65 * sin(angle)
        m.cylinder(ALLOY, 1, 6.65, 6.83, z, x, 0.13, 6, label="crown_lock")

    m.cylinder(GRAPHITE, 1, 6.65, 7.30, 22.5, 11.0, 1.35, 8, 0.08, "cascade_socket")
    m.role = 5
    cascade = [
        (ENERGY, 7.30, 9.00, 1.00),
        (COPPER, 9.00, 9.25, 1.24),
        (ENERGY, 9.25, 11.20, 1.00),
        (ORANGE, 11.20, 11.46, 1.24),
        (DISPLAY, 11.46, 13.40, 0.96),
        (COPPER, 13.40, 13.66, 1.20),
        (ENERGY, 13.66, 15.50, 0.90),
        (OPTIC, 15.50, 16.10, 0.64),
    ]
    for mat, low, high, radius in cascade:
        m.cylinder(mat, 1, low, high, 22.5, 11.0, radius, 6, 0.045, "energy_cascade")
    m.role = 1
    for index in range(7):
        _resonator(m, index)

    m.member("emitter", parent="crown", pads=4, faces=12)
    for z0, z1 in ((18.2, 20.5), (24.5, 26.8)):
        m.box(GRAPHITE, (16.0, 6.65, z0), (23.0, 7.25, z1), 0.07, 0.45, label="emitter_shoe")
    m.tube(GRAPHITE, (17.0, 7.10, 19.3), (20.0, 9.70, 20.8), 0.48, 4)
    m.tube(GRAPHITE, (17.0, 7.10, 25.7), (20.0, 9.70, 24.2), 0.48, 4)

    m.role = 5
    for z0, z1 in ((18.3, 20.6), (24.4, 26.7)):
        m.extrusion(
            IVORY,
            2,
            z0,
            z1,
            [(15.3, 7.25), (21.8, 7.25), (24.0, 10.0), (18.0, 10.0)],
            0.08,
            "raked_cradle",
        )
    m.role = 4
    m.box(GRAPHITE, (16.0, 10.0, 21.0), (36.0, 13.0, 24.0), label="central_waveguide")
    m.barrel((18, 10, 21), (36, 13, 24), axis=0)
    m.role = 5

    m.box(GRAPHITE, (17.0, 9.35, 20.55), (35.8, 10.0, 24.45), 0.07, 0.35, label="lower_wave_shroud")
    m.box(IVORY, (17.0, 13.0, 20.55), (35.8, 13.65, 24.45), 0.07, 0.35, label="upper_wave_shroud")
    m.box(PLATE, (17.0, 10.0, 20.55), (35.8, 13.0, 21.0), 0.05, 0.25, axis=0, label="side_wave_shroud")
    m.box(PLATE, (17.0, 10.0, 24.0), (35.8, 13.0, 24.45), 0.05, 0.25, axis=0, label="side_wave_shroud")

    frames = [
        [(9.1, 20.1), (9.1, 24.9), (10.0, 24.45), (10.0, 20.55)],
        [(13.0, 20.55), (13.0, 24.45), (13.9, 24.9), (13.9, 20.1)],
        [(10.0, 20.1), (10.0, 20.55), (13.0, 20.55), (13.0, 20.1)],
        [(10.0, 24.45), (10.0, 24.9), (13.0, 24.9), (13.0, 24.45)],
    ]
    for outline in frames:
        m.extrusion(COPPER, 0, 35.8, 36.45, outline, 0.04, "aperture_frame")
        m.extrusion(DISPLAY, 0, 36.45, 36.55, _scaled(outline, 0.58), label="aperture_light")
    for y, z in ((9.48, 20.48), (9.48, 24.52), (13.50, 20.48), (13.50, 24.52)):
        m.cylinder(ALLOY, 0, 36.45, 36.61, y, z, 0.11, 6, label="aperture_lock")

    for index in range(12):
        x = 18.2 + index * 1.45
        for z in (20.75, 23.75):
            m.box(COPPER if index % 4 == 0 else GRAPHITE, (x, 13.65, z), (x + 0.18, 14.35, z + 0.50), 0.025, label="heat_fin")

    for index in range(8):
        x = 18.6 + index * 2.1
        m.cylinder(ENERGY, 2, 20.15, 20.55, x, 11.5, 0.34, 8, 0.025, "pulse_capacitor")
        m.cylinder(COPPER, 2, 20.03, 20.15, x, 11.5, 0.41, 8, label="capacitor_collar")
        m.cylinder(ENERGY, 2, 24.45, 24.85, x, 11.5, 0.34, 8, 0.025, "pulse_capacitor")
        m.cylinder(COPPER, 2, 24.85, 24.97, x, 11.5, 0.41, 8, label="capacitor_collar")
    m.role = 1

    m.member("sails", parent="emitter", pads=6, faces=8)
    m.role = 5
    panels = [
        ([(9.2, 24.4), (9.0, 29.6), (16.9, 29.6), (15.4, 24.4)], 31.8),
        ([(9.0, 29.9), (10.2, 34.9), (20.0, 34.9), (16.9, 29.9)], 28.8),
        ([(10.2, 35.2), (13.0, 40.0), (19.0, 39.2), (20.0, 35.2)], 24.9),
    ]
    for side in (-1, 1):
        for index, (source, x) in enumerate(panels):
            outline = source if side == 1 else [(y, 45.0 - z) for y, z in source]
            _sail(m, outline, x)
            center_y = sum(p[0] for p in outline) / 4
            center_z = sum(p[1] for p in outline) / 4
            start = (17.5 + index * 0.4, 11.0 + index * 0.35, 22.5 + side * 1.6)
            target = (x - 0.18, center_y, center_z)
            m.tube(GRAPHITE, start, target, 0.28, 6)
            m.tube(
                COPPER,
                (18.0 + index * 0.4, 9.65, 22.5 + side),
                (x - 0.20, center_y - 0.8, center_z),
                0.10,
                6,
            )
            m.cylinder(SLATE, 0, x - 0.42, x - 0.10, center_y, center_z, 0.48, 8, 0.035, "sail_knuckle")
            m.cylinder(ORANGE, 0, x - 0.50, x - 0.42, center_y, center_z, 0.32, 8, label="knuckle_band")
    m.role = 1

    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None
    return m
