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


def source(scene, checker, owners=None):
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
        if candidate.is_file() and scene.name == "scene.ron":
            owners = candidate
    return raw, maps.prepare(data, raw, owners)


def identify(plan, project):
    return (maps.validate(json.loads(plan.read_bytes()), project) if plan else [])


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


def editor(args, layers):
    if __package__:
        from . import studio_world_assets as assets
    else:
        import studio_world_assets as assets
    project, rows, *_ = layers
    commands = identify(args.plan, project)
    if commands:
        maps.compile_plan(maps.wrap(project, commands), *layers)
    project.update(packed(layers), name=args.name or args.scene.stem,
                   href="Voxel-Studio.html", commands=commands)
    if args.focus:
        project["focus"] = args.focus
    project.update(assets.bundle(rows, project["models"], surfaces=args.surfaces))
    assets.decorate(project["models"], project["materials"], surfaces=args.surfaces)
    return document(project)


def grass_mask(project, grass, folder):
    """Sample the authored mask at the engine survey centres; never stretch it."""
    if not grass.any():
        return None
    pitch = world_build.ws.PITCH
    ox, oz = project["origin"]
    side, _, depth = project["size"]
    x = (np.arange(side//pitch)*pitch+pitch//2-ox)//project["cell"]
    z = (np.arange(depth//pitch)*pitch+pitch//2-oz)//project["cell"]
    valid = ((z >= 0) & (z < project["rows"]))[:, None] & ((x >= 0) & (x < project["cols"]))
    density = grass[np.ix_(z.clip(0, grass.shape[0]-1), x.clip(0, grass.shape[1]-1))]
    live = valid & (density != 0)
    if not live.any():
        raise ValueError("The grass stroke covers no survey sample. Increase its radius.")
    lum = np.where(density == 255, 0, (density.astype(np.uint16)*255+50)//100)
    pair = np.stack((lum, live.astype(np.uint8)*255), axis=-1).astype(np.uint8)
    folder.mkdir(parents=True)
    Image.fromarray(pair).save(folder / "grass.png")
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
    if record.get("schema") != "studio-export/1" or record.get("files") != file_hashes(folder):
        raise ValueError("Scene, terrain, plan or kit files have changed since the export")
    if validate_files(folder)["survey_sha256"] != record["survey"]:
        raise ValueError("Survey provenance mismatch")
    if replay:
        path = folder / "scene.ron"
        run(sampler, path, "--check", folder / "surface/survey.bin")
        if check_scene(checker, path) != record["state"]:
            raise ValueError("Simulation state diverged after loading the published map")
    return record


def build(raw, layers, plan, out, checker, sampler):
    project = layers[0]
    patch, rows, grass = maps.compile_plan(plan, *layers)
    if out.exists():
        raise ValueError("Choose an unused map directory")
    out.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=out.parent) as temporary:
        base = Path(temporary)
        stage = base / "map"
        stage.mkdir()
        (base / "base.ron").write_bytes(raw)
        write(base / "patch.json", encoded(patch))
        scene = stage / "scene.ron"
        run(checker, base / "base.ron", "--apply-land", base / "patch.json", scene)
        # A tick and a real save/load here catch unsupported objects and stale
        # references before the more expensive art and survey bakes.
        state = check_scene(checker, scene)
        spec = maps.kit(rows, "scene.ron")
        if spec["owners"]:
            write(stage / "kit.json", encoded(spec))
            world_kit.write_kit(spec, scene.read_bytes(), stage / "kit", 1, False)
        paint = grass_mask(project, grass, stage / "paint")
        # Only the checked game payload and binding records travel with the map.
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
        record = dict(schema="studio-export/1", source=project["source"], state=state,
                      commands=len(plan["commands"]), blocks=len(rows),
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
        if name == "editor":
            sub.add_argument("--name")
            sub.add_argument("--surfaces", type=Path)
            sub.add_argument("--focus", type=int, nargs=4, metavar=("X", "Y", "Z", "SPAN"))
            sub.add_argument("--plan", type=Path)
        if name == "build":
            sub.add_argument("plan", type=Path)
    args = parser.parse_args(argv)
    try:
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
            raw, layers = source(args.scene.resolve(strict=True), checker, args.owners)
            out = args.out.resolve()
            if args.action == "editor":
                out.parent.mkdir(parents=True, exist_ok=True)
                if out.suffix.lower() != ".html":
                    raise ValueError("Use a new .html file for the map editor")
                write(out, editor(args, layers))
                print(f"{out} | {len(layers[0]['models'])} objects | {layers[0]['source']}")
                return
            if args.plan.stat().st_size > 8*1024*1024:
                raise ValueError("Plan exceeds 8 MiB")
            plan = json.loads(args.plan.read_bytes())
            sampler = native("landscape-sample", args.sampler)
            record = build(raw, layers, plan, out, checker, sampler)
        print(out, "|", record["blocks"], "blocks |", record["layers"], "layers |", record["state"])
        print(subprocess.list2cmdline(["target/release/blast.exe", *args_for(out)]))
    except (OSError, ValueError, KeyError, TypeError, IndexError, OverflowError) as e:
        parser.error(str(e))


if __name__ == "__main__":
    main()
