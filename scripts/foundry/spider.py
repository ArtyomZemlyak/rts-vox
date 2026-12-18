from math import cos, pi, sin, sqrt

from foundry.form import Model
from foundry.modules import module_at, integrate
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


# (hip, knee, ankle, support_channel, phase_shift_pct)
# Quadrant channels: FL=0 (0%), FR=2 (25%), RL=3 (75%), RR=1 (50%),
# paired with 0/50 phase shifts for diagonal 0/25/50/75 staggered gait.
LEG_LAYOUT = (
    ((57, 32, 33), (69, 17, 21), (77, 5, 14), 0, 0),
    ((57, 32, 51), (69, 17, 63), (77, 5, 70), 2, 0),
    ((48, 30, 29), (58, 15, 13), (61, 5, 11), 0, 50),
    ((48, 30, 55), (58, 15, 71), (61, 5, 73), 2, 50),
    ((37, 30, 29), (30, 15, 13), (25, 5, 11), 3, 0),
    ((37, 30, 55), (30, 15, 71), (25, 5, 73), 1, 0),
    ((29, 32, 34), (18, 17, 22), (10, 5, 14), 3, 50),
    ((29, 32, 50), (18, 17, 62), (10, 5, 70), 1, 50),
)


def _add(a, b):
    return tuple(x + y for x, y in zip(a, b))


def _sub(a, b):
    return tuple(x - y for x, y in zip(a, b))


def _raise_root(m, cells):
    for solids in m.parts.values():
        for solid in solids:
            for face, _ in solid:
                for i, (x, y, z) in enumerate(face):
                    face[i] = (x, y + cells, z)
    x, y, z, side = m.core
    m.core = (x, y + cells, z, side)


def _mul(a, s):
    return tuple(x * s for x in a)


def _mix(a, b, t):
    return tuple(x + (y - x) * t for x, y in zip(a, b))


def _unit(v):
    length = sqrt(sum(x * x for x in v))
    return tuple(x / length for x in v)


def _cross(a, b):
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def _basis(p, q):
    d = _unit(_sub(q, p))
    reference = (0, 1, 0) if abs(d[1]) < 0.88 else (1, 0, 0)
    u = _unit(_cross(d, reference))
    v = _unit(_cross(u, d))
    return d, u, v


def _offset_point(p, u, v, a, b):
    return _add(p, _add(_mul(u, a), _mul(v, b)))


def _sweep(f, mat, p, q, sections, label, offset=(0, 0)):
    _, u, v = _basis(p, q)
    rings = []
    for t, width, height in sections:
        cut = min(width, height) * 0.28
        outline = (
            (-width + cut, -height),
            (width - cut, -height),
            (width, -height + cut),
            (width, height - cut),
            (width - cut, height),
            (-width + cut, height),
            (-width, height - cut),
            (-width, -height + cut),
        )
        center = _offset_point(_mix(p, q, t), u, v, offset[0], offset[1])
        rings.append([_offset_point(center, u, v, a, b) for a, b in outline])
    faces = [rings[0], rings[-1]]
    for first, second in zip(rings, rings[1:]):
        for i in range(len(first)):
            faces.append([first[i - 1], first[i], second[i], second[i - 1]])
    f.add(mat, faces, label)


def _loft_y(f, mat, sections, label):
    rings = [
        [(x, y, z) for z, x in outline]
        for y, outline in sections
    ]
    faces = [rings[0], rings[-1]]
    for first, second in zip(rings, rings[1:]):
        for i in range(len(first)):
            faces.append([first[i - 1], first[i], second[i], second[i - 1]])
    f.add(mat, faces, label)


def _oct_zx(x0, x1, z0, z1, cut):
    return [
        (z0 + cut, x0),
        (z1 - cut, x0),
        (z1, x0 + cut),
        (z1, x1 - cut),
        (z1 - cut, x1),
        (z0 + cut, x1),
        (z0, x1 - cut),
        (z0, x0 + cut),
    ]


def _ring_y(f, mat, x, z, low, high, inner, outer, count=12, label="bearing_sector"):
    for i in range(count):
        a = 2 * pi * i / count
        b = 2 * pi * (i + 1) / count
        outline = [
            (z + inner * sin(a), x + inner * cos(a)),
            (z + outer * sin(a), x + outer * cos(a)),
            (z + outer * sin(b), x + outer * cos(b)),
            (z + inner * sin(b), x + inner * cos(b)),
        ]
        f.extrusion(mat, 1, low, high, outline, bevel=0.06, label=label)


def _joint(f, center, u, radius=3.2):
    f.tube(GRAPHITE, _add(center, _mul(u, -3.1)), _add(center, _mul(u, 3.1)), radius, 12)
    f.tube(STEEL, _add(center, _mul(u, 3.05)), _add(center, _mul(u, 3.42)), radius * 0.72, 12)
    f.tube(OPTIC, _add(center, _mul(u, 3.4)), _add(center, _mul(u, 3.55)), radius * 0.34, 10)
    _, radial_a, radial_b = _basis(center, _add(center, u))
    for i in range(3):
        angle = 2 * pi * i / 3 + 0.25
        radial = _add(_mul(radial_a, cos(angle)), _mul(radial_b, sin(angle)))
        a = _add(_add(center, _mul(u, 3.34)), _mul(radial, radius * 0.5))
        b = _add(_add(center, _mul(u, 3.58)), _mul(radial, radius * 0.94))
        f.tube(ALLOY, a, b, radius * 0.065, 6)


def _piston(f, p, q, offset):
    _, u, v = _basis(p, q)
    a = _offset_point(_mix(p, q, 0.14), u, v, offset[0], offset[1])
    b = _offset_point(_mix(p, q, 0.88), u, v, offset[0], offset[1])
    f.tube(GRAPHITE, a, _mix(a, b, 0.62), 0.7, 10)
    f.tube(ALLOY, _mix(a, b, 0.48), b, 0.42, 10)


def _link_bolts(f, p, q, spread=2.8):
    _, u, v = _basis(p, q)
    for t in (0.27, 0.57):
        for sign in (-1, 1):
            c = _offset_point(_mix(p, q, t), u, v, sign * spread, 2.15)
            f.tube(ALLOY, c, _add(c, _mul(v, 0.42)), 0.2, 6)


def _thigh(f, p, q):
    _, u, v = _basis(p, q)
    _sweep(
        f,
        GRAPHITE,
        p,
        q,
        ((0, 2.2, 2.3), (0.18, 2.45, 2.5), (0.76, 2.0, 2.1), (1, 1.5, 1.7)),
        "thigh_load_girder",
    )
    _joint(f, p, u, 3.35)
    _joint(f, q, u, 2.9)
    for t, reach in ((0.1, 3.0), (0.86, 2.55)):
        c = _mix(p, q, t)
        a = _offset_point(c, u, v, -reach, 1.0)
        b = _offset_point(c, u, v, -reach - 1.25, -1.1)
        f.tube(STEEL, a, b, 0.46, 6)
    _sweep(
        f,
        PLATE,
        p,
        q,
        ((0.08, 2.8, 2.4), (0.2, 4.0, 3.25), (0.6, 3.6, 3.0), (0.73, 2.7, 2.2)),
        "swept_thigh_cuirass",
    )
    _sweep(
        f,
        PLATE,
        p,
        q,
        ((0.61, 3.5, 2.8), (0.79, 3.9, 3.1), (1, 2.15, 1.9)),
        "thigh_knee_blade",
    )
    _sweep(
        f,
        IVORY,
        p,
        q,
        ((0.19, 1.5, 0.62), (0.3, 1.9, 0.72), (0.58, 1.25, 0.55)),
        "ivory_femur_inlay",
        (0, 2.85),
    )
    _sweep(
        f,
        SLATE,
        p,
        q,
        ((0.14, 2.0, 0.65), (0.72, 2.35, 0.72), (0.91, 1.4, 0.5)),
        "ventral_access_rail",
        (0, -2.35),
    )
    _sweep(
        f,
        ENERGY,
        p,
        q,
        ((0.27, 0.42, 0.28), (0.5, 0.55, 0.32), (0.59, 0.35, 0.24)),
        "femur_status_jewel",
        (0, 3.38),
    )
    _piston(f, p, q, (2.75, -1.65))
    _piston(f, p, q, (-2.75, -1.65))
    for t in (0.25, 0.72):
        c = _offset_point(_mix(p, q, t), u, v, 0, -1.7)
        f.tube(STEEL, _add(c, _mul(u, -2.8)), _add(c, _mul(u, 2.8)), 0.34, 8)
    _link_bolts(f, p, q)
    a = _offset_point(_mix(p, q, 0.08), u, v, -3.0, 1.0)
    b = _offset_point(_mix(p, q, 0.52), u, v, -3.4, 1.35)
    c = _offset_point(_mix(p, q, 0.91), u, v, -2.2, 1.0)
    f.tube(COPPER, a, b, 0.28, 8)
    f.tube(COPPER, b, c, 0.28, 8)


def _shin(f, p, q):
    _, u, v = _basis(p, q)
    _sweep(
        f,
        GRAPHITE,
        p,
        q,
        ((0, 2.0, 2.1), (0.2, 2.3, 2.35), (0.78, 1.7, 1.8), (1, 1.3, 1.5)),
        "shin_load_girder",
    )
    _joint(f, p, u, 2.95)
    _joint(f, q, u, 2.65)
    _sweep(
        f,
        PLATE,
        p,
        q,
        ((0.08, 2.4, 2.0), (0.25, 3.45, 2.85), (0.74, 2.75, 2.25), (0.93, 1.75, 1.5)),
        "razor_tibia_shell",
    )
    _sweep(
        f,
        IVORY,
        p,
        q,
        ((0.2, 1.15, 0.58), (0.37, 1.65, 0.66), (0.79, 0.85, 0.45)),
        "tibia_ivory_spear",
        (0, 2.45),
    )
    _sweep(
        f,
        GRAPHITE,
        p,
        q,
        ((0.16, 1.65, 0.6), (0.68, 2.15, 0.72), (0.94, 1.25, 0.5)),
        "shin_outer_rail",
        (2.35, -0.65),
    )
    _sweep(
        f,
        ENERGY,
        p,
        q,
        ((0.3, 0.34, 0.25), (0.66, 0.48, 0.3), (0.77, 0.3, 0.22)),
        "shin_cyan_inset",
        (-0.4, 2.75),
    )
    _piston(f, p, q, (2.45, -1.5))
    _piston(f, p, q, (-2.45, -1.5))
    for t in (0.32, 0.68):
        c = _offset_point(_mix(p, q, t), u, v, 0, -1.55)
        f.tube(ALLOY, _add(c, _mul(u, -2.45)), _add(c, _mul(u, 2.45)), 0.3, 8)
    _link_bolts(f, p, q, 2.45)
    a = _offset_point(_mix(p, q, 0.12), u, v, -2.7, 0.9)
    b = _offset_point(_mix(p, q, 0.86), u, v, -1.8, 0.85)
    f.tube(COPPER, a, _mix(a, b, 0.52), 0.25, 8)
    f.tube(COPPER, _mix(a, b, 0.52), b, 0.25, 8)


def _spade_outline(center, direction, width, length):
    lateral = (-direction[2], 0, direction[0])

    def point(forward, across):
        return _add(
            center,
            _add(_mul(direction, forward), _mul(lateral, across)),
        )

    points = (
        point(-1.2, -width * 0.78),
        point(0.8, -width),
        point(length, -width * 0.24),
        point(length, width * 0.24),
        point(0.8, width),
        point(-1.2, width * 0.78),
    )
    return [(p[2], p[0]) for p in points]


def _foot(f, ankle, direction):
    dx, dz = direction[0], direction[2]
    if abs(dx) + abs(dz) < 1e-6:
        horizontal = (1.0, 0.0, 0.0)
    else:
        horizontal = _unit((dx, 0.0, dz))
    toe = (
        ankle[0] + horizontal[0] * 6,
        1.8,
        ankle[2] + horizontal[2] * 6,
    )
    heel = (
        ankle[0] - horizontal[0] * 3.8,
        1.9,
        ankle[2] - horizontal[2] * 3.8,
    )
    _, u, _ = _basis(ankle, toe)
    _joint(f, ankle, u, 2.7)
    _sweep(
        f,
        GRAPHITE,
        ankle,
        toe,
        ((0, 2.35, 2.2), (0.35, 2.9, 2.0), (1, 2.0, 1.35)),
        "metatarsal_beam",
    )
    _sweep(
        f,
        PLATE,
        ankle,
        toe,
        ((0.12, 2.5, 1.5), (0.42, 3.15, 1.85), (0.94, 2.1, 1.1)),
        "instep_armor",
        (0, 0.8),
    )
    _sweep(
        f,
        GRAPHITE,
        ankle,
        heel,
        ((0, 2.1, 1.9), (0.65, 2.5, 1.5), (1, 1.7, 1.1)),
        "heel_spur",
    )
    _sweep(
        f,
        IVORY,
        ankle,
        heel,
        ((0.3, 1.25, 0.5), (0.92, 1.5, 0.55)),
        "heel_ivory",
        (0, 1.25),
    )
    _piston(f, ankle, toe, (2.15, -0.8))
    _piston(f, ankle, toe, (-2.15, -0.8))
    lateral = (-horizontal[2], 0, horizontal[0])
    for sign in (-1, 1):
        center = _add(toe, _mul(lateral, sign * 1.35))
        outline = _spade_outline(center, horizontal, 1.65, 4.0)
        f.extrusion(RUBBER, 1, 0, 0.42, outline, bevel=0.08, label="toe_contact")
        f.extrusion(PLATE, 1, 0.4, 1.35, outline, bevel=0.16, label="toe_jaw")
        a = (center[0] + horizontal[0] * 1.8, 0.95, center[2] + horizontal[2] * 1.8)
        b = (center[0] + horizontal[0] * 4.15, 0.65, center[2] + horizontal[2] * 4.15)
        f.tube(ALLOY, a, b, 0.36, 6)
    for sign in (-1, 1):
        c = _add(_mix(ankle, toe, 0.43), _mul(lateral, sign * 2.35))
        c = (c[0], 3.0, c[2])
        f.tube(ALLOY, c, (c[0], 3.38, c[2]), 0.22, 6)
    jewel_a = _mix(ankle, toe, 0.28)
    jewel_b = _mix(ankle, toe, 0.62)
    jewel_a = (jewel_a[0], 4.05, jewel_a[2])
    jewel_b = (jewel_b[0], 3.35, jewel_b[2])
    f.tube(ENERGY, jewel_a, jewel_b, 0.32, 8)


def _side_armor(m, side):
    def mirrored(outline):
        return [(z if side > 0 else 84 - z, x) for z, x in outline]

    _loft_y(
        m,
        PLATE,
        (
            (22, mirrored(_oct_zx(31, 60, 49, 59, 3.5))),
            (27, mirrored(_oct_zx(27, 64, 47, 61, 5))),
            (33, mirrored(_oct_zx(32, 59, 50, 58, 3))),
        ),
        "floating_side_cuirass",
    )
    outer0, outer1 = (57, 61) if side > 0 else (23, 27)
    trim0, trim1 = (56, 60) if side > 0 else (24, 28)
    light0, light1 = (60, 61) if side > 0 else (23, 24)
    m.box(GRAPHITE, (32, 21.5, outer0), (59, 24.5, outer1), bevel=0.45, cut=2, label="cuirass_undercut")
    m.extrusion(
        IVORY,
        1,
        30,
        32.2,
        mirrored(((56, 34), (60, 39), (60, 43), (56, 52))),
        0.25,
        "ivory_side_blade",
    )
    saffron = ((56.3, 42), (59.5, 44), (56.3, 49)) if side > 0 else ((56.3, 35), (59.5, 37), (56.3, 41.5))
    m.extrusion(ORANGE, 1, 31.9, 32.35, mirrored(saffron), 0.08, "saffron_side_chevron")
    m.box(ENERGY, (37, 28.2, light0), (54, 29.15, light1), bevel=0.16, cut=0.8, label="side_light_guard")
    for i in range(6):
        x = 34 + i * 4
        if side > 0:
            lo, hi = (x, 24.8, 59.7), (x + 0.85, 28.6, 61.1)
        else:
            lo, hi = (x, 24.8, 22.9), (x + 0.85, 28.6, 24.3)
        m.box(COPPER, lo, hi, bevel=0.12, label="side_heat_louvre")
    for x in (35, 41, 47, 53):
        m.bolt(1, 33, 1, 54 if side > 0 else 30, x, 0.22, ALLOY)
    z = 56.5 if side > 0 else 27.5
    m.tube(COPPER, (31, 23.2, z), (45, 20.8, z), 0.34, 8)
    m.tube(COPPER, (45, 20.8, z), (59, 23.2, z), 0.34, 8)


def _make_leg(m, index, hip, knee, ankle, support, phase):
    thigh_origin = tuple(min(a, b) - 9 for a, b in zip(hip, knee))
    thigh_size = tuple(abs(a - b) + 18 for a, b in zip(hip, knee))
    thigh_pivot = tuple(a - b for a, b in zip(hip, thigh_origin))
    thigh = m.segment(
        f"thigh_{index}",
        size=thigh_size,
        at=hip,
        pivot=thigh_pivot,
        parent=0,
        rot=(0, 0, 0),
        hold=None,
    )
    _thigh(thigh, thigh_pivot, tuple(a - b for a, b in zip(knee, thigh_origin)))

    shin_origin = tuple(min(a, b) - 9 for a, b in zip(knee, ankle))
    shin_size = tuple(abs(a - b) + 18 for a, b in zip(knee, ankle))
    shin_pivot = tuple(a - b for a, b in zip(knee, shin_origin))
    shin = m.segment(
        f"shin_{index}",
        size=shin_size,
        at=knee,
        pivot=shin_pivot,
        parent=0,
        rot=(0, 0, 0),
        carrier=thigh.index,
        hold=None,
    )
    _shin(shin, shin_pivot, tuple(a - b for a, b in zip(ankle, shin_origin)))

    foot = m.segment(
        f"foot_{index}",
        size=(26, 10, 26),
        at=ankle,
        pivot=(12, ankle[1], 12),
        parent=0,
        rot=(0, 0, 0),
        carrier=shin.index,
        hold=None,
    )
    _foot(foot, (12, ankle[1], 12), (ankle[0] - hip[0], 0, ankle[2] - hip[2]))
    m.leg(
        hip,
        knee,
        ankle,
        thigh.index,
        shin.index,
        foot.index,
        support=support,
        phase=phase,
    )


def _build_turret(m):
    t = module_at(m, "laser_crown", size=(58, 18, 40))

    # Bearing apron ring mates directly across split=39 onto azimuth_crown (r=10..14.5).
    _ring_y(t, GRAPHITE, 28, 20, 0, 1.6, 10.0, 14.4, 12, label="turret_apron")
    t.cylinder(GRAPHITE, 1, 1.0, 1.8, 20, 28, 13.8, 16, 0.15, "azimuth_rotor")
    t.cylinder(PLATE, 1, 1.6, 2.6, 20, 28, 12.2, 16, 0.2, "crown_color_ring")
    for i in range(8):
        a = 2 * pi * i / 8
        t.bolt(1, 2.6, 1, 20 + 9.8 * sin(a), 28 + 9.8 * cos(a), 0.24, ALLOY)
    t.box(GRAPHITE, (12, 1.8, 11), (43, 5.2, 29), bevel=0.7, cut=4, label="slew_saddle")
    t.box(GRAPHITE, (10, 4.5, 14), (52, 7.2, 26), bevel=0.5, cut=2, label="beam_trunnion_bed")

    # Aft capacitor housing stays structural role=1 (no engine role=3 on turret crown).
    t.cylinder(GRAPHITE, 0, 4, 14, 8, 20, 4.1, 12, 0.4, "crown_capacitor")
    t.cylinder(ENERGY, 0, 3.8, 4.3, 8, 20, 2.0, 12, 0.12, "capacitor_terminal")
    for z in (16.5, 23.5):
        t.tube(COPPER, (5, 5.5, z), (14, 5.5, z), 0.38, 8)
        t.tube(COPPER, (14, 5.5, z), (18, 4, z), 0.38, 8)
    t.box(ORANGE, (7, 12.0, 18), (12, 12.8, 22), bevel=0.18, cut=0.6, label="rear_warning_bridge")
    t.tube(STEEL, (9, 10.5, 17.5), (7.5, 16.6, 16.8), 0.34, 8)
    t.tube(OPTIC, (7.5, 16.4, 16.8), (7.4, 17.4, 16.7), 0.52, 8)

    # Split rear shields and forward mandibles leave the brilliant iris exposed.
    left_cheek = (
        (3.0, 8.5),
        (8.0, 5.5),
        (13.5, 9.0),
        (15.5, 12.5),
        (15.5, 14.5),
        (11.0, 16.0),
        (5.0, 16.0),
    )
    right_cheek = tuple((y, 40 - z) for y, z in left_cheek)
    left_mandible = ((27, 10.0, 11.5), (55.6, 9.5, 14.0))
    right_mandible = ((27, 10.0, 28.5), (55.6, 9.5, 26.0))
    mandible_sections = ((0, 3.0, 3.2), (0.16, 3.3, 3.45), (0.68, 2.25, 2.65), (1, 1.25, 1.85))

    t.member("starboard_turret_shield", parent="laser_crown", pads=3, faces=6, hold=None)
    t.extrusion(PLATE, 0, 5, 38, left_cheek, 0.65, "starboard_optic_cheek")
    _sweep(t, PLATE, *left_mandible, mandible_sections, "starboard_mandible_shroud")
    _sweep(
        t,
        GRAPHITE,
        *left_mandible,
        ((0.08, 0.5, 1.9), (0.72, 0.42, 1.5), (0.98, 0.3, 0.9)),
        "starboard_mandible_inner_edge",
        (2.35, -0.45),
    )
    _sweep(
        t,
        IVORY,
        *left_mandible,
        ((0.14, 0.52, 0.3), (0.28, 0.62, 0.34), (0.43, 0.28, 0.22)),
        "starboard_ivory_fang",
        (-2.35, 2.65),
    )
    _sweep(
        t,
        ORANGE,
        *left_mandible,
        ((0.5, 0.44, 0.26), (0.62, 0.55, 0.3), (0.77, 0.22, 0.18)),
        "starboard_saffron_slash",
        (-1.6, 2.85),
    )
    t.role = 5
    t.cylinder(GLASS, 2, 5.2, 7.6, 26, 9.5, 1.85, 12, 0.18, "side_ranging_optic")
    t.role = 1
    for i in range(3):
        x = 14 + i * 6
        t.tube(GRAPHITE, (x, 7.4, 6.75), (x + 3.8, 8.8, 8.3), 0.32, 6)
    for x in (13, 22, 31):
        t.bolt(1, 15.5, -1, 13.5, x, 0.2, ALLOY)

    t.member("port_turret_shield", parent="laser_crown", pads=3, faces=6, hold=None)
    t.extrusion(PLATE, 0, 5, 38, right_cheek, 0.65, "port_optic_cheek")
    _sweep(t, PLATE, *right_mandible, mandible_sections, "port_mandible_shroud")
    _sweep(
        t,
        GRAPHITE,
        *right_mandible,
        ((0.08, 0.5, 1.9), (0.72, 0.42, 1.5), (0.98, 0.3, 0.9)),
        "port_mandible_inner_edge",
        (-2.35, -0.45),
    )
    _sweep(
        t,
        IVORY,
        *right_mandible,
        ((0.22, 0.46, 0.26), (0.34, 0.58, 0.32), (0.56, 0.24, 0.2)),
        "port_ivory_fang",
        (2.35, 2.65),
    )
    _sweep(
        t,
        ORANGE,
        *right_mandible,
        ((0.08, 0.38, 0.24), (0.19, 0.5, 0.28), (0.34, 0.2, 0.18)),
        "port_saffron_slash",
        (1.6, 2.85),
    )
    t.role = 5
    t.cylinder(GLASS, 2, 32.4, 34.8, 26, 9.5, 1.85, 12, 0.18, "side_ranging_optic")
    t.role = 1
    for i in range(3):
        x = 14 + i * 6
        t.tube(GRAPHITE, (x, 7.4, 33.25), (x + 3.8, 8.8, 31.7), 0.32, 6)
    for x in (13, 22, 31):
        t.bolt(1, 15.5, -1, 26.5, x, 0.2, ALLOY)

    # Separate heavy laser assembly mounted on the crown trunnion bed.
    t.member("heavy_laser", parent="laser_crown", pads=3, faces=6, hold=None)
    t.role = 4
    t.box(GRAPHITE, (10, 6, 16), (57.42, 13, 24), label="laser_functional_beam")
    t.role = 1

    t.box(DISPLAY, (14, 13.0, 19), (56, 13.38, 21), bevel=0.1, label="luminous_laser_channel")
    t.box(ENERGY, (15, 12.85, 17.1), (55, 13.35, 18.0), bevel=0.1, label="left_energy_rail")
    t.box(ENERGY, (15, 12.85, 22.0), (55, 13.35, 22.9), bevel=0.1, label="right_energy_rail")
    for i in range(7):
        x = 17 + i * 5
        t.box(SLATE, (x, 13.15, 17.1), (x + 0.48, 14.0, 22.9), bevel=0.08, label="optical_louvre")
    for x in (20, 30, 40, 50):
        t.cylinder(COPPER, 0, x, x + 0.75, 9.5, 20, 4.75, 12, 0.16, "induction_sleeve")
    t.cylinder(GRAPHITE, 0, 52.5, 57.25, 9.5, 20, 5.45, 12, 0.45, "muzzle_collar")
    t.cylinder(ALLOY, 0, 56.4, 57.32, 9.5, 20, 3.85, 12, 0.18, "recessed_muzzle_lip")
    t.cylinder(ENERGY, 0, 57.15, 57.56, 9.5, 20, 3.28, 16, 0.1, "cyan_iris_corona")
    t.cylinder(DISPLAY, 0, 57.42, 58, 9.5, 20, 2.8, 16, 0.08, "brilliant_cyan_iris")
    for i in range(10):
        a = 2 * pi * i / 10
        p = (57.15, 9.5 + 3.55 * cos(a), 20 + 3.55 * sin(a))
        q = (57.5, 9.5 + 4.85 * cos(a), 20 + 4.85 * sin(a))
        t.tube(COPPER if i % 2 else STEEL, p, q, 0.2, 6)

    # Keep the internal barrel channel uninterrupted role=4 weapon material.
    t.role = 4
    t.box(GRAPHITE, (12, 7, 17), (57, 12, 23), label="laser_core_channel")
    t.barrel((12, 7, 17), (57, 12, 23), axis=0)
    t.role = 1

    integrate(
        m,
        t,
        offset=(16, 39, 22),
        parent="azimuth_crown",
        pads=4,
        faces=8,
        hold=None,
    )


def build():
    m = Model(
        "Spider",
        size=(88, 57, 84),
        mm=200,
        core=(41, 25, 39, 7),
        split=39,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    m.extrusion(GRAPHITE, 1, 20, 22, _oct_zx(31, 58, 29, 55, 5), 0.8, "lower_structural_keel")
    m.box(GRAPHITE, (40, 22, 38), (49, 25, 47), bevel=0.55, cut=1.2, label="core_saddle")
    m.box(GRAPHITE, (34, 22, 34), (41, 32, 51), bevel=0.45, cut=1.5, label="rear_core_wall")
    m.box(GRAPHITE, (48, 22, 34), (55, 32, 51), bevel=0.45, cut=1.5, label="front_core_wall")
    m.box(STEEL, (41, 22, 34), (48, 32, 39), bevel=0.35, label="core_lateral_wall")
    m.box(STEEL, (41, 22, 46), (48, 32, 51), bevel=0.35, label="core_lateral_wall")
    m.extrusion(GRAPHITE, 1, 32, 34, _oct_zx(29, 60, 28, 56, 6), 0.6, "upper_pressure_deck")
    _ring_y(m, STEEL, 44, 42, 32, 34, 7, 10, 12)
    for i in range(8):
        a = 2 * pi * i / 8
        m.bolt(1, 33.8, 1, 42 + 8.5 * sin(a), 44 + 8.5 * cos(a), 0.22, ALLOY)

    for hip, _, _, _, _ in LEG_LAYOUT:
        # LEG_LAYOUT hips are already raised; build root sockets in pre-raise coordinates.
        hip = (hip[0], hip[1] - 5, hip[2])
        side = 1 if hip[2] > 42 else -1
        inner = (hip[0], 23, 42 + side * 8)
        m.tube(GRAPHITE, inner, hip, 2.35, 10)
        m.tube(STEEL, (hip[0], hip[1] - 2.8, hip[2]), (hip[0], hip[1] + 2.8, hip[2]), 3.55, 12)
        m.tube(ALLOY, (hip[0], hip[1] + 2.75, hip[2]), (hip[0], hip[1] + 3.05, hip[2]), 2.15, 12)
    for z in (36.5, 47.5):
        m.tube(COPPER, (33, 23, z), (56, 23, z), 0.34, 8)
        m.tube(ENERGY, (35, 31.6, z), (53, 31.6, z), 0.25, 8)

    m.member("ventral_keel", parent="chassis", pads=3, faces=6, hold=None)
    m.box(GRAPHITE, (35, 20, 36), (53, 23, 48), bevel=0.65, cut=3, label="detachable_ventral_keel")
    m.box(PLATE, (38, 20, 37), (50, 21.5, 47), bevel=0.5, cut=2, label="keel_armor_blade")
    for z in (38.5, 42, 45.5):
        m.cylinder(COPPER, 0, 39, 49, 21.5, z, 0.82, 10, 0.12, "keel_capacitor")
    m.box(ENERGY, (40, 20.9, 41.1), (48, 21.2, 42.9), bevel=0.15, label="keel_power_jewel")
    for x in (38, 44, 50):
        m.bolt(1, 20.6, -1, 38, x, 0.24, ALLOY)
        m.bolt(1, 20.6, -1, 46, x, 0.24, ALLOY)

    m.member("port_cuirass", parent="chassis", pads=3, faces=6, hold=None)
    _side_armor(m, 1)
    m.member("starboard_cuirass", parent="chassis", pads=3, faces=6, hold=None)
    _side_armor(m, -1)

    m.member("forward_sensor_yoke", parent="chassis", pads=3, faces=6, hold=None)
    _loft_y(
        m,
        PLATE,
        (
            (22, _oct_zx(53, 67, 34, 50, 3)),
            (28, _oct_zx(51, 69, 32, 52, 4)),
            (34, _oct_zx(54, 66, 35, 49, 3)),
        ),
        "faceted_sensor_prow",
    )
    m.box(GRAPHITE, (63, 23.5, 34), (69.5, 28.5, 50), bevel=0.65, cut=3, label="sensor_brow")
    m.role = 5
    for z in (36.5, 42, 47.5):
        m.cylinder(GRAPHITE, 0, 66.2, 69.6, 30, z, 2.35, 12, 0.25, "optic_barrel")
        m.cylinder(OPTIC, 0, 69.35, 70, 30, z, 1.45, 16, 0.1, "ranging_lens")
    m.role = 1
    m.box(GLASS, (62.5, 30, 39), (68.5, 31.2, 45), bevel=0.25, cut=1, label="sensor_window")
    m.box(DISPLAY, (64, 30.25, 40), (69.2, 30.8, 44), bevel=0.15, label="sensor_display")
    m.box(ORANGE, (55, 33.5, 39), (62, 34, 45), bevel=0.12, cut=1, label="prow_rescue_mark")
    for z in (35, 49):
        m.tube(ALLOY, (54, 25, z), (64, 25, z), 0.42, 8)

    m.member("aft_heat_exchanger", parent="chassis", pads=3, faces=6, hold=None)
    m.box(GRAPHITE, (29, 20.5, 33), (35, 32, 51), bevel=0.7, cut=3, label="engine_mount")
    m.box(PLATE, (22, 21, 32), (31, 29, 37), bevel=0.5, cut=2, label="rear_shroud")
    m.box(PLATE, (22, 21, 47), (31, 29, 52), bevel=0.5, cut=2, label="rear_shroud")
    m.role = 3
    m.cylinder(GRAPHITE, 0, 20, 31, 26, 42, 4.65, 16, 0.4, "main_engine")
    m.cylinder(ENERGY, 0, 19.7, 20.4, 26, 42, 2.3, 16, 0.12, "engine_terminal")
    m.role = 1
    for i in range(7):
        x = 20.5 + i * 1.45
        m.cylinder(COPPER if i % 2 else STEEL, 0, x, x + 0.42, 26, 42, 5.35, 12, 0.08, "engine_cooling_fin")
    m.role = 3
    m.cylinder(GRAPHITE, 0, 21, 31, 26, 42, 3.2, 12, 0.2, "main_engine_core")
    m.role = 1
    for i in range(6):
        z = 34 + i * 3.1
        m.box(SLATE, (23, 30.5, z), (30, 33.8, z + 0.55), bevel=0.12, label="heat_exchanger_fin")
    for z in (35, 49):
        m.tube(COPPER, (23, 23, z), (31, 23, z), 0.48, 8)
        m.tube(ALLOY, (25, 30, z), (32, 32, z), 0.36, 8)

    m.member("azimuth_crown", parent="chassis", pads=4, faces=8, hold=None)
    _ring_y(m, GRAPHITE, 44, 42, 30, 32, 10, 14.5, 12)
    _ring_y(m, PLATE, 44, 42, 32, 34, 10, 14.5, 12)
    for i in range(6):
        a = 2 * pi * i / 6
        m.bolt(1, 33.8, 1, 42 + 13.2 * sin(a), 44 + 13.2 * cos(a), 0.25, ALLOY)

    for index, (hip, knee, ankle, support, phase) in enumerate(LEG_LAYOUT, 1):
        _make_leg(m, index, hip, knee, ankle, support, phase)

    _raise_root(m, 5)
    _build_turret(m)
    return m
