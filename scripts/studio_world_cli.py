"""Offline, editable maps backed by the same RON, WKM3 and ground survey as the game."""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

import numpy as np
from PIL import Image

if __package__:
    from . import asset_studio_survey as surveys, studio_map as maps, world_build, world_kit
else:
    import asset_studio_survey as surveys
    import studio_map as maps
    import world_build, world_kit

ROOT = Path(__file__).resolve().parents[1]
UI = Path(__file__).with_name("studio_world")
DEFAULT = ROOT / "data" / "range-proving-ground-v2.ron"


def encoded(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def write(path, value):
    with path.open("x", encoding="utf8", newline="\n") as handle:
        handle.write(value)


def output_path(path):
    """Guard *before* mkdir or temporary staging, also through directory links."""
    target = path.resolve()
    for folder in target.parents:
        if not (folder / "scene.ron").is_file():
            continue
        # Also protect a damaged export whose manifest is no longer readable.
        package = ((folder / "source/base.ron").is_file() or
                   ((folder / "plan.json").is_file() and (folder / "surface").is_dir()))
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


def source(scene, checker, owners=None, *, base=None):
    """A package reopens its original grid plus the entire editable plan."""
    history = None
    folder = scene.parent
    if scene.name.casefold() == "scene.ron":
        # The kit's copy has the same physical RON but no separate history.
        if (folder.name == "kit" and (folder.parent / "kit.json").is_file()
                and (folder.parent / "world.json").is_file()):
            folder = folder.parent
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
        elif (folder / "source/base.ron").exists() or (
                (folder / "plan.json").is_file() and (folder / "surface").is_dir()):
            raise ValueError("Missing or invalid Studio export manifest. Restore the complete map directory.")
        elif owners is None and record.get("schema") == "world-kit/1":
            owners = meta
    if base is not None:
        raise ValueError("--base is only for legacy Studio exports")
    raw = scene.read_bytes()
    with TemporaryDirectory() as folder:
        # Describe a private copy of exactly the bytes the editor fingerprints.
        tmp = Path(folder)
        base = tmp / "base.ron"
        base.write_bytes(raw)
        out = tmp / "land.json"
        run(checker, base, "--describe-land", out)
        data = json.loads(out.read_bytes())
    if owners is None:
        candidate = scene.with_name("kit.json")
        if candidate.is_file() and scene.name.casefold() == "scene.ron":
            owners = candidate
    layers = maps.prepare(data, raw, owners)
    if history is not None:
        project = layers[0]
        if (history["source"] != project["source"]
                and record.get("editing") == "studio-source/1"):
            raise ValueError("The archived base and owners passed verification, but the current "
                             "Studio catalogue or source format differs. Reopen with the original "
                             "Studio version and model library.")
        project["commands"] = maps.validate(history, project)
    return raw, layers


def identify(plan, project):
    # A user-supplied plan is a complete replacement, including an empty one.
    return maps.validate(read_plan(plan), project) if plan else project.get("commands", [])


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


def document(project):
    def read(name):
        return (UI / name).read_text(encoding="utf8")
    js = "\n".join(read(name+".js") for name in ("land", "sites", "view", "ui", "bridge"))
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
    target = "out/map"
    if (ROOT / target).exists():
        target = "out/map-next"
        serial = 2
        while (ROOT / target).exists():
            target = f"out/map-next-{serial}"
            serial += 1
    pieces.append(f'--out "{target}"')
    return dict(buildExample=" ".join(pieces),
                verifyExample=f'python scripts/asset-studio.py world verify "{target}"')


def editor(args, layers):
    if __package__:
        from . import studio_world_assets as assets
    else:
        import studio_world_assets as assets
    project, rows, *_ = layers
    commands = identify(args.plan, project)
    overview = packed(layers)
    if commands:
        patch, edited, _ = maps.compile_plan(maps.wrap(project, commands), *layers)
        final = np.asarray(patch["heights"]).reshape(project["rows"], project["cols"])
        overview["focus"] = focus(project, edited, final)
    project.update(overview, **examples(args), name=args.name or args.scene.stem,
                   href="Voxel-Studio.html", commands=commands)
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


def check_scene(checker, path):
    result = run(checker, path)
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


def args_for(folder):
    result = ["--scene", str(folder / "scene.ron"), "--ground-survey", str(folder / "surface/survey.bin")]
    if (folder / "kit.json").is_file():
        result.extend(["--world-kit", str(folder / "kit/manifest.json")])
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
    if "editing" in record or (folder / "source").exists():
        if (record.get("editing") != "studio-source/1"
                or not (folder / "source/base.ron").is_file()
                or not (folder / "source/kit.json").is_file()):
            raise ValueError("Missing or unsupported Studio editing source")
    if validate_files(folder)["survey_sha256"] != record["survey"]:
        raise ValueError("Survey provenance mismatch")
    if replay:
        path = folder / "scene.ron"
        run(sampler, path, "--check", folder / "surface/survey.bin")
        if check_scene(checker, path) != record["state"]:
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
        write(base / "patch.json", encoded(patch))
        scene = stage / "scene.ron"
        run(checker, stage / "source/base.ron", "--apply-land", base / "patch.json", scene)
        # A tick and a real save/load here catch unsupported objects and stale
        # references before the more expensive art and survey bakes.
        state = check_scene(checker, scene)
        spec = maps.kit(rows, "scene.ron")
        if spec["owners"]:
            write(stage / "kit.json", encoded(spec))
            world_kit.write_kit(spec, scene.read_bytes(), stage / "kit", 1, False)
        paint = ground_paint(dict(project, heights=patch["heights"], originalCount=len(layers[1])),
                             rows, grass, stage / "paint")
        # Only the checked game survey and binding records travel with the map.
        # Builder diagnostics reference the temporary source tree.
        work = stage / "work"
        world_build.compile_map(scene, work, exe=sampler, paint=paint, mode="landscape")
        surveys.seal_source(work, scene)
        shipment = stage / "surface"
        shipment.mkdir()
        for name in ("build.json", "manifest.json", "survey.bin"):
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


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for name in ["new", "editor", "build", "verify"]:
        sub = commands.add_parser(name)
        sub.add_argument("--checker", type=Path)
        if name in ("build", "verify"):
            sub.add_argument("--sampler", type=Path)
        if name == "verify":
            sub.add_argument("folder", type=Path)
        else:
            sub.add_argument("--out", type=Path, required=True)
        if name == "new":
            sub.add_argument("--side", type=int, default=2048, help="side in dm, multiple of 32")
        if name in ("editor", "build"):
            sub.add_argument("--scene", type=Path, default=DEFAULT)
            sub.add_argument("--owners", type=Path, help="explicit world-kit/1 recipe")
            sub.add_argument("--base", type=Path, help="original RON for a legacy Studio export")
        if name == "editor":
            sub.add_argument("--name")
            sub.add_argument("--surfaces", type=Path)
            sub.add_argument("--focus", type=int, nargs=4, metavar=("X", "Y", "Z", "SPAN"))
            sub.add_argument("--plan", type=Path)
        if name == "build":
            sub.add_argument("plan", type=Path, nargs="?", help="complete plan, defaults to embedded history")
    args = parser.parse_args(argv)
    try:
        if args.action != "verify":
            args.out = output_path(args.out)
        checker = native("asset-studio-check", args.checker)
        if args.action == "new":
            args.out.parent.mkdir(parents=True, exist_ok=True)
            run(checker, "--blank", args.side, args.out.resolve())
            print(args.out)
            return
        if args.action == "verify":
            sampler = native("landscape-sample", args.sampler)
            out = args.folder.resolve(strict=True)
            record = verify(out, checker, sampler)
        else:
            raw, layers = source(args.scene.resolve(strict=True), checker, args.owners, base=args.base)
            out = args.out.resolve()
            if args.action == "editor":
                out.parent.mkdir(parents=True, exist_ok=True)
                if out.suffix.lower() != ".html":
                    raise ValueError("Use a new .html file for the map editor")
                write(out, editor(args, layers))
                print(f"{out} | {len(layers[0]['models'])} objects | {layers[0]['source']}")
                return
            if args.plan is None and "commands" not in layers[0]:
                raise ValueError("A plain RON requires a plan. Use world editor to create it first.")
            plan = maps.wrap(layers[0], identify(args.plan, layers[0]))
            sampler = native("landscape-sample", args.sampler)
            record = build(raw, layers, plan, out, checker, sampler)
        print(out, "|", record["blocks"], "blocks |", record["layers"], "layers |", record["state"])
        print(subprocess.list2cmdline(["target/release/blast.exe", *args_for(out)]))
    except (OSError, ValueError, KeyError, TypeError, IndexError, OverflowError) as e:
        parser.error(str(e))


if __name__ == "__main__":
    main()
