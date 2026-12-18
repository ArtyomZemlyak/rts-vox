from math import cos, hypot, pi, sin

from foundry.form import Model
from foundry.modules import integrate, module_at
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE


TRACK_PATH = (
    (3.0, 0.625),
    (25.4, 0.625),
    (30.5, 2.9),
    (27.0, 5.375),
    (5.0, 5.375),
    (1.2, 2.9),
)


def mirror(points, width):
    return [(x, width - z) for x, z in reversed(points)]


def scaled(points, center, factor, shift=(0.0, 0.0)):
    cx, cz = center
    return [
        (cx + (x - cx) * factor + shift[0], cz + (z - cz) * factor + shift[1])
        for x, z in points
    ]


def loft(f, mat, bottom, top, y0, y1, label):
    lo = [(x, y0, z) for x, z in bottom]
    hi = [(x, y1, z) for x, z in top]
    faces = [lo, hi]
    faces.extend(
        [lo[i - 1], lo[i], hi[i], hi[i - 1]] for i in range(len(lo))
    )
    f.add(mat, faces, label)


def plan(f, mat, y0, y1, points, bevel=0, label="panel"):
    f.extrusion(
        mat,
        1,
        y0,
        y1,
        [(z, x) for x, z in points],
        bevel=bevel,
        label=label,
    )


def belt_outline(cx, cy, tx, ty, length, thickness, outward=0.0):
    nx, ny = ty, -tx
    cx += nx * outward
    cy += ny * outward
    hl = length * 0.5
    ht = thickness * 0.5
    return [
        (
            cx + sx * hl * tx + sy * ht * nx,
            cy + sx * hl * ty + sy * ht * ny,
        )
        for sx, sy in ((-1, -1), (1, -1), (1, 1), (-1, 1))
    ]


def wheel(m, z0, z1, x, y, radius, accent=PLATE):
    m.cylinder(
        RUBBER, 2, z0 + 0.3, z1 - 0.3, x, y, radius,
        sides=16, bevel=0.12, label="road_tire",
    )
    if z0 < 8:
        face = (z0 + 0.18, z0 + 0.43)
        cap = (z0 + 0.08, z0 + 0.21)
        dish = (z0 + 0.12, z0 + 0.20)
        jewel = (z0 + 0.025, z0 + 0.09)
        lug_bounds = (z0 + 0.035, z0 + 0.17)
        spoke_z = z0 + 0.10
    else:
        face = (z1 - 0.43, z1 - 0.18)
        cap = (z1 - 0.21, z1 - 0.08)
        dish = (z1 - 0.20, z1 - 0.12)
        jewel = (z1 - 0.09, z1 - 0.025)
        lug_bounds = (z1 - 0.17, z1 - 0.035)
        spoke_z = z1 - 0.10
    m.cylinder(
        accent, 2, *face, x, y, radius * 0.72,
        sides=12, bevel=0.06, label="wheel_rim",
    )
    m.cylinder(
        GRAPHITE, 2, *dish, x, y, radius * 0.58,
        sides=10, bevel=0.035, label="recessed_wheel_dish",
    )
    m.cylinder(
        ALLOY, 2, *cap, x, y, radius * 0.38,
        sides=10, bevel=0.035, label="axle_hub",
    )
    for i in range(3):
        angle = i * 2.0 * pi / 3.0 + pi / 6.0
        dx, dy = cos(angle), sin(angle)
        m.tube(
            STEEL,
            (x + dx * radius * 0.28, y + dy * radius * 0.28, spoke_z),
            (x + dx * radius * 0.65, y + dy * radius * 0.65, spoke_z),
            0.105, sides=6,
        )
    for i in range(3):
        angle = i * 2.0 * pi / 3.0 + pi / 2.0
        m.cylinder(
            ALLOY, 2, *lug_bounds,
            x + cos(angle) * radius * 0.52,
            y + sin(angle) * radius * 0.52,
            0.11, sides=6, bevel=0.015, label="wheel_lug",
        )
    m.cylinder(
        DISPLAY, 2, *jewel, x, y, radius * 0.14,
        sides=8, bevel=0.02, label="hub_jewel",
    )


def track(m, name, z0, z1):
    m.member(name, parent="chassis", pads=3, faces=6, hold=None, drive=True)
    for index, (p, q) in enumerate(zip(TRACK_PATH, TRACK_PATH[1:] + TRACK_PATH[:1])):
        dx, dy = q[0] - p[0], q[1] - p[1]
        length = hypot(dx, dy)
        tx, ty = dx / length, dy / length
        count = max(3, round(length / 1.65))
        for i in range(count):
            t = (i + 0.5) / count
            cx, cy = p[0] + dx * t, p[1] + dy * t
            link_length = length / count - 0.12
            outline = belt_outline(cx, cy, tx, ty, link_length, 0.875)
            m.extrusion(
                GRAPHITE, 2, z0, z1, outline,
                bevel=0.075, label="detachable_belt_link",
            )
            tread = belt_outline(
                cx, cy, tx, ty, link_length * 0.7, 0.25, outward=0.5
            )
            m.extrusion(
                RUBBER, 2, z0 + 0.1, z1 - 0.1, tread,
                bevel=0.035, label="replaceable_tread_pad",
            )
            if i % 2 == 0:
                pin_bounds = (z0 - 0.12, z0 + 0.18) if z0 < 8 else (z1 - 0.18, z1 + 0.12)
                m.cylinder(
                    STEEL, 2, *pin_bounds, cx, cy, 0.14,
                    sides=8, label="belt_hinge_pin",
                )

    for x in (7.0, 15.5, 24.0):
        if z0 < 8:
            mount = (x - 2.0, 3.5, z1 - 0.5, x + 2.0, 5.3, z1 + 0.95)
        else:
            mount = (x - 2.0, 3.5, z0 - 0.95, x + 2.0, 5.3, z0 + 0.5)
        m.box(
            STEEL, mount[:3], mount[3:], bevel=0.16, cut=0.35,
            label="track_mounting_saddle",
        )

    wheel(m, z0, z1, 16.0, 3.0, 1.9, accent=SLATE)
    for x in (8.0, 16.0, 24.0):
        m.cylinder(
            RUBBER, 2, z0 + 0.65, z1 - 0.65, x, 4.55, 0.48,
            sides=12, bevel=0.06, label="return_roller",
        )
        m.cylinder(
            COPPER, 2, z0 + 0.5, z0 + 0.72, x, 4.55, 0.23,
            sides=8, label="roller_spindle",
        ) if z0 < 8 else m.cylinder(
            COPPER, 2, z1 - 0.72, z1 - 0.5, x, 4.55, 0.23,
            sides=8, label="roller_spindle",
        )

    skirt_name = f"{name}_front_skirt"
    m.member(skirt_name, parent=name, pads=2, faces=4, hold=None)
    if z0 < 8:
        skin = (z0 - 0.34, z0 - 0.02)
        pin_bounds = (z0 - 0.24, z0 + 1.10)
        accent_bounds = (z0 - 0.39, z0 - 0.31)
    else:
        skin = (z1 + 0.02, z1 + 0.34)
        pin_bounds = (z1 - 1.10, z1 + 0.24)
        accent_bounds = (z1 + 0.31, z1 + 0.39)
    m.box(
        PLATE, (20.2, 4.75, skin[0]), (26.8, 5.75, skin[1]),
        bevel=0.09, cut=0.35, axis=2, label="independent_front_skirt",
    )
    for x in (21.4, 25.72):
        m.cylinder(
            STEEL, 2, *pin_bounds, x, 5.38, 0.28,
            sides=8, bevel=0.035, label="skirt_hinge_pin",
        )
    m.box(
        GRAPHITE, (20.65, 4.88, accent_bounds[0]),
        (26.25, 5.10, accent_bounds[1]),
        bevel=0.035, cut=0.12, axis=2, label="skirt_rub_strip",
    )
    m.extrusion(
        IVORY, 2, *accent_bounds,
        [(21.0, 5.30), (22.0, 5.30), (23.2, 5.52), (22.2, 5.52)],
        bevel=0.025, label="skirt_wing",
    )

    for bogie, positions in enumerate(((6.0, 10.3), (21.7, 26.0))):
        bogie_name = f"{name}_bogie_{bogie}"
        m.member(bogie_name, parent=name, pads=2, faces=5, hold=None)
        m.box(
            GRAPHITE,
            (positions[0] - 1.1, 4.3, z0 + 0.75),
            (positions[1] + 1.1, 5.1, z1 - 0.75),
            bevel=0.18, cut=0.4, label="bogie_beam",
        )
        for x in positions:
            wheel(m, z0, z1, x, 2.55, 1.75)
            zm = (z0 + z1) * 0.5
            m.tube(
                STEEL, (x - 0.85, 4.7, zm - 0.18), (x, 2.55, zm - 0.18), 0.23
            )
            m.tube(
                COPPER, (x + 0.75, 4.65, zm + 0.22), (x, 2.55, zm + 0.22), 0.13
            )
            m.cylinder(
                SLATE, 2, zm - 0.48, zm + 0.48, x - 0.85, 4.7, 0.38,
                sides=10, bevel=0.04, label="suspension_pivot",
            )


def chassis(m):
    m.member("chassis")
    m.extrusion(
        GRAPHITE, 0, 4.8, 27.2,
        [(2.4, 6.0), (2.4, 10.0), (3.4, 12.0), (5.0, 12.0),
         (5.0, 4.0), (3.4, 4.0)],
        bevel=0.24, label="monocoque_keel",
    )
    m.extrusion(
        GRAPHITE, 0, 4.8, 27.2,
        [(4.8, 4.0), (4.8, 5.2), (5.8, 5.2), (5.2, 4.0)],
        bevel=0.12, label="port_keel_shoulder",
    )
    m.extrusion(
        GRAPHITE, 0, 4.8, 27.2,
        [(4.8, 10.8), (4.8, 12.0), (5.2, 12.0), (5.8, 10.8)],
        bevel=0.12, label="starboard_keel_shoulder",
    )
    m.extrusion(
        GRAPHITE, 0, 18.0, 20.4,
        [(4.8, 5.0), (4.8, 11.0), (5.8, 10.8), (5.8, 5.2)],
        bevel=0.12, label="fore_keel_deck",
    )
    m.extrusion(
        SLATE, 0, 8.0, 24.0,
        [(2.0, 7.0), (2.0, 9.0), (3.0, 10.2), (3.8, 10.2),
         (3.8, 5.8), (3.0, 5.8)],
        bevel=0.15, label="ventral_armor",
    )

    m.box(GRAPHITE, (12.8, 4.4, 5.0), (19.2, 5.0, 11.0), bevel=0.12)
    m.box(IVORY, (12.8, 9.0, 5.0), (19.2, 9.82, 11.0), bevel=0.14, cut=0.35)
    m.box(STEEL, (12.8, 4.8, 5.0), (14.0, 9.2, 11.0), bevel=0.14)
    m.box(STEEL, (18.0, 4.8, 5.0), (19.2, 9.2, 11.0), bevel=0.14)
    m.box(SLATE, (13.8, 4.8, 5.0), (18.2, 9.2, 6.0), bevel=0.12)
    m.box(SLATE, (13.8, 4.8, 10.0), (18.2, 9.2, 11.0), bevel=0.12)

    m.role = 3
    m.box(
        GRAPHITE, (4.8, 4.35, 5.0), (12.6, 8.0, 11.0),
        bevel=0.32, cut=0.75, label="engine_crankcase",
    )
    for z in (6.25, 8.0, 9.75):
        m.cylinder(
            ENERGY, 0, 5.4, 11.8, 7.65, z, 0.48,
            sides=10, bevel=0.08, label="engine_capacitor",
        )
    m.tube(COPPER, (5.3, 7.45, 5.35), (11.9, 7.45, 5.35), 0.17)
    m.tube(COPPER, (5.3, 7.45, 10.65), (11.9, 7.45, 10.65), 0.17)
    m.box(ALLOY, (5.4, 5.1, 5.5), (11.8, 5.65, 10.5), bevel=0.12)
    m.role = 1

    for side in (0, 1):
        z0, z1 = (4.0, 5.25) if side == 0 else (10.75, 12.0)
        m.box(IVORY, (4.0, 8.0, z0), (13.0, 8.55, z1), bevel=0.16, cut=0.35)
    for i in range(8):
        x = 4.9 + i * 1.0
        m.box(
            COPPER if i in (1, 5) else GRAPHITE,
            (x, 8.12, 5.45), (x + 0.22, 9.05, 10.55),
            bevel=0.045, label="engine_heat_exchanger_fin",
        )
    m.box(STEEL, (4.4, 8.0, 5.1), (12.8, 8.35, 10.9), bevel=0.12)

    side_outline = [(9.0, 5.35), (22.0, 5.35), (24.0, 7.75), (20.0, 9.0), (11.0, 8.55)]
    m.extrusion(PLATE, 2, 3.65, 4.48, side_outline, bevel=0.2, label="port_cheek")
    m.extrusion(PLATE, 2, 11.52, 12.35, side_outline, bevel=0.2, label="starboard_cheek")
    inset = [(11.0, 6.25), (20.8, 6.25), (22.0, 7.55), (19.5, 8.2), (12.0, 7.95)]
    m.extrusion(IVORY, 2, 3.48, 3.7, inset, bevel=0.08, label="ivory_side_inset")
    m.extrusion(GRAPHITE, 2, 12.3, 12.52, inset, bevel=0.08, label="graphite_side_inset")
    for x in (11.0, 15.5, 20.0):
        m.cylinder(ALLOY, 2, 3.36, 3.55, x, 5.85, 0.15, sides=6, label="side_lock")
        m.cylinder(ALLOY, 2, 12.45, 12.64, x, 5.85, 0.15, sides=6, label="side_lock")
    m.tube(COPPER, (6.0, 6.9, 4.15), (11.0, 7.65, 4.15), 0.12)
    m.tube(COPPER, (6.0, 6.9, 11.85), (11.0, 7.65, 11.85), 0.12)

    m.member("nose", parent="chassis", pads=3, faces=6, hold=None)
    loft(
        m, PLATE,
        [(20.0, 4.0), (30.8, 4.0), (30.8, 12.0), (20.0, 12.0)],
        [(21.0, 4.8), (28.2, 4.8), (28.2, 11.2), (21.0, 11.2)],
        4.6, 8.8, "sloped_glacis",
    )
    plan(
        m, GRAPHITE, 8.62, 8.96,
        [(22.0, 5.2), (27.2, 5.2), (27.2, 10.8), (22.0, 10.8)],
        bevel=0.12, label="glacis_inset",
    )
    plan(
        m, IVORY, 8.9, 9.03,
        [(22.4, 5.65), (26.5, 5.65), (26.5, 6.65), (22.4, 6.65)],
        bevel=0.05, label="nose_graphic",
    )
    for z in (5.2, 10.8):
        m.box(GRAPHITE, (27.8, 6.35, z - 0.58), (29.55, 7.65, z + 0.58), bevel=0.2, cut=0.25)
        m.role = 5
        m.cylinder(DISPLAY, 0, 29.45, 29.82, 7.0, z, 0.34, sides=10, bevel=0.04, label="headlamp")
        m.role = 1
        m.tube(STEEL, (29.15, 7.65, z - 0.52), (29.15, 7.65, z + 0.52), 0.09)
        m.cylinder(COPPER, 2, z - 0.28, z + 0.28, 30.25, 3.8, 0.38, sides=10, bevel=0.05)

    x_outer_toe = 26.95 + (28.15 - 26.95) * (9.28 - 8.78) / (9.70 - 8.78)
    for za, zb in ((5.95, 7.82), (10.05, 8.18)):
        lo = [
            (25.65, 8.78, za), (x_outer_toe, 8.78, za),
            (28.15, 8.78, zb), (25.65, 8.78, zb),
        ]
        hi = [
            (25.65, 9.28, za), (26.95, 9.28, za),
            (26.95, 9.70, zb), (25.65, 9.70, zb),
        ]
        faces = [lo, hi]
        faces.extend([lo[i - 1], lo[i], hi[i], hi[i - 1]] for i in range(4))
        m.add(PLATE, faces, "split_arched_keystone")
        ca, cb = (6.18, 7.58) if za < zb else (9.82, 8.42)
        ya = 9.28 + 0.42 * (ca - za) / (zb - za)
        yb = 9.28 + 0.42 * (cb - za) / (zb - za)
        lo = [
            (25.88, ya - 0.04, ca), (26.82, ya - 0.04, ca),
            (26.82, yb - 0.04, cb), (25.88, yb - 0.04, cb),
        ]
        hi = [
            (25.88, ya + 0.08, ca), (26.82, ya + 0.08, ca),
            (26.82, yb + 0.08, cb), (25.88, yb + 0.08, cb),
        ]
        faces = [lo, hi]
        faces.extend([lo[i - 1], lo[i], hi[i], hi[i - 1]] for i in range(4))
        m.add(IVORY, faces, "keystone_enamel_inlay")
    m.box(
        ORANGE, (26.02, 9.56, 7.20), (26.68, 9.75, 7.55),
        bevel=0.035, cut=0.08, label="saffron_keystone_slash",
    )
    for i in range(6):
        z = 5.95 + i * 0.72
        m.extrusion(
            GRAPHITE, 2, z, z + 0.24,
            [(28.25, 7.70), (28.92, 7.70), (28.60, 8.25), (28.25, 8.25)],
            bevel=0.025, label="glacis_radiator_slit",
        )
    for z in (6.55, 9.45):
        m.extrusion(
            STEEL, 2, z - 0.30, z + 0.30,
            [(28.70, 5.15), (30.65, 5.15), (30.65, 5.72), (28.70, 5.95)],
            bevel=0.08, label="angular_tow_lug",
        )
        m.cylinder(
            ALLOY, 2, z - 0.38, z + 0.38, 30.08, 5.48, 0.17,
            sides=8, bevel=0.025, label="tow_lug_pin",
        )
    for side in (0, 1):
        z0, z1 = (4.24, 4.62) if side == 0 else (11.38, 11.76)
        m.box(
            SLATE, (23.6, 6.85, z0), (27.4, 7.48, z1),
            bevel=0.10, cut=0.25, axis=2, label="lower_interlock_plate",
        )
        u0, u1 = (4.28, 4.72) if side == 0 else (11.28, 11.72)
        m.box(
            PLATE, (24.2, 7.35, u0), (27.6, 8.05, u1),
            bevel=0.10, cut=0.30, axis=2, label="upper_interlock_plate",
        )
        if side:
            m.box(
                ORANGE, (24.8, 7.88, 11.66), (26.0, 8.08, 11.80),
                bevel=0.035, cut=0.10, label="saffron_interlock_mark",
            )

    m.member("chassis")
    m.cylinder(GRAPHITE, 1, 9.0, 9.88, 8.0, 16.0, 5.0, sides=16, bevel=0.14, label="turret_pedestal")
    m.cylinder(PLATE, 1, 9.62, 9.94, 8.0, 16.0, 4.55, sides=16, bevel=0.06, label="bearing_race")
    for angle in (0.0, pi * 0.5, pi, pi * 1.5):
        x = 16.0 + 3.25 * cos(angle)
        z = 8.0 + 3.25 * sin(angle)
        m.box(STEEL, (x - 0.65, 9.65, z - 0.65), (x + 0.65, 9.97, z + 0.65), bevel=0.06)


def fenders(m):
    for side in (0, 1):
        name = "port_fender" if side == 0 else "starboard_fender"
        m.member(name, parent="chassis", pads=3, faces=4, hold=None)
        rear = [(3.2, 0.8), (12.7, 0.8), (13.5, 1.65), (12.4, 4.25), (4.2, 4.25)]
        front = [(20.0, 0.8), (29.2, 0.8), (30.0, 1.7), (27.8, 4.25), (20.0, 4.25)]
        if side:
            rear = mirror(rear, 16.0)
            front = mirror(front, 16.0)
        plan(m, PLATE, 6.2, 6.82, rear, bevel=0.17, label="rear_track_fender")
        plan(m, PLATE, 6.2, 6.82, front, bevel=0.17, label="front_track_fender")
        for x in (5.0, 11.0, 22.0, 28.0):
            if side == 0:
                lo, hi = (x, 6.05, 3.65), (x + 1.1, 6.65, 4.85)
            else:
                lo, hi = (x, 6.05, 11.15), (x + 1.1, 6.65, 12.35)
            m.box(STEEL, lo, hi, bevel=0.1, label="fender_mount")
        accent = [(4.0, 1.0), (7.8, 1.0), (7.8, 1.65), (4.0, 1.65)]
        if side:
            accent = mirror(accent, 16.0)
        plan(m, IVORY, 6.79, 6.94, accent, bevel=0.04, label="fender_graphic")
        marker = [(27.7, 1.0), (29.0, 1.0), (28.4, 2.0)]
        if side:
            marker = mirror(marker, 16.0)
        plan(m, ORANGE, 6.79, 6.96, marker, bevel=0.025, label="saffron_marker")


def crown(t):
    t.cylinder(GRAPHITE, 1, 0.03, 0.65, 7.0, 10.0, 5.0, sides=16, bevel=0.12, label="rotating_bearing")
    t.cylinder(ENERGY, 1, 0.62, 0.79, 7.0, 10.0, 4.42, sides=16, bevel=0.035, label="bearing_light")
    t.cylinder(SLATE, 1, 0.76, 1.02, 7.0, 10.0, 4.6, sides=16, bevel=0.07, label="crown_lip")
    for i in range(8):
        angle = i * pi / 4.0
        t.cylinder(
            ALLOY, 1, 0.72, 0.96,
            7.0 + 4.48 * sin(angle), 10.0 + 4.48 * cos(angle),
            0.15, sides=6, label="turret_locking_bolt",
        )

    footprint = [
        (2.8, 4.0), (6.2, 1.8), (12.2, 2.4), (15.4, 5.2),
        (15.4, 8.8), (12.2, 11.6), (6.2, 12.2), (2.8, 10.0),
    ]
    loft(
        t, GRAPHITE, footprint, scaled(footprint, (9.0, 7.0), 0.8, (0.35, 0.0)),
        0.72, 4.4, "faceted_crown_shell",
    )
    cheek = [(4.0, 2.5), (11.8, 2.5), (14.8, 5.2), (6.0, 4.8)]
    for points, cz in ((cheek, 4.0), (mirror(cheek, 14.0), 10.0)):
        loft(
            t, PLATE, points, scaled(points, (9.0, cz), 0.77),
            1.05, 3.95, "sloped_crown_cheek",
        )

    left_roof = [(4.0, 4.4), (7.0, 3.2), (12.5, 4.0), (13.4, 6.55), (5.0, 6.55)]
    plan(t, PLATE, 4.08, 4.68, left_roof, bevel=0.2, label="port_roof_petal")
    plan(t, PLATE, 4.08, 4.68, mirror(left_roof, 14.0), bevel=0.2, label="starboard_roof_petal")
    t.box(GRAPHITE, (4.5, 4.15, 6.55), (13.0, 4.43, 7.45), bevel=0.08)
    t.box(ENERGY, (5.0, 4.36, 6.66), (12.4, 4.61, 7.34), bevel=0.07, label="exposed_energy_spine")
    for x in (6.0, 9.0, 11.5):
        t.box(COPPER, (x, 4.53, 6.48), (x + 0.22, 4.72, 7.52), bevel=0.035, label="spine_bridge")

    plan(
        t, IVORY, 4.62, 4.79,
        [(5.0, 4.25), (7.2, 3.65), (10.8, 4.25), (8.0, 5.1)],
        bevel=0.06, label="ivory_crown_graphic",
    )
    plan(
        t, ORANGE, 4.64, 4.8,
        [(11.4, 9.25), (12.5, 9.6), (10.7, 10.3)],
        bevel=0.035, label="crown_warning_triangle",
    )
    for i in range(5):
        x = 5.2 + i * 1.05
        t.box(
            COPPER, (x, 4.35, 10.25), (x + 0.2, 5.32, 11.35),
            bevel=0.04, label="asymmetric_crown_radiator",
        )
    t.tube(COPPER, (4.9, 4.52, 11.0), (10.0, 4.52, 11.0), 0.11)

    t.cylinder(
        GRAPHITE, 1, 4.60, 4.94, 5.1, 7.6, 1.15,
        sides=10, bevel=0.07, label="command_hatch_seal",
    )
    t.cylinder(
        PLATE, 1, 4.90, 5.10, 5.1, 7.6, 0.91,
        sides=10, bevel=0.06, label="command_hatch_cover",
    )
    t.tube(STEEL, (6.85, 5.02, 4.45), (6.85, 5.02, 5.75), 0.12, sides=8)
    t.box(
        ALLOY, (7.78, 4.98, 4.77), (8.03, 5.24, 5.43),
        bevel=0.045, label="command_hatch_handle",
    )


def cannon(t):
    t.member("cannon", parent="turret", pads=4, faces=5, hold=None)
    t.role = 4
    t.box(GRAPHITE, (12.0, 1.75, 5.15), (15.4, 4.3, 8.85), bevel=0.3, cut=0.55, axis=0, label="cannon_mantlet")
    t.cylinder(GRAPHITE, 0, 14.6, 24.7, 3.0, 7.0, 0.84, sides=12, bevel=0.1, label="cannon_tube")
    t.cylinder(IVORY, 0, 15.1, 19.1, 3.0, 7.0, 1.06, sides=8, bevel=0.14, label="octagonal_thermal_shroud")
    t.cylinder(PLATE, 0, 18.55, 19.25, 3.0, 7.0, 1.13, sides=8, bevel=0.08, label="shroud_locking_band")
    for x in (20.0, 21.25, 22.5):
        t.cylinder(COPPER, 0, x, x + 0.22, 3.0, 7.0, 0.94, sides=12, bevel=0.035, label="thermal_collar")
    t.cylinder(SLATE, 0, 24.2, 25.96, 3.0, 7.0, 1.16, sides=8, bevel=0.12, label="muzzle_brake")
    t.cylinder(RUBBER, 0, 25.88, 26.0, 3.0, 7.0, 0.61, sides=12, label="muzzle_bore")
    for angle in (0.0, pi * 0.5, pi, pi * 1.5):
        t.cylinder(
            ALLOY, 0, 25.78, 26.0,
            3.0 + 0.84 * sin(angle), 7.0 + 0.84 * cos(angle), 0.13,
            sides=6, bevel=0.02, label="muzzle_locking_bolt",
        )
    t.barrel((14, 2, 6), (26, 4, 8), axis=0)
    t.role = 1
    t.box(PLATE, (12.7, 3.95, 5.0), (15.0, 4.48, 6.0), bevel=0.12, label="mantlet_clamp")
    t.box(PLATE, (12.7, 3.95, 8.0), (15.0, 4.48, 9.0), bevel=0.12, label="mantlet_clamp")
    t.box(ORANGE, (16.0, 3.98, 6.45), (17.5, 4.14, 7.55), bevel=0.04, label="cannon_index")


def sensors(t):
    t.member("sensors", parent="turret", pads=3, faces=4, hold=None)
    for z in (4.35, 9.65):
        t.role = 5
        t.cylinder(GRAPHITE, 0, 13.2, 15.18, 3.1, z, 0.59, sides=10, bevel=0.08, label="eye_housing")
        t.cylinder(OPTIC, 0, 15.12, 15.31, 3.1, z, 0.43, sides=12, label="eye_bezel")
        t.cylinder(DISPLAY, 0, 15.28, 15.48, 3.1, z, 0.29, sides=10, bevel=0.035, label="cyan_eye")
        t.role = 1
        t.tube(STEEL, (15.12, 3.68, z - 0.48), (15.12, 3.68, z + 0.48), 0.085)

    t.role = 5
    t.box(GRAPHITE, (3.9, 4.3, 2.55), (6.35, 5.82, 4.1), bevel=0.24, cut=0.45, label="sensor_fin")
    t.role = 1
    t.box(IVORY, (4.25, 5.65, 2.75), (6.0, 5.96, 3.95), bevel=0.1, label="sensor_fin_cap")
    t.role = 5
    t.box(GLASS, (4.2, 4.85, 2.38), (6.05, 5.48, 2.62), bevel=0.1, label="sensor_window")
    t.box(DISPLAY, (4.45, 5.02, 2.31), (5.8, 5.32, 2.43), bevel=0.045, label="sensor_strip")
    t.role = 1
    t.cylinder(ORANGE, 1, 5.9, 6.0, 3.35, 4.85, 0.16, sides=8, label="status_lamp")


def build():
    m = Model(
        kind="Tank",
        size=(32, 16, 16),
        mm=200,
        core=(14, 5, 6, 4),
        split=10,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = (7, 6, 8)

    chassis(m)
    track(m, "port_track", 0.55, 3.95)
    track(m, "starboard_track", 12.05, 15.45)
    fenders(m)

    t = module_at(m, "turret", size=(26, 6, 14))
    crown(t)
    cannon(t)
    sensors(t)
    integrate(m, t, offset=(6, 10, 1), parent=m.base, pads=4, faces=6, hold=None)
    return m
