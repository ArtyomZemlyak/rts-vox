"""Mechanical part recipes for power plant buildings.

Each cuboid only names existing occupied cells inside its half-open bounds.
Permanent foundations, cores and engines stay in base; superstructure members
detach along realistic structural seams.
"""

if __package__:
    from .assembly_catalog import frame, piece
else:
    from assembly_catalog import frame, piece


def _link(g, a, b, pads, width, *, axis):
    g["links"].append([a, b, pads, width, {"axis": axis}])


def power_plant_t1():
    g = frame(0, "plinth")
    # Left housing contains Core [15, 12, 15, 25, 22, 25] and stays in plinth,
    # along with the foundation slab and central Engine cradle below y=28.
    piece(g, "R.bank", [126, 12, 10, 150, 26, 30], 4, 8, axis=1)
    piece(g, "drum", [62, 28, 12, 98, 78, 27], 4, 16, axis=1)
    for side, x0, x1 in [("L", 42, 62), ("R", 98, 120)]:
        name = side + ".lobe"
        piece(g, name, [x0, 28, 12, x1, 78, 27], 4, 10, "drum", axis=0)
        _link(g, "plinth", name, 2, 8, axis=1)
    piece(g, "crest", [54, 78, 15, 108, 90, 25], 4, 8, "drum", axis=1)
    return [g]


def power_plant_t2():
    g = frame(0, "plinth")
    # Foundation, left Core pod, Engine base, lower deck and central mast up to
    # y=123 stay in plinth. Four slanted struts brace the upper collector deck.
    piece(g, "upper.deck", [75, 123, 14, 168, 132, 108], 4, 16, axis=1)
    piece(g, "spire", [111, 132, 50, 129, 177, 70], 4, 12, "upper.deck", axis=1)
    sides_x = [("L", (33, 72), (57, 96)), ("R", (171, 210), (147, 186))]
    sides_z = [("F", 24, 34), ("B", 86, 96)]
    for z_tag, z0, z1 in sides_z:
        for x_tag, lo_x, hi_x in sides_x:
            name = z_tag + x_tag + ".strut"
            piece(g, name, [lo_x[0], 30, z0, lo_x[1], 75, z1], 2, 10, axis=1)
            g["parts"][name].append([hi_x[0], 75, z0, hi_x[1], 123, z1])
            _link(g, name, "upper.deck", 2, 6, axis=1)
    return [g]


def power_plant_t3():
    g = frame(0, "reactor")
    # Base plinth, central Core/Engine shaft, both collar decks and lower/mid
    # buttress tiers stay in reactor. Upper cardinal radiator fins and the top
    # emitter assembly detach above the upper collar (y=102) and shaft (y=147).
    fins = [
        ("W.fin", [36, 102, 90, 87, 147, 114]),
        ("E.fin", [117, 102, 90, 165, 147, 114]),
        ("N.fin", [90, 102, 36, 114, 147, 87]),
        ("S.fin", [90, 102, 117, 114, 147, 165]),
    ]
    for name, box in fins:
        piece(g, name, box, 4, 12, axis=1)
    piece(g, "emitter", [90, 147, 90, 111, 185, 111], 4, 14, axis=1)
    return [g]


def recipes():
    return {
        "PowerPlantT1": power_plant_t1(),
        "PowerPlantT2": power_plant_t2(),
        "PowerPlantT3": power_plant_t3(),
    }
