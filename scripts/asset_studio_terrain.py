"""Audit authored height and material layers before game-side interpolation."""
from collections import Counter
import hashlib
import json
from pathlib import Path
import struct
import tempfile

try:
    from asset_studio_grid import png
except ModuleNotFoundError:
    from scripts.asset_studio_grid import png


# Display swatches, not material IDs written back to the world.
SWATCHES = {0: (132, 118, 101), 1: (120, 86, 56), 2: (175, 179, 171),
            3: (65, 81, 93), 4: (115, 197, 194), 5: (117, 81, 54), 6: (111, 130, 143), 7: (64, 111, 82),
            8: (215, 119, 48), 10: (217, 194, 146), 11: (48, 134, 184)}


def layers(spec, directory):
    terrain = spec["terrain"]
    n = terrain["samples"]
    if type(n) is not int or not 8 <= n <= 1414:
        raise ValueError("invalid terrain sample count")

    def read(key, stride):
        name = terrain[key]
        path = (directory / name).resolve()
        if (Path(name).is_absolute() or not path.is_relative_to(directory.resolve())
                or not path.is_file() or path.stat().st_size != stride*n*n):
            raise ValueError(f"{name}: layer must be in the recipe directory and have {stride*n*n} bytes")
        return path.read_bytes()

    return read("elevation", 2), read("materials", 1)


def roofs(blocks, n, cell, heights, materials):
    """Project the topmost authored blocks at sample centres for context.
    These columns affect the overview only. Never count roofs as terrain steps.
    """
    top = heights.copy()
    colours = bytearray(materials)
    ids = {"soil": 1, "concrete": 2, "steel": 3, "glass": 4,
           "wood": 5, "rock": 6, "ore": 8, "sand": 10, "water": 11}

    def indices(a, b):
        first = max(0, (a-cell//2+cell-1)//cell)
        end = min(n, (b-cell//2+cell-1)//cell)
        return range(first, end)

    for block in blocks:
        x0, _, z0 = block["min"]
        x1, roof, z1 = block["max"]
        for z in indices(z0, z1):
            for x in indices(x0, x1):
                i = z*n+x
                if roof >= top[i]:
                    top[i], colours[i] = roof, ids[block["material"]]
    return top, colours


def grade_images(heights, materials, n, cell, blocks=()):
    """One exact texel per input sample. Central differences light each facet.
    The second image flags maximum cardinal steps, including narrow ledges.
    """
    top, colours = roofs(blocks, n, cell, heights, materials)
    terrain, grades = [], []
    largest, histogram = 0, Counter()
    low, high = min(top), max(top)
    span = max(high-low, 1)
    for z in range(n):
        lit, steps = bytearray(), bytearray()
        for x in range(n):
            i = z*n+x
            y = heights[i]
            w, e = heights[i-(x > 0)], heights[i+(x+1 < n)]
            a, b = heights[i-n] if z else y, heights[i+n] if z+1 < n else y
            jump = max(abs(y-w), abs(y-e), abs(y-a), abs(y-b))
            largest = max(largest, jump)
            if jump == 0:
                band, tone = "level", (37, 57, 78)
            elif jump*2 <= cell:
                band, tone = "up_to_half_cell", (68, 172, 171)
            elif jump <= cell:
                band, tone = "up_to_cell", (241, 178, 78)
            else:
                band, tone = "over_cell", (233, 81, 60)
            histogram[band] += 1
            steps.extend(tone)
            slope = top[i+(x+1 < n)] - top[i-(x > 0)]
            slope += (top[i+n] if z+1 < n else top[i]) - (top[i-n] if z else top[i])
            light = max(0.39, min(1.48, 0.8 + slope/(5*cell) + (top[i]-low)/span*0.36))
            lit.extend(min(255, round(v*light)) for v in SWATCHES[colours[i]])
        terrain.append(lit)
        grades.append(steps)
    return png(terrain, n, n), png(grades, n, n), largest, dict(histogram)


def review(spec, directory, stage):
    """Called after the recipe compiler has checked layer sizes and ranges."""
    terrain = spec["terrain"]
    n, cell = terrain["samples"], terrain["cell"]
    data, materials = layers(spec, directory)
    heights = [h for (h,) in struct.iter_unpack("<H", data)]
    relief, grade, largest, bins = grade_images(heights, materials, n, cell, spec.get('blocks', []))
    (stage / "relief.png").write_bytes(relief)
    (stage / "steps.png").write_bytes(grade)
    return {
        "terrain": {
            "samples": n, "cell_mm": cell*100, "side_m": n*cell/10,
            "height_range_dm": [min(heights), max(heights)],
            "largest_step_dm": largest, "step_counts": bins,
            "surface_counts": dict(sorted(Counter(materials).items())),
            "relief": "relief.png", "steps": "steps.png", "blocks": len(spec.get("blocks", [])),
        },
        "sources": {terrain[k]: hashlib.sha256(raw).hexdigest()
                    for k, raw in (("elevation", data), ("materials", materials))},
    }


def write_recipe(stage, scene, data, materials, compile_scene):
    t = scene["terrain"]
    t.update(elevation="elevation.r16", materials="material-ids.u8")
    (stage / t["elevation"]).write_bytes(data)
    (stage / t["materials"]).write_bytes(materials)
    text = compile_scene(scene, stage)
    (stage / "recipe.json").write_text(json.dumps(scene, indent=2, ensure_ascii=False)+"\n",
                                       encoding="utf-8")
    return text


def crop(spec, directory, rect):
    """Extract native sample rows and clip blocks to a local visual check.
    Named zones belong to the full scenario, not to the preview.
    """
    terrain = spec["terrain"]
    n, cell = terrain["samples"], terrain["cell"]
    x, z, width = rect
    if (any(type(i) is not int for i in rect) or min(x, z) < 0 or width < 8
            or max(x, z)+width > n or width*cell < 512 or width*cell % 16):
        raise ValueError("window must fit the source and span at least 512 world cells aligned to 16")
    data, surface = layers(spec, directory)

    def rows(raw, stride):
        return b"".join(raw[i*stride:(i+width)*stride] for i in range(z*n+x, (z+width)*n+x, n))

    origin = (x*cell, 0, z*cell)
    side = width*cell
    dims = (side, spec["ceiling"], side)
    blocks = []
    for block in spec.get("blocks", []):
        lo = [max(0, p-a) for p, a in zip(block["min"], origin)]
        hi = [min(d, p-a) for p, a, d in zip(block["max"], origin, dims)]
        if all(a < b for a, b in zip(lo, hi)):
            blocks.append(dict(block, min=lo, max=hi))
    local = dict(spec, terrain=dict(terrain, samples=width), focus=[side//2]*2, blocks=blocks)
    local.pop("zones", None)
    return local, (rows(data, 2), rows(surface, 1))


def height_at(heights, n, cell, x, z):
    """Match RangeHeightfield::height at packed sample centres and borders."""
    def edge(p):
        a, t = divmod(max(0, min((n-1)*cell, p-cell//2)), cell)
        return a, min(n-1, a+1), t

    x0, x1, dx = edge(x)
    z0, z1, dz = edge(z)
    a = heights[z0*n+x0]*(cell-dx) + heights[z0*n+x1]*dx
    b = heights[z1*n+x0]*(cell-dx) + heights[z1*n+x1]*dx
    return (a*(cell-dz) + b*dz + cell*cell//2)//(cell*cell)


def window(spec, directory, stage, rect, compile_scene):
    local, (data, surface) = crop(spec, directory, rect)
    text = write_recipe(stage, local, data, surface, compile_scene)
    report = review(local, stage, stage)
    report["window"] = dict(origin_samples=list(rect[:2]), source_samples=spec["terrain"]["samples"],
                            omitted_zones=len(spec.get("zones", [])))
    return text, report


def seam_report(before, after, n, cell, edits):
    """Measure only edges crossing the mask, including all four crop borders."""
    def delta(raw, a, b):
        return abs(struct.unpack_from("<H", raw, 2*a)[0] - struct.unpack_from("<H", raw, 2*b)[0])

    pairs = raised = lowered = old_max = new_max = 0
    worst = None
    for i, selected in enumerate(edits):
        if not selected:
            continue
        x, z = i % n, i // n
        for nx, nz in ((x-1, z), (x+1, z), (x, z-1), (x, z+1)):
            if not (0 <= nx < n and 0 <= nz < n):
                continue
            j = nz*n+nx
            if edits[j]:
                continue
            old, new = delta(before, i, j), delta(after, i, j)
            pairs += 1
            raised += old <= cell < new
            lowered += new <= cell < old
            old_max = max(old_max, old)
            if new > new_max:
                new_max, worst = new, [[x, z], [nx, nz]]
    return dict(pairs=pairs, max_before_dm=old_max, max_after_dm=new_max,
                added_over_cell=raised, removed_over_cell=lowered, steepest_pair=worst)


def patch(base, candidate, mask_path, out, load_json, compile_scene, origin=None):
    """Stage both layers together. Keep the base scene, blocks and named zones."""
    if out.exists():
        raise ValueError("choose a new output directory for a version 2 patch")
    spec, other = load_json(base), load_json(candidate)
    for source, scene in [(base, spec), (candidate, other)]:
        if scene.get("version") != 2:
            raise ValueError("patch needs two version 2 maps")
        compile_scene(scene, source.parent)
    terrain = spec["terrain"]
    n = terrain["samples"]
    width = other["terrain"]["samples"]
    if (terrain["cell"] != other["terrain"]["cell"]
            or any(spec[k] != other[k] for k in ("ground", "ceiling"))):
        raise ValueError("map patch needs the same grid, datum and ceiling")
    if origin is None:
        if width != n:
            raise ValueError("use --origin X Z for a cropped candidate")
        origin = [0, 0]
    if (len(origin) != 2 or any(type(i) is not int or i < 0 or i+width > n for i in origin)):
        raise ValueError("patch origin must keep the entire candidate inside the base map")
    if mask_path.stat().st_size > 4*1024*1024:
        raise ValueError("map mask exceeds 4 MiB")
    mask = json.loads(mask_path.read_text(encoding="utf-8-sig"))
    if not isinstance(mask, list) or len(mask) != width or any(
            not isinstance(row, str) or len(row) != width or set(row)-{"0", "1"} for row in mask):
        raise ValueError(f"expected a {width} x {width} binary mask")
    old, materials = layers(spec, base.parent)
    data, surface = bytearray(old), bytearray(materials)
    new_data, new_surface = layers(other, candidate.parent)
    edits = bytearray(n*n)
    x0, z0 = origin
    changed = selected = 0
    for z, row in enumerate(mask):
        for x, bit in enumerate(row):
            if bit == "0":
                continue
            selected += 1
            i, j = (z0+z)*n+x0+x, z*width+x
            edits[i] = 1
            a, b = slice(2*i, 2*i+2), slice(2*j, 2*j+2)
            changed += old[a] != new_data[b] or materials[i] != new_surface[j]
            data[a], surface[i] = new_data[b], new_surface[j]
    counts = dict(selected=selected, changed=changed, protected=n*n-selected)
    audit = dict(**counts, origin_samples=origin, side_samples=width,
                 boundary=seam_report(old, data, n, terrain["cell"], edits))
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        stage = Path(tmp)
        write_recipe(stage, spec, data, surface, compile_scene)
        (stage/"patch.json").write_text(json.dumps(audit, indent=2)+"\n", encoding="utf-8")
        stage.rename(out)
    return counts
