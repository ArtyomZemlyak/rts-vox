"""Mechanical part recipes for utility buildings and artillery turrets.

Each cuboid only names the existing occupied cells inside its half-open bounds.
"""

if __package__:
    from .assembly_catalog import frame, piece
else:
    from assembly_catalog import frame, piece


def _perimeter(g, size, y1, inner, suffix, side_pads, end_pads, width):
    x, _y, z = size
    x0, x1, z0, z1 = inner
    for side, lo, hi in [("L", 0, z0), ("R", z1, z)]:
        piece(g, f"{side}.{suffix}", [0, 0, lo, x, y1, hi], side_pads, width, axis=2)
    for end, lo, hi in [("aft", 0, x0), ("fore", x1, x)]:
        piece(g, f"{end}.{suffix}", [lo, 0, z0, hi, y1, z1], end_pads, width, axis=0)


def base():
    g = frame(0, "bunker")
    piece(g, "tower", [0, 41, 0, 80, 58, 80], 4, 12, axis=1)
    _perimeter(g, (80, 58, 80), 6, (7, 73, 7, 73), "skirt", 3, 3, 8)
    return [g]


def nuclear_silo():
    g = frame(0, "bunker")
    piece(g, "silo", [20, 22, 20, 44, 72, 44], 4, 12, axis=1)
    piece(g, "housing", [0, 22, 0, 18, 38, 24], 2, 10, axis=1)
    _perimeter(g, (64, 72, 64), 9, (7, 57, 7, 57), "rim", 3, 3, 8)
    return [g]


def greben_storage():
    g = frame(0, "foundation")
    for side, z0, z1 in [("L", 0, 40), ("R", 40, 80)]:
        piece(g, f"{side}.bay", [40, 24, z0, 176, 104, z1], 4, 16, axis=1)
        piece(g, f"{side}.hatch", [0, 24, z0, 40, 104, z1], 3, 10, axis=1)
    for side, z0, z1 in [("L", 0, 4), ("R", 76, 80)]:
        piece(g, f"{side}.rim", [40, 0, z0, 176, 24, z1], 4, 10, axis=2)
    return [g]


def artillery_turret_t2():
    g = frame(0, "plinth")
    g["release_base"] = True
    piece(g, "crown", [0, 18, 0, 46, 40, 40], 4, 8, axis=1)
    g["parts"]["crown"].extend(
        [
            [46, 18, 0, 60, 22, 40],
            [46, 22, 0, 60, 40, 15],
            [46, 22, 25, 60, 40, 40],
        ]
    )
    piece(g, "barrel", [46, 22, 15, 60, 40, 25], 2, 8, "crown", axis=0)
    _perimeter(g, (60, 40, 40), 7, (7, 49, 6, 34), "foot", 3, 2, 6)
    return [g]


def artillery_turret_t3():
    g = frame(0, "plinth")
    g["release_base"] = True
    piece(g, "crown", [41, 17, 13, 71, 19, 43], 4, 8, axis=1)
    for end, x0, x1 in [("aft", 0, 48), ("fore", 64, 112)]:
        for side, z0, z1 in [("L", 0, 19), ("R", 37, 56)]:
            piece(g, f"{end}.{side}.foot", [x0, 0, z0, x1, 5, z1], 2, 8)
    for side, outer, inner in [
        ("L", (0, 10), (10, 13)),
        ("R", (46, 56), (43, 46)),
    ]:
        name = f"{side}.pack"
        piece(g, name, [0, 9, outer[0], 112, 19, outer[1]], 2, 8, axis=2)
        g["parts"][name].extend(
            [
                [0, 9, inner[0], 112, 12, inner[1]],
                [0, 15, inner[0], 112, 19, inner[1]],
                [0, 12, inner[0], 52, 15, inner[1]],
                [60, 12, inner[0], 112, 15, inner[1]],
            ]
        )
    piece(g, "aft.pack", [0, 9, 13, 38, 19, 43], 2, 8, axis=0)
    g["parts"]["aft.pack"].extend(
        [
            [38, 9, 13, 41, 12, 43],
            [38, 15, 13, 41, 19, 43],
            [38, 12, 13, 41, 15, 24],
            [38, 12, 32, 41, 15, 43],
        ]
    )
    piece(g, "fore.pack", [71, 9, 13, 112, 19, 43], 2, 8, axis=0)
    return [g]


def recipes():
    return {
        "Base": base(),
        "NuclearSilo": nuclear_silo(),
        "GrebenStorage": greben_storage(),
        "ArtilleryTurretT2": artillery_turret_t2(),
        "ArtilleryTurretT3": artillery_turret_t3(),
    }
