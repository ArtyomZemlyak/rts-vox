from math import cos, pi, sin

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE


def _bolt(f, axis, surface, sign, u, v, radius=0.13, mat=ALLOY):
    depth = radius * 0.62
    if sign > 0:
        low, high = surface - 0.025, surface + depth
    else:
        low, high = surface - depth, surface + 0.025
    f.cylinder(mat, axis, low, high, u, v, radius, sides=6, label="locking_bolt")


def _radial_bolts(f, axis, surface, sign, u, v, radius, count, bolt=0.12, phase=0.0):
    for i in range(count):
        angle = phase + i * 2 * pi / count
        _bolt(
            f,
            axis,
            surface,
            sign,
            u + radius * cos(angle),
            v + radius * sin(angle),
            bolt,
        )


def _scaled(outline, factor):
    cx = sum(p[0] for p in outline) / len(outline)
    cy = sum(p[1] for p in outline) / len(outline)
    return [
        (cx + (x - cx) * factor, cy + (y - cy) * factor)
        for x, y in outline
    ]


def _splayed(f, mat, y0, y1, lower, upper, label):
    lx, lz, lw, ld = lower
    ux, uz, uw, ud = upper
    bottom = [
        (lx - lw, y0, lz - ld),
        (lx + lw, y0, lz - ld),
        (lx + lw, y0, lz + ld),
        (lx - lw, y0, lz + ld),
    ]
    top = [
        (ux - uw, y1, uz - ud),
        (ux + uw, y1, uz - ud),
        (ux + uw, y1, uz + ud),
        (ux - uw, y1, uz + ud),
    ]
    faces = [bottom, top] + [
        [bottom[i - 1], bottom[i], top[i], top[i - 1]]
        for i in range(4)
    ]
    f.add(mat, faces, label)


def _sector_x(f, mat, low, high, x, y, inner, outer, a, b):
    f.extrusion(
        mat,
        0,
        low,
        high,
        [
            (x + inner * cos(a), y + inner * sin(a)),
            (x + outer * cos(a), y + outer * sin(a)),
            (x + outer * cos(b), y + outer * sin(b)),
            (x + inner * cos(b), y + inner * sin(b)),
        ],
        label="radial_shutter",
    )


def _arrow(f, mat, y, z, x, size=0.6):
    f.extrusion(
        mat,
        1,
        y,
        y + 0.055,
        [(z - size * 0.55, x - size), (z + size * 0.55, x - size), (z, x + size)],
        bevel=0.015,
        label="direction_mark",
    )


def _t1_foot(m, name, outline, bolts, arrow, hip, seat):
    m.member(name, "chassis", pads=3, faces=4, hold=6)
    m.extrusion(RUBBER, 1, 0.0, 0.16, outline, bevel=0.045, label="ground_pad")
    m.extrusion(GRAPHITE, 1, 0.12, 0.8, outline, bevel=0.1, label="anchor_casting")
    inset = _scaled(outline, 0.79)
    m.extrusion(PLATE, 1, 0.72, 0.84, inset, bevel=0.05, label="anchor_cap")
    for u, v in bolts:
        _bolt(m, 1, 0.84, 1, u, v, 0.15)
    for u, v in bolts[:2]:
        m.cylinder(STEEL, 1, 0.12, 0.83, u, v, 0.25, sides=8, label="ground_anchor")
    _arrow(m, ORANGE, 0.84, arrow[0], arrow[1], 0.55)
    for u, v in bolts[2:]:
        m.cylinder(COPPER, 1, 0.78, 0.92, u, v, 0.1, sides=8, label="lock_indicator")
    sx, sz = seat
    hx, hz = hip
    mx = sx + (hx - sx) * 0.46
    mz = sz + (hz - sz) * 0.46
    px = sx + (hx - sx) * 0.4
    pz = sz + (hz - sz) * 0.4
    m.box(GRAPHITE, (sx - 0.76, 0.78, sz - 0.68), (sx + 0.76, 1.14, sz + 0.68), bevel=0.07, cut=0.16, label="ankle_saddle")
    m.cylinder(STEEL, 2, sz - 0.74, sz + 0.74, sx, 1.22, 0.31, sides=10, bevel=0.025, label="ankle_clevis")
    _splayed(m, GRAPHITE, 0.82, 5.55, (sx, sz, 0.56, 0.6), (hx, hz, 0.66, 0.72), "splayed_strut")
    _splayed(m, PLATE, 1.18, 4.95, (sx + 0.34, sz, 0.24, 0.64), (hx + 0.44, hz, 0.25, 0.76), "strut_armour")
    m.tube(GRAPHITE, (sx - 0.28, 0.94, sz), (mx - 0.28, 2.85, mz), 0.24, 10)
    m.tube(ALLOY, (px - 0.28, 2.55, pz), (hx - 0.28, 5.12, hz), 0.13, 10)
    m.tube(COPPER, (sx + 0.42, 1.0, sz - 0.32), (hx + 0.5, 4.95, hz - 0.4), 0.11, 8)
    m.tube(STEEL, (sx - 0.58, 1.02, sz + 0.28), (hx - 0.62, 4.88, hz + 0.36), 0.1, 8)
    m.box(PLATE, (hx - 0.84, 4.92, hz - 0.82), (hx + 0.84, 5.68, hz + 0.82), bevel=0.08, cut=0.18, label="hip_clevis")
    m.box(ORANGE, (hx - 0.42, 5.66, hz - 0.32), (hx + 0.16, 5.78, hz + 0.32), bevel=0.025, label="hip_index")
    _bolt(m, 2, sz - 0.74, -1, sx, 1.22, 0.12)
    _bolt(m, 2, sz + 0.74, 1, sx, 1.22, 0.12)
    z0 = min(p[0] for p in outline)
    z1 = max(p[0] for p in outline)
    x0 = min(p[1] for p in outline)
    x1 = max(p[1] for p in outline)
    for t in (0.32, 0.68):
        z = z0 + (z1 - z0) * t
        m.tube(ALLOY, (z and x0 + 0.5, 0.42, z), (x1 - 0.5, 0.42, z), 0.075, 6)


def _t1(kind):
    m = Model(
        kind,
        size=(18, 15, 16),
        mm=200,
        core=(7, 2, 6, 4),
        split=7,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    m.box(GRAPHITE, (3.5, 0.8, 3.0), (14.5, 2.0, 13.0), bevel=0.16, cut=0.9, label="foundation_pan")
    m.box(GRAPHITE, (5.0, 2.0, 5.0), (7.0, 6.0, 11.0), bevel=0.08, cut=0.35, label="core_wall")
    m.box(GRAPHITE, (11.0, 2.0, 5.0), (13.0, 6.0, 11.0), bevel=0.08, cut=0.35, label="core_wall")
    m.box(GRAPHITE, (7.0, 2.0, 4.0), (11.0, 6.0, 6.0), bevel=0.08, cut=0.3, label="core_wall")
    m.box(GRAPHITE, (7.0, 2.0, 10.0), (11.0, 6.0, 12.0), bevel=0.08, cut=0.3, label="core_wall")
    m.box(IVORY, (5.0, 6.0, 4.0), (13.0, 7.0, 12.0), bevel=0.14, cut=0.75, label="hub_roof")
    for z, x in ((5.0, 5.0), (5.0, 13.0), (11.0, 5.0), (11.0, 13.0)):
        m.cylinder(STEEL, 1, 1.75, 6.25, z, x, 0.65, sides=10, bevel=0.06, label="hub_column")

    front = [(5.4, 2.1), (12.6, 2.1), (12.6, 5.0), (11.4, 6.0), (6.6, 6.0), (5.4, 5.0)]
    m.extrusion(PLATE, 2, 3.95, 4.18, front, bevel=0.09, label="forward_armour")
    m.extrusion(IVORY, 2, 11.82, 12.05, front, bevel=0.09, label="rear_armour")
    side = [(2.2, 5.2), (5.4, 5.2), (6.0, 6.2), (6.0, 9.8), (5.4, 10.8), (2.2, 10.8)]
    m.extrusion(PLATE, 0, 4.92, 5.08, side, bevel=0.07, label="hub_armour")
    m.extrusion(PLATE, 0, 12.92, 13.08, side, bevel=0.07, label="hub_armour")

    m.box(GRAPHITE, (7.2, 2.7, 12.03), (10.8, 5.3, 12.17), bevel=0.06, cut=0.2, axis=2, label="maintenance_hatch")
    m.box(IVORY, (7.6, 3.0, 12.15), (10.4, 4.9, 12.21), bevel=0.035, cut=0.16, axis=2, label="hatch_insert")
    m.box(ORANGE, (9.75, 3.15, 12.19), (10.2, 3.48, 12.31), bevel=0.025, label="hatch_latch")
    for x in (7.75, 10.25):
        m.cylinder(STEEL, 0, x - 0.28, x + 0.28, 5.12, 12.16, 0.13, sides=8, label="hatch_hinge")
    for x, y in ((7.45, 2.95), (10.55, 2.95), (7.45, 5.05), (10.55, 5.05)):
        _bolt(m, 2, 12.2, 1, x, y, 0.11)

    for i in range(7):
        y = 3.55 + i * 0.27
        m.box(SLATE, (7.35, y, 3.87), (10.65, y + 0.12, 4.02), bevel=0.025, label="intake_louvre")
    for x in (6.0, 12.0):
        for y in (2.65, 3.55, 4.45, 5.35):
            _bolt(m, 0, 5.0 if x == 6.0 else 13.0, -1 if x == 6.0 else 1, y, 6.0, 0.12)
            _bolt(m, 0, 5.0 if x == 6.0 else 13.0, -1 if x == 6.0 else 1, y, 10.0, 0.12)
    for z in (4.0, 12.0):
        for x in (4.8, 6.4, 8.0, 9.6, 11.2, 12.8):
            _bolt(m, 1, 2.0, 1, z, x, 0.105)
    _arrow(m, ORANGE, 2.0, 6.8, 13.65, 0.48)
    _arrow(m, ORANGE, 2.0, 9.2, 13.65, 0.48)
    m.tube(COPPER, (5.05, 2.4, 7.0), (5.05, 5.5, 7.0), 0.12)
    m.tube(COPPER, (12.95, 2.4, 9.0), (12.95, 5.5, 9.0), 0.12)
    m.cylinder(STEEL, 1, 6.68, 7.0, 8.0, 9.0, 3.42, sides=16, bevel=0.05, label="static_slew_bearing")
    m.cylinder(COPPER, 1, 6.83, 7.0, 8.0, 9.0, 3.56, sides=16, label="bearing_race")
    for i in range(12):
        a = i * 2 * pi / 12
        m.cylinder(
            ALLOY,
            1,
            6.81,
            7.0,
            8.0 + 3.25 * cos(a),
            9.0 + 3.25 * sin(a),
            0.12,
            sides=6,
            label="bearing_bolt",
        )

    port = [(0.8, 4.0), (1.0, 8.8), (2.0, 10.0), (3.9, 9.6), (4.0, 4.8), (2.8, 3.4)]
    starboard = [(16.0 - z, x) for z, x in reversed(port)]
    tail = [(5.8, 0.8), (10.2, 0.8), (11.2, 2.0), (10.6, 4.8), (5.4, 4.8), (4.8, 2.0)]
    _t1_foot(
        m,
        "port_support",
        port,
        [(1.55, 5.0), (1.6, 8.35), (3.15, 5.25), (3.15, 8.75)],
        (2.25, 7.4),
        (6.0, 5.6),
        (6.2, 2.75),
    )
    _t1_foot(
        m,
        "starboard_support",
        starboard,
        [(14.45, 5.0), (14.4, 8.35), (12.85, 5.25), (12.85, 8.75)],
        (13.75, 7.4),
        (6.0, 10.4),
        (6.2, 13.25),
    )
    _t1_foot(
        m,
        "rear_support",
        tail,
        [(6.4, 1.75), (9.6, 1.75), (6.1, 3.75), (9.9, 3.75)],
        (9.55, 1.9),
        (10.4, 10.8),
        (3.3, 8.0),
    )

    m.member("chassis")
    for side_x, out in ((5.0, -1.0), (13.0, 1.0)):
        for z in (5.0, 11.0):
            _splayed(m, PLATE, 1.82, 6.55, (side_x + out * 0.95, z, 0.46, 0.56), (side_x, z, 0.38, 0.48), "split_pilaster")
            _splayed(m, GRAPHITE, 2.18, 6.1, (side_x + out * 1.32, z, 0.14, 0.28), (side_x + out * 0.34, z, 0.12, 0.24), "pilaster_reveal")
    for lower_x, upper_x in ((4.1, 6.1), (13.9, 11.9)):
        for lower_z, upper_z in ((4.6, 6.4), (11.4, 9.6)):
            m.tube(STEEL, (lower_x, 2.05, lower_z), (upper_x, 5.8, upper_z), 0.12, 8)
    m.box(GRAPHITE, (4.82, 2.45, 6.4), (4.94, 5.7, 9.6), bevel=0.04, cut=0.18, axis=0, label="recessed_service_bay")
    m.box(GRAPHITE, (13.06, 2.45, 6.4), (13.18, 5.7, 9.6), bevel=0.04, cut=0.18, axis=0, label="recessed_service_bay")
    m.box(DISPLAY, (13.15, 3.0, 7.15), (13.24, 4.95, 7.34), bevel=0.02, label="maintenance_glyph")
    m.box(DISPLAY, (13.15, 4.55, 7.3), (13.24, 4.75, 8.25), bevel=0.02, label="maintenance_glyph")
    m.box(DISPLAY, (13.15, 3.82, 7.3), (13.24, 4.0, 7.95), bevel=0.02, label="maintenance_glyph")
    m.box(DISPLAY, (13.15, 3.14, 7.3), (13.24, 3.32, 7.75), bevel=0.02, label="maintenance_glyph")
    m.box(ORANGE, (13.14, 3.05, 8.55), (13.25, 4.35, 8.78), bevel=0.025, label="glyph_tally")
    m.extrusion(IVORY, 0, 4.72, 4.88, [(2.9, 6.85), (4.95, 8.0), (2.9, 9.15)], bevel=0.025, label="ivory_heraldry")
    m.extrusion(ORANGE, 0, 4.62, 4.75, [(3.15, 7.25), (4.35, 8.0), (3.15, 8.75)], bevel=0.02, label="orange_heraldry")
    m.box(IVORY, (4.64, 4.62, 7.82), (4.78, 4.82, 8.62), bevel=0.02, label="heraldry_tier")
    m.cylinder(ALLOY, 0, 4.56, 4.75, 3.28, 8.0, 0.14, sides=8, label="heraldry_pin")
    m.box(GRAPHITE, (7.85, 3.32, 12.2), (9.42, 4.58, 12.27), bevel=0.035, cut=0.14, axis=2, label="hatch_glyph_recess")
    m.box(DISPLAY, (8.06, 3.55, 12.26), (8.24, 4.32, 12.32), bevel=0.015, label="hatch_glyph")
    m.box(DISPLAY, (8.2, 4.12, 12.26), (9.04, 4.3, 12.32), bevel=0.015, label="hatch_glyph")
    m.box(DISPLAY, (8.62, 3.55, 12.26), (9.15, 3.73, 12.32), bevel=0.015, label="hatch_glyph")
    m.box(ORANGE, (9.14, 3.55, 12.25), (9.34, 4.08, 12.33), bevel=0.015, label="hatch_tally")
    for x in (4.7, 13.14):
        for y in (2.75, 3.65, 4.55):
            m.box(SLATE, (x, y, 9.18), (x + 0.12, y + 0.36, 9.4), bevel=0.02, label="bay_relief")

    m.member("rotor", "chassis", pads=4, faces=8, hold=16)
    m.cylinder(GRAPHITE, 1, 7.0, 7.28, 8.0, 9.0, 4.0, sides=16, bevel=0.06, label="rotating_bearing_plate")
    deck = [(3.8, 6.0), (5.0, 4.4), (11.0, 4.4), (12.4, 5.8), (12.4, 11.0), (11.0, 13.6), (5.0, 13.6), (3.8, 12.0)]
    m.extrusion(PLATE, 1, 7.12, 7.78, deck, bevel=0.12, label="sentry_deck")
    m.extrusion(GRAPHITE, 1, 7.74, 7.84, _scaled(deck, 0.82), bevel=0.04, label="deck_inset")
    _radial_bolts(m, 1, 7.8, 1, 8.0, 9.0, 3.55, 12, 0.11, pi / 12)
    _arrow(m, ORANGE, 7.84, 8.0, 5.25, 0.65)

    body = [(5.2, 7.75), (11.4, 7.75), (12.0, 8.7), (10.4, 10.6), (7.0, 10.6), (5.2, 9.4)]
    m.extrusion(GRAPHITE, 2, 5.2, 10.8, body, bevel=0.16, label="cradle_body")
    m.extrusion(PLATE, 2, 5.04, 5.24, _scaled(body, 0.9), bevel=0.07, label="cradle_armour")
    m.extrusion(PLATE, 2, 10.76, 10.96, _scaled(body, 0.9), bevel=0.07, label="cradle_armour")
    arm = [(6.4, 9.4), (10.5, 9.4), (11.2, 10.4), (10.2, 12.0), (7.0, 12.0), (6.4, 11.2)]
    m.extrusion(IVORY, 2, 4.85, 6.1, arm, bevel=0.12, label="trunnion_arm")
    m.extrusion(IVORY, 2, 9.9, 11.15, arm, bevel=0.12, label="trunnion_arm")
    for z in (4.78, 11.08):
        m.box(ORANGE, (7.0, 10.0, z), (9.4, 10.28, z + 0.07), bevel=0.02, label="arm_index")
    for i in range(7):
        z = 5.8 + i * 0.7
        m.box(STEEL, (7.0, 10.48, z), (9.7, 10.69, z + 0.2), bevel=0.035, label="deck_vent")
    m.tube(COPPER, (5.7, 8.25, 5.45), (8.2, 10.2, 5.45), 0.13)
    m.tube(COPPER, (5.7, 8.25, 10.55), (8.2, 10.2, 10.55), 0.13)
    for z in (5.0, 11.0):
        for x, y in ((6.2, 8.2), (7.0, 9.6), (10.5, 8.3), (9.8, 10.1)):
            _bolt(m, 2, z, -1 if z < 8 else 1, x, y, 0.11)

    m.member("shield", "rotor", pads=3, faces=6, hold=9)
    shield = [(12.1, 7.74), (14.1, 7.74), (14.1, 9.25), (13.2, 10.25), (12.1, 10.25)]
    m.extrusion(PLATE, 2, 3.7, 12.3, shield, bevel=0.14, label="low_ballistic_shield")
    m.box(GRAPHITE, (11.95, 7.76, 4.0), (12.28, 9.75, 12.0), bevel=0.08, cut=0.25, label="shield_liner")
    m.box(IVORY, (14.08, 8.0, 4.55), (14.19, 9.12, 11.45), bevel=0.045, cut=0.32, axis=0, label="shield_inlay")
    m.box(ORANGE, (14.17, 8.34, 7.35), (14.24, 8.67, 8.65), bevel=0.02, label="shield_index")
    m.tube(COPPER, (13.2, 10.22, 4.15), (13.2, 10.22, 11.85), 0.12)
    for y in (8.05, 8.9):
        for z in (4.55, 11.45):
            _bolt(m, 0, 14.18, 1, y, z, 0.13)
    wing = [(9.0, 7.74), (13.1, 7.74), (13.4, 8.6), (11.8, 9.8), (9.0, 9.8)]
    m.extrusion(PLATE, 2, 3.42, 4.02, wing, bevel=0.1, label="shield_wing")
    m.extrusion(PLATE, 2, 11.98, 12.58, wing, bevel=0.1, label="shield_wing")
    for z in (3.36, 12.52):
        m.box(GRAPHITE, (10.0, 8.05, z), (12.3, 8.42, z + 0.12), bevel=0.025, label="wing_reinforcement")
        for x in (10.0, 11.2, 12.3):
            _bolt(m, 2, z, -1 if z < 8 else 1, x, 9.1, 0.11)

    m.member("breech", "rotor", pads=4, faces=6, hold=12)
    m.cylinder(GRAPHITE, 0, 8.0, 12.0, 11.0, 8.0, 2.05, sides=16, bevel=0.1, label="rotary_breech")
    m.cylinder(IVORY, 0, 8.45, 11.58, 11.0, 8.0, 2.22, sides=16, bevel=0.12, label="breech_jacket")
    _radial_bolts(m, 0, 8.43, -1, 11.0, 8.0, 1.72, 10, 0.13, pi / 10)
    for i in range(7):
        y = 9.85 + i * 0.31
        m.box(SLATE, (8.75, y, 5.67), (11.3, y + 0.14, 5.87), bevel=0.025, label="breech_vent")
    m.tube(COPPER, (8.2, 12.72, 7.25), (12.35, 12.72, 7.25), 0.16)
    m.tube(COPPER, (8.2, 12.72, 8.75), (12.35, 12.72, 8.75), 0.16)
    m.box(PLATE, (8.5, 10.0, 5.66), (11.5, 11.8, 5.82), bevel=0.06, cut=0.2, axis=0, label="breech_badge")
    m.box(PLATE, (8.5, 10.0, 10.18), (11.5, 11.8, 10.34), bevel=0.06, cut=0.2, axis=0, label="breech_badge")
    for x in (8.8, 10.0, 11.2):
        _bolt(m, 2, 5.68, -1, x, 10.55, 0.1)
        _bolt(m, 2, 10.32, 1, x, 10.55, 0.1)
    m.box(GRAPHITE, (9.0, 12.55, 7.55), (11.7, 12.83, 8.45), bevel=0.06, cut=0.18, label="breech_latch_base")
    m.box(STEEL, (9.35, 12.78, 7.76), (11.25, 13.06, 8.24), bevel=0.045, cut=0.12, label="breech_latch")
    m.box(ORANGE, (10.75, 13.02, 7.82), (11.38, 13.16, 8.18), bevel=0.025, label="latch_safety")
    for x in (9.25, 11.35):
        m.cylinder(ALLOY, 1, 12.72, 13.04, 8.0, x, 0.12, sides=6, label="latch_pin")
    m.tube(COPPER, (9.15, 12.95, 7.52), (11.45, 12.95, 7.52), 0.09, 8)

    m.member("cannon", "breech", pads=3, faces=6, hold=9)
    m.role = 4
    m.box(GRAPHITE, (11.0, 10.0, 7.0), (18.0, 12.0, 9.0), label="barrel_core")
    m.cylinder(GRAPHITE, 0, 11.0, 18.0, 11.0, 8.0, 1.48, sides=16, bevel=0.05, label="barrel_jacket")
    m.barrel((11, 10, 7), (18, 12, 9))
    m.role = 1
    for x0, x1, mat, radius in (
        (15.55, 16.0, IVORY, 1.66),
        (16.3, 16.7, GRAPHITE, 1.72),
        (17.0, 17.42, IVORY, 1.68),
        (17.67, 17.88, ORANGE, 1.73),
    ):
        m.cylinder(mat, 0, x0, x1, 11.0, 8.0, radius, sides=16, bevel=0.045, label="muzzle_band")
    m.cylinder(OPTIC, 0, 17.93, 18.0, 11.0, 8.0, 0.77, sides=12, label="dark_muzzle")
    for i in range(8):
        a = i * 2 * pi / 8
        _sector_x(m, STEEL if i % 2 else GRAPHITE, 17.975, 18.0, 11.0, 8.0, 0.24, 0.74, a, a + pi / 4 * 0.72)
    m.cylinder(GRAPHITE, 0, 17.982, 18.0, 11.0, 8.0, 0.25, sides=12, label="shutter_hub")
    m.cylinder(OPTIC, 0, 17.986, 18.0, 11.0, 8.0, 0.11, sides=12, label="muzzle_aperture")
    for z0, z1 in ((5.95, 6.55), (9.45, 10.05)):
        m.box(GRAPHITE, (16.45, 10.15, z0), (18.0, 11.85, z1), bevel=0.07, cut=0.18, label="muzzle_brake")
    for y0, y1 in ((9.32, 9.72), (12.28, 12.68)):
        m.box(STEEL, (12.2, y0, 7.35), (16.3, y1, 8.65), bevel=0.06, cut=0.18, label="recoil_rail")
    _radial_bolts(m, 0, 16.68, 1, 11.0, 8.0, 1.47, 8, 0.105, pi / 8)
    _radial_bolts(m, 0, 17.4, 1, 11.0, 8.0, 1.43, 8, 0.105, 0.0)
    m.tube(COPPER, (12.0, 12.25, 6.85), (15.9, 12.25, 6.85), 0.11)
    m.tube(COPPER, (12.0, 9.75, 9.15), (15.9, 9.75, 9.15), 0.11)
    for x in (13.0, 14.0, 15.0):
        m.box(IVORY, (x, 12.39, 7.45), (x + 0.34, 12.53, 8.55), bevel=0.035, label="barrel_index")

    m.member("recoil_pack", "breech", pads=3, faces=5, hold=8)
    m.box(IVORY, (5.7, 9.1, 5.8), (8.6, 12.4, 10.2), bevel=0.14, cut=0.45, label="recoil_housing")
    m.box(GRAPHITE, (4.8, 11.8, 5.8), (6.15, 12.2, 10.2), bevel=0.07, label="exchanger_rail")
    m.box(GRAPHITE, (4.8, 9.1, 5.8), (6.15, 9.5, 10.2), bevel=0.07, label="exchanger_rail")
    m.box(STEEL, (4.8, 9.45, 5.8), (5.15, 11.85, 6.2), bevel=0.05, label="exchanger_frame")
    m.box(STEEL, (4.8, 9.45, 9.8), (5.15, 11.85, 10.2), bevel=0.05, label="exchanger_frame")
    for i in range(8):
        z = 6.05 + i * 0.5
        m.box(SLATE, (4.92, 9.48, z), (6.0, 11.84, z + 0.15), bevel=0.025, label="recoil_cooling_fin")
    m.tube(COPPER, (4.95, 12.02, 6.0), (4.95, 12.02, 10.0), 0.12)
    m.tube(COPPER, (5.0, 9.28, 6.0), (5.0, 9.28, 10.0), 0.12)
    m.box(PLATE, (5.1, 10.0, 5.62), (7.7, 11.45, 5.84), bevel=0.06, cut=0.22, axis=0, label="recoil_service_cover")
    for x in (5.5, 6.4, 7.3):
        _bolt(m, 2, 5.64, -1, x, 10.35, 0.11)

    m.member("service_bus", "recoil_pack", pads=2, faces=4, hold=4)
    m.box(GRAPHITE, (6.0, 9.5, 10.05), (8.5, 11.9, 11.35), bevel=0.09, cut=0.25, label="service_manifold")
    for y in (9.95, 10.75, 11.55):
        m.cylinder(COPPER, 0, 6.15, 8.35, y, 11.12, 0.31, sides=10, bevel=0.035, label="recoil_accumulator")
        m.cylinder(ALLOY, 0, 7.95, 8.42, y, 11.12, 0.35, sides=10, label="accumulator_cap")
    m.tube(ORANGE, (6.1, 9.65, 11.3), (8.3, 9.65, 11.3), 0.09)
    m.tube(COPPER, (8.25, 11.7, 11.0), (9.2, 11.7, 9.7), 0.12)
    m.box(DISPLAY, (6.45, 11.65, 11.27), (7.8, 11.82, 11.4), bevel=0.025, label="status_jewel")

    m.member("sensor", "breech", pads=4, faces=5)
    mast = [(6.4, 9.9), (8.2, 9.9), (8.8, 14.8), (7.4, 15.0), (6.6, 13.2)]
    m.extrusion(GRAPHITE, 2, 7.35, 8.65, mast, bevel=0.09, label="sensor_mast")
    m.box(IVORY, (7.8, 12.75, 6.35), (12.4, 14.25, 9.65), bevel=0.13, cut=0.38, label="sensor_hood")
    m.box(PLATE, (8.0, 14.14, 6.15), (12.85, 14.48, 9.85), bevel=0.09, cut=0.5, label="sensor_brow")
    m.role = 5
    m.cylinder(OPTIC, 0, 11.8, 12.82, 13.52, 8.0, 0.73, sides=12, bevel=0.04, label="sentry_eye")
    m.cylinder(DISPLAY, 0, 12.77, 12.88, 13.52, 8.0, 0.42, sides=12, label="eye_aperture")
    m.cylinder(DISPLAY, 2, 9.58, 9.83, 11.65, 13.48, 0.23, sides=8, label="auxiliary_sensor")
    m.cylinder(DISPLAY, 2, 6.17, 6.42, 11.65, 13.48, 0.23, sides=8, label="auxiliary_sensor")
    m.role = 1
    _radial_bolts(m, 0, 12.39, 1, 13.52, 8.0, 0.92, 8, 0.09, pi / 8)
    m.box(GRAPHITE, (9.0, 13.0, 6.12), (11.8, 13.35, 6.4), bevel=0.04, label="sensor_guard")
    m.box(GRAPHITE, (9.0, 13.0, 9.6), (11.8, 13.35, 9.88), bevel=0.04, label="sensor_guard")
    m.tube(ORANGE, (7.45, 14.78, 7.55), (8.48, 14.68, 7.55), 0.1)
    for z in (6.28, 9.72):
        for x in (8.6, 9.8, 11.0, 12.0):
            _bolt(m, 2, z, -1 if z < 8 else 1, x, 13.9, 0.09)
    return m


def _t2_foot(m, name, outline, bolts, arrow, hip, seat):
    m.member(name, "chassis", pads=4, faces=6, hold=12)
    m.extrusion(RUBBER, 1, 0.0, 0.16, outline, bevel=0.05, label="seismic_pad")
    m.extrusion(STEEL, 1, 0.12, 0.9, outline, bevel=0.13, label="splayed_anchor")
    m.extrusion(PLATE, 1, 0.82, 0.98, _scaled(outline, 0.82), bevel=0.06, label="anchor_armour")
    for u, v in bolts:
        _bolt(m, 1, 0.98, 1, u, v, 0.17)
        m.cylinder(GRAPHITE, 1, 0.12, 0.88, u, v, 0.29, sides=8, label="anchor_pile")
    _arrow(m, ORANGE, 0.98, arrow[0], arrow[1], 0.75)
    sx, sz = seat
    hx, hz = hip
    mx = sx + (hx - sx) * 0.46
    mz = sz + (hz - sz) * 0.46
    px = sx + (hx - sx) * 0.4
    pz = sz + (hz - sz) * 0.4
    m.box(GRAPHITE, (sx - 0.84, 0.9, sz - 0.84), (sx + 0.84, 1.32, sz + 0.84), bevel=0.08, cut=0.2, label="load_saddle")
    m.cylinder(STEEL, 2, sz - 0.9, sz + 0.9, sx, 1.38, 0.36, sides=12, bevel=0.03, label="trunnion_foot")
    _splayed(m, GRAPHITE, 0.94, 6.95, (sx, sz, 0.66, 0.72), (hx, hz, 0.78, 0.82), "bastion_strut")
    _splayed(m, IVORY, 1.4, 6.3, (sx + 0.4, sz, 0.26, 0.76), (hx + 0.5, hz, 0.3, 0.86), "bastion_strut_armour")
    _splayed(m, PLATE, 1.3, 5.95, (sx - 0.48, sz, 0.18, 0.56), (hx - 0.54, hz, 0.2, 0.64), "split_strut_rib")
    m.tube(GRAPHITE, (sx - 0.3, 1.08, sz), (mx - 0.3, 3.65, mz), 0.28, 10)
    m.tube(ALLOY, (px - 0.3, 3.3, pz), (hx - 0.3, 6.45, hz), 0.15, 10)
    m.tube(COPPER, (sx + 0.5, 1.12, sz - 0.42), (hx + 0.58, 6.3, hz - 0.5), 0.13, 8)
    m.tube(STEEL, (sx - 0.68, 1.16, sz + 0.36), (hx - 0.72, 6.22, hz + 0.44), 0.12, 8)
    m.box(PLATE, (hx - 1.0, 6.35, hz - 0.96), (hx + 1.0, 7.15, hz + 0.96), bevel=0.09, cut=0.24, label="fortress_hip")
    m.box(ORANGE, (hx - 0.5, 7.12, hz - 0.38), (hx + 0.2, 7.26, hz + 0.38), bevel=0.025, label="fortress_hip_index")
    _bolt(m, 2, sz - 0.9, -1, sx, 1.38, 0.14)
    _bolt(m, 2, sz + 0.9, 1, sx, 1.38, 0.14)
    cx = sum(p[1] for p in outline) / len(outline)
    cz = sum(p[0] for p in outline) / len(outline)
    for offset in (-0.65, 0.0, 0.65):
        m.box(IVORY, (cx - 0.8, 0.94, cz + offset), (cx + 0.8, 1.03, cz + offset + 0.16), bevel=0.025, label="anchor_index")


def _coil_station(f, x0, x1, index):
    top = [(17.25, 8.65), (18.55, 9.25), (18.55, 12.75), (17.25, 13.35)]
    bottom = [(31.0 - y, z) for y, z in reversed(top)]
    left = [(13.8, 7.0), (17.2, 7.0), (18.0, 8.2), (13.2, 8.2)]
    right = [(y, 22.0 - z) for y, z in reversed(left)]
    f.extrusion(COPPER, 0, x0, x1, top, bevel=0.07, label="split_coil")
    f.extrusion(COPPER, 0, x0, x1, bottom, bevel=0.07, label="split_coil")
    f.extrusion(IVORY if index % 2 else GRAPHITE, 0, x0, x1, left, bevel=0.07, label="coil_cheek")
    f.extrusion(IVORY if index % 2 else GRAPHITE, 0, x0, x1, right, bevel=0.07, label="coil_cheek")
    f.box(ENERGY, (x0 + 0.13, 18.48, 10.25), (x1 - 0.13, 18.64, 11.75), bevel=0.035, label="coil_jewel")
    for z in (10.0, 12.0):
        _bolt(f, 1, 18.55, 1, z, (x0 + x1) * 0.5, 0.1)


def _radiator(f, name, parent, mirror=False):
    f.member(name, parent, pads=3, faces=5, hold=8)
    outline = [(2.5, 13.0), (5.2, 13.0), (5.2, 17.8), (4.4, 19.35), (3.0, 19.35), (2.5, 18.2)]
    if not mirror:
        f.box(GRAPHITE, (3.2, 12.4, 3.0), (5.35, 17.9, 8.65), bevel=0.12, cut=0.35, label="radiator_spine")
        f.box(IVORY, (4.75, 12.7, 3.2), (5.55, 16.8, 8.45), bevel=0.08, cut=0.25, label="radiator_manifold")
        for i in range(9):
            z = 3.15 + i * 0.58
            f.extrusion(GRAPHITE if i % 2 else SLATE, 2, z, z + 0.19, outline, bevel=0.035, label="radiator_vane")
        f.tube(COPPER, (4.0, 19.05, 3.2), (4.0, 19.05, 8.35), 0.13)
        f.tube(COPPER, (5.25, 13.0, 3.4), (5.25, 17.5, 3.4), 0.14)
        for y in (13.2, 15.0, 16.8):
            f.cylinder(ENERGY, 2, 2.92, 3.12, 4.5, y, 0.18, sides=8, label="thermal_indicator")
        for y in (13.2, 16.8):
            for x in (3.5, 4.8):
                _bolt(f, 2, 2.96, -1, x, y, 0.11)
    else:
        f.box(GRAPHITE, (3.2, 12.4, 13.35), (5.35, 17.9, 19.0), bevel=0.12, cut=0.35, label="radiator_spine")
        f.box(IVORY, (4.75, 12.7, 13.55), (5.55, 16.8, 18.8), bevel=0.08, cut=0.25, label="radiator_manifold")
        for i in range(9):
            z = 18.66 - i * 0.58
            f.extrusion(GRAPHITE if i % 2 else SLATE, 2, z, z + 0.19, outline, bevel=0.035, label="radiator_vane")
        f.tube(COPPER, (4.0, 19.05, 13.65), (4.0, 19.05, 18.8), 0.13)
        f.tube(COPPER, (5.25, 13.0, 18.6), (5.25, 17.5, 18.6), 0.14)
        for y in (13.2, 15.0, 16.8):
            f.cylinder(ENERGY, 2, 18.88, 19.08, 4.5, y, 0.18, sides=8, label="thermal_indicator")
        for y in (13.2, 16.8):
            for x in (3.5, 4.8):
                _bolt(f, 2, 19.04, 1, x, y, 0.11)


def _t2(kind):
    m = Model(
        kind,
        size=(24, 21, 22),
        mm=200,
        core=(9, 2, 8, 5),
        split=9,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    m.box(GRAPHITE, (4.5, 0.9, 3.5), (19.5, 2.0, 18.5), bevel=0.2, cut=1.25, label="fortified_foundation")
    m.box(GRAPHITE, (7.0, 2.0, 6.0), (9.0, 7.0, 15.0), bevel=0.1, cut=0.45, label="core_armour")
    m.box(GRAPHITE, (14.0, 2.0, 6.0), (16.0, 7.0, 15.0), bevel=0.1, cut=0.45, label="core_armour")
    m.box(GRAPHITE, (9.0, 2.0, 6.0), (14.0, 7.0, 8.0), bevel=0.1, cut=0.4, label="core_armour")
    m.box(GRAPHITE, (9.0, 2.0, 13.0), (14.0, 7.0, 15.0), bevel=0.1, cut=0.4, label="core_armour")
    m.box(IVORY, (7.0, 7.0, 6.0), (16.0, 9.0, 15.0), bevel=0.18, cut=1.0, label="hub_crown")
    for z, x in ((6.0, 7.0), (6.0, 16.0), (15.0, 7.0), (15.0, 16.0)):
        m.cylinder(STEEL, 1, 1.8, 7.5, z, x, 0.8, sides=10, bevel=0.08, label="fortress_column")

    prow = [(15.5, 1.8), (19.5, 1.8), (19.5, 3.2), (17.5, 5.2), (15.5, 5.2)]
    m.extrusion(IVORY, 2, 8.0, 14.0, prow, bevel=0.16, label="forward_blast_prow")
    rear = [(4.5, 1.8), (7.2, 1.8), (7.2, 5.5), (5.8, 6.6), (4.5, 5.5)]
    m.extrusion(GRAPHITE, 2, 7.0, 15.0, rear, bevel=0.13, label="rear_countermass")
    side = [(2.2, 6.4), (6.2, 6.4), (7.0, 7.6), (7.0, 13.4), (6.2, 14.6), (2.2, 14.6)]
    m.extrusion(PLATE, 0, 6.86, 7.06, side, bevel=0.09, label="bastion_base_armour")
    m.extrusion(PLATE, 0, 15.94, 16.14, side, bevel=0.09, label="bastion_base_armour")
    cross = [(7.4, 2.2), (15.6, 2.2), (15.6, 5.9), (14.2, 7.0), (8.8, 7.0), (7.4, 5.9)]
    m.extrusion(PLATE, 2, 5.88, 6.1, cross, bevel=0.1, label="hub_bulkhead")
    m.extrusion(PLATE, 2, 14.9, 15.12, cross, bevel=0.1, label="hub_bulkhead")

    m.box(GRAPHITE, (4.37, 2.6, 8.0), (4.58, 5.35, 14.0), bevel=0.07, cut=0.35, axis=0, label="service_hatch")
    m.box(IVORY, (4.31, 3.0, 8.55), (4.4, 4.9, 13.45), bevel=0.04, cut=0.28, axis=0, label="service_hatch_inset")
    for z in (8.4, 13.6):
        for y in (3.0, 4.95):
            _bolt(m, 0, 4.34, -1, y, z, 0.13)
    m.box(ORANGE, (4.24, 3.3, 10.55), (4.38, 3.65, 11.45), bevel=0.025, label="service_latch")
    for i in range(8):
        z = 7.0 + i * 0.95
        m.box(SLATE, (15.98, 3.0, z), (16.17, 5.5, z + 0.24), bevel=0.035, label="base_exchanger")
    for z in (6.0, 15.0):
        for x in (8.0, 9.6, 11.2, 12.8, 14.4):
            _bolt(m, 2, z, -1 if z < 10 else 1, x, 6.35, 0.12)
    for x in (6.0, 17.5):
        for z in (5.0, 7.0, 9.0, 11.0, 13.0, 15.0):
            _bolt(m, 1, 2.0, 1, z, x, 0.12)
    _arrow(m, ORANGE, 2.0, 7.0, 18.0, 0.65)
    _arrow(m, ORANGE, 2.0, 15.0, 18.0, 0.65)
    m.tube(COPPER, (6.85, 2.5, 9.0), (6.85, 6.2, 9.0), 0.15)
    m.tube(COPPER, (16.15, 2.5, 12.0), (16.15, 6.2, 12.0), 0.15)
    m.cylinder(STEEL, 1, 8.62, 9.0, 11.0, 11.5, 4.65, sides=16, bevel=0.06, label="static_crown_bearing")
    m.cylinder(COPPER, 1, 8.8, 9.0, 11.0, 11.5, 4.83, sides=16, label="crown_race")
    for i in range(12):
        a = i * 2 * pi / 12
        m.cylinder(ALLOY, 1, 8.78, 9.0, 11.0 + 4.4 * cos(a), 11.5 + 4.4 * sin(a), 0.14, sides=6, label="crown_bolt")

    front = [(7.4, 16.0), (8.2, 15.4), (13.8, 15.4), (14.6, 16.2), (14.6, 21.4), (13.6, 22.4), (8.4, 22.4), (7.4, 21.4)]
    rear_port = [(0.8, 3.0), (1.8, 1.8), (6.4, 1.8), (7.4, 2.8), (7.4, 8.8), (6.2, 9.8), (1.8, 9.8), (0.8, 8.8)]
    rear_starboard = [(22.0 - z, x) for z, x in reversed(rear_port)]
    _t2_foot(m, "forward_anchor", front, [(8.4, 17.0), (13.6, 17.0), (8.4, 20.8), (13.6, 20.8)], (11.0, 21.0), (16.0, 11.0), (18.6, 11.0))
    _t2_foot(m, "port_anchor", rear_port, [(1.75, 3.0), (1.75, 8.4), (6.2, 3.0), (6.2, 8.4)], (4.0, 6.8), (8.0, 7.0), (4.4, 4.2))
    _t2_foot(m, "starboard_anchor", rear_starboard, [(20.25, 3.0), (20.25, 8.4), (15.8, 3.0), (15.8, 8.4)], (19.6, 2.4), (8.0, 14.0), (4.4, 17.8))

    m.member("chassis")
    for side_x, out in ((7.0, -1.0), (16.0, 1.0)):
        for z in (6.0, 15.0):
            _splayed(m, PLATE, 1.82, 7.65, (side_x + out * 1.15, z, 0.58, 0.68), (side_x, z, 0.44, 0.56), "fortress_pilaster")
            _splayed(m, GRAPHITE, 2.2, 7.2, (side_x + out * 1.5, z, 0.17, 0.34), (side_x + out * 0.42, z, 0.14, 0.3), "fortress_reveal")
    for z in (8.6, 11.0, 13.4):
        _splayed(m, GRAPHITE, 1.82, 5.35, (17.8, z, 0.5, 0.36), (16.3, z, 0.34, 0.3), "prow_split_rib")
        _splayed(m, PLATE, 2.1, 5.05, (18.15, z, 0.16, 0.25), (16.58, z, 0.13, 0.22), "prow_rib_face")
    for lower_x, upper_x in ((5.2, 8.0), (17.8, 15.0)):
        for lower_z, upper_z in ((6.0, 8.0), (15.0, 13.0)):
            m.tube(STEEL, (lower_x, 2.05, lower_z), (upper_x, 6.8, upper_z), 0.14, 8)
    m.box(GRAPHITE, (6.72, 2.45, 6.75), (6.9, 6.4, 14.85), bevel=0.05, cut=0.25, axis=0, label="bastion_recess")
    m.box(GRAPHITE, (16.1, 2.45, 6.75), (16.26, 6.4, 14.85), bevel=0.05, cut=0.25, axis=0, label="bastion_recess")
    for i in range(7):
        z = 7.1 + i * 0.94
        m.box(SLATE, (16.2, 3.0 + (i % 2) * 0.28, z), (16.32, 5.85 - (i % 3) * 0.22, z + 0.16), bevel=0.025, label="inset_heat_relief")
    m.cylinder(STEEL, 1, 2.55, 6.45, 13.7, 16.29, 0.19, sides=10, label="exposed_elevation_shaft")
    m.cylinder(GRAPHITE, 1, 2.3, 2.8, 13.7, 16.29, 0.4, sides=10, bevel=0.035, label="shaft_socket")
    m.cylinder(GRAPHITE, 1, 6.15, 6.65, 13.7, 16.29, 0.4, sides=10, bevel=0.035, label="shaft_socket")
    m.cylinder(COPPER, 1, 4.2, 4.55, 13.7, 16.29, 0.27, sides=10, label="shaft_collar")
    m.box(GRAPHITE, (4.18, 3.15, 11.6), (4.33, 4.75, 13.2), bevel=0.035, cut=0.16, axis=0, label="service_glyph_recess")
    m.box(DISPLAY, (4.08, 3.42, 11.85), (4.2, 4.45, 12.05), bevel=0.02, label="service_glyph")
    m.box(DISPLAY, (4.08, 4.2, 12.0), (4.2, 4.4, 12.82), bevel=0.02, label="service_glyph")
    m.box(DISPLAY, (4.08, 3.65, 12.0), (4.2, 3.84, 12.58), bevel=0.02, label="service_glyph")
    m.box(ORANGE, (4.1, 3.4, 12.88), (4.21, 4.28, 13.06), bevel=0.02, label="service_tally")
    m.extrusion(IVORY, 0, 19.44, 19.56, [(2.05, 9.0), (3.05, 10.0), (2.05, 11.0)], bevel=0.025, label="prow_heraldry")
    m.extrusion(ORANGE, 0, 19.54, 19.64, [(2.22, 9.42), (2.78, 10.0), (2.22, 10.58)], bevel=0.02, label="prow_heraldry_inlay")
    m.box(IVORY, (19.5, 1.98, 9.5), (19.63, 2.14, 10.5), bevel=0.02, label="prow_heraldry_tier")

    m.member("rotor", "chassis", pads=4, faces=8, hold=16)
    m.cylinder(GRAPHITE, 1, 9.0, 9.4, 11.0, 11.5, 5.2, sides=16, bevel=0.07, label="rotating_crown")
    deck = [(3.0, 8.0), (5.0, 3.5), (9.0, 2.8), (15.0, 4.0), (19.0, 8.0), (19.0, 14.0), (15.0, 18.5), (8.0, 19.0), (3.0, 15.0)]
    m.extrusion(PLATE, 1, 9.18, 10.15, deck, bevel=0.16, label="crown_deck")
    m.extrusion(GRAPHITE, 1, 10.1, 10.24, _scaled(deck, 0.86), bevel=0.05, label="crown_deck_inset")
    _radial_bolts(m, 1, 10.15, 1, 11.0, 11.5, 4.75, 12, 0.13, pi / 12)
    body = [(6.0, 9.9), (17.0, 9.9), (18.0, 12.0), (15.0, 15.0), (9.0, 15.0), (6.0, 13.0)]
    m.extrusion(GRAPHITE, 2, 6.2, 15.8, body, bevel=0.18, label="head_spine")
    m.extrusion(IVORY, 2, 6.02, 6.26, _scaled(body, 0.88), bevel=0.08, label="spine_armour")
    m.extrusion(IVORY, 2, 15.74, 15.98, _scaled(body, 0.88), bevel=0.08, label="spine_armour")
    for z in (5.98, 16.02):
        for x, y in ((7.0, 11.0), (9.0, 13.8), (13.5, 13.8), (16.5, 11.3)):
            _bolt(m, 2, z, -1 if z < 10 else 1, x, y, 0.13)
    for i in range(7):
        z = 7.0 + i * 1.25
        m.box(STEEL, (7.0, 14.65, z), (10.0, 14.9, z + 0.3), bevel=0.045, label="spine_vent")
    m.tube(COPPER, (6.4, 11.0, 7.0), (12.0, 13.0, 7.0), 0.17)
    m.tube(COPPER, (6.4, 11.0, 15.0), (12.0, 13.0, 15.0), 0.17)
    _arrow(m, ORANGE, 10.24, 11.0, 17.0, 0.85)

    shoulder = [(4.0, 10.0), (13.8, 10.0), (16.0, 12.0), (14.0, 15.7), (10.0, 17.0), (5.0, 15.8)]
    for name, z0, z1, outer, sign in (
        ("port_bastion", 2.0, 8.0, 1.86, -1),
        ("starboard_bastion", 14.0, 20.0, 20.14, 1),
    ):
        m.member(name, "rotor", pads=4, faces=7, hold=14)
        m.extrusion(PLATE, 2, z0, z1, shoulder, bevel=0.2, label="angular_shoulder")
        if sign < 0:
            m.extrusion(IVORY, 2, 1.86, 2.1, _scaled(shoulder, 0.86), bevel=0.1, label="shoulder_heraldry")
            m.extrusion(GRAPHITE, 2, 7.86, 8.12, _scaled(shoulder, 0.8), bevel=0.08, label="inner_shoulder")
        else:
            m.extrusion(IVORY, 2, 19.9, 20.14, _scaled(shoulder, 0.86), bevel=0.1, label="shoulder_heraldry")
            m.extrusion(GRAPHITE, 2, 13.88, 14.14, _scaled(shoulder, 0.8), bevel=0.08, label="inner_shoulder")
        for x, y in ((5.4, 11.2), (7.4, 15.2), (10.0, 16.0), (13.8, 13.8), (14.5, 12.0), (10.8, 10.8)):
            _bolt(m, 2, outer, sign, x, y, 0.15)
        stripe_z = (1.78, 1.94) if sign < 0 else (20.06, 20.22)
        m.box(ORANGE, (6.4, 12.0, stripe_z[0]), (10.4, 12.42, stripe_z[1]), bevel=0.035, label="shoulder_stripe")
        m.box(GRAPHITE, (11.0, 12.0, stripe_z[0]), (13.0, 12.42, stripe_z[1]), bevel=0.035, label="shoulder_cut")
        if sign > 0:
            m.extrusion(ORANGE, 2, 20.1, 20.24, [(5.15, 10.81), (12.2, 13.7), (12.2, 14.25), (5.15, 11.36)], bevel=0.025, label="interlocked_tier_stripe")
            m.extrusion(GRAPHITE, 2, 20.2, 20.34, [(8.2, 12.7), (13.7, 10.98), (13.7, 11.53), (8.2, 13.25)], bevel=0.025, label="interlocked_tier_stripe")
            for i in range(5):
                x = 6.0 + i * 0.72
                m.box(SLATE, (x, 14.0 + i * 0.12, 20.08), (x + 0.18, 15.25 + i * 0.08, 20.22), bevel=0.02, label="shoulder_heat_relief")
            m.cylinder(STEEL, 2, 20.02, 20.34, 12.1, 14.1, 0.34, sides=10, bevel=0.025, label="shoulder_shaft")
            m.cylinder(COPPER, 2, 20.28, 20.44, 12.1, 14.1, 0.18, sides=10, label="shoulder_shaft_end")
        else:
            m.extrusion(PLATE, 2, 1.72, 1.88, [(5.5, 10.9), (9.4, 10.9), (8.4, 13.8)], bevel=0.025, label="asymmetric_heraldry")
            m.extrusion(ORANGE, 2, 1.62, 1.75, [(6.35, 11.35), (8.55, 11.35), (8.05, 12.85)], bevel=0.02, label="asymmetric_heraldry_inlay")
            m.cylinder(ALLOY, 2, 1.78, 1.94, 7.0, 11.2, 0.16, sides=8, label="heraldry_fastener")
        fin_z = 7.25 if sign < 0 else 14.46
        for x in (6.8, 8.7, 10.6, 12.5):
            m.box(GRAPHITE, (x, 14.65, fin_z), (x + 0.3, 17.55, fin_z + 0.29), bevel=0.045, label="shoulder_crest")
            m.box(COPPER, (x, 17.42, fin_z), (x + 0.3, 17.66, fin_z + 0.29), bevel=0.035, label="crest_cap")

    m.member("lance_cradle", "rotor", pads=4, faces=7, hold=14)
    m.box(GRAPHITE, (8.0, 10.0, 7.0), (17.0, 13.0, 15.0), bevel=0.16, cut=0.9, label="lance_cradle_base")
    m.box(IVORY, (10.0, 12.0, 8.0), (15.4, 16.0, 14.0), bevel=0.16, cut=0.8, label="lance_trunnion")
    m.cylinder(STEEL, 2, 6.45, 7.25, 12.4, 13.55, 2.55, sides=16, bevel=0.08, label="trunnion_bearing")
    m.cylinder(STEEL, 2, 14.75, 15.55, 12.4, 13.55, 2.55, sides=16, bevel=0.08, label="trunnion_bearing")
    _radial_bolts(m, 2, 6.46, -1, 12.4, 13.55, 2.05, 10, 0.13, pi / 10)
    _radial_bolts(m, 2, 15.54, 1, 12.4, 13.55, 2.05, 10, 0.13, 0.0)
    m.box(PLATE, (9.0, 11.0, 6.8), (15.8, 12.1, 7.08), bevel=0.07, cut=0.25, axis=2, label="cradle_armour")
    m.box(PLATE, (9.0, 11.0, 14.92), (15.8, 12.1, 15.2), bevel=0.07, cut=0.25, axis=2, label="cradle_armour")
    for z in (7.65, 14.35):
        m.tube(COPPER, (7.0, 12.7, z), (15.0, 13.3, z), 0.18)
        m.tube(ENERGY, (9.0, 13.15, z), (14.8, 13.15, z), 0.1)
    for x in (10.0, 12.0, 14.0):
        _bolt(m, 1, 16.0, 1, 8.8, x, 0.13)
        _bolt(m, 1, 16.0, 1, 13.2, x, 0.13)

    m.member("lance", "lance_cradle", pads=4, faces=8, hold=16)
    m.role = 4
    m.box(GRAPHITE, (12.0, 14.0, 9.0), (24.0, 17.0, 13.0), label="lance_core")
    m.box(ENERGY, (12.0, 16.96, 9.5), (24.0, 17.09, 12.5), bevel=0.025, label="luminous_lance")
    m.box(ENERGY, (12.0, 13.91, 9.5), (24.0, 14.04, 12.5), bevel=0.025, label="luminous_lance")
    m.box(ENERGY, (12.0, 14.5, 8.91), (24.0, 16.5, 9.04), bevel=0.025, label="luminous_lance")
    m.box(ENERGY, (12.0, 14.5, 12.96), (24.0, 16.5, 13.09), bevel=0.025, label="luminous_lance")
    m.barrel((12, 14, 9), (24, 17, 13))
    m.box(ENERGY, (23.93, 14.35, 9.4), (24.0, 16.65, 12.6), bevel=0.025, label="lance_emitter")
    m.role = 1
    for i, x in enumerate((12.55, 14.35, 16.15, 17.95, 19.75, 21.55)):
        _coil_station(m, x, x + 0.9, i)
    m.box(IVORY, (22.55, 17.0, 9.0), (24.0, 18.05, 13.0), bevel=0.09, cut=0.32, axis=0, label="emitter_prong")
    m.box(IVORY, (22.55, 12.95, 9.0), (24.0, 14.0, 13.0), bevel=0.09, cut=0.32, axis=0, label="emitter_prong")
    m.box(GRAPHITE, (22.55, 14.0, 7.95), (24.0, 17.0, 9.0), bevel=0.09, cut=0.3, axis=0, label="emitter_prong")
    m.box(GRAPHITE, (22.55, 14.0, 13.0), (24.0, 17.0, 14.05), bevel=0.09, cut=0.3, axis=0, label="emitter_prong")
    m.cylinder(COPPER, 0, 22.35, 22.68, 15.5, 11.0, 3.02, sides=12, bevel=0.04, label="emitter_lock")
    for x in (13.0, 15.0, 17.0, 19.0, 21.0):
        m.box(ORANGE, (x, 18.51, 10.62), (x + 0.34, 18.7, 11.38), bevel=0.025, label="coil_phase_mark")

    _radiator(m, "port_radiator", "port_bastion", False)
    _radiator(m, "starboard_radiator", "starboard_bastion", True)

    m.member("sensor_crown", "rotor", pads=3, faces=6, hold=9)
    pedestal = [(7.0, 14.4), (11.5, 14.4), (13.0, 17.8), (8.0, 18.2), (6.6, 16.5)]
    m.extrusion(GRAPHITE, 2, 8.0, 14.0, pedestal, bevel=0.14, label="crown_pedestal")
    m.box(IVORY, (7.5, 17.0, 7.5), (13.5, 19.5, 14.5), bevel=0.16, cut=0.9, label="sensor_citadel")
    crown = [(8.0, 18.8), (12.8, 18.8), (13.4, 19.6), (11.8, 20.8), (9.0, 21.0), (7.8, 20.0)]
    m.extrusion(PLATE, 2, 7.9, 9.6, crown, bevel=0.11, label="crown_fork")
    m.extrusion(PLATE, 2, 12.4, 14.1, crown, bevel=0.11, label="crown_fork")
    m.role = 5
    m.box(GRAPHITE, (12.9, 17.7, 8.0), (13.58, 19.2, 14.0), bevel=0.09, cut=0.4, axis=0, label="sensor_mask")
    for z in (8.75, 10.45, 12.15):
        m.box(DISPLAY, (13.48, 18.0, z), (13.76, 18.48, z + 0.92), bevel=0.04, cut=0.12, axis=0, label="sensor_slit")
    m.cylinder(OPTIC, 0, 13.5, 13.88, 18.92, 11.0, 0.58, sides=12, bevel=0.04, label="crown_eye")
    m.cylinder(DISPLAY, 0, 13.82, 13.94, 18.92, 11.0, 0.31, sides=12, label="crown_aperture")
    m.role = 1
    _radial_bolts(m, 0, 13.56, 1, 18.92, 11.0, 0.82, 8, 0.1, pi / 8)
    m.tube(COPPER, (8.4, 20.15, 8.4), (11.8, 20.45, 8.4), 0.12)
    m.tube(COPPER, (8.4, 20.15, 13.6), (11.8, 20.45, 13.6), 0.12)
    for z in (7.42, 14.42):
        for x in (8.2, 9.8, 11.4, 12.8):
            _bolt(m, 2, z, -1 if z < 10 else 1, x, 17.65, 0.11)

    m.member("capacitor_bank", "rotor", pads=3, faces=5, hold=8)
    m.box(GRAPHITE, (4.6, 10.4, 9.0), (7.2, 14.7, 13.0), bevel=0.12, cut=0.45, label="capacitor_frame")
    for y in (11.0, 12.45, 13.9):
        for z in (9.65, 12.35):
            m.cylinder(COPPER, 0, 4.25, 6.6, y, z, 0.43, sides=10, bevel=0.045, label="pulse_capacitor")
            m.cylinder(ALLOY, 0, 4.18, 4.48, y, z, 0.48, sides=10, label="capacitor_terminal")
    m.box(IVORY, (4.35, 10.65, 10.25), (4.62, 14.35, 11.75), bevel=0.06, cut=0.2, axis=0, label="capacitor_hatch")
    m.tube(ENERGY, (4.45, 10.8, 11.0), (4.45, 14.15, 11.0), 0.11)
    m.tube(COPPER, (6.6, 14.4, 9.4), (8.4, 14.4, 8.0), 0.14)
    m.tube(COPPER, (6.6, 14.4, 12.6), (8.4, 14.4, 14.0), 0.14)
    for y in (10.9, 14.1):
        for z in (9.25, 12.75):
            _bolt(m, 0, 4.36, -1, y, z, 0.12)
    return m


def build(kind):
    if kind == "TurretT1":
        return _t1(kind)
    if kind == "TurretT2":
        return _t2(kind)
    raise ValueError(f"Unknown turret kind: {kind}")
