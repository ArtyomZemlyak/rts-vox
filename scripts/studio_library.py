"""Studio library API and plan compiler. The engine consumes ordinary Studio scenes."""

from argparse import ArgumentParser
from collections import Counter
from hashlib import sha256
from importlib import import_module
import json
from pathlib import Path
import re
from subprocess import SubprocessError
import sys
from uuid import uuid4

if __package__:
    from .studio_models import MODELS, PALETTE, source
else:
    from studio_models import MODELS, PALETTE, source

ROOT = Path(__file__).resolve().parents[1]
EXAMPLES = ROOT / "data/asset-studio/library"
LAYOUT_EXAMPLES = {
    "harbor": "Портовый узел",
    "depot": "Грузовое депо",
    "outpost": "Передовой пост",
    "fleet": "Парк техники",
    "quay": "Сухой док",
}
VERSION = 1


def _local(name):
    return import_module(f"{__package__}.{name}" if __package__ else name)


def catalog():
    rows = []
    for key, (card, _) in MODELS.items():
        shape = source(key, "default")
        rows.append(dict(card, size=shape["size"], step=shape["step"],
                         tags=card["tags"][:], variants=card["variants"][:], scales=card["scales"][:]))
    return rows


def example_plan(name="harbor"):
    if name != "grove" and name not in LAYOUT_EXAMPLES:
        raise ValueError(f"unknown example {name}")
    return json.loads((EXAMPLES / (name + ".json")).read_text("utf-8-sig"))


def model(id, variant="default", scale=1, yaw=0):
    """Return physical boxes in dm, with optional WKM3 owners, relative to the turned minimum."""
    if not isinstance(id, str) or id not in MODELS:
        raise ValueError(f"unknown library model {id!r}")
    card = MODELS[id][0]
    if variant not in card["variants"]:
        raise ValueError(f"{id}: variant must be one of {card['variants']}")
    if type(scale) is not int or scale not in card["scales"]:
        raise ValueError(f"{id}: scale must be one of {card['scales']}")
    if type(yaw) is not int or yaw not in range(4):
        raise ValueError(f"{id}: yaw must be an integer 0..3")
    shape = source(id, variant)
    size, step, parts = shape["size"], shape["step"], shape["parts"]
    for _ in range(yaw):
        for part in parts:
            x, y, z = part["min"]
            u, v, w = part["max"]
            part.update(min=[size[2]-w, y, x], max=[size[2]-z, v, u])
        size = size[::-1]
        step = step[::-1]
    for part in parts:
        owner = part.get("owner", "")
        if owner.startswith(("crag_", "shore_", "arc_", "fab_")):
            profile, turn = owner.rsplit("_q", 1)
            part["owner"] = f"{profile}_q{(int(turn) + yaw) % 4}"
        for face in ("min", "max"):
            part[face] = [n * scale for n in part[face]]
    return dict(id=id, type=card["type"], variant=variant, scale=scale, yaw=yaw,
                **{k: shape[k] for k in ("kind", "body_sha256", "rotating_at") if k in shape},
                size=[n*scale for n in size], step=[n*scale for n in step], parts=parts)


def _rectangle(value, side, studio):
    rect = studio.point(value, 4, 0, side)
    if rect[0] >= rect[2] or rect[1] >= rect[3]:
        raise ValueError("expected [min_x,min_z,max_x,max_z] with positive area")
    return rect


def _collision(a, b):
    return a[0] < b[2] and b[0] < a[2] and a[1] < b[3] and b[1] < a[3]


def _transform(item, yaw=None):
    return model(item["id"], item.get("variant", "default"), item.get("scale", 1),
                 item.get("yaw", 0) if yaw is None else yaw)


class _Layout:
    """Reserve manual placements first, then bounded scatter on the same grid."""

    def __init__(self, plan, studio):
        self.studio = studio
        self.terrain = plan.get("terrain", {"cell": 32, "rows": ["." * 16] * 16,
                                           "legend": {".": [80, "grass"]}})
        if not isinstance(self.terrain, dict) or "map" in self.terrain:
            raise ValueError("a library plan needs a Studio v1 terrain grid")
        self.cell, self.rows = studio.terrain_cells(self.terrain)
        self.side = self.cell * len(self.rows)
        reserved = plan.get("reserved", [])
        if not isinstance(reserved, list) or len(reserved) > 128:
            raise ValueError("reserved must be a list of up to 128 rectangles")
        self.occupied = [(_rectangle(r, self.side, studio), f"reserved[{i}]")
                         for i, r in enumerate(reserved)]
        self.seed = studio.integer(plan.get("seed", 0), 0, 2**32-1, "seed")
        self.placed, self.scatter_report = [], []
        self.block_count = self.body_count = 0

    def try_place(self, shape, x, z, allied, surfaces=None):
        dx, dy, dz = shape["size"]
        rect = x, z, x+dx, z+dz
        if min(x, z) < 32 or max(x+dx, z+dz) > self.side-32:
            return "outside the 32-cell inset"
        for other, label in self.occupied:
            if _collision(rect, other):
                return f"overlaps {label}"
        cell = self.cell
        y = self.rows[z//cell][x//cell][0]
        if y+dy > 384:
            return "above the ceiling"
        for j in range(z//cell, (z+dz-1)//cell+1):
            for i in range(x//cell, (x+dx-1)//cell+1):
                h, surface = self.rows[j][i]
                if h != y:
                    return "uneven terrain"
                if surfaces and surface not in surfaces:
                    return "surface excluded"
        if len(self.placed) >= 24:
            raise ValueError("at most 24 placements per scene")
        if shape["type"] == "object":
            self.block_count += len(shape["parts"])
            if self.block_count > 384:
                raise ValueError("at most 384 physical blocks per scene")
        elif shape["type"] != "stock":
            self.body_count += 1
            if self.body_count > 8:
                raise ValueError("at most 8 authored bodies per scene")
        name = f"{shape['id']}-{len(self.placed)+1:02d}"
        self.occupied.append((rect, name))
        self.placed.append((name, shape, (x, y, z), allied))
        return None

    def manual(self, item):
        self.studio.fields(item, ("id", "at"), ("variant", "scale", "yaw", "allied", "repeat"))
        shape = _transform(item)
        x, z = self.studio.point(item["at"], 2, 0, self.side)
        nx, nz = self.studio.point(item.get("repeat", [1, 1]), 2, 1, 24)
        allied = item.get("allied", True)
        if type(allied) is not bool or ("allied" in item and shape["type"] == "object"):
            raise ValueError("allied must be boolean and applies to bodies or stock units")
        for j in range(nz):
            for i in range(nx):
                u, w = x+i*shape["step"][0], z+j*shape["step"][1]
                reason = self.try_place(shape, u, w, allied)
                if reason:
                    raise ValueError(f"{shape['id']} at [{u}, {w}] {reason}")

    def scatter(self, index, group):
        studio = self.studio
        studio.fields(group, ("bounds", "count", "choices"), ("surfaces",))
        x, z, u, w = _rectangle(group["bounds"], self.side, studio)
        count = studio.integer(group["count"], 1, 24, "scatter count")
        if len(self.placed) + count > 24:
            raise ValueError("scatter exceeds 24 placements")
        surfaces = group.get("surfaces", list(studio.SURFACES))
        if not isinstance(surfaces, list) or not surfaces or any(s not in studio.SURFACES for s in surfaces):
            raise ValueError("use a non-empty list of Studio surface names")
        choices = group["choices"]
        if not isinstance(choices, list) or not 1 <= len(choices) <= 24:
            raise ValueError("expected 1..24 scatter choices")
        candidates, weight = [], 0
        for item in choices:
            studio.fields(item, ("id",), ("weight", "variant", "scale", "yaw"))
            if _transform(item)["type"] != "object":
                raise ValueError("scatter only supports objects")
            weight += studio.integer(item.get("weight", 1), 1, 1000, "choice weight")
            turns = [item["yaw"]] if "yaw" in item else range(4)
            candidates.append((weight, [_transform(item, yaw) for yaw in turns]))
        accepted, rejected = 0, Counter()
        for attempt in range(count * 64):
            # Addressing draws individually keeps an earlier rejection in another
            # zone from changing the sequence of candidates here.
            digest = sha256(f"studio/{VERSION}/{self.seed}/{index}/{attempt}".encode()).digest()
            a, b, c, d = (int.from_bytes(digest[i:i+8], "little") for i in range(0, 32, 8))
            shapes = next(shapes for limit, shapes in candidates if a % weight < limit)
            shape = shapes[b % len(shapes)]
            dx, _, dz = shape["size"]
            if dx > u-x or dz > w-z:
                rejected["too large"] += 1
                continue
            reason = self.try_place(shape, x+c % (u-x-dx+1), z+d % (w-z-dz+1), True, surfaces)
            if reason:
                rejected[reason] += 1
                continue
            accepted += 1
            if accepted == count:
                self.scatter_report.append(dict(count=count, rejected=dict(rejected)))
                return
        raise ValueError(f"scatter[{index}] placed {accepted}/{count} within the attempt limit: {dict(rejected)}")


def _asset(name, shape, at, allied):
    x, _, z = at
    size, scale, key = shape["size"], shape["scale"], shape["id"]
    kind = shape["type"]
    if kind == "object":
        parts = []
        for part in shape["parts"]:
            mat = part["material"]
            parts.append(dict(min=[n//scale for n in part["min"]], max=[n//scale for n in part["max"]],
                              material={"glass": "vitrified", "ore": "ferrite"}.get(mat, mat)))
        return dict(id=name, type=kind, at=[x, z], scale=scale, parts=parts)
    # Body grids are rotated by the engine around their floor centre. Applying
    # the preview rotation again here would rotate the barrel off its +X axis.
    asset = dict(id=name, type=kind, at=[x+size[0]//2, z+size[2]//2], yaw=shape["yaw"], allied=allied)
    if kind == "stock":
        return dict(asset, kind=MODELS[key][0]["kind"])
    local = source(key, shape["variant"])
    parts = [dict(min=p["min"], max=p["max"], role=p["role"], finish=p["material"])
             for p in local.pop("parts")]
    local.pop("step")
    return dict(asset, parts=parts, cell_mm=scale*100, **local)


def compile_plan(plan):
    """Expand a plan in memory. Return a v1 recipe, compiled RON and provenance."""
    studio = _local("asset-studio")
    studio.fields(plan, ("schema", "placements"),
                  ("version", "seed", "terrain", "focus", "reserved", "scatter"))
    if plan["schema"] != "studio-plan/1":
        raise ValueError("expected studio-plan/1")
    studio.integer(plan.get("version", VERSION), VERSION, VERSION, "library version")
    layout = _Layout(plan, studio)
    manual, groups = plan["placements"], plan.get("scatter", [])
    if not isinstance(manual, list) or not isinstance(groups, list) or len(manual)+len(groups) > 24:
        raise ValueError("placements and scatter must be lists with at most 24 entries in total")
    for item in manual:
        layout.manual(item)
    for i, group in enumerate(groups):
        layout.scatter(i, group)
    if not layout.placed and "terrain" not in plan:
        raise ValueError("empty library plan")
    recipe = dict(version=1, terrain=layout.terrain, assets=[],
                  focus=plan.get("focus", [layout.side//2]*2))
    records, owners, expected, unit = [], {}, [], 0
    for name, shape, at, allied in layout.placed:
        asset = _asset(name, shape, at, allied)
        recipe["assets"].append(asset)
        record = {k: shape[k] for k in ("id", "variant", "scale", "yaw", "type", "size", "step")}
        record.update(instance=name, at=list(at))
        if shape["type"] == "object":
            start = len(expected)
            for p, solid in zip(shape["parts"], asset["parts"]):
                if "owner" in p:
                    owners.setdefault(p["owner"], []).append(len(expected))
                expected.append([*(n+t for n, t in zip(p["min"], at)),
                                 *(n+t for n, t in zip(p["max"], at)), studio.SOLIDS[solid["material"]]])
            record["blocks"] = [start, len(expected)]
        else:
            record.update(unit=unit, centre=asset["at"], allied=allied)
            if "rotating_at" in asset:
                # Local cells, independent of placement yaw or world pitch.
                record["rotating_at"] = asset["rotating_at"]
            if shape["type"] == "stock":
                record.update(kind=shape["kind"], body_sha256=shape["body_sha256"])
            unit += 1
        records.append(record)
    scene = studio.compile_scene(recipe)
    kit = _local("world_kit")
    if expected and kit.blocks(scene) != expected:
        raise ValueError("Studio blocks and library preview disagree")
    for kind, indices in owners.items():
        if any(not kit.allowed_owner(kind, expected[i][6]) for i in indices):
            raise ValueError(f"WKM3 cannot bind {kind}")
    report = dict(schema="studio-library/1", version=VERSION, seed=layout.seed, world_mm=100,
                  side=layout.side, blocks=len(expected), authored_bodies=layout.body_count,
                  placements=records, owners=owners, scatter=layout.scatter_report,
                  blocks_sha256=sha256(json.dumps(expected).encode()).hexdigest(),
                  scene_sha256=sha256(scene.encode()).hexdigest())
    return recipe, scene, report


def resources():
    """Inventory from the published source lists. Do not load meshes or atlases."""
    base = ROOT / "data/asset-studio"
    registry = (base / "foundry/catalog.in").read_text("utf-8")
    names = re.fullmatch(r"\s*foundry_models!\(([^()]*)\)\s*", registry)
    if not names:
        raise ValueError("unrecognized Foundry registry")
    result = []

    def resource(family, key, paths):
        files = [p.relative_to(ROOT).as_posix() for p in paths]
        missing = [f for f in files if not (ROOT / f).is_file()]
        result.append(dict(family=family, id=key, files=files, missing=missing))

    for kind in map(str.strip, names[1].strip().rstrip(",").split(",")):
        if not re.fullmatch("[A-Z][A-Za-z0-9]{0,47}", kind):
            raise ValueError("invalid stock kind in catalog.in")
        resource("foundry", kind, [base / "foundry" / kind / f for f in ("body.json", "model.vxm", "model.glb")])
    rail = base / "rail-pbr/manifest.json"
    for name in sorted(json.loads(rail.read_text("utf-8"))):
        if re.fullmatch("[A-Za-z0-9]+[.]rsh", name):
            resource("rail", Path(name).stem, [rail, rail.parent / name])
    for path in sorted((base / "world").glob("*-kit.json")):
        data = json.loads(path.read_text("utf-8-sig"))
        if data.get("schema") == "world-kit/1":
            scene = (ROOT / data["map"]).resolve()
            resource("world", path.stem.removesuffix("-kit"), [path, scene])
    return result


def stock_recipe(kind, yaw=0):
    """A single real catalog unit on a clear pad, including its moving frames."""
    entry = next((r for r in resources() if r["family"] == "foundry" and r["id"] == kind), None)
    if not entry or entry["missing"]:
        raise ValueError(f"{kind}: choose a complete Foundry entry from library resources")
    _local("asset-studio").integer(yaw, 0, 3, "yaw")
    terrain = dict(cell=64, rows=["."*16]*16, legend={".": [80, "grass"]})
    return dict(version=1, focus=[512, 512], terrain=terrain,
                assets=[dict(type="stock", id="hero", at=[512, 512], kind=kind, yaw=yaw)])


def _stock(kind, yaw):
    recipe = stock_recipe(kind, yaw)
    scene = _local("asset-studio").compile_scene(recipe)
    body = ROOT / "data/asset-studio/foundry" / kind / "body.json"
    report = dict(schema="studio-stock/1", kind=kind, yaw=yaw,
                  body_sha256=sha256(body.read_bytes()).hexdigest(),
                  scene_sha256=sha256(scene.encode()).hexdigest())
    return recipe, scene, report


def _kit(folder, report):
    if not report.get("owners"):
        return None
    if not folder.is_relative_to(ROOT):
        report["kit_omitted"] = "world-build needs a repository-relative RON"
        return None
    scene_path = (folder / "scene.ron").relative_to(ROOT).as_posix()
    return dict(schema="world-kit/1", world_mm=100, map=scene_path,
                blocks_sha256=report["blocks_sha256"], owners=report["owners"])


def _same_json(a, b):
    # Python equality would accept booleans as block indices and scales.
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def _legacy_owners(report):
    """The original crag/ore shipped with all three ferrite outcrops unbound."""
    crags = {index for p in report["placements"] if p["id"] == "crag" and p["variant"] == "ore"
             for index in range(*p["blocks"])}
    owners = {}
    for name, ids in report["owners"].items():
        if name.startswith("fab_heap_q"):
            ids = [i for i in ids if i not in crags]
        if ids:
            owners[name] = ids
    return owners


def _present(path):
    return path.exists() or path.is_symlink()


def _check_inventory(folder, report):
    # Runtime preloads supported variants from the whole models directory.
    # Check the selected directory tree before following any model paths.
    kit = folder / "kit"
    if _present(kit) and (kit.is_symlink() or not kit.is_dir()):
        raise ValueError("invalid assembled kit directory")
    if kit.is_dir() != bool(report.get("owners")):
        raise ValueError("missing or unexpected assembled kit")
    root = folder / "models"
    units = _units(report)
    if not units:
        if _present(root):
            raise ValueError("unexpected assembled models")
        return
    expected = {}
    for key, variant, scale in units:
        parent = root
        for name in (key, variant, str(scale)):
            expected.setdefault(parent, set()).add(name)
            parent = parent / name
    for directory, names in expected.items():
        if directory.is_symlink() or not directory.is_dir():
            raise ValueError(f"missing assembled model directory {directory}")
        actual = set()
        for child in directory.iterdir():
            if child.is_file() and not child.is_symlink():
                continue
            if child.is_symlink() or not child.is_dir() or child.name not in names:
                raise ValueError(f"unexpected assembled model path {child}")
            actual.add(child.name)
        if actual != names:
            raise ValueError(f"incomplete assembled models in {directory}")
    for key, variant, scale in units:
        leaf = root / key / variant / str(scale)
        for file in ("stats.json", "model.glb", "model.vxm"):
            path = leaf / file
            if path.is_symlink() or not path.is_file():
                raise ValueError(f"missing or linked assembled model file {path}")


def verify(out, *, require_assembly=False):
    """Replay the source against the current library, without touching the export."""
    folder = Path(out).resolve()
    read = _local("asset-studio").load_json
    stored = read(folder / "report.json")
    if not isinstance(stored, dict) or type(stored.get("checked")) is not bool:
        raise ValueError("malformed Studio library report")
    if stored.get("schema") == "studio-stock/1":
        recipe, scene, report = _stock(stored["kind"], stored["yaw"])
    else:
        recipe, scene, report = compile_plan(read(folder / "plan.json"))
    if not _same_json(recipe, read(folder / "recipe.json")):
        raise ValueError("recipe differs from the current source")
    if scene.encode() != (folder / "scene.ron").read_bytes():
        raise ValueError("scene.ron differs from compiled recipe")
    manifest = folder / "assembly.json"
    assembled = manifest.is_file()
    expects_assets = (require_assembly or stored.get("export") == "assembly"
                      or _present(folder / "kit") or _present(folder / "models"))
    if manifest.is_symlink() or (not assembled and (expects_assets or _present(manifest))):
        raise ValueError("expected assembly.json for a complete Studio assembly")
    export = "assembly" if assembled else "layout"
    if "export" in stored:
        report["export"] = export
    elif report.get("owners") and not _same_json(stored.get("owners"), report["owners"]):
        # Only unmarked old exports can match the exact former binding set.
        # All other owners, hashes and the actual kit must still agree.
        report["owners"] = _legacy_owners(report)
    path = folder / "kit.json"
    binding = _kit(folder, report)
    if (_present(path) != (binding is not None)
            or (binding is not None and not _same_json(binding, read(path)))):
        raise ValueError("world-kit binding differs from the current source")
    # The checker's previous success cannot be proven from a local JSON file.
    stored.pop("checked")
    if not _same_json(stored, report):
        raise ValueError("library report or physical template changed")
    if assembled:
        _check_inventory(folder, report)
        if not _same_json(read(manifest), _assembly(report, folder)):
            raise ValueError("assembled models or visual kit changed")
    report["export"] = export
    return report


def _save(out, checker, recipe, scene, report, plan=None, *, complete=False, body_dir=None):
    studio = _local("asset-studio")
    folder = Path(out).resolve()
    if folder.exists():
        raise ValueError(f"choose a fresh output directory: {folder}")
    folder.parent.mkdir(parents=True, exist_ok=True)
    documents = {"recipe.json": recipe, "report.json": report}
    if plan is not None:
        documents["plan.json"] = dict(plan, version=VERSION)
    report["checked"] = bool(checker)
    report["export"] = "assembly" if complete else "layout"
    kit = _kit(folder, report)
    if kit:
        documents["kit.json"] = kit
    # A Windows TemporaryDirectory may give descendants private ACLs that
    # survive a rename. Inherit the destination parent's permissions instead.
    stage = folder.with_name(f".{folder.name}.{uuid4().hex}")
    stage.mkdir()
    try:
        studio.publish(stage / "scene.ron", scene, Path(checker).resolve() if checker else None)
        for filename, data in documents.items():
            payload = json.dumps(data, ensure_ascii=False, indent=2) + "\n"
            if filename in ("recipe.json", "plan.json") and len(payload.encode()) > 512*1024:
                payload = json.dumps(data, ensure_ascii=False, separators=(",", ":")) + "\n"
                if len(payload.encode()) > 512*1024:
                    raise ValueError(f"{filename} is above the Studio 512 KiB limit")
            studio.publish(stage / filename, payload)
        if complete:
            assembly = _assembly(report, stage, build=True, body_dir=body_dir)
            studio.publish(stage / "assembly.json", json.dumps(assembly, indent=2) + "\n")
        stage.rename(folder)
    finally:
        if stage.exists():
            # The unique staging directory was exclusively created above. It
            # may now contain a partially written visual kit or a failed bake.
            from shutil import rmtree
            if stage.parent == folder.parent and stage.name.startswith(f".{folder.name}."):
                rmtree(stage)
    return report


def place(plan, out, checker=None):
    return _save(out, checker, *compile_plan(plan), plan=plan)


def _units(report):
    # The compiled recipe supplies every key. No files or selectors are
    # accepted through a plan or a saved manifest.
    return sorted({(p["id"], p["variant"], p["scale"]) for p in report.get("placements", [])
                   if "unit" in p and "body_sha256" not in p})


def _assembly(report, folder, build=False, body_dir=None):
    from shutil import copyfile
    records = []
    scene = folder / "scene.ron"
    if report.get("owners"):
        kit = _local("world_kit")
        path = folder / "kit"
        if build:
            kit.write_kit(json.loads((folder / "kit.json").read_text("utf8")),
                          scene.read_bytes(), path, 1, False)
        kit.verify(path)
        if (path / "scene.ron").read_bytes() != scene.read_bytes():
            raise ValueError("mismatched Studio scene and visual kit")
        if json.loads((path / "world.json").read_text("utf8")) != json.loads(
                (folder / "kit.json").read_text("utf8")):
            raise ValueError("world kit references a different recipe")
        kit.check_bindings(scene.read_bytes(), (path / "owners.bin").read_bytes())
    for key, variant, scale in _units(report):
        bodies = _local("studio_bodies")
        bodies.identity(key, variant, scale)
        suffix = Path(key, variant, str(scale))
        leaf = folder / "models" / suffix
        if build and body_dir is None:
            bodies.build(key, variant, scale, leaf)
        elif build:
            # Copy exactly the selected leaves. An edit to an old cache must
            # neither change an existing map nor load another model at runtime.
            leaf.mkdir(parents=True)
            for file in ("stats.json", "model.glb", "model.vxm"):
                copyfile(Path(body_dir) / suffix / file, leaf / file)
        row = bodies.verify(leaf)
        if (row["id"], row["variant"], row["scale"]) != (key, variant, scale):
            raise ValueError("body cache contains a different model")
        records.append({k: row[k] for k in ("id", "variant", "scale", "split", "grid_sha256",
                                            "vxm_sha256", "glb_sha256")})
    return dict(schema="studio-assembly/1", scene_sha256=report["scene_sha256"],
                kit_sha256=sha256((folder / "kit/manifest.json").read_bytes()).hexdigest()
                if report.get("owners") else None, bodies=records)


def assemble(plan, out=None, checker=None, body_dir=None):
    """Build scene, WKM3, selected VXM2+GLB leaves and readback before publishing."""
    folder = Path(out).resolve() if out else ROOT / "out" / "studio" / uuid4().hex[:12]
    if not folder.is_relative_to(ROOT):
        raise ValueError("assemble requires an output in the project for WKM3")
    report = _save(folder, checker, *compile_plan(plan), plan=plan,
                   complete=True, body_dir=body_dir)
    args = ["--scene", (folder / "scene.ron").relative_to(ROOT).as_posix()]
    if report["owners"]:
        args.extend(("--world-kit", (folder / "kit/manifest.json").relative_to(ROOT).as_posix()))
    if _units(report):
        args.extend(("--studio-models", (folder / "models").relative_to(ROOT).as_posix()))
    return folder, args, report


def _print_json(data):
    # Redirected PowerShell streams may use a legacy code page.
    encoding = getattr(sys.stdout, "encoding", None)
    print(json.dumps(data, ensure_ascii=encoding not in (None, "utf-8", "utf8"), indent=2))


def _matches(card, terms):
    text = " ".join([card["id"], card["family"], card["title"], card["description"],
                     *card["variants"], *card["tags"]]).casefold().replace("ё", "е")
    return all(word.casefold().replace("ё", "е") in text for word in terms)


def main(argv=None):
    args = list(sys.argv[1:] if argv is None else argv)
    if args[:1] == ["editor"]:
        return _local("studio_editor").main(args[1:])
    parser = ArgumentParser(prog="asset-studio.py library", description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("editor", help="generate the offline catalog and editor")
    browse = commands.add_parser("catalog", help="search placeable models by title, tags and ID")
    browse.add_argument("query", nargs="*", help="case-insensitive search terms")
    browse.add_argument("--family")
    browse.add_argument("--json", action="store_true")
    inventory = commands.add_parser("resources", help="enumerate actual Foundry, RSH1 and WKM3 sources")
    inventory.add_argument("--family", choices=("foundry", "rail", "world"))
    inventory.add_argument("--json", action="store_true")
    single = commands.add_parser("model", help="print turned physical boxes in world cells")
    single.add_argument("id")
    single.add_argument("--variant", default="default")
    single.add_argument("--scale", default=1, type=int)
    single.add_argument("--yaw", default=0, type=int)
    single.add_argument("--out", type=Path, help="also stage this asset alone as a Studio scene")
    bundle = commands.add_parser("assemble", help="compile the plan, verify it and build the WKM3 kit if used")
    bundle.add_argument("plan", type=Path)
    bundle.add_argument("--body-dir", type=Path,
                        help="reuse verified studio_bodies.py models instead of baking them")
    bundle.add_argument("--out", type=Path, help="fresh folder in this repo (default out/studio/<new id>)")
    layouts = commands.add_parser("place", help="compile a studio-plan/1 file")
    layouts.add_argument("plan", type=Path)
    review = commands.add_parser("verify", help="replay a library export against current sources, without a build")
    review.add_argument("folder", type=Path)
    review.add_argument("--require-assembly", action="store_true",
                        help="require assembly.json and all selected WKM3 and VXM2 assets")
    stock = commands.add_parser("stock", help="stage a complete registered Foundry unit")
    stock.add_argument("kind")
    stock.add_argument("--yaw", type=int, default=0)
    for cmd in (layouts, stock):
        cmd.add_argument("--out", type=Path, required=True, help="fresh output directory")
    for cmd in (layouts, stock, single, bundle):
        cmd.add_argument("--checker", type=Path, help="validate before publishing with asset-studio-check")
    options = parser.parse_args(args)
    try:
        if options.action in ("catalog", "resources"):
            rows = catalog() if options.action == "catalog" else resources()
            terms = getattr(options, "query", [])
            rows = [r for r in rows if (not options.family or r["family"] == options.family)
                    and (not terms or _matches(r, terms))]
            if options.json:
                return _print_json(rows)
            for row in rows:
                if options.action == "catalog":
                    summary = (f"{row['title']} · {', '.join(row['variants'])} · "
                               f"{' / '.join(str(s)+'x' for s in row['scales'])}")
                else:
                    summary = " · ".join(row["files"])
                    if row["missing"]:
                        summary += " [missing: " + ", ".join(row["missing"]) + "]"
                print(f"{row['family']:9} {row['id']:20} {summary}")
            return
        if options.action == "verify":
            report = verify(options.folder, require_assembly=options.require_assembly)
            print("Verified", report["export"], report["scene_sha256"], "| native checker not run")
            return
        out, checker = options.out, options.checker
        if options.action == "assemble":
            plan = _local("asset-studio").load_json(options.plan)
            folder, args, report = assemble(plan, out, checker, options.body_dir)
            print(folder, "|", "checker passed" if report["checked"] else "unchecked RON")
            # Render arguments only. No startup, file association or shell invocation.
            print(" ".join(arg if i % 2 == 0 else "'" + arg.replace("'", "''") + "'"
                           for i, arg in enumerate(args)))
            return
        if options.action == "stock":
            report = _save(out, checker, *_stock(options.kind, options.yaw))
        else:
            if options.action == "model":
                item = dict(id=options.id, variant=options.variant, scale=options.scale, yaw=options.yaw)
                shape = model(**item)
                if not out:
                    if checker:
                        raise ValueError("--checker requires --out")
                    return _print_json(shape)
                item["at"] = [256-n//2 for n in shape["size"][::2]]
                plan = dict(schema="studio-plan/1", placements=[item])
            else:
                plan = _local("asset-studio").load_json(options.plan)
            report = place(plan, out, checker)
        print(out / "scene.ron", "|", "checker passed" if report["checked"] else "unchecked RON")
        if "kit_omitted" in report:
            print(report["kit_omitted"])
        elif report.get("owners"):
            print(out / "kit.json")
    except (KeyError, TypeError, ValueError, OSError, SubprocessError, ImportError) as error:
        parser.exit(1, f"library: {error}\n")


if __name__ == "__main__":
    main()
