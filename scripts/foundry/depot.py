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
PAD_Z = (5, 15, 25, 35)


def ring_x(f, mat, x0, x1, cy, cz, ry_in, rz_in, ry_out, rz_out, label="loader_ring"):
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


def bolt_x(f, x, y, z, mat=ALLOY):
    f.cylinder(mat, 0, x - 0.16, x + 0.06, y, z, 0.17, sides=6, label="locking_bolt")


def bolt_z(f, x, y, z, sign, mat=ALLOY):
    lo, hi = sorted((z - sign * 0.06, z + sign * 0.16))
    f.cylinder(mat, 2, lo, hi, x, y, 0.17, sides=6, label="locking_bolt")


def launch_pad(f, x0, x1, zc, top):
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
    f.box(
        IVORY,
        (x0 + 1.8, top - 0.1, z0),
        (x1 - 1.8, top, z0 + 0.65),
        label="perimeter",
    )
    f.box(
        IVORY,
        (x0 + 1.8, top - 0.1, z1 - 0.65),
        (x1 - 1.8, top, z1),
        label="perimeter",
    )
    f.box(
        GRAPHITE,
        (x0 + 1.8, top - 0.1, z0 + 0.65),
        (x1 - 1.8, top, zc - 0.9),
        label="flight_surface",
    )
    f.box(
        GRAPHITE,
        (x0 + 1.8, top - 0.1, zc + 0.9),
        (x1 - 1.8, top, z1 - 0.65),
        label="flight_surface",
    )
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


def portal(m, name, loader, zc):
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
    m.box(PLATE, (0, 11, zc - 7), (8, 11.4, zc + 7), label="intake_lintel")
    m.box(IVORY, (0, 11.4, zc - 7), (3, 13, zc + 7), bevel=0.2, cut=1.0, axis=0, label="faceted_crown")
    m.box(GRAPHITE, (0.2, 12.1, zc - 4.8), (2.8, 12.75, zc + 4.8), cut=0.8, axis=0, label="crown_inset")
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


def tower(m, name, x0, x1, z0, z1, height, accent):
    m.member(name, parent=m.base, pads=4, faces=16)
    corners = ((x0, z0), (x0, z1 - 3.2), (x1 - 3.2, z0), (x1 - 3.2, z1 - 3.2))
    for x, z in corners:
        m.box(GRAPHITE, (x, 2.5, z), (x + 3.2, 6, z + 3.2), bevel=0.2, cut=0.5, label="tower_foot")
        m.box(ALLOY, (x + 0.45, 5.65, z + 0.45), (x + 2.75, 6.05, z + 2.75), cut=0.35, label="foot_lock")

    for x in (x0 + 0.35, x1 - 2.85):
        for z in (z0 + 0.35, z1 - 2.85):
            for lo, hi, mat in ((7.2, 18, GRAPHITE), (19.2, 30, IVORY), (31.2, height - 1.2, GRAPHITE)):
                m.box(mat, (x, lo, z), (x + 2.5, hi, z + 2.5), bevel=0.12, cut=0.32, label="segmented_pier")

    levels = (6, 18, 30, height - 1.2)
    for y in levels:
        for z in (z0, z1 - 1.4):
            m.box(accent, (x0, y, z), (x1, y + 1.2, z + 1.4), bevel=0.1, label="tower_ring")
        for x in (x0, x1 - 1.4):
            m.box(GRAPHITE, (x, y, z0), (x + 1.4, y + 1.2, z1), bevel=0.1, label="tower_ring")
        m.box(STEEL, (x0 + 1.0, y, (z0 + z1) / 2 - 0.8), (x1 - 1.0, y + 1.2, (z0 + z1) / 2 + 0.8), label="canister_crosshead")

    zc = (z0 + z1) / 2
    for x in (x0 + 4.0, (x0 + x1) / 2, x1 - 4.0):
        spans = (
            (7.2, 9.0, STEEL),
            (9.0, 17.0, GRAPHITE),
            (17.0, 18.0, ENERGY),
            (18.0, height - 5.0, IVORY),
            (height - 5.0, height - 1.2, GRAPHITE),
        )
        for lo, hi, mat in spans:
            m.cylinder(mat, 1, lo, hi, zc, x, 2.1, sides=12, bevel=0.08, label="storage_vessel")
        m.box(DISPLAY, (x - 0.22, 11, zc + 1.94), (x + 0.22, height - 5.4, zc + 2.13), label="gauge_light")
        for y in (12, 17, 22, 27):
            if y < height - 6:
                m.box(OPTIC, (x - 0.62, y, zc + 2.02), (x + 0.62, y + 0.28, zc + 2.16), label="gauge_tick")

    m.box(PLATE, (x0, 7.2, z0 + 3), (x0 + 0.65, 18, z1 - 3), bevel=0.12, cut=0.8, axis=0, label="lower_armour")
    m.box(IVORY, (x1 - 0.65, 7.2, z0 + 3), (x1, 18, z1 - 3), bevel=0.12, cut=0.8, axis=0, label="lower_armour")
    m.box(accent, (x0, 31.2, z0 + 3), (x0 + 0.65, height - 1.2, z1 - 3), bevel=0.12, cut=0.8, axis=0, label="upper_armour")
    for z in (z0 + 0.65, z1 - 1.1):
        m.extrusion(
            PLATE,
            2,
            z,
            z + 0.45,
            [(x0 + 2.6, 7.2), (x1 - 2.6, 7.2), (x1 - 4.2, 18), (x0 + 4.2, 18)],
            bevel=0.1,
            label="canted_skirt",
        )
        m.extrusion(
            accent,
            2,
            z,
            z + 0.45,
            [(x0 + 3.4, 31.2), (x1 - 3.4, 31.2), (x1 - 2.4, height - 1.2), (x0 + 2.4, height - 1.2)],
            bevel=0.1,
            label="canted_crown",
        )

    for x in (x0 + 1.6, x1 - 1.6):
        m.tube(COPPER, (x, 19.2, z0 + 1.6), (x, 30, z1 - 1.6), 0.21, sides=6)
        m.tube(STEEL, (x, 19.2, z1 - 1.6), (x, 30, z0 + 1.6), 0.21, sides=6)

    m.box(GRAPHITE, (x0 - 0.13, 10.2, zc - 1.8), (x0 + 0.03, 14.8, zc + 1.8), cut=0.35, axis=0, label="geometric_placard")
    for i, mat in enumerate((DISPLAY, IVORY, ORANGE)):
        m.box(mat, (x0 - 0.18, 10.8 + i * 1.1, zc - 1.15), (x0 - 0.11, 11.35 + i * 1.1, zc + 1.15 - i * 0.35), label="placard_glyph")
    for y in (8.2, 16.8):
        for z in (z0 + 4.0, z1 - 4.0):
            bolt_x(m, x0, y, z)


def gallery(m, name, parent, x0, x1, z0, z1):
    m.member(name, parent=parent, pads=2, faces=6)
    m.box(GRAPHITE, (x0, 29, z0), (x1, 30, z1), bevel=0.12, cut=0.35, label="suspended_floor")
    m.box(IVORY, (x0 - 0.8, 28, z0), (x0, 30, z1), label="gallery_hanger")
    m.box(IVORY, (x1, 28, z0), (x1 + 0.8, 30, z1), label="gallery_hanger")
    for z in (z0, z1 - 0.5):
        m.box(GLASS, (x0, 30, z), (x1, 31.2, z + 0.5), label="gallery_guard")
        m.box(DISPLAY, (x0 + 0.4, 31.2, z + 0.1), (x1 - 0.4, 31.34, z + 0.4), label="gallery_light")
    m.tube(COPPER, (x0 - 0.5, 28.7, z0 + 0.5), (x1 + 0.5, 28.7, z1 - 0.5), 0.22, sides=6)
    m.tube(COPPER, (x0 - 0.5, 28.7, z1 - 0.5), (x1 + 0.5, 28.7, z0 + 0.5), 0.22, sides=6)
    m.tube(ORANGE, (x0, 28.55, (z0 + z1) / 2), (x1, 28.55, (z0 + z1) / 2), 0.2, sides=8)


def exchanger(m, name, parent, x0, x1, z_surface, outward):
    m.member(name, parent=parent, pads=3, faces=6)
    za, zb = sorted((z_surface, z_surface + outward * 0.9))
    for y in (17.8, 30.0):
        m.box(GRAPHITE, (x0, y, za), (x1, y + 1.4, zb), bevel=0.08, label="exchanger_header")
    count = int(x1 - x0 - 1)
    for i in range(count):
        x = x0 + 0.5 + i
        mat = COPPER if i % 4 == 1 else ALLOY
        m.box(mat, (x, 10, za), (x + 0.34, 35, zb), label="cooling_fin")
    for x in (x0 + 0.4, x1 - 0.8):
        m.box(ORANGE, (x, 9.4, za), (x + 0.4, 35.6, zb), label="exchanger_manifold")
    for y in (12.0, 24.0, 34.0):
        m.box(STEEL, (x0, y, za), (x1, y + 0.35, zb), label="fin_tie")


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

    for z0, z1 in ((0, 3), (14, 18), (22, 26), (37, 40)):
        m.box(GRAPHITE, (0, 0, z0), (88, 2.5, z1), bevel=0.15, label="foundation_rail")
    cross_ribs = ((4, 6), (8, 11), (16, 18), (19, 22), (23, 25), (31, 34), (35, 37), (42, 46), (54, 60), (62, 68), (74, 79), (81, 86))
    for i, (x0, x1) in enumerate(cross_ribs):
        m.box(IVORY if i % 3 == 1 else GRAPHITE, (x0, 0, 0), (x1, 2.5, 40), bevel=0.12, label="foundation_crossbeam")
    for z0, z1 in ((3, 17), (23, 37)):
        m.box(STEEL, (0, 0, z0), (8, 2, z1), bevel=0.15, cut=0.6, label="intake_foundation")
    m.box(GRAPHITE, (84, 0, 23), (88, 2.5, 40), bevel=0.15, label="stern_foundation")

    m.box(GRAPHITE, (43, 2.5, 14), (55, 6, 24), bevel=0.18, cut=0.7, label="core_lower_socket")
    m.box(IVORY, (45, 12, 16), (53, 15, 22), bevel=0.18, cut=0.6, label="core_upper_socket")
    for x0, x1 in ((43, 46), (52, 55)):
        m.box(PLATE, (x0, 6, 16), (x1, 12, 22), bevel=0.12, cut=0.5, label="core_side_armour")
    for z0, z1 in ((14, 16), (22, 24)):
        m.box(IVORY, (46, 6, z0), (52, 12, z1), bevel=0.12, cut=0.4, label="core_end_armour")
    for x in (45.8, 52.2):
        for z in (16.8, 21.3):
            m.cylinder(ALLOY, 1, 14.8, 15.18, z, x, 0.22, sides=6, label="socket_lock")

    portal(m, "port_intake", "port_loader", 10)
    portal(m, "starboard_intake", "starboard_loader", 30)

    m.member("lower_docks", parent=m.base, pads=4, faces=16)
    for zc in PAD_Z:
        launch_pad(m, 3, 19, zc, 13)
        m.box(STEEL, (3, 10.8, zc - 0.8), (19, 11.4, zc + 0.8), label="lower_pad_beam")
        for x in (4, 16):
            m.box(GRAPHITE, (x, 2.5, zc - 1), (x + 2, 10.8, zc + 1), bevel=0.12, cut=0.3, label="dock_pier")
            m.box(PLATE, (x - 0.15, 7.8, zc - 1.15), (x + 2.15, 9.2, zc + 1.15), cut=0.3, label="pier_collar")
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

    m.member("bridge", parent=m.base, pads=4, faces=16)
    for x in (23, 35):
        for zc in (5, 20, 35):
            for lo, hi, mat in ((2.5, 18, GRAPHITE), (18, 34, IVORY), (34, 48, GRAPHITE)):
                m.box(mat, (x, lo, zc - 1.3), (x + 2, hi, zc + 1.3), bevel=0.14, cut=0.3, label="bridge_pier")
            for y in (17.2, 33.2, 47.2):
                m.box(PLATE, (x - 0.25, y, zc - 1.55), (x + 2.25, y + 0.8, zc + 1.55), cut=0.25, label="bridge_collar")
    for x in (23, 35):
        m.box(STEEL, (x, 48, 0), (x + 2, 49.6, 40), bevel=0.12, label="bridge_top_rail")
    for zc in (5, 20, 35):
        for lo, hi in ((18, 34), (34, 48)):
            m.tube(COPPER, (25, lo, zc), (35, hi, zc), 0.3, sides=6)
            m.tube(STEEL, (25, hi, zc), (35, lo, zc), 0.3, sides=6)
        for y in (18, 34, 48):
            m.box(GRAPHITE, (23, y - 0.6, zc - 0.65), (37, y + 0.6, zc + 0.65), label="bridge_crosshead")
    for z in (18.8, 21.2):
        m.tube(IVORY, (19.2, 13.2, z), (27.5, 47.5, z), 0.58, sides=8)
        m.tube(COPPER, (19.4, 13.1, z), (27.7, 47.4, z), 0.18, sides=6)
    for x0, y in ((19.2, 20), (21.0, 30), (23.0, 40), (25.0, 49.2)):
        m.box(PLATE, (x0, y - 0.55, 18.2), (x0 + 3.8, y, 21.8), bevel=0.1, cut=0.35, label="bridge_landing")
    for z in (18.7, 21.3):
        m.tube(ORANGE, (24, 20, z), (36, 20, z), 0.25, sides=8)
        m.tube(COPPER, (24, 43.5, z), (36, 43.5, z), 0.28, sides=8)

    m.member("flight_deck", parent="bridge", pads=4, faces=16)
    for zc in PAD_Z:
        launch_pad(m, 22, 38, zc, 52)
        m.box(STEEL, (22, 49.6, zc - 0.8), (38, 50.4, zc + 0.8), label="upper_pad_beam")
    m.box(GRAPHITE, (28, 49.6, 0), (32, 50.4, 40), label="upper_deck_spine")
    m.box(PLATE, (22, 49.6, 18.8), (38, 50.4, 21.2), label="upper_deck_crosspiece")

    tower(m, "tower_alpha", 42, 58, 1, 16, 46, PLATE)
    tower(m, "tower_beta", 42, 59, 24, 39, 49, IVORY)
    tower(m, "tower_gamma", 64, 78, 1, 16, 43, IVORY)
    tower(m, "tower_delta", 62, 85, 23, 39, 50, PLATE)

    gallery(m, "port_gallery", "tower_alpha", 58, 64, 5, 11)
    gallery(m, "starboard_gallery", "tower_beta", 59, 62, 27, 33)
    exchanger(m, "exchange_port", "tower_gamma", 65, 77, 1, -1)
    exchanger(m, "exchange_starboard", "tower_delta", 68, 82, 39, 1)

    m.member("crane_base", parent="bridge", pads=2, faces=8, drive=True)
    m.role = 3
    m.box(GRAPHITE, (37, 44, 18), (41, 47, 22), bevel=0.18, cut=0.55, label="crane_drive")
    m.cylinder(COPPER, 1, 47, 48.2, 20, 39, 2.3, sides=12, bevel=0.12, label="slew_bearing")
    m.cylinder(ENERGY, 1, 48.2, 48.65, 20, 39, 1.35, sides=12, label="drive_jewel")
    for z in (18.2, 21.8):
        m.box(PLATE, (37.4, 44.5, z - 0.18), (40.7, 46.7, z + 0.18), cut=0.3, label="crane_armour")
    m.role = 1

    m.member("crane_jib", parent="crane_base", pads=2, faces=8, drive=True)
    m.role = 3
    m.box(GRAPHITE, (41, 44, 18), (42, 48, 22), bevel=0.12, cut=0.35, label="jib_root")
    for z in (18.5, 21.5):
        m.tube(IVORY, (42, 47.5, z), (58, 47.5, z), 0.34, sides=6)
        m.tube(COPPER, (42, 44.5, z), (58, 46.2, z), 0.3, sides=6)
        for x in (44, 48, 52, 56):
            m.tube(STEEL, (x, 44.8 + (x - 42) * 0.08, z), (x + 2, 47.5, z), 0.18, sides=6)
    m.tube(ORANGE, (42, 46.6, 20), (56, 46.6, 20), 0.24, sides=8)
    m.box(GRAPHITE, (53.5, 44.2, 18.8), (56.5, 46.5, 21.2), bevel=0.14, cut=0.4, label="hoist_carriage")
    m.box(COPPER, (54.7, 34.4, 19.7), (55.3, 44.2, 20.3), bevel=0.06, label="hoist_cable")
    m.tube(COPPER, (55, 35, 20), (54.36, 34.4, 20), 0.28, sides=8)
    m.arc(ORANGE, 55, 34.5, 19.7, 20.3, 0.45, 0.85, 3.3, 6.1, bevel=0.05)
    m.role = 1

    m.member("stern_rack", parent=m.base, pads=2, faces=12)
    for x in (85, 87):
        for z in (24, 36):
            m.box(GRAPHITE, (x, 2.5, z), (x + 0.8, 27, z + 2), bevel=0.1, cut=0.25, label="rack_pier")
    for y in (5.4, 12.4, 19.4, 26.2):
        m.box(STEEL, (85, y, 25), (87.8, y + 0.7, 37), label="rack_crossbeam")
    for y in (8, 15, 22):
        for lo, hi, mat in ((85.2, 85.8, GRAPHITE), (85.8, 86.4, PLATE), (86.4, 86.7, ENERGY), (86.7, 87.6, GRAPHITE)):
            m.cylinder(mat, 0, lo, hi, y, 31, 2.25, sides=12, bevel=0.08, label="stern_container")
        m.box(DISPLAY, (87.55, y - 0.35, 29.8), (87.72, y + 0.35, 32.2), label="container_gauge")

    m.member("core_crown", parent=m.base, pads=2, faces=12)
    m.role = 3
    for x in (45, 51):
        m.box(GRAPHITE, (x, 15, 18), (x + 2, 20, 21), bevel=0.12, cut=0.35, label="engine_pedestal")
    for lo, hi, mat in ((44, 46, GRAPHITE), (46, 47, COPPER), (47, 51, IVORY), (51, 52, ENERGY), (52, 54, GRAPHITE)):
        m.cylinder(mat, 0, lo, hi, 20, 19.5, 2.2, sides=12, bevel=0.08, label="matter_conditioner")
    for x in (45.0, 46.2, 47.4, 48.6, 49.8, 51.0, 52.2):
        m.box(ALLOY, (x, 21.5, 19.15), (x + 0.32, 24, 19.85), label="conditioner_fin")
    m.role = 1

    m.member("sensor_spire", parent="tower_delta", pads=2, faces=6)
    m.role = 5
    m.cylinder(GRAPHITE, 1, 50, 51, 31, 73.5, 2.2, sides=12, bevel=0.1, label="sensor_base")
    m.cylinder(OPTIC, 1, 51, 52, 31, 73.5, 1.3, sides=12, bevel=0.08, label="sensor_crown")
    m.cylinder(DISPLAY, 1, 51.65, 52, 31, 73.5, 0.75, sides=8, label="sensor_light")
    for z in (28.9, 33.1):
        m.box(PLATE, (72.9, 50.2, z - 0.18), (74.1, 51.6, z + 0.18), label="sensor_vane")
    m.role = 1

    m.member("dock_sensor", parent="bridge", pads=2, faces=4)
    m.role = 5
    m.box(GRAPHITE, (25, 32, 18.5), (28, 34, 21.5), bevel=0.12, cut=0.35, label="dock_sensor_housing")
    m.cylinder(STEEL, 0, 24.55, 25.15, 33, 20, 1.4, sides=12, label="sensor_bezel")
    m.cylinder(OPTIC, 0, 24.25, 24.6, 33, 20, 0.95, sides=12, label="sensor_lens")
    m.cylinder(DISPLAY, 0, 24.15, 24.3, 33, 20, 0.42, sides=8, label="sensor_aperture")
    m.role = 1

    m.member(m.base)
    return m
