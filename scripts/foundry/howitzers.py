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


def _annulus_x(f, mat, x0, x1, cy, cz, inner, outer, sides=12, label="annulus"):
    for i in range(sides):
        a = 2 * pi * i / sides
        b = 2 * pi * (i + 1) / sides

        def p(x, r, t):
            return (x, cy + r * cos(t), cz + r * sin(t))

        v = [
            p(x0, inner, a),
            p(x0, outer, a),
            p(x0, outer, b),
            p(x0, inner, b),
            p(x1, inner, a),
            p(x1, outer, a),
            p(x1, outer, b),
            p(x1, inner, b),
        ]
        f.add(
            mat,
            [
                [v[0], v[1], v[2], v[3]],
                [v[4], v[5], v[6], v[7]],
                [v[0], v[1], v[5], v[4]],
                [v[1], v[2], v[6], v[5]],
                [v[2], v[3], v[7], v[6]],
                [v[3], v[0], v[4], v[7]],
            ],
            label,
        )


def _track(f, large, left):
    if large:
        x0, x1 = 3.0, 43.0
        y0, y1 = 0.25, 5.65
        z0, z1 = (0.2, 5.45) if left else (18.55, 23.8)
        count = 16
        wheel_x = [5.5 + 5.0 * i for i in range(8)]
        radius = 2.42
    else:
        x0, x1 = 3.0, 29.0
        y0, y1 = 0.25, 4.55
        z0, z1 = (0.25, 4.45) if left else (11.55, 15.75)
        count = 13
        wheel_x = [5.0 + 4.0 * i for i in range(6)]
        radius = 1.92

    outer = float(f.size[2])
    brow_bot = 5.0 if large else 4.0
    brow_top = y1 + 0.10
    side = "port" if left else "starboard"
    track = side + "_track"
    bogie = side + "_bogie"
    f.member(track, parent=f.base, pads=3, faces=4, drive=True)

    step = (x1 - x0) / count
    for i in range(count):
        a = x0 + i * step
        b = a + step + 0.025
        for y, top in ((y0, False), (y1 - 0.5, True)):
            f.box(
                RUBBER,
                (a, y, z0),
                (b, y + 0.53, z1 - 0.2),
                bevel=0.055,
                cut=0.12,
                label="belt_link",
            )
            cy = y + 0.5 if top else y - 0.11
            f.box(
                STEEL,
                (a + step * 0.31, cy, z0 + 0.42),
                (a + step * 0.7, cy + 0.14, z1 - 0.62),
                bevel=0.025,
                cut=0.06,
                label="belt_cleat",
            )
            if top:
                if left:
                    lip_z = (0.04, 0.12)
                else:
                    lip_z = (outer - 0.12, outer - 0.04)
                f.box(
                    GRAPHITE,
                    (a + step * 0.18, y + 0.16, lip_z[0]),
                    (a + step * 0.82, y + 0.33, lip_z[1]),
                    bevel=0.025,
                    cut=0.05,
                    label="belt_outer_lip",
                )

    f.extrusion(
        RUBBER,
        2,
        z0,
        z1 - 0.2,
        [
            (x0 - 0.85, y0 + 0.8),
            (x0, y0),
            (x0, y1),
            (x0 - 0.85, y1 - 0.8),
        ],
        bevel=0.06,
        label="rear_belt_turn",
    )
    f.extrusion(
        RUBBER,
        2,
        z0,
        z1 - 0.2,
        [
            (x1, y0),
            (x1 + 0.85, y0 + 0.8),
            (x1 + 0.85, y1 - 0.8),
            (x1, y1),
        ],
        bevel=0.06,
        label="front_belt_turn",
    )

    if left:
        end_z = (z0 - 0.05, z0 + 0.03)
    else:
        end_z = (z1 - 0.23, z1 - 0.15)
    for end, direction in ((x0, -1.0), (x1, 1.0)):
        for upper in (False, True):
            cy = y1 - 1.35 if upper else y0 + 1.35
            f.extrusion(
                STEEL,
                2,
                end_z[0],
                end_z[1],
                [
                    (end + direction * 0.72, cy - 0.16),
                    (end + direction * 0.18, cy + 0.16),
                    (end + direction * 0.18, cy + 0.4),
                    (end + direction * 0.72, cy + 0.08),
                ],
                bevel=0.025,
                label="end_link_chevron",
            )

    if left:
        rail_z = (z1 - 0.9, z1 + 0.05)
        arm_z = (z1 - 1.3, z1 - 0.55)
        guard_z = (0.08, 0.48)
    else:
        rail_z = (z0 - 0.05, z0 + 0.9)
        arm_z = (z0 + 0.55, z0 + 1.3)
        guard_z = (outer - 0.48, outer - 0.08)

    mid = (y0 + y1) * 0.5
    f.box(
        GRAPHITE,
        (x0, mid - 0.55, rail_z[0]),
        (x1, mid + 0.55, rail_z[1]),
        bevel=0.12,
        cut=0.25,
        label="suspension_rail",
    )
    for x in (x0 + 3.0, (x0 + x1) * 0.5, x1 - 4.2):
        if left:
            mount_z = (z1 - 0.8, z1 + 0.3)
        else:
            mount_z = (z0 - 0.3, z0 + 0.8)
        f.box(
            STEEL,
            (x, 3.25 if not large else 3.55, mount_z[0]),
            (x + 1.4, 4.45 if not large else 4.75, mount_z[1]),
            bevel=0.09,
            cut=0.15,
            label="track_mount",
        )

    f.extrusion(
        PLATE,
        2,
        guard_z[0],
        guard_z[1],
        [
            (x0 + 0.6, brow_bot + 0.14),
            (x0 + 2.4, brow_top),
            (x1 - 2.2, brow_top),
            (x1 - 0.2, brow_bot + 0.14),
            (x1 - 1.2, brow_bot),
            (x0 + 1.6, brow_bot),
        ],
        bevel=0.04,
        label="belt_armour_brow",
    )

    f.member(bogie, parent=track, pads=2, faces=4)
    first, last = wheel_x[0], wheel_x[-1]
    f.extrusion(
        GRAPHITE,
        2,
        arm_z[0],
        arm_z[1],
        [
            (first - 1.0, mid - 0.8),
            (first + 1.0, mid + 0.6),
            (last + 1.0, mid + 0.6),
            (last - 1.0, mid - 0.8),
        ],
        bevel=0.08,
        label="long_bogie_arm",
    )
    f.extrusion(
        COPPER,
        2,
        arm_z[0] + 0.08,
        arm_z[1] - 0.08,
        [
            (first + 0.5, mid + 0.05),
            (first + 1.5, mid + 1.18),
            (last - 0.5, mid + 1.18),
            (last - 1.5, mid + 0.05),
        ],
        bevel=0.06,
        label="upper_bogie_arm",
    )
    if left:
        hub_z = (z0 + 0.22, z0 + 0.82)
        cap_z = (z0 + 0.12, z0 + 0.24)
        crest_z = (z0 + 0.06, z0 + 0.14)
        chock_z = (z0 + 0.04, z0 + 0.26)
        tube_z = 1.02
        mount_z = (0.95, 1.45)
    else:
        hub_z = (z1 - 0.82, z1 - 0.22)
        cap_z = (z1 - 0.24, z1 - 0.12)
        crest_z = (z1 - 0.14, z1 - 0.06)
        chock_z = (z1 - 0.26, z1 - 0.04)
        tube_z = outer - 1.02
        mount_z = (outer - 1.45, outer - 0.95)

    idler_radius = radius * 0.62
    for x in (x0 + 0.72, x1 - 0.72):
        f.cylinder(
            RUBBER,
            2,
            z0 + 0.55,
            z1 - 0.75,
            x,
            mid,
            idler_radius,
            sides=12,
            bevel=0.1,
            label="end_idler",
        )
        f.cylinder(
            STEEL,
            2,
            hub_z[0],
            hub_z[1],
            x,
            mid,
            idler_radius * 0.62,
            sides=12,
            bevel=0.05,
            label="idler_drive_hub",
        )
        f.cylinder(
            GRAPHITE,
            2,
            cap_z[0],
            cap_z[1],
            x,
            mid,
            idler_radius * 0.38,
            sides=6,
            bevel=0.03,
            label="idler_counter_cap",
        )
        f.extrusion(
            PLATE,
            2,
            chock_z[0],
            chock_z[1],
            [
                (x - idler_radius * 0.75, mid + idler_radius * 0.15),
                (x - idler_radius * 0.55, mid + idler_radius * 0.95),
                (x + idler_radius * 0.55, mid + idler_radius * 0.95),
                (x + idler_radius * 0.75, mid + idler_radius * 0.15),
            ],
            bevel=0.04,
            label="idler_chock",
        )

    for i, x in enumerate(wheel_x):
        f.cylinder(
            RUBBER,
            2,
            z0 + 0.55,
            z1 - 0.75,
            x,
            mid,
            radius,
            sides=16,
            bevel=0.13,
            label="road_wheel",
        )
        f.cylinder(
            STEEL,
            2,
            hub_z[0],
            hub_z[1],
            x,
            mid,
            radius * 0.58,
            sides=12,
            bevel=0.07,
            label="wheel_hub",
        )
        f.cylinder(
            GRAPHITE,
            2,
            cap_z[0],
            cap_z[1],
            x,
            mid,
            radius * 0.4,
            sides=12,
            bevel=0.03,
            label="wheel_recess",
        )
        r = radius * 0.29
        cap_outline = [
            (x - r, mid - r * 0.45),
            (x + r, mid - r * 0.45),
            (x, mid + r * 0.85),
        ]
        if (i + (0 if left else 1)) % 2:
            cap_outline = [(px, 2.0 * mid - py) for px, py in cap_outline]
        f.extrusion(
            ALLOY,
            2,
            crest_z[0],
            crest_z[1],
            cap_outline,
            bevel=0.02,
            label="wheel_counter_cap",
        )
        if left:
            axle_z = (z1 - 1.35, z1 - 0.6)
        else:
            axle_z = (z0 + 0.6, z0 + 1.35)
        f.cylinder(
            ALLOY,
            2,
            axle_z[0],
            axle_z[1],
            x,
            mid,
            radius * 0.29,
            sides=10,
            bevel=0.04,
            label="bogie_axle",
        )
        if i % 2 == 0:
            f.box(
                GRAPHITE,
                (x + 0.05, y1 - 0.95, mount_z[0]),
                (x + 0.65, y1 - 0.55, mount_z[1]),
                bevel=0.04,
                cut=0.08,
                label="suspension_anchor",
            )
            f.tube(
                COPPER,
                (x - 0.45, mid + radius * 0.28, tube_z),
                (x + 0.35, y1 - 0.72, tube_z),
                0.14,
                sides=8,
            )

    pod_ranges = [
        (x0 + 3.2, (x0 + x1) * 0.5 - 0.65),
        ((x0 + x1) * 0.5 + 0.65, x1 - 2.7),
    ]
    pod_bot = brow_bot - 0.98
    pod_top = brow_bot + 0.04
    pod_mid = (pod_bot + pod_top) * 0.5
    for pod_index, (a, b) in enumerate(pod_ranges):
        pod = side + "_pod_" + str(pod_index)
        f.member(pod, parent=track, pads=2, faces=4)
        if left:
            pod_z = (0.10, 0.78)
            detail_z = (0.05, 0.12)
            accent_z = (0.02, 0.07)
            shoe_z = (0.56, 0.92)
        else:
            pod_z = (outer - 0.78, outer - 0.10)
            detail_z = (outer - 0.12, outer - 0.05)
            accent_z = (outer - 0.07, outer - 0.02)
            shoe_z = (outer - 0.92, outer - 0.56)
        for px in (a + 0.65, b - 1.65):
            f.box(
                STEEL,
                (px, pod_bot + 0.18, shoe_z[0]),
                (px + 1.0, brow_bot + 0.08, shoe_z[1]),
                bevel=0.035,
                cut=0.06,
                label="pod_bearing_shoe",
            )
        f.extrusion(
            PLATE,
            2,
            pod_z[0],
            pod_z[1],
            [
                (a + 0.45, pod_bot),
                (a, pod_mid),
                (a + 0.45, pod_top),
                (b - 0.45, pod_top),
                (b, pod_mid),
                (b - 0.45, pod_bot),
            ],
            bevel=0.04,
            label="detachable_pod_skirt",
        )
        f.extrusion(
            GRAPHITE,
            2,
            detail_z[0],
            detail_z[1],
            [
                (a + 1.1, pod_bot + 0.22),
                (a + 1.45, pod_top - 0.22),
                (b - 1.45, pod_top - 0.22),
                (b - 1.1, pod_bot + 0.22),
            ],
            bevel=0.02,
            label="pod_recess",
        )
        f.box(
            IVORY if pod_index == 0 else ORANGE,
            (a + 1.4, pod_bot + 0.28, accent_z[0]),
            (a + 4.6, pod_bot + 0.46, accent_z[1]),
            bevel=0.015,
            label="pod_tier_stroke",
        )


def _bow_relief(m, large):
    m.member(m.base)
    if large:
        panel_outline = [(31.4, 7.13), (39.5, 7.13), (42.42, 5.62), (40.85, 4.98)]
        panel_z = [(4.46, 8.65), (8.85, 13.35), (13.55, 19.34)]
        chevron_x = 33.0
        chevron_y = 7.02
        hatches = [(32.6, 9.3, 2.8, 1.6), (35.0, 15.0, 3.0, 1.65)]
        deck_y = 7.08
        optic_x = (40.7, 42.25)
        optic_low = 5.65
        optic_high = 6.45
        optic_y = 6.05
        optic_z = (6.0, 7.15)
        optic_depth = 0.9
        optic_radius = 0.29
        brow_y = (6.38, 6.58)
        tier_strokes = [
            (IVORY, (31.8, 7.07, 5.0), (33.4, 7.28, 5.34)),
            (ORANGE, (37.4, 7.07, 16.8), (39.2, 7.3, 17.16)),
        ]
        lip_x = (38.7, 40.6)
        lip_y = (3.96, 4.26)
        lip_z = (5.4, 10.9, 16.4)
        lip_depth = 0.7
    else:
        panel_outline = [(18.35, 7.17), (27.05, 7.17), (28.62, 6.15), (27.47, 5.82)]
        panel_z = [(4.22, 6.65), (6.82, 9.1), (9.27, 11.78)]
        chevron_x = 21.0
        chevron_y = 7.06
        hatches = [(19.4, 5.0, 2.1, 1.25), (21.1, 9.75, 2.4, 1.25)]
        deck_y = 7.11
        optic_x = (27.65, 28.55)
        optic_low = 6.0
        optic_high = 6.56
        optic_y = 6.28
        optic_z = (5.0, 5.95)
        optic_depth = 0.72
        optic_radius = 0.22
        brow_y = (6.5, 6.66)
        tier_strokes = [
            (IVORY, (18.9, 7.1, 4.55), (20.4, 7.26, 4.82)),
            (ORANGE, (24.4, 7.1, 10.35), (26.3, 7.28, 10.65)),
        ]
        lip_x = (26.6, 28.9)
        lip_y = (4.43, 4.72)
        lip_z = (4.75, 7.55, 10.35)
        lip_depth = 0.55

    for i, (z0, z1) in enumerate(panel_z):
        panel_mat = IVORY if i == (2 if large else 0) else PLATE
        m.extrusion(
            panel_mat,
            2,
            z0,
            z1,
            panel_outline,
            bevel=0.045,
            label="glacis_relief_panel",
        )
        x = chevron_x + i * (1.4 if large else 1.6)
        m.extrusion(
            GRAPHITE,
            2,
            z0 + 0.35,
            z0 + 1.15,
            [
                (x, chevron_y),
                (x + 1.55, chevron_y),
                (x + 1.25, chevron_y + 0.19),
                (x - 0.3, chevron_y + 0.19),
            ],
            bevel=0.02,
            label="glacis_oblique_chevron",
        )

    for x, z, width, depth in hatches:
        m.box(
            GRAPHITE,
            (x, deck_y, z),
            (x + width, deck_y + 0.11, z + depth),
            bevel=0.025,
            cut=0.06,
            label="glacis_hatch_recess",
        )
        m.box(
            PLATE,
            (x + 0.14, deck_y + 0.09, z + 0.12),
            (x + width - 0.14, deck_y + 0.22, z + depth - 0.12),
            bevel=0.025,
            cut=0.08,
            label="glacis_hatch_lid",
        )

    for z in optic_z:
        m.box(
            GRAPHITE,
            (optic_x[0], optic_low, z),
            (optic_x[1], optic_high, z + optic_depth),
            bevel=0.06,
            cut=0.12,
            label="bow_optic_housing",
        )
        m.role = 5
        m.cylinder(
            OPTIC,
            0,
            optic_x[1] - 0.07,
            optic_x[1] + 0.18,
            optic_y,
            z + optic_depth * 0.5,
            optic_radius,
            sides=10,
            bevel=0.025,
            label="bow_recessed_optic",
        )
        m.role = 1
        m.box(
            IVORY,
            (optic_x[0] + 0.25, brow_y[0], z - 0.04),
            (optic_x[1] - 0.07, brow_y[1], z + optic_depth + 0.04),
            bevel=0.025,
            label="bow_optic_brow",
        )

    for mat, lo, hi in tier_strokes:
        m.box(mat, lo, hi, bevel=0.025, label="bow_tier_stroke")
    for z in lip_z:
        m.box(
            STEEL,
            (lip_x[0], lip_y[0], z),
            (lip_x[1], lip_y[1], z + lip_depth),
            bevel=0.04,
            cut=0.08,
            label="segmented_bow_lip",
        )


def _artillery_t1():
    m = Model(
        "Artillery",
        size=(32, 15, 16),
        mm=200,
        core=(13, 4, 6, 4),
        split=9,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None
    m.role = 1

    m.box(GRAPHITE, (3, 3.3, 4), (28.5, 4.0, 12), bevel=0.15, cut=0.5, label="keel")
    m.box(GRAPHITE, (9, 4, 4), (23, 8.0, 6), bevel=0.12, cut=0.35, label="core_port_wall")
    m.box(GRAPHITE, (9, 4, 10), (23, 8.0, 12), bevel=0.12, cut=0.35, label="core_starboard_wall")
    m.box(STEEL, (12, 4, 6), (13, 8, 10), bevel=0.08, label="core_rear_bulkhead")
    m.box(STEEL, (17, 4, 6), (18, 8, 10), bevel=0.08, label="core_front_bulkhead")
    m.box(GRAPHITE, (9, 8, 4), (24, 9, 12), bevel=0.14, cut=0.45, label="armoured_roof")
    m.box(STEEL, (18, 3.8, 4.4), (29, 4.5, 11.6), bevel=0.12, cut=0.3, label="front_belly")
    m.extrusion(
        IVORY,
        2,
        4.0,
        12.0,
        [(18, 6.8), (27.4, 6.8), (30.3, 4.9), (28.9, 4.15)],
        bevel=0.1,
        label="sloping_front_boot",
    )
    m.extrusion(
        PLATE,
        2,
        4.25,
        11.75,
        [(18, 7.15), (27.2, 7.15), (28.5, 6.15), (27.4, 5.7)],
        bevel=0.07,
        label="glacis_team_inlay",
    )
    _bow_relief(m, False)

    m.role = 3
    m.extrusion(
        GRAPHITE,
        2,
        4.5,
        11.5,
        [(2.8, 4.1), (3.4, 7.8), (6, 8.4), (11.8, 7.8), (12, 4.1)],
        bevel=0.16,
        label="engine_cradle",
    )
    m.cylinder(STEEL, 2, 5.0, 11.0, 7.0, 6.1, 1.5, sides=12, bevel=0.12, label="engine_block")
    m.box(COPPER, (3.0, 4.5, 5.0), (4.0, 7.9, 11.0), bevel=0.08, label="rear_heat_manifold")
    for i in range(7):
        z = 5.0 + i * 0.92
        m.box(GRAPHITE, (2.55, 4.65, z), (3.25, 7.75, z + 0.38), bevel=0.035, label="rear_heat_fin")
    for i in range(5):
        x = 5.0 + i * 1.25
        m.box(COPPER, (x, 7.75, 5.3), (x + 0.42, 8.45, 10.7), bevel=0.035, label="top_engine_fin")
    m.cylinder(ENERGY, 0, 3.0, 4.0, 6.0, 8.0, 0.42, sides=10, bevel=0.05, label="engine_jewel")
    m.role = 1

    side_outline = [(8.5, 5.0), (22.5, 5.2), (25.0, 7.0), (21.5, 8.2), (10.0, 7.7)]
    m.extrusion(PLATE, 2, 3.82, 4.25, side_outline, bevel=0.08, label="port_armour_fold")
    m.extrusion(PLATE, 2, 11.75, 12.18, side_outline, bevel=0.08, label="starboard_armour_fold")
    m.extrusion(
        IVORY,
        2,
        3.67,
        3.86,
        [(10.0, 6.0), (20.5, 6.15), (22.0, 7.05), (11.0, 6.9)],
        bevel=0.035,
        label="port_ivory_flash",
    )
    m.extrusion(
        IVORY,
        2,
        12.14,
        12.33,
        [(10.0, 6.0), (20.5, 6.15), (22.0, 7.05), (11.0, 6.9)],
        bevel=0.035,
        label="starboard_ivory_flash",
    )
    for z, sign in ((3.67, -1), (12.33, 1)):
        for x in (11.0, 16.0, 21.0):
            m.bolt(2, z, sign, x, 7.25, r=0.13, mat=ALLOY)
    m.cylinder(GRAPHITE, 1, 8.65, 9.0, 8.0, 15.0, 4.5, sides=16, bevel=0.08, label="slew_bearing")
    m.cylinder(ALLOY, 1, 8.82, 9.0, 8.0, 15.0, 3.75, sides=16, label="bearing_race")

    _track(m, False, True)
    _track(m, False, False)

    m.member("crown", parent=m.base, pads=3, faces=6)
    m.cylinder(GRAPHITE, 1, 9.0, 9.68, 8.0, 15.0, 4.5, sides=16, bevel=0.08, label="rotating_plate")
    m.extrusion(
        GRAPHITE,
        1,
        9.25,
        10.10,
        [(4.0, 8.0), (5.0, 6.0), (9.5, 6.0), (12.0, 10.0), (12.0, 20.0), (10.0, 24.0), (5.5, 23.0), (4.0, 18.0)],
        bevel=0.13,
        label="crown_deck",
    )
    m.extrusion(
        PLATE,
        1,
        10.04,
        10.24,
        [(4.4, 8.0), (5.3, 6.7), (8.7, 6.7), (10.8, 10.0), (9.8, 14.0), (5.0, 13.0)],
        bevel=0.04,
        label="crown_paint_wedge",
    )
    for z in (3.35, 11.55):
        m.cylinder(STEEL, 2, z, z + 1.1, 14.0, 10.85, 1.1, sides=12, bevel=0.09, label="armoured_hinge")
        m.cylinder(PLATE, 2, z - 0.08, z + 0.18, 14.0, 10.85, 0.82, sides=10, bevel=0.05, label="hinge_cap")
        m.tube(COPPER, (14.0, 10.85, z + 0.55), (19.0, 11.15, z + 0.55), 0.24, sides=8)

    m.member("counterweight", parent="crown", pads=2, faces=4)
    m.box(STEEL, (6.0, 9.9, 5.8), (8.0, 10.65, 7.0), bevel=0.07, label="counterweight_foot")
    m.box(STEEL, (6.0, 9.9, 9.0), (8.0, 10.65, 10.2), bevel=0.07, label="counterweight_foot")
    m.extrusion(
        IVORY,
        2,
        5.2,
        10.8,
        [(4.5, 10.2), (5.0, 12.8), (7.8, 14.1), (11.5, 12.7), (11.0, 10.2)],
        bevel=0.15,
        label="rear_counterweight",
    )
    m.extrusion(
        PLATE,
        2,
        5.0,
        5.35,
        [(5.0, 10.65), (5.35, 12.55), (7.7, 13.55), (10.3, 12.35), (10.0, 10.65)],
        bevel=0.05,
        label="counterweight_paint",
    )
    for i in range(5):
        x = 5.6 + i * 0.92
        m.box(GRAPHITE, (x, 11.0, 10.65), (x + 0.35, 12.5, 11.0), bevel=0.03, label="counterweight_vent")
    m.box(ORANGE, (5.0, 12.0, 6.0), (5.35, 12.55, 9.8), bevel=0.04, label="saffron_rear_marker")

    m.member("recoil", parent="crown", pads=3, faces=4)
    m.box(GRAPHITE, (11.0, 9.95, 6.1), (23.5, 10.55, 9.9), bevel=0.1, cut=0.25, label="recoil_bed")
    for z in (5.25, 9.55):
        m.box(STEEL, (10.0, 10.15, z), (25.0, 10.85, z + 1.05), bevel=0.08, cut=0.18, label="recoil_rail")
        m.cylinder(COPPER, 0, 11.0, 23.8, 11.05, z + 0.52, 0.34, sides=10, bevel=0.04, label="recoil_ram")
        m.cylinder(GRAPHITE, 0, 11.0, 15.0, 11.05, z + 0.52, 0.53, sides=10, bevel=0.05, label="ram_sleeve")
    for x in (12.0, 20.5):
        m.box(ALLOY, (x, 10.45, 5.55), (x + 1.1, 11.25, 10.45), bevel=0.06, cut=0.14, label="sled_cross_tie")

    m.member("gun", parent="recoil", pads=2, faces=6)
    m.role = 4
    m.extrusion(
        GRAPHITE,
        0,
        14.0,
        20.2,
        [(10.0, 6.2), (12.7, 5.8), (13.8, 7.5), (13.1, 9.8), (10.2, 10.0), (9.7, 8.1)],
        bevel=0.12,
        label="howitzer_breech",
    )
    m.cylinder(STEEL, 0, 17.5, 31.0, 11.5, 7.5, 1.05, sides=16, bevel=0.08, label="barrel_tube")
    for x in (19.0, 24.0, 29.0):
        _annulus_x(m, GRAPHITE, x, x + 0.5, 11.5, 7.5, 1.0, 1.5, sides=8, label="brace_collar")
    m.tube(STEEL, (18.2, 12.82, 7.5), (29.45, 12.82, 7.5), 0.19, sides=8)
    m.tube(COPPER, (18.0, 11.5, 5.95), (29.45, 11.5, 5.95), 0.18, sides=8)
    m.tube(COPPER, (18.0, 11.5, 9.05), (29.45, 11.5, 9.05), 0.18, sides=8)
    m.extrusion(
        PLATE,
        0,
        19.4,
        25.2,
        [(12.62, 6.55), (13.18, 6.95), (13.18, 8.05), (12.62, 8.45)],
        bevel=0.05,
        label="barrel_top_shroud",
    )
    m.box(IVORY, (20.0, 13.1, 7.05), (24.6, 13.28, 7.95), bevel=0.025, label="barrel_ivory_stripe")
    _annulus_x(m, GRAPHITE, 29.8, 32.0, 11.5, 7.5, 0.78, 1.72, sides=12, label="muzzle_brake")
    _annulus_x(m, ALLOY, 31.55, 32.0, 11.5, 7.5, 1.38, 1.8, sides=12, label="muzzle_crown")
    _annulus_x(m, COPPER, 31.72, 32.0, 11.5, 7.5, 0.78, 1.02, sides=12, label="bore_lip")
    m.cylinder(GRAPHITE, 0, 30.92, 31.04, 11.5, 7.5, 0.77, sides=12, label="bore_shadow")
    m.barrel((18, 11, 7), (31, 12, 8), axis=0)
    m.role = 1

    m.member("magazine", parent="crown", pads=2, faces=4)
    m.box(STEEL, (11.5, 9.95, 10.1), (14.8, 10.55, 11.6), bevel=0.08, label="magazine_foot")
    m.cylinder(GRAPHITE, 2, 10.35, 12.6, 13.0, 11.7, 1.35, sides=12, bevel=0.1, label="ready_magazine")
    m.cylinder(PLATE, 2, 12.45, 12.72, 13.0, 11.7, 1.12, sides=10, bevel=0.06, label="magazine_cover")
    for i in range(4):
        x = 11.9 + i * 0.72
        m.cylinder(IVORY, 0, x, x + 0.48, 12.55, 11.55, 0.32, sides=8, bevel=0.035, label="ready_round")
    m.box(ENERGY, (14.15, 11.25, 12.48), (14.5, 12.15, 12.75), bevel=0.035, label="feed_indicator")

    m.member("sensor", parent="crown", pads=2, faces=4)
    m.box(GRAPHITE, (19.2, 10.0, 10.15), (21.6, 11.5, 11.75), bevel=0.1, cut=0.2, label="sensor_riser")
    m.role = 5
    m.extrusion(
        IVORY,
        2,
        10.2,
        11.5,
        [(19.6, 11.1), (20.0, 13.8), (21.2, 14.35), (22.0, 13.6), (21.6, 11.1)],
        bevel=0.08,
        label="sensor_head",
    )
    m.cylinder(OPTIC, 0, 21.75, 22.25, 13.25, 10.85, 0.48, sides=12, bevel=0.05, label="rangefinder_eye")
    m.cylinder(DISPLAY, 0, 22.15, 22.32, 13.25, 10.85, 0.28, sides=10, label="rangefinder_lens")
    m.box(ENERGY, (20.25, 14.05, 10.45), (20.65, 14.32, 11.25), bevel=0.04, label="sensor_status")
    m.role = 1
    return m


def _artillery_t2():
    m = Model(
        "ArtilleryT2",
        size=(46, 23, 24),
        mm=200,
        core=(19, 4, 10, 4),
        split=10,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None
    m.role = 1

    m.box(GRAPHITE, (3.5, 3.35, 5), (41.5, 4.0, 19), bevel=0.18, cut=0.65, label="spine")
    m.box(GRAPHITE, (14, 4, 5), (32, 8, 10), bevel=0.15, cut=0.45, label="core_port_wall")
    m.box(GRAPHITE, (14, 4, 14), (32, 8, 19), bevel=0.15, cut=0.45, label="core_starboard_wall")
    m.box(STEEL, (18, 4, 10), (19, 8, 14), bevel=0.08, label="core_aft_bulkhead")
    m.box(STEEL, (23, 4, 10), (24, 8, 14), bevel=0.08, label="core_fore_bulkhead")
    m.box(GRAPHITE, (14, 8, 5), (33, 9, 19), bevel=0.16, cut=0.55, label="citadel_roof")
    m.extrusion(
        GRAPHITE,
        2,
        5.0,
        19.0,
        [(30, 4.0), (40.5, 4.0), (43.5, 6.0), (40.0, 8.4), (30, 8.4)],
        bevel=0.18,
        label="forward_carriage",
    )
    m.extrusion(
        IVORY,
        2,
        4.7,
        19.3,
        [(31, 7.1), (39.7, 7.1), (42.3, 5.6), (40.8, 4.8)],
        bevel=0.1,
        label="forward_armour_fold",
    )
    m.extrusion(
        PLATE,
        2,
        4.45,
        4.75,
        [(32, 7.55), (39.2, 7.55), (40.2, 6.8), (33.0, 6.55)],
        bevel=0.05,
        label="forward_paint_fold",
    )
    _bow_relief(m, True)

    m.role = 3
    m.extrusion(
        GRAPHITE,
        2,
        5.5,
        18.5,
        [(3.0, 4.0), (3.8, 7.8), (7.0, 8.7), (14.0, 8.0), (15.0, 4.0)],
        bevel=0.18,
        label="engine_cradle",
    )
    for z in (7.0, 12.0):
        m.cylinder(STEEL, 2, z, z + 5.0, 8.5, 6.0, 1.65, sides=14, bevel=0.12, label="turbine_block")
        m.cylinder(COPPER, 2, z - 0.25, z + 0.35, 8.5, 6.0, 1.25, sides=12, bevel=0.08, label="turbine_manifold")
    m.box(COPPER, (3.0, 4.4, 6.0), (4.2, 8.0, 18.0), bevel=0.08, label="radiator_header")
    for i in range(11):
        z = 6.0 + i * 1.08
        m.box(GRAPHITE, (2.65, 4.6, z), (3.45, 7.85, z + 0.42), bevel=0.035, label="radiator_fin")
    for i in range(6):
        x = 6.0 + i * 1.3
        m.box(COPPER, (x, 8.0, 6.3), (x + 0.42, 8.75, 17.7), bevel=0.035, label="dorsal_heat_fin")
    m.box(ENERGY, (3.35, 5.4, 10.9), (3.75, 7.0, 13.1), bevel=0.06, label="engine_energy_cell")
    m.role = 1

    side_outline = [(13.0, 5.0), (31.5, 5.1), (35.0, 7.2), (30.0, 8.4), (15.0, 7.8)]
    m.extrusion(PLATE, 2, 4.72, 5.25, side_outline, bevel=0.09, label="port_hull_fold")
    m.extrusion(PLATE, 2, 18.75, 19.28, side_outline, bevel=0.09, label="starboard_hull_fold")
    for z in (4.5, 19.25):
        m.box(IVORY, (17.0, 6.0, z), (28.5, 6.55, z + 0.25), bevel=0.04, cut=0.3, label="hull_ivory_band")
        for x in (15.0, 23.0, 32.0):
            m.bolt(2, z, -1 if z < 12 else 1, x, 7.2, r=0.16, mat=ALLOY)
    m.cylinder(GRAPHITE, 1, 8.65, 10.0, 12.0, 24.0, 6.0, sides=20, bevel=0.1, label="slew_bearing")
    m.cylinder(ALLOY, 1, 9.65, 10.0, 12.0, 24.0, 5.15, sides=20, bevel=0.06, label="slew_race")

    _track(m, True, True)
    _track(m, True, False)

    m.member("crown", parent=m.base, pads=4, faces=6)
    m.cylinder(GRAPHITE, 1, 10.0, 10.85, 12.0, 24.0, 6.0, sides=20, bevel=0.1, label="rotating_plate")
    m.extrusion(
        GRAPHITE,
        1,
        10.25,
        11.15,
        [(5.0, 12.0), (7.0, 7.0), (15.0, 5.5), (19.0, 9.0), (18.5, 34.0), (15.0, 38.0), (7.0, 35.0), (5.0, 28.0)],
        bevel=0.16,
        label="carriage_crown",
    )
    m.extrusion(
        PLATE,
        1,
        11.08,
        11.28,
        [(5.5, 13.0), (7.4, 8.0), (13.5, 6.5), (16.5, 9.0), (14.0, 18.0), (6.0, 20.0)],
        bevel=0.05,
        label="crown_team_wedge",
    )
    m.box(STEEL, (17.0, 11.1, 9.0), (27.5, 13.7, 15.0), bevel=0.15, cut=0.45, label="launcher_pedestal")
    for z in (7.0, 16.0):
        m.cylinder(STEEL, 2, z, z + 1.0, 25.0, 12.2, 1.35, sides=12, bevel=0.09, label="elevation_trunnion")
        m.cylinder(COPPER, 2, z - 0.08, z + 0.18, 25.0, 12.2, 0.9, sides=10, bevel=0.05, label="trunnion_cap")

    m.member("carousel", parent="crown", pads=3, faces=5)
    m.box(GRAPHITE, (11.0, 10.95, 11.0), (15.5, 16.3, 13.0), bevel=0.12, cut=0.3, label="carousel_pedestal")
    m.cylinder(STEEL, 0, 9.0, 18.0, 16.0, 12.0, 1.15, sides=14, bevel=0.09, label="carousel_axle")
    _annulus_x(m, ALLOY, 12.02, 12.98, 16.0, 12.0, 1.95, 3.25, sides=16, label="carousel_rotor_ring")
    m.box(ALLOY, (12.02, 12.5, 11.25), (12.98, 19.5, 12.75), bevel=0.05, label="carousel_spider_arm")
    m.box(ALLOY, (12.02, 15.25, 8.5), (12.98, 16.75, 15.5), bevel=0.05, label="carousel_spider_arm")
    for i in range(8):
        a = 2 * pi * i / 8
        cy = 16.0 + 3.5 * cos(a)
        cz = 12.0 + 3.5 * sin(a)
        m.tube(ALLOY, (12.5, 16.0, 12.0), (12.5, cy, cz), 0.3, sides=8)
        m.cylinder(IVORY, 0, 9.0, 17.0, cy, cz, 0.82, sides=10, bevel=0.07, label="canister")
        m.cylinder(COPPER, 0, 8.8, 9.2, cy, cz, 0.7, sides=10, bevel=0.04, label="cassette_cap")
        m.cylinder(GRAPHITE, 0, 12.0, 12.55, cy, cz, 0.87, sides=10, bevel=0.035, label="cassette_lock")
        m.cylinder(ENERGY, 0, 16.65, 17.1, cy, cz, 0.54, sides=10, bevel=0.035, label="charged_cassette_tip")

    m.member("hood", parent="crown", pads=2, faces=5)
    for z in (6.15, 16.95):
        m.box(STEEL, (14.6, 10.95, z), (18.0, 14.8, z + 0.9), bevel=0.09, cut=0.15, label="hood_support")
    for i in range(6):
        a = -2.1 + i * 0.7
        b = a + 0.7
        x0, x1 = 14.0, 21.0
        inner, outer = 4.6, 5.5

        def hp(x, r, t):
            return (x, 16.0 + r * cos(t), 12.0 + r * sin(t))

        v = [hp(x0, inner, a), hp(x0, outer, a), hp(x0, outer, b), hp(x0, inner, b), hp(x1, inner, a), hp(x1, outer, a), hp(x1, outer, b), hp(x1, inner, b)]
        m.add(GRAPHITE, [[v[0], v[1], v[2], v[3]], [v[4], v[5], v[6], v[7]], [v[0], v[1], v[5], v[4]], [v[1], v[2], v[6], v[5]], [v[2], v[3], v[7], v[6]], [v[3], v[0], v[4], v[7]]], "carousel_hood")
        if i in (1, 2, 3):
            m.tube(PLATE, hp(14.2, 5.53, (a + b) * 0.5), hp(20.8, 5.53, (a + b) * 0.5), 0.22, sides=8)
    m.box(IVORY, (14.4, 20.95, 10.8), (20.6, 21.55, 13.2), bevel=0.08, cut=0.25, label="hood_crest")

    m.member("launcher", parent="crown", pads=3, faces=6)
    m.role = 4
    m.extrusion(
        GRAPHITE,
        0,
        17.5,
        24.0,
        [(13.0, 9.0), (18.8, 8.7), (20.0, 10.5), (20.0, 13.5), (18.8, 15.3), (13.0, 15.0), (12.0, 12.0)],
        bevel=0.14,
        label="cassette_breech",
    )
    m.cylinder(STEEL, 0, 18.0, 43.0, 16.0, 12.0, 2.55, sides=20, bevel=0.1, label="canister_pathway")
    for x in (22.0, 31.0, 40.0):
        _annulus_x(m, GRAPHITE, x, x + 0.65, 16.0, 12.0, 2.45, 3.08, sides=10, label="pathway_collar")
    for z in (8.85, 14.55):
        m.cylinder(COPPER, 0, 20.0, 40.5, 16.0, z, 0.34, sides=10, bevel=0.045, label="recoil_conduit")
    _annulus_x(m, GRAPHITE, 41.5, 45.5, 16.0, 12.0, 2.35, 4.1, sides=12, label="wide_bore_muzzle")
    _annulus_x(m, ALLOY, 44.95, 45.5, 16.0, 12.0, 3.55, 4.2, sides=12, label="muzzle_armour_lip")
    _annulus_x(m, COPPER, 45.05, 45.5, 16.0, 12.0, 2.35, 2.68, sides=12, label="bore_liner")
    m.cylinder(GRAPHITE, 0, 42.9, 43.05, 16.0, 12.0, 2.33, sides=16, label="deep_bore_shadow")
    m.barrel((20, 15, 11), (43, 16, 12), axis=0)
    m.role = 1

    for left in (True, False):
        name = "port_shroud" if left else "starboard_shroud"
        m.member(name, parent="launcher", pads=3, faces=5)
        z0, z1 = (5.8, 9.0) if left else (15.0, 18.2)
        outer_z = (5.8, 6.55) if left else (17.45, 18.2)
        m.extrusion(
            PLATE,
            2,
            outer_z[0],
            outer_z[1],
            [(18.5, 13.2), (20.0, 20.1), (39.5, 20.4), (44.0, 18.7), (42.5, 13.2)],
            bevel=0.13,
            label="long_shroud_armour",
        )
        m.box(GRAPHITE, (19.0, 12.8, z0), (43.0, 13.8, z1), bevel=0.11, cut=0.3, label="lower_shroud_rail")
        m.box(IVORY, (20.0, 19.35, z0), (41.5, 20.35, z1), bevel=0.11, cut=0.35, label="upper_shroud_rail")
        for x in (20.0, 29.0, 38.0):
            if left:
                lug_z = (6.4, 10.0)
            else:
                lug_z = (14.0, 17.6)
            m.box(STEEL, (x, 14.0, lug_z[0]), (x + 1.5, 17.2, lug_z[1]), bevel=0.09, cut=0.18, label="shroud_lug")
        for x in (23.0, 32.5):
            if left:
                zz = 5.62
                sign = -1
            else:
                zz = 18.2
                sign = 1
            m.box(COPPER, (x, 15.0, zz), (x + 3.8, 15.45, zz + 0.2), bevel=0.035, label="shroud_copper_flash")
            for dx in (0.0, 3.4):
                m.bolt(2, zz, sign, x + dx + 0.2, 18.4, r=0.16, mat=ALLOY)
        m.box(ENERGY, (39.0, 18.0, outer_z[0] - 0.06), (41.5, 18.35, outer_z[1] + 0.06), bevel=0.04, label="shroud_status_light")

    m.member("counterweight", parent="crown", pads=2, faces=5)
    m.box(STEEL, (5.0, 10.95, 6.2), (8.0, 11.8, 9.8), bevel=0.09, label="counterweight_foot")
    m.extrusion(
        IVORY,
        2,
        5.8,
        9.8,
        [(3.8, 11.2), (4.5, 15.8), (6.2, 17.2), (8.6, 15.5), (8.6, 11.2)],
        bevel=0.15,
        label="offset_counterweight",
    )
    m.extrusion(
        PLATE,
        2,
        5.55,
        5.9,
        [(4.25, 11.7), (4.8, 15.4), (6.2, 16.45), (8.0, 15.0), (8.0, 11.7)],
        bevel=0.06,
        label="counterweight_paint",
    )
    for i in range(5):
        y = 12.0 + i * 0.72
        m.box(GRAPHITE, (3.55, y, 6.4), (4.15, y + 0.28, 9.2), bevel=0.03, label="counterweight_vent")
    m.box(ORANGE, (5.0, 16.1, 5.65), (7.2, 16.55, 5.95), bevel=0.04, label="counterweight_marker")

    m.member("sensor", parent="starboard_shroud", pads=2, faces=4)
    m.box(GRAPHITE, (30.0, 19.75, 16.0), (33.5, 20.65, 18.0), bevel=0.1, cut=0.2, label="sensor_foot")
    m.role = 5
    m.extrusion(
        IVORY,
        2,
        16.1,
        17.9,
        [(30.5, 20.5), (31.0, 22.1), (32.4, 22.65), (34.0, 21.7), (33.5, 20.5)],
        bevel=0.09,
        label="sensor_cowl",
    )
    m.cylinder(OPTIC, 0, 33.1, 33.8, 21.45, 17.0, 0.62, sides=12, bevel=0.06, label="survey_eye")
    m.cylinder(DISPLAY, 0, 33.65, 33.85, 21.45, 17.0, 0.37, sides=12, label="survey_lens")
    m.box(ENERGY, (31.0, 22.25, 16.35), (32.3, 22.5, 17.65), bevel=0.04, label="sensor_beacon")
    m.role = 1
    return m


def build(kind):
    if kind == "Artillery":
        return _artillery_t1()
    if kind == "ArtilleryT2":
        return _artillery_t2()
    raise ValueError(kind)
