"""Root-hull mechanical part recipes for legged units.

Only frame 0 is partitioned; moving leg frames stay untouched on the native rig.
"""

if __package__:
    from .assembly_catalog import frame, piece
else:
    from assembly_catalog import frame, piece


def strider():
    hull = frame(0, "chassis")
    hull["release_base"] = True
    piece(hull, "crown", [0, 38, 0, 31, 50, 40], 3, 6, axis=1)
    for side, z0, z1 in [("L", 0, 20), ("R", 20, 40)]:
        piece(hull, side + ".gun", [31, 38, z0, 40, 50, z1], 2, 4, "crown", axis=0)
        piece(hull, side + ".pack", [0, 0, z0, 6, 38, z1], 2, 4, axis=0)
    return [hull]


def spider():
    hull = frame(0, "carapace")
    hull["release_base"] = True
    # Keep the rear abdomen cooling ribs (x < 29, y = 40..42) on the lower hull
    # and attach the protruding cannon ring lug (x = 82..83, y = 39) to the
    # cannon so neither side splits off loose islands across y = 40.
    piece(hull, "crown", [29, 40, 0, 70, 52, 80], 4, 8, axis=1)
    piece(hull, "cannon", [70, 40, 0, 88, 52, 80], 3, 6, "crown", axis=0)
    hull["parts"]["cannon"].append([81, 39, 0, 88, 40, 80])
    piece(hull, "aft", [0, 0, 0, 26, 52, 80], 3, 8, axis=0)
    piece(hull, "prow", [72, 0, 0, 81, 40, 80], 2, 8, axis=0)
    return [hull]


def walker04():
    hull = frame(0, "chassis")
    hull["release_base"] = True
    piece(hull, "spire", [0, 35, 0, 80, 72, 80], 4, 6, axis=1)
    piece(hull, "cap", [0, 72, 0, 80, 76, 80], 2, 6, "spire", axis=1)
    piece(hull, "cowl", [46, 24, 0, 80, 35, 80], 2, 8, axis=0)
    return [hull]


def commander():
    hull = frame(0, "chassis")
    hull["release_base"] = True
    piece(hull, "crown", [0, 68, 54, 144, 84, 92], 4, 8, axis=1)
    piece(hull, "head", [0, 84, 54, 144, 94, 92], 2, 8, "crown", axis=1)
    for side, z0, z1 in [("L", 0, 54), ("R", 92, 144)]:
        piece(hull, side + ".pod", [0, 68, z0, 144, 94, z1], 3, 8, "crown", axis=2)
    return [hull]


def recipes():
    return {
        "Strider": strider(),
        "Spider": spider(),
        "Walker04": walker04(),
        "Commander": commander(),
    }
