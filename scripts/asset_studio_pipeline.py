"""Resume a Voxel Studio recipe at its first missing cloud pass, or audit a final bake."""

import base64
import hashlib
import json
import math
import subprocess
import tempfile
from collections import Counter
from pathlib import Path

try:
    import asset_studio_cloud as cloud
    import asset_studio_grid as grid
    import asset_studio_sections as sections
    import asset_studio_wrap as wrap
    import asset_studio_terrain as terrain
    import asset_studio_cuboids as cuboids
except ModuleNotFoundError:
    from scripts import asset_studio_cloud as cloud
    from scripts import asset_studio_grid as grid
    from scripts import asset_studio_sections as sections
    from scripts import asset_studio_wrap as wrap
    from scripts import asset_studio_terrain as terrain
    from scripts import asset_studio_cuboids as cuboids


def image_path(directory, value):
    if not isinstance(value, str) or not value.strip():
        raise ValueError("use relative image paths inside the recipe folder")
    path = (directory / value).resolve()
    base = directory.resolve()
    if Path(value).is_absolute() or path == base or not path.is_relative_to(base):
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


def stage_request(scene, asset, directory, stage, kind, target, instructions, guide=None, references=()):
    inputs = []
    if guide:
        (stage / "guide.png").write_bytes(guide)
        inputs.append("guide.png")
    for key in references:
        path = image_path(directory, asset["raster"][key])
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


def prepare_parts(scene, asset, directory, stage, read_rgb, body_ron, paint_inputs):
    """Verify all previous transfers before requesting an isolated repaint."""
    source, groups = paint_inputs(asset["paint"], directory)
    if source.is_file() and all(path.is_file() for path, *_ in groups):
        return None
    plain = {k: v for k, v in asset.items() if k != "paint"}
    body_ron(plain, "Tank" if asset["type"] == "unit" else "Base", directory)
    parts = asset["parts"]
    body = cuboids.volume_of(parts)
    plans = list(cuboids.group_plans(parts, groups))

    def request(path, cells, dims, index=None):
        instructions = cloud.PROMPTS["grid"] + cloud.LAYOUT
        if index is not None:
            instructions += " Paint only the isolated subassembly. Match the second image's palette."
        job = stage_request(scene, asset, directory, stage, "paint",
                            path.relative_to(directory).as_posix(), instructions,
                            cuboids.template(cells, dims))
        if index is not None:
            job["group"] = index
            if source.stat().st_size > 24 * 1024**2:
                raise ValueError("paint reference too large")
            (stage / "body.png").write_bytes(source.read_bytes())
            job["inputs"].append("body.png")
        return job

    if not source.is_file():
        return request(source, body, asset["size"])
    cuboids.read_paint(body, asset["size"], source, read_rgb)
    for i, (path, cells, dims, _, rollers) in enumerate(plans):
        if not path.is_file():
            return request(path, cells, dims, i)
        cuboids.read_paint(cells, dims, path, read_rgb, rollers)
    return None


def prepare(scene, directory, stage, read_rgb, body_ron, paint_inputs):
    """Emit only the next missing guide. Never transmit a reference automatically."""
    for asset in scene.get("assets", []):
        if "raster" in asset:
            job = prepare_asset(scene, asset, directory, stage, read_rgb)
        elif "parts" in asset and "paint" in asset:
            job = prepare_parts(scene, asset, directory, stage, read_rgb, body_ron, paint_inputs)
        else:
            continue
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

    def request(*args, **kwargs):
        return stage_request(scene, asset, directory, stage, *args, **kwargs)

    if "sections" in spec:
        stack = spec["sections"]
        if missing(stack["atlas"]):
            return request(
                "sections",
                stack["atlas"],
                "Edit the top-down XZ section envelopes in place. Refine the corners and "
                "edges of each white footprint. Use only solid white and #FF00FF air. "
                "Keep long straight sides and clean stair-step corners on the cell grid. "
                "Maintain scale, spacing and holes. No shading or lines. Return a 3:2 PNG. "
                "Mirror axes: " + (stack.get("symmetry") or "none"),
                sections.guide(size, sections.envelopes(size, stack)),
            )
    if "blueprint" in spec and missing(spec["blueprint"]):
        return request(
            "blueprint",
            spec["blueprint"],
            "Make a connected orthographic blockout on the supplied grid, using the same "
            "scale for all views. Draw stepped planes with one rise per 1 to 4 cells, "
            "square landings and intentional openings. Front, left profile, top. Below: rear, opposite profile "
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
    if "image_unit" in body:
        report["image_unit"] = body["image_unit"]
    if report["raw_overlap"]:
        report["min_overlap"] = min(report["raw_overlap"])
    if "parts" in asset:
        cuts = sum(len(p.get("cuts", [])) for p in asset["parts"])
        if cuts:
            plain = [{k: v for k, v in part.items() if k != "cuts"} for part in asset["parts"]]
            envelope = set(cuboids.volume_of(plain))
            if not solid <= envelope:
                raise ValueError("edge cut extended beyond the source volume")
            report.update(edge_cuts=cuts, clipped_cells=len(envelope - solid))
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
    if "cut" in spec:
        cut = spec["cut"]
        plane = cut if isinstance(cut, dict) else dict(axis="y", at=cut)
        report["cut"] = plane
        axis = "xyz".index(plane["axis"])
    for level in spec.get("interior", {}).get("decks", []):
        lo, hi = level["min"], list(level["max"])
        if "cut" in spec:
            hi[axis] = min(hi[axis], plane["at"])
            if hi[axis] <= lo[axis]:
                continue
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


def fit_ground(text, scene, checker, stage, limit):
    """Ask the game to test complete footprints. Preserve the source recipe."""
    names = [a["id"] for a in scene["assets"] if a["type"] != "object"]
    if not names or type(limit) is not int or not 1 <= limit <= 4:
        raise ValueError("--fit-ground needs units and a lift limit of 1..4 dm")
    with tempfile.TemporaryDirectory(dir=stage) as work:
        candidate = Path(work)/"candidate.ron"
        candidate.write_text(text, encoding="utf-8")
        result = subprocess.run([checker, candidate, "--fit-ground", str(limit)], check=True,
                                stdout=subprocess.PIPE, encoding="utf-8", timeout=120)
    line, _, fitted = result.stdout.partition("\n")
    lifts = json.loads(line)
    if (not isinstance(lifts, list) or len(lifts) != len(names) or not fitted.strip()
            or any(type(d) is not int or not 0 <= d <= limit for d in lifts)):
        raise ValueError("invalid ground fitting result from the game")
    print("minimum lift in dm", dict(zip(names, lifts)))
    return fitted if any(lifts) else text, dict(zip(names, lifts))


def run(recipe, scene, out, checker, read_rgb, compile_scene, inspection_page, publish, body_ron, paint_inputs=None, linked=None, window=None, fit_dm=None, bundle=()):
    if out.exists():
        raise ValueError("choose a new studio output directory")
    out.parent.mkdir(parents=True, exist_ok=True)
    directory = recipe.resolve().parent
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        stage = Path(tmp)
        baked_map = scene.get("version") == 2
        if fit_dm is not None and baked_map:
            raise ValueError("--fit-ground requires a version 1 scene with placements")
        if window is not None and not baked_map:
            raise ValueError("--window is only available for version 2 terrain")
        job = None if baked_map else prepare(scene, directory, stage, read_rgb, body_ron, paint_inputs)
        if baked_map:
            text = compile_scene(scene, directory)
            if window is not None:
                text, report = terrain.window(scene, directory, stage, window, compile_scene)
            else:
                report = terrain.review(scene, directory, stage)
            report["status"] = "validated"
            publish(stage / "scene.ron", text, checker)
        elif job:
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
            assets = {asset["id"]: asset for asset in scene.get("assets", [])}
            report = {
                "status": "validated",
                "bodies": [review(assets[b["id"]], b) for b in inspection],
                "sources": {
                    part[key]: cloud.digest(path) for part, key, path in cloud.sources(recipe, scene)
                },
            }
            if fit_dm is not None:
                text, report["lift_dm"] = fit_ground(text, scene, checker, stage, fit_dm)
            if inspection:
                publish(stage / "inspect.html", inspection_page(inspection))
            publish(stage / "scene.ron", text, checker)
        if linked:
            report["linked_recipes"] = linked
        if bundle:
            report["inputs"] = {p.name: cloud.digest(p) for p in bundle if p != recipe}
        report["recipe_sha256"] = cloud.digest(recipe)
        (stage / "report.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        for source in bundle:
            source.rename(stage / source.name)
        stage.rename(out)
    print(report["status"], out / "report.json", job["target"] if job else out / "scene.ron")
