"""Mechanical part recipes for tracked and pontoon combat vehicles.

Each cuboid only names existing occupied cells inside its half-open bounds.
"""

if __package__:
    from .assembly_catalog import frame, head, piece
else:
    from assembly_catalog import frame, head, piece


def _tracked(size, split, crown_pads, sides, tread_y, bogie_y, bogie_pads, tread_pads):
    hull = frame(0, "chassis")
    x = size[0]
    head(hull, size, split, *crown_pads)
    for side, lo, hi in sides:
        bogie = side + ".bogie"
        piece(hull, bogie, [0, tread_y, lo, x, bogie_y, hi], *bogie_pads, axis=2)
        piece(hull, side + ".tread", [0, 0, lo, x, tread_y, hi], *tread_pads, bogie, axis=1)
    return [hull]


def lightning_tank():
    return _tracked(
        (96, 60, 54),
        24,
        (4, 10),
        [("L", 0, 12), ("R", 42, 54)],
        3,
        13,
        (3, 8),
        (3, 8),
    )


def eidolon_tank():
    hull = frame(0, "chassis")
    hull["release_base"] = True
    # Exclude the outer upper pontoon fairings (z<10 and z>=44) from the turret crown.
    piece(hull, "crown", [0, 14, 10, 72, 28, 44], 4, 8, axis=1)
    for side, lo, hi in [("L", 0, 10), ("R", 44, 54)]:
        piece(hull, side + ".pontoon", [0, 0, lo, 72, 28, hi], 3, 6, axis=2)
    return [hull]


def artillery():
    return _tracked(
        (60, 32, 30),
        16,
        (4, 8),
        [("L", 0, 7), ("R", 23, 30)],
        2,
        12,
        (3, 6),
        (3, 6),
    )


def razlom_t3():
    hull = frame(0, "chassis")
    # Core occupies y=[2, 10), one step above turret_y=9, so split the upper wave at y=10.
    head(hull, (48, 24, 48), 10, 4, 8)
    for end, x0, x1 in [("aft", 0, 24), ("fore", 24, 48)]:
        for side, z0, z1 in [("L", 0, 11), ("R", 38, 48)]:
            piece(hull, f"{end}.{side}.outrigger", [x0, 0, z0, x1, 10, z1], 2, 6, axis=2)
    return [hull]


def recipes():
    return {
        "LightningTank": lightning_tank(),
        "EidolonTank": eidolon_tank(),
        "Artillery": artillery(),
        "ArtilleryT2": artillery(),
        "RazlomT3": razlom_t3(),
    }
