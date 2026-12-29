"""Map-independent physical building parts. Dimensions and coordinates are dm.

Ordered half-open boxes are the recipe. Air operations cut the preceding solid.
Local XZ starts at the footprint minimum, local Y=0 is the supporting grade.
"""
import re


def asset(name, family, source, items):
    """Normalize XZ only. Recessed foundations retain negative local Y."""
    items = [list(row) for row in items]
    if not items:
        raise ValueError("empty part")
    for row in items:
        if len(row) != 8 or any(type(n) is not int for n in row[:7]):
            raise ValueError("expected integer block bounds and material")
        if any(row[i] >= row[i+3] for i in range(3)) or row[6] < 0:
            raise ValueError("invalid half-open block")
        if row[7] is not None and (not row[6] or not isinstance(row[7], str) or not row[7]):
            raise ValueError("invalid owner or owner assigned to air")
    lo = [min(r[i] for r in items) for i in range(3)]
    size = [max(r[i+3] for r in items) - lo[i] for i in range(3)]
    for row in items:
        for i in (0, 2):
            row[i] -= lo[i]
            row[i+3] -= lo[i]
    return dict(name=name, family=family, source=source, size=size, items=items)


# The engine derives these modules' poses from the footprint, exterior faces,
# roof stack and tree group. Explicitly turned profiles already encode yaw.
_AUTO = frozenset(("stone", "deck", "wall_plain", "hangar", "masonry", "zinc",
                   "window", "door", "frame", "rail", "pier", "pine"))
_PROFILE = re.compile(r"((?:crag|shore|arc|fab)_[a-z0-9_]+_q)([0-3])")


def _turn(owner, yaw):
    if owner is None or not yaw or owner in _AUTO:
        return owner
    match = _PROFILE.fullmatch(owner)
    if not match:
        raise ValueError(f"no rotation defined for {owner!r}")
    return match[1] + str((int(match[2]) + yaw) % 4)


def stamp(asset, x, z, y, yaw=0, scale=1):
    """Return fresh ordered world rows. Yaw 1 carries local +X to world +Z.

    The integer floor of the rotated, scaled XZ centre is (x,z). Y remains
    the working grade even if the first operation lays a buried apron.
    """
    if any(type(v) is not int for v in (x, z, y, yaw, scale)):
        raise ValueError("expected integer centre, grade, yaw and scale")
    if not 0 <= yaw < 4 or not 1 <= scale <= 3:
        raise ValueError("yaw must be 0..3 and scale 1..3")
    width, _, depth = asset["size"]
    dx, dz = (depth, width) if yaw % 2 else (width, depth)
    ox, oz = x - (dx * scale)//2, z - (dz * scale)//2
    rows = []
    for a, b, c, u, v, w, material, owner in asset["items"]:
        d, span = depth, width
        for _ in range(yaw):
            a, c, u, w = d-w, a, d-c, u
            d, span = span, d
        rows.append([ox+a*scale, y+b*scale, oz+c*scale,
                     ox+u*scale, y+v*scale, oz+w*scale, material, _turn(owner, yaw)])
    return rows


def firing_pad():
    # Three separately destructible pours, with two 100 mm joints.
    return asset("Огневая позиция · плиты", "decoration", "v2", [
        [-72, -5, 0, -19, 0, 75, 2, "stone"],
        [-18, -5, 0, 18, 0, 75, 2, "deck"],
        [19, -5, 0, 72, 0, 75, 2, "stone"],
    ])


def range_wall():
    return asset("Тир · разделительная стена", "wall", "v2", [
        [-6, 0, 1, 6, 23, 111, 2, "wall_plain"],
        [-7, 23, 0, 7, 26, 112, 3, "frame"],
    ])


def wall():
    return asset("Бетонная ограда с поручнем", "wall", "v2", [
        [0, 0, 0, 72, 25, 10, 2, "wall_plain"],
        [0, 25, 0, 72, 28, 10, 3, "rail"],
    ])


def casemate():
    return asset("Тир · броневой каземат", "building", "v2", [
        [-48, 0, 0, 48, 38, 66, 2, "wall_plain"],
        [-38, 4, 10, 38, 38, 56, 0, None],
        [-24, 4, -5, 24, 32, 0, 3, "door"],
        [-33, 32, -7, 33, 36, 0, 3, "frame"],
        [-53, 38, -6, 53, 47, 70, 2, "stone"],
        [-45, 47, 2, 45, 51, 62, 2, "stone"],
        [-55, 0, -18, -47, 27, 4, 2, "pier"],
        [47, 0, -18, 55, 27, 4, 2, "pier"],
    ])


def watchtower():
    return asset("Наблюдательная башня с антенной", "building", "v2", [
        [-50, 0, -65, 50, 65, 65, 2, "masonry"],
        [-43, 4, -58, 43, 62, 58, 0, None],
        [-22, 0, -68, 6, 36, -65, 3, "door"],
        [-56, 65, -71, 56, 71, 71, 3, "zinc"],
        [-34, 71, -15, 34, 106, 53, 2, "wall_plain"],
        [-44, 106, -25, 44, 111, 63, 3, "frame"],
        [-40, 111, -21, 40, 135, 59, 4, "window"],
        [-48, 135, -29, 48, 141, 67, 3, "zinc"],
        [-30, 141, 45, -26, 182, 49, 3, "rail"],
        [-40, 170, 44, -16, 173, 50, 3, "frame"],
    ])


def hangar(h):
    # Grade cuts are ordered BEFORE the lintel, reveals and clerestory.
    # All three consecutive roof tiers contribute to the engine roof group.
    label = {72: "Высокий ангар", 58: "Ремонтный ангар"}[h]
    rows = [
        [-6, -4, -124, 174, 0, 154, 2, "deck"],
        [0, 0, 0, 168, h, 148, 3, "hangar"],
        [6, 0, 6, 162, h, 142, 0, None],
        [42, 0, 0, 126, 46, 6, 0, None],
        [36, 46, -4, 132, 52, 0, 3, "frame"],
        [36, 0, -4, 42, 46, 0, 3, "frame"],
        [126, 0, -4, 132, 46, 0, 3, "frame"],
        [12, h-6, -2, 156, h-1, 0, 4, "window"],
    ]
    for i in range(3):
        rows.append([-5+24*i, h+6*i, -6, 173-24*i, h+6*i+6, 154, 3, "zinc"])
    return asset(label, "building", "v2", rows)


def pine(h):
    """Contiguous stem and crown tiers are one wind, LOD and fracture group."""
    if type(h) is not int or h < 16:
        raise ValueError("pine needs a positive crown and trunk")
    stem, r = h*4//10, h*27//100
    rows = [[-2, 0, -2, 2, stem, 2, 5, "pine"]]
    for low, high, radius in ((stem, h*7//10, r),
                              (h*7//10, h*9//10, r*4//5),
                              (h*9//10, h, r//2)):
        rows.append([-radius, low, -radius, radius, high, radius, 4, "pine"])
    return asset(f"Сосна · {h//10},{h%10} м", "tree", "v2", rows)


def catalog():
    """Fresh independent JSON parts. Source labels are provenance only."""
    return {
        "field_casemate": casemate(),
        "field_range_wall": range_wall(),
        "field_firing_pad": firing_pad(),
        "field_wall": wall(),
        "field_watchtower": watchtower(),
        "field_hangar_high": hangar(72),
        "field_hangar_low": hangar(58),
        **{f"field_pine_{h}": pine(h) for h in (47, 56, 68)},
    }
