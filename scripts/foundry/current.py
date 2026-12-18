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


_TAU = 2.0 * pi


def _bolt(f, axis, surface, sign, x, y, radius=0.16, mat=ALLOY):
    a = surface - sign * 0.05
    b = surface + sign * radius * 0.65
    f.cylinder(
        mat,
        axis,
        min(a, b),
        max(a, b),
        x,
        y,
        radius,
        sides=6,
        label="locking bolt",
    )


def _ring_z(f, mat, cx, cy, z0, z1, inner, outer, count, phase=0.0):
    step = _TAU / count
    for i in range(count):
        a = phase + i * step - 0.007
        b = phase + (i + 1) * step + 0.007
        f.arc(mat, cx, cy, z0, z1, inner, outer, a, b)


def _scale_outline(outline, scale):
    cx = sum(p[0] for p in outline) / len(outline)
    cy = sum(p[1] for p in outline) / len(outline)
    return [(cx + (x - cx) * scale, cy + (y - cy) * scale) for x, y in outline]


def _tilted_sector(f, mat, center, inner, outer, a, b, depth, tilt):
    u = (cos(tilt), sin(tilt), 0.0)
    v = (0.0, 0.0, 1.0)
    w = (sin(tilt), -cos(tilt), 0.0)

    def point(radius, angle, side):
        radial = radius * (cos(angle) * 0.0 + 1.0)
        return tuple(
            center[k]
            + radial * (cos(angle) * u[k] + sin(angle) * v[k])
            + side * depth * 0.5 * w[k]
            for k in range(3)
        )

    low = [
        point(inner, a, -1.0),
        point(outer, a, -1.0),
        point(outer, b, -1.0),
        point(inner, b, -1.0),
    ]
    high = [
        point(inner, a, 1.0),
        point(outer, a, 1.0),
        point(outer, b, 1.0),
        point(inner, b, 1.0),
    ]
    faces = [low, high]
    for i in range(4):
        faces.append([low[i - 1], low[i], high[i], high[i - 1]])
    f.add(mat, faces, "gimballed field sector")


def _tilted_ring(
    f,
    mat,
    center,
    inner,
    outer,
    depth,
    count,
    tilt,
    phase=0.0,
):
    step = _TAU / count
    for i in range(count):
        _tilted_sector(
            f,
            mat,
            center,
            inner,
            outer,
            phase + i * step - 0.008,
            phase + (i + 1) * step + 0.008,
            depth,
            tilt,
        )


def _coil_point(center, radius, angle, tilt):
    return (
        center[0] + radius * cos(angle) * cos(tilt),
        center[1] + radius * cos(angle) * sin(tilt),
        center[2] + radius * sin(angle),
    )


def _capacitor(f, x, z, y0, height):
    f.cylinder(
        GRAPHITE,
        1,
        y0 - 0.2,
        y0 + 0.55,
        z,
        x,
        1.02,
        sides=10,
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
        0.8,
        sides=12,
        bevel=0.14,
        label="capacitor vessel",
    )
    f.cylinder(
        ENERGY,
        1,
        y0 + height - 0.25,
        y0 + height + 0.35,
        z,
        x,
        0.65,
        sides=10,
        bevel=0.08,
        label="charge indicator",
    )


def _gantry(f, x0, x1, z, y, support_z):
    f.box(
        GRAPHITE,
        (x0, y - 0.45, z - 0.45),
        (x1, y, z + 0.45),
        bevel=0.08,
        label="gantry spine",
    )
    for i in range(8):
        x = x0 + 1.0 + (x1 - x0 - 2.0) * i / 7.0
        f.box(
            STEEL if i % 3 else IVORY,
            (x - 0.85, y - 0.08, z - 0.7),
            (x + 0.85, y + 0.25, z + 0.7),
            bevel=0.05,
            cut=0.18,
            label="open walkway tread",
        )
    for i in range(4):
        x = x0 + (x1 - x0) * i / 3.0
        f.tube(
            STEEL,
            (x, y - 2.8, support_z),
            (x, y - 0.2, z),
            0.28,
            sides=8,
        )
    f.tube(ALLOY, (x0, y + 2.0, z), (x1, y + 2.0, z), 0.16, sides=8)
    for i in range(5):
        x = x0 + (x1 - x0) * i / 4.0
        f.tube(GRAPHITE, (x, y - 0.1, z), (x, y + 2.0, z), 0.15, sides=8)


def _ladder(f, x, z, y0, y1, width=2.2, rungs=12):
    f.box(
        GRAPHITE,
        (x - width * 0.5 - 0.4, y0 - 0.15, z - 0.35),
        (x + width * 0.5 + 0.4, y0 + 0.35, z + 0.35),
        bevel=0.06,
        label="ladder mounting shoe",
    )
    for side in (-1.0, 1.0):
        xx = x + side * width * 0.5
        f.tube(ALLOY, (xx, y0, z), (xx, y1, z), 0.14, sides=8)
    for i in range(rungs):
        y = y0 + 0.8 + (y1 - y0 - 1.6) * i / max(1, rungs - 1)
        f.tube(
            STEEL,
            (x - width * 0.5, y, z),
            (x + width * 0.5, y, z),
            0.12,
            sides=8,
        )


def _t1_flywheel(m, tag, cx):
    m.member(f"flywheel_{tag}", parent=m.base, pads=4, faces=8)
    cy = 25.0
    m.role = 3
    _ring_z(m, GRAPHITE, cx, cy, 4.8, 13.2, 8.8, 13.0, 18)
    _ring_z(m, ENERGY, cx, cy, 5.4, 12.6, 8.15, 9.05, 18, phase=0.04)
    m.cylinder(
        COPPER,
        2,
        3.8,
        14.2,
        cx,
        cy,
        3.2,
        sides=14,
        bevel=0.25,
        label="flywheel rotor hub",
    )
    for i in range(8):
        a = _TAU * i / 8.0
        m.tube(
            COPPER,
            (cx + 2.4 * cos(a), cy + 2.4 * sin(a), 9.0),
            (cx + 9.4 * cos(a), cy + 9.4 * sin(a), 9.0),
            0.62,
            sides=8,
        )
    m.tube(COPPER, (cx - 2.0, 4.3, 4.4), (cx - 5.0, 14.0, 4.4), 0.72, sides=10)
    m.tube(COPPER, (cx + 2.0, 4.3, 13.6), (cx + 5.0, 14.0, 13.6), 0.72, sides=10)

    m.role = 1
    _ring_z(m, PLATE, cx, cy, 4.2, 5.2, 11.9, 13.4, 9, phase=0.03)
    _ring_z(m, PLATE, cx, cy, 12.8, 13.8, 11.9, 13.4, 9, phase=0.03)
    for i in range(3):
        a = i * _TAU / 3.0 + 0.12
        b = a + 0.48
        m.arc(IVORY, cx, cy, 3.9, 4.5, 12.0, 13.6, a, b)
        m.arc(IVORY, cx, cy, 13.5, 14.1, 12.0, 13.6, a, b)
    for surface, sign in ((4.2, -1.0), (13.8, 1.0)):
        for i in range(8):
            a = _TAU * (i + 0.35) / 8.0
            _bolt(
                m,
                2,
                surface,
                sign,
                cx + 12.35 * cos(a),
                cy + 12.35 * sin(a),
            )
    m.cylinder(
        GRAPHITE,
        2,
        3.4,
        4.9,
        cx,
        cy,
        4.0,
        sides=12,
        bevel=0.18,
        label="hub armor collar",
    )
    m.cylinder(
        GRAPHITE,
        2,
        13.1,
        14.6,
        cx,
        cy,
        4.0,
        sides=12,
        bevel=0.18,
        label="hub armor collar",
    )
    m.cylinder(DISPLAY, 2, 3.2, 3.6, cx, cy, 1.5, sides=10, label="rotor telltale")
    m.cylinder(DISPLAY, 2, 14.4, 14.8, cx, cy, 1.5, sides=10, label="rotor telltale")

    for z in (4.0, 12.0):
        fbox = (cx - 4.0, 3.9, z)
        m.box(
            GRAPHITE,
            fbox,
            (cx + 4.0, 5.3, z + 2.0),
            bevel=0.18,
            cut=0.5,
            label="flywheel bearing foot",
        )
        m.box(
            IVORY,
            (cx - 3.5, 3.7, z + 0.2),
            (cx + 3.5, 4.2, z + 1.8),
            bevel=0.1,
            label="bearing foot cap",
        )
    for z in (5.0, 13.0):
        for side in (-1.0, 1.0):
            m.tube(
                STEEL,
                (cx + side * 3.0, 5.0, z),
                (cx + side * 8.0, 15.0, z),
                1.0,
                sides=10,
            )

    blade = [
        (cx - 4.5, 34.5),
        (cx + 4.5, 34.5),
        (cx + 1.6, 43.5),
        (cx - 1.4, 44.0),
    ]
    m.extrusion(GRAPHITE, 2, 7.4, 10.6, blade, bevel=0.22, label="crest blade")
    m.extrusion(
        PLATE,
        2,
        7.0,
        7.6,
        _scale_outline(blade, 0.76),
        bevel=0.12,
        label="crest enamel",
    )
    m.tube(ENERGY, (cx, 37.0, 6.9), (cx, 42.5, 6.9), 0.18, sides=8)
    m.role = 1


def _t1_cooler(m, tag, parent, cx, zpos):
    m.member(f"cooler_{tag}", parent=parent, pads=2, faces=6)
    m.role = 3
    m.cylinder(
        COPPER,
        1,
        13.0,
        35.0,
        zpos,
        cx + 10.8,
        0.65,
        sides=10,
        bevel=0.12,
        label="coolant manifold",
    )
    for i in range(8):
        y = 14.0 + i * 2.55
        m.box(
            PLATE if i % 3 == 0 else GRAPHITE,
            (cx + 7.2, y, zpos - 0.42),
            (cx + 13.4, y + 0.32, zpos + 0.42),
            bevel=0.05,
            cut=0.25,
            label="cooling lamella",
        )
        m.cylinder(
            ENERGY,
            1,
            y - 0.04,
            y + 0.36,
            zpos,
            cx + 12.9,
            0.22,
            sides=8,
            label="lamella charge tip",
        )
    start_z = 4.6 if zpos < 9.0 else 13.4
    for y in (18.0, 32.0):
        m.box(
            GRAPHITE,
            (cx + 7.8, y - 0.7, start_z - 0.6),
            (cx + 9.2, y + 0.7, start_z + 0.6),
            bevel=0.08,
            label="cooler bolted saddle",
        )
        m.tube(
            COPPER,
            (cx + 8.5, y, start_z),
            (cx + 10.8, y, zpos),
            0.5,
            sides=8,
        )
    m.role = 1


def _t1_capacitor_bank(m, tag, cx):
    m.member(f"switchgear_{tag}", parent=m.base, pads=4, faces=6)
    m.role = 3
    m.box(
        GRAPHITE,
        (cx - 5.0, 4.2, 4.8),
        (cx + 5.0, 4.9, 13.2),
        bevel=0.15,
        cut=0.6,
        label="sunken switchgear tray",
    )
    for dx in (-3.0, 0.0, 3.0):
        for z in (6.8, 11.2):
            _capacitor(m, cx + dx, z, 4.7, 4.2)
    for z in (6.8, 11.2):
        m.tube(
            ENERGY,
            (cx - 3.6, 8.95, z),
            (cx + 3.6, 8.95, z),
            0.2,
            sides=8,
        )
    m.role = 1
    for dx in (-4.2, 4.2):
        for z in (5.6, 12.4):
            _bolt(m, 1, 4.9, 1.0, z, cx + dx, radius=0.18)
    m.role = 1


def _power_plant_t1():
    m = Model(
        "PowerPlantT1",
        size=(78, 45, 18),
        mm=200,
        core=(34, 5, 6, 6),
        split=0,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    for z0, z1, s0, s1 in ((1.2, 3.6, 0.8, 1.4), (14.4, 16.8, 16.6, 17.2)):
        m.box(
            GRAPHITE,
            (1.0, 1.0, z0),
            (77.0, 3.6, z1),
            bevel=0.25,
            cut=0.8,
            axis=0,
            label="longitudinal chassis rail",
        )
        m.box(
            PLATE,
            (2.0, 2.0, s0),
            (76.0, 3.4, s1),
            bevel=0.12,
            label="lower sill armor",
        )
    m.role = 3
    m.box(
        GRAPHITE,
        (2.0, 2.4, 7.6),
        (76.0, 4.6, 10.4),
        bevel=0.25,
        cut=0.6,
        axis=0,
        label="skeletal power rail",
    )
    m.role = 1

    for cx in (15.0, 39.0, 63.0):
        m.box(
            GRAPHITE,
            (cx - 10.0, 2.8, 3.2),
            (cx + 10.0, 4.4, 14.8),
            bevel=0.2,
            cut=1.0,
            label="generator cross deck",
        )
    for x in range(7, 75, 7):
        m.box(
            STEEL,
            (float(x), 3.2, 3.4),
            (float(x) + 0.6, 4.8, 14.6),
            bevel=0.08,
            label="chassis rib",
        )

    m.box(GRAPHITE, (32.0, 4.4, 4.0), (42.0, 5.2, 14.0), bevel=0.15, label="core sump")
    m.box(IVORY, (32.0, 11.0, 4.0), (42.0, 12.0, 14.0), bevel=0.2, cut=0.8, label="core roof")
    m.box(PLATE, (32.0, 4.8, 4.0), (34.0, 11.2, 14.0), bevel=0.18, cut=0.6, label="core side armor")
    m.box(PLATE, (40.0, 4.8, 4.0), (42.0, 11.2, 14.0), bevel=0.18, cut=0.6, label="core side armor")
    m.box(GRAPHITE, (34.0, 4.8, 4.0), (40.0, 11.2, 6.0), bevel=0.15, label="core bulkhead")
    m.box(GRAPHITE, (34.0, 4.8, 12.0), (40.0, 11.2, 14.0), bevel=0.15, label="core bulkhead")
    m.box(IVORY, (31.7, 6.0, 5.0), (32.3, 10.0, 13.0), bevel=0.12, cut=0.6, axis=0, label="core access shield")
    m.box(IVORY, (41.7, 6.0, 5.0), (42.3, 10.0, 13.0), bevel=0.12, cut=0.6, axis=0, label="core access shield")
    for x, sign in ((31.7, -1.0), (42.3, 1.0)):
        for y in (6.4, 8.0, 9.6):
            for z in (5.5, 12.5):
                _bolt(m, 0, x, sign, y, z, radius=0.17)

    m.role = 3
    for z in (2.6, 15.4):
        m.tube(ENERGY, (3.0, 4.25, z), (75.0, 4.25, z), 0.4, sides=10)
        m.tube(COPPER, (3.0, 4.65, z), (75.0, 4.65, z), 0.2, sides=8)
        for i in range(8):
            x = 6.0 + i * 9.0
            m.box(
                GRAPHITE,
                (x - 0.45, 3.3, z - 0.6),
                (x + 0.45, 4.75, z + 0.6),
                bevel=0.06,
                label="conductor clamp",
            )
    m.role = 1

    for cx in (15.0, 39.0, 63.0):
        for i in range(6):
            x = cx - 7.0 + i * 2.6
            z = 6.0 if i % 2 else 11.0
            m.box(
                COPPER if i % 3 == 0 else STEEL,
                (x, 4.35, z),
                (x + 1.5, 4.85, z + 2.8),
                bevel=0.06,
                label="sunken exchanger key",
            )

    for tag, cx in (("a", 15.0), ("b", 39.0), ("c", 63.0)):
        _t1_flywheel(m, tag, cx)
        _t1_cooler(m, f"{tag}_near", f"flywheel_{tag}", cx, 2.1)
        _t1_cooler(m, f"{tag}_far", f"flywheel_{tag}", cx, 15.9)

    m.member("gantry_near", parent=m.base, pads=4, faces=6)
    _gantry(m, 4.0, 74.0, 0.9, 6.1, 1.1)
    m.member("gantry_far", parent=m.base, pads=4, faces=6)
    _gantry(m, 4.0, 74.0, 17.1, 6.1, 16.9)
    m.member("service_ladder", parent="gantry_far", pads=2, faces=4)
    _ladder(m, 49.0, 17.1, 6.15, 32.0, width=2.4, rungs=12)

    _t1_capacitor_bank(m, "a", 29.0)
    _t1_capacitor_bank(m, "b", 49.0)
    m.member(m.base)
    m.role = 1
    return m


def _tower_point(radius, angle, y):
    return (38.0 + radius * cos(angle), y, 18.0 + radius * sin(angle))


def _t2_coil(m, name, center, inner, outer, depth, tilt, phase):
    m.member(name, parent="tower", pads=4, faces=6)
    m.role = 3
    _tilted_ring(m, COPPER, center, inner, outer, depth, 16, tilt, phase)
    _tilted_ring(
        m,
        ENERGY,
        center,
        inner - 0.28,
        inner + 0.25,
        depth + 0.3,
        8,
        tilt,
        phase + 0.1,
    )
    m.cylinder(
        GRAPHITE,
        1,
        center[1] - 0.8,
        center[1] + 0.8,
        center[2],
        center[0],
        2.0,
        sides=12,
        bevel=0.15,
        label="gimbal center hub",
    )
    for i in range(4):
        a = phase + i * pi * 0.5
        m.tube(
            COPPER,
            center,
            _coil_point(center, inner + 0.4, a, tilt),
            0.55,
            sides=8,
        )
    m.role = 1
    for i in range(5):
        a = phase + 0.2 + i * _TAU / 5.0
        _tilted_sector(
            m,
            PLATE,
            center,
            outer - 0.45,
            outer + 0.3,
            a,
            a + 0.32,
            depth + 0.45,
            tilt,
        )
    m.role = 1


def _shield_fin(m, name, z0, z1, bottom_x, top_x):
    m.member(name, parent=m.base, pads=4, faces=8)
    outline = [
        (bottom_x - 4.0, 4.0),
        (bottom_x + 4.0, 4.0),
        (top_x + 3.5, 55.0),
        (top_x - 3.5, 55.0),
    ]
    m.extrusion(GRAPHITE, 2, z0, z1, outline, bevel=0.3, label="leaning shield spar")
    near = z0 < 18.0
    outer = z0 - 0.35 if near else z1 + 0.35
    plate_low = outer if near else z1 - 0.35
    plate_high = z0 + 0.35 if near else outer
    m.extrusion(
        PLATE,
        2,
        plate_low,
        plate_high,
        _scale_outline(outline, 0.82),
        bevel=0.18,
        label="shield enamel field",
    )
    ivory_low = outer - 0.28 if near else outer - 0.12
    ivory_high = outer + 0.12 if near else outer + 0.28
    m.extrusion(
        IVORY,
        2,
        ivory_low,
        ivory_high,
        _scale_outline(outline, 0.48),
        bevel=0.1,
        label="shield ivory inset",
    )
    surface = outer - 0.1 if near else outer + 0.1

    def center_x(y):
        return bottom_x + (top_x - bottom_x) * (y - 4.0) / 51.0

    m.tube(
        ENERGY,
        (center_x(9.0), 9.0, surface),
        (center_x(49.0), 49.0, surface),
        0.18,
        sides=8,
    )
    for i in range(6):
        y = 11.0 + i * 6.0
        half = 4.0 - 0.5 * (y - 4.0) / 51.0
        cx = center_x(y)
        x0 = cx - half * 0.82
        x1 = cx + half * 0.82
        m.tube(COPPER, (x0, y, surface), (x1, y, surface), 0.16, sides=8)
        _bolt(m, 2, outer, -1.0 if near else 1.0, x0, y, radius=0.15)
        _bolt(m, 2, outer, -1.0 if near else 1.0, x1, y, radius=0.15)

    inner_z = z0 + 1.0 if near else z1 - 1.0
    portal_z = 15.5 if near else 20.5
    portal_x = 34.0 if near else 44.0
    second_x = top_x - 2.0 if near else top_x + 2.0
    m.tube(STEEL, (top_x, 53.0, inner_z), (portal_x, 54.0, portal_z), 0.75, sides=10)
    m.tube(STEEL, (second_x, 47.0, inner_z), (portal_x, 52.0, portal_z), 0.75, sides=10)
    m.box(
        GRAPHITE,
        (bottom_x - 4.5, 3.8, z0),
        (bottom_x + 4.5, 5.4, z1),
        bevel=0.18,
        cut=0.5,
        label="shield foundation shoe",
    )
    m.box(
        IVORY,
        (bottom_x - 3.5, 3.6, z0 + 0.25),
        (bottom_x + 3.5, 4.2, z1 - 0.25),
        bevel=0.12,
        label="shield shoe cap",
    )


def _cooling_loop(f, cx, z, y0, y1, width, fins):
    x0 = cx - width * 0.5
    x1 = cx + width * 0.5
    corners = [(x0, y0, z), (x1, y0, z), (x1, y1, z), (x0, y1, z)]
    for i in range(4):
        f.tube(COPPER, corners[i], corners[(i + 1) % 4], 0.65, sides=10)
    for x in (x0, x1):
        f.tube(STEEL, (x, 5.0, z), (x, y0, z), 0.55, sides=8)
        f.box(
            GRAPHITE,
            (x - 1.2, 4.6, z - 1.0),
            (x + 1.2, 5.6, z + 1.0),
            bevel=0.12,
            cut=0.3,
            label="cooling loop footing",
        )
    f.tube(ENERGY, (cx, 5.0, z), (cx, y0, z), 0.5, sides=8)
    for x, y in ((x0, y0), (x1, y0), (x1, y1), (x0, y1)):
        f.cylinder(
            GRAPHITE,
            2,
            z - 0.9,
            z + 0.9,
            x,
            y,
            1.05,
            sides=10,
            bevel=0.12,
            label="pressure loop hub",
        )
    for i in range(fins):
        y = y0 + 2.0 + (y1 - y0 - 4.0) * i / max(1, fins - 1)
        f.box(
            PLATE if i % 4 == 0 else GRAPHITE,
            (x0 - 0.4, y - 0.16, z - 2.8),
            (x1 + 0.4, y + 0.16, z + 2.8),
            bevel=0.04,
            cut=0.35,
            label="displaced radiator sheet",
        )
    for i in range(0, fins, 2):
        y = y0 + 2.0 + (y1 - y0 - 4.0) * i / max(1, fins - 1)
        f.tube(ENERGY, (x0, y, z + 2.5), (x1, y, z + 2.5), 0.16, sides=8)


def _secondary_stack(f, cx, cz, sections):
    for i in range(sections):
        y = 5.4 + i * 5.2
        f.cylinder(
            COPPER,
            1,
            y,
            y + 4.3,
            cz,
            cx,
            1.5,
            sides=12,
            bevel=0.12,
            label="separator pressure vessel",
        )
        f.cylinder(
            GRAPHITE,
            1,
            y - 0.25,
            y + 0.45,
            cz,
            cx,
            2.45,
            sides=12,
            bevel=0.1,
            label="separator yoke collar",
        )
        f.cylinder(
            ENERGY,
            1,
            y + 3.95,
            y + 4.55,
            cz,
            cx,
            1.72,
            sides=12,
            bevel=0.08,
            label="separator charge band",
        )
    top = 5.4 + (sections - 1) * 5.2 + 4.4
    for dx, dz in ((2.0, 0.0), (-2.0, 0.0), (0.0, 2.0), (0.0, -2.0)):
        f.tube(STEEL, (cx + dx, 5.1, cz + dz), (cx + dx, top, cz + dz), 0.22, sides=8)
    f.box(
        GRAPHITE,
        (cx - 2.8, 4.5, cz - 2.8),
        (cx + 2.8, 5.6, cz + 2.8),
        bevel=0.16,
        cut=0.45,
        label="separator foundation",
    )
    f.cylinder(
        IVORY,
        1,
        top - 0.7,
        top + 0.1,
        cz,
        cx,
        2.1,
        sides=12,
        bevel=0.14,
        label="separator crown",
    )
    f.tube(COPPER, (cx + 2.6, 5.0, cz), (cx + 2.6, top - 2.0, cz), 0.32, sides=8)
    f.tube(COPPER, (cx + 2.6, top - 2.0, cz), (cx + 1.2, top, cz), 0.32, sides=8)


def _t2_capacitor_bank(m, tag, cx, cz):
    m.member(f"capacitor_yard_{tag}", parent=m.base, pads=4, faces=8)
    m.role = 3
    m.box(
        GRAPHITE,
        (cx - 5.0, 4.8, cz - 4.0),
        (cx + 5.0, 5.6, cz + 4.0),
        bevel=0.16,
        cut=0.6,
        label="deuterium conditioning tray",
    )
    for dx in (-3.0, 0.0, 3.0):
        for dz in (-2.0, 2.0):
            _capacitor(m, cx + dx, cz + dz, 5.3, 8.2)
    for dz in (-2.0, 2.0):
        m.tube(
            ENERGY,
            (cx - 3.6, 13.55, cz + dz),
            (cx + 3.6, 13.55, cz + dz),
            0.22,
            sides=8,
        )
    m.role = 1
    for dx in (-4.2, 4.2):
        for dz in (-3.2, 3.2):
            _bolt(m, 1, 5.6, 1.0, cz + dz, cx + dx, radius=0.18)
    m.role = 1


def _power_plant_t2():
    m = Model(
        "PowerPlantT2",
        size=(78, 59, 36),
        mm=300,
        core=(35, 6, 14, 7),
        split=0,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    for z0, z1 in ((2.0, 5.0), (31.0, 34.0)):
        m.box(
            GRAPHITE,
            (2.0, 1.0, z0),
            (76.0, 4.5, z1),
            bevel=0.3,
            cut=0.9,
            axis=0,
            label="separator longitudinal rail",
        )
    for x0, x1 in ((2.0, 6.0), (72.0, 76.0)):
        m.box(
            GRAPHITE,
            (x0, 1.0, 4.5),
            (x1, 4.5, 31.0),
            bevel=0.3,
            cut=0.9,
            axis=2,
            label="separator end rail",
        )
    for z0, z1 in ((3.0, 4.4), (31.6, 33.0)):
        m.box(
            PLATE,
            (4.0, 4.0, z0),
            (74.0, 5.2, z1),
            bevel=0.14,
            label="perimeter sill armor",
        )
    m.role = 3
    m.box(
        GRAPHITE,
        (4.0, 3.5, 16.5),
        (74.0, 5.5, 19.5),
        bevel=0.25,
        cut=0.7,
        axis=0,
        label="deuterium trunk line",
    )
    m.role = 1
    for x0, x1 in ((3.0, 21.0), (26.0, 50.0), (55.0, 75.0)):
        m.box(
            GRAPHITE,
            (x0, 3.5, 6.0),
            (x1, 5.5, 30.0),
            bevel=0.22,
            cut=1.2,
            label="open foundation cross deck",
        )

    m.box(GRAPHITE, (33.0, 5.2, 12.0), (44.0, 6.2, 24.0), bevel=0.16, label="separator core sump")
    m.box(IVORY, (33.0, 13.0, 12.0), (44.0, 14.0, 24.0), bevel=0.22, cut=0.9, label="separator core roof")
    m.box(PLATE, (33.0, 6.0, 12.0), (35.0, 13.2, 24.0), bevel=0.18, cut=0.7, label="separator core wall")
    m.box(PLATE, (42.0, 6.0, 12.0), (44.0, 13.2, 24.0), bevel=0.18, cut=0.7, label="separator core wall")
    m.box(GRAPHITE, (35.0, 6.0, 12.0), (42.0, 13.2, 14.0), bevel=0.16, label="separator core bulkhead")
    m.box(GRAPHITE, (35.0, 6.0, 21.0), (42.0, 13.2, 24.0), bevel=0.16, label="separator core bulkhead")
    m.box(IVORY, (33.6, 7.0, 13.0), (34.2, 12.0, 23.0), bevel=0.12, cut=0.7, axis=0, label="core armored hatch")
    m.box(IVORY, (41.8, 7.0, 13.0), (42.4, 12.0, 23.0), bevel=0.12, cut=0.7, axis=0, label="core armored hatch")
    for x, sign in ((33.6, -1.0), (42.4, 1.0)):
        for y in (7.4, 9.5, 11.6):
            for z in (13.5, 22.5):
                _bolt(m, 0, x, sign, y, z, radius=0.18)

    m.role = 3
    for z in (6.5, 29.5):
        m.tube(ENERGY, (5.0, 5.3, z), (73.0, 5.3, z), 0.34, sides=10)
        m.tube(COPPER, (5.0, 5.7, z), (73.0, 5.7, z), 0.2, sides=8)
        for i in range(8):
            x = 8.0 + i * 8.0
            m.box(
                GRAPHITE,
                (x - 0.5, 4.2, z - 0.5),
                (x + 0.5, 5.8, z + 0.5),
                bevel=0.06,
                label="trunk isolation clamp",
            )
    m.role = 1
    for cx in (12.0, 64.0):
        for i in range(8):
            x = cx - 7.0 + (i % 4) * 4.0
            z = 9.0 if i < 4 else 24.0
            m.box(
                COPPER if i % 3 == 0 else STEEL,
                (x, 5.35, z),
                (x + 1.5, 5.85, z + 3.0),
                bevel=0.06,
                label="recessed foundation exchanger",
            )

    m.member("tower", parent=m.base, pads=8, faces=8)
    m.role = 3
    for i in range(6):
        y = 14.0 + i * 6.8
        m.cylinder(
            ENERGY,
            1,
            y,
            y + 6.2,
            18.0,
            38.0,
            1.65,
            sides=14,
            bevel=0.12,
            label="exposed plasma conduit",
        )
        m.cylinder(
            GRAPHITE,
            1,
            y - 0.3,
            y + 0.8,
            18.0,
            38.0,
            2.5,
            sides=14,
            bevel=0.16,
            label="plasma conduit socket",
        )
        m.cylinder(
            GRAPHITE,
            1,
            y + 5.7,
            y + 6.8,
            18.0,
            38.0,
            2.5,
            sides=14,
            bevel=0.16,
            label="plasma conduit collar",
        )

    levels = ((14.0, 10.0), (24.0, 7.0), (34.0, 5.8), (44.0, 8.0), (54.0, 10.5))
    for i in range(8):
        a = i * _TAU / 8.0
        for j in range(len(levels) - 1):
            y0, r0 = levels[j]
            y1, r1 = levels[j + 1]
            m.tube(
                GRAPHITE,
                _tower_point(r0, a, y0),
                _tower_point(r1, a, y1),
                0.8,
                sides=10,
            )
        for y, radius in levels:
            x, _, z = _tower_point(radius, a, y)
            m.cylinder(
                COPPER,
                1,
                y - 0.7,
                y + 0.7,
                z,
                x,
                1.15,
                sides=10,
                bevel=0.12,
                label="hourglass column knuckle",
            )
        x, _, z = _tower_point(10.0, a, 14.0)
        m.tube(STEEL, (x, 5.0, z), (x, 14.0, z), 1.0, sides=10)
        m.box(
            GRAPHITE,
            (x - 1.3, 4.6, z - 1.3),
            (x + 1.3, 5.6, z + 1.3),
            bevel=0.12,
            cut=0.3,
            label="hourglass tower footing",
        )
    for j in range(len(levels) - 1):
        y0, r0 = levels[j]
        y1, r1 = levels[j + 1]
        for i in range(4):
            a = i * _TAU / 4.0
            m.tube(
                ENERGY if j % 2 else COPPER,
                _tower_point(r0, a, y0),
                _tower_point(r1, a + _TAU / 8.0, y1),
                0.32,
                sides=8,
            )
    m.role = 1

    coil_specs = (
        ("coil_low", (38.0, 17.0, 18.0), 9.2, 12.2, 1.5, 0.14, 0.0),
        ("coil_lower_mid", (37.0, 25.0, 19.0), 6.8, 9.4, 1.3, -0.18, 0.12),
        ("coil_waist", (39.0, 33.0, 17.0), 5.2, 7.7, 1.2, 0.22, 0.24),
        ("coil_upper_mid", (37.0, 42.0, 18.0), 7.2, 10.2, 1.35, -0.2, 0.06),
        ("coil_crown", (38.0, 51.0, 18.0), 9.5, 12.5, 1.5, 0.16, 0.18),
    )
    for spec in coil_specs:
        _t2_coil(m, *spec)

    m.member("portal", parent="tower", pads=4, faces=8)
    m.box(
        PLATE,
        (31.0, 52.0, 15.0),
        (47.0, 56.0, 21.0),
        bevel=0.35,
        cut=1.2,
        axis=0,
        label="high field portal",
    )
    m.box(
        IVORY,
        (33.0, 55.7, 15.8),
        (45.0, 56.4, 20.2),
        bevel=0.16,
        cut=0.6,
        axis=0,
        label="portal crown inlay",
    )
    m.box(
        ENERGY,
        (34.0, 51.6, 16.2),
        (44.0, 52.4, 19.8),
        bevel=0.12,
        label="portal underside light",
    )
    m.tube(STEEL, (34.0, 52.0, 18.0), (31.0, 45.0, 18.0), 1.0, sides=10)
    m.tube(STEEL, (44.0, 52.0, 18.0), (47.0, 43.0, 18.0), 1.0, sides=10)
    for x, sign in ((31.0, -1.0), (47.0, 1.0)):
        for y in (53.2, 55.0):
            for z in (16.2, 19.8):
                _bolt(m, 0, x, sign, y, z, radius=0.2)

    _shield_fin(m, "shield_near", 2.0, 4.5, 13.0, 35.5)
    _shield_fin(m, "shield_far", 31.5, 34.5, 65.0, 42.5)
    m.link("portal", "shield_near", pads=2, faces=4)
    m.link("portal", "shield_far", pads=2, faces=4)

    m.member("cooling_loop_front", parent=m.base, pads=4, faces=8)
    m.role = 3
    _cooling_loop(m, 11.0, 11.0, 9.0, 40.0, 8.0, 10)
    m.role = 1
    m.member("cooling_loop_rear", parent=m.base, pads=4, faces=8)
    m.role = 3
    _cooling_loop(m, 65.0, 26.0, 8.0, 35.0, 8.0, 10)
    m.role = 1

    m.member("separator_stack_short", parent=m.base, pads=4, faces=8)
    m.role = 3
    _secondary_stack(m, 18.0, 28.0, 5)
    m.role = 1
    m.member("separator_stack_tall", parent=m.base, pads=4, faces=8)
    m.role = 3
    _secondary_stack(m, 62.0, 8.0, 7)
    m.role = 1

    _t2_capacitor_bank(m, "near", 28.0, 27.0)
    _t2_capacitor_bank(m, "far", 50.0, 9.0)

    m.member("service_gantry_near", parent=m.base, pads=4, faces=6)
    _gantry(m, 20.0, 58.0, 1.1, 7.0, 3.5)
    m.member("service_gantry_far", parent=m.base, pads=4, faces=6)
    _gantry(m, 20.0, 58.0, 34.9, 7.0, 32.5)
    m.member("tower_ladder_near", parent="service_gantry_near", pads=2, faces=4)
    _ladder(m, 51.0, 1.1, 7.05, 36.0, width=2.4, rungs=12)
    m.member("tower_ladder_far", parent="service_gantry_far", pads=2, faces=4)
    _ladder(m, 29.0, 34.9, 7.05, 39.0, width=2.4, rungs=12)

    m.member(m.base)
    m.role = 1
    return m


def build(kind):
    if kind == "PowerPlantT1":
        return _power_plant_t1()
    if kind == "PowerPlantT2":
        return _power_plant_t2()
    raise ValueError(f"unknown power plant kind: {kind}")
