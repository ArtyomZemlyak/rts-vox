"""Prepare provider-neutral art requests and publish validated, portable variants."""

import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

try:
    import asset_studio_grid as grid
    import asset_studio_sections as sections
except ModuleNotFoundError:
    from scripts import asset_studio_grid as grid
    from scripts import asset_studio_sections as sections


PROMPTS = {
    "grid": ("Edit the template in place, using the existing artwork if supplied as a style reference. "
             "Keep every stepped boundary and opening. Replace grid lines with flat, unlit game albedo. "
             "Use ivory enamel, dark graphite, steel, teal glass, orange trim, sparse cyan lights, "
             "clean panel seams, readable details and no baked shadows. Design broad flat fields "
             "with one clear accent per plate. Keep straight stepped diagonals, small fittings "
             "on the cell grid and sharp corners. No airbrushing, rounded outlines or fake highlights."),
    "depth": ("Convert this exact colour atlas to a relative recess mask. Solid white means flush. "
              "Use #AAAAAA for one layer inward, #555555 for two and black for three. Use only those "
              "four flat greys inside the silhouette. No lighting, gradients, or perspective depth. "
              "Keep windows, lights, trim, thin edges and bottom view white. For fans leave a compact "
              "white hub inside a continuous grey recess and equally spaced dark blades."),
    "normal": ("Convert the first image to a camera-space OpenGL RGB normal map per view. "
               "The second image, if present, only shows recesses (white flush, greys inset). "
               "Flat faces #8080FF, right #DA80DA, left #2680DA, up #80DADA, down #8026DA. "
               "Use wide, coherent planar bevels on shoulders and recesses. Keep plate centers flat. "
               "No albedo, shadows or baked lighting."),
}
LAYOUT = (" Return one opaque high-resolution 3:2 PNG. Preserve all six views at their exact scale, "
          "orientation and positions. Keep the stepped silhouettes and pure #FF00FF background, "
          "including all gaps. No labels, borders, new parts or framing.")


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def sources(recipe, scene, *, allow_missing=False):
    # Only follow fields defined by the raster and cuboid importers.
    if not isinstance(scene, dict) or not isinstance(scene.get("assets", []), list):
        raise ValueError("expected a scene object with an assets list")

    def walk(spec):
        if not isinstance(spec, dict):
            raise ValueError("expected a raster or paint object")
        for key in ("ai_sheet", "ai_depth", "ai_layers", "ai_voids", "ai_rooms", "ai_range", "ai_concept", "ai_width", "grid", "sheet", "blueprint", "detail", "reverse", "normal", "depth", "atlas"):
            if key in spec:
                if not isinstance(spec[key], str) or not spec[key].strip():
                    raise ValueError("use relative raster files inside the recipe folder")
                path = (recipe.parent / spec[key]).resolve()
                if (Path(spec[key]).is_absolute() or not path.is_relative_to(recipe.parent.resolve())
                        or path.suffix.lower() not in (".png", ".jpg", ".jpeg", ".bmp", ".ppm", ".pgm")):
                    raise ValueError("use relative raster files inside the recipe folder")
                if not allow_missing or path.exists():
                    if not path.is_file() or path.stat().st_size > 24 * 1024**2:
                        raise ValueError("expected a raster file up to 24 MiB")
                yield spec, key, path
        for child in ("interior", "paint", "sections", "wrap"):
            if child in spec:
                yield from walk(spec[child])
        groups = spec.get("groups", [])
        if not isinstance(groups, list):
            raise ValueError("groups must be a list")
        for group in groups:
            yield from walk(group)

    for asset in scene.get("assets", []):
        if not isinstance(asset, dict):
            raise ValueError("expected an asset object")
        for name in ("raster", "paint"):
            if name in asset:
                yield from walk(asset[name])


def grid_template(size, spec, directory, read_rgb):
    if "sections" in spec:
        stack = spec["sections"]
        solid, _, _ = sections.reconstruct(directory / stack["atlas"], size, stack, read_rgb)
        shell, base = sections.project(size, solid)
        return grid.guide(size, base, shell=shell)
    if "sheet" in spec:
        base = grid.raster.read_views(directory / spec["sheet"], size, read_rgb)
    else:
        source = spec.get("blueprint", spec.get("grid"))
        if not source or not (directory / source).is_file():
            raise ValueError("declare a blueprint, sheet or sections before the colour pass")
        base = grid.blueprint(directory / source, size, read_rgb)
    return grid.guide(size, base)


def prepare(recipe, scene, asset_id, kind, provider, read_rgb, out, prompt=None):
    matches = [a for a in scene["assets"] if a["id"] == asset_id]
    if len(matches) != 1 or "raster" not in matches[0]:
        raise ValueError("choose a single raster asset")
    asset = matches[0]
    spec, size = asset["raster"], asset["size"]
    refs = list(sources(recipe, scene))
    inputs = {}
    if kind == "grid":
        inputs["guide.png"] = grid_template(size, spec, recipe.parent, read_rgb)
    if "grid" in spec:
        inputs["colour.png"] = (recipe.parent / spec["grid"]).read_bytes()
    elif kind != "grid":
        raise ValueError("generate and register the colour grid first")
    if kind == "normal" and "depth" in spec:
        inputs["recess.png"] = (recipe.parent / spec["depth"]).read_bytes()
    prompt = prompt or PROMPTS[kind] + LAYOUT
    manifest = dict(asset=asset_id, channel=kind, provider=provider, recipe=digest(recipe),
                    sources={part[key]: digest(path) for part, key, path in refs},
                    inputs={k: hashlib.sha256(v).hexdigest() for k, v in inputs.items()},
                    prompt=prompt)
    out.mkdir(parents=True, exist_ok=False)
    if provider == "antigravity":
        task = ("Use the built-in Nano Banana image tool once. Attach only these files in order: "
                + ", ".join(inputs) + ". Read prompt.txt for the exact image request. "
                "Return the original full-resolution file path. Do not edit the project, write code, "
                "buy credits, use a paid API or substitute another generator. If image editing with "
                "these references is unavailable, report the limitation and stop.")
        (out / "antigravity.txt").write_text(task, encoding="utf-8")
    for name, data in inputs.items():
        (out / name).write_bytes(data)
    (out / "prompt.txt").write_text(prompt, encoding="utf-8")
    (out / "job.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    print(provider, kind, "inputs in order:", *inputs, "prompt:", out / "prompt.txt")


def run_antigravity(job, executable):
    """One explicit, permission-respecting request. Never retry a metered action."""
    if not executable:
        raise ValueError("install the official agy CLI or pass --agy with its path")
    prompt = (job/"antigravity.txt").read_text(encoding="utf-8")
    prompt += (" Use only the existing subscription allowance. No overage. "
               "Report the original image path on success. Exact prompt: "
               + (job/"prompt.txt").read_text(encoding="utf-8"))
    process = subprocess.run([executable, "--print", prompt, "--print-timeout", "4m",
                              "--disable-slash-commands"], cwd=job, timeout=270)
    if process.returncode:
        raise ValueError(f"Antigravity failed (exit {process.returncode}). Request kept, no retry.")
    print("Check the original image before cloud-build. Agent exit alone does not verify generation.")


def accept(recipe, scene, job, result, out, build):
    """Stage a separate recipe. A failed image or engine check publishes nothing."""
    manifest = json.loads((job / "job.json").read_text(encoding="utf-8"))
    kind = manifest["channel"]
    refs = list(sources(recipe, scene))
    if (kind not in PROMPTS or manifest["recipe"] != digest(recipe)
            or manifest["sources"] != {part[key]: digest(path) for part, key, path in refs}
            or any(name not in {"guide.png", "colour.png", "recess.png"} or digest(job/name) != sha
                   for name, sha in manifest["inputs"].items())
            or manifest["prompt"] != (job / "prompt.txt").read_text(encoding="utf-8")):
        raise ValueError("request or sources changed, prepare a fresh pass")
    targets = [a for a in scene["assets"] if a["id"] == manifest["asset"]]
    if len(targets) != 1 or "raster" not in targets[0]:
        raise ValueError("unknown job asset")
    if out.exists():
        raise ValueError("select a new directory for the candidate")
    if result.stat().st_size > 24 * 1024**2:
        raise ValueError("result exceeds 24 MiB")
    if digest(result) in manifest["inputs"].values():
        raise ValueError("the returned file is an unchanged reference")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as temp:
        stage = Path(temp)
        for part, key, path in refs:
            name = manifest["sources"][part[key]] + path.suffix.lower()
            if not (stage/name).exists():
                shutil.copyfile(path, stage/name)
            part[key] = name
        target = stage / f"{kind}.png"
        if result.suffix.lower() in (".jpg", ".jpeg", ".webp"):
            subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-threads", "1",
                            "-protocol_whitelist", "file,pipe", "-max_pixels", "25165824",
                            "-i", result, "-frames:v", "1", "-threads", "1", target],
                           check=True, timeout=30)
        else:
            shutil.copyfile(result, target)
        manifest["size"] = grid.check_canvas(target, 3, 2)
        manifest["original_sha256"] = digest(result)
        manifest["png_sha256"] = digest(target)
        targets[0]["raster"][kind] = target.name
        for filename, data in (("recipe.json", scene), ("provenance.json", manifest)):
            (stage/filename).write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n",
                                        encoding="utf-8")
        build(scene, stage)
        stage.rename(out)
    print("validated", out / "scene.ron", "inspection", out / "inspect.html")
