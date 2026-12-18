from math import cos, pi, sin

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE

TAU = 2.0 * pi


def _xy(f, mat, z0, z1, outline, bevel=0, label="panel"):
    f.extrusion(mat, 2, z0, z1, outline, bevel, label)


def _xz(f, mat, y0, y1, outline, bevel=0, label="panel"):
    f.extrusion(mat, 1, y0, y1, outline, bevel, label)


def _yz(f, mat, x0, x1, outline, bevel=0, label="panel"):
    f.extrusion(mat, 0, x0, x1, outline, bevel, label)


def _zbox(f, mat, lo, hi, side, width, **kwargs):
    if side < 0:
        z0, z1 = lo[2], hi[2]
    else:
        z0, z1 = width - hi[2], width - lo[2]
    f.box(mat, (lo[0], lo[1], z0), (hi[0], hi[1], z1), **kwargs)


def _xy_z(f, mat, z0, z1, outline, side, width, bevel=0, label="panel"):
    if side > 0:
        z0, z1 = width - z1, width - z0
    _xy(f, mat, z0, z1, outline, bevel, label)


def _yz_z(f, mat, x0, x1, outline, side, width, bevel=0, label="panel"):
    if side > 0:
        outline = [(y, width - z) for y, z in outline]
    _yz(f, mat, x0, x1, outline, bevel, label)


def _ring(f, cx, cz, y0, y1):
    for i in range(12):
        a = TAU * i / 12
        b = TAU * (i + 1) / 12
        outline = [
            (cz + 9.5 * sin(a), cx + 11.0 * cos(a)),
            (cz + 17.0 * sin(a), cx + 19.5 * cos(a)),
            (cz + 17.0 * sin(b), cx + 19.5 * cos(b)),
            (cz + 9.5 * sin(b), cx + 11.0 * cos(b)),
        ]
        _xz(
            f,
            PLATE if i % 3 == 0 else GRAPHITE,
            y0,
            y1,
            outline,
            0.05,
            "faceted bearing wedge",
        )


def _fan_z(f, x, y, face, sign):
    z0, z1 = sorted((face, face - sign * 0.9))
    f.cylinder(GRAPHITE, 2, z0, z1, x, y, 2.55, 16, 0.05, "fan stator")
    b0, b1 = sorted((face, face + sign * 0.16))
    for i in range(6):
        a = TAU * i / 6
        u = (cos(a), sin(a))
        v = (-sin(a), cos(a))
        outline = [
            (x + r * u[0] + w * v[0], y + r * u[1] + w * v[1])
            for r, w in ((0.72, -0.22), (2.18, -0.32), (2.18, 0.32), (0.72, 0.22))
        ]
        _xy(f, ALLOY, b0, b1, outline, 0, "swept fan blade")
    h0, h1 = sorted((face - sign * 0.12, face + sign * 0.42))
    f.cylinder(ENERGY, 2, h0, h1, x, y, 0.62, 10, 0.04, "luminous fan hub")
    for dx, dy in ((-1.5, -1.5), (-1.5, 1.5), (1.5, -1.5), (1.5, 1.5)):
        f.bolt(2, face, sign, x + dx, y + dy, 0.13, COPPER)


def _t2_anchor(m, name, fore, side):
    m.member(name, parent=m.base, pads=2, faces=6)
    if fore:
        pad0, pad1 = 36.0, 44.0
        arm0, arm1 = 30.0, 39.0
    else:
        pad0, pad1 = 0.0, 8.0
        arm0, arm1 = 6.0, 15.0
    _zbox(m, RUBBER, (pad0, 0, 0), (pad1, 0.65, 7), side, 27, bevel=0.16, cut=0.8, label="ground pad")
    _zbox(m, GRAPHITE, (pad0 + 0.35, 0.65, 0.35), (pad1 - 0.35, 1.1, 6.65), side, 27, bevel=0.12, cut=0.6, label="pad carrier")
    _zbox(m, STEEL, (arm0, 1.0, 5.0), (arm1, 3.2, 9.0), side, 27, bevel=0.22, cut=0.5, axis=2, label="outrigger spar")
    _yz_z(
        m,
        IVORY,
        pad0 + 0.8,
        pad1 - 0.8,
        [(0.55, 0.5), (2.8, 1.8), (3.5, 6.5), (1.0, 6.0)],
        side,
        27,
        0.12,
        "anchor fluke",
    )
    _yz_z(
        m,
        PLATE,
        pad0 + 1.5,
        pad1 - 1.5,
        [(1.0, 1.2), (2.45, 2.2), (3.0, 5.8), (1.35, 5.4)],
        side,
        27,
        0.06,
        "fluke enamel",
    )
    hinge_z = 6.8 if side < 0 else 27 - 6.8
    m.cylinder(GRAPHITE, 0, arm0 + 0.5, arm1 - 0.5, 2.1, hinge_z, 1.08, 12, 0.1, "deployment hinge")
    m.cylinder(COPPER, 0, arm0 + 1.4, arm1 - 1.4, 2.1, hinge_z, 1.16, 12, 0.06, "hinge collar")
    _zbox(m, ORANGE, (pad0 + 2.4, 2.55, 2.0), (pad0 + 4.2, 2.9, 4.4), side, 27, bevel=0.05, label="deployment witness")
    for px in (pad0 + 1.6, pad1 - 1.6):
        for pz in (1.6, 5.3):
            m.bolt(1, 1.1, 1, pz if side < 0 else 27 - pz, px, 0.14, ALLOY)


def _t3_anchor(m, name, x, side):
    m.member(name, parent=m.base, pads=2, faces=8)
    _zbox(m, RUBBER, (x, 0, 0), (x + 12, 0.55, 6.4), side, 42, bevel=0.16, cut=1.0, label="fluke foot")
    _zbox(m, GRAPHITE, (x + 0.4, 0.55, 0.4), (x + 11.6, 0.95, 6.0), side, 42, bevel=0.12, cut=0.8, label="fluke sole")
    _zbox(m, STEEL, (x, 1.0, 9.0), (x + 10, 4.0, 14.0), side, 42, bevel=0.25, cut=0.8, axis=2, label="anchor socket")
    _zbox(m, GRAPHITE, (x + 2, 1.0, 4.0), (x + 12, 3.1, 11.0), side, 42, bevel=0.2, cut=0.6, axis=2, label="telescopic anchor spar")
    _yz_z(
        m,
        IVORY,
        x + 0.8,
        x + 11.2,
        [(0.55, 0.5), (2.8, 2.0), (3.6, 6.5), (1.0, 6.0)],
        side,
        42,
        0.12,
        "deployable fluke",
    )
    _yz_z(
        m,
        PLATE,
        x + 1.8,
        x + 10.2,
        [(1.0, 1.1), (2.4, 2.2), (3.05, 5.9), (1.35, 5.4)],
        side,
        42,
        0.06,
        "fluke dorsal plate",
    )
    hinge_z = 4.6 if side < 0 else 42 - 4.6
    m.cylinder(STEEL, 0, x + 1.0, x + 11.0, 2.0, hinge_z, 1.25, 12, 0.1, "fluke trunnion")
    m.cylinder(COPPER, 0, x + 2.0, x + 3.0, 2.0, hinge_z, 1.36, 12, 0.06, "fluke lock collar")
    m.cylinder(COPPER, 0, x + 9.0, x + 10.0, 2.0, hinge_z, 1.36, 12, 0.06, "fluke lock collar")
    _zbox(m, ORANGE, (x + 4.4, 3.0, 5.0), (x + 7.4, 3.35, 6.2), side, 42, bevel=0.05, label="anchor lock indicator")
    for px in (x + 1.8, x + 10.2):
        for pz in (1.4, 5.0):
            m.bolt(1, 0.95, 1, pz if side < 0 else 42 - pz, px, 0.14, ALLOY)


def _t2():
    m = Model(
        "ArtilleryTurretT2",
        size=(44, 27, 27),
        mm=200,
        core=(20, 3, 11, 4),
        split=9,
        base="chassis",
        release=True,
    )

    m.box(GRAPHITE, (15, 0, 6), (29, 2, 21), bevel=0.4, cut=2.0, label="keel")
    m.box(IVORY, (17, 2, 8), (27, 3, 19), bevel=0.25, cut=1.2, label="core floor")
    m.box(GRAPHITE, (16, 3, 8), (20, 8, 19), bevel=0.3, cut=1.0, label="rear core bulkhead")
    m.box(GRAPHITE, (24, 3, 8), (28, 8, 19), bevel=0.3, cut=1.0, label="front core bulkhead")
    m.box(STEEL, (20, 3, 8), (24, 8, 11), bevel=0.2, label="core side girder")
    m.box(STEEL, (20, 3, 15), (24, 8, 19), bevel=0.2, label="core side girder")
    m.box(PLATE, (17, 7, 8), (27, 9, 19), bevel=0.35, cut=1.5, label="load bearing core roof")
    m.box(PLATE, (25, 7, 8), (32, 9, 19), bevel=0.3, cut=1.0, label="forward bearing lintel")
    m.cylinder(GRAPHITE, 1, 8.65, 9, 13, 22, 8.2, 16, 0.12, "static slew race")

    m.box(GRAPHITE, (8, 2, 8), (10, 8, 19), bevel=0.3, cut=1.0, label="engine backplate")
    m.box(STEEL, (10, 2, 8), (17, 3, 19), bevel=0.2, label="engine lower rail")
    m.box(STEEL, (10, 7, 8), (17, 8, 19), bevel=0.2, label="engine upper rail")
    m.box(GRAPHITE, (10, 3, 8), (17, 7, 10), bevel=0.2, label="engine side rail")
    m.box(GRAPHITE, (10, 3, 17), (17, 7, 19), bevel=0.2, label="engine side rail")
    m.role = 3
    m.cylinder(SLATE, 0, 9, 17, 5, 13, 2.7, 14, 0.16, "main dynamo")
    for i in range(6):
        x = 9.5 + i * 1.25
        m.cylinder(COPPER if i % 2 else STEEL, 0, x, x + 0.34, 5, 13, 3.05, 14, 0.04, "dynamo cooling rib")
    for x in (11.0, 14.2):
        for z in (8.9, 17.1):
            m.cylinder(SLATE, 1, 3, 6.8, z, x, 0.72, 10, 0.08, "buffer capacitor")
            m.cylinder(COPPER, 1, 3.5, 3.85, z, x, 0.8, 10, 0.03, "capacitor strap")
            m.cylinder(ENERGY, 1, 6.8, 7.1, z, x, 0.4, 8, 0.03, "capacitor jewel")
    m.role = 1
    for z in (10.0, 16.0):
        m.cylinder(GRAPHITE, 0, 7.8, 9.0, 5, z, 1.65, 12, 0.08, "rear cooling rotor")
        m.cylinder(ALLOY, 0, 7.5, 7.9, 5, z, 0.55, 10, 0.04, "cooling rotor hub")
        for i in range(6):
            a = TAU * i / 6
            m.tube(
                STEEL,
                (7.65, 5 + 0.65 * cos(a), z + 0.65 * sin(a)),
                (7.65, 5 + 1.4 * cos(a + 0.3), z + 1.4 * sin(a + 0.3)),
                0.12,
                6,
            )

    for z0, z1 in ((7, 10), (17, 20)):
        _xy(m, GRAPHITE, z0, z1, [(26, 1), (36, 1), (34, 7), (27, 9)], 0.25, "forward load cheek")
        _xy(m, IVORY, z0 - 0.25, z0 + 0.35, [(28, 2), (34.5, 2), (33, 6), (28, 7.5)], 0.08, "forward cheek armour")
    m.box(STEEL, (28, 1, 10), (36, 3, 17), bevel=0.3, cut=1.0, label="forward crossmember")
    for x in (29.0, 32.0, 35.0):
        for z in (9.4, 17.6):
            m.bolt(2, 7 if z < 13 else 20, -1 if z < 13 else 1, x, 5.8, 0.17, ALLOY)

    for side in (-1, 1):
        _t2_anchor(m, "aft_port" if side < 0 else "aft_starboard", False, side)
        _t2_anchor(m, "fore_port" if side < 0 else "fore_starboard", True, side)

    m.member("crown", parent=m.base, pads=4, faces=8)
    m.cylinder(GRAPHITE, 1, 9, 10, 13, 22, 9.0, 16, 0.18, "rotating bearing")
    _xz(
        m,
        STEEL,
        10,
        12,
        [(4, 14), (4, 28), (8, 33), (19, 33), (23, 28), (23, 14), (19, 11), (8, 11)],
        0.25,
        "octagonal crown deck",
    )
    m.box(GRAPHITE, (13, 11, 6), (35, 14, 21), bevel=0.45, cut=1.5, label="crown keel")
    m.box(PLATE, (15, 13.7, 7), (32, 14.5, 20), bevel=0.2, cut=1.2, label="crown dorsal spine")

    m.role = 4
    _yz(
        m,
        STEEL,
        18,
        24.2,
        [(14, 7), (22, 7), (25, 10), (25, 16), (22, 19), (14, 19), (11, 16), (11, 10)],
        0.16,
        "aft canister pressure shell",
    )
    _yz(
        m,
        GRAPHITE,
        23.8,
        31.2,
        [(14.5, 7.5), (21.5, 7.5), (24.5, 10.5), (24.5, 15.5), (21.5, 18.5), (14.5, 18.5), (11.5, 15.5), (11.5, 10.5)],
        0.14,
        "middle canister expansion step",
    )
    _yz(
        m,
        STEEL,
        30.8,
        38.2,
        [(15, 8), (22, 8), (24, 11), (24, 15), (22, 18), (15, 18), (12, 15), (12, 11)],
        0.14,
        "forward canister accelerator",
    )
    _yz(
        m,
        GRAPHITE,
        37.8,
        43.32,
        [(12.5, 5.5), (23.5, 5.5), (26, 9), (26, 17), (23.5, 20.5), (12.5, 20.5), (10, 17), (10, 9)],
        0.16,
        "stepped octagonal cluster muzzle",
    )
    m.barrel((23, 16, 10), (44, 22, 17), axis=0)
    m.role = 1

    for x0, x1, y, z0, z1 in (
        (19.0, 23.0, 25.0, 10.3, 15.7),
        (25.0, 29.5, 24.5, 10.8, 15.2),
        (32.0, 36.5, 24.0, 11.2, 14.8),
    ):
        m.box(PLATE, (x0, y - 0.18, z0), (x1, y + 0.32, z1), bevel=0.08, cut=0.55, axis=0, label="stepped dorsal armour")
        m.box(IVORY, (x0 + 0.55, y + 0.28, z0 + 0.45), (x1 - 0.55, y + 0.48, z1 - 0.45), bevel=0.05, cut=0.35, axis=0, label="dorsal ivory service hatch")
        cx = (x0 + x1) * 0.5
        m.box(COPPER, (cx - 0.25, y + 0.46, z0 + 0.2), (cx + 0.25, y + 0.64, z1 - 0.2), bevel=0.04, label="dorsal locking spine")

    for side in (-1, 1):
        for i, x in enumerate((22.0, 30.0)):
            outline = [(x, 16), (x + 6.2, 16), (x + 6.8, 17.2), (x + 6.2, 20.6), (x + 0.5, 20.6), (x - 0.3, 19.2)]
            _xy_z(m, IVORY if i == 0 else PLATE, 6.75, 8.35, outline, side, 27, 0.12, "canister radiator armour")
            _zbox(m, SLATE, (x + 0.55, 16.65, 6.45), (x + 5.85, 19.95, 6.85), side, 27, bevel=0.08, cut=0.45, label="recessed amplifier panel")
            for j, dx in enumerate((1.1, 2.9, 4.7)):
                _zbox(m, COPPER if j == 1 else ALLOY, (x + dx, 17.0, 6.2), (x + dx + 0.65, 19.6, 6.55), side, 27, bevel=0.04, label="radiator vent rib")
            _zbox(m, ENERGY, (x + 0.9, 20.15, 6.45), (x + 5.4, 20.45, 6.85), side, 27, bevel=0.04, label="cyan amplifier sight")
        z = 6.62 if side < 0 else 27 - 6.62
        m.tube(COPPER, (22, 15.85, z), (36.5, 15.85, z), 0.26, 8)

    for z0, z1 in ((4.8, 8.4), (17.6, 21.2)):
        m.box(GRAPHITE, (17, 12, z0), (23, 16.8, z1), bevel=0.2, cut=0.7, label="twin trunnion pedestal")
    m.cylinder(STEEL, 2, 4.55, 21.45, 20, 17.4, 1.85, 12, 0.08, "canister elevation trunnion")
    m.cylinder(COPPER, 2, 4.25, 4.75, 20, 17.4, 1.28, 10, 0.04, "port trunnion lock")
    m.cylinder(COPPER, 2, 20.95, 21.75, 20, 17.4, 1.28, 10, 0.04, "starboard trunnion lock")

    for cy, cz, radius, glow in ((18.7, 13.0, 2.05, 0.72), (15.0, 9.1, 1.4, 0.42), (15.0, 16.9, 1.4, 0.42)):
        m.cylinder(GRAPHITE, 0, 43.28, 43.58, cy, cz, radius, 6, 0.04, "deep hexagonal firing aperture")
        m.cylinder(ENERGY, 0, 43.56, 43.66, cy, cz, glow, 6, 0.03, "recessed cyan chamber")
        outer = [(cy + (radius + 0.34) * cos((i + 0.5) * TAU / 6), cz + (radius + 0.34) * sin((i + 0.5) * TAU / 6)) for i in range(6)]
        inner = [(cy + radius * cos((i + 0.5) * TAU / 6), cz + radius * sin((i + 0.5) * TAU / 6)) for i in range(6)]
        for i in range(6):
            j = (i + 1) % 6
            _yz(m, COPPER if i % 3 == 0 else STEEL, 43.52, 44, [outer[i], outer[j], inner[j], inner[i]], 0.03, "raised polygon muzzle lip")

    _yz(m, PLATE, 10, 16, [(22, 4), (26, 8), (26, 18), (22, 22)], 0.22, "horseshoe crown")
    _yz(m, IVORY, 10, 16, [(12, 3), (22, 4), (22, 8), (14, 9)], 0.2, "horseshoe left cheek")
    _yz(m, IVORY, 10, 16, [(14, 17), (22, 18), (22, 22), (12, 23)], 0.2, "horseshoe right cheek")
    _yz(m, GRAPHITE, 16, 17.2, [(22.2, 6), (24.7, 9), (24.7, 17), (22.2, 20)], 0.1, "inner shield brow")
    for y, z in ((15, 5.2), (20, 5.8), (24, 9), (24, 17), (15, 20.8), (20, 20.2)):
        m.bolt(0, 10, -1, y, z, 0.2, ALLOY)

    m.box(GRAPHITE, (11, 12, 6), (20, 14, 11), bevel=0.25, cut=0.7, label="magazine saddle")
    m.box(GRAPHITE, (11, 12, 15), (20, 14, 20), bevel=0.25, cut=0.7, label="magazine saddle")
    for y, z in ((16, 8.8), (16, 17.2), (20, 13)):
        m.cylinder(STEEL, 0, 11, 19, y, z, 3.0, 6, 0.12, "hexagonal projectile chamber")
        m.cylinder(GRAPHITE, 0, 11, 12.1, y, z, 3.16, 6, 0.08, "chamber rear band")
        m.cylinder(PLATE, 0, 17.8, 19, y, z, 3.16, 6, 0.08, "chamber front band")
        m.cylinder(ENERGY, 0, 19, 19.35, y, z, 1.05, 6, 0.04, "chamber status jewel")
        m.cylinder(COPPER, 0, 12.1, 12.45, y, z, 1.5, 6, 0.03, "chamber lock")

    for z in (4.0, 20.0):
        m.box(STEEL, (14, 12, z), (35, 13, z + 3), bevel=0.18, cut=0.4, label="feed chain rail")
        for i in range(10):
            x = 14 + i * 2.0
            m.box(
                GRAPHITE if i % 2 else SLATE,
                (x, 13, z + 0.25),
                (x + 1.65, 14.5, z + 2.75),
                bevel=0.12,
                cut=0.25,
                axis=0,
                label="articulated feed link",
            )
            m.cylinder(COPPER, 0, x + 0.25, x + 1.4, 13.75, z + 1.5, 0.42, 6, 0.03, "feed link pin")
            m.box(IVORY, (x + 0.2, 14.4, z + 0.5), (x + 1.45, 14.72, z + 2.5), bevel=0.05, label="feed link cap")

    for side in (-1, 1):
        for i, x in enumerate((12.0, 18.0, 24.0, 30.0)):
            outline = [(x, 15.5), (x + 5.2, 16), (x + 4.4, 11), (x + 1, 9)]
            _xy_z(m, IVORY if i % 2 == 0 else PLATE, 2.5, 5.0, outline, side, 27, 0.12, "interleaved armoured skirt")
            _zbox(
                m,
                GRAPHITE,
                (x + 0.8, 12.0, 2.3),
                (x + 4.3, 13.0, 2.58),
                side,
                27,
                bevel=0.04,
                label="skirt recessed slash",
            )
            for bx in (x + 1.6, x + 3.8):
                m.bolt(2, 2.5 if side < 0 else 24.5, side, bx, 14.0, 0.17, ALLOY)

    for z in (5.6, 20.4):
        for i in range(7):
            x = 21.0 + i * 1.7
            m.box(ALLOY, (x, 13.8, z), (x + 0.75, 15.3, z + 1.0), bevel=0.06, label="crown exchanger fin")
        m.tube(COPPER, (21, 14.7, z + 0.5), (32.4, 14.7, z + 0.5), 0.16, 8)

    m.role = 5
    m.box(SLATE, (11, 25.0, 9), (16, 26.2, 17), bevel=0.18, cut=0.7, label="sensor saddle")
    m.box(GLASS, (11.5, 26.0, 9.5), (16, 27, 16.5), bevel=0.18, cut=0.8, label="panoramic sensor")
    m.cylinder(OPTIC, 0, 15.8, 16.8, 26.35, 13, 0.6, 10, 0.03, "primary rangefinder")
    m.box(DISPLAY, (12.5, 26.35, 10.5), (15.0, 26.97, 15.5), bevel=0.03, label="sensor light guard")
    m.role = 1
    return m.validate()


def _t3():
    m = Model(
        "ArtilleryTurretT3",
        size=(84, 18, 42),
        mm=200,
        core=(36, 1, 19, 4),
        split=6,
        base="chassis",
        release=True,
    )

    _xz(
        m,
        GRAPHITE,
        0,
        1,
        [(10, 20), (10, 56), (14, 60), (28, 60), (32, 56), (32, 20), (28, 16), (14, 16)],
        0.3,
        "static siege deck",
    )
    m.box(GRAPHITE, (31, 1, 14), (36, 5, 28), bevel=0.25, cut=1.0, label="rear core bulkhead")
    m.box(GRAPHITE, (40, 1, 14), (45, 5, 28), bevel=0.25, cut=1.0, label="front core bulkhead")
    m.box(STEEL, (36, 1, 14), (40, 5, 19), bevel=0.18, label="core lateral girder")
    m.box(STEEL, (36, 1, 23), (40, 5, 28), bevel=0.18, label="core lateral girder")
    m.box(PLATE, (31, 5, 14), (45, 6, 28), bevel=0.22, cut=1.2, label="core roof bearing")
    m.box(GRAPHITE, (16, 1, 14), (20, 6, 28), bevel=0.3, cut=1.0, label="aft deck bulkhead")
    m.box(GRAPHITE, (56, 1, 14), (60, 6, 28), bevel=0.3, cut=1.0, label="forward deck bulkhead")
    m.box(STEEL, (20, 1, 10), (56, 5, 14), bevel=0.25, cut=0.8, label="port deck rail")
    m.box(STEEL, (20, 1, 28), (56, 5, 32), bevel=0.25, cut=0.8, label="starboard deck rail")
    m.box(PLATE, (16, 5, 14), (31, 6, 28), bevel=0.22, cut=1.0, label="aft bearing deck")
    m.box(PLATE, (45, 5, 14), (60, 6, 28), bevel=0.22, cut=1.0, label="forward bearing deck")

    m.role = 3
    for side in (-1, 1):
        z = 8.8 if side < 0 else 33.2
        for x in (22.0, 43.0):
            m.cylinder(SLATE, 0, x, x + 7, 3, z, 1.4, 12, 0.12, "deck power cylinder")
            m.cylinder(COPPER, 0, x + 1.0, x + 1.35, 3, z, 1.49, 12, 0.04, "power cylinder band")
            m.cylinder(COPPER, 0, x + 5.4, x + 5.75, 3, z, 1.49, 12, 0.04, "power cylinder band")
            m.cylinder(ALLOY, 0, x - 0.1, x + 0.25, 3, z, 0.9, 10, 0.04, "power cylinder cap")
            m.cylinder(ENERGY, 0, x + 6.75, x + 7.1, 3, z, 0.68, 10, 0.04, "power cylinder jewel")
    m.role = 1

    for side in (-1, 1):
        for x in (20.0, 42.0):
            outline = [(x, 1.0), (x + 12, 1.0), (x + 11, 4.8), (x + 2, 5.6)]
            _xy_z(m, IVORY, 8.2, 10.4, outline, side, 42, 0.16, "static sloped skirt")
            _zbox(m, PLATE, (x + 2.0, 3.5, 8.0), (x + 10.2, 4.5, 8.35), side, 42, bevel=0.06, label="skirt team inset")
            for bx in (x + 2.5, x + 9.5):
                m.bolt(2, 8.2 if side < 0 else 33.8, side, bx, 2.0, 0.17, ALLOY)
        _t3_anchor(m, "aft_port" if side < 0 else "aft_starboard", 18, side)
        _t3_anchor(m, "fore_port" if side < 0 else "fore_starboard", 48, side)

    m.member("crown", parent=m.base, pads=4, faces=12)
    _ring(m, 37.5, 21, 6, 7.2)
    m.box(GRAPHITE, (24, 7, 17), (56, 9, 25), bevel=0.3, cut=1.2, label="rotating central spine")
    m.box(STEEL, (28, 8, 14), (46, 9.2, 28), bevel=0.22, cut=0.8, label="spine crossmember")
    m.box(GRAPHITE, (22, 8, 11), (50, 10, 16), bevel=0.3, cut=1.0, label="port upper longeron")
    m.box(GRAPHITE, (22, 8, 26), (50, 10, 31), bevel=0.3, cut=1.0, label="starboard upper longeron")
    m.box(IVORY, (25, 9.7, 11.4), (43, 10.5, 15.6), bevel=0.16, cut=0.8, label="port longeron armour")
    m.box(IVORY, (25, 9.7, 26.4), (43, 10.5, 30.6), bevel=0.16, cut=0.8, label="starboard longeron armour")

    for z0, z1 in ((13, 16), (26, 29)):
        _xy(m, GRAPHITE, z0, z1, [(42, 8), (57, 8), (58, 12), (53, 15), (45, 14)], 0.25, "overhanging rail cheek")
        _xy(m, PLATE, z0 - 0.25, z0 + 0.3, [(44, 9), (55, 9), (55.8, 12), (51, 13.6), (46, 13)], 0.08, "rail cheek armour")
    _xz(m, IVORY, 14, 15, [(15, 46), (15, 54), (18, 56), (24, 56), (27, 54), (27, 46)], 0.18, "head bridge")
    m.role = 4
    m.box(STEEL, (48, 8, 17), (57, 13, 25), bevel=0.22, cut=0.8, axis=0, label="root weapon feed")
    m.barrel((54, 9, 18), (57, 12, 24), axis=0)
    m.role = 1
    m.box(PLATE, (46, 13, 18), (58, 14, 24), bevel=0.18, cut=0.7, axis=0, label="massive overhanging rail")
    m.box(COPPER, (48, 13.8, 19), (56, 14.2, 23), bevel=0.08, label="rail locking spine")
    m.cylinder(STEEL, 2, 13, 16, 56, 10, 2.5, 14, 0.1, "port cannon bearing")
    m.cylinder(STEEL, 2, 26, 29, 56, 10, 2.5, 14, 0.1, "starboard cannon bearing")
    m.cylinder(COPPER, 2, 12.8, 13.25, 56, 10, 2.0, 12, 0.05, "port bearing lock")
    m.cylinder(COPPER, 2, 28.75, 29.2, 56, 10, 2.0, 12, 0.05, "starboard bearing lock")

    for side in (-1, 1):
        _zbox(m, STEEL, (24, 7, 7), (38, 9, 12), side, 42, bevel=0.2, cut=0.8, label="coolant bank pedestal")
        _zbox(m, GRAPHITE, (23, 8, 5), (39, 14, 10), side, 42, bevel=0.35, cut=0.8, axis=2, label="fan coolant frame")
        for x in (27.5, 34.5):
            _fan_z(m, x, 11, 4.2 if side < 0 else 37.8, side)
        for i in range(8):
            _zbox(
                m,
                ALLOY if i % 2 else COPPER,
                (23.6 + i * 1.8, 13.8, 5.5),
                (24.35 + i * 1.8, 14.65, 9.5),
                side,
                42,
                bevel=0.05,
                label="coolant exchanger fin",
            )
        _zbox(m, ENERGY, (24, 8.5, 4.7), (38, 9.15, 5.15), side, 42, bevel=0.05, label="coolant status strip")

    for x in (31.0, 34.5, 38.0, 41.5):
        m.cylinder(SLATE, 1, 9, 12.6, 21, x, 0.85, 10, 0.08, "siege capacitor")
        m.cylinder(COPPER, 1, 9.4, 9.8, 21, x, 0.94, 10, 0.03, "siege capacitor strap")
        m.cylinder(COPPER, 1, 11.8, 12.2, 21, x, 0.94, 10, 0.03, "siege capacitor strap")
        m.cylinder(ENERGY, 1, 12.6, 12.95, 21, x, 0.48, 8, 0.03, "capacitor crown jewel")
    m.tube(COPPER, (29, 9.1, 18), (47, 9.1, 18), 0.18, 8)
    m.tube(COPPER, (29, 9.1, 24), (47, 9.1, 24), 0.18, 8)
    for x in (29, 35, 41, 47):
        m.box(ALLOY, (x, 8.8, 17.6), (x + 0.55, 9.5, 18.4), bevel=0.05, label="conduit saddle")
        m.box(ALLOY, (x, 8.8, 23.6), (x + 0.55, 9.5, 24.4), bevel=0.05, label="conduit saddle")

    for side in (-1, 1):
        outline = [(20, 7), (41, 7), (43, 10), (38, 13), (24, 12)]
        _xy_z(m, PLATE, 4, 6, outline, side, 42, 0.16, "rotating side armour")
        for x in (24, 30, 36):
            m.bolt(2, 4 if side < 0 else 38, side, x, 8.2, 0.17, ALLOY)
        _zbox(m, ORANGE, (39, 9.5, 3.8), (42, 10.5, 4.25), side, 42, bevel=0.05, label="slew warning tab")

    m.box(SLATE, (23, 9, 18), (27, 14, 22), bevel=0.25, cut=0.5, label="optical pedestal")
    m.box(GRAPHITE, (20, 13, 15), (30, 14, 27), bevel=0.25, cut=1.0, label="optical rack base")
    m.role = 5
    m.box(SLATE, (18, 14, 17), (30, 16.5, 25), bevel=0.25, cut=0.8, label="targeting optical rack")
    for z in (18.5, 21.0, 23.5):
        m.cylinder(OPTIC, 0, 30, 30.65, 15.3, z, 0.75, 12, 0.06, "targeting lens")
        m.cylinder(GLASS, 0, 30.65, 30.85, 15.3, z, 0.48, 10, 0.03, "rangefinder element")
    m.box(DISPLAY, (20, 16.5, 20), (24, 18, 22), bevel=0.16, cut=0.4, label="fire control mast")
    m.role = 1
    m.box(IVORY, (17.5, 16.4, 16), (31, 17.2, 26), bevel=0.2, cut=1.0, label="optical armoured hood")
    m.box(PLATE, (19, 17.1, 18), (29, 17.65, 24), bevel=0.12, cut=0.7, label="optical hood crest")
    for x in (19, 22, 25, 28):
        m.box(COPPER, (x, 17.55, 18.7), (x + 0.45, 17.85, 23.3), bevel=0.04, label="optical hood lock")

    f = m.segment(
        "cannon",
        size=(30, 6, 12),
        at=(56, 10, 21),
        pivot=(2, 3, 6),
        parent=0,
        rot=(0, 0, 0),
        turret=True,
        pads=4,
        faces=12,
    )
    f.box(GRAPHITE, (0, 0, 1), (6, 1, 11), bevel=0.2, cut=0.5, label="cannon bearing shoe")
    f.cylinder(STEEL, 2, 0, 12, 2, 3, 1.9, 14, 0.1, "cannon elevation trunnion")
    f.cylinder(COPPER, 2, 0, 0.55, 2, 3, 1.55, 12, 0.05, "trunnion end lock")
    f.cylinder(COPPER, 2, 11.45, 12, 2, 3, 1.55, 12, 0.05, "trunnion end lock")

    f.role = 4
    _yz(
        f,
        STEEL,
        0,
        27,
        [(1, 2), (5, 2), (6, 4), (6, 8), (5, 10), (1, 10), (0, 8), (0, 4)],
        0.14,
        "long siege cannon",
    )
    _yz(
        f,
        GRAPHITE,
        27,
        30,
        [(0.5, 1), (5.5, 1), (6, 3), (6, 9), (5.5, 11), (0.5, 11), (0, 9), (0, 3)],
        0.12,
        "siege muzzle",
    )
    f.barrel((4, 1, 3), (30, 5, 9), axis=0)
    f.role = 1

    f.box(PLATE, (6, 5.45, 2), (29, 6, 10), bevel=0.14, cut=0.8, axis=0, label="massive upper rail")
    f.box(GRAPHITE, (5, 0, 2), (29, 0.6, 10), bevel=0.14, cut=0.8, axis=0, label="lower recoil rail")
    side_outline = [(4, 1), (26, 1), (29, 2.5), (27, 5), (7, 5)]
    _xy(f, IVORY, 0.8, 2.1, side_outline, 0.14, "port rail fairing")
    _xy(f, IVORY, 9.9, 11.2, side_outline, 0.14, "starboard rail fairing")
    f.box(PLATE, (8, 2.0, 0.6), (25, 4.5, 1.02), bevel=0.1, cut=0.7, label="port rail graphic")
    f.box(PLATE, (8, 2.0, 10.98), (25, 4.5, 11.4), bevel=0.1, cut=0.7, label="starboard rail graphic")

    for z in (1.35, 10.65):
        f.cylinder(GRAPHITE, 0, 3, 19, 4.6, z, 0.62, 12, 0.08, "recoil cylinder")
        f.cylinder(COPPER, 0, 6, 8, 4.6, z, 0.72, 12, 0.05, "recoil cylinder collar")
        f.cylinder(ALLOY, 0, 16, 17, 4.6, z, 0.7, 12, 0.04, "recoil cylinder gland")
        f.cylinder(STEEL, 0, 2.4, 4.0, 4.6, z, 0.78, 12, 0.06, "recoil rear housing")
    f.cylinder(ENERGY, 0, 9, 24, 3.1, 0.95, 0.25, 8, 0.03, "port charge conduit")
    f.cylinder(ENERGY, 0, 9, 24, 3.1, 11.05, 0.25, 8, 0.03, "starboard charge conduit")
    for z in (0.95, 11.05):
        f.cylinder(COPPER, 0, 9, 10, 3.1, z, 0.34, 8, 0.03, "conduit terminal")
        f.cylinder(COPPER, 0, 23, 24, 3.1, z, 0.34, 8, 0.03, "conduit terminal")

    for i in range(10):
        x = 7.0 + i * 1.7
        for z in (2.3, 8.9):
            f.box(ALLOY if i % 2 else COPPER, (x, 5.65, z), (x + 0.8, 6, z + 0.8), bevel=0.05, label="barrel exchanger fin")
    for z, sign in ((0.8, -1), (11.2, 1)):
        for x in (8, 14, 20, 26):
            for y in (2.0, 4.4):
                f.bolt(2, z, sign, x, y, 0.13, ALLOY)

    f.box(PLATE, (27, 5.2, 2), (30, 6, 10), bevel=0.1, cut=0.7, axis=0, label="upper muzzle prong")
    f.box(GRAPHITE, (27, 0, 2), (30, 0.8, 10), bevel=0.1, cut=0.7, axis=0, label="lower muzzle prong")
    muzzle_outline = [(26.5, 1), (30, 1.8), (30, 4.8), (27, 5)]
    _xy(f, IVORY, 0.6, 2.2, muzzle_outline, 0.1, "port muzzle prong")
    _xy(f, IVORY, 9.8, 11.4, muzzle_outline, 0.1, "starboard muzzle prong")
    f.box(ENERGY, (29.75, 1.5, 3), (30, 4.5, 9), bevel=0.08, cut=0.8, axis=0, label="muzzle energy aperture")
    f.box(OPTIC, (29.82, 2.4, 4.5), (30, 3.6, 7.5), bevel=0.04, cut=0.4, axis=0, label="muzzle inner jewel")
    f.bolt(2, 0.6, -1, 28.2, 3.0, 0.16, COPPER)
    f.bolt(2, 11.4, 1, 28.2, 3.0, 0.16, COPPER)
    f.role = 5
    f.box(GLASS, (20, 5.72, 4), (24, 6, 8), bevel=0.08, cut=0.5, label="barrel alignment sensor")
    f.box(DISPLAY, (21, 5.88, 5), (23, 6, 7), bevel=0.03, label="alignment light")
    f.role = 1
    return m.validate()


def build(kind):
    if kind == "ArtilleryTurretT2":
        return _t2()
    if kind == "ArtilleryTurretT3":
        return _t3()
    raise ValueError(f"unknown bastion kind: {kind}")
