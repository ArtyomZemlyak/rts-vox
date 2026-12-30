"""Compile, validate and preview a playable map's visual ground data.

    python -B scripts/world_build.py data/range-alpine-pass.ron --out out/alpine
    python -B scripts/world_build.py data/range-alpine-pass.ron --out out/alpine --paint art/alpine

One 8-bit PNG per editable channel, in native survey coordinates. Alpha=0 keeps
the procedural result. No edits to the RON or the shipped packs are necessary.
"""
import argparse
from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import platform
import subprocess
import sys
from tempfile import TemporaryDirectory

import numpy as np
import PIL
from PIL import Image
import scipy

if __package__:
    from . import world_capture, world_proof, world_survey as ws
else:
    import world_capture
    import world_proof
    import world_survey as ws

RECORD = "build.json"
PACK = "survey.bin"


def digest(data):
    return sha256(data).hexdigest()


def physical_digest(terrain):
    """Key the actual simulation result as well as the RON terrain key."""
    value = sha256(json.dumps([terrain.key, terrain.height.shape, terrain.roads]).encode())
    for col in (terrain.height, terrain.mat, terrain.water, terrain.flags):
        value.update(np.asarray(col, dtype="<u2").tobytes())
    return value.hexdigest()


def read_masks(folder, shape):
    if folder is None:
        return {}
    files = sorted(p for p in folder.iterdir() if p.suffix.lower() == ".png")
    if not files:
        raise ValueError(f"{folder}: expected named paint PNGs")
    masks = {}
    for path in files:
        name = path.stem
        if name not in ws.EDITABLE or name in masks:
            raise ValueError(f"{name}: expected one PNG per channel from {ws.EDITABLE}")
        raw = path.read_bytes()
        with Image.open(BytesIO(raw), formats=("PNG",)) as image:
            if (image.size != tuple(reversed(shape)) or image.mode not in ("L", "LA", "RGB", "RGBA")
                    or image.n_frames != 1 or raw[24] != 8):
                raise ValueError(f"{path}: expected a single {shape[1]}×{shape[0]} 8-bit grayscale PNG with optional alpha")
            rgba = np.asarray(image.convert("RGBA"))
        if (rgba[..., :3] != rgba[..., 0:1]).any():
            raise ValueError(f"{path}: all RGB components must match")
        masks[name] = (path, digest(raw), rgba[..., 0], rgba[..., 3])
    return masks


def apply_masks(layers, masks):
    for i, channels in enumerate(ws.LAYERS):
        for j, name in enumerate(channels):
            if name in masks:
                _, _, value, alpha = masks[name]
                a = alpha.astype("u4")
                original = layers[i, :, :, j]
                original[:] = ((255-a)*original + a*value + 127)//255


def select_recipe(scene, terrain, mode, local_sampler, *, lighting=None):
    if mode in ("landscape", "alpine"):
        if __package__:
            from .world_recipes import landscape
        else:
            from world_recipes import landscape
        return landscape.recipe(lighting=lighting, alpine=mode=="alpine")
    if lighting is not None:
        raise ValueError("Explicit lighting requires --recipe landscape or alpine")
    if mode == "auto":
        mode = "proving-ground" if scene == ws.ROOT / "data/range-proving-ground-v2.ron" else "generic"
        if mode == "generic" and scene.is_file():
            with scene.open("rb") as source:
                if source.read(15) == b"// RTS_SEED_V1 ":
                    mode = "seed"
    if mode == "seed":
        if __package__:
            from . import world_seed
        else:
            import world_seed
        return world_seed.recipe(scene)
    if mode == "generic":
        return dict(suns=ws.SUNS, recipe=ws.ecological_fields, apron=ws.NO_APRON, inputs=())
    if mode != "proving-ground":
        raise ValueError(f"Unknown recipe {mode}")
    if __package__:
        from . import range_survey as local
    else:
        import range_survey as local
    if scene != local.pg.MAP and terrain.key != ws.sample(local.pg.MAP, local_sampler).key:
        raise ValueError("This landscape does not match the proving ground")
    return local.recipe()


def cache_inputs(terrain, recipe, masks):
    files = [Path(__file__), Path(ws.__file__), Path(ws.relief.__file__), Path(ws.terrain_light.__file__), Path(ws.terrain_belt.__file__), *recipe["inputs"]]
    return dict(schema="world-build/1", physical=physical_digest(terrain),
                recipe=recipe["recipe"].__name__, suns=[list(a) for a in recipe["suns"]],
                apron=list(recipe["apron"]), dependencies={ws.source_name(f): digest(f.read_bytes()) for f in files},
                paint={name: entry[1] for name, entry in masks.items()},
                versions=dict(python=platform.python_version(), numpy=np.__version__,
                              scipy=scipy.__version__, pillow=PIL.__version__))


def previous(out):
    try:
        record = json.loads((out / RECORD).read_bytes())
        return record if isinstance(record, dict) else {}
    except (OSError, ValueError):
        return {}


def matches(out, hashes):
    return bool(hashes) and all((out / name).is_file() and digest((out / name).read_bytes()) == value
                                for name, value in hashes.items())


def compile_map(scene, out, *, exe=None, verify=False, paint=None, mode="auto", lighting=None):
    scene = scene.resolve(strict=True)
    out = out.resolve()
    if scene.suffix.lower() != ".ron" or (paint and out == paint.resolve()):
        raise ValueError("Use a .ron scene and separate input paint and output folders")
    exe = ws.sampler(exe)
    terrain = ws.sample(scene, exe)
    recipe = select_recipe(scene, terrain, mode, exe, lighting=lighting)
    masks = read_masks(paint, terrain.height.shape)
    inputs = cache_inputs(terrain, recipe, masks)
    sources = (Path(__file__), *recipe["inputs"], *(m[0] for m in masks.values()))
    dependencies = ws.provenance(scene, sources)
    cached = previous(out)
    pack = out / PACK
    hashes = cached.get("outputs")
    reused = (not verify and cached.get("inputs") == inputs
              and isinstance(hashes, dict) and PACK in hashes
              and matches(out, {PACK: hashes[PACK]}))
    if reused:
        data = pack.read_bytes()
        layers = np.frombuffer(data, np.uint8, offset=ws.HEADER.size).reshape(ws.HEADER.unpack_from(data)[4], *terrain.height.shape, 4)
    else:
        layers = ws.compile_layers(terrain, suns=recipe["suns"], recipe=recipe["recipe"])
        apply_masks(layers, masks)
        data = ws.encode(terrain, layers, recipe["suns"], recipe["apron"])
    # The optional horizon produces eight additional maps. Derive their
    # paths from the fixed schema, never from untrusted manifest keys.
    report_fields = ("height_dm", "water_dm", "surface_id", "out_height_dm", "belt_height_dm",
                     *(key for layer in ws.ALL_LAYERS[:len(layers)] for key in layer
                       if key not in ("height_low", "height_high", "out_low", "out_high", *ws.LAYERS[13])))
    report = ("index.html", "manifest.json", *(key+".png" for key in report_fields))
    if verify and (not pack.is_file() or pack.read_bytes() != data):
        raise ValueError(f"{pack}: stale or missing survey")
    with TemporaryDirectory() as work:
        stage = Path(work)
        candidate = stage / PACK
        if not reused and not verify:
            candidate.write_bytes(data)
        subprocess.run([exe, scene, "--check", pack if reused or verify else candidate], check=True)
        if (reused and set(hashes) == {PACK, *report}
                and cached.get("sources") == dependencies and matches(out, hashes)):
            state = "cached"
        else:
            ws.diagnostics(stage, scene, terrain, data, layers, recipe["suns"], sources)
            outputs = {PACK: digest(data), **{n: digest((stage / n).read_bytes()) for n in report}}
            record = dict(inputs=inputs, sources=dependencies, outputs=outputs)
            if verify:
                if record != cached or not matches(out, outputs):
                    raise ValueError(f"{out}: stale or missing diagnostics or build inputs")
                state = "verified"
            else:
                out.mkdir(parents=True, exist_ok=True)
                if not reused:
                    ws.publish(pack, data)
                for name in report:
                    ws.publish(out / name, (stage / name).read_bytes())
                ws.publish(out / RECORD, (json.dumps(record, indent=2, ensure_ascii=False)+"\n").encode())
                state = "refreshed report" if reused else "built"
    print(f"{state} {pack} · {digest(data)[:16]} · {len(masks)} mask(s)")
    return state


def capture_views(scene, exe, folder, look, route, zone, survey):
    """Reuse the proof cameras, recording the exact pack, client and frame."""
    def stamp():
        return dict(scene_sha256=world_proof.fingerprint(scene),
                    exe_sha256=world_proof.fingerprint(exe),
                    survey_sha256=world_proof.fingerprint(survey))

    hashes = stamp()
    dims = "1920,1080"
    world_capture.capture_scene(scene, exe, folder, look, route, dims, zone=zone, survey=survey)
    if hashes != stamp():
        raise ValueError("Binary, scene or survey changed during capture")
    visits = world_proof.return_deltas(route, folder)
    recorded = {}
    images = []
    for key, camera in route.items():
        image = folder / f"{key}.png"
        record = dict(hashes, camera=camera, look=look, zone=zone, dimensions=dims,
                      aa="spatial", image_sha256=world_proof.fingerprint(image))
        if key in visits:
            delta = visits[key]
            record["return_delta"] = dict(delta, previous_sha256=recorded[delta["previous"]])
        recorded[key] = record["image_sha256"]
        ws.publish(image.with_suffix(".view.json"), (json.dumps(record, indent=2)+"\n").encode())
        images.append(str(image))
    subprocess.run([sys.executable, "-B", str(ws.ROOT/"scripts/image-preview.py"), *images,
                    "--max-dimension", "1100"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--sampler", type=Path)
    parser.add_argument("--recipe", choices=("auto", "generic", "proving-ground", "seed", "landscape", "alpine"), default="auto")
    parser.add_argument("--lighting", choices=("range", "stock"), help="Sun pair for landscape or alpine")
    parser.add_argument("--paint", type=Path)
    options = parser.add_mutually_exclusive_group()
    options.add_argument("--verify", action="store_true")
    options.add_argument("--capture", nargs="+", choices=("golden", "dusk", "overcast"))
    parser.add_argument("--exe", type=Path, default=world_capture.EXE)
    parser.add_argument("--zone", type=int, default=1)
    camera = parser.add_mutually_exclusive_group()
    camera.add_argument("--route", choices=world_proof.ROUTES)
    camera.add_argument("--views", nargs="+", choices=world_proof.VIEWS)
    camera.add_argument("--camera", action="append", help="Eye x,y,z and aim x,y,z in dm, ortho span, FOV")
    args = parser.parse_args()
    if (args.views or args.camera or args.route) and not args.capture:
        parser.error("--route, --views and --camera require --capture")
    try:
        route = world_proof.route_for(args.views, args.camera, route=args.route) or {"zone": None}
    except ValueError as exc:
        parser.error(str(exc))
    compile_map(args.scene, args.out, exe=args.sampler, verify=args.verify,
                paint=args.paint, mode=args.recipe, lighting=args.lighting)
    for look in args.capture or []:
        folder = args.out.resolve() / "frames" / look
        capture_views(args.scene.resolve(), args.exe.resolve(strict=True), folder, look,
                      route, args.zone, (args.out / PACK).resolve())


if __name__ == "__main__":
    main()
