from math import atan2, cos, pi, sin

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


_CENTER = 40.0
_TAU = 2.0 * pi


def _radial_point(angle, radius, y, tangent=0.0):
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
    f.add(mat, [a, b] + [[a[i - 1], a[i], b[i], b[i - 1]] for i in range(len(a))], label)


def _radial_prism(f, mat, angle, profile, y0, y1, label):
    _radial_loft(f, mat, angle, profile, profile, y0, y1, label)


def _radial_box(f, mat, angle, r0, r1, y0, y1, half, label):
    profile = [(r0, -half), (r1, -half), (r1, half), (r0, half)]
    _radial_prism(f, mat, angle, profile, y0, y1, label)


def _ring_y(f, mat, y0, y1, inner, outer, count, phase=0.0):
    step = _TAU / count
    for i in range(count):
        a = phase + i * step + 0.006
        b = phase + (i + 1) * step - 0.006
        outline = [
            (_CENTER + r * sin(t), _CENTER + r * cos(t))
            for t, r in ((a, inner), (a, outer), (b, outer), (b, inner))
        ]
        f.extrusion(mat, 1, y0, y1, outline, 0.035, "segmented fusion reactor winding")


def _capacitor(f, x, z, y0, height, radius=1.25):
    f.cylinder(
        GRAPHITE,
        1,
        y0 - 0.2,
        y0 + 0.6,
        z,
        x,
        radius * 1.3,
        sides=12,
        bevel=0.1,
        label="detachable capacitor socket",
    )
    f.cylinder(
        COPPER,
        1,
        y0 + 0.35,
        y0 + height,
        z,
        x,
        radius,
        sides=14,
        bevel=0.13,
        label="fusion capacitor vessel",
    )
    for y in (y0 + 0.85, y0 + height - 0.8):
        f.cylinder(
            IVORY,
            1,
            y,
            y + 0.5,
            z,
            x,
            radius * 1.12,
            sides=12,
            bevel=0.07,
            label="capacitor ceramic locking collar",
        )
    f.cylinder(
        ENERGY,
        1,
        y0 + height - 0.15,
        y0 + height + 0.35,
        z,
        x,
        radius * 0.72,
        sides=12,
        bevel=0.06,
        label="capacitor charge crown",
    )


def _fusion_ring(m, name, y):
    m.member(name, parent="reactor_mast", pads=8, faces=12)
    _ring_y(m, GRAPHITE, y, y + 0.85, 10.0, 15.0, 24)
    _ring_y(m, COPPER, y + 0.65, y + 2.65, 11.35, 13.65, 24)
    _ring_y(m, CORE, y + 2.3, y + 3.0, 10.0, 11.45, 24)
    for i in range(24):
        a = i * _TAU / 24.0 + 0.006
        b = (i + 1) * _TAU / 24.0 - 0.006
        mat = PLATE if i % 6 in (0, 1) else IVORY
        outline = [
            (_CENTER + r * sin(t), _CENTER + r * cos(t))
            for t, r in ((a, 14.0), (a, 15.0), (b, 15.0), (b, 14.0))
        ]
        m.extrusion(mat, 1, y + 0.3, y + 2.8, outline, 0.04, "fusion ring outer armour")
        if i % 3 == 0:
            angle = (a + b) * 0.5
            x = _CENTER + 12.5 * cos(angle)
            z = _CENTER + 12.5 * sin(angle)
            m.cylinder(
                ALLOY,
                1,
                y + 2.9,
                y + 3.12,
                z,
                x,
                0.18,
                sides=6,
                label="fusion ring lock bolt",
            )
    m.box(
        STEEL,
        (39.0, y + 0.25, 27.0),
        (42.0, y + 2.4, 54.0),
        bevel=0.1,
        label="north south fusion ring spoke",
    )
    m.box(
        STEEL,
        (27.0, y + 0.25, 39.0),
        (54.0, y + 2.4, 42.0),
        bevel=0.1,
        label="east west fusion ring spoke",
    )
    m.box(
        ENERGY,
        (39.65, y + 2.35, 28.0),
        (40.35, y + 2.65, 52.0),
        bevel=0.04,
        label="fusion spoke energy bus",
    )
    m.box(
        COPPER,
        (28.0, y + 2.35, 39.65),
        (52.0, y + 2.65, 40.35),
        bevel=0.04,
        label="fusion spoke copper bus",
    )


def _vane_radius(y):
    return 30.0 - (y - 4.0) * 13.0 / 53.0


def _armour_vane(m, name, angle):
    m.member(name, parent=m.base, pads=4, faces=12)
    _radial_loft(
        m,
        GRAPHITE,
        angle,
        [(26.0, -4.0), (34.0, -4.0), (34.0, 4.0), (26.0, 4.0)],
        [(13.0, -4.0), (21.0, -4.0), (21.0, 4.0), (13.0, 4.0)],
        4.0,
        57.0,
        "massive inclined reactor armour",
    )
    _radial_loft(
        m,
        IVORY,
        angle,
        [(30.0, -3.1), (30.4, -3.1), (30.4, 3.1), (30.0, 3.1)],
        [(17.0, -3.1), (17.4, -3.1), (17.4, 3.1), (17.0, 3.1)],
        6.0,
        55.0,
        "ceramic outer vane face",
    )
    for tangent in (-3.65, 3.65):
        _radial_loft(
            m,
            PLATE,
            angle,
            [(30.1, tangent - 0.28), (30.5, tangent - 0.28), (30.5, tangent + 0.28), (30.1, tangent + 0.28)],
            [(17.1, tangent - 0.28), (17.5, tangent - 0.28), (17.5, tangent + 0.28), (17.1, tangent + 0.28)],
            7.0,
            54.0,
            "team coloured vane edge rail",
        )
    for ya, yb in ((18.0, 22.0), (40.0, 44.0)):
        ra = _vane_radius(ya)
        rb = _vane_radius(yb)
        _radial_loft(
            m,
            STEEL,
            angle,
            [(ra - 4.25, -4.3), (ra + 4.45, -4.3), (ra + 4.45, 4.3), (ra - 4.25, 4.3)],
            [(rb - 4.25, -4.3), (rb + 4.45, -4.3), (rb + 4.45, 4.3), (rb - 4.25, 4.3)],
            ya,
            yb,
            "vane structural locking collar",
        )
    for ya, yb in ((9.0, 18.0), (22.0, 40.0), (44.0, 54.0)):
        ra = _vane_radius(ya) + 4.45
        rb = _vane_radius(yb) + 4.45
        _radial_loft(
            m,
            ENERGY,
            angle,
            [(ra, -0.48), (ra + 0.22, -0.48), (ra + 0.22, 0.48), (ra, 0.48)],
            [(rb, -0.48), (rb + 0.22, -0.48), (rb + 0.22, 0.48), (rb, 0.48)],
            ya,
            yb,
            "vane recessed energy channel",
        )
    for y in (10.0, 15.0, 26.0, 33.0, 47.0, 52.0):
        r = _vane_radius(y) + 4.52
        for tangent in (-2.55, 2.55):
            _radial_box(
                m,
                ALLOY,
                angle,
                r,
                r + 0.22,
                y - 0.18,
                y + 0.18,
                0.18,
                "vane captive fastener",
            )
    _radial_box(m, GRAPHITE, angle, 25.5, 35.0, 3.0, 5.0, 5.0, "vane foundation shoe")
    _radial_box(m, ORANGE, angle, 34.6, 35.0, 4.1, 5.1, 2.4, "vane foundation hazard mark")


def _capacitor_bank(m, name, angle):
    m.member(name, parent=m.base, pads=2, faces=10)
    profile = [(25.0, -4.5), (33.0, -4.5), (33.0, 4.5), (25.0, 4.5)]
    _radial_prism(m, GRAPHITE, angle, profile, 3.0, 4.5, "detachable condenser foundation")
    _radial_prism(m, SLATE, angle, [(25.5, -4.0), (32.5, -4.0), (32.5, 4.0), (25.5, 4.0)], 4.3, 4.8, "condenser service deck")
    for tangent in (-2.1, 2.1):
        x, _, z = _radial_point(angle, 29.0, 0.0, tangent)
        _capacitor(m, x, z, 4.6, 6.0, radius=1.3)
    for tangent in (-4.1, 4.1):
        m.tube(
            COPPER,
            _radial_point(angle, 25.5, 5.0, tangent),
            _radial_point(angle, 32.5, 5.0, tangent),
            0.26,
            sides=8,
        )
    _radial_box(m, RUBBER, angle, 32.8, 33.3, 3.5, 4.6, 3.0, "condenser vibration isolator")
    _radial_box(m, ORANGE, angle, 33.25, 33.55, 4.0, 4.8, 1.4, "condenser release marker")


def _mast(m):
    m.member("reactor_mast", parent=m.base, pads=10, faces=16)
    m.role = 3
    m.box(
        GRAPHITE,
        (36.0, 3.0, 36.0),
        (44.0, 10.0, 44.0),
        bevel=0.2,
        cut=0.8,
        label="fusion engine pedestal",
    )
    m.box(
        GRAPHITE,
        (36.0, 10.0, 36.0),
        (44.0, 66.0, 44.0),
        bevel=0.16,
        cut=0.6,
        label="continuous fusion mast",
    )
    for x in (36.0, 43.0):
        for z in (36.0, 43.0):
            m.box(
                CORE,
                (x, 12.0, z),
                (x + 1.0, 65.0, z + 1.0),
                bevel=0.05,
                label="fusion mast induction conductor",
            )
    m.role = 1
    for y in (12.0, 26.0, 32.0, 47.0, 55.0, 62.0):
        m.box(
            COPPER,
            (35.55, y, 35.55),
            (44.45, y + 0.8, 44.45),
            bevel=0.1,
            cut=0.45,
            label="fusion mast pinch coil",
        )
    for sign in (-1.0, 1.0):
        z = 40.0 + sign * 4.2
        m.box(
            ENERGY,
            (39.25, 13.0, z - 0.18),
            (40.75, 64.0, z + 0.18),
            bevel=0.04,
            label="fusion mast plasma flute",
        )
    m.box(
        CORE,
        (39.0, 66.0, 39.0),
        (41.0, 74.0, 41.0),
        bevel=0.1,
        label="exposed fusion apex",
    )
    m.cylinder(
        IVORY,
        1,
        65.8,
        67.0,
        40.0,
        40.0,
        3.6,
        sides=16,
        bevel=0.12,
        label="apex ceramic bezel",
    )
    m.cylinder(
        OPTIC,
        1,
        73.6,
        74.2,
        40.0,
        40.0,
        1.6,
        sides=16,
        bevel=0.08,
        label="fusion apex optic",
    )
    for x, z, axis, sign in ((35.8, 40.0, 0, -1.0), (44.2, 40.0, 0, 1.0), (40.0, 35.8, 2, -1.0), (40.0, 44.2, 2, 1.0)):
        if axis == 0:
            lo = (x - 0.18, 61.0, z - 1.8)
            hi = (x + 0.18, 64.0, z + 1.8)
        else:
            lo = (x - 1.8, 61.0, z - 0.18)
            hi = (x + 1.8, 64.0, z + 0.18)
        m.box(GLASS, lo, hi, bevel=0.06, cut=0.3, axis=axis, label="apex telemetry glass")
        if axis == 0:
            lo = (x + sign * 0.16 - 0.05, 62.0, z - 1.1)
            hi = (x + sign * 0.16 + 0.05, 62.5, z + 1.1)
        else:
            lo = (x - 1.1, 62.0, z + sign * 0.16 - 0.05)
            hi = (x + 1.1, 62.5, z + sign * 0.16 + 0.05)
        m.box(DISPLAY, lo, hi, bevel=0.03, axis=axis, label="apex status strip")


def build():
    m = Model(
        "PowerPlantT3",
        size=(80, 76, 80),
        mm=250,
        core=(38, 5, 38, 4),
        split=0,
        base="foundation",
        release=True,
    )
    m.fuel = None
    m.cylinder(
        GRAPHITE,
        1,
        0.0,
        3.0,
        40.0,
        40.0,
        38.0,
        sides=64,
        bevel=0.32,
        label="circular armoured foundation",
    )
    m.cylinder(
        STEEL,
        1,
        2.8,
        5.0,
        40.0,
        40.0,
        34.0,
        sides=64,
        bevel=0.22,
        label="raised fusion equipment deck",
    )
    m.cylinder(
        SLATE,
        1,
        4.75,
        5.15,
        40.0,
        40.0,
        31.0,
        sides=48,
        bevel=0.08,
        label="recessed foundation service ring",
    )
    for i in range(16):
        angle = i * _TAU / 16.0
        _radial_box(
            m,
            RUBBER,
            angle,
            34.8,
            37.2,
            0.25,
            1.25,
            1.0,
            "foundation vibration isolator",
        )
        _radial_box(
            m,
            ALLOY if i % 2 else IVORY,
            angle,
            35.5,
            37.4,
            2.7,
            3.25,
            0.65,
            "foundation rim marker",
        )

    _mast(m)
    _fusion_ring(m, "lower_horizontal_fusion_reactor", 19.0)
    _fusion_ring(m, "upper_horizontal_fusion_reactor", 38.0)

    directions = ((10, 0), (7, 7), (0, 10), (-7, 7), (-10, 0), (-7, -7), (0, -10), (7, -7))
    for i, (dx, dz) in enumerate(directions):
        _armour_vane(m, f"inclined_armour_{i}", atan2(dz, dx))
    for i in range(4):
        _capacitor_bank(m, f"detachable_capacitor_bank_{i}", pi / 4.0 + i * pi / 2.0 - pi / 8.0)

    for i in range(8):
        angle = i * _TAU / 8.0 + pi / 8.0
        m.member(f"foundation_bus_{i}", parent=m.base, pads=2, faces=6)
        m.tube(
            COPPER,
            _radial_point(angle, 14.0, 5.5, 0.0),
            _radial_point(angle, 29.0, 5.5, 0.0),
            0.34,
            sides=10,
        )
        m.tube(
            ENERGY,
            _radial_point(angle, 15.0, 5.85, 0.0),
            _radial_point(angle, 28.0, 5.85, 0.0),
            0.16,
            sides=8,
        )
        for radius in (17.0, 23.0, 28.0):
            _radial_box(m, GRAPHITE, angle, radius - 0.45, radius + 0.45, 4.8, 6.0, 0.7, "radial bus clamp")

    m.member(m.base)
    m.role = 1
    return m
