from math import cos, pi, sin

from foundry.form import Model
from meridian import PLATE, GRAPHITE, OPTIC, RUBBER, CORE, STEEL, ENERGY, IVORY, ORANGE, COPPER, GLASS, DISPLAY, ALLOY, SLATE


TAU = 2.0 * pi


def _plan(f, mat, y0, y1, outline, bevel=0, label="panel"):
    f.extrusion(mat, 1, y0, y1, [(z, x) for x, z in outline], bevel=bevel, label=label)


def _xy(f, mat, z0, z1, outline, bevel=0, label="panel"):
    f.extrusion(mat, 2, z0, z1, outline, bevel=bevel, label=label)


def _yz(f, mat, x0, x1, outline, bevel=0, label="panel"):
    f.extrusion(mat, 0, x0, x1, outline, bevel=bevel, label=label)


def _sector(f, mat, y0, y1, x, z, inner, outer, a, b, bevel=0, label="sector"):
    outline = [
        (x + inner * cos(a), z + inner * sin(a)),
        (x + outer * cos(a), z + outer * sin(a)),
        (x + outer * cos(b), z + outer * sin(b)),
        (x + inner * cos(b), z + inner * sin(b)),
    ]
    _plan(f, mat, y0, y1, outline, bevel, label)


def _bolt_x(f, x, y, z, sign=1, mat=ALLOY, r=0.13):
    a, b = sorted((x - 0.14, x + 0.14)) if sign < 0 else (x, x + 0.14)
    f.cylinder(mat, 0, a, b, y, z, r, sides=6, label="locking bolt")


def _bolt_y(f, x, y, z, mat=ALLOY, r=0.13):
    f.cylinder(mat, 1, y, y + 0.14, z, x, r, sides=6, label="locking bolt")


def _bolt_z(f, x, y, z, sign=1, mat=ALLOY, r=0.13):
    a, b = (z - 0.14, z) if sign < 0 else (z, z + 0.14)
    f.cylinder(mat, 2, a, b, x, y, r, sides=6, label="locking bolt")


def _diamond_x(f, mat, x0, x1, y, z, ry, rz, label="squad diamond"):
    _yz(
        f,
        mat,
        x0,
        x1,
        [(y - ry, z), (y, z - rz), (y + ry, z), (y, z + rz)],
        bevel=0.035,
        label=label,
    )


def _diamond_z(f, mat, z0, z1, x, y, rx, ry, label="squad diamond"):
    _xy(
        f,
        mat,
        z0,
        z1,
        [(x - rx, y), (x, y - ry), (x + rx, y), (x, y + ry)],
        bevel=0.035,
        label=label,
    )


def _rail_x(f, x0, x1, y, z, posts=5):
    for i in range(posts):
        x = x0 + (x1 - x0) * i / (posts - 1)
        f.box(GRAPHITE, (x - 0.075, y, z - 0.075), (x + 0.075, y + 0.92, z + 0.075), label="rail stanchion")
    f.tube(ALLOY, (x0, y + 0.88, z), (x1, y + 0.88, z), 0.085, 8)
    f.tube(STEEL, (x0, y + 0.43, z), (x1, y + 0.43, z), 0.055, 6)


def _rail_z(f, x, z0, z1, y, posts=5):
    for i in range(posts):
        z = z0 + (z1 - z0) * i / (posts - 1)
        f.box(GRAPHITE, (x - 0.075, y, z - 0.075), (x + 0.075, y + 0.92, z + 0.075), label="rail stanchion")
    f.tube(ALLOY, (x, y + 0.88, z0), (x, y + 0.88, z1), 0.085, 8)
    f.tube(STEEL, (x, y + 0.43, z0), (x, y + 0.43, z1), 0.055, 6)


def _console(f, x, y, z, width=1.25):
    f.box(GRAPHITE, (x, y, z), (x + 0.85, y + 0.75, z + width), bevel=0.08, cut=0.12, label="console pedestal")
    _xy(
        f,
        IVORY,
        z + 0.08,
        z + width - 0.08,
        [(x + 0.1, y + 0.7), (x + 0.85, y + 0.7), (x + 0.7, y + 1.12), (x + 0.1, y + 1.12)],
        bevel=0.035,
        label="console hood",
    )
    f.box(DISPLAY, (x + 0.69, y + 0.85, z + 0.25), (x + 0.73, y + 1.02, z + width - 0.25), label="console display")


def _foundation(m):
    f = m
    f.member(m.base)
    outer = [(2, 10), (8, 3), (30, 3), (38, 11), (38, 29), (31, 37), (9, 37), (2, 30)]
    inner = [(2.7, 10.5), (8.4, 3.8), (29.7, 3.8), (37.2, 11.4), (37.2, 28.6), (30.6, 36.2), (9.4, 36.2), (2.7, 29.5)]
    _plan(f, GRAPHITE, 0.0, 0.58, outer, 0.16, "faceted foundation raft")
    _plan(f, SLATE, 0.58, 1.15, inner, 0.12, "upper foundation bevel")
    f.box(GRAPHITE, (13, 1.15, 13), (27, 1.55, 27), bevel=0.12, cut=1.0, label="cradle floor")
    for x in (13.5, 24.5):
        for z in (13.5, 24.5):
            f.box(STEEL, (x, 1.55, z), (x + 1.0, 4.0, z + 1.0), bevel=0.12, label="load column")
    f.box(GRAPHITE, (14, 3.8, 14), (26, 4.0, 26), cut=0.5, label="core lower seat")
    f.box(IVORY, (13.5, 4.0, 14), (16, 11.0, 26), cut=0.35, label="core aft armor")
    f.box(IVORY, (23, 4.0, 14), (26.5, 11.0, 26), cut=0.35, label="core forward armor")
    f.box(GRAPHITE, (16, 4.0, 13.5), (23, 11.0, 16), cut=0.3, label="core port armor")
    f.box(GRAPHITE, (16, 4.0, 23), (23, 11.0, 26.5), cut=0.3, label="core starboard armor")
    f.box(SLATE, (13.5, 11.0, 13.5), (26.5, 12.2, 26.5), bevel=0.14, cut=0.8, label="core crown shield")
    for x, z in ((7, 7), (7, 31), (30, 7), (30, 31)):
        f.box(GRAPHITE, (x, 1.15, z), (x + 2.4, 1.48, z + 2.4), bevel=0.1, cut=0.35, label="buttress anchor")
        _bolt_y(f, x + 0.45, 1.48, z + 0.45)
        _bolt_y(f, x + 1.95, 1.48, z + 1.95)
    for z0 in (12.0, 17.0, 22.0):
        f.box(PLATE, (37.82, 0.28, z0), (38.08, 0.88, z0 + 4.0), bevel=0.06, label="forward raft fascia")
        f.box(PLATE, (1.92, 0.28, z0), (2.18, 0.88, z0 + 4.0), bevel=0.06, label="aft raft fascia")
    for x in (11.0, 18.0, 25.0):
        f.box(IVORY, (x, 0.3, 2.92), (x + 4.5, 0.86, 3.16), bevel=0.05, label="port raft fascia")
        f.box(IVORY, (x, 0.3, 36.84), (x + 4.5, 0.86, 37.08), bevel=0.05, label="starboard raft fascia")
    for x in (15.0, 18.0, 21.0, 24.0):
        _bolt_y(f, x, 12.2, 14.4)
        _bolt_y(f, x, 12.2, 25.6)
    for z in (16.0, 19.0, 22.0):
        _bolt_y(f, 14.4, 12.2, z)
        _bolt_y(f, 25.6, 12.2, z)
    for z in (11.5, 28.5):
        f.tube(COPPER, (8, 1.22, z), (13, 1.22, z), 0.11, 8)
        f.tube(COPPER, (27, 1.22, z), (32, 1.22, z), 0.11, 8)
        f.tube(STEEL, (13, 1.22, z), (13, 3.0, z), 0.11, 8)
        f.tube(STEEL, (27, 1.22, z), (27, 3.0, z), 0.11, 8)


def _atrium(m):
    f = m
    f.member("atrium", parent=m.base, pads=4, faces=8)
    _plan(f, IVORY, 1.15, 1.55, [(22, 13), (31, 13), (33, 15), (33, 25), (31, 27), (22, 27)], 0.1, "atrium floor")
    f.box(GRAPHITE, (22.4, 1.55, 13), (23.5, 12.2, 27), cut=0.35, label="atrium rear wall")
    f.box(IVORY, (23.5, 1.55, 13), (32, 12.2, 14.1), cut=0.25, label="atrium port wall")
    f.box(IVORY, (23.5, 1.55, 25.9), (32, 12.2, 27), cut=0.25, label="atrium starboard wall")
    for z in (13.2, 25.0):
        f.box(GRAPHITE, (31.0, 1.55, z), (32.1, 12.2, z + 1.8), bevel=0.1, cut=0.2, label="portal-side column")
    f.box(SLATE, (23.5, 8.8, 14), (32.5, 9.2, 26), bevel=0.08, cut=0.55, label="lobby gallery deck")
    f.box(GRAPHITE, (23.5, 9.2, 14.2), (24.0, 12.2, 25.8), label="lobby inner wall")
    f.box(GLASS, (32.08, 9.2, 15), (32.3, 12.2, 25), bevel=0.04, label="monumental lobby glass")
    for z in (15.0, 18.3, 21.7, 25.0):
        f.box(ALLOY, (32.0, 9.2, z - 0.08), (32.38, 12.3, z + 0.08), label="lobby mullion")
    f.box(GLASS, (25, 9.5, 13.82), (30.5, 11.8, 14.04), label="port clerestory")
    f.box(GLASS, (25, 9.5, 25.96), (30.5, 11.8, 26.18), label="starboard clerestory")
    for x in (24.5, 26.2, 27.9, 29.6, 31.3):
        f.box(STEEL, (x, 12.2, 14), (x + 0.32, 12.52, 26), bevel=0.045, label="lobby ceiling rib")
    for z in (15.3, 17.6, 19.9, 22.2, 24.5):
        f.box(DISPLAY, (27.0, 8.64, z), (30.8, 8.82, z + 0.18), label="recessed lobby light")
    for z in (15.0, 18.0, 21.0):
        _console(f, 25.0, 9.2, z, 1.35)
    for z in (17.0, 22.0):
        _console(f, 28.0, 9.2, z, 1.2)
    _xy(f, SLATE, 14.5, 16.0, [(24, 1.55), (30, 5.8), (30, 6.15), (24, 1.9)], 0.04, "lobby access ramp")
    _diamond_x(f, GRAPHITE, 32.28, 32.46, 10.7, 20, 1.15, 1.65)
    _diamond_x(f, IVORY, 32.44, 32.57, 10.7, 20, 0.9, 1.3)
    _diamond_x(f, PLATE, 32.55, 32.68, 10.7, 20, 0.52, 0.76)
    for z in (14.2, 25.8):
        for x in (24.66, 28.06, 31.46):
            _bolt_y(f, x, 12.52, z)


def _wing(m, name, side):
    f = m
    f.member(name, parent=m.base, pads=4, faces=8)
    z0, z1 = (7.0, 14.0) if side < 0 else (26.0, 33.0)
    zo = z0 if side < 0 else z1
    outline = [(10, z0), (23.5, z0), (25.5, z0 + 2), (25.5, z1 - 2), (23.5, z1), (10, z1)]
    _plan(f, SLATE, 1.15, 1.55, outline, 0.1, "wing lower deck")
    if side < 0:
        f.box(IVORY, (10, 1.55, 7), (25, 6.6, 7.8), cut=0.2, label="outer wing lower wall")
        f.box(IVORY, (10, 9.0, 7), (25, 11.1, 7.8), cut=0.2, label="outer wing upper wall")
        f.box(GRAPHITE, (10, 1.55, 13.2), (25, 11.1, 14), label="inner wing wall")
    else:
        f.box(IVORY, (10, 1.55, 32.2), (25, 6.6, 33), cut=0.2, label="outer wing lower wall")
        f.box(IVORY, (10, 9.0, 32.2), (25, 11.1, 33), cut=0.2, label="outer wing upper wall")
        f.box(GRAPHITE, (10, 1.55, 26), (25, 11.1, 26.8), label="inner wing wall")
    f.box(GRAPHITE, (10, 1.55, z0 + 0.8), (11.1, 11.1, z1 - 0.8), cut=0.25, label="wing aft bulkhead")
    f.box(IVORY, (24.0, 1.55, z0 + 0.8), (25.2, 11.1, z1 - 0.8), cut=0.25, label="wing forward bulkhead")
    f.box(SLATE, (11.1, 5.8, z0 + 0.9), (17.0, 6.12, z1 - 0.9), label="lower room upper deck")
    f.box(SLATE, (19.0, 5.8, z0 + 0.9), (24.0, 6.12, z1 - 0.9), label="upper room upper deck")
    f.box(GRAPHITE, (14.8, 1.55, z0 + 1.0), (15.3, 5.8, z0 + 3.0), label="room partition")
    f.box(GRAPHITE, (14.8, 1.55, z1 - 3.0), (15.3, 5.8, z1 - 1.0), label="room partition return")
    f.box(IVORY, (19.0, 6.12, z0 + 1.0), (19.5, 10.8, z0 + 2.7), label="upper room partition")
    f.box(IVORY, (19.0, 6.12, z1 - 2.7), (19.5, 10.8, z1 - 1.0), label="upper room partition return")
    _xy(f, GRAPHITE, z0 - 0.25, z1 + 0.25, [(9.8, 10.85), (17.5, 11.8), (17.5, 12.2), (9.8, 11.25)], 0.06, "wing aft roof pitch")
    _xy(f, IVORY, z0 - 0.25, z1 + 0.25, [(17.5, 11.8), (25.5, 10.85), (25.5, 11.25), (17.5, 12.2)], 0.06, "wing forward roof pitch")
    f.box(GLASS, (11.4, 6.75, zo - 0.08), (23.7, 8.85, zo + 0.08), label="ribbon window")
    for x in (11.4, 14.5, 17.5, 20.5, 23.7):
        f.box(ALLOY, (x - 0.08, 6.6, zo - 0.14), (x + 0.08, 9.0, zo + 0.14), label="ribbon mullion")
    f.box(PLATE, (11.2, 9.35, zo - 0.12), (23.8, 10.25, zo + 0.12), bevel=0.06, label="broad wing fascia")
    f.box(GRAPHITE, (11.2, 5.95, zo - 0.15), (23.8, 6.35, zo + 0.15), label="window armored sill")
    for i in range(8):
        x = 11.4 + i * 1.55
        if side < 0:
            f.box(STEEL, (x, 2.3, 6.82), (x + 0.72, 5.35, 7.06), bevel=0.04, label="wing heat fin")
        else:
            f.box(STEEL, (x, 2.3, 32.94), (x + 0.72, 5.35, 33.18), bevel=0.04, label="wing heat fin")
    for z in (z0 + 1.4, z1 - 2.8):
        _console(f, 12.0, 1.55, z, 1.3)
        _console(f, 20.0, 6.12, z, 1.3)
    for x in (11.5, 15.0, 18.5, 22.0):
        if side < 0:
            _bolt_z(f, x, 9.7, 6.88, -1)
            _bolt_z(f, x, 10.0, 6.88, -1)
        else:
            _bolt_z(f, x, 9.7, 33.12, 1)
            _bolt_z(f, x, 10.0, 33.12, 1)
    f.tube(COPPER, (11.2, 10.65, zo), (23.8, 10.65, zo), 0.1, 8)
    f.tube(COPPER, (11.2, 10.65, zo), (11.2, 6.4, zo), 0.1, 8)


def _command_deck(m):
    f = m
    f.member("command_deck", parent="atrium", pads=4, faces=8)
    outline = [(11, 13), (13, 10), (27, 10), (30, 13), (30, 27), (27, 30), (13, 30), (11, 27)]
    _plan(f, GRAPHITE, 12.2, 12.7, outline, 0.12, "command deck perimeter")
    f.box(IVORY, (11.2, 12.7, 13), (12.2, 16.0, 27), cut=0.35, label="command aft wall")
    f.box(IVORY, (12.2, 12.7, 11), (28.5, 16.0, 12.1), cut=0.3, label="command port wall")
    f.box(IVORY, (12.2, 12.7, 27.9), (28.5, 16.0, 29), cut=0.3, label="command starboard wall")
    f.box(GRAPHITE, (28.5, 12.7, 13), (30, 16.0, 15), cut=0.25, label="command forward port pier")
    f.box(GRAPHITE, (28.5, 12.7, 25), (30, 16.0, 27), cut=0.25, label="command forward starboard pier")
    f.box(GLASS, (29.7, 13.2, 15), (30.04, 15.6, 25), bevel=0.05, label="panoramic command glass")
    f.box(GLASS, (14, 13.5, 10.94), (27, 15.4, 11.08), label="port command glazing")
    f.box(GLASS, (14, 13.5, 28.92), (27, 15.4, 29.06), label="starboard command glazing")
    for x in (14.0, 17.2, 20.4, 23.6, 27.0):
        f.box(ALLOY, (x - 0.08, 13.3, 10.85), (x + 0.08, 15.6, 11.16), label="port command mullion")
        f.box(ALLOY, (x - 0.08, 13.3, 28.84), (x + 0.08, 15.6, 29.15), label="starboard command mullion")
    for z in (15.0, 20.0, 25.0):
        f.box(ALLOY, (29.62, 13.0, z - 0.08), (30.12, 15.8, z + 0.08), label="forward command mullion")
    f.box(PLATE, (29.94, 12.8, 13.2), (30.25, 13.45, 26.8), bevel=0.07, label="command heraldic fascia")
    for z in (14.0, 17.0, 20.0, 23.0):
        _console(f, 14.0, 12.7, z, 1.25)
    for z in (16.0, 21.5):
        _console(f, 23.5, 12.7, z, 1.5)
    for x, z in ((13, 12), (13, 27), (27, 12), (27, 27)):
        f.box(STEEL, (x, 11.35, z), (x + 1.0, 12.7, z + 1.0), bevel=0.1, label="command transfer column")
    for x in (13.5, 17.0, 20.5, 24.0, 27.5):
        _bolt_y(f, x, 12.7, 11.8)
        _bolt_y(f, x, 12.7, 28.2)
    for z in (15.0, 18.0, 21.0, 24.0):
        f.box(ORANGE, (29.95, 12.95, z), (30.3, 13.18, z + 0.65), bevel=0.04, label="command fascia light")


def _garage(m):
    f = m
    f.member("garage", parent=m.base, pads=4, faces=10)
    _plan(f, GRAPHITE, 1.15, 1.55, [(24, 12), (35, 11), (39, 14), (39, 26), (35, 29), (24, 28)], 0.1, "garage and aerospace apron")
    f.box(IVORY, (25, 1.55, 14.2), (35, 8.8, 15.2), cut=0.25, label="garage port wall")
    f.box(IVORY, (25, 1.55, 24.8), (35, 8.8, 25.8), cut=0.25, label="garage starboard wall")
    f.box(GRAPHITE, (24.2, 1.55, 15.2), (25.1, 8.8, 17), label="garage rear port jamb")
    f.box(GRAPHITE, (24.2, 1.55, 23), (25.1, 8.8, 24.8), label="garage rear starboard jamb")
    f.box(GRAPHITE, (24.2, 7.0, 17), (25.1, 8.8, 23), label="garage rear door header")
    for z0, z1 in ((15.1, 15.55), (24.45, 24.9)):
        f.box(STEEL, (26, 8.15, z0), (35.5, 8.55, z1), label="garage crane rail")
    f.box(COPPER, (30.0, 7.95, 15.4), (30.55, 8.55, 24.6), bevel=0.08, label="garage crane bridge")
    f.box(GRAPHITE, (30.08, 7.3, 19.4), (30.48, 8.0, 20.6), bevel=0.08, label="crane hoist")
    for z in (15.25, 23.65):
        for x in (26.0, 28.5, 31.0):
            f.box(SLATE, (x, 1.55, z), (x + 1.4, 3.1, z + 1.0), bevel=0.1, cut=0.15, label="service cabinet")
            f.box(DISPLAY, (x + 0.2, 2.45, z + 0.96), (x + 1.1, 2.75, z + 1.04), label="cabinet readout")
    for x, z in ((26.3, 17.0), (26.3, 22.0), (33.0, 16.0), (33.0, 23.0)):
        f.cylinder(COPPER, 1, 1.55, 3.0, z, x, 0.38, sides=10, bevel=0.08, label="service capacitor")
        f.cylinder(ALLOY, 1, 3.0, 3.16, z, x, 0.28, sides=10, label="capacitor cap")
    for z in (16.4, 18.2, 21.8, 23.6):
        f.box(PLATE, (27.0, 1.55, z), (36.8, 1.61, z + 0.18), label="bay guidance stripe")
    for x, zs in (
        (34.0, (13.0, 16.0, 24.0, 27.0)),
        (36.0, (13.0, 16.0, 24.0, 27.0)),
        (38.0, (14.4, 16.0, 24.0, 25.32)),
    ):
        for z in zs:
            f.box(ORANGE, (x, 1.55, z), (x + 0.75, 1.64, z + 0.28), bevel=0.04, label="orange apron landing light")
    for x in (27.2, 30.3, 33.4):
        f.box(GRAPHITE, (x, 8.62, 14.8), (x + 0.4, 8.8, 25.2), label="garage ceiling beam")
    for z in (16.0, 18.5, 21.0, 23.5):
        f.box(DISPLAY, (27.0, 8.58, z), (34.0, 8.8, z + 0.16), label="garage recessed ceiling light")
    for x in (26.0, 29.0, 32.0, 34.5):
        _bolt_y(f, x, 1.55, 15.0)
        _bolt_y(f, x, 1.55, 25.0)


def _reactor(m):
    f = m
    f.member("reactor", parent=m.base, pads=4, faces=8)
    f.box(GRAPHITE, (5.3, 1.15, 15.5), (14.0, 1.72, 24.5), bevel=0.14, cut=1.0, label="reactor foundation shoe")
    f.cylinder(GRAPHITE, 1, 1.72, 12.4, 20, 9.5, 4.0, sides=16, bevel=0.22, label="faceted reactor vessel")
    for y in (3.0, 6.2, 9.4):
        f.cylinder(COPPER, 1, y, y + 0.42, 20, 9.5, 4.18, sides=16, bevel=0.06, label="reactor compression band")
    f.cylinder(IVORY, 1, 12.4, 13.05, 20, 9.5, 3.45, sides=12, bevel=0.18, label="reactor cap")
    for i in range(12):
        a = i * TAU / 12
        x = 9.5 + 4.0 * cos(a)
        z = 20 + 4.0 * sin(a)
        f.tube(STEEL, (x, 2.0, z), (x, 11.9, z), 0.2, 8)
    for i in range(4):
        a = i * TAU / 4 + 0.22
        _sector(f, PLATE, 6.65, 8.55, 9.5, 20, 3.95, 4.43, a, a + 0.82, 0.05, "reactor heraldic sector")
    f.box(GRAPHITE, (4.75, 4.8, 17), (6.6, 7.0, 23), bevel=0.12, cut=0.35, label="aft reactor equipment bay")
    for z in (17.5, 19.0, 21.0, 22.5):
        f.box(ALLOY, (4.58, 5.1, z), (4.82, 6.7, z + 0.35), bevel=0.05, label="reactor exchanger fin")
    for z in (16.5, 18.5, 21.5, 23.5):
        f.tube(COPPER, (10.8, 2.0, z), (14.2, 2.0, z), 0.16, 8)
        f.tube(COPPER, (14.2, 2.0, z), (14.2, 4.0, z), 0.16, 8)
    for i in range(8):
        a = i * TAU / 8
        _bolt_y(f, 9.5 + 2.8 * cos(a), 13.05, 20 + 2.8 * sin(a), r=0.15)
    f.role = 5
    f.cylinder(DISPLAY, 1, 13.05, 13.65, 20, 9.5, 1.1, sides=12, bevel=0.12, label="reactor telemetry jewel")
    f.role = 1


def _buttress(m, name, side):
    f = m
    f.member(name, parent=m.base, pads=4, faces=10)
    z0, z1 = (2.8, 5.8) if side < 0 else (34.2, 37.2)
    zo = z0 if side < 0 else z1
    profile = [(8, 1.15), (24, 1.15), (16, 14.2), (11, 14.2)]
    _xy(f, GRAPHITE, z0, z1, profile, 0.14, "monumental wedge buttress")
    f.box(STEEL, (9.0, 1.15, z0 - 0.15), (22.5, 2.0, z1 + 0.15), bevel=0.1, cut=0.5, label="buttress foot")
    armor = [(9.7, 2.0), (21.9, 2.0), (15.5, 12.9), (12.0, 12.9)]
    if side < 0:
        _xy(f, IVORY, 2.65, 2.84, armor, 0.08, "buttress outer armor")
        _xy(f, PLATE, 2.52, 2.67, [(10.4, 4.0), (20.2, 4.0), (18.8, 6.1), (11.4, 6.1)], 0.05, "buttress team chevron")
        _diamond_z(f, GRAPHITE, 2.48, 2.69, 14.2, 9.2, 2.25, 2.0)
        _diamond_z(f, PLATE, 2.34, 2.5, 14.2, 9.2, 1.65, 1.45)
        _diamond_z(f, IVORY, 2.22, 2.36, 14.2, 9.2, 0.72, 0.66)
    else:
        _xy(f, IVORY, 37.16, 37.35, armor, 0.08, "buttress outer armor")
        _xy(f, PLATE, 37.33, 37.48, [(10.4, 4.0), (20.2, 4.0), (18.8, 6.1), (11.4, 6.1)], 0.05, "buttress team chevron")
        _diamond_z(f, GRAPHITE, 37.31, 37.52, 14.2, 9.2, 2.25, 2.0)
        _diamond_z(f, PLATE, 37.5, 37.66, 14.2, 9.2, 1.65, 1.45)
        _diamond_z(f, IVORY, 37.64, 37.78, 14.2, 9.2, 0.72, 0.66)
    for i in range(5):
        x = 10.8 + i * 1.7
        surface = 2.68 if side < 0 else 37.32
        if side < 0:
            f.box(DISPLAY, (x, 2.65, 2.56), (x + 0.22, 3.55, 2.68), label="buttress recessed light")
        else:
            f.box(DISPLAY, (x, 2.65, 37.32), (x + 0.22, 3.55, 37.44), label="buttress recessed light")
        _bolt_z(f, x, 3.9, surface, side)
        _bolt_z(f, x, 6.5, surface, side)
    zi = z1 if side < 0 else z0
    f.tube(COPPER, (22.0, 2.0, zi), (15.4, 13.1, zi), 0.16, 8)
    f.tube(STEEL, (20.7, 2.0, zi), (14.6, 12.8, zi), 0.12, 8)
    zc = (z0 + z1) * 0.5
    f.role = 5
    f.cylinder(GRAPHITE, 1, 14.2, 15.2, zc, 13.5, 0.95, sides=10, bevel=0.1, label="buttress sensor socket")
    f.cylinder(DISPLAY, 1, 15.2, 15.65, zc, 13.5, 0.58, sides=10, bevel=0.08, label="buttress sensor")
    f.role = 1
    f.tube(ALLOY, (13.5, 15.5, zc), (13.5, 17.0, zc), 0.1, 8)
    f.cylinder(ORANGE, 1, 16.9, 17.12, zc, 13.5, 0.19, sides=8, label="buttress beacon")


def _bridge(m, name, wing, side):
    f = m
    f.member(name, parent=wing, pads=4, faces=6)
    z0, z1 = (5.8, 7.2) if side < 0 else (32.8, 34.2)
    f.box(GRAPHITE, (14.8, 5.7, z0), (19.2, 6.12, z1), bevel=0.08, cut=0.2, label="buttress access bridge")
    f.box(PLATE, (15.2, 6.12, z0 + 0.15), (18.8, 6.18, z1 - 0.15), label="bridge squad stripe")
    _rail_x(f, 15.0, 19.0, 6.12, z0 + 0.15, 4)
    _rail_x(f, 15.0, 19.0, 6.12, z1 - 0.15, 4)
    f.tube(STEEL, (15.2, 5.75, z0 + 0.2), (16.4, 3.8, z0 + 0.2), 0.13, 8)
    f.tube(STEEL, (18.8, 5.75, z1 - 0.2), (17.6, 3.8, z1 - 0.2), 0.13, 8)
    for x in (15.3, 18.7):
        _bolt_y(f, x, 6.18, (z0 + z1) * 0.5)
    f.box(ORANGE, (16.4, 6.18, z0 + 0.2), (17.6, 6.26, z0 + 0.38), label="bridge threshold light")


def _roof(m):
    f = m
    f.member("roof", parent="command_deck", pads=4, faces=8)
    left = [(11.0, 15.85), (20.0, 16.9), (20.0, 17.35), (11.0, 16.3)]
    right = [(20.0, 16.9), (30.0, 15.85), (30.0, 16.3), (20.0, 17.35)]
    _xy(f, IVORY, 10.5, 29.5, left, 0.09, "port monumental roof pitch")
    _xy(f, IVORY, 10.5, 29.5, right, 0.09, "starboard monumental roof pitch")
    _xy(f, PLATE, 29.45, 29.78, left, 0.06, "forward port roof fascia")
    _xy(f, PLATE, 29.45, 29.78, right, 0.06, "forward starboard roof fascia")
    _xy(f, GRAPHITE, 10.18, 10.52, left, 0.04, "aft port roof fascia")
    _xy(f, GRAPHITE, 10.18, 10.52, right, 0.04, "aft starboard roof fascia")
    f.box(GRAPHITE, (19.45, 16.85, 10.2), (20.55, 17.58, 29.8), bevel=0.12, cut=0.18, label="roof armored spine")
    for z in (12.0, 16.5, 21.0, 25.5):
        f.box(GLASS, (19.5, 17.55, z), (20.5, 17.68, z + 2.2), bevel=0.08, cut=0.25, label="spine skylight")
    f.tube(ALLOY, (11.4, 16.35, 10.3), (11.4, 16.35, 29.7), 0.1, 8)
    f.tube(ALLOY, (29.6, 16.35, 10.3), (29.6, 16.35, 29.7), 0.1, 8)
    f.tube(COPPER, (20.0, 17.58, 10.4), (20.0, 17.58, 29.6), 0.09, 8)
    for z in (12.0, 13.0, 14.0, 15.0, 24.0, 25.0, 26.0, 27.0):
        f.box(STEEL, (17.8, 17.0, z), (19.35, 17.38, z + 0.28), bevel=0.04, label="roof exchanger fin")
    for x, y in ((13.0, 16.25), (15.5, 16.5), (23.5, 16.58), (26.0, 16.32)):
        f.box(ORANGE, (x, y, 29.68), (x + 0.8, y + 0.23, 29.88), bevel=0.04, label="roof landing light")
    for z in (11.2, 15.5, 20.0, 24.5, 28.5):
        _bolt_y(f, 19.7, 17.58, z)
        _bolt_y(f, 20.3, 17.58, z)


def _pylon(m):
    f = m
    f.member("pylon", parent="roof", pads=4, faces=8)
    f.cylinder(GRAPHITE, 1, 17.3, 18.05, 20, 20, 3.15, sides=12, bevel=0.16, label="communications pylon foot")
    f.cylinder(IVORY, 1, 18.0, 22.5, 20, 20, 1.85, sides=8, bevel=0.16, label="octagonal pylon")
    f.cylinder(GRAPHITE, 1, 22.0, 25.4, 20, 20, 1.48, sides=12, bevel=0.12, label="crown mounting hub")
    for i in range(4):
        a = pi * 0.25 + i * pi * 0.5
        p = (20 + 2.65 * cos(a), 18.0, 20 + 2.65 * sin(a))
        q = (20 + 1.25 * cos(a), 23.2, 20 + 1.25 * sin(a))
        f.tube(STEEL, p, q, 0.22, 8)
        f.tube(COPPER, (p[0] * 0.98 + 0.4, 18.1, p[2] * 0.98 + 0.4), (q[0], 22.8, q[2]), 0.08, 6)
    for z in (18.55, 21.45):
        f.box(PLATE, (19.25, 18.8, z), (20.75, 22.0, z + 0.22), bevel=0.06, label="pylon heraldic blade")
    for x in (18.55, 21.45):
        f.box(GRAPHITE, (x, 18.8, 19.25), (x + 0.22, 22.0, 20.75), bevel=0.06, label="pylon longitudinal fin")
    f.role = 5
    f.cylinder(DISPLAY, 1, 18.4, 27.9, 20, 20, 0.72, sides=12, bevel=0.08, label="primary sensor spine")
    f.cylinder(ENERGY, 1, 27.85, 28.65, 20, 20, 0.42, sides=10, bevel=0.1, label="antenna crown jewel")
    f.role = 1
    f.cylinder(ALLOY, 1, 28.6, 29.25, 20, 20, 0.15, sides=8, label="antenna needle")
    for i in range(8):
        a = i * TAU / 8
        _bolt_y(f, 20 + 2.45 * cos(a), 18.05, 20 + 2.45 * sin(a), r=0.16)


def _dish(m):
    f = m
    f.member("dish", parent="pylon", pads=4, faces=8)
    f.cylinder(GRAPHITE, 1, 22.1, 22.45, 20, 20, 3.65, sides=16, bevel=0.12, label="dish underside")
    f.role = 5
    f.cylinder(SLATE, 1, 22.4, 23.2, 20, 20, 4.5, sides=16, bevel=0.18, label="cylindrical phased array")
    f.cylinder(DISPLAY, 1, 23.2, 23.36, 20, 20, 3.72, sides=16, bevel=0.05, label="phased array luminous field")
    f.cylinder(OPTIC, 1, 23.35, 24.05, 20, 20, 1.35, sides=12, bevel=0.12, label="array central optic")
    f.role = 1
    for i in range(8):
        a = i * TAU / 8 + 0.08
        _sector(f, IVORY if i % 2 else PLATE, 23.34, 23.57, 20, 20, 1.45, 3.62, a, a + 0.55, 0.035, "array petal")
        p = (20 + 1.4 * cos(a), 23.58, 20 + 1.4 * sin(a))
        q = (20 + 4.05 * cos(a), 23.58, 20 + 4.05 * sin(a))
        f.tube(ALLOY, p, q, 0.075, 6)
    f.tube(STEEL, (20, 22.65, 20), (23.0, 20.2, 24.25), 0.28, 10)
    f.role = 5
    f.cylinder(GRAPHITE, 2, 24.05, 24.62, 23.0, 20.2, 2.35, sides=14, bevel=0.12, label="asymmetric radar sweep")
    f.cylinder(DISPLAY, 2, 24.6, 24.78, 23.0, 20.2, 1.82, sides=14, bevel=0.08, label="radar sweep face")
    f.cylinder(OPTIC, 2, 24.76, 24.94, 23.0, 20.2, 0.55, sides=10, label="radar sweep optic")
    f.role = 1
    for x, y in ((21.8, 20.9), (23.5, 21.5), (24.0, 19.4), (22.2, 18.8)):
        _bolt_z(f, x, y, 24.75, 1, mat=COPPER, r=0.11)


def _crown_blades(m):
    f = m
    f.member("crown_blades", parent="pylon", pads=4, faces=6)
    shapes = [
        [(22.0, 19.15), (26.8, 18.0), (28.0, 20.0), (26.8, 22.0), (22.0, 20.85)],
        [(19.15, 18.0), (18.0, 13.2), (20.0, 12.0), (22.0, 13.2), (20.85, 18.0)],
        [(18.0, 19.15), (13.2, 18.0), (12.0, 20.0), (13.2, 22.0), (18.0, 20.85)],
        [(19.15, 22.0), (18.0, 26.8), (20.0, 28.0), (22.0, 26.8), (20.85, 22.0)],
    ]
    ends = [(23.4, 20.0), (20.0, 16.6), (16.6, 20.0), (20.0, 23.4)]
    for i, (outline, end) in enumerate(zip(shapes, ends)):
        f.tube(STEEL, (20, 25.2, 20), (end[0], 25.2, end[1]), 0.24, 8)
        _plan(f, GRAPHITE, 24.8, 26.1, outline, 0.12, "floating crown blade")
        cx = sum(p[0] for p in outline) / len(outline)
        cz = sum(p[1] for p in outline) / len(outline)
        inset = [(cx + (x - cx) * 0.7, cz + (z - cz) * 0.7) for x, z in outline]
        _plan(f, PLATE, 26.08, 26.26, inset, 0.06, "crown blade team inset")
        tip = outline[1 if i % 2 == 0 else 2]
        f.box(ORANGE, (tip[0] - 0.28, 26.02, tip[1] - 0.28), (tip[0] + 0.28, 26.4, tip[1] + 0.28), bevel=0.07, label="crown tip light")
        f.role = 5
        f.box(DISPLAY, (cx - 0.45, 26.25, cz - 0.45), (cx + 0.45, 26.48, cz + 0.45), bevel=0.08, cut=0.12, label="blade sensor jewel")
        f.role = 1
        for j in (1, 3):
            x, z = outline[j]
            _bolt_y(f, cx + (x - cx) * 0.5, 26.26, cz + (z - cz) * 0.5, r=0.11)
        f.tube(ALLOY, (end[0], 25.25, end[1]), (cx, 26.15, cz), 0.1, 8)


def _forewalk(m):
    f = m
    f.member("forewalk", parent="atrium", pads=4, faces=6)
    f.box(GRAPHITE, (31.9, 9.0, 13.0), (34.8, 9.3, 27.0), bevel=0.08, cut=0.4, label="lobby access gallery")
    f.box(PLATE, (34.5, 9.05, 13.5), (34.85, 9.28, 26.5), label="gallery heraldic edge")
    _rail_z(f, 34.65, 13.4, 26.6, 9.3, 7)
    _rail_x(f, 32.2, 34.65, 9.3, 13.25, 3)
    _rail_x(f, 32.2, 34.65, 9.3, 26.75, 3)
    for z in (14.5, 17.0, 20.0, 23.0, 25.5):
        f.box(ORANGE, (34.45, 9.3, z), (34.72, 9.38, z + 0.55), label="gallery landing light")
    for z in (14.0, 18.0, 22.0, 26.0):
        _bolt_y(f, 32.2, 9.3, z)


def _aftwalk(m):
    f = m
    f.member("aftwalk", parent="reactor", pads=4, faces=6)
    f.box(GRAPHITE, (3.2, 5.4, 16), (5.0, 5.8, 24), bevel=0.08, cut=0.35, label="reactor service walkway")
    f.box(IVORY, (3.15, 5.48, 16.4), (3.35, 5.75, 23.6), label="aftwalk outer fascia")
    _rail_z(f, 3.35, 16.3, 23.7, 5.8, 5)
    _rail_x(f, 3.35, 5.0, 5.8, 16.2, 3)
    _rail_x(f, 3.35, 5.0, 5.8, 23.8, 3)
    for z in (17.0, 19.0, 21.0, 23.0):
        f.box(DISPLAY, (3.12, 5.55, z), (3.22, 5.72, z + 0.5), label="aftwalk recessed light")


def _gallery(m, name, wing, side):
    f = m
    f.member(name, parent=wing, pads=4, faces=6)
    z0, z1 = (5.95, 7.15) if side < 0 else (32.85, 34.05)
    f.box(GRAPHITE, (10.8, 6.0, z0), (23.8, 6.3, z1), bevel=0.06, cut=0.2, label="squad access walkway")
    f.box(IVORY, (11.1, 6.3, z0 + 0.15), (23.5, 6.36, z1 - 0.15), label="gallery walking surface")
    _rail_x(f, 11.0, 23.6, 6.3, z0 + 0.12 if side < 0 else z1 - 0.12, 7)
    for x in (12.0, 15.0, 18.0, 21.0):
        f.tube(STEEL, (x, 6.0, (z0 + z1) * 0.5), (x, 4.9, 7.2 if side < 0 else 32.8), 0.1, 8)
        f.box(ORANGE, (x, 6.36, z0 + 0.3), (x + 0.65, 6.43, z0 + 0.48), label="gallery step light")
        _bolt_y(f, x + 0.3, 6.36, z1 - 0.3)


def _sensor_loft(m):
    f = m
    f.member("sensor_loft", parent="command_deck", pads=4, faces=6)
    f.box(GRAPHITE, (11.5, 15.5, 24.5), (17.0, 16.4, 28.0), bevel=0.12, cut=0.45, label="sensor loft mounting saddle")
    f.box(IVORY, (12.0, 16.35, 24.8), (16.8, 16.75, 27.8), bevel=0.08, cut=0.35, label="sensor loft deck")
    for x in (12.5, 14.2, 15.9):
        f.tube(STEEL, (x, 16.7, 26.2), (x, 20.4, 26.2), 0.13, 8)
    f.role = 5
    for i in range(3):
        x = 12.0 + i * 1.65
        _xy(
            f,
            DISPLAY,
            25.95,
            26.45,
            [(x, 17.3), (x + 1.15, 17.3), (x + 1.45, 20.2), (x + 0.3, 20.2)],
            0.07,
            "asymmetric sensor sail",
        )
    f.cylinder(OPTIC, 0, 16.2, 17.0, 18.4, 26.2, 0.65, sides=10, bevel=0.08, label="loft ranging optic")
    f.role = 1
    f.tube(COPPER, (12.2, 16.75, 27.2), (16.4, 16.75, 27.2), 0.09, 8)
    f.tube(COPPER, (16.4, 16.75, 27.2), (16.4, 19.0, 26.4), 0.09, 8)
    for x in (12.5, 14.0, 15.5):
        _bolt_y(f, x, 16.75, 25.3)
    f.box(ORANGE, (16.4, 19.0, 26.1), (16.7, 19.35, 26.55), bevel=0.06, label="sensor loft marker")


def _portal(m):
    f = m
    f.member("portal", parent="garage", pads=4, faces=10)
    port_lower = [(1.55, 11.2), (1.55, 15.0), (10.9, 16.0), (10.9, 13.4)]
    port_upper = [(10.75, 13.36), (10.75, 15.98), (13.2, 14.0), (13.2, 12.6)]
    starboard_lower = [(1.55, 25.0), (1.55, 28.8), (10.9, 26.6), (10.9, 24.0)]
    starboard_upper = [(10.75, 24.02), (10.75, 26.64), (13.2, 27.4), (13.2, 26.0)]
    _yz(f, GRAPHITE, 32.8, 37.2, port_lower, 0.14, "port aerospace portal pier")
    _yz(f, GRAPHITE, 32.8, 37.2, port_upper, 0.14, "port aerospace portal pier cap")
    _yz(f, GRAPHITE, 32.8, 37.2, starboard_lower, 0.14, "starboard aerospace portal pier")
    _yz(f, GRAPHITE, 32.8, 37.2, starboard_upper, 0.14, "starboard aerospace portal pier cap")
    f.box(IVORY, (33.0, 10.8, 13.0), (37.2, 13.25, 27.0), bevel=0.16, cut=0.75, label="aerospace portal lintel")
    f.box(PLATE, (37.15, 11.05, 14.0), (37.48, 12.85, 26.0), bevel=0.1, cut=0.5, label="portal broad team fascia")
    for z in (12.0, 27.0):
        f.box(IVORY, (35.7, 2.0, z), (37.25, 9.8, z + 1.0), bevel=0.12, cut=0.25, label="portal pier armor")
        f.box(PLATE, (37.2, 3.0, z + 0.15), (37.45, 8.7, z + 0.85), bevel=0.06, label="portal vertical team stripe")
    _diamond_x(f, GRAPHITE, 37.44, 37.66, 11.95, 20.0, 1.65, 2.7)
    _diamond_x(f, IVORY, 37.63, 37.8, 11.95, 20.0, 1.32, 2.15)
    _diamond_x(f, PLATE, 37.77, 37.93, 11.95, 20.0, 0.82, 1.34)
    _diamond_x(f, ENERGY, 37.9, 38.02, 11.95, 20.0, 0.28, 0.45)
    for z in (14.7, 16.5, 18.3, 21.7, 23.5, 25.3):
        f.box(ORANGE, (37.44, 11.15, z), (37.62, 11.45, z + 0.55), bevel=0.05, label="portal orange landing light")
    for z in (12.82, 27.18):
        for y in (2.5, 4.5, 6.5, 8.5):
            _bolt_x(f, 37.2, y, z, 1, r=0.16)
    for i in range(7):
        y = 2.3 + i * 0.9
        f.box(STEEL, (36.95, y, 11.65), (37.25, y + 0.28, 13.0), bevel=0.04, label="portal pier cooling fin")
        f.box(STEEL, (36.95, y, 27.0), (37.25, y + 0.28, 28.35), bevel=0.04, label="portal pier cooling fin")
    f.box(DISPLAY, (34.0, 10.58, 15.0), (36.5, 10.82, 25.0), bevel=0.05, label="portal recessed soffit light")
    for x in (33.5, 35.0, 36.5):
        _bolt_y(f, x, 13.25, 14.0, r=0.15)
        _bolt_y(f, x, 13.25, 26.0, r=0.15)


def build():
    m = Model("Base", size=(40, 30, 40), mm=200, core=(16, 4, 16, 7), split=0, base="foundation", release=True)
    m.wheel_radius = 0
    m.rear_trailer = False
    m.fuel = None
    _foundation(m)
    _atrium(m)
    _wing(m, "port_wing", -1)
    _wing(m, "starboard_wing", 1)
    _command_deck(m)
    _garage(m)
    _reactor(m)
    _buttress(m, "port_buttress", -1)
    _buttress(m, "starboard_buttress", 1)
    _bridge(m, "port_bridge", "port_wing", -1)
    _bridge(m, "starboard_bridge", "starboard_wing", 1)
    _roof(m)
    _pylon(m)
    _dish(m)
    _crown_blades(m)
    _forewalk(m)
    _aftwalk(m)
    _gallery(m, "port_gallery", "port_wing", -1)
    _gallery(m, "starboard_gallery", "starboard_wing", 1)
    _sensor_loft(m)
    _portal(m)
    m.member(m.base)
    return m
