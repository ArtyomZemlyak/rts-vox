"""Resume a Voxel Studio recipe at its first missing cloud pass, or audit a final bake."""

import base64
import hashlib
import json
import math
import tempfile
from collections import Counter
from pathlib import Path

try:
    import asset_studio_cloud as cloud
    import asset_studio_grid as grid
    import asset_studio_sections as sections
    import asset_studio_wrap as wrap
except ModuleNotFoundError:
    from scripts import asset_studio_cloud as cloud
    from scripts import asset_studio_grid as grid
    from scripts import asset_studio_sections as sections
    from scripts import asset_studio_wrap as wrap


def image_path(directory, value):
    path = (directory / value).resolve()
    if Path(value).is_absolute() or not path.is_relative_to(directory.resolve()):
        raise ValueError("use relative image paths inside the recipe folder")
    return path


def plans(scene, filename):
    panels = {}
    for asset in scene["assets"]:
        interior = asset.get("raster", {}).get("interior", {})
        if interior.get("grid") != filename:
            continue
        for level in interior["decks"]:
            n, lo, hi = level["panel"], level["min"], level["max"]
            if (
                type(n) is not int
                or not 0 <= n < 4
                or len(lo) != 3
                or len(hi) != 3
                or any(
                    type(a) is not int or type(b) is not int or not 0 <= a < b <= limit
                    for a, b, limit in zip(lo, hi, asset["size"])
                )
            ):
                raise ValueError("invalid floor plan bounds")
            dims = hi[0] - lo[0], hi[2] - lo[2]
            if n in panels and dims != panels[n]:
                raise ValueError("use a distinct panel per deck size")
            panels[n] = dims
    if not panels:
        raise ValueError("no decks in floor plan")
    return grid.deck_guide(panels)


def prepare(scene, directory, stage, read_rgb):
    """Emit only the next missing guide. Never transmit a reference automatically."""
    for asset in scene["assets"]:
        if "raster" not in asset:
            continue
        job = prepare_asset(scene, asset, directory, stage, read_rgb)
        if job:
            return job
    return None


def prepare_asset(scene, asset, directory, stage, read_rgb):
    spec, size = asset["raster"], asset["size"]
    if (
        len(size) != 3
        or any(type(n) is not int or not 1 <= n <= 128 for n in size)
        or math.prod(size) > 64**3
    ):
        raise ValueError("invalid raster dimensions")

    def missing(name):
        return not image_path(directory, name).is_file()

    def request(kind, target, instructions, guide=None, references=()):
        inputs = []
        if guide:
            (stage / "guide.png").write_bytes(guide)
            inputs.append("guide.png")
        for key in references:
            path = image_path(directory, spec[key])
            if path.stat().st_size > 24 * 1024**2:
                raise ValueError("reference too large")
            grid.check_canvas(path, 3, 2)
            name = key + ".png"
            (stage / name).write_bytes(path.read_bytes())
            inputs.append(name)
        prompt = (scene.get("prompt", "") + "\n" + instructions).strip()
        (stage / "prompt.txt").write_text(prompt, encoding="utf-8")
        return {
            "status": "needs_art",
            "asset": asset["id"],
            "channel": kind,
            "target": target,
            "inputs": inputs,
            "prompt": "prompt.txt",
        }

    if "sections" in spec:
        stack = spec["sections"]
        if missing(stack["atlas"]):
            return request(
                "sections",
                stack["atlas"],
                "Edit the top-down XZ section envelopes in place. Refine the corners and "
                "edges of each white footprint. Use only solid white and #FF00FF air. "
                "Maintain scale, spacing and holes. No shading or lines. Return a 3:2 PNG. "
                "Mirror axes: " + (stack.get("symmetry") or "none"),
                sections.guide(size, sections.envelopes(size, stack)),
            )
    if "blueprint" in spec and missing(spec["blueprint"]):
        return request(
            "blueprint",
            spec["blueprint"],
            "Make a connected orthographic blockout on the supplied grid, using the same "
            "scale for all views. Front, left profile, top. Below: rear, opposite profile "
            "and underside. Use simple flat materials. Unused cells pure #FF00FF. Return "
            "a 3:2 PNG without any text.",
            grid.guide(size),
        )
    if "grid" in spec and missing(spec["grid"]):
        for key in ("sheet", "blueprint"):
            if key in spec:
                image_path(directory, spec[key])
        return request(
            "grid",
            spec["grid"],
            cloud.PROMPTS["grid"] + cloud.LAYOUT,
            cloud.grid_template(size, spec, directory, read_rgb),
        )
    for kind in ("depth", "normal"):
        if kind in spec and missing(spec[kind]):
            refs = ["grid"]
            if kind == "normal" and "depth" in spec:
                refs.append("depth")
            return request(kind, spec[kind], cloud.PROMPTS[kind] + cloud.LAYOUT, references=refs)
    deck = spec.get("interior", {}).get("grid")
    if deck and missing(deck):
        return request(
            "interior",
            deck,
            "Fill only the floor plans inside the white outlines. White walls, black aisles, "
            "orange machines, cyan consoles, blue seats, gray storage. Solid blocks, no text. "
            "Keep magenta background and square dimensions.",
            plans(scene, deck),
        )
    if "wrap" in spec and missing(spec["wrap"]["atlas"]):
        return request(
            "wrap",
            spec["wrap"]["atlas"],
            "Fill all three rectangles edge to edge with flat unlit architectural textures "
            "matching the second image. Tile each horizontally. Keep pure magenta gutters. "
            "Left is strip 0, upper right 1, lower right 2. Use large readable motifs and "
            "continuous bands. No text. Return 3:2 PNG. Band settings: "
            + json.dumps(spec["wrap"]["bands"]),
            wrap.guide(),
            ["grid"],
        )
    return None


def review(asset, body):
    """Measure the bytes consumed by the engine, after all geometry and paint passes."""
    runs = base64.b64decode(body["runs"])
    voxels = b"".join(bytes([v]) * n for n, v in zip(runs[::2], runs[1::2]))
    nx, ny, nz = body["size"]
    solid = {(i % nx, (i // nx) % ny, i // (nx * ny)) for i, c in enumerate(voxels) if c}
    spec = asset.get("raster", {})
    report = {
        "id": body["id"],
        "occupied": len(solid),
        "detail_faces": body["micro"],
        "roles": dict(Counter(v & 15 for v in voxels if v)),
        "occupancy_sha256": hashlib.sha256(bytes(bool(v) for v in voxels)).hexdigest(),
        "roles_sha256": hashlib.sha256(bytes(v & 15 for v in voxels)).hexdigest(),
        "raw_overlap": [
            round(a / b, 5) for view in body["comparisons"] if "raw" in view for a, b in [view["raw"]]
        ],
    }
    if "sections" in spec:
        if len(grid.raster.connected(solid)) != len(solid):
            raise ValueError("the final body is disconnected")
        for box in spec["sections"].get("air", []):
            if any(all(a <= q < b for a, q, b in zip(box["min"], p, box["max"])) for p in solid):
                raise ValueError("occupied protected air in final body")
        projections = [{(p[i], p[(i + 1) % 3]) for p in solid} for i in range(3)]
        hull = sum(
            (x, y) in projections[0] and (y, z) in projections[1] and (z, x) in projections[2]
            for x in range(nx)
            for y in range(ny)
            for z in range(nz)
        )
        exterior = {
            p for p in solid if any(grid.raster.shift(p, d) not in solid for d in grid.raster.INWARD)
        }
        visible = grid.raster.surface_map(solid, ny, 6)
        report.update(
            sections=body.get("sections", []),
            silhouette_volume=hull,
            extra_if_filled=hull - len(solid),
            occluded_surface_cells=len(exterior - visible.keys()),
            aperture_checks=len(spec["sections"].get("air", [])),
        )
    rooms = []
    for level in spec.get("interior", {}).get("decks", []):
        lo, hi = level["min"], level["max"]
        air = {
            (x, y, z)
            for x in range(lo[0], hi[0])
            for y in range(lo[1], hi[1])
            for z in range(lo[2], hi[2])
            if (x, y, z) not in solid
        }
        rooms.append({"panel": level["panel"], "empty": len(air)})
    report["rooms"] = rooms
    return report


def run(recipe, scene, out, checker, read_rgb, compile_scene, inspection_page, publish, body_ron):
    if out.exists():
        raise ValueError("choose a new studio output directory")
    out.parent.mkdir(parents=True, exist_ok=True)
    directory = recipe.resolve().parent
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        stage = Path(tmp)
        job = prepare(scene, directory, stage, read_rgb)
        if job:
            # Compile the preceding passes before asking for another image.
            asset = next(a for a in scene["assets"] if a["id"] == job["asset"])
            if job["channel"] in ("depth", "normal", "interior", "wrap"):
                spec = dict(asset["raster"])
                order = ["depth", "normal", "interior", "wrap"]
                for key in order[order.index(job["channel"]) :]:
                    spec.pop(key, None)
                if "depth" not in spec:
                    spec.pop("radial", None)
                body_ron(
                    dict(asset, raster=spec), "Tank" if asset["type"] == "unit" else "Base", directory
                )
            report = job
        else:
            inspection = []
            text = compile_scene(scene, directory, inspection)
            assets = {asset["id"]: asset for asset in scene["assets"]}
            report = {
                "status": "validated",
                "bodies": [review(assets[b["id"]], b) for b in inspection],
                "sources": {
                    part[key]: cloud.digest(path) for part, key, path in cloud.sources(recipe, scene)
                },
            }
            if inspection:
                publish(stage / "inspect.html", inspection_page(inspection))
            publish(stage / "scene.ron", text, checker)
        report["recipe_sha256"] = cloud.digest(recipe)
        (stage / "report.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        stage.rename(out)
    print(report["status"], out / "report.json", job["target"] if job else out / "scene.ron")
