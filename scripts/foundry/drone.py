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

# Matter-ledger goals: normal 606 + 64 = 670; folded 562 + 108 = 670; cargo 670.
# Four 4 x 2 x 2 capacitor pods add 64; two 18 + 4-cell folded rails add 44.
_CAPACITOR_LENGTH = 4
_FOLDED_RAIL_X = (23, 32)


def _plan(f, mat, y0, y1, outline, bevel=0.06, label="panel"):
    f.extrusion(mat, 1, y0, y1, outline, bevel, label)


def _section_outline(c, a, x0, x1):
    return [
        (c - a * 0.72, x0),
        (c + a * 0.72, x0),
        (c + a, x0 + 0.55),
        (c + a, x1 - 0.65),
        (c + a * 0.60, x1),
        (c - a * 0.60, x1),
        (c - a, x1 - 0.65),
        (c - a, x0 + 0.55),
    ]


def _prong_center(side, folded):
    return 8.0 + side * (3.45 if folded else 5.25)


def _chassis(m, folded):
    z0, z1 = (4.45, 11.55) if folded else (1.55, 14.45)
    m.box(
        GRAPHITE,
        (9.2, 3.58, z0),
        (12.2, 4.12, z1),
        bevel=0.12,
        cut=0.55,
        axis=1,
        label="articulated_bridge",
    )

    for side in (-1, 1):
        c = _prong_center(side, folded)
        for x0, x1 in ((9.52, 10.42), (11.02, 11.92)):
            m.box(
                STEEL,
                (x0, 3.42, c - 0.48),
                (x1, 3.58, c + 0.48),
                bevel=0.04,
                cut=0.12,
                axis=1,
                label="root_saddle",
            )
        for j, (x0, x1) in enumerate(((9.65, 10.55), (10.85, 11.75))):
            mat = PLATE if j == 0 else ORANGE
            m.box(
                mat,
                (x0, 4.12, c - 0.53),
                (x1, 4.24, c + 0.53),
                bevel=0.04,
                cut=0.18,
                axis=1,
                label="bridge_insignia",
            )
            m.bolt(1, 4.24, 1, c, (x0 + x1) * 0.5, 0.08, ALLOY)

    _plan(
        m,
        GRAPHITE,
        3.42,
        4.0,
        [
            (6.7, 12.2),
            (9.3, 12.2),
            (9.8, 13.2),
            (9.8, 20.8),
            (9.1, 22.4),
            (6.9, 22.4),
            (6.2, 20.8),
            (6.2, 13.2),
        ],
        0.10,
        "load_spindle",
    )
    m.box(
        STEEL,
        (12.55, 4.0, 6.5),
        (15.0, 5.0, 9.5),
        bevel=0.07,
        cut=0.30,
        axis=0,
        label="aft_core_bulkhead",
    )
    m.box(
        STEEL,
        (16.0, 4.0, 6.5),
        (20.8, 5.0, 9.5),
        bevel=0.07,
        cut=0.30,
        axis=0,
        label="fore_core_bulkhead",
    )
    m.box(
        ALLOY,
        (15.0, 4.0, 6.35),
        (16.0, 5.0, 7.0),
        bevel=0.05,
        cut=0.18,
        axis=2,
        label="port_core_cheek",
    )
    m.box(
        ALLOY,
        (15.0, 4.0, 8.0),
        (16.0, 5.0, 9.65),
        bevel=0.05,
        cut=0.18,
        axis=2,
        label="starboard_core_cheek",
    )
    m.box(
        SLATE,
        (13.1, 4.0, 6.0),
        (21.3, 4.55, 6.35),
        bevel=0.07,
        cut=0.20,
        axis=0,
        label="port_longeron",
    )
    m.box(
        SLATE,
        (13.1, 4.0, 9.65),
        (21.3, 4.55, 10.0),
        bevel=0.07,
        cut=0.20,
        axis=0,
        label="starboard_longeron",
    )

    m.extrusion(
        IVORY,
        0,
        12.2,
        22.0,
        [
            (5.0, 6.35),
            (5.0, 9.65),
            (5.35, 10.05),
            (5.82, 9.4),
            (5.82, 6.6),
            (5.35, 5.95),
        ],
        0.28,
        "faceted_spindle_cowl",
    )
    for outline in (
        [(7.05, 12.95), (8.55, 12.95), (8.95, 15.0), (7.45, 15.0)],
        [(7.1, 15.35), (8.9, 15.35), (8.55, 18.0), (6.75, 18.0)],
        [(7.45, 18.35), (8.95, 18.35), (8.55, 21.25), (7.05, 21.25)],
    ):
        _plan(m, PLATE, 5.82, 5.94, outline, 0.035, "spindle_livery")
    for x, z in ((13.3, 6.75), (13.3, 9.25), (20.4, 6.75), (20.4, 9.25)):
        m.bolt(1, 5.82, 1, z, x, 0.11, ALLOY)

    m.extrusion(
        IVORY,
        0,
        22.4,
        25.1,
        [
            (3.72, 7.0),
            (3.72, 9.0),
            (4.15, 9.55),
            (4.95, 9.2),
            (5.25, 8.5),
            (5.25, 7.5),
            (4.95, 6.8),
            (4.15, 6.45),
        ],
        0.22,
        "builder_proboscis",
    )
    m.cylinder(COPPER, 0, 25.1, 25.48, 4.45, 8.0, 0.62, 10, 0.06, "fabricator_inductor")
    m.cylinder(ENERGY, 0, 25.48, 25.64, 4.45, 8.0, 0.34, 10, 0.025, "fabricator_jewel")
    _plan(
        m,
        PLATE,
        5.25,
        5.37,
        [(7.55, 22.9), (8.15, 22.9), (8.45, 24.6), (7.85, 24.6)],
        0.03,
        "proboscis_livery",
    )
    for z0, z1 in ((6.98, 7.22), (8.78, 9.02)):
        m.box(
            GRAPHITE,
            (24.55, 4.15, z0),
            (25.5, 4.75, z1),
            bevel=0.06,
            cut=0.12,
            axis=0,
            label="inductor_guard",
        )


def _turbine(m, side):
    name = "turbine_port" if side < 0 else "turbine_starboard"
    m.member(name, parent=m.base, pads=2, faces=4)
    m.role = 3
    c = 4.0 if side < 0 else 12.0
    y = 4.46

    m.cylinder(GRAPHITE, 0, 1.18, 2.35, y, c, 1.38, 12, 0.08, "nozzle_cowl")
    m.cylinder(ENERGY, 0, 0.96, 1.18, y, c, 1.03, 12, 0.04, "gravitic_nozzle")
    m.cylinder(OPTIC, 0, 0.76, 0.96, y, c, 0.38, 10, 0.035, "nozzle_focus")
    for lo, hi in ((2.35, 3.2), (3.48, 6.65), (6.93, 9.2)):
        m.cylinder(GRAPHITE, 0, lo, hi, y, c, 1.32, 12, 0.08, "engine_case")
    for lo, hi in ((3.2, 3.48), (6.65, 6.93)):
        m.cylinder(COPPER, 0, lo, hi, y, c, 1.36, 12, 0.05, "field_collaring")

    for x in (3.82, 4.55, 5.28, 6.01):
        m.box(
            STEEL,
            (x, 5.67, c - 0.26),
            (x + 0.16, 5.94, c + 0.26),
            bevel=0.025,
            cut=0.07,
            axis=0,
            label="upper_exchange_fin",
        )
    for x in (4.05, 4.92, 5.79):
        m.box(
            COPPER,
            (x, 3.0, c - 0.26),
            (x + 0.16, 3.25, c + 0.26),
            bevel=0.025,
            cut=0.07,
            axis=0,
            label="lower_exchange_fin",
        )

    tube_z = c + side * 1.29
    m.tube(COPPER, (3.0, y, tube_z), (8.65, y, tube_z), 0.095, 8)
    for x in (4.0, 7.7):
        m.cylinder(ALLOY, 0, x - 0.10, x + 0.10, y, tube_z, 0.14, 8, 0.02, "conduit_ferrule")
    for dz in (-0.62, 0.18):
        m.box(
            STEEL,
            (8.65, 3.58, c + dz),
            (9.2, 4.04, c + dz + 0.44),
            bevel=0.04,
            cut=0.08,
            axis=0,
            label="engine_mount",
        )

    for i in range(4):
        a = pi * (0.25 + i * 0.5)
        m.bolt(
            0,
            1.18,
            -1,
            y + 1.17 * cos(a),
            c + 1.17 * sin(a),
            0.10,
            ALLOY,
        )
    z0, z1 = sorted((c + side * 1.12, c + side * 1.36))
    m.box(
        GRAPHITE,
        (0.92, 4.28, z0),
        (1.24, 4.64, z1),
        bevel=0.04,
        cut=0.07,
        axis=0,
        label="nozzle_guard",
    )
    m.role = 1


def _sensor(m):
    m.member("shuttle_eye", parent=m.base, pads=2, faces=4)
    m.role = 5
    for z0, z1 in ((7.32, 7.62), (8.38, 8.68)):
        m.box(
            GRAPHITE,
            (2.15, 4.04, z0),
            (9.2, 4.52, z1),
            bevel=0.07,
            cut=0.10,
            axis=0,
            label="sensor_spine",
        )
    m.cylinder(SLATE, 0, 0.72, 2.45, 4.55, 8.0, 1.0, 8, 0.08, "eye_housing")
    m.cylinder(COPPER, 0, 2.45, 2.65, 4.55, 8.0, 1.03, 8, 0.04, "eye_collar")
    m.cylinder(GLASS, 0, 0.52, 0.72, 4.55, 8.0, 0.76, 10, 0.04, "eye_glass")
    m.cylinder(OPTIC, 0, 0.36, 0.52, 4.55, 8.0, 0.46, 10, 0.035, "shuttle_optic")
    for y0, y1 in ((3.42, 3.68), (5.42, 5.68)):
        m.box(
            IVORY,
            (1.0, y0, 7.6),
            (2.2, y1, 8.4),
            bevel=0.06,
            cut=0.14,
            axis=0,
            label="optic_guard",
        )
    for z0, z1 in ((6.98, 7.18), (8.82, 9.02)):
        m.box(
            PLATE,
            (1.1, 4.15, z0),
            (2.3, 4.95, z1),
            bevel=0.05,
            cut=0.15,
            axis=0,
            label="eye_cheek",
        )
    for i in range(4):
        a = pi * (0.25 + i * 0.5)
        m.bolt(
            0,
            0.72,
            -1,
            4.55 + 0.87 * cos(a),
            8.0 + 0.87 * sin(a),
            0.09,
            ALLOY,
        )
    for x0, x1 in ((1.12, 1.58), (1.82, 2.28)):
        m.box(
            DISPLAY,
            (x0, 5.68, 7.86),
            (x1, 5.76, 8.14),
            bevel=0.02,
            cut=0.05,
            axis=1,
            label="sensor_telemetry",
        )
    m.role = 1


def _prong(m, side, folded, capacitors):
    c = _prong_center(side, folded)
    w = 0.95 if folded else 1.22
    a = 0.70 if folded else 0.84
    name = "prong_port" if side < 0 else "prong_starboard"
    m.member(name, parent=m.base, pads=2, faces=4)

    _plan(
        m,
        GRAPHITE,
        3.0,
        3.42,
        [
            (c - 0.72, 9.2),
            (c + 0.72, 9.2),
            (c + w, 13.0),
            (c + w * 0.82, 24.8),
            (c + 0.38, 31.65),
            (c - 0.38, 31.65),
            (c - w * 0.82, 24.8),
            (c - w, 13.0),
        ],
        0.10,
        "streamlined_keel",
    )
    _plan(
        m,
        SLATE,
        3.42,
        4.12,
        _section_outline(c, 0.58, 12.2, 29.0),
        0.10,
        "exposed_longeron",
    )

    sections = ((12.65, 16.4, 4.76), (17.0, 21.3, 4.92), (21.95, 27.85, 4.68))
    for x0, x1, h in sections:
        _plan(
            m,
            IVORY,
            4.12,
            h,
            _section_outline(c, a, x0, x1),
            0.13,
            "ivory_prong_shell",
        )
        for stripe in (
            [
                (c - 0.48, x0 + 0.45),
                (c - 0.06, x0 + 0.25),
                (c - 0.06, x1 - 0.45),
                (c - 0.48, x1 - 0.25),
            ],
            [
                (c + 0.06, x0 + 0.25),
                (c + 0.48, x0 + 0.45),
                (c + 0.48, x1 - 0.25),
                (c + 0.06, x1 - 0.45),
            ],
        ):
            _plan(m, PLATE, h, h + 0.12, stripe, 0.025, "split_chevron")
        xm = (x0 + x1) * 0.5
        for z in (c - a + 0.13, c + a - 0.13):
            m.bolt(1, h, 1, z, xm, 0.09, ALLOY)

    m.extrusion(
        PLATE,
        0,
        27.85,
        31.35,
        [
            (3.42, c - 0.38),
            (3.42, c + 0.38),
            (3.82, c + 0.62),
            (4.35, c + 0.35),
            (4.35, c - 0.35),
            (3.82, c - 0.62),
        ],
        0.20,
        "launcher_beak",
    )
    _plan(
        m,
        ORANGE,
        4.35,
        4.47,
        [(c - 0.16, 28.4), (c + 0.16, 28.4), (c + 0.16, 29.3), (c - 0.16, 29.3)],
        0.025,
        "beak_saffron_tab",
    )

    skirt = [
        (12.8, 3.62),
        (27.4, 3.62),
        (28.0, 4.0),
        (26.8, 4.42),
        (14.0, 4.42),
        (12.8, 4.05),
    ]
    for direction, mat in ((side, IVORY), (-side, GRAPHITE)):
        plane = c + direction * a
        end = plane + direction * 0.14
        m.extrusion(mat, 2, min(plane, end), max(plane, end), skirt, 0.045, "faceted_side_skirt")

    outer = c + side * (a + 0.14)
    for x in (14.2, 19.0, 25.4):
        m.bolt(2, outer, side, x, 4.02, 0.09, ALLOY)

    for x in (16.52, 16.72, 16.92, 21.43, 21.63, 21.83):
        m.box(
            COPPER,
            (x, 4.12, c - 0.50),
            (x + 0.12, 4.58, c + 0.50),
            bevel=0.025,
            cut=0.08,
            axis=0,
            label="exposed_heat_fin",
        )

    inner = c - side * (a + 0.14)
    conduit_z = inner - side * 0.025
    m.tube(COPPER, (13.4, 3.84, conduit_z), (27.0, 3.84, conduit_z), 0.075, 8)
    for x in (15.6, 19.4, 23.2):
        m.cylinder(ALLOY, 0, x - 0.11, x + 0.11, 3.84, conduit_z, 0.12, 8, 0.02, "line_clamp")

    for x0, x1 in ((10.8, 14.2), (19.0, 22.4)):
        m.box(
            STEEL,
            (x0, 2.72, c - 0.62),
            (x1, 3.0, c + 0.62),
            bevel=0.05,
            cut=0.18,
            axis=1,
            label="cargo_docking_shoe",
        )
        for xa, xb in ((x0 + 0.22, x0 + 0.56), (x1 - 0.56, x1 - 0.22)):
            m.box(
                COPPER,
                (xa, 2.46, c - 0.34),
                (xb, 2.72, c + 0.34),
                bevel=0.04,
                cut=0.08,
                axis=1,
                label="cargo_locking_pawl",
            )
        if capacitors:
            px = int(x0)
            z = round(c)
            for xa, xb in ((x0 + 0.22, x0 + 0.56), (x1 - 0.56, x1 - 0.22)):
                m.box(
                    STEEL,
                    (xa, 2.0, c - 0.34),
                    (xb, 2.46, c + 0.34),
                    bevel=0.03,
                    cut=0.06,
                    axis=1,
                    label="capacitor_suspension",
                )
            m.role = 3
            m.box(
                SLATE,
                (px, 0.16, z - 1),
                (px + _CAPACITOR_LENGTH, 2.0, z + 1),
                bevel=0.10,
                cut=0.22,
                axis=1,
                label="flux_capacitor_housing",
            )
            m.box(
                ENERGY,
                (px + 0.45, 0.0, z - 0.55),
                (px + _CAPACITOR_LENGTH - 0.45, 0.16, z + 0.55),
                bevel=0.025,
                cut=0.10,
                axis=1,
                label="flux_capacitor_cell",
            )
            m.role = 1

    if folded:
        rail0, rail1 = _FOLDED_RAIL_X
        z0, z1 = (2, 4) if side < 0 else (12, 14)
        m.box(
            GRAPHITE,
            (rail0, 2.0, z0),
            (rail1, 3.0, z1),
            bevel=0.08,
            cut=0.18,
            axis=1,
            label="folded_underprong_rail",
        )
        heel0 = z0 if side < 0 else z1 - 1
        m.box(
            STEEL,
            (rail0 - 4, 2.0, heel0),
            (rail0, 3.0, heel0 + 1),
            bevel=0.06,
            cut=0.12,
            axis=1,
            label="folded_rail_heel",
        )

    for x0, x1 in ((15.0, 18.0), (23.0, 26.0)):
        m.box(
            ENERGY,
            (x0, 2.94, c - 0.10),
            (x1, 3.0, c + 0.10),
            bevel=0.015,
            label="underside_guide_light",
        )


def _cargo(m, side, tag, x0, x1):
    c = _prong_center(side, False)
    side_name = "port" if side < 0 else "starboard"
    parent = "prong_port" if side < 0 else "prong_starboard"
    m.member(f"cargo_{side_name}_{tag}", parent=parent, pads=2, faces=4)

    for xa, xb in ((x0 + 0.22, x0 + 0.56), (x1 - 0.56, x1 - 0.22)):
        m.box(
            ALLOY,
            (xa, 2.08, c - 0.34),
            (xb, 2.46, c + 0.34),
            bevel=0.035,
            cut=0.07,
            axis=1,
            label="suspension_strut",
        )

    for y0, y1 in ((0.42, 0.75), (1.78, 2.08)):
        for xa, xb in ((x0, x0 + 0.68), (x1 - 0.68, x1)):
            m.box(
                GRAPHITE,
                (xa, y0, c - 0.95),
                (xb, y1, c + 0.95),
                bevel=0.035,
                cut=0.06,
                axis=1,
                label="pallet_end_bar",
            )
        for za, zb in ((c - 0.95, c - 0.72), (c + 0.72, c + 0.95)):
            m.box(
                GRAPHITE,
                (x0 + 0.68, y0, za),
                (x1 - 0.68, y1, zb),
                bevel=0.035,
                cut=0.06,
                axis=1,
                label="pallet_side_bar",
            )

    for xa, xb in ((x0 + 0.12, x0 + 0.34), (x1 - 0.34, x1 - 0.12)):
        for za, zb in ((c - 0.95, c - 0.73), (c + 0.73, c + 0.95)):
            m.box(
                STEEL,
                (xa, 0.75, za),
                (xb, 1.78, zb),
                bevel=0.025,
                label="pallet_vertical_bar",
            )

    for z in (c - 0.82, c, c + 0.82):
        m.box(
            ALLOY,
            (x0, 0.75, z - 0.08),
            (x1, 0.92, z + 0.08),
            bevel=0.02,
            label="pallet_deck_slat",
        )

    m.box(
        IVORY if tag == "aft" else ORANGE,
        (x0 + 0.52, 0.92, c - 0.58),
        (x1 - 0.52, 1.60, c + 0.58),
        bevel=0.10,
        cut=0.20,
        axis=1,
        label="secured_cargo_ingot",
    )


def build(form=0):
    if form not in (0, 1, 2):
        raise ValueError("form must be 0, 1, or 2")
    folded = form == 1
    m = Model(
        "SkobaDrone",
        size=(32, 6, 16),
        mm=200,
        core=(15, 4, 7, 1),
        split=0,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    _chassis(m, folded)
    _turbine(m, -1)
    _turbine(m, 1)
    _sensor(m)
    _prong(m, -1, folded, form != 2)
    _prong(m, 1, folded, form != 2)

    if form == 2:
        for side in (-1, 1):
            _cargo(m, side, "aft", 10.8, 14.2)
            _cargo(m, side, "fore", 19.0, 22.4)

    m.validate()
    return m
