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


LEG_LAYOUT = (
    ("front_left", (28, 19, 9), (32, 12, 4), (33, 3, 3), 2, 0, -1, 1),
    ("front_right", (29, 18, 33), (34, 11, 38), (33, 3, 39), 0, 50, 1, 1),
    ("rear_left", (13, 18, 9), (8, 13, 3), (7, 3, 3), 3, 50, -1, -1),
    ("rear_right", (13, 19, 33), (9, 12, 39), (8, 3, 39), 1, 0, 1, -1),
)


def _unit(v):
    length = sqrt(sum(c * c for c in v))
    return tuple(c / length for c in v)


def _cross(a, b):
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def _beam(f, mat, p, q, r0, r1=None, sides=6, label="beam"):
    if r1 is None:
        r1 = r0
    d = tuple(b - a for a, b in zip(p, q))
    ref_axis = min(range(3), key=lambda k: abs(d[k]))
    ref = tuple(1.0 if k == ref_axis else 0.0 for k in range(3))
    u = _unit(_cross(d, ref))
    v = _unit(_cross(d, u))

    def ring(origin, radius):
        return [
            tuple(
                origin[k]
                + radius
                * (
                    u[k] * cos(i * 2.0 * pi / sides)
                    + v[k] * sin(i * 2.0 * pi / sides)
                )
                for k in range(3)
            )
            for i in range(sides)
        ]

    a = ring(p, r0)
    b = ring(q, r1)
    faces = [a, b]
    faces.extend(
        [a[i - 1], a[i], b[i], b[i - 1]] for i in range(sides)
    )
    f.add(mat, faces, label)


def _along(p, q, t, offset=(0.0, 0.0, 0.0)):
    return tuple(
        a + (b - a) * t + shift
        for a, b, shift in zip(p, q, offset)
    )


def _polar(cy, cz, radius, angle):
    return cy + radius * cos(angle), cz + radius * sin(angle)


def _lerp2(a, b, t):
    return a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t


def _kite(cy, cz, angle, inner, side, outer, spread):
    return [
        _polar(cy, cz, inner, angle),
        _polar(cy, cz, side, angle - spread),
        _polar(cy, cz, outer, angle),
        _polar(cy, cz, side, angle + spread),
    ]


def _petal(m, angle, outer, x0, x1):
    cy, cz = 32.0, 21.0
    x_mid = (x0 + x1) * 0.5
    inner_pt = _polar(cy, cz, 4.55, angle)
    for start_x, end_x, start_r in (
        (25.0, x0 + 0.8, 2.5),
        (35.0, x1 - 0.8, 3.6),
    ):
        root_yz = _polar(cy, cz, start_r, angle)
        root_p = (start_x, root_yz[0], root_yz[1])
        root_q = (end_x, inner_pt[0], inner_pt[1])
        _beam(
            m,
            GRAPHITE,
            root_p,
            root_q,
            0.95,
            0.9,
            6,
            "petal_root",
        )
        _beam(
            m,
            COPPER,
            _along(root_p, root_q, 0.48),
            _along(root_p, root_q, 0.58),
            1.12,
            1.12,
            6,
            "petal_root_ring",
        )

    v_in = _polar(cy, cz, 4.8, angle)
    v_l = _polar(cy, cz, 7.5, angle - 0.30)
    v_r = _polar(cy, cz, 7.5, angle + 0.30)
    v_out = _polar(cy, cz, outer, angle)

    m.extrusion(
        IVORY,
        0,
        x0,
        x1,
        _kite(cy, cz, angle, 4.8, 7.5, outer, 0.30),
        0.18,
        "porcelain_petal",
    )

    rib_tip = outer - 0.6
    rib_side = min(7.0, (5.0 + rib_tip) * 0.5 / cos(0.25))
    m.extrusion(
        GRAPHITE,
        0,
        x0 - 0.35,
        x0 + 0.25,
        _kite(cy, cz, angle, 5.0, rib_side, rib_tip, 0.25),
        0.08,
        "petal_back_rib",
    )

    inlay_tip = outer - 1.1
    inlay_side = min(7.1, (5.7 + inlay_tip) * 0.5 / cos(0.23))
    m.extrusion(
        PLATE,
        0,
        x1 - 0.18,
        x1 + 0.24,
        _kite(cy, cz, angle, 5.7, inlay_side, inlay_tip, 0.23),
        0.06,
        "petal_inlay",
    )

    vein_inner = min(6.3, outer - 2.65)
    vein_tip = outer - 1.55
    vein_side = min(7.0, (vein_inner + vein_tip) * 0.5 / cos(0.12))
    m.extrusion(
        GLASS,
        0,
        x1 + 0.12,
        x1 + 0.42,
        _kite(cy, cz, angle + 0.11, vein_inner, vein_side, vein_tip, 0.12),
        0.04,
        "iridescent_vein",
    )
    m.extrusion(
        ENERGY,
        0,
        x1 + 0.32,
        x1 + 0.68,
        _kite(
            cy,
            cz,
            angle - 0.06,
            outer - 2.2,
            outer - 1.75,
            outer - 1.0,
            0.10,
        ),
        0.03,
        "petal_jewel",
    )

    for v_side in (v_l, v_r):
        fp0 = _lerp2(v_in, v_side, 0.45)
        fp1 = _lerp2(v_side, v_out, 0.55)
        _beam(
            m,
            COPPER,
            (x_mid + 0.35, fp0[0], fp0[1]),
            (x1 + 0.08, fp1[0], fp1[1]),
            0.26,
            0.18,
            4,
            "petal_filigree_rib",
        )
        bp = _lerp2(v_in, v_side, 0.65)
        _beam(
            m,
            COPPER,
            (x1 - 0.12, bp[0], bp[1]),
            (x1 + 0.32, bp[0], bp[1]),
            0.30,
            0.22,
            6,
            "petal_jewel_bezel",
        )

    bar_a0 = _lerp2(v_in, v_l, 0.55)
    bar_b0 = _lerp2(v_in, v_r, 0.55)
    _beam(
        m,
        ALLOY,
        (x0 - 0.05, bar_a0[0], bar_a0[1]),
        (x0 - 0.05, bar_b0[0], bar_b0[1]),
        0.24,
        0.24,
        4,
        "petal_filigree_lattice",
    )
    bar_a1 = _lerp2(v_l, v_out, 0.22)
    bar_b1 = _lerp2(v_r, v_out, 0.22)
    _beam(
        m,
        ALLOY,
        (x0 - 0.05, bar_a1[0], bar_a1[1]),
        (x0 - 0.05, bar_b1[0], bar_b1[1]),
        0.22,
        0.22,
        4,
        "petal_filigree_lattice",
    )

    focus_pt = _polar(cy, cz, 5.55, angle)
    m.role = 5
    m.cylinder(
        OPTIC,
        0,
        x1 - 0.05,
        x1 + 0.46,
        focus_pt[0],
        focus_pt[1],
        0.36,
        6,
        0.04,
        "petal_focus_gem",
    )
    m.role = 1
    tip_pt = _polar(cy, cz, outer - 0.55, angle)
    _beam(
        m,
        ENERGY,
        (x1 - 0.10, tip_pt[0], tip_pt[1]),
        (x1 + 0.42, tip_pt[0], tip_pt[1]),
        0.26,
        0.16,
        6,
        "petal_tip_spark",
    )


def _build_pelvis(m):
    m.box(
        GRAPHITE,
        (12, 13, 12),
        (30, 16, 30),
        bevel=0.35,
        cut=3.5,
        axis=1,
        label="lower_keel",
    )
    m.box(
        GRAPHITE,
        (12, 22, 12),
        (30, 24, 30),
        bevel=0.3,
        cut=3.5,
        axis=1,
        label="upper_keel",
    )
    m.extrusion(
        IVORY,
        1,
        16.0,
        22.0,
        [
            (15.4, 14.0),
            (26.6, 14.0),
            (28.0, 15.4),
            (28.0, 16.0),
            (14.0, 16.0),
            (14.0, 15.4),
        ],
        0.15,
        "core_forward_wall",
    )
    m.extrusion(
        IVORY,
        1,
        16.0,
        22.0,
        [
            (14.0, 26.0),
            (28.0, 26.0),
            (28.0, 26.6),
            (26.6, 28.0),
            (15.4, 28.0),
            (14.0, 26.6),
        ],
        0.15,
        "core_aft_wall",
    )
    m.box(
        SLATE,
        (16, 16, 14),
        (26, 22, 16),
        bevel=0.15,
        cut=0.0,
        axis=1,
        label="core_port_wall",
    )
    m.box(
        SLATE,
        (16, 16, 26),
        (26, 22, 28),
        bevel=0.15,
        cut=0.0,
        axis=1,
        label="core_starboard_wall",
    )
    m.role = 3
    m.box(
        ENERGY,
        (16, 16, 16),
        (18, 22, 26),
        axis=1,
        label="pelvis_engine_aft",
    )
    m.box(
        ENERGY,
        (24, 16, 16),
        (26, 22, 26),
        axis=1,
        label="pelvis_engine_fore",
    )
    m.box(
        ENERGY,
        (18, 16, 16),
        (24, 22, 18),
        axis=1,
        label="pelvis_engine_port",
    )
    m.box(
        ENERGY,
        (18, 16, 24),
        (24, 22, 26),
        axis=1,
        label="pelvis_engine_starboard",
    )
    m.role = 1

    panels = (
        ((13.5, 17, 16), (14.5, 21, 26)),
        ((27.5, 17, 16), (28.5, 21, 26)),
        ((17, 17, 13.5), (25, 21, 14.5)),
        ((17, 17, 27.5), (25, 21, 28.5)),
    )
    for index, (lo, hi) in enumerate(panels):
        m.box(
            PLATE if index < 2 else IVORY,
            lo,
            hi,
            bevel=0.12,
            cut=1.0,
            axis=1,
            label="pelvis_armour",
        )

    for x in (15.0, 27.0):
        for z in (16.0, 26.0):
            kp = (x, 14.2, z)
            kq = (21.0, 14.2, 21.0)
            _beam(
                m,
                ALLOY,
                kp,
                kq,
                0.75,
                0.75,
                4,
                "keel_tension",
            )
            _beam(
                m,
                ENERGY,
                _along(kp, kq, 0.44),
                _along(kp, kq, 0.56),
                0.92,
                0.92,
                6,
                "keel_charge_ring",
            )

    m.role = 5
    for x, z in ((14.7, 14.7), (14.7, 27.3), (27.3, 14.7), (27.3, 27.3)):
        m.cylinder(
            OPTIC,
            1,
            18.2,
            19.8,
            z,
            x,
            0.62,
            6,
            0.06,
            "pelvis_beacon",
        )
    m.role = 1

    for x in (16.0, 26.0):
        m.cylinder(
            ALLOY,
            1,
            23.0,
            24.0,
            21.0,
            x,
            4.0,
            12,
            0.2,
            "static_slew_bearing",
        )

    for x, z in ((21.0, 13.0), (21.0, 29.0), (13.0, 21.0), (29.0, 21.0)):
        m.cylinder(
            COPPER,
            1,
            22.8,
            24.0,
            z,
            x,
            0.78,
            6,
            0.08,
            "slew_detent",
        )

    starts = (
        (27.0, 18.0, 17.0),
        (27.0, 18.0, 25.0),
        (15.0, 18.0, 17.0),
        (15.0, 18.0, 25.0),
    )
    for spec, start in zip(LEG_LAYOUT, starts):
        hip = spec[1]
        _beam(m, GRAPHITE, start, hip, 2.35, 2.0, 6, "shoulder_spar")
        _beam(
            m,
            COPPER,
            _along(start, hip, 0.44),
            _along(start, hip, 0.56),
            2.42,
            2.35,
            6,
            "shoulder_collar",
        )
        m.cylinder(
            GRAPHITE,
            2,
            hip[2] - 2.0,
            hip[2] + 2.0,
            hip[0],
            hip[1],
            3.1,
            10,
            0.2,
            "shoulder_socket",
        )


def _build_crown(m):
    m.member("crown", parent=m.base, pads=2, faces=8)
    m.cylinder(
        GRAPHITE,
        1,
        24.0,
        26.0,
        21.0,
        21.0,
        9.0,
        16,
        0.25,
        "rotating_slew_plate",
    )
    m.cylinder(
        PLATE,
        1,
        25.6,
        26.2,
        21.0,
        21.0,
        7.8,
        16,
        0.12,
        "slew_enamel",
    )
    for x0, x1, start_x, end_x in (
        (18.0, 23.0, 20.5, 20.0),
        (26.0, 32.0, 22.5, 29.0),
    ):
        m.box(
            GRAPHITE,
            (x0, 28, 18),
            (x1, 30, 24),
            bevel=0.2,
            cut=0.8,
            axis=1,
            label="emitter_cradle",
        )
        _beam(
            m,
            GRAPHITE,
            (start_x, 26.0, 21.0),
            (end_x, 29.0, 21.0),
            1.85,
            1.65,
            6,
            "crown_load_path",
        )
    _beam(
        m,
        GRAPHITE,
        (17.0, 25.8, 21.0),
        (18.0, 31.0, 21.0),
        2.1,
        2.1,
        6,
        "reactor_load_path",
    )
    m.cylinder(
        GRAPHITE,
        0,
        17.0,
        19.0,
        32.0,
        21.0,
        5.5,
        12,
        0.2,
        "reactor_collar",
    )

    for side in (-1, 1):
        z0, z1 = (14.8, 17.0) if side < 0 else (25.0, 27.2)
        z_m = 16.0 if side < 0 else 26.0
        z_c = 18.2 if side < 0 else 23.8
        for i in range(8):
            x = 8.8 + i * 1.15
            m.box(
                ALLOY if i % 2 else SLATE,
                (x, 28.0, z0),
                (x + 0.5, 36.0, z1),
                bevel=0.08,
                cut=0.35,
                axis=1,
                label="heat_exchanger_fin",
            )
        for y, y_c in ((28.5, 29.8), (35.5, 34.2)):
            _beam(
                m,
                COPPER,
                (8.8, y, z_m),
                (17.6, y, z_m),
                0.55,
                0.55,
                6,
                "exchanger_manifold",
            )
            _beam(
                m,
                COPPER,
                (17.4, y, z_m),
                (18.0, y_c, z_c),
                0.58,
                0.58,
                6,
                "exchanger_return",
            )
        _beam(
            m,
            ALLOY,
            (9.0, 28.5, z_m),
            (9.0, 35.5, z_m),
            0.45,
            0.45,
            4,
            "exchanger_tie",
        )

    spires = (
        ((17.5, 36.0, 18.0), (10.0, 40.0, 16.0)),
        ((17.5, 37.0, 21.0), (9.0, 41.0, 21.0)),
        ((17.5, 36.0, 24.0), (10.0, 40.0, 26.0)),
    )
    for start, end in spires:
        _beam(m, IVORY, start, end, 1.15, 0.65, 4, "sensory_quill")
        _beam(
            m,
            PLATE,
            _along(start, end, 0.25, (0.0, 0.35, 0.0)),
            _along(start, end, 0.78, (0.0, 0.35, 0.0)),
            0.55,
            0.35,
            4,
            "quill_inlay",
        )
        _beam(
            m,
            COPPER,
            _along(start, end, 0.16),
            _along(start, end, 0.24),
            1.18,
            1.18,
            6,
            "quill_collar",
        )
        _beam(
            m,
            ENERGY,
            _along(start, end, 0.82),
            _along(start, end, 0.89),
            0.58,
            0.58,
            6,
            "quill_charge_ring",
        )
    m.role = 5
    for _, end in spires:
        m.cylinder(
            OPTIC,
            0,
            end[0] - 0.8,
            end[0] + 0.4,
            end[1],
            end[2],
            0.72,
            8,
            0.08,
            "quill_optic",
        )
    m.role = 1


def _build_reactor(m):
    m.member("reactor", parent="crown", pads=2, faces=6)
    m.cylinder(
        ENERGY,
        0,
        10.0,
        18.0,
        32.0,
        21.0,
        4.6,
        12,
        0.25,
        "toroidal_engine",
    )
    for i in range(6):
        angle = i * pi / 3.0
        y, z = _polar(32.0, 21.0, 3.2, angle)
        m.cylinder(
            DISPLAY if i % 2 else ENERGY,
            0,
            9.0,
            17.8,
            y,
            z,
            0.78,
            8,
            0.12,
            "exposed_capacitor",
        )
    for x in (12.6, 16.2):
        m.cylinder(
            DISPLAY,
            0,
            x,
            x + 0.42,
            32.0,
            21.0,
            4.88,
            12,
            0.06,
            "reactor_phase_ring",
        )
    for i in range(6):
        angle = i * pi / 3.0
        y, z = _polar(32.0, 21.0, 3.2, angle)
        m.cylinder(
            COPPER,
            0,
            8.6,
            9.2,
            y,
            z,
            0.88,
            8,
            0.06,
            "capacitor_cap",
        )
        p_in = _polar(32.0, 21.0, 4.1, angle)
        p_out = _polar(32.0, 21.0, 5.35, angle)
        _beam(
            m,
            ALLOY,
            (13.25, p_in[0], p_in[1]),
            (13.25, p_out[0], p_out[1]),
            0.36,
            0.24,
            4,
            "reactor_fin_clip",
        )
    for x in (11.0, 15.0):
        m.cylinder(
            COPPER,
            0,
            x,
            x + 0.5,
            32.0,
            21.0,
            4.85,
            12,
            0.08,
            "reactor_clamp",
        )


def _build_pupil(m):
    m.member("pupil", parent="crown", pads=2, faces=8)
    m.role = 4
    m.box(
        GRAPHITE,
        (18, 30, 19),
        (42, 34, 23),
        axis=0,
        label="coherent_emitter",
    )
    m.cylinder(
        GRAPHITE,
        0,
        30.0,
        34.0,
        32.0,
        21.0,
        5.4,
        12,
        0.18,
        "focusing_jacket",
    )
    m.cylinder(
        COPPER,
        0,
        34.0,
        34.6,
        32.0,
        21.0,
        5.8,
        12,
        0.1,
        "phase_clamp",
    )
    m.cylinder(
        GRAPHITE,
        0,
        35.0,
        38.5,
        32.0,
        21.0,
        6.1,
        12,
        0.18,
        "pupil_housing",
    )
    m.cylinder(
        GLASS,
        0,
        38.2,
        40.4,
        32.0,
        21.0,
        4.9,
        12,
        0.18,
        "iris_lens",
    )
    m.cylinder(
        OPTIC,
        0,
        40.2,
        41.4,
        32.0,
        21.0,
        3.4,
        12,
        0.12,
        "pupil_lens",
    )
    m.cylinder(
        ENERGY,
        0,
        41.2,
        42.0,
        32.0,
        21.0,
        1.8,
        10,
        0.08,
        "radiant_pupil",
    )
    m.barrel((30, 30, 19), (42, 34, 23), axis=0)
    m.role = 5
    for k in range(4):
        ep = _polar(32.0, 21.0, 5.35, (k + 0.5) * pi / 2.0)
        m.cylinder(
            OPTIC,
            0,
            37.8,
            39.0,
            ep[0],
            ep[1],
            0.44,
            6,
            0.05,
            "auxiliary_eye_jewel",
        )
    m.role = 1
    ring_pts = [_polar(32.0, 21.0, 3.85, (k + 0.5) * pi / 2.0) for k in range(4)]
    for x_ring in (24.4, 27.8):
        for k in range(4):
            pt = ring_pts[k]
            prev = ring_pts[k - 1]
            _beam(
                m,
                ALLOY,
                (x_ring, 32.0, 21.0),
                (x_ring, pt[0], pt[1]),
                0.34,
                0.26,
                4,
                "suspension_spoke",
            )
            _beam(
                m,
                ENERGY,
                (x_ring, prev[0], prev[1]),
                (x_ring, pt[0], pt[1]),
                0.32,
                0.32,
                6,
                "charged_suspension_ring",
            )
    for angle in (0.0, pi / 2.0, pi, 3.0 * pi / 2.0):
        p = _polar(32.0, 21.0, 5.4, angle)
        q = _polar(32.0, 21.0, 4.0, angle)
        gp = (37.5, p[0], p[1])
        gq = (41.5, q[0], q[1])
        _beam(
            m,
            IVORY,
            gp,
            gq,
            0.7,
            0.45,
            4,
            "pupil_guard",
        )
        _beam(
            m,
            COPPER,
            _along(gp, gq, 0.40),
            _along(gp, gq, 0.56),
            0.78,
            0.72,
            6,
            "guard_clasp",
        )
    m.box(
        ORANGE,
        (35.8, 37.5, 20.1),
        (38.0, 38.3, 21.9),
        bevel=0.08,
        axis=1,
        label="saffron_seal",
    )


def _make_thigh(m, name, hip, knee, outward):
    f = m.segment(
        "thigh_" + name,
        (20, 18, 20),
        hip,
        (9, 14, 9),
        parent=0,
        rot=(0, 0, 0),
        pads=2,
        faces=6,
    )
    p = (9.0, 14.0, 9.0)
    q = tuple(9.0 + b - a for a, b in zip(hip, knee))
    q = (q[0], 14.0 + knee[1] - hip[1], q[2])
    _beam(f, GRAPHITE, p, q, 1.5, 1.25, 6, "thigh_spine")
    f.cylinder(GRAPHITE, 2, 7.0, 11.0, 9.0, 14.0, 2.6, 10, 0.2, "hip_ball")
    hlo, hhi = (6.7, 7.4) if outward < 0 else (10.6, 11.3)
    f.cylinder(COPPER, 2, hlo, hhi, 9.0, 14.0, 2.85, 10, 0.08, "hip_flange_ring")
    f.cylinder(
        ALLOY,
        2,
        q[2] - 1.6,
        q[2] + 1.6,
        q[0],
        q[1],
        2.1,
        10,
        0.18,
        "knee_ball",
    )
    klo, khi = (q[2] - 1.9, q[2] - 1.3) if outward < 0 else (q[2] + 1.3, q[2] + 1.9)
    f.cylinder(COPPER, 2, klo, khi, q[0], q[1], 1.55, 8, 0.08, "knee_cap_jewel")
    _beam(
        f,
        IVORY,
        _along(p, q, 0.16),
        _along(p, q, 0.80),
        2.35,
        1.45,
        4,
        "thigh_porcelain_blade",
    )
    _beam(
        f,
        PLATE,
        _along(p, q, 0.22, (1.65, 0.0, 0.0)),
        _along(p, q, 0.76, (1.65, 0.0, 0.0)),
        0.72,
        0.55,
        4,
        "thigh_inlay",
    )
    _beam(
        f,
        GLASS,
        _along(p, q, 0.20, (-1.65, 0.0, 0.0)),
        _along(p, q, 0.74, (-1.65, 0.0, 0.0)),
        0.68,
        0.48,
        4,
        "thigh_iridescent_blade",
    )
    for t in (0.27, 0.47, 0.66):
        _beam(
            f,
            ALLOY,
            _along(p, q, t),
            _along(p, q, t + 0.055),
            1.9,
            1.9,
            6,
            "self_assembly_clamp",
        )
    _beam(
        f,
        ENERGY,
        _along(p, q, 0.36),
        _along(p, q, 0.42),
        2.12,
        2.12,
        6,
        "thigh_charge_ring",
    )
    f.role = 3
    _beam(
        f,
        COPPER,
        _along(p, q, 0.18, (0.0, 0.0, outward * 1.4)),
        _along(p, q, 0.76, (0.0, 0.0, outward * 1.4)),
        0.48,
        0.42,
        6,
        "thigh_actuator",
    )
    f.role = 5
    _beam(
        f,
        OPTIC,
        _along(p, q, 0.43, (2.0, 0.0, 0.0)),
        _along(p, q, 0.58, (2.0, 0.0, 0.0)),
        0.68,
        0.48,
        4,
        "thigh_sensor_jewel",
    )
    f.role = 1
    return f


def _make_shin(m, name, hip, knee, ankle, thigh, outward):
    f = m.segment(
        "shin_" + name,
        (20, 20, 20),
        knee,
        (9, 16, 9),
        parent=0,
        rot=(0, 0, 0),
        carrier=thigh.index,
        pads=2,
        faces=6,
    )
    p = (9.0, 16.0, 9.0)
    q = (
        9.0 + ankle[0] - knee[0],
        16.0 + ankle[1] - knee[1],
        9.0 + ankle[2] - knee[2],
    )
    _beam(f, GRAPHITE, p, q, 1.45, 1.15, 6, "shin_spine")
    f.cylinder(GRAPHITE, 2, 7.0, 11.0, 9.0, 16.0, 2.2, 10, 0.18, "shin_knee")
    f.cylinder(
        ALLOY,
        2,
        q[2] - 1.5,
        q[2] + 1.5,
        q[0],
        q[1],
        1.8,
        10,
        0.15,
        "ankle_ball",
    )
    _beam(
        f,
        IVORY,
        _along(p, q, 0.12),
        _along(p, q, 0.82),
        2.15,
        1.3,
        4,
        "shin_kite_shield",
    )
    _beam(
        f,
        PLATE,
        _along(p, q, 0.20, (1.5, 0.0, 0.0)),
        _along(p, q, 0.78, (1.5, 0.0, 0.0)),
        0.68,
        0.48,
        4,
        "shin_inlay",
    )
    _beam(
        f,
        GLASS,
        _along(p, q, 0.18, (-1.5, 0.0, 0.0)),
        _along(p, q, 0.76, (-1.5, 0.0, 0.0)),
        0.62,
        0.45,
        4,
        "shin_gloss_blade",
    )
    for t in (0.24, 0.46, 0.68):
        _beam(
            f,
            SLATE,
            _along(p, q, t),
            _along(p, q, t + 0.05),
            1.72,
            1.72,
            6,
            "shin_cooling_collar",
        )
    _beam(
        f,
        COPPER,
        _along(p, q, 0.34),
        _along(p, q, 0.40),
        1.92,
        1.92,
        6,
        "shin_suspension_ring",
    )
    _beam(
        f,
        ENERGY,
        _along(p, q, 0.78),
        _along(p, q, 0.84),
        1.65,
        1.65,
        6,
        "ankle_charge_ring",
    )
    f.role = 3
    _beam(
        f,
        COPPER,
        _along(p, q, 0.18, (0.0, 0.0, outward * 1.45)),
        _along(p, q, 0.78, (0.0, 0.0, outward * 1.45)),
        0.46,
        0.38,
        6,
        "shin_actuator",
    )
    _beam(
        f,
        ENERGY,
        _along(p, q, 0.24, (0.0, 0.0, -outward * 1.4)),
        _along(p, q, 0.70, (0.0, 0.0, -outward * 1.4)),
        0.48,
        0.36,
        4,
        "shin_capillary",
    )
    f.role = 5
    klo, khi = (6.7, 7.4) if outward < 0 else (10.6, 11.3)
    f.cylinder(OPTIC, 2, klo, khi, 9.0, 16.0, 1.35, 8, 0.06, "knee_optic_jewel")
    _beam(
        f,
        OPTIC,
        _along(p, q, 0.72, (1.55, 0.0, 0.0)),
        _along(p, q, 0.86, (1.55, 0.0, 0.0)),
        0.58,
        0.42,
        4,
        "ankle_sensor",
    )
    f.role = 1
    return f


def _make_foot(m, name, ankle, shin, outward, toe_direction):
    f = m.segment(
        "foot_" + name,
        (18, 4, 16),
        ankle,
        (8, 3, 7),
        parent=0,
        rot=(0, 0, 0),
        carrier=shin.index,
        pads=2,
        faces=6,
    )
    z0 = 4.0 if outward < 0 else 6.0
    z1 = z0 + 4.0
    zc = (z0 + z1) * 0.5
    f.box(
        GRAPHITE,
        (2.0, 0.0, z0),
        (16.0, 2.0, z1),
        bevel=0.18,
        cut=0.8,
        axis=1,
        label="anchored_sole",
    )
    f.box(
        IVORY,
        (3.0, 1.8, z0 + 0.25),
        (14.0, 3.2, z1 - 0.25),
        bevel=0.16,
        cut=0.8,
        axis=1,
        label="foot_porcelain",
    )
    f.cylinder(GRAPHITE, 1, 2.0, 4.0, 7.0, 8.0, 2.1, 10, 0.15, "foot_ankle")
    f.cylinder(COPPER, 1, 2.8, 3.35, 7.0, 8.0, 2.32, 10, 0.08, "foot_ankle_ring")
    for offset in (-0.85, 0.0, 0.85):
        p_x = 10.5 if toe_direction > 0 else 5.5
        q_x = 16.4 if toe_direction > 0 else 1.6
        _beam(
            f,
            PLATE if offset == 0.0 else IVORY,
            (p_x, 1.15, zc + offset * 0.55),
            (q_x, 0.8, zc + offset),
            0.95,
            0.35,
            4,
            "self_assembling_toe",
        )
    heel_p = 4.5 if toe_direction > 0 else 11.5
    heel_q = 1.4 if toe_direction > 0 else 16.6
    _beam(
        f,
        GRAPHITE,
        (heel_p, 1.0, zc),
        (heel_q, 0.65, zc),
        0.85,
        0.35,
        4,
        "heel_anchor",
    )
    f.role = 5
    f.cylinder(ENERGY, 1, 3.2, 4.0, 7.0, 8.0, 0.85, 8, 0.08, "foot_jewel")
    crest_x = 10.8 if toe_direction > 0 else 5.2
    f.cylinder(ENERGY, 1, 2.9, 3.55, zc, crest_x, 0.68, 6, 0.06, "foot_crest_jewel")
    f.role = 1
    return f


def _make_leg(m, spec):
    name, hip, knee, ankle, support, phase, outward, toe_direction = spec
    thigh = _make_thigh(m, name, hip, knee, outward)
    shin = _make_shin(m, name, hip, knee, ankle, thigh, outward)
    foot = _make_foot(m, name, ankle, shin, outward, toe_direction)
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


def build():
    m = Model(
        kind="Iris",
        size=(42, 43, 42),
        mm=200,
        core=(18, 16, 18, 6),
        split=24,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    _build_pelvis(m)
    _build_crown(m)
    _build_reactor(m)
    _build_pupil(m)

    petal_groups = (
        ("dorsal_keel", ((0.0, 10.3, 31.0, 33.4),)),
        (
            "port_petals",
            (
                (pi / 3.0, 9.6, 28.0, 30.4),
                (2.0 * pi / 3.0, 8.8, 32.0, 34.4),
            ),
        ),
        ("ventral_keel", ((pi, 7.95, 29.0, 31.6),)),
        (
            "starboard_petals",
            (
                (4.0 * pi / 3.0, 9.2, 33.0, 35.4),
                (5.0 * pi / 3.0, 10.0, 27.5, 30.0),
            ),
        ),
    )
    for member, petals in petal_groups:
        m.member(member, parent="pupil", pads=2, faces=4)
        for angle, outer, x0, x1 in petals:
            _petal(m, angle, outer, x0, x1)

    for spec in LEG_LAYOUT:
        _make_leg(m, spec)

    m.validate()
    return m
