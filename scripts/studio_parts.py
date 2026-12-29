"""Standalone world props, for any Studio map. No layout or map files are read.

catalog() returns fresh JSON objects. Coordinates and size are integer dm.
stamp(part, x, z, y, yaw=0, scale=1) preserves the recipe operation order.
"""
if __package__:
    from . import studio_library as library
    from .world_recipes import field_parts
else:
    import studio_library as library
    from world_recipes import field_parts


stamp = field_parts.stamp
__all__ = ("catalog", "stamp")


# Use the actual model builders, material conversion and owners. This table
# only selects placeable objects and gives the browser localised variant names.
_GROUPS = {
    "rock": ("crag", "erratic"),
    "tree": ("pine",),
    "plant": ("windfall",),
    "bank": ("bank", "jetty", "breakwater"),
    "wall": ("wall", "gate", "corner"),
    "building": ("hangar", "tower", "relay"),
    "industry": ("cistern", "gantry", "conduit", "hopper", "platform"),
    "decoration": ("bridge", "pallet", "signal", "buffer"),
}
_VARIANTS = {
    "ore": "с рудой", "weathered": "выветренный", "split": "расколотый",
    "flat": "плоский", "fir": "плотная крона", "young": "молодая",
    "snag": "со сломанным стволом", "shingle": "галька", "basalt": "базальт",
    "fender": "с отбойниками", "twin": "парный", "loaded": "с грузом",
    "elbow": "поворот", "stack": "штабель", "sealed": "с воротами",
    "array": "антенная решётка", "slit": "бойница", "glass": "остекление",
    "closed": "закрытые", "beacon": "маяк", "open": "без ограждения",
    "shelter": "с навесом", "cargo": "груз", "double": "двойной",
    "reinforced": "усиленный", "empty": "пустой",
}


def _studio_part(key, variant, family, solids):
    shape = library.model(key, variant=variant)
    if shape["type"] != "object":
        raise ValueError(f"{key} needs a body, not a static prop")
    # Reuse Studio's glass -> vitrified, ore -> ferrite conversion. Relative
    # bounds are already normalised by studio_models.source at unit scale.
    obj = library._asset(key, shape, (0, 0, 0), True)
    items = [
        [*p["min"], *p["max"], solids[p["material"]], q.get("owner")]
        for p, q in zip(obj["parts"], shape["parts"], strict=True)
    ]
    name = library.MODELS[key][0]["title"]
    if variant != "default":
        name += " · " + _VARIANTS[variant]
    part = field_parts.asset(name, family, "studio", items)
    if part["size"] != shape["size"]:
        raise ValueError(f"physical bounds changed for {key}/{variant}")
    return part


def catalog(scene=None, owners=None):
    """Asset identities, geometry and availability never depend on the caller's map.

    scene and owners are accepted for project adapters. No world fingerprint,
    block indices or scene-specific fields participate in the catalogue.
    """
    parts = field_parts.catalog()
    solids = library._local("asset-studio").SOLIDS
    for family, keys in _GROUPS.items():
        for key in keys:
            for variant in library.MODELS[key][0]["variants"]:
                suffix = "" if variant == "default" else "_" + variant
                parts["studio_" + key + suffix] = _studio_part(key, variant, family, solids)
    return parts
