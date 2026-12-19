from math import cos, pi, sin, sqrt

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


_TAU = 2.0 * pi


def _bolt(f, axis, surface, sign, x, y, radius=0.16):
    a = surface - sign * 0.05
    b = surface + sign * radius * 0.65
    f.cylinder(
        ALLOY,
        axis,
        min(a, b),
        max(a, b),
        x,
        y,
        radius,
        sides=6,
        label="captive bolt",
    )


def _ring_z(f, mat, cx, cy, z0, z1, inner, outer, count, phase=0.0):
    step = _TAU / count
    for i in range(count):
        a = phase + i * step + 0.006
        b = phase + (i + 1) * step - 0.006
        f.arc(mat, cx, cy, z0, z1, inner, outer, a, b, bevel=0.035)


def _ring_y(f, mat, cx, cz, y0, y1, inner, outer, count, phase=0.0):
    step = _TAU / count
    for i in range(count):
        a = phase + i * step + 0.006
        b = phase + (i + 1) * step - 0.006
        outline = [
            (cz + r * sin(t), cx + r * cos(t))
            for t, r in ((a, inner), (a, outer), (b, outer), (b, inner))
        ]
        f.extrusion(mat, 1, y0, y1, outline, 0.035, "segmented reactor winding")


def _loft_box(f, mat, bottom, top, y0, y1, label):
    x0, x1, z0, z1 = bottom
    a = [(x0, y0, z0), (x1, y0, z0), (x1, y0, z1), (x0, y0, z1)]
    x0, x1, z0, z1 = top
    b = [(x0, y1, z0), (x1, y1, z0), (x1, y1, z1), (x0, y1, z1)]
    f.add(mat, [a, b] + [[a[i - 1], a[i], b[i], b[i - 1]] for i in range(4)], label)


def _capacitor(f, x, z, y0, height, radius=1.0):
    f.cylinder(
        GRAPHITE,
        1,
        y0 - 0.2,
        y0 + 0.55,
        z,
        x,
        radius * 1.25,
        sides=12,
        bevel=0.1,
        label="capacitor socket",
    )
    f.cylinder(
        COPPER,
        1,
        y0 + 0.35,
        y0 + height,
        z,
        x,
        radius,
        sides=12,
        bevel=0.12,
        label="insulated capacitor vessel",
    )
    for y in (y0 + 0.8, y0 + height - 0.65):
        f.cylinder(
            IVORY,
            1,
            y,
            y + 0.45,
            z,
            x,
            radius * 1.1,
            sides=12,
            bevel=0.06,
            label="ceramic capacitor collar",
        )
    f.cylinder(
        ENERGY,
        1,
        y0 + height - 0.15,
        y0 + height + 0.3,
        z,
        x,
        radius * 0.72,
        sides=10,
        bevel=0.05,
        label="capacitor charge telltale",
    )


def _end_pod(m, name, x0, x1, z0, z1, core_side):
    m.member(name, parent=m.base, pads=4, faces=8)
    cx = (x0 + x1) * 0.5
    cz = (z0 + z1) * 0.5
    m.box(
        GRAPHITE,
        (x0, 4.0, z0),
        (x1, 9.0, z1),
        bevel=0.22,
        cut=0.8,
        label="armoured transformer pod",
    )
    m.box(
        IVORY,
        (x0 + 0.8, 8.7, z0 + 0.8),
        (x1 - 0.8, 9.8, z1 - 0.8),
        bevel=0.16,
        cut=0.6,
        label="ceramic transformer crown",
    )
    for sign in (-1.0, 1.0):
        z = cz + sign * (z1 - z0) * 0.5
        m.box(
            CORE,
            (x0 + 1.6, 5.8, z - 0.18),
            (x1 - 1.6, 8.2, z + 0.18),
            bevel=0.04,
            label="recessed amber power cell",
        )
        for x in (x0 + 1.0, x1 - 1.0):
            m.box(
                STEEL,
                (x - 0.25, 4.5, z - 0.3),
                (x + 0.25, 8.8, z + 0.3),
                bevel=0.05,
                label="pod edge rib",
            )
    for x in (cx - 2.25, cx + 2.25):
        _capacitor(m, x, cz, 9.5, 3.4, radius=1.05)
    outer_x = x0 if x0 < core_side else x1
    sign = -1.0 if x0 < core_side else 1.0
    m.box(
        GLASS,
        (outer_x - 0.18, 6.2, cz - 2.2),
        (outer_x + 0.18, 8.2, cz + 2.2),
        bevel=0.06,
        cut=0.35,
        axis=0,
        label="recessed pod telemetry glass",
    )
    m.box(
        DISPLAY,
        (outer_x + sign * 0.16 - 0.06, 6.7, cz - 1.5),
        (outer_x + sign * 0.16 + 0.06, 7.1, cz + 1.5),
        bevel=0.025,
        axis=0,
        label="pod status display",
    )
    for z in (cz - 2.8, cz + 2.8):
        _bolt(m, 0, outer_x, sign, 5.1, z, radius=0.18)
        _bolt(m, 0, outer_x, sign, 8.5, z, radius=0.18)


def _base_buswork(m, x0, x1, z_values, y):
    for z in z_values:
        m.tube(COPPER, (x0, y, z), (x1, y, z), 0.32, sides=10)
        m.tube(ENERGY, (x0, y + 0.42, z), (x1, y + 0.42, z), 0.16, sides=8)
        count = int((x1 - x0) // 8)
        for i in range(count + 1):
            x = x0 + (x1 - x0) * i / max(1, count)
            m.box(
                GRAPHITE,
                (x - 0.45, y - 0.9, z - 0.62),
                (x + 0.45, y + 0.2, z + 0.62),
                bevel=0.06,
                label="busbar insulating clamp",
            )
            m.box(
                RUBBER,
                (x - 0.3, y - 1.15, z - 0.48),
                (x + 0.3, y - 0.65, z + 0.48),
                bevel=0.04,
                label="elastomer vibration isolator",
            )


def _low_radiator(m, name, x0, x1, z, y0=4.0, fins=7):
    m.member(name, parent=m.base, pads=2, faces=6)
    m.box(
        GRAPHITE,
        (x0 - 0.8, y0, z - 1.3),
        (x1 + 0.8, y0 + 1.0, z + 1.3),
        bevel=0.12,
        cut=0.35,
        label="radiator manifold bed",
    )
    for i in range(fins):
        x = x0 + (x1 - x0) * i / max(1, fins - 1)
        m.box(
            ALLOY if i % 3 else IVORY,
            (x - 0.16, y0 + 0.8, z - 2.4),
            (x + 0.16, y0 + 5.4, z + 2.4),
            bevel=0.035,
            cut=0.3,
            axis=0,
            label="condenser cooling fin",
        )
    m.tube(COPPER, (x0, y0 + 4.6, z), (x1, y0 + 4.6, z), 0.3, sides=8)
    m.box(
        ORANGE,
        (x0 - 0.4, y0 + 0.35, z - 1.5),
        (x0 + 1.2, y0 + 1.25, z + 1.5),
        bevel=0.04,
        label="radiator hazard tab",
    )


def _power_plant_t1():
    m = Model(
        "PowerPlantT1",
        size=(64, 36, 16),
        mm=250,
        core=(6, 5, 6, 4),
        split=0,
        base="foundation",
        release=True,
    )
    m.fuel = None
    m.box(
        GRAPHITE,
        (1.0, 0.0, 1.0),
        (63.0, 2.0, 15.0),
        bevel=0.28,
        cut=0.9,
        axis=0,
        label="bevelled foundation plinth",
    )
    m.box(
        STEEL,
        (3.0, 1.8, 2.0),
        (61.0, 4.0, 14.0),
        bevel=0.18,
        cut=0.7,
        axis=0,
        label="raised steel equipment deck",
    )
    for z0, z1 in ((2.0, 4.0), (12.0, 14.0)):
        m.box(
            GRAPHITE,
            (5.0, 3.0, z0),
            (59.0, 5.0, z1),
            bevel=0.12,
            label="longitudinal armoured sill",
        )
        for x in (8, 16, 24, 40, 48, 56):
            m.box(
                IVORY,
                (float(x), 4.75, z0 + 0.15),
                (float(x + 2), 5.2, z1 - 0.15),
                bevel=0.05,
                label="sill ceramic identifier",
            )
    for x in range(6, 60, 6):
        m.box(
            SLATE if x % 12 else STEEL,
            (float(x), 3.65, 3.4),
            (float(x) + 0.55, 4.35, 12.6),
            bevel=0.05,
            label="transverse deck rib",
        )
    _base_buswork(m, 4.0, 60.0, (3.0, 13.0), 5.35)

    _end_pod(m, "transformer_left", 4.0, 13.0, 4.0, 12.0, 32.0)
    _end_pod(m, "transformer_right", 51.0, 60.0, 4.0, 12.0, 32.0)

    m.member("reactor_mast", parent=m.base, pads=8, faces=8)
    m.role = 3
    m.box(
        GRAPHITE,
        (27.0, 3.0, 4.0),
        (37.0, 11.0, 12.0),
        bevel=0.24,
        cut=0.9,
        label="central engine plinth",
    )
    _ring_z(m, GRAPHITE, 32.0, 20.0, 6.0, 10.0, 4.7, 15.0, 24)
    m.cylinder(
        GRAPHITE,
        2,
        5.6,
        10.4,
        32.0,
        20.0,
        4.9,
        sides=16,
        bevel=0.16,
        label="solid dynamo hub",
    )
    for i in range(8):
        a = i * _TAU / 8.0
        m.tube(
            STEEL,
            (32.0 + 3.4 * cos(a), 20.0 + 3.4 * sin(a), 8.0),
            (32.0 + 10.8 * cos(a), 20.0 + 10.8 * sin(a), 8.0),
            0.65,
            sides=8,
        )
    m.box(
        STEEL,
        (31.0, 8.0, 5.0),
        (33.0, 32.0, 11.0),
        bevel=0.12,
        label="vertical dynamo spine",
    )
    m.role = 1

    m.member("reactor_coils", parent="reactor_mast", pads=6, faces=8)
    _ring_z(m, CORE, 32.0, 20.0, 5.65, 10.35, 10.0, 11.55, 24)
    _ring_z(m, COPPER, 32.0, 20.0, 5.45, 10.55, 11.65, 13.0, 24)
    for i in range(24):
        a = i * _TAU / 24.0 + 0.006
        b = (i + 1) * _TAU / 24.0 - 0.006
        mat = PLATE if i % 6 in (0, 1) else STEEL
        m.arc(mat, 32.0, 20.0, 5.7, 10.3, 13.1, 15.0, a, b, bevel=0.05)
        if i % 2 == 0:
            for z, sign in ((5.45, -1.0), (10.55, 1.0)):
                m.arc(
                    IVORY,
                    32.0,
                    20.0,
                    z - 0.18,
                    z + 0.18,
                    11.7,
                    13.1,
                    a,
                    b,
                    bevel=0.035,
                )
                _bolt(
                    m,
                    2,
                    z + sign * 0.18,
                    sign,
                    32.0 + 14.0 * cos((a + b) * 0.5),
                    20.0 + 14.0 * sin((a + b) * 0.5),
                )
    m.cylinder(
        OPTIC,
        2,
        5.25,
        5.75,
        32.0,
        20.0,
        2.6,
        sides=16,
        bevel=0.08,
        label="front dynamo inspection lens",
    )
    m.cylinder(
        DISPLAY,
        2,
        10.25,
        10.75,
        32.0,
        20.0,
        1.7,
        sides=12,
        bevel=0.06,
        label="rear dynamo status lens",
    )
    m.cylinder(
        COPPER,
        2,
        5.1,
        10.9,
        32.0,
        20.0,
        3.5,
        sides=16,
        bevel=0.12,
        label="dynamo hub retaining collar",
    )
    m.cylinder(
        OPTIC,
        2,
        4.95,
        5.2,
        32.0,
        20.0,
        1.55,
        sides=12,
        label="hub phase optic",
    )

    m.member("reactor_cooling", parent="reactor_mast", pads=4, faces=8)
    for i in range(10):
        y = 10.5 + i * 2.15
        dy = y - 20.0
        half = sqrt(max(1.0, 13.8 * 13.8 - dy * dy)) - 1.2
        for z0, z1 in ((3.0, 5.85), (10.15, 13.0)):
            m.box(
                STEEL if i % 3 == 0 else GRAPHITE,
                (32.0 - half, y, z0),
                (32.0 + half, y + 0.3, z1),
                bevel=0.035,
                cut=0.25,
                axis=0,
                label="curved reactor cooling lamella",
            )
    for x in (24.0, 40.0):
        for z in (4.6, 11.4):
            m.tube(COPPER, (x, 10.0, z), (x, 30.0, z), 0.34, sides=10)
            for y in (11.0, 29.0):
                m.cylinder(
                    IVORY,
                    1,
                    y - 0.3,
                    y + 0.3,
                    z,
                    x,
                    0.58,
                    sides=10,
                    label="coolant pipe insulating collar",
                )
    _low_radiator(m, "condenser_left", 15.0, 23.0, 2.6, fins=6)
    _low_radiator(m, "condenser_right", 41.0, 49.0, 13.4, fins=6)

    m.member(m.base)
    m.role = 1
    return m


def _t2_brace(m, name, side, z0):
    m.member(name, parent=m.base, pads=6, faces=8)

    def center(y):
        return 40.0 + side * (29.0 - (y - 5.0) * 20.0 / 37.0)

    z1 = z0 + 3.0
    _loft_box(
        m,
        GRAPHITE,
        (center(5.0) - 2.5, center(5.0) + 2.5, z0, z1),
        (center(42.0) - 2.5, center(42.0) + 2.5, z0, z1),
        5.0,
        42.0,
        "inclined reactor buttress",
    )
    near = z0 < 20.0
    face0, face1 = (z0 - 0.18, z0 + 0.16) if near else (z1 - 0.16, z1 + 0.18)
    _loft_box(
        m,
        IVORY,
        (center(7.0) - 1.55, center(7.0) + 1.55, face0, face1),
        (center(40.0) - 1.55, center(40.0) + 1.55, face0, face1),
        7.0,
        40.0,
        "buttress ceramic face",
    )
    energy0, energy1 = (face0 - 0.12, face0 + 0.05) if near else (face1 - 0.05, face1 + 0.12)
    _loft_box(
        m,
        ENERGY,
        (center(9.0) - 0.32, center(9.0) + 0.32, energy0, energy1),
        (center(38.0) - 0.32, center(38.0) + 0.32, energy0, energy1),
        9.0,
        38.0,
        "buttress superconducting flute",
    )
    for ya, yb in ((17.0, 21.0), (34.0, 38.0)):
        _loft_box(
            m,
            STEEL,
            (center(ya) - 2.7, center(ya) + 2.7, z0 - 0.2, z1 + 0.2),
            (center(yb) - 2.7, center(yb) + 2.7, z0 - 0.2, z1 + 0.2),
            ya,
            yb,
            "buttress structural collar",
        )
    for y in (10.0, 15.0, 25.0, 30.0, 39.0):
        surface = face0 if near else face1
        _bolt(m, 2, surface, -1.0 if near else 1.0, center(y) - 1.1, y)
        _bolt(m, 2, surface, -1.0 if near else 1.0, center(y) + 1.1, y)
    m.box(
        GRAPHITE,
        (center(5.0) - 3.4, 3.8, z0 - 0.6),
        (center(5.0) + 3.4, 5.6, z1 + 0.6),
        bevel=0.14,
        cut=0.45,
        label="buttress foundation shoe",
    )


def _t2_ring(m, name, y):
    m.member(name, parent="reactor_mast", pads=8, faces=12)
    _ring_y(m, GRAPHITE, 40.0, 20.0, y, y + 0.85, 10.0, 15.0, 24)
    _ring_y(m, COPPER, 40.0, 20.0, y + 0.65, y + 2.65, 11.4, 13.6, 24)
    _ring_y(m, CORE, 40.0, 20.0, y + 2.3, y + 3.0, 10.0, 11.4, 24)
    for i in range(24):
        a = i * _TAU / 24.0 + 0.006
        b = (i + 1) * _TAU / 24.0 - 0.006
        mat = PLATE if i % 6 in (0, 1) else IVORY
        outline = [
            (20.0 + r * sin(t), 40.0 + r * cos(t))
            for t, r in ((a, 14.0), (a, 15.0), (b, 15.0), (b, 14.0))
        ]
        m.extrusion(mat, 1, y + 0.35, y + 2.75, outline, 0.04, "outer reactor armour sector")
        if i % 2 == 0:
            angle = (a + b) * 0.5
            x = 40.0 + 12.5 * cos(angle)
            z = 20.0 + 12.5 * sin(angle)
            m.cylinder(
                ALLOY,
                1,
                y + 2.92,
                y + 3.12,
                z,
                x,
                0.18,
                sides=6,
                label="ring winding lock bolt",
            )
    m.box(
        STEEL,
        (39.0, y + 0.25, 8.0),
        (42.0, y + 2.4, 33.0),
        bevel=0.1,
        label="north south reactor spoke",
    )
    m.box(
        STEEL,
        (28.0, y + 0.25, 19.0),
        (53.0, y + 2.4, 22.0),
        bevel=0.1,
        label="east west reactor spoke",
    )
    m.box(
        ENERGY,
        (39.65, y + 2.35, 8.8),
        (40.35, y + 2.65, 31.2),
        bevel=0.04,
        label="spoke power conductor",
    )
    m.box(
        COPPER,
        (29.0, y + 2.35, 19.65),
        (51.0, y + 2.65, 20.35),
        bevel=0.04,
        label="spoke copper busbar",
    )


def _power_plant_t2():
    m = Model(
        "PowerPlantT2",
        size=(80, 60, 40),
        mm=300,
        core=(7, 5, 17, 4),
        split=0,
        base="foundation",
        release=True,
    )
    m.fuel = None
    m.box(
        GRAPHITE,
        (1.0, 0.0, 2.0),
        (79.0, 2.0, 38.0),
        bevel=0.3,
        cut=1.2,
        axis=0,
        label="reactor foundation plinth",
    )
    m.box(
        STEEL,
        (3.0, 1.8, 4.0),
        (77.0, 4.0, 36.0),
        bevel=0.2,
        cut=1.0,
        axis=0,
        label="braced platform deck",
    )
    for z0, z1 in ((5.0, 8.0), (32.0, 35.0)):
        m.box(
            GRAPHITE,
            (5.0, 4.0, z0),
            (75.0, 6.0, z1),
            bevel=0.15,
            label="platform armoured sill",
        )
        for x in (8, 16, 24, 56, 64, 72):
            m.box(
                IVORY,
                (float(x), 5.75, z0 + 0.2),
                (float(x + 2), 6.2, z1 - 0.2),
                bevel=0.05,
                label="platform ceramic marker",
            )
    for x in range(7, 77, 7):
        m.box(
            SLATE if x % 14 else STEEL,
            (float(x), 3.65, 8.0),
            (float(x) + 0.6, 4.35, 32.0),
            bevel=0.06,
            label="platform transverse rib",
        )
    _base_buswork(m, 5.0, 75.0, (6.5, 33.5), 6.3)

    _end_pod(m, "condenser_left", 5.0, 15.0, 15.0, 25.0, 40.0)
    _end_pod(m, "condenser_right", 65.0, 75.0, 15.0, 25.0, 40.0)

    m.member("reactor_mast", parent=m.base, pads=10, faces=12)
    m.role = 3
    m.box(
        GRAPHITE,
        (35.0, 3.0, 15.0),
        (45.0, 12.0, 25.0),
        bevel=0.24,
        cut=0.9,
        label="central reactor engine",
    )
    m.box(
        GRAPHITE,
        (37.0, 10.0, 17.0),
        (43.0, 57.0, 23.0),
        bevel=0.16,
        cut=0.55,
        label="continuous reactor mast",
    )
    for x in (37.0, 42.0):
        for z in (17.0, 22.0):
            m.box(
                CORE,
                (x, 11.0, z),
                (x + 1.0, 56.0, z + 1.0),
                bevel=0.05,
                label="mast induction conductor",
            )
    m.role = 1
    for y in (13.0, 18.0, 28.0, 33.0, 47.0, 52.0):
        m.box(
            COPPER,
            (36.55, y, 16.55),
            (43.45, y + 0.7, 23.45),
            bevel=0.1,
            cut=0.45,
            label="mast pinch coil collar",
        )
    for sign in (-1.0, 1.0):
        z = 20.0 + sign * 3.2
        m.box(
            ENERGY,
            (39.25, 13.0, z - 0.18),
            (40.75, 55.0, z + 0.18),
            bevel=0.04,
            label="mast exposed plasma flute",
        )
    m.box(
        IVORY,
        (37.0, 57.0, 18.0),
        (43.0, 59.0, 22.0),
        bevel=0.18,
        cut=0.55,
        label="reactor crown cap",
    )
    m.box(
        OPTIC,
        (38.5, 58.8, 18.8),
        (41.5, 59.25, 21.2),
        bevel=0.08,
        cut=0.35,
        label="reactor crown optic",
    )

    _t2_ring(m, "lower_horizontal_reactor", 22.0)
    _t2_ring(m, "upper_horizontal_reactor", 41.0)
    for side in (-1.0, 1.0):
        _t2_brace(m, f"brace_{'left' if side < 0 else 'right'}_near", side, 8.0)
        _t2_brace(m, f"brace_{'left' if side < 0 else 'right'}_far", side, 29.0)

    _low_radiator(m, "radiator_left_near", 18.0, 28.0, 10.0, fins=7)
    _low_radiator(m, "radiator_right_far", 52.0, 62.0, 30.0, fins=7)
    for x, z in ((20.0, 28.0), (60.0, 12.0)):
        m.member(f"capacitor_bank_{int(x)}", parent=m.base, pads=2, faces=8)
        m.box(
            GRAPHITE,
            (x - 4.0, 3.8, z - 3.0),
            (x + 4.0, 4.8, z + 3.0),
            bevel=0.12,
            cut=0.45,
            label="auxiliary capacitor tray",
        )
        for dx in (-2.0, 2.0):
            _capacitor(m, x + dx, z, 4.6, 4.2, radius=0.9)

    m.member(m.base)
    m.role = 1
    return m


def build(kind):
    if kind == "PowerPlantT1":
        return _power_plant_t1()
    if kind == "PowerPlantT2":
        return _power_plant_t2()
    raise ValueError(f"unknown power plant kind: {kind}")
