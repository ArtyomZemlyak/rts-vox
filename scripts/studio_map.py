"""Bridge the native RangeLayout grid to reusable, physical Studio edits.

Positions and extents are integer decimetres. Arrays are [z,x]; neither
the preview nor the exporter infers a map's identity from its filename.
"""
from hashlib import sha256
import json
from pathlib import Path

import numpy as np

if __package__:
    from . import studio_land, studio_parts, studio_sites, world_kit
else:
    import studio_land, studio_parts, studio_sites, world_kit


PALETTE = {0: "Природная почва", 6: "Скала", 7: "Дёрн", 8: "Руда", 10: "Песок"}
SCHEMA = "studio-world/1"
BRUSHES = frozenset("raise lower flatten smooth ridge paint pond river grass forest".split())
WATER = frozenset(("pond", "river"))
FIELDS = {"kind", "points", "radius", "strength", "delta", "level", "material"}
PACKS = Path(__file__).resolve().parents[1] / "data" / "asset-studio" / "world"


def digest(data):
    return sha256(data).hexdigest()


def block_digest(physical):
    return digest(json.dumps(physical).encode())


def assignments(physical, recipe=None):
    """Carry forward the original ownership table, including unowned cuts."""
    stamp = block_digest(physical)
    paths = [recipe] if recipe else sorted(PACKS.glob("*-kit.json"))
    for path in paths:
        spec = json.loads(path.read_bytes())
        if spec.get("blocks_sha256") != stamp:
            if recipe:
                raise ValueError("Owner table and physical blocks have different fingerprints")
            continue
        if spec.get("schema") != "world-kit/1" or spec.get("world_mm") != 100:
            raise ValueError("Expected a world-kit/1 owner recipe at 100 mm")
        names = [None] * len(physical)
        for key, ids in spec["owners"].items():
            for i in ids:
                if (type(i) is not int or not 0 <= i < len(physical) or names[i] is not None
                        or not world_kit.allowed_owner(key, physical[i][6])):
                    raise ValueError(f"Invalid owner assignment {key!r} at {i}")
                names[i] = key
        return names
    return [None] * len(physical)


def kit(rows, name):
    physical, owners = [], {}
    for i, row in enumerate(rows):
        physical.append(row[:7])
        if row[7]:
            owners.setdefault(row[7], []).append(i)
    return dict(schema="world-kit/1", world_mm=100, map=name,
                blocks_sha256=block_digest(physical), owners=owners)


def grid(field):
    nx, nz = field["size"]
    if "packed" in field:
        values = np.frombuffer(bytes.fromhex(field["packed"]), dtype=">u2").reshape(nz, nx)
        return (values >> 4).astype(np.int32), (values & 15).astype(np.uint8)
    return (np.asarray(field["heights"], np.int32).reshape(nz, nx),
            np.asarray(field["materials"], np.uint8).reshape(nz, nx))


def residual(field):
    """Mirror RangeHeightfield::residual. Half ties go away from zero."""
    ox, oz = field["origin"]
    patches = []
    for row in field.get("relief", []):
        c, (nx, nz) = row["cell"], row["size"]
        x, z = row["origin"]
        values = np.frombuffer(bytes.fromhex(row["offsets"]), dtype=np.int8).reshape(nz, nx)
        patches.append((x-ox, z-oz, (nx-1)*c, (nz-1)*c, c, values))

    def sample(x, z):
        for l, t, width, height, c, g in patches:
            if l < x < l+width and t < z < t+height:
                i, u = divmod(x-l, c)
                j, v = divmod(z-t, c)
                a = int(g[j, i])*(c-u) + int(g[j, i+1])*u
                b = int(g[j+1, i])*(c-u) + int(g[j+1, i+1])*u
                value = a*(c-v)+b*v
                y = (abs(value)+c*c//2)//(c*c)
                return -y if value < 0 else y
        return 0

    return sample if patches else None


def cover(mask, project, x, z, u, w, pad=0):
    """Lock samples intersecting a half-open physical support area."""
    c = project["cell"]
    ox, oz = project["origin"]
    nx, nz = project["cols"], project["rows"]
    i, j = max(0, (x-ox-pad)//c), max(0, (z-oz-pad)//c)
    k, l = min(nx, (u-ox+pad+c-1)//c), min(nz, (w-oz+pad+c-1)//c)
    if k > i and l > j:
        mask[j:l, i:k] = True


def protection(data, project):
    """Layer reservations at construction sites, graded roads and existing water.

    Protect individual trees, never the full forest bounding rectangle.
    A cell halo protects the interpolation stencil as well as the exact site.
    """
    nz, nx, step = project["rows"], project["cols"], project["cell"]
    mask = np.zeros((nz, nx), bool)

    def box(x, z, u, w, pad=0):
        cover(mask, project, x, z, u, w, pad+step)

    def disk(at, radius):
        if at:
            x, _, z = at
            box(x-radius, z-radius, x+radius+1, z+radius+1)

    def path(points, margin):
        for (x, z), (u, w) in zip(points, points[1:]):
            n = max(abs(u-x), abs(w-z))//step+1
            for i in range(n+1):
                q = x+(u-x)*i//n
                r = z+(w-z)*i//n
                box(q-margin, r-margin, q+margin+1, r+margin+1)

    for block in data["blocks"]:
        x, y, z = block["min"]
        u, _, w = block["max"]
        # Ore buried below the surface is still mineable after landscaping.
        if block["material"] in (17, 18, 19) and block["max"][1] < data["level"]-step:
            continue
        box(x, z, u, w, 2*step if block["material"] == 11 else 0)
    for x, _, z, _ in data.get("trees", []):
        box(x-4, z-4, x+5, z+5)
    for road in data.get("roads", []):
        path(road["points"], road["width"]//2+data.get("shoulder", 80))
    for line in data.get("rails", []):
        path([(x, z) for x, _, z in line], 16)
    for p in data.get("units", []):
        disk(p, 36)
    disk(data.get("gun"), 22)
    disk(data.get("target"), 16)
    disk(data.get("colony"), 8)
    for lo, hi, spawn, target, level in data.get("zones", []):
        if level is not None:
            box(*lo, *hi)
        disk(spawn, 22)
        disk(target, 16)
    for mound in data.get("mounds", []):
        box(*mound["min"][::2], *mound["max"][::2])
    for peak in data.get("peaks", []):
        xs, zs = zip(*peak["outline"])
        box(min(xs), min(zs), max(xs)+1, max(zs)+1)
    for ridge in data.get("ridges", []):
        path([p[:2] for p in ridge["points"]], ridge["width"])
    for cut in data.get("canyons", [])+data.get("ramps", []):
        path([p[:2] for p in cut["points"]], max(p[2] for p in cut["points"]))
    return mask


def prepare(data, source, owners=None):
    if data.get("schema") != "range-land/1":
        raise ValueError("Update the Foundry asset-studio-check tool")
    field = data["field"]
    physical = [[*b["min"], *b["max"], b["material"]] for b in data["blocks"]]
    names = assignments(physical, owners)
    cells, mats = grid(field)
    models = studio_parts.catalog()
    # Edits are bound to geometry, ownership, the actual object library and
    # coordinate system, even if multiple scenes have the same filename.
    signature = digest(source + b"\0" + json.dumps([names, models], sort_keys=True,
                       separators=(",", ":")).encode())
    project = dict(
        source=signature, size=data["size"], level=data["level"],
        cols=field["size"][0], rows=field["size"][1], origin=field["origin"],
        cell=field["cell"], relief=field.get("relief", []), interpolated="packed" in field,
        maxLevel=min(4095, data["size"][1]-1), models=models,
        materials=[dict(id=i, name=s) for i, s in PALETTE.items()],
        blockBudget=data["blockLimit"]-len(physical),
        waterBudget=data["waterLimit"]-data["waterCells"],
        zoneCount=len(data.get("zones", [])),
        roads=data.get("roads", []), trees=data.get("trees", []),
        scatteredForest=data.get("scatteredForest", False))
    if min(project["blockBudget"], project["waterBudget"]) < 0:
        raise ValueError("Original map exceeds this build's editing limits")
    rows = [b+[name, -1] for b, name in zip(physical, names, strict=True)]
    return project, rows, cells, mats, protection(data, project)


def wrap(project, commands):
    return dict(schema=SCHEMA, source=project["source"], commands=commands)


def validate(plan, p):
    """Accept the same finite JSON grammar as the standalone editor."""
    if (not isinstance(plan, dict) or set(plan) != {"schema", "source", "commands"}
            or plan["schema"] != SCHEMA or plan["source"] != p["source"]):
        raise ValueError("Use a studio-world/1 plan for this exact map and catalogue")
    commands = plan["commands"]
    if type(commands) is not list or len(commands) > 512:
        raise ValueError("Expected up to 512 commands")

    def num(n, a, b):
        return type(n) is int and a <= n <= b

    def point(pt):
        return (type(pt) is list and len(pt) == 2 and num(pt[0], 0, p["size"][0]-1)
                and num(pt[1], 0, p["size"][2]-1))

    for i, cmd in enumerate(commands, 1):
        error = ValueError(f"Invalid world command #{i}")
        if not isinstance(cmd, dict) or type(cmd.get("kind")) is not str:
            raise error
        kind = cmd["kind"]
        if kind in ("place", "forest"):
            key = cmd.get("model")
            if type(key) is not str or key not in p["models"]:
                raise error
            if kind == "place":
                if (set(cmd) != {"kind", "model", "x", "z", "scale", "yaw"}
                        or not point([cmd["x"], cmd["z"]]) or not num(cmd["yaw"], 0, 3)
                        or not num(cmd["scale"], 1, 3)):
                    raise error
                continue
            if p["models"][key]["family"] != "tree":
                raise error
        fields = FIELDS | {"model"} if kind == "forest" else FIELDS
        if kind in ("raise", "lower", "flatten", "smooth", "ridge") and cmd.get("edge") == "soft":
            fields = fields | {"edge"}
        if kind == "ridge" and cmd.get("profile") in ("alpine", "mesa"):
            fields = fields | {"profile"}
        if kind == "river" and cmd.get("bank") == "natural":
            fields = fields | {"bank"}
        if kind not in BRUSHES or set(cmd) != fields:
            raise error
        pts = cmd["points"]
        if (type(pts) is not list or not 1 <= len(pts) <= 512 or not all(map(point, pts))
                or kind == "river" and all(v == pts[0] for v in pts)
                or not num(cmd["radius"], p["cell"] if kind in WATER else 1, 200 if kind in WATER else 700)
                or not num(cmd["strength"], 0 if kind == "grass" else 1, 100)
                or not num(cmd["delta"], 1, p["maxLevel"])
                or not num(cmd["level"], 1, p["maxLevel"])
                or type(cmd["material"]) is not int or cmd["material"] not in PALETTE):
            raise error
    return commands


def compile_plan(plan, project, rows, cells, mats, mask):
    commands = validate(plan, project)
    field = dict(origin=project["origin"], relief=project["relief"])
    offset = residual(field)
    h, m, locked = cells.copy(), mats.copy(), mask.copy()
    grass = np.zeros_like(m)
    ox, oz = project["origin"]
    local = []
    for cmd in commands:
        if cmd["kind"] in WATER and not project["interpolated"]:
            raise ValueError("A water basin requires a continuously sampled heightfield")
        if "points" in cmd and cmd["kind"] != "forest":
            cmd = dict(cmd, points=[[x-ox, z-oz] for x, z in cmd["points"]])
        local.append(cmd)
    boxes = studio_land.apply(h, m, project["cell"], local, protected=locked,
                              offset=offset, ceiling=project["size"][1],
                              water_budget=project["waterBudget"], grass=grass,
                              extent=(project["size"][0]-ox, project["size"][2]-oz),
                              block_budget=project["blockBudget"])
    added = []
    for x, y, z, u, v, w, mat in boxes:
        cover(locked, project, ox+x, oz+z, ox+u, oz+w)
        added.append([ox+x, y, oz+z, ox+u, v, oz+w, mat, None, -1])
    limits = dict(project, blockBudget=project["blockBudget"]-len(added))
    added.extend(studio_sites.apply(h, m, locked, limits, commands, offset=offset))
    patch = dict(heights=h.ravel().tolist(), materials=m.ravel().tolist(),
                 blocks=[dict(min=b[:3], max=b[3:6], material=b[6]) for b in added])
    return patch, rows+added, grass
