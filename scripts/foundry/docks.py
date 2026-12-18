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

_HEIGHTS = (26, 31, 45, 55)
_BAYS = ((24, 16), (28, 20), (42, 28), (44, 32))
_KINDS = {
    "KilFactoryT1": 1,
    "KilFactoryT2": 2,
    "KilFactoryT3": 3,
    "KilFactoryT4": 4,
}


def _bolt_top(f, x, z, y, r=0.15, mat=ALLOY):
    f.cylinder(mat, 1, y - 0.06, y + 0.22, z, x, r, sides=6, label="top_locking_bolt")


def _bolt_side(f, side, x, y, r=0.15):
    if side < 0:
        f.cylinder(ALLOY, 2, 0.0, 0.2, x, y, r, sides=6, label="side_locking_bolt")
    else:
        f.cylinder(ALLOY, 2, 59.8, 60.0, x, y, r, sides=6, label="side_locking_bolt")


def _xy_plate(f, mat, z0, z1, outline, bevel=0.0, label="diagonal_armour"):
    f.extrusion(mat, 2, z0, z1, outline, bevel=bevel, label=label)


def _arch_rib(f, x0, x1, base, top, steps, materials, start=0.0, end=pi, thickness=1.6):
    ry = top - base
    rz = 29.0
    for i in range(steps):
        a = start + (end - start) * i / steps
        b = start + (end - start) * (i + 1) / steps
        outline = [
            (base + (ry - thickness) * sin(a), 30.0 + (rz - thickness) * cos(a)),
            (base + ry * sin(a), 30.0 + rz * cos(a)),
            (base + ry * sin(b), 30.0 + rz * cos(b)),
            (base + (ry - thickness) * sin(b), 30.0 + (rz - thickness) * cos(b)),
        ]
        f.extrusion(
            materials[i % len(materials)],
            0,
            x0,
            x1,
            outline,
            bevel=0.06,
            label="faceted_pressure_arch",
        )


def _radial_ring(f, y0, y1, inner, outer, steps, materials):
    for i in range(steps):
        a = 2.0 * pi * i / steps
        b = 2.0 * pi * (i + 1) / steps
        outline = [
            (30.0 + inner * sin(a), 52.0 + inner * cos(a)),
            (30.0 + outer * sin(a), 52.0 + outer * cos(a)),
            (30.0 + outer * sin(b), 52.0 + outer * cos(b)),
            (30.0 + inner * sin(b), 52.0 + inner * cos(b)),
        ]
        f.extrusion(
            materials[i % len(materials)],
            1,
            y0,
            y1,
            outline,
            bevel=0.1,
            label="stacked_superconductor_arc",
        )


def _rear_hub(m, tier):
    m.member(m.base)
    h = _HEIGHTS[tier - 1]
    m.box(GRAPHITE, (56, 0, 0), (80, 2, 60), bevel=0.25, cut=1.0, label="rear_foundation")
    m.box(STEEL, (61, 2, 24), (73, 4, 34), bevel=0.2, label="core_lower_cradle")
    m.box(GRAPHITE, (61, 4, 24), (63, 12, 34), bevel=0.18, label="core_forward_bulkhead")
    m.box(GRAPHITE, (69, 3, 24), (73, 13, 34), bevel=0.18, label="core_aft_bulkhead")
    m.box(IVORY, (62, 3, 23), (72, 13, 26), bevel=0.2, label="core_port_armour")
    m.box(IVORY, (62, 3, 32), (72, 13, 35), bevel=0.2, label="core_starboard_armour")
    m.box(PLATE, (61, 10, 24), (73, 13, 35), bevel=0.3, cut=0.8, label="core_crown_armour")
    m.box(GRAPHITE, (78, 2, 21), (80, 15, 39), bevel=0.25, cut=1.0, axis=0, label="aft_reactor_wall")
    m.box(STEEL, (73, 2, 20), (78, 5, 24), bevel=0.18, label="aft_port_buttress")
    m.box(STEEL, (73, 2, 36), (78, 5, 40), bevel=0.18, label="aft_starboard_buttress")
    m.box(GRAPHITE, (56, 2, 0), (60, 5, 7), bevel=0.2, label="port_root_joint")
    m.box(GRAPHITE, (56, 2, 53), (60, 5, 60), bevel=0.2, label="starboard_root_joint")
    for z0, z1 in ((22, 27), (28, 33), (34, 38)):
        m.box(PLATE, (79.65, 4, z0), (80, 12, z1), bevel=0.12, label="aft_team_armour")
    for i in range(8):
        m.box(
            SLATE,
            (79.82, 4.4 + i * 0.9, 28.3),
            (80, 4.85 + i * 0.9, 33.7),
            label="aft_heat_louvre",
        )
    for x in (58.0, 62.0, 76.0):
        for z in (4.0, 11.0, 49.0, 56.0):
            _bolt_top(m, x, z, 2.0, r=0.19)
    for x in (63.0, 66.0, 70.0):
        _bolt_top(m, x, 24.8, 13.0, r=0.18)
        _bolt_top(m, x, 34.0, 13.0, r=0.18)
    m.role = 3
    m.tube(COPPER, (73, 3.2, 22), (79, 3.2, 22), 0.34)
    m.tube(COPPER, (73, 3.2, 38), (79, 3.2, 38), 0.34)
    m.role = 1


def _side_member(m, name, side, tier):
    bay_width, bay_height = _BAYS[tier - 1]
    zlo = 30 - bay_width // 2
    zhi = 30 + bay_width // 2
    z0, z1 = (0, zlo) if side < 0 else (zhi, 60)
    width = z1 - z0
    positions = (2, 18, 36, 53) if tier < 4 else (2, 14, 27, 40, 53)
    m.member(name, parent=m.base, pads=5, faces=5)
    m.box(GRAPHITE, (0, 0, z0), (57, 2, z1), bevel=0.22, cut=0.8, label="longitudinal_skid")
    exterior = (z0, min(z0 + 2, z1)) if side < 0 else (max(z1 - 2, z0), z1)
    m.box(STEEL, (0, 3, exterior[0]), (57, 6, exterior[1]), bevel=0.15, label="exterior_web")
    inner = (z1 - 1.4, z1) if side < 0 else (z0, z0 + 1.4)
    m.box(ALLOY, (3, 5, inner[0]), (56, 7, inner[1]), bevel=0.12, label="bay_side_transfer_rail")
    m.box(GRAPHITE, (0, bay_height, z0), (57, bay_height + 2, z1), bevel=0.18, label="canopy_spring_rail")
    for x in positions:
        m.box(
            GRAPHITE,
            (x, 2, z0),
            (x + 3, bay_height + 2, z1),
            bevel=0.18,
            cut=0.55,
            label="load_pylon",
        )
        if side < 0:
            panel_z = (0.13, 0.38)
            inset_z = (0.0, 0.13)
        else:
            panel_z = (59.62, 59.87)
            inset_z = (59.87, 60.0)
        m.box(
            PLATE,
            (x + 0.25, 4, panel_z[0]),
            (x + 2.75, bay_height - 1, panel_z[1]),
            bevel=0.1,
            cut=0.35,
            label="pylon_team_shield",
        )
        m.box(
            GRAPHITE,
            (x + 0.72, 7, inset_z[0]),
            (x + 2.28, bay_height - 3, inset_z[1]),
            bevel=0.06,
            label="pylon_recess",
        )
        for bx in (x + 0.55, x + 2.45):
            for by in (5.0, bay_height - 2.0):
                _bolt_side(m, side, bx, by)
        for j in range(2):
            m.box(
                ORANGE,
                (x + 0.45 + j * 1.25, 4.7, inset_z[0]),
                (x + 1.05 + j * 1.25, 5.35, inset_z[1]),
                label="pylon_hazard_jewel",
            )
        jewel_z = 0.31 if side < 0 else 59.69
        m.cylinder(
            ENERGY,
            1,
            8.0,
            bay_height - 4.0,
            jewel_z,
            x + 1.5,
            0.22,
            sides=8,
            label="pylon_power_conduit",
        )
    for a, b in zip(positions, positions[1:]):
        outline = [(a + 2.8, 6), (a + 4.6, 6), (b + 1.8, bay_height - 3), (b, bay_height - 3)]
        z_panel = (0.04, 0.31) if side < 0 else (59.69, 59.96)
        _xy_plate(m, PLATE, z_panel[0], z_panel[1], outline, bevel=0.05, label="sloped_side_armour")
        _bolt_side(m, side, a + 4.0, 6.8, r=0.13)
        _bolt_side(m, side, b + 0.5, bay_height - 3.8, r=0.13)
    for x in range(6, 55, 7):
        _bolt_top(m, float(x), (z0 + z1) * 0.5, bay_height + 2.0, r=0.16)
    harness_z = z1 - 0.78 if side < 0 else z0 + 0.78
    m.role = 3
    m.tube(ENERGY, (3, bay_height + 0.7, harness_z), (55, bay_height + 0.7, harness_z), 0.32)
    for x in (6, 14, 22, 30, 38, 46, 54):
        if side < 0:
            clip_z = (z1 - 1.18, z1 - 0.38)
        else:
            clip_z = (z0 + 0.38, z0 + 1.18)
        m.box(
            COPPER,
            (x - 0.24, bay_height + 0.25, clip_z[0]),
            (x + 0.24, bay_height + 1.15, clip_z[1]),
            label="harness_clamp",
        )
    m.role = 1


def _company_relief(m, tier):
    if tier > 2:
        return
    b = _BAYS[tier - 1][1]
    for side, name in ((-1, "port"), (1, "starboard")):
        if side < 0:
            stripe_z = (0.36, 0.58)
            gear_z = (0.36, 0.74)
            face_z = (0.74, 0.84)
            hub_z = (0.82, 0.94)
        else:
            stripe_z = (59.42, 59.64)
            gear_z = (59.26, 59.64)
            face_z = (59.16, 59.26)
            hub_z = (59.06, 59.18)
        m.member(name)
        for x in (2, 18, 36, 53):
            m.box(
                IVORY,
                (x + 0.38, b - 7.0, stripe_z[0]),
                (x + 2.62, b - 6.25, stripe_z[1]),
                bevel=0.04,
                label="company_identification_stripe",
            )
            m.box(
                ORANGE,
                (x + 0.38, b - 5.95, stripe_z[0]),
                (x + 2.62, b - 5.45, stripe_z[1]),
                bevel=0.03,
                label="company_division_stripe",
            )
            m.cylinder(
                COPPER,
                2,
                gear_z[0],
                gear_z[1],
                x + 1.5,
                b - 10.0,
                1.05,
                sides=12,
                bevel=0.04,
                label="clockwork_drive_wheel",
            )
            m.cylinder(
                GRAPHITE,
                2,
                face_z[0],
                face_z[1],
                x + 1.5,
                b - 10.0,
                0.55,
                sides=12,
                label="clockwork_recessed_hub",
            )
            m.cylinder(
                ALLOY,
                2,
                hub_z[0],
                hub_z[1],
                x + 1.5,
                b - 10.0,
                0.24,
                sides=8,
                label="clockwork_axle",
            )
            m.cylinder(
                STEEL,
                2,
                gear_z[0] if side < 0 else face_z[0],
                face_z[1] if side < 0 else gear_z[1],
                x + 2.15,
                b - 11.1,
                0.48,
                sides=10,
                bevel=0.03,
                label="clockwork_idler_wheel",
            )


def _mouth(m, tier):
    _, b = _BAYS[tier - 1]
    m.member("mouth", parent="port", pads=5, faces=5)
    m.link("starboard", "mouth", pads=5, faces=5)
    m.box(GRAPHITE, (0, b, 0), (8, b + 4, 60), bevel=0.25, cut=1.0, axis=0, label="open_gantry_header")
    m.box(PLATE, (1, b + 4, 3), (7, b + 4.7, 57), bevel=0.18, cut=1.2, label="gantry_crown_plate")
    m.box(IVORY, (0, b + 1, 0), (8, b + 4, 2), bevel=0.16, label="port_header_endcap")
    m.box(IVORY, (0, b + 1, 58), (8, b + 4, 60), bevel=0.16, label="starboard_header_endcap")
    for i in range(11):
        z = 4.0 + i * 5.0
        outline = [(b + 0.7, z), (b + 0.7, z + 1.3), (b + 2.8, z + 3.0), (b + 2.8, z + 1.7)]
        m.extrusion(ORANGE, 0, 0.0, 0.24, outline, label="diagonal_gantry_hazard")
    for z in (8, 15, 22, 38, 45, 52):
        m.cylinder(DISPLAY, 0, 0.0, 0.32, b + 1.45, z, 0.32, sides=8, label="inset_mouth_lamp")
    m.role = 3
    m.box(ENERGY, (1, b, 27), (7, b + 0.32, 33), bevel=0.08, label="overhead_transfer_bus")
    m.role = 1
    for x in (1.4, 6.4):
        for z in (5, 13, 21, 39, 47, 55):
            _bolt_top(m, x, float(z), b + 4.7, r=0.14)


def _crown(m, tier):
    h = _HEIGHTS[tier - 1]
    _, b = _BAYS[tier - 1]
    m.member("crown", parent="port", pads=5, faces=5)
    m.link("starboard", "crown", pads=5, faces=5)
    if tier == 3:
        _cathedral_crown(m, h, b)
        return
    top = 40 if tier == 4 else h
    if tier == 1:
        spans = ((0, 4), (17, 21), (36, 40), (56, 60), (76, 80))
        for x0, x1 in spans:
            _arch_rib(m, x0, x1, b, top, 12, (GRAPHITE, GRAPHITE, PLATE, GRAPHITE, IVORY), thickness=1.8)
    elif tier == 2:
        spans = ((0, 4), (7, 25), (28, 49), (52, 73), (76, 80))
        for x0, x1 in spans:
            _arch_rib(m, x0, x1, b, top, 7, (PLATE, PLATE, IVORY, PLATE, GRAPHITE), start=0.035, end=pi / 2 - 0.085, thickness=1.35)
            _arch_rib(m, x0, x1, b, top, 7, (PLATE, IVORY, PLATE, PLATE, GRAPHITE), start=pi / 2 + 0.085, end=pi - 0.035, thickness=1.35)
    else:
        spans = ((0, 4), (24, 28), (48, 52), (76, 80))
        for x0, x1 in spans:
            _arch_rib(m, x0, x1, b, top, 12, (GRAPHITE, PLATE, GRAPHITE, IVORY), thickness=1.8)
    m.box(GRAPHITE, (0, top - 2, 28), (80, top - 0.45, 32), bevel=0.16, label="longitudinal_roof_keel")
    m.box(PLATE, (2, top - 0.45, 28.4), (78, top, 31.6), bevel=0.12, label="roof_keel_team_spine")
    for z0, z1 in ((1, 4), (56, 59)):
        m.box(GRAPHITE, (0, b + 2, z0), (80, b + 3.2, z1), bevel=0.14, label="arch_spring_tie")
    if tier == 2:
        for z0, z1 in ((25, 29), (31, 35)):
            m.box(IVORY, (0, h - 1.7, z0), (80, h, z1), bevel=0.14, label="paired_canopy_ridge")
        for z in (27.0, 33.0):
            m.cylinder(ENERGY, 0, 1, 79, h - 0.8, z, 0.32, sides=8, label="canopy_luminous_seam")
    else:
        m.cylinder(ENERGY, 0, 0, 80, top - 1.0, 27.82, 0.34, sides=8, label="roof_power_jewel")
    for x in range(4, 79, 7):
        m.box(IVORY, (x, top - 1.75, 27.65), (x + 2.4, top - 0.75, 28.12), label="roof_precision_tab")
    if tier == 4:
        for x in (8, 20, 32, 60, 70):
            outline = [(x, 34), (x + 2, 34), (x + 8, 39.5), (x + 6, 40)]
            _xy_plate(m, PLATE, 27.2, 32.8, outline, bevel=0.08, label="launch_crown_diagonal_tooth")


def _cathedral_crown(m, h, b):
    xs = [1.0 + 9.75 * i for i in range(9)]
    tops = [30.0 + 13.0 * sin(pi * (x - 1.0) / 78.0) for x in xs]
    for z in (5.0, 55.0):
        m.tube(GRAPHITE, (1, 29.5, z), (79, 29.5, z), 0.7, sides=10)
        for i in range(8):
            m.tube(ALLOY, (xs[i], tops[i], z), (xs[i + 1], tops[i + 1], z), 0.65, sides=10)
        for x, y in zip(xs, tops):
            m.tube(STEEL, (x, 29.5, z), (x, y, z), 0.42, sides=8)
        for i in range(8):
            m.tube(COPPER, (xs[i], 29.6, z), (xs[i + 1], tops[i + 1], z), 0.4, sides=8)
    for x, y in zip(xs, tops):
        m.tube(GRAPHITE, (x, y, 5), (x, y, 55), 0.5, sides=8)
    m.box(GRAPHITE, (1, 42.5, 28), (79, 45, 32), bevel=0.16, label="cathedral_ridge")
    for x0, x1 in ((1, 4), (38.7, 41.7), (76, 79)):
        _arch_rib(m, x0, x1, b, h, 14, (GRAPHITE, IVORY, GRAPHITE, PLATE), thickness=1.5)
    for side, z in ((-1, 5.0), (1, 55.0)):
        z0, z1 = (3.9, 5.8) if side < 0 else (54.2, 56.1)
        for i in range(6):
            x = 6.0 + i * 11.0
            outline = [(x, 30), (x + 3, 30), (x + 11, 41.5), (x + 8, 42.5)]
            _xy_plate(m, PLATE, z0, z1, outline, bevel=0.08, label="cathedral_diagonal_armour_fan")
    m.cylinder(ENERGY, 0, 2, 78, 43.7, 27.8, 0.34, sides=8, label="cathedral_ridge_light")


def _rear_works(m):
    m.member("works", parent=m.base, pads=4, faces=5)
    m.box(GRAPHITE, (72, 2, 20), (80, 3, 40), bevel=0.18, cut=0.8, label="production_machine_skid")
    m.role = 3
    for z in (24.0, 36.0):
        m.box(STEEL, (73, 3, z - 3), (79, 5, z + 3), bevel=0.15, label="machine_cradle")
        m.cylinder(SLATE, 0, 72, 79, 7.0, z, 3.2, sides=16, bevel=0.15, label="fabrication_turbine")
        for x in (73.0, 76.8):
            m.cylinder(COPPER, 0, x, x + 0.75, 7.0, z, 3.55, sides=16, bevel=0.08, label="turbine_field_collar")
        m.cylinder(ENERGY, 0, 79.0, 79.5, 7.0, z, 1.5, sides=12, label="turbine_energy_face")
    for i in range(7):
        x = 73.0 + i * 0.9
        m.box(ALLOY, (x, 10, 21), (x + 0.28, 12, 39), label="machine_heat_exchanger_fin")
    m.tube(COPPER, (74, 12, 24), (74, 14, 30), 0.34)
    m.tube(COPPER, (74, 14, 30), (74, 12, 36), 0.34)
    m.tube(ENERGY, (77, 12, 24), (77, 13.5, 30), 0.26)
    m.tube(ENERGY, (77, 13.5, 30), (77, 12, 36), 0.26)
    m.role = 1
    for z in (21.0, 39.0):
        for x in (73.0, 75.5, 78.0):
            _bolt_top(m, x, z, 3.0)


def _conveyor(m):
    m.member("conveyor", parent=m.base, pads=3, faces=5)
    m.role = 3
    m.box(GRAPHITE, (56, 2, 25), (62, 4, 26), bevel=0.1, label="port_transfer_conveyor_rail")
    m.box(GRAPHITE, (56, 2, 34), (62, 4, 35), bevel=0.1, label="starboard_transfer_conveyor_rail")
    for i in range(7):
        x = 56.65 + i * 0.78
        m.cylinder(ALLOY, 2, 26, 34, x, 3.1, 0.72, sides=10, label="transfer_roller")
    m.box(PLATE, (56, 4, 25), (56.5, 5.2, 35), bevel=0.1, label="conveyor_rear_stop")
    for z in (25.5, 34.5):
        m.cylinder(DISPLAY, 0, 56.0, 56.3, 4.55, z, 0.22, sides=8, label="conveyor_status_lamp")
    m.role = 1


def _fabricator(m, tier):
    _, b = _BAYS[tier - 1]
    m.member("fabricator", parent="mouth", pads=4, faces=5)
    m.role = 3
    m.box(GRAPHITE, (7, b + 1, 28), (58, b + 3, 32), bevel=0.18, label="overhead_fabricator_rail")
    m.box(ALLOY, (8, b + 3, 28.6), (57, b + 3.6, 31.4), bevel=0.1, label="fabricator_linear_track")
    m.tube(COPPER, (8, b + 2.1, 27.65), (56, b + 2.1, 27.65), 0.25)
    for x in (12, 24, 38, 50):
        m.box(PLATE, (x, b, 26), (x + 4, b + 1.25, 34), bevel=0.16, cut=0.5, label="fabricator_carriage")
        m.cylinder(GRAPHITE, 1, b, b + 1.1, 30, x + 2, 2.25, sides=12, bevel=0.12, label="laser_fabricator_head")
        m.cylinder(COPPER, 1, b, b + 0.45, 30, x + 2, 1.55, sides=12, label="fabricator_focus_collar")
        m.tube(ENERGY, (x + 0.4, b + 0.65, 26.4), (x + 3.6, b + 0.65, 26.4), 0.2)
    m.role = 5
    for x in (14, 26, 40, 52):
        m.cylinder(OPTIC, 1, b, b + 0.36, 30, x, 0.78, sides=12, label="fabricator_optical_sensor")
    m.role = 1


def _services(m, tier):
    bay_width, b = _BAYS[tier - 1]
    zlo = 30 - bay_width // 2
    zhi = 30 + bay_width // 2
    for side, side_name in ((-1, "port"), (1, "starboard")):
        z0, z1 = (0, zlo) if side < 0 else (zhi, 60)
        service = side_name + "_service"
        cooling = side_name + "_cooling"
        m.member(service, parent=side_name, pads=4, faces=5)
        m.box(GRAPHITE, (14, 2, z0), (42, 4, z1), bevel=0.2, cut=0.6, label="service_machine_sled")
        m.role = 3
        m.box(SLATE, (16, 4, z0 + 1), (25, 9, z1 - 1), bevel=0.25, cut=0.7, label="service_power_processor")
        m.box(GRAPHITE, (28, 4, z0 + 1), (39, 10, z1 - 1), bevel=0.25, cut=0.7, label="service_material_conditioner")
        mid = (z0 + z1) * 0.5
        radius = min(2.1, (z1 - z0 - 2) * 0.45)
        m.cylinder(COPPER, 0, 16, 18, 6.5, mid, radius, sides=12, label="service_capacitor")
        m.cylinder(ENERGY, 0, 23.5, 25, 6.5, mid, radius * 0.72, sides=12, label="service_regulator")
        m.tube(COPPER, (24, 8.5, mid), (29, 9.4, mid), 0.3)
        m.tube(ENERGY, (20, 9, mid + 1), (35, 10, mid + 1), 0.22)
        m.role = 1
        panel_z = (0.04, 0.34) if side < 0 else (59.66, 59.96)
        m.box(PLATE, (17, 4.5, panel_z[0]), (38, 8.2, panel_z[1]), bevel=0.12, cut=0.5, label="service_team_cover")
        for x in (17.0, 21.0, 25.0, 29.0, 33.0, 37.0):
            _bolt_top(m, x, mid, 4.0, r=0.14)
        m.member(cooling, parent=service, pads=4, faces=5)
        m.box(STEEL, (17, 9, z0 + 1), (24, 10, z1 - 1), label="cooling_bank_support")
        m.role = 3
        m.box(GRAPHITE, (16, 10, z0 + 0.8), (40, 11, z1 - 0.8), bevel=0.16, label="cooling_bank_manifold")
        fin_top = b + 2
        for i in range(14):
            x = 16.2 + i * 1.65
            m.box(
                ALLOY if i % 2 else SLATE,
                (x, 11, z0 + 1),
                (x + 0.55, fin_top, z1 - 1),
                bevel=0.06,
                label="precision_cooling_fin",
            )
        m.tube(COPPER, (16, fin_top + 0.3, mid), (40, fin_top + 0.3, mid), 0.45, sides=10)
        for x in (18, 22, 26, 30, 34, 38):
            m.box(COPPER, (x, 10.2, z0 + 0.5), (x + 0.5, 11.3, z0 + 1.1), label="cooling_manifold_clamp")
        m.role = 1


def _toes(m, tier):
    bay_width, _ = _BAYS[tier - 1]
    zlo = 30 - bay_width // 2
    zhi = 30 + bay_width // 2
    for side, name in ((-1, "port"), (1, "starboard")):
        z0, z1 = (0, zlo) if side < 0 else (zhi, 60)
        m.member(name + "_toe", parent=name, pads=3, faces=5)
        outline = [(0, 0), (13, 0), (11, 3), (4, 5), (0, 5)]
        _xy_plate(m, GRAPHITE, z0, z1, outline, bevel=0.16, label="forward_outrigger")
        upper = [(1, 2), (11, 2), (9, 3.4), (4, 4.6), (1, 4.6)]
        panel_z = (0.05, 0.42) if side < 0 else (59.58, 59.95)
        _xy_plate(m, PLATE, panel_z[0], panel_z[1], upper, bevel=0.1, label="outrigger_armour")
        if side < 0:
            m.cylinder(ALLOY, 2, 0, 0.42, 5, 2.5, 1.0, sides=12, bevel=0.08, label="outrigger_hinge")
        else:
            m.cylinder(ALLOY, 2, 59.58, 60, 5, 2.5, 1.0, sides=12, bevel=0.08, label="outrigger_hinge")
        for x in (2.0, 5.0, 8.0, 10.0):
            _bolt_top(m, x, (z0 + z1) * 0.5, 2.0, r=0.17)
        m.box(ORANGE, (0, 0.5, z0 + 1), (0.3, 1.6, z1 - 1), label="outrigger_hazard_face")


def _rear_spine(m, tier):
    h = _HEIGHTS[tier - 1]
    m.member("rear_spine", parent=m.base, pads=4, faces=5)
    m.box(GRAPHITE, (75, 2, 27), (80, 3, 33), bevel=0.18, label="sensor_spine_foot")
    for x in (76.2, 78.8):
        for z in (28.7, 31.3):
            m.tube(ALLOY, (x, 3, z), (x, h - 4, z), 0.42, sides=8)
    for y in range(4, h - 9, 6):
        m.tube(STEEL, (76.2, y, 28.7), (78.8, y + 5, 31.3), 0.25, sides=8)
        m.tube(STEEL, (78.8, y, 28.7), (76.2, y + 5, 31.3), 0.25, sides=8)
    m.box(PLATE, (75, h - 4, 27), (80, h - 3, 33), bevel=0.18, cut=0.5, label="sensor_spine_platform")
    m.role = 3
    m.tube(COPPER, (77.5, 3, 30), (77.5, h - 4, 30), 0.28, sides=8)
    m.role = 1


def _sensors(m, tier):
    h = _HEIGHTS[tier - 1]
    m.member("sensors", parent="rear_spine", pads=3, faces=4)
    m.role = 5
    m.cylinder(GRAPHITE, 1, h - 3, h - 1.1, 30, 77.5, 1.8, sides=12, bevel=0.12, label="sensor_pedestal")
    m.cylinder(OPTIC, 1, h - 1.1, h - 0.35, 30, 77.5, 1.2, sides=12, bevel=0.08, label="factory_surveillance_lens")
    m.box(GLASS, (75.6, h - 2.6, 28.8), (76.7, h - 1.3, 31.2), bevel=0.1, label="port_sensor_array")
    m.box(GLASS, (78.3, h - 2.6, 28.8), (79.9, h - 1.3, 31.2), bevel=0.1, label="starboard_sensor_array")
    m.box(DISPLAY, (76.6, h - 0.38, 29.4), (78.4, h, 30.6), bevel=0.08, label="sensor_status_crown")
    for z in (28.2, 31.8):
        m.tube(COPPER, (77.5, h - 2.4, 30), (77.5, h - 1.5, z), 0.18, sides=8)
    m.role = 1


def _t2_collectors(m):
    m.member("collectors", parent="crown", pads=4, faces=5)
    m.role = 3
    m.box(GRAPHITE, (60, 27.5, 17), (75, 28.7, 43), bevel=0.2, cut=1.0, label="collector_roof_manifold")
    for x in (62.0, 70.0):
        for z in (18.0, 42.0):
            m.cylinder(SLATE, 1, 28.0, 31.0, z, x, 2.2, sides=16, bevel=0.18, label="atmospheric_collector_chimney")
            m.cylinder(COPPER, 1, 29.0, 29.65, z, x, 2.5, sides=16, bevel=0.08, label="collector_field_band")
            m.cylinder(ENERGY, 1, 30.35, 31.0, z, x, 1.5, sides=12, label="collector_luminous_throat")
            m.box(ALLOY, (x - 2.7, 28.4, z - 0.25), (x - 2.1, 30.5, z + 0.25), label="collector_radial_fin")
            m.box(ALLOY, (x + 2.1, 28.4, z - 0.25), (x + 2.7, 30.5, z + 0.25), label="collector_radial_fin")
            m.box(ALLOY, (x - 0.25, 28.4, z - 2.7), (x + 0.25, 30.5, z - 2.1), label="collector_radial_fin")
            m.box(ALLOY, (x - 0.25, 28.4, z + 2.1), (x + 0.25, 30.5, z + 2.7), label="collector_radial_fin")
    m.role = 1


def _t3_bridge(m):
    m.member("bridge", parent="crown", pads=4, faces=5)
    m.box(IVORY, (47, 29, 4), (65, 31, 56), bevel=0.22, cut=1.0, label="polished_observation_bridge")
    m.box(GRAPHITE, (49, 31, 12), (63, 31.25, 48), bevel=0.08, cut=0.8, label="bridge_recessed_walkway")
    for z0, z1 in ((4.4, 5.2), (54.8, 55.6)):
        m.box(GLASS, (48, 31, z0), (64, 34, z1), bevel=0.1, label="observation_glass_rail")
        for x in (48, 52, 56, 60, 64):
            m.box(ALLOY, (x - 0.2, 31, z0 - 0.15), (x + 0.2, 34.4, z1 + 0.15), label="bridge_rail_post")
        m.tube(COPPER, (48, 34.25, (z0 + z1) * 0.5), (64, 34.25, (z0 + z1) * 0.5), 0.18, sides=8)
    m.role = 5
    for x in (50, 55, 60):
        m.box(GRAPHITE, (x, 31.2, 26), (x + 2.4, 32.1, 30), bevel=0.12, label="observation_console")
        m.box(DISPLAY, (x + 0.25, 32.1, 26.4), (x + 2.15, 32.35, 29.6), bevel=0.06, label="observation_display")
    m.role = 1
    for x in (48.5, 52.0, 56.0, 60.0, 63.5):
        _bolt_top(m, x, 8.0, 31.0, r=0.13)
        _bolt_top(m, x, 52.0, 31.0, r=0.13)


def _t4_hv_crown(m):
    m.member("hv_crown", parent="crown", pads=5, faces=5)
    m.role = 3
    m.cylinder(GRAPHITE, 1, 39, 54, 30, 52, 3.0, sides=16, bevel=0.16, label="superconductor_central_spine")
    rings = ((40.5, 42.0, 22.2, 24.0), (45.5, 47.0, 19.2, 21.0), (50.5, 52.0, 16.2, 18.0))
    for y0, y1, inner, outer in rings:
        _radial_ring(m, y0, y1, inner, outer, 16, (ENERGY, ENERGY, PLATE, GRAPHITE))
        ym = (y0 + y1) * 0.5
        for i in range(8):
            a = i * pi / 4.0
            p = (52 + 2.5 * cos(a), ym, 30 + 2.5 * sin(a))
            q = (52 + (inner + 0.3) * cos(a), ym, 30 + (inner + 0.3) * sin(a))
            m.tube(COPPER, p, q, 0.38, sides=8)
        for i in range(8):
            a = (i + 0.5) * pi / 4.0
            r = (inner + outer) * 0.5
            m.cylinder(
                COPPER if i % 2 else ENERGY,
                1,
                y1,
                y1 + 1.0,
                30 + r * sin(a),
                52 + r * cos(a),
                0.55,
                sides=8,
                label="radial_superconductor_capacitor",
            )
    for j in range(2):
        lower = rings[j]
        upper = rings[j + 1]
        for i in range(8):
            a = i * pi / 4.0
            p = (52 + (lower[2] + 0.2) * cos(a), lower[1], 30 + (lower[2] + 0.2) * sin(a))
            q = (52 + (upper[2] + 0.2) * cos(a), upper[0], 30 + (upper[2] + 0.2) * sin(a))
            m.tube(ALLOY, p, q, 0.32, sides=8)
    m.role = 5
    m.cylinder(DISPLAY, 1, 54, 55, 30, 52, 2.0, sides=16, bevel=0.12, label="launch_crown_control_jewel")
    m.role = 1


def _t4_turbines(m):
    m.member("turbines", parent="crown", pads=4, faces=5)
    m.box(GRAPHITE, (74, 32, 5), (80, 35, 55), bevel=0.22, cut=1.0, label="diagonal_turbine_manifold")
    m.role = 3
    for z in (9.0, 17.0, 43.0, 51.0):
        p = (77.5, 34.0, z)
        mid = (66.0, 40.0, z)
        q = (58.0, 45.0, z)
        m.tube(SLATE, p, mid, 2.2, sides=16)
        m.tube(ENERGY, mid, q, 1.35, sides=12)
        m.tube(COPPER, (67.2, 39.2, z), (64.8, 40.8, z), 2.5, sides=16)
        for dz in (-2.8, 2.8):
            m.tube(ALLOY, (75, 33, z + dz), (59, 45, z + dz), 0.35, sides=8)
            m.tube(COPPER, (73, 34, z + dz), (66, 40, z), 0.28, sides=8)
    m.role = 1
    for z in (8, 15, 22, 38, 45, 52):
        m.box(IVORY, (79.4, 32.6, z - 1.5), (80, 34.4, z + 1.5), bevel=0.1, label="turbine_manifold_armour_tab")


def _side_bastions(m, tier):
    bay_width, b = _BAYS[tier - 1]
    zlo = 30 - bay_width // 2
    zhi = 30 + bay_width // 2
    for side, side_name in ((-1, "port"), (1, "starboard")):
        z0, z1 = (0, zlo) if side < 0 else (zhi, 60)
        if side < 0:
            core_z = (0.46, z1)
            panel_z = (0.0, 0.52)
            brace_z = (0.0, 0.72)
        else:
            core_z = (z0, z1 - 0.46)
            panel_z = (z1 - 0.52, z1)
            brace_z = (z1 - 0.72, z1)
        m.member(side_name + "_bastion", parent=side_name, pads=5, faces=5)
        m.box(
            GRAPHITE,
            (0, 6, core_z[0]),
            (57, b, core_z[1]),
            bevel=0.08,
            label="bunker_power_hull",
        )
        for i, (x0, x1) in enumerate(((0, 14), (14, 29), (29, 43), (43, 57))):
            m.box(
                PLATE if i % 2 else STEEL,
                (x0, 6, panel_z[0]),
                (x1, b, panel_z[1]),
                bevel=0.08,
                label="segmented_bunker_armour",
            )
        for x in (4, 19, 34, 47):
            outline = [(x, 7), (x + 1.3, 7), (x + 9, b - 1), (x + 7.7, b - 1)]
            _xy_plate(
                m,
                STEEL,
                brace_z[0],
                brace_z[1],
                outline,
                bevel=0.04,
                label="welded_bunker_strut",
            )
        m.box(
            ORANGE,
            (5, b - 4.0, brace_z[0]),
            (52, b - 3.1, brace_z[1]),
            bevel=0.04,
            label="company_bunker_stripe",
        )
        m.box(
            IVORY,
            (5, b - 2.85, brace_z[0]),
            (52, b - 2.45, brace_z[1]),
            bevel=0.03,
            label="bunker_registration_stripe",
        )
        for x in (7.0, 26.0, 45.0):
            _bolt_side(m, side, x, 8.0, r=0.16)
            _bolt_side(m, side, x, b - 1.6, r=0.16)


def _roof_power_banks(m, tier):
    bay_width, b = _BAYS[tier - 1]
    zlo = 30 - bay_width // 2
    zhi = 30 + bay_width // 2
    spans = ((14, 26),) if tier == 3 else ((8, 20), (32, 44))
    for side, side_name in ((-1, "port"), (1, "starboard")):
        z0, z1 = (0, zlo) if side < 0 else (zhi, 60)
        mid = (z0 + z1) * 0.5
        m.member(side_name + "_roof_power", parent=side_name, pads=4, faces=5)
        for x0, x1 in spans:
            m.box(
                GRAPHITE,
                (x0 - 1, b + 2, z0),
                (x1 + 1, b + 3, z1),
                bevel=0.12,
                label="roof_bank_bolted_cradle",
            )
            m.role = 3
            m.box(
                STEEL,
                (x0, b + 3, z0 + 0.5),
                (x1, b + 8, z1 - 0.5),
                bevel=0.16,
                cut=0.4,
                label="roof_power_bank",
            )
            m.cylinder(
                COPPER,
                0,
                x0 + 1,
                x1 - 1,
                b + 8.1,
                mid,
                1.45,
                sides=12,
                bevel=0.06,
                label="roof_phase_accumulator",
            )
            m.cylinder(
                ENERGY,
                0,
                x0 + 0.65,
                x0 + 1.05,
                b + 8.1,
                mid,
                0.82,
                sides=12,
                label="roof_accumulator_status",
            )
            m.role = 1
            for i in range(4):
                x = x0 + 1.4 + i * 2.6
                m.box(
                    ALLOY,
                    (x, b + 8, z0 + 1),
                    (x + 0.45, b + 10, z1 - 1),
                    bevel=0.04,
                    label="accumulator_protective_rack",
                )
            for z in (z0 + 0.9, z1 - 0.9):
                m.tube(
                    STEEL,
                    (x0 + 0.4, b + 9.35, z),
                    (x1 - 0.4, b + 9.35, z),
                    0.3,
                    sides=8,
                )


def _t4_ring_bastion(m):
    m.member("ring_bastion", parent="crown", pads=5, faces=5)
    m.box(
        GRAPHITE,
        (40, 34, 16),
        (68, 38, 44),
        bevel=0.22,
        cut=0.8,
        label="ring_reactor_foundation",
    )
    m.box(
        STEEL,
        (46, 38, 25),
        (60, 43, 35),
        bevel=0.18,
        cut=0.6,
        label="ring_load_pedestal",
    )
    for z0, z1 in ((15.82, 16.34), (43.66, 44.18)):
        m.box(
            PLATE,
            (41, 35, z0),
            (67, 37.6, z1),
            bevel=0.1,
            cut=0.35,
            label="layered_dais_armour",
        )
        m.box(
            ORANGE,
            (44, 36.1, z0),
            (64, 36.65, z1),
            bevel=0.04,
            label="dais_company_stripe",
        )
        for x in (42, 56):
            outline = [(x, 34.2), (x + 1.1, 34.2), (x + 10, 37.8), (x + 8.9, 37.8)]
            _xy_plate(
                m,
                STEEL,
                z0,
                z1,
                outline,
                bevel=0.04,
                label="dais_welded_diagonal",
            )
    m.role = 3
    for x in (43.0, 63.0):
        for z in (21.0, 39.0):
            m.cylinder(
                SLATE,
                1,
                38,
                44,
                z,
                x,
                2.1,
                sides=12,
                bevel=0.1,
                label="dais_buffer_accumulator",
            )
            m.cylinder(
                COPPER,
                1,
                40.0,
                40.6,
                z,
                x,
                2.35,
                sides=12,
                bevel=0.06,
                label="dais_accumulator_band",
            )
    m.role = 1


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
    _rear_hub(m, tier)
    _side_member(m, "port", -1, tier)
    _side_member(m, "starboard", 1, tier)
    _company_relief(m, tier)
    _mouth(m, tier)
    _crown(m, tier)
    _rear_works(m)
    _conveyor(m)
    _fabricator(m, tier)
    _services(m, tier)
    _toes(m, tier)
    _rear_spine(m, tier)
    _sensors(m, tier)
    if tier == 2:
        _t2_collectors(m)
    elif tier == 3:
        _t3_bridge(m)
        _side_bastions(m, tier)
        _roof_power_banks(m, tier)
    elif tier == 4:
        _t4_hv_crown(m)
        _t4_turbines(m)
        _side_bastions(m, tier)
        _roof_power_banks(m, tier)
        _t4_ring_bastion(m)
    m.member(m.base)
    m.role = 1
    return m.validate()
