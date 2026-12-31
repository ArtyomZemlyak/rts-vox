"""Offline, editable maps backed by the same RON, WKM3 and ground survey as the game."""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

import numpy as np
from PIL import Image

if __package__:
    from . import asset_studio_survey as surveys, studio_map as maps, studio_river, studio_ford, studio_library
    from . import world_build, world_kit, world_capture, world_proof
else:
    import asset_studio_survey as surveys
    import studio_library
    import studio_map as maps
    import studio_river
    import studio_ford
    import world_build, world_kit, world_capture, world_proof

ROOT = Path(__file__).resolve().parents[1]
UI = Path(__file__).with_name("studio_world")
DEFAULT = ROOT / "data" / "range-proving-ground-v2.ron"


def encoded(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def write(path, value):
    with path.open("x", encoding="utf8", newline="\n") as handle:
        handle.write(value)


def editing_files(folder):
    """Recognise damaged and legacy packages even without world.json."""
    return ((folder / "source/base.ron").exists() or
            ((folder / "plan.json").is_file() and (folder / "surface").is_dir()))


def output_path(path):
    """Guard *before* mkdir or temporary staging, also through directory links."""
    target = path.resolve()
    for folder in target.parents:
        if not (folder / "scene.ron").is_file():
            continue
        # Also protect a damaged export whose manifest is no longer readable.
        package = editing_files(folder)
        manifest = folder / "world.json"
        if not package and manifest.is_file():
            record = json.loads(manifest.read_bytes())
            package = isinstance(record, dict) and record.get("schema") == "studio-export/1"
        if package:
            raise ValueError(f"Output inside published map {folder} would invalidate its file list. "
                             f"Choose a sibling in {folder.parent} or another directory.")
    return target


def native(name, override):
    if override:
        return override.resolve(strict=True)
    filename = name + (".exe" if os.name == "nt" else "")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    for profile in ("sim-test", "release"):
        path = target / profile / filename
        if path.is_file():
            return path.resolve()
    if name == "examples/ford-contact":
        raise ValueError("Build the ford probe with cargo build --profile sim-test -j1 "
                         "-p sim-cli --features foundry --example ford-contact")
    raise ValueError("Build the native tools with cargo build --profile sim-test -j1 "
                     "-p sim-cli --features foundry --bin asset-studio-check --bin landscape-sample")


def run(*args):
    result = subprocess.run([str(v) for v in args], cwd=ROOT, capture_output=True, check=False)
    if result.returncode:
        tail = (result.stderr or result.stdout)[-1800:].decode("utf8", "replace")
        raise ValueError(f"{Path(args[0]).name} ({result.returncode}) {tail}")
    return result.stdout.decode("utf8", "replace").strip()


def read_plan(path):
    if path.stat().st_size > 8 * 1024 * 1024:
        raise ValueError("Plan exceeds 8 MiB")
    return json.loads(path.read_bytes())


def save_source(stage, raw, rows):
    """Keep one immutable editing base, never the preceding export tree."""
    folder = stage / "source"
    folder.mkdir()
    (folder / "base.ron").write_bytes(raw)
    # Store even an empty assignment. A later catalogue scan must never
    # attach a newly available skin to previously unowned source blocks.
    write(folder / "kit.json", encoded(maps.kit(rows, "base.ron")))


def upland_tool():
    if __package__:
        from . import studio_upland
    else:
        import studio_upland
    return studio_upland


def relief_context(data, checker, base, path):
    """One native read per editor document. Never serialize into a plan or map."""
    field = data["field"]
    w, _, d = data["size"]
    ox, oz = field["origin"]
    nx, nz = field["size"]
    cell = field["cell"]
    partial = ox or oz or nx*cell < w or nz*cell < d
    if not partial and not any(data.get(k) for k in ("mounds", "peaks", "ridges", "canyons", "ramps")):
        return None
    pitch = data.get("reliefPitch")
    if pitch is None:
        return {"missing": "checker"}
    if type(pitch) is not int or pitch != world_build.ws.PITCH:
        raise ValueError("Incompatible terrain preview pitch")
    step = min(cell, pitch)
    if (max(w, d) > 16384 or w % pitch or d % pitch or w % step or d % step or
            (w // step)*(d // step) > 2_000_000):
        return {"missing": "grid"}
    # The native helper returns unlifted soil, without building/ore boxes.
    run(checker, base, "--preview-relief", path)
    if path.stat().st_size != 3*(w//pitch)*(d//pitch):
        raise ValueError("Invalid terrain preview sample count")
    return {"pitch": pitch, "data": base64.b64encode(path.read_bytes()).decode("ascii")}


def source(scene, checker, owners=None, *, base=None, upland=None, view=False):
    """A package reopens its original grid plus the entire editable plan."""
    history = profile = None
    folder = scene.parent
    if scene.name.casefold() == "scene.ron":
        # The kit's copy has the same physical RON but no separate history.
        parent = folder.parent
        if (folder.name.casefold() == "kit" and
                (editing_files(parent) or
                 ((parent / "kit.json").is_file() and (parent / "world.json").is_file()))):
            folder = parent
        meta = folder / "world.json"
        record = json.loads(meta.read_bytes()) if meta.is_file() else {}
        if not isinstance(record, dict):
            raise ValueError("Invalid world manifest")
        if record.get("schema") == "studio-export/1":
            # Resolve only fixed package members. Never follow a path from JSON.
            verify(folder, checker, None, replay=False)
            history = read_plan(folder / "plan.json")
            if record.get("editing") == "studio-source/1":
                if base is not None or owners is not None:
                    raise ValueError("This map includes its base and owners. Omit --base and --owners.")
                scene = folder / "source/base.ron"
                owners = folder / "source/kit.json"
            else:
                if base is None:
                    raise ValueError("Legacy Studio export lacks its editable base. "
                                     "Reopen with --base ORIGINAL.ron and, if needed, --owners ORIGINAL-kit.json")
                scene = base.resolve(strict=True)
                base = None
        elif editing_files(folder):
            raise ValueError("Missing or invalid Studio export manifest. Restore the complete map directory.")

    if base is not None:
        raise ValueError("--base is only for legacy Studio exports")
    raw = scene.read_bytes()
    with TemporaryDirectory() as temporary:
        # Describe a private copy of exactly the bytes the editor fingerprints.
        tmp = Path(temporary)
        base = tmp / "base.ron"
        base.write_bytes(raw)
        out = tmp / "land.json"
        run(checker, base, "--describe-land", out)
        data = json.loads(out.read_bytes())
        context = relief_context(data, checker, base, tmp / "relief.bin") if view else None
    if owners is None and scene.name.casefold() == "scene.ron":
        # Discover owners against the *resolved base*, including --base
        # recovery. Keep the same precedence as a directly opened kit.
        meta = scene.with_name("world.json")
        candidate = scene.with_name("kit.json")
        info = json.loads(meta.read_bytes()) if meta.is_file() else {}
        if not isinstance(info, dict):
            raise ValueError("Invalid world manifest")
        if info.get("schema") == "world-kit/1":
            owners = meta
        elif candidate.is_file():
            owners = candidate
    layers = maps.prepare(data, raw, owners)
    # Only a native checker that knows the player-tank mode may offer it.
    # Keep this UI capability outside the source and command fingerprint.
    if data.get("canSpawn") is True:
        layers[0]["canSpawn"] = True
        if data.get("spawnBounds") is not None:
            layers[0]["spawnBounds"] = data["spawnBounds"]
    if history is not None:
        project = layers[0]
        original = project
        if (folder / "source/upland.json").is_file():
            profile = upland_tool().read_profile(folder, history["source"])
            # Bind the verified history to this base before allowing a seed change.
            original = dict(project, source=upland_tool().signature(dict(profile, base=project["source"])))
        if (history["source"] != original["source"]
                and record.get("editing") == "studio-source/1"):
            raise ValueError("The archived base and owners passed verification, but the current "
                             "Studio catalogue or source format differs. Reopen with the original "
                             "Studio version and model library.")
        project["commands"] = maps.validate(history, original)
        # The verified surface records which skyline was requested.
        # Keep it when reopening, independent of the physical brush history.
        inputs = world_build.previous(folder / "surface").get("inputs")
        if isinstance(inputs, dict) and inputs.get("recipe") == "alpine_fields":
            project["mountains"] = "alpine"
        if (folder / "source/spawn.json").is_file():
            if type(data.get("canSpawn")) is not bool:
                raise ValueError("This map has a player tank. Rebuild asset-studio-check with "
                                 "the foundry feature or supply a current --checker.")
            project["spawn"] = read_spawn(folder)
    if profile is not None or upland is not None:
        layers = upland_tool().layers_for(layers, profile, upland)
    if context is not None:
        layers[0]["reliefView"] = context
    return raw, layers


def identify(plan, project):
    # A user-supplied plan is a complete replacement, including an empty one.
    return maps.validate(read_plan(plan), project) if plan else project.get("commands", [])


def import_layout(layout, layers, history, at, *, objects_only=False):
    """Translate an expanded library layout as a rigid group of editable place commands."""
    project = layers[0]
    previous = project.get("commands", [])
    if history[:len(previous)] != previous:
        raise ValueError("The target plan must retain the published history as a prefix")
    _, scene, report = studio_library.compile_plan(layout)
    objects = [p for p in report["placements"] if p["type"] == "object"]
    omitted = [p["instance"] for p in report["placements"] if p["type"] != "object"]
    if omitted and not objects_only:
        raise ValueError("Cannot import bodies: " + ", ".join(omitted) +
                         ". Use --objects-only to explicitly omit them.")
    if not objects:
        raise ValueError("No static objects to import")
    dx = at[0]-min(p["at"][0] for p in objects)
    dz = at[1]-min(p["at"][2] for p in objects)
    commands = list(history)
    for p in objects:
        variant = "" if p["variant"] == "default" else "_"+p["variant"]
        key = "studio_"+p["id"]+variant
        x, _, z = p["at"]
        w, _, d = p["size"]  # already turned and scaled by the library
        if key not in project["models"]:
            raise ValueError(f"Missing map model {key}")
        commands.append(dict(kind="place", model=key, x=x+dx+w//2, z=z+dz+d//2,
                             scale=p["scale"], yaw=p["yaw"]))
    plan = maps.wrap(project, commands)
    patch, rows, _ = maps.compile_plan(plan, *layers)
    # Only a common XYZ translation is permitted. Reject even a one-dm
    # mismatch in an opening, air cut, level, turned profile or block order.
    blocks = world_kit.blocks(scene)
    placed = [r for r in rows if r[8] >= len(history)]
    if len(placed) != len(blocks) or maps.kit(placed, "scene.ron")["owners"] != report["owners"]:
        raise ValueError("Layout block count or owners changed")
    dy = placed[0][1]-blocks[0][1]
    for row, (x, y, z, u, v, w, mat) in zip(placed, blocks, strict=True):
        if row[:7] != [x+dx, y+dy, z+dz, u+dx, v+dy, w+dz, mat]:
            raise ValueError("Layout geometry or relative height changed. Check the target grades.")
    # A lintel can span rising soil. Keep the full source clearance under it.
    ox, oz = project["origin"]
    cell = project["cell"]
    heights = np.asarray(patch["heights"], np.int32).reshape(project["rows"], project["cols"])
    offset = maps.residual(project)
    for p in objects:
        x, y, z = p["at"]
        w, _, d = p["size"]
        x, z = x+dx-ox, z+dz-oz
        if project["interpolated"]:
            ground = maps.studio_land.ground_window(heights, cell, x, z, x+w, z+d, offset=offset)
        else:
            ground = heights[z//cell:(z+d-1)//cell+1, x//cell:(x+w-1)//cell+1]
        if np.any(ground != y+dy):
            raise ValueError(f"Uneven footprint under {p['instance']}. Check clearance and support.")
    summary = f"{len(objects)} objects | translation dm {dx} {dy} {dz} | objects only, no terrain or reservations"
    if omitted:
        summary += " | omitted: " + ", ".join(omitted)
    return plan, summary


def focus(p, rows, heights):
    """Start on the largest shoreline with neighbouring land in the frame."""
    dx, _, dz = p["size"]
    scale = max(dx, dz)
    water = max((b for b in rows if b[6] == 11),
                key=lambda b: (b[3]-b[0])*(b[5]-b[2]), default=None)
    if water:
        x, z = (water[0]+water[3])//2, (water[2]+water[5])//2
        span = min(scale*.82, max(scale*.20, (water[3]-water[0])*4, (water[5]-water[2])*5))
        return [x, water[4], z, int(span)]
    x, z = p["cols"]//2, p["rows"]//2
    return [p["origin"][0]+x*p["cell"], int(heights[z,x]),
            p["origin"][1]+z*p["cell"], int(scale*.64)]


def workshop_items():
    """Only library layout constraints. Physical parts stay in the world catalogue."""
    items = []
    for key, (card, _) in studio_library.MODELS.items():
        shapes = []
        try:
            for variant in card["variants"]:
                for scale in card["scales"]:
                    model = studio_library.model(key, variant, scale)
                    shapes.append(dict(variant=variant, scale=scale, size=model["size"],
                                       step=model["step"], blockCount=len(model["parts"])))
        except FileNotFoundError:
            if card["type"] != "stock":
                raise
            # The map editor remains usable without the optional stock body pack.
            continue
        if shapes:
            items.append(dict(id=key, type=card["type"], title=card["title"], models=shapes))
    return items


def workshop_examples(items):
    """Bundle complete plans for offline use. Keep optional stock dependencies explicit."""
    available = {item["id"] for item in items}
    result = {}
    for key, title in studio_library.LAYOUT_EXAMPLES.items():
        try:
            plan = studio_library.example_plan(key)
            if (not isinstance(plan, dict) or plan.get("schema") != "studio-plan/1"
                    or not isinstance(plan.get("placements"), list) or not plan["placements"]):
                raise ValueError("expected a studio-plan/1 layout with placements")
            if any(not isinstance(row, dict) or row.get("id") not in available for row in plan["placements"]):
                raise ValueError("required workshop model unavailable")
            raw = encoded(plan)
            if len(raw.encode("utf8")) > 512 * 1024:
                raise ValueError("layout exceeds 512 KiB")
        except (OSError, ValueError, TypeError, RecursionError) as exc:
            print(f"Skipping workshop example {key}: {exc}", file=sys.stderr)
            continue
        result[key] = dict(title=title, raw=raw)
    return result


def document(project):
    def read(name):
        return (UI / name).read_text(encoding="utf8")
    js = "\n".join(read(name+".js") for name in (
        "../studio_editor/layout", "../studio_editor/recipes", "land", "sites", "transfer", "view", "relief_view", "ui", "bridge"))
    if "</script" in js.lower():
        raise ValueError("Unexpected script terminator in editor source")
    text = encoded(project).replace("<", r"\u003c")
    tags = '<script id="project" type="application/json">'+text+"</script>\n<script>"+js+"</script>"
    return (read("index.html").replace("<!--STYLE-->", "<style>"+read("world.css")+"</style>")
            .replace("<!--SCRIPTS-->", tags))


def packed(layers):
    p, rows, base, material, mask = layers
    pack = (base.astype(np.uint16) << 4) | material
    return dict(samples=base64.b64encode(pack.astype(">u2").tobytes()).decode("ascii"),
                reservations=base64.b64encode(mask.astype("u1").tobytes()).decode("ascii"),
                blocks=rows, focus=focus(p, rows, base))


def free_target(name, extension=""):
    target = name + extension
    serial = 1
    while (ROOT / target).exists() or (ROOT / target).is_symlink():
        suffix = "" if serial == 1 else f"-{serial}"
        target = f"{name}-next{suffix}{extension}"
        serial += 1
    return target


def examples(args):
    """Commands for the checkout root. Keep machine-specific paths out of shared HTML."""
    pieces = ["python scripts/asset-studio.py world build \"__PLAN__\""]
    for option in ("scene", "owners", "base"):
        item = getattr(args, option, None)
        if item is None:
            continue
        path = item.resolve()
        if not path.is_relative_to(ROOT):
            return {}
        relative = path.relative_to(ROOT).as_posix()
        # These hints can be pasted in PowerShell and cmd.exe. Fall back to
        # the editable template for metacharacters or an unusual filename.
        if not re.fullmatch(r"[\w. /()\-]+", relative) or "__PLAN__" in relative:
            return {}
        pieces.append(f'--{option} "{relative}"')
    layout_source = " ".join(pieces[1:])
    target = free_target("out/map")
    pieces.append(f'--out "{target}"')
    return dict(mapTarget=target, fordTarget=free_target("out/ford-check"),
                layoutSource=layout_source, layoutTarget=free_target("out/world-layout", ".json"),
                buildExample=" ".join(pieces),
                verifyExample=f'python scripts/asset-studio.py world verify "{target}"')


def editor(args, layers):
    if __package__:
        from . import studio_world_assets as assets
    else:
        import studio_world_assets as assets
    project, rows, *_ = layers
    if "spawn" in project and not project.get("canSpawn"):
        raise ValueError("The source does not support moving the player tank in this editor. "
                         "Rebuild with --no-spawn to remove it or keep the original map.")
    # Keep inherited terrain distinct from an explicit command template.
    # The sampler measures map size in dm, independently of the brush grid.
    project["hasHorizon"] = bool(world_build.ws.terrain_belt.rings(
        project["size"][2] // world_build.ws.PITCH))
    if getattr(args, "mountains", None):
        project["mountainPreset"] = args.mountains
    commands = identify(args.plan, project)
    overview = packed(layers)
    if commands:
        patch, edited, _ = maps.compile_plan(maps.wrap(project, commands), *layers)
        final = np.asarray(patch["heights"]).reshape(project["rows"], project["cols"])
        overview["focus"] = focus(project, edited, final)
    project.update(overview, **examples(args), name=args.name or args.scene.stem,
                   href="Voxel-Studio.html", commands=commands, workshop=workshop_items())
    project["layoutExamples"] = workshop_examples(project["workshop"])
    if args.focus:
        project["focus"] = args.focus
    project.update(assets.bundle(rows, project["models"], surfaces=args.surfaces))
    assets.decorate(project["models"], project["materials"], surfaces=args.surfaces)
    return document(project)


def ground_paint(project, rows, grass, folder):
    if __package__:
        from . import studio_ground_paint
    else:
        import studio_ground_paint
    masks = studio_ground_paint.layers(project, rows, grass, world_build.ws.PITCH)
    if not masks:
        return None
    folder.mkdir(parents=True)
    for name, pair in masks.items():
        Image.fromarray(pair).save(folder / (name + ".png"))
    return folder


def check_scene(checker, path, spawn=None):
    options = [] if spawn is None else ["--check-spawn", *spawn]
    result = run(checker, path, *options)
    match = re.search(r"tick and restore ([0-9a-f]{16})\b", result)
    if not match:
        raise ValueError("The scene did not complete its native save and resume check")
    return match[1]


def file_hashes(root):
    listing = {}
    for f in sorted(root.rglob("*")):
        if f.is_symlink():
            raise ValueError("References outside a map package are not supported")
        if f.is_file() and f != root / "world.json":
            listing[f.relative_to(root).as_posix()] = maps.digest(f.read_bytes())
    return listing


def read_spawn(folder):
    # Optional revision metadata, covered by file_hashes. Keep the base
    # and plan identity independent of the final player spawn.
    at = read_plan(folder / "source/spawn.json")
    if (not isinstance(at, list) or len(at) != 2
            or any(type(v) is not int or not 0 <= v <= 2**31-1 for v in at)):
        raise ValueError("Invalid source/spawn.json, expected integer X Z in dm")
    return at


def read_zone_count(checker, path):
    raw = run(checker, path, "--zone-count")
    if not re.fullmatch(r"[0-9]{1,2}", raw) or int(raw) > 16:
        raise ValueError("Invalid authored zone count")
    return int(raw)


def args_for(folder, checker=None):
    result = ["--scene", str(folder / "scene.ron"), "--ground-survey", str(folder / "surface/survey.bin")]
    if (folder / "kit.json").is_file():
        result.extend(["--world-kit", str(folder / "kit/manifest.json")])
    # Match play-range.ps1 -WorldFolder. Old manifests have no zone count.
    record = json.loads((folder / "world.json").read_bytes())
    zones = record.get("zones", 0)
    if "zones" not in record and checker is not None:
        # Old distributions without the checker can still preview the
        # overview. The build and verify commands always supply the parser.
        zones = read_zone_count(checker, folder / "scene.ron")
    if type(zones) is not int or not 0 <= zones <= 16:
        raise ValueError("Invalid Studio zone count")
    if zones or (folder / "source/spawn.json").is_file():
        result.extend(["--drive", "--skip-menu"])
        if zones:
            result.extend(["--zone", "1"])
    else:
        result.extend(["--view", "overview", "--skip-menu"])
    result.extend(["--fps-limit", "60", "--compute-workers", "1",
                   "--physics-workers", "1", "--nav-workers", "1"])
    return result


def validate_files(folder):
    scene = folder / "scene.ron"
    visuals = (folder / "kit") if (folder / "kit.json").is_file() else None
    if visuals:
        if json.loads((visuals / "world.json").read_bytes()) != json.loads((folder / "kit.json").read_bytes()):
            raise ValueError("Owner recipe mismatch")
        world_kit.check_bindings(scene.read_bytes(), (visuals / "owners.bin").read_bytes())
    return surveys.check(scene, folder / "surface", kit=visuals)


def verify(folder, checker, sampler, *, replay=True):
    record = json.loads((folder / "world.json").read_bytes())
    if (not isinstance(record, dict) or record.get("schema") != "studio-export/1"
            or record.get("files") != file_hashes(folder)):
        raise ValueError("Scene, terrain, plan or kit files have changed since the export")
    plan = read_plan(folder / "plan.json")
    if (not isinstance(plan, dict) or plan.get("schema") != maps.SCHEMA
            or plan.get("source") != record["source"] or not isinstance(plan.get("commands"), list)
            or len(plan["commands"]) != record["commands"]):
        raise ValueError("Map history does not match the export manifest")
    spawn = None
    if "editing" in record or (folder / "source").exists():
        if (record.get("editing") != "studio-source/1"
                or not (folder / "source/base.ron").is_file()
                or not (folder / "source/kit.json").is_file()):
            raise ValueError("Missing or unsupported Studio editing source")
        if (folder / "source/spawn.json").is_file():
            spawn = read_spawn(folder)
    if (folder / "source/upland.json").is_file():
        if record.get("editing") != "studio-source/1":
            raise ValueError("Upland requires an editable Studio source")
        upland_tool().read_profile(folder, record["source"])
    if validate_files(folder)["survey_sha256"] != record["survey"]:
        raise ValueError("Survey provenance mismatch")
    if replay:
        path = folder / "scene.ron"
        if "zones" in record and (type(record["zones"]) is not int
                                  or record["zones"] != read_zone_count(checker, path)):
            raise ValueError("Studio zone count differs from the published scene")
        run(sampler, path, "--check", folder / "surface/survey.bin")
        if check_scene(checker, path, spawn) != record["state"]:
            raise ValueError("Simulation state diverged after loading the published map")
    return record


def build(raw, layers, plan, out, checker, sampler):
    out = output_path(out)
    project = layers[0]
    patch, rows, grass = maps.compile_plan(plan, *layers)
    if out.exists():
        raise ValueError("Choose an unused map directory")
    out.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=out.parent) as temporary:
        base = Path(temporary)
        stage = base / "map"
        stage.mkdir()
        save_source(stage, raw, layers[1])
        if "upland" in project:
            write(stage / "source/upland.json", encoded(project["upland"]))
        write(base / "patch.json", encoded(patch))
        scene = stage / "scene.ron"
        deployment = []
        if "spawn" in project:
            write(stage / "source/spawn.json", encoded(project["spawn"]))
            deployment = ["--spawn", *read_spawn(stage)]
        run(checker, stage / "source/base.ron", "--apply-land", base / "patch.json", scene,
            *deployment)
        # A tick and a real save/load here catch unsupported objects and stale
        # references before the more expensive art and survey bakes.
        state = check_scene(checker, scene, project.get("spawn"))
        spec = maps.kit(rows, "scene.ron")
        if spec["owners"]:
            write(stage / "kit.json", encoded(spec))
            world_kit.write_kit(spec, scene.read_bytes(), stage / "kit", 1, False)
        paint = ground_paint(dict(project, heights=patch["heights"], originalCount=len(layers[1])),
                             rows, grass, stage / "paint")
        # Only the checked game survey and binding records travel with the map.
        # Builder diagnostics reference the temporary source tree.
        work = stage / "work"
        world_build.compile_map(scene, work, exe=sampler, paint=paint,
                                mode=project.get("mountains", "landscape"))
        surveys.seal_source(work, scene)
        shipment = stage / "surface"
        shipment.mkdir()
        # The diagnostic index contains the temporary source location. Keep
        # only hashes of files that actually travel in the sealed package.
        record = json.loads((work / "build.json").read_bytes())
        members = ("manifest.json", "survey.bin")
        record["outputs"] = {name: record["outputs"][name] for name in members}
        write(shipment / "build.json", encoded(record))
        for name in members:
            (shipment / name).write_bytes((work / name).read_bytes())
        work.rename(base / "diagnostics")
        write(stage / "plan.json", encoded(plan))
        status = validate_files(stage)
        record = dict(schema="studio-export/1", editing="studio-source/1",
                      source=project["source"], state=state,
                      commands=len(plan["commands"]), blocks=len(rows), zones=project["zoneCount"],
                      owners=sum(map(len, spec["owners"].values())),
                      water=sum((u-x)*(v-y)*(w-z) for x,y,z,u,v,w,m,*_ in rows if m == 11),
                      survey=status["survey_sha256"], layers=status["layers"], files=file_hashes(stage))
        write(stage / "world.json", encoded(record))
        verify(stage, checker, sampler, replay=False)
        stage.rename(out)
    return record


def capture_route(cameras):
    # Accept the same comma form as world_proof or eight separate CLI numbers.
    specs = []
    for values in cameras or ():
        if len(values) not in (1, 8):
            raise ValueError("--camera expects eye XYZ, aim XYZ, span and FOV")
        specs.append(",".join(values))
    route = world_proof.route_for(cameras=specs) or {"overview": None}
    for pose in route.values():
        if pose is None:
            continue
        # parse_cameras uses f32. Reject overflow and directions that
        # collapse to vertical on the client instead of falling back to orbit.
        with np.errstate(over="ignore", invalid="ignore"):
            f = np.asarray(pose, dtype=np.float32)
            dx, dy, dz = f[:3]-f[3:6]
            horizontal = np.sqrt(dx*dx+dz*dz)
            distance = np.sqrt(horizontal*horizontal+dy*dy)
        if (not np.isfinite(f).all() or horizontal <= np.float32(.01)
                or not .15 < distance < 20000 or pose[6] > 0 and f[6] == 0):
            raise ValueError("Camera target must be off vertical and within the native 20000 dm view")
    return route


def capture(args, checker, sampler):
    folder, out = args.folder.resolve(strict=True), output_path(args.out)
    if out == folder or out.is_relative_to(folder) or out.exists():
        raise ValueError("Use a new capture directory outside the published map")
    if not re.fullmatch(r"[1-9][0-9]{2,3},[1-9][0-9]{2,3}", args.size):
        raise ValueError("Expected --size WIDTH,HEIGHT, for example 1600,900")
    w, h = map(int, args.size.split(","))
    if not (960 <= w <= 4096 and 540 <= h <= 4096 and w*h <= 4096*2160):
        raise ValueError("Use at least 960x540 and at most 4096 pixels per side within a 4096x2160 budget")
    route = capture_route(args.camera)
    exe = args.exe.resolve(strict=True)
    if not exe.is_file():
        raise ValueError("--exe must be the native blast client")
    if args.zone is not None and args.zone < 1:
        raise ValueError("Zone numbers start at 1")
    manifest = folder / "world.json"
    fingerprint = world_proof.fingerprint
    before = fingerprint(manifest)
    record = verify(folder, checker, sampler)
    scene, survey = folder / "scene.ron", folder / "surface/survey.bin"
    kit = folder / "kit/manifest.json" if (folder / "kit.json").is_file() else None
    if bool(record["owners"]) != (kit is not None):
        raise ValueError("Missing or unexpected world-kit for the published owners")
    if args.zone is not None:
        # Older maps lack a zones count. Check the actual exported RON
        # rather than the source history or the editable metadata.
        with TemporaryDirectory() as tmp:
            land = Path(tmp) / "field.json"
            run(checker, scene, "--describe-land", land)
            count = len(json.loads(land.read_bytes())["zones"])
        if args.zone > count:
            raise ValueError(f"--zone {args.zone} is unavailable in this map ({count} zones)")
    binary = fingerprint(exe)
    # Reserve once for this session. On rejection the log stays available,
    # but only a complete, rechecked capture receives capture.json.
    out.mkdir(parents=True)
    proof = world_capture.capture_scene(
        scene, exe, out, args.look, route, args.size, survey=survey,
        zone=args.zone, world_kit=kit, studio=True, path_tracing=args.path_tracing,
        expect_water=record.get("water", 0) > 0, allow_old_water_log=args.allow_old_water_log)
    if (before != fingerprint(manifest) or binary != fingerprint(exe)
            or file_hashes(folder) != record["files"]):
        raise ValueError("Published map or native client changed during capture")
    frames = []
    for (name, camera), terrain, water in zip(route.items(), proof["terrain"], proof["water"], strict=True):
        path = out / f"{name}.png"
        with Image.open(path) as frame:
            if frame.format != "PNG" or frame.size != (w, h):
                raise ValueError(f"Wrong image type or size in {path}")
            frame.verify()
        frames.append(dict(file=path.name, image_sha256=fingerprint(path),
                           camera=camera, terrain=terrain, water=water))
    log = out / "capture.log"
    result = dict(schema="world-capture/1", world_sha256=before,
                  scene_sha256=record["files"]["scene.ron"], plan_sha256=record["files"]["plan.json"],
                  survey_sha256=record["survey"], ground_key=proof["ground_key"],
                  kit_manifest_sha256=record["files"].get("kit/manifest.json"),
                  verified_state=record["state"], exe_sha256=binary, look=args.look, zone=args.zone,
                  dimensions=[w, h], path_dispatch=proof["path_dispatch"], frames=frames,
                  log=log.name, log_sha256=fingerprint(log))
    write(out / "capture.json", encoded(result))
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ["new", "editor", "build", "verify", "capture", "river", "import-layout"]:
        sub = commands.add_parser(name)
        sub.add_argument("--checker", type=Path)
        if name in ("build", "verify", "capture"):
            sub.add_argument("--sampler", type=Path)
        if name in ("verify", "capture"):
            sub.add_argument("folder", type=Path)
        if name != "verify":
            sub.add_argument("--out", type=Path, required=True)
        if name == "capture":
            sub.add_argument("--camera", action="append", nargs="+", metavar="N",
                             help="eye XYZ, aim XYZ, vertical span (0 = perspective), FOV. Repeat for each view")
            sub.add_argument("--size", default="1600,900", metavar="WIDTH,HEIGHT")
            sub.add_argument("--look", choices=tuple(world_proof.LOOKS), default="golden")
            sub.add_argument("--zone", type=int, help="optional 1-based native map zone")
            sub.add_argument("--path-tracing", action="store_true")
            sub.add_argument("--allow-old-water-log", action="store_true",
                             help="accept older clients with no WATER_FRAME markers and record water as unverified")
            sub.add_argument("--exe", type=Path, default=world_capture.EXE)
        if name == "new":
            sub.add_argument("--side", type=int, default=2048, help="side in dm, multiple of 32")
        if name in ("editor", "build", "river", "import-layout"):
            sub.add_argument("--scene", type=Path, default=DEFAULT)
            sub.add_argument("--owners", type=Path, help="explicit world-kit/1 recipe")
            sub.add_argument("--base", type=Path, help="original RON for a legacy Studio export")
            terrain = sub.add_mutually_exclusive_group()
            terrain.add_argument("--upland", type=int, metavar="SEED",
                                 help="Weather exposed uplands before physical edits (seed 0..4294967295)")
            terrain.add_argument("--no-upland", dest="upland", action="store_const", const="off",
                                 help="Return to the original grid before replaying the embedded plan")
        if name == "editor":
            sub.add_argument("--name")
            sub.add_argument("--surfaces", type=Path)
            sub.add_argument("--focus", type=int, nargs=4, metavar=("X", "Y", "Z", "SPAN"))
        if name in ("editor", "river", "import-layout"):
            sub.add_argument("--plan", type=Path, help="complete plan, defaults to embedded history")
        if name == "import-layout":
            sub.add_argument("layout", type=Path, help="studio-plan/1 props only, no terrain or reservations")
            sub.add_argument("--at", type=int, nargs=2, required=True, metavar=("X", "Z"),
                             help="target minimum X and Z of the static group in dm")
            sub.add_argument("--objects-only", action="store_true",
                             help="explicitly omit bodies and list each skipped instance")
        if name == "river":
            studio_river.options(sub)
        if name in ("editor", "build"):
            sub.add_argument("--mountains", choices=("alpine", "landscape"),
                             help="Set the exterior in the editor's build command or published map, "
                                  "retaining physical brush strokes")
        if name == "build":
            deployment = sub.add_mutually_exclusive_group()
            deployment.add_argument("--spawn", type=int, nargs=2, metavar=("X", "Z"),
                                    help="place the player tank on a flat dry pad after edits (dm)")
            deployment.add_argument("--no-spawn", action="store_true",
                                    help="drop the Studio tank on republication")
            sub.add_argument("plan", type=Path, nargs="?", help="complete plan, defaults to embedded history")
    probe = commands.add_parser("ford", help="drive through water and check a midstream restore")
    probe.add_argument("folder", type=Path)
    probe.add_argument("--out", type=Path, required=True)
    probe.add_argument("--probe", type=Path, help="native ford-contact example")
    probe.add_argument("--vehicle", choices=("tank", "strider", "both"), default="both")
    probe.add_argument("--ticks", type=int, default=600, help="maximum per crossing")
    for flag, axis in (("--ford", "Z"), ("--ford-x", "X")):
        probe.add_argument(flag, type=int, nargs=4, metavar=("X", "Z", "X1", "Z1"), action="append",
                           help=f"cross a half-open rectangle along {axis} in dm. Repeat for multiple fords")
    probe.add_argument("--from", dest="start", type=int, nargs=2, metavar=("X", "Z"))
    probe.add_argument("--to", dest="goal", type=int, nargs=2, metavar=("X", "Z"))
    args = parser.parse_args(argv)
    try:
        if args.action != "verify":
            args.out = output_path(args.out)
        if args.action == "ford":
            folder = args.folder.resolve(strict=True)
            spec = studio_ford.routes(args)
            if args.out.exists() or args.out.is_relative_to(folder):
                raise ValueError("Use a new ford report directory outside the published map")
            record = verify(folder, None, None, replay=False)
            meta, _, packed, stride, _ = surveys.read_build(folder / "surface", folder / "scene.ron")
            image = studio_ford.relief(meta, packed[:stride])
            del packed
            studio_ford.prove(folder, args.out, record, meta, image, spec, args.vehicle, args.ticks,
                              native("examples/ford-contact", args.probe), run)
            print(args.out / "index.html")
            return
        if args.action in ("river", "import-layout"):
            if args.out.suffix.lower() != ".json" or args.out.exists():
                raise ValueError("Use a new .json plan outside the publication")
        checker = native("asset-studio-check", args.checker)
        if args.action == "new":
            args.out.parent.mkdir(parents=True, exist_ok=True)
            run(checker, "--blank", args.side, args.out.resolve())
            print(args.out)
            return
        if args.action == "capture":
            result = capture(args, checker, native("landscape-sample", args.sampler))
            print(args.out / "capture.json", "|", len(result["frames"]), "frames |", args.out / result["log"])
            return
        if args.action == "verify":
            sampler = native("landscape-sample", args.sampler)
            out = args.folder.resolve(strict=True)
            record = verify(out, checker, sampler)
        else:
            raw, layers = source(args.scene.resolve(strict=True), checker, args.owners,
                                 base=args.base, upland=args.upland, view=args.action == "editor")
            if "upland" in layers[0]:
                recipe, stats = layers[0]["upland"], layers[0]["uplandStats"]
                print(f"upland seed={recipe['seed']} changed={stats['changed']} "
                      f"max_cut_dm={stats['max_cut_dm']} grid={recipe['grid']}")
            out = args.out.resolve()
            if args.action == "editor":
                out.parent.mkdir(parents=True, exist_ok=True)
                if out.suffix.lower() != ".html":
                    raise ValueError("Use a new .html file for the map editor")
                write(out, editor(args, layers))
                print(f"{out} | {len(layers[0]['models'])} objects | {layers[0]['source']}")
                return
            if (args.action != "import-layout" and args.plan is None and "commands" not in layers[0]
                    and not (args.action == "build" and "upland" in layers[0])):
                raise ValueError("A plain RON requires a plan. Use world editor to create it first.")
            plan = maps.wrap(layers[0], identify(args.plan, layers[0]))
            if args.action in ("river", "import-layout"):
                if args.action == "import-layout":
                    revised, summary = import_layout(read_plan(args.layout), layers, plan["commands"],
                                                     args.at, objects_only=args.objects_only)
                else:
                    revised, summary = studio_river.adapt(plan, layers, args)
                value = encoded(revised)
                if len(value.encode("utf8")) > 8 * 1024 * 1024:
                    raise ValueError("Plan exceeds 8 MiB")
                out.parent.mkdir(parents=True, exist_ok=True)
                write(out, value)
                print(out, "|", summary)
                return
            sampler = native("landscape-sample", args.sampler)
            if args.spawn is not None:
                layers[0]["spawn"] = args.spawn
            elif args.no_spawn:
                layers[0].pop("spawn", None)
            if args.mountains:
                layers[0]["mountains"] = args.mountains
            record = build(raw, layers, plan, out, checker, sampler)
        print(out, "|", record["blocks"], "blocks |", record["layers"], "layers |", record["state"])
        print(subprocess.list2cmdline(["target/release/blast.exe", *args_for(out, checker)]))
    except (OSError, ValueError, KeyError, TypeError, IndexError, OverflowError, RuntimeError, SyntaxError) as e:
        parser.error(str(e))


if __name__ == "__main__":
    main()
