from math import cos, pi, sin

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE


def scaled(outline, factor):
    cx = sum(p[0] for p in outline) / len(outline)
    cy = sum(p[1] for p in outline) / len(outline)
    return [(cx + (x - cx) * factor, cy + (y - cy) * factor) for x, y in outline]


def lerp(a, b, t):
    return (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t)


def band(outline, low, high):
    a, b, c, d = outline
    return [lerp(a, b, low), lerp(d, c, low), lerp(d, c, high), lerp(a, b, high)]


def radial_ring(f, materials, low, high, inner, outer, count=8, bevel=0.12):
    for i in range(count):
        a = pi / 8 + i * 2 * pi / count
        b = pi / 8 + (i + 1) * 2 * pi / count
        outline = [
            (23 + inner * sin(a), 23 + inner * cos(a)),
            (23 + outer * sin(a), 23 + outer * cos(a)),
            (23 + outer * sin(b), 23 + outer * cos(b)),
            (23 + inner * sin(b), 23 + inner * cos(b)),
        ]
        mat = materials[i % len(materials)] if isinstance(materials, (list, tuple)) else materials
        f.extrusion(mat, 1, low, high, outline, bevel, "segmented annular armor")


def bolt_x(f, surface, y, z, sign=1, radius=0.2, mat=ALLOY):
    low, high = sorted((surface - sign * 0.1, surface + sign * radius))
    f.cylinder(mat, 0, low, high, y, z, radius, 6, label="locking bolt")


def bolt_y(f, x, z, surface, radius=0.2, mat=ALLOY):
    f.cylinder(mat, 1, surface - 0.1, surface + radius, z, x, radius, 6, label="locking bolt")


def bolt_z(f, x, y, surface, sign=1, radius=0.2, mat=ALLOY):
    low, high = sorted((surface - sign * 0.1, surface + sign * radius))
    f.cylinder(mat, 2, low, high, x, y, radius, 6, label="locking bolt")


def build():
    m = Model(
        "NuclearSilo",
        size=(46, 52, 46),
        mm=200,
        core=(20, 5, 20, 6),
        split=0,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    m.cylinder(RUBBER, 1, 0, 0.45, 23, 23, 21.4, 8, 0.12, "isolated foundation pad")
    m.cylinder(GRAPHITE, 1, 0.4, 1.5, 23, 23, 22, 8, 0.28, "octagonal foundation")
    radial_ring(m, [PLATE, GRAPHITE, PLATE, SLATE], 1.2, 5.2, 9, 21.5, bevel=0.16)
    radial_ring(m, [GRAPHITE, STEEL, GRAPHITE, SLATE], 12, 16, 9.5, 17.4, bevel=0.14)

    m.box(STEEL, (18, 3, 18), (28, 5, 28), 0.22, 0.8, label="reactor cradle floor")
    m.box(GRAPHITE, (18, 11, 18), (28, 13, 28), 0.22, 0.8, label="reactor cradle roof")
    m.box(SLATE, (18, 5, 18), (20, 11, 28), 0.15, label="reactor west wall")
    m.box(SLATE, (26, 5, 18), (28, 11, 28), 0.15, label="reactor east wall")
    m.box(GRAPHITE, (20, 5, 18), (26, 11, 20), 0.15, label="reactor north wall")
    m.box(GRAPHITE, (20, 5, 26), (26, 11, 28), 0.15, label="reactor south wall")

    for low, high in ((3.8, 6), (10.8, 13.2)):
        for lo, hi in (
            ((6, low, 21), (18, high, 25)),
            ((28, low, 21), (40, high, 25)),
            ((21, low, 6), (25, high, 18)),
            ((21, low, 28), (25, high, 40)),
        ):
            m.box(STEEL, lo, hi, 0.18, 0.45, label="radial load buttress")

    m.role = 3
    for lo, hi in (
        ((15, 6, 21), (18, 10, 25)),
        ((28, 6, 21), (31, 10, 25)),
        ((21, 6, 15), (25, 10, 18)),
        ((21, 6, 28), (25, 10, 31)),
    ):
        m.box(GRAPHITE, lo, hi, 0.2, 0.45, label="flux capacitor housing")
    m.cylinder(COPPER, 0, 14.7, 18.2, 8, 23, 1.25, 10, 0.12, "west flux capacitor")
    m.cylinder(COPPER, 0, 27.8, 31.3, 8, 23, 1.25, 10, 0.12, "east flux capacitor")
    m.cylinder(ENERGY, 2, 14.7, 18.2, 23, 8, 1.1, 10, 0.12, "north flux capacitor")
    m.cylinder(ENERGY, 2, 27.8, 31.3, 23, 8, 1.1, 10, 0.12, "south flux capacitor")
    m.role = 1

    for i in range(8):
        a = pi / 8 + i * pi / 4
        x = 23 + 19.3 * cos(a)
        z = 23 + 19.3 * sin(a)
        m.tube(STEEL, (x, 4.2, z), (x, 14.8, z), 0.72, 8)
        m.cylinder(COPPER, 1, 8.7, 9.55, z, x, 1.0, 8, 0.1, "rib compression collar")

    for i in range(16):
        a = pi / 16 + i * pi / 8
        bolt_y(m, 23 + 18 * cos(a), 23 + 18 * sin(a), 5.2, 0.19)

    for side in range(4):
        if side == 0:
            m.box(GRAPHITE, (38.5, 6, 18), (40, 13, 28), 0.12, label="forward exchanger cavity")
            for j in range(6):
                y = 6.8 + j * 0.85
                m.box(ALLOY, (39.8, y, 19), (40.55, y + 0.38, 27), 0.06, label="forward cooling fin")
            m.box(PLATE, (38.7, 12.4, 18.5), (40.4, 13.25, 27.5), 0.15, 0.5, label="forward armored eyebrow")
        elif side == 1:
            m.box(GRAPHITE, (6, 6, 18), (7.5, 13, 28), 0.12, label="rear exchanger cavity")
            for j in range(6):
                y = 6.8 + j * 0.85
                m.box(ALLOY, (5.45, y, 19), (6.2, y + 0.38, 27), 0.06, label="rear cooling fin")
            m.box(IVORY, (5.6, 12.4, 18.5), (7.3, 13.25, 27.5), 0.15, 0.5, label="rear armored eyebrow")
        elif side == 2:
            m.box(GRAPHITE, (18, 6, 38.5), (28, 13, 40), 0.12, label="lateral exchanger cavity")
            for j in range(6):
                y = 6.8 + j * 0.85
                m.box(ALLOY, (19, y, 39.8), (27, y + 0.38, 40.55), 0.06, label="lateral cooling fin")
            m.box(PLATE, (18.5, 12.4, 38.7), (27.5, 13.25, 40.4), 0.15, 0.5, label="lateral armored eyebrow")
        else:
            m.box(GRAPHITE, (18, 6, 6), (28, 13, 7.5), 0.12, label="lateral exchanger cavity")
            for j in range(6):
                y = 6.8 + j * 0.85
                m.box(ALLOY, (19, y, 5.45), (27, y + 0.38, 6.2), 0.06, label="lateral cooling fin")
            m.box(SLATE, (18.5, 12.4, 5.6), (27.5, 13.25, 7.3), 0.15, 0.5, label="lateral armored eyebrow")

    m.member("service", parent=m.base, pads=2, faces=8)
    service_outline = [(31, 3), (40, 3), (44, 7), (44, 11), (40, 14), (31, 14)]
    m.extrusion(GRAPHITE, 2, 8, 18, service_outline, 0.25, "angular service pod")
    m.extrusion(PLATE, 2, 7.7, 8.4, service_outline, 0.12, "service pod team shell")
    m.extrusion(IVORY, 2, 7.45, 7.9, scaled(service_outline, 0.68), 0.1, "service access inset")
    m.box(DISPLAY, (43.75, 7.1, 10), (44.18, 10, 16), 0.08, 0.35, axis=0, label="service status display")
    m.box(GLASS, (44.1, 7.4, 10.4), (44.25, 9.7, 15.6), 0.04, 0.25, axis=0, label="display glass")
    for i in range(6):
        x = 32.5 + i * 1.55
        m.box(SLATE, (x, 5.2, 17.8), (x + 0.65, 11.4, 18.45), 0.08, label="service vertical heat sink")
    for i in range(6):
        z = 9.5 + i * 1.25
        m.box(ALLOY, (33, 13.8, z), (39, 14.45, z + 0.48), 0.07, label="service roof exchanger")
    for y in (8, 10):
        for z in (9, 17):
            bolt_x(m, 44, y, z, radius=0.18)
    m.box(ORANGE, (32, 13.85, 8.5), (34, 14.3, 9.5), 0.06, label="service caution tab")
    m.box(ORANGE, (32, 13.85, 16.5), (34, 14.3, 17.5), 0.06, label="service caution tab")
    m.tube(STEEL, (34, 14.1, 11), (39, 14.1, 11), 0.18, 8)
    m.tube(STEEL, (34, 14.1, 15), (39, 14.1, 15), 0.18, 8)
    bolt_z(m, 34, 7, 7.7, -1, 0.2)
    bolt_z(m, 38, 7, 7.7, -1, 0.2)

    m.member(m.base)
    m.member("crown", parent=m.base, pads=4, faces=16)
    m.cylinder(GRAPHITE, 1, 16, 17.3, 23, 23, 16.2, 12, 0.22, "rotating crown plate")
    radial_ring(m, [PLATE, GRAPHITE, IVORY, GRAPHITE], 17, 19, 10.8, 16.2, bevel=0.14)
    radial_ring(m, [STEEL, GRAPHITE], 17, 18.6, 3.8, 11.2, bevel=0.1)
    for lo, hi in (
        ((12, 17.2, 21.5), (20, 18.6, 24.5)),
        ((26, 17.2, 21.5), (34, 18.6, 24.5)),
        ((21.5, 17.2, 12), (24.5, 18.6, 20)),
        ((21.5, 17.2, 26), (24.5, 18.6, 34)),
    ):
        m.box(STEEL, lo, hi, 0.16, 0.4, label="crown radial weapon bridge")

    for x, z in ((18, 18), (26, 18), (18, 26), (26, 26)):
        m.box(GRAPHITE, (x, 18, z), (x + 2, 44, z + 2), 0.18, 0.35, label="open accelerator cage")
    for y in (24, 36):
        m.box(STEEL, (18, y, 18), (28, y + 1.2, 20), 0.12, label="cage north crossmember")
        m.box(STEEL, (18, y, 26), (28, y + 1.2, 28), 0.12, label="cage south crossmember")
        m.box(STEEL, (18, y, 20), (20, y + 1.2, 26), 0.12, label="cage west crossmember")
        m.box(STEEL, (26, y, 20), (28, y + 1.2, 26), 0.12, label="cage east crossmember")

    m.role = 4
    m.box(GRAPHITE, (20, 16, 20), (26, 48, 26), label="solid vertical rift accelerator")
    for x, z in ((19, 19), (25, 19), (19, 25), (25, 25)):
        m.box(STEEL, (x, 20, z), (x + 2, 46, z + 2), 0.12, 0.25, label="accelerator corner rail")
    for lo, hi in (
        ((18.7, 22, 19.4), (19.2, 44, 20.6)),
        ((26.8, 22, 19.4), (27.3, 44, 20.6)),
        ((18.7, 22, 25.4), (19.2, 44, 26.6)),
        ((26.8, 22, 25.4), (27.3, 44, 26.6)),
    ):
        m.box(ENERGY, lo, hi, 0.08, label="exposed rift conduit")
    m.role = 1

    radial_ring(m, [STEEL, COPPER, STEEL, GRAPHITE], 45, 47.2, 4.1, 7.8, bevel=0.1)
    for lo, hi in (
        ((16.5, 45, 21), (20, 48, 25)),
        ((26, 45, 21), (29.5, 48, 25)),
        ((21, 45, 16.5), (25, 48, 20)),
        ((21, 45, 26), (25, 48, 29.5)),
    ):
        m.box(GRAPHITE, lo, hi, 0.18, 0.55, label="muzzle locking claw")
    m.role = 4
    for lo, hi in (
        ((19.2, 46.4, 21.5), (20.4, 48.6, 24.5)),
        ((25.6, 46.4, 21.5), (26.8, 48.6, 24.5)),
        ((21.5, 46.4, 19.2), (24.5, 48.6, 20.4)),
        ((21.5, 46.4, 25.6), (24.5, 48.6, 26.8)),
    ):
        m.box(ENERGY, lo, hi, 0.1, 0.25, label="rift crown luminous tooth")
    m.role = 1
    for x, z in ((17.2, 22), (28.1, 22), (22, 17.2), (22, 28.1)):
        m.box(ORANGE, (x, 47.7, z), (x + 0.7, 48.05, z + 2), 0.05, label="muzzle warning insert")
    for i in range(12):
        a = i * pi / 6
        bolt_y(m, 23 + 13 * cos(a), 23 + 13 * sin(a), 19, 0.21)

    m.member("port_door", parent="crown", pads=2, faces=8)
    port = [(20, 17), (23, 10), (42, 3), (45, 10)]
    m.box(GRAPHITE, (16, 16, 15), (22, 22, 19), 0.2, 0.6, label="port main hinge pedestal")
    m.box(STEEL, (16, 16, 11), (22, 19, 14), 0.16, 0.45, label="port secondary bearing pad")
    m.box(GRAPHITE, (17, 18, 12), (21, 21, 16), 0.16, 0.35, label="port bearing bridge")
    m.extrusion(GRAPHITE, 0, 17, 21, port, 0.22, "port open shell door")
    m.extrusion(PLATE, 0, 16.6, 17.4, port, 0.12, "port bold outer shell")
    m.extrusion(IVORY, 0, 16.35, 16.75, scaled(port, 0.61), 0.08, "port ivory heraldic inset")
    for low, high in ((0.18, 0.23), (0.48, 0.54), (0.77, 0.83)):
        m.extrusion(COPPER, 0, 20.75, 21.3, band(port, low, high), 0.04, "port inner folding rib")
    m.extrusion(ENERGY, 0, 16.15, 16.55, band(port, 0.4, 0.46), 0.04, "port rift telltale")
    m.cylinder(STEEL, 0, 15.8, 22.2, 20, 17, 1.55, 12, 0.12, "port main hinge")
    m.cylinder(COPPER, 0, 15.6, 16.4, 20, 17, 1.25, 10, 0.08, "port hinge outer collar")
    m.cylinder(COPPER, 0, 21.4, 22.2, 20, 17, 1.25, 10, 0.08, "port hinge inner collar")
    for y, z in ((23, 13), (30, 11), (40, 8)):
        bolt_x(m, 16.6, y, z, -1, 0.22)

    m.member("starboard_door", parent="crown", pads=2, faces=8)
    starboard_lower = [(19, 29), (23, 36), (34, 43), (38, 36)]
    starboard_upper = [(33, 36), (37, 43), (45, 38), (42, 32)]
    m.box(GRAPHITE, (24, 16, 27), (30, 22, 32), 0.2, 0.6, label="starboard hinge pedestal")
    m.box(STEEL, (24, 16, 33), (30, 19, 36), 0.16, 0.45, label="starboard secondary bearing")
    m.box(GRAPHITE, (25, 18, 30), (29, 21, 34), 0.16, 0.35, label="starboard bearing bridge")
    for outline in (starboard_lower, starboard_upper):
        m.extrusion(GRAPHITE, 0, 25, 29, outline, 0.22, "starboard folded shell leaf")
        m.extrusion(PLATE, 0, 28.6, 29.4, outline, 0.12, "starboard bold outer leaf")
        m.extrusion(IVORY, 0, 29.25, 29.65, scaled(outline, 0.58), 0.08, "starboard ivory inset")
        for low, high in ((0.2, 0.26), (0.52, 0.58), (0.8, 0.86)):
            m.extrusion(COPPER, 0, 24.7, 25.3, band(outline, low, high), 0.04, "starboard folding rib")
    m.extrusion(ENERGY, 0, 29.45, 29.85, band(starboard_lower, 0.38, 0.45), 0.04, "starboard rift telltale")
    m.extrusion(ORANGE, 0, 29.45, 29.85, band(starboard_upper, 0.62, 0.69), 0.04, "starboard caution insert")
    m.cylinder(STEEL, 0, 24, 30, 20, 30, 1.45, 12, 0.12, "starboard root hinge")
    m.cylinder(STEEL, 0, 24, 30, 35, 37, 1.35, 12, 0.12, "starboard folding hinge")
    m.cylinder(COPPER, 0, 29.4, 30.2, 35, 37, 1.1, 10, 0.08, "starboard hinge collar")
    for y, z in ((25, 35), (32, 38), (40, 37)):
        bolt_x(m, 29.4, y, z, 1, 0.22)

    m.member("port_wing", parent="port_door", pads=2, faces=6)
    m.box(STEEL, (6, 29, 6), (22, 31, 9), 0.18, 0.45, label="port deflector main spar")
    m.box(GRAPHITE, (17, 35, 4), (22, 37, 7), 0.16, 0.4, label="port deflector upper lug")
    m.tube(COPPER, (20, 30, 7), (20, 36, 5.8), 0.48, 8)
    for i in range(4):
        x = 5 + i * 4
        vane = [(x, 29), (x + 1.8, 24.5), (x + 6.8, 27), (x + 4.5, 31)]
        m.extrusion(PLATE, 2, 5, 7.2, vane, 0.14, "port segmented deflector")
        m.extrusion(GRAPHITE, 2, 4.75, 5.15, scaled(vane, 0.57), 0.06, "port deflector graphite inset")
        bolt_z(m, x + 2.2, 29.2, 7.2, 1, 0.24, COPPER)

    m.member("starboard_wing", parent="starboard_door", pads=2, faces=6)
    m.box(STEEL, (18, 26, 37), (34, 28, 40), 0.18, 0.45, label="starboard deflector spar")
    m.box(GRAPHITE, (25, 31, 39), (31, 33, 42), 0.16, 0.4, label="starboard deflector upper lug")
    m.tube(COPPER, (28, 27, 39), (28, 32, 40.5), 0.48, 8)
    for i in range(3):
        x = 16 + i * 7
        vane = [(x, 26), (x + 2, 20.5), (x + 8, 23), (x + 5.5, 28)]
        m.extrusion(PLATE, 2, 37.5, 39.6, vane, 0.14, "starboard segmented deflector")
        m.extrusion(IVORY, 2, 39.45, 39.85, scaled(vane, 0.55), 0.06, "starboard deflector ivory inset")
        bolt_z(m, x + 2.4, 26.2, 39.6, 1, 0.24, COPPER)

    m.member("spine", parent="crown", pads=2, faces=8)
    m.box(GRAPHITE, (8.5, 17, 21), (12, 39, 25), 0.22, 0.6, label="rear cable spine")
    m.box(STEEL, (10, 16, 26), (14, 19, 29), 0.16, 0.4, label="spine secondary foot")
    m.box(STEEL, (10, 17, 24), (12, 20, 27), 0.14, label="spine foot bridge")
    for i in range(9):
        y = 20.5 + i * 1.75
        m.box(ALLOY, (7, y, 20), (9, y + 0.42, 26), 0.07, label="spine heat exchanger fin")
    m.tube(RUBBER, (8.1, 18, 21.8), (8.1, 39, 21.8), 0.38, 8)
    m.tube(COPPER, (8.05, 18, 24.2), (8.05, 38, 24.2), 0.31, 8)
    m.tube(RUBBER, (10, 38, 22), (20, 43, 22), 0.45, 8)
    m.tube(COPPER, (10, 37, 24), (20, 32, 24), 0.34, 8)
    for y in (21, 26, 31, 36):
        m.box(COPPER, (7.7, y, 20.7), (9, y + 0.65, 25.3), 0.1, 0.35, label="spine cable clamp")
    for y in (23.5, 30, 36.5):
        bolt_x(m, 7, y, 23, -1, 0.2)

    m.member("survey_sensor", parent="spine", pads=1, faces=6)
    m.box(STEEL, (10, 36, 21.5), (14, 39, 24.5), 0.18, 0.4, label="survey sensor mount")
    sensor_outline = [(35, 20), (38, 20), (40, 23), (38, 26), (35, 26)]
    m.extrusion(GRAPHITE, 0, 13, 18, sensor_outline, 0.2, "angular survey sensor housing")
    m.box(IVORY, (14, 38, 19.8), (18, 39, 20.65), 0.1, label="sensor upper brow")
    m.box(SLATE, (14, 38, 25.35), (18, 39, 26.2), 0.1, label="sensor lower brow")
    m.role = 5
    m.cylinder(OPTIC, 0, 17.6, 18.4, 37.5, 23, 1.5, 12, 0.1, "survey primary optic")
    m.cylinder(DISPLAY, 0, 18.2, 18.5, 37.5, 23, 1.0, 12, 0.06, "survey luminous aperture")
    m.cylinder(GLASS, 0, 18.45, 18.58, 37.5, 23, 0.82, 12, label="survey protective glass")
    m.role = 1
    for y, z in ((36, 21), (36, 25), (39, 21), (39, 25)):
        bolt_x(m, 18, y, z, 1, 0.16)

    m.member("rift_sensor", parent="crown", pads=1, faces=6)
    m.box(GRAPHITE, (28, 45, 21.5), (31, 48, 24.5), 0.18, 0.5, label="rift sensor outrigger")
    m.box(STEEL, (29.2, 47.5, 22), (30.8, 49, 24), 0.12, 0.25, label="rift sensor mast foot")
    m.cylinder(COPPER, 1, 48.5, 51, 23, 30, 0.85, 8, 0.1, "rift sensor mast")
    m.role = 5
    m.cylinder(OPTIC, 1, 50.5, 52, 23, 30, 0.68, 6, 0.08, "rift alignment crystal")
    m.cylinder(DISPLAY, 1, 49.2, 50.8, 23, 30, 1.0, 8, 0.08, "rift sensor luminous collar")
    m.role = 1
    for z in (21.8, 24.2):
        bolt_y(m, 30, z, 48, 0.17)

    m.barrel((20, 16, 20), (26, 48, 26), axis=1)
    return m
