from math import cos, pi, sin

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE


TAU = 2.0 * pi


def bolt(f, axis, lo, hi, x, y, r=0.16, mat=ALLOY):
    f.cylinder(mat, axis, lo, hi, x, y, r, sides=6, bevel=0.02, label="locking bolt")


def sector_x(f, mat, lo, hi, cy, cz, inner, outer, a, b, bevel=0.04):
    outline = [
        (cy + r * cos(t), cz + r * sin(t))
        for t, r in ((a, inner), (a, outer), (b, outer), (b, inner))
    ]
    f.extrusion(mat, 0, lo, hi, outline, bevel=bevel, label="radial vane")


def track_pod(f, prefix, x0, x1, left):
    pod = prefix + "_pod"
    bogie = prefix + "_bogie"
    skirt = prefix + "_skirt"
    belt_z = (0.8, 7.4) if left else (30.6, 37.2)
    rail_z = (7.0, 9.5) if left else (28.5, 31.0)
    skirt_z = (0.25, 0.9) if left else (37.1, 37.75)
    tire_z = (0.35, 0.9) if left else (37.1, 37.65)
    hub_z = (0.12, 0.4) if left else (37.6, 37.88)
    cap_z = (0.02, 0.16) if left else (37.84, 37.98)
    axle_z = (0.65, 7.2) if left else (30.8, 37.35)
    cleat_z = (0.66, 7.54) if left else (30.46, 37.34)
    detail_z = (0.1, 0.28) if left else (37.72, 37.9)
    bolt_z = (0.04, 0.29) if left else (37.71, 37.96)
    wheel_xs = [x0 + 4.0 + i * (x1 - x0 - 8.0) / 3.0 for i in range(4)]

    f.member(pod, parent=f.base, pads=4, faces=8, drive=True)
    rail_outline = [
        (x0 + 1.0, 3.0),
        (x0 + 3.0, 1.8),
        (x1 - 3.0, 1.8),
        (x1 - 1.0, 3.2),
        (x1 - 1.0, 8.5),
        (x1 - 3.0, 10.0),
        (x0 + 3.0, 10.0),
        (x0 + 1.0, 8.4),
    ]
    f.extrusion(GRAPHITE, 2, rail_z[0], rail_z[1], rail_outline, bevel=0.18, label="forged pod backbone")
    f.box(RUBBER, (x0 + 2.0, 10.0, belt_z[0]), (x1 - 2.0, 11.0, belt_z[1]), bevel=0.1, cut=0.42, axis=2, label="upper track run")
    f.box(RUBBER, (x0 + 2.0, 0.7, belt_z[0]), (x1 - 2.0, 1.7, belt_z[1]), bevel=0.1, cut=0.42, axis=2, label="lower track run")
    for x in (x0 + 3.6, x1 - 3.6):
        f.cylinder(RUBBER, 2, belt_z[0], belt_z[1], x, 5.85, 4.5, sides=16, bevel=0.12, label="track return")
    for x in wheel_xs:
        f.cylinder(STEEL, 2, axle_z[0], axle_z[1], x, 4.6, 0.62, sides=10, bevel=0.08, label="through axle")
    for i in range(9):
        x = x0 + 4.0 + i * (x1 - x0 - 8.0) / 8.0
        mat = ORANGE if i in (2, 6) else STEEL
        f.box(mat, (x - 0.38, 10.88, cleat_z[0]), (x + 0.38, 11.55, cleat_z[1]), bevel=0.06, cut=0.1, axis=2, label="upper cleat")
        f.box(mat, (x - 0.38, 0.08, cleat_z[0]), (x + 0.38, 0.86, cleat_z[1]), bevel=0.06, cut=0.1, axis=2, label="lower cleat")

    f.member(bogie, parent=pod, pads=4, faces=6)
    arm_z = 0.75 if left else 37.25
    for i, x in enumerate(wheel_xs):
        f.cylinder(RUBBER, 2, tire_z[0], tire_z[1], x, 4.6, 2.55, sides=14, bevel=0.12, label="heavy bogie tire")
        f.cylinder(SLATE, 2, hub_z[0], hub_z[1], x, 4.6, 1.48, sides=12, bevel=0.1, label="bogie hub")
        f.cylinder(ALLOY, 2, cap_z[0], cap_z[1], x, 4.6, 0.62, sides=8, bevel=0.04, label="hub lock")
        f.tube(ORANGE, (x - 0.8, 9.15, arm_z), (x, 4.6, arm_z), 0.34, sides=8)
        f.tube(COPPER, (x + 0.72, 8.75, arm_z), (x + 0.42, 5.0, arm_z), 0.23, sides=8)
        if i < 3:
            f.tube(GRAPHITE, (x + 0.4, 7.7, arm_z), (wheel_xs[i + 1] - 0.4, 7.7, arm_z), 0.27, sides=8)

    f.member(skirt, parent=pod, pads=2, faces=8)
    skirt_outline = [
        (x0 + 1.2, 8.9),
        (x1 - 1.0, 8.9),
        (x1 - 2.0, 11.6),
        (x0 + 3.0, 12.0),
        (x0 + 1.2, 10.8),
    ]
    f.extrusion(PLATE, 2, skirt_z[0], skirt_z[1], skirt_outline, bevel=0.14, label="armored track fairing")
    for a, b in ((x0 + 3.0, x0 + 6.0), (x0 + 8.0, x0 + 11.0), (x1 - 6.0, x1 - 3.0)):
        f.box(GRAPHITE, (a, 9.35, detail_z[0]), (b, 10.05, detail_z[1]), bevel=0.05, cut=0.18, axis=2, label="fairing inset")
    stripe = [
        (x0 + 5.0, 9.15),
        (x0 + 6.0, 9.15),
        (x0 + 9.0, 11.55),
        (x0 + 8.0, 11.55),
    ]
    f.extrusion(IVORY, 2, detail_z[0], detail_z[1], stripe, bevel=0.03, label="fairing identification slash")
    for x in (x0 + 2.7, x1 - 2.7):
        for y in (9.55, 10.85):
            bolt(f, 2, bolt_z[0], bolt_z[1], x, y, r=0.15)


def build_main_base(m):
    m.member(m.base)
    m.box(GRAPHITE, (26, 4, 10), (48, 7, 28), bevel=0.35, cut=1.8, axis=0, label="spinal keel")
    side_profile = [(25, 5), (46, 5), (50, 10), (47, 18), (28, 18), (25, 14)]
    m.extrusion(GRAPHITE, 2, 9.5, 12.0, side_profile, bevel=0.28, label="port structural hull")
    m.extrusion(GRAPHITE, 2, 26.0, 28.5, side_profile, bevel=0.28, label="starboard structural hull")

    m.box(SLATE, (31, 7, 14), (41, 8, 24), bevel=0.12, label="core cradle floor")
    m.box(SLATE, (31, 12, 14), (41, 14, 24), bevel=0.12, label="core armored ceiling")
    m.box(GRAPHITE, (31, 8, 14), (34, 12, 24), bevel=0.12, label="core aft bulkhead")
    m.box(GRAPHITE, (38, 8, 14), (41, 12, 24), bevel=0.12, label="core forward bulkhead")
    m.box(IVORY, (34, 8, 14), (38, 12, 17), bevel=0.1, label="core port cheek")
    m.box(IVORY, (34, 8, 21), (38, 12, 24), bevel=0.1, label="core starboard cheek")
    for x in (30.5, 39.5):
        for z in (13.0, 23.0):
            m.box(STEEL, (x, 14, z), (x + 2.0, 18.2, z + 2.0), bevel=0.16, cut=0.35, axis=1, label="deck load pillar")

    deck_outline = [(11, 26), (27, 26), (29, 30), (29, 39), (26, 42), (13, 42), (10, 38), (10, 30)]
    m.extrusion(GRAPHITE, 1, 18.0, 19.0, deck_outline, bevel=0.22, label="slew bearing deck")
    m.box(SLATE, (41, 17.8, 10), (49, 19, 14), bevel=0.18, cut=0.7, axis=0, label="port engine well rim")
    m.box(SLATE, (41, 17.8, 24), (49, 19, 28), bevel=0.18, cut=0.7, axis=0, label="starboard engine well rim")
    glacis = [(44, 12), (48, 10), (50, 13), (50, 16), (47, 19), (44, 19)]
    m.extrusion(IVORY, 2, 12, 26, glacis, bevel=0.24, label="forward glacis")
    m.extrusion(PLATE, 2, 11.7, 15.0, glacis, bevel=0.16, label="port prow armor")
    m.extrusion(PLATE, 2, 23.0, 26.3, glacis, bevel=0.16, label="starboard prow armor")
    m.box(GRAPHITE, (46, 5, 11), (50, 8, 27), bevel=0.28, cut=1.5, axis=0, label="front impact beam")
    for z in (14.0, 24.0):
        m.cylinder(ORANGE, 0, 49.2, 50.0, 6.5, z, 0.8, sides=10, bevel=0.1, label="recovery eye")

    m.box(GRAPHITE, (26, 6, 13), (29, 14, 25), bevel=0.2, cut=1.2, axis=0, label="articulation load block")
    for y0 in (7.0, 11.0):
        for z0 in (14.0, 20.0):
            m.box(STEEL, (25, y0, z0), (28, y0 + 2.0, z0 + 4.0), label="front hinge contact")

    for left in (True, False):
        panel_z = (9.08, 9.56) if left else (28.44, 28.92)
        inset_z = (8.96, 9.13) if left else (28.87, 29.04)
        bolt_z = (8.91, 9.15) if left else (28.85, 29.09)
        fin_z = (9.12, 9.58) if left else (28.42, 28.88)
        for a, b in ((27, 33), (34, 40), (41, 47)):
            outline = [(a, 12), (b, 12), (b - 0.9, 17), (a + 0.8, 17)]
            m.extrusion(PLATE, 2, panel_z[0], panel_z[1], outline, bevel=0.12, label="bold hull armor cut")
            m.box(GRAPHITE, (a + 1.8, 13.0, inset_z[0]), (b - 1.8, 13.75, inset_z[1]), bevel=0.04, cut=0.16, axis=2, label="recessed hull channel")
            m.box(IVORY, (a + 2.0, 15.0, inset_z[0]), (b - 2.4, 15.55, inset_z[1]), bevel=0.03, cut=0.12, axis=2, label="ivory hull slash")
            for x in (a + 1.1, b - 1.1):
                for y in (12.75, 16.15):
                    bolt(m, 2, bolt_z[0], bolt_z[1], x, y)
        for i in range(6):
            x = 42.0 + i * 0.82
            m.box(COPPER, (x, 12.0, fin_z[0]), (x + 0.26, 16.4, fin_z[1]), bevel=0.04, label="side heat exchanger fin")

    m.role = 3
    m.cylinder(GRAPHITE, 0, 39, 48, 12, 19, 5.0, sides=16, bevel=0.22, label="main turbine")
    for x in (39.8, 41.5, 44.0, 46.5):
        m.cylinder(STEEL, 0, x, x + 0.42, 12, 19, 5.32, sides=16, bevel=0.06, label="turbine compression ring")
    for i in range(8):
        a = i * TAU / 8.0 + 0.08
        sector_x(m, ENERGY if i % 2 == 0 else COPPER, 42.2, 43.1, 12, 19, 4.82, 5.48, a, a + 0.38)
    for i in range(7):
        z = 15.4 + i * 1.15
        m.box(GRAPHITE, (40.5, 15.4, z), (47.5, 18.15, z + 0.48), bevel=0.07, cut=0.15, axis=0, label="reactor vent guard")
        m.box(ENERGY, (41.0, 17.2, z + 0.1), (47.0, 18.2, z + 0.38), bevel=0.04, label="illuminated reactor vent")
    m.role = 1

    for x, z in ((28, 12), (28, 26), (32, 11), (32, 27), (38, 11), (38, 27), (41, 14), (41, 24)):
        bolt(m, 1, 18.62, 19.0, z, x, r=0.18)


def build_crown(m):
    m.member("crown", parent=m.base, pads=4, faces=8)
    m.cylinder(GRAPHITE, 1, 19.0, 19.68, 19, 35, 7.6, sides=20, bevel=0.12, label="slew bearing")
    platform = [(13, 27), (25, 27), (29, 31), (29, 40), (25, 44), (13, 43), (9, 38), (9, 31)]
    m.extrusion(SLATE, 1, 19.55, 20.6, platform, bevel=0.2, label="rotating gimbal platform")
    for i in range(12):
        a = i * TAU / 12.0
        z = 19.0 + 6.35 * cos(a)
        x = 35.0 + 6.35 * sin(a)
        bolt(m, 1, 20.43, 20.82, z, x, r=0.17)

    m.member("cannon", parent="crown", pads=4, faces=8)
    m.role = 4
    cradle = [(28, 20.2), (38, 20.2), (42, 22.4), (38, 25.5), (31, 25.5), (28, 23.5)]
    m.extrusion(GRAPHITE, 2, 15, 23, cradle, bevel=0.22, label="cannon cradle")
    m.cylinder(STEEL, 0, 29, 36, 23, 19, 4.0, sides=16, bevel=0.2, label="blast breech")
    m.cylinder(GRAPHITE, 0, 33, 50, 23, 19, 3.05, sides=16, bevel=0.12, label="continuous blast cannon")
    for i in range(8):
        a = i * TAU / 8.0
        mat = ORANGE if i in (0, 3, 4, 7) else COPPER
        sector_x(m, mat, 36.2, 39.8, 23, 19, 2.85, 3.95, a + 0.06, a + 0.48, bevel=0.06)
    for i in range(6):
        a = i * TAU / 6.0
        sector_x(m, STEEL, 45.6, 49.55, 23, 19, 2.9, 3.65, a + 0.08, a + 0.55, bevel=0.05)
    m.cylinder(ENERGY, 0, 49.5, 50, 23, 19, 2.24, sides=16, bevel=0.08, label="luminous muzzle focus")
    m.box(PLATE, (34.5, 25.4, 18.25), (47.5, 26.35, 19.75), bevel=0.12, cut=0.4, axis=0, label="cannon enamel spine")
    for x in (35.0, 40.5, 46.8):
        m.box(IVORY, (x, 25.75, 18.05), (x + 0.65, 26.55, 19.95), bevel=0.06, cut=0.15, axis=0, label="barrel locking clamp")
    m.barrel((39, 22, 17), (50, 25, 21), axis=0)
    m.role = 1

    m.member("focus", parent="cannon", pads=4, faces=6)
    focus_profile = [(27, 21), (34, 21), (37, 24), (34, 29), (30, 29), (27, 25)]
    m.extrusion(GRAPHITE, 2, 21.5, 27.5, focus_profile, bevel=0.24, label="focus tower")
    focus_face = [(29, 22), (34, 22), (35.5, 24), (33.5, 27.8), (30, 27.8), (28.5, 25)]
    m.extrusion(PLATE, 2, 27.3, 27.58, focus_face, bevel=0.1, label="focus tower armor")
    for i in range(6):
        x = 29.0 + i * 0.9
        m.box(COPPER, (x, 27.35, 24.5), (x + 0.34, 29.55, 27.15), bevel=0.05, label="focus cooling fin")
    m.cylinder(ENERGY, 2, 27.15, 28.2, 31.5, 25.4, 1.25, sides=12, bevel=0.1, label="focus jewel")
    m.cylinder(DISPLAY, 2, 28.08, 28.35, 31.5, 25.4, 0.82, sides=12, bevel=0.05, label="focus lens")
    for x, y in ((29.5, 22.8), (34.0, 23.0), (30.0, 27.0), (33.0, 27.0)):
        bolt(m, 2, 27.48, 27.76, x, y, r=0.14)

    m.member("control", parent="crown", pads=4, faces=8)
    cabin = [(27, 20.4), (36, 20.4), (38, 23.5), (35, 28), (29, 28), (26, 24.5)]
    m.extrusion(IVORY, 2, 6, 13, cabin, bevel=0.28, label="faceted control center")
    m.box(GRAPHITE, (27, 20.35, 5.8), (36.5, 22.25, 13.2), bevel=0.18, cut=0.8, axis=2, label="control lower sill")
    m.box(PLATE, (28, 27.65, 6.1), (36, 28.55, 12.9), bevel=0.18, cut=0.9, axis=2, label="control roof armor")
    window = [(28, 23), (35, 23), (34, 26), (29, 26)]
    m.extrusion(GLASS, 2, 5.72, 6.08, window, bevel=0.1, label="panoramic control glass")
    m.box(DISPLAY, (29, 23.45, 5.58), (34.2, 23.9, 5.8), bevel=0.04, cut=0.12, axis=2, label="control luminous display")
    m.cylinder(SLATE, 1, 28.25, 28.95, 9.5, 31.5, 2.05, sides=12, bevel=0.12, label="roof service hatch")
    m.tube(COPPER, (29, 28.35, 11), (28.5, 29.78, 11), 0.14, sides=8)
    for x in (28.0, 35.0):
        for y in (21.3, 27.0):
            bolt(m, 2, 5.68, 6.05, x, y, r=0.14)
    for x in (29.0, 31.0, 33.0):
        m.box(GRAPHITE, (x, 28.42, 8.0), (x + 0.55, 28.78, 11.5), bevel=0.05, label="roof cooling slot")

    m.member("optics", parent="control", pads=2, faces=6)
    m.role = 5
    m.box(GRAPHITE, (28, 23.5, 4.2), (35.4, 26.5, 6.1), bevel=0.16, cut=0.5, axis=2, label="asymmetric sensor bracket")
    m.cylinder(STEEL, 2, 2.8, 4.45, 31.0, 25.0, 1.65, sides=14, bevel=0.12, label="primary optic housing")
    m.cylinder(OPTIC, 2, 2.43, 2.9, 31.0, 25.0, 1.22, sides=14, bevel=0.08, label="primary optic")
    m.cylinder(DISPLAY, 2, 2.3, 2.5, 31.0, 25.0, 0.8, sides=12, bevel=0.04, label="primary optic jewel")
    m.cylinder(SLATE, 2, 3.25, 4.45, 35.0, 23.2, 0.82, sides=10, bevel=0.08, label="secondary rangefinder")
    m.cylinder(OPTIC, 2, 2.98, 3.3, 35.0, 23.2, 0.48, sides=10, bevel=0.04, label="rangefinder lens")
    m.tube(ORANGE, (28.4, 26.1, 4.5), (29.5, 26.8, 5.8), 0.18, sides=8)
    m.role = 1


def build_trailer_body(t):
    t.member(t.base)
    t.box(GRAPHITE, (2, 6, 9), (23, 8, 29), bevel=0.25, cut=1.6, axis=0, label="trailer deck")
    side_profile = [(2, 7), (22, 7), (24, 10), (21, 14), (4, 14), (2, 12)]
    t.extrusion(SLATE, 2, 9.5, 11.5, side_profile, bevel=0.2, label="trailer port frame")
    t.extrusion(SLATE, 2, 26.5, 28.5, side_profile, bevel=0.2, label="trailer starboard frame")
    t.box(GRAPHITE, (22, 6, 13), (24, 14, 25), bevel=0.18, cut=1.0, axis=0, label="trailer hinge block")
    for y0 in (7.0, 11.0):
        for z0 in (14.0, 20.0):
            t.box(STEEL, (22, y0, z0), (25, y0 + 2.0, z0 + 4.0), label="rear hinge contact")

    t.box(GRAPHITE, (0.2, 6.2, 16.5), (2.4, 9.0, 21.5), bevel=0.18, cut=0.7, axis=0, label="rear recovery hitch")
    t.cylinder(ORANGE, 2, 16.1, 21.9, 1.0, 7.5, 0.65, sides=10, bevel=0.08, label="rear hitch cross pin")

    for left in (True, False):
        panel_z = (9.12, 9.56) if left else (28.44, 28.88)
        inset_z = (9.0, 9.17) if left else (28.83, 29.0)
        for a, b in ((3.0, 8.0), (9.0, 14.0), (15.0, 21.0)):
            outline = [(a, 10.0), (b, 10.0), (b - 0.8, 13.4), (a + 0.7, 13.4)]
            t.extrusion(PLATE, 2, panel_z[0], panel_z[1], outline, bevel=0.1, label="trailer armor scale")
            t.box(IVORY, (a + 1.5, 11.1, inset_z[0]), (b - 1.4, 11.65, inset_z[1]), bevel=0.03, cut=0.12, axis=2, label="trailer ivory slash")
            for x in (a + 0.9, b - 0.9):
                bolt(t, 2, inset_z[0], inset_z[1], x, 12.6, r=0.13)

    for x in (2.0, 6.0):
        for z in (11.0, 26.0):
            t.box(STEEL, (x, 8.0, z), (x + 1.0, 15.0, z + 1.0), bevel=0.12, label="spare cell rack upright")
    t.box(GRAPHITE, (2.0, 9.5, 11.0), (7.0, 10.25, 27.0), bevel=0.14, cut=0.5, axis=0, label="spare cell rack shelf")
    for z in (14.0, 24.0):
        t.cylinder(IVORY, 0, 2.4, 6.8, 12.0, z, 2.1, sides=12, bevel=0.16, label="stowed power cell")
        t.cylinder(GRAPHITE, 0, 2.1, 2.55, 12.0, z, 2.18, sides=12, bevel=0.08, label="power cell rear cap")
        t.cylinder(ENERGY, 0, 6.65, 7.05, 12.0, z, 1.35, sides=12, bevel=0.08, label="power cell charge indicator")
        t.box(ORANGE, (3.0, 13.6, z - 1.8), (6.4, 14.15, z + 1.8), bevel=0.08, cut=0.3, axis=0, label="cell retention band")

    t.cylinder(GRAPHITE, 0, 7.0, 20.0, 12.5, 19.0, 4.5, sides=16, bevel=0.2, label="trailer power generator")
    for x in (7.7, 10.0, 16.8, 19.0):
        t.cylinder(COPPER, 0, x, x + 0.42, 12.5, 19.0, 4.72, sides=16, bevel=0.06, label="generator copper ring")
    for i in range(8):
        a = i * TAU / 8.0
        sector_x(t, ENERGY if i % 2 == 0 else STEEL, 12.0, 15.4, 12.5, 19.0, 4.35, 5.02, a + 0.08, a + 0.43, bevel=0.05)
    t.box(SLATE, (10.5, 16.45, 17.4), (16.5, 17.55, 20.6), bevel=0.14, cut=0.55, axis=0, label="generator control saddle")
    t.box(DISPLAY, (11.2, 17.4, 17.8), (15.8, 17.78, 20.2), bevel=0.06, cut=0.4, axis=0, label="generator status display")
    for x in (8.0, 11.0, 14.0, 17.0):
        t.box(STEEL, (x, 7.75, 14.8), (x + 0.45, 9.0, 23.2), bevel=0.06, label="generator mounting saddle")

    for z, zend in ((10.5, 14.0), (27.5, 24.0)):
        p0 = (20.0, 13.0, z)
        p1 = (22.4, 16.5, z)
        p2 = (23.8, 14.8, zend)
        p3 = (23.0, 11.0, 15.0 if z < 19 else 23.0)
        t.tube(ORANGE, p0, p1, 0.31, sides=8)
        t.tube(ORANGE, p1, p2, 0.31, sides=8)
        t.tube(COPPER, p2, p3, 0.24, sides=8)
        offset = 0.55 if z < 19 else -0.55
        q0 = (19.5, 12.6, z + offset)
        q1 = (21.8, 15.7, z + offset)
        q2 = (23.1, 12.0, zend)
        t.tube(GRAPHITE, q0, q1, 0.2, sides=8)
        t.tube(GRAPHITE, q1, q2, 0.2, sides=8)

    for z in (11.8, 26.2):
        t.box(DISPLAY, (0.65, 9.0, z), (1.3, 10.0, z + 0.65), bevel=0.08, label="rear marker lamp")


def build():
    m = Model("Fumarole", size=(50, 30, 38), mm=200, core=(34, 8, 17, 4), split=19, base="chassis", release=True)
    m.wheel_radius = 0
    m.rear_trailer = True
    m.fuel = (44, 11, 19)

    build_main_base(m)
    track_pod(m, "fore_L", 27.0, 48.0, True)
    track_pod(m, "fore_R", 27.0, 48.0, False)
    build_crown(m)

    trailer = m.segment("trailer", size=(25, 20, 38), at=(25, 10, 19), pivot=(25, 10, 19), parent=0, pads=4, faces=8)
    build_trailer_body(trailer)
    track_pod(trailer, "aft_L", 1.0, 23.0, True)
    track_pod(trailer, "aft_R", 1.0, 23.0, False)

    m.validate()
    return m
