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


def prism_z(frame, mat, z0, z1, outline, bevel=0, label="cut plate"):
    frame.extrusion(mat, 2, z0, z1, outline, bevel, label)


def bolt_z(frame, z0, z1, x, y, radius=0.16, mat=ALLOY):
    frame.cylinder(mat, 2, z0, z1, x, y, radius, 6, label="locking bolt")


def radial_tooth(frame, cx, cy, z0, z1, angle, inner, outer, width=0.1):
    outline = [
        (cx + inner * cos(angle - width), cy + inner * sin(angle - width)),
        (cx + outer * cos(angle - width * 0.62), cy + outer * sin(angle - width * 0.62)),
        (cx + outer * cos(angle + width * 0.62), cy + outer * sin(angle + width * 0.62)),
        (cx + inner * cos(angle + width), cy + inner * sin(angle + width)),
    ]
    prism_z(frame, GRAPHITE, z0, z1, outline, 0.05, "replaceable milling tooth")


def chassis(m):
    m.box(GRAPHITE, (9, 6.3, 11), (68, 9.6, 15), 0.35, 0.8, 0, "port longitudinal spine")
    m.box(GRAPHITE, (9, 6.3, 25), (68, 9.6, 29), 0.35, 0.8, 0, "starboard longitudinal spine")
    m.box(SLATE, (8, 9.2, 10), (26, 11, 30), 0.3, 1.4, 1, "rear service deck")
    m.box(GRAPHITE, (46, 9.2, 11), (66, 12, 29), 0.35, 1.6, 1, "forward bearing deck")
    m.box(IVORY, (28, 8.2, 14), (42, 10, 26), 0.25, 1.2, 1, "core load saddle")
    m.box(GRAPHITE, (63, 6.5, 13), (70, 10, 27), 0.3, 1.5, 0, "collector crosshead")
    m.box(GRAPHITE, (6, 7, 11), (11, 11, 29), 0.3, 1.5, 0, "rear radiator crosshead")

    for x in (10.5, 26.5, 47.5, 65.5):
        for z0, z1 in ((6.5, 15), (25, 33.5)):
            m.box(
                IVORY,
                (x - 2.5, 6.2, z0),
                (x + 2.5, 9.1, z1),
                0.28,
                0.8,
                0,
                "track load outrigger",
            )
            m.box(
                COPPER,
                (x - 1.5, 8.8, z0 + 0.4),
                (x + 1.5, 9.35, z0 + 1.1),
                0.1,
                0.2,
                0,
                "outrigger witness plate",
            )

    m.box(PLATE, (48, 11.8, 12), (61.5, 12.45, 18), 0.18, 1.1, 1, "forward team deck")
    m.box(PLATE, (48, 11.8, 22), (61.5, 12.45, 28), 0.18, 1.1, 1, "forward team deck")
    for z in (13, 15, 23, 25):
        m.box(ORANGE, (58, 12.35, z), (61, 12.58, z + 0.55), 0.05, label="deck hazard inset")
    for x in (14.5, 20.5, 26.8):
        m.box(GRAPHITE, (x - 0.6, 6.7, 14.5), (x + 0.6, 7.9, 17.5), 0.08, label="underbody line mount")
        m.box(GRAPHITE, (x - 0.6, 6.7, 22.5), (x + 0.6, 7.9, 25.5), 0.08, label="underbody line mount")
    m.tube(STEEL, (10.5, 7.2, 17), (27.4, 7.2, 17), 0.42, 8)
    m.tube(STEEL, (10.5, 7.2, 23), (27.4, 7.2, 23), 0.42, 8)
    m.tube(COPPER, (41.5, 8.4, 20), (65, 8.4, 20), 0.32, 8)


def track_assembly(m, name, centers, z0, z1):
    m.member(name, parent=m.base, pads=4, faces=6, drive=True)
    for cx in centers:
        m.cylinder(GRAPHITE, 2, z0, z1, cx, 5, 4.1, 16, 0.16, "track return drum")
        for k in range(4):
            m.arc(
                RUBBER,
                cx,
                5,
                z0 - 0.08,
                z1 + 0.08,
                4.0,
                4.5,
                k * pi / 2,
                (k + 1) * pi / 2,
                0.05,
            )

    m.box(RUBBER, (centers[0], 8.2, z0), (centers[1], 9.18, z1), 0.12, label="upper tread run")
    m.box(RUBBER, (centers[0], 0.85, z0), (centers[1], 1.78, z1), 0.12, label="lower tread run")

    for j in range(8):
        x = centers[0] + (centers[1] - centers[0]) * j / 7
        mat = ORANGE if j in (2, 6) else RUBBER
        m.box(mat, (x - 0.62, 8.82, z0 - 0.12), (x + 0.62, 9.62, z1 + 0.12), 0.08, 0.12, label="upper traction cleat")
        m.box(RUBBER, (x - 0.62, 0.38, z0 - 0.12), (x + 0.62, 1.2, z1 + 0.12), 0.08, 0.12, label="lower traction cleat")

    bogie = name.replace("track", "bogie")
    m.member(bogie, parent=name, pads=3, faces=5)
    left = z0 < 20
    bz0, bz1 = (0.65, 1.25) if left else (38.75, 39.35)
    m.box(
        STEEL,
        (centers[0] - 1.8, 4.05, bz0),
        (centers[1] + 1.8, 6.15, bz1),
        0.18,
        0.8,
        2,
        "bogie equalizer",
    )
    for cx in centers:
        m.cylinder(ALLOY, 2, bz0 - 0.08, bz1 + 0.08, cx, 5, 2.35, 14, 0.12, "final drive hub")
        m.cylinder(GRAPHITE, 2, bz0 - 0.14, bz1 + 0.14, cx, 5, 1.15, 12, 0.08, "hub bearing")
        m.cylinder(COPPER, 2, bz0 - 0.17, bz1 + 0.17, cx, 5, 0.48, 8, label="hub lock")

    for j in range(1, 4):
        x = centers[0] + (centers[1] - centers[0]) * j / 4
        m.cylinder(SLATE, 2, bz0, bz1, x, 3.55, 1.52, 12, 0.1, "road roller")
        m.cylinder(ALLOY, 2, bz0 - 0.06, bz1 + 0.06, x, 3.55, 0.48, 8, label="roller axle")

    zm = (bz0 + bz1) * 0.5
    for cx, direction in ((centers[0], 1), (centers[1], -1)):
        mid = cx + direction * 4.1
        m.tube(IVORY, (cx, 5.8, zm), (mid, 3.8, zm), 0.3, 8)
        m.tube(STEEL, (cx, 6.6, zm), (mid, 4.7, zm), 0.42, 10)
        m.tube(COPPER, (mid - direction * 1.8, 5.25, zm), (mid + direction * 1.1, 4.25, zm), 0.22, 8)

    shield = name.replace("track", "shield")
    m.member(shield, parent=name, pads=3, faces=5)
    sz0, sz1 = (0.5, 1.15) if left else (38.85, 39.5)
    x0, x1 = centers[0] - 3.6, centers[1] + 3.6
    outline = [(x0, 6.2), (x1, 6.2), (x1 - 1.6, 9.4), (x0 + 1.6, 9.4)]
    prism_z(m, PLATE, sz0, sz1, outline, 0.16, "floating track shield")
    m.box(IVORY, (x0 + 1, 5.95, sz0), (x1 - 1, 6.55, sz1), 0.1, 0.25, 2, "shield lower wear rail")

    hz0, hz1 = (0.5, 0.61) if left else (39.39, 39.5)
    for j in range(3):
        x = x0 + 4.0 + j * 5.0
        prism_z(
            m,
            ORANGE,
            hz0,
            hz1,
            [(x, 6.85), (x + 0.75, 6.85), (x + 1.65, 8.65), (x + 0.9, 8.65)],
            0.025,
            "saffron hazard inlay",
        )

    bz = (0.5, 0.69) if left else (39.31, 39.5)
    for x in (x0 + 2.1, x1 - 2.1):
        for y in (6.75, 8.75):
            bolt_z(m, *bz, x, y, 0.18)
    m.box(DISPLAY, (x1 - 3.1, 8.05, hz0), (x1 - 1.55, 8.5, hz1), 0.05, label="track position light")
    m.box(OPTIC, (x0 + 1.8, 7.75, hz0), (x0 + 2.35, 8.35, hz1), 0.04, label="shield survey jewel")


def core_cradle(m):
    m.member("core_cradle", parent=m.base, pads=4, faces=8)
    m.box(IVORY, (29, 8.9, 14), (32, 10, 25), 0.15, 0.5, 1, "cradle port foot")
    m.box(IVORY, (37, 8.9, 14), (40, 10, 25), 0.15, 0.5, 1, "cradle starboard foot")
    m.box(GRAPHITE, (32, 8.9, 14), (37, 10, 17), 0.15, label="cradle rear foot")
    m.box(GRAPHITE, (32, 8.9, 22), (37, 10, 25), 0.15, label="cradle forward foot")
    m.box(IVORY, (29.5, 10, 14.5), (32, 16, 24.5), 0.22, 0.75, 0, "core rear armor")
    m.box(GRAPHITE, (32, 10, 14.5), (37, 16, 17), 0.2, 0.6, 2, "core port bulkhead")
    m.box(GRAPHITE, (32, 10, 22), (37, 16, 24.5), 0.2, 0.6, 2, "core starboard bulkhead")
    m.box(IVORY, (37, 10, 14.5), (40, 16, 17), 0.2, 0.5, 0, "torque port aft jamb")
    m.box(IVORY, (37, 10, 22), (40, 16, 24.5), 0.2, 0.5, 0, "torque port fore jamb")
    m.box(IVORY, (37, 13.5, 17), (40, 16, 22), 0.18, 0.5, 0, "torque port lintel")
    m.box(GRAPHITE, (31.5, 15, 16.5), (37.5, 16.1, 22.5), 0.22, 0.8, 1, "armored core roof")
    m.box(PLATE, (29.15, 11, 17), (29.65, 15, 22), 0.12, 0.55, 0, "cradle team panel")
    m.box(COPPER, (30, 16, 18), (37, 16.38, 19), 0.08, label="roof grounding strap")
    m.box(DISPLAY, (33, 16, 20), (36, 16.32, 21), 0.06, label="core status slit")
    for y in (11.2, 14.4):
        for z in (15.5, 23.5):
            m.cylinder(ALLOY, 0, 29.1, 29.55, y, z, 0.17, 6, label="cradle locking bolt")


def engine(m):
    m.member("engine", parent=m.base, pads=4, faces=6)
    m.box(GRAPHITE, (9, 10.4, 10.5), (16.9, 12, 15), 0.25, 0.7, 0, "port engine cradle")
    m.box(GRAPHITE, (9, 10.4, 25), (16.9, 12, 29.5), 0.25, 0.7, 0, "starboard engine cradle")
    m.box(IVORY, (9, 10.6, 17), (16.9, 12.1, 23), 0.2, 0.8, 0, "central engine saddle")

    m.role = 3
    for z in (12.5, 20, 27.5):
        m.cylinder(SLATE, 0, 9, 16.6, 14.5, z, 3.0, 14, 0.22, "exposed power chamber")
        m.cylinder(COPPER, 0, 8.65, 9.55, 14.5, z, 3.18, 14, 0.08, "chamber aft clamp")
        m.cylinder(COPPER, 0, 16.1, 16.9, 14.5, z, 3.18, 14, 0.08, "chamber fore clamp")
    for x in (11.5, 15.0):
        m.tube(ENERGY, (x, 14.5, 12.5), (x, 14.5, 27.5), 0.68, 10)
    m.role = 1

    m.box(GRAPHITE, (6.4, 10, 9.8), (9.5, 12, 30.2), 0.2, 0.6, 0, "radiator lower manifold")
    m.box(GRAPHITE, (2.2, 19.15, 9.8), (7.4, 20, 30.2), 0.16, 0.5, 0, "radiator upper manifold")
    for j in range(12):
        z = 10.15 + j * 1.75
        mat = COPPER if j in (2, 7) else SLATE
        m.box(mat, (2, 10.8, z), (7.2, 19.5, z + 0.48), 0.08, 0.12, 0, "heat exchanger fin")

    for x in (11, 13.5, 16):
        m.box(GRAPHITE, (x - 0.45, 17.45, 12.1), (x + 0.45, 18.4, 27.9), 0.08, label="capacitor bus bar")
        for z in (12.5, 27.5):
            m.cylinder(COPPER, 1, 17.1, 20.2, z, x, 0.64, 10, 0.08, "pulse capacitor")
            m.cylinder(ENERGY, 1, 20.0, 20.65, z, x, 0.39, 8, label="capacitor charge jewel")

    for z in (16, 24):
        m.tube(COPPER, (6.8, 18.2, z), (16.5, 18.2, z), 0.3, 8)
        m.tube(COPPER, (6.8, 18.0, z), (6.8, 19.5, z), 0.3, 8)
    for x in (10.5, 15.4):
        m.box(ORANGE, (x, 17.1, 18.7), (x + 1.2, 18.1, 21.3), 0.12, 0.3, 1, "engine service latch")


def cartridge(m, x0, x1, z):
    y = 12.2
    m.cylinder(ALLOY, 0, x0, x1, y, z, 1.25, 10, 0.12, "recoverable alloy cartridge")
    m.cylinder(GRAPHITE, 0, x0 - 0.22, x0 + 0.28, y, z, 1.32, 10, 0.06, "cartridge aft seal")
    m.cylinder(GRAPHITE, 0, x1 - 0.28, x1 + 0.22, y, z, 1.32, 10, 0.06, "cartridge fore seal")
    mid = (x0 + x1) * 0.5
    m.cylinder(COPPER, 0, mid - 0.24, mid + 0.24, y, z, 1.29, 10, label="cartridge bonding band")
    m.box(DISPLAY, (mid - 0.52, 13.12, z - 0.42), (mid + 0.52, 13.62, z + 0.42), 0.06, label="cartridge assay tag")


def cargo_bin(m):
    m.member("cargo_bin", parent=m.base, pads=4, faces=7)
    m.box(GRAPHITE, (20, 10.2, 10), (50, 11, 15.5), 0.18, 0.8, 1, "port bin floor")
    m.box(GRAPHITE, (20, 10.2, 24.5), (50, 11, 30), 0.18, 0.8, 1, "starboard bin floor")
    m.box(SLATE, (20, 10.2, 15.5), (29, 11, 24.5), 0.18, 0.7, 1, "aft bin floor")
    m.box(SLATE, (40, 10.2, 15.5), (50, 11, 24.5), 0.18, 0.7, 1, "fore bin floor")

    left_profile = [(10.4, 10), (10.4, 12), (17.5, 11), (17.5, 8.9)]
    right_profile = [(y, 40 - z) for y, z in left_profile]
    m.extrusion(IVORY, 0, 20, 50, left_profile, 0.18, "sloped port bin wall")
    m.extrusion(IVORY, 0, 20, 50, right_profile, 0.18, "sloped starboard bin wall")
    m.box(PLATE, (20, 17.15, 8.75), (50, 18, 11.25), 0.15, 0.55, 0, "port bin rim")
    m.box(PLATE, (20, 17.15, 28.75), (50, 18, 31.25), 0.15, 0.55, 0, "starboard bin rim")
    m.box(GRAPHITE, (18.5, 10.4, 9), (21, 17.6, 31), 0.25, 1.3, 0, "rear bin bulkhead")
    m.box(GRAPHITE, (48, 10.4, 10), (51, 15.7, 30), 0.25, 1.2, 0, "front bin bulkhead")

    for x0, x1 in ((22, 31.5), (34, 47)):
        m.box(PLATE, (x0, 12, 8.75), (x1, 16.3, 9.35), 0.12, 0.55, 2, "port bold bin panel")
        m.box(PLATE, (x0, 12, 30.65), (x1, 16.3, 31.25), 0.12, 0.55, 2, "starboard bold bin panel")
        for x in (x0 + 1, x1 - 1):
            bolt_z(m, 8.68, 8.9, x, 15.5)
            bolt_z(m, 31.1, 31.32, x, 15.5)

    for x in (24, 29, 36, 41):
        prism_z(m, ORANGE, 8.7, 8.82, [(x, 12.5), (x + 0.65, 12.5), (x + 1.6, 15.4), (x + 0.95, 15.4)], label="bin hazard chevron")
        prism_z(m, ORANGE, 31.18, 31.3, [(x, 12.5), (x + 0.65, 12.5), (x + 1.6, 15.4), (x + 0.95, 15.4)], label="bin hazard chevron")

    m.member("door_yokes", parent="cargo_bin", pads=3, faces=5)
    for z0, z1 in ((10, 13), (27, 30)):
        m.box(IVORY, (17.2, 10.4, z0), (20.8, 18.1, z1), 0.22, 0.65, 0, "detachable cargo door yoke")
        m.cylinder(COPPER, 2, z0 - 0.15, z1 + 0.15, 19, 17.35, 0.68, 10, label="yoke hinge bearing")
        m.box(ORANGE, (16.95, 12, z0 + 0.4), (17.5, 15.5, z1 - 0.4), 0.08, label="yoke release latch")

    m.member("cargo_door", parent="door_yokes", pads=2, faces=6)
    m.cylinder(STEEL, 2, 10.2, 29.8, 19, 17.35, 0.48, 10, label="cargo hinge pin")
    for z0, z1 in ((13, 14.2), (25.8, 27)):
        m.box(IVORY, (17.6, 10.9, z0), (18.8, 17.4, z1), 0.14, 0.3, 0, "cargo door stile")
    for y0, y1 in ((11.1, 12.8), (13.15, 14.85), (15.2, 17.0)):
        m.box(PLATE, (17.45, y0, 14), (18.35, y1, 26), 0.14, 0.45, 0, "cargo door replaceable slat")
    m.box(ORANGE, (17.25, 13.55, 17), (17.55, 14.25, 23), 0.06, label="cargo door release stripe")

    m.member("cartridges", parent="cargo_bin", pads=4, faces=4)
    for x0, x1 in ((22, 27), (28, 33), (38, 43), (44, 49)):
        cartridge(m, x0, x1, 13)
        cartridge(m, x0, x1, 27)
    cartridge(m, 21.5, 27, 19.5)
    cartridge(m, 21.5, 27, 23)


def field_processor(m):
    m.member("field_processor", parent="cargo_bin", pads=4, faces=5)
    for x in (24, 44):
        for z in (13, 27):
            m.cylinder(GRAPHITE, 1, 7.2, 8.4, z, x, 2.05, 14, 0.12, "anti-grav field housing")
            m.cylinder(ENERGY, 1, 8.1, 10.65, z, x, 1.62, 14, 0.08, "material suspension coil")
            m.cylinder(COPPER, 1, 8.35, 8.82, z, x, 1.9, 12, label="field coil clamp")

    for x in (24, 44):
        m.box(IVORY, (x - 0.48, 17.2, 8.8), (x + 0.48, 18.9, 10.4), 0.1, label="field arch port post")
        m.box(IVORY, (x - 0.48, 17.2, 29.6), (x + 0.48, 18.9, 31.2), 0.1, label="field arch starboard post")
        m.box(GRAPHITE, (x - 0.55, 18.4, 9.2), (x + 0.55, 19.2, 30.8), 0.14, 0.3, 2, "processing field arch")
        m.box(ENERGY, (x - 0.3, 18.12, 12), (x + 0.3, 18.52, 28), 0.06, label="arch emitter")


def cabin(m):
    m.member("cab", parent=m.base, pads=4, faces=7)
    m.box(GRAPHITE, (52, 11.8, 21.6), (63.5, 13.3, 26.2), 0.16, 0.6, 1, "cab mounting plinth")
    prism_z(m, PLATE, 20, 35, [(51, 13), (65, 13), (64, 17), (52, 17)], 0.25, "cockpit lower wedge")
    m.box(IVORY, (51.4, 16.5, 20), (53.2, 23.1, 34.6), 0.2, 0.65, 0, "cab rear pressure bulkhead")
    prism_z(m, GLASS, 21, 33.6, [(64.7, 16.8), (65.5, 16.8), (61.5, 22.8), (60.7, 22.8)], 0.06, "sloped front glazing")
    prism_z(m, GLASS, 20, 20.55, [(53, 17), (60.5, 17), (58.7, 22.5), (53, 22.5)], 0.05, "port side glazing")
    prism_z(m, GLASS, 34.45, 35, [(53, 17), (60.5, 17), (58.7, 22.5), (53, 22.5)], 0.05, "starboard side glazing")
    m.box(IVORY, (52.4, 22.75, 19.6), (62.4, 24, 35.4), 0.24, 1.1, 1, "floating cockpit roof")
    m.box(PLATE, (54, 23.9, 22), (61.2, 24.48, 33), 0.16, 0.9, 1, "cab team crown")

    for z in (20.1, 34.9):
        m.tube(GRAPHITE, (52.7, 16.8, z), (52.7, 22.9, z), 0.24, 8)
        m.tube(GRAPHITE, (52.7, 22.9, z), (60.9, 22.9, z), 0.24, 8)
        m.tube(GRAPHITE, (64.9, 17, z), (61.1, 22.8, z), 0.28, 8)
    m.tube(IVORY, (60.9, 17, 20.3), (60.9, 17, 34.7), 0.2, 8)

    m.box(GRAPHITE, (54.2, 17, 25), (57.3, 18, 29.5), 0.2, 0.5, 1, "operator seat pedestal")
    m.box(SLATE, (54.1, 18, 25.2), (56.2, 20.5, 29.3), 0.25, 0.6, 0, "operator seat back")
    m.box(GRAPHITE, (58.2, 17, 23), (61, 18, 31.5), 0.16, 0.5, 0, "instrument console")
    m.box(DISPLAY, (59.2, 17.9, 24), (60.8, 18.18, 30.5), 0.06, label="panoramic control display")

    m.box(GRAPHITE, (53.3, 14.2, 34.7), (59.3, 20.8, 35.25), 0.15, 0.5, 2, "cab access door")
    m.box(ORANGE, (54, 15, 35.15), (54.6, 19.8, 35.4), 0.06, label="access door safety stripe")
    m.box(GRAPHITE, (52.8, 10.3, 34.7), (53.4, 16.0, 35.4), 0.06, label="boarding ladder stringer")
    for j in range(4):
        y = 10.5 + j * 1.65
        m.box(ALLOY, (52.5, y, 35), (55.3, y + 0.35, 37), 0.08, label="cab boarding step")
        m.box(GRAPHITE, (52.8, y - 0.25, 34.7), (53.3, y + 0.6, 35.5), 0.06, label="step outrigger")
    m.tube(COPPER, (55.1, 10.5, 36.6), (55.1, 18.0, 36.6), 0.2, 8)
    m.tube(COPPER, (55.1, 18.0, 36.6), (55.1, 18.0, 34.8), 0.2, 8)


def collector_arm(m):
    m.member("collector_arm", parent=m.base, pads=4, faces=7)
    outline = [(52.5, 8), (55.5, 11.5), (72.5, 8.0), (69.5, 4.9)]
    for z0, z1 in ((10.5, 13.5), (26.5, 29.5)):
        prism_z(m, IVORY, z0, z1, outline, 0.22, "collector box-section arm")
        prism_z(
            m,
            PLATE,
            z0 - 0.12,
            z0 + 0.18,
            [(55, 8.5), (56.4, 10.5), (66.0, 8.5), (64.8, 6.9)],
            0.08,
            "collector arm team insert",
        )
        prism_z(
            m,
            GRAPHITE,
            z0 + 0.25,
            z1 - 0.25,
            [(63.6, 6.6), (65.6, 6.1), (66.4, 1.8), (64.6, 2.0)],
            0.1,
            "scoop carrier hanger",
        )
        m.cylinder(GRAPHITE, 2, z0 - 0.35, z1 + 0.35, 55, 9.8, 2.15, 14, 0.12, "collector slew bearing")
        m.cylinder(COPPER, 2, z0 - 0.42, z1 + 0.42, 55, 9.8, 0.82, 10, label="slew bearing lock")
        m.cylinder(STEEL, 2, z0 - 0.25, z1 + 0.25, 71, 6.5, 1.9, 14, 0.1, "milling drum trunnion")
        cheek_z = (10.0, 10.25) if z0 < 20 else (29.75, 30.0)
        m.box(
            STEEL,
            (68.8, 4.3, cheek_z[0]),
            (73.2, 8.7, cheek_z[1]),
            0.06,
            0.35,
            2,
            "milling bearing cheek",
        )

        z = (z0 + z1) * 0.5
        m.tube(GRAPHITE, (54.5, 13, z), (64.5, 9.3, z), 0.72, 12)
        m.tube(STEEL, (60.5, 10.8, z), (66.2, 8.6, z), 0.4, 10)
        m.tube(COPPER, (55.2, 12.1, z + 0.65), (65.2, 8.4, z + 0.65), 0.24, 8)
        bolt_z(m, z0 - 0.18, z0 + 0.08, 55, 10, 0.24)

    for z, z_arm in ((14.0, 13.3), (26.0, 26.7)):
        m.tube(ENERGY, (55, 11.2, z), (65.4, 8.3, z), 0.28, 8)
        for x, y in ((57.5, 10.5), (64.2, 8.6)):
            m.box(
                GRAPHITE,
                (x - 0.35, y - 0.4, min(z, z_arm) - 0.2),
                (x + 0.35, y + 0.4, max(z, z_arm) + 0.2),
                0.06,
                label="arm energy conduit clamp",
            )
    m.box(ORANGE, (60, 8.8, 11), (63, 9.5, 13), 0.12, 0.35, 0, "arm transport lock")


def cutting_drive(m):
    m.member("cutting_drive", parent="core_cradle", pads=3, faces=7)
    m.role = 4
    m.box(GRAPHITE, (37, 10, 17.5), (44, 13.5, 22), 0.24, 0.6, 0, "core-fed mining torque gearbox")
    m.tube(STEEL, (43.2, 11.5, 19.75), (70.8, 6.5, 19.75), 1.25, 12)
    m.tube(COPPER, (43.2, 10.6, 18.4), (69, 6.5, 18.4), 0.58, 10)
    m.tube(GRAPHITE, (45.2, 11.14, 19.75), (50.5, 10.18, 19.75), 1.6, 12)
    m.tube(IVORY, (50.1, 10.25, 19.75), (51.2, 10.05, 19.75), 1.72, 12)
    m.tube(GRAPHITE, (59.5, 8.55, 19.75), (64.5, 7.64, 19.75), 1.55, 12)
    m.tube(ORANGE, (63.8, 7.77, 19.75), (64.7, 7.61, 19.75), 1.64, 12)
    m.role = 1


def bore_flight(m, y, angle):
    inner = 0.92
    outer = 3.18
    span = pi / 5
    outline = [
        (20 + inner * cos(angle - span), 44 + inner * sin(angle - span)),
        (20 + outer * cos(angle - span), 44 + outer * sin(angle - span)),
        (20 + outer * cos(angle + span), 44 + outer * sin(angle + span)),
        (20 + inner * cos(angle + span), 44 + inner * sin(angle + span)),
    ]
    m.extrusion(STEEL, 1, y, y + 0.44, outline, 0.055, "helical boring flight")


def bore_tooth(m, y, angle):
    outline = []
    for radius, offset in ((2.95, -0.1), (3.65, -0.055), (3.65, 0.055), (2.95, 0.1)):
        outline.append((20 + radius * cos(angle + offset), 44 + radius * sin(angle + offset)))
    m.extrusion(GRAPHITE, 1, y - 0.06, y + 0.38, outline, 0.045, "replaceable bore tooth")
    m.extrusion(
        ORANGE,
        1,
        y + 0.02,
        y + 0.2,
        [
            (20 + 3.48 * cos(angle - 0.045), 44 + 3.48 * sin(angle - 0.045)),
            (20 + 3.72 * cos(angle - 0.035), 44 + 3.72 * sin(angle - 0.035)),
            (20 + 3.72 * cos(angle + 0.035), 44 + 3.72 * sin(angle + 0.035)),
            (20 + 3.48 * cos(angle + 0.045), 44 + 3.48 * sin(angle + 0.045)),
        ],
        0.025,
        "bore tooth wear indicator",
    )


def deep_bore_mast(m):
    m.member("deep_bore_mast", parent=m.base, pads=4, faces=8)
    m.box(GRAPHITE, (40.2, 8.75, 16.2), (47.8, 10.25, 23.8), 0.22, 0.85, 1, "bore mast load shoe")
    m.box(IVORY, (40.55, 10.05, 16.55), (47.45, 10.65, 23.45), 0.16, 0.65, 1, "bore mast mounting flange")
    for x in (41.0, 47.0):
        for z in (17.0, 23.0):
            m.cylinder(ALLOY, 1, 10.45, 10.85, z, x, 0.25, 6, label="mast flange locking bolt")

    for x in (40.85, 47.15):
        m.box(GRAPHITE, (x - 0.48, 10.2, 17.75), (x + 0.48, 23.15, 22.25), 0.12, 0.3, 1, "bore guide rail web")
        m.box(STEEL, (x - 0.58, 11.0, 18.15), (x + 0.58, 22.7, 18.65), 0.07, 0.15, 1, "bore guide rail running face")
        m.box(STEEL, (x - 0.58, 11.0, 21.35), (x + 0.58, 22.7, 21.85), 0.07, 0.15, 1, "bore guide rail running face")
    for y in (11.0, 16.8, 22.5):
        m.box(IVORY, (40.35, y, 17.25), (47.65, y + 0.72, 18.2), 0.1, 0.3, 1, "mast transverse rib")
        m.box(IVORY, (40.35, y, 21.8), (47.65, y + 0.72, 22.75), 0.1, 0.3, 1, "mast transverse rib")
    for x in (40.55, 47.45):
        m.tube(COPPER, (x, 11.5, 17.45), (x, 16.5, 22.55), 0.18, 8)
        m.tube(COPPER, (x, 16.9, 22.55), (x, 22.3, 17.45), 0.18, 8)

    m.box(GRAPHITE, (40.1, 22.8, 16.65), (47.9, 24.15, 23.35), 0.28, 0.9, 1, "bore crown gearbox")
    m.box(PLATE, (40.45, 24.05, 17.1), (47.55, 24.65, 22.9), 0.18, 0.75, 1, "bore crown team armor")
    m.box(ORANGE, (42.0, 24.55, 17.45), (46.0, 24.78, 18.0), 0.05, label="bore crown hazard inset")
    m.cylinder(GRAPHITE, 1, 22.35, 24.35, 20, 44, 2.15, 16, 0.14, "vertical spindle slew bearing")
    m.cylinder(COPPER, 1, 22.25, 22.65, 20, 44, 2.28, 16, 0.08, "spindle bearing clamp")
    m.cylinder(ALLOY, 1, 24.3, 24.75, 20, 44, 1.12, 12, 0.08, "spindle upper service cap")

    for x in (40.25, 47.75):
        m.cylinder(GRAPHITE, 1, 10.1, 20.6, 16.95, x, 0.56, 10, 0.08, "bore lift cylinder")
        m.cylinder(STEEL, 1, 14.2, 22.7, 16.95, x, 0.31, 10, 0.05, "bore lift piston")
        m.cylinder(COPPER, 1, 10.5, 11.0, 16.95, x, 0.64, 10, 0.05, "lift cylinder gland")
    m.tube(COPPER, (40.25, 11.0, 16.95), (40.25, 21.8, 16.95), 0.19, 8)
    m.tube(ENERGY, (47.75, 11.0, 16.95), (47.75, 21.8, 16.95), 0.16, 8)
    for y in (12.0, 17.0, 21.5):
        m.box(GRAPHITE, (39.95, y - 0.25, 16.65), (40.55, y + 0.25, 17.25), 0.05, label="bore hydraulic line clamp")
        m.box(GRAPHITE, (47.45, y - 0.25, 16.65), (48.05, y + 0.25, 17.25), 0.05, label="bore power line clamp")
    m.box(DISPLAY, (45.6, 23.2, 16.48), (47.1, 23.75, 16.72), 0.05, label="bore depth indicator")
    m.box(OPTIC, (41.0, 23.2, 16.48), (41.65, 23.75, 16.72), 0.05, label="bore alignment optic")


def deep_bore_head(m):
    m.member("deep_bore_head", parent="deep_bore_mast", pads=4, faces=8, hold=8)
    m.role = 4
    m.cylinder(GRAPHITE, 1, 1.15, 1.85, 20, 44, 0.36, 10, 0.06, "bore pilot point")
    m.cylinder(STEEL, 1, 1.7, 2.55, 20, 44, 0.82, 12, 0.1, "bore pilot taper")
    m.cylinder(GRAPHITE, 1, 2.4, 3.35, 20, 44, 1.4, 14, 0.12, "bore pilot root")
    m.cylinder(STEEL, 1, 2.85, 22.85, 20, 44, 0.98, 14, 0.08, "telescopic boring spindle")
    m.cylinder(GRAPHITE, 1, 2.75, 3.55, 20, 44, 2.65, 16, 0.12, "bore cutting crown")
    m.cylinder(COPPER, 1, 3.35, 3.72, 20, 44, 1.55, 14, 0.07, "bore crown locking ring")

    for j in range(24):
        y = 3.15 + j * 0.29
        angle = j * pi / 6
        bore_flight(m, y, angle)
        if j % 3 == 0:
            bore_tooth(m, y, angle)
    for j in range(8):
        angle = j * 2 * pi / 8
        bore_tooth(m, 2.72, angle)

    m.cylinder(GRAPHITE, 1, 9.75, 12.25, 20, 44, 2.2, 16, 0.14, "sliding bore rotor housing")
    m.cylinder(IVORY, 1, 10.0, 10.55, 20, 44, 2.38, 16, 0.08, "rotor carriage armor band")
    m.cylinder(COPPER, 1, 11.75, 12.2, 20, 44, 2.3, 16, 0.07, "rotor carriage seal")
    m.box(GRAPHITE, (41.0, 10.2, 17.55), (47.0, 12.0, 22.45), 0.2, 0.7, 1, "bore sliding crosshead")
    for x in (40.85, 47.15):
        m.box(ALLOY, (x - 0.72, 10.45, 18.0), (x + 0.72, 11.75, 22.0), 0.1, 0.3, 1, "bore carriage guide shoe")
    for y in (13.0, 17.0, 21.0):
        m.cylinder(COPPER, 1, y, y + 0.42, 20, 44, 1.1, 12, 0.05, "telescopic spindle collar")
    m.cylinder(ENERGY, 1, 12.3, 12.65, 20, 44, 1.32, 12, 0.04, "bore rotation witness ring")
    m.role = 1


def milling_head(m):
    m.member("milling_head", parent="cutting_drive", pads=3, faces=8)
    m.link("collector_arm", "milling_head", pads=2, faces=6, hold=6)
    m.role = 4
    m.cylinder(SLATE, 2, 10, 30, 71, 6.5, 4.15, 20, 0.12, "main milling drum")
    m.cylinder(GRAPHITE, 2, 7.5, 10.2, 71, 6.5, 3.55, 16, 0.1, "port milling drum")
    m.cylinder(GRAPHITE, 2, 29.8, 32.5, 71, 6.5, 3.55, 16, 0.1, "starboard milling drum")
    m.cylinder(STEEL, 2, 7, 33, 71, 6.5, 1.55, 14, label="through-going cutter axle")
    for z0, z1 in ((9.0, 10.0), (30.0, 31.0)):
        m.cylinder(STEEL, 2, z0, z1, 71, 6.5, 1.82, 12, 0.06, "milling bearing pin")

    for j in range(18):
        radial_tooth(m, 71, 6.5, 10, 30, j * 2 * pi / 18, 3.95, 4.85, 0.105)
    for z0, z1 in ((7.5, 10), (30, 32.5)):
        for j in range(10):
            radial_tooth(m, 71, 6.5, z0, z1, (j + 0.5) * 2 * pi / 10, 3.35, 4.35, 0.12)

    for z0, z1 in ((6.8, 7.65), (32.35, 33.2)):
        m.cylinder(ALLOY, 2, z0, z1, 71, 6.5, 2.05, 12, 0.1, "cutter bearing cap")
        m.cylinder(COPPER, 2, z0 - 0.12, z1 + 0.12, 71, 6.5, 0.78, 8, label="cutter spindle lock")
    m.box(ENERGY, (68.5, 9.55, 10.1), (72.5, 10.0, 10.6), 0.08, label="drum load indicator")
    m.role = 1


def collector_scoop(m):
    m.member("collector_scoop", parent="collector_arm", pads=4, faces=6)
    prism_z(m, IVORY, 7, 33, [(67.5, 0.55), (77, 0.55), (77, 1.35), (69, 1.65)], 0.15, "open collector scoop lip")
    for z0, z1 in ((10.7, 13.3), (26.7, 29.3)):
        prism_z(
            m,
            GRAPHITE,
            z0,
            z1,
            [(64.5, 0.9), (68.8, 0.55), (69.2, 1.65), (64.7, 2.2)],
            0.1,
            "scoop hanger clevis",
        )
    m.box(PLATE, (70, 1.15, 8), (75.8, 1.55, 32), 0.12, 0.5, 0, "scoop team wear plate")
    for j in range(9):
        z = 7.8 + j * 2.75
        prism_z(m, GRAPHITE, z, z + 1.35, [(74, 1.15), (77.4, 0.8), (74.2, 1.9)], 0.04, "scoop serrated intake tooth")
        m.box(ORANGE, (75.5, 0.95, z + 0.15), (76.7, 1.3, z + 1.15), 0.05, label="scoop tooth warning tip")
    for z in (7.2, 32.8):
        m.tube(COPPER, (68, 1.4, z), (75.5, 1.05, z), 0.24, 8)


def service_rig(m):
    m.member("service_rig", parent="cargo_bin", pads=4, faces=4)
    for z0, z1 in ((7.45, 9.35), (30.65, 32.55)):
        m.box(GRAPHITE, (22, 17.05, z0), (49, 17.45, z1), 0.1, 0.3, 1, "open maintenance catwalk")
        for j in range(9):
            x = 22.5 + j * 3
            m.box(ALLOY, (x, 17.38, z0), (x + 0.65, 17.62, z1), 0.04, label="catwalk traction bar")

    for z in (8.15, 31.85):
        for x in (23, 35, 47):
            m.tube(IVORY, (x, 17.35, z), (x, 19.85, z), 0.16, 8)
            m.cylinder(COPPER, 1, 17.25, 17.65, z, x, 0.27, 8, label="gallery post socket")
        m.tube(IVORY, (23, 19.85, z), (47, 19.85, z), 0.16, 8)
        m.tube(STEEL, (23, 18.65, z), (47, 18.65, z), 0.16, 8)

    m.tube(COPPER, (17, 12.2, 8.55), (62, 12.2, 8.55), 0.28, 10)
    m.tube(ENERGY, (23, 11.45, 8.35), (57, 11.45, 8.35), 0.2, 8)
    m.tube(COPPER, (18, 12.4, 31.45), (60, 12.4, 31.45), 0.25, 10)
    for x in (22, 36, 50, 61):
        m.box(GRAPHITE, (x - 0.45, 11.2, 8.1), (x + 0.45, 12.75, 10.2), 0.08, label="conduit stand-off")
    for x in (22, 38, 54):
        m.box(GRAPHITE, (x - 0.4, 11.8, 29.8), (x + 0.4, 12.9, 31.75), 0.08, label="conduit stand-off")
    for x in (28, 43, 57):
        m.cylinder(ALLOY, 0, x - 0.18, x + 0.18, 12.2, 8.55, 0.4, 8, label="conduit union collar")


def sensors(m):
    m.member("sensor_array", parent="cab", pads=2, faces=4)
    m.box(GRAPHITE, (54.3, 24, 21.4), (57.7, 24.8, 24.6), 0.16, 0.6, 1, "auxiliary sensor foot")
    m.cylinder(STEEL, 1, 24.5, 25.45, 23, 56, 0.48, 10, label="sensor mast")
    m.role = 5
    m.cylinder(SLATE, 1, 25.1, 26.1, 23, 56, 1.4, 14, 0.1, "asymmetric survey lidar")
    m.cylinder(OPTIC, 0, 56.7, 57.6, 25.6, 23, 0.55, 10, 0.05, "forward survey optic")
    m.box(DISPLAY, (54.9, 25.55, 21.75), (55.5, 25.95, 24.25), 0.06, label="lidar status display")
    m.role = 1

    m.member("aux_sensor", parent="engine", pads=2, faces=4)
    m.box(GRAPHITE, (11.8, 16.8, 27.0), (12.8, 20.1, 28.8), 0.1, label="rear sensor bracket")
    m.box(GRAPHITE, (11, 19.7, 28), (14, 20.5, 31), 0.14, 0.45, 1, "rear sensor outrigger")
    m.cylinder(STEEL, 1, 20.1, 22.8, 29.5, 12.5, 0.38, 8, label="auxiliary sensor stem")
    m.role = 5
    m.box(IVORY, (11, 22.35, 28), (15, 23.6, 31), 0.2, 0.6, 0, "rear proximity sensor")
    m.cylinder(OPTIC, 0, 14.8, 15.5, 23, 29.5, 0.58, 10, 0.05, "rear ranging optic")
    m.box(DISPLAY, (12, 23.45, 28.5), (13.8, 23.72, 30.5), 0.05, label="proximity indicator")
    m.role = 1


def build():
    m = Model(
        "Crawler",
        size=(78, 27, 40),
        mm=200,
        core=(32, 10, 17, 5),
        split=0,
        base="chassis",
        release=True,
    )
    chassis(m)
    track_assembly(m, "track_rear_port", (9, 27), 0.9, 7.9)
    track_assembly(m, "track_rear_starboard", (9, 27), 32.1, 39.1)
    track_assembly(m, "track_front_port", (48, 66), 0.9, 7.9)
    track_assembly(m, "track_front_starboard", (48, 66), 32.1, 39.1)
    core_cradle(m)
    engine(m)
    cargo_bin(m)
    field_processor(m)
    cabin(m)
    collector_arm(m)
    cutting_drive(m)
    deep_bore_mast(m)
    deep_bore_head(m)
    milling_head(m)
    collector_scoop(m)
    service_rig(m)
    sensors(m)
    m.wheel_radius = 0
    m.rear_trailer = False
    return m
