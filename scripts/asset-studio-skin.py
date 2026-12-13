"""Bake ImageGen artwork onto the exposed faces of a stock unit in its rest pose."""
import argparse
from collections import Counter, defaultdict, namedtuple
import hashlib
import json
import math
from pathlib import Path
import runpy
import subprocess
import tempfile

try:
    import asset_studio_grid as grid
    import asset_studio_raster as raster
except ModuleNotFoundError:
    from scripts import asset_studio_grid as grid
    from scripts import asset_studio_raster as raster

# Horizontal, vertical and outward axes, encoded as signed one-based indices.
VIEWS = ((3, -2, 1), (1, -2, -3), (1, 3, 2), (-3, -2, -1), (-1, -2, 3), (1, -3, -2))
EDGE = 672
PALETTE = grid.FINISH_RGB
SUBSTRATES = (1, 2, 4, 6)
WITH_IVORY = SUBSTRATES + (8,)


def component(point, axis):
    return point[axis-1] if axis > 0 else -point[-axis-1]


def project(faces, layers=None):
    """Subsample transformed faces. At each sample only the nearest surface owns paint."""
    if not faces:
        raise ValueError("empty stock export")
    bounds = []
    for axis in range(3):
        lo = min(p[axis] - (abs(u[axis])+abs(v[axis]))/2 for _, _, p, u, v, _ in faces)
        hi = max(p[axis] + (abs(u[axis])+abs(v[axis]))/2 for _, _, p, u, v, _ in faces)
        bounds.append(((hi+lo)/2, hi-lo))
    centre, spans = zip(*bounds)
    pitch = min(10, int((EDGE-48)/max(spans)))
    if pitch < 2:
        raise ValueError("unit exceeds the sheet resolution")
    pitch -= pitch % 2
    half = EDGE//pitch
    panels = [{} for _ in VIEWS]
    for owner, finish, p, u, v, normal in faces:
        if layers is not None and owner[0] not in layers:
            continue
        for i, (a, b, c) in enumerate(VIEWS):
            facing = component(normal, c)
            if facing < 0.06:
                continue
            # Rasterize each quadrant in its own local frame before
            # projection. Tilted panels have a different basis from the root.
            for j in range(4):
                for k in range(4):
                    point = tuple(p[t]-centre[t]+u[t]*(2*j-3)/8+v[t]*(2*k-3)/8 for t in range(3))
                    x = half + math.floor(2*component(point, a))
                    y = half + math.floor(2*component(point, b))
                    candidate = (component(point, c), facing, tuple(owner), j//2+2*(k//2), finish)
                    if candidate > panels[i].get((x, y), (float("-inf"),)):
                        panels[i][x, y] = candidate
    return panels, pitch


def shells_by_layer(faces):
    shells = defaultdict(dict)
    for (layer, *key), finish, *_ in faces:
        shells[layer][tuple(key)] = finish
    return shells


def inventory(faces, allowed=SUBSTRATES):
    """Report where rest-pose projections miss parts of the local shell."""
    panels, _ = project(faces)
    seen = {owner for panel in panels for _, facing, owner, _, _ in panel.values()
            if facing >= 0.5}
    shells = shells_by_layer(faces)
    grouped = defaultdict(list)
    for layer, shell in sorted(shells.items()):
        grouped[frozenset(shell.items())].append(layer)
    for layers in grouped.values():
        shell = shells[layers[0]]
        unlocked = [key for key, finish in shell.items() if finish in allowed]
        dims = [max(pos)-min(pos)+1 for pos in list(zip(*shell))[:3]]
        yield {"layers": layers, "size": dims, "paintable": len(unlocked),
               "visible": [sum((layer, *k) in seen for k in unlocked) for layer in layers]}


def part_sheet(faces, parts, repeat=False):
    """Unrotate moving volumes and stack each view without mutual occlusion."""
    shells = shells_by_layer(faces)
    if not parts or len(set(parts)) != len(parts) or not set(parts) <= shells.keys():
        raise ValueError("expected distinct existing volumes in --part")
    groups = {}
    sheets = []
    sizes = []
    for layer in parts:
        shape = shells[layer]
        targets = {layer}
        if repeat:
            targets = {i for i, other in shells.items() if other == shape}
        if targets.intersection(groups):
            raise ValueError("repeated --part would overwrite another source")
        groups.update(dict.fromkeys(targets, layer))
        local = []
        axes = ((1, 0, 0), (0, 1, 0), (0, 0, 1))
        for (x, y, z, side), finish in shape.items():
            axis = side // 2
            n = tuple(c * (-1 if side % 2 else 1) for c in axes[axis])
            p = tuple(i+0.5+d/2 for i, d in zip((x, y, z), n))
            local.append(((layer, x, y, z, side), finish, p,
                          axes[(axis+1) % 3], axes[(axis+2) % 3], n))
        panels, _ = project(local)
        if not all(panels):
            raise ValueError(f"part {layer} has an incomplete exterior")
        sheets.append(panels)
        sizes.append([(max(x for x, y in view)-min(x for x, y in view)+1,
                       max(y for x, y in view)-min(y for x, y in view)+1)
                      for view in panels])
    # Sizes are measured in half cells. Centre every stack independently.
    gap = 6
    heights = [sum(size[i][1] for size in sizes) + gap*(len(parts)-1) for i in range(6)]
    span = max(max(heights), max(w for size in sizes for w, _ in size))
    pitch = min(48, (EDGE-48)//span*2)
    if pitch < 4:
        raise ValueError("parts exceed sheet resolution, split into smaller batches")
    result = [{} for _ in VIEWS]
    half = EDGE//pitch
    for i, view in enumerate(result):
        top = half-heights[i]//2
        for panels, size in zip(sheets, sizes):
            block = panels[i]
            dx = half-size[i][0]//2-min(x for x, y in block)
            dy = top-min(y for x, y in block)
            view.update({(x+dx, y+dy): data for (x, y), data in block.items()})
            top += size[i][1]+gap
    return result, pitch, groups


def stamp_parts(base, painted, groups):
    """Copy the chosen local paint including erasures onto exact matches only."""
    updated = {key: value for key, value in base.items() if key[0] not in groups}
    for target, source in groups.items():
        updated.update({(target, *key[1:]): value for key, value in painted.items()
                        if key[0] == source})
    return updated


def guide(panels, pitch, paint):
    rows = [bytearray(grid.KEY * (3*EDGE)) for _ in range(2*EDGE)]
    for i, panel in enumerate(panels):
        for (x, y), (d, facing, owner, quarter, finish) in panel.items():
            left, top = origin(i, x, y, pitch)
            code = paint[owner][quarter] if owner in paint else abs(finish)
            rgb = PALETTE[code]
            shade = max(0.65, 0.78+0.16*facing+0.003*d)
            fill = bytes(min(255, round(k*shade)) for k in rgb)
            line = bytes(round(k*0.78) for k in fill)
            for k in range(pitch//2):
                start = 3*left
                if k == 0 and y%2 == 0:
                    run = line*(pitch//2)
                else:
                    run = fill*(pitch//2) if x%2 else line+fill*(pitch//2-1)
                rows[top+k][start:start+len(run)] = run
    return grid.png(rows, 3*EDGE, 2*EDGE)


def origin(i, x, y, pitch):
    return ((i%3)*EDGE + EDGE//2 + (x-EDGE//pitch)*(pitch//2),
            (i//3)*EDGE + EDGE//2 + (y-EDGE//pitch)*(pitch//2))


def continue_trim(painted, exterior):
    """Connect matching marks across a hidden stair tread on the stock shell."""
    for key, finish in exterior.items():
        if key in painted or finish != 1:
            continue
        layer, x, y, z, side = key
        a = side//2
        across = 1 if side%2 == 0 else -1
        for other in range(6):
            b = other//2
            if a == b:
                continue
            sign = 1 if other%2 == 0 else -1
            near = painted.get((layer, x, y, z, other))
            if not near or len(set(near)) != 1 or near[0] not in (8, 9, 10, 13):
                continue
            # The next riser sits one cell higher and up to three cells back.
            q = [x, y, z]
            q[a] += across
            for _ in range(3):
                q[b] -= sign
                if (layer, *q, other) in exterior:
                    break
            if painted.get((layer, *q, other)) == near:
                yield key, near
                break


def bake(panels, pitch, path, exterior, isolated=False, allowed=SUBSTRATES, passes=None):
    dimensions = grid.check_canvas(path, 3, 2)
    read = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))["read_rgb"]
    pixels = read(path, EDGE*3, EDGE*2, native_size=dimensions)
    overlaps = []
    data = encode(panels, pitch, pixels, exterior, isolated, allowed, overlaps)
    if passes is not None:
        passes.append(dict(image=path.name, sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                           dimensions=dimensions, pitch=pitch, overlap=overlaps))
    return data


def encode(panels, pitch, pixels, exterior=None, isolated=False, allowed=SUBSTRATES, overlaps=None):
    votes = defaultdict(dict)
    defaults = {}
    for i, panel in enumerate(panels):
        # Measure the full panel, including empty gutters. Never grow the body
        # or write to another face because a generated pixel missed the guide.
        half = EDGE//pitch
        stride = 3*EDGE
        hits = {}
        for y in range(2*half):
            for x in range(2*half):
                left, top = origin(i, x, y, pitch)
                samples = [pixels[(top+b*pitch//12)*stride + left+a*pitch//12]
                           for a in (1, 3, 5) for b in (1, 3, 5)]
                codes = [grid.pigment(c) for c in samples if not grid.keyed(c)]
                if len(codes) >= 5:
                    hits[x, y] = Counter(codes).most_common(1)[0][0]
        matched = panel.keys() & hits.keys()
        overlap = len(matched)/max(1, len(panel.keys() | hits.keys()))
        print(f"view {i+1} IoU {overlap:.1%}")
        if overlaps is not None:
            overlaps.append(round(overlap, 6))
        if overlap < 0.92:
            raise ValueError(f"view {i+1} drifted from stock mask, regenerate on the guide")
        if isolated:
            counts = Counter(v[2][0] for v in panel.values())
            covered = Counter(panel[uv][2][0] for uv in matched)
            for layer, total in counts.items():
                if covered[layer] < total * 0.92:
                    raise ValueError(f"part {layer} drifted in view {i+1}")
        for uv in sorted(matched):
            _, facing, owner, quarter, finish = panel[uv]
            if facing < 0.5 or finish not in allowed:
                continue
            code = hits[uv]
            if finish == raster.RUBBER and code not in (2, 4, 14):
                continue
            defaults[owner] = finish
            prior = votes[owner].get(quarter)
            if not prior or facing > prior[0]:
                votes[owner][quarter] = facing, Counter([code])
            elif facing == prior[0]:
                prior[1][code] += 1
    painted = {}
    for owner, groups in sorted(votes.items()):
        default = defaults[owner]
        codes = [groups[q][1].most_common(1)[0][0] if q in groups else default for q in range(4)]
        # At grazing angles a projected pixel can cover two subcells. If
        # all observed samples agree, extend the colour to the whole face.
        seen = {codes[q] for q in groups}
        if len(seen) == 1 and len(groups) >= 2:
            codes = [next(iter(seen))]*4
        if codes != [default]*4:
            painted[owner] = codes
    if exterior:
        painted.update(dict(continue_trim(painted, exterior)))
    return pack(painted)


def decode(data, exterior):
    """Reject skins for incompatible volumes before reusing local addresses."""
    if len(data) % 9:
        raise ValueError("truncated stock paint record")
    result = {}
    previous = None
    for j in range(0, len(data), 9):
        key = tuple(data[j:j+5])
        codes = data[j+5:j+9]
        if previous is not None and key <= previous:
            raise ValueError("stock paint records must be strictly ordered")
        if exterior.get(key) not in WITH_IVORY:
            raise ValueError(f"{key} is missing, hidden or locked in this template")
        if min(codes) < 1 or max(codes) >= len(PALETTE):
            raise ValueError("unknown stock paint colour")
        result[key] = codes
        previous = key
    return result


def pack(painted):
    return b"".join(bytes(key) + bytes(codes) for key, codes in sorted(painted.items()))


def merge_layers(base, replacement, layers):
    """Layer 0 is the root body. Attachments are numbered in template order."""
    combined = {k: v for k, v in base.items() if k[0] not in layers}
    combined.update((k, v) for k, v in replacement.items() if k[0] in layers)
    return combined


SIDES = ("+x", "-x", "+y", "-y", "+z", "-z")


def select_faces(exterior, box, allowed=SUBSTRATES):
    """Match paintable local face addresses, independent of camera or pose."""
    if (not isinstance(box, dict) or set(box) - {"layer", "min", "max", "sides", "finishes"}
            or type(box.get("layer")) is not int or ("min" in box) != ("max" in box)):
        raise ValueError("expected layer, optional min/max and sides in paint mask")
    lo, hi = box.get("min", [0]*3), box.get("max", [256]*3)
    sides = box.get("sides", list(SIDES))
    if (not all(isinstance(p, list) and len(p) == 3 and all(type(i) is int for i in p)
                for p in (lo, hi)) or not all(0 <= a < b <= 256 for a, b in zip(lo, hi))
            or not isinstance(sides, list) or not sides or any(s not in SIDES for s in sides)):
        raise ValueError("expected a non-empty local box and signed face directions")
    finishes = box.get("finishes", list(allowed))
    if (not isinstance(finishes, list) or not finishes
            or any(type(f) is not int or f not in allowed for f in finishes)):
        raise ValueError("use only unlocked finish codes in a paint mask")
    keys = {k for k, finish in exterior.items() if k[0] == box["layer"]
            and finish in finishes and SIDES[k[-1]] in sides
            and all(a <= p < b for a, b, p in zip(lo, hi, k[1:4]))}
    if not keys:
        raise ValueError("mask contains no paintable faces")
    return keys


def stamp_plan(exterior, mask, allowed=SUBSTRATES):
    """Match exposed addresses in repeated boxes, optionally reflecting Z.
    Compare only the requested directions. A top covered by a chassis need
    not match a free top when the selected faces are the two side walls.
    """
    if (set(mask) != {"isolate", "regions"} or mask["isolate"] is not True
            or not isinstance(mask["regions"], list) or not mask["regions"]):
        raise ValueError("use isolate with a source box followed by optional copies")
    plan = {}
    for i, box in enumerate(mask["regions"]):
        if not isinstance(box, dict) or not {"min", "max"} <= box.keys():
            raise ValueError("isolate needs local min/max boxes")
        mirror = box.get("mirror_z", False)
        if type(mirror) is not bool or i == 0 and mirror:
            raise ValueError("mirror_z is a boolean on copies only")
        region = select_faces(exterior, {k: v for k, v in box.items() if k != "mirror_z"}, allowed)
        dims = tuple(b-a for a, b in zip(box["min"], box["max"]))
        if i == 0:
            source, size = region, dims
            offset = box["min"]
            layer = box["layer"]
        if dims != size or plan.keys() & region:
            raise ValueError("isolated boxes must have equal spans and disjoint faces")
        matched = set()
        for key in region:
            _, x, y, z, side = key
            local = [c-a for c, a in zip((x, y, z), box["min"])]
            flip = 0
            if mirror:
                local[2] = size[2]-1-local[2]
                # Cyclic local UV. Z is V on X faces, U on Y faces and
                # reverses the normal instead of a quadrant on Z faces.
                flip = (2, 1, 0)[side//2]
                if side >= 4:
                    side ^= 1
            src = (layer, *(a+b for a, b in zip(offset, local)), side)
            if src not in source or exterior[src] != exterior[key]:
                raise ValueError("isolated copy changed a selected face or material")
            matched.add(src)
            plan[key] = (src, flip)
        if matched != source:
            raise ValueError("isolated copy is missing selected faces")
    return plan


def isolated_sheet(faces, box):
    local = [face for face in faces if face[0][0] == box["layer"]
             and all(a <= p < b for a, p, b in zip(box["min"], face[0][1:4], box["max"]))]
    if {face[0][4] for face in local} != set(range(6)):
        raise ValueError("choose a box with a visible surface in all six views")
    panels, pitch, _ = part_sheet(local, [box["layer"]])
    return panels, pitch


def stamp_boxes(base, painted, plan):
    result = {k: v for k, v in base.items() if k not in plan}
    for target, (source, flip) in plan.items():
        if source in painted:
            result[target] = bytes(painted[source][q ^ flip] for q in range(4))
    return result


def masked_paint(base, art, exterior, mask, allowed=SUBSTRATES):
    """Replace only the selected exterior, optionally wrapping a painted band
    across orthogonal risers by voting in half-cell coordinates.
    """
    if (not isinstance(mask, dict) or set(mask) - {"regions", "bands"}
            or not isinstance(mask.get("regions"), list) or not mask["regions"]
            or not isinstance(mask.get("bands", []), list)):
        raise ValueError("mask needs a non-empty regions list and optional bands")
    selected = set()
    for box in mask["regions"]:
        selected.update(select_faces(exterior, box, allowed))
    result = {k: v for k, v in base.items() if k not in selected}
    result.update((k, v) for k, v in art.items() if k in selected)
    aligned = set()
    for band in mask.get("bands", []):
        if not isinstance(band, dict) or band.get("axis") not in ("x", "y", "z"):
            raise ValueError("band needs a local axis")
        axis = "xyz".index(band["axis"])
        region = select_faces(exterior, {k: v for k, v in band.items() if k != "axis"}, allowed)
        if not region <= selected or aligned.intersection(region):
            raise ValueError("bands must be disjoint and inside the editable mask")
        aligned.update(region)
        votes = defaultdict(Counter)
        addresses = {}
        for k in sorted(region):
            side = k[-1] // 2
            if side == axis:
                raise ValueError("band axis must be tangent to every selected face")
            # Stock tiles are in cyclic (u,v) order, including negative faces.
            shift = 0 if axis == (side + 1) % 3 else 1
            material = exterior[k]
            codes = result.get(k, [material]*4)
            addresses[k] = [(material, 2*k[1+axis] + ((q >> shift) & 1)) for q in range(4)]
            for address, code in zip(addresses[k], codes):
                votes[address][code] += 1
        for k, addresses4 in addresses.items():
            palette = [max(votes[a], key=lambda c: (votes[a][c], c != a[0], -c))
                       for a in addresses4]
            if palette == [exterior[k]]*4:
                result.pop(k, None)
            else:
                result[k] = bytes(palette)
    return result


def stock_faces(surface, unit):
    if surface:
        with surface.open(encoding="utf-8") as file:
            return [json.loads(line) for line in file]
    # The exporter instantiates the same template as the game. Keep this
    # handoff temporary so a changed model cannot reuse stale coordinates.
    root = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory() as work:
        path = Path(work)/"stock.jsonl"
        subprocess.run(["cargo", "run", "--offline", "--profile", "sim-test", "-j", "2", "-p", "render",
                        "--example", "stock-surface", "--", unit, str(path)],
                       cwd=root, check=True)
        return stock_faces(path, None)


def bridge_to_root(faces, paint, layers):
    """Continue fixed panel artwork over small intersections with the hull."""
    visible, _ = project(faces)
    underneath, _ = project(faces, layers)
    updates = {}
    for front, back in zip(visible, underneath):
        for uv, (d, facing, target, q, finish) in front.items():
            if target[0] != 0 or finish != 1 or facing < 0.9 or uv not in back:
                continue
            depth, alignment, key, quarter, substrate = back[uv]
            if alignment < 0.9 or substrate != 1 or not 0 <= d-depth <= 1.1:
                continue
            codes = updates.setdefault(target, list(paint.get(target, [1]*4)))
            codes[q] = paint.get(key, [1]*4)[quarter]
    result = paint.copy()
    for key, codes in updates.items():
        if codes == [1]*4:
            result.pop(key, None)
        else:
            result[key] = bytes(codes)
    return result


Selection = namedtuple("Selection", "source rule targets stamp")
PaintPass = namedtuple("PaintPass", "art panels pitch groups isolated bridge selection", defaults=[None])


def selection(path, exterior, allowed):
    rule = json.loads(path.read_text(encoding="utf-8-sig"))
    if not isinstance(rule, dict):
        raise ValueError("expected a mask object")
    if "isolate" in rule:
        plan = stamp_plan(exterior, rule, allowed)
        return Selection(path, rule, set(plan), plan)
    # Validate the bands, including their tangent axes, before requesting art.
    masked_paint({}, {}, exterior, rule, allowed)
    targets = set().union(*(select_faces(exterior, b, allowed) for b in rule["regions"]))
    return Selection(path, rule, targets, None)


def mask_sheet(faces, area):
    if area.stamp:
        return isolated_sheet(faces, area.rule["regions"][0])
    return project(faces)


def apply_selection(area, base, painted, exterior, allowed):
    if area.stamp:
        return stamp_boxes(base, painted, area.stamp)
    return masked_paint(base, painted, exterior, area.rule, allowed)


def recipe_file(path, name, ext):
    if not isinstance(name, str):
        raise ValueError("expected a local recipe path")
    src = (path.parent / name).resolve()
    if not src.is_relative_to(path.parent.resolve()) or src.suffix.lower() != ext:
        raise ValueError(f"expected a local {ext} file next to the recipe")
    return src


def recipe_passes(path, faces, exterior, allowed=SUBSTRATES):
    """Plan all sheets before any ImageGen call or write."""
    passes = []
    steps = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(steps, list) or not steps:
        raise ValueError("expected a non-empty list of paint passes")
    used = set()
    selected = set()
    for step in steps:
        if isinstance(step, dict) and set(step) == {"art", "mask"}:
            art = recipe_file(path, step["art"], ".png")
            area = selection(recipe_file(path, step["mask"], ".json"), exterior, allowed)
            if selected.intersection(area.targets) or any(k[0] in used for k in area.targets):
                raise ValueError("recipe passes must not overwrite one another")
            selected.update(area.targets)
            panels, pitch = mask_sheet(faces, area)
            passes.append(PaintPass(art, panels, pitch, {}, bool(area.stamp), [], area))
            continue
        if not isinstance(step, dict) or set(step) - {"bridge_to_root"} not in (
                {"art", "layers"}, {"art", "parts"}, {"art", "parts", "repeat_matching"}):
            raise ValueError("each pass needs art and one of layers, parts or mask")
        ids = step.get("parts", step.get("layers"))
        if (not isinstance(ids, list) or not ids or any(type(i) is not int for i in ids)
                or len(set(ids)) != len(ids) or set(ids) - {key[0] for key in exterior}):
            raise ValueError("expected distinct existing volumes in each pass")
        if not isinstance(step["art"], str) or type(step.get("repeat_matching", False)) is not bool:
            raise ValueError("expected a path and a boolean repeat_matching")
        art = recipe_file(path, step["art"], ".png")
        if "parts" in step:
            panels, pitch, groups = part_sheet(faces, ids, step.get("repeat_matching", False))
        else:
            panels, pitch = project(faces)
            groups = {i: i for i in ids}
        if used.intersection(groups) or any(k[0] in groups for k in selected):
            raise ValueError("recipe passes must not overwrite one another")
        used.update(groups)
        bridge = step.get("bridge_to_root", [])
        if (not isinstance(bridge, list) or any(type(i) is not int or i == 0 or i not in groups
                                                for i in bridge)):
            raise ValueError("bridge_to_root requires fixed panels from the current pass")
        passes.append(PaintPass(art, panels, pitch, groups, "parts" in step, bridge))
    if any(p.bridge for p in passes) and 0 not in used:
        raise ValueError("bridge_to_root requires a root pass")
    return passes


def recipe_guides(path, faces, directory, allowed=SUBSTRATES):
    exterior = {tuple(key): finish for key, finish, *_ in faces}
    passes = recipe_passes(path, faces, exterior, allowed)
    destinations = [(directory / f"{i:02}-{p.art.stem}.guide.png").resolve()
                    for i, p in enumerate(passes, 1)]
    if {p.art for p in passes}.intersection(destinations):
        raise ValueError("never overwrite recipe artwork with a guide")
    directory.mkdir(exist_ok=True, parents=True)
    for dest, step in zip(destinations, passes):
        dest.write_bytes(guide(step.panels, step.pitch, {}))
        print(dest, "->", step.art.name)


def bake_recipe(path, faces, outputs, allowed=SUBSTRATES, metrics=None):
    exterior = {tuple(key): finish for key, finish, *_ in faces}
    passes = recipe_passes(path, faces, exterior, allowed)
    result = {}
    bridges = {layer for step in passes for layer in step.bridge}
    if any(step.art in outputs or step.selection and step.selection.source in outputs for step in passes):
        raise ValueError("a recipe input cannot also be an output")
    for step in passes:
        area = step.selection
        print(step.art.name, area.source.name if area else sorted(step.groups))
        raw = bake(step.panels, step.pitch, step.art, exterior, step.isolated, allowed, metrics)
        painted = decode(raw, exterior)
        if area:
            updated = apply_selection(area, result, painted, exterior, allowed)
            if {k: v for k, v in updated.items() if k not in area.targets} != result:
                raise ValueError("a masked pass modified prior paint")
            if metrics is not None:
                metrics[-1].update(mask=area.source.name, editable=len(area.targets),
                                   mask_sha256=hashlib.sha256(area.source.read_bytes()).hexdigest(),
                                   added=len(updated)-len(result), protected_records=len(result))
            result = updated
        else:
            result = stamp_parts(result, painted, step.groups)
    if bridges:
        result = bridge_to_root(faces, result, bridges)
    return pack(result)


def review(directory, data, faces, base, allowed, passes, editable=None):
    """Audit the final serialized bytes and layers, including hidden faces."""
    exterior = {tuple(key): finish for key, finish, *_ in faces}
    final = decode(data, exterior)
    changed = {k for k in base.keys() | final.keys() if base.get(k) != final.get(k)}
    if editable is not None and not changed <= editable:
        raise ValueError("paint changed protected faces")
    panels, pitch = project(faces)
    visible = {v[2] for panel in panels for v in panel.values() if v[1] >= 0.5}
    layer_counts = defaultdict(Counter)
    for k, finish in exterior.items():
        counts = layer_counts[k[0]]
        counts["exterior"] += 1
        counts["paintable"] += finish in allowed
        counts["visible"] += k in visible
        counts["painted"] += k in final
        counts["changed"] += k in changed
    report = dict(paint_sha256=hashlib.sha256(data).hexdigest(),
                  base_sha256=hashlib.sha256(pack(base)).hexdigest(),
                  changed=len(changed), painted=len(final), erased=len(base.keys()-final.keys()),
                  painted_hidden=len(final.keys()-visible), passes=passes,
                  layers=dict(sorted(layer_counts.items())))
    if editable is not None:
        locked = {k: tile for k, tile in final.items() if k not in editable}
        report.update(editable=len(editable), protected=len(exterior.keys()-editable),
                      protected_records=len(locked),
                      protected_sha256=hashlib.sha256(pack(locked)).hexdigest())

    if directory.exists():
        raise ValueError("choose a new review directory")
    directory.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=directory.parent) as tmp:
        stage = Path(tmp)
        (stage/"before.png").write_bytes(guide(panels, pitch, base))
        (stage/"after.png").write_bytes(guide(panels, pitch, final))
        (stage/"report.json").write_text(json.dumps(report, indent=2, ensure_ascii=False)+"\n",
                                         encoding="utf-8")
        stage.rename(directory)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("surface", type=Path, nargs="?", help="saved stock-surface JSONL")
    source.add_argument("--unit", help="stock template name, for example Tank or Strider")
    parser.add_argument("--inventory", action="store_true",
                        help="report matching layers and visible face counts")
    parser.add_argument("--guide", type=Path)
    parser.add_argument("--art", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--review", type=Path, help="new directory for aligned before/after and QA report")
    parser.add_argument("--recipe", type=Path, help="assemble disjoint paint passes from JSON")
    parser.add_argument("--guides", type=Path, help="export all recipe templates to a directory")
    parser.add_argument("--base", type=Path, help="existing stock paint to include in the guide")
    parser.add_argument("--layer", type=int, action="append",
                        help="replace only this volume in --base (repeatable, root is 0)")
    parser.add_argument("--part", type=int, action="append",
                        help="stack isolated volumes in local coordinates (repeatable)")
    parser.add_argument("--repeat-matching", action="store_true",
                        help="stamp --part paint on identical local shells and finishes")
    parser.add_argument("--mask", type=Path, help="limit a full --art pass to local faces")
    parser.add_argument("--ivory", action="store_true", help="allow livery on unlocked ivory panels")
    args = parser.parse_args()
    allowed = WITH_IVORY if args.ivory else SUBSTRATES
    if args.review and (not args.out or args.review.exists()
                        or args.out.resolve().is_relative_to(args.review.resolve())
                        or args.guide and args.guide.resolve().is_relative_to(args.review.resolve())):
        parser.error("--review needs --out and a separate new directory")
    if args.mask and (args.inventory or args.recipe or args.layer or args.part):
        parser.error("--mask works with --guide or --art")
    if args.inventory:
        if any((args.out, args.art, args.base, args.guide, args.part, args.layer, args.recipe, args.guides,
                args.repeat_matching)):
            parser.error("--inventory needs a stock source only")
        for group in inventory(stock_faces(args.surface, args.unit), allowed):
            print(json.dumps(group))
        return
    if args.guides and not args.recipe:
        parser.error("--guides requires --recipe")
    if args.recipe and (bool(args.out) == bool(args.guides) or args.art or args.base
                        or args.guide or args.part or args.layer):
        parser.error("--recipe needs a stock source and either --out or --guides")
    if args.repeat_matching and not args.part:
        parser.error("--repeat-matching requires --part")
    if args.part and (args.layer or (args.art and not args.base)):
        parser.error("--part replaces --layer and needs --base for painting")
    if args.layer and not (args.base and args.art):
        parser.error("--layer requires --base and --art")
    inputs = {path.resolve() for path in (args.surface, args.base, args.art, args.recipe, args.mask) if path}
    outputs = [path.resolve() for path in (args.guide, args.out) if path]
    if inputs.intersection(outputs) or len(set(outputs)) != len(outputs):
        parser.error("keep source files, paint and guide at separate paths")
    if not args.recipe and (not (args.guide or args.art) or bool(args.art) != bool(args.out)):
        parser.error("supply --guide and/or --art with --out")
    metrics = []
    faces = stock_faces(args.surface, args.unit)
    if args.guides:
        recipe_guides(args.recipe, faces, args.guides, allowed)
        return
    if args.recipe:
        result = bake_recipe(args.recipe, faces, outputs, allowed, metrics)
        if args.review:
            review(args.review, result, faces, {}, allowed, metrics)
        args.out.parent.mkdir(exist_ok=True, parents=True)
        args.out.write_bytes(result)
        print(len(result)//9, "painted faces")
        return
    exterior = {tuple(key): finish for key, finish, *_ in faces}
    area = selection(args.mask, exterior, allowed) if args.mask else None
    if area:
        if not area.stamp and not args.art:
            parser.error("a guide mask requires isolate")
        panels, pitch = mask_sheet(faces, area)
    elif args.part:
        panels, pitch, groups = part_sheet(faces, args.part, args.repeat_matching)
        print("target -> source", sorted(groups.items()))
    else:
        panels, pitch = project(faces)
    print("grid pitch", pitch, "visible samples", *(len(p) for p in panels))
    base = decode(args.base.read_bytes(), exterior) if args.base else {}
    if args.layer and set(args.layer) - {key[0] for key in exterior}:
        parser.error("unknown volume in --layer")
    for path in outputs:
        path.parent.mkdir(exist_ok=True, parents=True)
    if args.guide:
        args.guide.write_bytes(guide(panels, pitch, base))
    if args.art:
        result = decode(bake(panels, pitch, args.art, exterior, bool(args.part or area and area.stamp), allowed, metrics), exterior)
        editable = None
        if area:
            result = apply_selection(area, base, result, exterior, allowed)
            editable = area.targets
        elif args.part:
            result = stamp_parts(base, result, groups)
            editable = {k for k in exterior if k[0] in groups}
        elif args.layer:
            result = merge_layers(base, result, set(args.layer))
            editable = {k for k in exterior if k[0] in args.layer}
        data = pack(result)
        if args.review:
            review(args.review, data, faces, base, allowed, metrics, editable)
        args.out.write_bytes(data)
        print(len(result), "painted faces")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
