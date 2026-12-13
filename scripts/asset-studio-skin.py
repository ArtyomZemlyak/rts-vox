"""Bake ImageGen artwork onto the exposed faces of a stock unit in its rest pose."""
import argparse
from collections import Counter, defaultdict, namedtuple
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
PALETTE = ((0, 0, 0), (33, 108, 136), (45, 52, 60), (112, 228, 251), (24, 30, 38),
           (240, 177, 73), (147, 158, 168), (41, 205, 186), (220, 216, 198), (241, 122, 34),
           (159, 78, 40), (36, 72, 84), (99, 231, 247), (185, 192, 198), (61, 79, 97))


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


def inventory(faces):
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
        unlocked = [key for key, finish in shell.items() if finish in (1, 2, 4, 6)]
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


def pigment(rgb):
    r, g, b = rgb
    if b-r > 23 and g-r > 18:
        return raster.DISPLAY if g >= 164 and b >= 180 else 1  # team paint
    return raster.material(rgb)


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


def bake(panels, pitch, path, exterior, isolated=False):
    dimensions = grid.check_canvas(path, 3, 2)
    read = runpy.run_path(str(Path(__file__).with_name("asset-studio.py")))["read_rgb"]
    pixels = read(path, EDGE*3, EDGE*2, native_size=dimensions)
    return encode(panels, pitch, pixels, exterior, isolated)


def encode(panels, pitch, pixels, exterior=None, isolated=False):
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
                codes = [pigment(c) for c in samples if not grid.keyed(c)]
                if len(codes) >= 5:
                    hits[x, y] = Counter(codes).most_common(1)[0][0]
        matched = panel.keys() & hits.keys()
        overlap = len(matched)/max(1, len(panel.keys() | hits.keys()))
        print(f"view {i+1} IoU {overlap:.1%}")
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
            if facing < 0.5 or finish not in (1, 2, 4, 6):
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
        if exterior.get(key) not in (1, 2, 4, 6):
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


def stock_faces(surface, unit):
    if surface:
        with surface.open(encoding="utf-8") as file:
            return [json.loads(line) for line in file]
    # The exporter instantiates the same template as the game. Keep this
    # handoff temporary so a changed model cannot reuse stale coordinates.
    root = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory() as work:
        path = Path(work)/"stock.jsonl"
        subprocess.run(["cargo", "run", "--offline", "-j", "2", "-p", "render",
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


PaintPass = namedtuple("PaintPass", "art panels pitch groups isolated bridge")


def recipe_passes(path, faces, exterior):
    """Plan all sheets before any ImageGen call or write."""
    passes = []
    steps = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(steps, list) or not steps:
        raise ValueError("expected a non-empty list of paint passes")
    used = set()
    for step in steps:
        if not isinstance(step, dict) or set(step) - {"bridge_to_root"} not in (
                {"art", "layers"}, {"art", "parts"}, {"art", "parts", "repeat_matching"}):
            raise ValueError("each pass needs art and either layers or parts")
        ids = step.get("parts", step.get("layers"))
        if (not isinstance(ids, list) or not ids or any(type(i) is not int for i in ids)
                or len(set(ids)) != len(ids) or set(ids) - {key[0] for key in exterior}):
            raise ValueError("expected distinct existing volumes in each pass")
        if not isinstance(step["art"], str) or type(step.get("repeat_matching", False)) is not bool:
            raise ValueError("expected a path and a boolean repeat_matching")
        art = (path.parent / step["art"]).resolve()
        if not art.is_relative_to(path.parent.resolve()) or art.suffix.lower() != ".png":
            raise ValueError("expected a local image next to the recipe")
        if "parts" in step:
            panels, pitch, groups = part_sheet(faces, ids, step.get("repeat_matching", False))
        else:
            panels, pitch = project(faces)
            groups = {i: i for i in ids}
        if used.intersection(groups):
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


def recipe_guides(path, faces, directory):
    exterior = {tuple(key): finish for key, finish, *_ in faces}
    passes = recipe_passes(path, faces, exterior)
    destinations = [(directory / f"{i:02}-{p.art.stem}.guide.png").resolve()
                    for i, p in enumerate(passes, 1)]
    if {p.art for p in passes}.intersection(destinations):
        raise ValueError("never overwrite recipe artwork with a guide")
    directory.mkdir(exist_ok=True, parents=True)
    for dest, step in zip(destinations, passes):
        dest.write_bytes(guide(step.panels, step.pitch, {}))
        print(dest, "->", step.art.name)


def bake_recipe(path, faces, outputs):
    exterior = {tuple(key): finish for key, finish, *_ in faces}
    passes = recipe_passes(path, faces, exterior)
    result = {}
    bridges = {layer for step in passes for layer in step.bridge}
    if any(step.art in outputs for step in passes):
        raise ValueError("a recipe image cannot also be an output")
    for step in passes:
        print(step.art.name, "volumes", sorted(step.groups))
        raw = bake(step.panels, step.pitch, step.art, exterior, step.isolated)
        result = stamp_parts(result, decode(raw, exterior), step.groups)
    if bridges:
        result = bridge_to_root(faces, result, bridges)
    return pack(result)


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
    parser.add_argument("--recipe", type=Path, help="assemble disjoint paint passes from JSON")
    parser.add_argument("--guides", type=Path, help="export all recipe templates to a directory")
    parser.add_argument("--base", type=Path, help="existing stock paint to include in the guide")
    parser.add_argument("--layer", type=int, action="append",
                        help="replace only this volume in --base (repeatable, root is 0)")
    parser.add_argument("--part", type=int, action="append",
                        help="stack isolated volumes in local coordinates (repeatable)")
    parser.add_argument("--repeat-matching", action="store_true",
                        help="stamp --part paint on identical local shells and finishes")
    args = parser.parse_args()
    if args.inventory:
        if any((args.out, args.art, args.base, args.guide, args.part, args.layer, args.recipe, args.guides,
                args.repeat_matching)):
            parser.error("--inventory needs a stock source only")
        for group in inventory(stock_faces(args.surface, args.unit)):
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
    inputs = {path.resolve() for path in (args.surface, args.base, args.art, args.recipe) if path}
    outputs = [path.resolve() for path in (args.guide, args.out) if path]
    if inputs.intersection(outputs) or len(set(outputs)) != len(outputs):
        parser.error("keep source files, paint and guide at separate paths")
    if not args.recipe and (not (args.guide or args.art) or bool(args.art) != bool(args.out)):
        parser.error("supply --guide and/or --art with --out")
    faces = stock_faces(args.surface, args.unit)
    if args.guides:
        recipe_guides(args.recipe, faces, args.guides)
        return
    if args.recipe:
        result = bake_recipe(args.recipe, faces, outputs)
        args.out.parent.mkdir(exist_ok=True, parents=True)
        args.out.write_bytes(result)
        print(len(result)//9, "painted faces")
        return
    if args.part:
        panels, pitch, groups = part_sheet(faces, args.part, args.repeat_matching)
        print("target -> source", sorted(groups.items()))
    else:
        panels, pitch = project(faces)
    print("grid pitch", pitch, "visible samples", *(len(p) for p in panels))
    exterior = {tuple(key): finish for key, finish, *_ in faces}
    base = decode(args.base.read_bytes(), exterior) if args.base else {}
    if args.layer and set(args.layer) - {key[0] for key in exterior}:
        parser.error("unknown volume in --layer")
    for path in outputs:
        path.parent.mkdir(exist_ok=True, parents=True)
    if args.guide:
        args.guide.write_bytes(guide(panels, pitch, base))
    if args.art:
        result = decode(bake(panels, pitch, args.art, exterior, bool(args.part)), exterior)
        if args.part:
            result = stamp_parts(base, result, groups)
        elif args.layer:
            result = merge_layers(base, result, set(args.layer))
        args.out.write_bytes(pack(result))
        print(len(result), "painted faces")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error
