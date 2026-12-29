"""Place Studio tree profiles using the published conifer recipes and owners.

The map stores no item ID, only an ordered stem and crown tiers. Match
every edge, material and owner before opting an old pine into a new form.
"""

from functools import lru_cache

if __package__:
    from . import studio_models
    from .world_recipes import conifers
else:
    import studio_models
    from world_recipes import conifers


# An open older pine, low-skirt fir, and compact edge-grown sapling.
PROFILES = {"default": "range_veteran", "fir": "range_fir", "young": "pine_edge"}
_PARTS = {"range_veteran": (2, 0), "range_fir": (1, 0), "pine_edge": (0, 1)}
PARTS = {key + suffix: (args, level)
         for key, args in _PARTS.items()
         for level, suffix in enumerate((*conifers.SUFFIX, "_limbs"))}


def vertices(key):
    (form, variant), level = PARTS[key]
    if level == 3:
        return conifers.stems(form, variant)
    return conifers.pine(level, form, variant)


@lru_cache(maxsize=1)
def templates():
    """Origin at minimum stem corner. Reflect any change to the physical source."""
    result = {}
    for variant, name in PROFILES.items():
        parts = studio_models.source("pine", variant)["parts"]
        origin = parts[0]["min"]
        if len(parts) != 4 or any(p["owner"] != "pine" for p in parts):
            raise ValueError("expected one solid pine stem and three crown tiers")
        rows = tuple(tuple(x-y for side in ("min", "max")
                           for x, y in zip(part[side], origin, strict=True))
                     + ({"wood": 5, "foliage": 4}[part["material"]],) for part in parts)
        if rows in result.values() or tuple(row[6] for row in rows) != (5, 4, 4, 4):
            raise ValueError("ambiguous conifer template")
        result[name] = rows
    return result


def growth(x, z):
    if __package__:
        from . import studio_sites as sites
    else:
        import studio_sites as sites
    _, _, seed = sites._site(x//sites._STEP, z//sites._STEP)
    return 88 + sites._mix(seed ^ 0x63d83595) % 25


def match(rows, start=0):
    group = rows[start:start+4]
    if len(group) != 4 or any(len(r) < 8 or r[7] != "pine" for r in group):
        return None
    if start+4 < len(rows) and tuple(rows[start+4][6:8]) == (4, "pine"):
        return None
    root = group[0]
    scale, remainder = divmod(root[3]-root[0], 4)
    if remainder or scale not in (1, 2, 3):
        return None
    def exact(percent):
        def delta(i, value):
            raw = scale * value
            return (raw * percent + 50)//100 if i % 3 == 1 else raw

        for name, template in templates().items():
            if all(r[6] == ref[6] and all(r[i] == root[i % 3]+delta(i, ref[i]) for i in range(6))
                   for r, ref in zip(group, template, strict=True)):
                return name
        return None

    result = exact(100)
    if result is None and scale == 1:
        result = exact(growth(root[0]+2, root[2]+2))
    return result
