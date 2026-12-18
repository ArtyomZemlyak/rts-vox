from math import cos, pi, sin

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE


_CENTER = 24.0
_RING_INNER = 6.2
_RING_OUTER = 10.2
_RING_SIDES = 16
_VANE_NODES = (
    (3.0, 18.0, 1.0),
    (5.0, 18.0, 1.0),
    (12.0, 17.0, 1.05),
    (25.0, 14.8, 0.82),
    (34.0, 15.8, 0.65),
    (43.5, 17.0, 0.42),
    (46.5, 16.2, 0.16),
)


def _radial_point(angle, radius, y, tangent):
    c = cos(angle)
    s = sin(angle)
    return (
        _CENTER + radius * c - tangent * s,
        y,
        _CENTER + radius * s + tangent * c,
    )


def _radial_loft(f, mat, angle, lower, upper, y0, y1, label):
    a = [_radial_point(angle, r, y0, t) for r, t in lower]
    b = [_radial_point(angle, r, y1, t) for r, t in upper]
    faces = [a, b]
    for i in range(len(a)):
        faces.append([a[i - 1], a[i], b[i], b[i - 1]])
    f.add(mat, faces, label)


def _radial_prism(f, mat, angle, profile, y0, y1, label):
    _radial_loft(f, mat, angle, profile, profile, y0, y1, label)


def _radial_box(f, mat, angle, r0, r1, y0, y1, half, label):
    profile = [(r0, -half), (r1, -half), (r1, half), (r0, half)]
    _radial_prism(f, mat, angle, profile, y0, y1, label)


def _vane_section(f, mat, angle, y0, y1, r0, r1, s0, s1, label):
    section = [(-2.0, -2.4), (2.0, -2.4), (2.0, 2.4), (-2.0, 2.4)]
    lower = [(r0 + dr * s0, dt * s0) for dr, dt in section]
    upper = [(r1 + dr * s1, dt * s1) for dr, dt in section]
    _radial_loft(f, mat, angle, lower, upper, y0, y1, label)


def _vane_at(y):
    for (ya, ra, sa), (yb, rb, sb) in zip(_VANE_NODES, _VANE_NODES[1:]):
        if ya <= y <= yb:
            t = (y - ya) / (yb - ya)
            return ra + (rb - ra) * t, sa + (sb - sa) * t
    return _VANE_NODES[-1][1:]


def _ring_wedge(f, mat, y0, y1, index, label):
    a = (index - 0.5) * 2.0 * pi / _RING_SIDES
    b = (index + 0.5) * 2.0 * pi / _RING_SIDES
    outline = [
        (_CENTER + r * sin(t), _CENTER + r * cos(t))
        for t, r in ((a, _RING_INNER), (a, _RING_OUTER), (b, _RING_OUTER), (b, _RING_INNER))
    ]
    f.extrusion(mat, 1, y0, y1, outline, 0.06, label)


def _access_ramp(m, name, outer, inner):
    m.member(name, parent=m.base, pads=2, faces=8)
    z0, z1 = 20.5, 27.5
    outline = [
        (outer, 2.4),
        (inner, 10.2),
        (inner, 15.2),
        (outer, 7.4),
    ]
    m.extrusion(GRAPHITE, 2, z0, z1, outline, 0.16, "ramp_structure")

    def top(x):
        t = (x - outer) / (inner - outer)
        return 7.4 + 7.8 * t

    for i in range(7):
        t0 = 0.07 + i * 0.125
        t1 = t0 + 0.055
        xa = outer + (inner - outer) * t0
        xb = outer + (inner - outer) * t1
        ya, yb = top(xa), top(xb)
        stripe = [(xa, ya), (xb, yb), (xb, yb + 0.18), (xa, ya + 0.18)]
        m.extrusion(
            IVORY if i % 2 == 0 else ORANGE,
            2,
            z0 + 0.55,
            z1 - 0.55,
            stripe,
            0.025,
            "ramp_warning_stripe",
        )

    for za, zb in ((20.25, 20.68), (27.32, 27.75)):
        rail = [
            (outer, 7.52),
            (inner, 15.32),
            (inner, 15.95),
            (outer, 8.15),
        ]
        m.extrusion(PLATE, 2, za, zb, rail, 0.08, "ramp_edge_rail")

    for t in (0.18, 0.42, 0.66, 0.86):
        x = outer + (inner - outer) * t
        y = top(x)
        m.box(
            STEEL,
            (x - 0.16, y + 0.16, z0 + 0.7),
            (x + 0.16, y + 0.34, z1 - 0.7),
            label="ramp traction bar",
        )


def _ejection_panel(m, name, side):
    m.member(name, parent=m.base, pads=1, faces=12)
    if side < 0:
        panel = (17.6, 18.0)
        inset = (17.38, 17.6)
        stripe = (17.2, 17.38)
        bolts = (17.04, 17.2)
    else:
        panel = (30.0, 30.4)
        inset = (30.4, 30.62)
        stripe = (30.62, 30.8)
        bolts = (30.8, 30.96)

    m.box(
        IVORY,
        (20.5, 6.0, panel[0]),
        (27.5, 12.0, panel[1]),
        bevel=0.1,
        cut=0.7,
        axis=2,
        label="ejection_armour",
    )
    m.box(
        GRAPHITE,
        (21.3, 7.0, inset[0]),
        (26.7, 11.2, inset[1]),
        bevel=0.06,
        cut=0.45,
        axis=2,
        label="ejection_recess",
    )
    for x0, x1 in ((22.0, 22.5), (25.5, 26.0)):
        m.box(
            ORANGE,
            (x0, 7.6, stripe[0]),
            (x1, 10.6, stripe[1]),
            bevel=0.035,
            axis=2,
            label="ejection_release_mark",
        )
    for x, y in ((21.6, 7.4), (26.4, 7.4), (21.6, 10.8), (26.4, 10.8)):
        m.cylinder(ALLOY, 2, bolts[0], bolts[1], x, y, 0.18, 6, label="ejection_lock")


def _pipe_bank(m, name, rear=False):
    m.member(name, parent=m.base, pads=1, faces=12)
    xs = (33.0, 35.0, 37.0, 39.0) if rear else (9.0, 11.0, 13.0, 15.0)
    z = 30.5 if rear else 17.5
    target_x = 30.0 if rear else 18.0
    target_z = 29.0 if rear else 19.0
    m.box(
        GRAPHITE,
        (min(xs) - 1.0, 2.4, z - 1.0),
        (max(xs) + 1.0, 4.0, z + 1.0),
        bevel=0.15,
        cut=0.5,
        label="pipe_manifold",
    )
    m.box(
        PLATE,
        (min(xs) - 0.6, 4.0, z - 0.6),
        (max(xs) + 0.6, 4.3, z + 0.6),
        bevel=0.06,
        label="manifold_identification",
    )
    for x in xs:
        m.tube(COPPER, (x, 3.5, z), (x, 13.5, z), 0.42, 8)
        m.tube(COPPER, (x, 13.5, z), (target_x, 14.5, target_z), 0.42, 8)
        m.cylinder(COPPER, 1, 13.1, 14.1, z, x, 0.6, 8, label="pipe_elbow")
        for y0 in (6.0, 10.0):
            m.cylinder(STEEL, 1, y0, y0 + 0.7, z, x, 0.58, 8, label="pipe_collar")


def _outrigger_condenser(m, name, rear=False):
    m.member(name, parent=m.base, pads=2, faces=8)

    def bounds(a, b):
        return (48.0 - b, 48.0 - a) if rear else (a, b)

    def turn(v):
        return 48.0 - v if rear else v

    xa, xb = bounds(1.5, 9.0)
    za, zb = bounds(13.0, 19.0)
    m.box(
        GRAPHITE,
        (xa, 0.0, za),
        (xb, 1.0, zb),
        bevel=0.12,
        cut=0.55,
        label="condenser_foundation_sled",
    )
    for z0, z1 in ((13.2, 14.2), (17.8, 18.8)):
        xa, xb = bounds(5.2, 8.6)
        za, zb = bounds(z0, z1)
        m.box(
            STEEL,
            (xa, 1.0, za),
            (xb, 2.8, zb),
            label="condenser_mounting_saddle",
        )

    xa, xb = bounds(2.1, 8.5)
    za, zb = bounds(14.0, 18.0)
    m.box(
        PLATE,
        (xa, 1.0, za),
        (xb, 3.0, zb),
        bevel=0.12,
        cut=0.55,
        label="condenser_pump_case",
    )
    xa, xb = bounds(2.5, 8.1)
    za, zb = bounds(14.2, 17.8)
    m.box(
        GRAPHITE,
        (xa, 3.0, za),
        (xb, 4.0, zb),
        label="condenser_fin_bed",
    )

    fin = [
        (2.8, 4.0),
        (7.8, 4.0),
        (7.8, 5.35),
        (7.2, 5.8),
        (2.8, 5.8),
    ]
    for i, z0 in enumerate((14.15, 15.15, 16.15, 17.15)):
        za, zb = bounds(z0, z0 + 0.28)
        m.extrusion(
            IVORY if i % 2 == 0 else ALLOY,
            2,
            za,
            zb,
            [(turn(x), y) for x, y in fin],
            0.0,
            "condenser_cooling_fin",
        )

    for x0, x1 in ((1.8, 2.5), (8.1, 8.7)):
        xa, xb = bounds(x0, x1)
        za, zb = bounds(14.0, 18.0)
        m.box(
            GRAPHITE,
            (xa, 2.8, za),
            (xb, 5.0, zb),
            label="condenser_end_cheek",
        )

    for x in (3.3, 7.3):
        m.tube(
            COPPER,
            (turn(x), 4.18, turn(14.0)),
            (turn(x), 4.18, turn(18.0)),
            0.34,
            8,
        )

    xa, xb = bounds(1.64, 1.8)
    za, zb = bounds(14.4, 17.6)
    m.box(
        ORANGE,
        (xa, 3.2, za),
        (xb, 4.0, zb),
        label="condenser_hazard_band",
    )
    xa, xb = bounds(1.62, 1.8)
    m.box(
        SLATE,
        (xa, 4.2, za),
        (xb, 4.9, zb),
        label="condenser_service_plate",
    )
    for y in (3.6, 4.55):
        for z in (14.8, 17.2):
            xa, xb = bounds(1.46, 1.68)
            m.cylinder(
                ALLOY,
                0,
                xa,
                xb,
                y,
                turn(z),
                0.14,
                6,
                label="condenser_captive_bolt",
            )

    xa, xb = bounds(8.4, 9.6)
    za, zb = bounds(16.8, 17.8)
    m.box(
        COPPER,
        (xa, 2.4, za),
        (xb, 3.6, zb),
        label="condenser_return_coupling",
    )
    za, zb = bounds(18.0, 19.0)
    m.cylinder(
        COPPER,
        2,
        za,
        zb,
        turn(5.3),
        2.0,
        0.82,
        10,
        label="condenser_pump_port",
    )
    za, zb = bounds(17.8, 18.18)
    m.cylinder(
        STEEL,
        2,
        za,
        zb,
        turn(5.3),
        2.0,
        1.02,
        10,
        label="condenser_pump_flange",
    )

    xa, xb = bounds(2.2, 4.4)
    za, zb = bounds(12.82, 13.0)
    m.box(
        ORANGE,
        (xa, 0.3, za),
        (xb, 0.72, zb),
        label="condenser_sled_warning",
    )
    pipe_bank = "pipe_bank_rear" if rear else "pipe_bank_front"
    m.link(pipe_bank, name, pads=1, faces=4)


def _radiator(m, name, mirror=False):
    m.member(name, parent=m.base, pads=1, faces=10)

    def bounds(a, b):
        return (48.0 - b, 48.0 - a) if mirror else (a, b)

    za, zb = bounds(5.0, 9.0)
    m.box(
        GRAPHITE,
        (29.0, 2.4, za),
        (35.0, 4.0, zb),
        bevel=0.12,
        cut=0.4,
        label="radiator_foot",
    )
    za, zb = bounds(2.5, 9.0)
    m.box(
        GRAPHITE,
        (28.0, 4.0, za),
        (40.0, 5.5, zb),
        bevel=0.18,
        cut=0.8,
        label="radiator_manifold",
    )
    fin = [(29.0, 5.5), (39.0, 5.5), (39.0, 14.2), (36.8, 17.0), (29.0, 17.0)]
    for i in range(8):
        za, zb = bounds(2.8 + i * 0.75, 2.8 + i * 0.75 + 0.24)
        m.extrusion(
            IVORY if i % 2 == 0 else ALLOY,
            2,
            za,
            zb,
            fin,
            0.055,
            "heat_exchanger_fin",
        )
    za, zb = bounds(2.7, 8.8)
    m.tube(COPPER, (38.2, 15.0, za), (38.2, 15.0, zb), 0.48, 8)
    valve_z = 42.25 if mirror else 5.75
    m.cylinder(ORANGE, 0, 40.0, 41.0, 4.9, valve_z, 0.85, 10, label="radiator_valve")


def _power_pylon(m, name, z):
    m.member(name, parent=m.base, pads=1, faces=10)
    m.box(
        GRAPHITE,
        (21.0, 2.4, z - 3.0),
        (27.0, 4.0, z + 3.0),
        bevel=0.18,
        cut=0.8,
        label="pylon_foot",
    )
    m.cylinder(GRAPHITE, 1, 4.0, 5.5, z, 24.0, 2.1, 10, 0.1, "pylon_socket")
    m.cylinder(ENERGY, 1, 4.0, 18.0, z, 24.0, 1.45, 12, 0.1, "capacitor_jewel")
    for y0 in (7.0, 11.0, 15.0):
        m.cylinder(COPPER, 1, y0, y0 + 1.0, z, 24.0, 1.9, 12, 0.08, "capacitor_collar")
    m.cylinder(ALLOY, 1, 18.0, 19.2, z, 24.0, 1.9, 10, 0.1, "pylon_crown")
    for x0, x1 in ((22.0, 22.35), (25.65, 26.0)):
        m.box(
            STEEL,
            (x0, 5.0, z - 0.3),
            (x1, 18.0, z + 0.3),
            bevel=0.06,
            label="capacitor_cage",
        )
    m.role = 5
    m.box(
        GLASS,
        (23.0, 19.2, z - 0.7),
        (25.0, 20.0, z + 0.7),
        bevel=0.1,
        cut=0.2,
        label="pylon_monitor",
    )
    m.box(
        DISPLAY,
        (23.3, 20.0, z - 0.45),
        (24.7, 20.25, z + 0.45),
        bevel=0.04,
        label="pylon_status",
    )
    m.role = 1


def _harmonic_vane(m, name, angle):
    m.member(name, parent=m.base, pads=1, faces=12)
    materials = (GRAPHITE, PLATE, IVORY, PLATE, GRAPHITE, PLATE)
    for i, mat in enumerate(materials):
        ya, ra, sa = _VANE_NODES[i]
        yb, rb, sb = _VANE_NODES[i + 1]
        _vane_section(m, mat, angle, ya, yb, ra, rb, sa, sb, "harmonic_vane")

    outer_apothem = _RING_OUTER * cos(pi / _RING_SIDES)
    _radial_box(m, GRAPHITE, angle, outer_apothem, 14.2, 26.0, 28.0, 1.8, "restraint_claw")
    _radial_box(m, PLATE, angle, outer_apothem + 0.35, 13.8, 28.0, 28.45, 1.4, "claw_armour")

    m.tube(
        STEEL,
        _radial_point(angle, 17.85, 6.0, -3.0),
        _radial_point(angle, 17.85, 6.0, 3.0),
        1.15,
        12,
    )
    for side in (-1.0, 1.0):
        m.tube(
            ALLOY,
            _radial_point(angle, 17.85, 6.0, side * 3.0),
            _radial_point(angle, 17.85, 6.0, side * 3.45),
            1.3,
            12,
        )
        m.tube(
            COPPER,
            _radial_point(angle, 17.85, 6.0, side * 3.45),
            _radial_point(angle, 17.85, 6.0, side * 3.7),
            0.65,
            8,
        )

    for y in (16.0, 30.0, 39.0):
        r, s = _vane_at(y)
        half = 2.4 * s + 0.3
        m.tube(
            COPPER,
            _radial_point(angle, r + 2.0 * s, y, -half),
            _radial_point(angle, r + 2.0 * s, y, half),
            0.28,
            8,
        )

    for i in (2, 3, 4):
        ya, ra, sa = _VANE_NODES[i]
        yb, rb, sb = _VANE_NODES[i + 1]
        m.tube(
            ENERGY,
            _radial_point(angle, ra, ya, -2.4 * sa),
            _radial_point(angle, rb, yb, -2.4 * sb),
            0.24,
            6,
        )


def _generator(m):
    m.member("generator", parent=m.base, pads=1, faces=16)
    m.role = 3
    m.cylinder(GRAPHITE, 1, 15.0, 24.0, 24.0, 24.0, 3.0, 8, 0.12, "generator_pedestal")
    m.cylinder(ENERGY, 1, 24.0, 32.0, 24.0, 24.0, 2.2, 12, 0.1, "plasma_column")
    m.cylinder(OPTIC, 1, 32.0, 33.0, 24.0, 24.0, 1.65, 12, 0.08, "plasma_lens")
    m.cylinder(ENERGY, 1, 33.0, 35.5, 24.0, 24.0, 0.9, 8, 0.08, "ion_spire")

    inner_apothem = _RING_INNER * cos(pi / _RING_SIDES)
    half = _RING_INNER * sin(pi / _RING_SIDES)
    m.box(
        STEEL,
        (26.0, 24.0, 24.0 - half),
        (24.0 + inner_apothem, 27.5, 24.0 + half),
        bevel=0.06,
        label="generator_spoke",
    )
    m.box(
        STEEL,
        (24.0 - inner_apothem, 24.0, 24.0 - half),
        (22.0, 27.5, 24.0 + half),
        bevel=0.06,
        label="generator_spoke",
    )
    m.box(
        STEEL,
        (24.0 - half, 24.0, 26.0),
        (24.0 + half, 27.5, 24.0 + inner_apothem),
        bevel=0.06,
        label="generator_spoke",
    )
    m.box(
        STEEL,
        (24.0 - half, 24.0, 24.0 - inner_apothem),
        (24.0 + half, 27.5, 22.0),
        bevel=0.06,
        label="generator_spoke",
    )

    for i in range(_RING_SIDES):
        _ring_wedge(m, GRAPHITE, 24.0, 28.0, i, "stellarator_magnetic_bed")
        if i % 2 == 0:
            _ring_wedge(m, PLATE, 28.0, 29.0, i, "stellarator_upper_armour")
        else:
            _ring_wedge(m, COPPER, 23.0, 24.0, i, "stellarator_lower_winding")

    for phase, mat in ((0.0, COPPER), (2.0 * pi / 3.0, ENERGY), (4.0 * pi / 3.0, ALLOY)):
        path = []
        for i in range(33):
            theta = i * 2.0 * pi / 32.0
            phi = 2.0 * theta + phase
            radius = 8.2 + 2.2 * cos(phi)
            path.append(
                (
                    24.0 + radius * cos(theta),
                    26.0 + 2.2 * sin(phi),
                    24.0 + radius * sin(theta),
                )
            )
        for p, q in zip(path, path[1:]):
            m.tube(mat, p, q, 0.5, 6)
    m.role = 1


def build():
    m = Model(
        "PowerPlantT3",
        size=(48, 47, 48),
        mm=400,
        core=(20, 5, 20, 8),
        split=0,
        base="foundation",
        release=True,
    )
    m.fuel = None

    deck = [
        (12.0, 5.0),
        (36.0, 5.0),
        (43.0, 12.0),
        (43.0, 36.0),
        (36.0, 43.0),
        (12.0, 43.0),
        (5.0, 36.0),
        (5.0, 12.0),
    ]
    m.extrusion(
        GRAPHITE,
        1,
        0.0,
        2.4,
        [(z, x) for x, z in deck],
        0.35,
        "octagonal_foundation",
    )
    m.box(
        GRAPHITE,
        (18.0, 2.4, 18.0),
        (30.0, 5.0, 30.0),
        bevel=0.25,
        cut=2.0,
        label="core_pedestal",
    )
    m.box(GRAPHITE, (18.0, 5.0, 18.0), (20.0, 13.0, 30.0), bevel=0.12, label="core_wall")
    m.box(GRAPHITE, (28.0, 5.0, 18.0), (30.0, 13.0, 30.0), bevel=0.12, label="core_wall")
    m.box(GRAPHITE, (20.0, 5.0, 18.0), (28.0, 13.0, 20.0), bevel=0.12, label="core_wall")
    m.box(GRAPHITE, (20.0, 5.0, 28.0), (28.0, 13.0, 30.0), bevel=0.12, label="core_wall")
    m.box(
        IVORY,
        (18.0, 13.0, 18.0),
        (30.0, 15.0, 30.0),
        bevel=0.2,
        cut=2.0,
        label="core_pressure_cap",
    )

    vane_specs = (
        ("vane_southeast", pi / 4.0),
        ("vane_southwest", 3.0 * pi / 4.0),
        ("vane_northwest", 5.0 * pi / 4.0),
        ("vane_northeast", 7.0 * pi / 4.0),
    )
    petal = [
        (11.0, -2.4),
        (18.0, -3.8),
        (22.0, -2.8),
        (22.0, 2.8),
        (18.0, 3.8),
        (11.0, 2.4),
    ]
    for _, angle in vane_specs:
        _radial_prism(m, PLATE, angle, petal, 2.4, 3.0, "foundation_team_petal")

    for x, z in (
        (18.8, 22.0),
        (18.8, 26.0),
        (29.2, 22.0),
        (29.2, 26.0),
        (22.0, 18.8),
        (26.0, 18.8),
        (22.0, 29.2),
        (26.0, 29.2),
    ):
        m.cylinder(ALLOY, 1, 15.0, 15.24, z, x, 0.2, 6, label="pressure_cap_bolt")

    _access_ramp(m, "access_front", 5.0, 18.0)
    _access_ramp(m, "access_rear", 43.0, 30.0)
    _ejection_panel(m, "ejection_left", -1)
    _ejection_panel(m, "ejection_right", 1)
    _pipe_bank(m, "pipe_bank_front")
    _pipe_bank(m, "pipe_bank_rear", True)
    _outrigger_condenser(m, "condenser_front")
    _outrigger_condenser(m, "condenser_rear", True)
    _radiator(m, "radiator_left")
    _radiator(m, "radiator_right", True)
    _power_pylon(m, "power_pylon_left", 6.5)
    _power_pylon(m, "power_pylon_right", 41.5)

    for name, angle in vane_specs:
        _harmonic_vane(m, name, angle)

    _generator(m)
    for name, _ in vane_specs:
        m.link("generator", name, pads=1, faces=4)

    return m
