"""Mechanical part recipes. No geometry, materials or balancing values live here.

Each cuboid only names the existing occupied cells inside its half-open bounds.
A link specifies pad count and faces per pad. The baker finds their coordinates.
"""


def frame(i, base, mount=0):
    entry = {"frame": i, "base": base, "parts": {}, "links": []}
    if isinstance(mount, tuple):
        pads, faces = mount
        entry["socket"] = {"pads": pads, "faces": faces}
    elif mount:
        entry["socket"] = {"pads": 1, "faces": mount}
    return entry


def piece(g, name, box, pads, width, parent=None, *, axis=None, radial=False, hold=None):
    g["parts"][name] = [box]
    options = {}
    if axis is not None:
        options["axis"] = axis
    if radial:
        options["radial"] = True
    if hold is not None:
        options["hold"] = hold
    g["links"].append([parent or g["base"], name, pads, width, options])


def head(g, size, split, pads=2, faces=4, *, hold=None):
    x, y, z = size
    if 0 < split < y:
        g["release_base"] = True
        piece(g, "crown", [0, split, 0, x, y, z], pads, faces, axis=1, hold=hold)


def meridian():
    hull = frame(0, "chassis")
    head(hull, (38, 30, 28), 18)
    out = [hull]
    for i, side in enumerate(("aft.L", "fore.L", "aft.R", "fore.R"), 1):
        wheel = frame(i, side + ".rim", (2, 6))
        wheel["parts"][side + ".hub"] = [[4, 4, 0, 10, 10, 4]]
        wheel["links"].append([side + ".hub", side + ".rim", 4, 2, {"radial": True}])
        wheel["socket"]["member"] = side + ".hub"
        wheel["drive"] = [side + ".rim"]
        out.append(wheel)
    return out


def fumarole():
    fore = frame(0, "fore")
    head(fore, (50, 30, 38), 23)
    aft = frame(1, "aft", (4, 5))
    for g, x0, x1 in [(fore, 25, 50), (aft, 0, 25)]:
        g["drive"] = []
        for side, lo, hi in [("L", 0, 7), ("R", 31, 38)]:
            label = g["base"] + "." + side
            inner = (lo + 2, hi) if lo == 0 else (lo, hi - 2)
            cap = (lo, lo + 2) if lo == 0 else (hi - 2, hi)
            mount = label + ".bogie"
            piece(g, mount, [x0, 2, inner[0], x1, 10, inner[1]], 2, 5, axis=2)
            piece(g, label + ".tread", [x0, 0, lo, x1, 2, hi], 3, 3, mount)
            piece(g, label + ".fairing", [x0, 2, cap[0], x1, 10, cap[1]], 2, 3, mount)
            g["drive"].append(label + ".tread")
    return [fore, aft]


def iris():
    core = frame(0, "carapace")
    head(core, (42, 43, 42), 35)
    out = [core]
    for i, side in enumerate(("aft.L", "fore.L", "aft.R", "fore.R")):
        for j, label in enumerate(("upper", "lower", "foot")):
            out.append(frame(1 + i * 3 + j, side + "." + label, (2, 8)))
    return out


def tank():
    hull = frame(0, "chassis")
    head(hull, (60, 30, 30), 18, 4, 8)
    for side, lo, hi in [("L", 0, 7), ("R", 23, 30)]:
        bogie = side + ".bogie"
        piece(hull, bogie, [0, 3, lo, 60, 10, hi], 2, 6, axis=2)
        piece(hull, side + ".tread", [0, 0, lo, 60, 3, hi], 3, 4, bogie)
    return [hull]


def factory(height):
    floor = frame(0, "hall")
    # The roof over the actual open span can fall into the hall. The shop
    # floor, side rails and equipment block behind x=56 are not part of it.
    edge = {26: 18, 31: 16, 45: 10, 55: 9}[height]
    for side, lo, hi in [("L", 0, edge), ("R", 60 - edge, 60)]:
        piece(floor, side + ".wall", [0, 4, lo, 56, height, hi], 3, 10, axis=1)
    piece(floor, "roof", [0, 4, edge, 56, height, 60 - edge], 2, 10, "L.wall", axis=2)
    floor["links"].append(["R.wall", "roof", 2, 10, {"axis": 2}])
    return [floor]


def turret(size, split):
    g = frame(0, "plinth")
    head(g, size, split, 3, 6)
    x, _y, z = size
    for side, a, b in [("L", 0, z // 4), ("R", z - z // 4, z)]:
        piece(g, side + ".foot", [0, 0, a, x, split, b], 2, 6)
    return [g]


EXTENSION_MODULES = (
    "assembly_tracked",
    "assembly_legs",
    "assembly_exotic",
    "assembly_utilities",
    "assembly_power",
)


# Stock seam hold policy: integer percent of seam pins required to hold a part,
# rounded to nearest half-to-even and clamped to [2, pins] when pins > 3.
# Tune a band percent, move a role between bands, or set hold=N on a link.
DEFAULT_HOLD_PERCENT = 34
HOLD_BANDS = (
    # Heavy load-bearing walls
    (40, ("wall",)),
    # Primary structure, roofs, heavy weapons and running gear mounts
    (38, (
        "arch", "barrel", "bogie", "cannon", "crown", "deck", "foot",
        "gun", "pontoon", "rim", "roof", "silo", "tower",
    )),
    # Secondary structural bays, drums, prows and bracing
    (36, ("bay", "drum", "outrigger", "prow", "strut")),
    # Standard modules, heads, emitters and tracks (default band)
    (34, (
        "aft", "crest", "cutter", "emitter", "head",
        "jaw", "lobe", "prong", "track", "tread",
    )),
    # Light covers, fairings, packs and pods
    (30, ("bank", "cowl", "fairing", "housing", "pack", "pod", "skirt", "spire")),
    # Detachable trim, caps, fins and hatches
    (28, ("cap", "fin", "hatch")),
)
ROLE_HOLD_PERCENT = {
    role: pct for pct, roles in HOLD_BANDS for role in roles
}


def _stock_hold(pin_count, child_name):
    if pin_count <= 3:
        return 1
    role = child_name.rsplit(".", 1)[-1]
    pct = ROLE_HOLD_PERCENT.get(role, DEFAULT_HOLD_PERCENT)
    q, r = divmod(pin_count * pct, 100)
    if r > 50 or (r == 50 and (q & 1)):
        q += 1
    return min(pin_count, max(2, q))


def _apply_stock_holds(entries):
    out = {}
    for kind, recipe in entries.items():
        frames = []
        for src in recipe:
            entry = dict(src)
            links = []
            for link in src.get("links", []):
                a, b, pads, width = link[:4]
                opts = dict(link[4]) if len(link) == 5 else {}
                if "hold" not in opts:
                    hold = _stock_hold(pads * width, b)
                    if hold > 1:
                        opts["hold"] = hold
                if opts:
                    links.append([a, b, pads, width, opts])
                else:
                    links.append([a, b, pads, width])
            entry["links"] = links
            frames.append(entry)
        out[kind] = frames
    return out


def _load_extension(module_name):
    import importlib

    if __package__:
        return importlib.import_module(f".{module_name}", __package__)
    return importlib.import_module(module_name)


def catalog():
    entries = {
        "Meridian": meridian(),
        "Fumarole": fumarole(),
        "Iris": iris(),
        "Tank": tank(),
        "TurretT1": turret((36, 30, 36), 13),
        "TurretT2": turret((48, 42, 48), 17),
        **{f"KilFactoryT{i}": factory(h) for i, h in enumerate([26, 31, 45, 55], 1)},
    }
    for module_name in EXTENSION_MODULES:
        module = _load_extension(module_name)
        extra = module.recipes()
        if not isinstance(extra, dict):
            raise TypeError(f"{module_name}.recipes() must return a dict")
        for kind, recipe in extra.items():
            if not isinstance(kind, str) or not kind:
                raise ValueError(f"invalid assembly kind {kind!r} in {module_name}")
            if kind in entries:
                raise ValueError(f"duplicate assembly recipe {kind!r} in {module_name}")
            entries[kind] = recipe
    return _apply_stock_holds(entries)


def registration(pack_hash):
    """Reuse detailed links only for an exact game registration, never by filename."""
    if not isinstance(pack_hash, str) or not pack_hash.strip():
        return None
    import json
    from pathlib import Path

    root = Path(__file__).resolve().parents[1] / "data" / "asset-studio" / "fleet"
    for name in ("meridian", "iris", "fumarole"):
        f = root / name / "binding.json"
        if not f.is_file():
            continue
        data = json.loads(f.read_bytes())
        if isinstance(data, dict):
            stored = data.get("pack_sha256")
            if isinstance(stored, str) and stored.strip() and stored == pack_hash:
                return catalog()[name.capitalize()]
    return None
