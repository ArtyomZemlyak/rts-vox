from math import cos, pi, sin

from foundry.form import Frame, Model
from meridian import (
    PLATE,
    GRAPHITE,
    OPTIC,
    RUBBER,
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

_HEIGHTS = (26, 31, 45, 55)
_BAYS = ((24, 16), (28, 20), (42, 28), (44, 32))
_KINDS = {
    "KilFactoryT1": 1,
    "KilFactoryT2": 2,
    "KilFactoryT3": 3,
    "KilFactoryT4": 4,
}


def _pair(f: Frame, mat, x0, x1, y0, y1, z0, z1, **kwargs):
    f.box(mat, (x0, y0, z0), (x1, y1, z1), **kwargs)
    f.box(mat, (x0, y0, 60 - z1), (x1, y1, 60 - z0), **kwargs)


def _xy(f: Frame, mat, z0, z1, outline, **kwargs):
    f.extrusion(mat, 2, z0, z1, outline, **kwargs)


def _xy_pair(f: Frame, mat, z0, z1, outline, **kwargs):
    _xy(f, mat, z0, z1, outline, **kwargs)
    _xy(f, mat, 60 - z1, 60 - z0, outline, **kwargs)


def _tube_pair(f: Frame, mat, p, q, radius, sides=8):
    f.tube(mat, p, q, radius, sides=sides)
    f.tube(
        mat,
        (p[0], p[1], 60 - p[2]),
        (q[0], q[1], 60 - q[2]),
        radius,
        sides=sides,
    )


def _ring(f: Frame, mat, x, y, z0, z1, inner, outer, steps=16):
    for i in range(steps):
        f.arc(
            mat,
            x,
            y,
            z0,
            z1,
            inner,
            outer,
            2 * pi * i / steps,
            2 * pi * (i + 1) / steps,
            bevel=0.035,
        )



def _side_walls(m: Model, tier: int):
    width, h = _BAYS[tier - 1]
    edge = (60 - width) // 2
    _pair(m, GRAPHITE, 4, 79, 0, 1.2, 1, edge, bevel=0.16, cut=0.55, label="continuous_ground_skid")
    _pair(m, GRAPHITE, 4, 79, 1, 3, 1, 3, bevel=0.16, label="outer_foundation_skirt")
    _pair(m, GRAPHITE, 4, 79, 1, 3, edge - 2, edge, bevel=0.14, label="inner_foundation_rail")
    for x in (5, 17, 29, 41, 53, 65, 77):
        _pair(m, STEEL, x, x + 2, 1, 3, 2.5, edge - 1.5, bevel=0.1, label="foundation_cross_tie")
    _pair(m, PLATE, 6, 78, 3, h + 2, 4, 5, bevel=0.12, label="structural_side_wall")
    _pair(m, GRAPHITE, 6, 78, h - 3, h + 2, 3, 4, bevel=0.14, label="clerestory_outer_frame")
    _pair(m, GRAPHITE, 6, 78, h - 3, h + 2, 6, 7, bevel=0.14, label="clerestory_inner_frame")
    _pair(m, GRAPHITE, 6, 78, h + 1, h + 2, 4, 6, bevel=0.12, label="clerestory_top_beam")
    _pair(m, ALLOY, 6, 78, h + 1, h + 3, 2, 5, bevel=0.12, label="roof_edge_flange")

    for x in range(7, 76):
        mat = GRAPHITE if x % 6 == 0 else SLATE if x % 6 == 1 else DISPLAY
        _pair(m, mat, x, x + 1, h - 2, h, 2.75, 4.15, bevel=0.04, label="clerestory_light_cell")
    for x in (7, 15, 69, 75):
        _pair(m, SLATE, x, x + 3, 0, h + 3, 2, 7, bevel=0.18, cut=0.4, label="load_bearing_pier")
        _pair(m, PLATE, x - 0.25, x + 3.25, 3, 5, 1, 3, bevel=0.12, label="pier_team_foot")
        _pair(m, ALLOY, x - 0.2, x + 3.2, h - 1, h, 1, 3, bevel=0.08, label="pier_capital")
        for y in (6.0, h - 4.0):
            if y < h - 1:
                for side_z in (1.85, 58.0):
                    m.cylinder(COPPER, 2, side_z, side_z + 0.3, x + 1.5, y, 0.22, sides=8, label="pier_lock")

    for x in (10, 70):
        _pair(m, GRAPHITE, x, x + 5, 1, 11, 0, 5, bevel=0.22, cut=0.7, label="transformer_buttress")
        _pair(m, STEEL, x + 1, x + 4, 2, 10, 0.0, 1.1, bevel=0.1, label="transformer_cover")
        for y in (4, 6, 8):
            _pair(m, SLATE, x + 1, x + 4, y, y + 0.65, 0.0, 0.35, bevel=0.04, label="transformer_louvre")
        _pair(m, OPTIC, x + 1, x + 4, 9, 10, 0.0, 0.3, bevel=0.04, label="transformer_status")
        _pair(m, COPPER, x + 0.4, x + 1.0, 1.2, 2.2, 0, 5.2, bevel=0.04, label="transformer_bus")

    bus_y = max(10, h - 5)
    _pair(m, COPPER, 13, 72, bus_y, bus_y + 1.5, 2, 4.7, bevel=0.1, label="side_copper_bus")
    for x in range(17, 71, 7):
        _pair(m, STEEL, x, x + 1, bus_y - 0.35, bus_y + 1.85, 1.4, 4.2, bevel=0.06, label="bus_support_clamp")

    for x0, x1 in ((19, 29), (45, 55), (58, 67)):
        if x0 < 58:
            _pair(m, SLATE, x0, x1, 3.4, min(h - 4, 10), 3.55, 4.15, bevel=0.08, label="recessed_wall_panel")
        for x in (x0 + 1, x1 - 2):
            top = min(h - 4, bus_y - 1)
            if top > 7:
                outline = [(x, 4), (x + 0.8, 4), (x + 4.2, top), (x + 3.4, top)]
                _xy_pair(m, STEEL, 3.35, 4.35, outline, bevel=0.05, label="wall_diagonal_rib")


def _fan(m: Model, x: float, z0: float, z1: float):
    y = 8.0
    m.box(STEEL, (x - 7, 1, min(z0, z1)), (x + 7, 15, max(z0, z1)), bevel=0.2, cut=0.8, axis=2, label="fan_armoured_housing")
    back0 = 0.7 if z0 == 0 else 59.0
    back1 = 1.4 if z0 == 0 else 59.7
    m.cylinder(RUBBER, 2, back0, back1, x, y, 5.95, sides=20, label="deep_fan_recess")
    ring0, ring1 = ((0.0, 3.85) if z0 == 0 else (56.15, 60.0))
    _ring(m, ALLOY, x, y, ring0, ring1, 5.55, 6.45, steps=16)
    _ring(m, GRAPHITE, x, y, ring0, ring1, 6.45, 6.9, steps=16)
    blade0, blade1 = ((0.3, 1.05) if z0 == 0 else (58.95, 59.7))
    for i in range(6):
        a = i * pi / 3
        points = []
        for radius, angle in ((1.35, a - 0.12), (5.35, a + 0.12), (5.1, a + 0.52), (2.0, a + 0.43)):
            points.append((x + radius * cos(angle), y + radius * sin(angle)))
        _xy(m, STEEL, blade0, blade1, points, bevel=0.05, label="swept_fan_vane")
    hub0, hub1 = ((0.0, 1.65) if z0 == 0 else (58.35, 60.0))
    face0, face1 = ((0.0, 0.38) if z0 == 0 else (59.62, 60.0))
    m.cylinder(COPPER, 2, hub0, hub1, x, y, 1.65, sides=16, bevel=0.08, label="fan_copper_spindle")
    m.cylinder(ORANGE, 2, face0, face1, x, y, 0.95, sides=12, bevel=0.05, label="fan_amber_hub")
    for i in range(8):
        a = i * pi / 4
        bx = x + 6.15 * cos(a)
        by = y + 6.15 * sin(a)
        m.cylinder(SLATE, 2, face0, face1, bx, by, 0.22, sides=8, label="fan_frame_bolt")


def _fans(m: Model, tier: int):
    places = {1: (39,), 2: (31, 52), 3: (24, 42, 60), 4: (24, 42, 60)}[tier]
    for x in places:
        _fan(m, float(x), 0.0, 3.7)
        _fan(m, float(x), 56.3, 60.0)


def _portal(m: Model, tier: int):
    width, h = _BAYS[tier - 1]
    edge = (60 - width) // 2
    for y0, y1, nose in ((0, 6, 0), (6, 10, 1), (10, 14, 2), (14, h + 3, 3)):
        if y0 < h + 3:
            _pair(m, ORANGE, nose, 6, y0, min(y1, h + 3), edge - 5, edge, bevel=0.12, label="stepped_orange_portal_pier")
    _pair(m, GRAPHITE, 3, 10, 0, h + 3, 4, edge, bevel=0.24, cut=0.75, label="portal_buttress")
    _pair(m, GRAPHITE, 0, 7, 0, 2, edge - 6, edge, bevel=0.2, cut=0.6, label="portal_ground_outrigger")
    for y0, y1, nose in ((0, 6, 0), (6, 10, 1), (10, 14, 2), (14, h + 3, 3)):
        if y0 >= h + 3:
            continue
        y1 = min(y1, h + 3)
        _pair(m, COPPER, nose, nose + 0.72, y0, y1, edge - 1, edge, bevel=0.06, label="portal_inner_copper_edge")
        for y in range(max(3, int(y0) + 1), int(y1), 3):
            if y + 2 < h:
                _pair(m, DISPLAY, nose, nose + 0.28, y, y + 1.2, edge - 4, edge - 2, bevel=0.04, label="portal_vertical_guide_light")

    m.box(ORANGE, (3, h, edge - 4), (9, h + 4, 60 - edge + 4), bevel=0.22, cut=0.8, axis=0, label="portal_lintel")
    m.box(GRAPHITE, (2, h + 1, 23), (4, h + 3, 37), bevel=0.16, cut=0.5, axis=0, label="portal_tier_indicator_housing")
    for i in range(tier):
        z = 30 - 2 * tier + i * 4
        m.box(OPTIC, (1.85, h + 1.25, z), (2.25, h + 2.75, z + 2), bevel=0.06, label="portal_tier_optic")
    for z in range(edge + 1, 60 - edge - 1, 4):
        m.box(ALLOY, (2.82, h + 3.75, z), (8.5, h + 4.12, z + 1.7), bevel=0.05, label="lintel_armour_tab")
    for x in (4.0, 8.0):
        for z in (edge - 2.5, 60 - edge + 2.5):
            m.cylinder(COPPER, 0, x - 0.12, x + 0.25, h + 1.3, z, 0.28, sides=8, label="lintel_front_lock")

    _pair(m, GRAPHITE, 5, 10, h + 3, h + 5, 5, 10, bevel=0.16, cut=0.45, label="front_vent_base")
    _pair(m, STEEL, 6, 8, h + 5, h + 8, 6, 8, bevel=0.12, label="front_vent_stack")
    _pair(m, SLATE, 5.75, 8.25, h + 7.4, h + 8, 5.75, 8.25, bevel=0.08, label="front_vent_cap")
    _pair(m, ENERGY, 6, 8, h + 8, h + 9, 6, 8, bevel=0.08, label="front_vent_status")


def _gantries(m: Model, tier: int):
    width, h = _BAYS[tier - 1]
    edge = (60 - width) // 2
    _pair(m, COPPER, 6, 58, h, h + 2, edge + 2, edge + 4, bevel=0.12, label="overhead_crane_rail")
    _pair(m, ALLOY, 7, 57, h + 1.75, h + 2.2, edge + 2.35, edge + 3.65, bevel=0.06, label="crane_running_surface")
    for x in (11, 23, 35, 47):
        _pair(m, STEEL, x, x + 4, 3, h, 6, edge, bevel=0.16, cut=0.35, label="gantry_column")
        _pair(m, GRAPHITE, x - 0.35, x + 4.35, 3, 7, edge - 2, edge, bevel=0.14, label="gantry_foot")
        _pair(m, PLATE, x, x + 4, 7, 8, edge - 2, edge, bevel=0.08, label="gantry_team_band")
        _pair(m, ENERGY, x + 1, x + 3, 9, h - 2, edge - 1, edge, bevel=0.06, label="gantry_power_channel")
        m.box(SLATE, (x, h, edge + 4), (x + 3, h + 1.1, 60 - edge - 4), bevel=0.13, cut=0.4, axis=1, label="gantry_crossbeam")
        m.box(OPTIC, (x + 1, h + 0.1, 26), (x + 2, h + 1.15, 34), bevel=0.06, label="gantry_crossbeam_optic")
        m.box(GRAPHITE, (x + 0.3, h + 0.25, 27), (x + 2.7, h + 1.75, 33), bevel=0.14, cut=0.4, label="welding_carriage")
        m.cylinder(COPPER, 1, h + 0.05, h + 1.1, 30, x + 1.5, 1.45, sides=12, bevel=0.08, label="welding_head_collar")
        m.cylinder(OPTIC, 1, h + 0.02, h + 0.38, 30, x + 1.5, 0.65, sides=12, label="welding_head_optic")

        for z0, z1 in ((5.75, min(edge, 8.0)), (60 - min(edge, 8.0), 54.25)):
            if z1 <= z0:
                continue
            m.box(GRAPHITE, (x + 0.5, 4, z0), (x + 3.5, 9, z1), bevel=0.12, label="recessed_welding_controller")
            m.box(DISPLAY, (x + 1, 6, z0), (x + 3, 7.2, min(z1, z0 + 0.35)), bevel=0.04, label="welding_controller_display")
        _tube_pair(m, COPPER, (x + 1, 9, edge - 0.4), (x + 1, h - 2, edge - 0.4), 0.24)
        _tube_pair(m, STEEL, (x + 3, 8, edge - 0.45), (x + 3, h - 3, edge - 0.45), 0.28)
        for y in range(10, h - 2, 5):
            _pair(m, ALLOY, x + 0.65, x + 3.35, y, y + 0.55, edge - 1.2, edge, bevel=0.04, label="gantry_conduit_clamp")

    m.member(m.base)
    m.role = 3
    m.box(GRAPHITE, (56, 2, 25), (64, 3, 35), bevel=0.12, label="rear_transfer_conveyor_bed")
    for z in (25.5, 34.5):
        m.box(STEEL, (56, 2.8, z - 0.35), (64, 4.2, z + 0.35), bevel=0.08, label="conveyor_side_rail")
    for i in range(9):
        x = 56.4 + i * 0.85
        m.cylinder(ALLOY, 2, 26, 34, x, 3.4, 0.65, sides=10, label="conveyor_roller")
    m.role = 1


def _rear_works(m: Model, tier: int):
    _, h = _BAYS[tier - 1]
    m.box(GRAPHITE, (56, 0, 0), (80, 2.2, 60), bevel=0.24, cut=0.85, label="rear_ground_foundation")
    m.box(GRAPHITE, (76, 0, 5), (78, h + 2, 55), bevel=0.22, cut=0.7, label="rear_power_backbone")
    for z0, z1 in ((5, 8), (52, 55)):
        m.box(GRAPHITE, (58.5, 0, z0), (78, h + 2, z1), bevel=0.2, cut=0.6, label="rear_power_side_wall")
    m.box(GRAPHITE, (58.5, 0, 10), (78, 3, 50), bevel=0.18, label="rear_power_floor")
    m.box(GRAPHITE, (58.5, h - 1, 10), (78, h + 2, 50), bevel=0.18, cut=0.5, label="rear_power_roof")
    for x0, x1 in ((61, 63), (69, 72)):
        m.box(GRAPHITE, (x0, 2, 24), (x1, h + 2, 36), bevel=0.14, label="core_chamber_bulkhead")
    for z0, z1 in ((24, 26), (32, 36)):
        m.box(STEEL, (63, 2, z0), (69, 10, z1), bevel=0.12, label="core_chamber_side_armour")
    m.box(STEEL, (63, 2, 26), (69, 4, 32), bevel=0.12, label="core_chamber_lower_cradle")
    m.box(STEEL, (63, 10, 26), (69, 13, 32), bevel=0.12, label="core_chamber_crown")
    m.box(GRAPHITE, (78, 0, 5), (80, h + 2, 55), bevel=0.22, cut=0.7, axis=0, label="rear_armour_wall")
    for z0, z1 in ((5, 17), (43, 55)):
        m.box(SLATE, (56, 0, z0), (59, h + 2, z1), bevel=0.18, cut=0.5, label="service_rack_side_pier")
    m.box(SLATE, (56, 0, 17), (59, 2.2, 43), bevel=0.14, label="service_rack_lower_sill")
    m.box(SLATE, (56, h - 2, 17), (59, h + 2, 43), bevel=0.16, label="service_rack_lintel")

    m.role = 3
    m.box(STEEL, (56.4, 3, 18), (59, 12, 25), bevel=0.2, cut=0.5, axis=0, label="recessed_main_engine")
    m.cylinder(SLATE, 0, 56.0, 59.0, 7.5, 21.5, 3.0, sides=16, bevel=0.12, label="main_engine_turbine")
    for x in (56.1, 57.8):
        m.cylinder(COPPER, 0, x, x + 0.6, 7.5, 21.5, 3.35, sides=16, bevel=0.06, label="engine_field_flange")
    m.cylinder(ENERGY, 0, 55.95, 56.35, 7.5, 21.5, 1.45, sides=12, label="engine_energy_face")
    m.role = 1

    for z in (18, 23, 28, 33, 38):
        m.box(GRAPHITE, (56.35, 3, z), (59, h - 4, z + 3), bevel=0.1, label="recessed_service_cabinet")
        m.box(SLATE, (56.05, 4, z + 0.25), (56.55, h - 5, z + 2.75), bevel=0.06, label="service_cabinet_face")
        m.box(ENERGY, (55.95, 4.5, z + 1), (56.35, h - 6, z + 2), bevel=0.04, label="service_energy_rail")
        for y in range(6, h - 6, 4):
            m.box(ALLOY, (55.85, y, z + 0.4), (56.25, y + 0.45, z + 2.6), bevel=0.03, label="service_cabinet_lock")

    m.box(PLATE, (78.7, h - 4, 9), (80, h, 51), bevel=0.16, cut=0.6, axis=0, label="rear_team_armour")
    m.box(DISPLAY, (79.65, h - 3, 16), (80, h - 2, 44), bevel=0.06, label="rear_status_band")
    for z in range(9, 51, 5):
        m.box(STEEL, (79.55, 2, z), (80, h - 4, z + 1.4), bevel=0.08, label="rear_radiator_channel")
        for y in range(4, h - 4, 3):
            m.box(SLATE, (79.72, y, z + 1.5), (80, y + 0.65, z + 3.8), bevel=0.04, label="rear_heat_louvre")
    for z in (7.0, 53.0):
        m.tube(COPPER, (79.4, 3, z), (79.4, h - 4, z), 0.42, sides=10)
        for y in range(5, h - 4, 6):
            m.box(ALLOY, (79.0, y, z - 0.65), (80, y + 0.55, z + 0.65), bevel=0.04, label="rear_pipe_flange")
    for x in (58.0, 62.0, 76.0):
        for z in (3.0, 12.0, 48.0, 57.0):
            m.cylinder(ALLOY, 1, 2.0, 2.4, z, x, 0.22, sides=8, label="foundation_locking_bolt")


def _roof_panels(m: Model, tier: int):
    _, h = _BAYS[tier - 1]
    lift = tier - 1
    for z0, z1 in ((3, 6), (54, 57)):
        m.box(GRAPHITE, (6, h + 2, z0), (78, h + 3.9, z1), bevel=0.16, cut=0.45, label="roof_perimeter_beam")
    for x0, x1 in ((6, 9), (75, 78)):
        m.box(GRAPHITE, (x0, h + 2, 6), (x1, h + 3.9, 54), bevel=0.16, label="roof_end_beam")
    for x in (11, 26, 41, 56, 63, 72):
        m.box(GRAPHITE, (x, h + 2, 6), (x + 2, h + 3.9, 54), bevel=0.12, label="roof_open_web_joist")
    for x0, x1 in ((6, 20), (20.15, 34), (34.15, 48), (48.15, 62), (62.15, 78)):
        for z0, z1 in ((3, 20), (20.12, 40), (40.12, 57)):
            m.box(IVORY, (x0, h + 3.8, z0), (x1, h + 5, z1), bevel=0.15, cut=0.5, label="beveled_ivory_roof_panel")
            if z0 == 20.12:
                m.box(PLATE, (x0 + 1.2, h + 4.88, 28), (x1 - 1.2, h + 5.14, 31.5), bevel=0.08, label="roof_team_inlay")
    for z0, z1 in ((3.2, 5.2), (54.8, 56.8)):
        m.box(ALLOY, (7, h + 4.85, z0), (78, h + 5.35, z1), bevel=0.1, label="roof_edge_armour_flange")
        for x in range(9, 77, 6):
            m.box(COPPER, (x, h + 5.1, z0 + 0.25), (x + 1.3, h + 5.45, z1 - 0.25), bevel=0.04, label="roof_flange_lock")

    if lift:
        for x0, x1 in ((10, 22), (22.15, 34), (34.15, 46), (46.15, 59)):
            for z0, z1 in ((12, 29.8), (30, 48)):
                m.box(IVORY, (x0, h + 4 + lift, z0), (x1, h + 5 + lift, z1), bevel=0.16, cut=0.65, label="raised_tier_roof_panel")
        m.box(PLATE, (11, h + 4.9 + lift, 28.4), (58, h + 5.2 + lift, 31.6), bevel=0.08, label="raised_roof_team_spine")

    for x in (11, 26, 41, 56):
        _pair(m, PLATE, x, x + 4, h + 1, h + 4, 1, 3, bevel=0.12, label="roof_rib_outer_post")
        _pair(m, DISPLAY, x + 1, x + 3, h + 2, h + 4, 0.8, 1.3, bevel=0.05, label="roof_rib_marker")
        for z in range(2, 30, 2):
            rise = min(max((z - 5) // 2, 0), lift + 1)
            top = h + 6 + rise
            _pair(m, ALLOY, x, x + 0.8, h + 4, top, z, z + 2, bevel=0.08, label="stepped_roof_truss_chord")
            _pair(m, ALLOY, x + 3.2, x + 4, h + 4, top, z, z + 2, bevel=0.08, label="stepped_roof_truss_chord")
            _pair(m, STEEL, x + 0.6, x + 3.4, h + 4, h + 4.65, z, z + 2, bevel=0.06, label="stepped_roof_truss_tie")
            _pair(m, IVORY, x + 0.55, x + 3.45, top - 0.65, top + 0.12, z, z + 2, bevel=0.1, cut=0.3, label="roof_truss_ivory_cap")
            if z >= 8:
                _pair(m, GRAPHITE, x + 0.3, x + 3.7, h + 4.2, h + 4.65, z + 0.35, z + 1.65, bevel=0.04, label="truss_recessed_tie")
        for z in (6, 16, 26):
            _tube_pair(m, COPPER, (x + 0.4, h + 3.4, z), (x + 3.6, h + 5.1, z + 5), 0.22)
            _tube_pair(m, STEEL, (x + 3.6, h + 3.4, z), (x + 0.4, h + 5.1, z + 5), 0.2)

    skylight_top = h + 5 + lift
    for x in (16, 31, 46):
        m.box(GRAPHITE, (x, skylight_top - 0.25, 19), (x + 4, skylight_top + 0.3, 41), bevel=0.12, cut=0.45, label="roof_skylight_frame")
        for z in (20, 24, 28, 32, 36):
            m.box(GLASS, (x + 0.55, skylight_top + 0.1, z), (x + 3.45, skylight_top + 0.48, z + 3), bevel=0.08, label="recessed_roof_glazing")
            m.box(DISPLAY, (x + 1.55, skylight_top + 0.42, z + 0.25), (x + 2.0, skylight_top + 0.58, z + 2.75), bevel=0.03, label="skylight_light_seam")


def _service_bridge(m: Model, tier: int):
    _, h = _BAYS[tier - 1]
    top = h + 8 + tier
    m.box(PLATE, (60, h + 5, 15), (76, top - 0.8, 45), bevel=0.22, cut=0.8, label="rear_service_bridge")
    m.box(SLATE, (61, top - 1.0, 16), (75, top, 44), bevel=0.16, cut=0.55, label="service_bridge_louvre_deck")
    m.box(DISPLAY, (59.85, h + 6, 18), (60.65, h + 7, 42), bevel=0.08, label="service_bridge_front_display")
    for z in (15.2, 44.8):
        m.box(IVORY, (60.2, h + 5.4, z - 0.5), (75.8, h + 6.4, z + 0.5), bevel=0.1, label="bridge_edge_armour")
        m.tube(COPPER, (61, top - 0.25, z), (75, top - 0.25, z), 0.28, sides=10)
    for x in (63, 66, 69, 72):
        m.box(GRAPHITE, (x, top - 0.05, 19), (x + 0.85, top + 0.85, 41), bevel=0.06, label="service_bridge_louvre")
    for x in (62, 66, 70):
        _pair(m, COPPER, x, x + 2, h + 5, h + 7, 8, 17, bevel=0.1, label="bridge_copper_bus")
        _pair(m, COPPER, x, x + 2, h + 2, h + 6, 7, 10, bevel=0.1, label="roof_copper_downfeed")
        for z in (8.0, 15.5):
            _pair(m, ALLOY, x - 0.3, x + 2.3, h + 4.7, h + 5.35, z, z + 0.65, bevel=0.04, label="bus_bar_flange")

    m.role = 5
    m.box(GRAPHITE, (72.5, top - 0.2, 27.5), (75, top + 0.55, 32.5), bevel=0.12, cut=0.35, label="bridge_sensor_pedestal")
    m.box(OPTIC, (72.8, top + 0.35, 28), (75, top + 1, 32), bevel=0.1, cut=0.3, label="bridge_sensor_array")
    m.role = 1

    if tier == 4:
        for x in (61, 68):
            _pair(m, GRAPHITE, x, x + 6, h + 5, top - 1, 8, 13, bevel=0.18, cut=0.5, label="t4_roof_transformer")
            _pair(m, STEEL, x + 0.6, x + 5.4, h + 5.5, top - 1.4, 7.55, 8.25, bevel=0.08, label="t4_transformer_cover")
            for y in range(h + 7, top - 2, 2):
                _pair(m, SLATE, x + 0.8, x + 5.2, y, y + 0.55, 7.45, 8.1, bevel=0.04, label="t4_transformer_vent")
            _pair(m, ENERGY, x + 1, x + 5, top - 1.4, top - 0.9, 9, 12, bevel=0.06, label="t4_transformer_bus")


def _exhaust_towers(m: Model, tier: int):
    if tier < 3:
        return
    _, h = _BAYS[tier - 1]
    bridge_top = h + 8 + tier
    end = bridge_top + (10 if tier == 4 else 5)
    for z0, z1 in ((14, 24), (36, 46)):
        m.box(GRAPHITE, (62.5, bridge_top - 0.3, z0 - 0.5), (73.5, bridge_top + 1, z1 + 0.5), bevel=0.18, cut=0.6, label="exhaust_base_flange")
        m.box(GRAPHITE, (63, bridge_top, z0), (73, end, z1), bevel=0.22, cut=0.65, label="exhaust_tower_core")
        m.box(STEEL, (64, bridge_top + 1, z0 - 1), (72, end, z0 + 1), bevel=0.14, label="exhaust_tower_outer_jacket")
        m.box(STEEL, (64, bridge_top + 1, z1 - 1), (72, end, z1 + 1), bevel=0.14, label="exhaust_tower_inner_jacket")
        m.box(GRAPHITE, (65, bridge_top + 1, z0 - 1.15), (71, end - 1, z0 - 0.25), bevel=0.08, label="exhaust_recessed_vent")
        for y in range(bridge_top + 2, end - 1, 2):
            m.box(SLATE, (65.2, y, z0 - 1.3), (70.8, y + 0.65, z0 - 0.2), bevel=0.04, label="exhaust_vertical_louvre")
        for x in (63.2, 72.0):
            m.box(ALLOY, (x, bridge_top + 1, z0 - 1.15), (x + 0.65, end - 0.5, z1 + 0.2), bevel=0.06, label="exhaust_structural_rib")
        m.box(ORANGE, (63, end - 2, z0), (73, end, z1), bevel=0.16, cut=0.5, label="exhaust_team_cap")
        m.box(RUBBER, (64, end - 0.1, z0 + 1), (72, end + 0.8, z1 - 1), bevel=0.12, cut=0.4, label="exhaust_open_throat")
        for z in (z0 + 2, z0 + 5, z0 + 8):
            m.box(STEEL, (64, end + 0.55, z), (72, end + 1, z + 0.8), bevel=0.05, label="exhaust_top_grille")
        for x in (64.0, 71.0):
            m.tube(COPPER, (x, bridge_top, z0 - 0.7), (x, end - 2, z0 - 0.7), 0.34, sides=10)
            for y in range(bridge_top + 2, end - 2, 4):
                m.box(ALLOY, (x - 0.55, y, z0 - 1.15), (x + 0.55, y + 0.5, z0 - 0.25), bevel=0.04, label="exhaust_pipe_clamp")


def _roof(m: Model, tier: int):
    m.member("roof", parent="envelope", pads=5, faces=5)
    m.link(m.base, "roof", pads=5, faces=5)
    _roof_panels(m, tier)
    _service_bridge(m, tier)
    _exhaust_towers(m, tier)


def build(kind):
    tier = _KINDS.get(kind)
    if tier is None:
        raise ValueError("kind must be KilFactoryT1, KilFactoryT2, KilFactoryT3 or KilFactoryT4")
    m = Model(
        kind,
        size=(80, _HEIGHTS[tier - 1], 60),
        mm=400,
        core=(63, 4, 26, 6),
        split=0,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None
    m.member("envelope", parent=m.base, pads=5, faces=5)
    _side_walls(m, tier)
    _fans(m, tier)
    _portal(m, tier)
    _gantries(m, tier)
    _rear_works(m, tier)
    _roof(m, tier)
    m.member(m.base)
    m.role = 1
    return m.validate()
