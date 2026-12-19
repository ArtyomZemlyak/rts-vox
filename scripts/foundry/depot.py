from math import cos, pi, sin

from foundry.form import Frame, Model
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
PAD_Z = (5, 15, 25, 35)


def ring_x(f: Frame, mat, x0, x1, cy, cz, ry_in, rz_in, ry_out, rz_out, label="loader_ring"):
    for i in range(12):
        a0 = TAU * i / 12
        a1 = TAU * (i + 1) / 12
        outline = [
            (cy + ry_out * sin(a1), cz + rz_out * cos(a1)),
            (cy + ry_out * sin(a0), cz + rz_out * cos(a0)),
            (cy + ry_in * sin(a0), cz + rz_in * cos(a0)),
            (cy + ry_in * sin(a1), cz + rz_in * cos(a1)),
        ]
        f.extrusion(mat, 0, x0, x1, outline, bevel=0, label=label)


def bolt_x(f: Frame, x, y, z, sign, mat=ALLOY):
    lo, hi = sorted((x - sign * 0.06, x + sign * 0.16))
    f.cylinder(mat, 0, lo, hi, y, z, 0.17, sides=6, label="locking_bolt")


def bolt_z(f: Frame, x, y, z, sign, mat=ALLOY):
    lo, hi = sorted((z - sign * 0.06, z + sign * 0.16))
    f.cylinder(mat, 2, lo, hi, x, y, 0.17, sides=6, label="locking_bolt")


def wall_box(
    f: Frame,
    mat,
    x0,
    x1,
    y0,
    y1,
    surface,
    outward,
    depth=0.4,
    bevel=0,
    cut=0,
    label="wall_panel",
):
    z0, z1 = sorted((surface - outward * 0.08, surface + outward * depth))
    f.box(mat, (x0, y0, z0), (x1, y1, z1), bevel=bevel, cut=cut, axis=2, label=label)


def end_box(
    f: Frame,
    mat,
    surface,
    outward,
    y0,
    y1,
    z0,
    z1,
    depth=0.4,
    bevel=0,
    cut=0,
    label="end_panel",
):
    x0, x1 = sorted((surface - outward * 0.08, surface + outward * depth))
    f.box(mat, (x0, y0, z0), (x1, y1, z1), bevel=bevel, cut=cut, axis=0, label=label)


def launch_pad(f: Frame, x0, x1, zc, top):
    z0 = zc - 4.0
    z1 = zc + 4.0
    f.box(
        GRAPHITE,
        (x0, top - 1.6, z0),
        (x1, top - 0.25, z1),
        bevel=0.14,
        cut=0.32,
        label="pad_structure",
    )
    f.box(
        SLATE,
        (x0 + 0.32, top - 0.25, z0 + 0.32),
        (x1 - 0.32, top - 0.1, z1 - 0.32),
        label="recess_bed",
    )
    f.box(PLATE, (x0, top - 0.1, z0), (x0 + 1.8, top, z1), cut=0.22, label="team_threshold")
    f.box(PLATE, (x1 - 1.8, top - 0.1, z0), (x1, top, z1), cut=0.22, label="team_threshold")
    for za, zb in ((z0, z0 + 0.65), (z1 - 0.65, z1)):
        f.box(IVORY, (x0 + 1.8, top - 0.1, za), (x1 - 1.8, top, zb), label="perimeter")
    for za, zb in ((z0 + 0.65, zc - 0.9), (zc + 0.9, z1 - 0.65)):
        f.box(GRAPHITE, (x0 + 1.8, top - 0.1, za), (x1 - 1.8, top, zb), label="flight_surface")
    f.box(
        PLATE,
        (x0 + 4.0, top - 0.1, zc - 0.65),
        (x1 - 4.0, top, zc + 0.65),
        cut=0.18,
        label="landing_cartouche",
    )
    for side in (-1, 1):
        f.box(
            DISPLAY,
            (x0 + 2.8, top - 0.1, zc + side * 0.9 - 0.11),
            (x1 - 2.8, top - 0.035, zc + side * 0.9 + 0.11),
            label="recessed_guide",
        )
    f.box(
        ORANGE,
        (x0 + 2.25, top - 0.1, zc - 0.34),
        (x0 + 3.15, top - 0.03, zc + 0.34),
        label="recessed_alignment",
    )
    for x in (x0 + 0.8, x1 - 0.8):
        for z in (z0 + 0.8, z1 - 0.8):
            f.cylinder(ALLOY, 1, top - 0.1, top - 0.025, z, x, 0.18, sides=6, label="pad_lock")


def portal(m: Model, name, loader, zc):
    m.member(name, parent=m.base, pads=2, faces=12)
    m.box(GRAPHITE, (0, 2, zc - 7), (8, 3, zc + 7), bevel=0.16, cut=0.6, axis=0, label="intake_sill")
    for side in (-1, 1):
        z0, z1 = sorted((zc + side * 5.6, zc + side * 7.0))
        m.box(IVORY, (0, 3, z0), (8, 11, z1), bevel=0.12, cut=0.45, axis=0, label="intake_wall")
        m.box(
            PLATE,
            (0.5, 4.0, zc + side * 7.0 - (0.32 if side > 0 else 0.0)),
            (7.6, 10.4, zc + side * 7.0 + (0.0 if side > 0 else 0.32)),
            cut=0.7,
            axis=0,
            label="portal_armour",
        )
        m.box(RUBBER, (0, 3.4, z0 + 0.25), (0.42, 6.0, z1 - 0.25), bevel=0.08, label="dock_bumper")
        for y in (7.2, 9.2):
            m.box(CORE, (0, y, z0 + 0.35), (0.15, y + 0.35, z1 - 0.35), label="approach_marker")
    m.box(PLATE, (0, 11, zc - 7), (8, 11.4, zc + 7), label="intake_lintel")
    m.box(IVORY, (0, 11.4, zc - 7), (3, 13, zc + 7), bevel=0.2, cut=1.0, axis=0, label="faceted_crown")
    m.box(GRAPHITE, (0.2, 12.1, zc - 4.8), (2.8, 12.75, zc + 4.8), cut=0.8, axis=0, label="crown_inset")
    m.box(DISPLAY, (0.05, 12.35, zc - 3.8), (0.22, 12.55, zc + 3.8), label="portal_status")
    for offset in (-3.0, -1.0, 1.0, 3.0):
        m.box(COPPER, (0.4, 3, zc + offset - 0.18), (7.8, 3.17, zc + offset + 0.18), label="unloading_runner")
    for side in (-1, 1):
        for x in (1.2, 6.7):
            for y in (4.2, 9.8):
                bolt_z(m, x, y, zc + side * 7.0, side)

    m.member(loader, parent=name, pads=2, faces=6, drive=True)
    m.role = 3
    for x0, x1 in ((1.05, 1.95), (7.02, 7.88)):
        ring_x(m, COPPER, x0, x1, 7, zc, 3.3, 4.65, 4.0, 5.55, label="loader_ring")
        ring_x(m, ENERGY, x0 + 0.1, x1 - 0.1, 7, zc, 2.8, 4.1, 3.35, 4.7, label="loader_coil")
    for y in (3.35, 10.65):
        m.tube(STEEL, (1.5, y, zc), (7.45, y, zc), 0.35, sides=6)
    for side in (-1, 1):
        z0, z1 = sorted((zc + side * 5.6, zc + side * 4.5))
        for x0, x1 in ((1.05, 3.2), (6.2, 7.88)):
            m.box(GRAPHITE, (x0, 6.2, z0), (x1, 7.8, z1), label="loader_trunnion")
    m.box(RUBBER, (1.9, 10.35, zc - 0.6), (7.1, 11.0, zc + 0.6), label="drive_coupling")
    m.role = 1


def foundation(m: Model):
    for z0, z1 in ((0, 3), (14, 18), (22, 26), (37, 40)):
        m.box(GRAPHITE, (0, 0, z0), (88, 2.5, z1), bevel=0.15, label="foundation_rail")
    cross_ribs = ((4, 6), (8, 11), (16, 18), (19, 22), (23, 25), (31, 34), (35, 37), (42, 46), (54, 60), (62, 68), (74, 79), (81, 86))
    for i, (x0, x1) in enumerate(cross_ribs):
        m.box(IVORY if i % 3 == 1 else GRAPHITE, (x0, 0, 0), (x1, 2.5, 40), bevel=0.12, label="foundation_crossbeam")
    for z0, z1 in ((0, 20), (20, 40)):
        m.box(GRAPHITE, (20, 0.7, z0 + 0.5), (88, 4, z1 - 0.5), bevel=0.2, cut=0.7, label="vault_plinth")
        m.box(SLATE, (21, 3.25, z0 + 1), (87, 4.05, z1 - 1), bevel=0.1, cut=0.4, label="reinforced_plinth_cap")
        for x in (24, 40, 56, 72, 84):
            m.box(IVORY, (x, 1.0, z0 + 0.15), (x + 2, 3.3, z0 + 1.1), bevel=0.1, cut=0.25, label="plinth_armour")
            m.box(IVORY, (x, 1.0, z1 - 1.1), (x + 2, 3.3, z1 - 0.15), bevel=0.1, cut=0.25, label="plinth_armour")
    m.box(GRAPHITE, (0, 2.5, 0), (20, 3.2, 40), bevel=0.15, cut=0.5, label="hub_floor")
    for z0, z1 in ((0, 2), (38, 40)):
        m.box(STEEL, (0, 3.2, z0), (20, 12, z1), bevel=0.15, cut=0.5, label="hub_outer_wall")
        m.box(PLATE, (0, 8.2, z0), (19.6, 10.8, z1), cut=0.4, label="hub_wall_armour")
    m.box(IVORY, (0, 3.2, 16), (20, 12, 24), bevel=0.18, cut=0.65, label="central_transfer_spine")
    for x in (2, 7, 12, 17):
        m.box(GRAPHITE, (x, 4.0, 15.75), (x + 2.5, 10.8, 16.05), bevel=0.08, label="spine_recess")
        m.box(GRAPHITE, (x, 4.0, 23.95), (x + 2.5, 10.8, 24.25), bevel=0.08, label="spine_recess")
        m.box(COPPER, (x + 0.35, 5.0, 15.62), (x + 0.65, 10.2, 15.82), label="spine_conduit")
        m.box(COPPER, (x + 0.35, 5.0, 24.18), (x + 0.65, 10.2, 24.38), label="spine_conduit")


def core_socket(m: Model):
    m.box(GRAPHITE, (43, 2.5, 14), (55, 6, 24), bevel=0.18, cut=0.7, label="core_lower_socket")
    m.box(IVORY, (45, 12, 16), (53, 15, 22), bevel=0.18, cut=0.6, label="core_upper_socket")
    for x0, x1 in ((43, 46), (52, 55)):
        m.box(PLATE, (x0, 6, 16), (x1, 12, 22), bevel=0.12, cut=0.5, label="core_side_armour")
    for z0, z1 in ((14, 16), (22, 24)):
        m.box(IVORY, (46, 6, z0), (52, 12, z1), bevel=0.12, cut=0.4, label="core_end_armour")
    for x in (45.8, 52.2):
        for z in (16.8, 21.3):
            m.cylinder(ALLOY, 1, 14.8, 15.18, z, x, 0.22, sides=6, label="socket_lock")

    m.member("core_crown", parent=m.base, pads=2, faces=12)
    m.role = 3
    for x in (45, 51):
        m.box(GRAPHITE, (x, 15, 18), (x + 2, 20, 21), bevel=0.12, cut=0.35, label="engine_pedestal")
    for lo, hi, mat in ((44, 46, GRAPHITE), (46, 47, COPPER), (47, 51, IVORY), (51, 52, ENERGY), (52, 54, GRAPHITE)):
        m.cylinder(mat, 0, lo, hi, 20, 19.5, 2.2, sides=12, bevel=0.08, label="matter_conditioner")
    for x in (45.0, 46.2, 47.4, 48.6, 49.8, 51.0, 52.2):
        m.box(ALLOY, (x, 21.5, 19.15), (x + 0.32, 24, 19.85), label="conditioner_fin")
    m.tube(COPPER, (45, 17.2, 18.4), (53, 17.2, 18.4), 0.2, sides=8)
    m.tube(ORANGE, (45, 17.2, 21.6), (53, 17.2, 21.6), 0.18, sides=8)
    m.role = 1


def lower_docks(m: Model):
    m.member("lower_docks", parent=m.base, pads=4, faces=16)
    for zc in PAD_Z:
        launch_pad(m, 3, 19, zc, 13)
        m.box(STEEL, (3, 10.8, zc - 0.8), (19, 11.4, zc + 0.8), label="lower_pad_beam")
        for x in (4, 16):
            m.box(GRAPHITE, (x, 2.5, zc - 1), (x + 2, 10.8, zc + 1), bevel=0.12, cut=0.3, label="dock_pier")
            m.box(PLATE, (x - 0.15, 7.8, zc - 1.15), (x + 2.15, 9.2, zc + 1.15), cut=0.3, label="pier_collar")
            m.box(ALLOY, (x + 0.3, 3.0, zc - 1.12), (x + 1.7, 3.45, zc + 1.12), bevel=0.08, label="pier_foot")
    m.box(STEEL, (9, 10.8, 0), (13, 11.4, 40), label="dock_cross_spine")
    m.box(GRAPHITE, (6, 10.8, 18), (19, 11.4, 22), label="arrival_concourse")
    for i in range(6):
        top = 3.4 + i * 1.6
        m.box(IVORY if i % 2 else PLATE, (i, top - 0.65, 18), (i + 1, top, 22), bevel=0.08, label="stepped_dock")
    for z0, z1 in ((18.2, 18.9), (21.1, 21.8)):
        m.extrusion(
            COPPER,
            2,
            z0,
            z1,
            [(0.0, 2.0), (0.9, 2.0), (6.3, 10.2), (6.3, 11.4), (5.5, 11.4), (0.0, 2.9)],
            bevel=0.06,
            label="dock_stringer",
        )


def storage_mass(m: Model, z0, z1, notch):
    for x0, x1 in ((22, 23.2), (84.8, 86)):
        m.box(GRAPHITE, (x0, 4, z0), (x1, 49.6, z1), bevel=0.16, cut=0.55, axis=0, label="vault_end_wall")
    m.box(GRAPHITE, (23.2, 4, z0), (84.8, 49.6, z0 + 1.2), bevel=0.14, cut=0.45, axis=0, label="vault_outer_wall")
    if notch:
        m.box(GRAPHITE, (23.2, 15, z1 - 1.2), (84.8, 49.6, z1), bevel=0.14, cut=0.45, axis=0, label="vault_inner_wall")
        for x0, x1 in ((23.2, 43), (55, 84.8)):
            m.box(GRAPHITE, (x0, 4, z1 - 1.2), (x1, 15, z1), bevel=0.14, cut=0.4, axis=0, label="vault_core_shoulder")
    else:
        m.box(GRAPHITE, (23.2, 4, z1 - 1.2), (84.8, 49.6, z1), bevel=0.14, cut=0.45, axis=0, label="vault_inner_wall")
    for y0, y1 in ((4, 5.2), (48.4, 49.6)):
        m.box(GRAPHITE, (23.2, y0, z0 + 1.2), (84.8, y1, z1 - 1.2), bevel=0.12, cut=0.4, label="vault_deck")
    for x in (42.8, 62.8):
        for z in (z0 + 1.2, z1 - 2.0):
            m.box(STEEL, (x, 5.2, z), (x + 0.8, 48.4, z + 0.8), bevel=0.08, label="internal_frame_column")
        for y in (20.0, 32.0, 44.0):
            m.box(STEEL, (x, y, z0 + 1.2), (x + 0.8, y + 0.65, z1 - 1.2), bevel=0.06, label="internal_frame_tie")
    for y in (20.0, 32.0, 44.0):
        m.box(GRAPHITE, (23.2, y, z0 + 1.2), (84.8, y + 0.55, z0 + 1.75), label="internal_wall_rib")
        m.box(GRAPHITE, (23.2, y, z1 - 1.75), (84.8, y + 0.55, z1 - 1.2), label="internal_wall_rib")


def hatch(m: Model, x0, x1, y0, y1, surface, outward, accent):
    wall_box(m, IVORY, x0 - 0.5, x1 + 0.5, y0 - 0.55, y1 + 0.55, surface, outward, 0.2, cut=0.65, label="hatch_backplate")
    wall_box(m, accent, x0, x1, y0, y1, surface, outward, 0.42, bevel=0.08, cut=0.65, label="armoured_hatch")
    wall_box(m, STEEL, x0 + 0.65, x1 - 0.65, y0 + 0.75, y1 - 0.75, surface, outward, 0.48, bevel=0.06, cut=0.4, label="recessed_hatch")
    wall_box(m, GRAPHITE, x0 + 1.0, x1 - 1.0, (y0 + y1) / 2 - 0.42, (y0 + y1) / 2 + 0.42, surface, outward, 0.55, label="hatch_reveal")
    wall_box(m, IVORY, x1 - 2.6, x1 - 1.2, y0 + 1.6, y0 + 3.6, surface, outward, 0.66, bevel=0.05, cut=0.2, label="locking_dog")
    wall_box(m, COPPER, x0 + 0.35, x0 + 0.7, y0 + 1.0, y1 - 1.0, surface, outward, 0.62, label="hinge_spine")
    for x in (x0 + 0.6, x1 - 0.6):
        for y in (y0 + 0.6, y1 - 0.6):
            bolt_z(m, x, y, surface + outward * 0.55, outward)


def vent(m: Model, x0, x1, y0, y1, surface, outward):
    wall_box(m, GRAPHITE, x0, x1, y0, y1, surface, outward, 0.25, bevel=0.06, cut=0.35, label="recessed_vent")
    for x in (x0, x1 - 0.35):
        wall_box(m, ALLOY, x, x + 0.35, y0, y1, surface, outward, 0.48, label="vent_frame")
    count = max(3, int((y1 - y0) / 1.25))
    step = (y1 - y0 - 0.7) / count
    for i in range(count):
        y = y0 + 0.35 + i * step
        wall_box(m, STEEL, x0 + 0.35, x1 - 0.35, y, y + 0.38, surface, outward, 0.46, bevel=0.04, label="vent_louver")
    wall_box(m, DISPLAY, x0 + 1.0, x1 - 1.0, y1 - 0.55, y1 - 0.25, surface, outward, 0.5, label="vent_status")


def storage_side(m: Model, z_surface, outward, accent, core_notch=False):
    for y, mat in ((8.0, STEEL), (20.0, ALLOY), (32.0, STEEL), (44.0, accent)):
        if core_notch and y < 15:
            continue
        wall_box(m, mat, 22.2, 85.8, y, y + 0.85, z_surface, outward, 0.52, bevel=0.08, label="structural_belt")
    for x in (22.1, 42.0, 62.0, 83.9):
        wall_box(m, GRAPHITE, x, x + 2.0, 4.2, 49.5, z_surface, outward, 0.52, bevel=0.1, cut=0.3, label="vault_pilaster")
        wall_box(m, accent, x + 0.55, x + 1.45, 6.0, 48.8, z_surface, outward, 0.72, bevel=0.08, cut=0.2, label="pilaster_spine")
        for y in (10, 22, 34, 46):
            bolt_z(m, x + 1.0, y, z_surface + outward * 0.74, outward)
    for bay, (x0, x1) in enumerate(((25, 41), (45, 61), (65, 81))):
        if not (core_notch and x0 == 45):
            hatch(m, x0, x1, 9.3, 18.4, z_surface, outward, accent)
        hatch(m, x0, x1, 34.0, 42.7, z_surface, outward, PLATE if bay % 2 else accent)
        vent(m, x0 + 0.4, x1 - 0.4, 22.0, 30.4, z_surface, outward)
        wall_box(m, ENERGY if bay < 2 else ORANGE, x0 + 1.2, x1 - 1.2, 46.0, 46.75, z_surface, outward, 0.62, bevel=0.05, label="capacity_status")
        wall_box(m, RUBBER, x0, x1, 4.4, 6.4, z_surface, outward, 0.48, bevel=0.08, cut=0.25, label="vault_bumper")
        pipe_x = x0 + 1.0
        z = z_surface + outward * 0.78
        m.tube(COPPER, (pipe_x, 20.9, z), (pipe_x, 31.2, z), 0.2, sides=8)
        for y in (21.0, 30.9):
            m.cylinder(ALLOY, 2, *sorted((z - 0.18, z + 0.18)), pipe_x, y, 0.36, sides=8, label="pipe_flange")


def step_face(m: Model, z0, z1, accent):
    zc = (z0 + z1) / 2
    for za, zb in ((z0 + 1.1, zc - 2.0), (zc + 2.0, z1 - 1.1)):
        end_box(m, IVORY, 22, -1, 15.2, 31.2, za, zb, 0.2, cut=0.5, label="step_backplate")
        end_box(m, accent, 22, -1, 16.0, 29.8, za + 0.5, zb - 0.5, 0.48, bevel=0.1, cut=0.6, label="receiver_hatch")
        end_box(m, GRAPHITE, 22, -1, 20.8, 22.0, za + 1.0, zb - 1.0, 0.58, label="receiver_reveal")
        end_box(m, STEEL, 22, -1, 33.0, 47.8, za, zb, 0.3, bevel=0.08, cut=0.4, label="upper_step_panel")
        for y in (35.0, 37.0, 39.0, 41.0):
            end_box(m, GRAPHITE, 22, -1, y, y + 0.55, za + 0.7, zb - 0.7, 0.48, label="step_louver")
    end_box(m, GRAPHITE, 22, -1, 15.0, 32.0, zc - 1.3, zc + 1.3, 0.52, bevel=0.08, label="gauge_frame")
    end_box(m, OPTIC, 22, -1, 17.0, 30.0, zc - 0.48, zc + 0.48, 0.66, label="fill_gauge")
    for i, y in enumerate((18.0, 21.0, 24.0, 27.0)):
        end_box(m, ENERGY if i < 3 else DISPLAY, 22, -1, y, y + 1.1, zc - 0.85, zc + 0.85, 0.74, bevel=0.04, label="gauge_tick")
    end_box(m, PLATE, 22, -1, 45.5, 49.3, z0 + 0.8, z1 - 0.8, 0.78, bevel=0.12, cut=0.65, label="hoist_brow")
    end_box(m, OPTIC, 22, -1, 46.5, 48.2, zc - 2.0, zc + 2.0, 0.92, bevel=0.06, cut=0.35, label="hoist_camera")
    for z in (z0 + 1.0, z1 - 1.0):
        m.tube(COPPER, (21.25, 16.0, z), (21.25, 44.8, z), 0.24, sides=8)
        for y in (18, 30, 43):
            m.cylinder(ALLOY, 0, 21.05, 21.45, y, z, 0.4, sides=8, label="riser_flange")


def rear_bulkhead(m: Model, z0, z1, accent):
    zc = (z0 + z1) / 2
    for za, zb in ((z0 + 1.0, zc - 1.4), (zc + 1.4, z1 - 1.0)):
        for y0, y1 in ((9.0, 29.5), (33.0, 45.5)):
            end_box(m, accent, 86, 1, y0, y1, za, zb, 0.42, bevel=0.1, cut=0.8, label="vault_door")
            end_box(m, STEEL, 86, 1, y0 + 0.8, y1 - 0.8, za + 0.65, zb - 0.65, 0.5, bevel=0.06, cut=0.45, label="door_inset")
            end_box(m, GRAPHITE, 86, 1, y0 + 3.0, y0 + 4.0, za + 1.0, zb - 1.0, 0.58, label="door_reveal")
            end_box(m, ORANGE, 86, 1, y0 + 1.2, y0 + 2.0, za + 1.4, zb - 1.4, 0.64, label="hazard_bar")
        for y in (12, 18, 24, 36, 42):
            bolt_x(m, 86.58, y, za + 0.5, 1)
            bolt_x(m, 86.58, y, zb - 0.5, 1)
    end_box(m, GRAPHITE, 86, 1, 6.0, 48.8, zc - 0.85, zc + 0.85, 0.65, bevel=0.08, cut=0.25, label="locking_spine")
    for y in (10, 20, 30, 40):
        end_box(m, ALLOY, 86, 1, y, y + 1.0, zc - 1.3, zc + 1.3, 0.82, bevel=0.06, label="spine_lock")
    end_box(m, ALLOY, 86, 1, 45.8, 49.5, z0 + 2.0, z1 - 2.0, 0.68, bevel=0.1, cut=0.55, label="inspection_kiosk")
    end_box(m, GLASS, 86, 1, 46.5, 48.7, z0 + 3.0, z1 - 3.0, 0.82, bevel=0.06, cut=0.35, label="kiosk_glazing")
    end_box(m, DISPLAY, 86, 1, 47.0, 47.35, zc - 2.2, zc + 2.2, 0.9, label="kiosk_display")
    end_box(m, RUBBER, 86, 1, 4.5, 7.0, z0 + 1.0, z1 - 1.0, 0.58, bevel=0.08, label="rear_bumper")


def roof_louvers(m: Model, x0, x1, z0, z1):
    m.box(GRAPHITE, (x0, 50.12, z0), (x1, 50.36, z1), bevel=0.06, cut=0.25, label="roof_vent_recess")
    count = max(3, int((x1 - x0) / 0.85))
    step = (x1 - x0 - 0.5) / count
    for i in range(count):
        x = x0 + 0.25 + i * step
        m.box(STEEL, (x, 50.32, z0 + 0.25), (x + 0.28, 50.62, z1 - 0.25), bevel=0.04, label="roof_louver")


def roof_comb(m: Model, z0, z1, accent):
    m.box(SLATE, (22.2, 49.6, z0 + 0.35), (85.8, 50.15, z1 - 0.35), bevel=0.12, cut=0.45, label="roof_armour")
    for x in (25, 31, 37):
        m.box(IVORY, (x, 50.12, z0 + 0.8), (x + 4.5, 50.32, z1 - 0.8), bevel=0.06, cut=0.35, label="landing_roof_panel")
    rib_x = (42, 49, 56, 63, 70, 77, 84)
    for i, x in enumerate(rib_x):
        m.box(GRAPHITE, (x - 0.85, 50.1, z0 + 0.75), (x + 0.85, 51.85, z1 - 0.75), bevel=0.12, cut=0.3, axis=0, label="comb_rib")
        m.box(accent if i % 2 == 0 else IVORY, (x - 0.55, 51.0, z0 + 1.15), (x + 0.55, 52, z1 - 1.15), bevel=0.08, cut=0.2, axis=0, label="comb_armour")
        m.box(ALLOY, (x - 0.22, 51.84, z0 + 1.55), (x + 0.22, 52, z1 - 1.55), label="comb_crest")
        if i < len(rib_x) - 1:
            next_x = rib_x[i + 1]
            roof_louvers(m, x + 1.35, next_x - 1.35, z0 + 2.0, z1 - 2.0)
            m.box(ENERGY if i < 4 else DISPLAY, (x + 1.8, 50.55, z0 + 1.0), (next_x - 1.8, 50.82, z0 + 1.45), bevel=0.04, label="roof_capacity_bar")
    conduit_z = z1 - 1.15 if z0 < 20 else z0 + 1.15
    m.tube(COPPER, (39.5, 50.65, conduit_z), (85.0, 50.65, conduit_z), 0.22, sides=8)
    for x in (45, 57, 69, 81):
        m.cylinder(ALLOY, 0, x - 0.18, x + 0.18, 50.65, conduit_z, 0.4, sides=8, label="roof_pipe_flange")


def storage_module(m: Model, name, z0, z1, accent, notch=False):
    m.member(name, parent=m.base, pads=4, faces=16)
    storage_mass(m, z0, z1, notch)
    storage_side(m, z0, -1, accent)
    storage_side(m, z1, 1, accent, core_notch=notch)
    step_face(m, z0, z1, accent)
    rear_bulkhead(m, z0, z1, accent)
    roof_comb(m, z0, z1, accent)


def flight_deck(m: Model):
    m.member("flight_deck", parent="storage_alpha", pads=4, faces=16)
    for zc in PAD_Z:
        launch_pad(m, 22, 38, zc, 52)
        m.box(STEEL, (22, 49.6, zc - 0.8), (38, 50.4, zc + 0.8), label="upper_pad_beam")
    m.box(GRAPHITE, (28, 49.6, 0), (32, 50.4, 40), label="upper_deck_spine")
    m.box(PLATE, (22, 49.6, 18.8), (38, 50.4, 21.2), label="upper_deck_crosspiece")
    for x in (23, 36):
        for z in (1.2, 17.2, 22.8, 38.8):
            m.box(ALLOY, (x, 50.25, z - 0.25), (x + 1.0, 50.55, z + 0.25), bevel=0.05, label="deck_tie")


def central_hoist(m: Model):
    m.member("central_hoist", parent="storage_alpha", pads=2, faces=8, drive=True)
    m.role = 3
    m.box(GRAPHITE, (20.8, 45.0, 18), (23.2, 48.5, 22), bevel=0.16, cut=0.45, label="hoist_drive")
    m.box(PLATE, (20.55, 46.0, 18.4), (20.85, 48.0, 21.6), bevel=0.08, cut=0.3, label="hoist_armour")
    m.cylinder(COPPER, 2, 18.4, 21.6, 46.6, 22.0, 1.05, sides=12, bevel=0.08, label="hoist_drum")
    m.cylinder(ENERGY, 2, 21.55, 21.8, 46.6, 22.0, 0.62, sides=12, label="hoist_jewel")
    m.box(COPPER, (21.7, 38.5, 19.7), (22.05, 45.0, 20.3), bevel=0.05, label="hoist_cable")
    m.arc(ORANGE, 21.88, 38.6, 19.7, 20.3, 0.4, 0.78, 3.3, 6.1, bevel=0.04)
    m.role = 1


def sensor_crown(m: Model):
    m.member("sensor_crown", parent="storage_beta", pads=2, faces=8)
    for z in (18.0, 21.0):
        m.box(GRAPHITE, (84.4, 48.5, z), (86.6, 50.4, z + 1.0), bevel=0.1, cut=0.25, label="sensor_support")
    m.box(GRAPHITE, (84.5, 49.8, 18.8), (86.5, 50.5, 21.2), bevel=0.1, cut=0.3, label="sensor_bridge")
    m.role = 5
    m.cylinder(STEEL, 1, 50.3, 51.0, 20, 85.5, 1.3, sides=12, bevel=0.08, label="sensor_base")
    m.cylinder(OPTIC, 1, 51.0, 52, 20, 85.5, 0.9, sides=12, bevel=0.06, label="sensor_crown")
    m.cylinder(DISPLAY, 1, 51.65, 52, 20, 85.5, 0.55, sides=8, label="sensor_beacon")
    for z in (18.7, 21.3):
        m.box(PLATE, (85.1, 50.7, z - 0.16), (85.9, 52, z + 0.16), bevel=0.04, label="sensor_vane")
    m.role = 1


def build():
    m = Model(
        "GrebenStorage",
        size=(88, 52, 40),
        mm=400,
        core=(46, 6, 16, 6),
        split=0,
        base="chassis",
        release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None

    foundation(m)
    core_socket(m)
    portal(m, "port_intake", "port_loader", 10)
    portal(m, "starboard_intake", "starboard_loader", 30)
    lower_docks(m)
    storage_module(m, "storage_alpha", 2, 18, PLATE, notch=True)
    storage_module(m, "storage_beta", 22, 38, IVORY)
    flight_deck(m)
    central_hoist(m)
    sensor_crown(m)

    m.member(m.base)
    return m
