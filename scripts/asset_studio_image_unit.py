"""Compile original orthographic art without a model-specific guide or solid primitives."""

import base64
import hashlib
from math import prod

if __package__:
    from . import asset_studio_raster as raster
    from . import asset_studio_image_paint as paint
else:
    import asset_studio_raster as raster
    import asset_studio_image_paint as paint

# Common sampling grid for the square provider sheet, including JPEG outputs.
EDGE = 1024
KEY = (255, 0, 255)
VIEWS = ("front", "side", "top")
# Rounded render::look::finish_srgb finishes. Team tint varies, so it is excluded.
PALETTE = {n: tuple(bytes.fromhex(c)) for n, c in enumerate((
    "", "", "2e2e33", "e0ebf5", "17171a", "ffd438", "85878c", "14e0a8",
    "d9cfb8", "ff6e0b", "d4632b", "0b4f69", "33d1fc", "c2c7cf", "4a5969"
)) if c}


def split_at(counts):
    # Views needn't be centred. Find a real gutter, never cut through a subject.
    mid = len(counts) // 2
    for d in range(mid // 3):
        for i in (mid - d, mid + d):
            if not any(counts[i-2:i+3]):
                return i
    raise ValueError("AI sheet needs four separate orthographic views on magenta")


def bounds(mask, edge):
    def counts(y0, y1):
        return [sum(mask[y0*edge+x:y1*edge:edge]) for x in range(edge)]

    def span(line):
        indices = [i for i, n in enumerate(line) if n >= 2]
        if len(indices) < edge // 12:
            raise ValueError("missing or tiny view on AI sheet")
        return indices[0], indices[-1] + 1

    across = split_at([sum(mask[i:i+edge]) for i in range(0, edge**2, edge)])
    boxes = {}
    for lo, hi, names in ((0, across, ("top", "side")), (across, edge, ("front", "section"))):
        cols = counts(lo, hi)
        down = split_at(cols)
        for left, right, name in ((0, down, names[0]), (down, edge, names[1])):
            a, b = span(cols[left:right])
            x0, x1 = a + left, b + left
            c, d = span([sum(mask[i*edge+x0:i*edge+x1]) for i in range(lo, hi)])
            if x0 == 0 or x1 == edge or lo+c == 0 or lo+d == edge:
                raise ValueError(f"{name} touches the sheet edge")
            boxes[name] = (x0, lo+c, x1, lo+d)
    return boxes


def dimensions(boxes):
    # Solve the three aspect ratios in log space with equal view weights.
    ratios = {k: (b-a)/(d-c) for k, (a, c, b, d) in boxes.items()}
    xy, xz, zy = (ratios[k] for k in ("side", "top", "front"))
    error = xy / (xz * zy)
    section = ratios["section"] / xy
    if not 0.6 <= error <= 1.67 or not 0.8 <= section <= 1.25:
        raise ValueError("inconsistent aspect ratios across AI views")
    ratio = (xy / error**(1/3), 1, zy * error**(1/3))
    for longest in range(128, 7, -1):
        size = tuple(round(longest * n / max(ratio)) for n in ratio)
        if prod(size) <= 64**3 and min(size) >= 8:
            return size
    raise ValueError("unsupported AI sheet proportions")


def sample(pixels, mask, box, w, h, flip=False):
    """Vote on coverage and average only foreground colours, ignoring key fringes."""
    x0, y0, x1, y1 = box
    rgb, shape = bytearray(w*h*12), bytearray()
    for v in range(h):
        ya, yb = (y0 + (y1-y0)*t//h for t in (v, v+1))
        for col in range(w):
            u = w-1-col if flip else col
            xa, xb = (x0 + (x1-x0)*t//w for t in (u, u+1))
            hits = total = 0
            for j in range(2):
                for i in range(2):
                    a, b = (xa+(xb-xa)*t//2 for t in (i, i+1))
                    c, d = (ya+(yb-ya)*t//2 for t in (j, j+1))
                    data = [pixels[p] for y in range(c, max(c+1, d))
                            for p in range(y*EDGE+a, y*EDGE+max(a+1, b)) if mask[p]]
                    count = max(1, b-a)*max(1, d-c)
                    hits += len(data)
                    total += count
                    color = tuple(sum(channel)//len(data) for channel in zip(*data)) if 2*len(data) >= count else KEY
                    # Supply scanline order even though we vote per voxel.
                    pos = ((2*v+j)*2*w + 2*col + (1-i if flip else i))*3
                    rgb[pos:pos+3] = bytes(color)
            shape.append(int(2*hits >= total))
    return bytes(shape), bytes(rgb)


def read_sheet(path, read_rgb, *, register=None):
    pixels = read_rgb(path, EDGE, EDGE)
    mask = bytes(int(not (r > 140 and b > 130 and min(r,b)-g > 85)) for r,g,b in pixels)
    boxes = bounds(mask, EDGE)
    nx, ny, nz = size = register or dimensions(boxes)
    masks, colors = {}, {}
    for key, w, h in (("front", nz, ny), ("side", nx, ny), ("top", nx, nz), ("section", nx, ny)):
        # With +X at screen right on the side, the camera facing the nose sees -Z to its right.
        masks[key], colors[key] = sample(pixels, mask, boxes[key], w, h, flip=key == "front")
        if sum(masks[key]) < w*h//10:
            raise ValueError(f"{key} view is too sparse")
    return size, masks, colors, boxes


def read_layers(path, read_rgb, size, top):
    """Four top plans, in reading order from lowest to highest. Black means air."""
    nx, _, nz = size
    pixels = read_rgb(path, EDGE, EDGE)
    foreground = bytes(not (r > 140 and b > 130 and min(r,b)-g > 85) for r,g,b in pixels)
    views = bounds(foreground, EDGE)
    # Leave room for near-black compression noise without losing finish 4 (23,23,26).
    material = bytes(hit and max(rgb) > 16 for hit,rgb in zip(foreground,pixels))
    match = paint.matcher(PALETTE)
    layers, stats = [], []
    for key in ("top", "side", "front", "section"):
        box = views[key]
        x0,y0,x1,y1 = box
        ratio = (x1-x0)*nz / ((y1-y0)*nx)
        if not 0.8 <= ratio <= 1.25:
            raise ValueError(f"layer {len(layers)+1} aspect ratio mismatch ({ratio:.2f})")
        footprint, _ = sample(pixels, foreground, box, nx, nz)
        common = sum(a & b for a,b in zip(top,footprint))
        iou = common / (sum(top)+sum(footprint)-common)
        if iou < 0.90:
            raise ValueError(f"layer {len(layers)+1} footprint mismatch ({iou:.2%})")
        mask, raw = sample(pixels, material, box, nx, nz)
        # Binary masks can quantise into several greys at antialiased edges.
        # Check each panel before palette conversion, excluding voids and key.
        samples = [p for p in zip(raw[::3],raw[1::3],raw[2::3]) if p != KEY]
        if sum(max(p)-min(p) >= 36 for p in samples)*20 < len(samples):
            raise ValueError(f"layer {len(layers)+1} needs coloured material samples")
        codes = appearance(raw, nx, nz, match)
        layer = bytes(c if a and b else 0 for a,b,c in zip(top,mask,codes))
        fill = sum(map(bool, layer))/sum(top)
        if not any(layer):
            raise ValueError(f"layer {len(layers)+1} has no visible material")
        layers.append(layer)
        stats.append(dict(iou=round(iou,4),fill=round(fill,4)))
    if len(set(layers)) == 1:
        raise ValueError("all four layers are identical")
    if len({c for layer in layers for c in layer if c}) < 2:
        raise ValueError("layers need more than one material")
    return layers, stats


def apply_layers(size, volume, layers, shell):
    """Use the nearest measured plane with a sample, keeping the exterior verbatim."""
    nx, ny, nz = size
    result = bytearray(volume)
    painted = 0
    for i, cell in enumerate(volume):
        if (cell & 15) != raster.ARMOUR or shell[i]:
            continue
        z, r = divmod(i, nx*ny)
        y, x = divmod(r, nx)
        # Compare distances to the longitudinal midplane and to each horizontal
        # plane. Ties favour the midplane, then the lower layer.
        j = x + nx*z
        limit = 4*abs(2*z+1-nz)
        best = cell >> 4
        for k, plane in enumerate(layers):
            distance = abs(4*(2*y+1) - (2*k+1)*ny)
            if distance < limit and plane[j]:
                best = plane[j]
                limit = distance
        result[i] = (best << 4) | (cell & 15)
        painted += result[i] != cell
    return bytes(result), painted


def recipe(path, read_rgb, depth=None, profile="hybrid", layers=None):
    size, *_ = read_sheet(path, read_rgb)
    spec = {"ai_sheet": path.name, "ai_profile": profile}
    if depth:
        spec["ai_depth"] = depth.name
    if layers is not None:
        spec["ai_layers"] = layers.name
    return {"version": 1, "assets": [{
        "id": "image-unit", "type": "unit", "at": [256, 256], "size": list(size),
        "core_size": 2, "raster": spec
    }]}


def appearance(raw, w, h, match):
    """Mean non-key colour mapped to a material per cell for uncovered faces and section walls."""
    codes = bytearray()
    for v in range(h):
        for u in range(w):
            start = (v*4*w + 2*u)*3
            samples = [tuple(raw[k:k+3]) for k in (start, start+3, start+6*w, start+6*w+3)]
            colors = [c for c in samples if c != KEY]
            color = tuple(sum(ch)//len(colors) for ch in zip(*colors)) if colors else KEY
            codes.append(match(*color))
    return codes


def face_samples(tiles, size):
    nx, ny, _ = size
    # Invert model::others into model/raster.rs scanline order.
    order = ((1, 3, 0, 2), (0, 2, 1, 3), (2, 3, 0, 1))
    for pos in range(0, len(tiles), 9):
        _, x, y, z, face, *codes = tiles[pos:pos+9]
        i = x + nx*(y+ny*z)
        yield i, face, tuple(codes[j] for j in order[face//2])


def ron_tiles(tiles, volume, size):
    # Preserve the original material assignment for unversioned recipes.
    records = {}
    for i, face, codes in face_samples(tiles, size):
        if codes == (volume[i] >> 4,)*4:
            continue
        score = (len(set(codes)), face == 2, face in (4, 5), -face)
        if i not in records or score > records[i][0]:
            records[i] = score, f"{i:05x}{face}" + "".join(f"{c:x}" for c in codes)
    return "".join(records[i][1] for i in sorted(records))


def fit_tiles(tiles, volume, size):
    distance = {(a,b): sum((x-y)**2 for x,y in zip(c,d))
                for a,c in PALETTE.items() for b,d in PALETTE.items()}
    groups = {}
    for i, face, codes in face_samples(tiles, size):
        groups.setdefault(i, []).append((face, codes))
    body, records = bytearray(volume), []
    for i, faces in sorted(groups.items()):
        if volume[i] >> 4 not in PALETTE or any(c not in PALETTE for _, block in faces for c in block):
            raise ValueError(f"unknown image-unit finish at cell {i}")
        base, face, codes = paint.fit_faces(faces, volume[i] >> 4, distance)
        body[i] = (base << 4) | (volume[i] & 15)
        if codes != (base,)*4:
            records.append(f"{i:05x}{face}" + "".join(f"{c:x}" for c in codes))
    return bytes(body), "".join(records)


def measure_color(panels, source):
    """Compare rendered 2x sample codes to raw input before filtering or lighting."""
    squared = count = flat = changed = edges = kept = 0
    for key, (w, h, _, result) in zip(VIEWS, panels):
        raw = source[key]
        previous = {}
        for y in range(2*h):
            for x in range(2*w):
                p = y*2*w + x
                rgb = tuple(raw[3*p:3*p+3])
                pair = result[(y//2*w+x//2)*2 + y%2]
                code = pair & 15 if x%2 else pair >> 4
                if rgb == KEY or code == 0:
                    continue
                count += 1
                color = PALETTE[code]
                squared += sum((a-b)**2 for a,b in zip(rgb, color))
                for neighbor in ((x-1, y), (x, y-1)):
                    if neighbor not in previous:
                        continue
                    src, dst = previous[neighbor]
                    delta = tuple(a-b for a,b in zip(rgb, src))
                    if sum(v*v for v in delta) < 28**2:
                        flat += 1
                        changed += color != dst
                    else:
                        edges += 1
                        kept += sum(v*(a-b) for v,a,b in zip(delta, color, dst)) > 0
                previous[x,y] = rgb, color
    return dict(samples=count, rgb_rmse=round((squared / (3*count))**0.5, 4) if count else None,
                flat_pairs=flat, flat_false_edge_rate=round(changed/flat, 6) if flat else None,
                edge_pairs=edges, true_edge_recall=round(kept/edges, 6) if edges else None)


def compile_body(path, read_rgb, size, core_size, mobile, micro, comparisons, metrics, depth=None, profile="classic", *, layers=None):
    if __package__:
        from .asset_studio_image_relief import relief
        from . import asset_studio_visual_hull as hull
        from . import asset_studio_image_sections as sections
    else:
        from asset_studio_image_relief import relief
        import asset_studio_visual_hull as hull
        import asset_studio_image_sections as sections

    if profile not in ("classic", "hybrid"):
        raise ValueError("ai_profile must be classic or hybrid")
    hybrid = profile == "hybrid"
    if layers is not None and not hybrid:
        raise ValueError("ai_layers requires the hybrid profile")
    measured, masks, colors, boxes = read_sheet(path, read_rgb)
    if tuple(size) != measured:
        raise ValueError(f"AI sheet determines the grid {measured}, rebuild with image-unit")
    nx, ny, nz = measured
    shell, fit = hull.reconstruct(size, *(masks[k] for k in VIEWS))
    if min(fit["iou"].values()) < 0.90:
        raise ValueError(f"AI sheet silhouette overlap below 90%: {fit['iou']}")
    overlap = sum(a & b for a,b in zip(masks["side"], masks["section"])) / sum(masks["section"])
    if overlap < 0.80:
        raise ValueError("cutaway disagrees with side view")
    raw_cells = sum(shell)
    depth_stats = None
    if depth is not None:
        _, dm, dc, _ = read_sheet(depth, read_rgb, register=size)
        shell, depth_stats = relief(size, shell, masks, dm, dc, coherent=hybrid)
    body, cuts = sections.carve(size, shell, masks["section"])
    solid = {(p % nx, p//nx % ny, p//(nx*ny)) for p,v in enumerate(body) if v}
    if not cuts["connected"]:
        raise ValueError("AI section disconnected the body")
    # Verify the exact post-carve occupancy, not just the intermediate hull.
    final_fit = {}
    for axis, key in enumerate(VIEWS):
        w = nz if key == "front" else nx
        projected = {raster.project(*p, ny)[axis] for p in solid}
        if any(not masks[key][v*w + u] for u,v in projected):
            raise ValueError(f"unobserved voxel on {key} projection")
        final_fit[key] = len(projected)/sum(masks[key])
        if final_fit[key] != fit["iou"][key]:
            raise ValueError(f"{key} lost too much of its silhouette")
    if not any(y == 0 for x,y,z in solid):
        raise ValueError("AI unit has no ground contact")

    # Transfer section materials only inside. The nearest exterior ray hit wins.
    shapes = [(nz, ny), (nx, ny), (nx, nz)]
    source_colors = colors.copy()
    if hybrid:
        colors = {k: paint.clean_panel(buf, 2*(nz if k == "front" else nx), masks[k])
                  for k, buf in colors.items()}
    match = paint.matcher(PALETTE)
    front, side, top = [appearance(colors[k], *dim, match) for k,dim in zip(VIEWS, shapes)]
    section = appearance(colors.pop("section"), nx, ny, match)
    finishes = {(x,y,z): section[(ny-1-y)*nx+x] or raster.STEEL for x,y,z in solid}
    planes = ((front,nz), (side,nx), (top,nx))
    for cell, (_, _, i, u, v) in raster.surface_map(solid, ny, 5).items():
        panel, stride = planes[i % 3]
        finishes[cell] = panel[v*stride+u] or finishes[cell]
    volume, fuel = raster.encode_body(size, solid, finishes, core_size, mobile)
    stock = bytes(((c & 15)-1)*16 + (c >> 4) if c else 0 for c in volume)
    tiles, detail = paint.bake(size, stock, colors, PALETTE)
    if hybrid:
        volume, encoded = fit_tiles(tiles, volume, size)
    else:
        encoded = ron_tiles(tiles, volume, size)
    if layers is not None:
        plans, layer_stats = read_layers(layers, read_rgb, size, masks["top"])
        exterior = sections._exterior_air_mask(*size, body)
        skin = sections._exterior_shell_mask(*size, body, exterior)
        volume, painted = apply_layers(size, volume, plans, skin)
    if micro is not None:
        micro.append(encoded)
    if metrics is not None:
        metrics["image_unit"] = dict(grid=size, boxes=boxes, sampling_edge=EDGE, profile=profile,
                                     fill_fraction=len(solid)/prod(size),
                                     review_detached=fit["removed"] > 0.05*fit["intersection"],
                                     hull=fit, final_iou=final_fit, section=cuts, section_fit=round(overlap, 5),
                                     paint=detail, raw_cells=raw_cells, depth=depth_stats, removed=raw_cells-len(solid),
                                     mask_sha256={k: hashlib.sha256(v).hexdigest() for k,v in masks.items()})
        if layers is not None:
            metrics["image_unit"]["layers"] = dict(planes=layer_stats, recoloured=painted)
    if comparisons is not None or metrics is not None:
        # Compare with the four original samples, before the panel filter.
        views, reference = [], []
        for k, (w,h) in zip(VIEWS, shapes):
            views.append([bytes(w)]*h)
            if comparisons is not None:
                reference.append({(x,y): paint.block_codes(source_colors[k], 2*w, x, y, match)
                                  for y in range(h) for x in range(w) if masks[k][y*w+x]})
        panels = list(raster.compare_views(size, volume, encoded, views, reference, positive_side=True))
        if metrics is not None:
            metrics["image_unit"]["color"] = measure_color(panels, source_colors)
    if comparisons is not None:
        for k, (w,h,src,dst) in zip(VIEWS, panels):
            comparisons.append(dict(w=w, h=h, sheet=base64.b64encode(src).decode(),
                                    body=base64.b64encode(dst).decode(), raw=[final_fit[k], 1]))
    return volume, fuel
