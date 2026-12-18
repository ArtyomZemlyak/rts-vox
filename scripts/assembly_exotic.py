"""Mechanical part recipes for exotic industrial machines.

Each cuboid only names the existing occupied cells inside its half-open bounds.
All recipes keep cores inside the root base and leave moving frames untouched.
"""

if __package__:
    from .assembly_catalog import frame, piece
else:
    from assembly_catalog import frame, piece


def pryaha():
    hull = frame(0, "chassis")
    hull["release_base"] = True
    for name, z0, z1 in [("L.bogie", 13, 23), ("mid.bogie", 37, 47), ("R.bogie", 61, 71)]:
        piece(hull, name, [0, 0, z0, 56, 10, z1], 2, 8, axis=1)
    for name, z0, z1 in [("L.arch", 0, 42), ("R.arch", 42, 84)]:
        piece(hull, name, [0, 35, z0, 56, 50, z1], 2, 8, axis=1)
    return [hull]


def kupel():
    bell = frame(0, "bell")
    bell["release_base"] = True
    piece(bell, "crown", [20, 39, 0, 56, 58, 68], 4, 6, axis=1)
    for xname, x0, x1 in [("aft", 0, 38), ("fore", 38, 76)]:
        for zname, z0, z1 in [("L", 0, 34), ("R", 34, 68)]:
            piece(bell, f"{xname}.{zname}.foot", [x0, 0, z0, x1, 12, z1], 2, 10, axis=1)
    return [bell]


def crawler():
    hull = frame(0, "chassis")
    hull["release_base"] = True
    piece(hull, "cutter", [140, 0, 0, 184, 52, 80], 3, 8, axis=0)
    for xname, x0, x1 in [("aft", 40, 80), ("fore", 100, 140)]:
        for zname, z0, z1 in [("L", 0, 40), ("R", 40, 80)]:
            piece(hull, f"{xname}.{zname}.track", [x0, 0, z0, x1, 14, z1], 2, 12, axis=1)
    return [hull]


def skoba():
    spine = frame(0, "spine")
    spine["release_base"] = True
    for side, z0, z1 in [("L", 0, 26), ("R", 36, 62)]:
        prong = f"{side}.prong"
        piece(spine, prong, [12, 0, z0, 124, 24, z1], 2, 4, axis=0)
        piece(spine, f"{side}.jaw", [0, 0, z0, 12, 24, z1], 2, 4, prong, axis=0)
    return [spine]


def recipes():
    return {
        "PryahaT4": pryaha(),
        "KupelT4": kupel(),
        "Crawler": crawler(),
        "SkobaDrone": skoba(),
    }
