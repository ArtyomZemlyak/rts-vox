from math import sqrt

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE

ROOT_SIZE = (20, 25, 20)


def add3(a, b):
    return tuple(x + y for x, y in zip(a, b))


def mix(p, q, t):
    return tuple(a + (b - a) * t for a, b in zip(p, q))


def unit(v):
    length = sqrt(sum(x * x for x in v))
    return tuple(x / length for x in v)


def cross(a, b):
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def girder(f, mat, p, q, width0, width1, depth0, depth1, label="girder"):
    direction = unit(tuple(b - a for a, b in zip(p, q)))
    reference = (0.0, 0.0, 1.0) if abs(direction[2]) < 0.9 else (0.0, 1.0, 0.0)
    u = unit(cross(reference, direction))
    v = unit(cross(direction, u))

    def ring(origin, width, depth):
        chamfer = min(width, depth) * 0.22
        w = width * 0.5
        d = depth * 0.5
        profile = (
            (-w + chamfer, -d),
            (w - chamfer, -d),
            (w, -d + chamfer),
            (w, d - chamfer),
            (w - chamfer, d),
            (-w + chamfer, d),
            (-w, d - chamfer),
            (-w, -d + chamfer),
        )
        return [
            tuple(
                origin[k] + u[k] * a + v[k] * b
                for k in range(3)
            )
            for a, b in profile
        ]

    a = ring(p, width0, depth0)
    b = ring(q, width1, depth1)
    faces = [a, b]
    for i in range(len(a)):
        j = (i + 1) % len(a)
        faces.append([a[i], a[j], b[j]])
        faces.append([a[i], b[j], b[i]])
    f.add(mat, faces, label)


def stud(f, axis, surface, sign, x, y, r=0.14, mat=ALLOY):
    low, high = sorted((surface - sign * 0.024, surface + sign * r * 0.62))
    f.cylinder(mat, axis, low, high, x, y, r, 6, label="locking_bolt")


def joint(f, p, side, radius=1.3):
    x, y, z = p
    f.cylinder(
        GRAPHITE, 2, z - 1.16, z + 1.16, x, y, radius,
        12, bevel=0.12, label="joint_hub",
    )
    a, b = sorted((z + side * 0.85, z + side * 1.38))
    f.cylinder(
        PLATE, 2, a, b, x, y, radius * 0.74,
        12, bevel=0.08, label="bearing_cap",
    )
    surface = z + side * 1.38
    stud(f, 2, surface, side, x, y, 0.23, STEEL)
    for dx, dy in ((-0.48, -0.48), (-0.48, 0.48), (0.48, -0.48), (0.48, 0.48)):
        stud(f, 2, surface, side, x + dx, y + dy, 0.11)


def piston(f, p, q, radius=0.42):
    f.tube(GRAPHITE, p, mix(p, q, 0.6), radius, 8)
    f.tube(ALLOY, mix(p, q, 0.46), q, radius * 0.52, 8)
    f.tube(COPPER, mix(p, q, 0.1), mix(p, q, 0.2), radius * 1.12, 8)
    f.tube(STEEL, mix(p, q, 0.47), mix(p, q, 0.56), radius * 1.08, 8)


def make_leg(m, name, hip, knee, ankle, side, support, phase):
    thigh = m.segment(
        name + "Thigh", ROOT_SIZE, hip, hip,
        parent=0, rot=(0, 0, 0), pads=2, faces=4,
    )
    shin = m.segment(
        name + "Shin", ROOT_SIZE, knee, knee,
        parent=0, rot=(0, 0, 0), carrier=thigh.index, pads=2, faces=4,
    )
    foot = m.segment(
        name + "Foot", ROOT_SIZE, ankle, ankle,
        parent=0, rot=(0, 0, 0), carrier=shin.index, pads=2, faces=4,
    )

    girder(thigh, GRAPHITE, hip, knee, 2.8, 2.15, 2.65, 2.1, "femur")
    girder(
        thigh, SLATE,
        add3(hip, (-0.28, 0.15, side * 0.42)),
        add3(knee, (-0.28, 0.15, side * 0.42)),
        1.15, 0.9, 1.5, 1.15, "secondary_spine",
    )
    girder(
        thigh, PLATE,
        add3(mix(hip, knee, 0.12), (0.0, 0.28, side * 1.03)),
        add3(mix(hip, knee, 0.82), (0.0, 0.28, side * 0.86)),
        1.65, 1.05, 0.58, 0.48, "thigh_armor_blade",
    )
    piston(
        thigh,
        add3(hip, (-0.18, 0.18, side * 0.8)),
        add3(knee, (-0.18, 0.18, side * 0.8)),
        0.43,
    )
    thigh.tube(
        STEEL,
        add3(mix(hip, knee, 0.2), (0.0, 0.0, side * 0.82)),
        add3(mix(hip, knee, 0.8), (0.0, 0.0, -side * 0.82)),
        0.16, 6,
    )
    thigh.tube(
        COPPER,
        add3(mix(hip, knee, 0.25), (0.0, 0.0, -side * 0.78)),
        add3(mix(hip, knee, 0.72), (0.0, 0.0, side * 0.78)),
        0.13, 6,
    )
    joint(thigh, hip, side, 1.4)
    joint(thigh, knee, side, 1.25)

    girder(shin, GRAPHITE, knee, ankle, 2.3, 2.05, 2.3, 2.15, "reverse_shin")
    girder(
        shin, IVORY,
        add3(mix(knee, ankle, 0.1), (0.32, 0.0, side * 0.94)),
        add3(mix(knee, ankle, 0.8), (0.32, 0.0, side * 0.9)),
        1.35, 0.9, 0.54, 0.46, "shin_ive blade",
    )
    girder(
        shin, SLATE,
        add3(knee, (-0.38, 0.1, -side * 0.4)),
        add3(ankle, (-0.38, 0.1, -side * 0.4)),
        0.9, 0.75, 1.2, 1.0, "shin_backbone",
    )
    piston(
        shin,
        add3(knee, (0.42, 0.12, side * 0.72)),
        add3(ankle, (0.42, 0.12, side * 0.72)),
        0.38,
    )
    shin.tube(
        STEEL,
        add3(mix(knee, ankle, 0.18), (0.0, 0.0, -side * 0.75)),
        add3(mix(knee, ankle, 0.8), (0.0, 0.0, side * 0.75)),
        0.15, 6,
    )
    shin.tube(
        ENERGY,
        add3(mix(knee, ankle, 0.16), (-0.42, 0.0, side * 0.88)),
        add3(mix(knee, ankle, 0.84), (-0.42, 0.0, side * 0.88)),
        0.12, 6,
    )
    joint(shin, knee, side, 1.25)
    joint(shin, ankle, side, 1.12)

    ax, ay, az = ankle
    foot_outline = [
        (ax - 1.2, ay - 0.6),
        (ax - 0.5, ay + 0.8),
        (ax + 0.8, ay + 0.6),
        (ax + 3.0, 0.8),
        (ax + 2.5, 0.35),
        (ax - 0.6, 0.35),
    ]
    foot.extrusion(
        GRAPHITE, 2, az - 1.25, az + 1.25, foot_outline,
        bevel=0.14, label="metatarsal_shell",
    )
    foot.box(
        PLATE,
        (ax - 0.6, ay + 0.4, az - 0.9),
        (ax + 1.2, ay + 0.85, az + 0.9),
        bevel=0.12, cut=0.2, axis=0, label="instep_armor",
    )
    foot.box(
        RUBBER,
        (ax - 0.4, 0.15, az - 1.05),
        (ax + 1.9, 0.43, az + 1.05),
        bevel=0.08, cut=0.16, axis=0, label="sole_pad",
    )
    claw_outline = [
        (ax + 0.7, 0.9),
        (ax + 2.0, 1.1),
        (ax + 3.9, 0.45),
        (ax + 3.7, 0.08),
        (ax + 2.0, 0.0),
        (ax + 0.8, 0.25),
    ]
    for offset in (-0.75, 0.0, 0.75):
        foot.extrusion(
            STEEL, 2, az + offset - 0.32, az + offset + 0.32,
            claw_outline, bevel=0.05, label="toe_claw",
        )
    foot.tube(
        COPPER,
        (ax - 0.75, ay - 0.1, az - 1.0),
        (ax - 0.75, ay - 0.1, az + 1.0),
        0.24, 8,
    )
    joint(foot, ankle, side, 1.12)
    stud(foot, 1, ay + 0.85, 1, az - 0.48, ax + 0.15, 0.13)
    stud(foot, 1, ay + 0.85, 1, az + 0.48, ax + 0.15, 0.13)

    m.leg(
        hip, knee, ankle,
        thigh.index, shin.index, foot.index,
        support=support, phase=phase,
    )


def build():
    m = Model(
        "Strider", size=ROOT_SIZE, mm=200,
        core=(9, 11, 9, 3), split=17,
        base="chassis", release=True,
    )
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = (3, 13, 10)
    m.role = 1

    m.box(GRAPHITE, (7, 11, 5), (15, 15, 7), label="port_load_rail")
    m.box(GRAPHITE, (7, 11, 13), (15, 15, 15), label="starboard_load_rail")
    m.box(SLATE, (7, 11, 7), (9, 15, 13), bevel=0.15, label="aft_cradle_bridge")
    m.box(SLATE, (12, 11, 7), (14, 15, 13), bevel=0.15, label="fore_cradle_bridge")

    m.box(GRAPHITE, (8, 10, 8), (13, 11, 13), label="core_bed")
    m.box(GRAPHITE, (8, 11, 8), (9, 15, 13), bevel=0.12, label="core_port_wall")
    m.box(GRAPHITE, (12, 11, 8), (13, 15, 13), bevel=0.12, label="core_starboard_wall")
    m.box(STEEL, (9, 11, 8), (12, 15, 9), bevel=0.12, label="core_fore_wall")
    m.box(STEEL, (9, 11, 12), (12, 15, 13), bevel=0.12, label="core_aft_wall")
    m.box(IVORY, (8, 15, 8), (13, 16, 13), bevel=0.22, cut=0.4, axis=0, label="core_crown")

    m.box(STEEL, (6, 10, 8), (7, 12, 10), label="engine_lower_mount")
    m.box(STEEL, (6, 14, 10), (7, 16, 12), label="engine_upper_mount")
    m.box(GRAPHITE, (6.4, 11, 9), (7, 15, 11), label="engine_mount_bridge")
    m.box(GRAPHITE, (4, 12, 5), (7.4, 15.4, 7), bevel=0.18, label="rear_port_outrigger")
    m.box(GRAPHITE, (4, 12, 13), (7.4, 15.4, 15), bevel=0.18, label="rear_starboard_outrigger")

    for x, y, z, side in (
        (14, 13, 4, -1),
        (14, 14, 16, 1),
        (5, 13, 4, -1),
        (5, 14, 16, 1),
    ):
        low, high = sorted((z - side * 0.6, z - side * 2.0))
        m.cylinder(GRAPHITE, 2, low, high, x, y, 1.58, 12, 0.14, "hip_trunnion")
        a, b = sorted((z + side * 0.5, z + side * 1.25))
        m.cylinder(STEEL, 2, a, b, x, y, 1.12, 12, 0.1, "hip_bearing")

    m.extrusion(
        IVORY, 2, 7.2, 12.8,
        [(12, 14), (15, 14), (17, 15.8), (15.5, 16.55), (12, 16)],
        bevel=0.2, label="jackal_prow",
    )
    m.extrusion(
        PLATE, 0, 6.6, 8.4,
        [(15.35, 7.2), (16.35, 8.1), (16.35, 11.9), (15.35, 12.8)],
        bevel=0.12, label="dorsal_aft_blade",
    )
    m.extrusion(
        PLATE, 0, 12.8, 14.4,
        [(15.35, 7.2), (16.35, 8.1), (16.35, 11.9), (15.35, 12.8)],
        bevel=0.12, label="dorsal_fore_blade",
    )
    m.cylinder(
        GRAPHITE, 1, 16, 17, 10, 10.5, 4.2,
        16, bevel=0.18, label="static_slew_bearing",
    )
    m.cylinder(
        COPPER, 1, 16.72, 17, 10, 10.5, 3.45,
        16, bevel=0.06, label="slew_contact_ring",
    )
    for z in (7.7, 12.3):
        m.tube(ENERGY, (8.2, 15.45, z), (13.6, 15.45, z), 0.16, 8)
    for x, z in ((8.8, 8.8), (8.8, 12.2), (12.2, 8.8), (12.2, 12.2)):
        stud(m, 1, 16, 1, z, x, 0.16)

    m.member("keel", parent=m.base, pads=2, faces=4)
    m.box(
        GRAPHITE, (7, 8.8, 7), (14, 9.8, 14),
        bevel=0.22, cut=0.75, axis=0, label="ventral_keel",
    )
    m.box(STEEL, (8, 9.8, 8), (10, 10, 10), label="keel_mount_a")
    m.box(STEEL, (11, 9.8, 11), (13, 10, 13), label="keel_mount_b")
    m.box(
        PLATE, (8, 8.35, 9), (13, 8.95, 12),
        bevel=0.16, cut=0.5, axis=0, label="keel_team_blade",
    )
    for z in (7.45, 13.55):
        m.tube(COPPER, (7.6, 9.15, z), (13.4, 9.15, z), 0.17, 8)
    for x, z in ((8.5, 9), (8.5, 12), (12.5, 9), (12.5, 12)):
        stud(m, 1, 8.8, -1, z, x, 0.14)

    m.member("powerplant", parent=m.base, pads=2, faces=4)
    m.role = 3
    m.cylinder(GRAPHITE, 0, 2.4, 6, 13, 10, 2.8, 16, 0.2, "turbine_block")
    for x in (2.6, 3.3, 4.0, 4.7, 5.4):
        m.cylinder(SLATE, 0, x, x + 0.3, 13, 10, 3.04, 16, 0.05, "cooling_fin")
    m.box(STEEL, (5.5, 10, 8), (6, 12, 10), label="engine_shoe_a")
    m.box(STEEL, (5.5, 14, 10), (6, 16, 12), label="engine_shoe_b")
    m.cylinder(GRAPHITE, 0, 1.2, 2.6, 13, 10, 1.8, 12, 0.16, "exhaust")
    m.cylinder(COPPER, 0, 1.15, 1.45, 13, 10, 1.92, 12, 0.06, "exhaust_lip")
    for x, z in ((3.4, 8.6), (3.4, 11.4), (4.8, 8.6), (4.8, 11.4)):
        m.cylinder(ENERGY, 1, 15.2, 16.75, z, x, 0.42, 10, 0.08, "capacitor")
        m.cylinder(COPPER, 1, 16.65, 16.9, z, x, 0.48, 10, 0.04, "capacitor_cap")
    for z in (8.9, 11.1):
        m.tube(ENERGY, (4.8, 14.6, z), (6.4, 14.6, z), 0.24, 8)
    for y, z in ((11.5, 8.8), (11.5, 11.2), (14.5, 8.8), (14.5, 11.2)):
        stud(m, 0, 1.15, -1, y, z, 0.13)
    m.role = 1

    cowl_outline = [
        (6.8, 12.0),
        (8.8, 15.6),
        (12.5, 15.1),
        (12.8, 13.4),
        (11.2, 11.0),
        (8.0, 10.8),
    ]
    inset_outline = [
        (7.8, 12.25),
        (9.15, 14.85),
        (11.85, 14.5),
        (12.1, 13.45),
        (10.85, 11.8),
        (8.6, 11.6),
    ]
    slash_outline = [(8.2, 12.1), (9.0, 12.0), (11.7, 14.25), (10.8, 14.45)]
    for name, side in (("port_cowl", -1), ("starboard_cowl", 1)):
        m.member(name, parent=m.base, pads=2, faces=4)
        if side < 0:
            low, high = 2.8, 4.8
            flange_low, flange_high = 4.8, 5.0
            outer = 2.8
        else:
            low, high = 15.2, 17.2
            flange_low, flange_high = 15.0, 15.2
            outer = 17.2
        m.extrusion(PLATE, 2, low, high, cowl_outline, 0.16, "swept_cowl")
        m.box(STEEL, (8, 11, flange_low), (10, 13, flange_high), label="cowl_mount_a")
        m.box(STEEL, (10.5, 12, flange_low), (12.5, 14, flange_high), label="cowl_mount_b")
        inset_low, inset_high = sorted((outer, outer + side * 0.32))
        m.extrusion(GRAPHITE, 2, inset_low, inset_high, inset_outline, 0.08, "cowl_recess")
        slash_low, slash_high = sorted((outer + side * 0.3, outer + side * 0.42))
        m.extrusion(IVORY, 2, slash_low, slash_high, slash_outline, 0.025, "ivory_slash")
        for y in (12.1, 12.65, 13.2):
            m.tube(
                SLATE,
                (10.15, y, outer + side * 0.34),
                (11.5, y + 0.35, outer + side * 0.34),
                0.11, 6,
            )
        for x, y in ((8.0, 12.4), (8.9, 14.8), (11.9, 14.2), (12.1, 12.7), (9.1, 11.55), (10.5, 12.0)):
            stud(m, 2, outer + side * 0.32, side, x, y, 0.12)
        m.box(
            ORANGE,
            (7.35, 12.8, min(outer + side * 0.32, outer + side * 0.48)),
            (7.85, 13.65, max(outer + side * 0.32, outer + side * 0.48)),
            bevel=0.04, label="service_latch",
        )

    m.member("crown", parent=m.base, pads=1, faces=12)
    m.cylinder(PLATE, 1, 17, 18, 10, 10.5, 4.7, 16, 0.2, "rotating_crown")
    crown_outline = [
        (6.5, 18.0),
        (11.8, 18.0),
        (13.0, 19.4),
        (11.5, 21.5),
        (8.0, 21.5),
        (6.5, 20.0),
    ]
    m.extrusion(GRAPHITE, 2, 6.5, 13.5, crown_outline, 0.25, "receiver_hull")
    side_outline = [(6.7, 18.2), (9.2, 18.2), (10.7, 19.5), (9.4, 21.1), (7.4, 20.7)]
    m.extrusion(PLATE, 2, 6.08, 6.56, side_outline, 0.1, "port_turret_blade")
    m.extrusion(PLATE, 2, 13.44, 13.92, side_outline, 0.1, "starboard_turret_blade")
    m.box(IVORY, (7.4, 21.25, 8), (11.3, 22, 12), 0.18, 0.5, 0, "crown_dorsal_plate")

    m.role = 4
    m.box(GRAPHITE, (11, 19, 6), (14, 22, 13), bevel=0.2, label="paired_receiver")
    m.box(STEEL, (14, 20, 6), (20, 22, 8), label="port_machine_gun")
    m.barrel((14, 20, 6), (20, 22, 8), axis=0)
    m.box(STEEL, (14, 20, 11), (20, 22, 13), label="starboard_machine_gun")
    m.barrel((14, 20, 11), (20, 22, 13), axis=0)
    for z0, z1 in ((6, 8), (11, 13)):
        m.box(GRAPHITE, (18.2, 22, z0 - 0.65), (20, 22.7, z1 + 0.65), bevel=0.1, label="muzzle_top")
        m.box(GRAPHITE, (18.2, 19.3, z0 - 0.65), (20, 20, z1 + 0.65), bevel=0.1, label="muzzle_bottom")
        m.box(SLATE, (18.2, 20, z0 - 0.65), (20, 22, z0), bevel=0.08, label="muzzle_side")
        m.box(SLATE, (18.2, 20, z1), (20, 22, z1 + 0.65), bevel=0.08, label="muzzle_side")
        m.box(ORANGE, (15.0, 22, z0 + 0.25), (16.4, 22.28, z1 - 0.25), bevel=0.05, label="weapon_index")
    for z in (5.65, 13.35):
        m.cylinder(ENERGY, 0, 9.0, 18.5, 20.6, z, 0.38, 10, 0.04, "luminous_feed")
        for x in (10.0, 12.7, 16.1):
            m.cylinder(COPPER, 0, x, x + 0.34, 20.6, z, 0.52, 10, 0.04, "feed_coupler")
    m.role = 1

    for x, y, z, side in (
        (7.4, 19.0, 6.08, -1),
        (9.0, 20.4, 6.08, -1),
        (7.4, 19.0, 13.92, 1),
        (9.0, 20.4, 13.92, 1),
    ):
        stud(m, 2, z, side, x, y, 0.14)
    for x in (7.8, 9.0, 10.2):
        m.box(SLATE, (x, 21.92, 8.6), (x + 0.38, 22.18, 11.4), bevel=0.05, label="dorsal_vent")

    m.member("optic_yoke", parent="crown", pads=2, faces=4)
    m.box(STEEL, (12, 22, 7), (14, 22.5, 9), label="optic_mount_a")
    m.box(STEEL, (12, 22, 11), (14, 22.5, 13), label="optic_mount_b")
    m.box(GRAPHITE, (12, 22.4, 7), (15, 23.2, 13), bevel=0.18, cut=0.4, axis=2, label="optic_crossbar")
    m.role = 5
    m.box(GRAPHITE, (14, 22.4, 8.5), (17, 24, 11.5), bevel=0.24, cut=0.35, axis=0, label="targeting_head")
    m.box(GLASS, (16.85, 22.75, 9), (17.25, 23.7, 11), bevel=0.1, label="targeting_lens")
    m.box(OPTIC, (17.2, 23.0, 9.35), (17.38, 23.45, 10.65), bevel=0.06, label="optic_jewel")
    m.box(DISPLAY, (14.4, 23.92, 9.2), (16.4, 24.08, 10.8), bevel=0.04, label="sensor_status")
    for z in (8.25, 11.75):
        m.cylinder(OPTIC, 2, z - 0.16, z + 0.16, 15.1, 23.15, 0.34, 10, 0.04, "rangefinder")
    m.role = 1
    stud(m, 1, 24.08, 1, 9.0, 14.4, 0.11)
    stud(m, 1, 24.08, 1, 11.0, 14.4, 0.11)

    leg_specs = (
        ("ForePort", (14, 13, 4), (17, 8, 2), (15, 2, 2), -1, 3, 0),
        ("ForeStarboard", (14, 14, 16), (18, 9, 18), (16, 3, 18), 1, 1, 12),
        ("RearPort", (5, 13, 4), (2, 8, 2), (5, 2, 2), -1, 2, 0),
        ("RearStarboard", (5, 14, 16), (3, 7, 18), (6, 2, 18), 1, 0, 12),
    )
    for spec in leg_specs:
        make_leg(m, *spec)

    return m
