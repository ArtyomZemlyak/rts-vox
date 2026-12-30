"""Compile a generated asset recipe to a validated, self-contained rts-vox scene."""

import argparse
import base64
from itertools import groupby
import json
import math
import os
import re
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

try:
    import asset_studio_image_unit as image_unit
    import asset_studio_rooms as rooms
    import asset_studio_raster as raster
    import asset_studio_grid as grid
    import asset_studio_cuboids as cuboids
    import asset_studio_radial as radial
    import asset_studio_normals as normals
    import asset_studio_cloud as cloud
    import asset_studio_sections as sections
    import asset_studio_wrap as wrap
    import asset_studio_pipeline as pipeline
    import asset_studio_terrain as maps
    import asset_studio_model as models
    import asset_studio_survey as surveys
except ModuleNotFoundError:
    from scripts import asset_studio_image_unit as image_unit
    from scripts import asset_studio_rooms as rooms
    from scripts import asset_studio_raster as raster
    from scripts import asset_studio_grid as grid
    from scripts import asset_studio_cuboids as cuboids
    from scripts import asset_studio_radial as radial
    from scripts import asset_studio_normals as normals
    from scripts import asset_studio_cloud as cloud
    from scripts import asset_studio_sections as sections
    from scripts import asset_studio_wrap as wrap
    from scripts import asset_studio_pipeline as pipeline
    from scripts import asset_studio_terrain as maps
    from scripts import asset_studio_model as models
    from scripts import asset_studio_survey as surveys

ROOT = Path(__file__).resolve().parents[1]
EXE = ".exe" if os.name == "nt" else ""
ROLES = set(cuboids.ROLES)
FINISHES = set(cuboids.FINISHES)
LOADOUTS = {"Blast", "Kinetic", "Energy", "Annihilation"}
SURFACES = {"natural": 0, "rock": 6, "grass": 7, "ore": 8, "sand": 10}
# Legacy Studio recipes use glass=4 and ore=8. Preserve their RON bytes.
# New library objects distinguish live foliage from window glass, and
# loose road gravel from a ferrite seam. Heightfields cannot host seams.
SOLIDS = {"soil": 1, "concrete": 2, "steel": 3, "glass": 4, "foliage": 4,
          "wood": 5, "rock": 6, "ore": 8, "sand": 10, "vitrified": 12, "ferrite": 17}
COLORS = {"natural": (128, 128, 128), "rock": (73, 81, 93),
          "grass": (67, 110, 53), "ore": (202, 117, 54), "sand": (226, 200, 145)}


def integer(value, low, high, label):
    if type(value) is not int or not low <= value <= high:
        raise ValueError(f"{label} must be an integer in {low}..{high}")
    return value


def fields(value, required, optional=()):
    if not isinstance(value, dict):
        raise ValueError("expected an object")
    missing = set(required) - value.keys()
    extra = value.keys() - set(required) - set(optional)
    if missing or extra:
        raise ValueError(f"missing fields {sorted(missing)}, unexpected fields {sorted(extra)}")


def point(value, dimensions, low, high):
    if not isinstance(value, list) or len(value) != dimensions:
        raise ValueError(f"expected a list of {dimensions} coordinates")
    return tuple(integer(v, low, high, "coordinate") for v in value)


def cuboid(part, limit):
    lo = point(part["min"], 3, 0, max(limit))
    hi = point(part["max"], 3, 1, max(limit))
    if any(not a < b <= cap for a, b, cap in zip(lo, hi, limit)):
        raise ValueError("invalid or out-of-bounds half-open cuboid")
    return lo, hi


def terrain_cells(spec):
    fields(spec, ("cell",), ("rows", "legend", "cells"))
    cell = integer(spec["cell"], 16, 64, "terrain cell")
    if cell not in (16, 32, 64):
        raise ValueError("terrain cell must be 16, 32 or 64")
    if "cells" in spec:
        fields(spec, ("cell", "cells"))
        rows = spec["cells"]
    else:
        fields(spec, ("cell", "rows", "legend"))
        if not isinstance(spec["rows"], list) or not all(isinstance(row, str) for row in spec["rows"]):
            raise ValueError("terrain rows must be strings")
        rows = [[spec["legend"][symbol] for symbol in row] for row in spec["rows"]]
    n = len(rows)
    if not 8 <= n <= 64 or not 512 <= n * cell <= 2048 or any(len(row) != n for row in rows):
        raise ValueError("terrain must be square with 8..64 samples per side, covering 512..2048 world cells")
    for row in rows:
        for sample in row:
            if not isinstance(sample, list) or len(sample) != 2 or sample[1] not in SURFACES:
                raise ValueError("a terrain sample must be [absolute height, surface name]")
            integer(sample[0], 1, 383, "terrain height")
    return cell, rows


def ron_tuple(values):
    return "(" + ",".join(map(str, values)) + ")"


def ron_list(lines):
    return "[\n" + "".join(f"        {line},\n" for line in lines) + "    ]"


def read_body_rgb(path, n, height=None, *, native_size=None):
    """Use the same centre sampling on FFmpeg and Windows for all body PNG passes."""
    if native_size is None and path.suffix.lower() == ".png":
        with path.open("rb") as source:
            header = source.read(24)
        if len(header) != 24 or not header.startswith(b"\x89PNG\r\n\x1a\n"):
            raise ValueError(f"{path.name}: invalid PNG")
        native_size = struct.unpack(">II", header[16:])
        if not all(native_size):
            raise ValueError(f"{path.name}: empty PNG")
    return read_rgb(path, n, height, native_size=native_size)


def cut_plane(spec, size):
    """Retain the half-space below a local index. Integer cuts are horizontal."""
    cut = spec.get("cut", size[1])
    if not isinstance(cut, dict):
        return 1, integer(cut, 1, size[1], "cut")
    fields(cut, ("axis", "at"))
    if cut["axis"] not in ("x", "y", "z"):
        raise ValueError("cut axis must be x, y or z")
    axis = "xyz".index(cut["axis"])
    return axis, integer(cut["at"], 1, size[axis], "cut position")


def cut_layout(layout, target, axis, at):
    """Apply a temporary inspection plane only to the selected instance."""
    hits = [a for a in layout.get("assets", []) if a.get("id") == target]
    if len(hits) != 1 or "raster" not in hits[0]:
        raise ValueError("--cut needs one raster unit or building ID")
    asset = hits[0]
    if "cut" in asset["raster"]:
        raise ValueError("the recipe already sets a cut")
    plane = dict(axis=axis, at=int(at))
    cut_plane(dict(cut=plane), asset["size"])
    asset["raster"]["cut"] = plane


def raster_body(spec, directory, size, core_size, mobile, micro=None, comparisons=None, metrics=None, *, mobility=None, section_depth=None):
    if isinstance(spec, dict) and "ai_sheet" in spec:
        fields(spec, ("ai_sheet",), ("ai_depth", "ai_profile", "ai_layers", "ai_voids", "ai_rooms", "ai_width", "ai_projection", "ai_range", "ai_concept", "ai_camera", "ai_contour_fit", "ai_max_edge"))
        depth = pipeline.image_path(directory, spec["ai_depth"]) if "ai_depth" in spec else None
        source = pipeline.image_path(directory, spec["ai_sheet"])
        layers = pipeline.image_path(directory, spec["ai_layers"]) if "ai_layers" in spec else None
        width = pipeline.image_path(directory, spec["ai_width"]) if "ai_width" in spec else None
        voids = pipeline.image_path(directory, spec["ai_voids"]) if "ai_voids" in spec else None
        method = spec.get("ai_projection")
        if method not in (None, "facets", "range", "oblique"):
            raise ValueError("ai_projection must be facets, range or oblique")
        if ("ai_range" in spec) != (method in ("range", "oblique")):
            raise ValueError("ai_range required only for range and oblique projection")
        if any((field in spec) != (method == "oblique") for field in ("ai_concept","ai_camera")):
            raise ValueError("ai_concept and ai_camera required only for oblique projection")
        range_sheet = pipeline.image_path(directory, spec["ai_range"]) if "ai_range" in spec else None
        concept = pipeline.image_path(directory, spec["ai_concept"]) if "ai_concept" in spec else None
        return image_unit.compile_body(source, read_body_rgb, size, core_size, mobile,
                                       micro, comparisons, metrics, depth, spec.get("ai_profile", "classic"), layers=layers, voids=voids, width=width,
                                       fit_contours=spec.get("ai_contour_fit", False), max_edge=spec.get("ai_max_edge",128),
                                       projection=method, range_sheet=range_sheet, section_depth=section_depth,
                                       mobility=mobility, concept=concept, camera=spec.get("ai_camera"))
    fields(spec, (), ("sheet", "detail", "reverse", "grid", "blueprint", "sections", "wrap", "depth", "normal", "radial", "paint", "interior", "cut"))
    locked = "grid" in spec
    if "radial" in spec and "depth" not in spec:
        raise ValueError("radial requires a registered depth atlas")
    if "normal" in spec and not locked:
        raise ValueError("normal requires a registered grid")
    if "depth" in spec and not locked:
        raise ValueError("depth requires a registered grid")
    if "wrap" in spec and "sections" not in spec:
        raise ValueError("wrap requires sections")
    if "sections" in spec and (not locked or "sheet" in spec or "blueprint" in spec):
        raise ValueError("use sections with grid as the only shape source")
    if "blueprint" in spec and ("sheet" in spec or not locked):
        raise ValueError("use blueprint with grid and without sheet")
    if not locked and "sheet" not in spec:
        raise ValueError("expected a shape sheet or a grid atlas")
    if locked and ("detail" in spec or "reverse" in spec):
        raise ValueError("grid replaces both detail and reverse")

    def local_raster(value):
        if not isinstance(value, str) or Path(value).is_absolute():
            raise ValueError("expected a relative raster filename")
        root = directory.resolve()
        path = (root / value).resolve()
        if not path.is_relative_to(root):
            raise ValueError("body rasters must be next to the recipe")
        return path

    base = (raster.read_views(local_raster(spec["sheet"]), size, read_body_rgb)
            if "sheet" in spec else None)
    if "blueprint" in spec:
        base = grid.blueprint(local_raster(spec["blueprint"]), size, read_body_rgb)
    geometry = shell = lining = decals = None
    if "sections" in spec:
        stack = spec["sections"]
        geometry, masks, stats = sections.reconstruct(local_raster(stack["atlas"]), size, stack, read_body_rgb)
        if metrics is not None:
            metrics["sections"] = stats
        shell, base = sections.project(size, geometry)
        print("sections", len(geometry), "cells, envelope overlap", " ".join(
            f"{s['overlap']:.1%}" for s in stats))
    tiles, paint_tiles = [], []
    detailed = "detail" in spec
    if detailed:
        refined = raster.read_views(local_raster(spec["detail"]), size, read_body_rgb, True, tiles)
        raster.check_projection(base, refined, "detail pass", 78)
        base = refined
    reverse = reverse_paint = None
    if "reverse" in spec:
        if not detailed:
            raise ValueError("reverse views require a detail sheet")
        reverse = raster.read_views(local_raster(spec["reverse"]), size, read_body_rgb, True, tiles)
    scores = []
    if locked:
        base, reverse, tiles, scores = grid.read_atlas(local_raster(spec["grid"]), size, read_body_rgb, base, shell=shell)
        if scores:
            print(spec["grid"], "grid IoU", " ".join(f"{n/d:.1%}" for n, d in scores))
        detailed = True
    depth, offsets = None, []
    if "depth" in spec:
        direct, opposite, _, overlap = grid.read_atlas(
            local_raster(spec["depth"]), size, read_body_rgb, base, depth=True, shell=shell)
        depth = direct + raster.register_reverse(base, opposite)
        print(spec["depth"], "depth IoU", " ".join(f"{n/d:.1%}" for n, d in overlap))
    decks = []
    if "interior" in spec:
        interior = spec["interior"]
        fixed = "grid" in interior
        name = "grid" if fixed else "atlas"
        fields(interior, (name, "decks"))
        levels = interior["decks"]
        if not isinstance(levels, list) or not 1 <= len(levels) <= 4:
            raise ValueError("interior requires 1..4 deck plans")
        atlas = local_raster(interior[name])
        if fixed:
            grid.check_canvas(atlas, 1, 1)
        pixels = read_body_rgb(atlas, 2 * (grid.DECK_EDGE if fixed else raster.PANEL))
        read_plan = grid.read_deck if fixed else raster.read_deck
        for level in levels:
            fields(level, ("min", "max", "panel"))
            lo, hi = cuboid(level, size)
            if (hi[1] - lo[1] < 4 or (decks and lo[1] < decks[-1][0][1])
                    or any(all(a < d and c < b for a,b,c,d in zip(lo,hi,start,end))
                           for start,end,_ in decks)):
                raise ValueError("decks need four layers each, ordered bottom up without overlap")
            panel = integer(level["panel"], 0, 3, "deck panel")
            dims = (hi[0] - lo[0], hi[2] - lo[2])
            decks.append((lo, hi, read_plan(pixels, panel, dims)))
    cut = cut_plane(spec, size) if "cut" in spec else None
    paint_views = None
    boxes = []
    if "paint" in spec:
        paint = spec["paint"]
        fields(paint, ("mask",), ("sheet", "reverse", "grid"))
        if "grid" in paint:
            if not locked or "sheet" in paint or "reverse" in paint:
                raise ValueError("paint.grid needs a grid body and a single replacement atlas")
        elif "sheet" not in paint:
            raise ValueError("paint requires a sheet or grid")
        elif "reverse" in paint and reverse is None:
            raise ValueError("reverse paint requires reverse views")
        if not isinstance(paint["mask"], list) or not 1 <= len(paint["mask"]) <= 48:
            raise ValueError("paint mask requires 1..48 voxel boxes")
        for box in paint["mask"]:
            fields(box, ("min", "max"))
            boxes.append(cuboid(box, size))
        if "grid" in paint:
            paint_views, reverse_paint, paint_tiles, _ = grid.read_atlas(
                local_raster(paint["grid"]), size, read_body_rgb, base, shell=shell)
        else:
            paint_views = raster.read_views(local_raster(paint["sheet"]), size, read_body_rgb, detailed,
                                            paint_tiles if detailed else None)
            if "reverse" in paint:
                reverse_paint = raster.read_views(local_raster(paint["reverse"]), size, read_body_rgb,
                                                  True, paint_tiles)
    priority = set()
    original = None
    if "radial" in spec:
        rule = spec["radial"]
        fields(rule, ("view", "count", "radius"), ("paired", "seat"))
        names = ("front", "side", "top")
        if rule["view"] not in names or type(rule.get("paired", False)) is not bool:
            raise ValueError("radial expects front, side or top and a boolean paired flag")
        i = names.index(rule["view"])
        if i == 2 and rule.get("paired"):
            raise ValueError("radial cannot carve the underside")
        sides = (i, i+3) if rule.get("paired") else (i,)
        count = integer(rule["count"], 2, 32, "radial count")
        radius = integer(rule["radius"], 4, 32, "radial radius")
        replacement = paint_views + reverse_paint if paint_views and "grid" in paint else None
        seat = rule.get("seat", False)
        if type(seat) is not bool or (seat and i != 2):
            raise ValueError("radial seat is available for the top view only")
        shell = grid.project_shell(size, base, solid=geometry) if seat else None
        if comparisons is not None:
            original = ([[row[:] for row in view] for view in base] + raster.register_reverse(base, reverse),
                        [sub.copy() for sub in tiles])
        centres, colour, shape = radial.fit(
            size, base + reverse, tiles, depth, sides, count, radius, replacement, paint_tiles, shell, decks)
        if seat:
            priority = {(x, shell[2][z][x], z) for cx, cz in centres
                        for x, z, _, _ in radial.disc(cx, cz, radius)}
        print(rule["view"], "centres", centres, "colour/depth folds",
              colour[0] if colour else 0, shape[0] if shape else 0)
    ramps = None
    if "normal" in spec:
        shell = grid.project_shell(size, base, solid=geometry)
        vectors, overlap = normals.read_normals(local_raster(spec["normal"]), size, read_body_rgb, shell)
        if depth is None:
            depth = [[[int(d >= 0) for d in row] for row in panel] for panel in shell]
        ramps = normals.bevels(depth, shell, vectors, sides if "radial" in spec else ())
        print(spec["normal"], "normal IoU", " ".join(f"{n/d:.1%}" for n, d in overlap))
    if "wrap" in spec:
        fields(spec["wrap"], ("atlas", "bands"), ("team_rgb",))
        strips = wrap.read_strips(local_raster(spec["wrap"]["atlas"]), read_body_rgb,
                                   spec["wrap"].get("team_rgb"))
        lining, decals = wrap.coat(geometry, size, base, spec["wrap"]["bands"], strips)
        print("wrap", len(lining), "cells")
    volume, fuel = raster.reconstruction(
        size, base, core_size, mobile, paint_views, boxes,
        detailed=detailed, decks=decks, cut=cut,
        reverse=reverse, reverse_paint=reverse_paint,
        tiles=tiles, paint_tiles=paint_tiles, micro=micro, locked=locked, depth=depth, offsets=offsets,
        priority=priority, ramps=ramps, geometry=geometry, lining=lining, decals=decals,
    )
    if ramps is not None:
        actual = [sum(offsets[i][v*len(depth[i][0])+u] for u, v in cells)
                  for i, cells in enumerate(ramps)]
        print("normal bevels, proposed rays", list(map(len, ramps)), "removed voxels", actual)
    if comparisons is not None:
        views = base + (raster.register_reverse(base, reverse) if reverse is not None else [])
        records = micro[0] if micro else ""
        for w, h, sheet, body in raster.compare_views(size, volume, records, views, tiles):
            comparisons.append({"w": w, "h": h, "sheet": base64.b64encode(sheet).decode("ascii"),
                                "body": base64.b64encode(body).decode("ascii")})
        if original:
            for i, (_, _, sheet, _) in enumerate(raster.compare_views(size, volume, records, *original)):
                if i in sides:
                    comparisons[i]["original"] = base64.b64encode(sheet).decode("ascii")
        for panel, score in zip(comparisons, scores):
            panel["raw"] = score
        for panel, raster_depth in zip(comparisons, offsets):
            panel["depth"] = base64.b64encode(raster_depth).decode("ascii")
        if ramps is not None:
            for i, cells in enumerate(ramps):
                applied = bytearray(len(offsets[i]))
                for u, v in cells:
                    idx = v*len(depth[i][0])+u
                    applied[idx] = offsets[i][idx]
                comparisons[i]["bevel"] = base64.b64encode(applied).decode("ascii")
                comparisons[i]["normalOverlap"] = overlap[i]
    return volume, fuel


def inspection_body(asset, volume):
    # Reuse the exact bytes sent to the game. Runs fit in two bytes.
    runs = bytearray()
    for code, cells in groupby(volume):
        count = sum(1 for _ in cells)
        while count:
            length = min(count, 255)
            runs.extend((length, code))
            count -= length
    spec = asset.get("raster", {})
    levels = spec.get("interior", {}).get("decks", [])
    axis, at = cut_plane(spec, asset["size"])
    top = at if axis == 1 else asset["size"][1]
    decks = [min(d["max"][1] - 1, top) for d in levels if d["min"][axis] < at]
    return {"id": asset["id"], "size": asset["size"], "mm": asset.get("cell_mm", 100),
            "decks": sorted(set(decks)), "runs": base64.b64encode(runs).decode("ascii")}


def inspection_page(bodies):
    if not bodies:
        raise ValueError("--inspect needs at least one raster body or painted cuboid body")
    data = json.dumps(bodies, separators=(",", ":")).replace("<", r"\u003c")
    template = Path(__file__).with_name("asset-studio-inspect.html")
    return template.read_text(encoding="utf-8").replace("__BODIES__", data)


def paint_inputs(paint, directory):
    fields(paint, ("grid",), ("groups",))

    def local(value):
        if not isinstance(value, str) or Path(value).is_absolute():
            raise ValueError("expected a relative paint filename")
        path = (directory / value).resolve()
        if not path.is_relative_to(directory.resolve()) or path.suffix.lower() != ".png":
            raise ValueError("expected a PNG inside the recipe directory")
        return path

    groups = []
    if not isinstance(paint.get("groups", []), list):
        raise ValueError("paint groups must be a list")
    for group in paint.get("groups", []):
        fields(group, ("grid", "parts"), ("mirror_z", "rollers"))
        rollers = None
        if "rollers" in group:
            row = group["rollers"]
            fields(row, ("count", "height"))
            rollers = (integer(row["count"], 2, 32, "roller count"),
                       integer(row["height"], 3, 64, "roller height"))
        groups.append((local(group["grid"]), group["parts"], group.get("mirror_z"), rollers))
    return local(paint["grid"]), groups


def bearing_volume(asset, size, split):
    """Match RangeBody and studio_rig::check_bearing on the final ordered writes."""
    body = cuboids.volume_of(asset["parts"])
    lower, upper = set(), set()
    for cell, value in body.items():
        role = cuboids.ROLES[(value & 15)-1]
        if cell[1] < split:
            if role == "Weapon":
                raise ValueError("rotating_at leaves part of the weapon below the bearing")
            lower.add(cell)
        else:
            if role in ("Core", "Engine"):
                raise ValueError("rotating_at would turn the core or engine")
            upper.add(cell)
    if not any((x, split, z) in upper for x,y,z in lower if y == split-1):
        raise ValueError("rotating_at needs connected cells across the bearing")
    for layer in (lower, upper):
        stack = [layer.pop()]
        while stack:
            x,y,z = stack.pop()
            for p in ((x-1,y,z), (x+1,y,z), (x,y-1,z), (x,y+1,z), (x,y,z-1), (x,y,z+1)):
                if p in layer:
                    stack.append(p)
                    layer.remove(p)
        if layer:
            raise ValueError("rotating_at leaves a disconnected bearing layer")
    return cuboids.encode(body, size, {})[0]


def polypore_ron(asset, inspection):
    # A surface preset is an alternative to cuboids or raster inputs. Keep
    # instance orientation/team at placement level, outside the physical grid.
    if asset["type"] != "building" or asset["surface"] != "Polypore":
        raise ValueError("only a building can use the Polypore surface")
    try:
        import studio_polypore as shape
    except ModuleNotFoundError:
        from scripts import studio_polypore as shape
    mm = asset.get("cell_mm", shape.CELL_MM)
    if type(mm) is not int or mm not in (100, 200):
        raise ValueError("body cell must be 100 or 200 mm")
    size = [shape.NX, shape.NY, shape.NZ]
    buttressed = asset.get("buttressed", False)
    if type(buttressed) is not bool:
        raise ValueError("buttressed must be a boolean")
    volume = shape.holdfast(buttressed=buttressed)
    if inspection is not None:
        body = inspection_body(dict(asset, size=size, cell_mm=mm), volume)
        inspection.append(dict(body, comparisons=[], micro=0, surface="Polypore"))
    return (f'(size:{ron_tuple(size)},core_size:{shape.CORE_SIZE},cell_mm:Some({mm}),'
            f'voxels:Some("{volume.hex()}"),surface:Some(Polypore))')


def body_ron(asset, kind, directory, inspection=None):
    if "surface" in asset:
        if kind != "Base":
            raise ValueError("the Polypore surface requires Base")
        return polypore_ron(asset, inspection)
    from_raster = "raster" in asset
    size = point(asset["size"], 3, 1, 128 if from_raster else 64)
    if from_raster and math.prod(size) > 64 ** 3:
        raise ValueError("the raster body exceeds 262144 cells")
    core = integer(asset["core_size"], 1, min(8, *size), "core size")
    cell = ""
    if "cell_mm" in asset:
        mm = integer(asset["cell_mm"], 100, 200, "body cell in mm")
        if mm not in (100, 200):
            raise ValueError("body cell must be 100 or 200 mm")
        cell = f",cell_mm:Some({mm})"
    if "raster" in asset:
        micro = []
        comparisons = [] if inspection is not None else None
        metrics = {}
        section_depth = []
        volume, anchor = raster_body(
            asset["raster"], directory, size, core, kind in ("Tank","Strider"), micro, comparisons, metrics,
            mobility=asset.get("mobility"), section_depth=section_depth
        )
        shapes = metrics.pop("cuts", "")
        if "ai_rooms" in asset["raster"]:
            spec = asset["raster"]
            if spec.get("ai_profile") != "studio" or not spec.get("ai_layers") or not spec.get("ai_voids"):
                raise ValueError("ai_rooms needs studio profile and colour and void plans")
            sheet = pipeline.image_path(directory, spec["ai_sheet"])
            path = pipeline.image_path(directory, spec["ai_rooms"])
            top = image_unit.read_sheet(sheet, read_body_rgb, register=size)[1]["top"]
            planes, registration = rooms.read_rooms(path, read_body_rgb, size, top)
            volume, report = rooms.refine(size, volume, planes, cuts=shapes,
                                          micro=micro[0] if micro else "", mobility=asset.get("mobility"),
                                          section_depth=section_depth or None)
            m = metrics["image_unit"]
            m["rooms"] = dict(report, planes=registration)
            m["removed"] += report["removed"]
            m["fill_fraction"] = sum(map(bool, volume)) / len(volume)
        if inspection is not None:
            inspection.append(dict(inspection_body(asset, volume), comparisons=comparisons,
                                   **metrics, wrapped="wrap" in asset["raster"], micro=len(micro[0]) // 10 if micro else 0))
        fuel = f",fuel:Some({ron_tuple(anchor)})" if anchor is not None else ""
        detail = f',micro:"{micro[0]}"' if micro and micro[0] else ""
        planes = f',cuts:"{shapes}"' if shapes else ""
        mode = asset.get("mobility")
        if mode is not None and (mode not in ("Wheels","Walk","Hybrid","Joint") or "ai_sheet" not in asset["raster"]):
            raise ValueError("mobility needs an image-unit and Wheels, Walk, Hybrid or Joint")
        drive = f",mobility:Some({mode})" if mode else ""
        return f'(size:{ron_tuple(size)},core_size:{core},voxels:Some("{volume.hex()}"){detail}{planes}{fuel}{cell}{drive})'
    if not 1 <= len(asset["parts"]) <= 48:
        raise ValueError("a body requires 1..48 cuboids")
    lines = []
    for part in asset["parts"]:
        fields(part, ("min", "max", "role"), ("finish", "cuts"))
        lo, hi = cuboid(part, size)
        role = part["role"]
        if role not in ROLES:
            raise ValueError(f"unknown body role {role}")
        finish = ""
        if "finish" in part:
            if part["finish"] not in FINISHES:
                raise ValueError(f"unknown body finish {part['finish']}")
            finish = f",finish:Some({part['finish']})"
        lines.append(f"(min:{ron_tuple(lo)},max:{ron_tuple(hi)},role:{role}{finish})")
    barrel = ""
    if "barrel" in asset:
        if kind != "Tank":
            raise ValueError("a barrel is supported on Tank only")
        path = asset["barrel"]
        fields(path, ("min", "max"))
        lo, hi = cuboid(path, size)
        barrel = f",barrel:Some(({ron_tuple(lo)},{ron_tuple(hi)},0))"
    fuel = f",fuel:Some({ron_tuple(point(asset['fuel'], 3, 0, 63))})" if kind == "Tank" else ""
    if "rotating_at" in asset:
        split = integer(asset["rotating_at"], 1, size[1]-1, "rotating_at")
        if (kind != "Tank" or not barrel or lo[1] < split or "paint" in asset
                or any("cuts" in part for part in asset["parts"])):
            raise ValueError("rotating_at requires a Tank with an upper barrel and plain cuboids")
        volume = bearing_volume(asset, size, split)
        if inspection is not None:
            inspection.append(dict(inspection_body(asset, volume), comparisons=[], micro=0))
        # The engine requires an explicit voxel grid for movable assemblies.
        return (f'(size:{ron_tuple(size)},core_size:{core},voxels:Some("{volume.hex()}")'
                f',rotating_at:Some({split}){barrel}{fuel}{cell})')
    if "paint" not in asset and any("cuts" in part for part in asset["parts"]):
        volume, _ = cuboids.encode(cuboids.volume_of(asset["parts"]), size, {})
        if inspection is not None:
            inspection.append(dict(inspection_body(asset, volume), comparisons=[], micro=0))
        return f'(size:{ron_tuple(size)},core_size:{core},voxels:Some("{volume.hex()}"){barrel}{fuel}{cell})'
    if "paint" in asset:
        paint = asset["paint"]
        source, groups = paint_inputs(paint, directory)
        body = cuboids.volume_of(asset["parts"])
        samples, (views, tiles, scores) = cuboids.read_paint(body, size, source, read_rgb)
        cuboids.paint_groups(asset["parts"], body, samples, groups, read_rgb)
        volume, micro = cuboids.encode(body, size, samples)
        if inspection is not None:
            comparisons = []
            panels = raster.compare_views(size, volume, micro, views, tiles)
            owners = cuboids.project(body, size)[2]
            for i, (w, h, sheet, result) in enumerate(panels):
                fitted = cuboids.combined_sheet(sheet, w, owners[i], raster.FACE[i], samples)
                panel = {"w": w, "h": h, "sheet": base64.b64encode(fitted).decode("ascii"),
                         "body": base64.b64encode(result).decode("ascii"), "raw": scores[i]}
                if sheet != fitted:
                    panel["original"] = base64.b64encode(sheet).decode("ascii")
                comparisons.append(panel)
            inspection.append(dict(inspection_body(asset, volume), comparisons=comparisons,
                                   grouped=bool(groups), micro=len(micro)//10))
        detail = f',micro:"{micro}"' if micro else ""
        return f'(size:{ron_tuple(size)},core_size:{core},voxels:Some("{volume.hex()}"){detail}{barrel}{fuel}{cell})'
    return f"(size:{ron_tuple(size)},core_size:{core},parts:{ron_list(lines)}{barrel}{fuel}{cell})"


def place_assets(spec, side, ceiling, elevation, directory, inspection):
    blocks, units, bodies, yaws = [], [], [], []
    assets = spec.get("assets", [])
    if not isinstance(assets, list) or len(assets) > 24:
        raise ValueError("assets must be a list of at most 24 placements")
    names = set()
    for asset in assets:
        kind = asset["type"]
        if kind not in ("unit", "building", "object", "stock"):
            raise ValueError(f"unknown asset type {kind}")
        is_body = kind != "object"
        from_raster = is_body and "raster" in asset
        required = ("type", "id", "at", "raster" if from_raster else "parts")
        if kind == "unit" and not from_raster:
            required += ("fuel",)
        optional = ("yaw", "allied", "cell_mm") if is_body else ("scale",)
        if kind == "unit" and from_raster:
            optional += ("mobility",)
        if is_body and not from_raster:
            optional += ("barrel", "paint")
        if kind == "unit" and not from_raster:
            optional += ("loadout", "rotating_at")
        if kind == "building" and "surface" in asset:
            fields(asset, ("type", "id", "at", "surface"), ("allied", "yaw", "cell_mm", "buttressed"))
        elif kind == "stock":
            fields(asset, ("type", "id", "at", "kind"), ("allied", "yaw"))
        else:
            fields(asset, required + (("size", "core_size") if is_body else ()), optional)
        name = asset["id"]
        if not isinstance(name, str) or not name or name in names:
            raise ValueError("asset ids must be unique non-empty strings")
        names.add(name)
        x, z = point(asset["at"], 2, 32, side - 33)
        height = elevation(x, z)
        if is_body:
            stock_kind = "Tank" if kind == "unit" else "Base"
            if asset.get("mobility") in ("Walk", "Hybrid"):
                stock_kind = "Strider"
            if kind == "stock":
                stock_kind = asset["kind"]
                # RangeLayout resolves the current roster. Never emit raw RON.
                if not isinstance(stock_kind, str) or not re.fullmatch(r"[A-Z][A-Za-z0-9]{0,47}", stock_kind):
                    raise ValueError("use a stock RangeUnitKind name")
            allied = asset.get("allied", True)
            if type(allied) is not bool:
                raise ValueError("allied must be a boolean")
            loadout = ""
            if "loadout" in asset:
                if asset["loadout"] not in LOADOUTS:
                    raise ValueError(f"unknown unit loadout {asset['loadout']}")
                loadout = f", weapon:Some({asset['loadout']})"
            units.append(f"(kind:{stock_kind}, at:({x},{height},{z}), allied:{str(allied).lower()}{loadout})")
            yaws.append(integer(asset.get("yaw", 0), 0, 3, "yaw"))
            if kind != "stock":
                bodies.append(f"{len(units)-1}: {body_ron(asset, stock_kind, directory, inspection)}")
        else:
            scale = integer(asset.get("scale", 1), 1, 8, "object scale")
            if not asset["parts"]:
                raise ValueError("an object requires at least one cuboid")
            for part in asset["parts"]:
                fields(part, ("min", "max", "material"))
                lo, hi = cuboid(part, (64, 64, 64))
                lo = tuple(base + v * scale for base, v in zip((x, height, z), lo))
                hi = tuple(base + v * scale for base, v in zip((x, height, z), hi))
                if hi[0] > side or hi[1] > ceiling or hi[2] > side:
                    raise ValueError(f"object {name} extends outside the scene")
                mat = SOLIDS[part["material"]]
                blocks.append(f"(min:{ron_tuple(lo)},max:{ron_tuple(hi)},material:{mat})")
    if len(blocks) > 384 or len(bodies) > 8:
        raise ValueError("the scene supports at most 384 blocks and 8 authored bodies")
    return blocks, units, bodies, yaws


def unit_fields(units, bodies, yaws):
    joined = ",\n        ".join(bodies)
    return f"""units: {ron_list(units)},
    unit_yaws: [{",".join(map(str, yaws))}],
    unit_bodies: {{
        {joined}
    }},"""


def compile_baked_map(spec, directory, *, layout=None, samples=None, inspection=None):
    fields(spec, ("version", "terrain", "focus", "ground", "ceiling"),
           ("prompt", "blocks", "zones", "subsoil"))
    terrain = spec["terrain"]
    fields(terrain, ("cell", "samples", "elevation", "materials"))
    cell = integer(terrain["cell"], 2, 64, "terrain cell")
    n = integer(terrain["samples"], 8, 1414, "terrain sample count")
    side = integer(n * cell, 512, 16384, "map side")
    ceiling = integer(spec["ceiling"], 128, 4096, "map ceiling")
    ground = integer(spec["ground"], 80, 272, "ground datum")
    if side % 16 or ceiling % 16 or ground % 16 or ground >= ceiling:
        raise ValueError("side, ceiling and ground datum must align to the world grid")
    subsoil = {"soil": 1, "rock": 6}[spec.get("subsoil", "soil")]

    raw_heights, materials = samples if samples is not None else maps.layers(spec, directory)
    if set(materials) - set(SURFACES.values()):
        raise ValueError("invalid surface material ID")
    heights = [h for (h,) in struct.iter_unpack("<H", raw_heights)]
    if min(heights) < 1 or max(heights) >= ceiling:
        raise ValueError("elevation outside the world")
    packed = "".join(f"{h << 4 | m:04x}" for h, m in zip(heights, materials))
    x, z = point(spec["focus"], 2, 32, side - 33)
    focus = ron_tuple((x, heights[(z // cell) * n + x // cell], z))
    blocks = []
    for part in spec.get("blocks", []):
        fields(part, ("min", "max", "material"))
        lo, hi = cuboid(part, (side, ceiling, side))
        material = 11 if part["material"] == "water" else SOLIDS[part["material"]]
        blocks.append(f"(min:{ron_tuple(lo)},max:{ron_tuple(hi)},material:{material})")
    zones = []
    for zone in spec.get("zones", []):
        fields(zone, ("name", "min", "max", "at"))
        lo = ron_tuple(point(zone["min"], 2, 0, side - 1))
        hi = ron_tuple(point(zone["max"], 2, 1, side))
        at = ron_tuple(point(zone["at"], 3, 0, max(side, ceiling)))
        name = json.dumps(zone["name"], ensure_ascii=False)
        zones.append(f"(name:{name},min:{lo},max:{hi},spawn:{at},target:{at})")
    battle, placements = "battle: false,", "units: [],"
    if layout is not None:
        def elevation(x, z):
            base = maps.height_at(heights, n, cell, x, z)
            height = base
            # Ground-level pavements count as support. Never silently place an
            # asset on top of a building or across a gap in its walls.
            spans = sorted(
                (part["min"][1], part["max"][1])
                for part in spec.get("blocks", [])
                if part["material"] != "water"
                and part["min"][0] <= x < part["max"][0]
                and part["min"][2] <= z < part["max"][2]
                and part["max"][1] > base
            )
            for low, high in spans:
                if high - base > 4 or low > height:
                    raise ValueError(f"placement {(x, z)} intersects a map structure")
                height = max(height, high)
            return height

        extra, units, bodies, yaws = place_assets(layout, side, ceiling, elevation, directory, inspection)
        blocks.extend(extra)
        if units:
            battle = "battle: true, endless_battle: true, idle_enemies: true,"
            placements = unit_fields(units, bodies, yaws)
        x, z = point(layout.get("focus", spec["focus"]), 2, 32, side-33)
        focus = ron_tuple((x, maps.height_at(heights, n, cell, x, z), z))
    if len(blocks) > 384 or len(zones) > 16:
        raise ValueError("the scene supports at most 384 blocks and 16 named areas")
    return f"""(
    size: ({side},{ceiling},{side}),
    ground_level: {ground},
    subsoil_material: {subsoil},
    {battle}
    gun_point: true,
    gun: {focus},
    target: {focus},
    airburst_on_target: false,
    clear_min: (16,16),
    clear_max: (32,32),
    procedural_relief: false,
    authored_surface: true,
    forest_regions: Some([]),
    heightfield: Some((
        origin: (0,0), cell: {cell}, size: ({n},{n}),
        packed: "{packed}",
    )),
    {placements}
    zones: {ron_list(zones)},
    blocks: {ron_list(blocks)},
    power_milli: [1000],
    unit_resistance: 180,
)
"""


def compile_scene(spec, directory=ROOT, inspection=None):
    if isinstance(spec, dict) and spec.get("version") == 2:
        integer(spec["version"], 2, 2, "recipe version")
        return compile_baked_map(spec, directory)
    fields(spec, ("version",), ("prompt", "terrain", "assets", "focus"))
    integer(spec["version"], 1, 1, "recipe version")
    terrain = spec.get("terrain", {})
    if isinstance(terrain, dict) and "map" in terrain:
        fields(terrain, ("map", "window"))
        path = pipeline.image_path(directory, terrain["map"])
        if path.suffix.lower() != ".json":
            raise ValueError("use a local version 2 JSON map for a terrain window")
        source = load_json(path)
        if not isinstance(source, dict) or source.get("version") != 2:
            raise ValueError("use a local version 2 map for a terrain window")
        compile_baked_map(source, path.parent)
        local, samples = maps.crop(source, path.parent, point(terrain["window"], 3, 0, 1414))
        return compile_baked_map(local, directory, layout=spec, samples=samples, inspection=inspection)
    cell, rows = terrain_cells(spec.get("terrain", {
        "cell": 32, "rows": ["." * 16] * 16, "legend": {".": [80, "grass"]},
    }))
    n = len(rows)
    side, ceiling = n * cell, 384
    blocks, units, bodies, yaws = place_assets(
        spec, side, ceiling, lambda x, z: rows[z // cell][x // cell][0], directory, inspection)
    if "focus" in spec:
        x, z = point(spec["focus"], 2, 32, side - 33)
    else:
        x = z = side // 2
    focus = ron_tuple((x, rows[z // cell][x // cell][0], z))
    heights = ",\n".join("        " + ",".join(str(h) for h, _ in row) for row in rows)
    materials = ",\n".join("        " + ",".join(str(SURFACES[m]) for _, m in row) for row in rows)
    battle = "true" if units else "false"
    return f"""(
    size: ({side},{ceiling},{side}),
    ground_level: 80,
    battle: {battle},
    endless_battle: {battle},
    idle_enemies: {battle},
    gun_point: true,
    gun: {focus},
    target: {focus},
    airburst_on_target: false,
    clear_min: (16,16),
    clear_max: (32,32),
    procedural_relief: false,
    authored_surface: true,
    forest_regions: Some([]),
    heightfield: Some((
        origin: (0,0), cell: {cell}, size: ({n},{n}),
        heights: [
{heights}
        ],
        materials: [
{materials}
        ],
    )),
    {unit_fields(units, bodies, yaws)}
    blocks: {ron_list(blocks)},
    power_milli: [1000],
    unit_resistance: 180,
)
"""


def load_layout(path):
    """Resolve a single level of local placements, without copying source maps."""
    scene = load_json(path)
    if not isinstance(scene, dict):
        raise ValueError("expected a recipe object")
    sources = {}
    if scene.get("version") != 1:
        return scene, sources
    directory = path.resolve().parent
    if isinstance(scene.get("terrain"), dict) and "map" in scene["terrain"]:
        name = scene["terrain"]["map"]
        source = pipeline.image_path(directory, name)
        if source.suffix.lower() != ".json":
            raise ValueError("expected a version 2 JSON map")
        terrain = load_json(source)
        if (not isinstance(terrain, dict) or terrain.get("version") != 2
                or not isinstance(terrain.get("terrain"), dict)):
            raise ValueError("expected a version 2 map")
        sources[name] = cloud.digest(source)
        for key in ("elevation", "materials"):
            if key not in terrain["terrain"]:
                raise ValueError(f"missing terrain {key} layer")
            layer = pipeline.image_path(source.parent, terrain["terrain"][key])
            if not layer.is_file() or layer.stat().st_size > 4*1024*1024:
                raise ValueError("oversized or missing map layer")
            sources[layer.relative_to(directory).as_posix()] = cloud.digest(layer)
    assets = scene.get("assets", [])
    if not isinstance(assets, list) or len(assets) > 24:
        raise ValueError("assets must be a list of at most 24 placements")
    for i, placement in enumerate(assets):
        if not isinstance(placement, dict):
            raise ValueError("expected an asset placement object")
        if placement.get("type") != "instance":
            continue
        fields(placement, ("type", "id", "at", "recipe", "asset"), ("allied", "yaw"))
        name = placement["recipe"]
        source = pipeline.image_path(directory, name)
        if source.suffix.lower() != ".json" or source == path.resolve():
            raise ValueError("use a separate local JSON recipe")
        template = load_json(source)
        if not isinstance(template, dict) or not isinstance(template.get("assets", []), list):
            raise ValueError("choose a single unit or building from a version 1 recipe")
        matches = [a for a in template.get("assets", []) if isinstance(a, dict) and a.get("id") == placement["asset"]]
        if (template.get("version") != 1 or len(matches) != 1 or
                matches[0].get("type") not in ("unit", "building")):
            raise ValueError("choose a single unit or building from a version 1 recipe")
        body = dict(matches[0])
        body.pop("allied", None)
        body.pop("yaw", None)
        sources[name] = cloud.digest(source)
        for key in ("id", "at", "allied", "yaw"):
            if key in placement:
                body[key] = placement[key]
        # Register paths before checking artwork. An instance can share a
        # pending guide with the standalone model, including isolated groups.
        for spec, key, file in cloud.sources(source, {"assets": [body]}, allow_missing=True):
            spec[key] = file.relative_to(directory).as_posix()
        assets[i] = body
    return scene, sources


def load_json(path):
    if not path.is_file() or path.stat().st_size > 512 * 1024:
        raise ValueError(f"{path} must be a JSON file within the recipe size limit")
    return json.loads(path.read_text(encoding="utf-8-sig"))


def publish(path, text, check=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", newline="\n",
                                     dir=path.parent, suffix=path.suffix, delete=False) as file:
        temp = Path(file.name)
        file.write(text)
    try:
        if check:
            subprocess.run([check, temp], check=True, timeout=120)
        os.replace(temp, path)
    finally:
        temp.unlink(missing_ok=True)


def mask_terrain(base, candidate, mask):
    cell, rows = terrain_cells(base["terrain"])
    new_cell, new_rows = terrain_cells(candidate["terrain"])
    n = len(rows)
    if cell != new_cell or n != len(new_rows):
        raise ValueError("base and candidate must use the same terrain grid")
    if not isinstance(mask, list) or len(mask) != n or any(
        not isinstance(row, str) or len(row) != n or set(row) - {"0", "1"} for row in mask
    ):
        raise ValueError("mask must have one row of 0/1 characters per terrain row")
    cells = [[new_rows[z][x] if bit == "1" else rows[z][x] for x, bit in enumerate(row)]
             for z, row in enumerate(mask)]
    return {**base, "terrain": {"cell": cell, "cells": cells}}


def centre_samples(raw, width, height, columns, rows):
    # Use the same half-pixel convention as read_rgb_windows. FFmpeg's
    # fixed-point nearest-neighbour scaling rounds some edge ties differently.
    offsets = [(2*x+1)*width//(2*columns) for x in range(columns)]
    result = []
    for y in range(rows):
        start = (2*y+1)*height//(2*rows) * width
        result.extend((raw[i], raw[i+1], raw[i+2]) for i in
                      (3*(start+x) for x in offsets))
    return result


def read_rgb(path, n, height=None, *, native_size=None):
    rows = n if height is None else height
    if path.suffix.lower() not in {".png", ".bmp", ".jpg", ".jpeg", ".ppm", ".pgm"}:
        raise ValueError(f"{path}: expected a local raster image")
    if path.stat().st_size > 24 * 1024 * 1024:
        raise ValueError("raster input exceeds 24 MiB")
    ffmpeg = shutil.which("ffmpeg")
    bundled = ROOT / "cache/video-tools/imageio_ffmpeg/binaries/ffmpeg-win-x86_64-v7.1.exe"
    if native_size and native_size[0]*native_size[1] > 24*1024*1024:
        raise ValueError("sheet exceeds 24 megapixels")
    if ffmpeg or bundled.is_file():
        w, h = native_size or (n, rows)
        raw = subprocess.run([
            ffmpeg or bundled, "-v", "error", "-nostdin", "-threads", "1",
            "-protocol_whitelist", "file,pipe", "-i", path,
            "-filter_threads", "1", "-vf", f"scale={w}:{h}:flags=neighbor,setsar=1,format=rgb24",
            "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1",
        ], check=True, timeout=25, stdout=subprocess.PIPE).stdout
        if native_size and native_size != (n, rows):
            if len(raw) != w*h*3:
                raise ValueError(f"unable to decode raster {path}")
            return centre_samples(raw, w, h, n, rows)
    elif os.name == "nt" and shutil.which("powershell"):
        raw = read_rgb_windows(path, n, height)
    else:
        raise ValueError("raster import requires FFmpeg or Windows PowerShell")
    if len(raw) != n * rows * 3:
        raise ValueError(f"unable to decode raster {path}")
    return list(zip(raw[::3], raw[1::3], raw[2::3]))


def read_rgb_windows(path, n, height=None):
    script = r"""
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$image = [Drawing.Bitmap]::new($env:RTS_STUDIO_RASTER)
$n = [int]$env:RTS_STUDIO_SAMPLES
try {
    $rows = [int]$env:RTS_STUDIO_ROWS
    if ($rows -eq 0) {
        if ($image.Width -ne $image.Height) { throw 'Expected a square raster' }
        $rows = $n
    }
    $bytes = [byte[]]::new(3 * $n * $rows)
    for ($z = 0; $z -lt $rows; $z++) {
        $j = [int][Math]::Floor((2*$z+1) * $image.Height / (2*$rows))
        for ($x = 0; $x -lt $n; $x++) {
            $i = [int][Math]::Floor((2*$x+1) * $image.Width / (2*$n))
            $p = $image.GetPixel($i, $j)
            if ($p.A -ne 255) { throw 'Expected opaque source pixels' }
            $at = 3 * ($x + $n * $z)
            $bytes[$at] = $p.R
            $bytes[$at+1] = $p.G
            $bytes[$at+2] = $p.B
        }
    }
    [Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)
} finally { $image.Dispose() }
"""
    env = {**os.environ, "RTS_STUDIO_RASTER": str(path.resolve()), "RTS_STUDIO_SAMPLES": str(n),
           "RTS_STUDIO_ROWS": str(height or 0)}
    return subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", script],
                          check=True, timeout=25, env=env, stdout=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW).stdout


def raster_terrain(height_path, material_path, n, cell, low, high):
    if not 8 <= n <= 64 or cell not in (16, 32, 64) or not 512 <= n * cell <= 2048:
        raise ValueError("unsupported raster grid size")
    if not 1 <= low <= high <= 383:
        raise ValueError("height interval must be within 1..383")
    pixels = read_rgb(height_path, n)
    if any(r != g or r != b for r, g, b in pixels):
        raise ValueError("height raster must be grayscale, black = low and white = high")
    heights = [low + (r * (high - low) + 127) // 255 for r, _, _ in pixels]
    surfaces = ["natural"] * (n * n)
    if material_path:
        palette = [(name, rgb) for name, rgb in COLORS.items()]
        surfaces = [
            min(palette, key=lambda p: sum((a - b) ** 2 for a, b in zip(pixel, p[1])))[0]
            for pixel in read_rgb(material_path, n)
        ]
    samples = [[h, m] for h, m in zip(heights, surfaces)]
    return {"version": 1, "terrain": {"cell": cell, "cells": [
        samples[i:i + n] for i in range(0, len(samples), n)
    ]}}


def find_styles(query, limit=3, *, pipeline=None, material=None, damage=None):
    """Rank the small, offline catalogue without opening artwork or loading the game."""
    styles = load_json(ROOT / "data/asset-studio/styles.json")
    for key, value in (("pipeline",pipeline), ("material",material), ("damage",damage)):
        if value:
            styles = [item for item in styles if item.get(key, "").casefold() == value.casefold()]

    def tokens(text):
        return set(re.findall(r"\w+", text.casefold().replace("ё", "е")))

    terms = tokens(query)
    if not terms:
        return styles if not query.strip() else []
    ranked = []
    for item in styles:
        if query.strip().casefold() in (item["id"], item.get("model_id")):
            return [item]
        names = tokens(" ".join(item.get(k,"") for k in ("name","tags","id","model_id","material")))
        detail = tokens(" ".join(item[k] for k in ("form", "surface", "light", "motion")))
        score = 4 * len(terms & names) + len((terms - names) & detail)
        if score:
            ranked.append((score, item))
    ranked.sort(key=lambda pair: -pair[0])
    return [item for _, item in ranked[:limit]]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="action", required=True)
    subs.add_parser("world", help="edit a complete map, shape terrain and rivers, place physical parts")
    if sys.argv[1:2] == ["world"]:
        if __package__:
            from . import studio_world_cli
        else:
            import studio_world_cli
        return studio_world_cli.main(sys.argv[2:])
    subs.add_parser("library", help="browse models, edit layouts and export Studio plans")
    if sys.argv[1:2] == ["library"]:
        if __package__:
            from . import studio_library
        else:
            import studio_library
        return studio_library.main(sys.argv[2:])
    world_sub = subs.add_parser(
        "world-build",
        help="compile a RON map and explicit owner assignments into a verified WKM3 world kit",
    )
    world_sub.add_argument("recipe", type=Path, help="path to *-kit.json recipe")
    world_sub.add_argument("--out", type=Path, required=True, help="output package directory")
    world_sub.add_argument("--verify", action="store_true", help="check 1-vs-2 worker byte-exact parity")
    world_sub.add_argument("--jobs", choices=(1, 2), type=int, default=1, help="worker thread count")
    survey = subs.add_parser("survey-check", help="check a world_build folder against its scene and optional WKM3 kit")
    survey.add_argument("scene", type=Path)
    survey.add_argument("--survey", type=Path, required=True, help="directory with build.json, manifest.json and survey.bin")
    survey.add_argument("--kit", type=Path, help="read back this world-build directory against the same RON")
    survey.add_argument("--compare", type=Path, help="report changes from an earlier survey folder")
    survey.add_argument("--only", nargs="+", help="require a paint-only change within these editable channels")
    model = subs.add_parser("model-check", help="check physical frames, contacts and optional VXF1 surfaces")
    model.add_argument("body", type=Path, help="studio-volume JSON with sibling .bin, or Foundry body.json")
    model.add_argument("--mounts", type=Path, help="named attachment points in local millimetres")
    model.add_argument("--vxf", type=Path, action="append", default=[], help="check one surface, repeat for each LOD")
    model.add_argument("--vxm", type=Path, help="compare a VXM2 shell with every Foundry body frame")
    lock = model.add_mutually_exclusive_group()
    lock.add_argument("--save-reference", type=Path, help="write a new physical reference without overwriting")
    lock.add_argument("--reference", type=Path, help="fail if dimensions, occupancy or attachments drift")
    styles = subs.add_parser("styles", help="find local visual references by form, surface, light or motion")
    styles.add_argument("query", nargs="*", help="style id or visual keywords")
    styles.add_argument("--json", action="store_true", help="include recipe, preview and code paths")
    for field in ("pipeline", "material", "damage"):
        styles.add_argument("--"+field, help="exact "+field+" filter (case insensitive)")
    unit = subs.add_parser("image-unit", help="compile a generated 2x2 sheet without a shape recipe")
    unit.add_argument("--mobility", choices=("Wheels","Walk","Hybrid","Joint"), help="derive four supports or a central hinge from the imported volume")
    unit.add_argument("--max-edge", type=int, default=128, help="cap the longest grid edge in voxels")
    unit.add_argument("--cell-mm", type=int, choices=(100,200))
    unit.add_argument("sheet", type=Path)
    unit.add_argument("--profile", choices=("auto", "studio", "hybrid", "classic"), default="auto", help="auto discovers NAME-depth.png and NAME-cuts.png beside NAME.png")
    unit.add_argument("--require-complete", action="store_true", help="require studio geometry, depth, layer colours and air plans")
    unit.add_argument("--fit-contours", action="store_true", help="fit diagonal runs and carry exterior finishes around recessed sides")
    unit.add_argument("--width", type=Path, help="registered grayscale atlas of centered lateral widths")
    unit.add_argument("--projection", choices=("facets", "range", "oblique"), help="optional multi-view reconstruction")
    unit.add_argument("--range-sheet", type=Path, help="calibrated grayscale atlas, three views and section")
    unit.add_argument("--concept", type=Path, help="square magenta concept sheet for oblique fit")
    unit.add_argument("--camera", type=int, nargs=6, metavar=("AZ","EL","LEFT","TOP","RIGHT","BOTTOM"), help="angles in degrees, crop in thousandths")
    unit.add_argument("--rooms", type=Path, help="four cyan air / white structure plans on magenta, additional to colour cuts")
    unit.add_argument("--voids", type=Path, help="carve enclosed black regions from four registered colour cuts")
    unit.add_argument("--layers", type=Path, help="four registered horizontal colour cuts, bottom to top")
    unit.add_argument("--depth", type=Path, help="registered grayscale 2x2 relief sheet")
    unit.add_argument("--out", type=Path, required=True)
    unit.add_argument("--checker", type=Path, default=ROOT / f"target/sim-test/asset-studio-check{EXE}")
    studio = subs.add_parser("studio", help="prepare the next art pass or validate a finished recipe")
    studio.add_argument("recipe", type=Path)
    view = studio.add_mutually_exclusive_group()
    view.add_argument("--cut", nargs=3, metavar=("ID", "AXIS", "AT"),
                      help="keep coordinates below AT on x, y or z in a diagnostic copy")
    studio.add_argument("--fit-ground", type=int, choices=range(1, 5), metavar="DM",
                        help="raise each intersecting body by the minimum needed, up to 1..4 dm")
    view.add_argument("--window", nargs=3, type=int, metavar=("X", "Z", "N"),
                        help="inspect a version 2 square at original density, in sample coordinates")
    studio.add_argument("--out", type=Path, required=True)
    studio.add_argument("--checker", type=Path, default=ROOT / f"target/sim-test/asset-studio-check{EXE}")
    request = subs.add_parser("cloud-pass", help="prepare reference PNGs and a prompt for an image provider")
    request.add_argument("recipe", type=Path)
    request.add_argument("--asset", required=True)
    request.add_argument("--prompt-file", type=Path, help="override the default art prompt")
    request.add_argument("--channel", choices=cloud.PROMPTS, required=True)
    request.add_argument("--provider", choices=("imagegen", "gemini", "antigravity"), required=True)
    request.add_argument("--out", type=Path, required=True)
    request.add_argument("--run-agy", action="store_true", help="send exactly one request via Antigravity CLI")
    request.add_argument("--agy", type=Path, help="path to the official agy executable")
    accept = subs.add_parser("cloud-build", help="import a returned atlas into a new validated scene")
    accept.add_argument("recipe", type=Path)
    accept.add_argument("job", type=Path)
    accept.add_argument("result", type=Path)
    accept.add_argument("--out", type=Path, required=True)
    accept.add_argument("--checker", type=Path, default=ROOT / f"target/sim-test/asset-studio-check{EXE}")
    build = subs.add_parser("build", help="validate and publish a scene")
    build.add_argument("recipe", type=Path)
    build.add_argument("--out", type=Path, required=True)
    build.add_argument("--checker", type=Path, default=ROOT / f"target/sim-test/asset-studio-check{EXE}")
    build.add_argument("--inspect", type=Path, metavar="HTML", help="offline voxel cutaway viewer")
    build.add_argument("--play", type=Path, metavar="BLAST")
    guide = subs.add_parser("grid-guide", help="export a 3x2 fixed-pitch ImageGen template")
    guide.add_argument("size", type=int, nargs=3, metavar="N")
    inputs = guide.add_mutually_exclusive_group()
    inputs.add_argument("--blueprint", type=Path, help="first-pass shape on a 3x2 grid")
    inputs.add_argument("--sheet", type=Path, help="lock the guide to three existing shape views")
    guide.add_argument("--out", type=Path, required=True)
    shell = subs.add_parser("paint-guide", help="project an existing cuboid model to six views")
    shell.add_argument("recipe", type=Path)
    shell.add_argument("--asset", required=True)
    shell.add_argument("--group", type=int, help="zero-based isolated paint group")
    shell.add_argument("--out", type=Path, required=True)
    plans = subs.add_parser("deck-guide", help="export deck grids for one interior atlas")
    plans.add_argument("recipe", type=Path)
    plans.add_argument("--out", type=Path, required=True)
    patch = subs.add_parser("patch-map", help="copy selected terrain samples (v1 output JSON, v2 new directory)")
    for arg in ("base", "candidate", "mask"):
        patch.add_argument(arg, type=Path)
    patch.add_argument("--origin", nargs=2, type=int, metavar=("X", "Z"),
                       help="place a version 2 candidate window at this source sample")
    patch.add_argument("--out", type=Path, required=True)
    raster = subs.add_parser("raster-map", help="convert top-down height and material rasters to a recipe")
    raster.add_argument("height", type=Path)
    raster.add_argument("--materials", type=Path)
    raster.add_argument("--samples", type=int, default=32)
    raster.add_argument("--cell", type=int, default=32)
    raster.add_argument("--low", type=int, default=64)
    raster.add_argument("--high", type=int, default=112)
    raster.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.action == "world-build":
            import world_kit
            return world_kit.build(args.recipe, args.out, args.jobs, args.verify)
        if args.action == "survey-check":
            report = surveys.check(args.scene, args.survey, kit=args.kit, compare=args.compare, only=args.only)
            print(json.dumps(report, indent=2))
            return
        if args.action == "model-check":
            rig, surfaces = models.check(args.body, mounts=args.mounts, vxf=args.vxf, vxm=args.vxm,
                                         reference=args.reference, save_reference=args.save_reference)
            root = rig["frames"][0]
            print(json.dumps(dict(kind=rig["kind"], frames=len(rig["frames"]), size=root["size"],
                                  mm=root["mm"], mounts=rig["mounts"], surfaces=surfaces), indent=2))
            return
        if args.action == "styles":
            if hasattr(sys.stdout, "reconfigure"):
                sys.stdout.reconfigure(encoding="utf-8")
            action = args.query[0] if len(args.query)==2 and args.query[0] in ("show","code") else None
            query = args.query[1] if action else " ".join(args.query)
            matches = find_styles(query, pipeline=args.pipeline, material=args.material, damage=args.damage)
            if action:
                item = next((i for i in matches if query.casefold() in (i["id"], i.get("model_id"))), None)
                if not item:
                    raise ValueError(f"Unknown style {query!r} with these filters")
                if action == "code":
                    keys = ("id","model_id","source","entry","recipe","keep","change","control","evidence")
                    item = {k:item[k] for k in keys if k in item}
                if args.json:
                    print(json.dumps(item, ensure_ascii=False, indent=2))
                else:
                    print(f"{item['source']}  {item['entry']}()")
                    for key,value in item.items():
                        if key not in ("source","entry"):
                            print(f"  {key}  {value}")
                return
            if args.json:
                print(json.dumps(matches, ensure_ascii=False, indent=2))
            else:
                for item in matches:
                    print(f"{item['id']}  {item['name']}  ·  {item['form']}")
                    check = item.get("evidence") or "data/asset-studio/"+item["check"]
                    print(f"  {item['source']}  {item['entry']}()  ·  {check}")
                if not matches:
                    print("No matching styles. Run styles without a query to list all.")
        elif args.action == "image-unit":
            # Keep source, recipe, inspect and validated scene together. Publish only after QA.
            if args.out.exists():
                raise ValueError("choose a new image-unit output directory")
            args.out.parent.mkdir(parents=True, exist_ok=True)
            with tempfile.TemporaryDirectory(dir=args.out.parent) as tmp:
                folder = Path(tmp)
                inputs = []

                def copy_image(path, label):
                    target = folder / (label + image_unit.image_suffix(path))
                    if path.stat().st_size > 24 * 1024**2:
                        raise ValueError("raster input exceeds 24 MiB")
                    shutil.copyfile(path, target)
                    inputs.append(target)
                    if target.suffix in (".jpeg", ".jpg"):
                        # JPEG decoders disagree at chroma edges. Freeze the exact
                        # RGB samples consumed by the compiler for portable replay.
                        n = image_unit.EDGE
                        rgb = read_body_rgb(target, n, n)
                        target = target.with_suffix(".png")
                        rows = (bytes(v for pixel in rgb[i:i+n] for v in pixel)
                                for i in range(0, n*n, n))
                        target.write_bytes(grid.png(rows, n, n))
                        inputs.append(target)
                    return target

                auto = args.profile == "auto"
                if auto:
                    args.fit_contours = True
                    if args.width is None:
                        args.width = image_unit.companion(args.sheet, "-width")
                args.profile, args.depth, args.layers, args.voids = image_unit.resolve_inputs(
                    args.sheet, args.profile, args.depth, args.layers, args.voids, args.require_complete)
                can_use_rooms = args.profile == "studio" and args.layers and args.voids
                if args.rooms is not None and not can_use_rooms:
                    raise ValueError("--rooms needs studio profile and colour and void plans")
                if auto and can_use_rooms and args.rooms is None:
                    args.rooms = image_unit.companion(args.sheet, "-rooms")
                source = copy_image(args.sheet, "source")
                depth = copy_image(args.depth, "depth") if args.depth else None
                layers = copy_image(args.layers, "layers") if args.layers else None
                voids = None
                if args.voids:
                    voids = layers if args.layers and args.voids.samefile(args.layers) else copy_image(args.voids, "voids")
                width = copy_image(args.width, "width") if args.width else None
                layout = image_unit.recipe(source, read_body_rgb, depth, args.profile, layers, voids, width, args.fit_contours, args.max_edge)
                spec = layout["assets"][0]["raster"]
                if args.projection:
                    spec["ai_projection"] = args.projection
                if args.projection in ("range","oblique") and args.range_sheet is None:
                    args.range_sheet = image_unit.companion(args.sheet, "-range")
                if args.range_sheet:
                    spec["ai_range"] = copy_image(args.range_sheet, "range").name
                if args.concept:
                    spec["ai_concept"] = copy_image(args.concept, "concept").name
                if args.camera:
                    spec["ai_camera"] = args.camera
                if args.rooms:
                    layout["assets"][0]["raster"]["ai_rooms"] = copy_image(args.rooms, "rooms").name
                if args.mobility:
                    layout["assets"][0]["mobility"] = args.mobility
                if args.cell_mm:
                    layout["assets"][0]["cell_mm"] = args.cell_mm
                recipe = folder / "recipe.json"
                publish(recipe, json.dumps(layout, indent=2) + "\n")
                pipeline.run(recipe, layout, args.out, args.checker.resolve(), read_body_rgb,
                             compile_scene, inspection_page, publish, body_ron, paint_inputs,
                             bundle=(recipe, *inputs))
        elif args.action == "studio":
            layout, sources = load_layout(args.recipe)
            if args.cut:
                cut_layout(layout, *args.cut)
            pipeline.run(args.recipe, layout, args.out, args.checker.resolve(),
                         read_body_rgb, compile_scene, inspection_page, publish, body_ron,
                         paint_inputs, sources, args.window, args.fit_ground)
        elif args.action == "cloud-pass":
            if args.run_agy and args.provider != "antigravity" or args.agy and not args.run_agy:
                raise ValueError("--run-agy needs --provider antigravity, --agy requires --run-agy")
            scene = load_json(args.recipe)
            for asset in scene["assets"]:
                if asset["id"] == args.asset:
                    if math.prod(point(asset["size"], 3, 1, 128)) > 64**3:
                        raise ValueError("the raster body exceeds 262144 cells")
            cloud.prepare(args.recipe, scene, args.asset, args.channel, args.provider, read_body_rgb, args.out,
                          args.prompt_file.read_text(encoding="utf-8-sig").strip() if args.prompt_file else None)
            if args.run_agy:
                cloud.run_antigravity(args.out.resolve(), args.agy.resolve() if args.agy else shutil.which("agy"))
        elif args.action == "cloud-build":
            def validate(candidate, directory):
                inspection = []
                scene = compile_scene(candidate, directory, inspection)
                publish(directory/"scene.ron", scene, args.checker.resolve())
                publish(directory/"inspect.html", inspection_page(inspection))

            cloud.accept(args.recipe, load_json(args.recipe), args.job, args.result, args.out, validate)
        elif args.action == "paint-guide":
            assets = [a for a in load_json(args.recipe)["assets"] if a["id"] == args.asset]
            if len(assets) != 1 or assets[0]["type"] not in ("unit", "building") or "parts" not in assets[0]:
                raise ValueError("--asset needs one cuboid unit or building")
            asset = assets[0]
            paint = asset.pop("paint", {})
            source, groups = paint_inputs(paint, args.recipe.parent) if paint else (None, [])
            if args.out.suffix.lower() != ".png" or args.out.resolve() in (
                    source, *(p for p, *_ in groups)):
                raise ValueError("choose a separate PNG for the template")
            body_ron({k: v for k, v in asset.items() if k != "paint"},
                     "Tank" if asset["type"] == "unit" else "Base", args.recipe.parent)
            if args.group is None:
                body, dims = cuboids.volume_of(asset["parts"]), asset["size"]
            else:
                idx = integer(args.group, 0, len(groups)-1, "paint group")
                body, dims, _ = cuboids.group(asset["parts"], groups[idx][1])
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_bytes(cuboids.template(body, dims))
            print(args.out, len(body), "occupied cells")
        elif args.action == "deck-guide":
            panels = {}
            for asset in load_json(args.recipe)["assets"]:
                interior = asset.get("raster", {}).get("interior", {})
                for key in ("atlas", "grid"):
                    if key in interior and (args.recipe.parent / interior[key]).resolve() == args.out.resolve():
                        raise ValueError("keep the deck artwork separate from the guide")
                for level in interior.get("decks", []):
                    panel = integer(level["panel"], 0, 3, "deck panel")
                    lo, hi = cuboid(level, point(asset["size"], 3, 1, 128))
                    dims = (hi[0]-lo[0], hi[2]-lo[2])
                    if panel in panels and dims != panels[panel]:
                        raise ValueError("use a distinct panel per deck size")
                    panels[panel] = dims
            if not panels or args.out.suffix.lower() != ".png":
                raise ValueError("deck guide needs deck bounds and a PNG destination")
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_bytes(grid.deck_guide(panels))
            print(args.out, panels)
        elif args.action == "grid-guide":
            size = point(args.size, 3, 1, 128)
            if math.prod(size) > 64**3 or args.out.suffix.lower() != ".png":
                raise ValueError("grid guide needs up to 262144 cells and a PNG destination")
            source = args.blueprint or args.sheet
            if source and args.out.resolve() == source.resolve():
                raise ValueError("keep the input sheet separate from the guide")
            views = grid.raster.read_views(args.sheet, size, read_body_rgb) if args.sheet else None
            if args.blueprint:
                views = grid.blueprint(args.blueprint, size, read_body_rgb)
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_bytes(grid.guide(size, views))
            edge, pitch, *_ = next(grid.frames(size))
            print(f"{args.out} | {3*edge}x{2*edge}, {pitch} px per cell")
        elif args.action == "build":
            if args.recipe.resolve() == args.out.resolve():
                raise ValueError("recipe and scene paths must differ")
            inspection = None
            if args.inspect:
                if args.inspect.suffix.lower() != ".html" or args.inspect.resolve() in (
                    args.recipe.resolve(), args.out.resolve()
                ):
                    raise ValueError("--inspect needs a separate .html path")
                inspection = []
            scene = compile_scene(load_layout(args.recipe)[0], args.recipe.resolve().parent, inspection)
            if args.inspect:
                page = inspection_page(inspection)
            publish(args.out, scene, args.checker.resolve())
            if args.inspect:
                publish(args.inspect, page)
                print(args.inspect)
            print(args.out)
            if args.play:
                log_path = args.out.with_suffix(".play.log")
                with log_path.open("ab") as log:
                    game = subprocess.Popen([
                        args.play.resolve(), "--range", args.out.resolve(), "--skip-menu", "--realtime",
                        "--view", "overview", "--fps-limit", "200",
                    ], cwd=ROOT, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                        start_new_session=os.name != "nt",
                        creationflags=subprocess.DETACHED_PROCESS if os.name == "nt" else 0)
                print(f"Started blast PID {game.pid} | {log_path}")
        elif args.action == "patch-map" and load_json(args.base).get("version") == 2:
            counts = maps.patch(args.base, args.candidate, args.mask, args.out, load_json,
                                compile_scene, args.origin)
            print(args.out / "recipe.json", counts)
        else:
            if args.action == "patch-map" and args.origin is not None:
                raise ValueError("--origin requires a version 2 base map")
            recipe = (mask_terrain(load_json(args.base), load_json(args.candidate), load_json(args.mask))
                      if args.action == "patch-map" else raster_terrain(
                          args.height, args.materials, args.samples, args.cell, args.low, args.high))
            publish(args.out, json.dumps(recipe, ensure_ascii=False, indent=2) + "\n")
    except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError) as error:
        parser.exit(1, f"asset-studio: {error}\n")


if __name__ == "__main__":
    main()
