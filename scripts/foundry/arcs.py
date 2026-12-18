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

TAU = 2.0 * pi


def _scaled(outline, factor):
    cx = sum(p[0] for p in outline) / len(outline)
    cy = sum(p[1] for p in outline) / len(outline)
    return [(cx + (x - cx) * factor, cy + (y - cy) * factor) for x, y in outline]


def _frustum_y(f, mat, xc, zc, y0, y1, r0, r1, sides=12, label="vault"):
    def ring(y, r):
        return [
            (
                xc + r * cos(TAU * (i + 0.5) / sides),
                y,
                zc + r * sin(TAU * (i + 0.5) / sides),
            )
            for i in range(sides)
        ]

    a = ring(y0, r0)
    b = ring(y1, r1)
    faces = [a, b]
    faces.extend(
        [a[i - 1], a[i], b[i], b[i - 1]] for i in range(sides)
    )
    f.add(mat, faces, label)


def _annular_frustum_sector(
    f,
    mat,
    xc,
    zc,
    y0,
    y1,
    inner0,
    outer0,
    inner1,
    outer1,
    a,
    b,
    label="resonator_shell",
):
    def ring(y, inner, outer):
        return [
            (xc + inner * cos(a), y, zc + inner * sin(a)),
            (xc + outer * cos(a), y, zc + outer * sin(a)),
            (xc + outer * cos(b), y, zc + outer * sin(b)),
            (xc + inner * cos(b), y, zc + inner * sin(b)),
        ]

    lower = ring(y0, inner0, outer0)
    upper = ring(y1, inner1, outer1)
    faces = [lower, upper]
    faces.extend(
        [lower[i - 1], lower[i], upper[i], upper[i - 1]]
        for i in range(4)
    )
    f.add(mat, faces, label)


def _radial_plate(
    f,
    mat,
    cx,
    cy,
    z0,
    z1,
    r0,
    r1,
    angle,
    w0,
    w1,
    bevel=0,
    label="radial_spoke",
):
    ca = cos(angle)
    sa = sin(angle)

    def point(r, w):
        return (cx + r * ca - w * sa, cy + r * sa + w * ca)

    outline = [
        point(r0, -w0),
        point(r1, -w1),
        point(r1, w1),
        point(r0, w0),
    ]
    f.extrusion(mat, 2, z0, z1, outline, bevel, label)


def _vertical_joint(f, mat, p, radius=1.55, halfheight=1.25):
    x, y, z = p
    f.cylinder(
        mat,
        1,
        y - halfheight,
        y + halfheight,
        z,
        x,
        radius,
        8,
        bevel=0.18,
        label="knuckle",
    )


def _pryaha_base(m):
    m.member(m.base)
    m.box(
        GRAPHITE,
        (6, 9, 27),
        (50, 14, 57),
        bevel=0.8,
        cut=5,
        axis=1,
        label="open_spine_deck",
    )
    m.box(
        SLATE,
        (12, 6, 34),
        (44, 11, 50),
        bevel=0.7,
        cut=3,
        axis=1,
        label="load_keel",
    )
    m.box(
        GRAPHITE,
        (23, 12, 37),
        (33, 14, 47),
        bevel=0.25,
        cut=1,
        label="core_lower_cradle",
    )
    m.box(
        IVORY,
        (23, 20, 37),
        (33, 23, 47),
        bevel=0.45,
        cut=2,
        label="core_upper_cradle",
    )
    m.box(GRAPHITE, (23, 14, 37), (25, 20, 47), bevel=0.25, label="core_port_wall")
    m.box(GRAPHITE, (31, 14, 37), (33, 20, 47), bevel=0.25, label="core_starboard_wall")
    m.box(STEEL, (25, 14, 37), (31, 20, 39), bevel=0.2, label="core_aft_bulkhead")
    m.box(STEEL, (25, 14, 45), (31, 20, 47), bevel=0.2, label="core_fore_bulkhead")
    m.box(
        PLATE,
        (24, 22.8, 38),
        (32, 24, 46),
        bevel=0.3,
        cut=2,
        label="core_armour_signature",
    )

    for zc in (20.5, 63.5):
        m.box(
            GRAPHITE,
            (22, 12, zc - 5),
            (34, 16, zc + 5),
            bevel=0.45,
            cut=1.5,
            label="spool_saddle",
        )
        for x in (24, 29):
            for z in (zc - 3.5, zc + 0.5):
                m.box(
                    STEEL,
                    (x, 15.6, z),
                    (x + 3, 18, z + 3),
                    bevel=0.16,
                    label="isolated_spool_contact",
                )
        if zc < 40:
            m.box(GRAPHITE, (22, 11, 23), (34, 15, 30), bevel=0.35, label="port_saddle_root")
        else:
            m.box(GRAPHITE, (22, 11, 54), (34, 15, 61), bevel=0.35, label="starboard_saddle_root")

    for z0, z1 in ((28, 34), (50, 56)):
        m.box(
            PLATE,
            (11, 13.8, z0),
            (45, 15.2, z1),
            bevel=0.35,
            cut=2,
            label="deck_team_panel",
        )
        for x in (14, 23, 33, 42):
            m.bolt(1, 15.2, 1, z0 + 2.8, x, 0.2)

    for x in (9, 47):
        m.box(
            IVORY,
            (x - 2, 13.5, 35),
            (x + 2, 18, 49),
            bevel=0.4,
            cut=1,
            axis=0,
            label="sloped_bulkhead",
        )

    for i in range(10):
        x = 10 + i * 4
        m.box(
            STEEL,
            (x, 8, 33.5),
            (x + 0.8, 12, 35),
            bevel=0.12,
            label="keel_heat_fin",
        )
        m.box(
            STEEL,
            (x, 8, 49),
            (x + 0.8, 12, 50.5),
            bevel=0.12,
            label="keel_heat_fin",
        )

    for z in (36, 48):
        m.tube(COPPER, (9, 15.2, z), (46, 15.2, z), 0.34, 6)
    for x in (16, 28, 40):
        m.tube(STEEL, (x, 8, 34), (x, 8, 50), 0.55, 6)


def _pryaha_runner(m, name, z0):
    m.member(name, parent=m.base, pads=2, faces=20)
    m.box(
        RUBBER,
        (4, 0, z0),
        (52, 3, z0 + 10),
        bevel=0.75,
        cut=2,
        axis=0,
        label="ground_effect_skid",
    )
    m.box(
        GRAPHITE,
        (6, 3, z0 + 0.6),
        (50, 7, z0 + 9.4),
        bevel=0.65,
        cut=1.5,
        axis=0,
        label="runner_backbone",
    )
    for x0, x1 in ((8, 25), (30, 48)):
        m.box(
            PLATE,
            (x0, 6.8, z0 + 1),
            (x1, 8, z0 + 9),
            bevel=0.35,
            cut=2,
            axis=0,
            label="runner_armour",
        )

    inner = 10.5 if z0 < 40 else 73.5
    far = 29 if z0 < 40 else 55
    rz0, rz1 = (26, 29) if z0 < 40 else (55, 58)
    for x in (15, 35):
        m.box(
            GRAPHITE,
            (x, 4.2, min(inner, far)),
            (x + 5, 7, max(inner, far)),
            bevel=0.35,
            cut=0.8,
            label="runner_outrigger",
        )
        m.box(
            GRAPHITE,
            (x, 5.5, rz0),
            (x + 5, 13, rz1),
            bevel=0.35,
            cut=0.8,
            label="runner_outrigger_riser",
        )
        m.cylinder(
            STEEL,
            1,
            5.5,
            10,
            z0 + 5,
            x + 2.5,
            1.55,
            10,
            bevel=0.2,
            label="suspension_ram",
        )

    m.role = 3
    for x in (16, 40):
        m.cylinder(
            ENERGY,
            1,
            0.8,
            4.5,
            z0 + 5,
            x,
            2.15,
            12,
            bevel=0.25,
            label="stowed_levitation_module",
        )
    m.role = 1

    outer_z = z0 + 0.6 if z0 < 40 else z0 + 9.4
    m.tube(ENERGY, (10, 4.2, outer_z), (46, 4.2, outer_z), 0.34, 6)
    m.tube(COPPER, (12, 5.25, outer_z), (44, 5.25, outer_z), 0.18, 6)

    for i in range(8):
        x = 9 + i * 5.3
        m.box(
            STEEL,
            (x, 6.8, z0 + 2),
            (x + 0.65, 8.65, z0 + 8),
            bevel=0.12,
            label="runner_exchange_fin",
        )
    for x in (10, 18, 34, 44):
        for z in (z0 + 2.2, z0 + 7.8):
            m.bolt(1, 8, 1, z, x, 0.19)


def _pryaha_spool(m, name, zc):
    m.member(name, parent=m.base, pads=4, faces=9)
    m.box(
        GRAPHITE,
        (24, 18, zc - 3.5),
        (32, 26, zc + 3.5),
        label="functional_axial_hub",
    )
    m.cylinder(
        STEEL,
        2,
        zc - 3.6,
        zc + 3.6,
        28,
        22,
        5.8,
        16,
        bevel=0.35,
        label="flux_axle",
    )
    for z0, z1 in ((zc - 5, zc - 3.5), (zc + 3.5, zc + 5)):
        m.cylinder(
            COPPER,
            2,
            z0,
            z1,
            28,
            22,
            6.4,
            16,
            bevel=0.35,
            label="axle_end_flange",
        )

    m.role = 3
    for i in range(16):
        a = TAU * (i + 0.5) / 16
        _radial_plate(
            m,
            ENERGY,
            28,
            22,
            zc - 1.5,
            zc + 2,
            3.8,
            12.2,
            a,
            0.55,
            0.85,
            bevel=0.12,
            label="energised_radial_spoke",
        )
    m.role = 1

    layers = (
        (-4.5, -2.3, 10.4, 14.6, PLATE),
        (-1.3, 1.8, 10.8, 15.6, GRAPHITE),
        (2.7, 4.8, 11.1, 15.0, IVORY),
    )
    for layer, (dz0, dz1, inner, outer, mat) in enumerate(layers):
        for i in range(16):
            a = TAU * (i + 0.17 * layer) / 16 + 0.018
            b = TAU * (i + 1 + 0.17 * layer) / 16 - 0.018
            m.arc(
                mat if (i + layer) % 4 else COPPER,
                28,
                22,
                zc + dz0,
                zc + dz1,
                inner,
                outer,
                a,
                b,
                bevel=0.16,
            )

    for i in range(16):
        a = TAU * (i + 0.55) / 16
        _radial_plate(
            m,
            PLATE if i % 2 else STEEL,
            28,
            22,
            zc - 3.2,
            zc + 3.6,
            13.0,
            16.3,
            a,
            0.62,
            0.85,
            bevel=0.13,
            label="folded_flux_bridge",
        )

    m.role = 3
    for i in range(12):
        a = TAU * i / 12 + 0.04
        b = TAU * (i + 0.72) / 12
        p = (28 + 14.1 * cos(a), 22 + 14.1 * sin(a), zc + 4.65)
        q = (28 + 14.1 * cos(b), 22 + 14.1 * sin(b), zc + 4.65)
        m.tube(ENERGY, p, q, 0.34, 6)
    m.role = 1

    for i in range(16):
        a = TAU * (i + 0.75) / 16
        m.bolt(
            2,
            zc + 4.8,
            1,
            28 + 13 * cos(a),
            22 + 13 * sin(a),
            0.2,
        )

    for i in range(8):
        a = TAU * (i + 0.25) / 8
        x = 28 + 13.2 * cos(a)
        y = 22 + 13.2 * sin(a)
        m.cylinder(
            COPPER,
            2,
            zc - 5.2,
            zc - 4.0,
            x,
            y,
            0.72,
            8,
            bevel=0.12,
            label="flux_capacitor",
        )
        m.role = 3
        m.cylinder(
            DISPLAY,
            2,
            zc + 4.1,
            zc + 5.45,
            x,
            y,
            0.48,
            8,
            bevel=0.1,
            label="thread_guide_jewel",
        )
        m.role = 1


def _pryaha_fork(m, name, spool, zc):
    m.member(name, parent=spool, pads=1, faces=12)
    m.cylinder(
        GRAPHITE,
        2,
        zc - 2.4,
        zc + 2.4,
        28,
        35,
        2.25,
        12,
        bevel=0.25,
        label="fork_root",
    )
    m.tube(STEEL, (28, 34.5, zc), (28, 41, zc), 1.5, 8)
    m.cylinder(COPPER, 2, zc - 1.7, zc + 1.7, 28, 41, 1.8, 10, bevel=0.2)

    left = [(18, 37), (14, 45), (18, 49), (24, 46), (25, 40)]
    right = [(38, 37), (42, 45), (38, 49), (32, 46), (31, 40)]
    for outline, tip in (
        (left, (18, 45, zc)),
        (right, (38, 45, zc)),
    ):
        m.tube(STEEL, (28, 41, zc), tip, 1.15, 6)
        m.extrusion(
            PLATE,
            2,
            zc - 1.1,
            zc + 1.1,
            outline,
            bevel=0.22,
            label="airborne_spinner_fin",
        )
        m.role = 3
        m.extrusion(
            ENERGY,
            2,
            zc + 1.02,
            zc + 1.32,
            _scaled(outline, 0.57),
            bevel=0.08,
            label="fin_luminous_inlay",
        )
        m.role = 1
        m.cylinder(
            COPPER,
            2,
            zc - 1.35,
            zc + 1.35,
            tip[0],
            tip[1],
            1.35,
            10,
            bevel=0.18,
            label="fin_root_collar",
        )

    for x in (27, 29):
        for y in (34.3, 35.7):
            m.bolt(2, zc + 2.4, 1, x, y, 0.17)


def _pryaha_energy_arm(m, name, z_outer, z_start):
    m.member(name, parent=m.base, pads=1, faces=16)
    points = [
        (12, 12, z_start),
        (9, 23, z_outer + 5 if z_outer < 40 else z_outer - 5),
        (13, 36, z_outer),
        (23, 43, z_outer),
    ]
    for p, q in zip(points, points[1:]):
        m.tube(GRAPHITE, p, q, 1.3, 6)
    for p in points[1:-1]:
        _vertical_joint(m, STEEL, p, 1.6, 1.4)

    m.role = 3
    shifted = [(x + 0.75, y, z) for x, y, z in points]
    for p, q in zip(shifted, shifted[1:]):
        m.tube(ENERGY, p, q, 0.43, 6)
    m.role = 1

    fin = [(12, 34), (10, 40), (17, 46), (23, 43), (20, 38)]
    m.extrusion(
        IVORY,
        2,
        z_outer - 0.8,
        z_outer + 0.8,
        fin,
        bevel=0.18,
        label="energy_arm_sail",
    )
    for i in range(5):
        y = 35.5 + i * 1.4
        x = 13 + i * 1.6
        m.box(
            COPPER,
            (x, y, z_outer - 1.25),
            (x + 0.65, y + 0.65, z_outer + 1.25),
            bevel=0.12,
            label="arm_clamp",
        )


def _pryaha_engine(m, name, zc):
    m.member(name, parent=m.base, pads=2, faces=12)
    m.box(
        GRAPHITE,
        (3, 13, zc - 5),
        (14, 24, zc + 5),
        bevel=0.8,
        cut=1.8,
        axis=0,
        label="propulsion_cradle",
    )
    for z in (zc - 4, zc + 1):
        m.box(STEEL, (8, 13, z), (12, 15, z + 3), bevel=0.25, label="engine_mount")

    m.role = 3
    m.cylinder(
        ENERGY,
        0,
        1,
        15,
        18.5,
        zc,
        4.1,
        16,
        bevel=0.45,
        label="main_propulsion_core",
    )
    m.cylinder(
        DISPLAY,
        0,
        0.3,
        1.25,
        18.5,
        zc,
        2.65,
        16,
        bevel=0.22,
        label="exhaust_iris",
    )
    m.role = 1
    m.cylinder(
        COPPER,
        0,
        1.1,
        2.4,
        18.5,
        zc,
        4.7,
        16,
        bevel=0.25,
        label="exhaust_compression_ring",
    )

    for i in range(10):
        x = 4 + i
        m.box(
            STEEL,
            (x, 23.6, zc - 4),
            (x + 0.45, 26, zc + 4),
            bevel=0.1,
            label="engine_heat_fin",
        )
    for z in (zc - 3, zc + 3):
        m.tube(COPPER, (4, 22.5, z), (14, 15, z), 0.38, 6)
        m.tube(ENERGY, (5, 23.2, z), (13, 16, z), 0.24, 6)
    for i in range(8):
        a = TAU * i / 8
        m.bolt(
            0,
            1.1,
            -1,
            18.5 + 3.5 * cos(a),
            zc + 3.5 * sin(a),
            0.18,
        )


def _pryaha_sensor(m):
    m.member("sensor_prow", parent=m.base, pads=2, faces=12)
    for z in (38, 44):
        m.box(STEEL, (45, 13.5, z), (50, 16, z + 2), bevel=0.25, label="sensor_foot")
    m.box(
        IVORY,
        (44, 14, 36),
        (54, 22, 48),
        bevel=0.75,
        cut=3,
        axis=0,
        label="sensor_faceted_prow",
    )
    m.box(PLATE, (46, 21.5, 37), (53, 23.5, 47), bevel=0.35, cut=2, axis=0)
    m.role = 5
    for z in (40, 44):
        m.cylinder(
            GLASS,
            0,
            52.5,
            55.2,
            18,
            z,
            1.65,
            12,
            bevel=0.22,
            label="stereo_optic",
        )
        m.cylinder(
            DISPLAY,
            0,
            55.1,
            55.5,
            18,
            z,
            0.92,
            12,
            bevel=0.1,
            label="optic_pupil",
        )
    m.role = 1
    for z in (39, 45):
        m.tube(COPPER, (48, 22.8, z), (53, 22.8, z), 0.25, 6)
    for x in (47, 51):
        m.bolt(1, 23.5, 1, 42, x, 0.18)


def _build_pryaha():
    m = Model(
        "PryahaT4",
        size=(56, 50, 84),
        mm=200,
        core=(25, 14, 39, 6),
        split=0,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    _pryaha_base(m)
    _pryaha_runner(m, "port_runner", 3)
    _pryaha_runner(m, "starboard_runner", 71)
    _pryaha_spool(m, "left_spool", 20.5)
    _pryaha_spool(m, "right_spool", 63.5)
    _pryaha_fork(m, "left_fork", "left_spool", 20.5)
    _pryaha_fork(m, "right_fork", "right_spool", 63.5)
    _pryaha_energy_arm(m, "left_energy_arm", 8, 30)
    _pryaha_energy_arm(m, "right_energy_arm", 76, 54)
    _pryaha_engine(m, "port_engine", 35)
    _pryaha_engine(m, "starboard_engine", 49)
    _pryaha_sensor(m)
    return m.validate()


def _kupel_base(m):
    m.member(m.base)
    m.box(
        GRAPHITE,
        (14, 8, 17),
        (62, 13, 51),
        bevel=0.9,
        cut=5,
        axis=1,
        label="processional_deck",
    )
    m.box(
        SLATE,
        (27, 5, 25),
        (49, 9, 43),
        bevel=0.65,
        cut=4,
        axis=1,
        label="hydraulic_keel",
    )

    m.box(GRAPHITE, (33, 12, 29), (43, 14, 39), bevel=0.25, cut=1, label="core_floor")
    m.box(IVORY, (33, 20, 29), (43, 23, 39), bevel=0.45, cut=2, label="core_canopy")
    m.box(GRAPHITE, (33, 14, 29), (35, 20, 39), bevel=0.25, label="core_aft_wall")
    m.box(GRAPHITE, (41, 14, 29), (43, 20, 39), bevel=0.25, label="core_fore_wall")
    m.box(COPPER, (35, 14, 29), (41, 20, 31), bevel=0.2, label="core_port_bulkhead")
    m.box(COPPER, (35, 14, 37), (41, 20, 39), bevel=0.2, label="core_starboard_bulkhead")
    m.box(PLATE, (34, 22.8, 30), (42, 24, 38), bevel=0.3, cut=2, label="canopy_team_crest")

    for x0, x1 in ((18, 33), (43, 58)):
        m.box(
            IVORY,
            (x0, 12.8, 20),
            (x1, 15, 30),
            bevel=0.35,
            cut=2,
            label="ivory_deck_inlay",
        )
        m.box(
            PLATE,
            (x0, 12.8, 38),
            (x1, 15, 48),
            bevel=0.35,
            cut=2,
            label="team_deck_inlay",
        )

    for xc, zc in ((25, 25), (25, 42), (50, 25), (50, 42)):
        for side in (-1, 1):
            xp = xc + side * 10.2
            m.box(
                GRAPHITE,
                (xp - 1.8, 11, zc - 2.8),
                (xp + 1.8, 16, zc + 2.8),
                bevel=0.4,
                cut=0.8,
                label="yoke_foundation",
            )

    for x in (20, 25, 30, 46, 51, 56):
        for z in (24, 44):
            m.bolt(1, 15, 1, z, x, 0.2)
    for x in range(18, 59, 4):
        m.box(
            STEEL,
            (x, 8.5, 16),
            (x + 0.7, 14.5, 18),
            bevel=0.12,
            label="port_deck_exchanger",
        )
        m.box(
            STEEL,
            (x, 8.5, 50),
            (x + 0.7, 14.5, 52),
            bevel=0.12,
            label="starboard_deck_exchanger",
        )

    for z in (22, 46):
        m.tube(COPPER, (17, 15.2, z), (59, 15.2, z), 0.35, 6)
        m.tube(ENERGY, (20, 15.65, z), (56, 15.65, z), 0.22, 6)
    for x in (31, 38, 45):
        m.tube(STEEL, (x, 6, 26), (x, 6, 42), 0.6, 6)


def _kupel_runner(m, name, x0, x1, z0):
    m.member(name, parent=m.base, pads=2, faces=16)
    mid = (x0 + x1) * 0.5
    m.box(
        RUBBER,
        (x0, 0, z0),
        (x1, 3, z0 + 10),
        bevel=0.8,
        cut=2.2,
        axis=0,
        label="sinter_carrier_skid",
    )
    m.box(
        GRAPHITE,
        (x0 + 2, 3, z0 + 0.6),
        (x1 - 2, 7, z0 + 9.4),
        bevel=0.6,
        cut=1.6,
        axis=0,
        label="runner_spine",
    )
    for xa, xb in ((x0 + 3, mid - 1), (mid + 1, x1 - 3)):
        m.box(
            PLATE,
            (xa, 6.8, z0 + 1),
            (xb, 8, z0 + 9),
            bevel=0.35,
            cut=1.8,
            axis=0,
            label="swept_runner_shell",
        )

    za, zb = (10, 22) if z0 < 30 else (46, 58)
    struts = (15, 22) if mid < 38 else (50, 57)
    for xa in struts:
        m.box(
            GRAPHITE,
            (xa, 5, za),
            (xa + 4, 10.5, zb),
            bevel=0.35,
            cut=0.8,
            label="runner_hydraulic_root",
        )

    m.role = 3
    for x in (x0 + 7, x1 - 7):
        m.cylinder(
            ENERGY,
            1,
            0.8,
            4.5,
            z0 + 5,
            x,
            2.1,
            12,
            bevel=0.25,
            label="recessed_lift_module",
        )
    m.role = 1

    for x in (mid - 4, mid + 4):
        m.cylinder(
            STEEL,
            1,
            5.5,
            10.5,
            z0 + 5,
            x,
            1.45,
            10,
            bevel=0.2,
            label="runner_suspension",
        )

    outer_z = z0 + 0.6 if z0 < 30 else z0 + 9.4
    m.tube(ENERGY, (x0 + 5, 4.2, outer_z), (x1 - 5, 4.2, outer_z), 0.34, 6)
    m.tube(COPPER, (x0 + 7, 5.1, outer_z), (x1 - 7, 5.1, outer_z), 0.2, 6)

    for i in range(6):
        x = x0 + 5 + i * (x1 - x0 - 10) / 5
        m.box(
            STEEL,
            (x - 0.3, 6.8, z0 + 2),
            (x + 0.3, 8.7, z0 + 8),
            bevel=0.1,
            label="runner_cooling_louvre",
        )
    for x in (x0 + 5, mid - 3, mid + 3, x1 - 5):
        for z in (z0 + 2.2, z0 + 7.8):
            m.bolt(1, 8, 1, z, x, 0.18)


def _kupel_yoke(m, name, xc, zc, variant):
    m.member(name, parent=m.base, pads=2, faces=16)
    for side in (-1, 1):
        xp = xc + side * 10.2
        m.box(
            GRAPHITE,
            (xp - 1.5, 13, zc - 2.5),
            (xp + 1.5, 20, zc + 2.5),
            bevel=0.4,
            cut=0.6,
            label="hydraulic_pedestal",
        )
        m.cylinder(
            STEEL,
            1,
            16,
            25,
            zc,
            xp,
            1.7,
            12,
            bevel=0.28,
            label="hydraulic_ram",
        )

        p0 = (xp, 20, zc)
        p1 = (xp, 39, zc)
        p2 = (xc + side * 8.2, 47, zc)
        p3 = (xc + side * 3.5, 52, zc)
        p4 = (xc, 52.5, zc)
        for p, q in zip((p0, p1, p2, p3), (p1, p2, p3, p4)):
            m.tube(IVORY, p, q, 1.35, 8)
        for p in (p1, p2, p3):
            _vertical_joint(m, COPPER, p, 1.6, 1.25)

        m.tube(
            PLATE,
            (xc + side * 9.45, 42, zc),
            (xc + side * 8.7, 45, zc),
            1.62,
            8,
        )
        m.tube(
            ENERGY,
            (xp, 24, zc + 1.05),
            (xp, 39, zc + 1.05),
            0.28,
            6,
        )
        for dz in (-1.85, 1.85):
            m.bolt(1, 20, 1, zc + dz, xp, 0.2)

    m.box(
        GRAPHITE,
        (xc - 3, 51, zc - 2),
        (xc + 3, 54, zc + 2),
        bevel=0.4,
        cut=0.8,
        label="suspension_crosshead",
    )
    m.cylinder(
        COPPER,
        1,
        50.5,
        54.5,
        zc,
        xc,
        1.9,
        12,
        bevel=0.25,
        label="crown_bearing",
    )
    for dx in (-2.15, 2.15):
        m.bolt(1, 54, 1, zc, xc + dx, 0.2)
    if variant % 2:
        m.tube(ORANGE, (xc - 2, 53.8, zc), (xc + 2, 53.8, zc), 0.24, 6)


def _kupel_bell(m, name, yoke, xc, zc):
    m.member(name, parent=yoke, pads=1, faces=12)
    _frustum_y(m, COPPER, xc, zc, 39.5, 44, 7.0, 5.4, 16, "solid_acoustic_vault")
    _frustum_y(m, COPPER, xc, zc, 44, 48.5, 5.4, 3.8, 16, "upper_bell_vault")
    _frustum_y(m, COPPER, xc, zc, 48.5, 50, 3.8, 2.8, 12, "bell_crown")
    m.cylinder(
        STEEL,
        1,
        49.4,
        52.4,
        zc,
        xc,
        1.45,
        12,
        bevel=0.2,
        label="bell_suspension_pin",
    )

    for i in range(12):
        a = TAU * i / 12 + 0.012
        b = TAU * (i + 1) / 12 - 0.012
        _annular_frustum_sector(
            m,
            COPPER,
            xc,
            zc,
            29,
            40.0,
            6.5,
            7.9,
            5.5,
            7.0,
            a,
            b,
        )
        _annular_frustum_sector(
            m,
            ORANGE if i % 3 == 0 else COPPER,
            xc,
            zc,
            27.5,
            29.4,
            6.8,
            8.3,
            6.5,
            7.9,
            a,
            b,
            "bell_sound_lip",
        )

    for i in range(6):
        a = TAU * i / 6
        p = (xc + 7.75 * cos(a), 29.1, zc + 7.75 * sin(a))
        q = (xc + 6.85 * cos(a), 39.6, zc + 6.85 * sin(a))
        m.tube(IVORY, p, q, 0.34, 6)

    m.role = 3
    for i in range(8):
        a = TAU * (i + 0.5) / 8
        m.cylinder(
            ENERGY,
            1,
            44.2,
            46.1,
            zc + 4.9 * sin(a),
            xc + 4.9 * cos(a),
            0.46,
            8,
            bevel=0.1,
            label="acoustic_vault_jewel",
        )
    m.role = 1

    m.tube(STEEL, (xc, 33.5, zc), (xc, 40, zc), 0.85, 8)
    m.cylinder(
        COPPER,
        1,
        31,
        34,
        zc,
        xc,
        1.55,
        12,
        bevel=0.35,
        label="suspended_clapper",
    )
    for i in range(4):
        a = TAU * (i + 0.5) / 4
        m.bolt(1, 50, 1, zc + 1.9 * sin(a), xc + 1.9 * cos(a), 0.17)


def _kupel_engine(m, name, zc):
    m.member(name, parent=m.base, pads=2, faces=16)
    m.box(
        GRAPHITE,
        (4, 11, zc - 5),
        (19, 23, zc + 5),
        bevel=0.8,
        cut=1.8,
        axis=0,
        label="turbine_cradle",
    )
    if zc < 34:
        mounts = ((14.5, 16.8, 15, 22), (17.5, 19.5, 15, 21))
    else:
        mounts = ((14.5, 16.8, 46, 53), (17.5, 19.5, 47, 53))
    for x0, x1, z0, z1 in mounts:
        m.box(STEEL, (x0, 10.5, z0), (x1, 14, z1), bevel=0.25, label="turbine_mount")

    m.role = 3
    m.cylinder(
        ENERGY,
        0,
        1,
        20,
        17.5,
        zc,
        4.6,
        16,
        bevel=0.45,
        label="propulsion_turbine",
    )
    m.cylinder(
        DISPLAY,
        0,
        0.35,
        1.3,
        17.5,
        zc,
        3.1,
        16,
        bevel=0.25,
        label="turbine_exhaust",
    )
    m.role = 1
    m.cylinder(
        COPPER,
        0,
        1.1,
        2.5,
        17.5,
        zc,
        5.15,
        16,
        bevel=0.28,
        label="turbine_stator_ring",
    )

    for i in range(10):
        x = 5 + i * 1.25
        m.box(
            STEEL,
            (x, 22.6, zc - 4),
            (x + 0.5, 25.5, zc + 4),
            bevel=0.1,
            label="turbine_heat_louvre",
        )
    for z in (zc - 3, zc + 3):
        m.tube(COPPER, (5, 22.5, z), (18, 15, z), 0.4, 6)
        m.tube(ENERGY, (6, 23.1, z), (18, 16, z), 0.24, 6)
    for i in range(8):
        a = TAU * i / 8
        m.bolt(
            0,
            1.1,
            -1,
            17.5 + 4 * cos(a),
            zc + 4 * sin(a),
            0.18,
        )


def _kupel_sensor(m):
    m.member("sensor_prow", parent=m.base, pads=2, faces=16)
    for z in (30, 36):
        m.box(STEEL, (58, 10, z), (65, 17, z + 2), bevel=0.3, label="prow_support")
    m.box(
        IVORY,
        (62, 15, 28),
        (74, 26, 40),
        bevel=0.8,
        cut=3,
        axis=0,
        label="processional_sensor_prow",
    )
    m.box(
        PLATE,
        (63, 24.5, 29),
        (74.5, 27.5, 39),
        bevel=0.4,
        cut=2,
        axis=0,
        label="prow_team_crest",
    )
    m.role = 5
    for z in (31.5, 36.5):
        m.cylinder(
            GLASS,
            0,
            72.5,
            75.4,
            21,
            z,
            1.7,
            12,
            bevel=0.22,
            label="acoustic_range_optic",
        )
        m.cylinder(
            DISPLAY,
            0,
            75.25,
            75.7,
            21,
            z,
            0.95,
            12,
            bevel=0.1,
            label="acoustic_optic_pupil",
        )
    m.role = 1
    for x in (65, 69, 73):
        m.bolt(1, 27.5, 1, 34, x, 0.19)
    m.tube(COPPER, (63, 26.8, 30.8), (73, 26.8, 30.8), 0.25, 6)
    m.tube(COPPER, (63, 26.8, 37.2), (73, 26.8, 37.2), 0.25, 6)


def _kupel_spire(m):
    m.member("resonance_spire", parent=m.base, pads=2, faces=16)
    for x in (34, 40):
        m.box(GRAPHITE, (x, 22, 31), (x + 2, 27, 37), bevel=0.3, label="spire_foot")
    _frustum_y(m, IVORY, 38, 34, 23, 35, 4.2, 2.5, 12, "spire_pedestal")
    _frustum_y(m, COPPER, 38, 34, 35, 40, 2.5, 3.2, 12, "spire_resonance_chamber")

    m.role = 3
    _frustum_y(m, ENERGY, 38, 34, 38, 47, 1.6, 0.85, 8, "sinter_field_jewel")
    m.role = 1

    for x in (35.5, 40.5):
        m.tube(GRAPHITE, (x, 38, 34), (x, 53, 34), 0.85, 6)
        m.tube(IVORY, (x, 53, 34), (38, 56.5, 34), 0.9, 8)
        m.cylinder(COPPER, 1, 47, 49, 34, x, 1.1, 10, bevel=0.18)
    m.cylinder(DISPLAY, 1, 54.5, 57, 34, 38, 0.95, 8, bevel=0.15, label="spire_beacon")
    for i in range(8):
        a = TAU * (i + 0.5) / 8
        m.bolt(1, 40, 1, 34 + 2.4 * sin(a), 38 + 2.4 * cos(a), 0.16)


def _build_kupel():
    m = Model(
        "KupelT4",
        size=(76, 58, 68),
        mm=200,
        core=(35, 14, 31, 6),
        split=0,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    _kupel_base(m)
    _kupel_runner(m, "aft_port_runner", 3, 29, 3)
    _kupel_runner(m, "aft_starboard_runner", 3, 29, 55)
    _kupel_runner(m, "fore_port_runner", 47, 73, 3)
    _kupel_runner(m, "fore_starboard_runner", 47, 73, 55)

    for i, (xc, zc) in enumerate(((25, 25), (25, 42), (50, 25), (50, 42))):
        yoke = f"bell_{i}_yoke"
        bell = f"bell_{i}"
        _kupel_yoke(m, yoke, xc, zc, i)
        _kupel_bell(m, bell, yoke, xc, zc)

    _kupel_engine(m, "port_turbine", 12)
    _kupel_engine(m, "starboard_turbine", 56)
    _kupel_sensor(m)
    _kupel_spire(m)
    return m.validate()


def build(kind):
    if kind == "PryahaT4":
        return _build_pryaha()
    if kind == "KupelT4":
        return _build_kupel()
    raise ValueError(f"unknown arc support machine: {kind}")
