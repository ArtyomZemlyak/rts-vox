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


def _fastener(frame, axis, lo, hi, x, y, radius=0.15, mat=ALLOY):
    frame.cylinder(mat, axis, lo, hi, x, y, radius, 6, label="locking_bolt")


def _build_axle(model, name, center_x, side):
    model.member(name, parent=model.base, pads=2, faces=8)
    if side < 0:
        axle_lo, axle_hi = 3.75, 11.2
        collar_lo, collar_hi = 3.8, 4.55
        root_z, hub_z = 10.7, 4.7
    else:
        axle_lo, axle_hi = 16.8, 24.25
        collar_lo, collar_hi = 23.45, 24.2
        root_z, hub_z = 17.3, 23.3

    model.cylinder(
        STEEL, 2, axle_lo, axle_hi, center_x, 6.0, 1.72, 16, 0.1, "axle"
    )
    model.cylinder(
        GRAPHITE,
        2,
        collar_lo,
        collar_hi,
        center_x,
        6.0,
        1.94,
        12,
        0.08,
        "hub_socket",
    )
    for offset in (-2.7, 2.7):
        model.tube(
            GRAPHITE,
            (center_x + offset, 10.5, root_z),
            (center_x, 6.35, hub_z),
            0.47,
            8,
        )
    model.tube(
        COPPER,
        (center_x - 1.7, 10.2, root_z + side * 0.25),
        (center_x - 0.45, 6.8, hub_z),
        0.16,
        6,
    )
    model.cylinder(
        ORANGE,
        2,
        collar_lo,
        collar_hi,
        center_x,
        6.0,
        0.72,
        10,
        0.04,
        "axle_identifier",
    )


def _build_fender(model, name, side):
    model.member(name, parent=model.base, pads=4, faces=6)
    if side < 0:
        z0, z1 = 6.5, 10.6
        bridge0, bridge1 = 7.0, 10.7
        trim0, trim1 = 6.1, 6.6
        bolt0, bolt1 = 6.04, 6.64
        deck = [(13.7, 8.0), (15.7, 10.0), (15.7, 11.0), (13.7, 10.4)]
        conduit_z = 7.25
    else:
        z0, z1 = 17.4, 21.5
        bridge0, bridge1 = 17.3, 21.0
        trim0, trim1 = 21.4, 21.9
        bolt0, bolt1 = 21.36, 21.96
        deck = [(13.7, 20.0), (15.7, 18.0), (15.7, 17.0), (13.7, 17.6)]
        conduit_z = 20.75

    rear = [(1.5, 11.0), (3.5, 15.0), (11.5, 16.0), (14.0, 11.0)]
    front = [(24.0, 11.0), (26.0, 16.0), (34.5, 15.0), (36.5, 11.0)]
    model.extrusion(PLATE, 2, z0, z1, rear, 0.16, "rising_aft_fender")
    model.extrusion(PLATE, 2, z0, z1, front, 0.16, "rising_front_fender")
    model.box(
        GRAPHITE,
        (12.0, 12.0, bridge0),
        (26.0, 14.0, bridge1),
        0.16,
        0.8,
        0,
        "open_deck_bridge",
    )
    model.extrusion(IVORY, 0, 14.0, 24.0, deck, 0.1, "inward_deck")

    rear_inset = [(3.0, 12.3), (4.4, 14.6), (10.5, 15.1), (11.8, 12.3)]
    front_inset = [(26.2, 12.3), (27.3, 15.0), (33.4, 14.3), (34.6, 12.3)]
    model.extrusion(IVORY, 2, trim0, trim1, rear_inset, 0.06, "aft_ivory_inset")
    model.extrusion(IVORY, 2, trim0, trim1, front_inset, 0.06, "front_ivory_inset")

    for x0, x1 in ((4.2, 10.7), (27.0, 34.0)):
        model.box(
            ORANGE,
            (x0, 11.62, trim0 - 0.05),
            (x1, 12.14, trim1 - 0.04),
            0.03,
            0.18,
            2,
            "saffron_fender_slash",
        )
    for x, y in ((4.2, 13.0), (11.1, 13.0), (27.2, 13.8), (34.0, 13.1)):
        _fastener(model, 2, bolt0, bolt1, x, y, 0.17)

    model.tube(COPPER, (13.0, 13.1, conduit_z), (24.0, 13.1, conduit_z), 0.18, 8)
    for x in (15.0, 19.0, 23.0):
        model.box(
            SLATE,
            (x - 0.2, 12.75, conduit_z - 0.32),
            (x + 0.2, 13.45, conduit_z + 0.32),
            0.04,
            0,
            1,
            "conduit_clamp",
        )


def _build_engine(model):
    model.member("engine", parent=model.base, pads=4, faces=8)
    model.role = 3
    model.box(
        GRAPHITE,
        (2.5, 12.0, 10.5),
        (9.0, 16.0, 17.5),
        0.22,
        0.8,
        0,
        "engine_crankcase",
    )
    model.box(
        STEEL,
        (2.1, 12.4, 10.4),
        (3.2, 16.4, 17.6),
        0.12,
        0.35,
        0,
        "rear_manifold",
    )
    for z in (11.8, 14.0, 16.2):
        model.cylinder(COPPER, 1, 15.6, 17.7, z, 5.2, 0.95, 16, 0.1, "exposed_coil")
    model.tube(COPPER, (5.2, 16.1, 11.8), (5.2, 16.1, 16.2), 0.2, 8)
    for z in (11.3, 12.8, 15.2, 16.7):
        model.cylinder(ENERGY, 1, 15.8, 17.45, z, 7.5, 0.38, 10, 0.06, "capacitor")
    model.role = 1

    for i in range(7):
        z = 10.6 + i * 1.05
        model.box(
            GRAPHITE,
            (1.35, 12.8, z),
            (2.25, 17.25, z + 0.34),
            0.06,
            0,
            0,
            "heat_exchange_fin",
        )
    for z in (10.55, 17.2):
        model.tube(COPPER, (1.6, 12.6, z), (1.6, 17.2, z), 0.16, 6)
    model.tube(COPPER, (1.6, 17.15, 10.55), (1.6, 17.15, 17.2), 0.16, 6)
    for x in (4.0, 6.0, 8.0):
        model.box(
            IVORY,
            (x, 13.0, 10.15),
            (x + 0.65, 15.2, 10.55),
            0.06,
            0.15,
            2,
            "engine_service_tab",
        )


def _build_nose(model):
    model.member("nose", parent=model.base, pads=3, faces=6)
    prow = [(30.0, 9.0), (34.0, 8.0), (37.0, 10.0), (36.0, 13.0), (32.0, 14.0), (30.0, 12.0)]
    model.extrusion(GRAPHITE, 2, 10.0, 18.0, prow, 0.2, "faceted_prow")
    model.box(
        IVORY,
        (31.0, 13.0, 9.8),
        (36.8, 14.2, 18.2),
        0.15,
        1.0,
        0,
        "prow_deflector",
    )
    model.box(
        PLATE,
        (32.0, 14.12, 11.0),
        (35.5, 14.45, 17.0),
        0.06,
        0.55,
        0,
        "prow_team_flash",
    )
    for z in (10.0, 18.0):
        model.tube(GRAPHITE, (32.0, 8.8, z), (36.8, 9.6, z), 0.32, 8)
    model.tube(GRAPHITE, (36.8, 9.6, 10.0), (36.8, 9.6, 18.0), 0.32, 8)

    for z in (11.7, 16.3):
        model.cylinder(GRAPHITE, 0, 35.7, 36.35, 11.6, z, 0.82, 12, 0.08, "lamp_guard")
        model.role = 5
        model.cylinder(OPTIC, 0, 36.3, 36.75, 11.6, z, 0.55, 12, 0.04, "survey_lamp")
        model.role = 1
        for dz in (-0.8, 0.8):
            model.tube(
                ALLOY,
                (36.05, 10.85, z + dz),
                (36.05, 12.35, z + dz),
                0.09,
                6,
            )
    for z in (12.0, 16.0):
        model.cylinder(ORANGE, 0, 36.4, 37.15, 9.8, z, 0.34, 10, 0.04, "tow_point")


def _build_chassis(model):
    keel = [(4.5, 9.5), (8.0, 6.0), (28.0, 6.0), (33.5, 9.5), (30.0, 12.0), (8.0, 12.0)]
    model.extrusion(GRAPHITE, 2, 10.0, 18.0, keel, 0.22, "load_bearing_keel")

    aft_deck = [(9.0, 12.0), (16.0, 12.0), (16.0, 15.0), (11.0, 16.0)]
    model.extrusion(IVORY, 2, 11.0, 17.0, aft_deck, 0.16, "aft_sloped_deck")
    fore_deck = [(21.0, 12.0), (31.0, 12.0), (34.0, 14.0), (29.0, 16.0), (22.0, 15.0)]
    model.extrusion(PLATE, 2, 11.0, 17.0, fore_deck, 0.18, "forward_sloped_deck")

    for z in (9.75, 18.25):
        model.tube(STEEL, (6.0, 8.0, z), (31.0, 8.0, z), 0.38, 8)
    for x in (11.0, 14.0, 24.0, 27.0):
        model.box(
            ORANGE,
            (x, 11.85, 9.65),
            (x + 1.1, 12.18, 10.15),
            0.03,
            0.12,
            1,
            "keel_warning_tab",
        )

    model.member("core_cradle", parent=model.base, pads=4, faces=8)
    model.box(GRAPHITE, (16.0, 12.0, 11.0), (17.0, 17.0, 19.0), 0.14, 0.45, 1, "aft_core_wall")
    model.box(GRAPHITE, (21.0, 12.0, 11.0), (22.0, 17.0, 19.0), 0.14, 0.45, 1, "fore_core_wall")
    model.box(IVORY, (17.0, 12.0, 11.0), (21.0, 17.0, 12.0), 0.12, 0.4, 1, "port_core_wall")
    model.box(IVORY, (17.0, 12.0, 16.0), (21.0, 17.0, 17.0), 0.12, 0.4, 1, "starboard_core_wall")
    model.box(PLATE, (16.0, 16.0, 11.0), (22.0, 17.0, 19.0), 0.18, 0.8, 1, "core_armored_roof")
    for x in (17.6, 20.4):
        _fastener(model, 2, 10.78, 11.12, x, 14.5, 0.16)
        _fastener(model, 2, 16.88, 17.22, x, 14.5, 0.16)

    model.member("chassis")
    model.cylinder(STEEL, 1, 17.0, 18.0, 14.0, 19.0, 5.8, 16, 0.12, "static_crown_race")
    for x, z, end_z in (
        (14.0, 11.2, 9.3),
        (24.0, 11.2, 9.3),
        (14.0, 16.8, 18.7),
        (24.0, 16.8, 18.7),
    ):
        model.tube(GRAPHITE, (x, 14.5, z), (x, 17.2, end_z), 0.56, 8)

    _build_engine(model)
    _build_nose(model)
    _build_axle(model, "rear_port_axle", 8.0, -1)
    _build_axle(model, "front_port_axle", 29.0, -1)
    _build_axle(model, "rear_starboard_axle", 8.0, 1)
    _build_axle(model, "front_starboard_axle", 29.0, 1)
    _build_fender(model, "port_fenders", -1)
    _build_fender(model, "starboard_fenders", 1)


def _build_gun(model):
    model.member("gun", parent="crown", pads=4, faces=8)
    model.role = 4
    model.box(
        GRAPHITE,
        (13.0, 21.0, 11.5),
        (22.0, 26.0, 16.5),
        0.25,
        1.1,
        0,
        "kinetic_breech",
    )
    model.box(
        STEEL,
        (20.0, 22.0, 13.0),
        (38.0, 25.0, 15.0),
        0,
        0,
        0,
        "continuous_accelerator",
    )
    model.box(
        GRAPHITE,
        (34.0, 21.6, 12.6),
        (38.0, 25.4, 15.4),
        0.18,
        0.5,
        0,
        "muzzle_brake",
    )
    model.barrel((20, 22, 13), (38, 25, 15), axis=0)
    model.role = 1

    model.box(PLATE, (22.0, 25.0, 13.2), (34.0, 25.35, 14.8), 0.06, 0.3, 0, "upper_barrel_rail")
    model.box(GRAPHITE, (22.0, 21.65, 13.2), (34.0, 22.0, 14.8), 0.06, 0.3, 0, "lower_barrel_rail")
    for z in (12.78, 15.22):
        model.cylinder(COPPER, 0, 23.0, 33.0, 23.5, z, 0.24, 8, 0.03, "accelerator_bus")
    model.box(IVORY, (15.0, 23.0, 11.18), (20.0, 25.0, 11.62), 0.08, 0.45, 0, "breech_access_plate")
    model.box(ORANGE, (15.7, 23.45, 11.05), (19.3, 23.9, 11.3), 0.03, 0.2, 0, "breech_warning_slash")
    for x in (35.0, 37.0):
        _fastener(model, 1, 25.3, 25.62, 14.0, x, 0.14)


def _build_survey_head(model):
    model.member("survey_head", parent="citadel", pads=2, faces=6)
    model.box(IVORY, (12.0, 27.7, 8.5), (19.0, 29.0, 14.0), 0.18, 0.7, 1, "periscope_head")
    model.cylinder(GRAPHITE, 0, 18.6, 19.25, 28.35, 11.2, 0.75, 12, 0.06, "periscope_guard")
    model.role = 5
    model.cylinder(OPTIC, 0, 19.2, 19.55, 28.35, 11.2, 0.52, 12, 0.03, "periscope_optic")
    model.cylinder(GLASS, 2, 8.12, 8.6, 15.0, 28.35, 0.45, 12, 0.03, "lateral_survey_optic")
    model.box(DISPLAY, (14.0, 28.95, 10.0), (17.0, 29.16, 12.5), 0.03, 0.3, 1, "head_status_display")
    model.role = 1

    whiskers = (
        ((13.0, 28.8, 9.2), (12.4, 29.62, 8.8), (12.35, 29.78, 8.75)),
        ((17.5, 28.8, 13.0), (18.1, 29.58, 13.6), (18.16, 29.76, 13.66)),
    )
    for p, q, tip in whiskers:
        model.tube(GRAPHITE, p, q, 0.09, 6)
        model.role = 5
        model.tube(ENERGY, q, tip, 0.12, 6)
        model.role = 1


def _build_targeting_sensor(model):
    model.member("targeting_sensor", parent="crown", pads=3, faces=6)
    model.tube(GRAPHITE, (21.0, 20.5, 17.4), (21.0, 23.0, 20.4), 0.62, 10)
    model.box(SLATE, (17.5, 22.0, 20.0), (24.0, 26.0, 24.5), 0.22, 1.0, 0, "targeting_housing")
    model.cylinder(GRAPHITE, 0, 23.7, 24.18, 24.0, 22.0, 1.55, 16, 0.1, "targeting_guard")
    model.role = 5
    model.cylinder(OPTIC, 0, 24.1, 24.65, 24.0, 22.0, 1.16, 16, 0.08, "targeting_lens")
    model.cylinder(ENERGY, 0, 24.0, 24.48, 22.9, 23.65, 0.42, 12, 0.04, "rangefinder_jewel")
    model.box(DISPLAY, (19.0, 25.95, 21.0), (22.0, 26.18, 23.0), 0.03, 0.3, 1, "targeting_display")
    model.role = 1

    model.box(IVORY, (18.5, 22.6, 24.25), (23.5, 25.6, 24.65), 0.1, 0.55, 0, "sensor_side_shield")
    model.box(ORANGE, (19.0, 25.5, 24.55), (22.0, 25.9, 24.85), 0.04, 0.3, 0, "sensor_identifier")
    for x, y in ((19.2, 23.2), (22.8, 23.2), (19.2, 25.0), (22.8, 25.0)):
        _fastener(model, 2, 24.55, 24.9, x, y, 0.13)


def _build_crown(model):
    model.member("crown", parent=model.base, pads=4, faces=8)
    model.cylinder(GRAPHITE, 1, 18.0, 19.0, 14.0, 19.0, 5.65, 16, 0.12, "rotating_crown_plate")
    model.cylinder(PLATE, 1, 19.0, 19.6, 14.0, 19.0, 5.2, 16, 0.1, "crown_team_ring")
    model.box(GRAPHITE, (13.0, 19.4, 10.0), (25.0, 22.0, 18.0), 0.22, 1.4, 1, "gun_cradle")

    port_cheek = [(19.4, 9.0), (22.0, 10.0), (22.0, 11.2), (19.4, 10.6)]
    starboard_cheek = [(19.4, 19.0), (22.0, 18.0), (22.0, 16.8), (19.4, 17.4)]
    model.extrusion(IVORY, 0, 14.0, 24.0, port_cheek, 0.1, "port_crown_cheek")
    model.extrusion(IVORY, 0, 14.0, 24.0, starboard_cheek, 0.1, "starboard_crown_cheek")

    for i in range(8):
        angle = i * TAU / 8.0
        _fastener(
            model,
            1,
            19.45,
            19.86,
            14.0 + 4.3 * sin(angle),
            19.0 + 4.3 * cos(angle),
            0.16,
        )
    for i in range(4):
        angle = (i + 0.5) * TAU / 4.0
        model.cylinder(
            ENERGY,
            1,
            19.5,
            19.84,
            14.0 + 4.25 * sin(angle),
            19.0 + 4.25 * cos(angle),
            0.24,
            8,
            0.03,
            "crown_energy_jewel",
        )

    _build_gun(model)

    model.member("citadel", parent="crown", pads=3, faces=6)
    tower = [
        (9.2, 13.5),
        (9.8, 12.8),
        (12.8, 12.8),
        (13.8, 14.0),
        (13.8, 16.0),
        (12.8, 17.0),
        (10.0, 17.0),
        (9.2, 16.0),
    ]
    model.extrusion(GRAPHITE, 1, 21.5, 27.5, tower, 0.18, "raised_citadel")
    model.box(IVORY, (16.7, 23.0, 10.0), (17.15, 26.5, 13.0), 0.08, 0.4, 0, "citadel_front_armor")
    model.box(PLATE, (12.55, 22.5, 10.0), (12.9, 26.0, 13.0), 0.08, 0.4, 0, "citadel_rear_armor")
    model.cylinder(STEEL, 1, 27.2, 28.2, 11.5, 15.0, 1.25, 12, 0.08, "periscope_neck")
    for z in (10.5, 11.5, 12.5):
        model.box(ENERGY, (17.05, 23.5, z), (17.28, 24.35, z + 0.35), 0.03, 0, 0, "citadel_light_slot")

    _build_survey_head(model)
    _build_targeting_sensor(model)


def _build_wheel(model, label, center_x, side):
    anchor_z = 2 if side < 0 else 26
    wheel = model.segment(
        label + "_wheel",
        size=(12, 12, 4),
        at=(center_x, 6, anchor_z),
        pivot=(6, 6, 2),
        parent=0,
        rot=(0, 0, 0),
        drive=True,
        pads=2,
        faces=8,
    )
    wheel.cylinder(GRAPHITE, 2, 0.0, 4.0, 6.0, 6.0, 2.75, 16, 0.12, "wheel_hub")
    wheel.cylinder(STEEL, 2, 0.3, 3.7, 6.0, 6.0, 2.15, 12, 0.1, "hub_barrel")
    for i in range(6):
        angle = i * TAU / 6.0
        wheel.tube(
            STEEL,
            (6.0 + 2.2 * cos(angle), 6.0 + 2.2 * sin(angle), 2.0),
            (6.0 + 4.0 * cos(angle), 6.0 + 4.0 * sin(angle), 2.0),
            0.55,
            8,
        )
    wheel.cylinder(ALLOY, 2, 0.0, 0.34, 6.0, 6.0, 1.65, 12, 0.06, "outer_hub_cap")
    wheel.cylinder(ALLOY, 2, 3.66, 4.0, 6.0, 6.0, 1.65, 12, 0.06, "inner_hub_cap")

    rim_name = label + "_rim"
    wheel.member(rim_name, parent=wheel.base, pads=4, faces=6)
    for i in range(12):
        a = i * TAU / 12.0
        b = (i + 1) * TAU / 12.0
        wheel.arc(STEEL, 6.0, 6.0, 0.25, 3.75, 3.05, 5.15, a, b)

    if side < 0:
        rim_trim = (0.12, 0.34)
        armor_depth = (0.0, 0.36)
        bolt_depth = (0.0, 0.18)
    else:
        rim_trim = (3.66, 3.88)
        armor_depth = (3.64, 4.0)
        bolt_depth = (3.82, 4.0)
    for i in range(0, 12, 2):
        wheel.arc(
            ALLOY,
            6.0,
            6.0,
            rim_trim[0],
            rim_trim[1],
            3.4,
            4.85,
            i * TAU / 12.0,
            (i + 1) * TAU / 12.0,
        )

    wheel.member(wheel.base)
    for i in range(6):
        angle = i * TAU / 6.0
        _fastener(
            wheel,
            2,
            bolt_depth[0],
            bolt_depth[1],
            6.0 + 2.12 * cos(angle),
            6.0 + 2.12 * sin(angle),
            0.15,
        )

    for sector in range(3):
        sector_name = f"{label}_tread_{sector + 1}"
        wheel.member(sector_name, parent=rim_name, pads=2, faces=6)
        for j in range(4):
            index = sector * 4 + j
            a = index * TAU / 12.0
            b = (index + 1) * TAU / 12.0
            wheel.arc(RUBBER, 6.0, 6.0, 0.0, 4.0, 4.82, 5.74, a, b)
            wheel.arc(RUBBER, 6.0, 6.0, 0.12, 3.88, 5.56, 6.0, a, b)

        a = sector * TAU / 3.0 + 0.025
        b = (sector + 1) * TAU / 3.0 - 0.025
        wheel.arc(
            PLATE,
            6.0,
            6.0,
            armor_depth[0],
            armor_depth[1],
            4.8,
            5.55,
            a,
            b,
            0.04,
        )
        for j in range(4):
            angle = sector * TAU / 3.0 + (j + 0.5) * TAU / 12.0
            _fastener(
                wheel,
                2,
                bolt_depth[0],
                bolt_depth[1],
                6.0 + 5.15 * cos(angle),
                6.0 + 5.15 * sin(angle),
                0.14,
            )


def build():
    model = Model(
        "Meridian",
        size=(38, 30, 28),
        mm=200,
        core=(17, 12, 12, 4),
        split=18,
        base="chassis",
        release=True,
    )
    model.wheel_radius = 6
    model.fuel = (5, 14, 14)

    _build_chassis(model)
    _build_crown(model)

    for label, center_x, side in (
        ("rear_port", 8, -1),
        ("front_port", 29, -1),
        ("rear_starboard", 8, 1),
        ("front_starboard", 29, 1),
    ):
        _build_wheel(model, label, center_x, side)

    model.member(model.base)
    model.role = 1
    return model.validate()
